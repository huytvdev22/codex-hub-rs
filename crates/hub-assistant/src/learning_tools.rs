//! Bộ công cụ nội bộ tự học & tự động hóa cho `hub-assistant` (0 tốn lượt LLM nền):
//! - `memory_manage`: add / patch / remove / search (SQLite FTS5 bỏ dấu Tiếng Việt + archive.md)
//! - `session_search`: tìm kiếm hội thoại cũ (FTS5, hạ hạng `cron`) & đọc cửa sổ tin nhắn (L1/L2)
//! - `skill_manage`: create / patch / delete (lưu trữ `.archive/`, chỉ trong `~/.codex-hub/skills/`)
//! - `cronjob_manage`: list / create / update / pause / resume / run_now / delete

use crate::media_inbox::ChatAttachment;
use crate::memory::{MemoryFilesStore, MemoryTab};
use crate::scheduler::{
    execute_schedule_job, NewScheduleInput, ScheduleDeliverySink, ScheduleStore,
};
use crate::skills::SkillsManager;
use crate::store::{AssistantStore, ContextEdgeInput};
use crate::AssistantService;
use serde_json::{json, Value};
use std::sync::Arc;

pub const TOOL_MEMORY_MANAGE: &str = "memory_manage";
pub const TOOL_SESSION_SEARCH: &str = "session_search";
pub const TOOL_SKILL_MANAGE: &str = "skill_manage";
pub const TOOL_CRONJOB_MANAGE: &str = "cronjob_manage";
pub const TOOL_ASK_AGENT: &str = "ask_agent";

pub fn is_learning_or_cron_tool(bare_name: &str) -> bool {
    matches!(
        bare_name.to_ascii_lowercase().as_str(),
        TOOL_MEMORY_MANAGE
            | TOOL_SESSION_SEARCH
            | TOOL_SKILL_MANAGE
            | TOOL_CRONJOB_MANAGE
            | TOOL_ASK_AGENT
    )
}

/// Dựng schema công cụ `ask_agent` (chỉ bật khi chuyên gia hiện tại có `allow_delegate = true` và `delegation_depth == 0`).
pub fn build_ask_agent_tool_schema(
    current_agent_id: &str,
    agents: &[crate::agents::AgentProfile],
) -> Option<Value> {
    let peers: Vec<&crate::agents::AgentProfile> = agents
        .iter()
        .filter(|a| !a.id.eq_ignore_ascii_case(current_agent_id))
        .collect();
    if peers.is_empty() {
        return None;
    }
    let roster: Vec<String> = peers
        .iter()
        .map(|a| {
            let desc = if a.description.trim().is_empty() {
                a.name.as_str()
            } else {
                a.description.trim()
            };
            format!("`{}` ({} {} — {desc})", a.id, a.text_glyph(), a.name)
        })
        .collect();
    Some(json!({
        "type": "function",
        "name": TOOL_ASK_AGENT,
        "description": format!(
            "Ủy quyền tác vụ con đúng chuyên môn cho đồng nghiệp trong Đội ngũ Chuyên gia (chạy bằng bộ nhớ riêng, skills Codex Hub riêng và công cụ của họ, trả báo cáo về cho bạn; giữ liền mạch ngữ cảnh tạm thời trong cùng phiên chat này nên có thể trao đổi nối tiếp nhiều lượt). Mặc định chạy đồng bộ (chờ lấy kết quả ngay cho việc ngắn); đặt `background: true` để giao chạy nền KHÔNG chặn luồng chat chính (hợp với tác vụ dài > 30s hoặc giao nhiều chuyên gia làm song song — hệ thống tự gom fan-in và đánh thức luồng chat này khi xong). Các chuyên gia khả dụng: {}.",
            roster.join("; ")
        ),
        "parameters": {
            "type": "object",
            "required": ["agent", "task"],
            "properties": {
                "agent": {
                    "type": "string",
                    "description": "Mã chuyên gia hoặc @handle đích đã tạo (dùng hub_control action list_agents để xem danh sách; mặc định có `default`)."
                },
                "task": {
                    "type": "string",
                    "description": "Yêu cầu cụ thể kèm đầy đủ ngữ cảnh đầu vào để chuyên gia đích xử lý độc lập."
                },
                "background": {
                    "type": "boolean",
                    "description": "Đặt true để giao chuyên gia chạy nền KHÔNG chặn luồng chat chính (kết quả tự động báo về đúng luồng chat này khi hoàn tất). Mặc định false."
                },
                "notify_each": {
                    "type": "boolean",
                    "description": "Chỉ áp dụng khi background=true: đặt true để báo ngay khi riêng chuyên gia này xong thay vì gom chờ cả lô fan-in."
                }
            }
        }
    }))
}

/// Dựng schema siêu gọn (giữ prompt Turn 1 sạch, tương thích `AssistantToolCatalog`).
pub fn build_learning_tool_schemas(
    memory_enabled: bool,
    allow_memory_write: bool,
    skills_enabled: bool,
    include_session_search: bool,
    include_cron: bool,
) -> Vec<Value> {
    let mut tools = Vec::new();
    if memory_enabled {
        let desc = if allow_memory_write {
            "Tìm kiếm hoặc tự cập nhật bộ nhớ 2 tầng Markdown (`profile` = hồ sơ chung người dùng; `playbook` & `notes` = kinh nghiệm nghề và ghi chú riêng cô lập của chuyên gia đang trực)."
        } else {
            "Tìm kiếm bộ nhớ dài hạn (chế độ chỉ đọc trong phiên tự động)."
        };
        tools.push(json!({
            "type": "function",
            "name": TOOL_MEMORY_MANAGE,
            "description": desc,
            "parameters": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["add", "patch", "remove", "search"] },
                    "target": { "type": "string", "enum": ["notes", "playbook", "preferences", "profile"] },
                    "content": { "type": "string", "description": "Nội dung cần thêm/thay thế." },
                    "old_text": { "type": "string", "description": "Đoạn cũ để khớp sửa/xóa." },
                    "tag": { "type": "string", "description": "Nhãn chủ đề ngắn (vd work, personal)." },
                    "query": { "type": "string", "description": "Từ khóa tìm kiếm khi action=search." }
                }
            }
        }));
    }
    if include_session_search {
        tools.push(json!({
            "type": "function",
            "name": TOOL_SESSION_SEARCH,
            "description": "Tìm kiếm lịch sử hội thoại cũ bằng FTS5 (hỗ trợ Tiếng Việt không dấu), truy vết tệp/lệnh qua đồ thị tác động (`file_path`), đọc lùi (`before_message_id`) hoặc đọc quanh `around_message_id` — kèm tóm tắt tool đã chạy và xuyên lên nhánh cha khi fork.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Từ khóa tìm kiếm (bỏ trống để liệt kê các thread gần nhất hoặc tin mới nhất trong thread_id)." },
                    "thread_id": { "type": "string", "description": "ID thread cần đọc chi tiết hoặc giới hạn tìm kiếm." },
                    "file_path": { "type": "string", "description": "Đường dẫn hoặc tên tệp/lệnh cần truy vết theo đồ thị tác động (MODIFIED_FILE / READ_FILE / TOOL_ERROR)." },
                    "before_message_id": { "type": "integer", "description": "Đọc lùi các tin nhắn cũ hơn message_id này trong thread_id." },
                    "around_message_id": { "type": "integer", "description": "Đọc ±5 tin nhắn quanh message_id." },
                    "include_tools": { "type": "boolean", "description": "Đính kèm tóm tắt công cụ đã chạy và tệp đã sửa của từng lượt (mặc định true)." },
                    "include_lineage": { "type": "boolean", "description": "Tự động tra cứu xuyên lên nhánh hội thoại cha nếu thread được fork (mặc định true)." },
                    "limit": { "type": "integer", "description": "Số kết quả tối đa (1..15)." }
                }
            }
        }));
    }
    if skills_enabled && allow_memory_write {
        tools.push(json!({
            "type": "function",
            "name": TOOL_SKILL_MANAGE,
            "description": "Tạo, sửa hoặc lưu trữ kỹ năng riêng (SKILL.md) trong ~/.codex-hub/skills/.",
            "parameters": {
                "type": "object",
                "required": ["action", "name"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "patch", "delete"] },
                    "name": { "type": "string", "description": "Tên skill chữ thường a-z, số, dấu gạch ngang." },
                    "description": { "type": "string", "description": "Mô tả 1 dòng <= 120 ký tự (bắt buộc khi create)." },
                    "content": { "type": "string", "description": "Nội dung hướng dẫn Markdown khi create." },
                    "old_text": { "type": "string", "description": "Đoạn cũ cần thay thế khi patch." },
                    "new_text": { "type": "string", "description": "Đoạn mới khi patch." }
                }
            }
        }));
    }
    if include_cron && allow_memory_write {
        tools.push(json!({
            "type": "function",
            "name": TOOL_CRONJOB_MANAGE,
            "description": "Quản lý lịch chạy tự động (list/create/update/pause/resume/run_now/delete).",
            "parameters": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "update", "pause", "resume", "run_now", "delete"] },
                    "id": { "type": "string", "description": "ID job (bắt buộc trừ list/create)." },
                    "title": { "type": "string", "description": "Tên ngắn gọn của lịch chạy." },
                    "cronOrTime": { "type": "string", "description": "Cron 5 trường ('0 8 * * *'), interval ('every 2h', '30m') hoặc ISO ('2026-12-23T08:00')." },
                    "prompt": { "type": "string", "description": "Yêu cầu Assistant sẽ chạy khi đến giờ." },
                    "timezone": { "type": "string", "description": "Múi giờ (mặc định Asia/Ho_Chi_Minh)." },
                    "preScript": { "type": "string", "description": "Tên file .mjs trong ~/.codex-hub/scripts/ (chạy bằng Node.js; không nhận lệnh shell thô)." },
                    "preCommand": { "type": "string", "description": "Lệnh shell/PowerShell inline chạy trước khi gọi AI (chỉ hoạt động khi allowExec=true)." },
                    "replyToCurrentThread": { "type": "boolean", "description": "Mặc định true khi tạo từ Desktop chat để gửi kết quả thẳng về luồng hiện tại; false để tách luồng CRON riêng." },
                    "targetThreadId": { "type": "string", "description": "ID thread đích cụ thể để gửi kết quả (tùy chọn)." },
                    "agentId": { "type": "string", "description": "Mã chuyên gia phụ trách chạy lịch này (tùy chọn; mặc định dùng chuyên gia default)." },
                    "allowExec": { "type": "boolean", "description": "Cho phép phiên Cron chạy exec_command / preCommand (chỉ bật được khi phiên hiện tại đang bật Full access; mặc định false)." },
                    "deliveryMode": { "type": "string", "enum": ["telegram", "desktop_only"] },
                    "graceMinutes": { "type": "integer", "description": "Cửa sổ chạy bù theo phút (0 = bỏ qua nếu lỡ)." }
                }
            }
        }));
    }
    tools
}

pub fn execute_memory_manage(
    memory: &MemoryFilesStore,
    store: &Arc<AssistantStore>,
    args: &Value,
    allow_write: bool,
) -> Result<String, String> {
    execute_memory_manage_with_thread(memory, store, args, allow_write, None)
}

pub fn execute_memory_manage_with_thread(
    memory: &MemoryFilesStore,
    store: &Arc<AssistantStore>,
    args: &Value,
    allow_write: bool,
    thread_id: Option<&str>,
) -> Result<String, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let tab = args
        .get("target")
        .and_then(Value::as_str)
        .and_then(MemoryTab::parse)
        .unwrap_or(MemoryTab::Notes);

    if action == "search" {
        let query = args.get("query").and_then(Value::as_str).unwrap_or("");
        let tag = args.get("tag").and_then(Value::as_str);
        let tab_filter = args
            .get("target")
            .and_then(Value::as_str)
            .and_then(MemoryTab::parse);
        let hits = store
            .search_memory_fts_scoped(query, memory.agent_id(), tab_filter, tag, 12)
            .map_err(|e| e.to_string())?;
        if hits.is_empty() {
            return Ok("Không tìm thấy mục bộ nhớ nào phù hợp.".to_string());
        }
        let lines: Vec<String> = hits
            .into_iter()
            .map(|h| {
                let tag_part = if h.tag.is_empty() {
                    String::new()
                } else {
                    format!(" [#{}]", h.tag)
                };
                let status_badge = if h.status.eq_ignore_ascii_case("superseded") {
                    " [superseded]"
                } else {
                    ""
                };
                format!("- [{}]{tag_part}{status_badge} {}", h.tab, h.content)
            })
            .collect();
        return Ok(format!(
            "Kết quả tìm bộ nhớ ({} mục):\n{}",
            lines.len(),
            lines.join("\n")
        ));
    }

    if !allow_write {
        return Err("Phiên tự động (cron) không được phép ghi/sửa bộ nhớ dài hạn.".to_string());
    }

    let result = match action.as_str() {
        "add" => {
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let tag = args.get("tag").and_then(Value::as_str);
            memory.add_entry(tab, content, tag)?
        }
        "patch" => {
            let old_text = args.get("old_text").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let out = memory.patch_entry(tab, old_text, content)?;
            if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
                let target_key = format!("memory:{}:{}", tab.file_name(), content.trim());
                let detail = format!("replaces: {}", old_text.trim());
                let _ = store.record_context_edges(
                    tid,
                    None,
                    &[ContextEdgeInput {
                        edge_type: "SUPERSEDES",
                        target_key: &target_key,
                        detail: Some(&detail),
                    }],
                );
            }
            out
        }
        "remove" => {
            let old_text = args.get("old_text").and_then(Value::as_str).unwrap_or("");
            memory.remove_entry(tab, old_text)?
        }
        other => {
            return Err(format!(
                "action `{other}` không hợp lệ cho memory_manage (dùng add, patch, remove hoặc search)."
            ));
        }
    };
    let _ = store.sync_memory_index(true);
    Ok(result)
}

/// Rút gọn hoạt động kỹ thuật (`tool_summary` JSON + `attachments`) của 1 tin nhắn Assistant.
pub fn summarize_message_tool_activity(
    tool_summary_raw: Option<&str>,
    attachments: &[ChatAttachment],
    max_chars: usize,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(raw) = tool_summary_raw.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(val) = serde_json::from_str::<Value>(raw) {
            if let Some(obj) = val.as_object() {
                if obj
                    .get("interrupted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    parts.push("bị gián đoạn (có checkpoint)".to_string());
                }
                if let Some(files) = obj.get("changedFiles").and_then(Value::as_array) {
                    let list: Vec<String> = files
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(6)
                        .map(ToOwned::to_owned)
                        .collect();
                    if !list.is_empty() {
                        parts.push(format!("files đã sửa: {}", list.join(", ")));
                    }
                }
                if let Some(tools) = obj.get("tools").and_then(Value::as_array) {
                    if let Some(t_note) = format_tool_events_compact(tools) {
                        parts.push(t_note);
                    }
                }
            } else if let Some(tools) = val.as_array() {
                if let Some(t_note) = format_tool_events_compact(tools) {
                    parts.push(t_note);
                }
            }
        }
    }
    if !attachments.is_empty() {
        let names: Vec<String> = attachments
            .iter()
            .take(4)
            .map(|a| a.file_name.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !names.is_empty() {
            parts.push(format!("đính kèm: {}", names.join(", ")));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(" | ");
    if joined.chars().count() <= max_chars {
        Some(joined)
    } else {
        let head: String = joined.chars().take(max_chars.saturating_sub(3)).collect();
        Some(format!("{head}..."))
    }
}

fn compact_tool_target_for_summary(name: &str, raw_target: &str) -> String {
    let trimmed = raw_target.trim();
    let is_file_tool = matches!(
        name.to_ascii_lowercase().as_str(),
        "read_file" | "apply_patch" | "write_file" | "edit_file" | "view_image"
    );
    let looks_like_path = (trimmed.starts_with('/') || trimmed.starts_with("~/"))
        && !trimmed.contains(char::is_whitespace)
        && !trimmed.contains('|')
        && !trimmed.contains(';')
        && !trimmed.contains("&&");

    let compact = if is_file_tool || looks_like_path {
        let normalized = trimmed.replace('\\', "/");
        let without_trailing = normalized.trim_end_matches('/');
        let parts: Vec<&str> = without_trailing
            .split('/')
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 2 {
            format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
        } else if let Some(last) = parts.last() {
            (*last).to_string()
        } else {
            without_trailing.to_string()
        }
    } else {
        trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
    };

    if compact.chars().count() <= 48 {
        return compact;
    }
    if is_file_tool || looks_like_path {
        let chars: Vec<char> = compact.chars().collect();
        let head: String = chars.iter().take(18).collect();
        let tail: String = chars.iter().skip(chars.len().saturating_sub(27)).collect();
        format!("{head}…{tail}")
    } else {
        let head: String = compact.chars().take(45).collect();
        format!("{head}...")
    }
}

fn format_tool_events_compact(tools: &[Value]) -> Option<String> {
    let mut grouped: Vec<(String, usize)> = Vec::new();
    let mut total_calls = 0usize;
    for ev in tools {
        let name = ev
            .get("toolName")
            .or_else(|| ev.get("tool_name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            continue;
        }
        total_calls += 1;
        let ok = ev.get("ok").and_then(Value::as_bool).unwrap_or(true);
        let target = ev
            .get("target")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| compact_tool_target_for_summary(name, s));
        let base_label = match target {
            Some(t) => format!("{name}({t})"),
            None => name.to_string(),
        };
        let label = if ok {
            base_label
        } else {
            format!("{base_label} [ERR]")
        };
        if let Some((_, count)) = grouped.iter_mut().find(|(k, _)| k == &label) {
            *count += 1;
        } else {
            grouped.push((label, 1));
        }
    }
    if grouped.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    let mut included_calls = 0usize;
    for (label, count) in grouped.iter().take(5) {
        included_calls += *count;
        if *count > 1 {
            items.push(format!("{label} ×{count}"));
        } else {
            items.push(label.clone());
        }
    }
    let extra = total_calls.saturating_sub(included_calls);
    if extra > 0 {
        Some(format!("tools: {}, +{extra}", items.join(", ")))
    } else {
        Some(format!("tools: {}", items.join(", ")))
    }
}

fn format_thread_graph_header(store: &Arc<AssistantStore>, thread_id: &str) -> Option<String> {
    let chain = store.get_thread_lineage(thread_id, 4);
    let art = store.summarize_thread_artifact_graph(thread_id, 6);
    let mut lines = Vec::new();
    if chain.len() > 1 {
        let mut hops = Vec::new();
        for w in chain.windows(2) {
            let child = &w[0];
            let parent = &w[1];
            let msg_mark = child
                .forked_from_message_id
                .map(|m| format!(" @ msg #{m}"))
                .unwrap_or_default();
            let model_mark = child
                .forked_from_model
                .as_deref()
                .map(|m| format!(" từ `{m}`"))
                .unwrap_or_default();
            hops.push(format!(
                "`{}` → `{}`{msg_mark}{model_mark}",
                child.thread_id, parent.thread_id
            ));
        }
        lines.push(format!("Phả hệ fork: {}", hops.join(" | ")));
    }
    if !art.modified_files.is_empty() {
        lines.push(format!("File đã sửa: {}", art.modified_files.join(", ")));
    }
    if !art.read_files.is_empty() {
        lines.push(format!("File đã đọc: {}", art.read_files.join(", ")));
    }
    if !art.recent_errors.is_empty() {
        lines.push(format!("Lỗi gần đây: {}", art.recent_errors.join(", ")));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub fn execute_session_search(store: &Arc<AssistantStore>, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let thread_id = args
        .get("thread_id")
        .or_else(|| args.get("threadId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let file_path = args
        .get("file_path")
        .or_else(|| args.get("filePath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let before_id = args
        .get("before_message_id")
        .or_else(|| args.get("beforeMessageId"))
        .and_then(Value::as_i64);
    let around_id = args
        .get("around_message_id")
        .or_else(|| args.get("aroundMessageId"))
        .and_then(Value::as_i64);
    let include_tools = args
        .get("include_tools")
        .or_else(|| args.get("includeTools"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_lineage = args
        .get("include_lineage")
        .or_else(|| args.get("includeLineage"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 15))
        .unwrap_or(8);

    // Chế độ Đồ thị tác động: tìm mọi lượt chạm tới file/lệnh qua `context_edges`.
    if let Some(fp) = file_path {
        let msgs = store
            .search_messages_by_artifact(fp, thread_id, include_lineage, limit)
            .map_err(|e| e.to_string())?;
        if msgs.is_empty() {
            return Ok(format!(
                "Không tìm thấy lượt hội thoại nào trong đồ thị tác động khớp `{fp}`."
            ));
        }
        let lines: Vec<String> = msgs
            .into_iter()
            .map(|m| {
                let clipped: String = m.content.chars().take(600).collect();
                let tool_line = if include_tools {
                    summarize_message_tool_activity(m.tool_summary.as_deref(), &m.attachments, 320)
                        .map(|t| format!("\n  ↳ {t}"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                format!(
                    "- [msg #{} | `{}` ({}) | {}] {clipped}{tool_line}",
                    m.id, m.thread_id, m.source, m.role
                )
            })
            .collect();
        return Ok(format!(
            "Kết quả truy vết đồ thị `{fp}` ({} lượt):\n{}",
            lines.len(),
            lines.join("\n---\n")
        ));
    }

    // Chế độ L2: đọc cửa sổ tin nhắn quanh message_id.
    if let (Some(tid), Some(mid)) = (thread_id, around_id) {
        let msgs = store
            .read_message_window(tid, mid, 5)
            .map_err(|e| e.to_string())?;
        if msgs.is_empty() {
            return Ok(format!(
                "Không tìm thấy tin nhắn quanh id={mid} trong `{tid}`."
            ));
        }
        let lines: Vec<String> = msgs
            .into_iter()
            .map(|m| {
                let tool_line = if include_tools {
                    summarize_message_tool_activity(m.tool_summary.as_deref(), &m.attachments, 360)
                        .map(|t| format!("\n[Hoạt động kỹ thuật: {t}]"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                format!(
                    "[#{} {} ({})] {}{tool_line}",
                    m.id, m.role, m.source, m.content
                )
            })
            .collect();
        return Ok(format!(
            "Cửa sổ hội thoại `{tid}`:\n{}",
            lines.join("\n---\n")
        ));
    }

    // Chế độ L2: đọc lùi các tin cũ hơn `before_message_id` trong 1 thread.
    if let (Some(tid), Some(bid)) = (thread_id, before_id) {
        let msgs = store
            .list_messages(tid, Some(bid), limit)
            .map_err(|e| e.to_string())?;
        if msgs.is_empty() {
            return Ok(format!(
                "Không có tin nhắn nào trước id={bid} trong `{tid}`."
            ));
        }
        let header = format_thread_graph_header(store, tid)
            .map(|h| format!("{h}\n\n"))
            .unwrap_or_default();
        let lines: Vec<String> = msgs
            .into_iter()
            .map(|m| {
                let clipped: String = m.content.chars().take(1_200).collect();
                let tool_line = if include_tools {
                    summarize_message_tool_activity(m.tool_summary.as_deref(), &m.attachments, 320)
                        .map(|t| format!("\n[Hoạt động kỹ thuật: {t}]"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                format!("[#{} {} ({})] {clipped}{tool_line}", m.id, m.role, m.source)
            })
            .collect();
        return Ok(format!(
            "{header}Tin nhắn trước #{bid} trong `{tid}`:\n{}",
            lines.join("\n---\n")
        ));
    }

    // Chế độ L2: đọc tin nhắn gần nhất của 1 thread khi không có query.
    if let (Some(tid), true) = (thread_id, query.is_empty()) {
        let msgs = store
            .list_messages(tid, None, limit)
            .map_err(|e| e.to_string())?;
        if msgs.is_empty() {
            return Ok(format!("Thread `{tid}` chưa có tin nhắn nào."));
        }
        let header = format_thread_graph_header(store, tid)
            .map(|h| format!("{h}\n\n"))
            .unwrap_or_default();
        let lines: Vec<String> = msgs
            .into_iter()
            .map(|m| {
                let clipped: String = m.content.chars().take(1_200).collect();
                let tool_line = if include_tools {
                    summarize_message_tool_activity(m.tool_summary.as_deref(), &m.attachments, 320)
                        .map(|t| format!("\n[Hoạt động kỹ thuật: {t}]"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                format!("[#{} {} ({})] {clipped}{tool_line}", m.id, m.role, m.source)
            })
            .collect();
        return Ok(format!(
            "{header}Tin nhắn gần nhất trong `{tid}`:\n{}",
            lines.join("\n---\n")
        ));
    }

    // Chế độ Browse: liệt kê các thread gần nhất khi không có query và thread_id.
    if query.is_empty() {
        let threads = store.list_threads(None, None, limit);
        if threads.is_empty() {
            return Ok("Chưa có lịch sử hội thoại nào được lưu trong assistant.db.".to_string());
        }
        let lines: Vec<String> = threads
            .into_iter()
            .map(|t| {
                let fork_tag = t
                    .parent_thread_id
                    .as_deref()
                    .map(|p| format!(" [fork từ `{p}`]"))
                    .unwrap_or_default();
                format!(
                    "- `{}` [{}] {} ({} tin){fork_tag}",
                    t.thread_id, t.source, t.title, t.message_count
                )
            })
            .collect();
        return Ok(format!(
            "Các cuộc trò chuyện gần nhất:\n{}",
            lines.join("\n")
        ));
    }

    // Chế độ L1: tìm kiếm FTS5 (hỗ trợ xuyên phả hệ nhánh cha khi include_lineage=true).
    let hits = store
        .search_sessions_with_lineage(query, thread_id, include_lineage, limit)
        .map_err(|e| e.to_string())?;
    if hits.is_empty() {
        return Ok(format!(
            "Không tìm thấy lịch sử hội thoại nào khớp `{query}`."
        ));
    }
    let header = thread_id
        .and_then(|tid| format_thread_graph_header(store, tid))
        .map(|h| format!("{h}\n\n"))
        .unwrap_or_default();
    let lines: Vec<String> = hits
        .into_iter()
        .map(|h| {
            let tool_line = if include_tools {
                summarize_message_tool_activity(h.tool_summary.as_deref(), &h.attachments, 280)
                    .map(|t| format!("\n  ↳ {t}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            format!(
                "- [msg #{} | `{}` ({}) | {}]: {}{tool_line}",
                h.message_id, h.thread_id, h.source, h.role, h.snippet
            )
        })
        .collect();
    Ok(format!(
        "{header}Kết quả tìm lịch sử ({} tin):\n{}",
        lines.len(),
        lines.join("\n")
    ))
}

pub fn execute_skill_manage(skills: &SkillsManager, args: &Value) -> Result<String, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let name = args.get("name").and_then(Value::as_str).unwrap_or("");
    match action.as_str() {
        "create" => {
            let desc = args
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let body = args.get("content").and_then(Value::as_str).unwrap_or("");
            let item = skills.create_skill(name, desc, body)?;
            Ok(format!(
                "Đã tạo skill `{}` tại {}. Người dùng có thể dùng ngay qua `/skills` hoặc `${}`.",
                item.name, item.path, item.name
            ))
        }
        "patch" => {
            let old_text = args.get("old_text").and_then(Value::as_str).unwrap_or("");
            let new_text = args
                .get("new_text")
                .or_else(|| args.get("content"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let item = skills.patch_skill(name, old_text, new_text)?;
            Ok(format!(
                "Đã cập nhật skill `{}` tại {}.",
                item.name, item.path
            ))
        }
        "delete" => skills.delete_skill(name),
        other => Err(format!(
            "action `{other}` không hợp lệ cho skill_manage (dùng create, patch hoặc delete)."
        )),
    }
}

pub async fn execute_cronjob_manage(
    assistant: &AssistantService,
    sink: Option<&Arc<dyn ScheduleDeliverySink>>,
    args: &Value,
    default_chat_id: Option<i64>,
    default_topic_id: Option<i64>,
    current_thread_id: Option<&str>,
    allow_exec_from_session: bool,
) -> Result<String, String> {
    let store: ScheduleStore = assistant.schedules();
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match action.as_str() {
        "list" => {
            let items = store.list();
            if items.is_empty() {
                return Ok("Hiện chưa có lịch chạy tự động nào.".to_string());
            }
            let lines: Vec<String> = items
                .into_iter()
                .map(|j| {
                    let st = if j.enabled { "ON" } else { "PAUSED" };
                    let last = j.last_status.as_deref().unwrap_or("chưa chạy");
                    let ag_label = j
                        .agent_id
                        .as_deref()
                        .map(|a| format!(" | chuyên gia: `{a}`"))
                        .unwrap_or_default();
                    format!(
                        "- `{}` [{st}] **{}** | lịch: `{}` ({}){ag_label} | lần cuối: {last} | lỗi liên tiếp: {}",
                        j.id, j.title, j.cron_or_time, j.timezone, j.failure_streak
                    )
                })
                .collect();
            Ok(format!(
                "Danh sách lịch chạy ({} job):\n{}",
                lines.len(),
                lines.join("\n")
            ))
        }
        "create" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("");
            let expr = args
                .get("cronOrTime")
                .or_else(|| args.get("cron_or_time"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            let delivery_mode_raw = args
                .get("deliveryMode")
                .or_else(|| args.get("delivery_mode"))
                .and_then(Value::as_str);
            let is_desktop_mode = delivery_mode_raw.is_some_and(|dm| {
                dm.eq_ignore_ascii_case("desktop_only") || dm.eq_ignore_ascii_case("desktop")
            });
            let reply_to_current = args
                .get("replyToCurrentThread")
                .or_else(|| args.get("reply_to_current_thread"))
                .and_then(Value::as_bool);
            let explicit_target = args
                .get("targetThreadId")
                .or_else(|| args.get("target_thread_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let target_thread_id = explicit_target.or_else(|| {
                let cur = current_thread_id?.trim();
                if cur.is_empty() {
                    return None;
                }
                let should_attach = match reply_to_current {
                    Some(flag) => flag,
                    None => is_desktop_mode || cur.starts_with("assistant:desk_"),
                };
                should_attach.then(|| cur.to_string())
            });
            let requested_allow_exec = args
                .get("allowExec")
                .or_else(|| args.get("allow_exec"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if requested_allow_exec && !allow_exec_from_session {
                return Err(
                    "Không thể bật `allowExec = true` khi phiên hiện tại chưa bật Full access."
                        .to_string(),
                );
            }
            let allow_exec = requested_allow_exec && allow_exec_from_session;
            let pre_command = args
                .get("preCommand")
                .or_else(|| args.get("pre_command"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let requested_agent_id = args
                .get("agentId")
                .or_else(|| args.get("agent_id"))
                .and_then(Value::as_str)
                .and_then(|raw| assistant.agents().find(raw).ok().flatten().map(|a| a.id));
            let created = store
                .create(NewScheduleInput {
                    title: title.to_string(),
                    cron_or_time: expr.to_string(),
                    timezone: args
                        .get("timezone")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    prompt: prompt.to_string(),
                    model: args
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    agent_id: requested_agent_id,
                    pre_script: args
                        .get("preScript")
                        .or_else(|| args.get("pre_script"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    pre_command,
                    target_thread_id,
                    delivery_mode: delivery_mode_raw.map(str::to_string),
                    delivery_chat_id: args
                        .get("deliveryChatId")
                        .and_then(Value::as_i64)
                        .or(default_chat_id),
                    delivery_topic_id: args
                        .get("deliveryTopicId")
                        .and_then(Value::as_i64)
                        .or(default_topic_id),
                    grace_minutes: args
                        .get("graceMinutes")
                        .or_else(|| args.get("grace_minutes"))
                        .and_then(Value::as_u64)
                        .map(|n| n as u32),
                    allow_exec,
                    enabled: true,
                })
                .map_err(|e| e.to_string())?;
            let target_note = match created.target_thread_id.as_deref() {
                Some(tid) => format!(" → gửi về thread `{tid}`"),
                None => String::new(),
            };
            Ok(format!(
                "Đã tạo lịch chạy `{}` (**{}**): `{}` ({}){target_note}.",
                created.id, created.title, created.cron_or_time, created.timezone
            ))
        }
        "update" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let mut job = store
                .get(id)
                .ok_or_else(|| format!("Không tìm thấy lịch chạy `{id}`."))?;
            if let Some(t) = args
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                job.title = t.trim().to_string();
            }
            if let Some(e) = args
                .get("cronOrTime")
                .or_else(|| args.get("cron_or_time"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                job.cron_or_time = e.trim().to_string();
            }
            if let Some(p) = args
                .get("prompt")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                job.prompt = p.trim().to_string();
            }
            if let Some(tz) = args
                .get("timezone")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                job.timezone = tz.trim().to_string();
            }
            if let Some(dm) = args
                .get("deliveryMode")
                .or_else(|| args.get("delivery_mode"))
                .and_then(Value::as_str)
            {
                job.delivery_mode = if dm.eq_ignore_ascii_case("desktop_only") {
                    "desktop_only".to_string()
                } else {
                    "telegram".to_string()
                };
            }
            if let Some(ps) = args
                .get("preScript")
                .or_else(|| args.get("pre_script"))
                .and_then(Value::as_str)
            {
                job.pre_script = (!ps.trim().is_empty()).then(|| ps.trim().to_string());
            }
            if let Some(pc) = args
                .get("preCommand")
                .or_else(|| args.get("pre_command"))
                .and_then(Value::as_str)
            {
                job.pre_command = (!pc.trim().is_empty()).then(|| pc.trim().to_string());
            }
            if let Some(tid) = args
                .get("targetThreadId")
                .or_else(|| args.get("target_thread_id"))
                .and_then(Value::as_str)
            {
                job.target_thread_id = (!tid.trim().is_empty()).then(|| tid.trim().to_string());
            }
            if let Some(req_exec) = args
                .get("allowExec")
                .or_else(|| args.get("allow_exec"))
                .and_then(Value::as_bool)
            {
                if req_exec && !allow_exec_from_session {
                    return Err(
                        "Không thể bật `allowExec = true` khi phiên hiện tại chưa bật Full access."
                            .to_string(),
                    );
                }
                job.allow_exec = req_exec;
            }
            if let Some(raw_aid) = args
                .get("agentId")
                .or_else(|| args.get("agent_id"))
                .and_then(Value::as_str)
            {
                let trimmed = raw_aid.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
                    job.agent_id = None;
                } else if let Some(found) = assistant
                    .agents()
                    .find(trimmed)
                    .map_err(|e| e.to_string())?
                {
                    job.agent_id = Some(found.id);
                } else {
                    return Err(format!("Không tìm thấy chuyên gia `{trimmed}`."));
                }
            }
            let saved = store.update(job).map_err(|e| e.to_string())?;
            Ok(format!(
                "Đã cập nhật lịch `{}` (**{}**).",
                saved.id, saved.title
            ))
        }
        "pause" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            match store.set_enabled(id, false).map_err(|e| e.to_string())? {
                Some(j) => Ok(format!("Đã tạm dừng lịch `{}` (**{}**).", j.id, j.title)),
                None => Err(format!("Không tìm thấy lịch chạy `{id}`.")),
            }
        }
        "resume" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            match store.set_enabled(id, true).map_err(|e| e.to_string())? {
                Some(j) => Ok(format!("Đã bật lại lịch `{}` (**{}**).", j.id, j.title)),
                None => Err(format!("Không tìm thấy lịch chạy `{id}`.")),
            }
        }
        "run_now" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let job = store
                .get(id)
                .ok_or_else(|| format!("Không tìm thấy lịch chạy `{id}`."))?;
            let out = Box::pin(execute_schedule_job(assistant, sink, &job)).await?;
            let preview: String = out.chars().take(1_000).collect();
            Ok(format!(
                "Đã chạy ngay lịch `{}` (**{}**):\n{preview}",
                job.id, job.title
            ))
        }
        "delete" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            if store.delete(id).map_err(|e| e.to_string())? {
                Ok(format!("Đã xóa lịch chạy `{id}`."))
            } else {
                Err(format!("Không tìm thấy lịch chạy `{id}`."))
            }
        }
        other => Err(format!("action `{other}` không hợp lệ cho cronjob_manage.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compacts_file_paths_and_deduplicates_repeated_tool_events() {
        let events = vec![
            json!({
                "toolName": "read_file",
                "target": "/Users/huytv/IdeaProjects/6.sync-photo/src/ScreenRecorderService.m",
                "ok": true
            }),
            json!({
                "toolName": "read_file",
                "target": "/Users/huytv/IdeaProjects/6.sync-photo/src/ScreenRecorderService.m",
                "ok": true
            }),
            json!({
                "toolName": "read_file",
                "target": "/Users/huytv/IdeaProjects/6.sync-photo/src/ScreenRecorderService.m",
                "ok": true
            }),
            json!({
                "toolName": "read_file",
                "target": "/Users/huytv/IdeaProjects/6.sync-photo/src/AppDelegate.m",
                "ok": true
            }),
            json!({
                "toolName": "exec_command",
                "target": "grep -nE 'stopRecording|isStopping'   src/ScreenRecorderService.m",
                "ok": true
            }),
            json!({
                "toolName": "read_file",
                "target": "/Users/huytv/IdeaProjects/6.sync-photo/src/VeryLongComponentSubDirectoryName/ScreenRecorderSessionManagerHelperController.m",
                "ok": false
            }),
        ];
        let summary = format_tool_events_compact(&events).expect("summary must exist");
        assert!(
            summary.contains("read_file(src/ScreenRecorderService.m) ×3"),
            "got: {summary}"
        );
        assert!(
            summary.contains("read_file(src/AppDelegate.m)"),
            "got: {summary}"
        );
        assert!(
            summary.contains("VeryLongComponentS…"),
            "must use middle ellipsis on long path, got: {summary}"
        );
        assert!(
            summary.contains("Controller.m) [ERR]"),
            "must preserve filename tail on long path, got: {summary}"
        );
        assert!(
            !summary.contains("/Users/huytv/IdeaProjects/6.sync-photo"),
            "must strip verbose absolute prefix, got: {summary}"
        );
    }
}
