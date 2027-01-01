//! Bộ biên dịch prompt riêng cho luồng Assistant (`AssistantPromptCompiler`),
//! cách ly hoàn toàn khỏi `WebPromptCompiler` của Codex IDE (KHÔNG Plan Mode,
//! KHÔNG Global Personalization, KHÔNG `BridgeRefreshCard`, KHÔNG `TaskAnchor`).

use crate::assistant_catalog::{
    is_hidden_assistant_tool, render_assistant_initial_catalog, render_assistant_tool_delta,
    AssistantToolDelta,
};
use crate::assistant_templates::{
    build_assistant_protocol_for_tools, build_assistant_protocol_sample_anchor,
    build_assistant_structured_json_protocol, ASSISTANT_CONVERSATION_HINT,
    ASSISTANT_CONVERSATION_NO_PATCH_HINT, ASSISTANT_CONVERSATION_TEXT_ONLY_HINT,
    ASSISTANT_IMAGE_ATTACHMENT_HINT, ASSISTANT_LONG_CONVERSATION_FENCE_REMINDER,
    ASSISTANT_MCP_TOOL_RESULT_HEADER, ASSISTANT_MCP_TOOL_TURN_ANCHOR, ASSISTANT_TOOL_ERROR_HEADER,
    ASSISTANT_TOOL_RESULT_HEADER, ASSISTANT_TOOL_TURN_ANCHOR, ASSISTANT_USER_INPUT_HEADER,
};
use crate::prompt::{
    format_user_input_answers, has_coding_shell_or_patch_tool, has_named_tool,
    is_apply_patch_verification_error, is_silent_search_no_match, is_tool_result_error,
    is_user_input_tool_result, package_prior_history, resolve_permission_recovery_hint,
    trim_head_tail, PromptSectionMetrics,
};
use crate::sanitizer::{sanitize_codex_boilerplate, sanitize_transcript_protocol_tags};
use hub_core::{
    NormalizedApprovalMechanism, NormalizedCodexRequest, NormalizedDocumentAttachment,
    NormalizedPermissionContext, NormalizedTool, NormalizedToolResult, NormalizedTurnRole,
};

pub const DEFAULT_ASSISTANT_MAX_PROMPT_CHARS: usize = 36_000;
pub const DEFAULT_ASSISTANT_MAX_TOOL_TURN_PROMPT_CHARS: usize = 64_000;
/// Ngân sách tổng cho toàn bộ khối `[[RESULT]]...[[/RESULT]]` ở luồng Assistant
/// nhằm giữ prompt tool turn là plain text (< 28k ký tự), tránh Gemini server nén `.zip`.
pub const DEFAULT_ASSISTANT_TOOL_RESULTS_BUDGET_CHARS: usize = 23_500;
pub const MAX_ASSISTANT_PRIOR_HISTORY_CHARS: usize = 16_000;
pub const MAX_ASSISTANT_HISTORY_TOOL_OUTPUT_CHARS: usize = 350;
const MICRO_HANDOFF_MAX_CHARS: usize = 16_000;
const MICRO_HANDOFF_GOAL_CHARS: usize = 1_000;
const MICRO_HANDOFF_TAIL_TURNS: usize = 8;
const MICRO_HANDOFF_TAIL_BUDGET_CHARS: usize = 12_800;
const MICRO_HANDOFF_SHORT_ENTRY_LOCK_CHARS: usize = 1_600;

/// Định dạng các kết quả tool cho luồng Assistant theo thuật toán water-filling:
/// - Giữ nguyên 100% các kết quả ngắn.
/// - Chia đều ngân sách còn lại cho các kết quả dài, cắt giữa (65% đầu / 35% cuối)
///   kèm gợi ý `start_line`/`end_line` nếu là `read_file`.
pub fn format_budgeted_assistant_tool_results(
    results: &[NormalizedToolResult],
    total_budget_chars: usize,
) -> String {
    if results.is_empty() {
        return String::new();
    }

    let mut headers = Vec::with_capacity(results.len());
    let mut notes = Vec::with_capacity(results.len());
    let mut overhead = results.len().saturating_sub(1) * 2; // "\n\n" separators

    for res in results {
        let tool_label = res.tool_name.as_deref().unwrap_or("tool");
        let summary_attr = res
            .call_summary
            .as_deref()
            .map(|s| format!(" summary=\"{}\"", s.replace('"', "'")))
            .unwrap_or_default();
        let header = format!(
            "[[RESULT id=\"{}\" name=\"{tool_label}\"{summary_attr}]]\n",
            res.call_id
        );
        let no_match_note = if is_silent_search_no_match(
            res.tool_name.as_deref(),
            res.call_summary.as_deref(),
            &res.output,
        ) {
            "\n(Lưu ý: exit code 1 ở rg/grep/find chỉ có nghĩa là không tìm thấy kết quả khớp, không phải lỗi thực thi.)"
        } else {
            ""
        };
        let footer = "\n[[/RESULT]]";
        overhead = overhead
            .saturating_add(header.chars().count())
            .saturating_add(no_match_note.chars().count())
            .saturating_add(footer.chars().count());
        headers.push(header);
        notes.push(no_match_note);
    }

    let raw_lens: Vec<usize> = results.iter().map(|r| r.output.chars().count()).collect();
    let total_raw: usize = raw_lens.iter().sum();
    let mut available_budget = total_budget_chars.saturating_sub(overhead);
    let min_floor = results.len().saturating_mul(120);
    if available_budget < min_floor {
        available_budget = min_floor;
    }

    // Water-filling allocation
    let mut allocs = vec![0usize; results.len()];
    if total_raw <= available_budget {
        allocs.copy_from_slice(&raw_lens);
    } else {
        let mut fixed = vec![false; results.len()];
        let mut remaining_budget = available_budget;
        let mut remaining_count = results.len();

        loop {
            if remaining_count == 0 {
                break;
            }
            let fair_share = remaining_budget / remaining_count;
            let mut fixed_any = false;
            for i in 0..results.len() {
                if !fixed[i] && raw_lens[i] <= fair_share {
                    allocs[i] = raw_lens[i];
                    fixed[i] = true;
                    remaining_budget = remaining_budget.saturating_sub(raw_lens[i]);
                    remaining_count = remaining_count.saturating_sub(1);
                    fixed_any = true;
                }
            }
            if !fixed_any {
                let base_share = remaining_budget / remaining_count;
                let mut leftover = remaining_budget % remaining_count;
                for i in 0..results.len() {
                    if !fixed[i] {
                        let extra = if leftover > 0 {
                            leftover -= 1;
                            1
                        } else {
                            0
                        };
                        allocs[i] = base_share.saturating_add(extra);
                    }
                }
                break;
            }
        }
    }

    let mut lines = Vec::with_capacity(results.len());
    for (i, res) in results.iter().enumerate() {
        let alloc = allocs[i];
        let trimmed = raw_lens[i] > alloc;
        let is_read_file = res.tool_name.as_deref() == Some("read_file");
        let hint = if trimmed && is_read_file {
            "\n(Gợi ý: file dài đã được lược bớt ở giữa — gọi lại `read_file` kèm `start_line`/`end_line` để đọc chi tiết phần cần xem.)"
        } else {
            ""
        };
        let content_budget = if hint.is_empty() {
            alloc
        } else {
            alloc.saturating_sub(hint.chars().count()).max(120)
        };
        let output = if trimmed {
            trim_head_tail(&res.output, content_budget, 0.65)
        } else {
            res.output.clone()
        };
        lines.push(format!(
            "{}{output}{hint}{}\n[[/RESULT]]",
            headers[i], notes[i]
        ));
    }
    lines.join("\n\n")
}

/// 6 kịch bản prompt riêng của luồng Assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistantPromptScenario {
    StructuredJsonOutput,
    FirstHandshake,
    UserInputAnswer,
    ToolErrorFeedback,
    ToolResultContinuation,
    Conversation,
}

/// Mục skill dùng riêng cho Assistant (phân nhóm theo `source`: `workspace` / `custom` / `user` / `hub` / `plugin`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSkillEntry {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub source: String,
}

/// Cờ điều khiển chống lặp ở Turn 2+ (do `AssistantPromptSessionStore` tính toán).
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantTurnDirectives {
    pub include_environment: bool,
    pub include_user_instruction: bool,
    pub include_available_skills: bool,
    pub include_selected_skills: bool,
    pub tool_delta: Option<AssistantToolDelta>,
}

impl Default for AssistantTurnDirectives {
    fn default() -> Self {
        Self {
            include_environment: true,
            include_user_instruction: true,
            include_available_skills: true,
            include_selected_skills: true,
            tool_delta: None,
        }
    }
}

/// Đầu vào cho `AssistantPromptCompiler::compile`.
#[derive(Debug, Clone)]
pub struct AssistantPromptCompileInput<'a> {
    pub normalized: &'a NormalizedCodexRequest,
    pub is_new_conversation: bool,
    pub has_tool_executor: bool,
    pub max_prompt_chars: usize,
    pub directives: AssistantTurnDirectives,
    pub available_skills: Vec<AssistantSkillEntry>,
    pub selected_skills_text: Option<String>,
    pub allow_tools_describe: bool,
    pub allow_skills_describe: bool,
    pub history_attach_threshold_chars: usize,
    pub supports_document_attachments: bool,
    pub force_attach_history_as_document: bool,
    pub handoff_from_provider: Option<String>,
    pub is_recovery_handoff: bool,
}

impl<'a> AssistantPromptCompileInput<'a> {
    pub fn new(normalized: &'a NormalizedCodexRequest, is_new_conversation: bool) -> Self {
        let has_tool_results = !normalized.trailing_tool_results.is_empty();
        Self {
            normalized,
            is_new_conversation,
            has_tool_executor: !normalized.tools.is_empty(),
            max_prompt_chars: if has_tool_results {
                DEFAULT_ASSISTANT_MAX_TOOL_TURN_PROMPT_CHARS
            } else {
                DEFAULT_ASSISTANT_MAX_PROMPT_CHARS
            },
            directives: AssistantTurnDirectives::default(),
            available_skills: Vec::new(),
            selected_skills_text: None,
            allow_tools_describe: !normalized.tools.is_empty(),
            allow_skills_describe: true,
            history_attach_threshold_chars: MAX_ASSISTANT_PRIOR_HISTORY_CHARS,
            supports_document_attachments: true,
            force_attach_history_as_document: false,
            handoff_from_provider: None,
            is_recovery_handoff: false,
        }
    }
}

/// Kết quả biên dịch prompt riêng của Assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantPromptCompileResult {
    pub final_prompt: String,
    pub document_attachments: Vec<NormalizedDocumentAttachment>,
    pub fallback_prompt_without_documents: Option<String>,
    pub scenario: AssistantPromptScenario,
    pub metrics: PromptSectionMetrics,
    pub has_tool_errors: bool,
}

/// Quét `$skill` và `/skill` trong yêu cầu user (an toàn UTF-8, theo đúng ranh giới token).
pub fn extract_explicit_skill_mentions_assistant(text: &str) -> Vec<String> {
    if !text.contains('$') && !text.contains('/') {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        let (_, ch) = chars[i];
        if ch == '$' || ch == '/' {
            let prev_ok = i == 0
                || matches!(
                    chars[i - 1].1,
                    ' ' | '\t' | '\n' | '\r' | '(' | '[' | '{' | '"' | '\'' | '`' | ',' | ';' | ':'
                );
            if prev_ok && i + 1 < chars.len() && chars[i + 1].1.is_ascii_alphanumeric() {
                let start_byte = chars[i + 1].0;
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].1.is_ascii_alphanumeric() || matches!(chars[j].1, '.' | '_' | '-'))
                    && (j - (i + 1)) < 120
                {
                    j += 1;
                }
                let end_byte = if j < chars.len() {
                    chars[j].0
                } else {
                    text.len()
                };
                let next_ok = j >= chars.len()
                    || matches!(
                        chars[j].1,
                        ' ' | '\t'
                            | '\n'
                            | '\r'
                            | '.'
                            | ','
                            | ';'
                            | ':'
                            | '!'
                            | '?'
                            | ')'
                            | ']'
                            | '}'
                            | '"'
                            | '\''
                            | '`'
                    );
                if next_ok {
                    let raw = text[start_byte..end_byte].trim_end_matches('.');
                    if !raw.is_empty() {
                        let key = raw.to_ascii_lowercase();
                        if seen.insert(key) {
                            out.push(raw.to_string());
                        }
                    }
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Cắt gọn chuỗi an toàn theo biên ký tự UTF-8 và gộp khoảng trắng về 1 dòng.
fn compact_skill_desc(raw: &str, max_chars: usize) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= max_chars {
        return single_line;
    }
    let mut out: String = single_line
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    out.push('…');
    out
}

/// Dựng mục `[KỸ NĂNG CODEX HUB ĐƯỢC CẤP CHO PHIÊN NÀY]` cho Assistant (phân nhóm, bỏ `system` skills Codex).
/// Khi chuyên gia chỉ nạp ≤ 8 skill, in kèm mô tả ngắn trên từng dòng để tránh Web AI bị hút theo skills nội bộ của nền tảng web.
pub fn render_assistant_available_skills(
    skills: &[AssistantSkillEntry],
    allow_skills_describe: bool,
) -> String {
    let mut workspace: Vec<(String, String)> = Vec::new();
    let mut personal: Vec<(String, String)> = Vec::new();
    let mut plugin_or_other: Vec<(String, String)> = Vec::new();

    for sk in skills {
        let name = sk.name.trim();
        if name.is_empty() {
            continue;
        }
        let src = sk.source.trim().to_ascii_lowercase();
        if src == "system" {
            continue;
        }
        let desc = compact_skill_desc(&sk.description, 140);
        match src.as_str() {
            "workspace" | "project" => workspace.push((name.to_string(), desc)),
            "custom" | "user" | "hub" | "personal" | "codex" => {
                personal.push((name.to_string(), desc))
            }
            _ => plugin_or_other.push((name.to_string(), desc)),
        }
    }

    let total_skills = workspace.len() + personal.len() + plugin_or_other.len();
    if total_skills == 0 {
        return String::new();
    }

    let header = if allow_skills_describe {
        "[KỸ NĂNG CODEX HUB ĐƯỢC CẤP CHO PHIÊN NÀY] (khi người dùng hỏi về skills/kỹ năng, luôn liệt kê từ danh sách này — không trộn với kỹ năng nội bộ của nền tảng web; để đọc trọn SKILL.md hãy gọi [[CALL]]{\"name\":\"skills.describe\",\"arguments\":{\"names\":[\"<tên-skill>\"]}}[[/CALL]], không đoán đường dẫn bằng read_file):"
    } else {
        "[KỸ NĂNG CODEX HUB ĐƯỢC CẤP CHO PHIÊN NÀY] (kích hoạt bằng /skills hoặc $tên-skill):"
    };

    let mut lines = vec![header.to_string()];
    if total_skills <= 8 {
        for (group_label, items) in [
            ("Dự án", &workspace),
            ("Cá nhân", &personal),
            ("Hệ thống/Plugin", &plugin_or_other),
        ] {
            for (name, desc) in items {
                if desc.is_empty() {
                    lines.push(format!("- {name} ({group_label})"));
                } else {
                    lines.push(format!("- {name} ({group_label}): {desc}"));
                }
            }
        }
    } else {
        if !workspace.is_empty() {
            let names: Vec<&str> = workspace.iter().map(|(n, _)| n.as_str()).collect();
            lines.push(format!("- Dự án: {}", names.join(", ")));
        }
        if !personal.is_empty() {
            let names: Vec<&str> = personal.iter().map(|(n, _)| n.as_str()).collect();
            lines.push(format!("- Cá nhân: {}", names.join(", ")));
        }
        if !plugin_or_other.is_empty() {
            if plugin_or_other.len() <= 3 {
                let names: Vec<&str> = plugin_or_other.iter().map(|(n, _)| n.as_str()).collect();
                lines.push(format!("- Hệ thống/Plugin: {}", names.join(", ")));
            } else if allow_skills_describe {
                lines.push(format!(
                    "- Hệ thống/Plugin: +{} skill (gọi `skills.describe` với `{{\"list\":1}}` để xem)",
                    plugin_or_other.len()
                ));
            } else {
                lines.push(format!(
                    "- Hệ thống/Plugin: +{} skill",
                    plugin_or_other.len()
                ));
            }
        }
    }
    lines.join("\n")
}

/// Format dòng quyền chạy lệnh theo `approval_mechanism` cho section `Môi trường làm việc:`.
fn format_assistant_permission_line(perm: &NormalizedPermissionContext) -> String {
    match perm.approval_mechanism {
        NormalizedApprovalMechanism::Never => {
            "- Quyền chạy lệnh: Không xin duyệt tự động (chỉ chạy trong phạm vi sandbox)."
                .to_string()
        }
        NormalizedApprovalMechanism::EscalateAutoReview => {
            "- Quyền chạy lệnh: Có thể xin nâng quyền (`require_escalated`) để tự duyệt hoặc hỏi người dùng."
                .to_string()
        }
        NormalizedApprovalMechanism::EscalateUser => {
            "- Quyền chạy lệnh: Có thể xin nâng quyền (`require_escalated`) để người dùng duyệt."
                .to_string()
        }
        NormalizedApprovalMechanism::GranularRequestPermissions => {
            "- Quyền chạy lệnh: Dùng tool `request_permissions` khi bị chặn mạng/thư mục."
                .to_string()
        }
        NormalizedApprovalMechanism::GranularBlocked => {
            "- Quyền chạy lệnh: Đang khóa hộp thoại xin nâng quyền (làm trong phạm vi cho phép)."
                .to_string()
        }
    }
}

/// Bộ biên dịch prompt cách ly hoàn toàn cho luồng Assistant.
pub struct AssistantPromptCompiler;

impl AssistantPromptCompiler {
    pub fn compile(input: &AssistantPromptCompileInput<'_>) -> AssistantPromptCompileResult {
        let req = input.normalized;
        let mut metrics = PromptSectionMetrics::default();
        let has_tool_results = !req.trailing_tool_results.is_empty();
        let has_images = !req.images.is_empty();

        // 1. Structured JSON Output — return sớm, KHÔNG cắt theo max_prompt_chars.
        if req.structured_json_output && !has_tool_results {
            let schema_name = req
                .structured_json_schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("response_schema");
            let strict = req.structured_json_strict.unwrap_or(false);
            let default_schema = serde_json::json!({ "type": "object" });
            let schema = req
                .structured_json_schema
                .as_ref()
                .unwrap_or(&default_schema);

            let mut sections = vec![build_assistant_structured_json_protocol(
                schema_name,
                strict,
                schema,
            )];
            if let Some(u) = req
                .latest_user_instruction
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                metrics.user_request = u.chars().count();
                sections.push(format!("[Yêu cầu]:\n{u}"));
            }
            if has_images {
                sections.push(ASSISTANT_IMAGE_ATTACHMENT_HINT.to_string());
            }
            let final_prompt = sections.join("\n\n").trim().to_string();
            metrics.final_prompt = final_prompt.chars().count();
            return AssistantPromptCompileResult {
                final_prompt,
                document_attachments: Vec::new(),
                fallback_prompt_without_documents: None,
                scenario: AssistantPromptScenario::StructuredJsonOutput,
                metrics,
                has_tool_errors: false,
            };
        }

        // Lọc các tool visible cho Assistant (ẩn *_goal, multi_agent_v1*).
        let visible_tools: Vec<NormalizedTool> = req
            .tools
            .iter()
            .filter(|t| !is_hidden_assistant_tool(t))
            .cloned()
            .collect();
        let has_any_tools = input.has_tool_executor && !visible_tools.is_empty();
        let has_coding_tools = has_any_tools && has_coding_shell_or_patch_tool(&visible_tools);
        let has_apply_patch = has_any_tools && has_named_tool(&visible_tools, "apply_patch");
        let has_read_file = has_any_tools && has_named_tool(&visible_tools, "read_file");
        let has_deferred = input.has_tool_executor && !req.deferred_namespaces.is_empty();
        let allow_tools_describe = input.has_tool_executor && input.allow_tools_describe;
        let allow_skills_describe = input.has_tool_executor && input.allow_skills_describe;

        let user_input_result = req
            .trailing_tool_results
            .iter()
            .find(|r| is_user_input_tool_result(r));
        let perm_recovery_hint = resolve_permission_recovery_hint(
            &req.trailing_tool_results,
            req.permission_context.as_ref(),
        );
        let has_apply_patch_err = req
            .trailing_tool_results
            .iter()
            .any(is_apply_patch_verification_error);
        let has_tool_errors = has_apply_patch_err
            || perm_recovery_hint.is_some()
            || req.trailing_tool_results.iter().any(is_tool_result_error);

        // 2. Cây phân loại 6 Scenario theo đúng thứ tự ưu tiên (KHÔNG có Plan Mode).
        let scenario = if input.is_new_conversation {
            AssistantPromptScenario::FirstHandshake
        } else if user_input_result.is_some() {
            AssistantPromptScenario::UserInputAnswer
        } else if has_tool_results && has_tool_errors {
            AssistantPromptScenario::ToolErrorFeedback
        } else if has_tool_results {
            AssistantPromptScenario::ToolResultContinuation
        } else {
            AssistantPromptScenario::Conversation
        };

        // 3. Chuẩn bị các section.
        let raw_user = req
            .latest_user_instruction
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let user_instruction_text = if input.directives.include_user_instruction {
            raw_user.map(|u| {
                metrics.user_request = u.chars().count();
                match scenario {
                    AssistantPromptScenario::UserInputAnswer
                    | AssistantPromptScenario::ToolErrorFeedback
                    | AssistantPromptScenario::ToolResultContinuation => {
                        format!("Yêu cầu hiện tại:\n{u}")
                    }
                    _ => u.to_string(),
                }
            })
        } else {
            None
        };

        let selected_skills_text = if input.directives.include_selected_skills {
            input
                .selected_skills_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        } else {
            None
        };

        let available_skills_text = if input.directives.include_available_skills {
            let rendered =
                render_assistant_available_skills(&input.available_skills, allow_skills_describe);
            (!rendered.is_empty()).then_some(rendered)
        } else {
            None
        };

        let environment_text = if input.directives.include_environment {
            let env_body = req
                .environment_context
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match (env_body, req.permission_context.as_ref()) {
                (Some(body), Some(perm)) => {
                    let perm_line = format_assistant_permission_line(perm);
                    if body.to_ascii_lowercase().contains("quyền chạy lệnh:") {
                        Some(format!("Môi trường làm việc:\n{body}"))
                    } else {
                        Some(format!("Môi trường làm việc:\n{body}\n{perm_line}"))
                    }
                }
                (Some(body), None) => Some(format!("Môi trường làm việc:\n{body}")),
                (None, Some(perm)) if input.is_new_conversation => Some(format!(
                    "Môi trường làm việc:\n{}",
                    format_assistant_permission_line(perm)
                )),
                _ => None,
            }
        } else {
            None
        };

        let tool_catalog_text = if input.is_new_conversation {
            if input.has_tool_executor {
                let mut rendered = render_assistant_initial_catalog(
                    &req.tools,
                    &req.deferred_namespaces,
                    req.permission_context.as_ref(),
                    allow_tools_describe,
                );
                if allow_skills_describe && !input.available_skills.is_empty() {
                    let skills_desc_line = "- skills.describe(names|query|list): Tra cứu mô tả và đọc trọn nội dung SKILL.md của các kỹ năng Codex Hub được cấp cho phiên này (bắt buộc dùng khi cần đọc SKILL.md, KHÔNG dùng read_file đoán đường dẫn).";
                    if rendered.is_empty() {
                        rendered = format!(
                            "[CÔNG CỤ KHẢ DỤNG] (gọi qua thẻ văn bản [[CALL]] / [[PATCH]] — KHÔNG nằm trong native tools/Connectors trên server web của bạn):\n{skills_desc_line}"
                        );
                    } else {
                        rendered.push('\n');
                        rendered.push_str(skills_desc_line);
                    }
                }
                metrics.tool_declaration = rendered.chars().count();
                (!rendered.is_empty()).then_some(rendered)
            } else {
                None
            }
        } else if let Some(delta) = input.directives.tool_delta.as_ref() {
            let rendered = render_assistant_tool_delta(delta, &req.tools);
            metrics.tool_declaration = rendered.chars().count();
            (!rendered.is_empty()).then_some(rendered)
        } else {
            None
        };

        let developer_rules_text = if input.is_new_conversation {
            let mut combined = Vec::new();
            for s in &req.system_instructions {
                let cleaned = sanitize_codex_boilerplate(s);
                if !cleaned.is_empty() {
                    combined.push(cleaned);
                }
            }
            for rule in &req.developer_instructions {
                let cleaned = sanitize_codex_boilerplate(rule);
                if !cleaned.is_empty() {
                    combined.push(cleaned);
                }
            }
            if !combined.is_empty() {
                let body = combined.join("\n\n");
                metrics.developer_instructions = body.chars().count();
                Some(format!("Hướng dẫn & Ghi nhớ Trợ lý:\n{body}"))
            } else {
                None
            }
        } else {
            None
        };

        let mut document_attachments = Vec::new();
        let mut fallback_prompt_without_documents = None;
        let has_session_search = has_named_tool(&req.tools, "session_search");
        let handoff_summary_opt = req
            .handoff_context_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let prior_history_text = if input.is_new_conversation
            && (!req.prior_history.is_empty() || handoff_summary_opt.is_some())
        {
            let is_fork_handoff = handoff_summary_opt.is_some_and(|s| s.contains("FORKED_FROM"));
            let handoff_banner = if let Some(prev) = input
                .handoff_from_provider
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(format!(
                    "[CHUYỂN TIẾP PHIÊN LÀM VIỆC]\nMình vừa chuyển cuộc trò chuyện này từ `{prev}` sang bạn. Hãy tiếp nối liền mạch ngữ cảnh các lượt trước dưới đây rồi xử lý yêu cầu mới nhất của mình."
                ))
            } else if is_fork_handoff {
                Some(
                    "[NHÁNH HỘI THOẠI MỚI (FORK)]\nCuộc trò chuyện này là nhánh tách ra để làm việc tiếp trên đoạn chat mới. Hãy nắm nhanh bối cảnh bên dưới rồi xử lý yêu cầu mới nhất của mình."
                        .to_string(),
                )
            } else if input.is_recovery_handoff {
                Some(
                    "[KHÔI PHỤC PHIÊN LÀM VIỆC]\nMình vừa mở lại cuộc trò chuyện mới để tiếp nối phiên làm việc đang dở. Hãy nắm lại ngữ cảnh các lượt trước dưới đây rồi xử lý yêu cầu mới nhất của mình."
                        .to_string(),
                )
            } else {
                None
            };
            if has_session_search {
                let (micro_text, raw_chars) = build_assistant_micro_handoff(
                    &req.prior_history,
                    handoff_banner.as_deref(),
                    handoff_summary_opt,
                    req.thread_id.as_deref(),
                );
                metrics.history = raw_chars;
                (!micro_text.trim().is_empty()).then_some(micro_text)
            } else if !req.prior_history.is_empty() {
                let pkg = package_prior_history(
                    &req.prior_history,
                    input.history_attach_threshold_chars,
                    input.supports_document_attachments,
                    input.force_attach_history_as_document,
                    handoff_banner.as_deref(),
                );
                metrics.history = pkg.raw_chars;
                if let Some(doc) = pkg.document_attachment {
                    document_attachments.push(doc);
                }
                fallback_prompt_without_documents = pkg.fallback_text;
                (!pkg.inline_text.trim().is_empty()).then_some(pkg.inline_text)
            } else {
                None
            }
        } else {
            None
        };

        let tool_results_text = if has_tool_results {
            // Với UserInputAnswer, lọc bỏ bản ghi request_user_input để không in trùng 2 lần.
            let results_to_render: Vec<NormalizedToolResult> =
                if scenario == AssistantPromptScenario::UserInputAnswer {
                    req.trailing_tool_results
                        .iter()
                        .filter(|r| !is_user_input_tool_result(r))
                        .cloned()
                        .collect()
                } else {
                    req.trailing_tool_results.clone()
                };
            if !results_to_render.is_empty() {
                let formatted = format_budgeted_assistant_tool_results(
                    &results_to_render,
                    DEFAULT_ASSISTANT_TOOL_RESULTS_BUDGET_CHARS,
                );
                metrics.tool_results = formatted.chars().count();
                Some(formatted)
            } else {
                None
            }
        } else {
            None
        };

        let user_input_answer_section = user_input_result.map(|r| {
            format!(
                "{ASSISTANT_USER_INPUT_HEADER}\n{}",
                format_user_input_answers(&r.output)
            )
        });

        let protocol_text = build_assistant_protocol_for_tools(
            has_coding_tools,
            has_any_tools,
            has_apply_patch,
            has_deferred,
            has_read_file,
        );
        let conv_hint = if has_apply_patch {
            ASSISTANT_CONVERSATION_HINT
        } else if has_any_tools {
            ASSISTANT_CONVERSATION_NO_PATCH_HINT
        } else {
            ASSISTANT_CONVERSATION_TEXT_ONLY_HINT
        };
        let tool_result_header = if has_apply_patch {
            ASSISTANT_TOOL_RESULT_HEADER
        } else {
            ASSISTANT_MCP_TOOL_RESULT_HEADER
        };
        let tool_turn_anchor = if has_apply_patch {
            ASSISTANT_TOOL_TURN_ANCHOR
        } else {
            ASSISTANT_MCP_TOOL_TURN_ANCHOR
        };
        let assistant_batch_depth = input
            .normalized
            .prior_history
            .iter()
            .filter(|t| t.role == NormalizedTurnRole::Assistant)
            .count();

        let task_anchor_text = req
            .task_anchor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let build_body = |history_opt: Option<&str>| -> String {
            let mut parts: Vec<String> = Vec::new();
            let push_opt = |vec: &mut Vec<String>, opt: Option<&str>| {
                if let Some(s) = opt {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        vec.push(trimmed.to_string());
                    }
                }
            };

            match scenario {
                AssistantPromptScenario::FirstHandshake => {
                    let has_handoff_history = history_opt.is_some_and(|h| !h.trim().is_empty());
                    if has_handoff_history {
                        parts.push(protocol_text.clone());
                        push_opt(&mut parts, environment_text.as_deref());
                        push_opt(&mut parts, tool_catalog_text.as_deref());
                        push_opt(&mut parts, developer_rules_text.as_deref());
                        push_opt(&mut parts, available_skills_text.as_deref());
                        push_opt(&mut parts, history_opt);
                        push_opt(&mut parts, task_anchor_text.as_deref());
                        push_opt(&mut parts, selected_skills_text.as_deref());
                        if let Some(u) = user_instruction_text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let bridge_reminder = if input.has_tool_executor
                                && has_coding_tools
                                && has_apply_patch
                            {
                                "\n\n(Gợi ý công cụ Codex Hub: Bạn ĐANG có đầy đủ cầu nối Text-Relay cục bộ (`exec_command`, `apply_patch` qua `[[PATCH]]`, `read_file`, `session_search`, …) hoạt động trực tiếp trên máy mình trong phiên này — không tự kết luận phiên web thiếu công cụ cục bộ. Cứ gửi `[[CALL]]` hoặc `[[PATCH]]` bên trong codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]` để ứng dụng thực thi thật và trả `[[RESULT]]` ngay lượt kế tiếp.)"
                            } else if input.has_tool_executor && has_coding_tools {
                                "\n\n(Gợi ý công cụ Codex Hub: Bạn ĐANG có sẵn `exec_command`, `read_file` và `session_search` hoạt động trực tiếp qua cầu nối Text-Relay trong phiên này — không tự kết luận phiên web thiếu công cụ cục bộ. Cứ gửi `[[CALL]]` bên trong codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]` để ứng dụng thực thi thật và trả `[[RESULT]]` ngay lượt kế tiếp.)"
                            } else if input.has_tool_executor && has_any_tools {
                                "\n\n(Gợi ý công cụ Codex Hub: Bạn ĐANG có sẵn `read_file` và `session_search` hoạt động trực tiếp trong phiên này. Nếu cần đối chiếu mã nguồn hoặc lịch sử gốc trên máy mình trước khi kết luận, hãy gửi `[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"...\"}}[[/CALL]]` bên trong codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]` — ứng dụng sẽ trả nội dung tệp thật trong `[[RESULT]]` ngay lượt kế tiếp.)"
                            } else {
                                ""
                            };
                            parts.push(format!(
                                "[YÊU CẦU MỚI NHẤT CỦA MÌNH — TIẾP NỐI NGAY SAU LƯỢT TRÊN]\n{u}{bridge_reminder}"
                            ));
                        }
                    } else {
                        push_opt(&mut parts, user_instruction_text.as_deref());
                        push_opt(&mut parts, selected_skills_text.as_deref());
                        push_opt(&mut parts, task_anchor_text.as_deref());
                        parts.push(protocol_text.clone());
                        push_opt(&mut parts, environment_text.as_deref());
                        push_opt(&mut parts, tool_catalog_text.as_deref());
                        push_opt(&mut parts, developer_rules_text.as_deref());
                        push_opt(&mut parts, available_skills_text.as_deref());
                    }
                    if tool_results_text.is_some() {
                        if user_instruction_text.is_none() {
                            parts.push(tool_result_header.to_string());
                        }
                        if let Some(hint) = perm_recovery_hint {
                            parts.push(hint.to_string());
                        }
                        push_opt(&mut parts, tool_results_text.as_deref());
                        if user_instruction_text.is_none() {
                            parts.push(
                                "(Lưu ý bàn giao giữa vòng lặp công cụ: Phiên vừa được chuyển tiếp tự động sang đoạn chat/tài khoản mới nên nội dung chi tiết của các tệp đã đọc ở các bước trước đó không còn trong cửa sổ chat này. Khối `[[RESULT]]` phía trên là kết quả lô công cụ vừa chạy xong. Nếu cần dẫn chứng chính xác `file:line` hoặc xem lại kết quả lệnh/MCP nặng đã lưu tạm ở phần bàn giao, hãy chủ động gọi `read_file` đọc lại nhanh thay vì đoán mò. Sau đó tiếp tục xuất `[[CALL]]` / `[[PATCH]]` hoặc báo cáo cuối cùng bên trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]`.)"
                                    .to_string(),
                            );
                        }
                    }
                }
                AssistantPromptScenario::Conversation => {
                    push_opt(&mut parts, user_instruction_text.as_deref());
                    push_opt(&mut parts, selected_skills_text.as_deref());
                    push_opt(&mut parts, task_anchor_text.as_deref());
                    if assistant_batch_depth >= 6 && (assistant_batch_depth - 6) % 4 == 0 {
                        parts.push(format!(
                            "{conv_hint}\n{ASSISTANT_LONG_CONVERSATION_FENCE_REMINDER}"
                        ));
                    } else {
                        parts.push(conv_hint.to_string());
                    }
                    push_opt(&mut parts, available_skills_text.as_deref());
                    push_opt(&mut parts, tool_catalog_text.as_deref());
                    push_opt(&mut parts, environment_text.as_deref());
                }
                AssistantPromptScenario::UserInputAnswer => {
                    push_opt(&mut parts, user_input_answer_section.as_deref());
                    push_opt(&mut parts, environment_text.as_deref());
                    push_opt(&mut parts, available_skills_text.as_deref());
                    push_opt(&mut parts, tool_catalog_text.as_deref());
                    push_opt(&mut parts, tool_results_text.as_deref());
                    push_opt(&mut parts, task_anchor_text.as_deref());
                    push_opt(&mut parts, user_instruction_text.as_deref());
                    push_opt(&mut parts, selected_skills_text.as_deref());
                    parts.push(tool_turn_anchor.to_string());
                }
                AssistantPromptScenario::ToolErrorFeedback => {
                    parts.push(ASSISTANT_TOOL_ERROR_HEADER.to_string());
                    if has_apply_patch_err {
                        parts.push(crate::templates::build_apply_patch_error_recovery_hint(
                            cfg!(windows),
                            has_read_file,
                        ));
                    }
                    if let Some(hint) = perm_recovery_hint {
                        parts.push(hint.to_string());
                    }
                    push_opt(&mut parts, environment_text.as_deref());
                    push_opt(&mut parts, available_skills_text.as_deref());
                    push_opt(&mut parts, tool_catalog_text.as_deref());
                    push_opt(&mut parts, tool_results_text.as_deref());
                    push_opt(&mut parts, task_anchor_text.as_deref());
                    push_opt(&mut parts, user_instruction_text.as_deref());
                    push_opt(&mut parts, selected_skills_text.as_deref());
                    if has_any_tools {
                        parts.push(
                            build_assistant_protocol_sample_anchor(has_apply_patch).to_string(),
                        );
                    }
                    parts.push(tool_turn_anchor.to_string());
                }
                AssistantPromptScenario::ToolResultContinuation => {
                    parts.push(tool_result_header.to_string());
                    push_opt(&mut parts, environment_text.as_deref());
                    push_opt(&mut parts, available_skills_text.as_deref());
                    push_opt(&mut parts, tool_catalog_text.as_deref());
                    push_opt(&mut parts, tool_results_text.as_deref());
                    push_opt(&mut parts, task_anchor_text.as_deref());
                    push_opt(&mut parts, user_instruction_text.as_deref());
                    push_opt(&mut parts, selected_skills_text.as_deref());
                    if has_any_tools
                        && assistant_batch_depth >= 8
                        && (assistant_batch_depth - 8) % 6 == 0
                    {
                        parts.push(
                            build_assistant_protocol_sample_anchor(has_apply_patch).to_string(),
                        );
                    }
                    parts.push(tool_turn_anchor.to_string());
                }
                AssistantPromptScenario::StructuredJsonOutput => {}
            }

            if has_images {
                parts.push(ASSISTANT_IMAGE_ATTACHMENT_HINT.to_string());
            }
            parts.join("\n\n").trim().to_string()
        };

        // 4. Thuật toán cắt ngưỡng 2 bước UTF-8 safe (ưu tiên hy sinh priorHistory trước).
        let mut final_prompt = build_body(prior_history_text.as_deref());
        let max_chars = input.max_prompt_chars;
        if final_prompt.chars().count() > max_chars {
            if let Some(hist) = prior_history_text.as_deref().filter(|s| !s.is_empty()) {
                let hist_len = hist.chars().count();
                let current_len = final_prompt.chars().count();
                let overflow = current_len.saturating_sub(max_chars).saturating_add(140);
                let allowed_history_chars = hist_len.saturating_sub(overflow);
                let trimmed_hist = if allowed_history_chars > 240 {
                    let tail = take_tail_chars(hist, allowed_history_chars);
                    Some(format!("... [Rút gọn lịch sử cũ] ...\n\n{tail}"))
                } else {
                    None
                };
                final_prompt = build_body(trimmed_hist.as_deref());
            }
        }

        let cur_len = final_prompt.chars().count();
        if cur_len > max_chars {
            let head_limit = (20_000usize).min(((max_chars as f64) * 0.3).floor() as usize);
            let tail_limit = max_chars.saturating_sub(head_limit.saturating_add(160));
            let head: String = final_prompt.chars().take(head_limit).collect();
            let tail = take_tail_chars(&final_prompt, tail_limit);
            final_prompt = format!("{head}\n\n... [Rút gọn ngữ cảnh] ...\n\n{tail}");
        }

        metrics.final_prompt = final_prompt.chars().count();

        if let Some(ref mut fallback) = fallback_prompt_without_documents {
            let replaced = prior_history_text
                .as_deref()
                .filter(|h| !h.is_empty() && final_prompt.contains(h))
                .map(|h| final_prompt.replacen(h, fallback, 1))
                .unwrap_or_else(|| format!("{final_prompt}\n\n{fallback}"));
            *fallback = trim_head_tail(&replaced, max_chars, 0.55);
        }

        AssistantPromptCompileResult {
            final_prompt,
            document_attachments,
            fallback_prompt_without_documents,
            scenario,
            metrics,
            has_tool_errors,
        }
    }
}

fn trim_assistant_turn_preserving_tool_note(sanitized: &str, max_chars: usize) -> String {
    if sanitized.chars().count() <= max_chars {
        return sanitized.to_string();
    }
    const MARKER: &str = "\n[Hoạt động kỹ thuật lượt này:";
    if let Some(idx) = sanitized.rfind(MARKER) {
        let prose = &sanitized[..idx];
        let note = &sanitized[idx..];
        let note_chars = note.chars().count();
        if note_chars.saturating_add(200) < max_chars {
            let trimmed_prose = trim_head_tail(prose, max_chars.saturating_sub(note_chars), 0.65);
            return format!("{trimmed_prose}{note}");
        }
    }
    trim_head_tail(sanitized, max_chars, 0.65)
}

fn build_assistant_micro_handoff(
    turns: &[hub_core::NormalizedTurn],
    handoff_banner: Option<&str>,
    handoff_graph_summary: Option<&str>,
    thread_id: Option<&str>,
) -> (String, usize) {
    struct PreparedHandoffEntry {
        label: String,
        body: String,
        is_plain_assistant: bool,
    }

    let mut raw_chars = 0usize;
    let mut first_user_goal: Option<String> = None;
    let mut prepared: Vec<PreparedHandoffEntry> = Vec::with_capacity(turns.len());

    for turn in turns {
        raw_chars = raw_chars.saturating_add(turn.content.chars().count());
        let mut sanitized = sanitize_transcript_protocol_tags(&turn.content);
        if turn.role == NormalizedTurnRole::Tool
            && sanitized.chars().count() > MAX_ASSISTANT_HISTORY_TOOL_OUTPUT_CHARS
        {
            sanitized = trim_head_tail(&sanitized, MAX_ASSISTANT_HISTORY_TOOL_OUTPUT_CHARS, 0.65);
        }
        if first_user_goal.is_none()
            && turn.role == NormalizedTurnRole::User
            && !sanitized.trim().is_empty()
        {
            first_user_goal = Some(trim_head_tail(
                sanitized.trim(),
                MICRO_HANDOFF_GOAL_CHARS,
                0.8,
            ));
        }
        let (label, is_plain_assistant) = match turn.role {
            NormalizedTurnRole::User => ("[User]\n".to_string(), false),
            NormalizedTurnRole::Assistant => {
                if let Some(tn) = &turn.tool_name {
                    (format!("[AssistantToolCall:{tn}]\n"), false)
                } else {
                    ("[Assistant]\n".to_string(), true)
                }
            }
            NormalizedTurnRole::Developer => ("[Note]\n".to_string(), false),
            NormalizedTurnRole::Tool => ("[ToolResult]\n".to_string(), false),
        };
        prepared.push(PreparedHandoffEntry {
            label,
            body: sanitized,
            is_plain_assistant,
        });
    }

    let mut sections = Vec::new();
    if let Some(banner) = handoff_banner.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(banner.to_string());
    }
    if let Some(summary) = handoff_graph_summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(summary.to_string());
    }
    let tid_hint = thread_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|tid| format!("thread_id=\"{tid}\""))
        .unwrap_or_else(|| "thread_id=\"...\"".to_string());
    sections.push(format!(
        "Bộ nhớ sâu (không đính kèm file .txt): Nếu có lượt cũ ghi `[... Đã lược bớt ...]` hoặc cần kiểm chứng lại nhận xét trước với mã nguồn/lịch sử gốc, hãy chủ động gọi `session_search({tid_hint}, query=\"...\")`, `session_search({tid_hint}, file_path=\"...\")`, `session_search({tid_hint}, before_message_id=...)` hoặc `read_file` trước khi kết luận."
    ));

    if let Some(goal) = first_user_goal {
        let show_goal = prepared.len() > MICRO_HANDOFF_TAIL_TURNS || prepared.is_empty();
        if show_goal {
            sections.push(format!("[Mục tiêu mở đầu]\n{goal}"));
        }
    }

    if !prepared.is_empty() {
        let tail_start = prepared.len().saturating_sub(MICRO_HANDOFF_TAIL_TURNS);
        let tail_entries = &prepared[tail_start..];
        let sep_overhead = tail_entries.len().saturating_sub(1) * 2;
        let label_overhead: usize = tail_entries.iter().map(|e| e.label.chars().count()).sum();
        let body_lens: Vec<usize> = tail_entries
            .iter()
            .map(|e| e.body.chars().count())
            .collect();
        let total_tail_chars = sep_overhead
            .saturating_add(label_overhead)
            .saturating_add(body_lens.iter().sum::<usize>());

        let mut rendered_bodies: Vec<String> =
            tail_entries.iter().map(|e| e.body.clone()).collect();
        if total_tail_chars > MICRO_HANDOFF_TAIL_BUDGET_CHARS {
            let max_short_lock_total = MICRO_HANDOFF_TAIL_BUDGET_CHARS / 2;
            let body_budget =
                MICRO_HANDOFF_TAIL_BUDGET_CHARS.saturating_sub(sep_overhead + label_overhead);
            let mut locked = vec![false; tail_entries.len()];
            let mut locked_total = 0usize;
            for (i, &len) in body_lens.iter().enumerate() {
                if len <= MICRO_HANDOFF_SHORT_ENTRY_LOCK_CHARS
                    && locked_total.saturating_add(len) <= max_short_lock_total
                {
                    locked[i] = true;
                    locked_total = locked_total.saturating_add(len);
                }
            }
            let mut remaining_budget = body_budget.saturating_sub(locked_total);
            let long_indices_rev: Vec<usize> = (0..tail_entries.len())
                .rev()
                .filter(|&i| !locked[i])
                .collect();
            let long_count = long_indices_rev.len();
            for (pos, idx) in long_indices_rev.into_iter().enumerate() {
                let remaining_slots = long_count.saturating_sub(pos);
                let cap = if remaining_slots <= 1 {
                    remaining_budget
                } else {
                    (remaining_budget.saturating_mul(65) / 100)
                        .max(remaining_budget / remaining_slots)
                };
                let cur_len = body_lens[idx];
                if cur_len <= cap {
                    remaining_budget = remaining_budget.saturating_sub(cur_len);
                } else {
                    let target = cap.max(180).min(cur_len);
                    rendered_bodies[idx] = if tail_entries[idx].is_plain_assistant {
                        trim_assistant_turn_preserving_tool_note(&tail_entries[idx].body, target)
                    } else {
                        trim_head_tail(&tail_entries[idx].body, target, 0.65)
                    };
                    let used = rendered_bodies[idx].chars().count();
                    remaining_budget = remaining_budget.saturating_sub(used);
                }
            }
        }

        let formatted_tail: Vec<String> = tail_entries
            .iter()
            .zip(rendered_bodies)
            .map(|(e, body)| format!("{}{}", e.label, body))
            .collect();
        sections.push(format!(
            "[Diễn biến gần nhất (Hot Tail)]\n{}",
            formatted_tail.join("\n\n")
        ));
    }

    let combined = sections.join("\n\n");
    let final_text = if combined.chars().count() > MICRO_HANDOFF_MAX_CHARS {
        trim_head_tail(&combined, MICRO_HANDOFF_MAX_CHARS, 0.30)
    } else {
        combined
    };
    (final_text, raw_chars)
}

fn take_tail_chars(text: &str, count: usize) -> String {
    let total = text.chars().count();
    if count >= total {
        return text.to_string();
    }
    text.chars().skip(total.saturating_sub(count)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant_templates::{
        build_assistant_format_retry_prompt, build_assistant_repeated_failed_tool_prompt,
    };
    use hub_core::{
        CollaborationMode, NormalizedCustomTool, NormalizedFunctionTool, NormalizedImageAttachment,
        NormalizedSandboxMode, NormalizedToolIdentity, NormalizedTurn, NormalizedTurnRole,
        ToolResultKind, WebProtocolErrorCode,
    };
    use serde_json::json;

    fn fn_tool(name: &str, desc: &str, params: serde_json::Value) -> NormalizedTool {
        let (ns, short) = match name.split_once('.') {
            Some((n, s)) => (Some(n.to_string()), s.to_string()),
            None => (None, name.to_string()),
        };
        NormalizedTool::Function(NormalizedFunctionTool {
            identity: NormalizedToolIdentity {
                namespace: ns,
                name: short,
                qualified_name: name.to_string(),
            },
            description: desc.to_string(),
            strict: None,
            is_tool_search: name == "tool_search",
            raw_parameters: params,
        })
    }

    fn base_req() -> NormalizedCodexRequest {
        NormalizedCodexRequest {
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("assistant:t-1".into()),
            turn_id: None,
            system_instructions: Vec::new(),
            environment_context: None,
            permission_context: None,
            workspace_cwd: None,
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some("Chào bạn!".into()),
            trailing_tool_results: Vec::new(),
            tools: Vec::new(),
            deferred_namespaces: Vec::new(),
            execution_policy: hub_core::NormalizedExecutionPolicy::default(),
            collaboration_mode: CollaborationMode::Default,
            images: Vec::new(),
            structured_json_output: false,
            structured_json_schema_name: None,
            structured_json_schema_properties: Vec::new(),
            structured_json_schema: None,
            structured_json_strict: None,
            available_skills: Vec::new(),
            selected_skills: Vec::new(),
            task_anchor: None,
            handoff_context_summary: None,
        }
    }

    #[test]
    fn compiles_all_six_assistant_scenarios_and_blocks_plan_mode() {
        // 1. STRUCTURED_JSON_OUTPUT (không cắt trần dù vượt max_prompt_chars)
        let mut s_req = base_req();
        s_req.structured_json_output = true;
        s_req.structured_json_schema_name = Some("extract".into());
        s_req.structured_json_strict = Some(true);
        s_req.structured_json_schema = Some(json!({
            "type": "object",
            "required": ["ok"],
            "properties": { "ok": { "type": "boolean" } }
        }));
        s_req.latest_user_instruction = Some("x".repeat(400));
        let mut s_in = AssistantPromptCompileInput::new(&s_req, true);
        s_in.max_prompt_chars = 100;
        let s_out = AssistantPromptCompiler::compile(&s_in);
        assert_eq!(
            s_out.scenario,
            AssistantPromptScenario::StructuredJsonOutput
        );
        assert!(s_out.final_prompt.contains("strict=true"));
        assert!(s_out.final_prompt.contains("\"required\":[\"ok\"]"));
        assert!(s_out.final_prompt.contains(&"x".repeat(400)));

        // 2. FIRST_HANDSHAKE (User-first + lọc hidden tools + cắt exec_command theo permissionContext)
        let mut f_req = base_req();
        f_req.latest_user_instruction = Some("duyệt plan và triển khai kế hoạch ngay".into());
        f_req.collaboration_mode = CollaborationMode::Plan;
        f_req.environment_context = Some("- Thư mục làm việc (cwd): /demo".into());
        f_req.developer_instructions = vec!["Ưu tiên ngắn gọn.".into()];
        f_req.permission_context = Some(NormalizedPermissionContext {
            sandbox_mode: NormalizedSandboxMode::WorkspaceWrite,
            approval_mechanism: NormalizedApprovalMechanism::Never,
            protected_read_only_subpaths: Vec::new(),
            has_request_permissions_tool: false,
        });
        f_req.tools = vec![
            fn_tool(
                "exec_command",
                "Run shell",
                json!({
                    "type": "object",
                    "required": ["cmd"],
                    "properties": {
                        "cmd": { "type": "string" },
                        "workdir": { "type": "string" },
                        "sandbox_permissions": { "type": "string" },
                        "justification": { "type": "string" }
                    }
                }),
            ),
            NormalizedTool::Custom(NormalizedCustomTool {
                identity: NormalizedToolIdentity {
                    namespace: None,
                    name: "apply_patch".into(),
                    qualified_name: "apply_patch".into(),
                },
                description: "Patch file".into(),
                format: None,
            }),
            fn_tool("get_goal", "hidden", json!({})),
            fn_tool("multi_agent_v1.spawn", "hidden", json!({})),
            fn_tool("extra_helper", "Extra description", json!({})),
        ];
        f_req.deferred_namespaces = vec![
            "mcp__assistant_telegram: telegram tools".into(),
            "multi_agent_v1: hidden".into(),
        ];
        let mut f_in = AssistantPromptCompileInput::new(&f_req, true);
        f_in.available_skills = vec![AssistantSkillEntry {
            name: "my-skill".into(),
            description: "desc".into(),
            source: "hub".into(),
        }];
        let f_out = AssistantPromptCompiler::compile(&f_in);
        assert_eq!(f_out.scenario, AssistantPromptScenario::FirstHandshake);
        assert!(f_out
            .final_prompt
            .starts_with("duyệt plan và triển khai kế hoạch ngay"));
        assert!(!f_out.final_prompt.contains("PLAN MODE"));
        assert!(!f_out.final_prompt.contains("KẾ HOẠCH ĐÃ ĐƯỢC DUYỆT"));
        assert!(f_out.final_prompt.contains("Hướng dẫn & Ghi nhớ Trợ lý:"));
        assert!(!f_out.final_prompt.contains("get_goal"));
        assert!(!f_out.final_prompt.contains("multi_agent_v1"));
        assert!(!f_out.final_prompt.contains("sandbox_permissions"));
        assert!(f_out.final_prompt.contains(
            "Công cụ phụ (gọi tools.describe({\"names\":[...]}) nếu cần schema): extra_helper"
        ));
        assert!(f_out.final_prompt.contains("skills.describe"));
        assert!(f_out
            .final_prompt
            .contains("mcp__assistant_telegram (telegram_send_file, telegram_send_photo, telegram_propose_mcp_server)"));

        // Kiểm tra khi có exec_command nhưng KHÔNG có apply_patch -> không in ví dụ apply_patch.
        let mut no_patch_req = f_req.clone();
        no_patch_req
            .tools
            .retain(|t| t.identity().qualified_name != "apply_patch");
        let no_patch_out = AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(
            &no_patch_req,
            true,
        ));
        assert!(!no_patch_out.final_prompt.contains("apply_patch"));
        assert!(no_patch_out.final_prompt.contains("tool_search"));

        // 3. CONVERSATION (không rò rỉ Plan Mode ngay cả khi text có "duyệt plan")
        let mut c_in = AssistantPromptCompileInput::new(&f_req, false);
        c_in.directives.include_environment = false;
        c_in.directives.include_available_skills = false;
        let c_out = AssistantPromptCompiler::compile(&c_in);
        assert_eq!(c_out.scenario, AssistantPromptScenario::Conversation);
        assert!(!c_out.final_prompt.contains("Môi trường làm việc:"));
        assert!(!c_out.final_prompt.contains("KẾ HOẠCH ĐÃ ĐƯỢC DUYỆT"));

        // 4. USER_INPUT_ANSWER (không in trùng kết quả request_user_input)
        let mut u_req = base_req();
        u_req.tools = f_req.tools.clone();
        u_req.trailing_tool_results = vec![NormalizedToolResult {
            call_id: "call_request_user_input_1".into(),
            tool_name: Some("request_user_input".into()),
            call_summary: None,
            kind: ToolResultKind::Function,
            output: r#"{"answers":{"choice":{"answers":["Phương án A"]}}}"#.into(),
        }];
        let u_out =
            AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&u_req, false));
        assert_eq!(u_out.scenario, AssistantPromptScenario::UserInputAnswer);
        assert!(u_out
            .final_prompt
            .contains("Phản hồi mình vừa chọn/nhập qua Telegram:"));
        assert!(u_out.final_prompt.contains("Phương án A"));
        assert!(!u_out.final_prompt.contains("[[RESULT"));

        // 5. TOOL_RESULT_CONTINUATION (exit code 1 output rỗng KHÔNG bị coi là lỗi)
        let mut r_req = base_req();
        r_req.tools = f_req.tools.clone();
        r_req.trailing_tool_results = vec![NormalizedToolResult {
            call_id: "c1".into(),
            tool_name: Some("exec_command".into()),
            call_summary: Some("diff a b".into()),
            kind: ToolResultKind::Function,
            output: "Process exited with code 1\nOutput:\n   ".into(),
        }];
        let r_out =
            AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&r_req, false));
        assert_eq!(
            r_out.scenario,
            AssistantPromptScenario::ToolResultContinuation
        );
        assert!(!r_out.has_tool_errors);
        assert!(r_out.final_prompt.contains("[[RESULT id=\"c1\""));

        // 6. TOOL_ERROR_FEEDBACK (kèm permission hint)
        let mut e_req = base_req();
        e_req.tools = f_req.tools.clone();
        e_req.permission_context = Some(NormalizedPermissionContext {
            sandbox_mode: NormalizedSandboxMode::WorkspaceWrite,
            approval_mechanism: NormalizedApprovalMechanism::EscalateUser,
            protected_read_only_subpaths: Vec::new(),
            has_request_permissions_tool: false,
        });
        e_req.trailing_tool_results = vec![NormalizedToolResult {
            call_id: "c2".into(),
            tool_name: Some("exec_command".into()),
            call_summary: Some("curl x".into()),
            kind: ToolResultKind::Function,
            output: "Process exited with code 1\nOutput:\nOperation not permitted".into(),
        }];
        e_req.images.push(NormalizedImageAttachment {
            name: "a.png".into(),
            mime_type: "image/png".into(),
            data_url: "data:image/png;base64,AAAA".into(),
            detail: None,
        });
        let e_out =
            AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&e_req, false));
        assert_eq!(e_out.scenario, AssistantPromptScenario::ToolErrorFeedback);
        assert!(e_out.has_tool_errors);
        assert!(e_out.final_prompt.contains("require_escalated"));
        assert!(e_out.final_prompt.contains(ASSISTANT_IMAGE_ATTACHMENT_HINT));
    }

    #[test]
    fn trims_history_first_then_head_tail_safely_on_vietnamese_emoji() {
        let mut req = base_req();
        req.latest_user_instruction = Some("Tóm tắt giúp mình 😀".into());
        req.prior_history = (0..30)
            .map(|i| NormalizedTurn {
                id: None,
                role: if i % 2 == 0 {
                    NormalizedTurnRole::User
                } else {
                    NormalizedTurnRole::Assistant
                },
                content: format!(
                    "Dòng lịch sử số {i} tiếng Việt có dấu 🚀 {}",
                    "ă".repeat(120)
                ),
                is_user_text: i % 2 == 0,
                call_id: None,
                tool_name: None,
            })
            .collect();
        let mut input = AssistantPromptCompileInput::new(&req, true);
        input.max_prompt_chars = 2_400;
        let out = AssistantPromptCompiler::compile(&input);
        assert!(out.final_prompt.chars().count() <= 2_400);
        assert!(out.final_prompt.contains("Tóm tắt giúp mình 😀"));
    }

    #[test]
    fn renders_tool_delta_schema_fix_and_retry_prompts() {
        let exec = fn_tool(
            "exec_command",
            "Run shell",
            json!({
                "type": "object",
                "required": ["cmd"],
                "properties": { "cmd": { "type": "string" } }
            }),
        );
        let delta = AssistantToolDelta {
            added_tools: vec![exec.clone()],
            removed_tool_names: vec!["old_tool".into()],
            added_deferred_namespaces: vec!["mcp__agent_desktop: desktop".into()],
            failed_tool_name: Some("exec_command".into()),
            failed_error_code: Some("INVALID_ARGS".into()),
            failed_error_message: Some("Thiếu cmd".into()),
            ..Default::default()
        };
        let rendered = render_assistant_tool_delta(&delta, &[exec]);
        assert!(rendered.contains("[TOOL SCHEMA FIX: INVALID_ARGS]"));
        assert!(rendered.contains("Thiếu cmd"));
        assert!(rendered.contains("+ exec_command(cmd:string)"));
        assert!(rendered.contains("- Đã gỡ: old_tool"));
        assert!(rendered.contains("```json"));

        let retry0 = build_assistant_format_retry_prompt(
            WebProtocolErrorCode::CannedRefusal,
            "refused",
            0,
            None,
            None,
            true,
        );
        assert!(retry0.contains("[[CALL]]"));
        let retry1 = build_assistant_format_retry_prompt(
            WebProtocolErrorCode::CannedRefusal,
            "refused",
            1,
            None,
            None,
            true,
        );
        assert!(retry1.contains("Mình chỉ cần bạn phân tích"));

        let schema = json!({"type": "object", "required": ["title"]});
        let retry_json = build_assistant_format_retry_prompt(
            WebProtocolErrorCode::InvalidJsonSchemaOutput,
            "missing title",
            0,
            None,
            Some(("title_schema", &schema)),
            true,
        );
        assert!(retry_json.contains("title_schema"));
        assert!(retry_json.contains("\"required\":[\"title\"]"));

        let nudge =
            build_assistant_repeated_failed_tool_prompt("exec_command", Some("exit 1\nboom"));
        assert!(nudge.contains("`exec_command`"));
        assert!(nudge.contains("Lỗi trước: `exit 1 boom`"));
    }

    #[test]
    fn extracts_dollar_and_slash_skill_mentions() {
        let got = extract_explicit_skill_mentions_assistant(
            "Dùng $daily-podcast và /agent-desktop. Rồi gọi lại $DAILY-PODCAST!",
        );
        assert_eq!(got, vec!["daily-podcast", "agent-desktop"]);
    }

    #[test]
    fn groups_workspace_under_project_and_codex_under_personal() {
        let rendered = render_assistant_available_skills(
            &[
                AssistantSkillEntry {
                    name: "agy".into(),
                    description: "ws".into(),
                    source: "workspace".into(),
                },
                AssistantSkillEntry {
                    name: "hub-skill".into(),
                    description: "hub".into(),
                    source: "hub".into(),
                },
                AssistantSkillEntry {
                    name: "custom-skill".into(),
                    description: "custom".into(),
                    source: "custom".into(),
                },
                AssistantSkillEntry {
                    name: "gemini-image".into(),
                    description: "codex".into(),
                    source: "codex".into(),
                },
                AssistantSkillEntry {
                    name: "openai-docs".into(),
                    description: "sys".into(),
                    source: "system".into(),
                },
            ],
            true,
        );
        assert!(rendered.contains("[KỸ NĂNG CODEX HUB ĐƯỢC CẤP CHO PHIÊN NÀY]"));
        assert!(rendered.contains("- agy (Dự án): ws"));
        assert!(rendered.contains("- hub-skill (Cá nhân): hub"));
        assert!(rendered.contains("- custom-skill (Cá nhân): custom"));
        assert!(rendered.contains("- gemini-image (Cá nhân): codex"));
        assert!(!rendered.contains("openai-docs"));

        // Khi > 8 skill -> giữ định dạng rút gọn `+N skill`.
        let many: Vec<AssistantSkillEntry> = (0..10)
            .map(|i| AssistantSkillEntry {
                name: format!("plugin-skill-{i}"),
                description: format!("Mô tả {i}"),
                source: "builtin".into(),
            })
            .collect();
        let compact = render_assistant_available_skills(&many, true);
        assert!(compact.contains("- Hệ thống/Plugin: +10 skill"));
    }

    #[test]
    fn cron_safe_mode_with_read_file_explains_local_file_access() {
        let mut req = base_req();
        req.latest_user_instruction = Some("Đọc logs.txt và tóm tắt.".into());
        req.tools = vec![
            fn_tool(
                "read_file",
                "Đọc tệp văn bản",
                json!({ "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } }),
            ),
            fn_tool(
                "memory_manage",
                "Tìm kiếm bộ nhớ",
                json!({ "type": "object", "required": ["action"], "properties": { "action": { "type": "string" } } }),
            ),
        ];
        let out = AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&req, true));
        assert!(out
            .final_prompt
            .contains("có sẵn `read_file` để đọc tệp văn bản trên máy"));
        assert!(!out.final_prompt.contains("exec_command"));
    }

    #[test]
    fn packages_prior_history_inline_or_txt_attachment_and_skips_when_continuing() {
        let short_turns = vec![
            NormalizedTurn {
                id: Some("1".into()),
                role: NormalizedTurnRole::User,
                content: "Mình đang viết app Rust.".into(),
                tool_name: None,
                call_id: None,
                is_user_text: true,
            },
            NormalizedTurn {
                id: Some("2".into()),
                role: NormalizedTurnRole::Assistant,
                content: "Tuyệt vời, mình sẽ hỗ trợ bạn về Rust.".into(),
                tool_name: None,
                call_id: None,
                is_user_text: false,
            },
        ];
        let mut req_short = base_req();
        req_short.prior_history = short_turns;
        req_short.latest_user_instruction = Some("Nên dùng tokio không?".into());

        // Ngắn + recovery -> nhúng inline có banner, không tạo .txt.
        let mut in_short = AssistantPromptCompileInput::new(&req_short, true);
        in_short.is_recovery_handoff = true;
        let out_short = AssistantPromptCompiler::compile(&in_short);
        assert!(out_short.document_attachments.is_empty());
        assert!(out_short.fallback_prompt_without_documents.is_none());
        assert!(out_short
            .final_prompt
            .contains("[KHÔI PHỤC PHIÊN LÀM VIỆC]"));
        assert!(out_short
            .final_prompt
            .contains("Tuyệt vời, mình sẽ hỗ trợ bạn về Rust."));

        // Đang tiếp nối chat cũ (is_new_conversation=false) -> bỏ qua prior_history.
        let out_cont =
            AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&req_short, false));
        assert!(out_cont.document_attachments.is_empty());
        assert!(!out_cont
            .final_prompt
            .contains("Tuyệt vời, mình sẽ hỗ trợ bạn về Rust."));

        // Lịch sử dài (> 16_000 chars) + hỗ trợ .txt -> đính kèm conversation-history.txt.
        let mut req_long = base_req();
        req_long.latest_user_instruction = Some("Tổng hợp lại giúp mình".into());
        req_long.prior_history = (0..25)
            .map(|i| NormalizedTurn {
                id: Some(i.to_string()),
                role: if i % 2 == 0 {
                    NormalizedTurnRole::User
                } else {
                    NormalizedTurnRole::Assistant
                },
                content: format!("Lượt {i}: {}", "nội dung dài ".repeat(70)),
                tool_name: None,
                call_id: None,
                is_user_text: i % 2 == 0,
            })
            .collect();

        let mut in_long_txt = AssistantPromptCompileInput::new(&req_long, true);
        in_long_txt.supports_document_attachments = true;
        in_long_txt.is_recovery_handoff = true;
        let out_long_txt = AssistantPromptCompiler::compile(&in_long_txt);
        assert_eq!(out_long_txt.document_attachments.len(), 1);
        assert_eq!(
            out_long_txt.document_attachments[0].name,
            "conversation-history.txt"
        );
        assert!(out_long_txt
            .final_prompt
            .contains("[KHÔI PHỤC PHIÊN LÀM VIỆC]"));
        assert!(out_long_txt.fallback_prompt_without_documents.is_some());

        // Lịch sử dài + không hỗ trợ .txt -> không tạo file giả, rút gọn inline.
        let mut in_long_inline = AssistantPromptCompileInput::new(&req_long, true);
        in_long_inline.supports_document_attachments = false;
        in_long_inline.handoff_from_provider = Some("gemini".into());
        let out_long_inline = AssistantPromptCompiler::compile(&in_long_inline);
        assert!(out_long_inline.document_attachments.is_empty());
        assert!(out_long_inline.fallback_prompt_without_documents.is_none());
        assert!(out_long_inline
            .final_prompt
            .contains("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]"));
    }

    #[test]
    fn water_filling_budgets_eight_large_read_files_and_keeps_short_results() {
        let mut req = base_req();
        req.tools.push(fn_tool(
            "read_file",
            "Read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ));
        req.trailing_tool_results = (0..8)
            .map(|i| NormalizedToolResult {
                call_id: format!("c{i}"),
                tool_name: Some("read_file".into()),
                call_summary: Some(format!("src/file_{i}.m")),
                kind: ToolResultKind::Function,
                output: if i == 0 {
                    "SHORT_OK_CONTENT".into()
                } else {
                    format!("HEAD_{i}_{}_TAIL_{i}", "x".repeat(8_000))
                },
            })
            .collect();
        req.task_anchor = Some("[MỤC TIÊU ĐANG LÀM]\nĐọc 8 file và tóm tắt.".into());

        let compiled =
            AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&req, false));
        assert!(compiled.final_prompt.chars().count() < 27_500);
        for i in 0..8 {
            assert!(compiled
                .final_prompt
                .contains(&format!("[[RESULT id=\"c{i}\"")));
        }
        assert!(compiled.final_prompt.contains("SHORT_OK_CONTENT"));
        assert!(compiled.final_prompt.contains("start_line"));
        assert!(compiled.final_prompt.contains("[MỤC TIÊU ĐANG LÀM]"));
    }

    #[test]
    fn injects_task_anchor_into_conversation_and_error_turns() {
        let mut req = base_req();
        req.task_anchor = Some("[MỤC TIÊU ĐANG LÀM]\nHoàn thành refactor UI.".into());
        let conv = AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&req, false));
        assert!(conv.final_prompt.contains("[MỤC TIÊU ĐANG LÀM]"));

        req.tools.push(fn_tool(
            "exec_command",
            "Run shell",
            json!({"type": "object", "properties": {"cmd": {"type": "string"}}}),
        ));
        req.trailing_tool_results.push(NormalizedToolResult {
            call_id: "e1".into(),
            tool_name: Some("exec_command".into()),
            call_summary: Some("cargo test".into()),
            kind: ToolResultKind::Function,
            output: "Process exited with code 1\nOutput:\ncompile error".into(),
        });
        let err = AssistantPromptCompiler::compile(&AssistantPromptCompileInput::new(&req, false));
        assert_eq!(err.scenario, AssistantPromptScenario::ToolErrorFeedback);
        assert!(err.final_prompt.contains("[MỤC TIÊU ĐANG LÀM]"));
    }

    #[test]
    fn micro_handoff_with_session_search_skips_txt_attachment_and_keeps_hot_tail() {
        let mut req = base_req();
        req.tools.push(fn_tool(
            "session_search",
            "Search session history",
            json!({"type": "object", "properties": {"query": {"type": "string"}}}),
        ));
        req.handoff_context_summary = Some(
            "[CHỈ MỤC ĐỒ THỊ HỘI THOẠI]\n- Thread: `assistant:child_1` (30 tin nhắn đã lưu)\n- Phả hệ (FORKED_FROM): tách từ `assistant:parent_1` @ msg #12 từ `chatgpt/auto`\n- File đã sửa: `crates/hub-turn-engine/src/engine.rs`"
                .into(),
        );
        req.prior_history = (0..30)
            .map(|i| NormalizedTurn {
                id: Some((i + 1).to_string()),
                role: if i % 2 == 0 {
                    NormalizedTurnRole::User
                } else {
                    NormalizedTurnRole::Assistant
                },
                content: if i == 0 {
                    "MỤC TIÊU ĐẦU TIÊN: Tối ưu handoff 2 tầng".into()
                } else {
                    format!("Lượt {i}: {}", "dữ liệu lịch sử dài ".repeat(65))
                },
                tool_name: None,
                call_id: None,
                is_user_text: i % 2 == 0,
            })
            .collect();
        req.latest_user_instruction = Some("Tiếp tục phân tích lỗi giúp mình".into());

        let mut input = AssistantPromptCompileInput::new(&req, true);
        input.supports_document_attachments = true;
        input.handoff_from_provider = Some("chatgpt".into());
        let out = AssistantPromptCompiler::compile(&input);

        assert!(out.document_attachments.is_empty());
        assert!(out.fallback_prompt_without_documents.is_none());
        assert!(out.final_prompt.contains("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]"));
        assert!(out.final_prompt.contains("session_search"));
        assert!(out.final_prompt.contains("MỤC TIÊU ĐẦU TIÊN"));
        assert!(out.final_prompt.contains("Lượt 29"));
        assert!(out.final_prompt.contains("FORKED_FROM"));
        assert!(out.final_prompt.chars().count() < 18_500);
    }

    #[test]
    fn handoff_water_filling_preserves_long_turn1_review_even_after_short_turn2_followup() {
        let mut req = base_req();
        req.tools.push(fn_tool(
            "session_search",
            "Search session history",
            json!({"type": "object", "properties": {"query": {"type": "string"}}}),
        ));
        req.tools.push(fn_tool(
            "read_file",
            "Read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ));
        let long_review = format!(
            "1. **Logic reset lặp.** {}\n\
             2. **TEMP_CORE_M2 — Lỗi parse ngày.** {}\n\
             3. **TEMP_CORE_M3 — Nhiễu OCR phần trăm.** {}\n\
             4. **TEMP_CORE_M4 — Thiếu guard comment.** {}",
            "chi tiết mục một rất cụ thể ".repeat(35),
            "chi tiết mục hai rất cụ thể ".repeat(35),
            "chi tiết mục ba rất cụ thể ".repeat(35),
            "chi tiết mục bốn rất cụ thể ".repeat(35),
        );
        assert!(long_review.chars().count() > 3_800);
        req.prior_history = vec![
            NormalizedTurn {
                id: Some("1".into()),
                role: NormalizedTurnRole::User,
                content: "Đọc 2 file AQQuotaEngine.m và AQUsageOCRParser.m giúp mình".into(),
                tool_name: None,
                call_id: None,
                is_user_text: true,
            },
            NormalizedTurn {
                id: Some("2".into()),
                role: NormalizedTurnRole::Assistant,
                content: long_review.clone(),
                tool_name: None,
                call_id: None,
                is_user_text: false,
            },
            NormalizedTurn {
                id: Some("3".into()),
                role: NormalizedTurnRole::User,
                content: "Mục nào dễ sai lệch nhất khi OCR bị nhiễu?".into(),
                tool_name: None,
                call_id: None,
                is_user_text: true,
            },
            NormalizedTurn {
                id: Some("4".into()),
                role: NormalizedTurnRole::Assistant,
                content: "Mục 3 (TEMP_CORE_M3) dễ gây sai lệch nhất khi `1O0%` bị hiểu thành `0%`."
                    .repeat(6),
                tool_name: None,
                call_id: None,
                is_user_text: false,
            },
        ];
        req.latest_user_instruction = Some(
            "Đánh giá lại 4 mục trên có đúng code thực tế không? Tự đọc lại file nếu cần.".into(),
        );

        let mut input = AssistantPromptCompileInput::new(&req, true);
        input.handoff_from_provider = Some("claude".into());
        let out = AssistantPromptCompiler::compile(&input);

        assert!(out.final_prompt.contains(&long_review));
        assert!(!out.final_prompt.contains("ký tự ở giữa"));
        let followup_pos = out
            .final_prompt
            .find("[YÊU CẦU MỚI NHẤT CỦA MÌNH — TIẾP NỐI NGAY SAU LƯỢT TRÊN]")
            .expect("missing followup marker");
        let bridge_pos = out
            .final_prompt
            .find("(Gợi ý công cụ Codex Hub:")
            .expect("missing bridge reminder");
        assert!(followup_pos < bridge_pos);
    }

    #[test]
    fn handoff_with_full_coding_tools_reminds_exec_and_apply_patch_relay() {
        let mut req = base_req();
        req.tools.push(fn_tool(
            "exec_command",
            "Run shell command",
            json!({"type": "object", "properties": {"cmd": {"type": "string"}}}),
        ));
        req.tools.push(fn_tool(
            "apply_patch",
            "Patch files",
            json!({"type": "object", "properties": {"patch": {"type": "string"}}}),
        ));
        req.tools.push(fn_tool(
            "read_file",
            "Read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ));
        req.prior_history = vec![NormalizedTurn {
            id: Some("1".into()),
            role: NormalizedTurnRole::User,
            content: "Tạo chuỗi file HTML".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        }];
        req.latest_user_instruction = Some("Làm tiếp 4 file còn lại.".into());
        req.handoff_context_summary = Some("FORKED_FROM desk_origin".into());

        let input = AssistantPromptCompileInput::new(&req, true);
        let out = AssistantPromptCompiler::compile(&input);

        assert!(out.final_prompt.contains("(Gợi ý công cụ Codex Hub:"));
        assert!(out.final_prompt.contains("`exec_command`"));
        assert!(out.final_prompt.contains("`apply_patch` qua `[[PATCH]]`"));
        assert!(out
            .final_prompt
            .contains("không tự kết luận phiên web thiếu công cụ cục bộ"));
    }

    #[test]
    fn handoff_preserves_full_last_assistant_review_and_places_followup_question_after_history() {
        let mut req = base_req();
        req.tools.push(fn_tool(
            "session_search",
            "Search session history",
            json!({"type": "object", "properties": {"query": {"type": "string"}}}),
        ));
        req.tools.push(fn_tool(
            "read_file",
            "Read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ));
        let mut turns: Vec<NormalizedTurn> = (0..8)
            .map(|i| NormalizedTurn {
                id: Some((i + 1).to_string()),
                role: if i % 2 == 0 {
                    NormalizedTurnRole::User
                } else {
                    NormalizedTurnRole::Assistant
                },
                content: format!("Lịch sử cũ lượt {i}: {}", "nội dung phụ ".repeat(40)),
                tool_name: None,
                call_id: None,
                is_user_text: i % 2 == 0,
            })
            .collect();
        turns.push(NormalizedTurn {
            id: Some("9".into()),
            role: NormalizedTurnRole::User,
            content: "Review giúp mình file src/ScreenRecorderService.m nhé".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        });
        let full_review = format!(
            "1. **Timer phiên cũ có thể phá phiên mới.** {}\n\
             2. **Thread safety khi dừng ghi hình.** {}\n\
             3. **Rò rỉ file tạm khi crash.** {}\n\
             4. **Kết luận ưu tiên sửa.** {}\n\
             [Hoạt động kỹ thuật lượt này: tools: read_file(src/ScreenRecorderService.m) ×3]",
            "chi tiết mục một ".repeat(65),
            "chi tiết mục hai ".repeat(65),
            "chi tiết mục ba ".repeat(65),
            "chốt kế hoạch sửa mục một đến ba ngay".repeat(10),
        );
        assert!(full_review.chars().count() > 3_500);
        turns.push(NormalizedTurn {
            id: Some("10".into()),
            role: NormalizedTurnRole::Assistant,
            content: full_review.clone(),
            tool_name: None,
            call_id: None,
            is_user_text: false,
        });
        req.prior_history = turns;
        req.latest_user_instruction = Some("đánh giá lại nhận xét trên có đúng không?".into());

        let mut input = AssistantPromptCompileInput::new(&req, true);
        input.handoff_from_provider = Some("claude".into());
        let out = AssistantPromptCompiler::compile(&input);

        assert!(out.final_prompt.contains(&full_review));
        assert!(out.final_prompt.contains("Trợ lý cục bộ (Codex Hub)"));
        assert!(!out.final_prompt.contains("Trợ lý cục bộ (Telegram)"));

        let handoff_pos = out
            .final_prompt
            .find("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]")
            .expect("missing handoff banner");
        let section4_pos = out
            .final_prompt
            .find("4. **Kết luận ưu tiên sửa.**")
            .expect("missing section 4");
        let followup_marker =
            "[YÊU CẦU MỚI NHẤT CỦA MÌNH — TIẾP NỐI NGAY SAU LƯỢT TRÊN]\nđánh giá lại nhận xét trên có đúng không?";
        let followup_pos = out
            .final_prompt
            .find(followup_marker)
            .expect("missing trailing user question");
        assert!(handoff_pos < section4_pos);
        assert!(section4_pos < followup_pos);
    }

    #[test]
    fn trim_assistant_turn_keeps_tool_note_at_tail() {
        let content = format!(
            "PHAN_DAU_OK {}\nPHAN_KET_LUAN_OK\n[Hoạt động kỹ thuật lượt này: tools: read_file(src/a.m) ×2]",
            "x".repeat(2_000)
        );
        let trimmed = trim_assistant_turn_preserving_tool_note(&content, 600);
        assert!(trimmed.contains("PHAN_DAU_OK"));
        assert!(trimmed.contains("PHAN_KET_LUAN_OK"));
        assert!(trimmed.contains("[Hoạt động kỹ thuật lượt này: tools: read_file(src/a.m) ×2]"));
        assert!(trimmed.chars().count() <= 600);
    }

    #[test]
    fn injects_protocol_sample_anchor_on_error_and_deep_tool_loops() {
        let make_req = |depth: usize, is_err: bool| -> NormalizedCodexRequest {
            let mut req = base_req();
            req.tools
                .push(fn_tool("read_file", "Read file", json!({"type": "object"})));
            req.tools.push(fn_tool(
                "apply_patch",
                "Patch file",
                json!({"type": "object"}),
            ));
            for i in 0..depth {
                req.prior_history.push(NormalizedTurn {
                    id: Some(format!("a-{i}")),
                    role: NormalizedTurnRole::Assistant,
                    content: format!("step {i}"),
                    tool_name: None,
                    call_id: None,
                    is_user_text: false,
                });
            }
            req.trailing_tool_results.push(NormalizedToolResult {
                call_id: "c1".into(),
                tool_name: Some("read_file".into()),
                call_summary: None,
                kind: hub_core::ToolResultKind::Function,
                output: if is_err {
                    "Error: file not found".into()
                } else {
                    "ok".into()
                },
            });
            req
        };

        // Lượt nông bình thường (depth = 2) -> không bơm micro-anchor để tiết kiệm token.
        let shallow_req = make_req(2, false);
        let shallow_in = AssistantPromptCompileInput::new(&shallow_req, false);
        let shallow_out = AssistantPromptCompiler::compile(&shallow_in);
        assert!(!shallow_out
            .final_prompt
            .contains("[Nhắc nhanh cú pháp trong lượt dài]"));

        // Lượt lỗi tool -> luôn bơm micro-anchor kèm hub_help.
        let err_req = make_req(1, true);
        let err_in = AssistantPromptCompileInput::new(&err_req, false);
        let err_out = AssistantPromptCompiler::compile(&err_in);
        assert!(err_out
            .final_prompt
            .contains("[Nhắc nhanh cú pháp trong lượt dài]"));
        assert!(err_out.final_prompt.contains("hub_help"));
        assert!(err_out.final_prompt.contains("[[PATCH]]"));

        // Lượt sâu depth = 8 -> bơm micro-anchor.
        let deep_req = make_req(8, false);
        let deep_in = AssistantPromptCompileInput::new(&deep_req, false);
        let deep_out = AssistantPromptCompiler::compile(&deep_in);
        assert!(deep_out
            .final_prompt
            .contains("[Nhắc nhanh cú pháp trong lượt dài]"));
        assert!(deep_out.final_prompt.contains("hub_help"));
    }

    #[test]
    fn injects_fence_reminder_in_long_conversation_turns() {
        let make_conv_req = |depth: usize| -> NormalizedCodexRequest {
            let mut req = base_req();
            req.tools
                .push(fn_tool("read_file", "Read file", json!({"type": "object"})));
            for i in 0..depth {
                req.prior_history.push(NormalizedTurn {
                    id: Some(format!("a-{i}")),
                    role: NormalizedTurnRole::Assistant,
                    content: format!("reply {i}"),
                    tool_name: None,
                    call_id: None,
                    is_user_text: false,
                });
            }
            req.latest_user_instruction = Some("tiếp tục phân tích nhé".into());
            req
        };

        let short_req = make_conv_req(2);
        let short_in = AssistantPromptCompileInput::new(&short_req, false);
        let short_out = AssistantPromptCompiler::compile(&short_in);
        assert_eq!(short_out.scenario, AssistantPromptScenario::Conversation);
        assert!(!short_out
            .final_prompt
            .contains("<nội dung trả lời hoặc [[CALL]] / [[PATCH]]>"));

        let long_req = make_conv_req(6);
        let long_in = AssistantPromptCompileInput::new(&long_req, false);
        let long_out = AssistantPromptCompiler::compile(&long_in);
        assert_eq!(long_out.scenario, AssistantPromptScenario::Conversation);
        assert!(long_out
            .final_prompt
            .contains(ASSISTANT_LONG_CONVERSATION_FENCE_REMINDER));
    }

    #[test]
    fn first_handshake_mid_tool_loop_includes_result_header_and_reread_note() {
        let mut req = base_req();
        req.latest_user_instruction = None;
        req.tools
            .push(fn_tool("read_file", "Read file", json!({"type": "object"})));
        req.tools.push(fn_tool(
            "apply_patch",
            "Apply patch",
            json!({"type": "object"}),
        ));
        req.prior_history.push(NormalizedTurn {
            id: Some("1".into()),
            role: NormalizedTurnRole::User,
            content: "Rà soát dự án SyncPhoto".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        });
        req.trailing_tool_results.push(NormalizedToolResult {
            call_id: "c_5".into(),
            tool_name: Some("read_file".into()),
            call_summary: Some("src/SyncStore.h".into()),
            kind: ToolResultKind::Function,
            output: "1: @interface SyncStore".into(),
        });

        let mut input = AssistantPromptCompileInput::new(&req, true);
        input.is_recovery_handoff = true;
        let out = AssistantPromptCompiler::compile(&input);
        assert_eq!(out.scenario, AssistantPromptScenario::FirstHandshake);
        assert!(out.final_prompt.contains("[CÔNG CỤ KHẢ DỤNG]"));
        assert!(out.final_prompt.contains(ASSISTANT_TOOL_RESULT_HEADER));
        assert!(out.final_prompt.contains("[[RESULT"));
        assert!(out
            .final_prompt
            .contains("Lưu ý bàn giao giữa vòng lặp công cụ"));
        assert!(out.final_prompt.contains("file:line"));
    }
}
