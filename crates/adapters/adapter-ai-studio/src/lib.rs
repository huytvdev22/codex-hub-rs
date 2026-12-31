//! Adapter Google AI Studio (`aistudio.google.com`):
//! Text turn (bơm nhanh DOM cho prompt dài tránh treo `cdkTextareaAutosize`, tách `thought-panel`),
//! Model Discovery, và Parallel `SpeechSynthesisProvider` qua `SpeechSlotPool`.

pub mod slot_pool;
pub mod speech;

use async_trait::async_trait;
use hub_cdp::{
    block_downloads, eval_poll_json_object, is_new_assistant_response, poll_dom_response,
    CdpPageSession, CdpSessionConfig, DomPollConfig, DomPollProbeOutcome, DomPollStep,
    DomTurnBaseline, DomTurnProgress, EvalPollError, HumanInteractionDriver,
    HumanInteractionProfileName, InsertTextOptions, JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider, ProviderId,
    SpeechSynthesisProvider, SpeechTurnInput, SpeechTurnOutput, TurnExecutionPhase, TurnPhaseSink,
    TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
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
pub const AI_STUDIO_MODEL_SELECTOR_TRIGGER: &str = concat!(
    "ms-model-selector button.model-selector-card, ",
    "button.model-selector-card, ",
    "ms-model-selector button, ",
    "ms-model-selector"
);
pub const AI_STUDIO_MODEL_CAROUSEL_OPTIONS: &str = concat!(
    "ms-model-carousel .model-options-container button.content-button, ",
    "ms-model-carousel button.content-button, ",
    ".cdk-overlay-pane .model-list-container button.content-button, ",
    "ms-model-selector-modal [data-model-id], ",
    "[role=\"listbox\"] [role=\"option\"]"
);

/// Chuẩn hóa `model_slug` sang `remote_model_id` gốc trên Google AI Studio.
/// Trả `None` nếu rỗng hoặc `"auto"`.
pub fn normalize_ai_studio_model_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("ai-studio/")
        .or_else(|| trimmed.strip_prefix("AI-STUDIO/"))
        .unwrap_or(trimmed);
    let stripped = stripped
        .strip_prefix("models/")
        .or_else(|| stripped.strip_prefix("MODELS/"))
        .unwrap_or(stripped)
        .trim();
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("auto") {
        return None;
    }
    let lower = stripped.to_ascii_lowercase();
    if lower
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        Some(lower)
    } else {
        let slug: String = lower
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug.trim_matches('-').to_string();
        (!slug.is_empty() && slug != "auto").then_some(slug)
    }
}

/// Mã hóa query component URL tối giản an toàn (`O(n)`).
pub(crate) fn encode_url_query_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Đọc giá trị query parameter `name` từ URL thô (không phụ thuộc crate `url`).
pub(crate) fn extract_url_query_param(raw_url: &str, name: &str) -> Option<String> {
    let (_, query_and_frag) = raw_url.split_once('?')?;
    let query = query_and_frag.split('#').next().unwrap_or(query_and_frag);
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == name {
            return Some(v.to_string());
        }
    }
    None
}

/// Tách `conversation_id` từ URL Google AI Studio (`/prompts/<id>`, bỏ qua `new_chat`).
pub fn parse_ai_studio_conversation_id(raw_url: &str) -> Option<String> {
    let without_query = raw_url.split(['?', '#']).next().unwrap_or(raw_url).trim();
    let idx = without_query.find("/prompts/")?;
    let rest = &without_query[idx + "/prompts/".len()..];
    let id = rest.split('/').next()?.trim();
    if id.is_empty() || id.eq_ignore_ascii_case("new_chat") {
        return None;
    }
    let valid_len = (6..=128).contains(&id.len());
    let valid_chars = id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (valid_len && valid_chars).then(|| id.to_string())
}

/// Dựng URL hội thoại Google AI Studio dạng `{base}/prompts/{conversation_id}`.
pub fn build_ai_studio_conversation_url(base_url: &str, conversation_id: &str) -> String {
    format!(
        "{}/prompts/{}",
        base_url.trim_end_matches('/'),
        conversation_id.trim()
    )
}

/// Dựng URL chat Google AI Studio (kèm `?model=<id>` nếu chỉ định model cụ thể).
pub fn build_ai_studio_chat_url(base_url: &str, model_slug: &str) -> String {
    let base = base_url.trim_end_matches('/');
    match normalize_ai_studio_model_id(model_slug) {
        Some(id) => format!(
            "{base}/prompts/new_chat?model={}",
            encode_url_query_value(&id)
        ),
        None => format!("{base}/prompts/new_chat"),
    }
}

/// Kiểm tra URL hiện tại có đang ở đúng trang chat `/prompts/...` và đúng `model` yêu cầu hay không.
pub fn is_chat_url_matching_target(
    cur_url: &str,
    base_url: &str,
    requested_model: Option<&str>,
) -> bool {
    let base = base_url.trim_end_matches('/');
    if !cur_url.starts_with(base) || !cur_url.contains("/prompts/") {
        return false;
    }
    if let Some(want) = requested_model {
        let cur_model = extract_url_query_param(cur_url, "model").unwrap_or_default();
        if cur_url.contains("/prompts/new_chat") && !cur_model.eq_ignore_ascii_case(want) {
            return false;
        }
    }
    true
}

fn is_non_chat_ai_studio_model(remote_id: &str, display_name: &str) -> bool {
    let haystack = format!(
        "{} {}",
        remote_id.to_ascii_lowercase(),
        display_name.to_ascii_lowercase()
    );
    const EXCLUDED_KEYWORDS: &[&str] = &[
        "imagen",
        "veo",
        "lyria",
        "embedding",
        "aqa",
        "robotics",
        "music",
        "video",
        "image-generation",
        "image generation",
        "image editing",
        "nano-banana",
        "nano banana",
        "computer-use",
        "tts",
        "native-audio",
        "speech",
        "live",
        "bidi",
    ];
    if EXCLUDED_KEYWORDS.iter().any(|kw| haystack.contains(kw)) {
        return true;
    }
    remote_id.to_ascii_lowercase().ends_with("-image")
        || remote_id.to_ascii_lowercase().contains("-image-")
}

/// Chuẩn hóa danh sách model thô quét từ Google AI Studio DOM: luôn đặt `ai-studio/auto` đầu tiên,
/// lọc model non-chat (ảnh/video/TTS/embedding) và loại bỏ trùng lặp.
pub fn build_discovered_ai_studio_models(
    raw_items: &[(Option<String>, String, Option<String>)],
) -> Vec<DiscoveredModel> {
    let mut out = vec![DiscoveredModel {
        provider: ProviderId::AiStudio,
        slug: "auto".to_string(),
        remote_model_id: None,
        display_name: "AI Studio - Auto".to_string(),
        supports_reasoning: true,
        supported_reasoning_levels: Vec::new(),
        priority: 0,
    }];
    let mut seen = std::collections::HashSet::new();
    seen.insert("auto".to_string());

    for (raw_id, raw_name, _desc) in raw_items {
        let display_name = raw_name.split_whitespace().collect::<Vec<_>>().join(" ");
        if display_name.is_empty() {
            continue;
        }
        let remote_id = raw_id
            .as_deref()
            .and_then(normalize_ai_studio_model_id)
            .or_else(|| normalize_ai_studio_model_id(&display_name));
        let Some(remote_id) = remote_id else {
            continue;
        };
        if is_non_chat_ai_studio_model(&remote_id, &display_name) {
            continue;
        }
        let slug = remote_id.replace('.', "-");
        if !seen.insert(slug.clone()) {
            continue;
        }
        let priority = out.len() as u32;
        out.push(DiscoveredModel {
            provider: ProviderId::AiStudio,
            slug,
            remote_model_id: Some(remote_id),
            display_name: format!("AI Studio - {display_name}"),
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            priority,
        });
    }
    out
}

fn default_ai_studio_models() -> Vec<DiscoveredModel> {
    vec![
        DiscoveredModel {
            provider: ProviderId::AiStudio,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "AI Studio - Auto".to_string(),
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            priority: 0,
        },
        DiscoveredModel {
            provider: ProviderId::AiStudio,
            slug: "gemini-2-5-pro".to_string(),
            remote_model_id: Some("gemini-2.5-pro".to_string()),
            display_name: "AI Studio - Gemini 2.5 Pro".to_string(),
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            priority: 1,
        },
        DiscoveredModel {
            provider: ProviderId::AiStudio,
            slug: "gemini-2-5-pro-preview-tts".to_string(),
            remote_model_id: Some(speech::AI_STUDIO_DEFAULT_TTS_MODEL.to_string()),
            display_name: "AI Studio - Gemini 2.5 Pro TTS".to_string(),
            supports_reasoning: false,
            supported_reasoning_levels: Vec::new(),
            priority: 2,
        },
    ]
}

/// Chuẩn hóa nội dung trích xuất từ Google AI Studio:
/// ưu tiên mã nguồn trong `<ms-code-block>` đơn (giữ nguyên nội dung khi chứa `[[RESP]]`),
/// ngược lại chuyển HTML đã lọc nhiễu sang Markdown sạch.
pub fn format_ai_studio_extracted_response(raw_html: &str, single_code_text: &str) -> String {
    let trimmed_code = single_code_text.trim();
    if !trimmed_code.is_empty() {
        if trimmed_code.starts_with("```") {
            return trimmed_code.to_string();
        }
        if hub_core::has_protocol_envelope_marker(trimmed_code) {
            return hub_core::unescape_protocol_brackets(trimmed_code);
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
        // Tắt Runtime.enable và DOM.enable để tránh lộ tín hiệu CDP cho BotGuard trên Chrome thật.
        session.enable_domains(true, false, true, false).await?;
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
        let requested_model = normalize_ai_studio_model_id(&input.model_slug);
        let existing_cid = input
            .existing_conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target_url = match existing_cid {
            Some(cid) => build_ai_studio_conversation_url(self.base_url(), cid),
            None => build_ai_studio_chat_url(self.base_url(), &input.model_slug),
        };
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
        let mut model_select_ms = 0u64;
        let cur_cid = parse_ai_studio_conversation_id(&cur_url);
        let need_nav = match existing_cid {
            Some(cid) => cur_cid.as_deref() != Some(cid),
            None => {
                cur_cid.is_some()
                    || !is_chat_url_matching_target(
                        &cur_url,
                        self.base_url(),
                        requested_model.as_deref(),
                    )
            }
        };
        if need_nav {
            let nav_t0 = Instant::now();
            if existing_cid.is_none() && requested_model.is_some() {
                notify_phase(TurnExecutionPhase::SelectingModel);
            }
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
            let post_url: String = session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if post_url.contains("accounts.google.com") {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::AiStudio,
                    profile_id: surface.profile_id.clone(),
                    message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
                });
            }
            if existing_cid.is_none() && requested_model.is_some() {
                model_select_ms = nav_t0.elapsed().as_millis() as u64;
            }
        }
        wait_for_selector(
            &session,
            AI_STUDIO_COMPOSER,
            Duration::from_secs(15),
            "khung nhập AI Studio",
        )
        .await?;
        if need_nav {
            if let Some(expected) = existing_cid {
                let post_url: String = session
                    .eval_json("location.href", Duration::from_secs(3))
                    .await
                    .unwrap_or_default();
                if parse_ai_studio_conversation_id(&post_url).is_none() {
                    return Err(HubError::ConversationNotFound {
                        provider: ProviderId::AiStudio,
                        conversation_id: expected.to_string(),
                        message: format!(
                            "AI Studio đã chuyển hướng khỏi đoạn chat cũ về {post_url}"
                        ),
                    });
                }
            }
        }
        notify_phase(TurnExecutionPhase::Submitting);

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

        let baseline_val = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const turns = Array.from(document.querySelectorAll({turn_sel_json})).filter(el => !el.querySelector({thought_sel_json}));
                        const nonEmpty = turns.filter(el => ((el.textContent || '').trim().length) > 0);
                        const last = nonEmpty.length ? nonEmpty[nonEmpty.length - 1] : (turns.length ? turns[turns.length - 1] : null);
                        const lastText = last ? String(last.textContent || '').trim() : '';
                        const lastTurnId = last ? String(last.getAttribute('id') || last.getAttribute('data-turn-id') || '').trim() : '';
                        const lastTextSig = lastText ? `${{lastText.length}}:${{lastText.slice(0, 64)}}:${{lastText.slice(-64)}}` : '';
                        return {{ count: turns.length, nonEmptyCount: nonEmpty.length, lastTurnId, lastTextSig }};
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let baseline = DomTurnBaseline {
            assistant_count: baseline_val
                .get("count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            non_empty_assistant_count: baseline_val
                .get("nonEmptyCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            assistant_turn_count: 0,
            user_count: 0,
            last_assistant_message_id: String::new(),
            last_turn_id: baseline_val
                .get("lastTurnId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            last_assistant_text_sig: baseline_val
                .get("lastTextSig")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        };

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
        notify_phase(TurnExecutionPhase::Generating);

        let poll_config = DomPollConfig::new(
            "AI Studio",
            surface.profile_id.clone(),
            turn_start,
            Duration::from_millis(self.config.hard_timeout_ms),
            Duration::from_millis(self.config.idle_timeout_ms),
        );
        let (raw_html, single_code_text) = poll_dom_response(&session, poll_config, |hints| {
            let session = &session;
            let baseline = &baseline;
            let profile_id = surface.profile_id.as_str();
            let run_sel_json = run_sel_json.as_str();
            let stop_sel_json = stop_sel_json.as_str();
            let live_sel_json = live_sel_json.as_str();
            let turn_sel_json = turn_sel_json.as_str();
            let thought_sel_json = thought_sel_json.as_str();
            let footer_sel_json = footer_sel_json.as_str();
            async move {
                let should_scroll =
                    hints.last_len == 0 || hints.last_was_generating || hints.last_len_changed;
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
                        const nonEmpty = turns.filter(el => ((el.textContent || '').trim().length) > 0);
                        const last = nonEmpty.length > 0 ? nonEmpty[nonEmpty.length - 1] : (turns.length > 0 ? turns[turns.length - 1] : null);
                        if (!last) {{
                            return {{
                                count: turns.length,
                                nonEmptyCount: nonEmpty.length,
                                lastTurnId: '',
                                lastTextSig: '',
                                generating: isStopVisible || isLiveRunning,
                                hasFooter: false,
                                thoughtLen,
                                len: 0,
                                html: '',
                                singleCodeText: '',
                                detectedWebError
                            }};
                        }}
                        const lastTurnId = String(last.getAttribute('id') || last.getAttribute('data-turn-id') || '').trim();
                        const rawTurnText = String(last.textContent || '').trim();
                        const lastTextSig = rawTurnText ? `${{rawTurnText.length}}:${{rawTurnText.slice(0, 64)}}:${{rawTurnText.slice(-64)}}` : '';
                        if ({should_scroll}) {{
                            {JS_SCROLL_ELEMENT_TO_BOTTOM}
                            __codexScrollToBottom(last);
                        }}
                        const hasFooter = Boolean(last.querySelector({footer_sel_json}));
                        const hasLoading = Boolean(last.querySelector('ms-chat-loading-indicator, [class*="loading-indicator" i]'));
                        const clone = last.cloneNode(true);
                        const noiseSel = [
                            '.author-label',
                            'h3.author-label',
                            'ms-chat-loading-indicator',
                            '[class*="loading-indicator" i]',
                            'ms-thought-chunk',
                            'mat-expansion-panel.thought-panel',
                            '.actions',
                            '.actions-container',
                            '[class*="actions-container" i]',
                            '.turn-footer',
                            'ms-turn-footer',
                            '[class*="turn-footer" i]',
                            '.turn-information',
                            '.turn-actions',
                            'ms-chat-turn-options',
                            'ms-code-block mat-expansion-panel-header',
                            '.code-block-header',
                            '[class*="code-block-decoration" i]',
                            'button',
                            'mat-icon',
                            '.material-symbols-outlined',
                            '.material-symbols-rounded',
                            '.google-symbols',
                            '[aria-hidden="true"]',
                            '[role="status"]'
                        ].join(', ');
                        for (const noise of clone.querySelectorAll(noiseSel)) noise.remove();

                        let singleCodeText = '';
                        const origBlocks = Array.from(last.querySelectorAll('ms-code-block'));
                        if (origBlocks.length === 1) {{
                            const preCode = clone.querySelector('ms-code-block pre code, ms-code-block code, pre code')
                                || clone.querySelector('ms-code-block pre, pre');
                            const checkClone = clone.cloneNode(true);
                            for (const b of checkClone.querySelectorAll('ms-code-block, pre')) b.remove();
                            const outside = (checkClone.innerText || checkClone.textContent || '')
                                .replace(/\b\d{{1,2}}:\d{{2}}\s*(?:AM|PM)\s*[·•.-]?\s*[\d.]+s?\b/gi, '')
                                .trim();
                            if (!outside && preCode) {{
                                singleCodeText = (preCode.textContent || '').trim();
                            }}
                        }}

                        const cleanText = (clone.textContent || '')
                            .replace(/\b\d{{1,2}}:\d{{2}}\s*(?:AM|PM)\s*[·•.-]?\s*[\d.]+s?\b/gi, '')
                            .trim();
                        const isThinkingOnly = /^(?:thinking(?:\.{{1,3}}|…)?|model\s*thinking(?:\.{{1,3}}|…)?)$/i.test(cleanText);
                        const generating = isStopVisible || isLiveRunning || hasLoading || isThinkingOnly;
                        const len = isThinkingOnly ? 0 : Math.max(cleanText.length, singleCodeText.length);
                        return {{
                            count: turns.length,
                            nonEmptyCount: nonEmpty.length,
                            lastTurnId,
                            lastTextSig,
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
                let val = match eval_poll_json_object(
                    session,
                    &poll_js,
                    Duration::from_secs(5),
                    "AI Studio",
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
                        return DomPollProbeOutcome::FatalError(HubError::QuotaExhausted {
                            provider: ProviderId::AiStudio,
                            profile_id: profile_id.to_string(),
                            reset_at: None,
                            message: web_err.to_string(),
                        });
                    }
                    return DomPollProbeOutcome::FatalError(HubError::Upstream(format!(
                        "[AI Studio Web Error] {web_err}"
                    )));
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
                let has_footer = val
                    .get("hasFooter")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let thought_len =
                    val.get("thoughtLen").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let cur_code = val
                    .get("singleCodeText")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let cur_html = val.get("html").and_then(|v| v.as_str()).unwrap_or("");
                let probe = if !cur_code.is_empty() {
                    cur_code
                } else {
                    cur_html
                };
                let probe_unescaped = hub_core::unescape_protocol_brackets(probe);
                let has_unclosed_envelope = probe_unescaped.contains(hub_core::RESP_OPEN)
                    && !probe_unescaped.contains(hub_core::RESP_CLOSE);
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
                    "count={count}/{}, nonEmpty={non_empty_count}/{}, isNew={is_new}, len={len}, lastLen={}, thoughtLen={thought_len}, gen={generating}, footer={has_footer}, unclosed={has_unclosed_envelope}",
                    baseline.assistant_count,
                    baseline.non_empty_assistant_count,
                    hints.last_len,
                );
                DomPollProbeOutcome::Sample(DomPollStep {
                    is_new,
                    generating,
                    text_len: len,
                    extra_activity_metric: thought_len,
                    has_copy_action: false,
                    can_finalize: !has_unclosed_envelope,
                    required_stable_cycles: if has_footer { 3 } else { 6 },
                    payload: (cur_html.to_string(), cur_code.to_string()),
                    diag,
                })
            }
        })
        .await?;

        notify_phase(TurnExecutionPhase::Extracting);
        let raw_response = format_ai_studio_extracted_response(&raw_html, &single_code_text);
        let extraction_source = if single_code_text.trim().is_empty() {
            "dom-markdown".to_string()
        } else {
            "code-block".to_string()
        };

        let after_url: String = session
            .eval_json("location.href", Duration::from_secs(2))
            .await
            .unwrap_or_default();
        let conversation_id =
            parse_ai_studio_conversation_id(&after_url).or(input.existing_conversation_id);

        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id,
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
impl ModelDiscoveryProvider for AiStudioAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let (session, _) = self.get_or_connect_session(surface).await?;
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
        if !cur_url.starts_with(self.base_url()) || !cur_url.contains("/prompts/") {
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
            let post_url: String = session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if post_url.contains("accounts.google.com") {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::AiStudio,
                    profile_id: surface.profile_id.clone(),
                    message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
                });
            }
        }
        let _ = wait_for_selector(
            &session,
            &format!("{AI_STUDIO_COMPOSER}, {AI_STUDIO_MODEL_SELECTOR_TRIGGER}"),
            Duration::from_secs(12),
            "selector model AI Studio",
        )
        .await;

        let trig_json = serde_json::to_string(AI_STUDIO_MODEL_SELECTOR_TRIGGER)
            .unwrap_or_else(|_| "\"\"".to_string());
        let opt_json = serde_json::to_string(AI_STUDIO_MODEL_CAROUSEL_OPTIONS)
            .unwrap_or_else(|_| "\"\"".to_string());

        let opened: bool = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const trig = document.querySelector({trig_json});
                        if (!trig) return false;
                        trig.click();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if opened {
            let _ = wait_for_selector(
                &session,
                AI_STUDIO_MODEL_CAROUSEL_OPTIONS,
                Duration::from_secs(3),
                "danh sách model AI Studio",
            )
            .await;
            let _ = session
                .eval_value(
                    r#"(() => {
                        const chips = Array.from(document.querySelectorAll('.model-categories-container button.ms-button-filter-chip'));
                        const gem = chips.find(el => /^gemini$/i.test((el.innerText || el.textContent || '').trim()));
                        if (gem) { gem.click(); return true; }
                        return false;
                    })()"#,
                    Duration::from_secs(2),
                )
                .await;
            tokio::time::sleep(Duration::from_millis(450)).await;
        }

        let scan_js = format!(
            r#"(() => {{
                const items = [];
                const candidates = Array.from(document.querySelectorAll({opt_json}));
                for (const el of candidates) {{
                    const rect = el.getBoundingClientRect();
                    if (rect.width === 0 || rect.height === 0) continue;
                    const titleEl = el.querySelector('.model-title-text, h3, h4, strong');
                    const subtitleEl = el.querySelector('.model-subtitle');
                    const dataModelId = el.getAttribute('data-model-id')
                        || el.getAttribute('data-value')
                        || (subtitleEl ? (subtitleEl.innerText || subtitleEl.textContent || '').trim() : '');
                    const lines = (el.innerText || el.textContent || '')
                        .split(/\r?\n/)
                        .map(s => s.trim())
                        .filter(Boolean);
                    const idFromLine = lines.find(l => /^(?:models\/)?(?:gemini|gemma|learnlm)-[a-z0-9._-]+$/i.test(l)) || '';
                    const remoteModelId = (dataModelId || idFromLine).trim() || null;
                    const displayName = (titleEl ? (titleEl.innerText || titleEl.textContent || '').trim() : '')
                        || lines.find(l => l !== idFromLine && !/^(spark|info|new|preview|free|paid|\d+[km]\s*tokens?)$/i.test(l))
                        || '';
                    if (!displayName) continue;
                    items.push([remoteModelId, displayName, null]);
                }}
                if (items.length === 0) {{
                    let urlModel = '';
                    try {{ urlModel = new URL(location.href).searchParams.get('model') || ''; }} catch {{}}
                    const trigEl = document.querySelector({trig_json});
                    const lines = ((trigEl && (trigEl.innerText || trigEl.textContent)) || '')
                        .split(/\r?\n/)
                        .map(s => s.trim())
                        .filter(Boolean);
                    if (urlModel || lines.length > 0) {{
                        const idLine = lines.find(l => /^(?:models\/)?(?:gemini|gemma|learnlm)-[a-z0-9._-]+$/i.test(l)) || '';
                        const rid = (urlModel || idLine).trim() || null;
                        items.push([rid, lines[0] || urlModel, null]);
                    }}
                }}
                return items;
            }})()"#
        );
        let raw_val = session
            .eval_value(&scan_js, Duration::from_secs(5))
            .await
            .unwrap_or(serde_json::Value::Null);

        if opened {
            let _ = session
                .dispatch_key_event(
                    "keyDown",
                    "Escape",
                    "Escape",
                    Some(27),
                    None,
                    Duration::from_secs(1),
                )
                .await;
            let _ = session
                .dispatch_key_event(
                    "keyUp",
                    "Escape",
                    "Escape",
                    Some(27),
                    None,
                    Duration::from_secs(1),
                )
                .await;
        }

        let mut raw_items: Vec<(Option<String>, String, Option<String>)> = Vec::new();
        if let Some(arr) = raw_val.as_array() {
            for entry in arr {
                if let Some(tuple) = entry.as_array() {
                    let id = tuple.first().and_then(|v| v.as_str()).map(str::to_string);
                    let name = tuple
                        .get(1)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let desc = tuple.get(2).and_then(|v| v.as_str()).map(str::to_string);
                    if !name.is_empty() {
                        raw_items.push((id, name, desc));
                    }
                }
            }
        }
        let discovered = build_discovered_ai_studio_models(&raw_items);
        if discovered.len() <= 1 {
            return Ok(default_ai_studio_models());
        }
        Ok(discovered)
    }
}

#[async_trait]
impl SpeechSynthesisProvider for AiStudioAdapter {
    async fn synthesize_speech(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: SpeechTurnInput,
    ) -> Result<SpeechTurnOutput, HubError> {
        speech::run_ai_studio_speech_with_sink(self, surface, input, None).await
    }

    async fn synthesize_speech_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: SpeechTurnInput,
        phase_sink: Option<Arc<dyn TurnPhaseSink>>,
    ) -> Result<SpeechTurnOutput, HubError> {
        speech::run_ai_studio_speech_with_sink(self, surface, input, phase_sink).await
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
    fn formats_single_code_block_with_resp_envelope() {
        let wrapped =
            format_ai_studio_extracted_response("<p>ignored</p>", "[[RESP]]\nXin chào\n[[/RESP]]");
        assert_eq!(wrapped, "[[RESP]]\nXin chào\n[[/RESP]]");

        let already_fenced = format_ai_studio_extracted_response(
            "<p>ignored</p>",
            "````markdown\n[[RESP]]OK[[/RESP]]\n````",
        );
        assert_eq!(already_fenced, "````markdown\n[[RESP]]OK[[/RESP]]\n````");

        let fallback = format_ai_studio_extracted_response("<p>Hello world</p>", "");
        assert!(fallback.contains("Hello world"));
    }

    #[test]
    fn builds_chat_url_and_matches_target_model() {
        assert_eq!(
            build_ai_studio_chat_url("https://aistudio.google.com/", "auto"),
            "https://aistudio.google.com/prompts/new_chat"
        );
        assert_eq!(
            build_ai_studio_chat_url("https://aistudio.google.com", "ai-studio/gemini-4-hydrogen"),
            "https://aistudio.google.com/prompts/new_chat?model=gemini-4-hydrogen"
        );
        assert!(!is_chat_url_matching_target(
            "https://aistudio.google.com/generate-speech?model=gemini-2.5-pro-preview-tts",
            "https://aistudio.google.com",
            None
        ));
        assert!(!is_chat_url_matching_target(
            "https://aistudio.google.com/prompts/new_chat?model=gemini-2.5-pro",
            "https://aistudio.google.com",
            Some("gemini-4-hydrogen")
        ));
        assert!(is_chat_url_matching_target(
            "https://aistudio.google.com/prompts/new_chat?model=gemini-4-hydrogen",
            "https://aistudio.google.com",
            Some("gemini-4-hydrogen")
        ));
    }

    #[test]
    fn builds_discovered_models_filtering_non_chat_and_deduplicating() {
        let raw = vec![
            (
                Some("gemini-4-hydrogen".to_string()),
                "Gemini 4 Hydrogen".to_string(),
                None,
            ),
            (
                Some("gemini-2.5-pro-preview-tts".to_string()),
                "Gemini 2.5 Pro TTS".to_string(),
                None,
            ),
            (
                Some("imagen-4.0-generate".to_string()),
                "Imagen 4".to_string(),
                None,
            ),
            (
                Some("gemini-4-hydrogen".to_string()),
                "Gemini 4 Hydrogen".to_string(),
                None,
            ),
            (
                Some("gemini-2.5-pro".to_string()),
                "Gemini 2.5 Pro".to_string(),
                None,
            ),
        ];
        let models = build_discovered_ai_studio_models(&raw);
        let slugs: Vec<&str> = models.iter().map(|m| m.slug.as_str()).collect();
        assert_eq!(slugs, vec!["auto", "gemini-4-hydrogen", "gemini-2-5-pro"]);
        assert_eq!(models[2].remote_model_id.as_deref(), Some("gemini-2.5-pro"));
    }

    #[test]
    fn parses_and_builds_ai_studio_conversation_urls() {
        assert_eq!(
            parse_ai_studio_conversation_id("https://aistudio.google.com/prompts/new_chat"),
            None
        );
        assert_eq!(
            parse_ai_studio_conversation_id(
                "https://aistudio.google.com/prompts/1AbCdEfGhIjKlMnOpQr?model=gemini-2.5-pro"
            ),
            Some("1AbCdEfGhIjKlMnOpQr".to_string())
        );
        assert_eq!(
            build_ai_studio_conversation_url("https://aistudio.google.com/", "1AbCdEfGhIjKlMnOpQr"),
            "https://aistudio.google.com/prompts/1AbCdEfGhIjKlMnOpQr"
        );
    }
}
