//! Adapter Claude Web (`claude.ai`): streaming observer, copy salvage, model selector,
//! usage-limit banner và phát hiện Cloudflare challenge (không bypass).

pub mod selectors;

use async_trait::async_trait;
use hub_cdp::{
    attach_in_memory_files, block_downloads, install_clipboard_salvage, read_salvaged_clipboard,
    CdpPageSession, CdpSessionConfig, FileAttachMode, HumanInteractionDriver,
    HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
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

pub fn normalize_claude_model_slug(label: &str) -> String {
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

async fn read_claude_page_diag(session: &CdpPageSession) -> (String, String, String, bool) {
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

async fn press_key(session: &CdpPageSession, key: &str, code: &str, vk: u32, text: Option<&str>) {
    let _ = session
        .dispatch_key_event("keyDown", key, code, Some(vk), text, Duration::from_secs(1))
        .await;
    let _ = session
        .dispatch_key_event("keyUp", key, code, Some(vk), None, Duration::from_secs(1))
        .await;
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
        if !cur_url.starts_with(self.base_url()) {
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;
        wait_for_composer(&session, &surface.profile_id, Duration::from_secs(15)).await?;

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
                let trig_json = serde_json::to_string(CLAUDE_MODEL_SELECTOR_TRIGGER)
                    .unwrap_or_else(|_| "\"\"".to_string());
                let menu_json =
                    serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
                let slug_json = serde_json::to_string(&slug).unwrap_or_else(|_| "\"\"".to_string());
                let _ = session
                    .eval_value(
                        &format!(
                            r#"(() => {{
                                const trig = document.querySelector({trig_json});
                                if (!trig) return false;
                                trig.click();
                                const menu = document.querySelector({menu_json}) || document;
                                const items = Array.from(menu.querySelectorAll('[role="menuitem"], [role="option"]'));
                                const hit = items.find(el => (el.innerText || el.textContent || '').toLowerCase().includes({slug_json}));
                                if (hit) {{ hit.click(); return true; }}
                                return false;
                            }})()"#
                        ),
                        Duration::from_secs(3),
                    )
                    .await;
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
                CLAUDE_COMPOSER,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await?;

        if driver
            .click_selector(&session, CLAUDE_SEND_BUTTON, Duration::from_secs(3))
            .await
            .is_err()
        {
            press_key(&session, "Enter", "Enter", 13, Some("\r")).await;
        }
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
        let clicked_copy: bool = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const btns = Array.from(document.querySelectorAll({copy_sel_json}));
                        if (!btns.length) return false;
                        btns[btns.length - 1].click();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(false);

        let (raw_response, extraction_source) = if clicked_copy {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(Some(clip)) = read_salvaged_clipboard(&session, Duration::from_secs(2)).await
            {
                if !clip.trim().is_empty() {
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
        let mut models = vec![DiscoveredModel {
            provider: ProviderId::Claude,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "Claude Web - Auto".to_string(),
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
                .navigate(&format!("{}/new", self.base_url()), Duration::from_secs(20))
                .await?;
        }
        self.check_cloudflare(&session, &surface.profile_id).await?;

        let trig_json = serde_json::to_string(CLAUDE_MODEL_SELECTOR_TRIGGER)
            .unwrap_or_else(|_| "\"\"".to_string());
        let menu_json =
            serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
        if let Ok(labels) = session
            .eval_json::<Vec<String>>(
                &format!(
                    r#"(() => {{
                        const trig = document.querySelector({trig_json});
                        if (!trig) return [];
                        trig.click();
                        const menu = document.querySelector({menu_json}) || document;
                        return Array.from(menu.querySelectorAll('[role="menuitem"], [role="option"]'))
                            .map(el => (el.innerText || el.textContent || '').trim())
                            .filter(Boolean);
                    }})()"#
                ),
                Duration::from_secs(5),
            )
            .await
        {
            for (idx, label) in labels.into_iter().enumerate() {
                let first_line = label.lines().next().unwrap_or(&label).trim();
                let slug = normalize_claude_model_slug(first_line);
                if slug.is_empty() || slug == "auto" || models.iter().any(|m| m.slug == slug) {
                    continue;
                }
                models.push(DiscoveredModel {
                    provider: ProviderId::Claude,
                    slug,
                    remote_model_id: Some(first_line.to_string()),
                    display_name: format!("Claude Web - {first_line}"),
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
        Ok(ProfileUsageSnapshot {
            provider: ProviderId::Claude,
            profile_id: surface.profile_id.clone(),
            plan_name: Some("Claude Web".to_string()),
            exhausted,
            reset_at: None,
            summary: parsed.unwrap_or_else(|| {
                if blocked {
                    "Đã chạm giới hạn gửi tin nhắn".to_string()
                } else {
                    "Bình thường".to_string()
                }
            }),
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
            "claude-3-7-sonnet"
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
}
