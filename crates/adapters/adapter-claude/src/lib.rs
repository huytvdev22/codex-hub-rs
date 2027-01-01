//! Adapter Claude Web (`claude.ai`): streaming observer, copy salvage, model selector,
//! usage-limit banner và phát hiện Cloudflare challenge (không bypass).

pub mod model_discovery;
pub(crate) mod saved_mode;
pub mod selectors;
pub(crate) mod temporary_mode;
pub(crate) mod turn_steps;

pub use model_discovery::{
    build_claude_discovered_models, normalize_claude_model_slug, parse_claude_trigger_model_label,
    RawClaudeDomModelItem,
};

use async_trait::async_trait;
use hub_cdp::{
    block_downloads, CdpPageSession, CdpSessionConfig, HumanInteractionDriver,
    HumanInteractionProfileName,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider,
    ProfileUsageSnapshot, ProviderId, TurnPhaseSink, UsageLimitProvider, WebTextTurnInput,
    WebTextTurnOutput, WebTextTurnProvider,
};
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
            hard_timeout_ms: 600_000,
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
        !cur_url.starts_with(base)
            || cur_id.is_some()
            || cur_url.to_ascii_lowercase().contains("incognito=true")
    }
}

pub(crate) async fn wait_for_existing_conversation_hydrated(
    session: &CdpPageSession,
    timeout: Duration,
) {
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

const CLAUDE_LIMIT_MARKERS: &[&str] = &[
    "out of free messages",
    "out of messages",
    "free messages until",
    "message limit",
    "usage limit",
    "session limit",
    "5-hour limit",
    "weekly limit",
    "reached your limit",
    "limit reached",
    "hit your limit",
    "rate limit",
    "hết hạn mức",
    "đạt giới hạn",
    "until ",
];

fn is_claude_limit_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    CLAUDE_LIMIT_MARKERS.iter().any(|m| lower.contains(m))
}

fn is_claude_upsell_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("keep chatting now with pro")
        || lower.starts_with("$20 billed")
        || lower.starts_with("billed monthly")
        || lower == "upgrade"
        || lower == "cancel anytime"
}

pub fn clean_claude_limit_summary(text: &str) -> String {
    let filtered: String = text
        .chars()
        .filter(|&c| {
            !('\u{E000}'..='\u{F8FF}').contains(&c)
                && (!c.is_control() || c == '\n' || c == '\r' || c == '\t')
        })
        .collect();
    let lines: Vec<&str> = filtered
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_claude_upsell_line(l))
        .collect();
    let picked = lines
        .iter()
        .copied()
        .find(|l| is_claude_limit_line(l))
        .or_else(|| lines.first().copied())
        .unwrap_or_else(|| filtered.trim());
    let single = picked.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single.chars();
    let truncated: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

pub fn extract_claude_reset_hint(text: &str) -> Option<String> {
    let limit_line = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|l| is_claude_limit_line(l))
        .unwrap_or_else(|| text.lines().next().unwrap_or(text).trim());
    let lower = limit_line.to_ascii_lowercase();
    for marker in ["until ", "resets ", "at ", "đến ", "lúc "] {
        if let Some(idx) = lower.find(marker) {
            let tail = limit_line
                .get(idx..)?
                .split('\n')
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches('.');
            if !tail.is_empty() {
                return Some(tail.to_string());
            }
        }
    }
    None
}

pub fn detect_claude_limit_notice(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 600 {
        return None;
    }
    if is_claude_limit_line(trimmed) {
        let clean = clean_claude_limit_summary(trimmed);
        return (!clean.is_empty()).then_some(clean);
    }
    None
}

/// Helper JS dùng chung quét banner hết hạn mức trên Claude Web theo 4 tầng ưu tiên.
/// Tuyệt đối loại trừ nội dung trong `user-message`, `assistant-message`, `chat-input`, `nav`, `aside`, `header`.
pub(crate) fn js_claude_limit_probe_helpers() -> String {
    let notices_json = serde_json::to_string(CLAUDE_NOTICES).unwrap_or_else(|_| "\"\"".to_string());
    let banner_json =
        serde_json::to_string(CLAUDE_USAGE_LIMIT_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let composer_json =
        serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"const __codexClaudeProbeLimit = () => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
            }};
            const isExcluded = (el) => !el || Boolean(
                el.closest('[data-testid="user-message"], [data-testid="assistant-message"], [data-testid="chat-input"], nav, aside, header')
            );
            const hasMsg = (el) => Boolean(
                el.querySelector && el.querySelector('[data-testid="user-message"], [data-testid="assistant-message"]')
            );
            const hasComposer = (el) => Boolean(
                el.querySelector && el.querySelector('[data-testid="chat-input"]')
            );
            const normText = (el) => String((el && (el.innerText || el.textContent)) || '').trim();
            const limitRe = /out of free messages|out of messages|free messages until|message limit|usage limit|session limit|5-hour limit|weekly limit|reached your limit|limit reached|hit your limit|rate limit|hết hạn mức|đạt giới hạn/i;
            const strictLimitRe = /out of free messages|out of messages|free messages until|reached your limit|hit your limit|message limit|usage limit|5-hour limit|weekly limit|hết hạn mức/i;

            // Tầng 1: các vùng notice/alert/banner hiển thị.
            for (const el of document.querySelectorAll({notices_json})) {{
                if (!isVis(el) || isExcluded(el) || hasMsg(el)) continue;
                const txt = normText(el);
                if (txt.length >= 8 && txt.length <= 600 && (limitRe.test(txt) || /until\s+\S+/i.test(txt))) {{
                    return {{ blocked: true, text: txt.slice(0, 600) }};
                }}
            }}

            // Tầng 2: selector chặn gửi / link from=ratelimit; nếu chỉ là thẻ <a>/icon ngắn thì leo cha lấy trọn câu.
            // Nếu chưa khớp regex hạn mức thì chỉ ghi cờ `bannerBlocked` để còn chạy tiếp Tầng 3 & 4 lấy đúng nội dung.
            let bannerBlocked = false;
            let fallbackBannerText = '';
            const stripPua = (s) => String(s || '').replace(/[\uE000-\uF8FF]/g, '').trim();
            for (const el of document.querySelectorAll({banner_json})) {{
                if (!isVis(el) || isExcluded(el)) continue;
                let node = el;
                let bestText = normText(node);
                if (node.tagName === 'A' || stripPua(bestText).length < 25) {{
                    let cur = node.parentElement;
                    for (let depth = 0; depth < 4 && cur; depth++) {{
                        const tag = (cur.tagName || '').toUpperCase();
                        if (tag === 'BODY' || tag === 'MAIN' || hasMsg(cur)) break;
                        const t = normText(cur);
                        if (t.length > 600) break;
                        if (stripPua(t).length > stripPua(bestText).length) {{
                            bestText = t;
                            node = cur;
                        }}
                        if (limitRe.test(bestText)) break;
                        cur = cur.parentElement;
                    }}
                }}
                if (limitRe.test(bestText)) {{
                    return {{ blocked: true, text: bestText.slice(0, 600) }};
                }}
                bannerBlocked = true;
                const cleanedFallback = stripPua(bestText).slice(0, 600);
                if (cleanedFallback.length > fallbackBannerText.length) {{
                    fallbackBannerText = cleanedFallback;
                }}
            }}

            // Tầng 3: quét vùng cha quanh composer (card thông báo phía trên khung nhập).
            const comp = Array.from(document.querySelectorAll({composer_json})).find(isVis)
                || document.querySelector({composer_json});
            if (comp) {{
                let ancestor = comp.parentElement;
                for (let depth = 0; depth < 5 && ancestor; depth++) {{
                    const tag = (ancestor.tagName || '').toUpperCase();
                    if (tag === 'BODY' || hasMsg(ancestor)) break;
                    const blocks = ancestor.querySelectorAll('div, p, span, section, [role="status"]');
                    for (const blk of blocks) {{
                        if (!isVis(blk) || isExcluded(blk) || hasMsg(blk) || hasComposer(blk)) continue;
                        const txt = normText(blk);
                        if (txt.length < 12 || txt.length > 500) continue;
                        if (limitRe.test(txt)) {{
                            return {{ blocked: true, text: txt.slice(0, 600) }};
                        }}
                    }}
                    if (tag === 'MAIN') break;
                    ancestor = ancestor.parentElement;
                }}
            }}

            // Tầng 4: fallback trong main cho các cụm giới hạn đặc thù của Claude.
            const root = document.querySelector('main') || document.body;
            if (root) {{
                for (const blk of root.querySelectorAll('div, p, span, section, [role="status"]')) {{
                    if (!isVis(blk) || isExcluded(blk) || hasMsg(blk) || hasComposer(blk)) continue;
                    const txt = normText(blk);
                    if (txt.length < 12 || txt.length > 400) continue;
                    if (strictLimitRe.test(txt)) {{
                        return {{ blocked: true, text: txt.slice(0, 600) }};
                    }}
                }}
            }}

            if (bannerBlocked) {{
                return {{ blocked: true, text: fallbackBannerText }};
            }}
            return {{ blocked: false, text: '' }};
        }};"#
    )
}

pub(crate) async fn probe_claude_limit_on_session(session: &CdpPageSession) -> (bool, String) {
    let helpers = js_claude_limit_probe_helpers();
    let js = format!(
        r#"(() => {{
            {helpers}
            return __codexClaudeProbeLimit();
        }})()"#
    );
    let val = session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    let blocked = val
        .get("blocked")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let text = val
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    (blocked, text)
}

pub(crate) async fn check_claude_limit_on_session(
    session: &CdpPageSession,
    profile_id: &str,
) -> Result<(), HubError> {
    let (blocked, raw_text) = probe_claude_limit_on_session(session).await;
    let parsed = detect_claude_limit_notice(&raw_text);
    if blocked || parsed.is_some() {
        let message = parsed.unwrap_or_else(|| {
            let cleaned = clean_claude_limit_summary(&raw_text);
            if cleaned.is_empty() {
                "Đã chạm giới hạn gửi tin nhắn trên Claude".to_string()
            } else {
                cleaned
            }
        });
        let reset_at = extract_claude_reset_hint(&message);
        return Err(HubError::QuotaExhausted {
            provider: ProviderId::Claude,
            profile_id: profile_id.to_string(),
            reset_at,
            message,
        });
    }
    Ok(())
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

pub(crate) async fn wait_for_composer(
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
            check_claude_limit_on_session(session, profile_id).await?;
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
    limit_blocked: bool,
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
    let limit_helpers = js_claude_limit_probe_helpers();
    let js = format!(
        r#"(() => {{
            {limit_helpers}
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
            }};
            const comp = Array.from(document.querySelectorAll({composer_json})).find(isVis)
                || document.querySelector({composer_json});
            const compTextLen = comp
                ? Math.max(
                    (comp.innerText || '').trim().length,
                    (comp.textContent || '').trim().length
                )
                : 0;
            const hasPastedChip = Array.from(document.querySelectorAll({chip_json})).some(
                (el) => isVis(el) && !el.closest('[data-testid="user-message"], [data-testid="assistant-message"]')
            );
            const sendBtn = Array.from(document.querySelectorAll({send_json})).find(isVis);
            const sendEnabled = Boolean(
                sendBtn && !sendBtn.disabled && sendBtn.getAttribute('aria-disabled') !== 'true'
            );
            const stopVisible = Array.from(document.querySelectorAll({stop_json})).some(isVis);
            const streamingVisible = Boolean(document.querySelector({stream_json}));
            const limitProbe = __codexClaudeProbeLimit();
            return {{
                composerTextLen: compTextLen,
                hasPastedChip,
                stopVisible,
                streamingVisible,
                assistantCount: document.querySelectorAll({assistant_json}).length,
                userCount: document.querySelectorAll({user_json}).length,
                sendVisibleEnabled: sendEnabled,
                limitBlocked: Boolean(limitProbe && limitProbe.blocked),
                limitText: String((limitProbe && limitProbe.text) || '')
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
        limit_blocked: val
            .get("limitBlocked")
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

/// Kiểm tra có nên chủ động thử kích sự kiện `input` + `Enter` khi nút Send trên Claude bị kẹt `disabled`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trigger_claude_disabled_send_fallback(
    disabled_elapsed: Duration,
    already_tried: bool,
    composer_text_len: usize,
    has_pasted_chip: bool,
    stop_visible: bool,
    streaming_visible: bool,
    user_count: usize,
    baseline_user_count: usize,
    assistant_count: usize,
    baseline_assistant_count: usize,
) -> bool {
    !already_tried
        && disabled_elapsed >= Duration::from_millis(2_500)
        && !stop_visible
        && !streaming_visible
        && (composer_text_len > 0 || has_pasted_chip)
        && user_count == baseline_user_count
        && assistant_count == baseline_assistant_count
}

async fn focus_composer_and_dispatch_input(session: &CdpPageSession, composer_json: &str) {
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
                    if (!el) return false;
                    if (typeof el.focus === 'function') el.focus();
                    try {{
                        el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    }} catch (_) {{}}
                    return true;
                }})()"#
            ),
            Duration::from_secs(1),
        )
        .await;
}

async fn focus_composer_only(session: &CdpPageSession, composer_json: &str) {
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
}

pub(crate) async fn submit_claude_prompt_verified(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    profile_id: &str,
    baseline_assistant_count: usize,
    baseline_user_count: usize,
) -> Result<(), HubError> {
    const OBSERVE_WINDOW: Duration = Duration::from_millis(1_400);
    let deadline = Instant::now() + Duration::from_secs(15);
    let send_json =
        serde_json::to_string(CLAUDE_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let composer_json =
        serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());

    let mut click_attempted = false;
    // 0 = CDP click, 1 = focus + Enter, 2 = dismiss + DOM .click(), 3 = dispatch input + focus + Enter, 4 = chỉ quan sát
    let mut next_stage = 0u8;
    let mut last_dispatch_at: Option<Instant> = None;
    let mut saw_pre_submit_busy = false;
    let mut tried_dismiss_when_disabled = false;
    let mut send_disabled_since: Option<Instant> = None;
    let mut tried_disabled_enter_fallback = false;

    while Instant::now() < deadline {
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt Claude đã bị đóng khi gửi tin nhắn.".to_string(),
            ));
        }
        let state = read_claude_submit_state(session).await;
        if state.limit_blocked || detect_claude_limit_notice(&state.limit_text).is_some() {
            let limit_msg = detect_claude_limit_notice(&state.limit_text).unwrap_or_else(|| {
                let cleaned = clean_claude_limit_summary(&state.limit_text);
                if cleaned.is_empty() {
                    "Đã chạm giới hạn gửi tin nhắn trên Claude".to_string()
                } else {
                    cleaned
                }
            });
            let reset_at = extract_claude_reset_hint(&limit_msg);
            return Err(HubError::QuotaExhausted {
                provider: ProviderId::Claude,
                profile_id: profile_id.to_string(),
                reset_at,
                message: limit_msg,
            });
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
            send_disabled_since = None;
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
                    if state.composer_text_len > 0 || state.has_pasted_chip {
                        focus_composer_only(session, &composer_json).await;
                        press_key(session, "Enter", "Enter", 13, Some("\r")).await;
                        click_attempted = true;
                        last_dispatch_at = Some(Instant::now());
                    }
                    next_stage = 2;
                }
                2 => {
                    let _ = dismiss_claude_blocking_dialogs(session).await;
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
                        next_stage = 3;
                    } else {
                        next_stage = 3;
                        continue;
                    }
                }
                3 => {
                    if (state.composer_text_len > 0 || state.has_pasted_chip)
                        && !state.stop_visible
                        && !state.streaming_visible
                        && state.user_count == baseline_user_count
                        && state.assistant_count == baseline_assistant_count
                    {
                        focus_composer_and_dispatch_input(session, &composer_json).await;
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        press_key(session, "Enter", "Enter", 13, Some("\r")).await;
                        click_attempted = true;
                        last_dispatch_at = Some(Instant::now());
                    }
                    next_stage = 4;
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        } else {
            if next_stage < 2 && !tried_dismiss_when_disabled {
                tried_dismiss_when_disabled = true;
                let _ = dismiss_claude_blocking_dialogs(session).await;
            }
            let disabled_since = *send_disabled_since.get_or_insert_with(Instant::now);
            if should_trigger_claude_disabled_send_fallback(
                disabled_since.elapsed(),
                tried_disabled_enter_fallback,
                state.composer_text_len,
                state.has_pasted_chip,
                state.stop_visible,
                state.streaming_visible,
                state.user_count,
                baseline_user_count,
                state.assistant_count,
                baseline_assistant_count,
            ) {
                tried_disabled_enter_fallback = true;
                let _ = dismiss_claude_blocking_dialogs(session).await;
                focus_composer_and_dispatch_input(session, &composer_json).await;
                tokio::time::sleep(Duration::from_millis(150)).await;
                press_key(session, "Enter", "Enter", 13, Some("\r")).await;
                click_attempted = true;
                last_dispatch_at = Some(Instant::now());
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
    Err(HubError::Upstream(format!(
        "Không gửi được tin nhắn trên Claude Web (composer vẫn giữ nội dung sau khi bấm gửi; click_attempted={click_attempted}, stage={next_stage}, comp_len={}, chip={}, send_en={}, stop={}, stream={}, user={}/{}, asst={}/{}).",
        final_state.composer_text_len,
        final_state.has_pasted_chip,
        final_state.send_visible_enabled,
        final_state.stop_visible,
        final_state.streaming_visible,
        final_state.user_count,
        baseline_user_count,
        final_state.assistant_count,
        baseline_assistant_count
    )))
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
/// Với `ClaudeEffortLevel::Max` (xhigh), chấp nhận cả nhãn `"max"` và `"extra"` trên UI mới của Claude.
pub fn match_effort_label_word_boundary(label: &str, target: ClaudeEffortLevel) -> bool {
    let want = target.keyword();
    label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| {
            tok.eq_ignore_ascii_case(want)
                || (target == ClaudeEffortLevel::Max && tok.eq_ignore_ascii_case("extra"))
        })
}

/// Mở `model-selector-dropdown` → submenu `Effort` và chọn mức `effort` thực tế.
pub async fn select_claude_effort_level(session: &CdpPageSession, effort: &str) -> bool {
    model_discovery::select_claude_effort_on_session(session, effort).await
}

#[derive(Clone, Default)]
pub struct ClaudeAdapter {
    pub(crate) config: ClaudeAdapterConfig,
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

    pub(crate) fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(CLAUDE_ORIGIN)
            .trim_end_matches('/')
    }

    pub(crate) async fn get_or_connect_session(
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

    pub(crate) async fn check_cloudflare(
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
        if input.use_saved_chats {
            saved_mode::run_saved_turn(self, surface, input, phase_sink.as_deref()).await
        } else {
            temporary_mode::run_temporary_turn(self, surface, input, phase_sink.as_deref()).await
        }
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
        let target_url = format!("{}/new", self.base_url());
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if cur_url.trim_end_matches('/') == target_url.trim_end_matches('/') {
            let _ = session
                .navigate("about:blank", Duration::from_secs(5))
                .await;
        }
        session
            .navigate(&target_url, Duration::from_secs(20))
            .await?;

        let composer_sel_json =
            serde_json::to_string(CLAUDE_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut composer_seen_polls = 0u8;
        let mut blocked_without_text_polls = 0u8;
        let mut blocked = false;
        let mut raw_msg = String::new();
        let mut after_url = String::new();

        while Instant::now() < deadline {
            after_url = session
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

            let (lim_blocked, lim_text) = probe_claude_limit_on_session(&session).await;
            if detect_claude_limit_notice(&lim_text).is_some() {
                blocked = true;
                raw_msg = lim_text;
                break;
            }
            if lim_blocked {
                blocked = true;
                let cleaned = clean_claude_limit_summary(&lim_text);
                if !cleaned.is_empty() && raw_msg.is_empty() {
                    raw_msg = cleaned;
                }
                blocked_without_text_polls = blocked_without_text_polls.saturating_add(1);
                // Chờ tối đa 4 nhịp (~1.2s) để câu "until ..." kịp hydrate khi [data-composer-send-blocked] gắn sớm.
                if blocked_without_text_polls >= 4 {
                    break;
                }
            }

            let composer_visible: bool = session
                .eval_read_state(&format!(
                    "(() => {{ const el = document.querySelector({composer_sel_json}); if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }})()"
                ))
                .await
                .unwrap_or(false);
            if composer_visible {
                composer_seen_polls = composer_seen_polls.saturating_add(1);
                // Chờ thêm ~1.8s (6 nhịp x 300ms) để banner rate-limit async của Claude hydrate xong.
                if composer_seen_polls >= 6 {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        let parsed = detect_claude_limit_notice(&raw_msg);
        let exhausted = blocked || parsed.is_some();
        let summary = if exhausted {
            parsed.unwrap_or_else(|| {
                let cleaned = clean_claude_limit_summary(&raw_msg);
                if cleaned.is_empty() {
                    "Đã chạm giới hạn gửi tin nhắn".to_string()
                } else {
                    cleaned
                }
            })
        } else {
            "Bình thường".to_string()
        };
        let reset_text = if exhausted {
            extract_claude_reset_hint(&summary)
        } else {
            None
        };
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
        assert!(detect_claude_limit_notice(
            "You are out of free messages until tomorrow at 3:50 AM\nKeep chatting now with Pro\n$20 billed monthly · Cancel anytime\nUpgrade"
        )
        .is_some());
        assert_eq!(
            clean_claude_limit_summary(
                "You are out of free messages until tomorrow at 3:50 AM\nKeep chatting now with Pro\n$20 billed monthly · Cancel anytime\nUpgrade"
            ),
            "You are out of free messages until tomorrow at 3:50 AM"
        );
        assert_eq!(
            extract_claude_reset_hint(
                "You are out of free messages until tomorrow at 3:50 AM\nKeep chatting now with Pro\nUpgrade"
            )
            .as_deref(),
            Some("until tomorrow at 3:50 AM")
        );
        assert_eq!(clean_claude_limit_summary("\u{E001}"), "");
        assert_eq!(
            clean_claude_limit_summary(
                "\u{E001} You are out of free messages until tomorrow at 4:00 AM\u{0007}"
            ),
            "You are out of free messages until tomorrow at 4:00 AM"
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
        assert!(match_effort_label_word_boundary(
            "Extra effort",
            ClaudeEffortLevel::Max
        ));
        assert!(match_effort_label_word_boundary(
            "Extra",
            ClaudeEffortLevel::Max
        ));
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
            "https://claude.ai/new?incognito=true",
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

    #[test]
    fn triggers_disabled_send_fallback_only_when_safe() {
        let ready = Duration::from_millis(2_500);
        // Kích fallback khi nút Send disabled >= 2.5s, composer có text hoặc chip, tab rảnh và chưa tăng count.
        assert!(should_trigger_claude_disabled_send_fallback(
            ready, false, 42, false, false, false, 1, 1, 1, 1
        ));
        assert!(should_trigger_claude_disabled_send_fallback(
            ready, false, 0, true, false, false, 1, 1, 1, 1
        ));

        // Chưa đủ 2.5s hoặc đã thử rồi -> không kích.
        assert!(!should_trigger_claude_disabled_send_fallback(
            Duration::from_millis(2_499),
            false,
            42,
            false,
            false,
            false,
            1,
            1,
            1,
            1
        ));
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, true, 42, false, false, false, 1, 1, 1, 1
        ));

        // Composer rỗng (không text, không chip) -> không kích.
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, false, 0, false, false, false, 1, 1, 1, 1
        ));

        // Đang busy hoặc đã tăng số message -> tuyệt đối không kích để tránh gửi đúp.
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, false, 42, false, true, false, 1, 1, 1, 1
        ));
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, false, 42, false, false, true, 1, 1, 1, 1
        ));
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, false, 42, false, false, false, 2, 1, 1, 1
        ));
        assert!(!should_trigger_claude_disabled_send_fallback(
            ready, false, 42, false, false, false, 1, 1, 2, 1
        ));
    }
}
