//! MCP stdio servers chuẩn JSON-RPC 2.0 đi kèm `codex-hub`:
//! - `schedule` (`schedule_list`, `schedule_create`, `schedule_delete` tại `~/.codex-hub/schedules.json` `0600`)
//! - `assistant-telegram` (`telegram_status`, `telegram_send_message`, `assistant_audit_list`)
//! - `telegram` (`telegram_status`, `telegram_send_message`)
//! - `media` (`media_generate_image`, `media_synthesize_speech` gọi gateway cục bộ Codex Hub)

use anyhow::Result;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_assistant::media_inbox::{mime_to_extension, save_generated_bytes_in_inbox};
use hub_assistant::{AssistantAuditEntry, NewScheduleInput, ScheduleStore, ASSISTANT_AUDIT_LOG};
use hub_core::{ensure_private_dir, HubConfig};
use hub_telegram::TelegramConfig;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

pub async fn run_mcp_stdio(server_kind: &str, hub_home: &Path) -> Result<()> {
    ensure_private_dir(hub_home)?;
    let kind = server_kind.trim().to_ascii_lowercase();
    let server_name = match kind.as_str() {
        "schedule" => "codex-hub-schedule",
        "assistant-telegram" => "codex-hub-assistant-telegram",
        "telegram" => "codex-hub-telegram",
        "media" => "codex-hub-media",
        other => anyhow::bail!(
            "MCP server '{other}' không hợp lệ (dùng schedule, assistant-telegram, telegram hoặc media)."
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
        "media" => vec![
            json!({
                "name": "media_generate_image",
                "description": "Tạo ảnh qua cổng cục bộ Gemini Image của Codex Hub và lưu ra tệp.",
                "inputSchema": {
                    "type": "object",
                    "required": ["prompt"],
                    "properties": {
                        "prompt": { "type": "string", "description": "Mô tả ảnh cần tạo." },
                        "aspectRatio": { "type": "string", "description": "Tỷ lệ khung hình tùy chọn (1:1, 16:9, 9:16...)." },
                        "model": { "type": "string", "description": "Model ảnh tùy chọn." },
                        "outputPath": { "type": "string", "description": "Đường dẫn tệp đích tùy chọn." }
                    }
                }
            }),
            json!({
                "name": "media_synthesize_speech",
                "description": "Tổng hợp giọng nói (TTS) qua cổng cục bộ AI Studio của Codex Hub và lưu ra tệp audio.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Nội dung văn bản cần đọc." },
                        "voice": { "type": "string", "description": "Tên giọng đọc tùy chọn." },
                        "model": { "type": "string", "description": "Model TTS tùy chọn (mặc định gemini-2.5-flash-preview-tts)." },
                        "outputPath": { "type": "string", "description": "Đường dẫn tệp audio đích tùy chọn." }
                    }
                }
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
            let items = ScheduleStore::new(hub_home).list();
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
            let entry = ScheduleStore::new(hub_home)
                .create(NewScheduleInput {
                    title: title.to_string(),
                    cron_or_time: cron_or_time.to_string(),
                    prompt: prompt.to_string(),
                    enabled: true,
                    ..NewScheduleInput::default()
                })
                .map_err(|e| (-32000, e.to_string()))?;
            serde_json::to_string_pretty(&entry).unwrap_or_else(|_| "{}".into())
        }
        ("schedule", "schedule_delete") => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let deleted = ScheduleStore::new(hub_home)
                .delete(id)
                .map_err(|e| (-32000, e.to_string()))?;
            json!({ "deleted": deleted, "id": id }).to_string()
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
        ("media", "media_generate_image") => {
            let prompt = args
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if prompt.is_empty() {
                return Err((-32602, "Thiếu tham số prompt.".into()));
            }
            let cfg = HubConfig::load_or_default(hub_home).unwrap_or_default();
            let base = format!("http://{}:{}", cfg.host, cfg.port);
            let mut body = json!({ "prompt": prompt });
            if let Some(ar) = args
                .get("aspectRatio")
                .or_else(|| args.get("aspect_ratio"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body["aspectRatio"] = json!(ar);
            }
            if let Some(m) = args
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body["model"] = json!(m);
            }
            let client = reqwest::Client::new();
            let resp = client
                .post(format!("{base}/v1/images/generations"))
                .json(&body)
                .send()
                .await
                .map_err(|e| (-32000, format!("Lỗi gọi gateway sinh ảnh: {e}")))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                return Err((-32000, format!("Gateway HTTP {status}: {txt}")));
            }
            let val: Value = resp
                .json()
                .await
                .map_err(|e| (-32000, format!("JSON phản hồi không hợp lệ: {e}")))?;
            let item = val
                .get("data")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .ok_or_else(|| (-32000, "Gateway không trả về ảnh.".to_string()))?;
            let b64 = item
                .get("b64_json")
                .or_else(|| item.get("b64Json"))
                .and_then(Value::as_str)
                .ok_or_else(|| (-32000, "Thiếu dữ liệu b64_json trong phản hồi.".to_string()))?;
            let mime = item
                .get("mimeType")
                .or_else(|| item.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            let bytes = BASE64_STANDARD
                .decode(b64)
                .map_err(|e| (-32000, format!("Giải mã base64 ảnh lỗi: {e}")))?;
            let out_path = save_media_output(
                hub_home,
                args.get("outputPath").and_then(Value::as_str),
                "generated-image",
                mime,
                &bytes,
                "image",
            )?;
            json!({
                "ok": true,
                "filePath": out_path.display().to_string(),
                "mimeType": mime,
                "sizeBytes": bytes.len(),
            })
            .to_string()
        }
        ("media", "media_synthesize_speech") => {
            let speech_text = args
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if speech_text.is_empty() {
                return Err((-32602, "Thiếu tham số text.".into()));
            }
            let model = args
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("gemini-2.5-flash-preview-tts");
            let cfg = HubConfig::load_or_default(hub_home).unwrap_or_default();
            let base = format!("http://{}:{}", cfg.host, cfg.port);
            let mut gen_cfg = json!({});
            if let Some(voice) = args
                .get("voice")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                gen_cfg["speechConfig"] = json!({
                    "voiceConfig": {
                        "prebuiltVoiceConfig": { "voiceName": voice }
                    }
                });
            }
            let body = json!({
                "contents": [{ "parts": [{ "text": speech_text }] }],
                "generationConfig": gen_cfg,
            });
            let client = reqwest::Client::new();
            let resp = client
                .post(format!("{base}/v1beta/models/{model}:generateContent"))
                .json(&body)
                .send()
                .await
                .map_err(|e| (-32000, format!("Lỗi gọi gateway TTS: {e}")))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                return Err((-32000, format!("Gateway HTTP {status}: {txt}")));
            }
            let val: Value = resp
                .json()
                .await
                .map_err(|e| (-32000, format!("JSON TTS không hợp lệ: {e}")))?;
            let inline = val
                .pointer("/candidates/0/content/parts/0/inlineData")
                .ok_or_else(|| (-32000, "Gateway TTS không trả về inlineData.".to_string()))?;
            let b64 = inline
                .get("data")
                .and_then(Value::as_str)
                .ok_or_else(|| (-32000, "Thiếu dữ liệu audio base64.".to_string()))?;
            let mime = inline
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("audio/wav");
            let bytes = BASE64_STANDARD
                .decode(b64)
                .map_err(|e| (-32000, format!("Giải mã base64 audio lỗi: {e}")))?;
            let out_path = save_media_output(
                hub_home,
                args.get("outputPath").and_then(Value::as_str),
                "generated-speech",
                mime,
                &bytes,
                "audio",
            )?;
            json!({
                "ok": true,
                "filePath": out_path.display().to_string(),
                "mimeType": mime,
                "sizeBytes": bytes.len(),
            })
            .to_string()
        }
        _ => return Err((-32601, format!("Tool không tồn tại: {name}"))),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": text }]
    }))
}

fn save_media_output(
    hub_home: &Path,
    output_path: Option<&str>,
    suggested_name: &str,
    mime: &str,
    bytes: &[u8],
    kind: &str,
) -> std::result::Result<std::path::PathBuf, (i32, String)> {
    if let Some(raw) = output_path.map(str::trim).filter(|s| !s.is_empty()) {
        let mut dest = std::path::PathBuf::from(raw);
        if dest.extension().is_none() {
            dest.set_extension(mime_to_extension(mime));
        }
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| (-32000, format!("Tạo thư mục lỗi: {e}")))?;
            }
        }
        fs::write(&dest, bytes).map_err(|e| (-32000, format!("Ghi tệp media lỗi: {e}")))?;
        return Ok(dest);
    }
    let (_, abs_path) =
        save_generated_bytes_in_inbox(hub_home, suggested_name, mime, bytes, None, kind)
            .map_err(|e| (-32000, e))?;
    Ok(abs_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_media_mcp_tools() {
        let tools = list_tools_for("media");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["name"], "media_generate_image");
        assert_eq!(tools[1]["name"], "media_synthesize_speech");
    }
}
