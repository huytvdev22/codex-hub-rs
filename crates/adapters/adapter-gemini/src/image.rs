//! Hiện thực `ImageGenerationProvider` trên Google Gemini Web (`Create image` / `Tạo hình ảnh`).

use crate::selectors::{
    GEMINI_ANY_FILE_INPUT, GEMINI_ASSISTANT_RESPONSE, GEMINI_COMPOSER,
    GEMINI_CREATE_IMAGE_MENU_ITEM, GEMINI_DESELECT_IMAGES_CHIP, GEMINI_DOWNLOAD_FULL_SIZE_BUTTON,
    GEMINI_ERROR_BANNER, GEMINI_GENERATED_IMAGE, GEMINI_GENERATION_PENDING,
    GEMINI_IMAGE_FILE_INPUT, GEMINI_OPEN_MENU_OVERLAY, GEMINI_SEND_BUTTON, GEMINI_STOP_BUTTON,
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
    allow_downloads_to, attach_in_memory_files, block_downloads, has_webview_download_started,
    take_webview_completed_download, CdpPageSession, ClickPoint, FileAttachMode,
    HumanInteractionDriver, InMemoryFile, InsertTextOptions, MouseEventInput, VerifiedCdpClick,
    VerifiedClickPolicy, VerifiedClickState,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ImageTurnInput, ImageTurnOutput, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, WebProtocolErrorCode,
};
use serde::Deserialize;
use std::sync::Arc;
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

fn contains_ratio_token(prompt: &str, ratio: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = prompt[search_from..].find(ratio) {
        let start = search_from + rel;
        let end = start + ratio.len();
        let prev_is_digit = prompt[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit());
        let next_is_digit = prompt[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit());
        if !prev_is_digit && !next_is_digit {
            return true;
        }
        search_from = end;
    }
    false
}

/// Nối gợi ý tỉ lệ khung hình vào cuối prompt (tránh mở popup Aspect ratio gây chồng overlay).
pub fn build_prompt_with_aspect_ratio_hint(prompt: &str, aspect_ratio: Option<&str>) -> String {
    let trimmed_prompt = prompt.trim();
    let Some(ratio) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty()) else {
        return trimmed_prompt.to_string();
    };
    if ratio == "1:1" || contains_ratio_token(trimmed_prompt, ratio) {
        return trimmed_prompt.to_string();
    }
    format!("{trimmed_prompt}\n\nPreferred aspect ratio: {ratio}.")
}

/// Kiểm tra nội dung phản hồi văn bản xem Gemini có từ chối tạo ảnh hay báo hết hạn mức không.
pub fn classify_image_text_error(profile_id: &str, text: &str) -> Option<HubError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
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
    let transient_error_markers = [
        "encountering an error",
        "encountered an error",
        "something went wrong",
        "can i try something else",
        "couldn't generate",
        "could not generate",
        "đã xảy ra lỗi",
        "tôi đang gặp lỗi",
        "gặp sự cố",
        "không thể tạo hình ảnh lúc này",
    ];
    if transient_error_markers.iter().any(|m| lower.contains(m)) {
        return Some(HubError::Upstream(format!(
            "Gemini gặp lỗi tạm khi tạo ảnh ({profile_id}): {trimmed}"
        )));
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

async fn is_open_menu_overlay_visible(session: &CdpPageSession) -> bool {
    session
        .eval_read_state(
            r#"(() => {
                const isVis = (el) => {
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    const st = getComputedStyle(el);
                    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                };
                const nodes = Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], .cdk-overlay-pane gem-menu, [data-base-ui-portal] [role="menu"]'));
                return nodes.some(isVis);
            })()"#,
        )
        .await
        .unwrap_or(false)
}

async fn flush_menu_exit_animations(session: &CdpPageSession) {
    let _ = session
        .eval_value(
            r#"(() => {
                const targetSel = '[role="menu"], [role="listbox"], [data-base-ui-portal], [data-ending-style], [data-closed], .cdk-overlay-pane';
                const targets = Array.from(document.querySelectorAll(targetSel));
                const finishAnim = (anim) => {
                    try { anim.finish(); } catch {
                        try { anim.cancel(); } catch {}
                    }
                };
                for (const el of targets) {
                    try {
                        if (typeof el.getAnimations === 'function') {
                            for (const anim of el.getAnimations({ subtree: true })) {
                                finishAnim(anim);
                            }
                        }
                    } catch {}
                }
                try {
                    if (typeof document.getAnimations === 'function') {
                        for (const anim of document.getAnimations()) {
                            const tgt = anim && anim.effect && anim.effect.target;
                            if (!tgt || typeof tgt.closest !== 'function') continue;
                            if (tgt.closest(targetSel)) finishAnim(anim);
                        }
                    }
                } catch {}
                for (const el of targets) {
                    try { el.dispatchEvent(new TransitionEvent('transitionend', { bubbles: true, composed: true })); } catch {}
                    try { el.dispatchEvent(new AnimationEvent('animationend', { bubbles: true, composed: true })); } catch {}
                }
                return targets.length;
            })()"#,
            Duration::from_secs(1),
        )
        .await;
}

async fn clear_stale_inert_if_no_menu(session: &CdpPageSession) {
    let comp_sel_json =
        serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let cleared: u32 = session
        .eval_json(
            &format!(
                r#"(() => {{
                    if (document.querySelectorAll('[role="dialog"]').length > 0) return 0;
                    const comps = Array.from(document.querySelectorAll({comp_sel_json}));
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const comp = comps.find(isVis) || comps[0];
                    if (!comp) return 0;
                    let n = 0;
                    let cur = comp;
                    while (cur && cur !== document.documentElement) {{
                        if (cur.hasAttribute && cur.hasAttribute('inert')) {{
                            cur.removeAttribute('inert');
                            n++;
                        }}
                        cur = cur.parentElement;
                    }}
                    return n;
                }})()"#
            ),
            Duration::from_secs(1),
        )
        .await
        .unwrap_or(0);
    if cleared > 0 {
        eprintln!("[adapter-gemini][image] cleared_stale_inert={cleared}");
    }
}

async fn dismiss_open_menu_overlay_if_any(session: &CdpPageSession) {
    if !is_open_menu_overlay_visible(session).await {
        clear_stale_inert_if_no_menu(session).await;
        return;
    }
    // 0. Trên macOS WKWebView ẩn, CoreAnimation đóng băng CSS transition nên getAnimations().finished
    //    của React Base UI không bao giờ resolve — ép finish/cancel và bắn transitionend/animationend ngay.
    flush_menu_exit_animations(session).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    if !is_open_menu_overlay_visible(session).await {
        clear_stale_inert_if_no_menu(session).await;
        return;
    }

    // 1. Focus vào phần tử bên trong [role="menu"] / [role="listbox"] rồi bắn Escape (composed: true).
    let _ = session
        .eval_value(
            r#"(() => {
                const isVis = (el) => {
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    const st = getComputedStyle(el);
                    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                };
                const menus = Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], [data-base-ui-portal] [role="menu"]')).filter(isVis);
                const focusTarget = menus
                    .map((m) => m.querySelector('[role="menuitemcheckbox"], [role="menuitem"], [role="option"], button') || m)
                    .find(Boolean);
                if (focusTarget && typeof focusTarget.focus === 'function') {
                    try { focusTarget.focus({ preventScroll: true }); } catch {}
                }
                const init = { key: 'Escape', code: 'Escape', keyCode: 27, which: 27, bubbles: true, cancelable: true, composed: true };
                if (focusTarget) {
                    try { focusTarget.dispatchEvent(new KeyboardEvent('keydown', init)); } catch {}
                    try { focusTarget.dispatchEvent(new KeyboardEvent('keyup', init)); } catch {}
                }
                for (const el of menus) {
                    try { el.dispatchEvent(new KeyboardEvent('keydown', init)); } catch {}
                    try { el.dispatchEvent(new KeyboardEvent('keyup', init)); } catch {}
                }
                try { document.dispatchEvent(new KeyboardEvent('keydown', init)); } catch {}
                try { document.dispatchEvent(new KeyboardEvent('keyup', init)); } catch {}
                try { window.dispatchEvent(new KeyboardEvent('keydown', init)); } catch {}
                try { window.dispatchEvent(new KeyboardEvent('keyup', init)); } catch {}
                return true;
            })()"#,
            Duration::from_secs(1),
        )
        .await;
    dispatch_escape_key(session).await;
    flush_menu_exit_animations(session).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    if !is_open_menu_overlay_visible(session).await {
        return;
    }

    // 2. Bắn outside pointerdown (pointerType: 'mouse', composed: true) lên backdrop và document.body
    //    ở tọa độ chắc chắn nằm ngoài bounding rect của mọi [role="menu"] đang mở (tránh bị [inert] chặn).
    let outside_pt: Option<DownloadTargetPoint> = session
        .eval_json(
            r#"(() => {
                const isVis = (el) => {
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    const st = getComputedStyle(el);
                    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                };
                const menuRects = Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], .cdk-overlay-pane gem-menu, [data-base-ui-portal] [role="menu"]'))
                    .filter(isVis)
                    .map((el) => el.getBoundingClientRect());
                const inAnyMenu = (x, y) => menuRects.some((r) => x >= r.left - 8 && x <= r.right + 8 && y >= r.top - 8 && y <= r.bottom + 8);
                const candidates = [
                    { x: 12, y: 12 },
                    { x: Math.max(24, window.innerWidth - 16), y: 16 },
                    { x: Math.max(24, window.innerWidth - 24), y: Math.max(120, Math.floor(window.innerHeight * 0.25)) },
                    { x: 16, y: Math.max(120, Math.floor(window.innerHeight * 0.5)) },
                ];
                const pt = candidates.find((c) => !inAnyMenu(c.x, c.y)) || candidates[0];
                const fireOutside = (target) => {
                    if (!target) return;
                    const opts = { bubbles: true, cancelable: true, composed: true, view: window, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: pt.x, clientY: pt.y };
                    try { target.dispatchEvent(new PointerEvent('pointerdown', { ...opts, buttons: 1 })); } catch {}
                    try { target.dispatchEvent(new MouseEvent('mousedown', { ...opts, buttons: 1 })); } catch {}
                    try { target.dispatchEvent(new PointerEvent('pointerup', { ...opts, buttons: 0 })); } catch {}
                    try { target.dispatchEvent(new MouseEvent('mouseup', { ...opts, buttons: 0 })); } catch {}
                    if (typeof target.click === 'function') {
                        try { target.click(); } catch {}
                    }
                };
                const bd = Array.from(document.querySelectorAll('.cdk-overlay-backdrop, [data-base-ui-backdrop], [data-radix-popper-content-wrapper]')).find(isVis);
                if (bd) fireOutside(bd);
                fireOutside(document.body || document.documentElement);
                fireOutside(document.documentElement);
                return { x: pt.x, y: pt.y, found: true };
            })()"#,
            Duration::from_secs(2),
        )
        .await
        .ok()
        .flatten();
    if let Some(pt) = outside_pt {
        let _ = dispatch_mouse_click_at(session, ClickPoint { x: pt.x, y: pt.y }).await;
    }
    flush_menu_exit_animations(session).await;
    tokio::time::sleep(Duration::from_millis(220)).await;
    if !is_open_menu_overlay_visible(session).await {
        return;
    }

    // 3. Fallback cuối: chỉ bấm lại đúng trigger GEMINI_UPLOAD_AND_TOOLS_BUTTON đang có aria-expanded="true"
    //    (không quét chung button[aria-expanded="true"] để tránh bấm nhầm Aspect ratio / Format / Resolution).
    let trigger_json = serde_json::to_string(GEMINI_UPLOAD_AND_TOOLS_BUTTON)
        .unwrap_or_else(|_| "\"\"".to_string());
    let trigger_pt: Option<DownloadTargetPoint> = session
        .eval_json(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        if (r.width <= 0 || r.height <= 0) return false;
                        const st = getComputedStyle(el);
                        return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                    }};
                    const isOutsideMenu = (el) => !el.closest('[role="menu"], [role="listbox"]');
                    const btn = Array.from(document.querySelectorAll({trigger_json}))
                        .find((el) => isVis(el) && isOutsideMenu(el) && el.getAttribute('aria-expanded') === 'true');
                    if (!btn) return null;
                    const r = btn.getBoundingClientRect();
                    const cx = r.left + r.width / 2;
                    const cy = r.top + r.height / 2;
                    const opts = {{ bubbles: true, cancelable: true, composed: true, view: window, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: cx, clientY: cy }};
                    try {{ btn.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }})); }} catch {{}}
                    if (typeof btn.click === 'function') btn.click();
                    return {{ x: cx, y: cy, found: true }};
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .flatten();
    if let Some(pt) = trigger_pt {
        if is_open_menu_overlay_visible(session).await {
            let _ = dispatch_mouse_click_at(session, ClickPoint { x: pt.x, y: pt.y }).await;
        }
    }
    flush_menu_exit_animations(session).await;
    tokio::time::sleep(Duration::from_millis(220)).await;

    if is_open_menu_overlay_visible(session).await {
        let diag: String = session
            .eval_json(
                r#"(() => {
                    const isVis = (el) => {
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        if (r.width <= 0 || r.height <= 0) return false;
                        const st = getComputedStyle(el);
                        return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                    };
                    const hits = [];
                    for (const el of Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], .cdk-overlay-pane gem-menu, [data-base-ui-portal] [role="menu"]'))) {
                        if (!isVis(el)) continue;
                        const r = el.getBoundingClientRect();
                        const cls = String(el.className || '').slice(0, 32);
                        const dOpen = el.hasAttribute('data-open') ? '1' : '0';
                        const dClosed = el.hasAttribute('data-closed') ? '1' : '0';
                        const dEnd = el.hasAttribute('data-ending-style') ? '1' : '0';
                        const anims = typeof el.getAnimations === 'function' ? el.getAnimations({ subtree: true }).length : -1;
                        hits.push(`[${String(el.tagName||'').toLowerCase()} role=${el.getAttribute('role')||''} dataOpen=${dOpen} dataClosed=${dClosed} dataEnding=${dEnd} animCount=${anims} cls=${cls} ${Math.round(r.width)}x${Math.round(r.height)}]`);
                    }
                    const inertCount = document.querySelectorAll('[inert]').length;
                    const expandedTriggers = document.querySelectorAll('button[aria-expanded="true"]').length;
                    return `inertCount=${inertCount} expandedTriggers=${expandedTriggers} openMenus=${hits.slice(0, 5).join(' ')}`;
                })()"#,
                Duration::from_secs(2),
            )
            .await
            .unwrap_or_else(|_| "diag_failed".to_string());
        eprintln!("[adapter-gemini][image] menu_still_open_diag={diag}");
    }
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
        dismiss_open_menu_overlay_if_any(session).await;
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
    // Dùng full pointer click (`dispatch_mouse_click_at`) vào tâm item để React Base UI tự tick và đóng menu sạch.
    let item_pt: Option<DownloadTargetPoint> = session
        .eval_json(
            &format!(
                r#"(() => {{
                    const items = Array.from(document.querySelectorAll({item_json}));
                    const target = items.find(el => /create\s+image|tạo\s+hình\s+ảnh/i.test((el.innerText || el.textContent || '')));
                    if (!target) return null;
                    if (typeof target.scrollIntoView === 'function') {{
                        target.scrollIntoView({{ block: 'nearest', inline: 'nearest', behavior: 'instant' }});
                    }}
                    const r = target.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return null;
                    return {{ x: r.left + r.width / 2, y: r.top + r.height / 2, found: true }};
                }})()"#
            ),
            Duration::from_secs(3),
        )
        .await
        .ok()
        .flatten();
    let mut selected = false;
    if let Some(pt) = item_pt {
        selected = dispatch_mouse_click_at(session, ClickPoint { x: pt.x, y: pt.y })
            .await
            .is_ok();
    }
    if !selected {
        let _ = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const items = Array.from(document.querySelectorAll({item_json}));
                        const target = items.find(el => /create\s+image|tạo\s+hình\s+ảnh/i.test((el.innerText || el.textContent || '')));
                        if (!target) return false;
                        const r = target.getBoundingClientRect();
                        const opts = {{ bubbles: true, cancelable: true, composed: true, view: window, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                        try {{ target.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                        try {{ target.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                        try {{ target.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
                        try {{ target.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }})); }} catch {{}}
                        target.click();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    dismiss_open_menu_overlay_if_any(session).await;
    let menu_open = is_open_menu_overlay_visible(session).await;
    let chip_after: bool = session
        .eval_read_state(&format!(
            "(() => Boolean(document.querySelector({deselect_json})))()"
        ))
        .await
        .unwrap_or(false);
    eprintln!(
        "[adapter-gemini][image] after_create_mode menuOpen={menu_open} deselectChip={chip_after}"
    );
}

/// Kiểm tra magic bytes có thực sự là ảnh `PNG`, `JPEG`, `WEBP`, hoặc `GIF` hay không.
pub fn has_valid_image_magic_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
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

/// Tách URL chuyển tiếp dạng plain-text do Google Fife (`?alr=yes`) trả về (HTTP 200 chứa 1 dòng `https://...`).
pub fn extract_fife_alr_redirect_url(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?.trim();
    if text.is_empty() || !text.starts_with("https://") {
        return None;
    }
    if text.chars().any(char::is_whitespace) {
        return None;
    }
    if !is_allowed_gemini_image_url(text) {
        return None;
    }
    Some(text.to_string())
}

/// Che token path dài và bỏ query/fragment để ghi log an toàn (`scheme://host/<first>/...=<suffix>`).
fn sanitize_image_url_for_log(raw: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(raw.trim()) else {
        return "<invalid-url>".to_string();
    };
    let Some(host) = parsed.host_str() else {
        return "<no-host>".to_string();
    };
    let path = parsed.path();
    let mut segs = path.split('/').filter(|s| !s.is_empty());
    let first = segs.next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    let suffix = last
        .rsplit_once('=')
        .map(|(_, s)| format!("={s}"))
        .unwrap_or_default();
    if first.is_empty() {
        format!("{}://{host}/", parsed.scheme())
    } else {
        format!("{}://{host}/{first}/...{suffix}", parsed.scheme())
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

#[derive(Debug, Deserialize)]
struct DownloadTargetPoint {
    x: f64,
    y: f64,
    found: bool,
    #[serde(default)]
    label: String,
}

fn js_download_button_resolver(
    dl_sel_json: &str,
    img_sel_json: &str,
    resp_sel_json: &str,
) -> String {
    format!(
        r#"const __isDlVisible = (el) => {{
            if (!el || !el.isConnected) return false;
            const r = el.getBoundingClientRect();
            if (r.width <= 0 || r.height <= 0) return false;
            const st = getComputedStyle(el);
            return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
        }};
        const __isDownloadControl = (el) => {{
            if (!el) return false;
            if (el.tagName === 'A' && el.hasAttribute('download')) return true;
            const al = String(el.getAttribute('aria-label') || '');
            const ti = String(el.getAttribute('title') || '');
            if (/download|tải\s*(?:xuống|về|ảnh|hình)/i.test(`${{al}} ${{ti}}`)) return true;
            const txt = String(el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
            if (/^(?:download|download_2|file_download|save_alt|tải\s*(?:xuống|về))$/i.test(txt)) return true;
            return false;
        }};
        const __pickFromRoot = (root) => {{
            if (!root) return null;
            const matched = Array.from(root.querySelectorAll({dl_sel_json}));
            if (matched.length > 0) {{
                return matched.find(__isDlVisible) || matched[matched.length - 1] || null;
            }}
            const loose = Array.from(root.querySelectorAll('button, a')).filter(__isDownloadControl);
            if (loose.length > 0) {{
                return loose.find(__isDlVisible) || loose[loose.length - 1] || null;
            }}
            return null;
        }};
        const __findDownloadButton = () => {{
            const imgs = Array.from(document.querySelectorAll({img_sel_json}));
            const latestImg = imgs[imgs.length - 1];
            if (latestImg && typeof latestImg.closest === 'function') {{
                const card = latestImg.closest('generated-image, single-image, [data-testid="image-media-container"]');
                const inCard = __pickFromRoot(card);
                if (inCard) return inCard;
                let parent = latestImg.parentElement;
                for (let i = 0; i < 4 && parent && parent !== document.body; i++) {{
                    const hit = __pickFromRoot(parent);
                    if (hit) return hit;
                    parent = parent.parentElement;
                }}
            }}
            const resps = Array.from(document.querySelectorAll({resp_sel_json}));
            const inResp = __pickFromRoot(resps[resps.length - 1]);
            if (inResp) return inResp;
            const all = Array.from(document.querySelectorAll({dl_sel_json}));
            return all.reverse().find(__isDlVisible) || all[0] || null;
        }};"#
    )
}

async fn dispatch_escape_key(session: &CdpPageSession) {
    let _ = session
        .dispatch_key_event(
            "keyDown",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;
    let _ = session
        .dispatch_key_event(
            "keyUp",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;
}

async fn hover_latest_generated_image(session: &CdpPageSession, img_sel_json: &str) {
    let img_center: Option<DownloadTargetPoint> = session
        .eval_json(
            &format!(
                r#"(() => {{
                    const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                    const img = imgs[imgs.length - 1];
                    if (!img) return null;
                    if (typeof img.scrollIntoView === 'function') {{
                        img.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
                    }}
                    const r = img.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return null;
                    const cx = r.left + r.width / 2;
                    const cy = r.top + r.height / 2;
                    const targets = [img];
                    const card = typeof img.closest === 'function'
                        ? img.closest('single-image, generated-image, [data-testid="image-media-container"]')
                        : null;
                    if (card) targets.push(card);
                    for (const el of targets) {{
                        const opts = {{ bubbles: true, cancelable: true, view: window, clientX: cx, clientY: cy }};
                        try {{ el.dispatchEvent(new PointerEvent('pointerover', opts)); }} catch {{}}
                        try {{ el.dispatchEvent(new PointerEvent('pointerenter', {{ ...opts, bubbles: false }})); }} catch {{}}
                        try {{ el.dispatchEvent(new MouseEvent('mouseover', opts)); }} catch {{}}
                        try {{ el.dispatchEvent(new MouseEvent('mouseenter', {{ ...opts, bubbles: false }})); }} catch {{}}
                    }}
                    return {{ x: cx, y: cy, found: true }};
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .flatten();
    if let Some(pt) = img_center {
        let _ = session
            .dispatch_mouse_event(
                MouseEventInput {
                    event_type: "mouseMoved",
                    x: pt.x,
                    y: pt.y,
                    button: "none",
                    buttons: 0,
                    click_count: 0,
                },
                Duration::from_secs(2),
            )
            .await;
        tokio::time::sleep(Duration::from_millis(220)).await;
    }
}

async fn log_missing_download_button_diagnostic(
    session: &CdpPageSession,
    profile_id: &str,
    img_sel_json: &str,
    resp_sel_json: &str,
) {
    let diag: String = session
        .eval_json(
            &format!(
                r#"(() => {{
                    const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                    const img = imgs[imgs.length - 1];
                    let imgSrcKind = 'none';
                    let natural = '0x0';
                    let ancestors = '';
                    const btns = [];
                    const cardHtml = [];
                    const overlayBtns = [];
                    if (img) {{
                        natural = `${{img.naturalWidth || 0}}x${{img.naturalHeight || 0}}`;
                        const raw = String(img.currentSrc || img.getAttribute('src') || '');
                        if (raw.startsWith('data:')) imgSrcKind = 'data:' + raw.slice(5, raw.indexOf(';') > 5 ? raw.indexOf(';') : 25);
                        else if (raw.startsWith('blob:')) imgSrcKind = 'blob:';
                        else if (/^https?:\/\//i.test(raw)) {{
                            try {{
                                const u = new URL(raw);
                                const last = (u.pathname.split('/').pop() || '');
                                const eq = last.includes('=') ? last.slice(last.lastIndexOf('=')) : '';
                                imgSrcKind = `${{u.protocol}}//${{u.host}}${{eq}}`;
                            }} catch {{ imgSrcKind = 'http-parse-err'; }}
                        }} else {{
                            imgSrcKind = raw ? 'other' : 'empty';
                        }}
                        const anc = [];
                        let p = img.parentElement;
                        for (let i = 0; i < 4 && p && p !== document.body; i++) {{
                            anc.push(String(p.tagName || '').toLowerCase());
                            p = p.parentElement;
                        }}
                        ancestors = anc.join('>');
                        const card = typeof img.closest === 'function'
                            ? img.closest('single-image, generated-image, [data-testid="image-media-container"]')
                            : null;
                        if (card) {{
                            for (const el of Array.from(card.querySelectorAll('button, a')).slice(0, 3)) {{
                                const h = String(el.outerHTML || '').replace(/\s+/g, ' ').trim().slice(0, 140);
                                cardHtml.push(h);
                            }}
                        }}
                        let scope = img.parentElement;
                        for (let i = 0; i < 3 && scope && scope.parentElement && scope.parentElement !== document.body; i++) {{
                            scope = scope.parentElement;
                        }}
                        const found = new Set();
                        if (scope) {{
                            for (const el of scope.querySelectorAll('button, a')) found.add(el);
                        }}
                        const resps = Array.from(document.querySelectorAll({resp_sel_json}));
                        const resp = resps[resps.length - 1];
                        if (resp) {{
                            for (const el of resp.querySelectorAll('button, a')) found.add(el);
                        }}
                        for (const el of Array.from(found).slice(0, 10)) {{
                            const r = el.getBoundingClientRect();
                            const st = getComputedStyle(el);
                            const vis = r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' ? 'vis' : 'hid';
                            const al = String(el.getAttribute('aria-label') || '').slice(0, 32);
                            const tid = String(el.getAttribute('data-testid') || el.getAttribute('data-test-id') || '').slice(0, 24);
                            const txt = String(el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 24);
                            btns.push(`[${{String(el.tagName||'').toLowerCase()}} ${{vis}} al=${{al}} tid=${{tid}} txt=${{txt}}]`);
                        }}
                    }}
                    for (const el of Array.from(document.querySelectorAll('.cdk-overlay-pane button, .cdk-overlay-pane [role="menuitem"], [role="dialog"] button, [role="dialog"] a, [role="menu"] button, [role="menu"] [role="menuitem"]')).slice(0, 10)) {{
                        const r = el.getBoundingClientRect();
                        const st = getComputedStyle(el);
                        if (r.width <= 0 || r.height <= 0 || st.display === 'none' || st.visibility === 'hidden') continue;
                        const al = String(el.getAttribute('aria-label') || '').slice(0, 32);
                        const txt = String(el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 24);
                        overlayBtns.push(`[${{String(el.tagName||'').toLowerCase()}} al=${{al}} txt=${{txt}}]`);
                    }}
                    return `imgSrcKind=${{imgSrcKind}} natural=${{natural}} imgAncestors=${{ancestors}} nearbyImgBtns=${{btns.join(' ')}} cardBtnsHtml=${{cardHtml.join(' | ')}} overlayBtns=${{overlayBtns.join(' ')}}`;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or_else(|_| "diag_eval_failed".to_string());
    eprintln!("[adapter-gemini][image] profile={profile_id} download_button_not_found=true {diag}");
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedDownloadState {
    state: String,
    #[serde(default)]
    data_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

async fn install_download_capture_hook(session: &CdpPageSession, img_sel_json: &str) {
    let js = format!(
        r#"(() => {{
            try {{
                const prev = window.__codexHubImgDlCap;
                if (prev && prev.installed) {{
                    if (prev.origCreateObjectURL) URL.createObjectURL = prev.origCreateObjectURL;
                    if (prev.hasOwnAnchorClick && prev.origAnchorClick) HTMLAnchorElement.prototype.click = prev.origAnchorClick;
                    if (prev.origHtmlElClick) HTMLElement.prototype.click = prev.origHtmlElClick;
                    if (prev.origDispatchEvent) EventTarget.prototype.dispatchEvent = prev.origDispatchEvent;
                    if (prev.origFetch) window.fetch = prev.origFetch;
                    if (prev.origXhrOpen) XMLHttpRequest.prototype.open = prev.origXhrOpen;
                    if (prev.origXhrSend) XMLHttpRequest.prototype.send = prev.origXhrSend;
                    if (prev.origWindowOpen) window.open = prev.origWindowOpen;
                    if (prev.blobCache && typeof prev.blobCache.clear === 'function') prev.blobCache.clear();
                    if (prev.seenPerfUrls && typeof prev.seenPerfUrls.clear === 'function') prev.seenPerfUrls.clear();
                }}
                const sanitizeUrl = (raw) => {{
                    const s = String(raw || '');
                    if (!s) return '';
                    if (s.startsWith('data:')) return 'data:' + s.slice(5, Math.min(24, s.indexOf(';') > 5 ? s.indexOf(';') : 24));
                    if (s.startsWith('blob:')) return 'blob:';
                    try {{
                        const u = new URL(s, location.href);
                        return (u.origin + u.pathname).slice(0, 80);
                    }} catch {{
                        return s.split('?')[0].split('#')[0].slice(0, 80);
                    }}
                }};
                const pushSample = (kind, raw) => {{
                    if (st.stats.samples.length < 12) {{
                        st.stats.samples.push(`${{kind}}:${{sanitizeUrl(raw)}}`);
                    }}
                }};
                const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                const latestImg = imgs[imgs.length - 1];
                const previewImgSrc = latestImg ? String(latestImg.currentSrc || latestImg.getAttribute('src') || '') : '';
                const perfBaselineLen = (typeof performance !== 'undefined' && typeof performance.getEntriesByType === 'function')
                    ? performance.getEntriesByType('resource').length
                    : 0;
                const origCreateObjectURL = URL.createObjectURL.bind(URL);
                const hasOwnAnchorClick = Object.prototype.hasOwnProperty.call(HTMLAnchorElement.prototype, 'click');
                const origAnchorClick = hasOwnAnchorClick ? HTMLAnchorElement.prototype.click : null;
                const origHtmlElClick = HTMLElement.prototype.click;
                const origDispatchEvent = EventTarget.prototype.dispatchEvent;
                const origFetch = typeof window.fetch === 'function' ? window.fetch.bind(window) : null;
                const origXhrOpen = XMLHttpRequest.prototype.open;
                const origXhrSend = XMLHttpRequest.prototype.send;
                const origWindowOpen = window.open;
                const xhrUrlMap = new WeakMap();

                const st = {{
                    installed: true,
                    state: 'idle',
                    dataUrl: null,
                    url: null,
                    filename: null,
                    note: null,
                    previewImgSrc,
                    previewSrcKind: sanitizeUrl(previewImgSrc),
                    perfBaselineLen,
                    seenPerfUrls: new Set(),
                    lastCreatedBlob: null,
                    stats: {{
                        createObjectUrl: 0,
                        anchorClick: 0,
                        fetchTotal: 0,
                        fetchImg: 0,
                        xhrImg: 0,
                        windowOpen: 0,
                        samples: [],
                    }},
                    blobCache: new Map(),
                    origCreateObjectURL,
                    hasOwnAnchorClick,
                    origAnchorClick,
                    origHtmlElClick,
                    origDispatchEvent,
                    origFetch,
                    origXhrOpen,
                    origXhrSend,
                    origWindowOpen,
                }};

                const isGeminiImgUrl = (s) =>
                    /(?:googleusercontent\.com|lh\d+\.google\.com|\/rd-gg|\/gg-dl|\/gg\/|upsampled_img)/i.test(String(s || ''));
                const isPreviewSizeUrl = (s) =>
                    /=(?:s|w|h)[1-9]\d*(?:[-?&#]|$)|-rw(?:[?&#]|$)/i.test(String(s || ''));
                const isDownloadImgUrl = (s) =>
                    !isPreviewSizeUrl(s)
                    && /(?:\/gg-dl\/|upsampled_img|=s0-d|=d(?:-I)?(?:[?&#-]|$))/i.test(String(s || ''));

                const readBlob = (blob, filename, note) => {{
                    st.state = 'reading';
                    st.note = note;
                    try {{
                        const reader = new FileReader();
                        reader.onloadend = () => {{
                            const res = String(reader.result || '');
                            if (res.startsWith('data:')) {{
                                st.dataUrl = res;
                                st.filename = filename || null;
                                st.note = note;
                                st.state = 'ready';
                            }} else {{
                                st.state = 'idle';
                            }}
                        }};
                        reader.onerror = () => {{
                            st.state = 'idle';
                        }};
                        reader.readAsDataURL(blob);
                    }} catch {{
                        st.state = 'idle';
                    }}
                }};

                const handleAnchor = (el, sourceNote) => {{
                    try {{
                        if (!el || el.tagName !== 'A') return;
                        st.stats.anchorClick += 1;
                        const href = String((el.getAttribute && el.getAttribute('href')) || el.href || '');
                        const dl = el.getAttribute ? el.getAttribute('download') : null;
                        pushSample(sourceNote, href || 'no-href');
                        const isDlIntent =
                            (el.hasAttribute && el.hasAttribute('download'))
                            || href.startsWith('blob:')
                            || href.startsWith('data:image/')
                            || isGeminiImgUrl(href);
                        if (!isDlIntent || st.state !== 'idle') return;
                        if (href.startsWith('data:image/')) {{
                            st.dataUrl = href;
                            st.filename = dl || null;
                            st.note = `${{sourceNote}}-data`;
                            st.state = 'ready';
                        }} else if (href.startsWith('blob:')) {{
                            const cached = st.blobCache.get(href);
                            if (cached) {{
                                readBlob(cached, dl, `${{sourceNote}}-blob-cache`);
                            }} else {{
                                st.state = 'reading';
                                st.note = `${{sourceNote}}-blob-fetch`;
                                (origFetch || window.fetch)(href)
                                    .then((r) => r.blob())
                                    .then((b) => readBlob(b, dl, `${{sourceNote}}-blob-fetch`))
                                    .catch(() => {{ st.state = 'idle'; }});
                            }}
                        }} else if (/^https?:\/\//i.test(href)) {{
                            st.url = href;
                            st.filename = dl || null;
                            st.note = `${{sourceNote}}-remote`;
                            st.state = 'remote_url';
                        }}
                    }} catch {{}}
                }};

                URL.createObjectURL = function (obj) {{
                    const out = origCreateObjectURL(obj);
                    try {{
                        st.stats.createObjectUrl += 1;
                        if (typeof Blob !== 'undefined' && obj instanceof Blob) {{
                            const mime = String(obj.type || '').toLowerCase();
                            const isImg = mime.startsWith('image/');
                            pushSample('objurl', `${{mime || 'blob'}}:${{obj.size}}`);
                            if (isImg || obj.size >= 100 * 1024) {{
                                if (st.blobCache.size >= 16) {{
                                    const oldest = st.blobCache.keys().next().value;
                                    if (oldest !== undefined) st.blobCache.delete(oldest);
                                }}
                                st.blobCache.set(out, obj);
                            }}
                            if (obj.size >= 100 * 1024 && (isImg || obj.size >= 200 * 1024)) {{
                                st.lastCreatedBlob = {{
                                    blob: obj,
                                    ts: Date.now(),
                                    size: obj.size,
                                    type: mime,
                                }};
                            }}
                        }}
                    }} catch {{}}
                    return out;
                }};

                if (hasOwnAnchorClick && origAnchorClick) {{
                    HTMLAnchorElement.prototype.click = function (...args) {{
                        handleAnchor(this, 'anchor');
                        return origAnchorClick.apply(this, args);
                    }};
                }}

                HTMLElement.prototype.click = function (...args) {{
                    if (this && this.tagName === 'A') {{
                        handleAnchor(this, 'htmlel-a');
                    }}
                    return origHtmlElClick.apply(this, args);
                }};

                EventTarget.prototype.dispatchEvent = function (ev) {{
                    try {{
                        if (this && this.tagName === 'A' && ev && ev.type === 'click') {{
                            handleAnchor(this, 'dispatch-a');
                        }}
                    }} catch {{}}
                    return origDispatchEvent.call(this, ev);
                }};

                if (origFetch) {{
                    window.fetch = function (input, init) {{
                        let reqUrl = '';
                        try {{
                            reqUrl = typeof input === 'string'
                                ? input
                                : (input && typeof input.url === 'string' ? input.url : String(input || ''));
                        }} catch {{}}
                        st.stats.fetchTotal += 1;
                        if (isGeminiImgUrl(reqUrl) || isDownloadImgUrl(reqUrl)) {{
                            pushSample('fetch', reqUrl);
                        }}
                        const p = origFetch(input, init);
                        try {{
                            p.then((resp) => {{
                                try {{
                                    if (!resp) return;
                                    const finalUrl = String(resp.url || reqUrl || '');
                                    const ctype = String((resp.headers && resp.headers.get('content-type')) || '').toLowerCase();
                                    const cdisp = String((resp.headers && resp.headers.get('content-disposition')) || '').toLowerCase();
                                    const isImg = ctype.startsWith('image/');
                                    if (isImg) {{
                                        st.stats.fetchImg += 1;
                                        pushSample('fetch-img', finalUrl);
                                    }}
                                    if (st.state !== 'idle') return;
                                    if (resp.type === 'opaque' && isGeminiImgUrl(finalUrl) && isDownloadImgUrl(finalUrl)) {{
                                        st.url = finalUrl;
                                        st.note = 'fetch-opaque-remote';
                                        st.state = 'remote_url';
                                        return;
                                    }}
                                    if (resp.status === 200 && isImg && !isPreviewSizeUrl(finalUrl) && (cdisp.includes('attachment') || isDownloadImgUrl(finalUrl))) {{
                                        const cloned = resp.clone();
                                        cloned.blob()
                                            .then((b) => {{
                                                if (b && b.size >= 100 * 1024 && st.state === 'idle') {{
                                                    readBlob(b, null, 'fetch-clone');
                                                }}
                                            }})
                                            .catch(() => {{}});
                                    }}
                                }} catch {{}}
                            }}).catch(() => {{}});
                        }} catch {{}}
                        return p;
                    }};
                }}

                XMLHttpRequest.prototype.open = function (method, url, ...rest) {{
                    try {{
                        xhrUrlMap.set(this, String(url || ''));
                    }} catch {{}}
                    return origXhrOpen.apply(this, [method, url, ...rest]);
                }};

                XMLHttpRequest.prototype.send = function (...args) {{
                    try {{
                        const xhr = this;
                        xhr.addEventListener('load', () => {{
                            try {{
                                if (xhr.status !== 200) return;
                                const finalUrl = String(xhr.responseURL || xhrUrlMap.get(xhr) || '');
                                const ctype = String((typeof xhr.getResponseHeader === 'function' && xhr.getResponseHeader('content-type')) || '').toLowerCase();
                                const cdisp = String((typeof xhr.getResponseHeader === 'function' && xhr.getResponseHeader('content-disposition')) || '').toLowerCase();
                                const isImg = ctype.startsWith('image/');
                                if (isImg || isDownloadImgUrl(finalUrl)) {{
                                    st.stats.xhrImg += 1;
                                    pushSample('xhr', finalUrl);
                                }}
                                if (st.state !== 'idle') return;
                                if (isPreviewSizeUrl(finalUrl)) return;
                                if (!(isImg || cdisp.includes('attachment') || isDownloadImgUrl(finalUrl))) return;
                                const res = xhr.response;
                                if (typeof Blob !== 'undefined' && res instanceof Blob && res.size >= 100 * 1024) {{
                                    readBlob(res, null, 'xhr-blob');
                                }} else if (typeof ArrayBuffer !== 'undefined' && res instanceof ArrayBuffer && res.byteLength >= 100 * 1024) {{
                                    readBlob(new Blob([res], {{ type: ctype || 'image/png' }}), null, 'xhr-buf');
                                }} else if (/^https?:\/\//i.test(finalUrl) && isGeminiImgUrl(finalUrl) && isDownloadImgUrl(finalUrl)) {{
                                    st.url = finalUrl;
                                    st.note = 'xhr-remote';
                                    st.state = 'remote_url';
                                }}
                            }} catch {{}}
                        }});
                    }} catch {{}}
                    return origXhrSend.apply(this, args);
                }};

                window.open = function (url, ...args) {{
                    try {{
                        const s = String(url || '');
                        st.stats.windowOpen += 1;
                        pushSample('winopen', s);
                        if (s && isGeminiImgUrl(s)) {{
                            if (st.state === 'idle') {{
                                st.url = s;
                                st.note = 'window-open';
                                st.state = 'remote_url';
                            }}
                            return null;
                        }}
                    }} catch {{}}
                    return origWindowOpen.apply(this, [url, ...args]);
                }};

                window.__codexHubImgDlCap = st;
                return true;
            }} catch {{
                return false;
            }}
        }})()"#
    );
    let _ = session.eval_value(&js, Duration::from_secs(2)).await;
}

async fn poll_download_capture_hook(session: &CdpPageSession) -> Option<CapturedDownloadState> {
    let status: Option<CapturedDownloadState> = session
        .eval_json(
            r#"(() => {
                const st = window.__codexHubImgDlCap;
                if (!st) return null;
                if (st.state === 'idle' && st.lastCreatedBlob && (Date.now() - st.lastCreatedBlob.ts) >= 600) {
                    const entry = st.lastCreatedBlob;
                    st.lastCreatedBlob = null;
                    if (entry && entry.blob && entry.blob.size > 0) {
                        st.state = 'reading';
                        st.note = 'createObjectURL-fallback';
                        try {
                            const reader = new FileReader();
                            reader.onloadend = () => {
                                const res = String(reader.result || '');
                                if (res.startsWith('data:')) {
                                    st.dataUrl = res;
                                    st.note = 'createObjectURL-fallback';
                                    st.state = 'ready';
                                } else {
                                    st.state = 'idle';
                                }
                            };
                            reader.onerror = () => { st.state = 'idle'; };
                            reader.readAsDataURL(entry.blob);
                        } catch {
                            st.state = 'idle';
                        }
                    }
                }
                if (st.state === 'idle' && typeof performance !== 'undefined' && typeof performance.getEntriesByType === 'function') {
                    const entries = performance.getEntriesByType('resource').slice(st.perfBaselineLen || 0);
                    const isPreviewSize = /=(?:s|w|h)[1-9]\d*(?:[-?&#]|$)|-rw(?:[?&#]|$)/i;
                    const isRealDownload = /(?:\/gg-dl\/|upsampled_img|=s0-d|=d(?:-I)?(?:[?&#-]|$))/i;
                    for (const e of entries) {
                        const name = String((e && e.name) || '');
                        if (!name || name === st.previewImgSrc || st.seenPerfUrls.has(name)) continue;
                        if (isRealDownload.test(name) && !isPreviewSize.test(name)) {
                            st.seenPerfUrls.add(name);
                            st.url = name;
                            st.note = 'perf-resource';
                            st.state = 'remote_url';
                            break;
                        }
                    }
                }
                if (st.state === 'ready' || st.state === 'remote_url') {
                    return { state: st.state, url: st.url || null, note: st.note || null };
                }
                return { state: st.state || 'idle' };
            })()"#,
            Duration::from_secs(2),
        )
        .await
        .ok()
        .flatten();
    let status = status?;
    if status.state == "remote_url" {
        return Some(status);
    }
    if status.state == "ready" {
        let payload: Option<CapturedDownloadState> = session
            .eval_json(
                r#"(() => {
                    const st = window.__codexHubImgDlCap;
                    if (!st || st.state !== 'ready') return null;
                    return {
                        state: 'ready',
                        dataUrl: st.dataUrl || null,
                        url: st.url || null,
                        note: st.note || null,
                    };
                })()"#,
                Duration::from_secs(15),
            )
            .await
            .ok()
            .flatten();
        return payload;
    }
    None
}

async fn read_download_hook_diag(session: &CdpPageSession, click_x: f64, click_y: f64) -> String {
    let menu_open_now = is_open_menu_overlay_visible(session).await;
    let js = format!(
        r#"(() => {{
            const st = window.__codexHubImgDlCap;
            const perfNew = (typeof performance !== 'undefined' && typeof performance.getEntriesByType === 'function')
                ? performance.getEntriesByType('resource').slice(st ? (st.perfBaselineLen || 0) : 0).length
                : 0;
            const vp = `${{window.innerWidth}}x${{window.innerHeight}}`;
            const pt = `{click_x:.1},{click_y:.1}`;
            if (!st) return `installed=false perfNew=${{perfNew}} menuOpenNow={menu_open_now} viewport=${{vp}} clickPt=${{pt}}`;
            const s = st.stats || {{}};
            const samples = Array.isArray(s.samples) ? s.samples.join('|') : '';
            return `installed=${{Boolean(st.installed)}} state=${{st.state}} createObjectUrl=${{s.createObjectUrl||0}} blobCacheSize=${{st.blobCache?st.blobCache.size:0}} anchorClick=${{s.anchorClick||0}} fetchTotal=${{s.fetchTotal||0}} fetchImg=${{s.fetchImg||0}} xhrImg=${{s.xhrImg||0}} windowOpen=${{s.windowOpen||0}} perfNew=${{perfNew}} menuOpenNow={menu_open_now} viewport=${{vp}} clickPt=${{pt}} previewSrcKind=${{st.previewSrcKind||''}} samples=${{samples}}`;
        }})()"#
    );
    session
        .eval_json(&js, Duration::from_secs(2))
        .await
        .unwrap_or_else(|_| "diag_eval_failed".to_string())
}

async fn reset_download_capture_hook_state(session: &CdpPageSession) {
    let _ = session
        .eval_value(
            r#"(() => {
                const st = window.__codexHubImgDlCap;
                if (st) {
                    st.state = 'idle';
                    st.dataUrl = null;
                    st.url = null;
                    st.filename = null;
                    st.note = null;
                }
                return true;
            })()"#,
            Duration::from_secs(1),
        )
        .await;
}

async fn cleanup_download_capture_hook(session: &CdpPageSession) {
    let _ = session
        .eval_value(
            r#"(() => {
                try {
                    const st = window.__codexHubImgDlCap;
                    if (st && st.installed) {
                        if (st.origCreateObjectURL) URL.createObjectURL = st.origCreateObjectURL;
                        if (st.hasOwnAnchorClick && st.origAnchorClick) HTMLAnchorElement.prototype.click = st.origAnchorClick;
                        if (st.origHtmlElClick) HTMLElement.prototype.click = st.origHtmlElClick;
                        if (st.origDispatchEvent) EventTarget.prototype.dispatchEvent = st.origDispatchEvent;
                        if (st.origFetch) window.fetch = st.origFetch;
                        if (st.origXhrOpen) XMLHttpRequest.prototype.open = st.origXhrOpen;
                        if (st.origXhrSend) XMLHttpRequest.prototype.send = st.origXhrSend;
                        if (st.origWindowOpen) window.open = st.origWindowOpen;
                        if (st.blobCache && typeof st.blobCache.clear === 'function') st.blobCache.clear();
                        if (st.seenPerfUrls && typeof st.seenPerfUrls.clear === 'function') st.seenPerfUrls.clear();
                    }
                    delete window.__codexHubImgDlCap;
                } catch {}
                return true;
            })()"#,
            Duration::from_secs(2),
        )
        .await;
}

async fn try_download_full_size_image(
    session: &CdpPageSession,
    profile_id: &str,
    timeout: Duration,
) -> Option<(String, Vec<u8>)> {
    let dl_sel_json = serde_json::to_string(GEMINI_DOWNLOAD_FULL_SIZE_BUTTON).ok()?;
    let img_sel_json = serde_json::to_string(GEMINI_GENERATED_IMAGE).ok()?;
    let resp_sel_json = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).ok()?;
    let helper = js_download_button_resolver(&dl_sel_json, &img_sel_json, &resp_sel_json);

    let resolve_btn_js = format!(
        r#"(() => {{
            {helper}
            const btn = __findDownloadButton();
            if (!btn) return null;
            if (typeof btn.scrollIntoView === 'function') {{
                btn.scrollIntoView({{ block: 'nearest', inline: 'nearest', behavior: 'instant' }});
            }}
            const r = btn.getBoundingClientRect();
            const vis = __isDlVisible(btn) && r.width > 0 && r.height > 0;
            const label = String(btn.getAttribute('aria-label') || btn.innerText || btn.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 32);
            return {{ x: r.left + r.width / 2, y: r.top + r.height / 2, found: vis, label }};
        }})()"#
    );

    let resolve_overlay_dl_js = format!(
        r#"(() => {{
            {helper}
            const pickLabel = (el) => String(el.getAttribute('aria-label') || el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 32);
            const buildTarget = (el) => {{
                if (typeof el.scrollIntoView === 'function') {{
                    el.scrollIntoView({{ block: 'center', inline: 'nearest', behavior: 'instant' }});
                }}
                const r = el.getBoundingClientRect();
                const cx = r.left + r.width / 2;
                const cy = r.top + r.height / 2;
                const inViewport = r.width > 0 && r.height > 0 && cx >= 0 && cy >= 0 && cx <= window.innerWidth && cy <= window.innerHeight;
                const hitEl = inViewport ? document.elementFromPoint(cx, cy) : null;
                const hitOk = Boolean(hitEl && (hitEl === el || el.contains(hitEl) || hitEl.contains(el)));
                return {{ x: cx, y: cy, found: inViewport && hitOk, label: pickLabel(el) }};
            }};
            const scopes = Array.from(document.querySelectorAll('.cdk-overlay-pane, [data-base-ui-portal], [role="dialog"], [aria-modal="true"], image-viewer, generated-image-viewer'));
            for (const sc of scopes) {{
                const hit = __pickFromRoot(sc);
                if (hit && __isDlVisible(hit)) {{
                    return buildTarget(hit);
                }}
            }}
            const menuItems = Array.from(document.querySelectorAll('[role="menuitem"], [role="menu"] button, [data-base-ui-portal] [role="menuitem"], [data-base-ui-portal] button, [data-base-ui-portal] a, .cdk-overlay-pane button, .cdk-overlay-pane a'));
            const mi = menuItems.find((el) => {{
                if (!__isDlVisible(el)) return false;
                if (__isDownloadControl(el)) return true;
                const meta = `${{el.getAttribute('aria-label') || ''}} ${{el.getAttribute('title') || ''}} ${{el.innerText || el.textContent || ''}}`;
                return /download|tải\s*(?:xuống|về|ảnh|hình)/i.test(meta);
            }});
            if (mi) {{
                return buildTarget(mi);
            }}
            const docBtn = Array.from(document.querySelectorAll({dl_sel_json})).reverse().find(__isDlVisible);
            if (docBtn) {{
                return buildTarget(docBtn);
            }}
            return null;
        }})()"#
    );

    let resolve_more_btn_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const st = getComputedStyle(el);
                return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const isExcludedRespMore = (el) => {{
                const tid = String(el.getAttribute('data-test-id') || el.getAttribute('data-testid') || '').toLowerCase();
                return tid === 'response-more-button';
            }};
            const isMoreMatch = (el) => {{
                if (isExcludedRespMore(el)) return false;
                const tid = String(el.getAttribute('data-test-id') || el.getAttribute('data-testid') || '').toLowerCase();
                if (tid === 'image-overflow-menu-button') return true;
                const al = String(el.getAttribute('aria-label') || '');
                const ti = String(el.getAttribute('title') || '');
                if (/more\s*options|thêm\s*tùy\s*chọn|lựa\s*chọn\s*khác|tùy\s*chọn\s*khác|\bmore\b/i.test(`${{al}} ${{ti}}`)) return true;
                if (el.querySelector('mat-icon[fonticon="more_vert"], mat-icon[fonticon="more_horiz"], [data-mat-icon-name="more_vert"], [data-mat-icon-name="more_horiz"]')) return true;
                const txt = String(el.innerText || el.textContent || '').trim();
                return txt === 'more_vert' || txt === 'more_horiz';
            }};
            const pickFromRoot = (root) => {{
                if (!root) return null;
                const btns = Array.from(root.querySelectorAll('button, [role="button"]')).filter((el) => isVis(el) && !isExcludedRespMore(el));
                const byTestId = btns.find((el) => {{
                    const tid = String(el.getAttribute('data-test-id') || el.getAttribute('data-testid') || '').toLowerCase();
                    return tid === 'image-overflow-menu-button';
                }});
                if (byTestId) return byTestId;
                const byLabel = btns.find((el) => {{
                    const al = String(el.getAttribute('aria-label') || '');
                    const ti = String(el.getAttribute('title') || '');
                    return /more\s*options|thêm\s*tùy\s*chọn|lựa\s*chọn\s*khác|tùy\s*chọn\s*khác|\bmore\b/i.test(`${{al}} ${{ti}}`);
                }});
                if (byLabel) return byLabel;
                return btns.find(isMoreMatch) || null;
            }};
            const imgs = Array.from(document.querySelectorAll({img_sel_json}));
            const latestImg = imgs[imgs.length - 1];
            let target = null;
            if (latestImg) {{
                const card = typeof latestImg.closest === 'function'
                    ? latestImg.closest('single-image, generated-image, [data-testid="image-media-container"]')
                    : null;
                target = pickFromRoot(card);
                if (!target) {{
                    let parent = latestImg.parentElement;
                    for (let i = 0; i < 5 && parent && parent !== document.body && !target; i++) {{
                        target = pickFromRoot(parent);
                        parent = parent.parentElement;
                    }}
                }}
            }}
            if (!target) {{
                const resps = Array.from(document.querySelectorAll({resp_sel_json}));
                target = pickFromRoot(resps[resps.length - 1]);
            }}
            if (!target) return null;
            if (typeof target.scrollIntoView === 'function') {{
                target.scrollIntoView({{ block: 'center', inline: 'nearest', behavior: 'instant' }});
            }}
            const r = target.getBoundingClientRect();
            const cx = r.left + r.width / 2;
            const cy = r.top + r.height / 2;
            const inViewport = r.width > 0 && r.height > 0 && cx >= 0 && cy >= 0 && cx <= window.innerWidth && cy <= window.innerHeight;
            const hitEl = inViewport ? document.elementFromPoint(cx, cy) : null;
            const hitOk = Boolean(hitEl && (hitEl === target || target.contains(hitEl) || hitEl.contains(target)));
            const label = String(target.getAttribute('aria-label') || target.innerText || target.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 32);
            return {{ x: cx, y: cy, found: inViewport && hitOk, label }};
        }})()"#
    );

    let dom_click_more_btn_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const st = getComputedStyle(el);
                return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const isExcludedRespMore = (el) => {{
                const tid = String(el.getAttribute('data-test-id') || el.getAttribute('data-testid') || '').toLowerCase();
                return tid === 'response-more-button';
            }};
            const pickFromRoot = (root) => {{
                if (!root) return null;
                const btns = Array.from(root.querySelectorAll('button, [role="button"]')).filter((el) => isVis(el) && !isExcludedRespMore(el));
                return btns.find((el) => String(el.getAttribute('data-test-id') || el.getAttribute('data-testid') || '').toLowerCase() === 'image-overflow-menu-button')
                    || btns.find((el) => /more\s*options|thêm\s*tùy\s*chọn|lựa\s*chọn\s*khác|tùy\s*chọn\s*khác|\bmore\b/i.test(`${{el.getAttribute('aria-label') || ''}} ${{el.getAttribute('title') || ''}}`))
                    || btns.find((el) => {{
                        if (el.querySelector('mat-icon[fonticon="more_vert"], mat-icon[fonticon="more_horiz"], [data-mat-icon-name="more_vert"], [data-mat-icon-name="more_horiz"]')) return true;
                        const txt = String(el.innerText || el.textContent || '').trim();
                        return txt === 'more_vert' || txt === 'more_horiz';
                    }})
                    || null;
            }};
            const imgs = Array.from(document.querySelectorAll({img_sel_json}));
            const latestImg = imgs[imgs.length - 1];
            let target = null;
            if (latestImg) {{
                const card = typeof latestImg.closest === 'function'
                    ? latestImg.closest('single-image, generated-image, [data-testid="image-media-container"]')
                    : null;
                target = pickFromRoot(card);
                let parent = latestImg.parentElement;
                for (let i = 0; i < 5 && parent && parent !== document.body && !target; i++) {{
                    target = pickFromRoot(parent);
                    parent = parent.parentElement;
                }}
            }}
            if (!target) {{
                const resps = Array.from(document.querySelectorAll({resp_sel_json}));
                target = pickFromRoot(resps[resps.length - 1]);
            }}
            if (!target) return false;
            const r = target.getBoundingClientRect();
            const cx = r.left + r.width / 2;
            const cy = r.top + r.height / 2;
            const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: cx, clientY: cy }};
            try {{ target.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
            target.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }}));
            if (typeof target.focus === 'function') target.focus();
            try {{ target.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
            target.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }}));
            if (typeof target.click === 'function') target.click();
            else target.dispatchEvent(new MouseEvent('click', opts));
            return true;
        }})()"#
    );

    let close_overlay_helper = async |session: &CdpPageSession| {
        let _ = session
            .eval_value(
                r#"(() => {
                    const isVis = (el) => {
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        if (r.width <= 0 || r.height <= 0) return false;
                        const st = getComputedStyle(el);
                        return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                    };
                    const closeBtn = Array.from(document.querySelectorAll('[role="dialog"] button[aria-label="Đóng"], [role="dialog"] button[aria-label="Close"], [aria-modal="true"] button[aria-label="Đóng"], [aria-modal="true"] button[aria-label="Close"], [data-base-ui-portal] button[aria-label="Đóng"], [data-base-ui-portal] button[aria-label="Close"], .cdk-overlay-pane button[aria-label="Đóng"], .cdk-overlay-pane button[aria-label="Close"]')).find(isVis);
                    if (closeBtn && typeof closeBtn.click === 'function') {
                        closeBtn.click();
                        return true;
                    }
                    return false;
                })()"#,
                Duration::from_secs(1),
            )
            .await;
        dispatch_escape_key(session).await;
    };

    let mut overlay_opened = false;
    let mut btn_source = "card";

    // Bước B: Hover thật (DOM + chuột) và poll ngắn trên card (3 vòng ~900ms).
    let mut btn_target: Option<DownloadTargetPoint> = None;
    hover_latest_generated_image(session, &img_sel_json).await;
    for attempt in 0..3u32 {
        btn_target = session
            .eval_json(&resolve_btn_js, Duration::from_secs(2))
            .await
            .ok()
            .flatten();
        if btn_target.is_some() {
            break;
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    // Bước C1 (ưu tiên): Mở menu "More options" / "Lựa chọn khác" ngay trên card TRƯỚC Lightbox
    // (tránh Lightbox của React Base UI không đóng bằng Escape che khuất nút 3 chấm phía sau).
    if btn_target.is_none() {
        let more_pt: Option<DownloadTargetPoint> = session
            .eval_json(&resolve_more_btn_js, Duration::from_secs(2))
            .await
            .ok()
            .flatten();
        let mut opened_more = false;
        if let Some(pt) = more_pt {
            if pt.found {
                opened_more = dispatch_mouse_click_at(session, ClickPoint { x: pt.x, y: pt.y })
                    .await
                    .is_ok();
            }
            if !opened_more {
                opened_more = session
                    .eval_value(&dom_click_more_btn_js, Duration::from_secs(2))
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
        }
        if opened_more {
            tokio::time::sleep(Duration::from_millis(350)).await;
            if !is_open_menu_overlay_visible(session).await {
                let _ = session
                    .eval_value(&dom_click_more_btn_js, Duration::from_secs(2))
                    .await;
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            btn_target = session
                .eval_json(&resolve_overlay_dl_js, Duration::from_secs(2))
                .await
                .ok()
                .flatten();
            if btn_target.is_some() {
                overlay_opened = true;
                btn_source = "more_options";
            } else if is_open_menu_overlay_visible(session).await {
                overlay_opened = true;
            }
        }
    }

    // Bước C2 (dự phòng): Mở Lightbox ảnh rồi dò nút Download (hoặc nút "Lựa chọn khác" trong dialog).
    if btn_target.is_none() {
        if overlay_opened {
            close_overlay_helper(session).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            overlay_opened = false;
        }
        let opened_lightbox: bool = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                        const img = imgs[imgs.length - 1];
                        if (!img) return false;
                        const trigger = (typeof img.closest === 'function' && img.closest('button')) || img;
                        if (typeof trigger.click === 'function') {{
                            trigger.click();
                            return true;
                        }}
                        return false;
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(false);
        if opened_lightbox {
            overlay_opened = true;
            tokio::time::sleep(Duration::from_millis(550)).await;
            btn_target = session
                .eval_json(&resolve_overlay_dl_js, Duration::from_secs(2))
                .await
                .ok()
                .flatten();
            if btn_target.is_some() {
                btn_source = "lightbox";
            } else {
                // Trong Lightbox của React Base UI, nút Download nằm bên trong menu "Lựa chọn khác".
                let clicked_lb_more: bool = session
                    .eval_value(
                        r#"(() => {
                            const isVis = (el) => {
                                if (!el || !el.isConnected) return false;
                                const r = el.getBoundingClientRect();
                                if (r.width <= 0 || r.height <= 0) return false;
                                const st = getComputedStyle(el);
                                return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                            };
                            const btns = Array.from(document.querySelectorAll('[role="dialog"] button, [aria-modal="true"] button, [data-base-ui-portal] button')).filter(isVis);
                            const more = btns.find((el) => /more\s*options|thêm\s*tùy\s*chọn|lựa\s*chọn\s*khác|tùy\s*chọn\s*khác/i.test(`${el.getAttribute('aria-label') || ''} ${el.getAttribute('title') || ''}`));
                            if (!more) return false;
                            const r = more.getBoundingClientRect();
                            const opts = { bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 };
                            try { more.dispatchEvent(new PointerEvent('pointerdown', { ...opts, buttons: 1 })); } catch {}
                            more.dispatchEvent(new MouseEvent('mousedown', { ...opts, buttons: 1 }));
                            try { more.dispatchEvent(new PointerEvent('pointerup', { ...opts, buttons: 0 })); } catch {}
                            more.dispatchEvent(new MouseEvent('mouseup', { ...opts, buttons: 0 }));
                            if (typeof more.click === 'function') more.click();
                            return true;
                        })()"#,
                        Duration::from_secs(2),
                    )
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if clicked_lb_more {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    btn_target = session
                        .eval_json(&resolve_overlay_dl_js, Duration::from_secs(2))
                        .await
                        .ok()
                        .flatten();
                    if btn_target.is_some() {
                        btn_source = "lightbox_more";
                    }
                }
            }
        }
    }

    let Some(target) = btn_target else {
        log_missing_download_button_diagnostic(session, profile_id, &img_sel_json, &resp_sel_json)
            .await;
        if overlay_opened {
            close_overlay_helper(session).await;
        }
        return None;
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "codex-hub-gem-dl-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let Some(_) = std::fs::create_dir_all(&tmp_dir).ok() else {
        if overlay_opened {
            close_overlay_helper(session).await;
        }
        return None;
    };

    let _ = allow_downloads_to(session, &tmp_dir, Duration::from_secs(2)).await;
    install_download_capture_hook(session, &img_sel_json).await;

    let dom_click_overlay_js = format!(
        r#"(() => {{
            {helper}
            const menuItems = Array.from(document.querySelectorAll('[role="menuitem"], [role="menu"] button, [data-base-ui-portal] [role="menuitem"], [data-base-ui-portal] button, [data-base-ui-portal] a, .cdk-overlay-pane button, .cdk-overlay-pane a, [role="dialog"] button, [role="dialog"] a'));
            const hit = menuItems.find((el) => {{
                if (!__isDlVisible(el)) return false;
                if (__isDownloadControl(el)) return true;
                const meta = `${{el.getAttribute('aria-label') || ''}} ${{el.getAttribute('title') || ''}} ${{el.innerText || el.textContent || ''}}`;
                return /download|tải\s*(?:xuống|về|ảnh|hình)/i.test(meta);
            }}) || __findDownloadButton();
            if (!hit) return false;
            if (typeof hit.scrollIntoView === 'function') {{
                hit.scrollIntoView({{ block: 'center', inline: 'nearest', behavior: 'instant' }});
            }}
            const r = hit.getBoundingClientRect();
            const cx = r.left + r.width / 2;
            const cy = r.top + r.height / 2;
            const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: cx, clientY: cy }};
            try {{ hit.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
            hit.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }}));
            if (typeof hit.focus === 'function') hit.focus();
            try {{ hit.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
            hit.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }}));
            if (typeof hit.click === 'function') hit.click();
            else hit.dispatchEvent(new MouseEvent('click', opts));
            return true;
        }})()"#
    );
    let dom_click_card_js = format!(
        r#"(() => {{
            {helper}
            const btn = __findDownloadButton();
            if (!btn) return false;
            btn.click();
            return true;
        }})()"#
    );
    let click_js = if btn_source == "card" {
        dom_click_card_js.as_str()
    } else {
        dom_click_overlay_js.as_str()
    };

    eprintln!(
        "[adapter-gemini][image] profile={profile_id} click_download_btn source={btn_source} label={}",
        target.label
    );

    // Ưu tiên `dispatch_mouse_click_at` trước cho mọi `btn_source` vì trên WKWebView
    // chuỗi pointerdown/mousedown/focus/pointerup/mouseup/click kích hoạt user-activation cho `on_download`
    // ổn định hơn DOM `hit.click()` thuần.
    let mut clicked = false;
    let mut used_dispatch_click = false;
    if target.found {
        clicked = dispatch_mouse_click_at(
            session,
            ClickPoint {
                x: target.x,
                y: target.y,
            },
        )
        .await
        .is_ok();
        used_dispatch_click = clicked;
    }
    if !clicked {
        clicked = session
            .eval_value(click_js, Duration::from_secs(3))
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    } else if btn_source == "more_options" && used_dispatch_click {
        tokio::time::sleep(Duration::from_millis(350)).await;
        let menu_still_open = is_open_menu_overlay_visible(session).await;
        let dl_started = if session.is_webview() {
            has_webview_download_started(session).await
        } else {
            false
        };
        let hook_idle: bool = session
            .eval_read_state("(() => Boolean(window.__codexHubImgDlCap && window.__codexHubImgDlCap.state === 'idle'))()")
            .await
            .unwrap_or(false);
        if menu_still_open && hook_idle && !dl_started {
            let _ = session
                .eval_value(&dom_click_overlay_js, Duration::from_secs(3))
                .await;
            eprintln!("[adapter-gemini][image] profile={profile_id} menu_fallback_dom_click=true");
        }
    }

    let result = if clicked {
        let clicked_at = Instant::now();
        let mut deadline = clicked_at + timeout;
        let mut extended_after_start = false;
        let mut dl_started_at: Option<Instant> = None;
        let mut failed_hook_urls = std::collections::HashSet::<String>::new();
        let mut found = None;
        let mut stable_candidate: Option<(std::path::PathBuf, u64, Instant)> = None;
        let required_stable = if session.is_webview() {
            Duration::from_millis(600)
        } else {
            Duration::from_millis(250)
        };
        while Instant::now() < deadline {
            if session.is_webview() {
                if let Some(done_path) = take_webview_completed_download(session).await {
                    if let Ok(bytes) = std::fs::read(&done_path) {
                        if !bytes.is_empty()
                            && !looks_like_html_payload(&bytes)
                            && has_valid_image_magic_bytes(&bytes)
                        {
                            let mime = detect_image_mime_from_bytes(&bytes).to_string();
                            eprintln!(
                                "[adapter-gemini][image] profile={profile_id} source=download_button({btn_source}) mime={mime} bytes={}",
                                bytes.len()
                            );
                            found = Some((mime, bytes));
                            break;
                        }
                    }
                }
            }
            if let Some(path) = pick_completed_download_file(&tmp_dir) {
                let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if len > 0 {
                    match &stable_candidate {
                        Some((prev_path, prev_len, since))
                            if prev_path == &path && *prev_len == len =>
                        {
                            if since.elapsed() >= required_stable {
                                if let Ok(bytes) = std::fs::read(&path) {
                                    if !bytes.is_empty()
                                        && !looks_like_html_payload(&bytes)
                                        && has_valid_image_magic_bytes(&bytes)
                                    {
                                        let mime = detect_image_mime_from_bytes(&bytes).to_string();
                                        eprintln!(
                                            "[adapter-gemini][image] profile={profile_id} source=download_button({btn_source}) mime={mime} bytes={}",
                                            bytes.len()
                                        );
                                        found = Some((mime, bytes));
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {
                            stable_candidate = Some((path, len, Instant::now()));
                        }
                    }
                }
            } else if session.is_webview()
                && !extended_after_start
                && deadline.saturating_duration_since(Instant::now()) <= Duration::from_secs(2)
                && has_webview_download_started(session).await
            {
                extended_after_start = true;
                deadline = Instant::now() + Duration::from_secs(15);
            }
            let dl_started = if session.is_webview() {
                has_webview_download_started(session).await
            } else {
                false
            };
            if dl_started {
                dl_started_at.get_or_insert_with(Instant::now);
            }
            let allow_hook_poll = !session.is_webview()
                || dl_started_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(6))
                || (dl_started_at.is_none() && clicked_at.elapsed() >= Duration::from_secs(2));
            if allow_hook_poll {
                if let Some(captured) = poll_download_capture_hook(session).await {
                    let note = captured.note.as_deref().unwrap_or("unknown");
                    if captured.state == "ready" {
                        if let Some(data_url) = captured.data_url.as_deref() {
                            if let Ok((_raw_mime, bytes)) = decode_data_url(data_url) {
                                if !bytes.is_empty()
                                    && !looks_like_html_payload(&bytes)
                                    && has_valid_image_magic_bytes(&bytes)
                                {
                                    if bytes.len() < 100_000 {
                                        eprintln!(
                                        "[adapter-gemini][image] profile={profile_id} download_hook_too_small=true note={note} bytes={}",
                                        bytes.len()
                                    );
                                    } else {
                                        let mime = detect_image_mime_from_bytes(&bytes).to_string();
                                        eprintln!(
                                        "[adapter-gemini][image] profile={profile_id} source=download_hook({btn_source}) note={note} mime={mime} bytes={}",
                                        bytes.len()
                                    );
                                        found = Some((mime, bytes));
                                        break;
                                    }
                                }
                            }
                        }
                        reset_download_capture_hook_state(session).await;
                    } else if captured.state == "remote_url" {
                        if let Some(remote_url) = captured
                            .url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if !failed_hook_urls.contains(remote_url) {
                                match download_best_remote_image_with_session_cookies(
                                    session,
                                    profile_id,
                                    remote_url,
                                    Duration::from_secs(30),
                                    true,
                                )
                                .await
                                {
                                    Ok((mime, bytes)) => {
                                        if bytes.len() < 100_000 {
                                            eprintln!(
                                            "[adapter-gemini][image] profile={profile_id} download_hook_too_small=true note={note} bytes={} url={}",
                                            bytes.len(),
                                            sanitize_image_url_for_log(remote_url)
                                        );
                                            failed_hook_urls.insert(remote_url.to_string());
                                            reset_download_capture_hook_state(session).await;
                                        } else {
                                            eprintln!(
                                            "[adapter-gemini][image] profile={profile_id} source=download_hook_remote({btn_source}) note={note} mime={mime} bytes={} url={}",
                                            bytes.len(),
                                            sanitize_image_url_for_log(remote_url)
                                        );
                                            found = Some((mime, bytes));
                                            break;
                                        }
                                    }
                                    Err(err) => {
                                        eprintln!(
                                        "[adapter-gemini][image] profile={profile_id} download_hook_remote_failed=true note={note} url={} err={err}",
                                        sanitize_image_url_for_log(remote_url)
                                    );
                                        failed_hook_urls.insert(remote_url.to_string());
                                        reset_download_capture_hook_state(session).await;
                                    }
                                }
                            }
                        } else {
                            reset_download_capture_hook_state(session).await;
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if found.is_none() {
            let diag = read_download_hook_diag(session, target.x, target.y).await;
            eprintln!(
                "[adapter-gemini][image] profile={profile_id} download_button_timeout=true btnSource={btn_source}"
            );
            eprintln!("[adapter-gemini][image] profile={profile_id} download_hook_diag={diag}");
        }
        found
    } else {
        None
    };

    cleanup_download_capture_hook(session).await;
    if overlay_opened {
        close_overlay_helper(session).await;
    }
    let _ = block_downloads(session, Duration::from_secs(2)).await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

const IMAGE_SUBMIT_TIMEOUT: Duration = Duration::from_secs(15);
const IMAGE_SUBMIT_FALLBACK_WAIT: Duration = Duration::from_millis(900);
const IMAGE_LEXICAL_REINSERT_WAIT: Duration = Duration::from_millis(3_500);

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

async fn reinsert_prompt_via_paste_event(session: &CdpPageSession, prompt: &str) -> bool {
    let Ok(comp_sel) = serde_json::to_string(GEMINI_COMPOSER) else {
        return false;
    };
    let Ok(prompt_json) = serde_json::to_string(prompt) else {
        return false;
    };
    let _ = session.select_all_and_delete(Duration::from_secs(2)).await;
    let js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }};
  const all = Array.from(document.querySelectorAll({comp_sel}));
  const el = all.find(isVisible) || all[0];
  if (!el) return false;
  const val = {prompt_json};
  const normVis = (s) => String(s || '').replace(/[\r\n\u200B\uFEFF]/g, '');
  const readVis = () => normVis(el.textContent || el.innerText || '');
  const ensureCaret = () => {{
    try {{
      if (typeof el.focus === 'function') el.focus({{ preventScroll: true }});
      try {{ el.dispatchEvent(new FocusEvent('focus', {{ bubbles: false, composed: true }})); }} catch {{}}
      try {{ el.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true, composed: true }})); }} catch {{}}
      const selObj = window.getSelection();
      if (selObj) {{
        const target = el.querySelector('p') || el;
        const range = document.createRange();
        range.selectNodeContents(target);
        range.collapse(false);
        selObj.removeAllRanges();
        selObj.addRange(range);
      }}
      document.dispatchEvent(new Event('selectionchange'));
    }} catch {{}}
  }};
  const before = readVis();
  ensureCaret();
  let pasteHandled = false;
  try {{
    const dt = new DataTransfer();
    dt.setData('text/plain', val);
    pasteHandled = !el.dispatchEvent(new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }}));
  }} catch {{}}
  if (pasteHandled || readVis() !== before) return true;
  ensureCaret();
  try {{
    const dt = new DataTransfer();
    dt.setData('text/plain', val);
    el.dispatchEvent(new InputEvent('beforeinput', {{ bubbles: true, cancelable: true, inputType: 'insertFromPaste', data: val, dataTransfer: dt }}));
  }} catch {{}}
  if (readVis() !== before) return true;
  ensureCaret();
  try {{
    el.dispatchEvent(new InputEvent('beforeinput', {{ bubbles: true, cancelable: true, inputType: 'insertText', data: val }}));
  }} catch {{}}
  if (readVis() !== before) return true;
  ensureCaret();
  try {{
    document.execCommand('insertText', false, val);
  }} catch {{}}
  return readVis() !== before;
}})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageSubmitBaseline<'a> {
    pub img_count: usize,
    pub response_count: usize,
    pub url: &'a str,
}

/// Gửi prompt tạo ảnh trên Gemini Web (hỗ trợ Dual-UI & Image Studio mới),
/// xác nhận post-condition chống gửi đúp và fail-fast thay vì treo 180s.
pub(crate) async fn submit_image_prompt(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    profile_id: &str,
    prompt: &str,
    baseline: ImageSubmitBaseline<'_>,
    timeout: Duration,
) -> Result<(), HubError> {
    let baseline_img_count = baseline.img_count;
    let baseline_response_count = baseline.response_count;
    let baseline_url = baseline.url;
    let started = Instant::now();
    let deadline = started + timeout;
    let mut attempt: u32 = 0;
    let mut wake_attempts: u32 = 0;
    let mut post_reinsert_wake_used = false;
    let mut click_attempted = false;
    let mut click_attempted_at: Option<Instant> = None;
    let mut dom_click_fallback_used = false;
    let mut enter_fallback_used = false;
    let mut lexical_reinsert_attempted = false;
    let mut submit_menu_dismiss_attempted = false;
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
        attempt = attempt.saturating_add(1);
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
                "Không thể xác nhận prompt tạo ảnh đã gửi lên Gemini (profile={profile_id}, clickAttempted={click_attempted}, sendSource={send_source_diag}, domClickFallback={dom_click_fallback_used}, enterFallback={enter_fallback_used}, lexicalReinsert={lexical_reinsert_attempted}, stopVisible={}, composerLen={}, sendDisabled={}, imgCount={}, respCount={}, pending={}{err_suffix}{btns_suffix})",
                last_probe.stop_visible,
                last_probe.composer_len,
                last_probe.send_disabled,
                last_probe.img_count,
                last_probe.response_count,
                last_probe.pending_visible,
            )));
        }

        if !click_attempted
            && !last_probe.send_clickable
            && last_probe.composer_len > 0
            && !submit_menu_dismiss_attempted
            && is_open_menu_overlay_visible(session).await
        {
            submit_menu_dismiss_attempted = true;
            dismiss_open_menu_overlay_if_any(session).await;
            let remaining = is_open_menu_overlay_visible(session).await;
            eprintln!(
                "[adapter-gemini][image] profile={profile_id} submit_dismissed_stuck_menu remaining={remaining}"
            );
            if !remaining && !prompt.trim().is_empty() {
                let _ = reinsert_prompt_via_paste_event(session, prompt).await;
            }
            tokio::time::sleep(Duration::from_millis(280)).await;
            continue;
        }

        if !click_attempted
            && !last_probe.send_clickable
            && last_probe.composer_len > 0
            && !lexical_reinsert_attempted
            && !prompt.trim().is_empty()
            && started.elapsed() >= IMAGE_LEXICAL_REINSERT_WAIT
        {
            lexical_reinsert_attempted = true;
            let _ = reinsert_prompt_via_paste_event(session, prompt).await;
            tokio::time::sleep(Duration::from_millis(350)).await;
            continue;
        }

        if !click_attempted
            && !last_probe.send_clickable
            && last_probe.composer_len > 0
            && attempt >= 2
            && attempt.is_multiple_of(2)
            && (wake_attempts < 3 || (lexical_reinsert_attempted && !post_reinsert_wake_used))
        {
            if lexical_reinsert_attempted {
                post_reinsert_wake_used = true;
            } else {
                wake_attempts = wake_attempts.saturating_add(1);
            }
            let _ = driver
                .focus_selector(session, GEMINI_COMPOSER, Duration::from_secs(2))
                .await;
            let comp_sel_json =
                serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
            let read_raw_len_js = format!(
                r#"(() => {{
                    const all = Array.from(document.querySelectorAll({comp_sel_json}));
                    const el = all.find((n) => {{
                        const r = n.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }}) || all[0];
                    return el ? String(el.textContent || '').length : 0;
                }})()"#
            );
            let before_len: usize = session.eval_read_state(&read_raw_len_js).await.unwrap_or(0);
            let _ = session
                .dispatch_key_event(
                    "keyDown",
                    " ",
                    "Space",
                    Some(32),
                    Some(" "),
                    Duration::from_millis(500),
                )
                .await;
            let _ = session
                .dispatch_key_event(
                    "keyUp",
                    " ",
                    "Space",
                    Some(32),
                    None,
                    Duration::from_millis(500),
                )
                .await;
            let after_len: usize = session
                .eval_read_state(&read_raw_len_js)
                .await
                .unwrap_or(before_len);
            // Chỉ gửi Backspace nếu Space thực sự được chèn vào composer (tránh cắt ký tự cuối prompt).
            if after_len > before_len {
                let _ = session
                    .dispatch_key_event(
                        "keyDown",
                        "Backspace",
                        "Backspace",
                        Some(8),
                        None,
                        Duration::from_millis(500),
                    )
                    .await;
                let _ = session
                    .dispatch_key_event(
                        "keyUp",
                        "Backspace",
                        "Backspace",
                        Some(8),
                        None,
                        Duration::from_millis(500),
                    )
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(260)).await;
            continue;
        }

        if !click_attempted
            && !last_probe.send_clickable
            && last_probe.composer_len > 0
            && lexical_reinsert_attempted
            && post_reinsert_wake_used
            && !enter_fallback_used
            && started.elapsed() >= Duration::from_secs(9)
            && !is_open_menu_overlay_visible(session).await
        {
            enter_fallback_used = true;
            click_attempted = true;
            click_attempted_at = Some(Instant::now());
            used_send_source = "enter-no-send-btn".to_string();
            let _ = driver
                .focus_selector(session, GEMINI_COMPOSER, Duration::from_secs(2))
                .await;
            let comp_sel_json =
                serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
            let _ = session
                .eval_value(
                    &format!(
                        r#"(() => {{
                            const all = Array.from(document.querySelectorAll({comp_sel_json}));
                            const el = all.find((n) => {{
                                const r = n.getBoundingClientRect();
                                return r.width > 0 && r.height > 0;
                            }}) || all[0];
                            if (!el) return false;
                            if (typeof el.focus === 'function') el.focus({{ preventScroll: true }});
                            try {{ el.dispatchEvent(new FocusEvent('focus', {{ bubbles: false, composed: true }})); }} catch {{}}
                            try {{ el.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true, composed: true }})); }} catch {{}}
                            return true;
                        }})()"#
                    ),
                    Duration::from_secs(1),
                )
                .await;
            let _ = press_enter_once(session).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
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

fn is_google_usercontent_https_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    parsed.host_str().is_some_and(|h| {
        let lower = h.to_ascii_lowercase();
        lower == "googleusercontent.com"
            || lower.ends_with(".googleusercontent.com")
            || (lower.starts_with("lh") && lower.ends_with(".google.com"))
    })
}

fn is_google_image_size_suffix(suffix: &str) -> bool {
    let mut chars = suffix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, 's' | 'w' | 'h' | 'S' | 'W' | 'H') {
        return false;
    }
    chars.next().is_some_and(|c| c.is_ascii_digit())
}

/// Tạo danh sách ứng viên URL ưu tiên bản gốc full-size (`=s0`) cho ảnh `*.googleusercontent.com`.
pub fn build_full_size_image_candidate_urls(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if !is_google_usercontent_https_url(trimmed) {
        return vec![trimmed.to_string()];
    }
    let (without_frag, frag) = match trimmed.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (trimmed, None),
    };
    let (base, query) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };
    let Some((prefix, last_seg)) = base.rsplit_once('/') else {
        return vec![trimmed.to_string()];
    };
    let Some((seg_head, seg_suffix)) = last_seg.rsplit_once('=') else {
        return vec![trimmed.to_string()];
    };
    let lower_suffix = seg_suffix.to_ascii_lowercase();
    if lower_suffix == "s0"
        || lower_suffix.starts_with("s0-")
        || !is_google_image_size_suffix(seg_suffix)
    {
        return vec![trimmed.to_string()];
    }

    let mut upgraded = format!("{prefix}/{seg_head}=s0");
    if let Some(q) = query {
        upgraded.push('?');
        upgraded.push_str(q);
    }
    if let Some(f) = frag {
        upgraded.push('#');
        upgraded.push_str(f);
    }
    vec![upgraded, trimmed.to_string()]
}

async fn download_best_remote_image_with_session_cookies(
    session: &CdpPageSession,
    profile_id: &str,
    initial_url: &str,
    timeout: Duration,
    prefer_original: bool,
) -> Result<(String, Vec<u8>), HubError> {
    let mut candidates = build_full_size_image_candidate_urls(initial_url);
    if prefer_original && candidates.len() > 1 {
        candidates.swap(0, 1);
    }
    let mut last_err: Option<HubError> = None;
    for (idx, url) in candidates.iter().enumerate() {
        let upgraded = if prefer_original {
            idx == 1 && candidates.len() > 1
        } else {
            idx == 0 && candidates.len() > 1
        };
        let safe_url = sanitize_image_url_for_log(url);
        match download_remote_image_with_session_cookies(session, url, timeout).await {
            Ok((mime, bytes)) => {
                eprintln!(
                    "[adapter-gemini][image] profile={profile_id} source=remote_url upgraded={upgraded} preferOriginal={prefer_original} mime={mime} bytes={} url={safe_url}",
                    bytes.len()
                );
                return Ok((mime, bytes));
            }
            Err(err) => {
                if upgraded || prefer_original {
                    eprintln!(
                        "[adapter-gemini][image] profile={profile_id} remote_url_candidate_failed=true upgraded={upgraded} url={safe_url} err={err}"
                    );
                }
                last_err = Some(err);
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| HubError::Upstream("Không tải được ảnh Gemini từ xa.".to_string())))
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
        if !has_valid_image_magic_bytes(&bytes) {
            if let Some(fife_next) = extract_fife_alr_redirect_url(&bytes) {
                current_url = fife_next;
                continue;
            }
            return Err(HubError::Upstream(
                "Phản hồi tải ảnh Gemini không có magic bytes ảnh hợp lệ.".to_string(),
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
    run_gemini_image_turn_with_sink(adapter, surface, input, None).await
}

/// Thực thi một lượt tạo / chỉnh sửa ảnh trên Gemini Web kèm báo pha trực tiếp cho Dashboard.
pub async fn run_gemini_image_turn_with_sink(
    adapter: &GeminiAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: ImageTurnInput,
    phase_sink: Option<Arc<dyn TurnPhaseSink>>,
) -> Result<ImageTurnOutput, HubError> {
    let notify_phase = |phase: TurnExecutionPhase| {
        if let Some(sink) = &phase_sink {
            sink.on_phase(phase);
        }
    };
    if input.prompt.trim().is_empty() {
        return Err(HubError::InvalidRequest(
            "Prompt tạo ảnh không được để trống.".to_string(),
        ));
    }

    notify_phase(TurnExecutionPhase::Navigating);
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
    let resolved_ratio =
        resolve_gemini_aspect_ratio(input.aspect_ratio.as_deref(), input.size.as_deref());
    let prompt_to_send =
        build_prompt_with_aspect_ratio_hint(&input.prompt, resolved_ratio.as_deref());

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
    notify_phase(TurnExecutionPhase::Submitting);
    driver
        .insert_text(
            &session,
            GEMINI_COMPOSER,
            &prompt_to_send,
            InsertTextOptions::default(),
            Duration::from_secs(10),
        )
        .await?;
    if let Ok(probe) = read_image_submit_probe_state(&session, true).await {
        let menu_open = is_open_menu_overlay_visible(&session).await;
        if probe.send_clickable {
            eprintln!(
                "[adapter-gemini][image] profile={} after_insert compLen={} sendClickable=true menuOpen={menu_open}",
                surface.profile_id, probe.composer_len
            );
        } else {
            let comp_sel_json =
                serde_json::to_string(GEMINI_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
            let extra: String = session
                .eval_json(
                    &format!(
                        r#"(() => {{
                            const all = Array.from(document.querySelectorAll({comp_sel_json}));
                            const comp = all.find((n) => {{
                                const r = n.getBoundingClientRect();
                                return r.width > 0 && r.height > 0;
                            }}) || all[0];
                            if (!comp) return 'comp=none';
                            const inertOnComp = Boolean(comp.closest && comp.closest('[inert]'));
                            const activeIsComp = document.activeElement === comp || (comp.contains && comp.contains(document.activeElement));
                            const compTag = String(comp.tagName || '').toLowerCase();
                            const hasLexical = Boolean(comp.getAttribute && comp.getAttribute('data-lexical-editor') === 'true') || Boolean(comp.__lexicalEditor);
                            return `inertOnComp=${{inertOnComp}} activeIsComp=${{activeIsComp}} compTag=${{compTag}} hasLexical=${{hasLexical}}`;
                        }})()"#
                    ),
                    Duration::from_secs(1),
                )
                .await
                .unwrap_or_else(|_| "diag_err".to_string());
            eprintln!(
                "[adapter-gemini][image] profile={} after_insert compLen={} sendClickable=false menuOpen={menu_open} {extra}",
                surface.profile_id, probe.composer_len
            );
        }
    }
    submit_image_prompt(
        &session,
        &driver,
        &surface.profile_id,
        &prompt_to_send,
        ImageSubmitBaseline {
            img_count: baseline_count,
            response_count: baseline_response_count,
            url: &baseline_url,
        },
        IMAGE_SUBMIT_TIMEOUT,
    )
    .await?;

    let hard_timeout = Duration::from_millis(adapter.config().hard_timeout_ms.min(180_000));
    notify_phase(TurnExecutionPhase::Generating);
    let started = Instant::now();
    let mut full_size_download_attempted = false;
    let mut first_img_seen_at: Option<Instant> = None;
    let err_sel_json =
        serde_json::to_string(GEMINI_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());

    let extracted = loop {
        if started.elapsed() >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Hết thời gian chờ Gemini sinh hình ảnh.".to_string(),
            });
        }

        let img_ready_state: String = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const isVisible = (el) => {{
                            if (!el || !el.isConnected) return false;
                            const r = el.getBoundingClientRect();
                            if (r.width <= 0 || r.height <= 0) return false;
                            const st = getComputedStyle(el);
                            return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
                        }};
                        const imgs = Array.from(document.querySelectorAll({img_sel_json}));
                        if (imgs.length <= {baseline_count}) return 'none';
                        const img = imgs[imgs.length - 1];
                        const src = img.currentSrc || img.getAttribute('src') || '';
                        if (!src || !img.complete) return 'generating';
                        if (!src.startsWith('data:')) {{
                            const w = img.naturalWidth || img.width || 0;
                            const h = img.naturalHeight || img.height || 0;
                            if (w < 64 && h < 64) return 'generating';
                        }}
                        const stopVisible = Array.from(document.querySelectorAll({stop_sel_json})).some(isVisible);
                        if (stopVisible) return 'generating';
                        const resps = Array.from(document.querySelectorAll({resp_sel_json}));
                        const latestResp = resps[resps.length - 1];
                        if (latestResp) {{
                            const turnEl = latestResp.closest('[data-turn-status]');
                            const turnStatus = latestResp.getAttribute('data-turn-status')
                                || (turnEl ? turnEl.getAttribute('data-turn-status') : null);
                            if (turnStatus !== null && turnStatus !== 'settled') return 'generating';
                            const panel = latestResp.getAttribute('aria-busy') === 'true'
                                ? latestResp
                                : latestResp.querySelector('[aria-busy="true"]');
                            if (panel) return 'generating';
                        }}
                        return 'ready';
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or_else(|_| "none".to_string());
        if img_ready_state == "generating" {
            let seen_at = *first_img_seen_at.get_or_insert_with(Instant::now);
            if !full_size_download_attempted && seen_at.elapsed() < Duration::from_secs(18) {
                tokio::time::sleep(Duration::from_millis(350)).await;
                continue;
            }
        }
        if img_ready_state == "ready" && !full_size_download_attempted {
            full_size_download_attempted = true;
            notify_phase(TurnExecutionPhase::Extracting);
            if let Some((mime_type, bytes)) =
                try_download_full_size_image(&session, &surface.profile_id, Duration::from_secs(28))
                    .await
            {
                return Ok(ImageTurnOutput {
                    mime_type,
                    bytes,
                    width: None,
                    height: None,
                });
            }
            notify_phase(TurnExecutionPhase::Generating);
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
                    // Với URL Google remote (*.googleusercontent.com), ưu tiên trả về tầng Rust
                    // để nâng cấp `=s<n>-rw` -> `=s0` trước khi fallback sang preview/canvas.
                    try {{
                        const parsed = new URL(src, location.href);
                        const host = parsed.hostname.toLowerCase();
                        if (parsed.protocol === 'https:' && (host === 'googleusercontent.com' || host.endsWith('.googleusercontent.com'))) {{
                            return {{ state: 'remote_url', src: parsed.toString(), width: w || null, height: h || null }};
                        }}
                    }} catch (_) {{}}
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
                notify_phase(TurnExecutionPhase::Extracting);
                let payload: ExtractedImagePayload =
                    serde_json::from_value(val).map_err(|e| HubError::Protocol {
                        code: WebProtocolErrorCode::InvalidToolShape,
                        message: format!("Payload ảnh Gemini không hợp lệ: {e}"),
                    })?;
                break payload;
            }
            Some("remote_url") => {
                notify_phase(TurnExecutionPhase::Extracting);
                let src = val.get("src").and_then(|v| v.as_str()).unwrap_or_default();
                let width = val.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
                let height = val.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
                let (mime_type, bytes) = download_best_remote_image_with_session_cookies(
                    &session,
                    &surface.profile_id,
                    src,
                    Duration::from_secs(30),
                    false,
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
    eprintln!(
        "[adapter-gemini][image] profile={} source=dom_ready mime={mime_type} bytes={} w={:?} h={:?}",
        surface.profile_id,
        bytes.len(),
        extracted.width,
        extracted.height
    );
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
    fn appends_aspect_ratio_hint_only_when_needed() {
        assert_eq!(
            build_prompt_with_aspect_ratio_hint("Một chú mèo", Some("16:9")),
            "Một chú mèo\n\nPreferred aspect ratio: 16:9."
        );
        assert_eq!(
            build_prompt_with_aspect_ratio_hint("Một chú mèo", Some("1:1")),
            "Một chú mèo"
        );
        assert_eq!(
            build_prompt_with_aspect_ratio_hint("Một chú mèo", None),
            "Một chú mèo"
        );
        assert_eq!(
            build_prompt_with_aspect_ratio_hint("Chụp tỉ lệ 16:9 đẹp", Some("16:9")),
            "Chụp tỉ lệ 16:9 đẹp"
        );
        assert_eq!(
            build_prompt_with_aspect_ratio_hint("Tỉ lệ 21:9", Some("1:9")),
            "Tỉ lệ 21:9\n\nPreferred aspect ratio: 1:9."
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
        assert!(matches!(
            classify_image_text_error(
                "huytvdev26",
                "I seem to be encountering an error. Can I try something else for you?"
            ),
            Some(HubError::Upstream(_))
        ));
        assert!(matches!(
            classify_image_text_error("main", "Đã xảy ra lỗi, vui lòng thử lại."),
            Some(HubError::Upstream(_))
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

    #[test]
    fn builds_full_size_s0_candidate_urls_for_googleusercontent() {
        assert_eq!(
            build_full_size_image_candidate_urls(
                "https://lh3.googleusercontent.com/gg-dl/abc123=s1024-rw"
            ),
            vec![
                "https://lh3.googleusercontent.com/gg-dl/abc123=s0".to_string(),
                "https://lh3.googleusercontent.com/gg-dl/abc123=s1024-rw".to_string(),
            ]
        );
        assert_eq!(
            build_full_size_image_candidate_urls(
                "https://lh3.googleusercontent.com/rd-gg/xyz=w1344-h756-rw?authuser=0#top"
            ),
            vec![
                "https://lh3.googleusercontent.com/rd-gg/xyz=s0?authuser=0#top".to_string(),
                "https://lh3.googleusercontent.com/rd-gg/xyz=w1344-h756-rw?authuser=0#top"
                    .to_string(),
            ]
        );
        assert_eq!(
            build_full_size_image_candidate_urls(
                "https://lh3.googleusercontent.com/gg-dl/abc123=s0"
            ),
            vec!["https://lh3.googleusercontent.com/gg-dl/abc123=s0".to_string()]
        );
        assert_eq!(
            build_full_size_image_candidate_urls(
                "https://lh3.googleusercontent.com/gg-dl/abc123=s0-d"
            ),
            vec!["https://lh3.googleusercontent.com/gg-dl/abc123=s0-d".to_string()]
        );
        assert_eq!(
            build_full_size_image_candidate_urls(
                "https://lh3.googleusercontent.com/gg-dl/abc123=s0-d-I?alr=yes"
            ),
            vec!["https://lh3.googleusercontent.com/gg-dl/abc123=s0-d-I?alr=yes".to_string()]
        );
        assert_eq!(
            build_full_size_image_candidate_urls("https://lh3.google.com/gg/abc=s1344-rw"),
            vec![
                "https://lh3.google.com/gg/abc=s0".to_string(),
                "https://lh3.google.com/gg/abc=s1344-rw".to_string(),
            ]
        );
        assert_eq!(
            build_full_size_image_candidate_urls("https://evil.example/a=s1024-rw"),
            vec!["https://evil.example/a=s1024-rw".to_string()]
        );
    }

    #[test]
    fn validates_magic_bytes_and_extracts_fife_alr_redirect() {
        assert!(has_valid_image_magic_bytes(&[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A
        ]));
        assert!(has_valid_image_magic_bytes(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(has_valid_image_magic_bytes(b"RIFF1234WEBPxxxx"));
        assert!(has_valid_image_magic_bytes(b"GIF89a1234"));
        assert!(!has_valid_image_magic_bytes(b""));
        assert!(!has_valid_image_magic_bytes(b"<!DOCTYPE html><html>"));
        let fife_url = "https://work.fife.usercontent.google.com/rd-gg-dl/abc123xyz";
        assert!(!has_valid_image_magic_bytes(fife_url.as_bytes()));
        assert!(is_allowed_gemini_image_url(fife_url));
        assert_eq!(
            extract_fife_alr_redirect_url(fife_url.as_bytes()).as_deref(),
            Some(fife_url)
        );
        assert!(extract_fife_alr_redirect_url(b"https://evil.example/a").is_none());
        assert!(extract_fife_alr_redirect_url(
            b"https://work.fife.usercontent.google.com/a\nline2"
        )
        .is_none());
        assert!(extract_fife_alr_redirect_url(b"<!DOCTYPE html>").is_none());
        assert!(
            extract_fife_alr_redirect_url(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
                .is_none()
        );
    }
}
