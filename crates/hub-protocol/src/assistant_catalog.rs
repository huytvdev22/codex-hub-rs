//! Bộ render Tool Catalog & Tool Delta rút gọn riêng cho luồng Assistant
//! (đồng bộ `assistant-tool-catalog-renderer.ts` của `codex-chatgpt-web`).

use hub_core::{NormalizedApprovalMechanism, NormalizedPermissionContext, NormalizedTool};
use serde_json::{json, Value};

const HIDDEN_ASSISTANT_TOOLS: &[&str] = &["get_goal", "create_goal", "update_goal"];

const ASSISTANT_CORE_TOOLS: &[&str] = &[
    "exec_command",
    "async_exec",
    "apply_patch",
    "request_permissions",
    "request_user_input",
    "view_image",
    "tool_search",
    "read_file",
    "list_dir",
    "search_files",
    "grep_code",
    "memory_manage",
    "session_search",
    "skill_manage",
    "cronjob_manage",
];

/// Dữ liệu chênh lệch công cụ (và lỗi schema nếu có) giữa lượt trước và lượt hiện tại.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AssistantToolDelta {
    pub added_tools: Vec<NormalizedTool>,
    pub removed_tool_names: Vec<String>,
    pub added_deferred_namespaces: Vec<String>,
    pub removed_deferred_namespaces: Vec<String>,
    pub failed_tool_name: Option<String>,
    pub failed_error_code: Option<String>,
    pub failed_error_message: Option<String>,
}

impl AssistantToolDelta {
    pub fn is_empty(&self) -> bool {
        self.added_tools.is_empty()
            && self.removed_tool_names.is_empty()
            && self.added_deferred_namespaces.is_empty()
            && self.removed_deferred_namespaces.is_empty()
            && self.failed_tool_name.is_none()
            && self.failed_error_message.is_none()
    }
}

/// Kiểm tra namespace/tên có phải `multi_agent_v1*` cần ẩn ở Assistant không.
pub fn is_multi_agent_v1(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("multi_agent_v1") {
        rest.is_empty()
            || !rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    } else {
        false
    }
}

/// Ẩn các tool nội bộ Codex không thuộc luồng Assistant (`*_goal`, `multi_agent_v1*`).
pub fn is_hidden_assistant_tool(tool: &NormalizedTool) -> bool {
    let ident = tool.identity();
    if ident.namespace.as_deref().is_some_and(is_multi_agent_v1) {
        return true;
    }
    if is_multi_agent_v1(&ident.qualified_name) {
        return true;
    }
    let name_lower = ident.name.trim().to_ascii_lowercase();
    let qual_lower = ident.qualified_name.trim().to_ascii_lowercase();
    let bare = qual_lower.strip_prefix("functions.").unwrap_or(&qual_lower);
    HIDDEN_ASSISTANT_TOOLS
        .iter()
        .any(|h| *h == name_lower || *h == bare)
}

/// Lọc namespace ẩn khỏi danh sách Deferred.
pub fn is_hidden_deferred_namespace(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let head = trimmed.split(':').next().unwrap_or(trimmed).trim();
    is_multi_agent_v1(head)
}

/// Phân loại Core tool (in full signature + mô tả ngắn) vs Extended tool (gom tên).
pub fn is_assistant_core_tool(tool: &NormalizedTool) -> bool {
    let ident = tool.identity();
    let qual = ident.qualified_name.trim();
    if qual.contains("telegram_send_") {
        return true;
    }
    let has_ns = ident.namespace.as_deref().is_some_and(|s| !s.is_empty());
    let bare = qual.strip_prefix("functions.").unwrap_or(qual);
    ASSISTANT_CORE_TOOLS.iter().any(|core| {
        (!has_ns && ident.name.eq_ignore_ascii_case(core)) || bare.eq_ignore_ascii_case(core)
    })
}

/// Có nên mở rộng tham số `sandbox_permissions` / `justification` cho `exec_command` không.
pub fn should_expose_exec_escalation(perm: Option<&NormalizedPermissionContext>) -> bool {
    match perm {
        None => true,
        Some(p) => matches!(
            p.approval_mechanism,
            NormalizedApprovalMechanism::EscalateUser
                | NormalizedApprovalMechanism::EscalateAutoReview
        ),
    }
}

/// Xuất chữ ký tham số ngắn gọn: `(param1:type, param2?:type)` hoặc `(raw ...)`.
pub fn format_compact_param_signature(
    tool: &NormalizedTool,
    allowed_params: Option<&[&str]>,
) -> String {
    match tool {
        NormalizedTool::Custom(c) => {
            if c.identity.name.eq_ignore_ascii_case("apply_patch")
                || c.identity.qualified_name.ends_with("apply_patch")
            {
                "(raw *** Begin Patch ... *** End Patch)".to_string()
            } else {
                "(raw text)".to_string()
            }
        }
        NormalizedTool::Function(f) => {
            let Some(props) = f
                .raw_parameters
                .get("properties")
                .and_then(Value::as_object)
            else {
                return "()".to_string();
            };
            let required: Vec<&str> = f
                .raw_parameters
                .get("required")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();

            let mut parts = Vec::new();
            for (key, prop) in props {
                if let Some(allow) = allowed_params {
                    if !allow.contains(&key.as_str()) {
                        continue;
                    }
                }
                let type_label = compact_schema_type(prop);
                let opt = if required.contains(&key.as_str()) {
                    ""
                } else {
                    "?"
                };
                parts.push(format!("{key}{opt}:{type_label}"));
            }
            format!("({})", parts.join(", "))
        }
    }
}

fn compact_schema_type(prop: &Value) -> String {
    if let Some(enum_vals) = prop.get("enum").and_then(Value::as_array) {
        if (1..=4).contains(&enum_vals.len()) {
            let joined: Vec<String> = enum_vals
                .iter()
                .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "?".to_string()))
                .collect();
            return joined.join("|");
        }
    }
    match prop.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let names: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if names.is_empty() {
                "any".to_string()
            } else {
                names.join("|")
            }
        }
        _ => "any".to_string(),
    }
}

/// Mô tả ngắn Việt hóa cho 6 core tools, hoặc mô tả dòng đầu cắt tối đa 110 ký tự.
pub fn compact_short_description(
    tool: &NormalizedTool,
    perm: Option<&NormalizedPermissionContext>,
) -> String {
    let ident = tool.identity();
    let qual = ident.qualified_name.trim();
    let bare = qual.strip_prefix("functions.").unwrap_or(qual);
    let key = bare.to_ascii_lowercase();

    match key.as_str() {
        "exec_command" => {
            if should_expose_exec_escalation(perm) {
                "Chạy lệnh shell cục bộ (hỗ trợ sandbox_permissions=\"require_escalated\" kèm justification khi cần xin duyệt).".to_string()
            } else {
                "Chạy lệnh shell cục bộ trong phạm vi quyền hiện tại.".to_string()
            }
        }
        "request_permissions" => {
            "Xin quyền truy cập mạng hoặc thư mục cần thiết trước khi chạy lại lệnh.".to_string()
        }
        "apply_patch" => "Tạo, sửa hoặc xóa 1 file theo định dạng patch chuẩn.".to_string(),
        "request_user_input" => {
            "Hỏi nhanh người dùng chọn phương án hoặc nhập thêm thông tin qua Telegram.".to_string()
        }
        "tool_search" => {
            "Mở khóa các công cụ Deferred theo tên server (1 server mỗi lần).".to_string()
        }
        "view_image" => "Xem nội dung ảnh cục bộ từ đường dẫn trên máy.".to_string(),
        "memory_manage" => {
            "Đọc tìm kiếm hoặc cập nhật bộ nhớ dài hạn (add/patch/remove/search).".to_string()
        }
        "session_search" => {
            "Tìm lịch sử hội thoại cũ (FTS5), truy vết tệp/lệnh qua `file_path`, đọc lùi `before_message_id` hoặc theo `thread_id`."
                .to_string()
        }
        "skill_manage" => {
            "Tạo, sửa hoặc lưu trữ kỹ năng riêng trong ~/.codex-hub/skills/.".to_string()
        }
        "cronjob_manage" => {
            "Quản lý lịch chạy tự động (list/create/update/pause/resume/run_now/delete)."
                .to_string()
        }
        "async_exec" => {
            "Chạy lệnh dài ở nền (hỗ trợ purpose, notify_each); mặc định gom lô Fan-in & giữ mục tiêu gốc khi báo lại."
                .to_string()
        }
        _ => {
            let first = tool
                .description()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            truncate_with_ellipsis(&first, 110)
        }
    }
}

/// Rút gọn entry Deferred namespace.
pub fn format_deferred_namespace_entry(raw: &str) -> String {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with("mcp__assistant_telegram") || lower.starts_with("mcp__assistant-telegram")
    {
        return "mcp__assistant_telegram (telegram_send_file, telegram_send_photo, telegram_propose_mcp_server)".to_string();
    }
    if lower.starts_with("mcp__agent_desktop") || lower.starts_with("mcp__agent-desktop") {
        let label = normalized
            .split(':')
            .next()
            .unwrap_or("mcp__agent_desktop")
            .trim();
        return format!("{label} (chụp màn hình & điều khiển app desktop)");
    }
    if lower.starts_with("mcp__cua_driver") || lower.starts_with("mcp__cua-driver") {
        let label = normalized
            .split(':')
            .next()
            .unwrap_or("mcp__cua_driver")
            .trim();
        return format!("{label} (điều khiển GUI/browser qua accessibility tree)");
    }
    if let Some((server, desc)) = normalized.split_once(':') {
        let srv = server.trim();
        let d = desc.trim();
        if d.is_empty() {
            return srv.to_string();
        }
        return format!("{srv}: {}", truncate_with_ellipsis(d, 60));
    }
    truncate_with_ellipsis(&normalized, 80)
}

/// Render danh mục tool ở Turn 1 (`FIRST_HANDSHAKE`).
pub fn render_assistant_initial_catalog(
    tools: &[NormalizedTool],
    deferred_namespaces: &[String],
    perm: Option<&NormalizedPermissionContext>,
    allow_tools_describe: bool,
) -> String {
    let visible_tools: Vec<&NormalizedTool> = tools
        .iter()
        .filter(|t| !is_hidden_assistant_tool(t))
        .collect();
    let visible_deferred: Vec<String> = deferred_namespaces
        .iter()
        .filter(|ns| !is_hidden_deferred_namespace(ns))
        .map(|ns| format_deferred_namespace_entry(ns))
        .collect();

    if visible_tools.is_empty() && visible_deferred.is_empty() {
        return String::new();
    }

    let mut core_lines = Vec::new();
    let mut extended_names = Vec::new();

    for tool in visible_tools {
        let wire_name = &tool.identity().qualified_name;
        if is_assistant_core_tool(tool) {
            let bare = wire_name
                .strip_prefix("functions.")
                .unwrap_or(wire_name.as_str());
            let allowed: Option<&[&str]> = if bare.eq_ignore_ascii_case("exec_command") {
                if should_expose_exec_escalation(perm) {
                    Some(&["cmd", "workdir", "sandbox_permissions", "justification"])
                } else {
                    Some(&["cmd", "workdir"])
                }
            } else {
                None
            };
            let sig = format_compact_param_signature(tool, allowed);
            let desc = compact_short_description(tool, perm);
            if desc.is_empty() {
                core_lines.push(format!("- {wire_name}{sig}"));
            } else {
                core_lines.push(format!("- {wire_name}{sig}: {desc}"));
            }
        } else {
            extended_names.push(wire_name.clone());
        }
    }

    let mut lines = vec!["[CÔNG CỤ KHẢ DỤNG] (gọi qua thẻ văn bản [[CALL]] / [[PATCH]] — KHÔNG nằm trong native tools/Connectors trên server web của bạn):".to_string()];
    lines.extend(core_lines);
    if !extended_names.is_empty() {
        if allow_tools_describe {
            lines.push(format!(
                "- Công cụ phụ (gọi tools.describe({{\"names\":[...]}}) nếu cần schema): {}",
                extended_names.join(", ")
            ));
        } else {
            lines.push(format!("- Công cụ phụ: {}", extended_names.join(", ")));
        }
    }
    if !visible_deferred.is_empty() {
        lines.push(format!(
            "- Deferred (mở khóa qua tool_search, 1 server/lần): {}",
            visible_deferred.join("; ")
        ));
    }
    lines.join("\n")
}

/// Render khối `[TOOL DELTA]` hoặc `[TOOL SCHEMA FIX: <CODE>]` ở Turn 2+.
pub fn render_assistant_tool_delta(
    delta: &AssistantToolDelta,
    current_tools: &[NormalizedTool],
) -> String {
    let added_visible: Vec<&NormalizedTool> = delta
        .added_tools
        .iter()
        .filter(|t| !is_hidden_assistant_tool(t))
        .collect();
    let added_deferred: Vec<String> = delta
        .added_deferred_namespaces
        .iter()
        .filter(|ns| !is_hidden_deferred_namespace(ns))
        .map(|ns| format_deferred_namespace_entry(ns))
        .collect();
    let removed_deferred: Vec<String> = delta
        .removed_deferred_namespaces
        .iter()
        .filter(|ns| !is_hidden_deferred_namespace(ns))
        .map(|ns| format_deferred_namespace_entry(ns))
        .collect();

    let correction_specs = delta.failed_tool_name.as_deref().and_then(|failed_name| {
        let payload =
            describe_tools_payload(&[failed_name.to_string()], None, false, current_tools);
        let arr = payload.get("tools").and_then(Value::as_array)?;
        (!arr.is_empty()).then(|| Value::Array(arr.clone()))
    });

    if added_visible.is_empty()
        && delta.removed_tool_names.is_empty()
        && added_deferred.is_empty()
        && removed_deferred.is_empty()
        && correction_specs.is_none()
        && delta
            .failed_error_message
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return String::new();
    }

    let header = if delta.failed_tool_name.is_some() {
        let code = delta
            .failed_error_code
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("ERROR");
        format!("[TOOL SCHEMA FIX: {code}]")
    } else {
        "[TOOL DELTA]".to_string()
    };

    let mut lines = vec![header];
    if let Some(msg) = delta
        .failed_error_message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(msg.to_string());
    }
    for tool in added_visible {
        let wire_name = &tool.identity().qualified_name;
        let sig = format_compact_param_signature(tool, None);
        let desc = compact_short_description(tool, None);
        if desc.is_empty() {
            lines.push(format!("+ {wire_name}{sig}"));
        } else {
            lines.push(format!("+ {wire_name}{sig}: {desc}"));
        }
    }
    if !delta.removed_tool_names.is_empty() {
        lines.push(format!("- Đã gỡ: {}", delta.removed_tool_names.join(", ")));
    }
    if !added_deferred.is_empty() {
        lines.push(format!(
            "+ Deferred mới (gọi [[CALL]]{{\"name\":\"tool_search\",\"arguments\":{{\"query\":\"<tên_server>\"}}}}[[/CALL]] trong [[RESP]] để mở khóa): {}",
            added_deferred.join("; ")
        ));
    }
    if !removed_deferred.is_empty() {
        lines.push(format!("- Deferred đã gỡ: {}", removed_deferred.join("; ")));
    }
    if let Some(specs) = correction_specs {
        let json_str = serde_json::to_string(&specs).unwrap_or_else(|_| "[]".to_string());
        lines.push(format!("```json\n{json_str}\n```"));
    }

    lines.join("\n")
}

/// Tạo JSON payload mô tả schema công cụ cho `tools.describe` và `[TOOL SCHEMA FIX]`.
pub fn describe_tools_payload(
    names: &[String],
    query: Option<&str>,
    list_all: bool,
    current_tools: &[NormalizedTool],
) -> Value {
    let visible: Vec<&NormalizedTool> = current_tools
        .iter()
        .filter(|t| !is_hidden_assistant_tool(t))
        .collect();

    let query_lower = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let matched: Vec<Value> = visible
        .into_iter()
        .filter(|t| {
            let ident = t.identity();
            let qual_lower = ident.qualified_name.to_ascii_lowercase();
            let name_lower = ident.name.to_ascii_lowercase();
            let bare_lower = qual_lower.strip_prefix("functions.").unwrap_or(&qual_lower);
            if !names.is_empty() {
                return names.iter().any(|want| {
                    let wl = want.trim().to_ascii_lowercase();
                    let wb = wl.strip_prefix("functions.").unwrap_or(&wl);
                    wl == qual_lower || wl == name_lower || wb == bare_lower
                });
            }
            if let Some(ref q) = query_lower {
                let desc_lower = t.description().to_ascii_lowercase();
                return qual_lower.contains(q) || name_lower.contains(q) || desc_lower.contains(q);
            }
            list_all
        })
        .map(|t| match t {
            NormalizedTool::Function(f) => json!({
                "kind": "function",
                "name": f.identity.qualified_name,
                "description": f.description,
                "parameters": f.raw_parameters,
            }),
            NormalizedTool::Custom(c) => json!({
                "kind": "custom",
                "name": c.identity.qualified_name,
                "description": c.description,
                "format": c.format,
            }),
        })
        .collect();

    json!({
        "count": matched.len(),
        "tools": matched,
    })
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let head: String = text.chars().take(keep).collect();
    format!("{}…", head.trim_end())
}
