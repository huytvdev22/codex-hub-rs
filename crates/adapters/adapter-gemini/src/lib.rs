//! Adapter đầu tiên (MVP 1): Google Gemini Web (`gemini.google.com`).
//! Hỗ trợ Dual-UI (Angular/Quill cũ & React Base UI/Lexical mới), nhãn song ngữ EN/VI,
//! 0-click Capability Picker, Thinking hover, Model Discovery, Usage Limit checker & Clipboard salvage.

pub mod attachments;
pub mod capability;
pub mod image;
pub mod model_discovery;
pub mod observer;
pub(crate) mod saved_mode;
pub mod selectors;
pub(crate) mod temporary_mode;
pub(crate) mod turn_steps;
pub mod url;
pub mod usage_limit;

use async_trait::async_trait;
use hub_cdp::{
    block_downloads, CdpPageSession, CdpSessionConfig, GenerationNetworkTracker,
    HumanInteractionDriver, HumanInteractionProfileName,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ImageGenerationProvider, ImageTurnInput,
    ImageTurnOutput, ModelDiscoveryProvider, ProfileUsageSnapshot, ProviderId, TurnPhaseSink,
    UsageLimitProvider, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use model_discovery::discover_models_on_session;
use selectors::{
    GEMINI_ASSISTANT_RESPONSE, GEMINI_COMPOSER, GEMINI_SEND_BUTTON, GEMINI_STOP_BUTTON,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use url::{
    detect_gemini_signed_out_dom, is_gemini_auth_url, GEMINI_HOME_URL, GEMINI_ORIGIN,
    GEMINI_USAGE_URL,
};
use usage_limit::check_usage_limit_on_session;

pub const GEMINI_DEFAULT_AUTO_MODEL: &str = "gemini/auto";

/// Kiểm tra request mạng có phải luồng sinh câu trả lời `StreamGenerate` của Gemini hay không.
pub fn is_gemini_generation_request(url: &str, method: &str) -> bool {
    if !method.eq_ignore_ascii_case("POST") {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    lower.contains("bardfrontendservice/streamgenerate") || lower.contains("/streamgenerate")
}

/// Cấu hình cho `GeminiAdapter`.
#[derive(Debug, Clone)]
pub struct GeminiAdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub use_temporary_chat_when_ephemeral: bool,
    pub custom_base_url: Option<String>,
}

impl Default for GeminiAdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 180_000,
            hard_timeout_ms: 360_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: None,
        }
    }
}

/// Struct chính của Gemini Web Adapter (cache `CdpPageSession` theo `cdp_ws_url` tránh khựng 5s trên Chrome 159).
#[derive(Clone, Default)]
pub struct GeminiAdapter {
    config: GeminiAdapterConfig,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
}

impl std::fmt::Debug for GeminiAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl GeminiAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: GeminiAdapterConfig) -> Self {
        Self {
            config,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn config(&self) -> &GeminiAdapterConfig {
        &self.config
    }

    pub(crate) async fn get_or_connect_session_pub(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<(CdpPageSession, u64), HubError> {
        self.get_or_connect_session(surface).await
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

    async fn invalidate_session(&self, ws_url: &str) {
        let removed = {
            let mut map = self.sessions.lock().await;
            map.remove(ws_url)
        };
        if let Some(sess) = removed {
            sess.close();
        }
    }

    pub(crate) fn base_origin(&self) -> String {
        self.config
            .custom_base_url
            .as_deref()
            .map(|s| s.trim_end_matches('/').to_string())
            .unwrap_or_else(|| GEMINI_ORIGIN.to_string())
    }

    pub(crate) fn home_url(&self) -> String {
        match &self.config.custom_base_url {
            Some(base) => format!("{}/app", base.trim_end_matches('/')),
            None => GEMINI_HOME_URL.to_string(),
        }
    }

    fn usage_url(&self) -> String {
        match &self.config.custom_base_url {
            Some(base) => format!("{}/usage", base.trim_end_matches('/')),
            None => GEMINI_USAGE_URL.to_string(),
        }
    }
}

#[async_trait]
impl WebTextTurnProvider for GeminiAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn origin_url(&self) -> &'static str {
        GEMINI_ORIGIN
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
        let turn_start = Instant::now();
        let (session, cdp_connect_ms) = self.get_or_connect_session(surface).await?;

        let result = if input.use_saved_chats {
            saved_mode::run_saved_turn_on_session(
                self,
                &session,
                turn_start,
                cdp_connect_ms,
                surface,
                input,
                phase_sink.as_deref(),
            )
            .await
        } else {
            temporary_mode::run_temporary_turn_on_session(
                self,
                &session,
                turn_start,
                cdp_connect_ms,
                surface,
                input,
                phase_sink.as_deref(),
            )
            .await
        };
        if let Err(err) = &result {
            if matches!(
                err,
                HubError::BrowserIdleTimeout { .. }
                    | HubError::BrowserHardTimeout { .. }
                    | HubError::Upstream(_)
            ) {
                self.invalidate_session(&surface.cdp_ws_url).await;
            }
        }
        result
    }
}

#[async_trait]
impl ModelDiscoveryProvider for GeminiAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let session =
            CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default()).await?;
        session.enable_domains(true, true, false, false).await?;
        discover_models_on_session(&session, &self.home_url(), &surface.profile_id).await
    }
}

#[async_trait]
impl UsageLimitProvider for GeminiAdapter {
    async fn check_usage_limit(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<ProfileUsageSnapshot, HubError> {
        let session =
            CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default()).await?;
        session.enable_domains(true, true, false, false).await?;
        check_usage_limit_on_session(&session, &self.usage_url(), &surface.profile_id).await
    }
}

/// Phát hiện trang chặn bot / *unusual traffic* của Google từ URL, `document.title` hoặc nội dung trang.
pub fn detect_gemini_unusual_traffic(url: &str, title: &str, body_preview: &str) -> bool {
    let u = url.to_ascii_lowercase();
    if u.contains("/sorry/") || u.contains("google.com/sorry") {
        return true;
    }
    let combined = format!("{title}\n{body_preview}").to_ascii_lowercase();
    [
        "unusual traffic",
        "our systems have detected",
        "not a robot",
        "verify you are human",
        "lưu lượng truy cập bất thường",
    ]
    .iter()
    .any(|m| combined.contains(m))
}

async fn read_page_diag_snapshot(session: &CdpPageSession) -> (String, String, String, String) {
    let val = session
        .eval_value(
            "(() => ({ url: location.href || '', title: document.title || '', readyState: document.readyState || '', preview: ((document.body && document.body.innerText) || '').slice(0, 260) }))()",
            Duration::from_secs(2),
        )
        .await
        .unwrap_or(serde_json::Value::Null);
    (
        val.get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        val.get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        val.get("readyState")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        val.get("preview")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    )
}

pub(crate) async fn wait_for_composer(
    session: &CdpPageSession,
    timeout: Duration,
) -> Result<(), HubError> {
    let sel_json = serde_json::to_string(GEMINI_COMPOSER)
        .map_err(|e| HubError::Internal(format!("Serialize composer lỗi: {e}")))?;
    let deadline = Instant::now() + timeout;
    let mut last_check_diag = Instant::now();
    loop {
        let found: bool = session
            .eval_read_state(&format!(
                "(() => {{ const els = Array.from(document.querySelectorAll({sel_json})); for (const el of els) {{ const r = el.getBoundingClientRect(); const st = getComputedStyle(el); if (r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden') return true; }} return false; }})()"
            ))
            .await
            .unwrap_or(false);
        if found {
            return Ok(());
        }
        if detect_gemini_signed_out_dom(session).await.unwrap_or(false) {
            return Ok(());
        }
        if last_check_diag.elapsed() >= Duration::from_secs(2) {
            last_check_diag = Instant::now();
            let (url, title, _ready, preview) = read_page_diag_snapshot(session).await;
            if is_gemini_auth_url(&url) {
                return Ok(());
            }
            if detect_gemini_unusual_traffic(&url, &title, &preview) {
                tracing::warn!(url = %url, title = %title, "Gemini bị chặn tạm thời bởi unusual traffic");
                return Err(HubError::SafeguardBlocked {
                    provider: ProviderId::Gemini,
                    message: format!(
                        "Google tạm chặn truy cập (unusual traffic/CAPTCHA) tại {url} (title: {title}). Hãy mở Show Browser trên Dashboard/Setup để kiểm tra."
                    ),
                });
            }
        }
        if Instant::now() >= deadline {
            let (url, title, ready, preview) = read_page_diag_snapshot(session).await;
            tracing::warn!(
                url = %url,
                title = %title,
                ready_state = %ready,
                preview = %preview,
                "Hết thời gian chờ khung nhập liệu Gemini Web"
            );
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!(
                    "Không tìm thấy khung nhập liệu Gemini Web sau khi tải trang (url={url}, title={title:?}, readyState={ready})"
                ),
            });
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

pub(crate) async fn click_visible_stop_button_dom(session: &CdpPageSession) -> bool {
    let Ok(stop_sel) = serde_json::to_string(GEMINI_STOP_BUTTON) else {
        return false;
    };
    let dom_click_js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const btn = Array.from(document.querySelectorAll({stop_sel})).find(isVisible);
  if (btn && typeof btn.click === 'function') {{
    btn.click();
    return true;
  }}
  return false;
}})()"#
    );
    session
        .eval_read_state::<bool>(&dom_click_js)
        .await
        .unwrap_or(false)
}

pub(crate) async fn wait_for_composer_idle(
    session: &CdpPageSession,
    timeout: Duration,
) -> Result<(), HubError> {
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_default();
    let start = Instant::now();
    let deadline = start + timeout;
    let mut clicked_stop = false;
    let mut reloaded = false;
    loop {
        let stop_visible: bool = session
            .eval_read_state(&format!(
                "(() => {{ const isVisible = (el) => {{ if (!el) return false; const r = el.getBoundingClientRect(); if (r.width <= 0 || r.height <= 0) return false; const st = getComputedStyle(el); return st.display !== 'none' && st.visibility !== 'hidden'; }}; return Array.from(document.querySelectorAll({stop_sel})).some(isVisible); }})()"
            ))
            .await
            .unwrap_or(false);
        if !stop_visible {
            return Ok(());
        }
        let elapsed = start.elapsed();
        if !clicked_stop && elapsed >= Duration::from_secs(6) {
            clicked_stop = true;
            let clicked = click_visible_stop_button_dom(session).await;
            tracing::warn!(
                clicked,
                elapsed_ms = elapsed.as_millis() as u64,
                "Composer Gemini kẹt nút Stop >= 6s, chủ động bấm Stop để gỡ kẹt"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        if !reloaded && elapsed >= Duration::from_secs(10) {
            reloaded = true;
            tracing::warn!(
                elapsed_ms = elapsed.as_millis() as u64,
                "Composer Gemini vẫn kẹt nút Stop >= 10s, chủ động tải lại trang để gỡ kẹt"
            );
            let _ = session
                .eval_value("location.reload(); true", Duration::from_secs(3))
                .await;
            tokio::time::sleep(Duration::from_millis(600)).await;
            let _ = wait_for_composer(session, Duration::from_secs(6)).await;
            continue;
        }
        if Instant::now() >= deadline {
            return Err(HubError::Upstream(
                "Gemini vẫn đang sinh câu trả lời từ lượt trước (nút Stop còn hiển thị)."
                    .to_string(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub(crate) async fn wait_for_existing_conversation_hydrated(
    session: &CdpPageSession,
    timeout: Duration,
) {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let deadline = Instant::now() + timeout;
    let mut prev_count: usize = 0;
    let mut stable_cycles: u8 = 0;
    loop {
        let count: usize = session
            .eval_read_state(&format!("document.querySelectorAll({resp_sel}).length"))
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
        if Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitProbeState {
    stop_visible: bool,
    composer_len: usize,
    send_clickable: bool,
    send_disabled: bool,
}

async fn read_submit_probe_state(session: &CdpPageSession) -> Result<SubmitProbeState, HubError> {
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_default();
    let comp_sel = serde_json::to_string(GEMINI_COMPOSER).unwrap_or_default();
    let send_sel = serde_json::to_string(GEMINI_SEND_BUTTON).unwrap_or_default();
    let js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const stopVisible = Array.from(document.querySelectorAll({stop_sel})).some(isVisible);
  const comp = Array.from(document.querySelectorAll({comp_sel})).find(isVisible)
    || document.querySelector({comp_sel});
  const composerLen = comp ? String(comp.innerText || comp.textContent || '').trim().length : 0;
  const sendBtn = Array.from(document.querySelectorAll({send_sel})).find(isVisible);
  const sendDisabled = Boolean(
    sendBtn && (sendBtn.disabled || sendBtn.getAttribute('aria-disabled') === 'true')
  );
  const sendClickable = Boolean(sendBtn && !sendDisabled);
  return {{ stopVisible, composerLen, sendClickable, sendDisabled }};
}})()"#
    );
    session.eval_read_state(&js).await
}

async fn press_enter_once(session: &CdpPageSession) -> Result<(), HubError> {
    session
        .dispatch_key_event(
            "keyDown",
            "Enter",
            "Enter",
            Some(13),
            Some("\r"),
            Duration::from_secs(1),
        )
        .await?;
    session
        .dispatch_key_event(
            "keyUp",
            "Enter",
            "Enter",
            Some(13),
            None,
            Duration::from_secs(1),
        )
        .await?;
    Ok(())
}

async fn click_visible_send_button_dom(session: &CdpPageSession) -> bool {
    let Ok(sel_json) = serde_json::to_string(GEMINI_SEND_BUTTON) else {
        return false;
    };
    let dom_click_js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const btn = Array.from(document.querySelectorAll({sel_json})).find(
    (el) => isVisible(el) && !el.disabled && el.getAttribute('aria-disabled') !== 'true'
  );
  if (btn) {{
    btn.click();
    return true;
  }}
  return false;
}})()"#
    );
    session
        .eval_json::<bool>(&dom_click_js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

/// Gửi prompt text trên Gemini Web kèm chống gửi đúp và xác nhận post-condition
/// (composer trống, nút Stop hiện, hoặc request `StreamGenerate` đã khởi phát).
pub(crate) async fn submit_text_prompt(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    tracker: &GenerationNetworkTracker,
    timeout: Duration,
) -> Result<(), HubError> {
    let deadline = Instant::now() + timeout;
    let mut attempt: u32 = 0;
    let mut click_attempted = false;
    let mut click_attempted_at: Option<Instant> = None;
    let mut dom_click_fallback_used = false;
    let mut enter_fallback_used = false;
    let mut last_stop_visible = false;
    let mut last_composer_len: usize = 0;
    let mut last_send_disabled = false;
    let mut last_click_error: Option<String> = None;

    loop {
        attempt = attempt.saturating_add(1);
        let probe = read_submit_probe_state(session)
            .await
            .unwrap_or(SubmitProbeState {
                stop_visible: last_stop_visible,
                composer_len: last_composer_len,
                send_clickable: false,
                send_disabled: last_send_disabled,
            });
        last_stop_visible = probe.stop_visible;
        last_composer_len = probe.composer_len;
        last_send_disabled = probe.send_disabled;

        let net_snap = tracker.snapshot();
        let is_submitted = probe.stop_visible
            || probe.composer_len == 0
            || net_snap.in_flight_count > 0
            || net_snap.total_seen > 0;

        if click_attempted && is_submitted {
            return Ok(());
        }

        if !click_attempted && probe.composer_len == 0 {
            return Err(HubError::Upstream(
                "Composer trống trước khi bấm nút Send trên Gemini.".to_string(),
            ));
        }

        if Instant::now() >= deadline {
            let err_suffix = last_click_error
                .as_deref()
                .map(|e| format!(", clickErr={e}"))
                .unwrap_or_default();
            return Err(HubError::Upstream(format!(
                "Không thể xác nhận prompt đã gửi lên Gemini (clickAttempted={click_attempted}, domClickFallback={dom_click_fallback_used}, enterFallback={enter_fallback_used}, stopVisible={last_stop_visible}, composerLen={last_composer_len}, sendDisabled={last_send_disabled}, netSeen={}{err_suffix})",
                net_snap.total_seen
            )));
        }

        if !click_attempted && probe.stop_visible {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }

        if click_attempted {
            if !probe.send_disabled
                && probe.composer_len > 0
                && net_snap.in_flight_count == 0
                && net_snap.total_seen == 0
            {
                let waited_enough =
                    click_attempted_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(900));
                if !dom_click_fallback_used && (last_click_error.is_some() || waited_enough) {
                    dom_click_fallback_used = true;
                    let _ = click_visible_send_button_dom(session).await;
                    click_attempted_at = Some(Instant::now());
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    continue;
                }
                if dom_click_fallback_used && !enter_fallback_used && waited_enough {
                    enter_fallback_used = true;
                    let _ = driver
                        .focus_selector(session, GEMINI_COMPOSER, Duration::from_secs(2))
                        .await;
                    let _ = press_enter_once(session).await;
                    click_attempted_at = Some(Instant::now());
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }

        if probe.send_clickable && !probe.send_disabled {
            click_attempted = true;
            click_attempted_at = Some(Instant::now());
            if let Err(err) = driver
                .click_selector(session, GEMINI_SEND_BUTTON, Duration::from_secs(5))
                .await
            {
                last_click_error = Some(err.to_string());
                let after_err = tracker.snapshot();
                if after_err.in_flight_count == 0 && after_err.total_seen == 0 {
                    continue;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }

        if attempt >= 2 && attempt.is_multiple_of(2) {
            let _ = driver
                .focus_selector(session, GEMINI_COMPOSER, Duration::from_secs(2))
                .await;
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

        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[async_trait]
impl ImageGenerationProvider for GeminiAdapter {
    async fn generate_image(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError> {
        image::run_gemini_image_turn_with_sink(self, surface, input, None).await
    }

    async fn generate_image_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: ImageTurnInput,
        phase_sink: Option<Arc<dyn TurnPhaseSink>>,
    ) -> Result<ImageTurnOutput, HubError> {
        image::run_gemini_image_turn_with_sink(self, surface, input, phase_sink).await
    }
}

pub(crate) const GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS: usize = 28_000;
pub(crate) const GEMINI_COMPOSER_HARD_LIMIT_CHARS: usize = 31_000;
pub(crate) const GEMINI_REACTIVE_ATTACH_MIN_CHARS: usize = 2_000;
pub(crate) const GEMINI_MAX_DOCUMENT_ATTACHMENTS: usize = 2;

pub(crate) fn count_non_image_documents(docs: &[hub_core::NormalizedDocumentAttachment]) -> usize {
    docs.iter()
        .filter(|d| {
            d.kind.as_deref() != Some("input_image")
                && !d
                    .mime_type
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("image/")
        })
        .count()
}

pub(crate) fn build_long_prompt_attachment(
    prompt: &str,
) -> (hub_core::NormalizedDocumentAttachment, String) {
    let char_count = prompt.chars().count();
    let doc = hub_core::NormalizedDocumentAttachment {
        name: "prompt-content.txt".to_string(),
        mime_type: "text/plain".to_string(),
        bytes: prompt.as_bytes().to_vec(),
        kind: Some("input_file".to_string()),
        original_chars: Some(char_count),
    };
    let preview: String = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(140)
        .collect();
    let has_resp_envelope = prompt.contains("[[RESP]]") || prompt.contains("[[/RESP]]");
    let mut short_prompt = String::from(
        "Mình gửi toàn bộ nội dung yêu cầu dài trong tệp đính kèm `prompt-content.txt`. Bạn đọc trọn tệp đó rồi thực hiện đầy đủ theo đúng hướng dẫn bên trong giúp mình nhé.",
    );
    if !preview.is_empty() {
        short_prompt.push_str(&format!("\nTiêu đề/mở đầu: {preview}"));
    }
    if has_resp_envelope {
        short_prompt.push_str(
            "\n\n(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng; nếu cần gọi công cụ hoặc sửa file thì xuất `[[CALL]]` hoặc `[[PATCH]]` để app mình chạy hộ rồi gửi lại `[[RESULT]]`, xong hết thì viết Markdown trong `[[RESP]]`.)",
        );
    }
    (doc, short_prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::{GeminiCapabilityPicker, GeminiCapabilityTarget};
    use hub_browser_host::{select_best_browser, ManagedChromeHost, ManagedChromeHostConfig};
    use hub_cdp::{install_clipboard_salvage, InsertTextOptions};
    use hub_core::{BrowserSurfaceHost, BrowserWindowMode, HubConfig, SurfaceAcquireRequest};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    async fn read_full_http_request(sock: &mut tokio::net::TcpStream) -> String {
        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            match tokio::time::timeout(Duration::from_secs(2), sock.read(&mut chunk)).await {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break None,
                Ok(Ok(n)) => {
                    data.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                    if data.len() > 64 * 1024 {
                        break None;
                    }
                }
            }
        };

        let Some(h_end) = header_end else {
            return String::from_utf8_lossy(&data).to_string();
        };
        let headers = String::from_utf8_lossy(&data[..h_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);

        while data.len().saturating_sub(h_end) < content_length {
            match tokio::time::timeout(Duration::from_secs(2), sock.read(&mut chunk)).await {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                Ok(Ok(n)) => data.extend_from_slice(&chunk[..n]),
            }
        }
        headers
    }

    #[test]
    fn detects_gemini_stream_generate_requests() {
        assert!(is_gemini_generation_request(
            "https://gemini.google.com/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate?bl=boq",
            "POST"
        ));
        assert!(!is_gemini_generation_request(
            "https://gemini.google.com/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate",
            "GET"
        ));
    }

    #[test]
    fn detects_gemini_unusual_traffic_markers() {
        assert!(detect_gemini_unusual_traffic(
            "https://www.google.com/sorry/index",
            "",
            ""
        ));
        assert!(detect_gemini_unusual_traffic(
            "https://gemini.google.com/app",
            "About this page",
            "Our systems have detected unusual traffic from your computer network."
        ));
        assert!(!detect_gemini_unusual_traffic(
            "https://gemini.google.com/app",
            "Google Gemini",
            "Ask Gemini anything"
        ));
    }

    #[tokio::test]
    async fn live_mock_gemini_dual_ui_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-mock-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Mock</title></head>
<body>
  <button data-test-id="bard-mode-menu-button" type="button">
    <span data-test-id="logo-pill-label-container">
      <span class="picker-primary-text">Auto</span>
    </span>
  </button>
  <div id="menu-host"></div>
  <div id="messages"></div>
  <rich-textarea><div class="ql-editor" contenteditable="true" role="textbox" style="width:320px;height:60px;border:1px solid #999;"></div></rich-textarea>
  <button aria-label="Send message" class="send-button" type="button">Send</button>
  <script>
    const picker = document.querySelector('button[data-test-id="bard-mode-menu-button"]');
    picker.addEventListener('click', () => {
      const host = document.getElementById('menu-host');
      host.innerHTML = `
        <gem-menu data-test-id="gem-mode-menu" role="menu" data-visible="true">
          <gem-menu-item role="menuitemradio" data-mode-id="auto" aria-checked="true">
            <span class="label">Tự động</span><span class="sublabel">Thích ứng với nhu cầu</span>
          </gem-menu-item>
          <gem-menu-item role="menuitemradio" data-mode-id="neon" aria-checked="false">
            <span class="label">Neon</span><span class="sublabel">Suy luận sâu</span>
          </gem-menu-item>
          <gem-menu-item value="thinking_level" role="menuitem" aria-haspopup="menu">Thinking</gem-menu-item>
        </gem-menu>`;
      host.querySelectorAll('gem-menu-item[role="menuitemradio"]').forEach(item => {
        item.addEventListener('click', () => {
          document.querySelector('.picker-primary-text').textContent = item.querySelector('.label').textContent;
          host.innerHTML = '';
        });
      });
    });

    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        document.getElementById('menu-host').innerHTML = '';
      }
    });

    document.querySelector('.send-button').addEventListener('click', async () => {
      const editor = document.querySelector('.ql-editor');
      const prompt = editor.innerText || editor.textContent || '';
      await fetch('/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate', { method: 'POST', body: prompt });
      const msgBox = document.getElementById('messages');
      const resp = document.createElement('model-response');
      resp.innerHTML = `
        <message-content>
          <div class="markdown-main-panel">
            <p>Phản hồi giả lập cho: ${prompt.slice(0, 40)}</p>
          </div>
        </message-content>
        <copy-button><button aria-label="Copy response" type="button">Copy</button></copy-button>`;
      resp.querySelector('copy-button button').addEventListener('click', () => {
        navigator.clipboard.writeText('[[RESP]]Xin chào từ Mock Gemini![[/RESP]]');
      });
      msgBox.appendChild(resp);
      history.replaceState({}, '', '/app/mockconv123456');
    });
  </script>
</body></html>"#;

        let usage_html = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Gemini Usage Mock</title></head>
<body>
  <section data-usage-island-root>
    <h1>Usage</h1><span>PRO</span>
    <ul>
      <li data-testid="current-usage"><strong>Current usage</strong><strong>25% used</strong><span>Resets at 19:00</span></li>
    </ul>
  </section>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                let usage = usage_html.to_string();
                tokio::spawn(async move {
                    let req_head = read_full_http_request(&mut sock).await;
                    let line = req_head.lines().next().unwrap_or("");
                    let (ctype, body) = if line.contains("StreamGenerate") {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        ("application/json", r#"{"ok":true}"#.to_string())
                    } else if line.starts_with("GET /usage") {
                        ("text/html; charset=utf-8", usage)
                    } else {
                        ("text/html; charset=utf-8", app)
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "mock", Some("Mock"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "mock".into(),
                conversation_key: Some("c1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 10_000,
            hard_timeout_ms: 20_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        // 1. Model Discovery (đóng tab sau khi quét giống WebTurnEngine::refresh_models).
        let models = adapter.discover_models(&surface).await.expect("models");
        assert_eq!(models[0].slug, "auto");
        assert_eq!(models[0].priority, 0);
        assert!(models.iter().any(|m| m.slug == "suy-lu-n-s-u"
            || m.display_name.contains("Suy luận sâu")
            || m.remote_model_id.as_deref() == Some("neon")));
        host.release_surface(&surface.surface_id, false)
            .await
            .expect("release discovery surface");

        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "mock".into(),
                conversation_key: Some("c1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("turn surface");

        // 2. Run Text Turn (0-click Auto fast-path + StreamGenerate + Clipboard salvage).
        let out = adapter
            .run_text_turn(
                &surface,
                WebTextTurnInput {
                    prompt: "Chào bạn!".into(),
                    model_slug: "auto".into(),
                    reasoning_effort: None,
                    conversation_key: Some("c1".into()),
                    existing_conversation_id: None,
                    documents: vec![],
                    fallback_prompt_without_documents: None,
                    force_reload_conversation: false,
                    assistant_mode: false,
                    use_saved_chats: true,
                },
            )
            .await
            .expect("run turn");
        assert_eq!(out.extraction_source, "clipboard-copy");
        assert!(out.raw_response.contains("Xin chào từ Mock Gemini!"));
        assert_eq!(out.conversation_id.as_deref(), Some("mockconv123456"));

        // 3. Usage Limit Check.
        let usage = adapter.check_usage_limit(&surface).await.expect("usage");
        assert_eq!(usage.plan_name.as_deref(), Some("Gemini Pro"));
        assert!(!usage.exhausted);
        assert!(usage.summary.contains("25% used"));

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_image_generation_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-img-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Image Mock</title></head>
<body>
  <div id="messages"></div>
  <input type="file" accept="image/*" style="display:block;" />
  <rich-textarea><div class="ql-editor" contenteditable="true" role="textbox" style="width:320px;height:60px;"></div></rich-textarea>
  <button aria-label="Send message" class="send-button" type="button">Send</button>
  <script>
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2k0AAAAASUVORK5CYII=';
    document.querySelector('.send-button').addEventListener('click', () => {
      const box = document.getElementById('messages');
      const mr = document.createElement('model-response');
      mr.innerHTML = `<generated-image><img src="${tinyPng}" width="1" height="1" /></generated-image>`;
      box.appendChild(mr);
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "img", Some("Img"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "img".into(),
                conversation_key: Some("img1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 8_000,
            hard_timeout_ms: 15_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let out = adapter
            .generate_image(
                &surface,
                ImageTurnInput {
                    prompt: "Một chú mèo tối giản".into(),
                    profile_id: Some("img".into()),
                    size: Some("1024x1024".into()),
                    aspect_ratio: None,
                    reference_images: vec![],
                    model_slug: None,
                },
            )
            .await
            .expect("generate image");
        assert_eq!(out.mime_type, "image/png");
        assert!(!out.bytes.is_empty());

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_image_studio_vi_ui_and_hidden_send_button() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-studio-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        // Mô phỏng giao diện Image Studio ("Hình ảnh") tiếng Việt mới:
        // - Có một nút .send-button ẩn phía trước (dễ làm document.querySelector miss).
        // - Composer nằm chung container với chip "+", "Hình ảnh", dropdown "Định dạng", mic và nút tròn ↑ không có class .send-button cũ.
        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Image Studio Mock</title></head>
<body>
  <div id="messages"></div>
  <button class="send-button" aria-label="Send message" style="display:none;" type="button">Hidden</button>
  <div id="studio-composer" style="width:520px;border:1px solid #888;padding:12px;">
    <div data-test-id="prompt-input" contenteditable="true" role="textbox" style="width:490px;height:64px;"></div>
    <div style="display:flex;justify-content:space-between;align-items:center;margin-top:8px;">
      <div style="display:flex;gap:8px;">
        <button aria-label="Thêm tệp" type="button">+</button>
        <button aria-label="Bỏ chọn Hình ảnh" type="button">Hình ảnh</button>
      </div>
      <div style="display:flex;gap:8px;">
        <button aria-label="Định dạng" aria-haspopup="menu" type="button">Định dạng</button>
        <button aria-label="Ghi âm" type="button">Mic</button>
        <button id="studio-go" type="button" style="width:36px;height:36px;border-radius:18px;">↑</button>
      </div>
    </div>
  </div>
  <script>
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2k0AAAAASUVORK5CYII=';
    document.getElementById('studio-go').addEventListener('click', () => {
      const box = document.querySelector('[data-test-id="prompt-input"]');
      box.textContent = '';
      const messages = document.getElementById('messages');
      const wrap = document.createElement('div');
      wrap.setAttribute('data-testid', 'image-media-container');
      wrap.innerHTML = `<img src="${tinyPng}" width="1" height="1" />`;
      messages.appendChild(wrap);
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "studio", Some("Studio"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "studio".into(),
                conversation_key: Some("studio1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 8_000,
            hard_timeout_ms: 15_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let out = adapter
            .generate_image(
                &surface,
                ImageTurnInput {
                    prompt: "Phong cảnh mùa đông dạng thủy mặc".into(),
                    profile_id: Some("studio".into()),
                    size: Some("1024x1024".into()),
                    aspect_ratio: Some("4:3".into()),
                    reference_images: vec![],
                    model_slug: None,
                },
            )
            .await
            .expect("generate image studio");
        assert_eq!(out.mime_type, "image/png");
        assert!(!out.bytes.is_empty());

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_image_submit_fails_fast_when_unconfirmed() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-failfast-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Unconfirmed Mock</title></head>
<body>
  <div data-test-id="prompt-input" contenteditable="true" role="textbox" style="width:320px;height:60px;">Nội dung chưa gửi</div>
  <button aria-label="Gửi" type="button" style="width:40px;height:40px;">↑</button>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "ff", Some("FF"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "ff".into(),
                conversation_key: Some("ff1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 8_000,
            hard_timeout_ms: 15_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url.clone()),
        });
        let (session, _) = adapter
            .get_or_connect_session_pub(&surface)
            .await
            .expect("session");
        session
            .navigate(&format!("{base_url}/app"), Duration::from_secs(10))
            .await
            .expect("nav");
        let driver = HumanInteractionDriver::new(HumanInteractionProfileName::Instant);
        let started = Instant::now();
        let app_url = format!("{base_url}/app");
        let err = image::submit_image_prompt(
            &session,
            &driver,
            "test-profile",
            "Tạo ảnh test",
            image::ImageSubmitBaseline {
                img_count: 0,
                response_count: 0,
                url: &app_url,
            },
            Duration::from_millis(2_600),
        )
        .await
        .expect_err("must fail fast");
        assert!(started.elapsed() < Duration::from_secs(6));
        let msg = err.to_string();
        assert!(
            msg.contains("Không thể xác nhận prompt tạo ảnh đã gửi lên Gemini"),
            "unexpected err: {msg}"
        );
        assert!(msg.contains("clickAttempted=true"), "unexpected err: {msg}");
        assert!(
            msg.contains("domClickFallback=true"),
            "unexpected err: {msg}"
        );

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_image_cross_origin_remote_url_fallback() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-xorigin-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }
        // Server ảnh ở origin khác KHÔNG gửi Access-Control-Allow-Origin để ép cả fetch và canvas lỗi CORS/SecurityError.
        let img_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind img");
        let img_port = img_listener.local_addr().expect("img addr").port();
        let img_url = format!("http://127.0.0.1:{img_port}/cross-origin.png");
        use base64::Engine;
        let png_bytes = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAXklEQVR4nO3PMQ0AMAzAsEIf9ILYYVWKESTzjhsd8KsBrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BrQGtAa0BbQEfPgFpLSbCLgAAAABJRU5ErkJggg==")
            .expect("decode png");
        let png_for_srv = png_bytes.clone();
        let img_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = img_listener.accept().await else {
                    break;
                };
                let body = png_for_srv.clone();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let app_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind app");
        let app_port = app_listener.local_addr().expect("app addr").port();
        let base_url = format!("http://localhost:{app_port}");
        let app_html = format!(
            r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Cross Origin Mock</title></head>
<body>
  <div id="messages"></div>
  <div data-test-id="prompt-input" contenteditable="true" role="textbox" style="width:320px;height:60px;"></div>
  <button aria-label="Gửi" type="button" style="width:40px;height:40px;">↑</button>
  <script>
    document.querySelector('button[aria-label="Gửi"]').addEventListener('click', () => {{
      document.querySelector('[data-test-id="prompt-input"]').textContent = '';
      const wrap = document.createElement('div');
      wrap.setAttribute('data-testid', 'image-media-container');
      wrap.innerHTML = '<img src="{img_url}" style="width:128px;height:128px;" />';
      document.getElementById('messages').appendChild(wrap);
    }});
  </script>
</body></html>"#
        );
        let app_srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = app_listener.accept().await else {
                    break;
                };
                let app = app_html.clone();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "xo", Some("XO"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "xo".into(),
                conversation_key: Some("xo1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 8_000,
            hard_timeout_ms: 15_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let out = adapter
            .generate_image(
                &surface,
                ImageTurnInput {
                    prompt: "Thử tải ảnh cross-origin".into(),
                    profile_id: Some("xo".into()),
                    size: Some("1024x1024".into()),
                    aspect_ratio: None,
                    reference_images: vec![],
                    model_slug: None,
                },
            )
            .await
            .expect("cross-origin fallback should succeed");
        assert_eq!(out.mime_type, "image/png");
        assert_eq!(out.bytes, png_bytes);

        host.shutdown().await;
        app_srv.abort();
        img_srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_waits_for_delayed_mode_picker_helium_and_neon() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-delay-{}", Uuid::new_v4()));
        if select_best_browser(&tmp).is_none() {
            return;
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Delay Mock</title></head>
<body>
  <div id="picker-host"></div>
  <div id="menu-host"></div>
  <script>
    setTimeout(() => {
      const host = document.getElementById('picker-host');
      host.innerHTML = '<button id="mode-btn" data-test-id="bard-mode-menu-button" type="button" style="width:120px;height:36px;"><span data-test-id="logo-pill-label-container"><span class="picker-primary-text">Auto</span></span></button>';
      const btn = host.querySelector('button');
      btn.addEventListener('click', () => {
        const mh = document.getElementById('menu-host');
        mh.innerHTML = '<div role="menu" data-open="" aria-labelledby="mode-btn"><button role="menuitemradio" data-mode-id="auto">Auto</button><button role="menuitemradio" data-mode-id="helium">Helium</button><button role="menuitemradio" data-mode-id="neon">Neon</button></div>';
        mh.querySelectorAll('[role="menuitemradio"]').forEach((item) => {
          item.addEventListener('click', () => {
            btn.querySelector('.picker-primary-text').textContent = item.textContent;
            mh.innerHTML = '';
          });
        });
      });
    }, 450);
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "delay", Some("Delay"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "delay".into(),
                conversation_key: Some("d1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let session = CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default())
            .await
            .expect("connect");
        session
            .enable_domains(true, true, false, false)
            .await
            .expect("domains");
        let driver = HumanInteractionDriver::new(HumanInteractionProfileName::Instant);

        // Kiểm tra gemini/helium khi nút Mode Picker hydrate trễ 450ms.
        session
            .navigate(&format!("{base_url}/app"), Duration::from_secs(5))
            .await
            .expect("nav helium");
        let res_helium = GeminiCapabilityPicker::ensure_capability(
            &session,
            &driver,
            &GeminiCapabilityTarget {
                model_slug: "gemini/helium".into(),
                reasoning_effort: None,
            },
            "delay",
        )
        .await
        .expect("helium should succeed");
        assert!(res_helium.model_selected);
        assert!(!res_helium.fast_path_hit);

        // Kiểm tra gemini/neon trên tab mới riêng hydrate trễ 450ms.
        let surface_neon = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "delay".into(),
                conversation_key: Some("d2".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface neon");
        let session_neon =
            CdpPageSession::connect(&surface_neon.cdp_ws_url, CdpSessionConfig::default())
                .await
                .expect("connect neon");
        session_neon
            .enable_domains(true, true, false, false)
            .await
            .expect("domains neon");
        session_neon
            .navigate(&format!("{base_url}/app?t=2"), Duration::from_secs(5))
            .await
            .expect("nav neon");
        let res_neon = GeminiCapabilityPicker::ensure_capability(
            &session_neon,
            &driver,
            &GeminiCapabilityTarget {
                model_slug: "gemini/neon".into(),
                reasoning_effort: None,
            },
            "delay",
        )
        .await
        .expect("neon should succeed");
        assert!(res_neon.model_selected);
        assert!(!res_neon.fast_path_hit);

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_prefers_footer_copy_over_multiple_svg_code_blocks() {
        let Some(_) = hub_browser_host::select_best_browser(&std::env::temp_dir()) else {
            eprintln!("Bỏ qua mock test SVG copy: máy không có Chrome/Brave/Edge");
            return;
        };
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-gem-svgcopy-{}", uuid::Uuid::new_v4()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");
        let app_html = r#"<!doctype html><html><body>
  <model-response>
    <message-content>
      <div class="markdown-main-panel">
        <code-block>
          <div class="code-block-decoration"><button data-testid="gem-copy-button" aria-label="Copy code">Copy SVG 1</button></div>
          <pre>```svg
&lt;svg viewBox="0 0 32 32"&gt;&lt;circle cx="16" cy="16" r="14"/&gt;&lt;/svg&gt;
```</pre>
        </code-block>
        <code-block>
          <div class="code-block-decoration"><button data-testid="gem-copy-button" aria-label="Copy code">Copy SVG 2</button></div>
          <pre>```svg
&lt;svg viewBox="0 0 64 64"&gt;&lt;rect width="64" height="64"/&gt;&lt;/svg&gt;
```</pre>
        </code-block>
        <div class="svg-preview"><svg width="48" height="48" viewBox="0 0 48 48"><circle cx="24" cy="24" r="20"/></svg></div>
      </div>
    </message-content>
    <copy-button><button data-testid="response-copy-button" aria-label="Copy response">Copy all</button></copy-button>
  </model-response>
  <script>
    const fullEnvelope = "[[RESP]]\nĐã kiểm tra xong 2 biểu tượng SVG.\n[[/RESP]]";
    document.querySelectorAll('[data-testid="gem-copy-button"]').forEach((b) => {
      b.addEventListener('click', () => {
        navigator.clipboard.writeText("```svg\n<svg viewBox=\"0 0 32 32\"></svg>\n```");
      });
    });
    document.querySelector('[data-testid="response-copy-button"]').addEventListener('click', () => {
      setTimeout(() => {
        navigator.clipboard.writeText(fullEnvelope);
      }, 150);
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{app}",
                        app.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "svgtest", Some("SvgTest"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "svgtest".into(),
                conversation_key: Some("s1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");
        let session = CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default())
            .await
            .expect("connect");
        session
            .enable_domains(true, true, false, false)
            .await
            .expect("domains");
        session
            .navigate(&format!("{base_url}/app"), Duration::from_secs(5))
            .await
            .expect("nav");
        let _ = install_clipboard_salvage(&session, Some(&base_url), true, Duration::from_secs(2))
            .await;

        let copied = observer::try_copy_latest_response(&session)
            .await
            .expect("should salvage footer copy after 150ms delay");
        assert!(
            copied.contains("[[RESP]]") && copied.contains("[[/RESP]]"),
            "phải chọn footerCopyBtn thay vì mảnh SVG cụt, nhận được: {copied}"
        );
        assert!(!copied.trim_start().starts_with("```svg"));

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_inserts_into_strict_lexical_via_paste_event_and_clears_between_turns()
    {
        let Some(_) = hub_browser_host::select_best_browser(&std::env::temp_dir()) else {
            eprintln!("Bỏ qua mock test strict Lexical: máy không có Chrome/Brave/Edge");
            return;
        };
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-slex-{}", uuid::Uuid::new_v4()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        // Mô phỏng chính xác hành vi React Lexical thực tế trên Gemini Windows:
        // - `Input.insertText` nhiều dòng và `execCommand('insertText')` nhiều dòng bị bỏ qua.
        // - `el.textContent = ''` bị revert về `editorState` cũ (gây cộng dồn +10 chars qua các lượt).
        // - Chỉ xóa được `editorState` qua phím `selectAll` + `Backspace` (trusted keydown).
        // - Chỉ chèn nhiều dòng được qua `ClipboardEvent('paste')` (`text/plain`).
        let strict_lexical_html = r#"<!doctype html><html><body>
  <div data-test-id="prompt-input" contenteditable="true" role="textbox" style="width:400px;height:120px;display:block;white-space:pre-wrap">stale 25 chars already in</div>
  <script>
    const ed = document.querySelector('[data-test-id="prompt-input"]');
    let editorState = 'stale 25 chars already in';
    let selectedAll = false;
    let syncing = false;
    const syncDom = () => {
      syncing = true;
      ed.textContent = editorState;
      queueMicrotask(() => { syncing = false; });
    };
    syncDom();

    ed.addEventListener('keydown', (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
        selectedAll = true;
        return;
      }
      if (e.key === 'Backspace') {
        e.preventDefault();
        if (selectedAll) {
          editorState = '';
          selectedAll = false;
        } else {
          editorState = editorState.slice(0, -1);
        }
        syncDom();
      }
    });

    ed.addEventListener('beforeinput', (e) => {
      if (e.inputType === 'insertText' && typeof e.data === 'string' && e.data.includes('\n')) {
        e.preventDefault();
      } else if (e.inputType === 'insertText' && typeof e.data === 'string') {
        e.preventDefault();
        editorState += e.data;
        syncDom();
      }
    });

    ed.addEventListener('paste', (e) => {
      const txt = e.clipboardData ? e.clipboardData.getData('text/plain') : '';
      if (!txt) return;
      e.preventDefault();
      if (selectedAll) {
        editorState = txt;
        selectedAll = false;
      } else {
        editorState += txt;
      }
      syncDom();
    });

    const origExec = document.execCommand.bind(document);
    document.execCommand = (cmd, ui, val) => {
      if (cmd === 'insertText' && typeof val === 'string' && val.includes('\n')) {
        return false;
      }
      return origExec(cmd, ui, val);
    };

    const observer = new MutationObserver(() => {
      if (!syncing && ed.textContent !== editorState) {
        syncDom();
      }
    });
    observer.observe(ed, { childList: true, subtree: true, characterData: true });
  </script>
</body></html>"#;

        let body_html = strict_lexical_html.to_string();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = body_html.clone();
                tokio::spawn(async move {
                    let _ = read_full_http_request(&mut sock).await;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "slex", Some("StrictLex"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "slex".into(),
                conversation_key: Some("slex-1".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");
        let session = CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default())
            .await
            .expect("connect");
        session
            .enable_domains(true, true, false, false)
            .await
            .expect("domains");
        session
            .navigate(&format!("{base_url}/lexical"), Duration::from_secs(5))
            .await
            .expect("nav lexical");

        let driver = HumanInteractionDriver::new(HumanInteractionProfileName::Balanced);

        // Turn 1: prompt vừa (~606 ký tự, nhiều dòng -> đi vào PasteHybrid rồi fallback paste_event)
        let mut p1 = "Dòng mở đầu Turn 1\n".repeat(31);
        while p1.chars().count() < 606 {
            p1.push('a');
        }
        driver
            .insert_text(
                &session,
                GEMINI_COMPOSER,
                &p1,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await
            .expect("strict lexical turn 1 (606 chars) phải chèn đủ qua paste_event");

        let len1: usize = session
            .eval_json(
                r#"document.querySelector('[data-test-id="prompt-input"]').textContent.length"#,
                Duration::from_secs(2),
            )
            .await
            .expect("len1");
        assert_eq!(len1, p1.chars().count(), "không được cộng dồn stale text");

        // Turn 2: prompt dài (~5200 ký tự, nhiều dòng -> BulkInsert fallback paste_event)
        let p2 = (0..80)
            .map(|i| format!("Turn 2 dòng #{i}: kiểm tra xóa sạch EditorState trước khi dán dài."))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(p2.chars().count() > 5_000);
        driver
            .insert_text(
                &session,
                GEMINI_COMPOSER,
                &p2,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await
            .expect("strict lexical turn 2 (>5000 chars) phải xóa sạch và chèn đủ 1x");

        let len2: usize = session
            .eval_json(
                r#"document.querySelector('[data-test-id="prompt-input"]').textContent.length"#,
                Duration::from_secs(2),
            )
            .await
            .expect("len2");
        assert_eq!(len2, p2.chars().count(), "không được nhân đôi prompt 2x");

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_retained_tab_with_query_url_never_returns_previous_response() {
        let Some(_) = hub_browser_host::select_best_browser(&std::env::temp_dir()) else {
            eprintln!("Bỏ qua mock test retained tab: máy không có Chrome/Brave/Edge");
            return;
        };
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-gem-retain-{}", uuid::Uuid::new_v4()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Retained Mock</title></head>
<body>
  <button data-test-id="bard-mode-menu-button" type="button">
    <span data-test-id="logo-pill-label-container"><span class="picker-primary-text">Auto</span></span>
  </button>
  <div id="messages"></div>
  <rich-textarea><div class="ql-editor" contenteditable="true" role="textbox" style="width:320px;height:60px;border:1px solid #999;"></div></rich-textarea>
  <button aria-label="Send message" class="send-button" type="button">Send</button>
  <script>
    window.__pageLoadCount = (window.__pageLoadCount || 0) + 1;
    let turnNum = 0;
    document.querySelector('.send-button').addEventListener('click', () => {
      turnNum += 1;
      const currentTurn = turnNum;
      const editor = document.querySelector('.ql-editor');
      const prompt = editor.innerText || editor.textContent || '';
      editor.replaceChildren();
      if (currentTurn === 2) {
        // Cố tình thay đổi nhẹ DOM của phản hồi cũ trước khi StreamGenerate của lượt 2 khởi phát.
        const oldPanel = document.querySelector('#resp-1 .markdown-main-panel');
        if (oldPanel) {
          oldPanel.setAttribute('data-touched', '1');
        }
        setTimeout(() => {
          fetch('/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate', { method: 'POST', body: prompt });
          const msgBox = document.getElementById('messages');
          const resp = document.createElement('model-response');
          resp.innerHTML = `
            <message-content id="resp-2">
              <div class="markdown-main-panel" id="panel-2">
                <p>[[RESP]]Tra loi luot 2[[/RESP]]</p>
              </div>
            </message-content>
            <copy-button><button aria-label="Copy response" type="button">Copy</button></copy-button>`;
          resp.querySelector('copy-button button').addEventListener('click', () => {
            navigator.clipboard.writeText('[[RESP]]Tra loi luot 2[[/RESP]]');
          });
          msgBox.appendChild(resp);
        }, 300);
        return;
      }
      fetch('/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate', { method: 'POST', body: prompt });
      const msgBox = document.getElementById('messages');
      const resp = document.createElement('model-response');
      resp.id = 'resp-1';
      resp.innerHTML = `
        <message-content>
          <div class="markdown-main-panel" id="panel-1">
            <p>[[RESP]]Tra loi luot 1[[/RESP]]</p>
          </div>
        </message-content>
        <copy-button><button aria-label="Copy response" type="button">Copy</button></copy-button>`;
      resp.querySelector('copy-button button').addEventListener('click', () => {
        navigator.clipboard.writeText('[[RESP]]Tra loi luot 1[[/RESP]]');
      });
      msgBox.appendChild(resp);
      history.replaceState({}, '', '/u/0/app/conv999888?hl=vi');
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let req_head = read_full_http_request(&mut sock).await;
                    let line = req_head.lines().next().unwrap_or("");
                    let (ctype, body) = if line.contains("StreamGenerate") {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        ("application/json", r#"{"ok":true}"#.to_string())
                    } else {
                        ("text/html; charset=utf-8", app)
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "ret", Some("Retained"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "ret".into(),
                conversation_key: Some("k-ret".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 10_000,
            hard_timeout_ms: 20_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let out1 = adapter
            .run_text_turn(
                &surface,
                WebTextTurnInput {
                    prompt: "Luot 1".into(),
                    model_slug: "auto".into(),
                    reasoning_effort: None,
                    conversation_key: Some("k-ret".into()),
                    existing_conversation_id: None,
                    documents: vec![],
                    fallback_prompt_without_documents: None,
                    force_reload_conversation: false,
                    assistant_mode: false,
                    use_saved_chats: true,
                },
            )
            .await
            .expect("turn 1");
        assert!(out1.raw_response.contains("Tra loi luot 1"));
        assert_eq!(out1.conversation_id.as_deref(), Some("conv999888"));

        let out2 = adapter
            .run_text_turn(
                &surface,
                WebTextTurnInput {
                    prompt: "Luot 2".into(),
                    model_slug: "auto".into(),
                    reasoning_effort: None,
                    conversation_key: Some("k-ret".into()),
                    existing_conversation_id: Some("conv999888".into()),
                    documents: vec![],
                    fallback_prompt_without_documents: None,
                    force_reload_conversation: false,
                    assistant_mode: false,
                    use_saved_chats: true,
                },
            )
            .await
            .expect("turn 2");
        assert!(
            out2.raw_response.contains("Tra loi luot 2"),
            "turn 2 phải trả đúng phản hồi mới, không được lặp turn 1: {}",
            out2.raw_response
        );

        let (session, _) = adapter
            .get_or_connect_session_pub(&surface)
            .await
            .expect("session");
        let load_count: u64 = session
            .eval_json("window.__pageLoadCount || 0", Duration::from_secs(2))
            .await
            .expect("load count");
        assert_eq!(
            load_count, 1,
            "tab retained /u/0/app/<id>?hl=vi không được bị reload"
        );

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_attaches_image_via_image_input_and_waits_for_loading() {
        let Some(_) = hub_browser_host::select_best_browser(&std::env::temp_dir()) else {
            eprintln!("Bỏ qua mock test image attach: máy không có Chrome/Brave/Edge");
            return;
        };
        let tmp = std::env::temp_dir().join(format!("codex-hub-gem-timg-{}", uuid::Uuid::new_v4()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html>
<html lang="vi"><head><meta charset="utf-8"><title>Gemini Image Attach Mock</title></head>
<body>
  <button data-test-id="bard-mode-menu-button" type="button">
    <span data-test-id="logo-pill-label-container"><span class="picker-primary-text">Auto</span></span>
  </button>
  <button aria-label="Upload &amp; tools" type="button" id="upload-btn">Upload</button>
  <div id="attach-host"></div>
  <div id="messages"></div>
  <rich-textarea><div class="ql-editor" contenteditable="true" role="textbox" style="width:320px;height:60px;"></div></rich-textarea>
  <button aria-label="Send message" class="send-button" type="button" id="send-btn">Send</button>
  <script>
    window.__imageAttached = false;
    window.__submittedAfterReady = false;
    let uploadReady = false;

    document.getElementById('upload-btn').addEventListener('click', () => {
      if (document.getElementById('img-input')) return;
      const inp = document.createElement('input');
      inp.id = 'img-input';
      inp.type = 'file';
      inp.accept = 'image/*';
      inp.style.display = 'none';
      inp.addEventListener('change', () => {
        if (!inp.files || inp.files.length === 0) return;
        window.__imageAttached = true;
        const sendBtn = document.getElementById('send-btn');
        sendBtn.disabled = true;
        const host = document.getElementById('attach-host');
        host.innerHTML = '<span class="gem-attachment-content loading">Đang tải ảnh...</span>';
        setTimeout(() => {
          uploadReady = true;
          host.innerHTML = '<uploader-file-preview>shot.png</uploader-file-preview>';
          sendBtn.disabled = false;
        }, 350);
      });
      document.body.appendChild(inp);
    });

    document.getElementById('send-btn').addEventListener('click', () => {
      if (document.getElementById('send-btn').disabled) return;
      window.__submittedAfterReady = uploadReady;
      const editor = document.querySelector('.ql-editor');
      const prompt = editor.innerText || editor.textContent || '';
      editor.replaceChildren();
      fetch('/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate', { method: 'POST', body: prompt });
      const resp = document.createElement('model-response');
      resp.innerHTML = '<message-content><div class="markdown-main-panel"><p>[[RESP]]Da nhan anh thanh cong[[/RESP]]</p></div></message-content><copy-button><button aria-label="Copy response" type="button">Copy</button></copy-button>';
      resp.querySelector('copy-button button').addEventListener('click', () => {
        navigator.clipboard.writeText('[[RESP]]Da nhan anh thanh cong[[/RESP]]');
      });
      document.getElementById('messages').appendChild(resp);
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let req_head = read_full_http_request(&mut sock).await;
                    let line = req_head.lines().next().unwrap_or("");
                    let (ctype, body) = if line.contains("StreamGenerate") {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        ("application/json", r#"{"ok":true}"#.to_string())
                    } else {
                        ("text/html; charset=utf-8", app)
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "timg", Some("TurnImg"))
            .expect("profile");
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "timg".into(),
                conversation_key: Some("k-timg".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 10_000,
            hard_timeout_ms: 20_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let out = adapter
            .run_text_turn(
                &surface,
                WebTextTurnInput {
                    prompt: "Phân tích ảnh này".into(),
                    model_slug: "auto".into(),
                    reasoning_effort: None,
                    conversation_key: Some("k-timg".into()),
                    existing_conversation_id: None,
                    documents: vec![hub_core::NormalizedDocumentAttachment {
                        name: "shot.png".into(),
                        mime_type: "image/png".into(),
                        bytes: png_bytes,
                        kind: Some("input_image".into()),
                        original_chars: None,
                    }],
                    fallback_prompt_without_documents: None,
                    force_reload_conversation: false,
                    assistant_mode: false,
                    use_saved_chats: true,
                },
            )
            .await
            .expect("text turn with image");
        assert!(out.raw_response.contains("Da nhan anh thanh cong"));

        let (session, _) = adapter
            .get_or_connect_session_pub(&surface)
            .await
            .expect("session");
        let attached: bool = session
            .eval_json("Boolean(window.__imageAttached)", Duration::from_secs(2))
            .await
            .expect("attached");
        let submitted_after_ready: bool = session
            .eval_json(
                "Boolean(window.__submittedAfterReady)",
                Duration::from_secs(2),
            )
            .await
            .expect("ready");
        assert!(
            attached,
            "phải gắn ảnh qua GEMINI_IMAGE_FILE_INPUT sau khi mở menu Upload & tools"
        );
        assert!(
            submitted_after_ready,
            "phải chờ loading xong và preview hiện mới submit"
        );

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn live_mock_gemini_prefers_visible_composer_and_narrow_header_mode_picker() {
        let Some(_) = hub_browser_host::select_best_browser(&std::env::temp_dir()) else {
            return;
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let base_url = format!("http://127.0.0.1:{port}");

        let app_html = r#"<!doctype html><html><body>
  <!-- Bản sao desktop bị ẩn (display: none) đứng TRƯỚC trong DOM -->
  <div style="display:none">
    <rich-textarea><div class="ql-editor" contenteditable="true" role="textbox"></div></rich-textarea>
    <button data-test-id="bard-mode-menu-button" type="button">
      <span data-test-id="logo-pill-label-container"><span class="picker-primary-text">Auto</span></span>
    </button>
  </div>

  <!-- Header thu gọn khi cửa sổ hẹp -->
  <header>
    <button data-test-id="mobile-mode-menu-button" id="narrow-picker" type="button" aria-haspopup="menu" aria-label="Select model">
      <span data-test-id="logo-pill-label-container"><span class="picker-primary-text" id="narrow-label">Auto</span></span>
    </button>
  </header>

  <div id="messages"></div>
  <rich-textarea><div class="ql-editor" id="visible-editor" contenteditable="true" role="textbox" style="min-height:40px;width:400px;border:1px solid #ccc;"></div></rich-textarea>
  <button aria-label="Send message" class="send-button" type="button" id="send-btn">Send</button>
  <script>
    window.__selectedMode = 'auto';
    document.getElementById('narrow-picker').addEventListener('click', () => {
      if (document.querySelector('gem-menu[data-test-id="gem-mode-menu"]')) return;
      const menu = document.createElement('gem-menu');
      menu.setAttribute('data-test-id', 'gem-mode-menu');
      menu.setAttribute('role', 'menu');
      menu.setAttribute('data-visible', 'true');
      menu.innerHTML = `
        <gem-menu-item role="menuitemradio" data-mode-id="auto" aria-checked="true"><span class="label">Auto</span></gem-menu-item>
        <gem-menu-item role="menuitemradio" data-mode-id="helium" aria-checked="false"><span class="label">Helium</span></gem-menu-item>
      `;
      menu.querySelector('[data-mode-id="helium"]').addEventListener('click', () => {
        window.__selectedMode = 'helium';
        document.getElementById('narrow-label').textContent = 'Helium';
        menu.remove();
      });
      document.body.appendChild(menu);
    });
    document.getElementById('send-btn').addEventListener('click', () => {
      const editor = document.getElementById('visible-editor');
      const prompt = editor.innerText || editor.textContent || '';
      editor.replaceChildren();
      fetch('/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate', { method: 'POST', body: prompt });
      const resp = document.createElement('model-response');
      resp.innerHTML = '<message-content><div class="markdown-main-panel"><p>[[RESP]]OK responsive[[/RESP]]</p></div></message-content><copy-button><button aria-label="Copy response" type="button">Copy</button></copy-button>';
      resp.querySelector('copy-button button').addEventListener('click', () => {
        navigator.clipboard.writeText('[[RESP]]OK responsive[[/RESP]]');
      });
      document.getElementById('messages').appendChild(resp);
    });
  </script>
</body></html>"#;

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let app = app_html.to_string();
                tokio::spawn(async move {
                    let req_head = read_full_http_request(&mut sock).await;
                    let line = req_head.lines().next().unwrap_or("");
                    let (ctype, body) = if line.contains("StreamGenerate") {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        ("application/json", r#"{"ok":true}"#.to_string())
                    } else {
                        ("text/html; charset=utf-8", app)
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let tmp = std::env::temp_dir().join(format!("gemini_resp_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let cfg = hub_core::HubConfig::default();
        let host = hub_browser_host::ManagedChromeHost::new(
            hub_browser_host::ManagedChromeHostConfig::new(&tmp, cfg),
        );
        host.profiles()
            .create_profile(ProviderId::Gemini, "resp", Some("Responsive"))
            .expect("profile");
        let surface = host
            .acquire_surface(hub_core::SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "resp".into(),
                conversation_key: Some("k-resp".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("surface");

        let adapter = GeminiAdapter::with_config(GeminiAdapterConfig {
            idle_timeout_ms: 10_000,
            hard_timeout_ms: 20_000,
            interaction_profile: HumanInteractionProfileName::Instant,
            use_temporary_chat_when_ephemeral: false,
            custom_base_url: Some(base_url),
        });

        let out = adapter
            .run_text_turn(
                &surface,
                WebTextTurnInput {
                    prompt: "Test responsive narrow layout".into(),
                    model_slug: "helium".into(),
                    reasoning_effort: None,
                    conversation_key: Some("k-resp".into()),
                    existing_conversation_id: None,
                    documents: vec![],
                    fallback_prompt_without_documents: None,
                    force_reload_conversation: false,
                    assistant_mode: false,
                    use_saved_chats: true,
                },
            )
            .await
            .expect("responsive turn");
        assert!(out.raw_response.contains("OK responsive"));

        let (session, _) = adapter
            .get_or_connect_session_pub(&surface)
            .await
            .expect("session");
        let selected: String = session
            .eval_json(
                "String(window.__selectedMode || '')",
                Duration::from_secs(2),
            )
            .await
            .expect("selected");
        assert_eq!(selected, "helium");

        host.shutdown().await;
        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builds_long_prompt_txt_attachment_and_preserves_resp_reminder() {
        let prompt = format!(
            "\n# PLAN TRIỂN KHAI\n{}\n\n(Nhắc nhẹ: [[RESP]]...[[/RESP]])",
            "Nội dung chi tiết. ".repeat(600)
        );
        let (doc, short_prompt) = build_long_prompt_attachment(&prompt);
        assert_eq!(doc.name, "prompt-content.txt");
        assert_eq!(doc.mime_type, "text/plain");
        assert_eq!(doc.kind.as_deref(), Some("input_file"));
        assert_eq!(doc.original_chars, Some(prompt.chars().count()));
        assert_eq!(doc.bytes, prompt.as_bytes());
        assert!(short_prompt.contains("prompt-content.txt"));
        assert!(short_prompt.contains("# PLAN TRIỂN KHAI"));
        assert!(short_prompt.contains("[[RESP]]"));
        assert!(short_prompt.contains("[[/RESP]]"));
        assert!(short_prompt.contains("[[CALL]]"));
        assert!(short_prompt.contains("[[PATCH]]"));
        assert!(short_prompt.chars().count() < 1_000);

        let plain_prompt = "Chỉ là văn bản dài không dùng envelope.".repeat(400);
        let (_, plain_short) = build_long_prompt_attachment(&plain_prompt);
        assert!(plain_short.contains("prompt-content.txt"));
        assert!(!plain_short.contains("[[RESP]]"));

        let docs = vec![
            doc,
            hub_core::NormalizedDocumentAttachment {
                name: "img.png".to_string(),
                mime_type: "image/png".to_string(),
                bytes: vec![1, 2, 3],
                kind: Some("input_image".to_string()),
                original_chars: None,
            },
        ];
        assert_eq!(count_non_image_documents(&docs), 1);
    }

    #[test]
    fn long_prompt_attach_threshold_avoids_attaching_normal_turns() {
        const {
            assert!(GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS >= 28_000);
            assert!(GEMINI_LONG_PROMPT_ATTACH_THRESHOLD_CHARS < GEMINI_COMPOSER_HARD_LIMIT_CHARS);
            assert!(GEMINI_COMPOSER_HARD_LIMIT_CHARS <= 32_000);
        }
        assert!(crate::selectors::GEMINI_ANY_FILE_INPUT.contains("input[type=\"file\"]"));
    }
}
