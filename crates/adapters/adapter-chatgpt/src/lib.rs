//! Adapter ChatGPT Web (`chatgpt.com`): ProseMirror composer, Radix model picker,
//! DOM/Clipboard extraction, auth/Cloudflare/quota guard.

pub mod selectors;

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

pub fn normalize_chatgpt_model_slug(label: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in label.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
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

async fn read_chatgpt_page_diag(session: &CdpPageSession) -> (String, String, String, bool) {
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

async fn press_key(session: &CdpPageSession, key: &str, code: &str, vk: u32, text: Option<&str>) {
    let _ = session
        .dispatch_key_event("keyDown", key, code, Some(vk), text, Duration::from_secs(1))
        .await;
    let _ = session
        .dispatch_key_event("keyUp", key, code, Some(vk), None, Duration::from_secs(1))
        .await;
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

    async fn select_model_if_needed(&self, session: &CdpPageSession, model_slug: &str) -> u64 {
        let slug = model_slug.trim().to_ascii_lowercase();
        if slug.is_empty() || slug == "auto" {
            return 0;
        }
        let t0 = Instant::now();
        let trigger_json = serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER)
            .unwrap_or_else(|_| "\"\"".to_string());
        let menu_json =
            serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
        let toggle_json =
            serde_json::to_string(CHATGPT_MODEL_VIEW_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());
        let radio_json =
            serde_json::to_string(CHATGPT_MODEL_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
        let slug_json = serde_json::to_string(&slug).unwrap_or_else(|_| "\"\"".to_string());
        let js = format!(
            r#"(() => {{
                const trigger = document.querySelector({trigger_json});
                if (!trigger) return false;
                trigger.click();
                const toggle = document.querySelector({toggle_json});
                if (toggle) toggle.click();
                const menu = document.querySelector({menu_json}) || document;
                const items = Array.from(menu.querySelectorAll({radio_json}));
                const hit = items.find(el => (el.innerText || el.textContent || '').toLowerCase().includes({slug_json}));
                if (hit) {{ hit.click(); return true; }}
                return false;
            }})()"#
        );
        let _ = session.eval_value(&js, Duration::from_secs(3)).await;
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
            .select_model_if_needed(&session, &input.model_slug)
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
        let baseline_count: usize = session
            .eval_json(
                &format!("(() => document.querySelectorAll({msg_sel_json}).length)()"),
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

        if driver
            .click_selector(&session, CHATGPT_SEND_BUTTON, Duration::from_secs(3))
            .await
            .is_err()
        {
            press_key(&session, "Enter", "Enter", 13, Some("\r")).await;
        }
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
        let mut models = vec![DiscoveredModel {
            provider: ProviderId::ChatGpt,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "ChatGPT Web - Auto".to_string(),
            supports_reasoning: true,
            priority: 0,
        }];

        let (session, _) = self.get_or_connect_session(surface).await?;
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if !cur_url.starts_with(self.base_url()) {
            session
                .navigate(self.base_url(), Duration::from_secs(20))
                .await?;
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;

        let trigger_json = serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER)
            .unwrap_or_else(|_| "\"\"".to_string());
        let toggle_json =
            serde_json::to_string(CHATGPT_MODEL_VIEW_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());
        let menu_json =
            serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
        let radio_json =
            serde_json::to_string(CHATGPT_MODEL_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
        let js = format!(
            r#"(() => {{
                const trigger = document.querySelector({trigger_json});
                if (!trigger) return [];
                trigger.click();
                const toggle = document.querySelector({toggle_json});
                if (toggle) toggle.click();
                const menu = document.querySelector({menu_json}) || document;
                return Array.from(menu.querySelectorAll({radio_json}))
                    .map(el => (el.innerText || el.textContent || '').trim())
                    .filter(Boolean);
            }})()"#
        );
        if let Ok(labels) = session
            .eval_json::<Vec<String>>(&js, Duration::from_secs(5))
            .await
        {
            for (idx, label) in labels.into_iter().enumerate() {
                let first_line = label.lines().next().unwrap_or(&label).trim();
                let slug = normalize_chatgpt_model_slug(first_line);
                if slug.is_empty() || slug == "auto" || models.iter().any(|m| m.slug == slug) {
                    continue;
                }
                models.push(DiscoveredModel {
                    provider: ProviderId::ChatGpt,
                    slug,
                    remote_model_id: Some(first_line.to_string()),
                    display_name: format!("ChatGPT Web - {first_line}"),
                    supports_reasoning: true,
                    priority: (idx + 1) as u32,
                });
            }
        }
        press_key(&session, "Escape", "Escape", 27, None).await;
        Ok(models)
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
        if !cur_url.starts_with(self.base_url()) {
            session
                .navigate(self.base_url(), Duration::from_secs(20))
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
        let err_sel_json =
            serde_json::to_string(CHATGPT_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
        let text: String = session
            .eval_json(
                &format!(
                    "(() => Array.from(document.querySelectorAll({err_sel_json})).map(e => e.innerText || '').join('\\n'))()"
                ),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or_default();

        let limit = detect_chatgpt_limit_message(&text);
        Ok(ProfileUsageSnapshot {
            provider: ProviderId::ChatGpt,
            profile_id: surface.profile_id.clone(),
            plan_name: Some("ChatGPT Web".to_string()),
            exhausted: limit.is_some(),
            reset_at: None,
            summary: limit.unwrap_or_else(|| "Bình thường".to_string()),
        })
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
}
