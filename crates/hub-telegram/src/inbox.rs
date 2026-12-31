//! Tải ảnh và tài liệu từ tin nhắn Telegram về `~/.codex-hub/assistant-inbox/YYYY-MM-DD/`.

use crate::api_client::TelegramApiClient;
use hub_core::{atomic_write_private_file, ensure_private_dir};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedInboxItem {
    pub file_path: PathBuf,
    pub kind: &'static str,
    pub original_name: String,
    pub size_bytes: usize,
}

pub struct InboxDownloader {
    inbox_dir: PathBuf,
}

impl InboxDownloader {
    pub fn new(hub_home: &Path) -> Self {
        Self {
            inbox_dir: hub_home.join("assistant-inbox"),
        }
    }

    pub async fn download_message_attachments(
        &self,
        api: &TelegramApiClient,
        bot_token: &str,
        message: &Value,
    ) -> Result<Vec<DownloadedInboxItem>, String> {
        let mut results = Vec::new();
        let has_photo = message
            .get("photo")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let has_doc = message
            .get("document")
            .and_then(|d| d.get("file_id"))
            .and_then(Value::as_str)
            .is_some();
        let has_voice = message
            .get("voice")
            .and_then(|d| d.get("file_id"))
            .and_then(Value::as_str)
            .is_some();
        let has_audio = message
            .get("audio")
            .and_then(|d| d.get("file_id"))
            .and_then(Value::as_str)
            .is_some();
        let has_video_note = message
            .get("video_note")
            .and_then(|d| d.get("file_id"))
            .and_then(Value::as_str)
            .is_some();

        if !has_photo && !has_doc && !has_voice && !has_audio && !has_video_note {
            return Ok(results);
        }

        let day_dir = self.inbox_dir.join(format_vn_date_now());
        ensure_private_dir(&day_dir).map_err(|e| format!("Không tạo được thư mục inbox: {e}"))?;

        if let Some(photos) = message.get("photo").and_then(Value::as_array) {
            if let Some(largest) = photos.last() {
                if let Some(file_id) = largest.get("file_id").and_then(Value::as_str) {
                    let orig = format!("photo_{}.jpg", unix_now_ms());
                    if let Ok(item) = self
                        .download_by_file_id(api, bot_token, file_id, &day_dir, &orig, "image")
                        .await
                    {
                        results.push(item);
                    }
                }
            }
        }

        if let Some(doc) = message.get("document") {
            if let Some(file_id) = doc.get("file_id").and_then(Value::as_str) {
                let mime = doc.get("mime_type").and_then(Value::as_str).unwrap_or("");
                let is_img = mime.starts_with("image/");
                let fallback = if is_img {
                    format!("image_{}.png", unix_now_ms())
                } else {
                    format!("file_{}.bin", unix_now_ms())
                };
                let orig = doc
                    .get("file_name")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_file_name(s, &fallback))
                    .unwrap_or(fallback);
                let kind = if is_img { "image" } else { "document" };
                if let Ok(item) = self
                    .download_by_file_id(api, bot_token, file_id, &day_dir, &orig, kind)
                    .await
                {
                    results.push(item);
                }
            }
        }

        if let Some(voice) = message.get("voice") {
            if let Some(file_id) = voice.get("file_id").and_then(Value::as_str) {
                let orig = format!("voice_{}.oga", unix_now_ms());
                if let Ok(item) = self
                    .download_by_file_id(api, bot_token, file_id, &day_dir, &orig, "voice")
                    .await
                {
                    results.push(item);
                }
            }
        }

        if let Some(audio) = message.get("audio") {
            if let Some(file_id) = audio.get("file_id").and_then(Value::as_str) {
                let mime = audio.get("mime_type").and_then(Value::as_str).unwrap_or("");
                let ext = audio_ext_from_mime(mime);
                let fallback = format!("audio_{}.{ext}", unix_now_ms());
                let orig = audio
                    .get("file_name")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_file_name(s, &fallback))
                    .unwrap_or(fallback);
                if let Ok(item) = self
                    .download_by_file_id(api, bot_token, file_id, &day_dir, &orig, "audio")
                    .await
                {
                    results.push(item);
                }
            }
        }

        if let Some(vnote) = message.get("video_note") {
            if let Some(file_id) = vnote.get("file_id").and_then(Value::as_str) {
                let orig = format!("videonote_{}.mp4", unix_now_ms());
                if let Ok(item) = self
                    .download_by_file_id(api, bot_token, file_id, &day_dir, &orig, "video_note")
                    .await
                {
                    results.push(item);
                }
            }
        }

        Ok(results)
    }

    async fn download_by_file_id(
        &self,
        api: &TelegramApiClient,
        bot_token: &str,
        file_id: &str,
        target_dir: &Path,
        original_name: &str,
        kind: &'static str,
    ) -> Result<DownloadedInboxItem, String> {
        let meta = api.get_file(bot_token, file_id).await;
        let remote_path = meta
            .result
            .as_ref()
            .and_then(|v| v.get("file_path"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                meta.error
                    .unwrap_or_else(|| "Không lấy được đường dẫn tệp từ Telegram.".into())
            })?;
        let bytes = api.download_file(bot_token, remote_path).await?;
        let safe_name = sanitize_file_name(original_name, "item.bin");
        let dest = target_dir.join(format!("{}_{}", unix_now_ms(), safe_name));
        atomic_write_private_file(&dest, &bytes).map_err(|e| format!("Lỗi lưu tệp inbox: {e}"))?;
        Ok(DownloadedInboxItem {
            file_path: dest,
            kind,
            original_name: safe_name,
            size_bytes: bytes.len(),
        })
    }
}

fn audio_ext_from_mime(mime: &str) -> &'static str {
    let lower = mime.to_ascii_lowercase();
    if lower.contains("ogg") || lower.contains("opus") {
        "oga"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "mp3"
    } else if lower.contains("wav") {
        "wav"
    } else if lower.contains("flac") {
        "flac"
    } else if lower.contains("mp4") || lower.contains("m4a") || lower.contains("aac") {
        "m4a"
    } else {
        "bin"
    }
}

pub fn sanitize_file_name(raw: &str, fallback: &str) -> String {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_vn_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + VN_UTC_OFFSET_SECS;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_unsafe_file_names() {
        assert_eq!(
            sanitize_file_name("../../báo cáo (1).pdf", "fb.bin"),
            "b_o_c_o__1_.pdf"
        );
        assert_eq!(sanitize_file_name("..", "fb.bin"), "fb.bin");
        assert_eq!(sanitize_file_name("", "fb.bin"), "fb.bin");
    }
}
