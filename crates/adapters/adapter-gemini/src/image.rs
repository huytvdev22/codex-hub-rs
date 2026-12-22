//! Hiện thực `ImageGenerationProvider` trên Google Gemini Web (`Create image` / `Tạo hình ảnh`).

use crate::selectors::{
    GEMINI_ASPECT_RATIO_CHIP, GEMINI_COMPANION_RADIO_ITEM, GEMINI_COMPOSER,
    GEMINI_CREATE_IMAGE_MENU_ITEM, GEMINI_DESELECT_IMAGES_CHIP, GEMINI_DOWNLOAD_FULL_SIZE_BUTTON,
    GEMINI_ERROR_BANNER, GEMINI_GENERATED_IMAGE, GEMINI_IMAGE_FILE_INPUT, GEMINI_OPEN_MENU_OVERLAY,
    GEMINI_SEND_BUTTON, GEMINI_UPLOAD_AND_TOOLS_BUTTON,
};
use crate::url::{
    detect_gemini_signed_out_dom, dismiss_discovery_dialog_if_visible, is_gemini_auth_url,
    read_current_url, GEMINI_HOME_URL, GEMINI_ORIGIN,
};
use crate::{submit_prompt, wait_for_composer, GeminiAdapter};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_cdp::{
    allow_downloads_to, attach_in_memory_files, block_downloads, CdpPageSession, FileAttachMode,
    HumanInteractionDriver, InMemoryFile, InsertTextOptions, VerifiedCdpClick, VerifiedClickPolicy,
    VerifiedClickState,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ImageTurnInput, ImageTurnOutput, ProviderId,
    WebProtocolErrorCode,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

/// Ánh xạ chuỗi `size` kiểu OpenAI (`1024x1024`, `1536x1024`, ...) sang tỉ lệ khung hình Gemini.
pub fn resolve_gemini_aspect_ratio(
    aspect_ratio: Option<&str>,
    size: Option<&str>,
) -> Option<String> {
    if let Some(ar) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(ar.to_string());
    }
    let raw = size.map(str::trim).filter(|s| !s.is_empty())?;
    match raw.to_ascii_lowercase().as_str() {
        "1:1" | "1024x1024" | "512x512" | "256x256" => Some("1:1".to_string()),
        "16:9" | "1536x1024" | "1792x1024" | "1280x720" => Some("16:9".to_string()),
        "9:16" | "1024x1536" | "1024x1792" | "720x1280" => Some("9:16".to_string()),
        "4:3" | "1024x768" => Some("4:3".to_string()),
        "3:4" | "768x1024" => Some("3:4".to_string()),
        _ => None,
    }
}

/// Kiểm tra nội dung phản hồi văn bản xem Gemini có từ chối tạo ảnh hay báo hết hạn mức không.
pub fn classify_image_text_error(profile_id: &str, text: &str) -> Option<HubError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let quota_markers = [
        "limit reached",
        "limit resets",
        "you've reached",
        "you’ve reached",
        "rate limit",
        "too many requests",
        "đạt đến giới hạn",
        "đã đạt giới hạn",
        "hết hạn mức",
    ];
    if quota_markers.iter().any(|m| lower.contains(m)) {
        return Some(HubError::QuotaExhausted {
            provider: ProviderId::Gemini,
            profile_id: profile_id.to_string(),
            reset_at: None,
            message: trimmed.to_string(),
        });
    }
    let refusal_markers = [
        "cannot generate",
        "can't generate",
        "can’t generate",
        "unable to generate",
        "cannot create",
        "can't create",
        "against my policy",
        "against our policies",
        "safety guidelines",
        "không thể tạo hình",
        "không thể tạo ảnh",
        "không thể vẽ",
        "vi phạm chính sách",
    ];
    if refusal_markers.iter().any(|m| lower.contains(m)) {
        return Some(HubError::SafeguardBlocked {
            provider: ProviderId::Gemini,
            message: trimmed.to_string(),
        });
    }
    None
}

#[derive(Debug, Deserialize)]
struct ExtractedImagePayload {
    #[serde(rename = "dataUrl")]
    data_url: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// Phân giải `data:<mime>;base64,<payload>` thành `(mime_type, bytes)`.
pub fn decode_data_url(data_url: &str) -> Result<(String, Vec<u8>), HubError> {
    let rest = data_url
        .strip_prefix("data:")
        .ok_or_else(|| HubError::Protocol {
            code: WebProtocolErrorCode::InvalidToolShape,
            message: "URL ảnh trích xuất không phải data URL".to_string(),
        })?;
    let (header, payload) = rest.split_once(',').ok_or_else(|| HubError::Protocol {
        code: WebProtocolErrorCode::InvalidToolShape,
        message: "Data URL ảnh thiếu dấu phẩy phân tách".to_string(),
    })?;
    let is_base64 = header.ends_with(";base64");
    let mime = header.strip_suffix(";base64").unwrap_or(header).trim();
    let mime_type = if mime.is_empty() {
        "image/png".to_string()
    } else {
        mime.to_string()
    };
    if !is_base64 {
        return Err(HubError::Protocol {
            code: WebProtocolErrorCode::InvalidToolShape,
            message: "Data URL ảnh không được mã hóa base64".to_string(),
        });
    }
    let bytes = BASE64_STANDARD
        .decode(payload.trim())
        .map_err(|e| HubError::Protocol {
            code: WebProtocolErrorCode::InvalidToolShape,
            message: format!("Base64 ảnh không hợp lệ: {e}"),
        })?;
    Ok((mime_type, bytes))
}

async fn ensure_create_image_mode(session: &CdpPageSession) {
    let deselect_json =
        serde_json::to_string(GEMINI_DESELECT_IMAGES_CHIP).unwrap_or_else(|_| "\"\"".to_string());
    let active: bool = session
        .eval_read_state(&format!(
            "(() => Boolean(document.querySelector({deselect_json})))()"
        ))
        .await
        .unwrap_or(false);
    if active {
        return;
    }

    let trigger_json = serde_json::to_string(GEMINI_UPLOAD_AND_TOOLS_BUTTON)
        .unwrap_or_else(|_| "\"\"".to_string());
    let has_trigger: bool = session
        .eval_read_state(&format!(
            "(() => Boolean(document.querySelector({trigger_json})))()"
        ))
        .await
        .unwrap_or(false);
    if !has_trigger {
        return;
    }

    let open_json =
        serde_json::to_string(GEMINI_OPEN_MENU_OVERLAY).unwrap_or_else(|_| "\"\"".to_string());
    let policy = VerifiedClickPolicy::default();
    let _ = VerifiedCdpClick::click_selector(
        session,
        GEMINI_UPLOAD_AND_TOOLS_BUTTON,
        None,
        &policy,
        || {
            let oj = open_json.clone();
            async move {
                let open: bool = session
                    .eval_read_state(&format!("(() => Boolean(document.querySelector({oj})))()"))
                    .await
                    .unwrap_or(false);
                Ok(if open {
                    VerifiedClickState::Satisfied
                } else {
                    VerifiedClickState::Ready
                })
            }
        },
    )
    .await;

    let item_json =
        serde_json::to_string(GEMINI_CREATE_IMAGE_MENU_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let _ = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const items = Array.from(document.querySelectorAll({item_json}));
                    const target = items.find(el => /create\s+image|tạo\s+hình\s+ảnh/i.test((el.innerText || el.textContent || '')));
                    if (!target) return false;
                    target.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(3),
        )
        .await;
}

async fn select_aspect_ratio_if_available(session: &CdpPageSession, ratio: &str) {
    let chip_json =
        serde_json::to_string(GEMINI_ASPECT_RATIO_CHIP).unwrap_or_else(|_| "\"\"".to_string());
    let opened: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const btn = document.querySelector({chip_json});
                    if (!btn) return false;
                    btn.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return;
    }
    let ratio_json = serde_json::to_string(ratio).unwrap_or_else(|_| "\"\"".to_string());
    let radio_json =
        serde_json::to_string(GEMINI_COMPANION_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let _ = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const want = {ratio_json}.toLowerCase();
                    const items = Array.from(document.querySelectorAll({radio_json}));
                    const hit = items.find(el => (el.innerText || el.textContent || '').toLowerCase().includes(want));
                    if (!hit) return false;
                    hit.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await;
}

/// Suy đoán MIME type ảnh từ magic bytes thực tế (tránh tin mù đuôi file tải về).
pub fn detect_image_mime_from_bytes(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else {
        "image/png"
    }
}

/// Tìm tệp ảnh tải hoàn chỉnh đầu tiên trong thư mục tạm (bỏ qua `.crdownload` / `.tmp`).
pub fn pick_completed_download_file(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.is_empty()
            || name.ends_with(".crdownload")
            || name.ends_with(".tmp")
            || name.ends_with(".part")
        {
            continue;
        }
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
            return Some(path);
        }
    }
    None
}

async fn try_download_full_size_image(
    session: &CdpPageSession,
    timeout: Duration,
) -> Option<(String, Vec<u8>)> {
    let dl_sel_json = serde_json::to_string(GEMINI_DOWNLOAD_FULL_SIZE_BUTTON).ok()?;
    let has_btn: bool = session
        .eval_read_state(&format!(
            "(() => Boolean(document.querySelector({dl_sel_json})))()"
        ))
        .await
        .unwrap_or(false);
    if !has_btn {
        return None;
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "codex-hub-gem-dl-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&tmp_dir).ok()?;

    let _ = allow_downloads_to(session, &tmp_dir, Duration::from_secs(2)).await;

    let clicked: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const buttons = Array.from(document.querySelectorAll({dl_sel_json}));
                    const btn = buttons[buttons.length - 1];
                    if (!btn) return false;
                    btn.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(3),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let result = if clicked {
        let deadline = Instant::now() + timeout;
        let mut found = None;
        while Instant::now() < deadline {
            if let Some(path) = pick_completed_download_file(&tmp_dir) {
                if let Ok(bytes) = std::fs::read(&path) {
                    let mime = detect_image_mime_from_bytes(&bytes).to_string();
                    found = Some((mime, bytes));
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        found
    } else {
        None
    };

    let _ = block_downloads(session, Duration::from_secs(2)).await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

/// Thực thi một lượt tạo / chỉnh sửa ảnh trên Gemini Web.
pub async fn run_gemini_image_turn(
    adapter: &GeminiAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: ImageTurnInput,
) -> Result<ImageTurnOutput, HubError> {
    if input.prompt.trim().is_empty() {
        return Err(HubError::InvalidRequest(
            "Prompt tạo ảnh không được để trống.".to_string(),
        ));
    }

    let (session, _connect_ms) = adapter.get_or_connect_session_pub(surface).await?;
    let base_origin = adapter
        .config()
        .custom_base_url
        .as_deref()
        .unwrap_or(GEMINI_ORIGIN)
        .trim_end_matches('/');
    let home_url = adapter
        .config()
        .custom_base_url
        .as_deref()
        .map(|b| format!("{}/app", b.trim_end_matches('/')))
        .unwrap_or_else(|| GEMINI_HOME_URL.to_string());

    let current_url = read_current_url(&session).await.unwrap_or_default();
    if is_gemini_auth_url(&current_url) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: surface.profile_id.clone(),
            message: "Phiên Gemini đã chuyển về trang đăng nhập Google.".to_string(),
        });
    }
    if !current_url.starts_with(base_origin) {
        session.navigate(&home_url, Duration::from_secs(25)).await?;
    }

    let _ = dismiss_discovery_dialog_if_visible(&session).await;
    wait_for_composer(&session, Duration::from_secs(15)).await?;

    if detect_gemini_signed_out_dom(&session)
        .await
        .unwrap_or(false)
    {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: surface.profile_id.clone(),
            message:
                "Tài khoản Gemini chưa đăng nhập. Vui lòng chạy `codex-hub profiles login gemini main`."
                    .to_string(),
        });
    }

    if !input.reference_images.is_empty() {
        let files: Vec<InMemoryFile> = input
            .reference_images
            .iter()
            .map(|img| InMemoryFile {
                name: img.filename.clone(),
                mime_type: img.mime_type.clone(),
                bytes: img.bytes.clone(),
            })
            .collect();
        attach_in_memory_files(
            &session,
            GEMINI_IMAGE_FILE_INPUT,
            &files,
            FileAttachMode::DataTransfer,
            Duration::from_secs(10),
        )
        .await?;
    }

    ensure_create_image_mode(&session).await;
    if let Some(ratio) =
        resolve_gemini_aspect_ratio(input.aspect_ratio.as_deref(), input.size.as_deref())
    {
        select_aspect_ratio_if_available(&session, &ratio).await;
    }

    let img_sel_json =
        serde_json::to_string(GEMINI_GENERATED_IMAGE).unwrap_or_else(|_| "\"\"".to_string());
    let baseline_count: usize = session
        .eval_json(
            &format!("(() => document.querySelectorAll({img_sel_json}).length)()"),
            Duration::from_secs(3),
        )
        .await
        .unwrap_or(0);

    let driver = HumanInteractionDriver::new(adapter.config().interaction_profile);
    driver
        .insert_text(
            &session,
            GEMINI_COMPOSER,
            &input.prompt,
            InsertTextOptions::default(),
            Duration::from_secs(10),
        )
        .await?;
    submit_prompt(&session, &driver).await?;

    let _ = GEMINI_SEND_BUTTON;
    let hard_timeout = Duration::from_millis(adapter.config().hard_timeout_ms.min(180_000));
    let started = Instant::now();
    let err_sel_json =
        serde_json::to_string(GEMINI_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());

    let extracted = loop {
        if started.elapsed() >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Hết thời gian chờ Gemini sinh hình ảnh.".to_string(),
            });
        }

        let img_ready: bool = session
            .eval_read_state(&format!(
                "(() => {{ const imgs = Array.from(document.querySelectorAll({img_sel_json})); return imgs.length > {baseline_count} && imgs[imgs.length - 1].complete; }})()"
            ))
            .await
            .unwrap_or(false);
        if img_ready && !session.is_webview() {
            if let Some((mime_type, bytes)) =
                try_download_full_size_image(&session, Duration::from_secs(6)).await
            {
                return Ok(ImageTurnOutput {
                    mime_type,
                    bytes,
                    width: None,
                    height: None,
                });
            }
        }

        let poll_js = format!(
            r#"(async () => {{
                const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                if (imgs.length > {baseline_count}) {{
                    const img = imgs[imgs.length - 1];
                    const src = img.currentSrc || img.getAttribute('src') || '';
                    if (!src) return {{ state: 'waiting' }};
                    const w = img.naturalWidth || img.width || 0;
                    const h = img.naturalHeight || img.height || 0;
                    if (!img.complete) return {{ state: 'waiting' }};
                    if (src.startsWith('data:')) {{
                        return {{ state: 'ready', dataUrl: src, width: w || null, height: h || null }};
                    }}
                    try {{
                        const resp = await fetch(src, {{ credentials: 'include' }});
                        if (resp.ok) {{
                            const blob = await resp.blob();
                            const dataUrl = await new Promise((resolve, reject) => {{
                                const r = new FileReader();
                                r.onloadend = () => resolve(String(r.result || ''));
                                r.onerror = () => reject(new Error('read error'));
                                r.readAsDataURL(blob);
                            }});
                            if (dataUrl.startsWith('data:')) {{
                                return {{ state: 'ready', dataUrl, width: w || null, height: h || null }};
                            }}
                        }}
                    }} catch (_) {{}}
                    try {{
                        const canvas = document.createElement('canvas');
                        canvas.width = w || 1024;
                        canvas.height = h || 1024;
                        const ctx = canvas.getContext('2d');
                        if (ctx) {{
                            ctx.drawImage(img, 0, 0);
                            return {{ state: 'ready', dataUrl: canvas.toDataURL('image/png'), width: canvas.width, height: canvas.height }};
                        }}
                    }} catch (err) {{
                        return {{ state: 'error', message: 'Không thể trích xuất dữ liệu ảnh: ' + String(err) }};
                    }}
                }}
                const banner = document.querySelector({err_sel_json});
                const bannerText = banner ? (banner.innerText || banner.textContent || '').trim() : '';
                if (bannerText) {{
                    return {{ state: 'banner', message: bannerText }};
                }}
                return {{ state: 'waiting' }};
            }})()"#
        );

        let val = session
            .eval_value(&poll_js, Duration::from_secs(10))
            .await
            .unwrap_or(serde_json::Value::Null);

        match val.get("state").and_then(|v| v.as_str()) {
            Some("ready") => {
                let payload: ExtractedImagePayload =
                    serde_json::from_value(val).map_err(|e| HubError::Protocol {
                        code: WebProtocolErrorCode::InvalidToolShape,
                        message: format!("Payload ảnh Gemini không hợp lệ: {e}"),
                    })?;
                break payload;
            }
            Some("banner") => {
                let msg = val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if let Some(err) = classify_image_text_error(&surface.profile_id, msg) {
                    return Err(err);
                }
            }
            Some("error") => {
                let msg = val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Lỗi không xác định");
                return Err(HubError::Upstream(msg.to_string()));
            }
            _ => {}
        }

        tokio::time::sleep(Duration::from_millis(350)).await;
    };

    let (mime_type, bytes) = decode_data_url(&extracted.data_url)?;
    Ok(ImageTurnOutput {
        mime_type,
        bytes,
        width: extracted.width,
        height: extracted.height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_sizes_to_aspect_ratio() {
        assert_eq!(
            resolve_gemini_aspect_ratio(None, Some("1024x1024")).as_deref(),
            Some("1:1")
        );
        assert_eq!(
            resolve_gemini_aspect_ratio(None, Some("1792x1024")).as_deref(),
            Some("16:9")
        );
        assert_eq!(
            resolve_gemini_aspect_ratio(None, Some("1024x1536")).as_deref(),
            Some("9:16")
        );
        assert_eq!(
            resolve_gemini_aspect_ratio(Some("4:3"), Some("1024x1024")).as_deref(),
            Some("4:3")
        );
    }

    #[test]
    fn classifies_quota_and_refusal_errors() {
        assert!(matches!(
            classify_image_text_error("main", "You've reached your image generation limit"),
            Some(HubError::QuotaExhausted { .. })
        ));
        assert!(matches!(
            classify_image_text_error(
                "main",
                "I cannot generate this image due to safety guidelines"
            ),
            Some(HubError::SafeguardBlocked { .. })
        ));
        assert!(matches!(
            classify_image_text_error("main", "Không thể tạo ảnh này do vi phạm chính sách"),
            Some(HubError::SafeguardBlocked { .. })
        ));
        assert!(classify_image_text_error("main", "Đây là bức ảnh bạn yêu cầu").is_none());
    }

    #[test]
    fn decodes_valid_data_url() {
        let b64 = BASE64_STANDARD.encode(b"fake-png-bytes");
        let (mime, bytes) = decode_data_url(&format!("data:image/png;base64,{b64}")).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, b"fake-png-bytes");
    }

    #[test]
    fn detects_image_mime_and_skips_partial_downloads() {
        assert_eq!(
            detect_image_mime_from_bytes(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00]),
            "image/png"
        );
        assert_eq!(
            detect_image_mime_from_bytes(&[0xFF, 0xD8, 0xFF, 0xE0]),
            "image/jpeg"
        );
        assert_eq!(
            detect_image_mime_from_bytes(b"RIFF1234WEBPxxxx"),
            "image/webp"
        );

        let dir = std::env::temp_dir().join(format!("codex-hub-dl-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("image.png.crdownload"), b"partial").expect("write partial");
        assert!(pick_completed_download_file(&dir).is_none());
        std::fs::write(dir.join("image.png"), b"complete").expect("write complete");
        let picked = pick_completed_download_file(&dir).expect("picked");
        assert_eq!(
            picked.file_name().and_then(|n| n.to_str()),
            Some("image.png")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
