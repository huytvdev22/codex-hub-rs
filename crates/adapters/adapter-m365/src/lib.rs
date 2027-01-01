//! Adapter Microsoft 365 Copilot (`m365.cloud.microsoft/chat`):
//! Fluent editor selector, phát hiện quota/giới hạn ngày EN/VI (chống false-positive),
//! và loại bỏ prefix `"Copilot said:"`.

use async_trait::async_trait;
use hub_cdp::{
    attach_in_memory_files, block_downloads, eval_poll_json_object, is_new_assistant_response,
    poll_dom_response, CdpPageSession, CdpSessionConfig, DomPollConfig, DomPollProbeOutcome,
    DomPollStep, DomTurnBaseline, DomTurnProgress, EvalPollError, FileAttachMode,
    HumanInteractionDriver, HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
    JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput,
    WebTextTurnProvider,
};
use hub_protocol::html_to_clean_markdown;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const M365_ORIGIN: &str = "https://m365.cloud.microsoft";
pub const M365_CHAT_URL: &str = "https://m365.cloud.microsoft/chat";
pub const M365_DEFAULT_AUTO_MODEL: &str = "m365-copilot/auto";

pub const M365_EDITOR: &str = concat!(
    "span#m365-chat-editor-target-element[role=\"textbox\"], ",
    "#m365-chat-editor-target-element, ",
    ".fai-BebopLiteChatInput [role=\"textbox\"], ",
    ".fai-ChatInput [role=\"textbox\"], ",
    "[role=\"textbox\"][contenteditable=\"true\"]:not([aria-readonly=\"true\"]):not([aria-label*=\"Code editor\" i]), ",
    "div[contenteditable=\"true\"]:not([aria-readonly=\"true\"]):not([aria-label*=\"Code editor\" i]), ",
    "textarea:not([aria-readonly=\"true\"])"
);
pub const M365_SEND_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label*=\"Send\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[aria-label*=\"Send\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[type=\"submit\"][aria-label*=\"Submit\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[aria-label*=\"Submit\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[type=\"submit\"][aria-label*=\"Gửi\" i]:not([aria-label*=\"Dừng\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[aria-label*=\"Gửi\" i]:not([aria-label*=\"Dừng\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[data-testid*=\"send\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[data-testid*=\"submit\" i]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    ".fai-BebopLiteChatInput__actions button[type=\"submit\"]:not([aria-label*=\"Stop\" i]):not(:has(.fai-SendButton__stopIcon))"
);
pub const M365_MODE_SWITCHER: &str = concat!(
    "#gptModeSwitcher, ",
    "button[id*=\"gptModeSwitcher\"], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Model Selector\" i], ",
    "[aria-label*=\"Model Selector\" i], ",
    "[data-testid*=\"capability-picker\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Tự động\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Auto\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Quick\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Think\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Phản hồi\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Tư duy\" i]"
);
pub const M365_STOP_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label=\"Stop generating\"], ",
    "button[aria-label*=\"Stop generating\" i], ",
    "button[aria-label*=\"Dừng tạo\" i], ",
    ".fai-SendButton__stopIcon, ",
    "[data-testid=\"stop-button\"]"
);
pub const M365_COPILOT_CONTENT: &str =
    ".fai-CopilotMessage__content, [data-testid=\"markdown-reply\"], [data-content=\"ai-message\"]";
pub const M365_ATTACH_PLUS_BUTTON: &str = concat!(
    "button[aria-label*=\"Add content\" i], ",
    "button[aria-label*=\"Attach\" i], ",
    "button[aria-label*=\"Thêm nội dung\" i], ",
    "button[data-testid*=\"add-file\" i]"
);
pub const M365_UPLOAD_FROM_DEVICE_ITEM: &str = "[role=\"menuitem\"], [role=\"option\"], button";
pub const M365_FILE_INPUT: &str = "input[type=\"file\"]:not([disabled])";

/// Kiểm tra nhãn mục menu tải tệp cục bộ trên M365 Copilot (song ngữ EN/VI).
pub fn is_m365_upload_menu_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    [
        "upload from this device",
        "upload file",
        "from device",
        "tải lên từ thiết bị",
        "tải tệp lên",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

/// Chế độ suy luận thật trên giao diện M365 Copilot (song ngữ EN/VI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M365CapabilityMode {
    Auto,
    QuickResponse,
    ThinkDeeper,
}

/// Ánh xạ `(model_slug, reasoning_effort)` sang chế độ thật của M365 Copilot.
pub fn resolve_m365_mode(model_slug: &str, reasoning_effort: Option<&str>) -> M365CapabilityMode {
    let slug = model_slug.trim().to_ascii_lowercase();
    if slug.contains("think") || slug.contains("deeper") || slug.contains("reason") {
        return M365CapabilityMode::ThinkDeeper;
    }
    if slug.contains("quick") || slug.contains("fast") {
        return M365CapabilityMode::QuickResponse;
    }
    if let Some(eff) = reasoning_effort.map(|s| s.trim().to_ascii_lowercase()) {
        return match eff.as_str() {
            "low" | "fast" | "minimal" | "quick" | "nhanh" | "thấp" => {
                M365CapabilityMode::QuickResponse
            }
            "high" | "xhigh" | "max" | "deep" | "think" | "cao" => M365CapabilityMode::ThinkDeeper,
            _ => M365CapabilityMode::Auto,
        };
    }
    M365CapabilityMode::Auto
}

/// Kiểm tra đã xác nhận gửi prompt trên M365 Copilot hay chưa (sau ít nhất 1 lần bấm gửi).
pub fn is_m365_submit_confirmed(
    click_attempted: bool,
    editor_len: usize,
    stop_visible: bool,
    msg_count: usize,
    baseline_count: usize,
) -> bool {
    click_attempted && (editor_len == 0 || stop_visible || msg_count > baseline_count)
}

#[derive(Debug, Default)]
struct M365SubmitState {
    editor_len: usize,
    stop_visible: bool,
    msg_count: usize,
    send_found: bool,
    debug_buttons: String,
}

async fn read_m365_submit_state(session: &CdpPageSession) -> M365SubmitState {
    let editor_json = serde_json::to_string(M365_EDITOR).unwrap_or_else(|_| "\"\"".to_string());
    let stop_json = serde_json::to_string(M365_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let send_json = serde_json::to_string(M365_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let content_json =
        serde_json::to_string(M365_COPILOT_CONTENT).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const editor = Array.from(document.querySelectorAll({editor_json})).find(isVis) || null;
            const editorText = editor ? (editor.value !== undefined ? editor.value : (editor.innerText || editor.textContent || '')) : '';
            const editorLen = String(editorText || '').trim().length;
            const stopVisible = Array.from(document.querySelectorAll({stop_json})).some(isVis);
            const msgCount = document.querySelectorAll({content_json}).length;
            const sendBtn = Array.from(document.querySelectorAll({send_json})).find((el) => isVis(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true') || null;
            let debugBtns = [];
            if (editor) {{
                let cur = editor.parentElement;
                let box = null;
                for (let d = 0; d < 6 && cur; d += 1) {{
                    const r = cur.getBoundingClientRect();
                    if (r.height >= 40 && r.height <= 420 && cur.querySelectorAll('button').length >= 1) {{
                        box = cur;
                    }}
                    cur = cur.parentElement;
                }}
                if (box) {{
                    debugBtns = Array.from(box.querySelectorAll('button')).filter(isVis).slice(0, 8).map((b) => {{
                        const lbl = (b.getAttribute('aria-label') || b.getAttribute('title') || b.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 30);
                        const typ = b.getAttribute('type') || '';
                        const dis = b.disabled || b.getAttribute('aria-disabled') === 'true';
                        return `${{lbl || '?'}}(t=${{typ}},d=${{dis ? 1 : 0}})`;
                    }});
                }}
            }}
            return {{ editorLen, stopVisible, msgCount, sendFound: Boolean(sendBtn), debugButtons: debugBtns.join(' | ') }};
        }})()"#
    );
    let val = session
        .eval_value(&js, Duration::from_secs(2))
        .await
        .unwrap_or(serde_json::Value::Null);
    M365SubmitState {
        editor_len: val.get("editorLen").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        stop_visible: val
            .get("stopVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        msg_count: val.get("msgCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        send_found: val
            .get("sendFound")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        debug_buttons: val
            .get("debugButtons")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

fn click_m365_send_button_js() -> String {
    let editor_json = serde_json::to_string(M365_EDITOR).unwrap_or_else(|_| "\"\"".to_string());
    let send_json = serde_json::to_string(M365_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const isEnabled = (el) => !el.disabled && el.getAttribute('aria-disabled') !== 'true';
            const fireClick = (el) => {{
                try {{ el.scrollIntoView({{ block: 'nearest', inline: 'nearest', behavior: 'instant' }}); }} catch {{}}
                try {{ el.focus(); }} catch {{}}
                const r = el.getBoundingClientRect();
                const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                try {{ el.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
                el.dispatchEvent(new MouseEvent('mousedown', opts));
                try {{ el.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
                el.dispatchEvent(new MouseEvent('mouseup', opts));
                if (typeof el.click === 'function') el.click();
                else el.dispatchEvent(new MouseEvent('click', opts));
            }};
            const direct = Array.from(document.querySelectorAll({send_json})).find((el) => isVis(el) && isEnabled(el));
            if (direct) {{
                fireClick(direct);
                return 'direct';
            }}
            const editor = Array.from(document.querySelectorAll({editor_json})).find(isVis) || null;
            if (editor) {{
                const excludeRe = /\b(add|attach|upload|plus|dictat|mic|voice|micro|stop|mode|auto|quick|think)\b|thêm|đính\s*kèm|giọng\s*nói|dừng/i;
                let cur = editor.parentElement;
                let bestBtn = null;
                let bestScore = -1;
                for (let d = 0; d < 6 && cur; d += 1) {{
                    const cr = cur.getBoundingClientRect();
                    if (cr.height >= 40 && cr.height <= 420) {{
                        const btns = Array.from(cur.querySelectorAll('button')).filter((el) => isVis(el) && isEnabled(el));
                        for (const b of btns) {{
                            const meta = `${{b.getAttribute('aria-label') || ''}} ${{b.getAttribute('title') || ''}} ${{b.textContent || ''}}`.trim();
                            if (excludeRe.test(meta)) continue;
                            const br = b.getBoundingClientRect();
                            const submitBonus = b.getAttribute('type') === 'submit' ? 10000 : 0;
                            const score = submitBonus + br.right;
                            if (score > bestScore) {{
                                bestScore = score;
                                bestBtn = b;
                            }}
                        }}
                    }}
                    cur = cur.parentElement;
                }}
                if (bestBtn) {{
                    fireClick(bestBtn);
                    return 'heuristic';
                }}
            }}
            return 'not_found';
        }})()"#
    )
}

async fn submit_m365_prompt_verified(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    baseline_count: usize,
) -> Result<(), HubError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let editor_json = serde_json::to_string(M365_EDITOR).unwrap_or_else(|_| "\"\"".to_string());
    let send_click_js = click_m365_send_button_js();
    let mut click_attempted = false;
    let mut attempt = 0u32;
    let mut last_state = M365SubmitState::default();

    while Instant::now() < deadline {
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt M365 Copilot đã bị đóng khi gửi tin nhắn.".to_string(),
            ));
        }
        let state = read_m365_submit_state(session).await;
        if is_m365_submit_confirmed(
            click_attempted,
            state.editor_len,
            state.stop_visible,
            state.msg_count,
            baseline_count,
        ) {
            return Ok(());
        }
        last_state = state;

        if !click_attempted && last_state.stop_visible {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }

        if attempt == 0 {
            if last_state.send_found {
                if driver
                    .click_selector(session, M365_SEND_BUTTON, Duration::from_secs(2))
                    .await
                    .is_err()
                {
                    let _ = session
                        .eval_value(&send_click_js, Duration::from_secs(2))
                        .await;
                }
            } else {
                let _ = session
                    .eval_value(&send_click_js, Duration::from_secs(2))
                    .await;
            }
            click_attempted = true;
        } else if attempt % 2 == 1 {
            let _ = session
                .eval_value(&send_click_js, Duration::from_secs(2))
                .await;
            click_attempted = true;
        } else {
            let focus_js = format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const ed = Array.from(document.querySelectorAll({editor_json})).find(isVis);
                    if (ed && typeof ed.focus === 'function') ed.focus();
                    return Boolean(ed);
                }})()"#
            );
            let _ = session.eval_value(&focus_js, Duration::from_secs(1)).await;
            let _ = session
                .dispatch_key_event(
                    "keyDown",
                    "Enter",
                    "Enter",
                    Some(13),
                    Some("\r"),
                    Duration::from_secs(1),
                )
                .await;
            let _ = session
                .dispatch_key_event(
                    "keyUp",
                    "Enter",
                    "Enter",
                    Some(13),
                    None,
                    Duration::from_secs(1),
                )
                .await;
            click_attempted = true;
        }

        attempt = attempt.saturating_add(1);
        tokio::time::sleep(Duration::from_millis(280)).await;
    }

    Err(HubError::Upstream(format!(
        "Không thể xác nhận đã gửi prompt trên M365 Copilot sau 10s (editorLen={}, stopVisible={}, sendFound={}, buttons=[{}])",
        last_state.editor_len,
        last_state.stop_visible,
        last_state.send_found,
        last_state.debug_buttons
    )))
}

/// Chọn chế độ (`Tự động` / `Phản hồi nhanh` / `Tư duy sâu`) trên M365 Copilot (chuẩn Fluent UI v9, hỗ trợ menu 1 cấp & submenu 2 cấp EN/VI).
pub async fn select_m365_mode(session: &CdpPageSession, mode: M365CapabilityMode) -> bool {
    let switcher_json =
        serde_json::to_string(M365_MODE_SWITCHER).unwrap_or_else(|_| "\"\"".to_string());
    let (target_key, target_testid, target_icon_testid) = match mode {
        M365CapabilityMode::Auto => ("auto", "gptSubMenuModelTrigger-Magic", "checkmark-Magic"),
        M365CapabilityMode::QuickResponse => {
            ("quick", "gptSubMenuModelTrigger-Chat", "checkmark-Chat")
        }
        M365CapabilityMode::ThinkDeeper => (
            "think",
            "gptSubMenuModelTrigger-Reasoning",
            "checkmark-Reasoning",
        ),
    };

    let check_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const findSwitcher = () => {{
                const direct = Array.from(document.querySelectorAll({switcher_json})).find(isVis);
                if (direct) return direct;
                return Array.from(document.querySelectorAll('button[aria-haspopup="menu"], div[aria-haspopup="menu"]'))
                    .find((el) => isVis(el) && /(?:tự\s*động|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|\bauto\b|quick\s*response|think\s*deeper)/i.test(el.innerText || el.textContent || '')) || null;
            }};
            const sw = findSwitcher();
            if (!sw) return {{ found: false, already: false }};
            const txt = ((sw.innerText || sw.textContent || '') + ' ' + (sw.getAttribute('aria-label') || '')).toLowerCase();
            const key = '{target_key}';
            const already = key === 'auto'
                ? /(?:tự\s*động|\bauto\b)/i.test(txt)
                : key === 'quick'
                    ? /(?:phản\s*hồi\s*nhanh|quick\s*response|\bquick\b)/i.test(txt)
                    : /(?:tư\s*duy\s*sâu|think\s*deeper|\bthink\b|reasoning)/i.test(txt);
            return {{ found: true, already }};
        }})()"#
    );
    let state: serde_json::Value = session
        .eval_read_state(&check_js)
        .await
        .unwrap_or(serde_json::Value::Null);
    if !state
        .get("found")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return false;
    }
    if state
        .get("already")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }

    // Mở menu switcher bằng chuỗi sự kiện Fluent UI v9.
    let open_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const sw = Array.from(document.querySelectorAll({switcher_json})).find(isVis)
                || Array.from(document.querySelectorAll('button[aria-haspopup="menu"], div[aria-haspopup="menu"]'))
                    .find((el) => isVis(el) && /(?:tự\s*động|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|\bauto\b|quick\s*response|think\s*deeper)/i.test(el.innerText || el.textContent || ''));
            if (!sw) return false;
            try {{ sw.focus(); }} catch {{}}
            const r = sw.getBoundingClientRect();
            const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
            try {{ sw.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
            sw.dispatchEvent(new MouseEvent('mousedown', opts));
            try {{ sw.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
            sw.dispatchEvent(new MouseEvent('mouseup', opts));
            if (typeof sw.click === 'function') sw.click();
            else sw.dispatchEvent(new MouseEvent('click', opts));
            return true;
        }})()"#
    );
    let menu_visible_js = r#"(() => {
        const isVis = (el) => {
            if (!el || !el.isConnected) return false;
            const r = el.getBoundingClientRect();
            const st = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
        };
        return Array.from(document.querySelectorAll('[role="menu"], .fui-MenuPopover, .fui-MenuList')).some(isVis);
    })()"#;

    let opened: bool = session
        .eval_value(&open_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return false;
    }

    let menu_deadline = Instant::now() + Duration::from_millis(2_000);
    let mut retried_open = false;
    let mut menu_open = false;
    let driver = HumanInteractionDriver::new(HumanInteractionProfileName::Balanced);
    let open_start = Instant::now();
    while Instant::now() < menu_deadline {
        menu_open = session
            .eval_value(menu_visible_js, Duration::from_secs(1))
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if menu_open {
            break;
        }
        if !retried_open && open_start.elapsed() >= Duration::from_millis(500) {
            retried_open = true;
            let _ = driver
                .click_selector(session, M365_MODE_SWITCHER, Duration::from_secs(1))
                .await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !menu_open {
        return false;
    }

    let try_click_item_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const triggerClick = (el) => {{
                try {{ el.focus(); }} catch {{}}
                const r = el.getBoundingClientRect();
                const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                try {{ el.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
                el.dispatchEvent(new MouseEvent('mousedown', opts));
                try {{ el.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
                el.dispatchEvent(new MouseEvent('mouseup', opts));
                if (typeof el.click === 'function') el.click();
                else el.dispatchEvent(new MouseEvent('click', opts));
            }};
            const menus = Array.from(document.querySelectorAll('[role="menu"], .fui-MenuPopover, .fui-MenuList')).filter(isVis);
            const testIdSel = '[data-testid="{target_testid}"], [id*="{target_testid}"]';
            const iconSel = 'svg[data-testid="{target_icon_testid}"]';
            const matchRe = '{target_key}' === 'auto'
                ? /(?:tự\s*động|\bauto\b)/i
                : '{target_key}' === 'quick'
                    ? /(?:phản\s*hồi\s*nhanh|quick\s*response|\bquick\b)/i
                    : /(?:tư\s*duy\s*sâu|think\s*deeper|\bthink\b|reasoning)/i;
            const selectLeaf = (el) => {{
                if (el.getAttribute('aria-checked') === 'true') return 'already';
                triggerClick(el);
                return 'clicked';
            }};
            // Quét từ popover sâu nhất -> ngoài cùng theo 3 tầng: data-testid, svg icon testid, text EN/VI.
            for (let i = menus.length - 1; i >= 0; i -= 1) {{
                const m = menus[i];
                const byId = Array.from(m.querySelectorAll(testIdSel)).find((el) => isVis(el) && el.getAttribute('aria-haspopup') !== 'menu');
                if (byId) return selectLeaf(byId);
                const icon = Array.from(m.querySelectorAll(iconSel)).find(isVis);
                if (icon) {{
                    const owner = icon.closest('.fui-MenuItem, [role="menuitem"], [role="menuitemradio"]');
                    if (owner && isVis(owner) && owner.getAttribute('aria-haspopup') !== 'menu') {{
                        return selectLeaf(owner);
                    }}
                }}
                const items = Array.from(m.querySelectorAll('[role="menuitemradio"], [role="menuitem"], .fui-MenuItem')).filter(isVis);
                const hit = items.find((el) => el.getAttribute('aria-haspopup') !== 'menu' && matchRe.test(el.innerText || el.textContent || ''));
                if (hit) return selectLeaf(hit);
            }}
            // Chưa thấy leaf item -> thử mở submenu cấp 2 (dòng cha có aria-haspopup="menu" hoặc icon mũi tên).
            for (const m of menus) {{
                const items = Array.from(m.querySelectorAll('[role="menuitem"], .fui-MenuItem')).filter(isVis);
                const parent = items.find((el) => {{
                    const isSub = el.getAttribute('aria-haspopup') === 'menu' || Boolean(el.querySelector('[class*="submenu" i], svg'));
                    return isSub && /(?:tự\s*động|\bauto\b|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|quick|think)/i.test(el.innerText || el.textContent || '');
                }});
                if (parent) {{
                    try {{ parent.focus(); }} catch {{}}
                    const r = parent.getBoundingClientRect();
                    const opts = {{ bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                    for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove']) {{
                        try {{ parent.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
                    }}
                    triggerClick(parent);
                    try {{ parent.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'ArrowRight', code: 'ArrowRight', bubbles: true, cancelable: true }})); }} catch {{}}
                    return 'opened_sub';
                }}
            }}
            return 'not_found';
        }})()"#
    );

    let first_res = session
        .eval_value(&try_click_item_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let clicked = match first_res.as_str() {
        "clicked" | "already" => true,
        "opened_sub" => {
            let sub_deadline = Instant::now() + Duration::from_millis(1_200);
            let mut found = false;
            while Instant::now() < sub_deadline {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let res = session
                    .eval_value(&try_click_item_js, Duration::from_secs(2))
                    .await
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
                    .unwrap_or_default();
                if matches!(res.as_str(), "clicked" | "already") {
                    found = true;
                    break;
                }
            }
            found
        }
        _ => false,
    };

    if clicked {
        let verify_deadline = Instant::now() + Duration::from_millis(1_200);
        while Instant::now() < verify_deadline {
            let cur_state: serde_json::Value = session
                .eval_read_state(&check_js)
                .await
                .unwrap_or(serde_json::Value::Null);
            if cur_state
                .get("already")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                break;
            }
            let still_open = session
                .eval_value(menu_visible_js, Duration::from_secs(1))
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !still_open {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    let still_open = session
        .eval_value(menu_visible_js, Duration::from_secs(1))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if still_open {
        let _ = session
            .dispatch_key_event(
                "keyDown",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_millis(300),
            )
            .await;
        let _ = session
            .dispatch_key_event(
                "keyUp",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_millis(300),
            )
            .await;
    }
    clicked
}

/// Đính kèm file in-memory qua menu `+` trên M365 Copilot (tự mở plus-menu và chỉ tìm trong popover đang visible).
pub async fn attach_files_via_plus_menu(
    session: &CdpPageSession,
    files: &[InMemoryFile],
) -> Result<(), HubError> {
    if files.is_empty() {
        return Ok(());
    }
    let input_json = serde_json::to_string(M365_FILE_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let has_input: bool = session
        .eval_read_state(&format!(
            "(() => Boolean(document.querySelector({input_json})))()"
        ))
        .await
        .unwrap_or(false);
    if !has_input {
        let plus_json =
            serde_json::to_string(M365_ATTACH_PLUS_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let clicked_plus: bool = session
            .eval_value(
                &format!(
                    "(() => {{ const b = Array.from(document.querySelectorAll({plus_json})).find(el => {{ const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }}); if (!b) return false; b.click(); return true; }})()"
                ),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if clicked_plus {
            tokio::time::sleep(Duration::from_millis(220)).await;
            let item_json = serde_json::to_string(M365_UPLOAD_FROM_DEVICE_ITEM)
                .unwrap_or_else(|_| "\"\"".to_string());
            let hit_item: bool = session
                .eval_value(
                    &format!(
                        r#"(() => {{
                            const isVis = (el) => {{
                                if (!el || !el.isConnected) return false;
                                const r = el.getBoundingClientRect();
                                const st = getComputedStyle(el);
                                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                            }};
                            const menus = Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], .fui-MenuPopover')).filter(isVis);
                            for (const m of menus) {{
                                const hit = Array.from(m.querySelectorAll({item_json})).find(el => isVis(el) && /upload from this device|upload file|tải lên từ thiết bị|tải tệp lên/i.test(el.innerText || el.textContent || ''));
                                if (hit) {{
                                    hit.click();
                                    return true;
                                }}
                            }}
                            return false;
                        }})()"#
                    ),
                    Duration::from_secs(2),
                )
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !hit_item {
                let _ = session
                    .dispatch_key_event(
                        "keyDown",
                        "Escape",
                        "Escape",
                        Some(27),
                        None,
                        Duration::from_millis(300),
                    )
                    .await;
                let _ = session
                    .dispatch_key_event(
                        "keyUp",
                        "Escape",
                        "Escape",
                        Some(27),
                        None,
                        Duration::from_millis(300),
                    )
                    .await;
            }
        }
    }
    let _ = attach_in_memory_files(
        session,
        M365_FILE_INPUT,
        files,
        FileAttachMode::DataTransfer,
        Duration::from_secs(10),
    )
    .await?;
    Ok(())
}

pub fn is_m365_login_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("login.microsoftonline.com")
        || lower.contains("login.live.com")
        || lower.contains("/oauth2/")
}

/// Phát hiện thông báo hết hạn mức ngày/giới hạn hội thoại M365 Copilot (bỏ qua nếu > 400 ký tự hoặc chứa thẻ giao thức).
pub fn detect_m365_message_quota_error(raw_text: &str) -> Option<String> {
    let normalized = raw_text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty()
        || normalized.len() > 400
        || hub_core::has_protocol_envelope_marker(&normalized)
    {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    let markers = [
        "you've used your daily",
        "you’ve used your daily",
        "you've reached your daily",
        "you’ve reached your daily",
        "daily chat limit",
        "conversation limit has been reached",
        "reached the conversation limit",
        "bạn đã dùng hết giới hạn",
        "bạn đã đạt giới hạn",
    ];
    markers
        .iter()
        .any(|m| lower.contains(m))
        .then_some(normalized)
}

pub fn strip_copilot_leading_prefix(raw: &str) -> String {
    let trimmed = raw.trim_start();
    for prefix in ["Copilot said:", "copilot said:", "Copilot:", "copilot:"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim_start().to_string();
        }
    }
    raw.to_string()
}

async fn wait_for_selector(
    session: &CdpPageSession,
    selector: &str,
    timeout: Duration,
    label: &str,
) -> Result<(), HubError> {
    let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + timeout;
    loop {
        let found: bool = session
            .eval_read_state(&format!(
                "(() => Array.from(document.querySelectorAll({sel_json})).some(el => {{ if (!el || !el.isConnected) return false; const r = el.getBoundingClientRect(); const st = getComputedStyle(el); return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0'; }}))()"
            ))
            .await
            .unwrap_or(false);
        if found {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!("Không tìm thấy {label}"),
            });
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

#[derive(Debug, Clone)]
pub struct M365AdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub custom_base_url: Option<String>,
}

impl Default for M365AdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 150_000,
            hard_timeout_ms: 360_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            custom_base_url: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct M365CopilotAdapter {
    config: M365AdapterConfig,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
}

impl std::fmt::Debug for M365CopilotAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("M365CopilotAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl M365CopilotAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: M365AdapterConfig) -> Self {
        Self {
            config,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(M365_ORIGIN)
            .trim_end_matches('/')
    }

    async fn get_or_connect_session(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<(CdpPageSession, u64), HubError> {
        {
            let mut map = self.sessions.lock().await;
            map.retain(|_, s| !s.is_closed());
            if let Some(cached) = map.get(&surface.cdp_ws_url) {
                return Ok((cached.clone(), 0));
            }
        }
        let t0 = Instant::now();
        let session =
            CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default()).await?;
        session.enable_domains(true, true, true, true).await?;
        let _ = block_downloads(&session, Duration::from_secs(2)).await;
        let connect_ms = t0.elapsed().as_millis() as u64;
        let mut map = self.sessions.lock().await;
        map.insert(surface.cdp_ws_url.clone(), session.clone());
        Ok((session, connect_ms))
    }
}

const M365_SURFACE_CONV_PREFIX: &str = "m365_surface_";

#[async_trait]
impl WebTextTurnProvider for M365CopilotAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::M365Copilot
    }

    fn origin_url(&self) -> &'static str {
        M365_ORIGIN
    }

    fn supports_document_attachments(&self) -> bool {
        true
    }

    async fn run_text_turn(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
    ) -> Result<WebTextTurnOutput, HubError> {
        self.run_text_turn_with_sink(surface, input, None).await
    }

    async fn run_text_turn_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
        phase_sink: Option<Arc<dyn TurnPhaseSink>>,
    ) -> Result<WebTextTurnOutput, HubError> {
        let notify_phase = |phase: TurnExecutionPhase| {
            if let Some(sink) = &phase_sink {
                sink.on_phase(phase);
            }
        };
        let expected_surface_cid = format!("{M365_SURFACE_CONV_PREFIX}{}", surface.surface_id);
        if let Some(expected) = input
            .existing_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(prev_sid) = expected.strip_prefix(M365_SURFACE_CONV_PREFIX) {
                if prev_sid != surface.surface_id {
                    return Err(HubError::ConversationNotFound {
                        provider: ProviderId::M365Copilot,
                        conversation_id: expected.to_string(),
                        message: "Cửa sổ M365 Copilot cũ đã thay đổi; mở phiên mới kèm ngữ cảnh."
                            .to_string(),
                    });
                }
            }
        }
        let turn_start = Instant::now();
        let (session, cdp_connect_ms) = self.get_or_connect_session(surface).await?;
        notify_phase(TurnExecutionPhase::Navigating);
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_m365_login_url(&cur_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::M365Copilot,
                profile_id: surface.profile_id.clone(),
                message: "Phiên M365 Copilot chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        let chat_url = self
            .config
            .custom_base_url
            .as_deref()
            .map(|b| format!("{}/chat", b.trim_end_matches('/')))
            .unwrap_or_else(|| M365_CHAT_URL.to_string());
        if input.force_reload_conversation
            || !cur_url.starts_with(self.base_url())
            || !cur_url.to_ascii_lowercase().contains("/chat")
        {
            session.navigate(&chat_url, Duration::from_secs(25)).await?;
            let after_nav_url: String = session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if is_m365_login_url(&after_nav_url) {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::M365Copilot,
                    profile_id: surface.profile_id.clone(),
                    message: "Phiên M365 Copilot chưa đăng nhập hoặc đã hết hạn.".to_string(),
                });
            }
        }
        wait_for_selector(
            &session,
            M365_EDITOR,
            Duration::from_secs(15),
            "khung nhập M365 Copilot",
        )
        .await?;

        let content_json =
            serde_json::to_string(M365_COPILOT_CONTENT).unwrap_or_else(|_| "\"\"".to_string());
        let m365_dom_helpers = format!(
            r#"const __codexM365AnalyzeDom = () => {{
                const msgs = Array.from(document.querySelectorAll({content_json}));
                const textOf = (el) => {{
                    const inner = String(el.innerText || '').trim();
                    const text = String(el.textContent || '').trim();
                    return text.length > inner.length ? text : inner;
                }};
                const nonEmpty = msgs.filter((m) => textOf(m).length > 0);
                const last = nonEmpty.length > 0
                    ? nonEmpty[nonEmpty.length - 1]
                    : (msgs.length > 0 ? msgs[msgs.length - 1] : null);
                if (!last) {{
                    return {{ count: msgs.length, nonEmptyCount: nonEmpty.length, last: null, lastTurnId: '', lastTextSig: '', txt: '', len: 0 }};
                }}
                const holder = last.closest('[data-testid], [data-message-id], article');
                const lastTurnId = holder
                    ? String(holder.getAttribute('data-message-id') || holder.getAttribute('data-testid') || holder.id || '').trim()
                    : '';
                const txt = textOf(last);
                const lastTextSig = txt.length > 0 ? `${{txt.length}}:${{txt.slice(0, 64)}}:${{txt.slice(-64)}}` : '';
                return {{ count: msgs.length, nonEmptyCount: nonEmpty.length, last, lastTurnId, lastTextSig, txt, len: txt.length }};
            }};"#
        );
        async fn read_m365_baseline(session: &CdpPageSession, helpers: &str) -> DomTurnBaseline {
            let js = format!(
                r#"(() => {{ {helpers} const a = __codexM365AnalyzeDom(); return {{ count: a.count, nonEmptyCount: a.nonEmptyCount, lastTurnId: a.lastTurnId, lastTextSig: a.lastTextSig }}; }})()"#
            );
            let val = session
                .eval_value(&js, Duration::from_secs(3))
                .await
                .unwrap_or(serde_json::Value::Null);
            DomTurnBaseline {
                assistant_count: val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                non_empty_assistant_count: val
                    .get("nonEmptyCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize,
                assistant_turn_count: 0,
                user_count: 0,
                last_assistant_message_id: String::new(),
                last_turn_id: val
                    .get("lastTurnId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                last_assistant_text_sig: val
                    .get("lastTextSig")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            }
        }
        let mut baseline = read_m365_baseline(&session, &m365_dom_helpers).await;
        let mut baseline_count = baseline.assistant_count;

        if input.existing_conversation_id.is_none() && baseline_count > 0 {
            // Cửa sổ WebView đang đứng sẵn ở đoạn chat cũ -> điều hướng lại `/chat` để bắt đầu cuộc trò chuyện sạch.
            session.navigate(&chat_url, Duration::from_secs(25)).await?;
            wait_for_selector(
                &session,
                M365_EDITOR,
                Duration::from_secs(15),
                "khung nhập M365 Copilot",
            )
            .await?;
            baseline = read_m365_baseline(&session, &m365_dom_helpers).await;
            baseline_count = baseline.assistant_count;
        } else if let Some(expected) = input
            .existing_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if baseline_count == 0 {
                return Err(HubError::ConversationNotFound {
                    provider: ProviderId::M365Copilot,
                    conversation_id: expected.to_string(),
                    message: "Trang M365 Copilot đã tải lại trắng mất lịch sử DOM; mở phiên mới kèm ngữ cảnh.".to_string(),
                });
            }
        }

        let target_mode = resolve_m365_mode(&input.model_slug, input.reasoning_effort.as_deref());
        let _ = select_m365_mode(&session, target_mode).await;

        let mut prompt_to_send = input.prompt.clone();
        notify_phase(TurnExecutionPhase::Submitting);
        let mut non_image_docs_attached = 0usize;
        if !input.documents.is_empty() {
            let files: Vec<InMemoryFile> = input.documents.iter().map(InMemoryFile::from).collect();
            if attach_files_via_plus_menu(&session, &files).await.is_ok() {
                non_image_docs_attached = hub_protocol::count_non_image_documents(&input.documents);
            } else if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                prompt_to_send = fallback;
            }
        }

        const M365_LONG_PROMPT_ATTACH_THRESHOLD_CHARS: usize = 24_000;
        const M365_MAX_DOCUMENT_ATTACHMENTS: usize = 2;
        let prompt_chars = prompt_to_send.chars().count();
        if prompt_chars > M365_LONG_PROMPT_ATTACH_THRESHOLD_CHARS
            && non_image_docs_attached < M365_MAX_DOCUMENT_ATTACHMENTS
        {
            let pkg = hub_protocol::build_long_prompt_attachment(&prompt_to_send);
            let files = [InMemoryFile::from(&pkg.document)];
            if attach_files_via_plus_menu(&session, &files).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(400)).await;
                tracing::info!(
                    profile_id = %surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    kind = ?pkg.kind,
                    "Đã đóng gói prompt dài M365 thành tệp đính kèm"
                );
                prompt_to_send = pkg.short_prompt;
            } else {
                tracing::warn!(
                    profile_id = %surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    "Không đính kèm được tệp prompt dài trên M365; tiếp tục thử chèn trực tiếp"
                );
            }
        }

        wait_for_selector(
            &session,
            M365_EDITOR,
            Duration::from_secs(6),
            "khung nhập M365 Copilot",
        )
        .await?;
        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        let first_insert = driver
            .insert_text(
                &session,
                M365_EDITOR,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await;
        if let Err(err) = first_insert {
            let is_detached = err.to_string().contains("found=false");
            if is_detached {
                wait_for_selector(
                    &session,
                    M365_EDITOR,
                    Duration::from_secs(5),
                    "khung nhập M365 Copilot",
                )
                .await?;
                driver
                    .insert_text(
                        &session,
                        M365_EDITOR,
                        &prompt_to_send,
                        InsertTextOptions::default(),
                        Duration::from_secs(10),
                    )
                    .await?;
            } else {
                return Err(err);
            }
        }

        submit_m365_prompt_verified(&session, &driver, baseline_count).await?;
        let time_to_submit_ms = turn_start.elapsed().as_millis() as u64;
        notify_phase(TurnExecutionPhase::Generating);

        let stop_json =
            serde_json::to_string(M365_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let poll_config = DomPollConfig::new(
            "M365 Copilot",
            surface.profile_id.clone(),
            turn_start,
            Duration::from_millis(self.config.hard_timeout_ms),
            Duration::from_millis(self.config.idle_timeout_ms),
        );
        let raw_html = poll_dom_response(&session, poll_config, |hints| {
            let helpers = m365_dom_helpers.as_str();
            let stop_json = stop_json.as_str();
            let session = &session;
            let baseline = &baseline;
            let profile_id = surface.profile_id.as_str();
            async move {
                let should_scroll =
                    hints.last_len == 0 || hints.last_was_generating || hints.last_len_changed;
                let poll_js = format!(
                    r#"(() => {{
                        {helpers}
                        const isVis = (el) => {{
                            if (!el || !el.isConnected) return false;
                            const r = el.getBoundingClientRect();
                            const st = getComputedStyle(el);
                            return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                        }};
                        const a = __codexM365AnalyzeDom();
                        const generating = Array.from(document.querySelectorAll({stop_json})).some(isVis);
                        if (!a.last) {{
                            return {{ count: a.count, nonEmptyCount: a.nonEmptyCount, lastTurnId: '', lastTextSig: '', generating, html: '', txt: '', len: 0 }};
                        }}
                        if ({should_scroll}) {{
                            {JS_SCROLL_ELEMENT_TO_BOTTOM}
                            __codexScrollToBottom(a.last);
                        }}
                        return {{
                            count: a.count,
                            nonEmptyCount: a.nonEmptyCount,
                            lastTurnId: a.lastTurnId,
                            lastTextSig: a.lastTextSig,
                            generating,
                            html: a.last.innerHTML || '',
                            txt: a.txt,
                            len: a.len
                        }};
                    }})()"#
                );
                let val = match eval_poll_json_object(
                    session,
                    &poll_js,
                    Duration::from_secs(5),
                    "M365 Copilot",
                )
                .await
                {
                    Ok(v) => v,
                    Err(EvalPollError::Closed(err)) => {
                        return DomPollProbeOutcome::FatalError(err);
                    }
                    Err(EvalPollError::Transient(err)) => {
                        return DomPollProbeOutcome::TransientError(err);
                    }
                };
                let txt = val.get("txt").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(quota_msg) = detect_m365_message_quota_error(txt) {
                    return DomPollProbeOutcome::FatalError(HubError::QuotaExhausted {
                        provider: ProviderId::M365Copilot,
                        profile_id: profile_id.to_string(),
                        reset_at: None,
                        message: quota_msg,
                    });
                }
                let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let non_empty_count = val
                    .get("nonEmptyCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let last_turn_id = val.get("lastTurnId").and_then(|v| v.as_str()).unwrap_or("");
                let last_text_sig = val
                    .get("lastTextSig")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let generating = val
                    .get("generating")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let html = val
                    .get("html")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let is_new = is_new_assistant_response(
                    &DomTurnProgress {
                        count,
                        non_empty_count,
                        turn_count: 0,
                        user_count: 0,
                        last_msg_id: "",
                        last_turn_id,
                        last_text_sig,
                    },
                    baseline,
                );
                let diag = format!(
                    "count={count}/{}, nonEmpty={non_empty_count}/{}, isNew={is_new}, len={len}, lastLen={}, gen={generating}",
                    baseline.assistant_count,
                    baseline.non_empty_assistant_count,
                    hints.last_len,
                );
                DomPollProbeOutcome::Sample(DomPollStep {
                    is_new,
                    generating,
                    text_len: len,
                    extra_activity_metric: 0,
                    has_copy_action: false,
                    can_finalize: true,
                    required_stable_cycles: 3,
                    payload: html,
                    diag,
                })
            }
        })
        .await?;

        let cleaned = strip_copilot_leading_prefix(&html_to_clean_markdown(&raw_html));
        notify_phase(TurnExecutionPhase::Extracting);
        Ok(WebTextTurnOutput {
            raw_response: cleaned,
            conversation_id: Some(expected_surface_cid),
            extraction_source: "dom-markdown".to_string(),
            elapsed_ms: turn_start.elapsed().as_millis() as u64,
            timing: TurnTimingBreakdown {
                cdp_connect_ms,
                model_select_ms: 0,
                time_to_submit_ms,
            },
        })
    }
}

#[async_trait]
impl ModelDiscoveryProvider for M365CopilotAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let (session, _connect_ms) = self.get_or_connect_session(surface).await?;
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_m365_login_url(&cur_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::M365Copilot,
                profile_id: surface.profile_id.clone(),
                message: "Phiên M365 Copilot chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        if !cur_url.starts_with(self.base_url()) || !cur_url.to_ascii_lowercase().contains("/chat")
        {
            let chat_url = self
                .config
                .custom_base_url
                .as_deref()
                .map(|b| format!("{}/chat", b.trim_end_matches('/')))
                .unwrap_or_else(|| M365_CHAT_URL.to_string());
            session.navigate(&chat_url, Duration::from_secs(25)).await?;
            let after_nav_url: String = session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if is_m365_login_url(&after_nav_url) {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::M365Copilot,
                    profile_id: surface.profile_id.clone(),
                    message: "Phiên M365 Copilot chưa đăng nhập hoặc đã hết hạn.".to_string(),
                });
            }
        }
        Ok(vec![DiscoveredModel {
            provider: ProviderId::M365Copilot,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "M365 Copilot - Auto".to_string(),
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            priority: 0,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_m365_quota_errors_and_avoids_false_positives() {
        assert!(detect_m365_message_quota_error("You've used your daily chat limit.").is_some());
        assert!(
            detect_m365_message_quota_error("Bạn đã dùng hết giới hạn trò chuyện hôm nay.")
                .is_some()
        );
        assert!(
            detect_m365_message_quota_error("[[RESP]]daily chat limit docs[[/RESP]]").is_none()
        );
        assert!(is_m365_login_url(
            "https://login.microsoftonline.com/common"
        ));
    }

    #[test]
    fn strips_copilot_prefix() {
        assert_eq!(
            strip_copilot_leading_prefix("Copilot said: Xin chào!"),
            "Xin chào!"
        );
        assert_eq!(strip_copilot_leading_prefix("Hello"), "Hello");
    }

    #[test]
    fn matches_m365_upload_menu_labels_en_vi() {
        assert!(is_m365_upload_menu_label("Upload from this device"));
        assert!(is_m365_upload_menu_label("Tải lên từ thiết bị này"));
        assert!(!is_m365_upload_menu_label("Share link"));
    }

    #[test]
    fn resolves_m365_mode_and_discovers_single_auto_model() {
        assert_eq!(resolve_m365_mode("auto", None), M365CapabilityMode::Auto);
        assert_eq!(
            resolve_m365_mode("m365-copilot/auto", Some("low")),
            M365CapabilityMode::QuickResponse
        );
        assert_eq!(
            resolve_m365_mode("m365-copilot/auto", Some("high")),
            M365CapabilityMode::ThinkDeeper
        );
        assert_eq!(
            resolve_m365_mode("m365-copilot/think-deeper", None),
            M365CapabilityMode::ThinkDeeper
        );
    }

    #[test]
    fn confirms_m365_submit_only_after_attempt_and_signal() {
        assert!(!is_m365_submit_confirmed(false, 0, true, 2, 1));
        assert!(!is_m365_submit_confirmed(true, 10, false, 1, 1));
        assert!(is_m365_submit_confirmed(true, 0, false, 1, 1));
        assert!(is_m365_submit_confirmed(true, 10, true, 1, 1));
        assert!(is_m365_submit_confirmed(true, 10, false, 2, 1));
    }

    #[test]
    fn m365_send_and_mode_selectors_cover_en_vi_and_new_ui() {
        assert!(M365_SEND_BUTTON.contains("Send"));
        assert!(M365_SEND_BUTTON.contains("Submit"));
        assert!(M365_SEND_BUTTON.contains("Gửi"));
        assert!(M365_SEND_BUTTON.contains(":not([aria-label*=\"Stop\" i])"));
        assert!(M365_SEND_BUTTON.contains(":not([aria-label*=\"Dừng\" i])"));
        assert!(M365_COPILOT_CONTENT.contains(".fai-CopilotMessage__content"));
        assert!(M365_COPILOT_CONTENT.contains("[data-testid=\"markdown-reply\"]"));
    }
}
