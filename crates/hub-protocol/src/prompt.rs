//! Biên dịch `NormalizedCodexRequest` thành prompt tự nhiên ngôi "mình – bạn" kèm
//! Adaptive Re-Anchor (#223) và đóng gói `conversation-history.txt` khi Branch chat mới (#222).

use crate::templates::{
    build_bridge_refresh_card, build_mcp_bridge_refresh_card, build_mcp_only_tool_protocol,
    build_text_only_bridge_refresh_card, build_text_only_chat_protocol,
    build_unified_tool_protocol_with_catalog, MCP_TOOL_REMINDER_PROMPT, PLAN_MODE_PROMPT,
    SHORT_OUTPUT_FORMAT_ANCHOR, TEXT_ONLY_OUTPUT_FORMAT_ANCHOR, TOOL_REMINDER_PROMPT,
};
use hub_core::{
    CollaborationMode, NormalizedCodexRequest, NormalizedDocumentAttachment,
    NormalizedPermissionContext, NormalizedSandboxMode, NormalizedTool, NormalizedTurn,
    NormalizedTurnRole,
};

pub const DEFAULT_MAX_WEB_PROMPT_CHARS: usize = 95_000;
pub const DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS: usize = 24_000;
pub const REANCHOR_TURNS_THRESHOLD: u32 = 8;
pub const REANCHOR_TOKENS_THRESHOLD: usize = 20_000;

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

/// Mục mô tả kỹ năng rút gọn cho `skills.describe` ở Turn 1.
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
    pub max_prompt_chars: usize,
    pub history_attach_threshold_chars: usize,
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
            max_prompt_chars: DEFAULT_MAX_WEB_PROMPT_CHARS,
            history_attach_threshold_chars: DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS,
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

/// Bộ biên dịch prompt thống nhất cho mọi Web Adapter.
pub struct WebPromptCompiler;

impl WebPromptCompiler {
    /// Biên dịch request thành prompt ngôi **"mình – bạn"** User-first (#162).
    pub fn compile(input: &PromptCompileInput<'_>) -> PromptCompileResult {
        let req = input.normalized;
        let mut sections = Vec::new();
        let mut metrics = PromptSectionMetrics::default();
        let mut document_attachments = Vec::new();
        let mut fallback_prompt_without_documents = None;

        let has_tool_results = !req.trailing_tool_results.is_empty();
        let use_tool_protocol = input.has_tool_executor || !req.tools.is_empty();
        let has_coding_shell_or_patch = has_coding_shell_or_patch_tool(&req.tools);

        // 1. User-first ở Turn 1: đưa yêu cầu chính của người dùng lên mở đầu tự nhiên.
        if !has_tool_results {
            if let Some(user_text) = &req.latest_user_instruction {
                let user_block = user_text.trim();
                if !user_block.is_empty() {
                    metrics.user_request = user_block.chars().count();
                    sections.push(user_block.to_string());
                }
            }
        }

        // 2. Trailing tool results kèm `call_summary` để tránh nhầm khi batch nhiều lệnh (#208).
        if has_tool_results {
            let mut lines = Vec::new();
            for res in &req.trailing_tool_results {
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
                    "<tool_result id=\"{}\" name=\"{tool_label}\"{summary_attr}>\n{output}{no_match_note}\n</tool_result>",
                    res.call_id
                ));
            }
            let block = lines.join("\n\n");
            metrics.tool_results = block.chars().count();
            sections.push(block);
            let reminder = if has_coding_shell_or_patch {
                TOOL_REMINDER_PROMPT
            } else {
                MCP_TOOL_REMINDER_PROMPT
            };
            sections.push(reminder.to_string());
        }

        // 3. Lịch sử hội thoại khi mở cuộc trò chuyện mới kế thừa phiên cũ (Branch #222).
        if input.is_new_conversation && !req.prior_history.is_empty() {
            let history_text = render_history(&req.prior_history);
            metrics.history = history_text.chars().count();

            if history_text.chars().count() > input.history_attach_threshold_chars {
                let original_chars = history_text.chars().count();
                document_attachments.push(NormalizedDocumentAttachment {
                    name: "conversation-history.txt".to_string(),
                    mime_type: "text/plain; charset=utf-8".to_string(),
                    bytes: history_text.as_bytes().to_vec(),
                    kind: Some("conversation_history".to_string()),
                    original_chars: Some(original_chars),
                });
                sections.push(
                    "Mình có đính kèm tệp `conversation-history.txt` chứa ngữ cảnh các lượt trước để bạn nắm mạch nhé."
                        .to_string(),
                );
                let trimmed_history = trim_head_tail(&history_text, 12_000, 0.35);
                fallback_prompt_without_documents = Some(format!(
                    "[NGỮ CẢNH RÚT GỌN TỪ CÁC LƯỢT TRƯỚC]\n{trimmed_history}"
                ));
            } else {
                sections.push(format!("[NGỮ CẢNH CÁC LƯỢT TRƯỚC]\n{history_text}"));
            }
        }

        // 4. Quyền hạn ngắn gọn (chỉ gửi khi Turn 1 hoặc Re-Anchor).
        if input.is_new_conversation || input.include_bridge_refresh {
            if let Some(perm) = &req.permission_context {
                let hint = format_permission_hint(perm);
                metrics.developer_instructions += hint.chars().count();
                sections.push(hint);
            }
        }

        // 5. Chế độ Plan Mode nếu đang bật.
        if req.collaboration_mode == CollaborationMode::Plan && input.is_new_conversation {
            sections.push(PLAN_MODE_PROMPT.to_string());
        }

        // 6. Phân tách rõ chế độ có tool executor vs chat văn bản thuần, và luôn giữ ngữ cảnh trợ lý khi được yêu cầu.
        if !use_tool_protocol {
            if input.is_new_conversation && !req.system_instructions.is_empty() {
                let sys_block = format!(
                    "[NGỮ CẢNH TRỢ LÝ]\n{}",
                    req.system_instructions.join("\n\n")
                );
                metrics.developer_instructions += sys_block.chars().count();
                sections.push(sys_block);
            }
            if input.is_new_conversation {
                sections.push(build_text_only_chat_protocol());
            } else if input.include_bridge_refresh {
                sections.push(build_text_only_bridge_refresh_card().to_string());
            } else if !has_tool_results {
                sections.push(TEXT_ONLY_OUTPUT_FORMAT_ANCHOR.to_string());
            }
        } else if input.is_new_conversation {
            if !req.tools.is_empty() {
                let catalog = render_compact_tool_catalog(&req.tools, has_coding_shell_or_patch);
                metrics.tool_declaration = catalog.chars().count();
                sections.push(catalog);
            }
            if !input.skills.is_empty() {
                let skills_catalog = render_compact_skill_catalog(&input.skills);
                metrics.developer_instructions += skills_catalog.chars().count();
                sections.push(skills_catalog);
            }
            if has_coding_shell_or_patch {
                sections.push(build_unified_tool_protocol_with_catalog(
                    input.is_windows_shell,
                    !req.tools.is_empty(),
                ));
            } else {
                sections.push(build_mcp_only_tool_protocol());
            }
            if input.include_system_instructions && !req.system_instructions.is_empty() {
                let sys_block = format!(
                    "[NGỮ CẢNH TRỢ LÝ]\n{}",
                    req.system_instructions.join("\n\n")
                );
                metrics.developer_instructions += sys_block.chars().count();
                sections.push(sys_block);
            }
        } else if input.include_bridge_refresh {
            let card = if has_coding_shell_or_patch {
                build_bridge_refresh_card()
            } else {
                build_mcp_bridge_refresh_card()
            };
            sections.push(card.to_string());
        } else if !has_tool_results {
            sections.push(SHORT_OUTPUT_FORMAT_ANCHOR.to_string());
        }

        let mut final_prompt = sections.join("\n\n");
        if final_prompt.chars().count() > input.max_prompt_chars {
            final_prompt = trim_head_tail(&final_prompt, input.max_prompt_chars, 0.55);
        }
        metrics.final_prompt = final_prompt.chars().count();

        if let Some(ref mut fallback) = fallback_prompt_without_documents {
            let merged = format!("{final_prompt}\n\n{fallback}");
            *fallback = trim_head_tail(&merged, input.max_prompt_chars, 0.55);
        }

        PromptCompileResult {
            final_prompt,
            document_attachments,
            fallback_prompt_without_documents,
            metrics,
        }
    }
}

fn has_coding_shell_or_patch_tool(tools: &[NormalizedTool]) -> bool {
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

fn render_compact_tool_catalog(tools: &[NormalizedTool], include_describe_hint: bool) -> String {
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

fn render_history(turns: &[NormalizedTurn]) -> String {
    turns
        .iter()
        .map(|turn| {
            let role = match turn.role {
                NormalizedTurnRole::User => "User",
                NormalizedTurnRole::Assistant => "Assistant",
                NormalizedTurnRole::Developer => "Note",
                NormalizedTurnRole::Tool => "ToolResult",
            };
            format!("[{role}]\n{}", turn.content)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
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

fn render_compact_skill_catalog(skills: &[SkillCatalogEntry]) -> String {
    let mut lines = vec![
        "[KỸ NĂNG KHẢ DỤNG — tra cứu hướng dẫn chi tiết qua `skills.describe` khi cần]".to_string(),
    ];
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
    // Kiểm tra phần stdout thực có rỗng không (bỏ qua dòng header Exit code / Wall time / Output:).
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
    fn includes_skills_describe_catalog_on_new_conversation() {
        let req = NormalizedCodexRequest {
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("t-skill".into()),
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
        };
        let mut input = PromptCompileInput::new(&req, true);
        input.skills.push(SkillCatalogEntry {
            name: "a11y-debugging".into(),
            description: "Kiểm tra accessibility WCAG.".into(),
        });
        let compiled = WebPromptCompiler::compile(&input);
        assert!(compiled.final_prompt.contains("skills.describe"));
        assert!(compiled.final_prompt.contains("`a11y-debugging`"));

        // Kiểm tra guard exit 1 tích hợp trong WebPromptCompiler.
        let mut req_res = req;
        req_res.latest_user_instruction = None;
        req_res.trailing_tool_results.push(NormalizedToolResult {
            call_id: "c1".into(),
            tool_name: Some("exec_command".into()),
            kind: hub_core::ToolResultKind::Function,
            output: "Exit code: 1\nWall time: 0.1s\nOutput:\n".into(),
            call_summary: Some("rg MissingSymbol crates/".into()),
        });
        let compiled_res = WebPromptCompiler::compile(&PromptCompileInput::new(&req_res, false));
        assert!(compiled_res
            .final_prompt
            .contains("không phải lỗi thực thi"));
    }

    #[test]
    fn text_only_mode_excludes_tool_protocol_and_exec_command() {
        let req = NormalizedCodexRequest {
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("assistant:tg_1".into()),
            turn_id: None,
            workspace_cwd: None,
            environment_context: None,
            permission_context: None,
            system_instructions: vec!["Môi trường cục bộ: OS: macOS (aarch64).".into()],
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some("chụp ảnh màn hình gửi tôi".into()),
            trailing_tool_results: Vec::new(),
            tools: Vec::new(),
            deferred_namespaces: Vec::new(),
            execution_policy: hub_core::NormalizedExecutionPolicy::default(),
            collaboration_mode: CollaborationMode::Default,
            images: Vec::new(),
            structured_json_output: false,
            structured_json_schema_name: None,
            structured_json_schema_properties: Vec::new(),
        };

        // Turn 1: text-only
        let mut input = PromptCompileInput::new(&req, true);
        input.has_tool_executor = false;
        let turn1 = WebPromptCompiler::compile(&input);
        assert!(turn1.final_prompt.contains("[NGỮ CẢNH TRỢ LÝ]"));
        assert!(turn1.final_prompt.contains("OS: macOS"));
        assert!(turn1.final_prompt.contains("<webResponse>"));
        assert!(!turn1.final_prompt.contains("<tool_call>"));
        assert!(!turn1.final_prompt.contains("exec_command"));
        assert!(!turn1.final_prompt.contains("apply_patch"));

        // Turn 2: refresh card & short anchor
        let mut input_refresh = PromptCompileInput::new(&req, false);
        input_refresh.has_tool_executor = false;
        input_refresh.include_bridge_refresh = true;
        let turn_refresh = WebPromptCompiler::compile(&input_refresh);
        assert!(turn_refresh.final_prompt.contains("<webResponse>"));
        assert!(!turn_refresh.final_prompt.contains("<tool_call>"));
        assert!(!turn_refresh.final_prompt.contains("exec_command"));

        let mut input_anchor = PromptCompileInput::new(&req, false);
        input_anchor.has_tool_executor = false;
        let turn_anchor = WebPromptCompiler::compile(&input_anchor);
        assert!(turn_anchor.final_prompt.contains("<webResponse>"));
        assert!(!turn_anchor.final_prompt.contains("<tool_call>"));
        assert!(!turn_anchor.final_prompt.contains("exec_command"));

        // Format retry text-only
        for code in [
            hub_core::WebProtocolErrorCode::CannedRefusal,
            hub_core::WebProtocolErrorCode::MissingTransportFence,
            hub_core::WebProtocolErrorCode::MissingResponseEnvelope,
        ] {
            let retry = crate::templates::build_format_retry_prompt_with_mode(
                code,
                "chi tiết lỗi",
                false,
                false,
            );
            assert!(
                !retry.contains("<tool_call>") && !retry.contains("exec_command"),
                "retry text-only không được chứa thẻ lệnh: {retry}"
            );
        }

        // Đối chứng: khi có tool executor, Turn 1 vẫn bơm đầy đủ giao thức cầu nối
        let input_with_exec = PromptCompileInput::new(&req, true);
        let compiled_with_exec = WebPromptCompiler::compile(&input_with_exec);
        assert!(compiled_with_exec.final_prompt.contains("<tool_call>"));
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
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("assistant:tg_mcp".into()),
            turn_id: None,
            workspace_cwd: None,
            environment_context: None,
            permission_context: None,
            system_instructions: vec![
                "Môi trường cục bộ: OS: macOS (aarch64).".into(),
                "Ghi nhớ: user thích trả lời ngắn gọn.".into(),
            ],
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some("ping thử server demo".into()),
            trailing_tool_results: Vec::new(),
            tools: vec![mcp_tool],
            deferred_namespaces: Vec::new(),
            execution_policy: hub_core::NormalizedExecutionPolicy::default(),
            collaboration_mode: CollaborationMode::Default,
            images: Vec::new(),
            structured_json_output: false,
            structured_json_schema_name: None,
            structured_json_schema_properties: Vec::new(),
        };

        // Assistant + MCP tools: giữ system_instructions, dùng MCP-only protocol.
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

        // Assistant MCP tool_result: dùng MCP_TOOL_REMINDER_PROMPT (không nhắc sửa file).
        let mut res_req = req.clone();
        res_req.latest_user_instruction = None;
        res_req.trailing_tool_results.push(NormalizedToolResult {
            call_id: "call_1".into(),
            tool_name: Some("mcp__demo__ping".into()),
            kind: hub_core::ToolResultKind::Function,
            output: "pong".into(),
            call_summary: Some("MCP ping".into()),
        });
        let mut res_in = PromptCompileInput::new(&res_req, false);
        res_in.include_system_instructions = true;
        let res_out = WebPromptCompiler::compile(&res_in);
        assert!(!res_out.final_prompt.contains("sửa file mỗi lượt 1 file"));
        assert!(res_out.final_prompt.contains("công cụ MCP"));

        // Đối chứng Codex CLI: include_system_instructions = false, có exec_command/apply_patch.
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
        let codex_out = WebPromptCompiler::compile(&PromptCompileInput::new(&codex_req, true));
        assert!(codex_out.final_prompt.contains("apply_patch"));
        assert!(codex_out.final_prompt.contains("tools.describe"));
        assert!(!codex_out.final_prompt.contains("[NGỮ CẢNH TRỢ LÝ]"));
    }
}
