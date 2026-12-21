//! Adapter Google AI Studio (`aistudio.google.com`):
//! Text turn (bơm nhanh DOM cho prompt dài tránh treo `cdkTextareaAutosize`, tách `thought-panel`),
//! Model Discovery, và Parallel `SpeechSynthesisProvider` qua `SpeechSlotPool`.

pub mod slot_pool;
pub mod speech;

use async_trait::async_trait;
use hub_cdp::{
    block_downloads, CdpPageSession, CdpSessionConfig, HumanInteractionDriver,
    HumanInteractionProfileName, InsertTextOptions,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider, ProviderId,
    SpeechSynthesisProvider, SpeechTurnInput, SpeechTurnOutput, TurnTimingBreakdown,
    WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use hub_protocol::html_to_clean_markdown;
use slot_pool::SpeechSlotPool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const AI_STUDIO_ORIGIN: &str = "https://aistudio.google.com";
pub const AI_STUDIO_DEFAULT_AUTO_MODEL: &str = "ai-studio/auto";
pub const AI_STUDIO_FAST_INSERT_CHAR_THRESHOLD: usize = 2_000;
pub const AI_STUDIO_FAST_INSERT_LINE_THRESHOLD: usize = 40;

pub const AI_STUDIO_COMPOSER: &str =
    "textarea.cdk-textarea-autosize.textarea[aria-label=\"Enter a prompt\"], textarea[aria-label=\"Enter a prompt\"]";
pub const AI_STUDIO_RUN_BUTTON: &str =
    "button[ms-button].ctrl-enter-submits.ms-button-primary, button.ctrl-enter-submits";
pub const AI_STUDIO_MODEL_TURN: &str = ".chat-session-content .chat-turn-container.model";
pub const AI_STUDIO_THOUGHT_PANEL: &str = "mat-expansion-panel.thought-panel";
pub const AI_STUDIO_TURN_FOOTER: &str = ".turn-footer";
pub const AI_STUDIO_STOP_BUTTON: &str = "button[aria-label*=\"Stop\" i]";
pub const AI_STUDIO_LIVE_STATUS: &str = "[aria-live=\"polite\"][aria-atomic=\"true\"]";

/// Chuẩn hóa nội dung trích xuất từ Google AI Studio:
/// ưu tiên mã nguồn trong `<ms-code-block>` đơn (giữ nguyên wrapper 4-backtick khi chứa `<webResponse>`),
/// ngược lại chuyển HTML đã lọc nhiễu sang Markdown sạch.
pub fn format_ai_studio_extracted_response(raw_html: &str, single_code_text: &str) -> String {
    let trimmed_code = single_code_text.trim();
    if !trimmed_code.is_empty() {
        if trimmed_code.starts_with("```") {
            return trimmed_code.to_string();
        }
        if trimmed_code.to_ascii_lowercase().contains("<webresponse") {
            return format!("````markdown\n{trimmed_code}\n````");
        }
        return trimmed_code.to_string();
    }
    html_to_clean_markdown(raw_html)
}

/// Quyết định bơm thẳng giá trị vào `<textarea>` để tránh treo `cdkTextareaAutosize`.
pub fn should_use_fast_dom_insert(prompt: &str) -> bool {
    if prompt.len() > AI_STUDIO_FAST_INSERT_CHAR_THRESHOLD {
        return true;
    }
    let mut newlines = 0usize;
    for b in prompt.bytes() {
        if b == b'\n' {
            newlines += 1;
            if newlines >= AI_STUDIO_FAST_INSERT_LINE_THRESHOLD {
                return true;
            }
        }
    }
    false
}

/// Đọc số token hiển thị trên `ms-token-count` (ví dụ `"12.5k / 1M"` -> `12500`).
pub fn parse_token_count_text(raw: &str) -> Option<u64> {
    let head = raw.split('/').next().unwrap_or(raw).trim();
    if head.is_empty() {
        return None;
    }
    let mut num = String::new();
    let mut suffix = None;
    for ch in head.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else if ch == ',' || ch.is_whitespace() {
            continue;
        } else if matches!(ch, 'k' | 'K' | 'm' | 'M') && !num.is_empty() {
            suffix = Some(ch.to_ascii_lowercase());
            break;
        } else if !num.is_empty() {
            break;
        }
    }
    let base: f64 = num.parse().ok()?;
    if !base.is_finite() || base < 0.0 {
        return None;
    }
    let mul = match suffix {
        Some('m') => 1_000_000.0,
        Some('k') => 1_000.0,
        _ => 1.0,
    };
    Some((base * mul).round() as u64)
}

pub(crate) async fn wait_for_selector(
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
                "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }})()"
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
pub struct AiStudioAdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub max_speech_concurrency: usize,
    pub custom_base_url: Option<String>,
}

impl Default for AiStudioAdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 180_000,
            hard_timeout_ms: 360_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            max_speech_concurrency: 3,
            custom_base_url: None,
        }
    }
}

#[derive(Clone)]
pub struct AiStudioAdapter {
    config: AiStudioAdapterConfig,
    speech_pool: SpeechSlotPool,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
}

impl Default for AiStudioAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AiStudioAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiStudioAdapter")
            .field("config", &self.config)
            .field(
                "max_speech_concurrency",
                &self.speech_pool.max_concurrency(),
            )
            .finish()
    }
}

impl AiStudioAdapter {
    pub fn new() -> Self {
        Self::with_config(AiStudioAdapterConfig::default())
    }

    pub fn with_config(config: AiStudioAdapterConfig) -> Self {
        let speech_pool = SpeechSlotPool::new(config.max_speech_concurrency);
        Self {
            config,
            speech_pool,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn config(&self) -> &AiStudioAdapterConfig {
        &self.config
    }

    pub fn speech_pool(&self) -> &SpeechSlotPool {
        &self.speech_pool
    }

    fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(AI_STUDIO_ORIGIN)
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
}

#[async_trait]
impl WebTextTurnProvider for AiStudioAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::AiStudio
    }

    fn origin_url(&self) -> &'static str {
        AI_STUDIO_ORIGIN
    }

    async fn run_text_turn(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
    ) -> Result<WebTextTurnOutput, HubError> {
        let turn_start = Instant::now();
        let (session, cdp_connect_ms) = self.get_or_connect_session(surface).await?;
        let target_url = format!("{}/prompts/new_chat", self.base_url());
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if cur_url.contains("accounts.google.com") {
            return Err(HubError::AuthRequired {
                provider: ProviderId::AiStudio,
                profile_id: surface.profile_id.clone(),
                message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
            });
        }
        if !cur_url.starts_with(self.base_url()) {
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
        }
        wait_for_selector(
            &session,
            AI_STUDIO_COMPOSER,
            Duration::from_secs(15),
            "khung nhập AI Studio",
        )
        .await?;

        let turn_sel_json =
            serde_json::to_string(AI_STUDIO_MODEL_TURN).unwrap_or_else(|_| "\"\"".to_string());
        let thought_sel_json =
            serde_json::to_string(AI_STUDIO_THOUGHT_PANEL).unwrap_or_else(|_| "\"\"".to_string());
        let footer_sel_json =
            serde_json::to_string(AI_STUDIO_TURN_FOOTER).unwrap_or_else(|_| "\"\"".to_string());
        let run_sel_json =
            serde_json::to_string(AI_STUDIO_RUN_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let stop_sel_json =
            serde_json::to_string(AI_STUDIO_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let live_sel_json =
            serde_json::to_string(AI_STUDIO_LIVE_STATUS).unwrap_or_else(|_| "\"\"".to_string());

        let baseline_count: usize = session
            .eval_json(
                &format!(
                    "(() => Array.from(document.querySelectorAll({turn_sel_json})).filter(el => !el.querySelector({thought_sel_json})).length)()"
                ),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(0);

        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        if should_use_fast_dom_insert(&input.prompt) {
            let set_js = format!(
                r#"(() => {{
                    const el = document.querySelector({});
                    if (!el) return false;
                    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
                    if (setter) setter.call(el, {}); else el.value = {};
                    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                    return true;
                }})()"#,
                serde_json::to_string(AI_STUDIO_COMPOSER).unwrap_or_else(|_| "\"\"".to_string()),
                serde_json::to_string(&input.prompt).unwrap_or_else(|_| "\"\"".to_string()),
                serde_json::to_string(&input.prompt).unwrap_or_else(|_| "\"\"".to_string()),
            );
            session.eval_value(&set_js, Duration::from_secs(5)).await?;
        } else {
            driver
                .insert_text(
                    &session,
                    AI_STUDIO_COMPOSER,
                    &input.prompt,
                    InsertTextOptions::default(),
                    Duration::from_secs(10),
                )
                .await?;
        }

        if driver
            .click_selector(&session, AI_STUDIO_RUN_BUTTON, Duration::from_secs(3))
            .await
            .is_err()
        {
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
        }
        let time_to_submit_ms = turn_start.elapsed().as_millis() as u64;

        let hard_timeout = Duration::from_millis(self.config.hard_timeout_ms);
        let idle_timeout = Duration::from_millis(self.config.idle_timeout_ms);
        let mut last_activity = Instant::now();
        let mut last_len = 0usize;
        let mut last_thought_len = 0usize;
        let mut stable_cycles = 0u32;
        let mut consecutive_eval_errors = 0u32;

        let (raw_html, single_code_text) = loop {
            if turn_start.elapsed() >= hard_timeout {
                return Err(HubError::BrowserHardTimeout {
                    elapsed_ms: turn_start.elapsed().as_millis() as u64,
                    message: "Quá thời gian tối đa chờ AI Studio phản hồi.".to_string(),
                });
            }
            if last_activity.elapsed() >= idle_timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: last_activity.elapsed().as_millis() as u64,
                    message: "AI Studio ngừng cập nhật quá thời gian chờ.".to_string(),
                });
            }
            if session.is_closed() {
                return Err(HubError::Upstream(
                    "Cửa sổ/phiên trình duyệt AI Studio đã bị đóng giữa chừng.".to_string(),
                ));
            }
            let poll_js = format!(
                r#"(() => {{
                    const btnCandidates = [
                        ...Array.from(document.querySelectorAll({run_sel_json})),
                        ...Array.from(document.querySelectorAll({stop_sel_json})),
                        ...Array.from(document.querySelectorAll('button[aria-label*="Cancel" i]'))
                    ];
                    const isStopVisible = btnCandidates.some((el) => {{
                        const r = el.getBoundingClientRect();
                        if (r.width <= 0 && r.height <= 0) return false;
                        const label = (
                            el.getAttribute('aria-label') ||
                            el.getAttribute('mattooltip') ||
                            el.textContent ||
                            ''
                        ).trim().toLowerCase();
                        return label.includes('stop') || label.includes('cancel');
                    }});
                    const liveText = Array.from(document.querySelectorAll({live_sel_json}))
                        .map(el => (el.textContent || el.getAttribute('aria-label') || '').trim())
                        .join(' ');
                    const isLiveRunning = /running/i.test(liveText);

                    let detectedWebError = '';
                    const errRe = /Failed to generate content|permission denied|quota exceeded|daily limit|rate limit|service unavailable|unauthenticated|session has expired/i;
                    for (const alertEl of document.querySelectorAll('[role="alert"], mat-snack-bar-container, simple-snack-bar')) {{
                        const t = (alertEl.textContent || '').replace(/\s+/g, ' ').trim();
                        if (t && errRe.test(t)) {{
                            detectedWebError = t.slice(0, 300);
                            break;
                        }}
                    }}

                    const allTurns = Array.from(document.querySelectorAll({turn_sel_json}));
                    const thoughtTurns = allTurns.filter(el => Boolean(el.querySelector({thought_sel_json})));
                    const thoughtLen = thoughtTurns.reduce((sum, el) => sum + ((el.textContent || '').trim().length), 0);
                    const turns = allTurns.filter(el => !el.querySelector({thought_sel_json}));
                    if (turns.length <= {baseline_count}) {{
                        return {{
                            count: turns.length,
                            generating: isStopVisible || isLiveRunning,
                            hasFooter: false,
                            thoughtLen,
                            len: 0,
                            html: '',
                            singleCodeText: '',
                            detectedWebError
                        }};
                    }}
                    const last = turns[turns.length - 1];
                    const hasFooter = Boolean(last.querySelector({footer_sel_json}));
                    const hasLoading = Boolean(last.querySelector('ms-chat-loading-indicator, [class*="loading-indicator" i]'));
                    const clone = last.cloneNode(true);
                    const noiseSel = [
                        '.author-label',
                        'h3.author-label',
                        'ms-chat-loading-indicator',
                        '[class*="loading-indicator" i]',
                        '.actions',
                        '.actions-container',
                        '.turn-footer',
                        'mat-accordion',
                        'mat-expansion-panel.thought-panel',
                        'ms-code-block mat-expansion-panel-header',
                        '.code-block-header',
                        '[class*="code-block-decoration" i]',
                        'button.mat-mdc-menu-trigger',
                        '[role="status"]'
                    ].join(', ');
                    for (const noise of clone.querySelectorAll(noiseSel)) noise.remove();

                    let singleCodeText = '';
                    const origBlocks = Array.from(last.querySelectorAll('ms-code-block'));
                    if (origBlocks.length === 1) {{
                        const preCode = clone.querySelector('ms-code-block pre code, pre code');
                        const checkClone = clone.cloneNode(true);
                        for (const b of checkClone.querySelectorAll('ms-code-block')) b.remove();
                        const outside = (checkClone.innerText || checkClone.textContent || '').trim();
                        if (!outside && preCode) {{
                            singleCodeText = (preCode.textContent || '').trim();
                        }}
                    }}

                    const cleanText = (clone.innerText || clone.textContent || '').trim();
                    const isThinkingOnly = /^(?:thinking(?:\.{{1,3}}|…)?|model\s*thinking(?:\.{{1,3}}|…)?)$/i.test(cleanText);
                    const generating = isStopVisible || isLiveRunning || hasLoading || isThinkingOnly;
                    const len = isThinkingOnly ? 0 : Math.max(cleanText.length, singleCodeText.length);
                    return {{
                        count: turns.length,
                        generating,
                        hasFooter,
                        thoughtLen,
                        len,
                        html: clone.innerHTML || '',
                        singleCodeText,
                        detectedWebError
                    }};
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
                            "Cửa sổ/phiên trình duyệt AI Studio đã bị đóng giữa chừng.".to_string(),
                        ));
                    }
                    consecutive_eval_errors += 1;
                    if consecutive_eval_errors >= 3 {
                        return Err(err);
                    }
                    serde_json::Value::Null
                }
            };
            let web_err = val
                .get("detectedWebError")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !web_err.is_empty() {
                let lower = web_err.to_ascii_lowercase();
                if lower.contains("quota")
                    || lower.contains("daily limit")
                    || lower.contains("rate limit")
                {
                    return Err(HubError::QuotaExhausted {
                        provider: ProviderId::AiStudio,
                        profile_id: surface.profile_id.clone(),
                        reset_at: None,
                        message: web_err.to_string(),
                    });
                }
                return Err(HubError::Upstream(format!(
                    "[AI Studio Web Error] {web_err}"
                )));
            }
            let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let generating = val
                .get("generating")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let has_footer = val
                .get("hasFooter")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let thought_len = val.get("thoughtLen").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            if generating || len != last_len || thought_len != last_thought_len {
                last_activity = Instant::now();
                last_len = len;
                last_thought_len = thought_len;
                stable_cycles = 0;
            } else if count > baseline_count && len > 0 {
                stable_cycles += 1;
                if (has_footer && stable_cycles >= 2) || stable_cycles >= 5 {
                    break (
                        val.get("html")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        val.get("singleCodeText")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    );
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };

        let raw_response = format_ai_studio_extracted_response(&raw_html, &single_code_text);
        let extraction_source = if single_code_text.trim().is_empty() {
            "dom-markdown".to_string()
        } else {
            "code-block".to_string()
        };

        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id: None,
            extraction_source,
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
impl ModelDiscoveryProvider for AiStudioAdapter {
    async fn discover_models(
        &self,
        _surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        Ok(vec![
            DiscoveredModel {
                provider: ProviderId::AiStudio,
                slug: "auto".to_string(),
                remote_model_id: None,
                display_name: "AI Studio - Auto".to_string(),
                supports_reasoning: true,
                priority: 0,
            },
            DiscoveredModel {
                provider: ProviderId::AiStudio,
                slug: "gemini-2-5-pro".to_string(),
                remote_model_id: Some("gemini-2.5-pro".to_string()),
                display_name: "AI Studio - Gemini 2.5 Pro".to_string(),
                supports_reasoning: true,
                priority: 1,
            },
            DiscoveredModel {
                provider: ProviderId::AiStudio,
                slug: "gemini-2-5-pro-preview-tts".to_string(),
                remote_model_id: Some(speech::AI_STUDIO_DEFAULT_TTS_MODEL.to_string()),
                display_name: "AI Studio - Gemini 2.5 Pro TTS".to_string(),
                supports_reasoning: false,
                priority: 2,
            },
        ])
    }
}

#[async_trait]
impl SpeechSynthesisProvider for AiStudioAdapter {
    async fn synthesize_speech(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: SpeechTurnInput,
    ) -> Result<SpeechTurnOutput, HubError> {
        speech::run_ai_studio_speech(self, surface, input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_insert_triggers_for_long_or_multiline_prompts() {
        assert!(!should_use_fast_dom_insert("Hello world"));
        assert!(should_use_fast_dom_insert(&"a".repeat(2500)));
        assert!(should_use_fast_dom_insert(&"line\n".repeat(45)));
    }

    #[test]
    fn parses_token_counts() {
        assert_eq!(parse_token_count_text("12.5k / 1M"), Some(12_500));
        assert_eq!(parse_token_count_text("1,234 tokens"), Some(1_234));
        assert_eq!(parse_token_count_text("2M / 2M"), Some(2_000_000));
        assert_eq!(parse_token_count_text("n/a"), None);
    }

    #[test]
    fn formats_single_code_block_with_four_backtick_envelope() {
        let wrapped = format_ai_studio_extracted_response(
            "<p>ignored</p>",
            "<webResponse>\nXin chào\n</webResponse>",
        );
        assert_eq!(
            wrapped,
            "````markdown\n<webResponse>\nXin chào\n</webResponse>\n````"
        );

        let already_fenced = format_ai_studio_extracted_response(
            "<p>ignored</p>",
            "````markdown\n<webResponse>OK</webResponse>\n````",
        );
        assert_eq!(
            already_fenced,
            "````markdown\n<webResponse>OK</webResponse>\n````"
        );

        let fallback = format_ai_studio_extracted_response("<p>Hello world</p>", "");
        assert!(fallback.contains("Hello world"));
    }
}
