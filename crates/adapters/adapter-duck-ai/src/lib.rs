//! Adapter Duck.ai (`https://duck.ai/`): chọn model, Reasoning mode, dismiss location prompt,
//! trích xuất phản hồi và phát hiện giới hạn.

pub mod selectors;

use async_trait::async_trait;
use hub_cdp::{
    block_downloads, clear_salvaged_clipboard, eval_poll_json_object, install_clipboard_salvage,
    poll_dom_response, poll_salvaged_clipboard, CdpPageSession, CdpSessionConfig, DomPollConfig,
    DomPollProbeOutcome, DomPollStep, EvalPollError, HumanInteractionDriver,
    HumanInteractionProfileName, InsertTextOptions, JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, DiscoveredModel, HubError, ModelDiscoveryProvider, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput,
    WebTextTurnProvider,
};
use hub_protocol::html_to_clean_markdown;
use selectors::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const DUCK_AI_ORIGIN: &str = "https://duck.ai";
pub const DUCK_AI_DEFAULT_AUTO_MODEL: &str = "duck-ai/auto";
pub const DUCK_AI_COMPOSER_SAFE_MAX_CHARS: usize = 15_800;

/// Preset `Customize Responses` riêng cho Duck.ai khi chạy ở chế độ Assistant (<500 ký tự).
pub const DUCK_AI_ASSISTANT_CUSTOM_INSTRUCTIONS: &str = "\
Mình dùng ứng dụng Trợ lý cục bộ (Telegram) làm cầu nối.\n\
1. Mọi phản hồi (gọi tool hoặc trả lời cuối) bọc trọn trong 1 codeblock ````markdown chứa đúng 1 cặp [[RESP]]...[[/RESP]].\n\
2. Cần thao tác máy/file/MCP thì xuất [[CALL]] hoặc [[PATCH]]...[[/PATCH]] bên trong [[RESP]], đừng bảo tự chạy tay.\n\
3. Trả lời Markdown gọn cho màn hình điện thoại bên trong [[RESP]].";

/// Duck.ai giới hạn cứng 16.000 ký tự mỗi tin nhắn trong composer.
/// Giữ lại 30% phần đầu và 70% phần đuôi (chứa yêu cầu/tool_result và nhắc format) nếu vượt ngưỡng.
pub fn clamp_duck_ai_prompt_length(prompt: &str, max_chars: usize) -> String {
    let char_count = prompt.chars().count();
    if char_count <= max_chars {
        return prompt.to_string();
    }
    let marker = "\n\n... [Đã rút gọn phần giữa để đáp ứng giới hạn 16.000 ký tự/tin nhắn của Duck.ai] ...\n\n";
    let marker_chars = marker.chars().count();
    let budget = max_chars.saturating_sub(marker_chars);
    let head_limit = (budget * 3) / 10;
    let tail_limit = budget.saturating_sub(head_limit);
    let head: String = prompt.chars().take(head_limit).collect();
    let tail: String = if tail_limit > 0 {
        prompt
            .chars()
            .skip(char_count.saturating_sub(tail_limit))
            .collect()
    } else {
        String::new()
    };
    format!("{head}{marker}{tail}")
}

/// Trích xuất `chatID` từ URL Duck.ai (`https://duck.ai/?chatID=...`).
pub fn parse_duck_ai_conversation_id(raw_url: &str) -> Option<String> {
    let query = raw_url.split_once('?')?.1.split('#').next().unwrap_or("");
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k == "chatID" {
            let trimmed = v.trim();
            if (8..=128).contains(&trimmed.len())
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Tạo URL hội thoại Duck.ai chuẩn dạng `https://duck.ai/?chatID=<id>`.
pub fn build_duck_ai_conversation_url(base_url: &str, conversation_id: &str) -> String {
    format!(
        "{}/?chatID={conversation_id}",
        base_url.trim_end_matches('/')
    )
}

pub fn normalize_duck_model_slug(label: &str) -> String {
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

pub fn detect_duck_limit_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 400 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("limit reached")
        || lower.contains("too many requests")
        || lower.contains("rate limit")
        || lower.contains("daily limit")
    {
        Some(trimmed.to_string())
    } else {
        None
    }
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

/// Cấu hình tùy chỉnh phản hồi (tone / độ dài / hướng dẫn) trên Duck.ai.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DuckCustomizeResponsesConfig {
    pub tone: Option<String>,
    pub length: Option<String>,
    pub custom_instructions: Option<String>,
}

/// Phát hiện thông báo hội thoại quá dài cần compaction / mở chat mới trên Duck.ai.
pub fn detect_duck_compaction_banner(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "conversation is getting long",
        "context limit",
        "start a new chat",
        "too long to continue",
        "summarize this chat",
        "hội thoại quá dài",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

/// Áp dụng tùy chỉnh phản hồi trên Duck.ai nếu popup Customize tồn tại.
pub async fn apply_duck_customize_responses(
    session: &CdpPageSession,
    cfg: &DuckCustomizeResponsesConfig,
) -> bool {
    if cfg.tone.is_none() && cfg.length.is_none() && cfg.custom_instructions.is_none() {
        return false;
    }
    let btn_json =
        serde_json::to_string(DUCK_CUSTOMIZE_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let opened: bool = session
        .eval_value(
            &format!(
                "(() => {{ const b = document.querySelector({btn_json}); if (!b) return false; b.click(); return true; }})()"
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return false;
    }
    let instr_json = serde_json::to_string(cfg.custom_instructions.as_deref().unwrap_or(""))
        .unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_value(
            &format!(
                r#"(() => {{
                    const area = document.querySelector('[role="dialog"] textarea');
                    const text = {instr_json};
                    if (area && text) {{
                        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
                        if (setter) setter.call(area, text); else area.value = text;
                        area.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    }}
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Tự động nhấn nút compaction / mở chat mới nếu Duck.ai báo hội thoại quá dài.
pub async fn handle_duck_compaction_if_needed(session: &CdpPageSession) -> bool {
    let err_json = serde_json::to_string(DUCK_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let text: String = session
        .eval_json(
            &format!(
                "(() => Array.from(document.querySelectorAll({err_json})).map(e => e.innerText || '').join('\\n'))()"
            ),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or_default();
    if !detect_duck_compaction_banner(&text) {
        return false;
    }
    let act_json =
        serde_json::to_string(DUCK_COMPACTION_ACTION_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_value(
            &format!(
                "(() => {{ const b = document.querySelector({act_json}); if (!b) return false; b.click(); return true; }})()"
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct DuckAiAdapterConfig {
    pub idle_timeout_ms: u64,
    pub hard_timeout_ms: u64,
    pub interaction_profile: HumanInteractionProfileName,
    pub custom_base_url: Option<String>,
}

impl Default for DuckAiAdapterConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: 150_000,
            hard_timeout_ms: 300_000,
            interaction_profile: HumanInteractionProfileName::Balanced,
            custom_base_url: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct DuckAiAdapter {
    config: DuckAiAdapterConfig,
    sessions: Arc<Mutex<HashMap<String, CdpPageSession>>>,
}

impl std::fmt::Debug for DuckAiAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DuckAiAdapter")
            .field("config", &self.config)
            .finish()
    }
}

impl DuckAiAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: DuckAiAdapterConfig) -> Self {
        Self {
            config,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn base_url(&self) -> &str {
        self.config
            .custom_base_url
            .as_deref()
            .unwrap_or(DUCK_AI_ORIGIN)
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

#[async_trait]
impl WebTextTurnProvider for DuckAiAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::DuckAi
    }

    fn origin_url(&self) -> &'static str {
        DUCK_AI_ORIGIN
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
        notify_phase(TurnExecutionPhase::Navigating);
        let (session, cdp_connect_ms) = self.get_or_connect_session(surface).await?;
        let target_url = input
            .existing_conversation_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(|id| build_duck_ai_conversation_url(self.base_url(), id.trim()))
            .unwrap_or_else(|| self.base_url().to_string());
        let cur_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        let need_navigate = if let Some(expected_id) = input.existing_conversation_id.as_deref() {
            parse_duck_ai_conversation_id(&cur_url).as_deref() != Some(expected_id.trim())
        } else {
            !cur_url.starts_with(self.base_url())
                || parse_duck_ai_conversation_id(&cur_url).is_some()
        };
        if need_navigate {
            session
                .navigate(&target_url, Duration::from_secs(25))
                .await?;
        }
        wait_for_selector(
            &session,
            DUCK_COMPOSER,
            Duration::from_secs(15),
            "khung nhập Duck.ai",
        )
        .await?;

        let _ = session
            .eval_value(
                &format!(
                    "(() => {{ const b = document.querySelector({}); if (b) b.click(); return true; }})()",
                    serde_json::to_string(DUCK_LOCATION_DECLINE)
                        .unwrap_or_else(|_| "\"\"".to_string())
                ),
                Duration::from_secs(1),
            )
            .await;

        let _ = install_clipboard_salvage(
            &session,
            Some(self.base_url()),
            true,
            Duration::from_secs(2),
        )
        .await;

        let actions_json =
            serde_json::to_string(DUCK_MESSAGE_ACTIONS).unwrap_or_else(|_| "\"\"".to_string());
        let copy_json =
            serde_json::to_string(DUCK_COPY_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let stop_json =
            serde_json::to_string(DUCK_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
        let limit_json =
            serde_json::to_string(DUCK_USAGE_LIMIT_BANNER).unwrap_or_else(|_| "\"\"".to_string());
        let err_json =
            serde_json::to_string(DUCK_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
        let live_json =
            serde_json::to_string(DUCK_LIVE_REGION).unwrap_or_else(|_| "\"\"".to_string());

        let baseline_js = format!(
            r#"(() => {{
                const h3s = Array.from(document.querySelectorAll('h3')).filter(el => (el.textContent || '').trim() === 'Duck.ai said');
                const acts = Array.from(document.querySelectorAll({actions_json}));
                return {{ h3Count: h3s.length, actCount: acts.length }};
            }})()"#
        );
        let baseline_val = session
            .eval_value(&baseline_js, Duration::from_secs(3))
            .await
            .unwrap_or(serde_json::Value::Null);
        let baseline_h3_count = baseline_val
            .get("h3Count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let baseline_act_count = baseline_val
            .get("actCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;

        if input.assistant_mode && input.existing_conversation_id.is_none() {
            let _ = apply_duck_customize_responses(
                &session,
                &DuckCustomizeResponsesConfig {
                    custom_instructions: Some(DUCK_AI_ASSISTANT_CUSTOM_INSTRUCTIONS.to_string()),
                    ..Default::default()
                },
            )
            .await;
        }
        let _ = handle_duck_compaction_if_needed(&session).await;
        notify_phase(TurnExecutionPhase::Submitting);
        let safe_prompt =
            clamp_duck_ai_prompt_length(&input.prompt, DUCK_AI_COMPOSER_SAFE_MAX_CHARS);
        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        driver
            .insert_text(
                &session,
                DUCK_COMPOSER,
                &safe_prompt,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await?;

        if driver
            .click_selector(&session, DUCK_SEND_BUTTON, Duration::from_secs(3))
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

        let poll_config = {
            let mut cfg = DomPollConfig::new(
                "Duck.ai",
                surface.profile_id.clone(),
                turn_start,
                Duration::from_millis(self.config.hard_timeout_ms),
                Duration::from_millis(self.config.idle_timeout_ms),
            );
            cfg.no_start_timeout = Some(Duration::from_secs(45));
            cfg.no_start_message = Some(
                "Duck.ai không bắt đầu sinh phản hồi sau 45 giây (kiểm tra Show Browser hoặc selector Send/limit)."
                    .to_string(),
            );
            cfg.stale_generating_with_copy_timeout = Some(Duration::from_secs(6));
            cfg
        };
        let raw_html = poll_dom_response(&session, poll_config, |hints| {
            let session = &session;
            let profile_id = surface.profile_id.as_str();
            let stop_json = stop_json.as_str();
            let live_json = live_json.as_str();
            let limit_json = limit_json.as_str();
            let err_json = err_json.as_str();
            let actions_json = actions_json.as_str();
            let copy_json = copy_json.as_str();
            async move {
                let should_scroll =
                    hints.last_len == 0 || hints.last_was_generating || hints.last_len_changed;
                let poll_js = format!(
                    r#"(() => {{
                        const isVisible = (el) => {{
                            if (!el) return false;
                            const r = el.getBoundingClientRect();
                            if (r.width <= 0 || r.height <= 0) return false;
                            const s = window.getComputedStyle(el);
                            return s.display !== 'none' && s.visibility !== 'hidden';
                        }};
                        const generating = Array.from(document.querySelectorAll({stop_json})).some(isVisible);
                        const liveText = Array.from(document.querySelectorAll({live_json}))
                            .map(el => (el.textContent || '').trim()).join(' ');
                        const announcedDone = /response complete/i.test(liveText);
                        let limitText = '';
                        for (const el of document.querySelectorAll({limit_json} + ', ' + {err_json})) {{
                            if (!isVisible(el)) continue;
                            const t = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
                            if (t && t.length <= 320 && !/\[\[RESP\]\]|\[\[CALL\]\]|\[\[PATCH\]\]|```/i.test(t) &&
                                /daily\s+(?:usage\s+)?limit|rate\s+limit|too\s+many\s+requests|please\s+try\s+a\s+shorter\s+message/i.test(t)) {{
                                limitText = t;
                                break;
                            }}
                        }}
                        const findTurnContainer = (heading) => {{
                            let current = heading.parentElement;
                            let best = current || heading;
                            while (current && current !== document.body && current.tagName !== 'MAIN') {{
                                const allH3 = Array.from(current.querySelectorAll('h3'));
                                const hasUser = allH3.some(h => (h.textContent || '').trim() === 'You said');
                                const aiCount = allH3.filter(h => (h.textContent || '').trim() === 'Duck.ai said').length;
                                if (hasUser || aiCount !== 1) break;
                                best = current;
                                if (current.querySelector('button[aria-label="Copy to clipboard"]')) break;
                                current = current.parentElement;
                            }}
                            return best;
                        }};
                        const h3s = Array.from(document.querySelectorAll('h3')).filter(el => (el.textContent || '').trim() === 'Duck.ai said');
                        const acts = Array.from(document.querySelectorAll({actions_json}));
                        let container = null;
                        let hasNew = false;
                        if (h3s.length > {baseline_h3_count}) {{
                            container = findTurnContainer(h3s[h3s.length - 1]);
                            hasNew = true;
                        }} else if (acts.length > {baseline_act_count}) {{
                            container = acts[acts.length - 1].parentElement || document.body;
                            hasNew = true;
                        }}
                        if (!hasNew || !container) {{
                            return {{ hasNew: false, generating, announcedDone, hasCopy: false, html: '', len: 0, limitText }};
                        }}
                        if ({should_scroll}) {{
                            {JS_SCROLL_ELEMENT_TO_BOTTOM}
                            __codexScrollToBottom(container);
                        }}
                        const hasCopy = Boolean(container.querySelector({copy_json}));
                        const rawLen = (container.textContent || '').trim().length;
                        if (generating) {{
                            return {{ hasNew: true, generating: true, announcedDone, hasCopy, html: '', len: rawLen, limitText }};
                        }}
                        const clone = container.cloneNode(true);
                        for (const h3 of Array.from(clone.querySelectorAll('h3'))) {{
                            if ((h3.textContent || '').trim() === 'Duck.ai said') {{
                                const next = h3.nextElementSibling;
                                if (next && !['P','PRE','UL','OL'].includes(next.tagName) && (next.textContent || '').trim().length <= 40 && !next.querySelector('p, pre, code')) {{
                                    next.remove();
                                }}
                                h3.remove();
                            }}
                        }}
                        for (const btn of Array.from(clone.querySelectorAll('button'))) {{
                            const label = (btn.getAttribute('aria-label') || btn.textContent || '').trim();
                            if (/^(?:show|hide)\s+reasoning\b/i.test(label)) {{
                                const pid = btn.getAttribute('aria-controls');
                                if (pid) clone.querySelector('#' + CSS.escape(pid))?.remove();
                            }}
                            btn.remove();
                        }}
                        for (const bar of Array.from(clone.querySelectorAll({actions_json}))) bar.remove();
                        for (const hid of Array.from(clone.querySelectorAll('[aria-hidden="true"]'))) hid.remove();
                        const cleanedLen = (clone.textContent || '').trim().length;
                        return {{ hasNew: true, generating: false, announcedDone, hasCopy, html: clone.innerHTML || '', len: cleanedLen, limitText }};
                    }})()"#
                );
                let val = match eval_poll_json_object(
                    session,
                    &poll_js,
                    Duration::from_secs(5),
                    "Duck.ai",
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
                let limit_text = val.get("limitText").and_then(|v| v.as_str()).unwrap_or("");
                if !limit_text.is_empty() {
                    if limit_text.to_ascii_lowercase().contains("shorter message") {
                        return DomPollProbeOutcome::FatalError(HubError::InvalidRequest(format!(
                            "Duck.ai từ chối tin nhắn quá dài: {limit_text}"
                        )));
                    }
                    if let Some(msg) = detect_duck_limit_text(limit_text) {
                        return DomPollProbeOutcome::FatalError(HubError::QuotaExhausted {
                            provider: ProviderId::DuckAi,
                            profile_id: profile_id.to_string(),
                            reset_at: None,
                            message: msg,
                        });
                    }
                }
                let has_new = val.get("hasNew").and_then(|v| v.as_bool()).unwrap_or(false);
                let generating = val
                    .get("generating")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let announced_done = val
                    .get("announcedDone")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let has_copy = val
                    .get("hasCopy")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let html = val
                    .get("html")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let diag = format!(
                    "hasNew={has_new}, len={len}, lastLen={}, gen={generating}, done={announced_done}, hasCopy={has_copy}",
                    hints.last_len,
                );
                DomPollProbeOutcome::Sample(DomPollStep {
                    is_new: has_new,
                    generating,
                    text_len: len,
                    extra_activity_metric: 0,
                    has_copy_action: has_copy,
                    can_finalize: true,
                    required_stable_cycles: if announced_done && has_copy { 1 } else { 3 },
                    payload: html,
                    diag,
                })
            }
        })
        .await?;

        notify_phase(TurnExecutionPhase::Extracting);
        let _ = clear_salvaged_clipboard(&session, Duration::from_millis(500)).await;
        let clicked_copy: bool = session
            .eval_json(
                &format!(
                    r#"(() => {{
                        const btns = Array.from(document.querySelectorAll({copy_json}));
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

        let after_url: String = session
            .eval_json("location.href", Duration::from_secs(2))
            .await
            .unwrap_or_default();
        let conversation_id =
            parse_duck_ai_conversation_id(&after_url).or(input.existing_conversation_id);

        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id,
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
impl ModelDiscoveryProvider for DuckAiAdapter {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        let mut models = vec![DiscoveredModel {
            provider: ProviderId::DuckAi,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "Duck.ai - Auto".to_string(),
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            priority: 0,
        }];
        let (session, _) = self.get_or_connect_session(surface).await?;
        let item_json =
            serde_json::to_string(DUCK_MODEL_MENU_ITEM).unwrap_or_else(|_| "\"\"".to_string());
        if let Ok(labels) = session
            .eval_json::<Vec<String>>(
                &format!(
                    "(() => Array.from(document.querySelectorAll({item_json})).map(e => (e.innerText || e.textContent || '').trim()).filter(Boolean))()"
                ),
                Duration::from_secs(3),
            )
            .await
        {
            for (idx, label) in labels.into_iter().enumerate() {
                let first = label.lines().next().unwrap_or(&label).trim();
                let slug = normalize_duck_model_slug(first);
                if slug.is_empty() || slug == "auto" || models.iter().any(|m| m.slug == slug) {
                    continue;
                }
                models.push(DiscoveredModel {
                    provider: ProviderId::DuckAi,
                    slug,
                    remote_model_id: Some(first.to_string()),
                    display_name: format!("Duck.ai - {first}"),
                    supports_reasoning: true,
                    supported_reasoning_levels: Vec::new(),
                    priority: (idx + 1) as u32,
                });
            }
        }
        Ok(models)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_slug_and_detects_limits() {
        assert_eq!(normalize_duck_model_slug("GPT-4o mini"), "gpt-4o-mini");
        assert!(detect_duck_limit_text("Daily limit reached, try again later").is_some());
        assert!(detect_duck_limit_text("Response OK").is_none());
    }

    #[test]
    fn detects_duck_compaction_banner_and_customize_config() {
        assert!(detect_duck_compaction_banner(
            "This conversation is getting long. Start a new chat to continue."
        ));
        assert!(!detect_duck_compaction_banner("All systems normal"));
        let cfg = DuckCustomizeResponsesConfig {
            tone: Some("concise".into()),
            length: Some("short".into()),
            custom_instructions: Some("Trả lời ngắn gọn".into()),
        };
        assert_eq!(cfg.tone.as_deref(), Some("concise"));
    }

    #[test]
    fn clamps_long_prompt_and_parses_duck_chat_id() {
        let short = "hello duck";
        assert_eq!(clamp_duck_ai_prompt_length(short, 100), short);

        let long = format!("HEAD-{}TAIL", "x".repeat(200));
        let clamped = clamp_duck_ai_prompt_length(&long, 120);
        assert!(clamped.chars().count() <= 120);
        assert!(clamped.starts_with("HEAD-"));
        assert!(clamped.ends_with("TAIL"));

        assert_eq!(
            parse_duck_ai_conversation_id("https://duck.ai/?chatID=abc12345_xyz-99"),
            Some("abc12345_xyz-99".to_string())
        );
        assert_eq!(parse_duck_ai_conversation_id("https://duck.ai/"), None);
    }
}
