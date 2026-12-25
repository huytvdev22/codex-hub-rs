//! Adapter Claude Web (`claude.ai`): streaming observer, copy salvage, model selector,
//! usage-limit banner và phát hiện Cloudflare challenge (không bypass).

pub mod model_discovery;
pub mod selectors;

pub use model_discovery::{
    build_claude_discovered_models, normalize_claude_model_slug, parse_claude_trigger_model_label,
    RawClaudeDomModelItem,
};

use async_trait::async_trait;
use hub_cdp::{
    attach_in_memory_files, block_downloads, clear_salvaged_clipboard, install_clipboard_salvage,
    poll_salvaged_clipboard, CdpPageSession, CdpSessionConfig, FileAttachMode,
    HumanInteractionDriver, HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
    JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider,
    ProfileUsageSnapshot, ProviderId, TurnExecutionPhase, TurnPhaseSink, TurnTimingBreakdown,
    UsageLimitProvider, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use hub_protocol::html_to_clean_markdown;
use selectors::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const CLAUDE_ORIGIN: &str = "https://claude.ai";
pub const CLAUDE_DEFAULT_AUTO_MODEL: &str = "claude/auto";

#[derive(Debug, Clone)]
pub struct ClaudeAdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub custom_base_url: Option<String>,
}

impl Default for ClaudeAdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 180_000,
            hard_timeout_ms: 360_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            custom_base_url: None,
        }
    }
}

pub fn is_claude_auth_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("claude.ai/login") || lower.contains("/login?") || lower.contains("/magic-link")
}

pub fn parse_claude_conversation_id(url: &str) -> Option<String> {
    let marker = "/chat/";
    let idx = url.find(marker)?;
    let id = url[idx + marker.len()..]
        .split(['/', '?', '#'])
        .next()?
        .trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Quyết định có cần điều hướng tab Claude để khớp chính xác hội thoại cũ/mới hay không.
pub fn should_navigate_claude_url(
    cur_url: &str,
    base_url: &str,
    existing_conversation_id: Option<&str>,
    force_reload: bool,
) -> bool {
    if force_reload {
        return true;
    }
    let base = base_url.trim_end_matches('/');
    let cur_id = parse_claude_conversation_id(cur_url);
    if let Some(expected) = existing_conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        !cur_url.starts_with(base) || cur_id.as_deref() != Some(expected)
    } else {
        !cur_url.starts_with(base) || cur_id.is_some()
    }
}

async fn wait_for_existing_conversation_hydrated(session: &CdpPageSession, timeout: Duration) {
    let msg_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + timeout;
    let mut prev_count = 0usize;
    let mut stable_cycles = 0u8;
    while Instant::now() < deadline {
        let count: usize = session
            .eval_json(
                &format!("(() => document.querySelectorAll({msg_sel_json}).length)()"),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(0);
        if count > 0 && count == prev_count {
            stable_cycles = stable_cycles.saturating_add(1);
            if stable_cycles >= 2 {
                return;
            }
        } else {
            prev_count = count;
            stable_cycles = 0;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub fn detect_claude_limit_notice(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 400 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let markers = [
        "until ",
        "message limit",
        "usage limit",
        "reached your limit",
        "limit reached",
        "rate limit",
        "hết hạn mức",
    ];
    markers
        .iter()
        .any(|m| lower.contains(m))
        .then(|| trimmed.to_string())
}

pub fn detect_claude_cloudflare_challenge(
    url: &str,
    title: &str,
    body_preview: &str,
    has_challenge_dom: bool,
) -> Option<String> {
    if has_challenge_dom {
        return Some("challenge DOM (Turnstile / Cloudflare)".to_string());
    }
    let url_l = url.to_ascii_lowercase();
    if url_l.contains("challenges.cloudflare.com") || url_l.contains("__cf_chl_") {
        return Some("Cloudflare challenge URL".to_string());
    }
    let title_l = title.to_ascii_lowercase();
    if title_l.contains("just a moment") || title_l.contains("attention required") {
        return Some(format!("title={:?}", title.trim()));
    }
    let body_l = body_preview.to_ascii_lowercase();
    for marker in [
        "verify you are human",
        "stuck looping",
        "checking if the site connection is secure",
    ] {
        if body_l.contains(marker) {
            return Some(format!("marker={marker}"));
        }
    }
    None
}

pub(crate) async fn read_claude_page_diag(
    session: &CdpPageSession,
) -> (String, String, String, bool) {
    let sel_json =
        serde_json::to_string(CLAUDE_CLOUDFLARE_CHALLENGE).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => ({{
            url: location.href || '',
            title: document.title || '',
            body: ((document.body && document.body.innerText) || '').slice(0, 400),
            hasChallengeDom: Boolean(document.querySelector({sel_json}))
        }}))()"#
    );
    let val = session
        .eval_value(&js, Duration::from_secs(2))
        .await
        .unwrap_or(serde_json::Value::Null);
    let url = val
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let body = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let has_dom = val
        .get("hasChallengeDom")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    (url, title, body, has_dom)
}

async fn wait_for_composer(
    session: &CdpPageSession,
    profile_id: &str,
    timeout: Duration,
) -> Result<(), HubError> {
    let sel_json = serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + timeout;
    let mut last_diag_check: Option<Instant> = None;
    loop {
        let found: bool = session
            .eval_read_state(&format!(
                "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }})()"
            ))
            .await
            .unwrap_or(false);
        if found {
            return Ok(());
        }
        let should_check_diag = last_diag_check
            .map(|t| t.elapsed() >= Duration::from_secs(1))
            .unwrap_or(true);
        if should_check_diag {
            last_diag_check = Some(Instant::now());
            let (url, title, body, has_dom) = read_claude_page_diag(session).await;
            if is_claude_auth_url(&url) {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::Claude,
                    profile_id: profile_id.to_string(),
                    message: "Phiên Claude chưa đăng nhập hoặc đã hết hạn.".to_string(),
                });
            }
            if let Some(reason) = detect_claude_cloudflare_challenge(&url, &title, &body, has_dom) {
                return Err(HubError::SafeguardBlocked {
                    provider: ProviderId::Claude,
                    message: format!(
                        "Claude đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
                    ),
                });
            }
        }
        if Instant::now() >= deadline {
            let (url, title, _, _) = read_claude_page_diag(session).await;
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!("Không tìm thấy khung nhập Claude (url={url}, title={title:?})"),
            });
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

pub(crate) async fn press_key(
    session: &CdpPageSession,
    key: &str,
    code: &str,
    vk: u32,
    text: Option<&str>,
) {
    let _ = session
        .dispatch_key_event("keyDown", key, code, Some(vk), text, Duration::from_secs(1))
        .await;
    let _ = session
        .dispatch_key_event("keyUp", key, code, Some(vk), None, Duration::from_secs(1))
        .await;
}

/// Kiểm tra thuần điều kiện đã gửi tin nhắn thành công trên Claude Web.
/// Bắt buộc `click_attempted == true` để tránh xác nhận giả khi prompt dài tạo Pasted Chip
/// (`composer_text_len == 0`) hoặc tab đang bận từ lượt trước.
#[allow(clippy::too_many_arguments)]
pub fn is_claude_submit_confirmed(
    click_attempted: bool,
    composer_text_len: usize,
    has_pasted_chip: bool,
    stop_visible: bool,
    streaming_visible: bool,
    assistant_count: usize,
    baseline_assistant_count: usize,
    user_count: usize,
    baseline_user_count: usize,
) -> bool {
    click_attempted
        && ((composer_text_len == 0 && !has_pasted_chip)
            || stop_visible
            || streaming_visible
            || assistant_count > baseline_assistant_count
            || user_count > baseline_user_count)
}

struct ClaudeSubmitProbe {
    composer_text_len: usize,
    has_pasted_chip: bool,
    stop_visible: bool,
    streaming_visible: bool,
    assistant_count: usize,
    user_count: usize,
    send_visible_enabled: bool,
    limit_text: String,
}

async fn read_claude_submit_state(session: &CdpPageSession) -> ClaudeSubmitProbe {
    let composer_json =
        serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let send_json =
        serde_json::to_string(CLAUDE_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let stop_json =
        serde_json::to_string(CLAUDE_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let stream_json =
        serde_json::to_string(CLAUDE_ASSISTANT_STREAMING).unwrap_or_else(|_| "\"\"".to_string());
    let assistant_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_json =
        serde_json::to_string(CLAUDE_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let chip_json =
        serde_json::to_string(CLAUDE_PASTED_CHIP).unwrap_or_else(|_| "\"\"".to_string());
    let limit_json =
        serde_json::to_string(CLAUDE_USAGE_LIMIT_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let notices_json = serde_json::to_string(CLAUDE_NOTICES).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
            }};
            const comp = Array.from(document.querySelectorAll({composer_json})).find(isVis)
                || document.querySelector({composer_json});
            const compText = comp ? (comp.innerText || comp.textContent || '').trim() : '';
            const hasPastedChip = Array.from(document.querySelectorAll({chip_json})).some(
                (el) => isVis(el) && !el.closest('[data-testid="user-message"], [data-testid="assistant-message"]')
            );
            const sendBtn = Array.from(document.querySelectorAll({send_json})).find(isVis);
            const sendEnabled = Boolean(
                sendBtn && !sendBtn.disabled && sendBtn.getAttribute('aria-disabled') !== 'true'
            );
            const stopVisible = Array.from(document.querySelectorAll({stop_json})).some(isVis);
            const streamingVisible = Boolean(document.querySelector({stream_json}));
            let limitText = '';
            const limitEl = document.querySelector({limit_json});
            if (limitEl) {{
                limitText = (limitEl.innerText || limitEl.textContent || '').trim().slice(0, 300);
            }}
            if (!limitText) {{
                const noticeTexts = Array.from(document.querySelectorAll({notices_json}))
                    .filter(isVis)
                    .map((el) => (el.innerText || el.textContent || '').trim())
                    .filter(Boolean);
                const matched = noticeTexts.find((t) => /until |limit|rate limit|hết hạn mức/i.test(t));
                limitText = (matched || noticeTexts[0] || '').slice(0, 300);
            }}
            return {{
                composerTextLen: compText.length,
                hasPastedChip,
                stopVisible,
                streamingVisible,
                assistantCount: document.querySelectorAll({assistant_json}).length,
                userCount: document.querySelectorAll({user_json}).length,
                sendVisibleEnabled: sendEnabled,
                limitText
            }};
        }})()"#
    );
    let val = session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    ClaudeSubmitProbe {
        composer_text_len: val
            .get("composerTextLen")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as usize,
        has_pasted_chip: val
            .get("hasPastedChip")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        stop_visible: val
            .get("stopVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        streaming_visible: val
            .get("streamingVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        assistant_count: val
            .get("assistantCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        user_count: val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        send_visible_enabled: val
            .get("sendVisibleEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        limit_text: val
            .get("limitText")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

async fn dismiss_claude_blocking_dialogs(session: &CdpPageSession) -> bool {
    let dialog_json =
        serde_json::to_string(CLAUDE_BLOCKING_DIALOG).unwrap_or_else(|_| "\"\"".to_string());
    let dismiss_json = serde_json::to_string(CLAUDE_BLOCKING_DIALOG_DISMISS)
        .unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
            }};
            const dismissRe = /^(?:not now|dismiss|close|maybe later|no thanks|skip|got it|để sau|không phải bây giờ|đóng|bỏ qua)$/i;
            const findDismiss = (root) => {{
                for (const btn of root.querySelectorAll({dismiss_json})) {{
                    if (isVis(btn)) return btn;
                }}
                for (const btn of root.querySelectorAll('button')) {{
                    if (!isVis(btn)) continue;
                    const label = (btn.innerText || btn.textContent || btn.getAttribute('aria-label') || '')
                        .replace(/\s+/g, ' ').trim();
                    if (dismissRe.test(label)) return btn;
                }}
                return null;
            }};
            const dialogs = Array.from(document.querySelectorAll({dialog_json})).filter(isVis);
            for (const dialog of dialogs) {{
                const btn = findDismiss(dialog);
                if (btn) {{ btn.click(); return true; }}
            }}
            const risk = document.getElementById('rate-limit-risk-reversal');
            const fallback = risk?.closest('div.p-6, div[class*="overflow-y-auto"]') || risk?.parentElement?.parentElement || null;
            if (fallback && isVis(fallback)) {{
                const btn = findDismiss(fallback);
                if (btn) {{ btn.click(); return true; }}
            }}
            return false;
        }})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

async fn submit_claude_prompt_verified(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    profile_id: &str,
    baseline_assistant_count: usize,
    baseline_user_count: usize,
) -> Result<(), HubError> {
    const OBSERVE_WINDOW: Duration = Duration::from_millis(2_500);
    let deadline = Instant::now() + Duration::from_secs(15);
    let send_json =
        serde_json::to_string(CLAUDE_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let composer_json =
        serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());

    let mut click_attempted = false;
    let mut next_stage = 0u8; // 0 = CDP click, 1 = DOM .click(), 2 = focus + Enter, 3 = chỉ quan sát
    let mut last_dispatch_at: Option<Instant> = None;
    let mut saw_pre_submit_busy = false;
    let mut tried_dismiss_when_disabled = false;

    while Instant::now() < deadline {
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt Claude đã bị đóng khi gửi tin nhắn.".to_string(),
            ));
        }
        let state = read_claude_submit_state(session).await;
        if !state.limit_text.is_empty() {
            if let Some(limit_msg) = detect_claude_limit_notice(&state.limit_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Claude,
                    profile_id: profile_id.to_string(),
                    reset_at: None,
                    message: limit_msg,
                });
            }
        }
        if is_claude_submit_confirmed(
            click_attempted,
            state.composer_text_len,
            state.has_pasted_chip,
            state.stop_visible,
            state.streaming_visible,
            state.assistant_count,
            baseline_assistant_count,
            state.user_count,
            baseline_user_count,
        ) {
            return Ok(());
        }

        if !click_attempted && (state.stop_visible || state.streaming_visible) {
            saw_pre_submit_busy = true;
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }

        if last_dispatch_at.is_some_and(|t| t.elapsed() < OBSERVE_WINDOW) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }

        if state.send_visible_enabled {
            match next_stage {
                0 => match driver
                    .click_selector(session, CLAUDE_SEND_BUTTON, Duration::from_secs(2))
                    .await
                {
                    Ok(()) => {
                        click_attempted = true;
                        last_dispatch_at = Some(Instant::now());
                        next_stage = 1;
                    }
                    Err(_) => {
                        let _ = dismiss_claude_blocking_dialogs(session).await;
                        next_stage = 1;
                        continue;
                    }
                },
                1 => {
                    let clicked = session
                        .eval_json::<bool>(
                            &format!(
                                r#"(() => {{
                                    const isVis = (el) => {{
                                        if (!el || !el.isConnected) return false;
                                        const r = el.getBoundingClientRect();
                                        const st = getComputedStyle(el);
                                        return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                                    }};
                                    const btn = Array.from(document.querySelectorAll({send_json})).find(
                                        (el) => isVis(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true'
                                    );
                                    if (!btn) return false;
                                    btn.click();
                                    return true;
                                }})()"#
                            ),
                            Duration::from_secs(2),
                        )
                        .await
                        .unwrap_or(false);
                    if clicked {
                        click_attempted = true;
                        last_dispatch_at = Some(Instant::now());
                        next_stage = 2;
                    } else {
                        let _ = dismiss_claude_blocking_dialogs(session).await;
                        next_stage = 2;
                        continue;
                    }
                }
                2 => {
                    if state.composer_text_len > 0 || state.has_pasted_chip {
                        let _ = session
                            .eval_value(
                                &format!(
                                    r#"(() => {{
                                        const isVis = (el) => {{
                                            if (!el || !el.isConnected) return false;
                                            const r = el.getBoundingClientRect();
                                            const st = getComputedStyle(el);
                                            return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                                        }};
                                        const el = Array.from(document.querySelectorAll({composer_json})).find(isVis)
                                            || document.querySelector({composer_json});
                                        if (el && typeof el.focus === 'function') el.focus();
                                        return Boolean(el);
                                    }})()"#
                                ),
                                Duration::from_secs(1),
                            )
                            .await;
                        press_key(session, "Enter", "Enter", 13, Some("\r")).await;
                        click_attempted = true;
                        last_dispatch_at = Some(Instant::now());
                    }
                    next_stage = 3;
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        } else {
            if next_stage < 2 && !tried_dismiss_when_disabled {
                tried_dismiss_when_disabled = true;
                let _ = dismiss_claude_blocking_dialogs(session).await;
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }
    }

    let final_state = read_claude_submit_state(session).await;
    if is_claude_submit_confirmed(
        click_attempted,
        final_state.composer_text_len,
        final_state.has_pasted_chip,
        final_state.stop_visible,
        final_state.streaming_visible,
        final_state.assistant_count,
        baseline_assistant_count,
        final_state.user_count,
        baseline_user_count,
    ) {
        return Ok(());
    }
    if !click_attempted && saw_pre_submit_busy {
        return Err(HubError::Upstream(
            "Claude đang bận sinh câu trả lời trước đó nên chưa thể gửi tin nhắn mới.".to_string(),
        ));
    }
    Err(HubError::Upstream(
        "Không gửi được tin nhắn trên Claude Web (composer vẫn giữ nội dung sau khi bấm gửi)."
            .to_string(),
    ))
}

/// Mức suy luận (Effort level) trên Claude Web.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeEffortLevel {
    Low,
    Medium,
    High,
    Max,
}

impl ClaudeEffortLevel {
    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" | "minimal" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "max" | "xhigh" | "extended" => Some(Self::Max),
            _ => None,
        }
    }

    pub fn keyword(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Max => "max",
        }
    }
}

/// Khớp nhãn effort theo ranh giới từ (`word-boundary`) để tránh `"higher"` khớp `"high"` hay `"slow"` khớp `"low"`.
pub fn match_effort_label_word_boundary(label: &str, target: ClaudeEffortLevel) -> bool {
    let want = target.keyword();
    label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok.eq_ignore_ascii_case(want))
}

/// Mở effort picker và chọn mức `effort` (ưu tiên `VerifiedCdpClick`, fallback click DOM).
pub async fn select_claude_effort_level(session: &CdpPageSession, effort: &str) -> bool {
    let Some(level) = ClaudeEffortLevel::from_str_lossy(effort) else {
        return false;
    };
    let trig_json =
        serde_json::to_string(CLAUDE_EFFORT_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let menu_json = serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let item_json =
        serde_json::to_string(CLAUDE_EFFORT_MENU_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let want_json = serde_json::to_string(level.keyword()).unwrap_or_else(|_| "\"\"".to_string());

    let policy = hub_cdp::VerifiedClickPolicy::default();
    let _ = hub_cdp::VerifiedCdpClick::click_selector(
        session,
        CLAUDE_EFFORT_PICKER_TRIGGER,
        None,
        &policy,
        || {
            let mj = menu_json.clone();
            async move {
                let open: bool = session
                    .eval_read_state(&format!("(() => Boolean(document.querySelector({mj})))()"))
                    .await
                    .unwrap_or(false);
                Ok(if open {
                    hub_cdp::VerifiedClickState::Satisfied
                } else {
                    hub_cdp::VerifiedClickState::Ready
                })
            }
        },
    )
    .await;

    let _ = trig_json;
    session
        .eval_value(
            &format!(
                r#"(() => {{
                    const want = {want_json};
                    const items = Array.from(document.querySelectorAll({item_json}));
                    const hit = items.find(el => {{
                        const tokens = (el.innerText || el.textContent || '').toLowerCase().split(/[^a-z0-9]+/);
                        return tokens.includes(want);
                    }});
                    if (!hit) return false;
                    hit.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(3),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

#[derive(Clone, Default)]
pub struct ClaudeAdapter {
    config: ClaudeAdapterConfig,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
}

impl std::fmt::Debug for ClaudeAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl ClaudeAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: ClaudeAdapterConfig) -> Self {
        Self {
            config,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(CLAUDE_ORIGIN)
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

    async fn check_cloudflare(
        &self,
        session: &CdpPageSession,
        _profile_id: &str,
    ) -> Result<(), HubError> {
        let (url, title, body, has_dom) = read_claude_page_diag(session).await;
        if let Some(reason) = detect_claude_cloudflare_challenge(&url, &title, &body, has_dom) {
            return Err(HubError::SafeguardBlocked {
                provider: ProviderId::Claude,
                message: format!(
                    "Claude đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
                ),
            });
        }
        Ok(())
    }
}

#[async_trait]
impl WebTextTurnProvider for ClaudeAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn origin_url(&self) -> &'static str {
        CLAUDE_ORIGIN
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
        let turn_start = Instant::now();
        let (session, cdp_connect_ms) = self.get_or_connect_session(surface).await?;
        notify_phase(TurnExecutionPhase::Navigating);
        let target_url = input
            .existing_conversation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|id| format!("{}/chat/{id}", self.base_url()))
            .unwrap_or_else(|| format!("{}/new", self.base_url()));

        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_claude_auth_url(&cur_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::Claude,
                profile_id: surface.profile_id.clone(),
                message: "Phiên Claude chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        let did_navigate = should_navigate_claude_url(
            &cur_url,
            self.base_url(),
            input.existing_conversation_id.as_deref(),
            input.force_reload_conversation,
        );
        if did_navigate {
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;
        wait_for_composer(&session, &surface.profile_id, Duration::from_secs(15)).await?;
        if did_navigate
            && input
                .existing_conversation_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        {
            wait_for_existing_conversation_hydrated(&session, Duration::from_secs(3)).await;
            if let Some(expected) = input
                .existing_conversation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let post_url: String = session
                    .eval_json("location.href", Duration::from_secs(3))
                    .await
                    .unwrap_or_default();
                if parse_claude_conversation_id(&post_url).is_none() {
                    return Err(HubError::ConversationNotFound {
                        provider: ProviderId::Claude,
                        conversation_id: expected.to_string(),
                        message: format!("Claude đã chuyển hướng khỏi đoạn chat cũ về {post_url}"),
                    });
                }
            }
        }

        let _ = install_clipboard_salvage(
            &session,
            Some(self.base_url()),
            true,
            Duration::from_secs(2),
        )
        .await;

        notify_phase(TurnExecutionPhase::SelectingModel);
        let model_select_ms = {
            let slug = input.model_slug.trim().to_ascii_lowercase();
            if slug.is_empty() || slug == "auto" {
                0
            } else {
                let t0 = Instant::now();
                let _ = model_discovery::select_claude_model_on_session(&session, &slug).await;
                t0.elapsed().as_millis() as u64
            }
        };

        if let Some(effort) = input.reasoning_effort.as_deref() {
            let _ = select_claude_effort_level(&session, effort).await;
        }

        notify_phase(TurnExecutionPhase::Submitting);
        let mut prompt_to_send = input.prompt.clone();
        if !input.documents.is_empty() {
            let files: Vec<InMemoryFile> = input.documents.iter().map(InMemoryFile::from).collect();
            let attach_res = attach_in_memory_files(
                &session,
                CLAUDE_FILE_INPUT,
                &files,
                FileAttachMode::DataTransfer,
                Duration::from_secs(10),
            )
            .await;
            if attach_res.is_err() {
                if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                    prompt_to_send = fallback;
                }
            }
        }

        let msg_sel_json =
            serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
        let user_msg_sel_json =
            serde_json::to_string(CLAUDE_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
        let baseline_count: usize = session
            .eval_json(
                &format!("(() => document.querySelectorAll({msg_sel_json}).length)()"),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(0);
        let baseline_user_count: usize = session
            .eval_json(
                &format!("(() => document.querySelectorAll({user_msg_sel_json}).length)()"),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(0);

        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        driver
            .insert_text(
                &session,
                CLAUDE_COMPOSER,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await?;

        submit_claude_prompt_verified(
            &session,
            &driver,
            &surface.profile_id,
            baseline_count,
            baseline_user_count,
        )
        .await?;
        let time_to_submit_ms = turn_start.elapsed().as_millis() as u64;
        notify_phase(TurnExecutionPhase::Generating);

        let stream_sel_json = serde_json::to_string(CLAUDE_ASSISTANT_STREAMING)
            .unwrap_or_else(|_| "\"\"".to_string());
        let stop_sel_json =
            serde_json::to_string(CLAUDE_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let notice_sel_json =
            serde_json::to_string(CLAUDE_NOTICES).unwrap_or_else(|_| "\"\"".to_string());
        let hard_timeout = Duration::from_millis(self.config.hard_timeout_ms);
        let idle_timeout = Duration::from_millis(self.config.idle_timeout_ms);
        let mut last_activity = Instant::now();
        let mut last_len = 0usize;
        let mut stable_cycles = 0u32;
        let mut consecutive_eval_errors = 0u32;

        let raw_html = loop {
            if turn_start.elapsed() >= hard_timeout {
                return Err(HubError::BrowserHardTimeout {
                    elapsed_ms: turn_start.elapsed().as_millis() as u64,
                    message: "Quá thời gian tối đa chờ Claude phản hồi.".to_string(),
                });
            }
            if last_activity.elapsed() >= idle_timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: last_activity.elapsed().as_millis() as u64,
                    message: "Claude ngừng cập nhật quá thời gian chờ.".to_string(),
                });
            }
            if session.is_closed() {
                return Err(HubError::Upstream(
                    "Cửa sổ/phiên trình duyệt Claude đã bị đóng giữa chừng.".to_string(),
                ));
            }
            let poll_js = format!(
                r#"(() => {{
                    const msgs = Array.from(document.querySelectorAll({msg_sel_json}));
                    const streaming = Boolean(document.querySelector({stream_sel_json}) || document.querySelector({stop_sel_json}));
                    const notice = document.querySelector({notice_sel_json});
                    const noticeText = notice ? (notice.innerText || notice.textContent || '').trim() : '';
                    if (msgs.length <= {baseline_count}) {{
                        return {{ count: msgs.length, streaming, html: '', len: 0, noticeText }};
                    }}
                    const last = msgs[msgs.length - 1];
                    {JS_SCROLL_ELEMENT_TO_BOTTOM}
                    __codexScrollToBottom(last);
                    const txt = last.innerText || last.textContent || '';
                    return {{ count: msgs.length, streaming, html: last.innerHTML || '', len: txt.length, noticeText }};
                }})()"#
            );
            let val = match session.eval_value(&poll_js, Duration::from_secs(5)).await {
                Ok(v) => {
                    consecutive_eval_errors = 0;
                    v
                }
                Err(err) => {
                    if session.is_closed() {
                        return Err(HubError::Upstream(
                            "Cửa sổ/phiên trình duyệt Claude đã bị đóng giữa chừng.".to_string(),
                        ));
                    }
                    consecutive_eval_errors += 1;
                    if consecutive_eval_errors >= 3 {
                        return Err(err);
                    }
                    serde_json::Value::Null
                }
            };
            let notice_text = val.get("noticeText").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(limit_msg) = detect_claude_limit_notice(notice_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Claude,
                    profile_id: surface.profile_id.clone(),
                    reset_at: None,
                    message: limit_msg,
                });
            }
            let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let streaming = val
                .get("streaming")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if streaming || len != last_len {
                last_activity = Instant::now();
                last_len = len;
                stable_cycles = 0;
            } else if count > baseline_count && len > 0 {
                stable_cycles += 1;
                if stable_cycles >= 3 {
                    break val
                        .get("html")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };

        let copy_sel_json =
            serde_json::to_string(CLAUDE_ACTION_BAR_COPY).unwrap_or_else(|_| "\"\"".to_string());
        notify_phase(TurnExecutionPhase::Extracting);
        let _ = clear_salvaged_clipboard(&session, Duration::from_millis(500)).await;
        let clicked_copy: bool = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const btns = Array.from(document.querySelectorAll({copy_sel_json}));
                        if (!btns.length) return false;
                        const btn = btns[btns.length - 1];
                        try {{ btn.scrollIntoView({{ block: 'center', behavior: 'instant' }}); }} catch {{}}
                        btn.click();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(false);

        let (raw_response, extraction_source) = if clicked_copy {
            if let Some(clip) =
                poll_salvaged_clipboard(&session, Duration::from_millis(1_500)).await
            {
                (clip, "clipboard-copy".to_string())
            } else {
                (
                    html_to_clean_markdown(&raw_html),
                    "dom-markdown".to_string(),
                )
            }
        } else {
            (
                html_to_clean_markdown(&raw_html),
                "dom-markdown".to_string(),
            )
        };

        let final_url: String = session
            .eval_json("location.href", Duration::from_secs(2))
            .await
            .unwrap_or_default();

        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id: parse_claude_conversation_id(&final_url),
            extraction_source,
            elapsed_ms: turn_start.elapsed().as_millis() as u64,
            timing: TurnTimingBreakdown {
                cdp_connect_ms,
                model_select_ms,
                time_to_submit_ms,
            },
        })
    }
}

#[async_trait]
impl ModelDiscoveryProvider for ClaudeAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let (session, _) = self.get_or_connect_session(surface).await?;
        model_discovery::discover_claude_models_on_session(
            &session,
            self.base_url(),
            &surface.profile_id,
        )
        .await
    }
}

#[async_trait]
impl UsageLimitProvider for ClaudeAdapter {
    async fn check_usage_limit(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<ProfileUsageSnapshot, HubError> {
        let (session, _) = self.get_or_connect_session(surface).await?;
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if !cur_url.starts_with(self.base_url()) {
            session
                .navigate(&format!("{}/new", self.base_url()), Duration::from_secs(20))
                .await?;
        }
        let after_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_claude_auth_url(&after_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::Claude,
                profile_id: surface.profile_id.clone(),
                message: "Phiên Claude chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;
        let sel_json =
            serde_json::to_string(CLAUDE_USAGE_LIMIT_BANNER).unwrap_or_else(|_| "\"\"".to_string());
        let notice_json =
            serde_json::to_string(CLAUDE_NOTICES).unwrap_or_else(|_| "\"\"".to_string());
        let text = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const blocked = Boolean(document.querySelector({sel_json}));
                        const n = document.querySelector({notice_json});
                        return {{ blocked, text: n ? (n.innerText || n.textContent || '').trim() : '' }};
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let blocked = text
            .get("blocked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let msg = text.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let parsed = detect_claude_limit_notice(msg);
        let exhausted = blocked || parsed.is_some();
        let summary = parsed.clone().unwrap_or_else(|| {
            if blocked {
                "Đã chạm giới hạn gửi tin nhắn".to_string()
            } else {
                "Bình thường".to_string()
            }
        });
        let reset_text = parsed.as_deref().and_then(|s| {
            let lower = s.to_ascii_lowercase();
            for marker in ["until ", "resets ", "at ", "đến ", "lúc "] {
                if let Some(idx) = lower.find(marker) {
                    let tail = s[idx..].trim().trim_end_matches('.');
                    if !tail.is_empty() {
                        return Some(tail.to_string());
                    }
                }
            }
            None
        });
        let buckets = if exhausted {
            vec![hub_core::UsageLimitBucket {
                id: "claude_usage".to_string(),
                label: "Claude usage limit".to_string(),
                percent_used: Some(100),
                used_text: Some("100% used".to_string()),
                remaining_text: Some("0% left".to_string()),
                reset_at_ms: None,
                reset_text: reset_text.clone(),
                severity: "exhausted".to_string(),
            }]
        } else {
            Vec::new()
        };
        Ok(ProfileUsageSnapshot {
            provider: ProviderId::Claude,
            profile_id: surface.profile_id.clone(),
            plan_name: Some("Claude Web".to_string()),
            exhausted,
            reset_at: reset_text,
            summary,
            reset_at_ms: None,
            buckets,
            source_url: Some(after_url),
            source_kind: Some("dom".to_string()),
            scope_note: None,
            provider_updated_text: None,
            last_error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_urls_and_limits() {
        assert_eq!(
            parse_claude_conversation_id("https://claude.ai/chat/1111-2222?ref=x").as_deref(),
            Some("1111-2222")
        );
        assert!(is_claude_auth_url("https://claude.ai/login"));
        assert_eq!(
            normalize_claude_model_slug("Claude 3.7 Sonnet"),
            "claude-3.7-sonnet"
        );
        assert!(
            detect_claude_limit_notice("You've reached your usage limit until 19:00").is_some()
        );
        assert!(detect_claude_limit_notice("Hello world").is_none());
    }

    #[test]
    fn matches_effort_label_with_word_boundary() {
        assert!(match_effort_label_word_boundary(
            "High effort",
            ClaudeEffortLevel::High
        ));
        assert!(!match_effort_label_word_boundary(
            "Higher speed mode",
            ClaudeEffortLevel::High
        ));
        assert!(!match_effort_label_word_boundary(
            "Slow response",
            ClaudeEffortLevel::Low
        ));
        assert!(match_effort_label_word_boundary(
            "Medium (Balanced)",
            ClaudeEffortLevel::Medium
        ));
        assert_eq!(
            ClaudeEffortLevel::from_str_lossy("xhigh"),
            Some(ClaudeEffortLevel::Max)
        );
    }

    #[test]
    fn detects_cloudflare_turnstile_and_stuck_looping_markers() {
        assert!(
            detect_claude_cloudflare_challenge("https://claude.ai/new", "Claude", "", true)
                .is_some()
        );
        assert!(detect_claude_cloudflare_challenge(
            "https://challenges.cloudflare.com/cdn-cgi/challenge-platform",
            "Claude",
            "",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new?__cf_chl_rt_tk=abc",
            "Claude",
            "",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new",
            "Just a moment...",
            "",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new",
            "Attention Required! | Cloudflare",
            "",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new",
            "Claude",
            "Please verify you are human to continue",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new",
            "Claude",
            "Stuck looping? Try clearing cookies",
            false
        )
        .is_some());
        assert!(detect_claude_cloudflare_challenge(
            "https://claude.ai/new",
            "Claude",
            "How can I help you today?",
            false
        )
        .is_none());
    }

    #[test]
    fn confirms_claude_submit_via_composer_clear_stream_or_message_count() {
        // Chưa click lần nào: tuyệt đối không confirm giả (kể cả khi Pasted Chip làm composer rỗng hoặc tab đang busy).
        assert!(!is_claude_submit_confirmed(
            false, 0, true, false, false, 1, 1, 1, 1
        ));
        assert!(!is_claude_submit_confirmed(
            false, 0, false, false, false, 1, 1, 1, 1
        ));
        assert!(!is_claude_submit_confirmed(
            false, 120, false, true, true, 1, 1, 1, 1
        ));

        // Đã click nhưng composer rỗng do Pasted Chip vẫn còn -> chưa confirm.
        assert!(!is_claude_submit_confirmed(
            true, 0, true, false, false, 1, 1, 1, 1
        ));
        assert!(!is_claude_submit_confirmed(
            true, 120, false, false, false, 1, 1, 1, 1
        ));

        // Đã click và có tín hiệu xác nhận thật.
        assert!(is_claude_submit_confirmed(
            true, 0, false, false, false, 1, 1, 1, 1
        ));
        assert!(is_claude_submit_confirmed(
            true, 120, false, true, false, 1, 1, 1, 1
        ));
        assert!(is_claude_submit_confirmed(
            true, 120, false, false, true, 1, 1, 1, 1
        ));
        assert!(is_claude_submit_confirmed(
            true, 120, false, false, false, 2, 1, 1, 1
        ));
        assert!(is_claude_submit_confirmed(
            true, 0, true, false, false, 1, 1, 2, 1
        ));
    }

    #[test]
    fn decides_claude_navigation_for_new_and_existing_conversations() {
        let base = "https://claude.ai";
        assert!(should_navigate_claude_url(
            "https://claude.ai/new",
            base,
            Some("778ff25b-b58a-3a4e-a036-a4ac20691526"),
            false
        ));
        assert!(!should_navigate_claude_url(
            "https://claude.ai/chat/778ff25b-b58a-3a4e-a036-a4ac20691526",
            base,
            Some("778ff25b-b58a-3a4e-a036-a4ac20691526"),
            false
        ));
        assert!(should_navigate_claude_url(
            "https://claude.ai/chat/other-id",
            base,
            Some("778ff25b-b58a-3a4e-a036-a4ac20691526"),
            false
        ));
        assert!(should_navigate_claude_url(
            "https://claude.ai/chat/old-id",
            base,
            None,
            false
        ));
        assert!(!should_navigate_claude_url(
            "https://claude.ai/new",
            base,
            None,
            false
        ));
        assert!(should_navigate_claude_url(
            "https://claude.ai/chat/778ff25b-b58a-3a4e-a036-a4ac20691526",
            base,
            Some("778ff25b-b58a-3a4e-a036-a4ac20691526"),
            true
        ));
    }
}
