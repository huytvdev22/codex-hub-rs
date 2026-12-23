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
    "span#m365-chat-editor-target-element[role=\"textbox\"], ",
    "#m365-chat-editor-target-element, ",
    ".fai-BebopLiteChatInput [role=\"textbox\"], ",
    ".fai-ChatInput [role=\"textbox\"], ",
    "[role=\"textbox\"][contenteditable=\"true\"]:not([aria-readonly=\"true\"]):not([aria-label*=\"Code editor\" i]), ",
    "div[contenteditable=\"true\"]:not([aria-readonly=\"true\"]):not([aria-label*=\"Code editor\" i]), ",
    "textarea:not([aria-readonly=\"true\"])"
);
pub const M365_SEND_BUTTON: &str = concat!(
    "button[type=\"submit\"][aria-label=\"Send\"]:not([aria-label*=\"Stop\"]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[aria-label=\"Send\"]:not([aria-label*=\"Stop\"]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[type=\"submit\"][aria-label*=\"Gửi\" i]:not([aria-label*=\"Dừng\" i]):not(:has(.fai-SendButton__stopIcon)), ",
    "button[aria-label=\"Gửi\"]:not([aria-label*=\"Dừng\"]):not(:has(.fai-SendButton__stopIcon)), ",
    ".fai-BebopLiteChatInput__actions button[type=\"submit\"]:has(.fai-SendButton__sendIcon):not(:has(.fai-SendButton__stopIcon))"
);
pub const M365_MODE_SWITCHER: &str = concat!(
    "#gptModeSwitcher, ",
    "button[id*=\"gptModeSwitcher\"], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Model Selector\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Tự động\" i], ",
    "button[aria-haspopup=\"menu\"][aria-label*=\"Auto\" i]"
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

/// Chế độ suy luận thật trên giao diện M365 Copilot (song ngữ EN/VI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M365CapabilityMode {
    Auto,
    QuickResponse,
    ThinkDeeper,
}

/// Ánh xạ `(model_slug, reasoning_effort)` sang chế độ thật của M365 Copilot.
pub fn resolve_m365_mode(model_slug: &str, reasoning_effort: Option<&str>) -> M365CapabilityMode {
    let slug = model_slug.trim().to_ascii_lowercase();
    if slug.contains("think") || slug.contains("deeper") || slug.contains("reason") {
        return M365CapabilityMode::ThinkDeeper;
    }
    if slug.contains("quick") || slug.contains("fast") {
        return M365CapabilityMode::QuickResponse;
    }
    if let Some(eff) = reasoning_effort.map(|s| s.trim().to_ascii_lowercase()) {
        return match eff.as_str() {
            "low" | "fast" | "minimal" | "quick" | "nhanh" | "thấp" => {
                M365CapabilityMode::QuickResponse
            }
            "high" | "xhigh" | "max" | "deep" | "think" | "cao" => M365CapabilityMode::ThinkDeeper,
            _ => M365CapabilityMode::Auto,
        };
    }
    M365CapabilityMode::Auto
}

/// Chọn chế độ (`Tự động` / `Phản hồi nhanh` / `Tư duy sâu`) trên M365 Copilot (hỗ trợ cả menu 1 cấp & submenu 2 cấp EN/VI).
pub async fn select_m365_mode(session: &CdpPageSession, mode: M365CapabilityMode) -> bool {
    let switcher_json =
        serde_json::to_string(M365_MODE_SWITCHER).unwrap_or_else(|_| "\"\"".to_string());
    let (target_key, target_testid) = match mode {
        M365CapabilityMode::Auto => ("auto", "gptSubMenuModelTrigger-Magic"),
        M365CapabilityMode::QuickResponse => ("quick", "gptSubMenuModelTrigger-Chat"),
        M365CapabilityMode::ThinkDeeper => ("think", "gptSubMenuModelTrigger-Reasoning"),
    };

    let check_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const findSwitcher = () => {{
                const direct = Array.from(document.querySelectorAll({switcher_json})).find(isVis);
                if (direct) return direct;
                return Array.from(document.querySelectorAll('button[aria-haspopup="menu"], div[aria-haspopup="menu"]'))
                    .find((el) => isVis(el) && /(?:tự\s*động|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|\bauto\b|quick\s*response|think\s*deeper)/i.test(el.innerText || el.textContent || '')) || null;
            }};
            const sw = findSwitcher();
            if (!sw) return {{ found: false, already: false }};
            const txt = ((sw.innerText || sw.textContent || '') + ' ' + (sw.getAttribute('aria-label') || '')).toLowerCase();
            const key = '{target_key}';
            const already = key === 'auto'
                ? /(?:tự\s*động|\bauto\b)/i.test(txt)
                : key === 'quick'
                    ? /(?:phản\s*hồi\s*nhanh|quick\s*response|\bquick\b)/i.test(txt)
                    : /(?:tư\s*duy\s*sâu|think\s*deeper|\bthink\b|reasoning)/i.test(txt);
            return {{ found: true, already }};
        }})()"#
    );
    let state: serde_json::Value = session
        .eval_read_state(&check_js)
        .await
        .unwrap_or(serde_json::Value::Null);
    if !state
        .get("found")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return false;
    }
    if state
        .get("already")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return true;
    }

    // Mở menu switcher.
    let open_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const sw = Array.from(document.querySelectorAll({switcher_json})).find(isVis)
                || Array.from(document.querySelectorAll('button[aria-haspopup="menu"], div[aria-haspopup="menu"]'))
                    .find((el) => isVis(el) && /(?:tự\s*động|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|\bauto\b|quick\s*response|think\s*deeper)/i.test(el.innerText || el.textContent || ''));
            if (!sw) return false;
            try {{ sw.focus(); }} catch {{}}
            sw.click();
            return true;
        }})()"#
    );
    let opened: bool = session
        .eval_value(&open_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return false;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    let try_click_item_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                const st = getComputedStyle(el);
                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
            }};
            const menus = Array.from(document.querySelectorAll('[role="menu"], .fui-MenuPopover, .fui-MenuList')).filter(isVis);
            const testIdSel = '[data-testid="{target_testid}"], [id*="{target_testid}"]';
            const matchRe = '{target_key}' === 'auto'
                ? /(?:tự\s*động|\bauto\b)/i
                : '{target_key}' === 'quick'
                    ? /(?:phản\s*hồi\s*nhanh|quick\s*response|\bquick\b)/i
                    : /(?:tư\s*duy\s*sâu|think\s*deeper|\bthink\b|reasoning)/i;
            for (const m of menus) {{
                const byId = Array.from(m.querySelectorAll(testIdSel)).find(isVis);
                if (byId && byId.getAttribute('aria-haspopup') !== 'menu') {{
                    byId.click();
                    return 'clicked';
                }}
            }}
            // Ưu tiên item ở submenu sâu nhất (leaf item không mở submenu con).
            for (let i = menus.length - 1; i >= 0; i -= 1) {{
                const items = Array.from(menus[i].querySelectorAll('[role="menuitemradio"], [role="menuitem"], .fui-MenuItem')).filter(isVis);
                const hit = items.find((el) => el.getAttribute('aria-haspopup') !== 'menu' && matchRe.test(el.innerText || el.textContent || ''));
                if (hit) {{
                    hit.click();
                    return 'clicked';
                }}
            }}
            // Nếu chưa thấy leaf item -> thử hover/click dòng cha mở submenu cấp 2 (vd "Tự động >").
            for (const m of menus) {{
                const items = Array.from(m.querySelectorAll('[role="menuitem"], .fui-MenuItem')).filter(isVis);
                const parent = items.find((el) => el.getAttribute('aria-haspopup') === 'menu' || el.querySelector('[class*="submenu" i], svg'));
                if (parent && /(?:tự\s*động|\bauto\b|phản\s*hồi\s*nhanh|tư\s*duy\s*sâu|quick|think)/i.test(parent.innerText || parent.textContent || '')) {{
                    const r = parent.getBoundingClientRect();
                    const opts = {{ bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                    for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove']) {{
                        try {{ parent.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
                    }}
                    try {{ parent.click(); }} catch {{}}
                    return 'opened_sub';
                }}
            }}
            return 'not_found';
        }})()"#
    );

    let first_res = session
        .eval_value(&try_click_item_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    let clicked = if first_res == "clicked" {
        true
    } else if first_res == "opened_sub" {
        tokio::time::sleep(Duration::from_millis(220)).await;
        session
            .eval_value(&try_click_item_js, Duration::from_secs(2))
            .await
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .as_deref()
            == Some("clicked")
    } else {
        false
    };

    let _ = session
        .dispatch_key_event(
            "keyDown",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(300),
        )
        .await;
    let _ = session
        .dispatch_key_event(
            "keyUp",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(300),
        )
        .await;
    clicked
}

/// Đính kèm file in-memory qua menu `+` trên M365 Copilot (tự mở plus-menu và chỉ tìm trong popover đang visible).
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
        let clicked_plus: bool = session
            .eval_value(
                &format!(
                    "(() => {{ const b = Array.from(document.querySelectorAll({plus_json})).find(el => {{ const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }}); if (!b) return false; b.click(); return true; }})()"
                ),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if clicked_plus {
            tokio::time::sleep(Duration::from_millis(220)).await;
            let item_json = serde_json::to_string(M365_UPLOAD_FROM_DEVICE_ITEM)
                .unwrap_or_else(|_| "\"\"".to_string());
            let hit_item: bool = session
                .eval_value(
                    &format!(
                        r#"(() => {{
                            const isVis = (el) => {{
                                if (!el || !el.isConnected) return false;
                                const r = el.getBoundingClientRect();
                                const st = getComputedStyle(el);
                                return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                            }};
                            const menus = Array.from(document.querySelectorAll('[role="menu"], [role="listbox"], .fui-MenuPopover')).filter(isVis);
                            for (const m of menus) {{
                                const hit = Array.from(m.querySelectorAll({item_json})).find(el => isVis(el) && /upload from this device|upload file|tải lên từ thiết bị|tải tệp lên/i.test(el.innerText || el.textContent || ''));
                                if (hit) {{
                                    hit.click();
                                    return true;
                                }}
                            }}
                            return false;
                        }})()"#
                    ),
                    Duration::from_secs(2),
                )
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !hit_item {
                let _ = session
                    .dispatch_key_event(
                        "keyDown",
                        "Escape",
                        "Escape",
                        Some(27),
                        None,
                        Duration::from_millis(300),
                    )
                    .await;
                let _ = session
                    .dispatch_key_event(
                        "keyUp",
                        "Escape",
                        "Escape",
                        Some(27),
                        None,
                        Duration::from_millis(300),
                    )
                    .await;
            }
        }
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
                "(() => Array.from(document.querySelectorAll({sel_json})).some(el => {{ if (!el || !el.isConnected) return false; const r = el.getBoundingClientRect(); const st = getComputedStyle(el); return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0'; }}))()"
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
        if !cur_url.starts_with(self.base_url()) || !cur_url.to_ascii_lowercase().contains("/chat")
        {
            let chat_url = self
                .config
                .custom_base_url
                .as_deref()
                .map(|b| format!("{}/chat", b.trim_end_matches('/')))
                .unwrap_or_else(|| M365_CHAT_URL.to_string());
            session.navigate(&chat_url, Duration::from_secs(25)).await?;
            let after_nav_url: String = session
                .eval_json("location.href", Duration::from_secs(3))
                .await
                .unwrap_or_default();
            if is_m365_login_url(&after_nav_url) {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::M365Copilot,
                    profile_id: surface.profile_id.clone(),
                    message: "Phiên M365 Copilot chưa đăng nhập hoặc đã hết hạn.".to_string(),
                });
            }
        }
        wait_for_selector(
            &session,
            M365_EDITOR,
            Duration::from_secs(15),
            "khung nhập M365 Copilot",
        )
        .await?;

        let target_mode = resolve_m365_mode(&input.model_slug, input.reasoning_effort.as_deref());
        if target_mode != M365CapabilityMode::Auto {
            let _ = select_m365_mode(&session, target_mode).await;
        }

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

        wait_for_selector(
            &session,
            M365_EDITOR,
            Duration::from_secs(6),
            "khung nhập M365 Copilot",
        )
        .await?;
        let driver = HumanInteractionDriver::new(self.config.interaction_profile);
        let first_insert = driver
            .insert_text(
                &session,
                M365_EDITOR,
                &prompt_to_send,
                InsertTextOptions::default(),
                Duration::from_secs(10),
            )
            .await;
        if let Err(err) = first_insert {
            let is_detached = err.to_string().contains("found=false");
            if is_detached {
                wait_for_selector(
                    &session,
                    M365_EDITOR,
                    Duration::from_secs(5),
                    "khung nhập M365 Copilot",
                )
                .await?;
                driver
                    .insert_text(
                        &session,
                        M365_EDITOR,
                        &prompt_to_send,
                        InsertTextOptions::default(),
                        Duration::from_secs(10),
                    )
                    .await?;
            } else {
                return Err(err);
            }
        }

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
        Ok(vec![DiscoveredModel {
            provider: ProviderId::M365Copilot,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "M365 Copilot - Auto".to_string(),
            supports_reasoning: true,
            priority: 0,
        }])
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

    #[test]
    fn resolves_m365_mode_and_discovers_single_auto_model() {
        assert_eq!(resolve_m365_mode("auto", None), M365CapabilityMode::Auto);
        assert_eq!(
            resolve_m365_mode("m365-copilot/auto", Some("low")),
            M365CapabilityMode::QuickResponse
        );
        assert_eq!(
            resolve_m365_mode("m365-copilot/auto", Some("high")),
            M365CapabilityMode::ThinkDeeper
        );
        assert_eq!(
            resolve_m365_mode("m365-copilot/think-deeper", None),
            M365CapabilityMode::ThinkDeeper
        );
    }
}
