//! Quản lý tệp media/ảnh trong `~/.codex-hub/assistant-inbox/` cho Desktop Chat & Scheduler.
//! Đảm bảo quyền `0600` (thư mục `0700`) và chống path traversal / symlink thoát thư mục.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_core::{atomic_write_private_file, ensure_private_dir, NormalizedImageAttachment};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const INBOX_DIR_NAME: &str = "assistant-inbox";
pub const MAX_INBOX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_INBOX_DOC_BYTES: u64 = 50 * 1024 * 1024;
const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

/// Mô tả tệp đính kèm được lưu trữ gắn với tin nhắn hội thoại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachment {
    /// Đường dẫn tương đối bên trong `~/.codex-hub/assistant-inbox/` (ví dụ `2026-12-22/170000_shot.png`).
    pub relative_path: String,
    pub file_name: String,
    /// `"image"` | `"document"` | `"audio"`.
    pub kind: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub size_bytes: u64,
}

/// Dữ liệu ảnh base64/data-url gửi từ giao diện Desktop.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingDesktopImage {
    pub name: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    pub data_url: String,
}

pub fn inbox_root(hub_home: &Path) -> PathBuf {
    hub_home.join(INBOX_DIR_NAME)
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
        cleaned.chars().take(120).collect()
    }
}

pub fn guess_mime_from_path(path: &Path) -> &'static str {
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
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain; charset=utf-8",
        "json" => "application/json",
        "csv" => "text/csv; charset=utf-8",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "srt" => "application/x-subrip; charset=utf-8",
        "vtt" => "text/vtt; charset=utf-8",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

pub fn mime_to_extension(mime: &str) -> &'static str {
    let lower = mime.to_ascii_lowercase();
    if lower.contains("jpeg") || lower.contains("jpg") {
        "jpg"
    } else if lower.contains("webp") {
        "webp"
    } else if lower.contains("gif") {
        "gif"
    } else if lower.contains("png") {
        "png"
    } else if lower.contains("wav") {
        "wav"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "mp3"
    } else if lower.contains("ogg") {
        "ogg"
    } else if lower.contains("flac") {
        "flac"
    } else if lower.contains("subrip") || lower.contains("srt") {
        "srt"
    } else if lower.contains("vtt") {
        "vtt"
    } else if lower.contains("json") {
        "json"
    } else if lower.contains("text/plain") {
        "txt"
    } else {
        "bin"
    }
}

pub fn is_image_mime(mime: &str) -> bool {
    mime.trim().to_ascii_lowercase().starts_with("image/")
}

/// Giải mã data URL hoặc base64 thuần thành `(mime_type, bytes)`.
pub fn decode_image_payload(
    raw_data_url: &str,
    hint_mime: Option<&str>,
) -> Result<(String, Vec<u8>), String> {
    let trimmed = raw_data_url.trim();
    let (mime, b64) = if let Some(rest) = trimmed.strip_prefix("data:") {
        let (meta, payload) = rest
            .split_once(',')
            .ok_or_else(|| "Data URL ảnh không hợp lệ (thiếu dấu phẩy).".to_string())?;
        let mime_part = meta
            .split(';')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("image/png");
        (mime_part.to_ascii_lowercase(), payload.trim())
    } else {
        let m = hint_mime
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("image/png")
            .to_ascii_lowercase();
        (m, trimmed)
    };
    if !is_image_mime(&mime) {
        return Err(format!("Định dạng ảnh không được hỗ trợ: {mime}"));
    }
    let clean_b64: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = BASE64_STANDARD
        .decode(clean_b64)
        .map_err(|e| format!("Giải mã base64 ảnh thất bại: {e}"))?;
    if bytes.is_empty() {
        return Err("Dữ liệu ảnh rỗng.".to_string());
    }
    if bytes.len() > MAX_INBOX_IMAGE_BYTES {
        return Err(format!(
            "Ảnh vượt quá giới hạn {} MiB.",
            MAX_INBOX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    Ok((mime, bytes))
}

/// Lưu ảnh người dùng gửi từ Desktop vào `~/.codex-hub/assistant-inbox/YYYY-MM-DD/`
/// và trả về cả `(ChatAttachment, NormalizedImageAttachment)`.
pub fn save_desktop_image_to_inbox(
    hub_home: &Path,
    img: &IncomingDesktopImage,
) -> Result<(ChatAttachment, NormalizedImageAttachment), String> {
    let (mime, bytes) = decode_image_payload(&img.data_url, img.mime_type.as_deref())?;
    let day = format_vn_date_now();
    let root = inbox_root(hub_home);
    let day_dir = root.join(&day);
    ensure_private_dir(&day_dir).map_err(|e| format!("Không tạo được thư mục inbox: {e}"))?;

    let fallback = format!("image.{}", mime_to_extension(&mime));
    let safe_name = sanitize_file_name(&img.name, &fallback);
    let stored_name = format!("{}_{}", unix_now_ms(), safe_name);
    let dest = day_dir.join(&stored_name);
    atomic_write_private_file(&dest, &bytes).map_err(|e| format!("Lỗi lưu ảnh inbox: {e}"))?;

    let rel = format!("{day}/{stored_name}");
    let normalized_data_url = format!("data:{mime};base64,{}", BASE64_STANDARD.encode(&bytes));
    let chat_att = ChatAttachment {
        relative_path: rel,
        file_name: safe_name.clone(),
        kind: "image".to_string(),
        mime_type: mime.clone(),
        caption: None,
        size_bytes: bytes.len() as u64,
    };
    let norm = NormalizedImageAttachment {
        name: safe_name,
        mime_type: mime,
        data_url: normalized_data_url,
        detail: None,
    };
    Ok((chat_att, norm))
}

/// Lưu bytes media được sinh nội bộ (ví dụ ảnh Gemini Image / audio AI Studio TTS)
/// vào `~/.codex-hub/assistant-inbox/YYYY-MM-DD/` với quyền `0600` (thư mục `0700`).
pub fn save_generated_bytes_in_inbox(
    hub_home: &Path,
    suggested_name: &str,
    mime_type: &str,
    bytes: &[u8],
    caption: Option<String>,
    kind: &str,
) -> Result<(ChatAttachment, PathBuf), String> {
    if bytes.is_empty() {
        return Err("Dữ liệu media sinh ra rỗng (0 byte).".to_string());
    }
    if bytes.len() as u64 > MAX_INBOX_DOC_BYTES {
        return Err(format!(
            "Tệp media vượt quá giới hạn 50 MiB ({} bytes).",
            bytes.len()
        ));
    }
    let day = format_vn_date_now();
    let root = inbox_root(hub_home);
    let day_dir = root.join(&day);
    ensure_private_dir(&day_dir).map_err(|e| format!("Không tạo được thư mục inbox: {e}"))?;

    let ext = mime_to_extension(mime_type);
    let fallback = format!("{kind}.{ext}");
    let safe_name = sanitize_file_name(suggested_name, &fallback);
    let final_name = if Path::new(&safe_name).extension().is_some() {
        safe_name
    } else {
        format!("{safe_name}.{ext}")
    };
    let stored_name = format!("{}_{}", unix_now_ms(), final_name);
    let dest = day_dir.join(&stored_name);
    atomic_write_private_file(&dest, bytes).map_err(|e| format!("Lỗi lưu media inbox: {e}"))?;

    let rel = format!("{day}/{stored_name}");
    let att = ChatAttachment {
        relative_path: rel,
        file_name: final_name,
        kind: kind.to_string(),
        mime_type: mime_type.to_string(),
        caption,
        size_bytes: bytes.len() as u64,
    };
    Ok((att, dest))
}

/// Sao chép hoặc đăng ký tệp cục bộ vào `~/.codex-hub/assistant-inbox/YYYY-MM-DD/`
/// để UI Desktop phục vụ an toàn qua `GET /admin/assistant/media?path=...`.
pub fn stage_local_file_in_inbox(
    hub_home: &Path,
    source_path: &Path,
    caption: Option<String>,
    kind_override: Option<&str>,
) -> Result<ChatAttachment, String> {
    let canonical_src = fs::canonicalize(source_path)
        .map_err(|e| format!("Không truy cập được tệp {}: {e}", source_path.display()))?;
    let meta = fs::metadata(&canonical_src)
        .map_err(|e| format!("Không đọc được metadata {}: {e}", canonical_src.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "Đường dẫn không phải tệp thường: {}",
            canonical_src.display()
        ));
    }
    let size_bytes = meta.len();
    if size_bytes == 0 {
        return Err(format!("Tệp rỗng (0 byte): {}", canonical_src.display()));
    }
    if size_bytes > MAX_INBOX_DOC_BYTES {
        return Err(format!(
            "Tệp vượt quá giới hạn 50 MiB ({size_bytes} bytes)."
        ));
    }

    let root = inbox_root(hub_home);
    ensure_private_dir(&root).map_err(|e| format!("Không tạo được thư mục inbox: {e}"))?;
    let canonical_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let file_name = canonical_src
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| sanitize_file_name(s, "attachment"))
        .unwrap_or_else(|| "attachment".to_string());
    let mime = guess_mime_from_path(&canonical_src).to_string();
    let kind = kind_override.map(str::to_string).unwrap_or_else(|| {
        if is_image_mime(&mime) {
            "image".to_string()
        } else if mime.starts_with("audio/") {
            "audio".to_string()
        } else {
            "document".to_string()
        }
    });

    // Nếu tệp đã nằm sẵn trong assistant-inbox thì dùng luôn đường dẫn tương đối.
    if let Ok(rel) = canonical_src.strip_prefix(&canonical_root) {
        let rel_str = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if !rel_str.is_empty() {
            return Ok(ChatAttachment {
                relative_path: rel_str,
                file_name,
                kind,
                mime_type: mime,
                caption,
                size_bytes,
            });
        }
    }

    let day = format_vn_date_now();
    let day_dir = root.join(&day);
    ensure_private_dir(&day_dir).map_err(|e| format!("Không tạo được thư mục ngày inbox: {e}"))?;
    let stored_name = format!("{}_{}", unix_now_ms(), file_name);
    let dest = day_dir.join(&stored_name);
    let bytes = fs::read(&canonical_src)
        .map_err(|e| format!("Không đọc được tệp {}: {e}", canonical_src.display()))?;
    atomic_write_private_file(&dest, &bytes).map_err(|e| format!("Lỗi sao chép vào inbox: {e}"))?;

    Ok(ChatAttachment {
        relative_path: format!("{day}/{stored_name}"),
        file_name,
        kind,
        mime_type: mime,
        caption,
        size_bytes,
    })
}

/// Kiểm tra đường dẫn tương đối tuyệt đối an toàn nằm bên trong `~/.codex-hub/assistant-inbox/`.
pub fn resolve_safe_inbox_file(hub_home: &Path, relative_path: &str) -> Result<PathBuf, String> {
    let trimmed = relative_path.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return Err("Đường dẫn tệp media không hợp lệ.".to_string());
    }
    let rel = Path::new(&trimmed);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err("Đường dẫn tệp media chứa thành phần bị cấm.".to_string());
            }
        }
    }
    let root = inbox_root(hub_home);
    if !root.is_dir() {
        return Err("Không tìm thấy thư mục assistant-inbox.".to_string());
    }
    let canonical_root =
        fs::canonicalize(&root).map_err(|e| format!("Không kiểm tra được thư mục inbox: {e}"))?;
    let candidate = root.join(rel);
    let canonical_file = fs::canonicalize(&candidate)
        .map_err(|_| "Không tìm thấy tệp media yêu cầu.".to_string())?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err("Từ chối truy cập tệp nằm ngoài assistant-inbox.".to_string());
    }
    let meta = fs::metadata(&canonical_file)
        .map_err(|_| "Không đọc được thông tin tệp media.".to_string())?;
    if !meta.is_file() {
        return Err("Đường dẫn media không phải tệp thường.".to_string());
    }
    Ok(canonical_file)
}

/// Thêm hoặc gộp đính kèm theo `relative_path` chuẩn hóa để tránh nhân đôi cùng 1 tệp trong khung chat.
/// Trả về `true` nếu thêm mới, `false` nếu đã gộp vào mục sẵn có.
pub fn upsert_chat_attachment(list: &mut Vec<ChatAttachment>, incoming: ChatAttachment) -> bool {
    let incoming_key = incoming.relative_path.trim().replace('\\', "/");
    if !incoming_key.is_empty() {
        if let Some(existing) = list
            .iter_mut()
            .find(|item| item.relative_path.trim().replace('\\', "/") == incoming_key)
        {
            if let Some(cap) = incoming
                .caption
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                existing.caption = Some(cap.to_string());
            }
            if existing.size_bytes == 0 && incoming.size_bytes > 0 {
                existing.size_bytes = incoming.size_bytes;
            }
            return false;
        }
    }
    list.push(incoming);
    true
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
    use uuid::Uuid;

    #[test]
    fn saves_image_and_blocks_path_traversal() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-inbox-{}", Uuid::new_v4()));
        let png_b64 = BASE64_STANDARD.encode(b"\x89PNG\r\n\x1a\ndemo");
        let (att, norm) = save_desktop_image_to_inbox(
            &tmp,
            &IncomingDesktopImage {
                name: "../ảnh test (1).png".into(),
                mime_type: None,
                data_url: format!("data:image/png;base64,{png_b64}"),
            },
        )
        .expect("save ok");
        assert_eq!(att.kind, "image");
        assert!(norm.data_url.starts_with("data:image/png;base64,"));

        let resolved = resolve_safe_inbox_file(&tmp, &att.relative_path).expect("safe resolve");
        assert!(resolved.is_file());

        assert!(resolve_safe_inbox_file(&tmp, "../config.json").is_err());
        assert!(resolve_safe_inbox_file(&tmp, "/etc/passwd").is_err());
        assert!(resolve_safe_inbox_file(&tmp, "2026-12-22/../../secret").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn upserts_chat_attachments_without_duplicating_same_relative_path() {
        let mut list = Vec::new();
        let added_first = upsert_chat_attachment(
            &mut list,
            ChatAttachment {
                relative_path: "2026-12-30/123_generated-image.png".into(),
                file_name: "generated-image.png".into(),
                kind: "image".into(),
                mime_type: "image/png".into(),
                caption: None,
                size_bytes: 0,
            },
        );
        assert!(added_first);
        assert_eq!(list.len(), 1);

        let added_dup = upsert_chat_attachment(
            &mut list,
            ChatAttachment {
                relative_path: " 2026-12-30\\123_generated-image.png ".into(),
                file_name: "123_generated-image.png".into(),
                kind: "image".into(),
                mime_type: "image/png".into(),
                caption: Some("Ảnh Việt Nam 2100".into()),
                size_bytes: 2_224_368,
            },
        );
        assert!(!added_dup);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].caption.as_deref(), Some("Ảnh Việt Nam 2100"));
        assert_eq!(list[0].size_bytes, 2_224_368);

        let added_other = upsert_chat_attachment(
            &mut list,
            ChatAttachment {
                relative_path: "2026-12-30/456_other.png".into(),
                file_name: "other.png".into(),
                kind: "image".into(),
                mime_type: "image/png".into(),
                caption: None,
                size_bytes: 100,
            },
        );
        assert!(added_other);
        assert_eq!(list.len(), 2);
    }
}
