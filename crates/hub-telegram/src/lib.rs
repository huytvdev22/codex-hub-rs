//! Cầu nối Telegram Bot long-polling chạy **in-process**.
//!
//! Tuyệt đối không ghi log hoặc trả về `bot_token` plaintext trong status/API công khai.

use hub_assistant::AssistantService;
use hub_core::{atomic_write_private_file, HubError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use uuid::Uuid;

pub const TELEGRAM_CONFIG_FILE: &str = "telegram.json";
pub const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";
pub const TELEGRAM_MESSAGE_LIMIT: usize = 4_000;

/// Cấu hình lưu trên đĩa (`~/.codex-hub/telegram.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramConfig {
    pub enabled: bool,
    pub bot_token: String,
    #[serde(default)]
    pub allowed_chat_ids: Vec<i64>,
    pub default_model: Option<String>,
    #[serde(default = "default_poll_timeout")]
    pub poll_timeout_secs: u64,
    #[serde(default)]
    pub api_base_url: Option<String>,
}

fn default_poll_timeout() -> u64 {
    25
}

impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bot_token: String::new(),
            allowed_chat_ids: Vec::new(),
            default_model: None,
            poll_timeout_secs: default_poll_timeout(),
            api_base_url: None,
        }
    }
}

impl TelegramConfig {
    pub fn file_path(hub_home: &Path) -> PathBuf {
        hub_home.join(TELEGRAM_CONFIG_FILE)
    }

    pub fn load_or_default(hub_home: &Path) -> Result<Self, HubError> {
        let path = Self::file_path(hub_home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("telegram.json không hợp lệ: {e}")))
    }

    pub fn save(&self, hub_home: &Path) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| HubError::Internal(format!("Serialize telegram.json lỗi: {e}")))?;
        atomic_write_private_file(&Self::file_path(hub_home), &bytes)
    }

    fn effective_api_base(&self) -> String {
        self.api_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_TELEGRAM_API_BASE)
            .trim_end_matches('/')
            .to_string()
    }
}

/// Trạng thái công khai (KHÔNG bao giờ chứa `bot_token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramPublicStatus {
    pub running: bool,
    pub enabled: bool,
    pub has_bot_token: bool,
    pub allowed_chat_ids: Vec<i64>,
    pub default_model: Option<String>,
    pub processed_messages: u64,
    pub last_error: Option<String>,
}

/// Cắt chuỗi dài đúng ranh giới ký tự UTF-8 (an toàn tuyệt đối với Tiếng Việt đa byte).
pub fn split_telegram_message(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(1);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;

    for ch in trimmed.chars() {
        if current_chars >= limit {
            chunks.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current.push(ch);
        current_chars += 1;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Trạng thái ghép đôi Telegram bằng mã ngắn hạn (TTL 10 phút).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramPairingState {
    pub active: bool,
    pub code: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub paired_chat_id: Option<i64>,
}

struct BridgeInner {
    hub_home: PathBuf,
    assistant: Arc<AssistantService>,
    running: AtomicBool,
    processed_messages: AtomicU64,
    last_error: Mutex<Option<String>>,
    stop_tx: Mutex<Option<watch::Sender<bool>>>,
    chat_models: Mutex<HashMap<i64, String>>,
    chat_epochs: Mutex<HashMap<i64, u64>>,
    pairing: Mutex<TelegramPairingState>,
}

/// Cầu nối Telegram in-process có thể `start()` / `stop()` an toàn từ `hub-api`, `hub-cli` hoặc `hub-desktop`.
#[derive(Clone)]
pub struct TelegramBridge {
    inner: Arc<BridgeInner>,
}

impl TelegramBridge {
    pub fn new(hub_home: impl Into<PathBuf>, assistant: Arc<AssistantService>) -> Self {
        Self {
            inner: Arc::new(BridgeInner {
                hub_home: hub_home.into(),
                assistant,
                running: AtomicBool::new(false),
                processed_messages: AtomicU64::new(0),
                last_error: Mutex::new(None),
                stop_tx: Mutex::new(None),
                chat_models: Mutex::new(HashMap::new()),
                chat_epochs: Mutex::new(HashMap::new()),
                pairing: Mutex::new(TelegramPairingState::default()),
            }),
        }
    }

    /// Tạo mã ghép đôi 6 ký tự (TTL 10 phút) để người dùng gửi `/pair <CODE>` từ Telegram.
    pub fn start_pairing(&self) -> TelegramPairingState {
        let raw = Uuid::new_v4().simple().to_string();
        let code = raw[..6].to_ascii_uppercase();
        let expires = unix_now_ms().saturating_add(10 * 60 * 1_000);
        let state = TelegramPairingState {
            active: true,
            code: Some(code),
            expires_at_ms: Some(expires),
            paired_chat_id: None,
        };
        if let Ok(mut g) = self.inner.pairing.lock() {
            *g = state.clone();
        }
        state
    }

    pub fn pairing_status(&self) -> TelegramPairingState {
        let now = unix_now_ms();
        if let Ok(mut g) = self.inner.pairing.lock() {
            if g.active && g.expires_at_ms.is_some_and(|exp| now >= exp) {
                g.active = false;
                g.code = None;
            }
            return g.clone();
        }
        TelegramPairingState::default()
    }

    pub fn cancel_pairing(&self) -> TelegramPairingState {
        let mut out = TelegramPairingState::default();
        if let Ok(mut g) = self.inner.pairing.lock() {
            g.active = false;
            g.code = None;
            g.expires_at_ms = None;
            out = g.clone();
        }
        out
    }

    /// Xử lý lệnh `/pair <CODE>` (dùng cả trong `poll_loop` và unit test).
    pub fn try_complete_pairing(&self, chat_id: i64, code_input: &str) -> Result<bool, HubError> {
        let matched = complete_pairing_inner(&self.inner, chat_id, code_input)?;
        Ok(matched)
    }

    pub fn get_config(&self) -> Result<TelegramConfig, HubError> {
        TelegramConfig::load_or_default(&self.inner.hub_home)
    }

    pub fn save_config(&self, cfg: &TelegramConfig) -> Result<(), HubError> {
        cfg.save(&self.inner.hub_home)
    }

    pub fn status(&self) -> TelegramPublicStatus {
        let cfg = self.get_config().unwrap_or_default();
        let last_error = self.inner.last_error.lock().ok().and_then(|g| g.clone());
        TelegramPublicStatus {
            running: self.inner.running.load(Ordering::Acquire),
            enabled: cfg.enabled,
            has_bot_token: !cfg.bot_token.trim().is_empty(),
            allowed_chat_ids: cfg.allowed_chat_ids,
            default_model: cfg.default_model,
            processed_messages: self.inner.processed_messages.load(Ordering::Relaxed),
            last_error,
        }
    }

    pub fn start(&self) -> Result<(), HubError> {
        let cfg = self.get_config()?;
        if cfg.bot_token.trim().is_empty() {
            return Err(HubError::InvalidRequest(
                "Chưa cấu hình bot_token trong telegram.json.".to_string(),
            ));
        }
        if self.inner.running.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (tx, rx) = watch::channel(false);
        if let Ok(mut guard) = self.inner.stop_tx.lock() {
            *guard = Some(tx);
        }
        let inner = self.inner.clone();
        tokio::spawn(async move {
            poll_loop(inner.clone(), cfg, rx).await;
            inner.running.store(false, Ordering::Release);
        });
        Ok(())
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.inner.stop_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(true);
            }
        }
        self.inner.running.store(false, Ordering::Release);
    }
}

async fn poll_loop(
    inner: Arc<BridgeInner>,
    mut cfg: TelegramConfig,
    mut stop_rx: watch::Receiver<bool>,
) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(
            cfg.poll_timeout_secs.saturating_add(10),
        ))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            set_last_error(&inner, format!("Khởi tạo HTTP client thất bại: {e}"));
            return;
        }
    };
    let base = cfg.effective_api_base();
    let token = cfg.bot_token.trim().to_string();
    let mut offset: i64 = 0;

    while !*stop_rx.borrow() {
        let url = format!("{base}/bot{token}/getUpdates");
        let req_fut = client
            .post(&url)
            .json(&json!({
                "offset": offset,
                "timeout": cfg.poll_timeout_secs
            }))
            .send();

        let resp = tokio::select! {
            _ = stop_rx.changed() => break,
            r = req_fut => r,
        };

        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                set_last_error(
                    &inner,
                    sanitize_token(&format!("Lỗi kết nối getUpdates: {e}"), &token),
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                set_last_error(
                    &inner,
                    sanitize_token(&format!("Lỗi parse getUpdates: {e}"), &token),
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };

        if let Some(updates) = body.get("result").and_then(Value::as_array) {
            for upd in updates {
                if let Some(uid) = upd.get("update_id").and_then(Value::as_i64) {
                    offset = offset.max(uid + 1);
                }
                let Some(msg) = upd.get("message") else {
                    continue;
                };
                let Some(chat_id) = msg
                    .get("chat")
                    .and_then(|c| c.get("id"))
                    .and_then(Value::as_i64)
                else {
                    continue;
                };
                let Some(text) = msg.get("text").and_then(Value::as_str).map(str::trim) else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }

                // Kiểm tra ghép đôi /pair <CODE> trước khi lọc allowed_chat_ids.
                if let Some(code_arg) = text.strip_prefix("/pair ") {
                    let reply = match complete_pairing_inner(&inner, chat_id, code_arg.trim()) {
                        Ok(true) => {
                            if !cfg.allowed_chat_ids.contains(&chat_id) {
                                cfg.allowed_chat_ids.push(chat_id);
                            }
                            format!(
                                "Ghép đôi thành công! Chat ID {chat_id} đã được thêm vào danh sách cho phép."
                            )
                        }
                        Ok(false) => "Mã ghép đôi không khớp hoặc đã hết hạn.".to_string(),
                        Err(e) => format!("Lỗi lưu pairing: {e}"),
                    };
                    let send_url = format!("{base}/bot{token}/sendMessage");
                    let _ = client
                        .post(&send_url)
                        .json(&json!({ "chat_id": chat_id, "text": reply }))
                        .send()
                        .await;
                    continue;
                }

                if !cfg.allowed_chat_ids.is_empty() && !cfg.allowed_chat_ids.contains(&chat_id) {
                    continue;
                }

                let reply = handle_message(&inner, &cfg, chat_id, text).await;
                inner.processed_messages.fetch_add(1, Ordering::Relaxed);
                for chunk in split_telegram_message(&reply, TELEGRAM_MESSAGE_LIMIT) {
                    let send_url = format!("{base}/bot{token}/sendMessage");
                    let _ = client
                        .post(&send_url)
                        .json(&json!({
                            "chat_id": chat_id,
                            "text": chunk
                        }))
                        .send()
                        .await;
                }
            }
        }
    }
}

async fn handle_message(
    inner: &BridgeInner,
    cfg: &TelegramConfig,
    chat_id: i64,
    text: &str,
) -> String {
    if text == "/start" || text == "/help" {
        return "Codex Hub Telegram Bridge (in-process)\nLệnh: /status, /models, /model <id>, /reset\nHoặc gửi tin nhắn bất kỳ để chat với Assistant.".to_string();
    }
    if text == "/status" {
        let count = inner.processed_messages.load(Ordering::Relaxed);
        let cur_model = current_model(inner, cfg, chat_id);
        return format!("Trạng thái: đang chạy in-process\nModel hiện tại: {cur_model}\nSố tin đã xử lý: {count}");
    }
    if text == "/models" {
        return match inner.assistant.list_models() {
            Ok(list) => {
                let names: Vec<String> = list.into_iter().map(|m| format!("- {}", m.id)).collect();
                format!("Các model khả dụng:\n{}", names.join("\n"))
            }
            Err(e) => format!("Lỗi đọc danh sách model: {e}"),
        };
    }
    if let Some(rest) = text.strip_prefix("/model ") {
        let model_id = rest.trim();
        if model_id.is_empty() {
            return "Cú pháp: /model <provider/slug>".to_string();
        }
        if let Ok(mut map) = inner.chat_models.lock() {
            map.insert(chat_id, model_id.to_string());
        }
        return format!("Đã chuyển model cho chat này sang: {model_id}");
    }
    if text == "/reset" {
        if let Ok(mut map) = inner.chat_epochs.lock() {
            let entry = map.entry(chat_id).or_insert(0);
            *entry += 1;
        }
        return "Đã đặt lại phiên hội thoại cho chat này.".to_string();
    }

    let epoch = inner
        .chat_epochs
        .lock()
        .ok()
        .and_then(|m| m.get(&chat_id).copied())
        .unwrap_or(0);
    let model = current_model(inner, cfg, chat_id);
    let chat_key = format!("tg:{chat_id}:{epoch}");

    match inner
        .assistant
        .run_text_chat(&chat_key, text, Some(&model))
        .await
    {
        Ok(ans) => ans,
        Err(e) => format!("Lỗi xử lý: {e}"),
    }
}

fn current_model(inner: &BridgeInner, cfg: &TelegramConfig, chat_id: i64) -> String {
    if let Ok(map) = inner.chat_models.lock() {
        if let Some(m) = map.get(&chat_id) {
            return m.clone();
        }
    }
    cfg.default_model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "gemini/auto".to_string())
}

fn set_last_error(inner: &BridgeInner, msg: String) {
    if let Ok(mut guard) = inner.last_error.lock() {
        *guard = Some(msg);
    }
}

fn complete_pairing_inner(
    inner: &BridgeInner,
    chat_id: i64,
    code_input: &str,
) -> Result<bool, HubError> {
    let clean = code_input.trim().to_ascii_uppercase();
    let now = unix_now_ms();
    let valid = {
        let mut g = inner
            .pairing
            .lock()
            .map_err(|_| HubError::Internal("Mutex pairing bị poison".into()))?;
        if g.active
            && g.expires_at_ms.is_some_and(|exp| now < exp)
            && g.code.as_deref() == Some(clean.as_str())
        {
            g.active = false;
            g.code = None;
            g.expires_at_ms = None;
            g.paired_chat_id = Some(chat_id);
            true
        } else {
            false
        }
    };
    if !valid {
        return Ok(false);
    }
    let mut cfg = TelegramConfig::load_or_default(&inner.hub_home)?;
    if !cfg.allowed_chat_ids.contains(&chat_id) {
        cfg.allowed_chat_ids.push(chat_id);
        cfg.save(&inner.hub_home)?;
    }
    inner
        .assistant
        .append_audit("telegram", "pair_chat", &format!("chat_id={chat_id}"), true);
    Ok(true)
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sanitize_token(msg: &str, token: &str) -> String {
    if token.is_empty() {
        msg.to_string()
    } else {
        msg.replace(token, "[REDACTED]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, ProviderId,
        SurfaceAcquireRequest, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    struct DummyHost;
    #[async_trait::async_trait]
    impl BrowserSurfaceHost for DummyHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "tg-s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _: &str, _: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _: ProviderId,
            _: &str,
            _: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    struct DummyAdapter;
    #[async_trait::async_trait]
    impl WebTextTurnProvider for DummyAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _: &AcquiredSurfaceDescriptor,
            _: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            Ok(WebTextTurnOutput {
                raw_response: "<webResponse>Phản hồi Telegram giả lập OK!</webResponse>".into(),
                conversation_id: Some("tg-conv-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    #[test]
    fn splits_long_vietnamese_messages_safely() {
        let long_vi = "Xin chào Việt Nam! ".repeat(300);
        let chunks = split_telegram_message(&long_vi, 4_000);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 4_000));
    }

    #[test]
    fn masks_bot_token_in_status_and_errors() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-mask-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let asst = Arc::new(AssistantService::new(&tmp, engine));
        let bridge = TelegramBridge::new(&tmp, asst);
        bridge
            .save_config(&TelegramConfig {
                enabled: true,
                bot_token: "123:SUPER_SECRET".into(),
                allowed_chat_ids: vec![42],
                ..TelegramConfig::default()
            })
            .expect("save");
        let st_json = serde_json::to_string(&bridge.status()).expect("json");
        assert!(!st_json.contains("SUPER_SECRET"));
        assert!(st_json.contains("\"hasBotToken\":true"));
        assert_eq!(
            sanitize_token("err 123:SUPER_SECRET", "123:SUPER_SECRET"),
            "err [REDACTED]"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn polls_mock_telegram_server_and_replies_via_assistant() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let sent_messages: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let served_updates = Arc::new(AtomicBool::new(false));
        let sent_clone = sent_messages.clone();
        let upd_flag = served_updates.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let sent_inner = sent_clone.clone();
                let flag_inner = upd_flag.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp_b = [0u8; 4096];
                    let hdr_end = loop {
                        match sock.read(&mut tmp_b).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp_b[..n]);
                                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    break p + 4;
                                }
                            }
                        }
                    };
                    let hdr = String::from_utf8_lossy(&buf[..hdr_end]).to_string();
                    let cl = hdr
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len().saturating_sub(hdr_end) < cl {
                        match sock.read(&mut tmp_b).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&tmp_b[..n]),
                        }
                    }
                    let req_line = hdr.lines().next().unwrap_or("");
                    let body_str = String::from_utf8_lossy(&buf[hdr_end..]).to_string();

                    let resp_json = if req_line.contains("getUpdates") {
                        if !flag_inner.swap(true, Ordering::SeqCst) {
                            json!({
                                "ok": true,
                                "result": [
                                    { "update_id": 1, "message": { "chat": { "id": 99 }, "text": "/status" } },
                                    { "update_id": 2, "message": { "chat": { "id": 99 }, "text": "chào bot" } }
                                ]
                            })
                            .to_string()
                        } else {
                            tokio::time::sleep(Duration::from_millis(80)).await;
                            json!({ "ok": true, "result": [] }).to_string()
                        }
                    } else if req_line.contains("sendMessage") {
                        if let Ok(mut g) = sent_inner.lock() {
                            g.push(body_str);
                        }
                        json!({ "ok": true, "result": {} }).to_string()
                    } else {
                        json!({ "ok": true }).to_string()
                    };

                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_json}",
                        resp_json.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-e2e-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(DummyAdapter));
        let asst = Arc::new(AssistantService::new(&tmp, engine));
        let bridge = TelegramBridge::new(&tmp, asst);
        bridge
            .save_config(&TelegramConfig {
                enabled: true,
                bot_token: "test-token".into(),
                allowed_chat_ids: vec![99],
                default_model: Some("gemini/auto".into()),
                poll_timeout_secs: 1,
                api_base_url: Some(format!("http://127.0.0.1:{port}")),
            })
            .expect("save cfg");

        bridge.start().expect("start");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if sent_messages.lock().map(|g| g.len()).unwrap_or(0) >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bridge.stop();
        srv.abort();

        let msgs = sent_messages.lock().unwrap().clone();
        assert!(
            msgs.len() >= 2,
            "cần ít nhất 2 tin phản hồi, nhận: {}",
            msgs.len()
        );
        assert!(msgs.iter().any(|m| m.contains("in-process")));
        assert!(msgs.iter().any(|m| m.contains("Telegram giả lập OK")));
        let _ = fs::remove_dir_all(&tmp);
    }
}
