//! Adapter ChatGPT Web (`chatgpt.com`): ProseMirror composer, Radix model picker,
//! DOM/Clipboard extraction, auth/Cloudflare/quota guard.

pub mod model_discovery;
pub mod selectors;

pub use model_discovery::{
    build_chatgpt_discovered_models, normalize_chatgpt_model_slug, RawChatGptDomModelItem,
};

use async_trait::async_trait;
use hub_cdp::{
    attach_in_memory_files, block_downloads, clear_salvaged_clipboard, install_clipboard_salvage,
    poll_salvaged_clipboard, CdpPageSession, CdpSessionConfig, FileAttachMode,
    HumanInteractionDriver, HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
    JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    has_complete_resp_envelope, AcquiredSurfaceDescriptor, DiscoveredModel, HubError,
    ModelDiscoveryProvider, ProfileUsageSnapshot, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    TurnTimingBreakdown, UsageLimitProvider, WebTextTurnInput, WebTextTurnOutput,
    WebTextTurnProvider, CALL_OPEN, PATCH_OPEN,
};
use hub_protocol::html_to_clean_markdown;
use selectors::*;
use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const MAX_CACHED_CONVERSATIONS: usize = 128;

/// Bộ nhớ đệm fingerprint tài liệu đã đính kèm theo `conversation_id` (tránh upload lặp trên cùng phiên).
#[derive(Debug, Default)]
pub struct ChatGptDocumentCache {
    by_conversation: HashMap<String, HashSet<u64>>,
}

impl ChatGptDocumentCache {
    pub fn fingerprint_doc(filename: &str, bytes: &[u8]) -> u64 {
        let mut h = DefaultHasher::new();
        filename.hash(&mut h);
        bytes.len().hash(&mut h);
        bytes.hash(&mut h);
        h.finish()
    }

    /// Lọc ra các tài liệu chưa từng đính kèm trên `conversation_id` và ghi nhận chúng.
    pub fn filter_uncached(
        &mut self,
        conversation_id: &str,
        docs: &[hub_core::NormalizedDocumentAttachment],
    ) -> Vec<InMemoryFile> {
        let key = conversation_id.trim();
        if key.is_empty() {
            return docs.iter().map(InMemoryFile::from).collect();
        }
        if self.by_conversation.len() >= MAX_CACHED_CONVERSATIONS
            && !self.by_conversation.contains_key(key)
        {
            if let Some(evict) = self.by_conversation.keys().next().cloned() {
                self.by_conversation.remove(&evict);
            }
        }
        let seen = self.by_conversation.entry(key.to_string()).or_default();
        let mut out = Vec::new();
        for doc in docs {
            let fp = Self::fingerprint_doc(&doc.name, &doc.bytes);
            if seen.insert(fp) {
                out.push(InMemoryFile::from(doc));
            }
        }
        out
    }
}

pub const CHATGPT_ORIGIN: &str = "https://chatgpt.com";
pub const CHATGPT_DEFAULT_AUTO_MODEL: &str = "chatgpt/auto";

#[derive(Debug, Clone)]
pub struct ChatGptAdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub custom_base_url: Option<String>,
}

impl Default for ChatGptAdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 180_000,
            hard_timeout_ms: 360_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            custom_base_url: None,
        }
    }
}

pub fn is_chatgpt_auth_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("auth.openai.com")
        || lower.contains("chatgpt.com/auth")
        || lower.contains("/api/auth/signin")
}

pub fn parse_chatgpt_conversation_id(url: &str) -> Option<String> {
    let marker = "/c/";
    let idx = url.find(marker)?;
    let rest = &url[idx + marker.len()..];
    let id = rest.split(['/', '?', '#']).next()?.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Quyết định có cần điều hướng tab ChatGPT để khớp chính xác hội thoại cũ/mới hay không.
pub fn should_navigate_chatgpt_url(
    cur_url: &str,
    base_url: &str,
    existing_conversation_id: Option<&str>,
    force_reload: bool,
) -> bool {
    if force_reload {
        return true;
    }
    let base = base_url.trim_end_matches('/');
    let cur_id = parse_chatgpt_conversation_id(cur_url);
    if let Some(expected) = existing_conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        !cur_url.starts_with(base) || cur_id.as_deref() != Some(expected)
    } else {
        !cur_url.starts_with(base) || cur_id.is_some()
    }
}

fn extract_alnum_tokens(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut buf = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                buf.push(lc);
            }
        } else {
            if buf.chars().count() >= 3 {
                out.insert(std::mem::take(&mut buf));
            } else {
                buf.clear();
            }
        }
    }
    if buf.chars().count() >= 3 {
        out.insert(buf);
    }
    out
}

/// Chọn nguồn tốt nhất giữa clipboard salvage và DOM Markdown, chống stale clipboard từ lượt trước.
pub fn select_preferred_chatgpt_response(
    copied: Option<&str>,
    dom_markdown: &str,
) -> (String, &'static str) {
    let clean_copied = copied.map(str::trim).unwrap_or("");
    let clean_dom = dom_markdown.trim();
    if clean_copied.is_empty() {
        return (clean_dom.to_string(), "dom-markdown");
    }
    if has_complete_resp_envelope(clean_dom) && !has_complete_resp_envelope(clean_copied) {
        return (clean_dom.to_string(), "dom-markdown");
    }
    if (clean_dom.contains(CALL_OPEN) && !clean_copied.contains(CALL_OPEN))
        || (clean_dom.contains(PATCH_OPEN) && !clean_copied.contains(PATCH_OPEN))
    {
        return (clean_dom.to_string(), "dom-markdown");
    }
    let dom_tokens = extract_alnum_tokens(clean_dom);
    let clip_tokens = extract_alnum_tokens(clean_copied);
    if dom_tokens.len() >= 6 && clip_tokens.len() >= 6 {
        let overlap = dom_tokens.intersection(&clip_tokens).count();
        let min_len = dom_tokens.len().min(clip_tokens.len());
        if (overlap as f64) / (min_len as f64) < 0.15 {
            return (clean_dom.to_string(), "dom-markdown");
        }
    }
    (clean_copied.to_string(), "clipboard-copy")
}

async fn wait_for_existing_conversation_hydrated(session: &CdpPageSession, timeout: Duration) {
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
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

pub fn detect_chatgpt_limit_message(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 400 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let patterns = [
        "you've reached your",
        "you’ve reached your",
        "usage limit",
        "too many requests",
        "rate limit",
        "limit resets",
        "bạn đã đạt đến giới hạn",
        "hết hạn mức",
    ];
    patterns
        .iter()
        .any(|p| lower.contains(p))
        .then(|| trimmed.to_string())
}

pub fn detect_chatgpt_cloudflare_challenge(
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

pub(crate) async fn read_chatgpt_page_diag(
    session: &CdpPageSession,
) -> (String, String, String, bool) {
    let sel_json =
        serde_json::to_string(CHATGPT_CLOUDFLARE_CHALLENGE).unwrap_or_else(|_| "\"\"".to_string());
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
    let sel_json = serde_json::to_string(CHATGPT_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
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
            let (url, title, body, has_dom) = read_chatgpt_page_diag(session).await;
            if is_chatgpt_auth_url(&url) {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::ChatGpt,
                    profile_id: profile_id.to_string(),
                    message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
                });
            }
            if let Some(reason) = detect_chatgpt_cloudflare_challenge(&url, &title, &body, has_dom)
            {
                return Err(HubError::SafeguardBlocked {
                    provider: ProviderId::ChatGpt,
                    message: format!(
                        "ChatGPT đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
                    ),
                });
            }
        }
        if Instant::now() >= deadline {
            let (url, title, _, _) = read_chatgpt_page_diag(session).await;
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!("Không tìm thấy khung nhập ChatGPT (url={url}, title={title:?})"),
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

/// Kiểm tra thuần điều kiện đã gửi tin nhắn thành công trên ChatGPT Web.
/// Bắt buộc `click_attempted == true` để tránh xác nhận giả khi tab đang bận từ lượt trước.
pub fn is_chatgpt_submit_confirmed(
    click_attempted: bool,
    composer_text_len: usize,
    stop_visible: bool,
    assistant_count: usize,
    baseline_assistant_count: usize,
    user_count: usize,
    baseline_user_count: usize,
) -> bool {
    click_attempted
        && (composer_text_len == 0
            || stop_visible
            || assistant_count > baseline_assistant_count
            || user_count > baseline_user_count)
}

struct ChatGptSubmitProbe {
    composer_text_len: usize,
    stop_visible: bool,
    stop_debug: String,
    send_visible_enabled: bool,
    assistant_count: usize,
    user_count: usize,
    err_text: String,
}

async fn read_chatgpt_submit_state(session: &CdpPageSession) -> ChatGptSubmitProbe {
    let composer_json =
        serde_json::to_string(CHATGPT_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    let send_json =
        serde_json::to_string(CHATGPT_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let stop_json =
        serde_json::to_string(CHATGPT_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let assistant_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let err_json =
        serde_json::to_string(CHATGPT_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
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
            const sendBtn = Array.from(document.querySelectorAll({send_json})).find(isVis);
            const sendEnabled = Boolean(
                sendBtn && !sendBtn.disabled && sendBtn.getAttribute('aria-disabled') !== 'true'
            );
            const stopEl = Array.from(document.querySelectorAll({stop_json})).find(isVis) || null;
            const stopVisible = Boolean(stopEl);
            const stopDebug = stopEl
                ? `aria=${{stopEl.getAttribute('aria-label') || ''}},testid=${{stopEl.getAttribute('data-testid') || ''}},inForm=${{Boolean(stopEl.closest('form'))}}`
                : '';
            const errEl = Array.from(document.querySelectorAll({err_json})).find(isVis);
            const errText = errEl ? (errEl.innerText || errEl.textContent || '').trim().slice(0, 300) : '';
            return {{
                composerTextLen: compText.length,
                stopVisible,
                stopDebug,
                sendVisibleEnabled: sendEnabled,
                assistantCount: document.querySelectorAll({assistant_json}).length,
                userCount: document.querySelectorAll({user_json}).length,
                errText
            }};
        }})()"#
    );
    let val = session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    ChatGptSubmitProbe {
        composer_text_len: val
            .get("composerTextLen")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as usize,
        stop_visible: val
            .get("stopVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        stop_debug: val
            .get("stopDebug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        send_visible_enabled: val
            .get("sendVisibleEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        assistant_count: val
            .get("assistantCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        user_count: val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        err_text: val
            .get("errText")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

async fn submit_chatgpt_prompt_verified(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    profile_id: &str,
    baseline_assistant_count: usize,
    baseline_user_count: usize,
) -> Result<(), HubError> {
    const OBSERVE_WINDOW: Duration = Duration::from_millis(2_500);
    let deadline = Instant::now() + Duration::from_secs(15);
    let send_json =
        serde_json::to_string(CHATGPT_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let composer_json =
        serde_json::to_string(CHATGPT_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());

    let mut click_attempted = false;
    let mut next_stage = 0u8; // 0 = CDP click, 1 = DOM .click(), 2 = focus + Enter, 3 = chỉ quan sát
    let mut last_dispatch_at: Option<Instant> = None;
    let mut saw_pre_submit_busy = false;
    let mut last_stop_debug = String::new();

    while Instant::now() < deadline {
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt ChatGPT đã bị đóng khi gửi tin nhắn.".to_string(),
            ));
        }

        let state = read_chatgpt_submit_state(session).await;
        if !state.err_text.is_empty() {
            if let Some(limit_msg) = detect_chatgpt_limit_message(&state.err_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::ChatGpt,
                    profile_id: profile_id.to_string(),
                    reset_at: None,
                    message: limit_msg,
                });
            }
        }

        if is_chatgpt_submit_confirmed(
            click_attempted,
            state.composer_text_len,
            state.stop_visible,
            state.assistant_count,
            baseline_assistant_count,
            state.user_count,
            baseline_user_count,
        ) {
            return Ok(());
        }

        // Trên ChatGPT, nút Send và nút Stop dùng chung slot ở composer:
        // chỉ coi là busy khi thấy nút Stop VÀ nút Send không bật.
        if !click_attempted && state.stop_visible && !state.send_visible_enabled {
            saw_pre_submit_busy = true;
            if !state.stop_debug.is_empty() {
                last_stop_debug = state.stop_debug.clone();
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }

        if last_dispatch_at.is_some_and(|t| t.elapsed() < OBSERVE_WINDOW) {
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }

        match next_stage {
            0 => {
                if state.send_visible_enabled {
                    match driver
                        .click_selector(session, CHATGPT_SEND_BUTTON, Duration::from_secs(2))
                        .await
                    {
                        Ok(()) => {
                            click_attempted = true;
                            last_dispatch_at = Some(Instant::now());
                            next_stage = 1;
                        }
                        Err(_) => {
                            // Không đợi 2.5s khi CDP click trượt — chuyển ngay sang DOM .click().
                            next_stage = 1;
                            continue;
                        }
                    }
                }
            }
            1 => {
                if state.send_visible_enabled {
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
                        next_stage = 2;
                        continue;
                    }
                }
            }
            2 => {
                if state.composer_text_len > 0 {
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
    }

    let final_state = read_chatgpt_submit_state(session).await;
    if is_chatgpt_submit_confirmed(
        click_attempted,
        final_state.composer_text_len,
        final_state.stop_visible,
        final_state.assistant_count,
        baseline_assistant_count,
        final_state.user_count,
        baseline_user_count,
    ) {
        return Ok(());
    }
    if !click_attempted && saw_pre_submit_busy {
        return Err(HubError::Upstream(format!(
            "ChatGPT đang bận sinh câu trả lời trước đó nên chưa thể gửi tin nhắn mới (stop={last_stop_debug}, sendEnabled={}, composerLen={}).",
            final_state.send_visible_enabled, final_state.composer_text_len
        )));
    }
    Err(HubError::Upstream(format!(
        "Không gửi được tin nhắn trên ChatGPT Web (composer vẫn giữ nội dung sau khi bấm gửi; sendEnabled={}, composerLen={}, stopVisible={}).",
        final_state.send_visible_enabled,
        final_state.composer_text_len,
        final_state.stop_visible
    )))
}

#[derive(Clone, Default)]
pub struct ChatGptAdapter {
    config: ChatGptAdapterConfig,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
    doc_cache: Arc<Mutex<ChatGptDocumentCache>>,
}

impl std::fmt::Debug for ChatGptAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatGptAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl ChatGptAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: ChatGptAdapterConfig) -> Self {
        Self {
            config,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            doc_cache: Arc::new(Mutex::new(ChatGptDocumentCache::default())),
        }
    }

    fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(CHATGPT_ORIGIN)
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
        let (url, title, body, has_dom) = read_chatgpt_page_diag(session).await;
        if let Some(reason) = detect_chatgpt_cloudflare_challenge(&url, &title, &body, has_dom) {
            return Err(HubError::SafeguardBlocked {
                provider: ProviderId::ChatGpt,
                message: format!(
                    "ChatGPT đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
                ),
            });
        }
        Ok(())
    }

    async fn select_capability_if_needed(
        &self,
        session: &CdpPageSession,
        model_slug: &str,
        reasoning_effort: Option<&str>,
    ) -> u64 {
        let slug = model_slug.trim().to_ascii_lowercase();
        let effort = reasoning_effort.map(str::trim).filter(|s| !s.is_empty());
        if (slug.is_empty() || slug == "auto") && effort.is_none() {
            return 0;
        }
        let t0 = Instant::now();
        let _ = model_discovery::select_chatgpt_capability_on_session(session, &slug, effort).await;
        t0.elapsed().as_millis() as u64
    }
}

#[async_trait]
impl WebTextTurnProvider for ChatGptAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::ChatGpt
    }

    fn origin_url(&self) -> &'static str {
        CHATGPT_ORIGIN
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
            .map(|id| format!("{}/c/{id}", self.base_url()))
            .unwrap_or_else(|| self.base_url().to_string());

        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_chatgpt_auth_url(&cur_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::ChatGpt,
                profile_id: surface.profile_id.clone(),
                message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        let did_navigate = should_navigate_chatgpt_url(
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
                if parse_chatgpt_conversation_id(&post_url).is_none() {
                    return Err(HubError::ConversationNotFound {
                        provider: ProviderId::ChatGpt,
                        conversation_id: expected.to_string(),
                        message: format!("ChatGPT đã chuyển hướng khỏi đoạn chat cũ về {post_url}"),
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
        let model_select_ms = self
            .select_capability_if_needed(
                &session,
                &input.model_slug,
                input.reasoning_effort.as_deref(),
            )
            .await;

        notify_phase(TurnExecutionPhase::Submitting);
        let mut prompt_to_send = input.prompt.clone();
        if !input.documents.is_empty() {
            let files: Vec<InMemoryFile> =
                if let Some(cid) = input.existing_conversation_id.as_deref() {
                    let mut cache = self.doc_cache.lock().await;
                    cache.filter_uncached(cid, &input.documents)
                } else {
                    input.documents.iter().map(InMemoryFile::from).collect()
                };
            if !files.is_empty() {
                let attach_res = attach_in_memory_files(
                    &session,
                    CHATGPT_DOCUMENT_FILE_INPUT,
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
        }

        let msg_sel_json =
            serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
        let user_msg_sel_json =
            serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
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
                CHATGPT_COMPOSER,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await?;

        submit_chatgpt_prompt_verified(
            &session,
            &driver,
            &surface.profile_id,
            baseline_count,
            baseline_user_count,
        )
        .await?;
        let time_to_submit_ms = turn_start.elapsed().as_millis() as u64;
        notify_phase(TurnExecutionPhase::Generating);

        let stop_sel_json =
            serde_json::to_string(CHATGPT_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let err_sel_json =
            serde_json::to_string(CHATGPT_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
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
                    message: "Quá thời gian tối đa chờ ChatGPT phản hồi.".to_string(),
                });
            }
            if last_activity.elapsed() >= idle_timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: last_activity.elapsed().as_millis() as u64,
                    message: "ChatGPT ngừng cập nhật quá thời gian chờ.".to_string(),
                });
            }
            if session.is_closed() {
                return Err(HubError::Upstream(
                    "Cửa sổ/phiên trình duyệt ChatGPT đã bị đóng giữa chừng.".to_string(),
                ));
            }
            let poll_js = format!(
                r#"(() => {{
                    const msgs = Array.from(document.querySelectorAll({msg_sel_json}));
                    const generating = Boolean(document.querySelector({stop_sel_json}));
                    const errEl = document.querySelector({err_sel_json});
                    const errText = errEl ? (errEl.innerText || errEl.textContent || '').trim() : '';
                    if (msgs.length <= {baseline_count}) {{
                        return {{ count: msgs.length, generating, html: '', len: 0, errText }};
                    }}
                    const last = msgs[msgs.length - 1];
                    {JS_SCROLL_ELEMENT_TO_BOTTOM}
                    __codexScrollToBottom(last);
                    const html = last.innerHTML || '';
                    const txt = last.innerText || last.textContent || '';
                    return {{ count: msgs.length, generating, html, len: txt.length, errText }};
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
                            "Cửa sổ/phiên trình duyệt ChatGPT đã bị đóng giữa chừng.".to_string(),
                        ));
                    }
                    consecutive_eval_errors += 1;
                    if consecutive_eval_errors >= 3 {
                        return Err(err);
                    }
                    serde_json::Value::Null
                }
            };
            let err_text = val.get("errText").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(limit_msg) = detect_chatgpt_limit_message(err_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::ChatGpt,
                    profile_id: surface.profile_id.clone(),
                    reset_at: None,
                    message: limit_msg,
                });
            }
            let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let generating = val
                .get("generating")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if generating || len != last_len {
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

        let copy_sel_json = serde_json::to_string(CHATGPT_COPY_ASSISTANT_BUTTON)
            .unwrap_or_else(|_| "\"\"".to_string());
        notify_phase(TurnExecutionPhase::Extracting);
        let _ = install_clipboard_salvage(
            &session,
            Some(self.base_url()),
            true,
            Duration::from_secs(2),
        )
        .await;
        let _ = clear_salvaged_clipboard(&session, Duration::from_millis(500)).await;
        let clicked_copy: bool = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const isVis = (el) => {{
                            if (!el || !el.isConnected) return false;
                            const r = el.getBoundingClientRect();
                            return r.width > 0 && r.height > 0;
                        }};
                        const primary = Array.from(document.querySelectorAll('button[data-testid="copy-turn-action-button"]'))
                            .filter((el) => isVis(el) && !el.closest('[data-message-author-role="user"]'));
                        const fallback = Array.from(document.querySelectorAll({copy_sel_json}))
                            .filter((el) => isVis(el) && !el.closest('[data-message-author-role="user"], pre, code-block'));
                        const btns = primary.length ? primary : fallback;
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

        let dom_markdown = html_to_clean_markdown(&raw_html);
        let copied = if clicked_copy {
            poll_salvaged_clipboard(&session, Duration::from_millis(1_500)).await
        } else {
            None
        };
        let (raw_response, extraction_source) =
            select_preferred_chatgpt_response(copied.as_deref(), &dom_markdown);
        let extraction_source = extraction_source.to_string();

        let final_url: String = session
            .eval_json("location.href", Duration::from_secs(2))
            .await
            .unwrap_or_default();

        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id: parse_chatgpt_conversation_id(&final_url),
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
impl ModelDiscoveryProvider for ChatGptAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let (session, _) = self.get_or_connect_session(surface).await?;
        model_discovery::discover_chatgpt_models_on_session(
            &session,
            self.base_url(),
            &surface.profile_id,
        )
        .await
    }
}

const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/settings/usage?tab=overview";
const CHATGPT_USAGE_SCOPE_NOTE: &str =
    "Plan limits apply across Codex, Work, and Workspace Agents (web chat conversations are not included).";

fn format_chatgpt_plan_name(plan_type: Option<&str>) -> Option<String> {
    let clean = plan_type?.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return None;
    }
    let label = match clean.as_str() {
        "free" => "ChatGPT Free",
        "plus" => "ChatGPT Plus",
        "pro" => "ChatGPT Pro",
        "team" => "ChatGPT Team",
        "business" => "ChatGPT Business",
        "enterprise" => "ChatGPT Enterprise",
        "edu" => "ChatGPT Edu",
        "go" => "ChatGPT Go",
        other => {
            let mut chars = other.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase()).unwrap_or('?');
            return Some(format!("ChatGPT {first}{}", chars.as_str()));
        }
    };
    Some(label.to_string())
}

fn format_duration_compact_secs(seconds: u64) -> Option<String> {
    if seconds == 0 {
        return None;
    }
    let total_minutes = seconds.div_ceil(60).max(1);
    if total_minutes < 60 {
        return Some(format!("Resets in {total_minutes}m"));
    }
    let total_hours = total_minutes / 60;
    let mins = total_minutes % 60;
    if total_hours < 24 {
        return Some(if mins > 0 {
            format!("Resets in {total_hours}h {mins}m")
        } else {
            format!("Resets in {total_hours}h")
        });
    }
    let days = total_hours / 24;
    let hours = total_hours % 24;
    Some(if hours > 0 {
        format!("Resets in {days}d {hours}h")
    } else {
        format!("Resets in {days}d")
    })
}

fn resolve_window_label(prefix: &str, window_secs: Option<u64>, fallback: &str) -> String {
    match window_secs {
        Some(18_000) => format!("{prefix}5-hour limit"),
        Some(604_800) => format!("{prefix}Weekly limit"),
        Some(s) if s > 0 => {
            let hours = (s + 1800) / 3600;
            if hours >= 24 && hours % 24 == 0 {
                format!("{prefix}{}-day limit", hours / 24)
            } else {
                format!("{prefix}{hours}-hour limit")
            }
        }
        _ => format!("{prefix}{fallback}"),
    }
}

fn build_wham_window_bucket(
    id: &str,
    label: String,
    window: &serde_json::Value,
) -> hub_core::UsageLimitBucket {
    let used_raw = window
        .get("used_percent")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let percent_used = if used_raw.is_finite() {
        used_raw.round().clamp(0.0, 100.0) as u32
    } else {
        0
    };
    let left = 100u32.saturating_sub(percent_used);
    let reset_at_ms = window
        .get("reset_at")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|s| (s * 1000.0).round() as u64);
    let reset_text = window
        .get("reset_after_seconds")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite() && *v > 0.0)
        .and_then(|s| format_duration_compact_secs(s.round() as u64));
    let severity = hub_core::compute_limit_bucket_severity(Some(percent_used)).to_string();
    hub_core::UsageLimitBucket {
        id: id.to_string(),
        label,
        percent_used: Some(percent_used),
        used_text: Some(format!("{percent_used}% used")),
        remaining_text: Some(format!("{left}% left")),
        reset_at_ms,
        reset_text,
        severity,
    }
}

/// Phân tích JSON `/backend-api/wham/usage` thành `ProfileUsageSnapshot` đầy đủ buckets.
pub fn parse_chatgpt_wham_usage_payload(
    payload: &serde_json::Value,
    profile_id: &str,
    source_url: &str,
) -> ProfileUsageSnapshot {
    let mut buckets = Vec::new();
    let rl = payload.get("rate_limit");
    if let Some(w) = rl
        .and_then(|r| r.get("primary_window"))
        .filter(|v| v.is_object())
    {
        let secs = w.get("limit_window_seconds").and_then(|v| v.as_u64());
        buckets.push(build_wham_window_bucket(
            "primary_window",
            resolve_window_label("", secs, "5-hour limit"),
            w,
        ));
    }
    if let Some(w) = rl
        .and_then(|r| r.get("secondary_window"))
        .filter(|v| v.is_object())
    {
        let secs = w.get("limit_window_seconds").and_then(|v| v.as_u64());
        buckets.push(build_wham_window_bucket(
            "secondary_window",
            resolve_window_label("", secs, "Weekly limit"),
            w,
        ));
    }
    let cr = payload.get("code_review_rate_limit");
    if let Some(w) = cr
        .and_then(|r| r.get("primary_window"))
        .filter(|v| v.is_object())
    {
        let secs = w.get("limit_window_seconds").and_then(|v| v.as_u64());
        buckets.push(build_wham_window_bucket(
            "code_review_primary",
            resolve_window_label("Code Review · ", secs, "5-hour limit"),
            w,
        ));
    }
    if let Some(w) = cr
        .and_then(|r| r.get("secondary_window"))
        .filter(|v| v.is_object())
    {
        let secs = w.get("limit_window_seconds").and_then(|v| v.as_u64());
        buckets.push(build_wham_window_bucket(
            "code_review_secondary",
            resolve_window_label("Code Review · ", secs, "Weekly limit"),
            w,
        ));
    }
    if let Some(credits) = payload.get("credits").filter(|v| v.is_object()) {
        let unlimited = credits
            .get("unlimited")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let balance_text = if unlimited {
            "Unlimited credits".to_string()
        } else {
            let bal = credits
                .get("balance")
                .and_then(|v| match v {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(s) => {
                        let t = s.trim();
                        (!t.is_empty() && !t.eq_ignore_ascii_case("null")).then(|| t.to_string())
                    }
                    other => Some(other.to_string()),
                })
                .unwrap_or_else(|| "0".to_string());
            format!("{bal} credits remaining")
        };
        let reset_passes = payload
            .get("rate_limit_reset_credits")
            .and_then(|v| v.get("available_count"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        buckets.push(hub_core::UsageLimitBucket {
            id: "credits".to_string(),
            label: "Credits".to_string(),
            percent_used: None,
            used_text: None,
            remaining_text: Some(balance_text),
            reset_at_ms: None,
            reset_text: (reset_passes > 0).then(|| format!("{reset_passes} reset pass available")),
            severity: "info".to_string(),
        });
    }

    let limit_reached = rl
        .and_then(|r| r.get("limit_reached"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || rl
            .and_then(|r| r.get("allowed"))
            .and_then(|v| v.as_bool())
            .is_some_and(|allowed| !allowed);
    let exhausted = limit_reached
        || buckets
            .iter()
            .any(|b| b.percent_used.is_some_and(|p| p >= 100));
    let reset_at_ms = buckets.iter().find_map(|b| b.reset_at_ms);
    let reset_at = buckets.iter().find_map(|b| b.reset_text.clone());
    let summary = buckets
        .iter()
        .map(|b| {
            format!(
                "{}: {}",
                b.label,
                b.remaining_text.as_deref().unwrap_or("—")
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let plan_name = format_chatgpt_plan_name(payload.get("plan_type").and_then(|v| v.as_str()))
        .or_else(|| Some("ChatGPT Web".to_string()));

    ProfileUsageSnapshot {
        provider: ProviderId::ChatGpt,
        profile_id: profile_id.to_string(),
        plan_name,
        exhausted,
        reset_at,
        summary: if summary.is_empty() {
            "Bình thường".to_string()
        } else {
            summary
        },
        reset_at_ms,
        buckets,
        source_url: Some(source_url.to_string()),
        source_kind: Some("network-json".to_string()),
        scope_note: Some(CHATGPT_USAGE_SCOPE_NOTE.to_string()),
        provider_updated_text: None,
        last_error: None,
    }
}

fn extract_pct_u32(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%' && i > 0 {
            let start = text[..i]
                .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
                .map(|p| p + 1)
                .unwrap_or(0);
            if let Ok(val) = text[start..i].parse::<f64>() {
                if val.is_finite() {
                    return Some(val.round().clamp(0.0, 100.0) as u32);
                }
            }
        }
    }
    None
}

/// Phân tích DOM fallback trên trang `/settings/usage?tab=overview` khi `/backend-api/wham/usage` không khả dụng.
pub fn parse_chatgpt_usage_dom_snapshot(
    dom: &serde_json::Value,
    profile_id: &str,
) -> ProfileUsageSnapshot {
    let url = dom
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or(CHATGPT_USAGE_URL)
        .to_string();
    let main_text = dom.get("mainText").and_then(|v| v.as_str()).unwrap_or("");
    let plan_line = dom
        .get("planLine")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let credits_line = dom
        .get("creditsLine")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut buckets = Vec::new();
    if let Some(arr) = dom.get("progresses").and_then(|v| v.as_array()) {
        for (idx, item) in arr.iter().enumerate() {
            let value = item.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let max = item
                .get("max")
                .and_then(|v| v.as_f64())
                .filter(|m| *m > 0.0)
                .unwrap_or(100.0);
            let raw_left = ((value / max) * 100.0).round().clamp(0.0, 100.0) as u32;
            let container = item
                .get("containerText")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let lines: Vec<&str> = container
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            let used_line = lines.iter().find(|l| {
                let lo = l.to_ascii_lowercase();
                lo.contains('%') && lo.contains("used")
            });
            let left_line = lines.iter().find(|l| {
                let lo = l.to_ascii_lowercase();
                lo.contains('%') && lo.contains("left")
            });
            let reset_line = lines
                .iter()
                .find(|l| l.to_ascii_lowercase().contains("resets in"))
                .map(|s| (*s).to_string());
            let percent_used = used_line
                .and_then(|l| extract_pct_u32(l))
                .or_else(|| {
                    left_line
                        .and_then(|l| extract_pct_u32(l))
                        .map(|p| 100u32.saturating_sub(p))
                })
                .unwrap_or_else(|| 100u32.saturating_sub(raw_left));
            let label = lines
                .iter()
                .find(|l| {
                    let lo = l.to_ascii_lowercase();
                    !lo.contains('%') && !lo.contains("resets in")
                })
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| match idx {
                    0 => "5-hour limit".to_string(),
                    1 => "Weekly limit".to_string(),
                    _ => format!("Limit {}", idx + 1),
                });
            let severity = hub_core::compute_limit_bucket_severity(Some(percent_used)).to_string();
            buckets.push(hub_core::UsageLimitBucket {
                id: format!("dom_limit_{}", idx + 1),
                label,
                percent_used: Some(percent_used),
                used_text: Some(format!("{percent_used}% used")),
                remaining_text: Some(
                    left_line.map(|s| (*s).to_string()).unwrap_or_else(|| {
                        format!("{}% left", 100u32.saturating_sub(percent_used))
                    }),
                ),
                reset_at_ms: None,
                reset_text: reset_line,
                severity,
            });
        }
    }
    if let Some(cl) = credits_line {
        buckets.push(hub_core::UsageLimitBucket {
            id: "credits".to_string(),
            label: "Credits".to_string(),
            percent_used: None,
            used_text: None,
            remaining_text: Some(cl),
            reset_at_ms: None,
            reset_text: None,
            severity: "info".to_string(),
        });
    }

    let exhausted = detect_chatgpt_limit_message(main_text).is_some()
        || buckets
            .iter()
            .any(|b| b.percent_used.is_some_and(|p| p >= 100));
    let source_kind = if buckets.is_empty() {
        "dom-fallback"
    } else {
        "dom"
    };
    let summary = if !buckets.is_empty() {
        buckets
            .iter()
            .map(|b| {
                format!(
                    "{}: {}",
                    b.label,
                    b.remaining_text.as_deref().unwrap_or("—")
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        detect_chatgpt_limit_message(main_text).unwrap_or_else(|| {
            let line_summary: String = main_text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(8)
                .collect::<Vec<_>>()
                .join(" | ");
            if line_summary.is_empty() {
                "Bình thường".to_string()
            } else {
                line_summary.chars().take(360).collect()
            }
        })
    };

    ProfileUsageSnapshot {
        provider: ProviderId::ChatGpt,
        profile_id: profile_id.to_string(),
        plan_name: plan_line.or_else(|| Some("ChatGPT Web".to_string())),
        exhausted,
        reset_at: buckets.iter().find_map(|b| b.reset_text.clone()),
        summary,
        reset_at_ms: None,
        last_error: buckets.is_empty().then(|| {
            "Không tìm thấy chỉ số hạn mức trên trang ChatGPT Settings Usage.".to_string()
        }),
        buckets,
        source_url: Some(url),
        source_kind: Some(source_kind.to_string()),
        scope_note: Some(CHATGPT_USAGE_SCOPE_NOTE.to_string()),
        provider_updated_text: None,
    }
}

#[async_trait]
impl UsageLimitProvider for ChatGptAdapter {
    async fn check_usage_limit(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<ProfileUsageSnapshot, HubError> {
        let (session, _) = self.get_or_connect_session(surface).await?;
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if !cur_url.starts_with("https://chatgpt.com/settings/usage") {
            session
                .navigate(CHATGPT_USAGE_URL, Duration::from_secs(20))
                .await?;
        }
        let after_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if is_chatgpt_auth_url(&after_url) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::ChatGpt,
                profile_id: surface.profile_id.clone(),
                message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;

        // Chiến lược 1: lấy `accessToken` từ `/api/auth/session` rồi gọi `/backend-api/wham/usage`.
        // Chỉ kết luận `AuthRequired` nếu `/api/auth/session` xác nhận không có `user` lẫn `accessToken`.
        let wham_res = session
            .eval_value(
                r#"(async () => {
                  try {
                    const sessRes = await fetch('/api/auth/session', { credentials: 'include' });
                    const sessStatus = sessRes.status;
                    let sessData = null;
                    if (sessRes.ok) {
                      try { sessData = await sessRes.json(); } catch {}
                    }
                    const accessToken = (sessData && typeof sessData.accessToken === 'string') ? sessData.accessToken : '';
                    const hasUser = Boolean(sessData && sessData.user);
                    if (sessStatus === 200 && !hasUser && !accessToken) {
                      return { status: 401, signedOut: true, payload: null };
                    }
                    const headers = accessToken ? { Authorization: 'Bearer ' + accessToken } : {};
                    const r = await fetch('/backend-api/wham/usage', { credentials: 'include', headers });
                    if (!r.ok) return { status: r.status, signedOut: false, payload: null };
                    const data = await r.json();
                    return { status: r.status, signedOut: false, payload: data };
                  } catch (e) {
                    return { status: 0, signedOut: false, payload: null };
                  }
                })()"#,
                Duration::from_secs(10),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let wham_status = wham_res.get("status").and_then(|v| v.as_u64()).unwrap_or(0);
        let confirmed_signed_out = wham_res
            .get("signedOut")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if confirmed_signed_out {
            return Err(HubError::AuthRequired {
                provider: ProviderId::ChatGpt,
                profile_id: surface.profile_id.clone(),
                message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
            });
        }
        if (200..300).contains(&wham_status) {
            if let Some(payload) = wham_res.get("payload").filter(|v| v.is_object()) {
                return Ok(parse_chatgpt_wham_usage_payload(
                    payload,
                    &surface.profile_id,
                    &after_url,
                ));
            }
        }

        // Chiến lược 2: DOM fallback trên trang `/settings/usage?tab=overview`.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        loop {
            let has_prog: bool = session
                .eval_json(
                    "Boolean(document.querySelector('main progress'))",
                    Duration::from_secs(2),
                )
                .await
                .unwrap_or(false);
            if has_prog || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let dom = session
            .eval_value(
                r#"(() => {
                  const main = document.querySelector('main') || document.body;
                  const mainText = (main?.innerText || '').slice(0, 6000);
                  const lines = mainText.split(/\r?\n/).map(l => l.trim()).filter(Boolean);
                  const planLine = lines.find(l => /^ChatGPT\s+(Free|Plus|Pro|Team|Enterprise|Business|Edu|Go)\b/i.test(l)) || null;
                  const creditsLine = lines.find(l => /\bcredits?\s+remaining\b/i.test(l)) || null;
                  const progresses = Array.from((main || document).querySelectorAll('progress')).map(el => {
                    const container = el.closest('div')?.parentElement?.parentElement || el.parentElement?.parentElement || el.parentElement;
                    return {
                      value: typeof el.value === 'number' ? el.value : 0,
                      max: typeof el.max === 'number' && el.max > 0 ? el.max : 100,
                      containerText: (container?.innerText || '').trim(),
                    };
                  });
                  return { url: String(location.href || ''), planLine, creditsLine, mainText, progresses };
                })()"#,
                Duration::from_secs(5),
            )
            .await
            .unwrap_or(serde_json::Value::Null);

        Ok(parse_chatgpt_usage_dom_snapshot(&dom, &surface.profile_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_conversation_id_and_auth_urls() {
        assert_eq!(
            parse_chatgpt_conversation_id("https://chatgpt.com/c/abc-123-def?foo=bar").as_deref(),
            Some("abc-123-def")
        );
        assert!(parse_chatgpt_conversation_id("https://chatgpt.com/").is_none());
        assert!(is_chatgpt_auth_url("https://auth.openai.com/log-in"));
        assert!(!is_chatgpt_auth_url("https://chatgpt.com/c/abc"));
    }

    #[test]
    fn normalizes_models_and_detects_limits() {
        assert_eq!(normalize_chatgpt_model_slug("GPT-4o Mini"), "gpt-4o-mini");
        assert!(detect_chatgpt_limit_message("You've reached your Free plan limit").is_some());
        assert!(detect_chatgpt_limit_message("Everything looks good").is_none());
    }

    #[test]
    fn parses_wham_usage_and_dom_fallback_snapshots() {
        let payload = serde_json::json!({
            "plan_type": "plus",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": { "used_percent": 82, "limit_window_seconds": 18000, "reset_after_seconds": 3900, "reset_at": 1700004000 },
                "secondary_window": { "used_percent": 25, "limit_window_seconds": 604800, "reset_after_seconds": 86400 }
            },
            "credits": { "unlimited": false, "balance": "120" }
        });
        let snap = parse_chatgpt_wham_usage_payload(&payload, "main", CHATGPT_USAGE_URL);
        assert_eq!(snap.plan_name.as_deref(), Some("ChatGPT Plus"));
        assert!(!snap.exhausted);
        assert_eq!(snap.buckets.len(), 3);
        assert_eq!(snap.buckets[0].severity, "warning");
        assert_eq!(snap.buckets[0].remaining_text.as_deref(), Some("18% left"));
        assert_eq!(snap.source_kind.as_deref(), Some("network-json"));

        let dom = serde_json::json!({
            "url": CHATGPT_USAGE_URL,
            "planLine": "ChatGPT Pro",
            "creditsLine": "50 credits remaining",
            "mainText": "ChatGPT Pro\n5-hour limit\n40% left\nResets in 2h",
            "progresses": [{ "value": 40, "max": 100, "containerText": "5-hour limit\n40% left\nResets in 2h" }]
        });
        let dom_snap = parse_chatgpt_usage_dom_snapshot(&dom, "main");
        assert_eq!(dom_snap.buckets.len(), 2);
        assert_eq!(dom_snap.buckets[0].percent_used, Some(60));
        assert_eq!(dom_snap.source_kind.as_deref(), Some("dom"));

        let null_credits = serde_json::json!({
            "plan_type": "free",
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": { "used_percent": 0, "limit_window_seconds": 2592000 }
            },
            "credits": { "unlimited": false, "balance": null }
        });
        let null_snap = parse_chatgpt_wham_usage_payload(&null_credits, "huy", CHATGPT_USAGE_URL);
        let credit_bucket = null_snap
            .buckets
            .iter()
            .find(|b| b.id == "credits")
            .expect("credits bucket");
        assert_eq!(
            credit_bucket.remaining_text.as_deref(),
            Some("0 credits remaining")
        );
    }

    #[test]
    fn deduplicates_attached_documents_per_conversation() {
        let mut cache = ChatGptDocumentCache::default();
        let doc = hub_core::NormalizedDocumentAttachment {
            name: "history.txt".into(),
            mime_type: "text/plain".into(),
            bytes: b"hello world".to_vec(),
            kind: None,
            original_chars: None,
        };
        let first = cache.filter_uncached("conv-1", std::slice::from_ref(&doc));
        assert_eq!(first.len(), 1);
        let second = cache.filter_uncached("conv-1", std::slice::from_ref(&doc));
        assert!(second.is_empty());
        let other_conv = cache.filter_uncached("conv-2", std::slice::from_ref(&doc));
        assert_eq!(other_conv.len(), 1);
    }

    #[test]
    fn detects_cloudflare_turnstile_and_stuck_looping_markers() {
        assert!(
            detect_chatgpt_cloudflare_challenge("https://chatgpt.com/", "ChatGPT", "", true)
                .is_some()
        );
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://challenges.cloudflare.com/cdn-cgi/challenge-platform",
            "ChatGPT",
            "",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/?__cf_chl_rt_tk=abc",
            "ChatGPT",
            "",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/",
            "Just a moment...",
            "",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/",
            "Attention Required! | Cloudflare",
            "",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/",
            "ChatGPT",
            "Stuck looping? Please troubleshoot.",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/",
            "ChatGPT",
            "Verify you are human",
            false
        )
        .is_some());
        assert!(detect_chatgpt_cloudflare_challenge(
            "https://chatgpt.com/c/abc",
            "ChatGPT",
            "Xin chào! Mình có thể giúp gì?",
            false
        )
        .is_none());
    }

    #[test]
    fn decides_chatgpt_navigation_for_new_and_existing_conversations() {
        let base = "https://chatgpt.com";
        assert!(should_navigate_chatgpt_url(
            "https://chatgpt.com/",
            base,
            Some("6b2c06ae-75c8-83ee-86d8-2736c713d734"),
            false
        ));
        assert!(!should_navigate_chatgpt_url(
            "https://chatgpt.com/c/6b2c06ae-75c8-83ee-86d8-2736c713d734",
            base,
            Some("6b2c06ae-75c8-83ee-86d8-2736c713d734"),
            false
        ));
        assert!(should_navigate_chatgpt_url(
            "https://chatgpt.com/c/other-id",
            base,
            Some("6b2c06ae-75c8-83ee-86d8-2736c713d734"),
            false
        ));
        assert!(should_navigate_chatgpt_url(
            "https://chatgpt.com/c/old-id",
            base,
            None,
            false
        ));
        assert!(!should_navigate_chatgpt_url(
            "https://chatgpt.com/",
            base,
            None,
            false
        ));
        assert!(should_navigate_chatgpt_url(
            "https://chatgpt.com/c/6b2c06ae-75c8-83ee-86d8-2736c713d734",
            base,
            Some("6b2c06ae-75c8-83ee-86d8-2736c713d734"),
            true
        ));
    }

    #[test]
    fn rejects_stale_clipboard_when_dom_has_different_turn_or_tool_call() {
        let stale_turn2 = "[[RESP]]\nÀ hiểu rồi Đại ca Đang test đường truyền giữa ChatGPT Web và Codex Assistant.\n[[/RESP]]";
        let dom_turn3 = "[[CALL]]\n{\"name\":\"mcp__agent_desktop.desktop_screenshot\",\"arguments\":{}}\n[[/CALL]]\n[[RESP]]\nĐang yêu cầu chụp màn hình và gửi ảnh qua Telegram.\n[[/RESP]]";
        let (picked, src) = select_preferred_chatgpt_response(Some(stale_turn2), dom_turn3);
        assert_eq!(src, "dom-markdown");
        assert!(picked.contains("[[CALL]]"));

        let matching_clip = "```markdown\n[[RESP]]\nXin chào bạn, mình đã kiểm tra cấu hình dự án xong rồi.\n[[/RESP]]\n```";
        let matching_dom =
            "[[RESP]]\nXin chào bạn, mình đã kiểm tra cấu hình dự án xong rồi.\n[[/RESP]]";
        let (picked2, src2) = select_preferred_chatgpt_response(Some(matching_clip), matching_dom);
        assert_eq!(src2, "clipboard-copy");
        assert_eq!(picked2, matching_clip);
    }

    #[test]
    fn confirms_chatgpt_submit_only_after_click_attempt() {
        assert!(!is_chatgpt_submit_confirmed(false, 0, false, 1, 1, 1, 1));
        assert!(!is_chatgpt_submit_confirmed(false, 120, true, 1, 1, 1, 1));
        assert!(!is_chatgpt_submit_confirmed(false, 120, false, 2, 1, 2, 1));

        assert!(!is_chatgpt_submit_confirmed(true, 120, false, 1, 1, 1, 1));
        assert!(is_chatgpt_submit_confirmed(true, 0, false, 1, 1, 1, 1));
        assert!(is_chatgpt_submit_confirmed(true, 120, true, 1, 1, 1, 1));
        assert!(is_chatgpt_submit_confirmed(true, 120, false, 2, 1, 1, 1));
        assert!(is_chatgpt_submit_confirmed(true, 120, false, 1, 1, 2, 1));
    }
}
