//! Biên dịch `NormalizedCodexRequest` thành prompt tự nhiên ngôi **"mình – bạn"**
//! theo kiến trúc `ConversationScenarioBuilder` + `TaskAnchorBuilder` + `PriorHistoryPackager`
//! (đồng bộ chuẩn `codex-chatgpt-web`).

use crate::sanitizer::sanitize_transcript_protocol_tags;
use crate::templates::{
    build_apply_patch_error_recovery_hint, build_bridge_refresh_card,
    build_history_attachment_pointer, build_mcp_bridge_refresh_card, build_mcp_only_tool_protocol,
    build_structured_json_output_protocol, build_text_only_bridge_refresh_card,
    build_text_only_chat_protocol, build_unified_tool_protocol_with_catalog,
    APPROVAL_REJECTED_HINT, IMPLEMENT_PLAN_CONTINUATION_PROMPT, IMPLEMENT_PLAN_PROMPT,
    MCP_TOOL_REMINDER_PROMPT, PLAN_MODE_PROMPT, PLAN_SURVEY_CONTINUATION_PROMPT,
    PLAN_USER_INPUT_ANSWER_PROMPT, SANDBOX_AUTO_REVIEW_ESCALATION_HINT,
    SANDBOX_BLOCKED_NO_ESCALATION_HINT, SANDBOX_ESCALATION_HINT, SANDBOX_REQUEST_PERMISSIONS_HINT,
    SHORT_OUTPUT_FORMAT_ANCHOR, SHORT_OUTPUT_FORMAT_PLAN_ANCHOR, STRUCTURED_JSON_OUTPUT_ANCHOR,
    TEXT_ONLY_OUTPUT_FORMAT_ANCHOR, TOOL_ERROR_FEEDBACK_PROMPT, TOOL_REMINDER_PROMPT,
    USER_INPUT_ANSWER_PROMPT, WEB_IMAGE_ATTACHMENT_HINT,
};
use hub_core::{
    CollaborationMode, NormalizedApprovalMechanism, NormalizedCodexRequest,
    NormalizedDocumentAttachment, NormalizedPermissionContext, NormalizedSandboxMode,
    NormalizedTool, NormalizedToolResult, NormalizedTurn, NormalizedTurnRole,
};

pub const DEFAULT_MAX_WEB_PROMPT_CHARS: usize = 95_000;
pub const DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS: usize = 24_000;
pub const REANCHOR_TURNS_THRESHOLD: u32 = 8;
pub const REANCHOR_TOKENS_THRESHOLD: usize = 20_000;

const OLD_TOOL_OUTPUT_MAX_CHARS: usize = 1_600;
const RECENT_TOOL_KEEP_TURNS: usize = 2;
const INLINE_TAIL_BUDGET_CHARS: usize = 8_000;
const INLINE_TAIL_MAX_TURNS: usize = 4;
const FIRST_USER_ANCHOR_MAX_CHARS: usize = 1_200;
const DEFAULT_MIN_TOOL_STEPS_FOR_ANCHOR: usize = 4;
const MAX_ANCHOR_GOAL_CHARS: usize = 240;
const MAX_ANCHOR_PLAN_CHARS: usize = 320;
const MAX_ANCHOR_RECENT_STEPS: usize = 5;

/// Kiểm tra có cần chèn thẻ nhắc cầu nối cục bộ (`Adaptive Re-Anchor` #223) hay không.
pub fn should_inject_bridge_refresh(
    turns_since_refresh: u32,
    tokens_since_refresh: usize,
    last_turn_had_protocol_warning: bool,
) -> bool {
    last_turn_had_protocol_warning
        || turns_since_refresh >= REANCHOR_TURNS_THRESHOLD
        || tokens_since_refresh >= REANCHOR_TOKENS_THRESHOLD
}

/// Mục mô tả kỹ năng rút gọn cho danh mục `[KỸ NĂNG KHẢ DỤNG]` ở Turn 1.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillCatalogEntry {
    pub name: String,
    pub description: String,
}

/// Đầu vào cho `WebPromptCompiler::compile`.
#[derive(Debug, Clone)]
pub struct PromptCompileInput<'a> {
    pub normalized: &'a NormalizedCodexRequest,
    pub is_new_conversation: bool,
    pub is_windows_shell: bool,
    pub include_bridge_refresh: bool,
    /// `true` khi client có tool executor (ví dụ Codex CLI); `false` cho chat văn bản thuần (Assistant/Telegram).
    pub has_tool_executor: bool,
    /// `true` để giữ `req.system_instructions` ở Turn 1 ngay cả khi có tool (ví dụ Assistant + MCP tools).
    pub include_system_instructions: bool,
    /// Ngữ cảnh cá nhân hóa (từ `~/.codex-hub/personalization.json`) chèn ở Turn 1.
    pub personalization_text: Option<String>,
    /// Nội dung skill được user kích hoạt trực tiếp (`$tên-skill` hoặc chọn qua menu `/skills`).
    pub selected_skills_text: Option<String>,
    /// Ghi đè trạng thái đang triển khai kế hoạch (`PLAN_KICKOFF` / `PLAN_CONTINUATION`).
    pub is_implementing_plan: Option<bool>,
    pub max_prompt_chars: usize,
    pub history_attach_threshold_chars: usize,
    /// `true` nếu adapter đích hỗ trợ đính kèm file `.txt` (`conversation-history.txt`).
    pub supports_document_attachments: bool,
    /// `true` khi chuyển đổi sang provider khác có hỗ trợ `.txt` để đóng gói ngay lịch sử cũ thành tệp đính kèm.
    pub force_attach_history_as_document: bool,
    /// Slug provider trước đó khi người dùng đổi model sang provider khác trong cùng thread.
    pub handoff_from_provider: Option<String>,
    pub skills: Vec<SkillCatalogEntry>,
}

impl<'a> PromptCompileInput<'a> {
    pub fn new(normalized: &'a NormalizedCodexRequest, is_new_conversation: bool) -> Self {
        Self {
            normalized,
            is_new_conversation,
            is_windows_shell: false,
            include_bridge_refresh: false,
            has_tool_executor: true,
            include_system_instructions: false,
            personalization_text: None,
            selected_skills_text: None,
            is_implementing_plan: None,
            max_prompt_chars: DEFAULT_MAX_WEB_PROMPT_CHARS,
            history_attach_threshold_chars: DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS,
            supports_document_attachments: true,
            force_attach_history_as_document: false,
            handoff_from_provider: None,
            skills: Vec::new(),
        }
    }
}

/// Thống kê kích thước từng phần của prompt để chẩn đoán hiệu năng & quota.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptSectionMetrics {
    pub tool_declaration: usize,
    pub developer_instructions: usize,
    pub history: usize,
    pub tool_results: usize,
    pub user_request: usize,
    pub final_prompt: usize,
}

/// Kết quả biên dịch prompt sẵn sàng gửi sang Web Adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCompileResult {
    pub final_prompt: String,
    pub document_attachments: Vec<NormalizedDocumentAttachment>,
    pub fallback_prompt_without_documents: Option<String>,
    pub metrics: PromptSectionMetrics,
}

/// Tách danh sách `$tên-skill` được người dùng nhắc tường minh trong câu lệnh.
pub fn extract_explicit_skill_mentions(text: &str) -> Vec<String> {
    if !text.contains('$') {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let prev_ok = i == 0
                || matches!(
                    bytes[i - 1],
                    b' ' | b'\t'
                        | b'\n'
                        | b'\r'
                        | b'('
                        | b'['
                        | b'{'
                        | b'"'
                        | b'\''
                        | b'`'
                        | b','
                        | b';'
                        | b':'
                );
            if prev_ok {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'-' | b'_' | b'.'))
                {
                    end += 1;
                }
                if end > start {
                    let raw = text[start..end].trim_end_matches('.');
                    let next_ok = end == bytes.len()
                        || matches!(
                            bytes[end],
                            b' ' | b'\t'
                                | b'\n'
                                | b'\r'
                                | b'.'
                                | b','
                                | b';'
                                | b':'
                                | b'!'
                                | b'?'
                                | b')'
                                | b']'
                                | b'}'
                                | b'"'
                                | b'\''
                                | b'`'
                        );
                    if !raw.is_empty() && next_ok && raw.len() <= 120 {
                        let key = raw.to_ascii_lowercase();
                        if seen.insert(key) {
                            out.push(raw.to_string());
                        }
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Rút gọn nội dung `SKILL.md` dài: giữ ~45% phần đầu + mục lục tối đa 20 tiêu đề `#`–`####` + đường dẫn file.
pub fn summarize_skill_body(
    body: &str,
    max_chars: usize,
    skill_path: &str,
    skill_dir: Option<&str>,
) -> String {
    let total = body.chars().count();
    if total <= max_chars {
        return body.to_string();
    }
    let head_budget = (((max_chars as f32) * 0.45).round() as usize).max(400);
    let head: String = body.chars().take(head_budget).collect();
    let head = head.trim_end();
    let headings: Vec<String> = body
        .lines()
        .map(str::trim)
        .filter(|line| {
            let hashes = line.bytes().take_while(|&b| b == b'#').count();
            (1..=4).contains(&hashes)
                && line.as_bytes().get(hashes) == Some(&b' ')
                && !line[hashes..].trim().is_empty()
        })
        .take(20)
        .map(|h| format!("- {h}"))
        .collect();
    let toc = if headings.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n[Mục lục các phần còn lại của SKILL.md]:\n{}",
            headings.join("\n")
        )
    };
    let dir_note = skill_dir
        .map(|d| format!(" (thư mục gốc: {d})"))
        .unwrap_or_default();
    format!(
        "{head}{toc}\n\n[Skill dài ({total} ký tự) đã rút gọn; khi cần chi tiết hãy mở {skill_path}{dir_note}]."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConversationScenario {
    FirstHandshake,
    PlanUserInputAnswer,
    UserInputAnswer,
    PlanSurveyContinuation,
    PlanInitiation,
    PlanKickoff,
    PlanContinuation,
    ToolErrorFeedback,
    ToolResultContinuation,
    PureConversation,
}

/// Bộ biên dịch prompt thống nhất cho mọi Web Adapter.
pub struct WebPromptCompiler;

impl WebPromptCompiler {
    /// Biên dịch request thành prompt ngôi **"mình – bạn"** User-first (#162).
    pub fn compile(input: &PromptCompileInput<'_>) -> PromptCompileResult {
        let req = input.normalized;
        let mut metrics = PromptSectionMetrics::default();
        let mut document_attachments = Vec::new();
        let mut fallback_prompt_without_documents = None;

        let has_tool_results = !req.trailing_tool_results.is_empty();
        let use_tool_protocol = input.has_tool_executor || !req.tools.is_empty();
        let has_coding_shell_or_patch = has_coding_shell_or_patch_tool(&req.tools);
        let has_read_file_tool = has_named_tool(&req.tools, "read_file");
        let has_tools_describe = has_named_tool(&req.tools, "tools.describe");
        let has_skills_describe = has_named_tool(&req.tools, "skills.describe");
        let is_windows_shell =
            input.is_windows_shell || detect_windows_shell(req.environment_context.as_deref());
        let has_images = !req.images.is_empty();

        let is_implementing_plan = input
            .is_implementing_plan
            .unwrap_or_else(|| detect_implementing_plan(req.latest_user_instruction.as_deref()));
        let is_plan_mode =
            !is_implementing_plan && req.collaboration_mode == CollaborationMode::Plan;
        let is_structured_json = req.structured_json_output && !has_tool_results;

        // 1. Đóng gói lịch sử hội thoại khi mở cuộc trò chuyện mới (PriorHistoryPackager).
        let history_pkg = if input.is_new_conversation && !req.prior_history.is_empty() {
            let handoff_banner = input.handoff_from_provider.as_deref().map(|prev| {
                format!(
                    "[CHUYỂN TIẾP PHIÊN LÀM VIỆC]\nMình vừa chuyển cuộc trò chuyện này từ `{prev}` sang bạn. Hãy tiếp nối liền mạch ngữ cảnh các lượt trước dưới đây rồi xử lý yêu cầu mới nhất của mình."
                )
            });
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
            Some(pkg.inline_text)
        } else {
            None
        };

        // 2. Xử lý khối Structured JSON Output (không bơm bridge tool protocol).
        if is_structured_json {
            let mut sections = Vec::new();
            sections.push(build_structured_json_output_protocol(
                req.structured_json_schema_name.as_deref(),
                &req.structured_json_schema_properties,
            ));
            if !req.system_instructions.is_empty() {
                sections.push(req.system_instructions.join("\n\n"));
            }
            if let Some(hist) = history_pkg.as_deref().filter(|s| !s.is_empty()) {
                sections.push(hist.to_string());
            }
            if let Some(user_text) = req
                .latest_user_instruction
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                metrics.user_request = user_text.chars().count();
                sections.push(user_text.to_string());
            }
            if has_images {
                sections.push(WEB_IMAGE_ATTACHMENT_HINT.to_string());
            }
            sections.push(STRUCTURED_JSON_OUTPUT_ANCHOR.to_string());
            let mut final_prompt = sections.join("\n\n");
            if final_prompt.chars().count() > input.max_prompt_chars {
                final_prompt = trim_head_tail(&final_prompt, input.max_prompt_chars, 0.55);
            }
            metrics.final_prompt = final_prompt.chars().count();
            return PromptCompileResult {
                final_prompt,
                document_attachments,
                fallback_prompt_without_documents,
                metrics,
            };
        }

        // 3. Chuẩn bị các khối ngữ cảnh dùng lại qua các kịch bản.
        let user_block = req
            .latest_user_instruction
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(u) = user_block {
            metrics.user_request = u.chars().count();
        }
        let selected_skills_block = input
            .selected_skills_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let personalization_block = input
            .personalization_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let env_block = req
            .environment_context
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|e| format!("Môi trường làm việc:\n{e}"));
        let perm_block = req.permission_context.as_ref().map(format_permission_hint);
        let dev_rules_block = if !req.developer_instructions.is_empty() {
            let formatted = req
                .developer_instructions
                .iter()
                .map(|r| r.trim())
                .filter(|r| !r.is_empty())
                .map(|r| {
                    if r.starts_with('-')
                        || r.starts_with('*')
                        || r.starts_with('#')
                        || r.contains('\n')
                    {
                        r.to_string()
                    } else {
                        format!("- {r}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (!formatted.is_empty())
                .then(|| format!("Một số quy ước làm việc trong dự án của mình:\n{formatted}"))
        } else {
            None
        };
        let sys_ctx_block = (!req.system_instructions.is_empty()
            && (!use_tool_protocol || input.include_system_instructions))
            .then(|| {
                format!(
                    "[NGỮ CẢNH TRỢ LÝ]\n{}",
                    req.system_instructions.join("\n\n")
                )
            });
        let skills_catalog_block = (!input.skills.is_empty())
            .then(|| render_compact_skill_catalog(&input.skills, has_skills_describe));

        let tool_results_block = has_tool_results.then(|| {
            let block = format_trailing_tool_results(&req.trailing_tool_results);
            metrics.tool_results = block.chars().count();
            block
        });

        let has_apply_patch_err = req
            .trailing_tool_results
            .iter()
            .any(is_apply_patch_verification_error);
        let perm_recovery_hint = resolve_permission_recovery_hint(
            &req.trailing_tool_results,
            req.permission_context.as_ref(),
        );
        let has_tool_errors = has_apply_patch_err
            || perm_recovery_hint.is_some()
            || req.trailing_tool_results.iter().any(is_tool_result_error);
        let user_input_result = req
            .trailing_tool_results
            .iter()
            .find(|r| is_user_input_tool_result(r));
        let user_input_answers_text =
            user_input_result.map(|r| format_user_input_answers(&r.output));
        let other_tool_results: Vec<NormalizedToolResult> = if user_input_result.is_some() {
            req.trailing_tool_results
                .iter()
                .filter(|r| !is_user_input_tool_result(r))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let other_tool_results_block = (!other_tool_results.is_empty())
            .then(|| format_trailing_tool_results(&other_tool_results));

        let task_anchor_block = (!input.is_new_conversation && has_tool_results)
            .then(|| build_task_anchor(req, is_implementing_plan))
            .flatten();

        let mut sections = Vec::new();

        // 4. Phân luồng rõ Text-Only (Assistant không tool) vs Tool Protocol (Codex CLI / Assistant MCP).
        if !use_tool_protocol {
            if !has_tool_results {
                if let Some(u) = user_block {
                    sections.push(u.to_string());
                }
            }
            if has_images {
                sections.push(WEB_IMAGE_ATTACHMENT_HINT.to_string());
            }
            if let Some(sk) = selected_skills_block {
                sections.push(sk.to_string());
            }
            if let Some(sys) = sys_ctx_block {
                if input.is_new_conversation {
                    metrics.developer_instructions += sys.chars().count();
                    sections.push(sys);
                }
            }
            if input.is_new_conversation {
                if let Some(hist) = history_pkg.as_deref().filter(|s| !s.is_empty()) {
                    sections.push(hist.to_string());
                }
                sections.push(build_text_only_chat_protocol());
            } else if input.include_bridge_refresh {
                sections.push(build_text_only_bridge_refresh_card().to_string());
            } else if !has_tool_results {
                sections.push(TEXT_ONLY_OUTPUT_FORMAT_ANCHOR.to_string());
            }
        } else {
            let scenario = detect_scenario(
                input.is_new_conversation,
                is_plan_mode,
                is_implementing_plan,
                has_tool_results,
                has_tool_errors,
                user_input_result.is_some(),
            );

            match scenario {
                ConversationScenario::FirstHandshake => {
                    // User-first ở Turn 1: yêu cầu chính + ảnh + skill kích hoạt lên trước giao thức.
                    if !has_tool_results {
                        if let Some(u) = user_block {
                            sections.push(u.to_string());
                        }
                    }
                    if has_images {
                        sections.push(WEB_IMAGE_ATTACHMENT_HINT.to_string());
                    }
                    if let Some(sk) = selected_skills_block {
                        sections.push(sk.to_string());
                    }
                    if has_coding_shell_or_patch {
                        sections.push(build_unified_tool_protocol_with_catalog(
                            is_windows_shell,
                            !req.tools.is_empty(),
                        ));
                    } else {
                        sections.push(build_mcp_only_tool_protocol());
                    }
                    if let Some(env) = env_block {
                        sections.push(env);
                    }
                    if let Some(perm) = perm_block {
                        metrics.developer_instructions += perm.chars().count();
                        sections.push(perm);
                    }
                    if !req.tools.is_empty() || !req.deferred_namespaces.is_empty() {
                        let catalog = render_compact_tool_catalog(
                            &req.tools,
                            &req.deferred_namespaces,
                            has_tools_describe,
                        );
                        metrics.tool_declaration = catalog.chars().count();
                        sections.push(catalog);
                    }
                    if is_plan_mode {
                        sections.push(PLAN_MODE_PROMPT.to_string());
                    } else if is_implementing_plan {
                        sections.push(IMPLEMENT_PLAN_PROMPT.to_string());
                    }

                    let mut project_ctx = Vec::new();
                    if let Some(sys) = sys_ctx_block {
                        metrics.developer_instructions += sys.chars().count();
                        project_ctx.push(sys);
                    }
                    if let Some(dev) = dev_rules_block {
                        metrics.developer_instructions += dev.chars().count();
                        project_ctx.push(dev);
                    }
                    if let Some(p) = personalization_block {
                        metrics.developer_instructions += p.chars().count();
                        project_ctx.push(p.to_string());
                    }
                    if let Some(sk_cat) = skills_catalog_block {
                        metrics.developer_instructions += sk_cat.chars().count();
                        project_ctx.push(sk_cat);
                    }
                    if let Some(hist) = history_pkg.as_deref().filter(|s| !s.is_empty()) {
                        project_ctx.push(hist.to_string());
                    }
                    if let Some(tr) = tool_results_block {
                        if has_apply_patch_err {
                            project_ctx.push(build_apply_patch_error_recovery_hint(
                                is_windows_shell,
                                has_read_file_tool,
                            ));
                        }
                        if let Some(hint) = perm_recovery_hint {
                            project_ctx.push(hint.to_string());
                        }
                        project_ctx.push(tr);
                    }
                    if !project_ctx.is_empty() {
                        sections.push(project_ctx.join("\n\n"));
                    }
                    if is_plan_mode {
                        sections.push(SHORT_OUTPUT_FORMAT_PLAN_ANCHOR.to_string());
                    }
                }
                ConversationScenario::PureConversation => {
                    if let Some(u) = user_block {
                        sections.push(u.to_string());
                    }
                    if let Some(sk) = selected_skills_block {
                        sections.push(sk.to_string());
                    }
                    if has_images {
                        sections.push(WEB_IMAGE_ATTACHMENT_HINT.to_string());
                    }
                    if input.include_bridge_refresh {
                        let card = if has_coding_shell_or_patch {
                            build_bridge_refresh_card()
                        } else {
                            build_mcp_bridge_refresh_card()
                        };
                        sections.push(card.to_string());
                        if let Some(perm) = perm_block {
                            sections.push(perm);
                        }
                    } else {
                        sections.push(SHORT_OUTPUT_FORMAT_ANCHOR.to_string());
                    }
                    if let Some(env) = env_block {
                        sections.push(env);
                    }
                }
                other => {
                    let opening = match other {
                        ConversationScenario::PlanUserInputAnswer => {
                            let ans = user_input_answers_text.as_deref().unwrap_or("");
                            format!("{PLAN_USER_INPUT_ANSWER_PROMPT}\n\n{ans}\n\nBạn dựa trên các lựa chọn này để xuất bản kế hoạch hoàn chỉnh bọc trong `<proposed_plan>...</proposed_plan>` bằng tiếng Việt cho mình duyệt nhé.")
                        }
                        ConversationScenario::UserInputAnswer => {
                            let ans = user_input_answers_text.as_deref().unwrap_or("");
                            format!("{USER_INPUT_ANSWER_PROMPT}\n\n{ans}")
                        }
                        ConversationScenario::PlanSurveyContinuation => {
                            PLAN_SURVEY_CONTINUATION_PROMPT.to_string()
                        }
                        ConversationScenario::PlanInitiation => PLAN_MODE_PROMPT.to_string(),
                        ConversationScenario::PlanKickoff => IMPLEMENT_PLAN_PROMPT.to_string(),
                        ConversationScenario::PlanContinuation => {
                            if has_apply_patch_err
                                || perm_recovery_hint.is_some()
                                || has_tool_errors
                            {
                                let mut parts = vec![TOOL_ERROR_FEEDBACK_PROMPT.to_string()];
                                if has_apply_patch_err {
                                    parts.push(build_apply_patch_error_recovery_hint(
                                        is_windows_shell,
                                        has_read_file_tool,
                                    ));
                                }
                                if let Some(hint) = perm_recovery_hint {
                                    parts.push(hint.to_string());
                                }
                                parts.join("\n\n")
                            } else {
                                IMPLEMENT_PLAN_CONTINUATION_PROMPT.to_string()
                            }
                        }
                        ConversationScenario::ToolErrorFeedback => {
                            let mut parts = vec![TOOL_ERROR_FEEDBACK_PROMPT.to_string()];
                            if has_apply_patch_err {
                                parts.push(build_apply_patch_error_recovery_hint(
                                    is_windows_shell,
                                    has_read_file_tool,
                                ));
                            }
                            if let Some(hint) = perm_recovery_hint {
                                parts.push(hint.to_string());
                            }
                            parts.join("\n\n")
                        }
                        ConversationScenario::ToolResultContinuation => {
                            if has_coding_shell_or_patch {
                                TOOL_REMINDER_PROMPT.to_string()
                            } else {
                                MCP_TOOL_REMINDER_PROMPT.to_string()
                            }
                        }
                        _ => String::new(),
                    };
                    if !opening.is_empty() {
                        sections.push(opening);
                    }
                    if input.include_bridge_refresh {
                        let card = if has_coding_shell_or_patch {
                            build_bridge_refresh_card()
                        } else {
                            build_mcp_bridge_refresh_card()
                        };
                        sections.push(card.to_string());
                    }
                    if let Some(anchor) = task_anchor_block {
                        sections.push(anchor);
                    }
                    let effective_tool_results = if matches!(
                        other,
                        ConversationScenario::PlanUserInputAnswer
                            | ConversationScenario::UserInputAnswer
                    ) {
                        other_tool_results_block
                    } else {
                        tool_results_block
                    };
                    if let Some(tr) = effective_tool_results {
                        sections.push(tr);
                    }
                    if let Some(u) = user_block {
                        if has_tool_results || is_plan_mode || is_implementing_plan {
                            sections.push(format!("Yêu cầu hiện tại của mình:\n{u}"));
                        } else {
                            sections.push(u.to_string());
                        }
                    }
                    if let Some(sk) = selected_skills_block {
                        sections.push(sk.to_string());
                    }
                    if has_images {
                        sections.push(WEB_IMAGE_ATTACHMENT_HINT.to_string());
                    }
                    let tail_anchor = if is_plan_mode {
                        SHORT_OUTPUT_FORMAT_PLAN_ANCHOR
                    } else {
                        SHORT_OUTPUT_FORMAT_ANCHOR
                    };
                    sections.push(tail_anchor.to_string());
                }
            }
        }

        let mut final_prompt = sections.join("\n\n");
        if final_prompt.chars().count() > input.max_prompt_chars {
            final_prompt = trim_head_tail(&final_prompt, input.max_prompt_chars, 0.55);
        }
        metrics.final_prompt = final_prompt.chars().count();

        if let Some(ref mut fallback) = fallback_prompt_without_documents {
            let replaced = history_pkg
                .as_deref()
                .filter(|h| !h.is_empty() && final_prompt.contains(h))
                .map(|h| final_prompt.replacen(h, fallback, 1))
                .unwrap_or_else(|| format!("{final_prompt}\n\n{fallback}"));
            *fallback = trim_head_tail(&replaced, input.max_prompt_chars, 0.55);
        }

        PromptCompileResult {
            final_prompt,
            document_attachments,
            fallback_prompt_without_documents,
            metrics,
        }
    }
}

fn detect_scenario(
    is_new_conversation: bool,
    is_plan_mode: bool,
    is_implementing_plan: bool,
    has_tool_results: bool,
    has_tool_errors: bool,
    has_user_input_answer: bool,
) -> ConversationScenario {
    if is_new_conversation {
        return ConversationScenario::FirstHandshake;
    }
    if is_implementing_plan {
        return if has_tool_results {
            ConversationScenario::PlanContinuation
        } else {
            ConversationScenario::PlanKickoff
        };
    }
    if has_user_input_answer {
        return if is_plan_mode {
            ConversationScenario::PlanUserInputAnswer
        } else {
            ConversationScenario::UserInputAnswer
        };
    }
    if is_plan_mode {
        return if has_tool_results {
            ConversationScenario::PlanSurveyContinuation
        } else {
            ConversationScenario::PlanInitiation
        };
    }
    if has_tool_results {
        return if has_tool_errors {
            ConversationScenario::ToolErrorFeedback
        } else {
            ConversationScenario::ToolResultContinuation
        };
    }
    ConversationScenario::PureConversation
}

fn detect_windows_shell(env_context: Option<&str>) -> bool {
    let Some(env) = env_context else {
        return false;
    };
    let lower = env.to_ascii_lowercase();
    lower.contains("powershell")
        || lower.contains("pwsh")
        || lower.contains("cmd.exe")
        || lower.contains("win32")
        || lower.contains("windows")
}

fn detect_implementing_plan(latest_user: Option<&str>) -> bool {
    let Some(raw) = latest_user else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower.contains("please implement this plan")
        || lower.contains("yes, implement this plan")
        || lower.contains("triển khai kế hoạch")
        || lower.contains("duyệt plan")
}

pub(crate) fn has_named_tool(tools: &[NormalizedTool], target: &str) -> bool {
    tools.iter().any(|t| {
        let ident = t.identity();
        ident.name.eq_ignore_ascii_case(target)
            || ident.qualified_name.eq_ignore_ascii_case(target)
            || ident
                .qualified_name
                .strip_prefix("functions.")
                .is_some_and(|bare| bare.eq_ignore_ascii_case(target))
    })
}

pub(crate) fn has_coding_shell_or_patch_tool(tools: &[NormalizedTool]) -> bool {
    if tools.is_empty() {
        return true;
    }
    tools.iter().any(|tool| {
        let ident = tool.identity();
        [ident.name.as_str(), ident.qualified_name.as_str()]
            .iter()
            .any(|raw| {
                let lower = raw.trim().to_ascii_lowercase();
                let bare = lower.strip_prefix("functions.").unwrap_or(&lower);
                matches!(
                    bare,
                    "apply_patch" | "exec_command" | "shell" | "shell_command" | "write_stdin"
                )
            })
    })
}

pub(crate) fn format_trailing_tool_results(results: &[NormalizedToolResult]) -> String {
    let mut lines = Vec::new();
    for res in results {
        let tool_label = res.tool_name.as_deref().unwrap_or("tool");
        let summary_attr = res
            .call_summary
            .as_deref()
            .map(|s| format!(" summary=\"{}\"", s.replace('"', "'")))
            .unwrap_or_default();
        let output = trim_head_tail(&res.output, 24_000, 0.35);
        let no_match_note = if is_silent_search_no_match(
            res.tool_name.as_deref(),
            res.call_summary.as_deref(),
            &res.output,
        ) {
            "\n(Lưu ý: exit code 1 ở rg/grep/find chỉ có nghĩa là không tìm thấy kết quả khớp, không phải lỗi thực thi.)"
        } else {
            ""
        };
        lines.push(format!(
            "[[RESULT id=\"{}\" name=\"{tool_label}\"{summary_attr}]]\n{output}{no_match_note}\n[[/RESULT]]",
            res.call_id
        ));
    }
    lines.join("\n\n")
}

pub(crate) fn is_apply_patch_verification_error(res: &NormalizedToolResult) -> bool {
    let trimmed = res.output.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("apply_patch verification failed")
        || (lower.starts_with("apply_patch") && lower.contains("failed"))
    {
        return true;
    }
    res.tool_name.as_deref() == Some("apply_patch")
        && (lower.contains("failed to find expected lines")
            || lower.contains("invalid hunk")
            || lower.starts_with("error:"))
}

fn is_approval_rejected_error(res: &NormalizedToolResult) -> bool {
    let lower = res.output.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains("process exited with code 0")
        || lower.contains("exit code: 0")
    {
        return false;
    }
    [
        "exec command rejected",
        "command rejected",
        "rejected by user",
        "rejected by policy",
        "rejected by auto_review",
        "approval rejected",
        "approval denied",
        "approval declined",
        "automatically rejected",
        "user declined",
        "user rejected",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_sandbox_blocked_error(
    res: &NormalizedToolResult,
    perm: Option<&NormalizedPermissionContext>,
) -> bool {
    if matches!(
        perm.map(|p| p.sandbox_mode),
        Some(NormalizedSandboxMode::DangerFullAccess)
    ) {
        return false;
    }
    if is_apply_patch_verification_error(res) || is_approval_rejected_error(res) {
        return false;
    }
    let lower = res.output.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains("process exited with code 0")
        || lower.contains("exit code: 0")
    {
        return false;
    }
    [
        "operation not permitted",
        "read-only file system",
        "permission denied",
        "eperm",
        "erofs",
        "eacces",
        "could not resolve host",
        "enotfound",
        "econnrefused",
        "getaddrinfo",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub(crate) fn resolve_permission_recovery_hint(
    results: &[NormalizedToolResult],
    perm: Option<&NormalizedPermissionContext>,
) -> Option<&'static str> {
    if results.is_empty() {
        return None;
    }
    if results.iter().any(is_approval_rejected_error) {
        return Some(APPROVAL_REJECTED_HINT);
    }
    let perm = perm?;
    if !results
        .iter()
        .any(|r| is_sandbox_blocked_error(r, Some(perm)))
    {
        return None;
    }
    match perm.approval_mechanism {
        NormalizedApprovalMechanism::EscalateAutoReview => {
            Some(SANDBOX_AUTO_REVIEW_ESCALATION_HINT)
        }
        NormalizedApprovalMechanism::EscalateUser => Some(SANDBOX_ESCALATION_HINT),
        NormalizedApprovalMechanism::GranularRequestPermissions => {
            Some(SANDBOX_REQUEST_PERMISSIONS_HINT)
        }
        NormalizedApprovalMechanism::Never | NormalizedApprovalMechanism::GranularBlocked
            if perm.sandbox_mode != NormalizedSandboxMode::DangerFullAccess =>
        {
            Some(SANDBOX_BLOCKED_NO_ESCALATION_HINT)
        }
        _ => None,
    }
}

pub(crate) fn is_tool_result_error(res: &NormalizedToolResult) -> bool {
    if is_apply_patch_verification_error(res) || is_approval_rejected_error(res) {
        return true;
    }
    let out = res.output.trim();
    if out.starts_with("Error:") || out.starts_with("Lỗi:") || out.contains("Command failed:") {
        return true;
    }
    if is_silent_search_no_match(
        res.tool_name.as_deref(),
        res.call_summary.as_deref(),
        &res.output,
    ) || is_silent_exit_code_one_output(&res.output)
    {
        return false;
    }
    let lower = out.to_ascii_lowercase();
    has_nonzero_exit_code(&lower, "process exited with code ")
        || has_nonzero_exit_code(&lower, "exit code: ")
        || has_nonzero_exit_code(&lower, "exit code ")
}

/// Kiểm tra trường hợp lệnh thoát `code 1` nhưng sau `\nOutput:` hoàn toàn trống (vd `grep`/`rg`/`diff` không khớp).
pub(crate) fn is_silent_exit_code_one_output(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    let has_exit_1 = lower.contains("process exited with code 1")
        || lower.contains("exit code: 1")
        || lower.contains("exit code 1");
    if !has_exit_1 {
        return false;
    }
    let Some(pos) = lower.find("\noutput:") else {
        return false;
    };
    let after = &output[pos + "\noutput:".len()..];
    after.trim().is_empty()
}

fn has_nonzero_exit_code(lower: &str, prefix: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(prefix) {
        let start = offset + rel + prefix.len();
        let digits: String = lower[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(code) = digits.parse::<u32>() {
            if code != 0 {
                return true;
            }
        }
        offset = start;
    }
    false
}

pub(crate) fn is_user_input_tool_result(res: &NormalizedToolResult) -> bool {
    if res.tool_name.as_deref() == Some("request_user_input")
        || res
            .call_id
            .to_ascii_lowercase()
            .contains("request_user_input")
    {
        return true;
    }
    let trimmed = res.output.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            return val.get("answers").is_some();
        }
    }
    false
}

pub(crate) fn format_user_input_answers(raw: &str) -> String {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
        return raw.trim().to_string();
    };
    let answers = val.get("answers").unwrap_or(&val);
    let Some(map) = answers.as_object() else {
        return raw.trim().to_string();
    };
    let mut lines = Vec::new();
    for (k, v) in map {
        let text = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Object(obj) => obj
                .get("answers")
                .and_then(|a| a.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| v.to_string()),
            other => other.to_string(),
        };
        lines.push(format!("- **{k}**: {text}"));
    }
    if lines.is_empty() {
        raw.trim().to_string()
    } else {
        lines.join("\n")
    }
}

pub(crate) struct PackagedPriorHistory {
    pub(crate) inline_text: String,
    pub(crate) fallback_text: Option<String>,
    pub(crate) document_attachment: Option<NormalizedDocumentAttachment>,
    pub(crate) raw_chars: usize,
}

pub(crate) fn package_prior_history(
    turns: &[NormalizedTurn],
    attach_threshold_chars: usize,
    supports_document_attachments: bool,
    force_attach_as_document: bool,
    handoff_banner: Option<&str>,
) -> PackagedPriorHistory {
    let mut raw_chars = 0usize;
    let recent_keep_start = turns.len().saturating_sub(RECENT_TOOL_KEEP_TURNS);
    let mut entries = Vec::with_capacity(turns.len());
    let mut first_user_anchor: Option<String> = None;

    for (idx, turn) in turns.iter().enumerate() {
        raw_chars += turn.content.chars().count();
        let mut sanitized = sanitize_transcript_protocol_tags(&turn.content);
        if turn.role == NormalizedTurnRole::Tool {
            let limit = if idx < recent_keep_start {
                OLD_TOOL_OUTPUT_MAX_CHARS
            } else {
                OLD_TOOL_OUTPUT_MAX_CHARS * 2
            };
            if sanitized.chars().count() > limit {
                sanitized = trim_head_tail(&sanitized, limit, 0.65);
            }
        }
        if first_user_anchor.is_none()
            && turn.role == NormalizedTurnRole::User
            && !sanitized.trim().is_empty()
        {
            first_user_anchor = Some(trim_end_chars(
                sanitized.trim(),
                FIRST_USER_ANCHOR_MAX_CHARS,
            ));
        }
        let role = match turn.role {
            NormalizedTurnRole::User => "User",
            NormalizedTurnRole::Assistant => {
                if let Some(tn) = &turn.tool_name {
                    entries.push(format!("[AssistantToolCall:{tn}]\n{sanitized}"));
                    continue;
                }
                "Assistant"
            }
            NormalizedTurnRole::Developer => "Note",
            NormalizedTurnRole::Tool => "ToolResult",
        };
        entries.push(format!("[{role}]\n{sanitized}"));
    }

    let transcript = entries.join("\n\n");
    let transcript_chars = transcript.chars().count();
    let handoff_note = handoff_banner
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if !supports_document_attachments {
        let history_block = if transcript_chars <= attach_threshold_chars {
            format!("[NGỮ CẢNH CÁC LƯỢT TRƯỚC]\n{transcript}")
        } else {
            format!(
                "[NGỮ CẢNH RÚT GỌN TỪ CÁC LƯỢT TRƯỚC]\n{}",
                trim_head_tail(&transcript, 12_000, 0.35)
            )
        };
        let inline_text = match handoff_note {
            Some(note) => format!("{note}\n\n{history_block}"),
            None => history_block,
        };
        return PackagedPriorHistory {
            inline_text,
            fallback_text: None,
            document_attachment: None,
            raw_chars,
        };
    }

    if !force_attach_as_document && transcript_chars <= attach_threshold_chars {
        let history_block = format!("[NGỮ CẢNH CÁC LƯỢT TRƯỚC]\n{transcript}");
        let inline_text = match handoff_note {
            Some(note) => format!("{note}\n\n{history_block}"),
            None => history_block,
        };
        return PackagedPriorHistory {
            inline_text,
            fallback_text: None,
            document_attachment: None,
            raw_chars,
        };
    }

    // Tạo phần inline gọn: pointer + mục tiêu đầu + tối đa 4 lượt gần nhất trong ngân sách 8.000 ký tự.
    let mut tail_rev = Vec::new();
    let mut used = 0usize;
    for entry in entries.iter().rev().take(INLINE_TAIL_MAX_TURNS) {
        let len = entry.chars().count();
        if !tail_rev.is_empty() && used + len > INLINE_TAIL_BUDGET_CHARS {
            break;
        }
        tail_rev.push(entry.clone());
        used += len;
    }
    tail_rev.reverse();

    let mut inline_parts = Vec::new();
    if let Some(note) = &handoff_note {
        inline_parts.push(note.clone());
    }
    inline_parts.push(build_history_attachment_pointer(
        "conversation-history.txt",
        transcript_chars,
        turns.len(),
    ));
    if let Some(anchor) = first_user_anchor {
        inline_parts.push(format!("[Mục tiêu ban đầu]\n{anchor}"));
    }
    if !tail_rev.is_empty() {
        inline_parts.push(format!("[Diễn biến gần nhất]\n{}", tail_rev.join("\n\n")));
    }

    let fallback_body = if transcript_chars <= 12_000 {
        format!("[NGỮ CẢNH CÁC LƯỢT TRƯỚC]\n{transcript}")
    } else {
        format!(
            "[NGỮ CẢNH RÚT GỌN TỪ CÁC LƯỢT TRƯỚC]\n{}",
            trim_head_tail(&transcript, 12_000, 0.35)
        )
    };
    let fallback = match handoff_note {
        Some(note) => format!("{note}\n\n{fallback_body}"),
        None => fallback_body,
    };
    PackagedPriorHistory {
        inline_text: inline_parts.join("\n\n"),
        fallback_text: Some(fallback),
        document_attachment: Some(NormalizedDocumentAttachment {
            name: "conversation-history.txt".to_string(),
            mime_type: "text/plain; charset=utf-8".to_string(),
            bytes: transcript.into_bytes(),
            kind: Some("conversation_history".to_string()),
            original_chars: Some(transcript_chars),
        }),
        raw_chars,
    }
}

fn build_task_anchor(req: &NormalizedCodexRequest, is_implementing_plan: bool) -> Option<String> {
    let history = &req.prior_history;
    if history.is_empty() {
        return None;
    }
    let last_user_idx = history
        .iter()
        .rposition(|t| t.role == NormalizedTurnRole::User && !t.content.trim().is_empty());
    let start_boundary = last_user_idx.unwrap_or(0);
    let final_assistant_idx = history
        .iter()
        .enumerate()
        .skip(start_boundary)
        .rfind(|(_, t)| {
            t.role == NormalizedTurnRole::Assistant
                && t.tool_name.is_none()
                && t.call_id.is_none()
                && !t.content.trim().is_empty()
        })
        .map(|(i, _)| i);
    let slice_start = match (last_user_idx, final_assistant_idx) {
        (Some(u), Some(a)) => u.max(a) + 1,
        (Some(u), None) => u + 1,
        (None, Some(a)) => a + 1,
        (None, None) => 0,
    };

    let tool_turns: Vec<&NormalizedTurn> = history
        .get(slice_start..)?
        .iter()
        .filter(|t| {
            t.role == NormalizedTurnRole::Assistant
                && (t.tool_name.is_some() || t.call_id.is_some())
        })
        .collect();
    let total_steps = tool_turns.len() + usize::from(!req.trailing_tool_results.is_empty());
    let plan_outline = if is_implementing_plan {
        extract_proposed_plan_outline(history)
    } else {
        None
    };

    let should_inject = total_steps >= DEFAULT_MIN_TOOL_STEPS_FOR_ANCHOR
        || (is_implementing_plan && plan_outline.is_some() && total_steps >= 2);
    if !should_inject {
        return None;
    }

    let mut lines = Vec::new();
    if let Some(outline) = plan_outline {
        lines.push(format!("- Kế hoạch đang triển khai: {outline}"));
    }
    if let Some(goal) = req
        .latest_user_instruction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let compact = compact_inline(goal, MAX_ANCHOR_GOAL_CHARS);
        lines.push(format!("- Mục tiêu gốc: {compact}"));
    }
    if !tool_turns.is_empty() {
        let recent: Vec<String> = tool_turns
            .iter()
            .rev()
            .take(MAX_ANCHOR_RECENT_STEPS)
            .rev()
            .map(|t| summarize_tool_turn(t))
            .collect();
        lines.push(format!(
            "- Chuỗi bước gần nhất ({} bước): {}",
            tool_turns.len(),
            recent.join(" → ")
        ));
    }
    (!lines.is_empty()).then(|| {
        format!(
            "Mạch tác vụ đang làm (nhắc nhanh để không lệch mục tiêu):\n{}",
            lines.join("\n")
        )
    })
}

fn extract_proposed_plan_outline(history: &[NormalizedTurn]) -> Option<String> {
    for turn in history.iter().rev() {
        if turn.role != NormalizedTurnRole::Assistant {
            continue;
        }
        let lower = turn.content.to_ascii_lowercase();
        let Some(open) = lower.find("<proposed_plan>") else {
            continue;
        };
        let start = open + "<proposed_plan>".len();
        let Some(rel_end) = lower[start..].find("</proposed_plan>") else {
            continue;
        };
        let body = turn.content[start..start + rel_end].trim();
        if body.is_empty() {
            continue;
        }
        let mut items = Vec::new();
        for raw in body.lines() {
            let line = raw.trim();
            if let Some(rest) = line
                .strip_prefix("# ")
                .or_else(|| line.strip_prefix("## "))
                .or_else(|| line.strip_prefix("### "))
                .or_else(|| line.strip_prefix("- "))
                .or_else(|| line.strip_prefix("* "))
            {
                let clean = rest.trim();
                if !clean.is_empty() {
                    items.push(clean);
                }
            }
            if items.len() >= 6 {
                break;
            }
        }
        let joined = if items.is_empty() {
            body.to_string()
        } else {
            items.join(" | ")
        };
        return Some(compact_inline(&joined, MAX_ANCHOR_PLAN_CHARS));
    }
    None
}

fn summarize_tool_turn(turn: &NormalizedTurn) -> String {
    let name = turn.tool_name.as_deref().unwrap_or("tool").trim();
    if name.ends_with("apply_patch") {
        for line in turn.content.lines() {
            let trimmed = line.trim();
            for prefix in ["*** Update File: ", "*** Add File: ", "*** Delete File: "] {
                if let Some(path) = trimmed.strip_prefix(prefix) {
                    let short = path.rsplit(['/', '\\']).next().unwrap_or(path).trim();
                    return format!("apply_patch({short})");
                }
            }
        }
        return "apply_patch".to_string();
    }
    if name == "exec_command" || name == "shell_command" {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&turn.content) {
            if let Some(cmd) = val
                .get("cmd")
                .or_else(|| val.get("command"))
                .and_then(serde_json::Value::as_str)
            {
                return format!("exec({})", compact_inline(cmd, 32));
            }
        }
    }
    name.to_string()
}

fn compact_inline(text: &str, max_chars: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    trim_end_chars(&joined, max_chars)
}

fn render_compact_tool_catalog(
    tools: &[NormalizedTool],
    deferred_namespaces: &[String],
    include_describe_hint: bool,
) -> String {
    let header = if include_describe_hint {
        "[CÔNG CỤ KHẢ DỤNG — tra cứu schema chi tiết qua `tools.describe` khi cần]"
    } else {
        "[CÔNG CỤ KHẢ DỤNG]"
    };
    let mut lines = vec![header.to_string()];
    for tool in tools {
        let name = &tool.identity().qualified_name;
        let (kind, args_hint) = match tool {
            NormalizedTool::Custom(_) => ("freeform", String::new()),
            NormalizedTool::Function(f) => ("function", format_compact_arg_hint(&f.raw_parameters)),
        };
        let desc = tool.description().lines().next().unwrap_or("").trim();
        let short_desc = trim_end_chars(desc, 160);
        if short_desc.is_empty() {
            lines.push(format!("- `{name}` [{kind}]{args_hint}"));
        } else {
            lines.push(format!("- `{name}` [{kind}]{args_hint} — {short_desc}"));
        }
    }
    let matches_ns = |name: &str, ns: &str| {
        name == ns
            || name
                .strip_prefix(ns)
                .is_some_and(|rest| rest.starts_with("__") || rest.starts_with('.'))
    };
    let has_node_repl = tools
        .iter()
        .any(|t| matches_ns(&t.identity().qualified_name, "mcp__node_repl"))
        || deferred_namespaces
            .iter()
            .any(|ns| matches_ns(ns, "mcp__node_repl"));
    if has_node_repl {
        let has_cua_driver = tools
            .iter()
            .any(|t| matches_ns(&t.identity().qualified_name, "mcp__cua_driver"))
            || deferred_namespaces
                .iter()
                .any(|ns| matches_ns(ns, "mcp__cua_driver"));
        let fallback_hint = if has_cua_driver {
            " Nếu extension không kết nối được, có thể dùng `mcp__cua_driver`."
        } else {
            ""
        };
        lines.push(format!(
            "- Lưu ý trình duyệt: `mcp__node_repl` là cổng chạy trusted service cho `@Browser` (`browser@openai-bundled`, in-app browser) và `@Chrome` (`chrome@openai-bundled`, Chrome/Brave qua extension — gọi `agent.browsers.list()`).{fallback_hint}"
        ));
    }
    if !deferred_namespaces.is_empty() {
        lines.push(format!(
            "- Nhóm lệnh ẩn (mở khóa qua `tool_search`): {}.",
            deferred_namespaces.join(", ")
        ));
    }
    lines.join("\n")
}

fn format_compact_arg_hint(raw_parameters: &serde_json::Value) -> String {
    let Some(props) = raw_parameters.get("properties").and_then(|v| v.as_object()) else {
        return String::new();
    };
    if props.is_empty() {
        return String::new();
    }
    let required: Vec<&str> = raw_parameters
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    let mut ordered: Vec<String> = Vec::new();
    for &req in &required {
        if props.contains_key(req) {
            ordered.push(format!("{req}*"));
        }
    }
    for key in props.keys() {
        if !required.contains(&key.as_str()) {
            ordered.push(key.clone());
        }
    }
    ordered.truncate(8);
    if ordered.is_empty() {
        String::new()
    } else {
        format!(" (args: {})", ordered.join(", "))
    }
}

fn format_permission_hint(perm: &NormalizedPermissionContext) -> String {
    let mode = match perm.sandbox_mode {
        NormalizedSandboxMode::DangerFullAccess => "toàn quyền (`danger-full-access`)",
        NormalizedSandboxMode::WorkspaceWrite => "ghi trong workspace (`workspace-write`)",
        NormalizedSandboxMode::ReadOnly => "chỉ đọc (`read-only`)",
    };
    format!("Quyền chạy lệnh hiện tại: {mode}.")
}

fn trim_end_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn render_compact_skill_catalog(
    skills: &[SkillCatalogEntry],
    include_describe_hint: bool,
) -> String {
    let header = if include_describe_hint {
        "[KỸ NĂNG KHẢ DỤNG — tra cứu hướng dẫn chi tiết qua `skills.describe` khi cần]"
    } else {
        "[KỸ NĂNG KHẢ DỤNG — người dùng có thể kích hoạt bằng $tên-skill]"
    };
    let mut lines = vec![header.to_string()];
    for skill in skills {
        let name = skill.name.trim();
        if name.is_empty() {
            continue;
        }
        let desc = skill.description.lines().next().unwrap_or("").trim();
        let short_desc = trim_end_chars(desc, 140);
        if short_desc.is_empty() {
            lines.push(format!("- `{name}`"));
        } else {
            lines.push(format!("- `{name}` — {short_desc}"));
        }
    }
    lines.join("\n")
}

/// Phát hiện lệnh tìm kiếm shell (`rg`/`grep`/`findstr`/`Select-String`) trả về `exit code 1`
/// kèm stdout rỗng để nhắc chatbot đây không phải lỗi thực thi.
pub fn is_silent_search_no_match(
    tool_name: Option<&str>,
    call_summary: Option<&str>,
    output: &str,
) -> bool {
    let tool = tool_name.unwrap_or("").to_ascii_lowercase();
    if !tool.contains("shell") && !tool.contains("exec") && !tool.contains("command") {
        return false;
    }
    let summary = call_summary.unwrap_or("").to_ascii_lowercase();
    let is_search_cmd = [
        "rg ",
        "rg\t",
        "grep ",
        "egrep ",
        "fgrep ",
        "findstr ",
        "select-string ",
    ]
    .iter()
    .any(|kw| summary.contains(kw) || summary.starts_with(kw.trim()));
    if !is_search_cmd {
        return false;
    }
    let out_lower = output.to_ascii_lowercase();
    let has_exit_1 = out_lower.contains("exit code 1")
        || out_lower.contains("exit code: 1")
        || out_lower.contains("exited with code 1");
    if !has_exit_1 {
        return false;
    }
    let substantive = output.lines().any(|line| {
        let t = line.trim();
        if t.is_empty() {
            return false;
        }
        let tl = t.to_ascii_lowercase();
        !(tl.starts_with("exit code")
            || tl.starts_with("process exited")
            || tl.starts_with("wall time")
            || tl.starts_with("output:"))
    });
    !substantive
}

/// Cắt giữ đầu/đuôi chuỗi theo tỷ lệ `head_ratio` (0.1..=0.9) và chèn thông báo số ký tự đã lược.
pub fn trim_head_tail(text: &str, max_chars: usize, head_ratio: f32) -> String {
    let total = text.chars().count();
    if total <= max_chars || max_chars < 240 {
        return text.to_string();
    }
    let ratio = head_ratio.clamp(0.1, 0.9);
    let budget = max_chars.saturating_sub(120);
    let head_len = ((budget as f32) * ratio).round() as usize;
    let tail_len = budget.saturating_sub(head_len);
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(total.saturating_sub(tail_len)).collect();
    let omitted = total.saturating_sub(head.chars().count() + tail.chars().count());
    format!("{head}\n\n[... Đã lược bớt {omitted} ký tự ở giữa ...]\n\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::NormalizedToolResult;

    fn base_req() -> NormalizedCodexRequest {
        NormalizedCodexRequest {
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("t-1".into()),
            turn_id: None,
            system_instructions: Vec::new(),
            environment_context: None,
            permission_context: None,
            workspace_cwd: None,
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some("Giúp mình kiểm tra UI".into()),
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
    fn trims_head_tail_with_custom_ratio() {
        let input = format!("{}{}{}", "H".repeat(200), "M".repeat(800), "T".repeat(200));
        let out = trim_head_tail(&input, 400, 0.35);
        assert!(out.starts_with("HHH"));
        assert!(out.ends_with("TTT"));
        assert!(out.contains("Đã lược bớt"));
    }

    #[test]
    fn detects_silent_exit_1_search_no_match() {
        assert!(is_silent_search_no_match(
            Some("shell_command"),
            Some("rg foo src/"),
            "Process exited with code 1\nOutput:\n"
        ));
        assert!(!is_silent_search_no_match(
            Some("shell_command"),
            Some("rg foo src/"),
            "Process exited with code 1\nOutput:\nerror: invalid regex\n"
        ));
        assert!(!is_silent_search_no_match(
            Some("shell_command"),
            Some("cargo test"),
            "Process exited with code 1\nOutput:\n"
        ));
    }

    #[test]
    fn extracts_skill_mentions_and_summarizes_long_skill() {
        let mentions =
            extract_explicit_skill_mentions("Dùng $a11y-debugging, rồi ($codex-hub-mcp).");
        assert_eq!(mentions, vec!["a11y-debugging", "codex-hub-mcp"]);

        let long = format!(
            "# Intro\n{}\n## Section A\ntext\n### Sub B\ntext",
            "x ".repeat(800)
        );
        let out = summarize_skill_body(&long, 900, "/s/SKILL.md", Some("/s"));
        assert!(out.contains("[Mục lục các phần còn lại của SKILL.md]"));
        assert!(out.contains("- ## Section A"));
        assert!(out.contains("/s/SKILL.md"));
    }

    #[test]
    fn includes_dev_rules_env_personalization_and_safe_catalog_headers() {
        let mut req = base_req();
        req.environment_context = Some("<cwd>/repo</cwd>\n<shell>zsh</shell>".into());
        req.workspace_cwd = Some("/repo".into());
        req.developer_instructions = vec!["Luôn trả lời bằng Tiếng Việt.".into()];
        req.deferred_namespaces = vec!["gmail".into()];
        req.images.push(hub_core::NormalizedImageAttachment {
            name: "shot.png".into(),
            mime_type: "image/png".into(),
            data_url: "data:image/png;base64,AA==".into(),
            detail: None,
        });
        req.tools
            .push(NormalizedTool::Function(hub_core::NormalizedFunctionTool {
                identity: hub_core::NormalizedToolIdentity {
                    name: "exec_command".into(),
                    namespace: None,
                    qualified_name: "exec_command".into(),
                },
                description: "Chạy lệnh shell".into(),
                raw_parameters: serde_json::json!({ "type": "object", "properties": {} }),
                strict: None,
                is_tool_search: false,
            }));

        let mut input = PromptCompileInput::new(&req, true);
        input.skills.push(SkillCatalogEntry {
            name: "a11y-debugging".into(),
            description: "Kiểm tra accessibility WCAG.".into(),
        });
        input.personalization_text = Some("Người dùng: Huy.".into());
        input.selected_skills_text = Some("--- SKILL: a11y-debugging ---\nBody".into());
        let compiled = WebPromptCompiler::compile(&input);

        assert!(compiled.final_prompt.contains("[HÌNH ẢNH ĐÍNH KÈM]"));
        assert!(compiled.final_prompt.contains("Môi trường làm việc:"));
        assert!(compiled.final_prompt.contains("/repo"));
        assert!(compiled
            .final_prompt
            .contains("Một số quy ước làm việc trong dự án của mình:"));
        assert!(compiled
            .final_prompt
            .contains("Luôn trả lời bằng Tiếng Việt."));
        assert!(compiled.final_prompt.contains("Người dùng: Huy."));
        assert!(compiled.final_prompt.contains("`a11y-debugging`"));
        assert!(compiled
            .final_prompt
            .contains("Nhóm lệnh ẩn (mở khóa qua `tool_search`): gmail."));
        // Không có tool `tools.describe` / `skills.describe` trong inventory -> KHÔNG được lừa model gọi chúng.
        assert!(!compiled.final_prompt.contains("tools.describe"));
        assert!(!compiled.final_prompt.contains("skills.describe"));
    }

    #[test]
    fn adds_browser_plugin_hint_only_when_node_repl_present() {
        let mut req = base_req();
        req.tools
            .push(NormalizedTool::Function(hub_core::NormalizedFunctionTool {
                identity: hub_core::NormalizedToolIdentity {
                    name: "exec".into(),
                    namespace: Some("mcp__node_repl".into()),
                    qualified_name: "mcp__node_repl__exec".into(),
                },
                description: "Run JS".into(),
                raw_parameters: serde_json::json!({ "type": "object", "properties": {} }),
                strict: None,
                is_tool_search: false,
            }));
        let without_cua = WebPromptCompiler::compile(&PromptCompileInput::new(&req, true));
        assert!(without_cua.final_prompt.contains("browser@openai-bundled"));
        assert!(without_cua.final_prompt.contains("chrome@openai-bundled"));
        assert!(!without_cua.final_prompt.contains("mcp__cua_driver"));

        req.tools
            .push(NormalizedTool::Function(hub_core::NormalizedFunctionTool {
                identity: hub_core::NormalizedToolIdentity {
                    name: "click".into(),
                    namespace: Some("mcp__cua_driver".into()),
                    qualified_name: "mcp__cua_driver__click".into(),
                },
                description: "Click UI element".into(),
                raw_parameters: serde_json::json!({ "type": "object", "properties": {} }),
                strict: None,
                is_tool_search: false,
            }));
        let with_cua = WebPromptCompiler::compile(&PromptCompileInput::new(&req, true));
        assert!(with_cua.final_prompt.contains("mcp__cua_driver"));

        let mut deferred_req = base_req();
        deferred_req.deferred_namespaces = vec!["mcp__node_repl".into()];
        let from_deferred =
            WebPromptCompiler::compile(&PromptCompileInput::new(&deferred_req, true));
        assert!(from_deferred
            .final_prompt
            .contains("browser@openai-bundled"));
        assert!(from_deferred.final_prompt.contains("chrome@openai-bundled"));
    }

    #[test]
    fn handles_structured_json_plan_kickoff_error_recovery_and_task_anchor() {
        // 1. Structured JSON Output -> bỏ bridge tool protocol.
        let mut json_req = base_req();
        json_req.structured_json_output = true;
        json_req.structured_json_schema_name = Some("ThreadTitle".into());
        json_req.structured_json_schema_properties = vec!["title".into()];
        let json_out = WebPromptCompiler::compile(&PromptCompileInput::new(&json_req, true));
        assert!(json_out.final_prompt.contains("ThreadTitle"));
        assert!(!json_out.final_prompt.contains("[[CALL]]"));

        // 2. Plan Kickoff.
        let mut kickoff_req = base_req();
        kickoff_req.collaboration_mode = CollaborationMode::Plan;
        kickoff_req.latest_user_instruction = Some("PLEASE IMPLEMENT THIS PLAN".into());
        let kick_out = WebPromptCompiler::compile(&PromptCompileInput::new(&kickoff_req, false));
        assert!(kick_out.final_prompt.contains("KẾ HOẠCH ĐÃ ĐƯỢC DUYỆT"));

        // 3. apply_patch error recovery + sandbox escalation + TaskAnchorBuilder (>=4 bước).
        let mut err_req = base_req();
        err_req.permission_context = Some(NormalizedPermissionContext {
            sandbox_mode: NormalizedSandboxMode::WorkspaceWrite,
            approval_mechanism: NormalizedApprovalMechanism::EscalateUser,
            protected_read_only_subpaths: Vec::new(),
            has_request_permissions_tool: false,
        });
        for i in 1..=4 {
            err_req.prior_history.push(NormalizedTurn {
                id: None,
                role: NormalizedTurnRole::Assistant,
                content: format!(r#"{{"cmd":"ls step{i}"}}"#),
                is_user_text: false,
                call_id: Some(format!("c{i}")),
                tool_name: Some("exec_command".into()),
            });
        }
        err_req.trailing_tool_results.push(NormalizedToolResult {
            call_id: "c5".into(),
            tool_name: Some("apply_patch".into()),
            call_summary: Some("*** Update File: src/main.rs".into()),
            kind: hub_core::ToolResultKind::Custom,
            output: "apply_patch verification failed: Failed to find expected lines".into(),
        });
        err_req.trailing_tool_results.push(NormalizedToolResult {
            call_id: "c6".into(),
            tool_name: Some("exec_command".into()),
            call_summary: Some("curl https://example.com".into()),
            kind: hub_core::ToolResultKind::Function,
            output: "Process exited with code 1\nOutput:\nOperation not permitted".into(),
        });
        let err_out = WebPromptCompiler::compile(&PromptCompileInput::new(&err_req, false));
        assert!(err_out.final_prompt.contains("LỖI ĐỐI CHIẾU apply_patch"));
        assert!(err_out.final_prompt.contains("require_escalated"));
        assert!(err_out.final_prompt.contains("Mạch tác vụ đang làm"));
        assert!(err_out.final_prompt.contains("exec(ls step4)"));
    }

    #[test]
    fn text_only_mode_excludes_tool_protocol_and_exec_command() {
        let req = NormalizedCodexRequest {
            thread_id: Some("assistant:tg_1".into()),
            system_instructions: vec!["Môi trường cục bộ: OS: macOS (aarch64).".into()],
            latest_user_instruction: Some("chụp ảnh màn hình gửi tôi".into()),
            ..base_req()
        };

        let mut input = PromptCompileInput::new(&req, true);
        input.has_tool_executor = false;
        let turn1 = WebPromptCompiler::compile(&input);
        assert!(turn1.final_prompt.contains("[NGỮ CẢNH TRỢ LÝ]"));
        assert!(turn1.final_prompt.contains("OS: macOS"));
        assert!(!turn1.final_prompt.contains("[[CALL]]"));
        assert!(!turn1.final_prompt.contains("exec_command"));
        assert!(!turn1.final_prompt.contains("apply_patch"));

        let mut input_refresh = PromptCompileInput::new(&req, false);
        input_refresh.has_tool_executor = false;
        input_refresh.include_bridge_refresh = true;
        let turn_refresh = WebPromptCompiler::compile(&input_refresh);
        assert!(turn_refresh.final_prompt.contains("[[RESP]]"));
        assert!(!turn_refresh.final_prompt.contains("[[CALL]]"));
        assert!(!turn_refresh.final_prompt.contains("exec_command"));

        let input_with_exec = PromptCompileInput::new(&req, true);
        let compiled_with_exec = WebPromptCompiler::compile(&input_with_exec);
        assert!(compiled_with_exec.final_prompt.contains("[[CALL]]"));
        assert!(compiled_with_exec.final_prompt.contains("exec_command"));
    }

    #[test]
    fn preserves_system_instructions_and_uses_mcp_only_protocol_for_assistant_tools() {
        let mcp_tool = NormalizedTool::Function(hub_core::NormalizedFunctionTool {
            identity: hub_core::NormalizedToolIdentity {
                name: "mcp__demo__ping".into(),
                namespace: None,
                qualified_name: "mcp__demo__ping".into(),
            },
            description: "Kiểm tra kết nối MCP server.".into(),
            raw_parameters: serde_json::json!({
                "type": "object",
                "properties": { "msg": { "type": "string" } }
            }),
            strict: None,
            is_tool_search: false,
        });
        let req = NormalizedCodexRequest {
            thread_id: Some("assistant:tg_mcp".into()),
            system_instructions: vec![
                "Môi trường cục bộ: OS: macOS (aarch64).".into(),
                "Ghi nhớ: user thích trả lời ngắn gọn.".into(),
            ],
            latest_user_instruction: Some("ping thử server demo".into()),
            tools: vec![mcp_tool],
            ..base_req()
        };

        let mut assistant_in = PromptCompileInput::new(&req, true);
        assistant_in.include_system_instructions = true;
        let out = WebPromptCompiler::compile(&assistant_in);
        assert!(out.final_prompt.contains("[NGỮ CẢNH TRỢ LÝ]"));
        assert!(out.final_prompt.contains("user thích trả lời ngắn gọn"));
        assert!(out.final_prompt.contains("[CÔNG CỤ KHẢ DỤNG]"));
        assert!(out.final_prompt.contains("mcp__demo__ping"));
        assert!(!out.final_prompt.contains("apply_patch"));
        assert!(!out.final_prompt.contains("exec_command"));
        assert!(!out.final_prompt.contains("tools.describe"));

        // Đối chứng Codex CLI có tools.describe + exec_command.
        let mut codex_req = req;
        codex_req
            .tools
            .push(NormalizedTool::Function(hub_core::NormalizedFunctionTool {
                identity: hub_core::NormalizedToolIdentity {
                    name: "exec_command".into(),
                    namespace: None,
                    qualified_name: "exec_command".into(),
                },
                description: "Chạy lệnh shell".into(),
                raw_parameters: serde_json::json!({"type": "object", "properties": {}}),
                strict: None,
                is_tool_search: false,
            }));
        codex_req
            .tools
            .push(NormalizedTool::Function(hub_core::NormalizedFunctionTool {
                identity: hub_core::NormalizedToolIdentity {
                    name: "tools.describe".into(),
                    namespace: None,
                    qualified_name: "tools.describe".into(),
                },
                description: "Tra cứu schema".into(),
                raw_parameters: serde_json::json!({"type": "object", "properties": {}}),
                strict: None,
                is_tool_search: false,
            }));
        let codex_out = WebPromptCompiler::compile(&PromptCompileInput::new(&codex_req, true));
        assert!(codex_out.final_prompt.contains("apply_patch"));
        assert!(codex_out.final_prompt.contains("tools.describe"));
        assert!(!codex_out.final_prompt.contains("[NGỮ CẢNH TRỢ LÝ]"));
    }

    #[test]
    fn cross_provider_handoff_attaches_txt_only_when_supported() {
        let req = NormalizedCodexRequest {
            thread_id: Some("thr_handoff".into()),
            prior_history: vec![
                NormalizedTurn {
                    id: None,
                    role: NormalizedTurnRole::User,
                    content: "Mình đang chọn framework làm app iOS".into(),
                    tool_name: None,
                    call_id: None,
                    is_user_text: true,
                },
                NormalizedTurn {
                    id: None,
                    role: NormalizedTurnRole::Assistant,
                    content: "Bạn nên dùng SwiftUI nếu chỉ làm iOS.".into(),
                    tool_name: None,
                    call_id: None,
                    is_user_text: false,
                },
            ],
            latest_user_instruction: Some("chọn swift nhé".into()),
            ..base_req()
        };

        // Provider hỗ trợ .txt (Gemini/ChatGPT/Claude/M365) -> ép đính kèm conversation-history.txt khi handoff.
        let mut with_txt = PromptCompileInput::new(&req, true);
        with_txt.supports_document_attachments = true;
        with_txt.force_attach_history_as_document = true;
        with_txt.handoff_from_provider = Some("gemini".into());
        let out_txt = WebPromptCompiler::compile(&with_txt);
        assert_eq!(out_txt.document_attachments.len(), 1);
        assert_eq!(
            out_txt.document_attachments[0].name,
            "conversation-history.txt"
        );
        assert!(out_txt
            .final_prompt
            .contains("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]"));
        assert!(out_txt.fallback_prompt_without_documents.is_some());

        // Provider không hỗ trợ .txt (Duck.ai/AI Studio) -> không tạo file giả, nhúng inline.
        let mut inline_only = PromptCompileInput::new(&req, true);
        inline_only.supports_document_attachments = false;
        inline_only.force_attach_history_as_document = true;
        inline_only.handoff_from_provider = Some("gemini".into());
        let out_inline = WebPromptCompiler::compile(&inline_only);
        assert!(out_inline.document_attachments.is_empty());
        assert!(out_inline
            .final_prompt
            .contains("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]"));
        assert!(out_inline
            .final_prompt
            .contains("Bạn nên dùng SwiftUI nếu chỉ làm iOS."));
        assert!(out_inline.fallback_prompt_without_documents.is_none());
    }
}
