//! Bộ công cụ nội bộ tự học & tự động hóa cho `hub-assistant` (0 tốn lượt LLM nền):
//! - `memory_manage`: add / patch / remove / search (SQLite FTS5 bỏ dấu Tiếng Việt + archive.md)
//! - `session_search`: tìm kiếm hội thoại cũ (FTS5, hạ hạng `cron`) & đọc cửa sổ tin nhắn (L1/L2)
//! - `skill_manage`: create / patch / delete (lưu trữ `.archive/`, chỉ trong `~/.codex-hub/skills/`)
//! - `cronjob_manage`: list / create / update / pause / resume / run_now / delete

use crate::memory::{MemoryFilesStore, MemoryTab};
use crate::scheduler::{
    execute_schedule_job, NewScheduleInput, ScheduleDeliverySink, ScheduleStore,
};
use crate::skills::SkillsManager;
use crate::store::{AssistantStore, MemorySearchBackend, SqliteFts5Backend};
use crate::AssistantService;
use serde_json::{json, Value};
use std::sync::Arc;

pub const TOOL_MEMORY_MANAGE: &str = "memory_manage";
pub const TOOL_SESSION_SEARCH: &str = "session_search";
pub const TOOL_SKILL_MANAGE: &str = "skill_manage";
pub const TOOL_CRONJOB_MANAGE: &str = "cronjob_manage";

pub fn is_learning_or_cron_tool(bare_name: &str) -> bool {
    matches!(
        bare_name.to_ascii_lowercase().as_str(),
        TOOL_MEMORY_MANAGE | TOOL_SESSION_SEARCH | TOOL_SKILL_MANAGE | TOOL_CRONJOB_MANAGE
    )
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
            "Tìm kiếm hoặc tự cập nhật bộ nhớ dài hạn Markdown (add/patch/remove/search trên notes/profile/preferences)."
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
                    "target": { "type": "string", "enum": ["notes", "profile", "preferences"] },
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
            "description": "Tìm kiếm lịch sử hội thoại cũ bằng FTS5 (hỗ trợ Tiếng Việt không dấu) hoặc đọc quanh 1 message_id.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Từ khóa tìm kiếm (bỏ trống để liệt kê các thread gần nhất)." },
                    "thread_id": { "type": "string", "description": "ID thread cần đọc chi tiết hoặc giới hạn tìm kiếm." },
                    "around_message_id": { "type": "integer", "description": "Đọc ±5 tin nhắn quanh message_id." },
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
        let backend = SqliteFts5Backend::new(store.clone());
        let hits = backend
            .search_memory(query, tab_filter, tag, 12)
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
                format!("- [{}]{tag_part} {}", h.tab, h.content)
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
            memory.patch_entry(tab, old_text, content)?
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
    let around_id = args
        .get("around_message_id")
        .or_else(|| args.get("aroundMessageId"))
        .and_then(Value::as_i64);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 15))
        .unwrap_or(8);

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
            .map(|m| format!("[#{} {} ({})] {}", m.id, m.role, m.source, m.content))
            .collect();
        return Ok(format!(
            "Cửa sổ hội thoại `{tid}`:\n{}",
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
        let lines: Vec<String> = msgs
            .into_iter()
            .map(|m| {
                let clipped: String = m.content.chars().take(1_200).collect();
                format!("[#{} {} ({})] {clipped}", m.id, m.role, m.source)
            })
            .collect();
        return Ok(format!(
            "Tin nhắn gần nhất trong `{tid}`:\n{}",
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
                format!(
                    "- `{}` [{}] {} ({} tin)",
                    t.thread_id, t.source, t.title, t.message_count
                )
            })
            .collect();
        return Ok(format!(
            "Các cuộc trò chuyện gần nhất:\n{}",
            lines.join("\n")
        ));
    }

    // Chế độ L1: tìm kiếm FTS5 (đã hạ hạng `cron` dưới chat tương tác).
    let backend = SqliteFts5Backend::new(store.clone());
    let hits = backend
        .search_sessions(query, thread_id, limit)
        .map_err(|e| e.to_string())?;
    if hits.is_empty() {
        return Ok(format!(
            "Không tìm thấy lịch sử hội thoại nào khớp `{query}`."
        ));
    }
    let lines: Vec<String> = hits
        .into_iter()
        .map(|h| {
            format!(
                "- [msg #{} | `{}` ({}) | {}]: {}",
                h.message_id, h.thread_id, h.source, h.role, h.snippet
            )
        })
        .collect();
    Ok(format!(
        "Kết quả tìm lịch sử ({} tin):\n{}",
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
                    format!(
                        "- `{}` [{st}] **{}** | lịch: `{}` ({}) | lần cuối: {last} | lỗi liên tiếp: {}",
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
