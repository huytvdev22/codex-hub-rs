//! Biên dịch `NormalizedCodexRequest` thành prompt tự nhiên ngôi "mình – bạn" kèm
//! Adaptive Re-Anchor (#223) và đóng gói `conversation-history.txt` khi Branch chat mới (#222).

use crate::templates::{
    build_bridge_refresh_card, build_unified_tool_protocol_with_catalog, PLAN_MODE_PROMPT,
    SHORT_OUTPUT_FORMAT_ANCHOR, TOOL_REMINDER_PROMPT,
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

/// Đầu vào cho `WebPromptCompiler::compile`.
#[derive(Debug, Clone)]
pub struct PromptCompileInput<'a> {
    pub normalized: &'a NormalizedCodexRequest,
    pub is_new_conversation: bool,
    pub is_windows_shell: bool,
    pub include_bridge_refresh: bool,
    pub max_prompt_chars: usize,
    pub history_attach_threshold_chars: usize,
}

impl<'a> PromptCompileInput<'a> {
    pub fn new(normalized: &'a NormalizedCodexRequest, is_new_conversation: bool) -> Self {
        Self {
            normalized,
            is_new_conversation,
            is_windows_shell: false,
            include_bridge_refresh: false,
            max_prompt_chars: DEFAULT_MAX_WEB_PROMPT_CHARS,
            history_attach_threshold_chars: DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS,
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
                let output = trim_middle(&res.output, 24_000);
                lines.push(format!(
                    "<tool_result id=\"{}\" name=\"{tool_label}\"{summary_attr}>\n{output}\n</tool_result>",
                    res.call_id
                ));
            }
            let block = lines.join("\n\n");
            metrics.tool_results = block.chars().count();
            sections.push(block);
            sections.push(TOOL_REMINDER_PROMPT.to_string());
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
                let trimmed_history = trim_middle(&history_text, 12_000);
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

        // 6. Giao thức & Catalog công cụ rút gọn ở Turn 1 (On-Demand discovery #205/#206/#209).
        if input.is_new_conversation {
            if !req.tools.is_empty() {
                let catalog = render_compact_tool_catalog(&req.tools);
                metrics.tool_declaration = catalog.chars().count();
                sections.push(catalog);
            }
            sections.push(build_unified_tool_protocol_with_catalog(
                input.is_windows_shell,
                !req.tools.is_empty(),
            ));
        } else if input.include_bridge_refresh {
            sections.push(build_bridge_refresh_card().to_string());
        } else if !has_tool_results {
            sections.push(SHORT_OUTPUT_FORMAT_ANCHOR.to_string());
        }

        let mut final_prompt = sections.join("\n\n");
        if final_prompt.chars().count() > input.max_prompt_chars {
            final_prompt = trim_middle(&final_prompt, input.max_prompt_chars);
        }
        metrics.final_prompt = final_prompt.chars().count();

        if let Some(ref mut fallback) = fallback_prompt_without_documents {
            let merged = format!("{final_prompt}\n\n{fallback}");
            *fallback = trim_middle(&merged, input.max_prompt_chars);
        }

        PromptCompileResult {
            final_prompt,
            document_attachments,
            fallback_prompt_without_documents,
            metrics,
        }
    }
}

fn render_compact_tool_catalog(tools: &[NormalizedTool]) -> String {
    let mut lines = vec![
        "[CÔNG CỤ KHẢ DỤNG — tra cứu schema chi tiết qua `tools.describe` khi cần]".to_string(),
    ];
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

fn trim_middle(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars || max_chars < 240 {
        return text.to_string();
    }
    let half = (max_chars.saturating_sub(120)) / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(total - half).collect();
    let omitted = total - head.chars().count() - tail.chars().count();
    format!("{head}\n\n[... Đã lược bớt {omitted} ký tự ở giữa ...]\n\n{tail}")
}
