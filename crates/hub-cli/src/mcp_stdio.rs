//! MCP stdio servers chuẩn JSON-RPC 2.0 đi kèm `codex-hub`:
//! - `schedule` (`schedule_list`, `schedule_create`, `schedule_delete` tại `~/.codex-hub/schedules.json` `0600`)
//! - `assistant-telegram` (`telegram_status`, `telegram_send_message`, `assistant_audit_list`)
//! - `telegram` (`telegram_status`, `telegram_send_message`)

use anyhow::Result;
use hub_assistant::{AssistantAuditEntry, ASSISTANT_AUDIT_LOG};
use hub_core::{atomic_write_private_file, ensure_private_dir};
use hub_telegram::TelegramConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use uuid::Uuid;

const SCHEDULES_FILE: &str = "schedules.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleEntry {
    id: String,
    title: String,
    cron_or_time: String,
    prompt: String,
    enabled: bool,
}

pub async fn run_mcp_stdio(server_kind: &str, hub_home: &Path) -> Result<()> {
    ensure_private_dir(hub_home)?;
    let kind = server_kind.trim().to_ascii_lowercase();
    let server_name = match kind.as_str() {
        "schedule" => "codex-hub-schedule",
        "assistant-telegram" => "codex-hub-assistant-telegram",
        "telegram" => "codex-hub-telegram",
        other => anyhow::bail!(
            "MCP server '{other}' không hợp lệ (dùng schedule, assistant-telegram hoặc telegram)."
        ),
    };

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                writeln!(stdout, "{err_resp}")?;
                stdout.flush()?;
                continue;
            }
        };

        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let id = req.get("id").cloned();

        // Notifications không có `id` -> không trả response.
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let req_id = id.unwrap_or(Value::Null);

        let result_or_err = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": server_name,
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": list_tools_for(&kind) })),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                handle_tool_call(&kind, hub_home, name, &args).await
            }
            other => Err((-32601, format!("Method not found: {other}"))),
        };

        let resp = match result_or_err {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": req_id, "result": result }),
            Err((code, msg)) => {
                json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": code, "message": msg } })
            }
        };
        writeln!(stdout, "{resp}")?;
        stdout.flush()?;
    }

    Ok(())
}

fn list_tools_for(kind: &str) -> Vec<Value> {
    match kind {
        "schedule" => vec![
            json!({
                "name": "schedule_list",
                "description": "Liệt kê các lịch nhắc cục bộ đã lưu trong ~/.codex-hub/schedules.json.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "schedule_create",
                "description": "Tạo một lịch nhắc mới.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "cronOrTime", "prompt"],
                    "properties": {
                        "title": { "type": "string" },
                        "cronOrTime": { "type": "string" },
                        "prompt": { "type": "string" }
                    }
                }
            }),
            json!({
                "name": "schedule_delete",
                "description": "Xóa một lịch nhắc theo id.",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": { "id": { "type": "string" } }
                }
            }),
        ],
        "assistant-telegram" => vec![
            json!({
                "name": "telegram_status",
                "description": "Xem trạng thái cấu hình Telegram Bridge (không lộ bot token).",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "telegram_send_message",
                "description": "Gửi tin nhắn Telegram tới chat_id nằm trong allowed_chat_ids.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string" },
                        "chatId": { "type": "integer" }
                    }
                }
            }),
            json!({
                "name": "assistant_audit_list",
                "description": "Liệt kê tối đa 20 bản ghi hoạt động gần nhất của Assistant.",
                "inputSchema": { "type": "object", "properties": {} }
            }),
        ],
        _ => vec![
            json!({
                "name": "telegram_status",
                "description": "Xem trạng thái cấu hình Telegram Bridge (không lộ bot token).",
                "inputSchema": { "type": "object", "properties": {} }
            }),
            json!({
                "name": "telegram_send_message",
                "description": "Gửi tin nhắn Telegram tới chat_id nằm trong allowed_chat_ids.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string" },
                        "chatId": { "type": "integer" }
                    }
                }
            }),
        ],
    }
}

async fn handle_tool_call(
    kind: &str,
    hub_home: &Path,
    name: &str,
    args: &Value,
) -> std::result::Result<Value, (i32, String)> {
    let text = match (kind, name) {
        ("schedule", "schedule_list") => {
            let items = load_schedules(hub_home);
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into())
        }
        ("schedule", "schedule_create") => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let cron_or_time = args
                .get("cronOrTime")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let prompt = args
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() || cron_or_time.is_empty() || prompt.is_empty() {
                return Err((-32602, "Thiếu title, cronOrTime hoặc prompt.".into()));
            }
            let mut items = load_schedules(hub_home);
            let entry = ScheduleEntry {
                id: format!("sch_{}", &Uuid::new_v4().simple().to_string()[..8]),
                title: title.to_string(),
                cron_or_time: cron_or_time.to_string(),
                prompt: prompt.to_string(),
                enabled: true,
            };
            items.push(entry.clone());
            save_schedules(hub_home, &items).map_err(|e| (-32000, e.to_string()))?;
            serde_json::to_string_pretty(&entry).unwrap_or_else(|_| "{}".into())
        }
        ("schedule", "schedule_delete") => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let mut items = load_schedules(hub_home);
            let before = items.len();
            items.retain(|x| x.id != id);
            save_schedules(hub_home, &items).map_err(|e| (-32000, e.to_string()))?;
            json!({ "deleted": before != items.len(), "id": id }).to_string()
        }
        ("telegram" | "assistant-telegram", "telegram_status") => {
            let cfg = TelegramConfig::load_or_default(hub_home).unwrap_or_default();
            json!({
                "enabled": cfg.enabled,
                "hasBotToken": !cfg.bot_token.trim().is_empty(),
                "allowedChatIds": cfg.allowed_chat_ids,
                "defaultModel": cfg.default_model
            })
            .to_string()
        }
        ("telegram" | "assistant-telegram", "telegram_send_message") => {
            let msg = args
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if msg.is_empty() {
                return Err((-32602, "Thiếu nội dung text.".into()));
            }
            let cfg =
                TelegramConfig::load_or_default(hub_home).map_err(|e| (-32000, e.to_string()))?;
            if cfg.bot_token.trim().is_empty() {
                return Err((
                    -32000,
                    "Chưa cấu hình bot_token trong telegram.json.".into(),
                ));
            }
            let chat_id = args
                .get("chatId")
                .and_then(Value::as_i64)
                .or_else(|| cfg.allowed_chat_ids.first().copied())
                .ok_or_else(|| (-32602, "Thiếu chatId hoặc allowed_chat_ids trống.".into()))?;
            if !cfg.allowed_chat_ids.is_empty() && !cfg.allowed_chat_ids.contains(&chat_id) {
                return Err((-32000, "chat_id không nằm trong allowed_chat_ids.".into()));
            }
            let base = cfg
                .api_base_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("https://api.telegram.org")
                .trim_end_matches('/');
            let url = format!("{base}/bot{}/sendMessage", cfg.bot_token);
            let client = reqwest::Client::new();
            let resp = client
                .post(&url)
                .json(&json!({ "chat_id": chat_id, "text": msg }))
                .send()
                .await
                .map_err(|e| {
                    (
                        -32000,
                        format!(
                            "Lỗi gửi Telegram: {}",
                            e.to_string().replace(&cfg.bot_token, "[REDACTED]")
                        ),
                    )
                })?;
            if !resp.status().is_success() {
                return Err((-32000, format!("Telegram API HTTP {}", resp.status())));
            }
            json!({ "ok": true, "chatId": chat_id }).to_string()
        }
        ("assistant-telegram", "assistant_audit_list") => {
            let p = hub_home.join(ASSISTANT_AUDIT_LOG);
            let items: Vec<AssistantAuditEntry> = fs::read_to_string(&p)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(20)
                .filter_map(|l| serde_json::from_str::<AssistantAuditEntry>(l).ok())
                .collect();
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into())
        }
        _ => return Err((-32601, format!("Tool không tồn tại: {name}"))),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": text }]
    }))
}

fn load_schedules(hub_home: &Path) -> Vec<ScheduleEntry> {
    let p = hub_home.join(SCHEDULES_FILE);
    fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_schedules(hub_home: &Path, items: &[ScheduleEntry]) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(items)?;
    atomic_write_private_file(&hub_home.join(SCHEDULES_FILE), &bytes)?;
    Ok(())
}
