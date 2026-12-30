//! Bộ công cụ nội bộ cho Desktop Chat (`assistant_desktop`).
//! Shadow `codex_telegram` và `assistant_telegram` để không gửi nhầm ảnh/tệp sang bot Telegram.

use crate::local_tools::is_path_denied;
use crate::mcp_runtime::BuiltinToolProvider;
use crate::media_inbox::{stage_local_file_in_inbox, upsert_chat_attachment, ChatAttachment};
use crate::AssistantTurnEvent;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const DESKTOP_SEND_PHOTO: &str = "assistant_send_photo";
pub const DESKTOP_SEND_FILE: &str = "assistant_send_file";

pub struct DesktopBuiltinTools {
    hub_home: PathBuf,
    attachments: Arc<Mutex<Vec<ChatAttachment>>>,
    progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
}

impl DesktopBuiltinTools {
    pub fn new(
        hub_home: impl Into<PathBuf>,
        attachments: Arc<Mutex<Vec<ChatAttachment>>>,
        progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
    ) -> Self {
        Self {
            hub_home: hub_home.into(),
            attachments,
            progress_tx,
        }
    }

    fn resolve_path(args: &Value) -> Result<PathBuf, String> {
        let raw = args
            .get("filePath")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `filePath`.".to_string())?;
        if raw == "~" {
            if let Some(h) = dirs::home_dir() {
                return Ok(h);
            }
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
            if let Some(h) = dirs::home_dir() {
                return Ok(h.join(rest));
            }
        }
        Ok(PathBuf::from(raw))
    }

    fn attach_file(&self, args: &Value, kind_override: Option<&str>) -> Result<String, String> {
        let path = Self::resolve_path(args)?;
        if is_path_denied(&path) {
            return Err(format!(
                "Từ chối đính kèm tệp trong vùng cấm cứng: {}",
                path.display()
            ));
        }
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let send_to_model = args
            .get("sendToModel")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let staged = stage_local_file_in_inbox(
            &self.hub_home,
            Path::new(&path),
            caption.clone(),
            kind_override,
        )?;
        let effective_send_to_model = send_to_model && staged.kind == "image";
        if let Ok(mut guard) = self.attachments.lock() {
            upsert_chat_attachment(&mut guard, staged.clone());
        }
        if let Some(tx) = &self.progress_tx {
            let _ = tx.send(AssistantTurnEvent::Attachment(staged.clone()));
        }
        Ok(json!({
            "ok": true,
            "attachedTo": "desktop_chat",
            "relativePath": staged.relative_path,
            "fileName": staged.file_name,
            "kind": staged.kind,
            "sizeBytes": staged.size_bytes,
            "caption": caption,
            "sendToModel": effective_send_to_model,
        })
        .to_string())
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for DesktopBuiltinTools {
    fn server_name(&self) -> &str {
        "assistant_desktop"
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
                "name": DESKTOP_SEND_PHOTO,
                "description": "Đính kèm trực tiếp ảnh từ máy cục bộ vào khung chat Desktop hiện tại (không gửi sang Telegram).",
                "parameters": {
                    "type": "object",
                    "required": ["filePath"],
                    "properties": {
                        "filePath": { "type": "string", "description": "Đường dẫn tuyệt đối (hoặc ~/) tới tệp ảnh." },
                        "caption": { "type": "string", "description": "Chú thích ngắn đi kèm ảnh (tùy chọn)." },
                        "sendToModel": { "type": "boolean", "description": "Đặt true nếu muốn nạp ảnh này vào lượt [[RESULT]] kế tiếp để bạn trực tiếp quan sát." }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": DESKTOP_SEND_FILE,
                "description": "Đính kèm trực tiếp tệp từ máy cục bộ vào khung chat Desktop hiện tại (không gửi sang Telegram).",
                "parameters": {
                    "type": "object",
                    "required": ["filePath"],
                    "properties": {
                        "filePath": { "type": "string", "description": "Đường dẫn tuyệt đối (hoặc ~/) tới tệp." },
                        "caption": { "type": "string", "description": "Chú thích ngắn đi kèm tệp (tùy chọn)." }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        let bare = wire_name
            .trim()
            .strip_prefix("functions.")
            .unwrap_or(wire_name.trim());
        match bare {
            DESKTOP_SEND_PHOTO
            | "mcp__assistant_desktop__assistant_send_photo"
            | "telegram_send_photo"
            | "mcp__assistant_telegram__telegram_send_photo" => {
                Some(self.attach_file(&arguments, Some("image")))
            }
            DESKTOP_SEND_FILE
            | "mcp__assistant_desktop__assistant_send_file"
            | "telegram_send_file"
            | "mcp__assistant_telegram__telegram_send_file" => {
                Some(self.attach_file(&arguments, None))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[tokio::test]
    async fn attaches_photo_to_desktop_and_shadows_telegram() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-desk-tool-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let img = tmp.join("chart.png");
        fs::write(&img, b"\x89PNG\r\n\x1a\ndata").expect("write png");

        let atts = Arc::new(Mutex::new(Vec::new()));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let tool = DesktopBuiltinTools::new(&tmp, atts.clone(), Some(tx));

        assert!(tool
            .shadowed_mcp_servers()
            .contains(&"codex_telegram".to_string()));
        let out = tool
            .execute(
                DESKTOP_SEND_PHOTO,
                json!({ "filePath": img.display().to_string(), "caption": "Biểu đồ" }),
            )
            .await
            .expect("handled")
            .expect("ok");
        assert!(out.contains("desktop_chat"));
        assert_eq!(atts.lock().unwrap().len(), 1);
        assert!(matches!(
            rx.try_recv(),
            Ok(AssistantTurnEvent::Attachment(_))
        ));

        let existing_rel = atts.lock().unwrap()[0].relative_path.clone();
        let existing_abs = tmp.join("assistant-inbox").join(&existing_rel);
        let out_dup = tool
            .execute(
                DESKTOP_SEND_PHOTO,
                json!({ "filePath": existing_abs.display().to_string(), "caption": "Chú thích mới" }),
            )
            .await
            .expect("handled")
            .expect("ok");
        assert!(out_dup.contains("desktop_chat"));
        assert_eq!(atts.lock().unwrap().len(), 1);
        assert_eq!(
            atts.lock().unwrap()[0].caption.as_deref(),
            Some("Chú thích mới")
        );

        let denied = tool
            .execute(DESKTOP_SEND_FILE, json!({ "filePath": "~/.ssh/id_rsa" }))
            .await
            .expect("handled")
            .unwrap_err();
        assert!(denied.contains("vùng cấm cứng"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
