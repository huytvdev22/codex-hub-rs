//! Adapter Microsoft 365 Copilot (`m365.cloud.microsoft/chat`):
//! Fluent editor selector, phát hiện quota/giới hạn ngày EN/VI (chống false-positive),
//! và loại bỏ prefix `"Copilot said:"`.

use async_trait::async_trait;
use hub_cdp::{
    attach_in_memory_files, block_downloads, CdpPageSession, CdpSessionConfig, FileAttachMode,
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
    "#m365-chat-editor-target-element, ",
    ".fai-BebopLiteChatInput [role=\"textbox\"], ",
    ".fai-ChatInput [role=\"textbox\"], ",
    "div[contenteditable=\"true\"]:not([aria-readonly=\"true\"]), ",
    "textarea:not([aria-readonly=\"true\"])"
);
pub const M365_SEND_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label=\"Send\"]:not([aria-label*=\"Stop\"]), ",
    "button[aria-label=\"Send\"]:not([aria-label*=\"Stop\"])"
);
pub const M365_STOP_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label=\"Stop generating\"], ",
    "button[aria-label*=\"Stop generating\" i], ",
    "button[aria-label*=\"Dừng tạo\" i], ",
    ".fai-SendButton__stopIcon, ",
    "[data-testid=\"stop-button\"]"
);
pub const M365_COPILOT_CONTENT: &str = ".fai-CopilotMessage__content";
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

/// Đính kèm file in-memory qua menu `+` trên M365 Copilot (tự mở plus-menu nếu input file chưa có).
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
        let _ = session
            .eval_value(
                &format!(
                    "(() => {{ const b = document.querySelector({plus_json}); if (!b) return false; b.click(); return true; }})()"
                ),
                Duration::from_secs(2),
            )
            .await;
        let item_json = serde_json::to_string(M365_UPLOAD_FROM_DEVICE_ITEM)
            .unwrap_or_else(|_| "\"\"".to_string());
        let _ = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const items = Array.from(document.querySelectorAll({item_json}));
                        const hit = items.find(el => /upload from this device|upload file|tải lên từ thiết bị|tải tệp lên/i.test(el.innerText || el.textContent || ''));
                        if (!hit) return false;
                        hit.click();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await;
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
        if !cur_url.starts_with(self.base_url()) {
            let chat_url = self
                .config
                .custom_base_url
                .as_deref()
                .map(|b| format!("{}/chat", b.trim_end_matches('/')))
                .unwrap_or_else(|| M365_CHAT_URL.to_string());
            session.navigate(&chat_url, Duration::from_secs(25)).await?;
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
        let baseline_count: usize = session
            .eval_json(
                &format!("(() => document.querySelectorAll({content_json}).length)()"),
                Duration::from_secs(3),
            )
            .await
            .unwrap_or(0);

        let mut prompt_to_send = input.prompt.clone();
        notify_phase(TurnExecutionPhase::Submitting);
        if !input.documents.is_empty() {
            let files: Vec<InMemoryFile> = input.documents.iter().map(InMemoryFile::from).collect();
            if attach_files_via_plus_menu(&session, &files).await.is_err() {
                if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                    prompt_to_send = fallback;
                }
            }
        }

        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        driver
            .insert_text(
                &session,
                M365_EDITOR,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await?;

        if driver
            .click_selector(&session, M365_SEND_BUTTON, Duration::from_secs(3))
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

        let stop_json =
            serde_json::to_string(M365_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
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
                    message: "Quá thời gian tối đa chờ M365 Copilot phản hồi.".to_string(),
                });
            }
            if last_activity.elapsed() >= idle_timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: last_activity.elapsed().as_millis() as u64,
                    message: "M365 Copilot ngừng cập nhật quá thời gian chờ.".to_string(),
                });
            }
            if session.is_closed() {
                return Err(HubError::Upstream(
                    "Cửa sổ/phiên trình duyệt M365 Copilot đã bị đóng giữa chừng.".to_string(),
                ));
            }
            let poll_js = format!(
                r#"(() => {{
                    const msgs = Array.from(document.querySelectorAll({content_json}));
                    const generating = Boolean(document.querySelector({stop_json}));
                    if (msgs.length <= {baseline_count}) {{
                        return {{ count: msgs.length, generating, html: '', txt: '', len: 0 }};
                    }}
                    const last = msgs[msgs.length - 1];
                    {JS_SCROLL_ELEMENT_TO_BOTTOM}
                    __codexScrollToBottom(last);
                    const txt = last.innerText || last.textContent || '';
                    return {{ count: msgs.length, generating, html: last.innerHTML || '', txt, len: txt.length }};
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
                            "Cửa sổ/phiên trình duyệt M365 Copilot đã bị đóng giữa chừng."
                                .to_string(),
                        ));
                    }
                    consecutive_eval_errors += 1;
                    if consecutive_eval_errors >= 3 {
                        return Err(err);
                    }
                    serde_json::Value::Null
                }
            };
            let txt = val.get("txt").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(quota_msg) = detect_m365_message_quota_error(txt) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::M365Copilot,
                    profile_id: surface.profile_id.clone(),
                    reset_at: None,
                    message: quota_msg,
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

        let cleaned = strip_copilot_leading_prefix(&html_to_clean_markdown(&raw_html));
        notify_phase(TurnExecutionPhase::Extracting);
        Ok(WebTextTurnOutput {
            raw_response: cleaned,
            conversation_id: None,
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
        _surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        Ok(vec![
            DiscoveredModel {
                provider: ProviderId::M365Copilot,
                slug: "auto".to_string(),
                remote_model_id: None,
                display_name: "M365 Copilot - Auto".to_string(),
                supports_reasoning: true,
                priority: 0,
            },
            DiscoveredModel {
                provider: ProviderId::M365Copilot,
                slug: "think-deeper".to_string(),
                remote_model_id: Some("think_deeper".to_string()),
                display_name: "M365 Copilot - Think Deeper".to_string(),
                supports_reasoning: true,
                priority: 1,
            },
        ])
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
}
