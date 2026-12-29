//! Hiện thực `ImageGenerationProvider` trên Google Gemini Web (`Create image` / `Tạo hình ảnh`).

use crate::selectors::{
    GEMINI_ANY_FILE_INPUT, GEMINI_ASPECT_RATIO_CHIP, GEMINI_ASSISTANT_RESPONSE,
    GEMINI_COMPANION_RADIO_ITEM, GEMINI_COMPOSER, GEMINI_CREATE_IMAGE_MENU_ITEM,
    GEMINI_DESELECT_IMAGES_CHIP, GEMINI_DOWNLOAD_FULL_SIZE_BUTTON, GEMINI_ERROR_BANNER,
    GEMINI_GENERATED_IMAGE, GEMINI_GENERATION_PENDING, GEMINI_IMAGE_FILE_INPUT,
    GEMINI_OPEN_MENU_OVERLAY, GEMINI_SEND_BUTTON, GEMINI_STOP_BUTTON,
    GEMINI_UPLOAD_AND_TOOLS_BUTTON,
};
use crate::url::{
    detect_gemini_signed_out_dom, dismiss_discovery_dialog_if_visible, is_gemini_auth_url,
    read_current_url, GEMINI_HOME_URL, GEMINI_ORIGIN,
};
use crate::{press_enter_once, wait_for_composer, GeminiAdapter};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_cdp::{
    allow_downloads_to, attach_in_memory_files, block_downloads, CdpPageSession, ClickPoint,
    FileAttachMode, HumanInteractionDriver, InMemoryFile, InsertTextOptions, MouseEventInput,
    VerifiedCdpClick, VerifiedClickPolicy, VerifiedClickState,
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

const IMAGE_SUBMIT_TIMEOUT: Duration = Duration::from_secs(15);
const IMAGE_SUBMIT_FALLBACK_WAIT: Duration = Duration::from_millis(900);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageSubmitProbeState {
    stop_visible: bool,
    composer_len: usize,
    img_count: usize,
    response_count: usize,
    pending_visible: bool,
    current_url: String,
    send_clickable: bool,
    send_disabled: bool,
    send_source: String,
    #[serde(default)]
    nearby_buttons: String,
}

#[derive(Debug, Deserialize)]
struct ResolvedButtonTarget {
    x: f64,
    y: f64,
    source: String,
}

fn js_image_send_button_resolver(comp_sel_json: &str, send_sel_json: &str) -> String {
    format!(
        r#"const __isVisible = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
  }};
  const __isDisabled = (el) => Boolean(el && (el.disabled || el.getAttribute('aria-disabled') === 'true'));
  const __isExcludedAction = (el) => {{
    const label = String(el.getAttribute('aria-label') || '').trim();
    const tid = String(el.getAttribute('data-testid') || el.getAttribute('data-test-id') || '').trim();
    const txt = String(el.innerText || el.textContent || '').trim();
    const meta = `${{label}} ${{tid}} ${{txt}}`;
    if (el.getAttribute('aria-haspopup') === 'menu' || el.getAttribute('aria-haspopup') === 'listbox') return true;
    if (/(?:stop|ngừng|dừng|feedback|phản hồi|mic|microphone|voice|dictat|ghi âm|nói|upload|attach|đính kèm|tải lên|add file|thêm tệp|deselect|bỏ chọn|expand|collapse|fullscreen|mở rộng|thu gọn|toàn màn hình|close|dismiss|đóng|menu|settings|cài đặt|download|tải xuống|share|chia sẻ)/i.test(meta)) {{
      return true;
    }}
    if (/^(?:\+|×|x|hình ảnh|images?|video|định dạng|format|hd)$/i.test(txt)) return true;
    return false;
  }};
  const __findComposer = () => {{
    const all = Array.from(document.querySelectorAll({comp_sel_json}));
    return all.find(__isVisible) || all[0] || null;
  }};
  const __findSendButton = (allowScopedFallback) => {{
    const directCandidates = Array.from(document.querySelectorAll({send_sel_json}))
      .filter((el) => __isVisible(el) && !__isExcludedAction(el));
    const directEnabled = directCandidates.find((el) => !__isDisabled(el));
    if (directEnabled) return {{ el: directEnabled, source: 'selector' }};
    if (directCandidates.length > 0) return {{ el: directCandidates[0], source: 'selector-disabled' }};
    if (!allowScopedFallback) return null;
    const comp = __findComposer();
    if (!comp) return null;
    const compRect = comp.getBoundingClientRect();
    let container = comp.parentElement;
    let best = null;
    let bestScore = -1e9;
    for (let depth = 0; depth < 6 && container && container !== document.body; depth++) {{
      const btns = Array.from(container.querySelectorAll('button, [role="button"]'))
        .filter((el) => __isVisible(el) && !__isDisabled(el) && !__isExcludedAction(el));
      for (const el of btns) {{
        const r = el.getBoundingClientRect();
        // Ưu tiên nút nhỏ kiểu icon nằm ở vùng đáy/phải composer (nút tròn ↑).
        if (r.width > 96 || r.height > 72) continue;
        const nearComposerY = r.bottom >= compRect.top - 16 && r.top <= compRect.bottom + 140;
        const rightSide = r.left >= compRect.left + compRect.width * 0.45;
        if (!nearComposerY || !rightSide) continue;
        const hasIcon = Boolean(el.querySelector('svg, mat-icon, .material-symbols-outlined, .google-symbols'));
        const iconTxt = String(el.innerText || el.textContent || '').toLowerCase();
        const isArrowOrSend = /(?:arrow_upward|north|send|↑)/i.test(iconTxt) || String(el.getAttribute('type') || '').toLowerCase() === 'submit';
        const score = r.right + (hasIcon ? 120 : 0) + (isArrowOrSend ? 400 : 0) - (depth * 10);
        if (score > bestScore) {{
          bestScore = score;
          best = el;
        }}
      }}
      if (best) return {{ el: best, source: 'scoped-composer' }};
      container = container.parentElement;
    }}
    return null;
  }};"#
    )
}

async fn read_image_submit_probe_state(
    session: &CdpPageSession,
    allow_scoped_fallback: bool,
) -> Result<ImageSubmitProbeState, HubError> {
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let comp_sel = serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let send_sel = serde_json::to_string(GEMINI_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let img_sel =
        serde_json::to_string(GEMINI_GENERATED_IMAGE).unwrap_or_else(|_| "\"\"".to_string());
    let resp_sel =
        serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_else(|_| "\"\"".to_string());
    let pend_sel =
        serde_json::to_string(GEMINI_GENERATION_PENDING).unwrap_or_else(|_| "\"\"".to_string());
    let helper = js_image_send_button_resolver(&comp_sel, &send_sel);
    let allow_flag = if allow_scoped_fallback {
        "true"
    } else {
        "false"
    };
    let js = format!(
        r#"(() => {{
  {helper}
  const stopVisible = Array.from(document.querySelectorAll({stop_sel})).some(__isVisible);
  const comp = __findComposer();
  const composerLen = comp ? String(comp.innerText || comp.textContent || '').trim().length : 0;
  const imgCount = document.querySelectorAll({img_sel}).length;
  const responseCount = document.querySelectorAll({resp_sel}).length;
  const pendingVisible = Array.from(document.querySelectorAll({pend_sel})).some(__isVisible);
  const resolved = __findSendButton({allow_flag});
  const sendDisabled = Boolean(resolved && __isDisabled(resolved.el));
  const sendClickable = Boolean(resolved && !sendDisabled);
  const sendSource = resolved ? resolved.source : 'none';
  let nearbyButtons = '';
  if (comp && comp.parentElement) {{
    let root = comp.parentElement;
    for (let i = 0; i < 4 && root.parentElement && root.parentElement !== document.body; i++) {{
      if (root.querySelectorAll('button').length >= 3) break;
      root = root.parentElement;
    }}
    nearbyButtons = Array.from(root.querySelectorAll('button, [role="button"]'))
      .filter(__isVisible)
      .slice(0, 10)
      .map((el) => {{
        const al = el.getAttribute('aria-label') || '';
        const tid = el.getAttribute('data-testid') || el.getAttribute('data-test-id') || '';
        const ty = el.getAttribute('type') || '';
        const dis = __isDisabled(el) ? 'dis' : 'en';
        const txt = String(el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 24);
        return `[${{dis}} ty=${{ty}} al=${{al}} tid=${{tid}} txt=${{txt}}]`;
      }})
      .join(' ');
  }}
  return {{
    stopVisible,
    composerLen,
    imgCount,
    responseCount,
    pendingVisible,
    currentUrl: String(location.href || ''),
    sendClickable,
    sendDisabled,
    sendSource,
    nearbyButtons,
  }};
}})()"#
    );
    session.eval_read_state(&js).await
}

async fn resolve_visible_send_target(
    session: &CdpPageSession,
) -> Result<Option<ResolvedButtonTarget>, HubError> {
    let comp_sel = serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let send_sel = serde_json::to_string(GEMINI_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let helper = js_image_send_button_resolver(&comp_sel, &send_sel);
    let js = format!(
        r#"(() => {{
  {helper}
  const resolved = __findSendButton(true);
  if (!resolved || __isDisabled(resolved.el)) return null;
  const el = resolved.el;
  if (typeof el.scrollIntoView === 'function') {{
    el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
  }}
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  return {{ x: r.left + r.width / 2, y: r.top + r.height / 2, source: resolved.source }};
}})()"#
    );
    session.eval_json(&js, Duration::from_secs(3)).await
}

async fn click_visible_send_target_dom(session: &CdpPageSession) -> bool {
    let Ok(comp_sel) = serde_json::to_string(GEMINI_COMPOSER) else {
        return false;
    };
    let Ok(send_sel) = serde_json::to_string(GEMINI_SEND_BUTTON) else {
        return false;
    };
    let helper = js_image_send_button_resolver(&comp_sel, &send_sel);
    let js = format!(
        r#"(() => {{
  {helper}
  const resolved = __findSendButton(true);
  if (!resolved || __isDisabled(resolved.el)) return false;
  const el = resolved.el;
  const r = el.getBoundingClientRect();
  const cx = r.left + r.width / 2;
  const cy = r.top + r.height / 2;
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: cx, clientY: cy }};
  try {{ el.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }}));
  if (typeof el.focus === 'function') el.focus();
  try {{ el.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }}));
  if (typeof el.click === 'function') el.click();
  else el.dispatchEvent(new MouseEvent('click', opts));
  return true;
}})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

async fn dispatch_mouse_click_at(
    session: &CdpPageSession,
    point: ClickPoint,
) -> Result<(), HubError> {
    session
        .dispatch_mouse_event(
            MouseEventInput {
                event_type: "mousePressed",
                x: point.x,
                y: point.y,
                button: "left",
                buttons: 1,
                click_count: 1,
            },
            Duration::from_secs(3),
        )
        .await?;
    session
        .dispatch_mouse_event(
            MouseEventInput {
                event_type: "mouseReleased",
                x: point.x,
                y: point.y,
                button: "left",
                buttons: 0,
                click_count: 1,
            },
            Duration::from_secs(3),
        )
        .await
}

/// Gửi prompt tạo ảnh trên Gemini Web (hỗ trợ Dual-UI & Image Studio mới),
/// xác nhận post-condition chống gửi đúp và fail-fast thay vì treo 180s.
pub(crate) async fn submit_image_prompt(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    baseline_img_count: usize,
    baseline_response_count: usize,
    baseline_url: &str,
    timeout: Duration,
) -> Result<(), HubError> {
    let deadline = Instant::now() + timeout;
    let mut click_attempted = false;
    let mut click_attempted_at: Option<Instant> = None;
    let mut dom_click_fallback_used = false;
    let mut enter_fallback_used = false;
    let mut used_send_source = String::from("none");
    let mut last_probe = ImageSubmitProbeState {
        stop_visible: false,
        composer_len: 0,
        img_count: baseline_img_count,
        response_count: baseline_response_count,
        pending_visible: false,
        current_url: baseline_url.to_string(),
        send_clickable: false,
        send_disabled: false,
        send_source: String::from("none"),
        nearby_buttons: String::new(),
    };
    let mut last_click_error: Option<String> = None;

    loop {
        if let Ok(probe) = read_image_submit_probe_state(session, true).await {
            last_probe = probe;
        }

        let url_changed = !baseline_url.is_empty() && last_probe.current_url != baseline_url;
        let is_submitted = last_probe.stop_visible
            || last_probe.composer_len == 0
            || last_probe.img_count > baseline_img_count
            || last_probe.response_count > baseline_response_count
            || last_probe.pending_visible
            || url_changed;

        if click_attempted && is_submitted {
            return Ok(());
        }

        if !click_attempted && last_probe.composer_len == 0 {
            return Err(HubError::Upstream(
                "Composer trống trước khi bấm nút gửi ảnh trên Gemini.".to_string(),
            ));
        }

        if Instant::now() >= deadline {
            let err_suffix = last_click_error
                .as_deref()
                .map(|e| format!(", clickErr={e}"))
                .unwrap_or_default();
            let btns_suffix = if last_probe.nearby_buttons.is_empty() {
                String::new()
            } else {
                format!(", nearbyButtons={}", last_probe.nearby_buttons)
            };
            let send_source_diag = if used_send_source == "none" {
                last_probe.send_source.as_str()
            } else {
                used_send_source.as_str()
            };
            return Err(HubError::Upstream(format!(
                "Không thể xác nhận prompt tạo ảnh đã gửi lên Gemini (clickAttempted={click_attempted}, sendSource={send_source_diag}, domClickFallback={dom_click_fallback_used}, enterFallback={enter_fallback_used}, stopVisible={}, composerLen={}, sendDisabled={}, imgCount={}, respCount={}, pending={}{err_suffix}{btns_suffix})",
                last_probe.stop_visible,
                last_probe.composer_len,
                last_probe.send_disabled,
                last_probe.img_count,
                last_probe.response_count,
                last_probe.pending_visible,
            )));
        }

        if click_attempted {
            let waited_enough =
                click_attempted_at.is_some_and(|t| t.elapsed() >= IMAGE_SUBMIT_FALLBACK_WAIT);
            if !last_probe.send_disabled && last_probe.composer_len > 0 {
                if !dom_click_fallback_used && (last_click_error.is_some() || waited_enough) {
                    dom_click_fallback_used = true;
                    let clicked = click_visible_send_target_dom(session).await;
                    if !clicked {
                        last_click_error =
                            Some("DOM fallback không tìm thấy nút gửi khả dụng".to_string());
                    }
                    click_attempted_at = Some(Instant::now());
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    continue;
                }
                if dom_click_fallback_used && !enter_fallback_used && waited_enough {
                    enter_fallback_used = true;
                    let _ = driver
                        .focus_selector(session, GEMINI_COMPOSER, Duration::from_secs(2))
                        .await;
                    let _ = press_enter_once(session).await;
                    click_attempted_at = Some(Instant::now());
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }

        if last_probe.send_clickable && !last_probe.send_disabled {
            match resolve_visible_send_target(session).await {
                Ok(Some(target)) => {
                    click_attempted = true;
                    click_attempted_at = Some(Instant::now());
                    used_send_source = target.source;
                    if let Err(err) = dispatch_mouse_click_at(
                        session,
                        ClickPoint {
                            x: target.x,
                            y: target.y,
                        },
                    )
                    .await
                    {
                        last_click_error = Some(err.to_string());
                    }
                    tokio::time::sleep(Duration::from_millis(160)).await;
                    continue;
                }
                Ok(None) => {}
                Err(err) => {
                    last_click_error = Some(err.to_string());
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(180)).await;
    }
}

/// Kiểm tra URL ảnh Gemini thuộc allowlist an toàn (chống SSRF khi fallback tải ở tầng Rust).
pub fn is_allowed_gemini_image_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return false;
    };
    match parsed.scheme() {
        "https" => {
            host == "googleusercontent.com"
                || host.ends_with(".googleusercontent.com")
                || host == "google.com"
                || host.ends_with(".google.com")
                || host == "gstatic.com"
                || host.ends_with(".gstatic.com")
                || host == "ggpht.com"
                || host.ends_with(".ggpht.com")
        }
        "http" => host == "127.0.0.1" || host == "localhost",
        _ => false,
    }
}

fn looks_like_html_payload(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(64);
    let prefix = String::from_utf8_lossy(&bytes[..sample_len])
        .trim_start()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype") || prefix.starts_with("<html")
}

async fn download_remote_image_with_session_cookies(
    session: &CdpPageSession,
    initial_url: &str,
    timeout: Duration,
) -> Result<(String, Vec<u8>), HubError> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .map_err(|e| HubError::Upstream(format!("Không tạo được HTTP client tải ảnh: {e}")))?;

    let mut current_url = initial_url.trim().to_string();
    for _hop in 0..=5 {
        if !is_allowed_gemini_image_url(&current_url) {
            return Err(HubError::Upstream(format!(
                "Từ chối tải ảnh từ URL ngoài allowlist: {current_url}"
            )));
        }

        let cookie_header = session
            .cookie_header_for_url(&current_url, Duration::from_secs(3))
            .await
            .ok()
            .flatten();
        let mut req = client
            .get(&current_url)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15",
            )
            .header(reqwest::header::REFERER, "https://gemini.google.com/")
            .header(
                reqwest::header::ACCEPT,
                "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
            );
        if let Some(cookie) = cookie_header.as_deref().filter(|s| !s.is_empty()) {
            req = req.header(reqwest::header::COOKIE, cookie);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| HubError::Upstream(format!("Tải ảnh Gemini từ xa thất bại: {e}")))?;
        let status = resp.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(HubError::Upstream(format!(
                    "Redirect tải ảnh Gemini ({status}) thiếu Location"
                )));
            };
            let next_url = reqwest::Url::parse(&current_url)
                .and_then(|base| base.join(loc))
                .map_err(|e| HubError::Upstream(format!("URL redirect ảnh không hợp lệ: {e}")))?;
            current_url = next_url.to_string();
            continue;
        }
        if !status.is_success() {
            return Err(HubError::Upstream(format!(
                "Tải ảnh Gemini từ xa trả HTTP {status}"
            )));
        }

        let header_mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.starts_with("image/"));
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| HubError::Upstream(format!("Đọc bytes ảnh Gemini thất bại: {e}")))?
            .to_vec();
        if bytes.is_empty() || looks_like_html_payload(&bytes) {
            return Err(HubError::Upstream(
                "Phản hồi tải ảnh Gemini rỗng hoặc trả về HTML thay vì ảnh (có thể thiếu phiên đăng nhập)."
                    .to_string(),
            ));
        }
        let mime = header_mime.unwrap_or_else(|| detect_image_mime_from_bytes(&bytes).to_string());
        return Ok((mime, bytes));
    }

    Err(HubError::Upstream(
        "Quá nhiều lần redirect khi tải ảnh Gemini từ xa.".to_string(),
    ))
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
        if let Err(err) = attach_in_memory_files(
            &session,
            GEMINI_IMAGE_FILE_INPUT,
            &files,
            FileAttachMode::DataTransfer,
            Duration::from_secs(10),
        )
        .await
        {
            if err.to_string().contains("Không tìm thấy thẻ input file") {
                attach_in_memory_files(
                    &session,
                    GEMINI_ANY_FILE_INPUT,
                    &files,
                    FileAttachMode::DataTransfer,
                    Duration::from_secs(10),
                )
                .await?;
            } else {
                return Err(err);
            }
        }
    }

    ensure_create_image_mode(&session).await;
    if let Some(ratio) =
        resolve_gemini_aspect_ratio(input.aspect_ratio.as_deref(), input.size.as_deref())
    {
        select_aspect_ratio_if_available(&session, &ratio).await;
    }

    let img_sel_json =
        serde_json::to_string(GEMINI_GENERATED_IMAGE).unwrap_or_else(|_| "\"\"".to_string());
    let resp_sel_json =
        serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_else(|_| "\"\"".to_string());
    let stop_sel_json =
        serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let baseline_count: usize = session
        .eval_json(
            &format!("(() => document.querySelectorAll({img_sel_json}).length)()"),
            Duration::from_secs(3),
        )
        .await
        .unwrap_or(0);
    let baseline_response_count: usize = session
        .eval_json(
            &format!("(() => document.querySelectorAll({resp_sel_json}).length)()"),
            Duration::from_secs(3),
        )
        .await
        .unwrap_or(0);
    let baseline_url = read_current_url(&session).await.unwrap_or_default();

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
    submit_image_prompt(
        &session,
        &driver,
        baseline_count,
        baseline_response_count,
        &baseline_url,
        IMAGE_SUBMIT_TIMEOUT,
    )
    .await?;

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
                r#"(() => {{
                    const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                    if (imgs.length <= {baseline_count}) return false;
                    const img = imgs[imgs.length - 1];
                    const src = img.currentSrc || img.getAttribute('src') || '';
                    if (!src || !img.complete) return false;
                    if (!src.startsWith('data:')) {{
                        const w = img.naturalWidth || img.width || 0;
                        const h = img.naturalHeight || img.height || 0;
                        if (w < 64 && h < 64) return false;
                    }}
                    return true;
                }})()"#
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
                const isVisible = (el) => {{
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    const st = getComputedStyle(el);
                    return st.display !== 'none' && st.visibility !== 'hidden';
                }};
                const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                if (imgs.length > {baseline_count}) {{
                    const img = imgs[imgs.length - 1];
                    const src = img.currentSrc || img.getAttribute('src') || '';
                    if (!src) return {{ state: 'waiting' }};
                    const w = img.naturalWidth || img.width || 0;
                    const h = img.naturalHeight || img.height || 0;
                    if (!img.complete) return {{ state: 'waiting' }};
                    if (!src.startsWith('data:') && w < 64 && h < 64) {{
                        return {{ state: 'waiting' }};
                    }}
                    if (src.startsWith('data:')) {{
                        return {{ state: 'ready', dataUrl: src, width: w || null, height: h || null }};
                    }}
                    const readBlobAsDataUrl = async (resp) => {{
                        const blob = await resp.blob();
                        return await new Promise((resolve, reject) => {{
                            const r = new FileReader();
                            r.onloadend = () => resolve(String(r.result || ''));
                            r.onerror = () => reject(new Error('read error'));
                            r.readAsDataURL(blob);
                        }});
                    }};
                    for (const creds of ['include', 'omit']) {{
                        try {{
                            const resp = await fetch(src, {{ credentials: creds }});
                            if (resp.ok) {{
                                const dataUrl = await readBlobAsDataUrl(resp);
                                if (dataUrl.startsWith('data:')) {{
                                    return {{ state: 'ready', dataUrl, width: w || null, height: h || null }};
                                }}
                            }}
                        }} catch (_) {{}}
                    }}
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
                        if (/^https?:\/\//i.test(src)) {{
                            return {{ state: 'remote_url', src, width: w || null, height: h || null }};
                        }}
                        return {{ state: 'error', message: 'Không thể trích xuất dữ liệu ảnh: ' + String(err) }};
                    }}
                    if (/^https?:\/\//i.test(src)) {{
                        return {{ state: 'remote_url', src, width: w || null, height: h || null }};
                    }}
                }}
                const banner = document.querySelector({err_sel_json});
                const bannerText = banner ? (banner.innerText || banner.textContent || '').trim() : '';
                if (bannerText) {{
                    return {{ state: 'banner', message: bannerText }};
                }}
                const stopVisible = Array.from(document.querySelectorAll({stop_sel_json})).some(isVisible);
                const responses = Array.from(document.querySelectorAll({resp_sel_json}));
                if (!stopVisible && responses.length > {baseline_response_count}) {{
                    const latest = responses[responses.length - 1];
                    const text = latest ? (latest.innerText || latest.textContent || '').trim() : '';
                    if (text) {{
                        return {{ state: 'response_text', message: text }};
                    }}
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
            Some("remote_url") => {
                let src = val.get("src").and_then(|v| v.as_str()).unwrap_or_default();
                let width = val.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
                let height = val.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
                let (mime_type, bytes) = download_remote_image_with_session_cookies(
                    &session,
                    src,
                    Duration::from_secs(30),
                )
                .await?;
                return Ok(ImageTurnOutput {
                    mime_type,
                    bytes,
                    width,
                    height,
                });
            }
            Some("banner") | Some("response_text") => {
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

    #[test]
    fn validates_allowed_gemini_image_urls() {
        assert!(is_allowed_gemini_image_url(
            "https://lh3.googleusercontent.com/gg-dl/abc123"
        ));
        assert!(is_allowed_gemini_image_url(
            "https://gemini.google.com/image/xyz"
        ));
        assert!(is_allowed_gemini_image_url(
            "https://encrypted-tbn0.gstatic.com/images?q=1"
        ));
        assert!(is_allowed_gemini_image_url("https://yt3.ggpht.com/abc"));
        assert!(is_allowed_gemini_image_url("http://127.0.0.1:8080/img.png"));
        assert!(!is_allowed_gemini_image_url(
            "http://169.254.169.254/latest/meta-data/"
        ));
        assert!(!is_allowed_gemini_image_url("https://evil.example/a.png"));
        assert!(!is_allowed_gemini_image_url("file:///etc/passwd"));
        assert!(!is_allowed_gemini_image_url(
            "http://lh3.googleusercontent.com/gg-dl/abc"
        ));
        assert!(looks_like_html_payload(b"  <!DOCTYPE html><html>"));
        assert!(!looks_like_html_payload(&[0x89, 0x50, 0x4E, 0x47, 0x0D]));
    }
}
