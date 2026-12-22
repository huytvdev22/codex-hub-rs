//! Bộ công cụ nội bộ `assistant_telegram` gắn trực tiếp vào phiên `(bot_token, chat_id, topic_id)`
//! của `hub-telegram`. Ngăn model gọi nhầm MCP `codex_telegram` (bot thông báo cũ).

use crate::api_client::{sanitize_token, TelegramApiClient};
use hub_assistant::BuiltinToolProvider;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const TOOL_SEND_PHOTO: &str = "mcp__assistant_telegram__telegram_send_photo";
pub const TOOL_SEND_FILE: &str = "mcp__assistant_telegram__telegram_send_file";
pub const TOOL_SEND_MESSAGE: &str = "mcp__assistant_telegram__telegram_send_message";

const MAX_PHOTO_BYTES: u64 = 10 * 1024 * 1024;
const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;

pub struct TelegramBuiltinTools {
    api: Arc<TelegramApiClient>,
    bot_token: String,
    chat_id: i64,
    topic_id: Option<i64>,
}

impl TelegramBuiltinTools {
    pub fn new(
        api: Arc<TelegramApiClient>,
        bot_token: String,
        chat_id: i64,
        topic_id: Option<i64>,
    ) -> Self {
        Self {
            api,
            bot_token,
            chat_id,
            topic_id,
        }
    }

    fn verify_chat_id(&self, args: &Value) -> Result<(), String> {
        let Some(raw) = args.get("chatId").or_else(|| args.get("chat_id")) else {
            return Ok(());
        };
        if raw.is_null() {
            return Ok(());
        }
        let parsed = if let Some(n) = raw.as_i64() {
            Some(n)
        } else if let Some(s) = raw.as_str() {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            trimmed.parse::<i64>().ok()
        } else {
            None
        };
        match parsed {
            Some(id) if id == self.chat_id => Ok(()),
            Some(_) => Err("Không được phép gửi sang chatId khác cuộc trò chuyện hiện tại.".into()),
            None => Err("Giá trị chatId không hợp lệ.".into()),
        }
    }

    fn resolve_file_path(args: &Value) -> Result<PathBuf, String> {
        let raw = args
            .get("filePath")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số filePath.".to_string())?;
        Ok(expand_tilde(raw))
    }

    fn read_validated_file(path: &Path, max_bytes: u64) -> Result<(String, Vec<u8>), String> {
        let meta = fs::metadata(path)
            .map_err(|e| format!("Không thể truy cập tệp {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!(
                "Đường dẫn không phải tệp thường: {}",
                path.display()
            ));
        }
        let size = meta.len();
        if size == 0 {
            return Err(format!("Tệp rỗng (0 byte): {}", path.display()));
        }
        if size > max_bytes {
            let mb = max_bytes / (1024 * 1024);
            return Err(format!(
                "Tệp vượt quá giới hạn {mb} MiB ({size} bytes): {}",
                path.display()
            ));
        }
        let bytes =
            fs::read(path).map_err(|e| format!("Không thể đọc tệp {}: {e}", path.display()))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("attachment")
            .to_string();
        Ok((file_name, bytes))
    }

    async fn handle_send_photo(&self, args: &Value) -> Result<String, String> {
        self.verify_chat_id(args)?;
        let path = Self::resolve_file_path(args)?;
        let meta = fs::metadata(&path)
            .map_err(|e| format!("Không thể truy cập ảnh {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!(
                "Đường dẫn ảnh không phải tệp thường: {}",
                path.display()
            ));
        }
        let size = meta.len();
        if size == 0 {
            return Err(format!("Tệp ảnh rỗng (0 byte): {}", path.display()));
        }
        if size > MAX_DOCUMENT_BYTES {
            return Err(format!(
                "Ảnh vượt quá giới hạn 50 MiB của Telegram ({size} bytes)."
            ));
        }
        let (file_name, bytes) = Self::read_validated_file(&path, MAX_DOCUMENT_BYTES)?;
        let mime = guess_mime_type(&path, true);
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let size_bytes = bytes.len();

        let (res, sent_as) = if size <= MAX_PHOTO_BYTES {
            (
                self.api
                    .send_photo_bytes(
                        &self.bot_token,
                        self.chat_id,
                        self.topic_id,
                        &file_name,
                        mime,
                        bytes,
                        caption,
                    )
                    .await,
                "photo",
            )
        } else {
            (
                self.api
                    .send_document_bytes_plain(
                        &self.bot_token,
                        self.chat_id,
                        self.topic_id,
                        &file_name,
                        mime,
                        bytes,
                        caption,
                    )
                    .await,
                "document",
            )
        };

        if !res.ok {
            let err = res
                .error
                .unwrap_or_else(|| "Gửi ảnh Telegram thất bại.".to_string());
            return Err(sanitize_token(&err, &self.bot_token));
        }
        let message_id = res
            .result
            .as_ref()
            .and_then(|v| v.get("message_id"))
            .and_then(Value::as_i64);
        Ok(json!({
            "ok": true,
            "chatId": self.chat_id,
            "messageId": message_id,
            "fileName": file_name,
            "sizeBytes": size_bytes,
            "sentAs": sent_as,
        })
        .to_string())
    }

    async fn handle_send_file(&self, args: &Value) -> Result<String, String> {
        self.verify_chat_id(args)?;
        let path = Self::resolve_file_path(args)?;
        let (file_name, bytes) = Self::read_validated_file(&path, MAX_DOCUMENT_BYTES)?;
        let mime = guess_mime_type(&path, false);
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let size_bytes = bytes.len();

        let res = self
            .api
            .send_document_bytes_plain(
                &self.bot_token,
                self.chat_id,
                self.topic_id,
                &file_name,
                mime,
                bytes,
                caption,
            )
            .await;

        if !res.ok {
            let err = res
                .error
                .unwrap_or_else(|| "Gửi tệp Telegram thất bại.".to_string());
            return Err(sanitize_token(&err, &self.bot_token));
        }
        let message_id = res
            .result
            .as_ref()
            .and_then(|v| v.get("message_id"))
            .and_then(Value::as_i64);
        Ok(json!({
            "ok": true,
            "chatId": self.chat_id,
            "messageId": message_id,
            "fileName": file_name,
            "sizeBytes": size_bytes,
        })
        .to_string())
    }

    async fn handle_send_message(&self, args: &Value) -> Result<String, String> {
        self.verify_chat_id(args)?;
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số text.".to_string())?;
        let disable_preview = args
            .get("disableWebPagePreview")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let res = self
            .api
            .send_plain_message(
                &self.bot_token,
                self.chat_id,
                self.topic_id,
                text,
                disable_preview,
            )
            .await;
        if !res.ok {
            let err = res
                .error
                .unwrap_or_else(|| "Gửi tin nhắn Telegram thất bại.".to_string());
            return Err(sanitize_token(&err, &self.bot_token));
        }
        let message_id = res
            .result
            .as_ref()
            .and_then(|v| v.get("message_id"))
            .and_then(Value::as_i64);
        Ok(json!({
            "ok": true,
            "chatId": self.chat_id,
            "messageId": message_id,
        })
        .to_string())
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for TelegramBuiltinTools {
    fn server_name(&self) -> &str {
        "assistant_telegram"
    }

    fn shadowed_mcp_servers(&self) -> Vec<String> {
        vec![
            "codex_telegram".to_string(),
            "assistant_telegram".to_string(),
        ]
    }

    fn tool_schemas(&self) -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "name": TOOL_SEND_PHOTO,
                "description": "Gửi trực tiếp ảnh từ máy cục bộ vào đúng cuộc trò chuyện Telegram hiện tại (bot codex-hub-rs). Không gửi sang bot thông báo khác.",
                "parameters": {
                    "type": "object",
                    "required": ["filePath"],
                    "properties": {
                        "filePath": {
                            "type": "string",
                            "description": "Đường dẫn tuyệt đối (hoặc ~/) tới tệp ảnh trên máy."
                        },
                        "caption": {
                            "type": "string",
                            "description": "Chú thích ngắn đi kèm ảnh (tùy chọn)."
                        }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_SEND_FILE,
                "description": "Gửi trực tiếp tệp từ máy cục bộ vào đúng cuộc trò chuyện Telegram hiện tại (bot codex-hub-rs). Không gửi sang bot thông báo khác.",
                "parameters": {
                    "type": "object",
                    "required": ["filePath"],
                    "properties": {
                        "filePath": {
                            "type": "string",
                            "description": "Đường dẫn tuyệt đối (hoặc ~/) tới tệp trên máy."
                        },
                        "caption": {
                            "type": "string",
                            "description": "Chú thích ngắn đi kèm tệp (tùy chọn)."
                        }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_SEND_MESSAGE,
                "description": "Gửi một tin nhắn văn bản bổ sung vào đúng cuộc trò chuyện Telegram hiện tại (bot codex-hub-rs).",
                "parameters": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": {
                            "type": "string",
                            "description": "Nội dung văn bản cần gửi."
                        },
                        "disableWebPagePreview": {
                            "type": "boolean",
                            "description": "Tắt xem trước liên kết (mặc định true)."
                        }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        let normalized = wire_name
            .trim()
            .strip_prefix("functions.")
            .unwrap_or(wire_name.trim());
        match normalized {
            TOOL_SEND_PHOTO | "telegram_send_photo" => {
                Some(self.handle_send_photo(&arguments).await)
            }
            TOOL_SEND_FILE | "telegram_send_file" => Some(self.handle_send_file(&arguments).await),
            TOOL_SEND_MESSAGE | "telegram_send_message" => {
                Some(self.handle_send_message(&arguments).await)
            }
            _ => None,
        }
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn guess_mime_type(path: &Path, is_photo_default: bool) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        _ if is_photo_default => "image/png",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    async fn spawn_mock_telegram_api() -> (
        String,
        Arc<Mutex<Vec<(String, Vec<u8>)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let base_url = format!("http://{addr}");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let cap_clone = Arc::clone(&captured);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_len: usize = 0;

                while let Ok(n) = sock.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let headers = String::from_utf8_lossy(&buf[..pos]);
                            for line in headers.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse::<usize>().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(h_end) = header_end {
                        if buf.len() >= h_end + content_len {
                            break;
                        }
                    }
                }

                let req_line = String::from_utf8_lossy(&buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                let path = req_line.split_whitespace().nth(1).unwrap_or("").to_string();
                cap_clone.lock().unwrap().push((path, buf));

                let body = r#"{"ok":true,"result":{"message_id":777}}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        (base_url, captured, handle)
    }

    #[tokio::test]
    async fn sends_photo_and_file_to_bound_chat_and_blocks_mismatch() {
        let (base_url, captured, srv) = spawn_mock_telegram_api().await;
        let token = "123456:TEST_SECRET_TOKEN_XYZ";
        let api = Arc::new(TelegramApiClient::new(&base_url, 15));
        let tools = TelegramBuiltinTools::new(api, token.into(), 999888, Some(42));

        assert_eq!(tools.server_name(), "assistant_telegram");
        assert!(tools
            .shadowed_mcp_servers()
            .contains(&"codex_telegram".to_string()));

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-builtin-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let photo_path = tmp.join("shot.png");
        fs::write(&photo_path, b"\x89PNG\r\n\x1a\npayload").expect("write png");
        let doc_path = tmp.join("report.txt");
        fs::write(&doc_path, b"hello document").expect("write txt");

        // 1. Gửi ảnh đúng chat_id & topic_id
        let photo_res = tools
            .execute(
                TOOL_SEND_PHOTO,
                json!({
                    "filePath": photo_path.to_string_lossy(),
                    "caption": "Ảnh chụp màn hình"
                }),
            )
            .await
            .expect("handled")
            .expect("send photo ok");
        let photo_json: Value = serde_json::from_str(&photo_res).expect("json");
        assert_eq!(photo_json["ok"], true);
        assert_eq!(photo_json["chatId"], 999888);
        assert_eq!(photo_json["messageId"], 777);
        assert_eq!(photo_json["sentAs"], "photo");

        // 2. Gửi tệp đúng chat_id
        let file_res = tools
            .execute(
                "functions.telegram_send_file",
                json!({ "filePath": doc_path.to_string_lossy() }),
            )
            .await
            .expect("handled")
            .expect("send file ok");
        let file_json: Value = serde_json::from_str(&file_res).expect("json");
        assert_eq!(file_json["ok"], true);
        assert_eq!(file_json["fileName"], "report.txt");

        // 3. Chặn chatId khác cuộc trò chuyện hiện tại
        let mismatch = tools
            .execute(
                TOOL_SEND_PHOTO,
                json!({
                    "filePath": photo_path.to_string_lossy(),
                    "chatId": 111222
                }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(mismatch.contains("Không được phép gửi sang chatId khác"));
        assert!(!mismatch.contains(token));

        // 4. Báo lỗi khi tệp không tồn tại, không lộ token
        let missing = tools
            .execute(
                TOOL_SEND_FILE,
                json!({ "filePath": tmp.join("missing.pdf").to_string_lossy() }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(missing.contains("Không thể truy cập tệp"));
        assert!(!missing.contains(token));

        // 5. Xác minh đúng HTTP path & multipart field gửi tới mock Telegram
        let reqs = captured.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].0, format!("/bot{token}/sendPhoto"));
        let req0_body = String::from_utf8_lossy(&reqs[0].1);
        assert!(req0_body.contains("name=\"chat_id\""));
        assert!(req0_body.contains("999888"));
        assert!(req0_body.contains("name=\"message_thread_id\""));
        assert!(req0_body.contains("42"));
        assert!(req0_body.contains("name=\"photo\""));

        assert_eq!(reqs[1].0, format!("/bot{token}/sendDocument"));
        let req1_body = String::from_utf8_lossy(&reqs[1].1);
        assert!(req1_body.contains("name=\"document\""));
        assert!(req1_body.contains("report.txt"));

        // 6. Tool không thuộc assistant_telegram -> None để rơi về MCP ngoài
        assert!(tools
            .execute("mcp__agent-desktop__desktop_screenshot", json!({}))
            .await
            .is_none());

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }
}
