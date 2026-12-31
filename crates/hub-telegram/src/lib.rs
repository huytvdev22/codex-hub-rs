//! Cầu nối Telegram Bot long-polling chạy **in-process**.
//!
//! Hỗ trợ đầy đủ UX menu nhanh từ `codex-chatgpt-web`:
//! - Tự động đăng ký 14 lệnh qua `setMyCommands` & `setChatMenuButton`
//! - Bảng menu Inline Keyboard (`/menu`) và đầy đủ `callback_query`
//! - Theo dõi pha sống (`subscribe_live_turns`), typing indicator, hủy turn live (`/stop`, nút `⏹ Dừng`)
//! - Render MarkdownV2 kèm fallback HTML/plain và gửi tệp `.md` khi phản hồi dài > 3500 ký tự
//! - Tải ảnh/tài liệu đính kèm (cả reply/quote) về `~/.codex-hub/assistant-inbox/`
//! - Lưu bền vững `last_update_offset`, threads và chế độ duyệt (`telegram-state.json`, quyền `0600`)
//!
//! Tuyệt đối không ghi log hoặc trả về `bot_token` plaintext trong status/API công khai.

pub mod api_client;
mod builtin_tools;
pub mod inbox;
pub mod limits_formatter;
pub mod markdown_v2;
pub mod menus;
pub mod state;

use api_client::{
    escape_telegram_html, is_retryable_setup_error, sanitize_token, InlineButton,
    InlineKeyboardMarkup, TelegramApiClient, TelegramParseMode,
};
use hub_assistant::{
    AssistantChatOptions, AssistantService, AssistantTurnEvent, ChatAttachment, MemoryTab,
    ScheduleDeliverySink, ScheduleEntry, SkillItem,
};
use hub_browser_host::ProfileStore;
use hub_codex_integration::{list_mcp_servers, McpToolPolicy, McpTransport};
use hub_core::{atomic_write_private_file, HubError, ProviderId};
use hub_turn_engine::{LiveTurnEvent, LiveTurnPhase};
use inbox::InboxDownloader;
use limits_formatter::{
    build_limits_reply_markup, format_limits_dashboard, LimitsFilter, TelegramLimitEntry,
};
use markdown_v2::convert_markdown_to_telegram_v2;
use menus::{
    build_command_menu_markup, build_skill_callback_data, build_welcome_help_html,
    default_bot_commands, extract_skill_mentions, format_live_progress_html,
    format_turn_footer_html, format_turn_footer_markdown, format_turn_footer_plain,
    infer_provider_from_slug, menu_back_button, parse_slash_command,
    render_approval_full_confirm_view, render_approval_mode_saved_view, render_approval_mode_view,
    render_memory_message, truncate_chars, TELEGRAM_CALLBACK_MAX_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use state::{
    build_approval_user_scope_key, build_thread_key, ApprovalMode, ReasoningEffortLevel,
    TelegramStateStore, TelegramThreadRecord,
};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use uuid::Uuid;

pub const TELEGRAM_CONFIG_FILE: &str = "telegram.json";
pub const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";
pub const TELEGRAM_MESSAGE_LIMIT: usize = 4_000;

const LONG_MESSAGE_THRESHOLD: usize = 3_500;
const REPLY_TEXT_MAX_CHARS: usize = 2_000;
const SKILL_SELECTION_TTL_MS: u64 = 10 * 60 * 1_000;
const LIMITS_SNAPSHOT_TTL_MS: u64 = 60 * 1_000;
const LIMITS_SNAPSHOT_MAX_ENTRIES: usize = 50;
const APPROVAL_MENU_TTL_MS: u64 = 15 * 60 * 1_000;
const APPROVAL_FULL_CONFIRM_TTL_MS: u64 = 5 * 60 * 1_000;
const POLL_BACKOFF_SECS: &[u64] = &[2, 5, 15, 30];
const ALLOWED_UPDATES: &[&str] = &["message", "callback_query"];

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
    #[serde(default)]
    pub bot_username: Option<String>,
    #[serde(default)]
    pub allowed_user_ids: Vec<i64>,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    #[serde(default = "default_max_replay_age_secs")]
    pub max_replay_age_secs: u64,
    #[serde(default = "default_warn_threshold")]
    pub limit_warn_threshold_percent: u8,
}

fn default_poll_timeout() -> u64 {
    25
}

fn default_max_replay_age_secs() -> u64 {
    300
}

fn default_warn_threshold() -> u8 {
    80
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
            bot_username: None,
            allowed_user_ids: Vec::new(),
            default_reasoning_effort: None,
            max_replay_age_secs: default_max_replay_age_secs(),
            limit_warn_threshold_percent: default_warn_threshold(),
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

#[derive(Debug, Clone)]
struct PendingSkillSelection {
    name: String,
    path: String,
    expires_at_ms: u64,
}

#[derive(Debug, Clone)]
struct ApprovalMenuSession {
    user_id: i64,
    chat_id: i64,
    topic_id: Option<i64>,
    expires_at_ms: u64,
}

#[derive(Debug, Clone)]
struct ApprovalFullConfirmation {
    user_id: i64,
    chat_id: i64,
    topic_id: Option<i64>,
    session_token: String,
    expires_at_ms: u64,
}

#[derive(Debug, Clone)]
struct ActiveTelegramTurn {
    turn_id: String,
    #[allow(dead_code)]
    epoch: u64,
    status_line: String,
    model: String,
    #[allow(dead_code)]
    started_at_ms: u64,
    cancel_tx: watch::Sender<bool>,
}

struct BridgeInner {
    hub_home: PathBuf,
    assistant: Arc<AssistantService>,
    inbox: InboxDownloader,
    running: AtomicBool,
    processed_messages: AtomicU64,
    last_error: Mutex<Option<String>>,
    stop_tx: Mutex<Option<watch::Sender<bool>>>,
    state_store: Mutex<TelegramStateStore>,
    pairing: Mutex<TelegramPairingState>,
    pending_skill_by_thread: Mutex<HashMap<String, PendingSkillSelection>>,
    skill_menu_cache: Mutex<HashMap<String, Vec<SkillItem>>>,
    limits_snapshot_cache: Mutex<HashMap<String, (Vec<TelegramLimitEntry>, u64)>>,
    approval_menu_sessions: Mutex<HashMap<String, ApprovalMenuSession>>,
    approval_full_confirmations: Mutex<HashMap<String, ApprovalFullConfirmation>>,
    active_turns_by_thread: Mutex<HashMap<String, ActiveTelegramTurn>>,
    thread_turn_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    active_placeholder_by_thread: Mutex<HashMap<String, (i64, bool)>>,
}

/// Cầu nối Telegram in-process có thể `start()` / `stop()` an toàn từ `hub-api`, `hub-cli` hoặc `hub-desktop`.
#[derive(Clone)]
pub struct TelegramBridge {
    inner: Arc<BridgeInner>,
}

impl TelegramBridge {
    pub fn new(hub_home: impl Into<PathBuf>, assistant: Arc<AssistantService>) -> Self {
        let home: PathBuf = hub_home.into();
        let state_store = TelegramStateStore::load_or_default(&home);
        let inbox = InboxDownloader::new(&home);
        Self {
            inner: Arc::new(BridgeInner {
                hub_home: home,
                assistant,
                inbox,
                running: AtomicBool::new(false),
                processed_messages: AtomicU64::new(0),
                last_error: Mutex::new(None),
                stop_tx: Mutex::new(None),
                state_store: Mutex::new(state_store),
                pairing: Mutex::new(TelegramPairingState::default()),
                pending_skill_by_thread: Mutex::new(HashMap::new()),
                skill_menu_cache: Mutex::new(HashMap::new()),
                limits_snapshot_cache: Mutex::new(HashMap::new()),
                approval_menu_sessions: Mutex::new(HashMap::new()),
                approval_full_confirmations: Mutex::new(HashMap::new()),
                active_turns_by_thread: Mutex::new(HashMap::new()),
                thread_turn_locks: Mutex::new(HashMap::new()),
                active_placeholder_by_thread: Mutex::new(HashMap::new()),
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
        complete_pairing_inner(&self.inner, chat_id, code_input)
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
    let base = cfg.effective_api_base();
    let token = cfg.bot_token.trim().to_string();
    let api = Arc::new(TelegramApiClient::new(
        base,
        cfg.poll_timeout_secs.saturating_add(15),
    ));

    // Khám phá bot_username nếu chưa lưu.
    if cfg
        .bot_username
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
    {
        let me = api.get_me(&token).await;
        if let Some(uname) = me
            .result
            .as_ref()
            .and_then(|v| v.get("username"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            cfg.bot_username = Some(uname.to_string());
        }
    }

    // Đăng ký menu lệnh `/` (`setMyCommands` + `setChatMenuButton`) ở nền để không chậm polling.
    {
        let api_reg = api.clone();
        let token_reg = token.clone();
        let chats = cfg.allowed_chat_ids.clone();
        let users = cfg.allowed_user_ids.clone();
        let inner_reg = inner.clone();
        tokio::spawn(async move {
            register_bot_commands(&inner_reg, &api_reg, &token_reg, &chats, &users).await;
        });
    }

    let mut consecutive_errors = 0usize;

    while !*stop_rx.borrow() {
        let offset = inner
            .state_store
            .lock()
            .map(|s| s.get_last_offset())
            .unwrap_or(0);
        let req_fut = api.get_updates(&token, offset, cfg.poll_timeout_secs, ALLOWED_UPDATES);

        let res = tokio::select! {
            _ = stop_rx.changed() => break,
            r = req_fut => r,
        };

        if !res.ok {
            consecutive_errors = consecutive_errors.saturating_add(1);
            let is_conflict = res.error_code == Some(409) || res.status_code == Some(409);
            let err_msg = if is_conflict {
                "Xung đột kết nối (409): Bot đang chạy ở nơi khác.".to_string()
            } else {
                res.error
                    .unwrap_or_else(|| "Mất kết nối Long Polling Telegram.".to_string())
            };
            set_last_error(&inner, err_msg);
            let delay_secs = POLL_BACKOFF_SECS
                .get(consecutive_errors.saturating_sub(1))
                .copied()
                .unwrap_or(30);
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = tokio::time::sleep(Duration::from_secs(delay_secs)) => {}
            }
            continue;
        }

        consecutive_errors = 0;
        if let Ok(mut g) = inner.last_error.lock() {
            *g = None;
        }

        let updates = res.result.unwrap_or_default();
        for upd in updates {
            if let Some(uid) = upd.get("update_id").and_then(Value::as_i64) {
                if let Ok(mut s) = inner.state_store.lock() {
                    s.set_last_offset(uid + 1);
                }
            }
            handle_update(&inner, &api, &mut cfg, &token, &upd).await;
        }
    }
}

async fn register_bot_commands(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    allowed_chat_ids: &[i64],
    allowed_user_ids: &[i64],
) {
    let commands = default_bot_commands();
    let mut scopes: Vec<Option<Value>> = vec![None, Some(json!({ "type": "all_group_chats" }))];
    let primary_user = allowed_user_ids.first().copied();
    for &cid in allowed_chat_ids {
        scopes.push(Some(json!({ "type": "chat", "chat_id": cid })));
        if cid < 0 {
            if let Some(uid) = primary_user {
                scopes.push(Some(json!({
                    "type": "chat_member",
                    "chat_id": cid,
                    "user_id": uid
                })));
            }
        }
    }

    for scope in scopes {
        execute_setup_with_retry(inner, token, || {
            api.set_my_commands(token, &commands, scope.clone())
        })
        .await;
    }
    execute_setup_with_retry(inner, token, || api.set_chat_menu_button(token, None)).await;
}

async fn execute_setup_with_retry<F, Fut>(inner: &BridgeInner, token: &str, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = api_client::TelegramApiResult<bool>>,
{
    let delays = [Duration::from_millis(800), Duration::from_millis(1_800)];
    for attempt in 0..=delays.len() {
        if !inner.running.load(Ordering::Acquire) {
            return;
        }
        let res = f().await;
        if res.ok {
            return;
        }
        if !is_retryable_setup_error(&res) || attempt >= delays.len() {
            if let Some(err) = res.error {
                tracing::warn!(
                    "[TelegramBridge] Đăng ký lệnh menu thất bại: {}",
                    sanitize_token(&err, token)
                );
            }
            return;
        }
        tokio::time::sleep(delays[attempt]).await;
    }
}

fn is_authorized(cfg: &TelegramConfig, chat_id: i64, user_id: Option<i64>) -> bool {
    if !cfg.allowed_chat_ids.is_empty() && !cfg.allowed_chat_ids.contains(&chat_id) {
        return false;
    }
    if !cfg.allowed_user_ids.is_empty() {
        let Some(uid) = user_id else {
            return false;
        };
        if !cfg.allowed_user_ids.contains(&uid) {
            return false;
        }
    }
    true
}

fn extract_chat_context(msg: &Value) -> Option<(i64, Option<i64>, Option<i64>)> {
    let chat_id = msg
        .get("chat")
        .and_then(|c| c.get("id"))
        .and_then(Value::as_i64)?;
    let is_topic = msg
        .get("is_topic_message")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let topic_id = if is_topic {
        msg.get("message_thread_id").and_then(Value::as_i64)
    } else {
        None
    };
    let message_id = msg
        .get("message_id")
        .and_then(Value::as_i64)
        .filter(|&id| id > 0);
    Some((chat_id, topic_id, message_id))
}

async fn handle_update(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    cfg: &mut TelegramConfig,
    token: &str,
    upd: &Value,
) {
    if let Some(cb) = upd.get("callback_query") {
        handle_callback_query(inner, api, cfg, token, cb).await;
        return;
    }
    if let Some(msg) = upd.get("message") {
        handle_message(inner, api, cfg, token, msg).await;
    }
}

async fn handle_message(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    cfg: &mut TelegramConfig,
    token: &str,
    msg: &Value,
) {
    let Some((chat_id, topic_id, message_id)) = extract_chat_context(msg) else {
        return;
    };
    let user_id = msg
        .get("from")
        .and_then(|f| f.get("id"))
        .and_then(Value::as_i64);
    let raw_text = msg
        .get("text")
        .or_else(|| msg.get("caption"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    // Kiểm tra ghép đôi `/pair <CODE>` trước bộ lọc `allowed_chat_ids`.
    if let Some(code_arg) = raw_text.strip_prefix("/pair ") {
        let reply = match complete_pairing_inner(inner, chat_id, code_arg.trim()) {
            Ok(true) => {
                if !cfg.allowed_chat_ids.contains(&chat_id) {
                    cfg.allowed_chat_ids.push(chat_id);
                }
                if let Some(uid) = user_id {
                    if !cfg.allowed_user_ids.contains(&uid) {
                        cfg.allowed_user_ids.push(uid);
                    }
                }
                let api_reg = api.clone();
                let token_reg = token.to_string();
                let chats = cfg.allowed_chat_ids.clone();
                let users = cfg.allowed_user_ids.clone();
                let inner_reg = inner.clone();
                tokio::spawn(async move {
                    register_bot_commands(&inner_reg, &api_reg, &token_reg, &chats, &users).await;
                });
                let menu = build_command_menu_markup();
                let _ = api
                    .send_message(
                        token,
                        chat_id,
                        topic_id,
                        &format!(
                            "✅ Ghép đôi thành công! Chat ID <code>{chat_id}</code> đã được thêm vào danh sách cho phép.\n\n{}",
                            build_welcome_help_html()
                        ),
                        Some(TelegramParseMode::Html),
                        Some("Ghép đôi thành công! Gõ /menu để mở bảng lệnh nhanh."),
                        Some(&menu),
                        message_id,
                    )
                    .await;
                return;
            }
            Ok(false) => "Mã ghép đôi không khớp hoặc đã hết hạn.".to_string(),
            Err(e) => format!("Lỗi lưu pairing: {e}"),
        };
        let _ = api
            .send_message(
                token, chat_id, topic_id, &reply, None, None, None, message_id,
            )
            .await;
        return;
    }

    if !is_authorized(cfg, chat_id, user_id) {
        return;
    }

    // Chống replay tin nhắn quá cũ sau khi sleep/restart.
    if cfg.max_replay_age_secs > 0 {
        if let Some(msg_date) = msg.get("date").and_then(Value::as_u64) {
            let now_sec = unix_now_ms() / 1_000;
            if msg_date > 0 && now_sec.saturating_sub(msg_date) > cfg.max_replay_age_secs {
                return;
            }
        }
    }

    let topic_title = msg
        .get("reply_to_message")
        .and_then(|r| r.get("forum_topic_created"))
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str);

    let thread_key = build_thread_key(chat_id, topic_id);
    mark_thread_activity(inner, &thread_key);

    if raw_text.starts_with('/') {
        let handled = handle_slash_command(
            inner,
            api,
            cfg,
            token,
            chat_id,
            topic_id,
            topic_title,
            user_id.unwrap_or(chat_id),
            message_id,
            &raw_text,
        )
        .await;
        if handled {
            return;
        }
    }

    // Kiểm tra ngữ cảnh reply/quote và tệp đính kèm.
    let reply_msg = msg.get("reply_to_message");
    let (reply_text, is_quote, reply_attachments) =
        extract_reply_context(inner, api, token, msg, reply_msg, topic_id).await;
    let attachments = inner
        .inbox
        .download_message_attachments(api, token, msg)
        .await
        .unwrap_or_default();

    if raw_text.is_empty()
        && attachments.is_empty()
        && reply_text.is_empty()
        && reply_attachments.is_empty()
    {
        return;
    }

    let thread = get_or_create_thread(inner, chat_id, topic_id, topic_title);
    let skill_instructions = collect_turn_skill_instructions(inner, &thread.thread_key, &raw_text);

    let mut prompt_parts = Vec::new();
    if !reply_text.is_empty() {
        let hdr = if is_quote {
            "[Đoạn trích dẫn từ tin nhắn được trả lời]"
        } else {
            "[Ngữ cảnh tin nhắn được trả lời]"
        };
        prompt_parts.push(hdr.to_string());
        prompt_parts.push(reply_text);
        prompt_parts.push(String::new());
    }

    // Tự động gỡ băng voice / video_note / audio (nếu người dùng không yêu cầu xuất tệp phụ đề .srt/.vtt).
    let (voice_transcripts, stt_notice) = transcribe_telegram_audio_attachments(
        inner,
        api,
        token,
        chat_id,
        topic_id,
        message_id,
        &attachments,
        &raw_text,
    )
    .await;
    if let Some(notice) = stt_notice {
        let _ = api
            .send_message(
                token, chat_id, topic_id, &notice, None, None, None, message_id,
            )
            .await;
    }

    if !voice_transcripts.is_empty() {
        prompt_parts.push("[Nội dung tin nhắn thoại đã gỡ băng]".to_string());
        prompt_parts.push(voice_transcripts.join("\n"));
        prompt_parts.push(String::new());
    }
    if !raw_text.is_empty() {
        if prompt_parts.len() >= 2 {
            prompt_parts.push("[Yêu cầu hiện tại]".to_string());
        }
        prompt_parts.push(raw_text);
    } else if voice_transcripts.is_empty() {
        prompt_parts.push("Người dùng vừa gửi tệp đính kèm, hãy xem và phản hồi phù hợp.".into());
    }

    append_attachment_notes(
        &mut prompt_parts,
        &reply_attachments,
        "[Tệp đính kèm từ tin nhắn được trả lời]",
    );
    append_attachment_notes(
        &mut prompt_parts,
        &attachments,
        "[Tệp đính kèm từ Telegram Inbox]",
    );

    let prompt_text = prompt_parts.join("\n");
    let mut all_attachments = Vec::with_capacity(reply_attachments.len() + attachments.len());
    all_attachments.extend(reply_attachments.iter());
    all_attachments.extend(attachments.iter());
    let inbox_images = load_inbox_images(&all_attachments, hub_core::DEFAULT_MAX_INPUT_IMAGES);
    let model = resolve_thread_model(cfg, &thread);
    let effort = resolve_thread_effort(cfg, &thread);
    let inner_task = inner.clone();
    let api_task = api.clone();
    let token_task = token.to_string();

    tokio::spawn(async move {
        run_assistant_turn(
            inner_task,
            api_task,
            token_task,
            chat_id,
            topic_id,
            message_id,
            thread,
            model,
            effort,
            prompt_text,
            skill_instructions,
            inbox_images,
        )
        .await;
    });
}

fn is_subtitle_export_request(caption: &str) -> bool {
    let lower = caption.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower.contains(".srt")
        || lower.contains("srt")
        || lower.contains(".vtt")
        || lower.contains("vtt")
        || lower.contains("phụ đề")
        || lower.contains("phu de")
        || lower.contains("subtitle")
        || lower.contains("subrip")
}

#[allow(clippy::too_many_arguments)]
async fn transcribe_telegram_audio_attachments(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    message_id: Option<i64>,
    attachments: &[inbox::DownloadedInboxItem],
    raw_caption: &str,
) -> (Vec<String>, Option<String>) {
    let audio_items: Vec<&inbox::DownloadedInboxItem> = attachments
        .iter()
        .filter(|a| matches!(a.kind, "voice" | "audio" | "video_note"))
        .collect();
    if audio_items.is_empty() {
        return (Vec::new(), None);
    }

    // Nếu người dùng gửi file `audio` kèm yêu cầu xuất `.srt`/`.vtt`/phụ đề, giữ nguyên file
    // trong inbox để Assistant gọi `media_transcribe_audio` và gửi ngược file `.srt` về Telegram.
    if audio_items.iter().all(|a| a.kind == "audio") && is_subtitle_export_request(raw_caption) {
        return (Vec::new(), None);
    }

    let hub_cfg = hub_core::HubConfig::load_or_default(&inner.hub_home).unwrap_or_default();
    if !hub_cfg.stt.enabled {
        let has_voice = audio_items.iter().any(|a| a.kind == "voice");
        let notice = has_voice.then(|| {
            "ℹ️ Nhận dạng giọng nói (STT) đang tắt. Bạn có thể bật tại Cài đặt → Giọng nói (STT) trên Codex Hub Desktop.".to_string()
        });
        return (Vec::new(), notice);
    }

    let Some(stt) = inner.assistant.stt_provider() else {
        return (Vec::new(), None);
    };
    if !stt.status().ready {
        let has_voice = audio_items.iter().any(|a| a.kind == "voice");
        let notice = has_voice.then(|| {
            "⚠️ Chưa tải model STT cục bộ (VI/EN). Hãy mở Codex Hub Desktop → Cài đặt → Giọng nói (STT) để tải gói model trước khi gửi voice note.".to_string()
        });
        return (Vec::new(), notice);
    }

    let mut hints = Vec::new();
    for agent in inner
        .assistant
        .agents()
        .list()
        .unwrap_or_default()
        .into_iter()
        .take(10)
    {
        hints.push(agent.name);
    }
    if let Ok(snap) = inner.assistant.skills().scan_skills() {
        for sk in snap.skills.into_iter().filter(|s| s.enabled).take(16) {
            hints.push(sk.name);
        }
    }

    let mut transcripts = Vec::new();
    for item in audio_items {
        let Ok(bytes) = fs::read(&item.file_path) else {
            continue;
        };
        let input = hub_core::TranscriptionInput {
            audio_bytes: bytes,
            file_name: Some(item.original_name.clone()),
            language: Some(hub_cfg.stt.default_language.clone()),
            format: hub_core::SubtitleFormat::Text,
            context_hints: hints.clone(),
            reference_script: None,
            // Luôn tắt `tinypar` cho Telegram Voice ngắn.
            enable_paragraphing: false,
            max_chars_per_cue: None,
            max_cue_duration_sec: None,
        };
        match stt.transcribe(input).await {
            Ok(out) => {
                let text = out.text.trim().to_string();
                if text.is_empty() {
                    continue;
                }
                if hub_cfg.stt.telegram_echo_transcript {
                    let echo = format!(
                        "🎙️ [{} · {:.1}s]: \"{}\"",
                        out.language.to_ascii_uppercase(),
                        out.duration_sec,
                        text
                    );
                    let _ = api
                        .send_message(
                            token, chat_id, topic_id, &echo, None, None, None, message_id,
                        )
                        .await;
                }
                transcripts.push(text);
            }
            Err(err) => {
                let _ = api
                    .send_message(
                        token,
                        chat_id,
                        topic_id,
                        &format!("⚠️ Không gỡ băng được tin nhắn thoại: {err}"),
                        None,
                        None,
                        None,
                        message_id,
                    )
                    .await;
            }
        }
    }

    (transcripts, None)
}

#[allow(clippy::too_many_arguments)]
async fn handle_slash_command(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    cfg: &TelegramConfig,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    topic_title: Option<&str>,
    user_id: i64,
    _message_id: Option<i64>,
    raw_text: &str,
) -> bool {
    let (cmd, mention) = parse_slash_command(raw_text);
    if cmd.is_empty() {
        return false;
    }
    if let (Some(m), Some(bot_u)) = (
        mention.as_deref(),
        cfg.bot_username
            .as_deref()
            .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
            .filter(|s| !s.is_empty()),
    ) {
        if m != bot_u {
            return true;
        }
    }

    let thread = get_or_create_thread(inner, chat_id, topic_id, topic_title);

    match cmd.as_str() {
        "/menu" => {
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                None,
                "🧭 <b>Menu lệnh nhanh</b>\n<i>Chọn một chức năng bên dưới:</i>",
                &build_command_menu_markup(),
            )
            .await;
            true
        }
        "/start" | "/help" => {
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                None,
                &build_welcome_help_html(),
                &build_command_menu_markup(),
            )
            .await;
            true
        }
        "/new" | "/reset" => {
            let (updated_opt, stopped) = reset_session_and_cancel_active(inner, &thread.thread_key);
            let updated = updated_opt.unwrap_or(thread);
            let html = build_new_session_html(cfg, &updated, stopped);
            let kb = InlineKeyboardMarkup {
                inline_keyboard: vec![vec![menu_back_button()]],
            };
            send_menu_view(api, token, chat_id, topic_id, None, &html, &kb).await;
            true
        }
        "/stop" => {
            let stopped = stop_active_turn_for_thread(inner, &thread.thread_key);
            let msg = if stopped {
                "⏹ Đã gửi yêu cầu dừng lượt hiện tại."
            } else {
                "ℹ️ Không có lượt nào đang chạy trong luồng này."
            };
            let _ = api
                .send_message(token, chat_id, topic_id, msg, None, None, None, None)
                .await;
            true
        }
        "/status" => {
            send_status_view(
                inner, api, cfg, token, chat_id, topic_id, &thread, user_id, None,
            )
            .await;
            true
        }
        "/threads" => {
            send_threads_view(inner, api, token, chat_id, topic_id, None).await;
            true
        }
        "/use" | "/agent" | "/agents" => {
            let rest = raw_text
                .split_once(char::is_whitespace)
                .map(|(_, r)| r.trim())
                .unwrap_or("");
            if rest.is_empty() || cmd == "/agents" {
                let agents = inner.assistant.agents().list().unwrap_or_default();
                let current_id = thread
                    .agent_id
                    .as_deref()
                    .and_then(|id| inner.assistant.agents().find(id).ok().flatten())
                    .or_else(|| inner.assistant.agents().default_telegram_agent().ok())
                    .map(|a| a.id)
                    .unwrap_or_default();
                let sample_other = agents
                    .iter()
                    .find(|a| a.id != current_id)
                    .or_else(|| agents.first());
                let sample_use = sample_other
                    .map(|a| a.handle.trim_start_matches('@'))
                    .unwrap_or("agent");
                let sample_mention = sample_other.map(|a| a.handle.as_str()).unwrap_or("@agent");
                let lines: Vec<String> = agents
                    .iter()
                    .map(|a| {
                        let mark = if a.id == current_id { "✓ " } else { "" };
                        let glyph = a.text_glyph();
                        format!(
                            "• {mark}{} <b>{}</b> (<code>{}</code>) — {}",
                            escape_telegram_html(&glyph),
                            escape_telegram_html(&a.name),
                            escape_telegram_html(&a.handle),
                            escape_telegram_html(&a.description)
                        )
                    })
                    .collect();
                let html = format!(
                    "👥 <b>Đội ngũ Chuyên gia</b>\n{}\n\n<i>Gõ <code>/use {}</code> để chuyển chuyên gia mặc định cho cuộc trò chuyện này, hoặc gắn <code>{} ...</code> ở đầu câu để mời xử lý 1 lượt.</i>",
                    lines.join("\n"),
                    escape_telegram_html(sample_use),
                    escape_telegram_html(sample_mention),
                );
                let _ = api
                    .send_message(
                        token,
                        chat_id,
                        topic_id,
                        &html,
                        Some(TelegramParseMode::Html),
                        Some("Danh sách Đội ngũ Chuyên gia"),
                        None,
                        None,
                    )
                    .await;
            } else if rest.eq_ignore_ascii_case("default") || rest.eq_ignore_ascii_case("reset") {
                if let Ok(mut s) = inner.state_store.lock() {
                    s.set_agent_id(&thread.thread_key, None);
                }
                let def = inner
                    .assistant
                    .agents()
                    .default_telegram_agent()
                    .map(|a| format!("{} {}", a.text_glyph(), a.name))
                    .unwrap_or_else(|_| "Mặc định".to_string());
                let _ = api
                    .send_message(
                        token,
                        chat_id,
                        topic_id,
                        &format!(
                            "✅ Đã đưa luồng này về chuyên gia mặc định Telegram: <b>{}</b>",
                            escape_telegram_html(&def)
                        ),
                        Some(TelegramParseMode::Html),
                        Some("Đã đưa về chuyên gia mặc định"),
                        None,
                        None,
                    )
                    .await;
            } else {
                match inner.assistant.agents().find(rest) {
                    Ok(Some(ag)) => {
                        if let Ok(mut s) = inner.state_store.lock() {
                            s.set_agent_id(&thread.thread_key, Some(&ag.id));
                        }
                        let mem_rel = if ag.use_root_memory {
                            "memory/".to_string()
                        } else {
                            format!("agents/{}/memory/", ag.id)
                        };
                        let _ = api
                            .send_message(
                                token,
                                chat_id,
                                topic_id,
                                &format!(
                                    "✅ Đã chuyển cuộc trò chuyện sang chuyên gia <b>{} {}</b> (<code>{}</code>).\n<i>Bộ nhớ riêng: <code>{}</code></i>",
                                    escape_telegram_html(&ag.text_glyph()),
                                    escape_telegram_html(&ag.name),
                                    escape_telegram_html(&ag.handle),
                                    escape_telegram_html(&mem_rel),
                                ),
                                Some(TelegramParseMode::Html),
                                Some(&format!("Đã chuyển sang chuyên gia {}", ag.name)),
                                None,
                                None,
                            )
                            .await;
                    }
                    _ => {
                        let _ = api
                            .send_message(
                                token,
                                chat_id,
                                topic_id,
                                &format!(
                                    "⚠️ Không tìm thấy chuyên gia <code>{}</code>. Gõ <code>/agents</code> để xem danh sách.",
                                    escape_telegram_html(rest)
                                ),
                                Some(TelegramParseMode::Html),
                                Some("Không tìm thấy chuyên gia"),
                                None,
                                None,
                            )
                            .await;
                    }
                }
            }
            true
        }
        "/model" | "/models" => {
            let rest = raw_text
                .split_once(char::is_whitespace)
                .map(|(_, r)| r.trim())
                .unwrap_or("");
            if cmd == "/model" && !rest.is_empty() {
                let model_id = if rest == "__default__" {
                    None
                } else {
                    Some(rest)
                };
                let switched = apply_model_override(inner, cfg, &thread, model_id);
                let note = if switched {
                    "\n<i>(Đã tạo phiên mới do đổi sang provider khác)</i>"
                } else {
                    ""
                };
                let _ = api
                    .send_message(
                        token,
                        chat_id,
                        topic_id,
                        &format!(
                            "🧠 Đã đặt model cho luồng này: <b>{}</b>{note}",
                            escape_telegram_html(model_id.unwrap_or("Mặc định hệ thống"))
                        ),
                        Some(TelegramParseMode::Html),
                        Some(&format!(
                            "Đã chuyển model cho chat này sang: {}",
                            model_id.unwrap_or("mặc định")
                        )),
                        None,
                        None,
                    )
                    .await;
            } else {
                send_model_picker_view(inner, api, token, chat_id, topic_id, None).await;
            }
            true
        }
        "/thinking" => {
            send_thinking_picker_view(api, cfg, token, chat_id, topic_id, &thread, None).await;
            true
        }
        "/skills" => {
            send_skills_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                &thread.thread_key,
                None,
            )
            .await;
            true
        }
        "/mcp" => {
            send_mcp_view(inner, api, token, chat_id, topic_id, None).await;
            true
        }
        "/memory" => {
            send_memory_view(inner, api, token, chat_id, topic_id, MemoryTab::Notes, None).await;
            true
        }
        "/remember" => {
            let note = raw_text
                .split_once(char::is_whitespace)
                .map(|(_, r)| r.trim())
                .unwrap_or("");
            send_remember_result(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                &thread.thread_key,
                note,
                None,
            )
            .await;
            true
        }
        "/limits" => {
            send_limits_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                cfg.limit_warn_threshold_percent,
                LimitsFilter::All,
                0,
                true,
                None,
            )
            .await;
            true
        }
        "/approval" | "/approve" => {
            send_approval_view(inner, api, token, chat_id, topic_id, user_id, None).await;
            true
        }
        "/cron" => {
            send_cron_view(inner, api, token, chat_id, topic_id, None).await;
            true
        }
        _ => false,
    }
}

async fn handle_callback_query(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    cfg: &TelegramConfig,
    token: &str,
    cb: &Value,
) {
    let cb_id = cb.get("id").and_then(Value::as_str).unwrap_or("");
    let data = cb.get("data").and_then(Value::as_str).unwrap_or("");
    let user_id = cb
        .get("from")
        .and_then(|f| f.get("id"))
        .and_then(Value::as_i64);
    let Some(msg) = cb.get("message") else {
        return;
    };
    let Some((chat_id, topic_id, message_id)) = extract_chat_context(msg) else {
        return;
    };
    if !is_authorized(cfg, chat_id, user_id) {
        return;
    }
    let uid = user_id.unwrap_or(chat_id);
    let Some((prefix, rest)) = data.split_once(':') else {
        return;
    };
    let thread_key = build_thread_key(chat_id, topic_id);
    let thread = get_or_create_thread(inner, chat_id, topic_id, None);

    match prefix {
        "cmd" => {
            handle_menu_command_callback(
                inner, api, cfg, token, cb_id, chat_id, topic_id, message_id, uid, &thread, rest,
            )
            .await;
        }
        "stop" => {
            let stopped = stop_active_turn_for_thread(inner, rest);
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(if stopped {
                        "Đã gửi lệnh dừng tới trợ lý."
                    } else {
                        "Lượt này đã kết thúc."
                    }),
                    false,
                )
                .await;
        }
        "mdl" => {
            let target = if rest == "__default__" {
                None
            } else {
                Some(rest)
            };
            let switched = apply_model_override(inner, cfg, &thread, target);
            let display = target.unwrap_or("Mặc định hệ thống");
            let note = if switched {
                "\n<i>(Đã tạo phiên mới do đổi sang provider khác)</i>"
            } else {
                ""
            };
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(&format!("Đã chọn model: {display}")),
                    false,
                )
                .await;
            if let Some(mid) = message_id {
                let kb = InlineKeyboardMarkup {
                    inline_keyboard: vec![vec![menu_back_button()]],
                };
                let _ = api
                    .edit_message_text(
                        token,
                        chat_id,
                        mid,
                        &format!(
                            "🧠 Đã đặt model cho luồng này: <b>{}</b>{note}",
                            escape_telegram_html(display)
                        ),
                        Some(TelegramParseMode::Html),
                        Some(&format!("Đã đặt model: {display}")),
                        Some(&kb),
                    )
                    .await;
            }
        }
        "thk" => {
            let effort = if rest == "__default__" {
                None
            } else {
                ReasoningEffortLevel::parse(rest)
            };
            if let Ok(mut s) = inner.state_store.lock() {
                s.set_reasoning_effort(&thread_key, effort);
            }
            let display = effort.map(|e| e.as_slug().to_string()).unwrap_or_else(|| {
                format!(
                    "Mặc định hệ thống ({})",
                    cfg.default_reasoning_effort.as_deref().unwrap_or("default")
                )
            });
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(&format!("Đã đặt mức thinking: {display}")),
                    false,
                )
                .await;
            if let Some(mid) = message_id {
                let kb = InlineKeyboardMarkup {
                    inline_keyboard: vec![vec![menu_back_button()]],
                };
                let _ = api
                    .edit_message_text(
                        token,
                        chat_id,
                        mid,
                        &format!(
                            "💭 Đã đặt mức thinking cho luồng này: <b>{}</b>",
                            escape_telegram_html(&display)
                        ),
                        Some(TelegramParseMode::Html),
                        Some(&format!("Đã đặt thinking: {display}")),
                        Some(&kb),
                    )
                    .await;
            }
        }
        "sk" => {
            let skill = resolve_skill_selector(inner, &thread_key, rest);
            let Some(sk) = skill else {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Không tìm thấy skill này hoặc skill đã bị tắt. Hãy gõ /skills lại."),
                        false,
                    )
                    .await;
                return;
            };
            if let Ok(mut m) = inner.pending_skill_by_thread.lock() {
                m.insert(
                    thread_key,
                    PendingSkillSelection {
                        name: sk.name.clone(),
                        path: sk.path.clone(),
                        expires_at_ms: unix_now_ms().saturating_add(SKILL_SELECTION_TTL_MS),
                    },
                );
            }
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(&format!("Đã chọn skill {} cho tin nhắn kế tiếp.", sk.name)),
                    false,
                )
                .await;
            let _ = api
                .send_message(
                    token,
                    chat_id,
                    topic_id,
                    &format!(
                        "🧩 Đã chọn skill <b>{}</b>. Hãy gửi yêu cầu tiếp theo (hết hạn sau 10 phút).",
                        escape_telegram_html(&sk.name)
                    ),
                    Some(TelegramParseMode::Html),
                    Some(&format!("Đã chọn skill {}", sk.name)),
                    None,
                    None,
                )
                .await;
        }
        "mem" => {
            let tab = MemoryTab::parse(rest).unwrap_or(MemoryTab::Notes);
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_memory_view(inner, api, token, chat_id, topic_id, tab, message_id).await;
        }
        "lim" => {
            let parts: Vec<&str> = rest.split(':').collect();
            let action = parts.first().copied().unwrap_or("");
            if !matches!(action, "f" | "p" | "r") {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Thao tác quota không hợp lệ."),
                        false,
                    )
                    .await;
                return;
            }
            let filter = parts
                .get(1)
                .map(|s| LimitsFilter::parse(s))
                .unwrap_or(LimitsFilter::All);
            let parsed_page = parts
                .get(2)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let page = if action == "f" { 0 } else { parsed_page };
            let is_refresh = action == "r";
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    is_refresh.then_some("Đang làm mới quota..."),
                    false,
                )
                .await;
            send_limits_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                cfg.limit_warn_threshold_percent,
                filter,
                page,
                !is_refresh,
                message_id,
            )
            .await;
        }
        "apr" => {
            handle_approval_callback(
                inner, api, token, cb_id, chat_id, topic_id, message_id, uid, rest,
            )
            .await;
        }
        "cron" => {
            handle_cron_callback(
                inner, api, token, cb_id, chat_id, topic_id, message_id, rest,
            )
            .await;
        }
        _ => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_menu_command_callback(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    cfg: &TelegramConfig,
    token: &str,
    cb_id: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    message_id: Option<i64>,
    user_id: i64,
    thread: &TelegramThreadRecord,
    command_name: &str,
) {
    match command_name {
        "menu" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                message_id,
                "🧭 <b>Menu lệnh nhanh</b>\n<i>Chọn một chức năng bên dưới:</i>",
                &build_command_menu_markup(),
            )
            .await;
        }
        "pin" => {
            let Some(mid) = message_id else {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Không xác định được tin nhắn Menu để ghim."),
                        false,
                    )
                    .await;
                return;
            };
            let res = api.pin_chat_message(token, chat_id, mid, true).await;
            let text = if res.ok {
                "📌 Đã ghim Menu lên đầu Topic/Nhóm!".to_string()
            } else {
                format!(
                    "⚠️ Không thể ghim Menu: {}",
                    res.error
                        .unwrap_or_else(|| "Hãy cấp quyền Pin Messages cho Bot.".into())
                )
            };
            let _ = api
                .answer_callback_query(token, cb_id, Some(&text), !res.ok)
                .await;
        }
        "help" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                message_id,
                &build_welcome_help_html(),
                &build_command_menu_markup(),
            )
            .await;
        }
        "new" => {
            let (updated_opt, stopped) = reset_session_and_cancel_active(inner, &thread.thread_key);
            let updated = updated_opt.unwrap_or_else(|| thread.clone());
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some("🆕 Đã tạo phiên hội thoại mới cho luồng này."),
                    false,
                )
                .await;
            let kb = InlineKeyboardMarkup {
                inline_keyboard: vec![vec![menu_back_button()]],
            };
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                message_id,
                &build_new_session_html(cfg, &updated, stopped),
                &kb,
            )
            .await;
        }
        "stop" => {
            let stopped = stop_active_turn_for_thread(inner, &thread.thread_key);
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(if stopped {
                        "⏹ Đã gửi yêu cầu dừng lượt hiện tại."
                    } else {
                        "ℹ️ Không có lượt nào đang chạy trong luồng này."
                    }),
                    false,
                )
                .await;
        }
        "status" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_status_view(
                inner, api, cfg, token, chat_id, topic_id, thread, user_id, message_id,
            )
            .await;
        }
        "threads" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_threads_view(inner, api, token, chat_id, topic_id, message_id).await;
        }
        "model" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_model_picker_view(inner, api, token, chat_id, topic_id, message_id).await;
        }
        "thinking" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_thinking_picker_view(api, cfg, token, chat_id, topic_id, thread, message_id).await;
        }
        "skills" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_skills_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                &thread.thread_key,
                message_id,
            )
            .await;
        }
        "mcp" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_mcp_view(inner, api, token, chat_id, topic_id, message_id).await;
        }
        "memory" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_memory_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                MemoryTab::Notes,
                message_id,
            )
            .await;
        }
        "remember" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_remember_result(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                &thread.thread_key,
                "",
                message_id,
            )
            .await;
        }
        "limits" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_limits_view(
                inner,
                api,
                token,
                chat_id,
                topic_id,
                cfg.limit_warn_threshold_percent,
                LimitsFilter::All,
                0,
                true,
                message_id,
            )
            .await;
        }
        "approval" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_approval_view(inner, api, token, chat_id, topic_id, user_id, message_id).await;
        }
        "cron" => {
            let _ = api.answer_callback_query(token, cb_id, None, false).await;
            send_cron_view(inner, api, token, chat_id, topic_id, message_id).await;
        }
        _ => {
            let _ = api
                .answer_callback_query(token, cb_id, Some("Lệnh menu không hợp lệ."), false)
                .await;
        }
    }
}

async fn send_menu_view(
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    edit_message_id: Option<i64>,
    text_html: &str,
    reply_markup: &InlineKeyboardMarkup,
) {
    if let Some(mid) = edit_message_id {
        let _ = api
            .edit_message_text(
                token,
                chat_id,
                mid,
                text_html,
                Some(TelegramParseMode::Html),
                None,
                Some(reply_markup),
            )
            .await;
    } else {
        let _ = api
            .send_message(
                token,
                chat_id,
                topic_id,
                text_html,
                Some(TelegramParseMode::Html),
                None,
                Some(reply_markup),
                None,
            )
            .await;
    }
}

fn build_new_session_html(
    cfg: &TelegramConfig,
    thread: &TelegramThreadRecord,
    cancelled_previous: bool,
) -> String {
    let model = resolve_thread_model(cfg, thread);
    let effort = resolve_thread_effort(cfg, thread);
    let cancel_note = if cancelled_previous {
        "\n<i>(Đã hủy lượt đang chạy của phiên trước)</i>"
    } else {
        ""
    };
    format!(
        "🆕 Đã tạo phiên hội thoại mới cho luồng này.\n• Model: <code>{}</code>\n• Thinking: <code>{}</code>\n• Phiên: #{}{}",
        escape_telegram_html(&model),
        escape_telegram_html(effort.as_deref().unwrap_or("default")),
        thread.epoch,
        cancel_note
    )
}

#[allow(clippy::too_many_arguments)]
async fn send_status_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    cfg: &TelegramConfig,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    thread: &TelegramThreadRecord,
    user_id: i64,
    edit_message_id: Option<i64>,
) {
    let model = resolve_thread_model(cfg, thread);
    let effort = resolve_thread_effort(cfg, thread);
    let count = inner.processed_messages.load(Ordering::Relaxed);
    let approval_mode = inner
        .state_store
        .lock()
        .map(|s| s.get_approval_mode(&build_approval_user_scope_key(user_id)))
        .unwrap_or(ApprovalMode::Ask);
    let active: Vec<ActiveTelegramTurn> = inner
        .active_turns_by_thread
        .lock()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();

    let mut lines = vec![
        "📊 <b>Trạng thái Trợ lý</b> (chạy <code>in-process</code>)".to_string(),
        format!(
            "• Luồng: <code>{}</code>",
            escape_telegram_html(&thread.thread_key)
        ),
        format!(
            "• Model hiện tại: <code>{}</code>",
            escape_telegram_html(&model)
        ),
        format!(
            "• Mức thinking: <code>{}</code>",
            escape_telegram_html(effort.as_deref().unwrap_or("default"))
        ),
        format!(
            "• Chế độ duyệt: <b>{}</b> (<code>{}</code>)",
            escape_telegram_html(approval_mode.display_label()),
            approval_mode.as_slug()
        ),
        format!("• Số tin đã xử lý: <b>{count}</b>"),
        format!("• Số lượt đang chạy: <b>{}</b>", active.len()),
    ];
    for item in active {
        lines.push(format!(
            "  ▸ <code>{}</code> ({})",
            escape_telegram_html(&item.model),
            escape_telegram_html(&item.status_line)
        ));
    }

    let kb = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![
            InlineButton {
                text: "🔄 Làm mới".into(),
                callback_data: "cmd:status".into(),
            },
            menu_back_button(),
        ]],
    };
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        &lines.join("\n"),
        &kb,
    )
    .await;
}

async fn send_threads_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    edit_message_id: Option<i64>,
) {
    let threads = inner
        .state_store
        .lock()
        .map(|s| s.list_threads())
        .unwrap_or_default();
    let mut lines = vec!["🧵 <b>Các luồng gần đây</b>".to_string()];
    if threads.is_empty() {
        lines.push("<i>Chưa có luồng nào được ghi nhận.</i>".into());
    } else {
        for item in threads.into_iter().take(10) {
            lines.push(format!(
                "• <b>{}</b> — <code>{}</code> (epoch #{})",
                escape_telegram_html(&item.title),
                escape_telegram_html(&item.thread_key),
                item.epoch
            ));
        }
    }
    let kb = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![menu_back_button()]],
    };
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        &lines.join("\n"),
        &kb,
    )
    .await;
}

async fn send_model_picker_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    edit_message_id: Option<i64>,
) {
    let models = inner.assistant.list_models().unwrap_or_default();
    let mut rows = Vec::new();
    for m in models.into_iter().take(24) {
        let cb = format!("mdl:{}", m.id);
        if cb.len() > TELEGRAM_CALLBACK_MAX_BYTES {
            continue;
        }
        rows.push(vec![InlineButton {
            text: format!("{} ({})", m.display_name, m.id),
            callback_data: cb,
        }]);
    }
    rows.push(vec![InlineButton {
        text: "🔄 Dùng mặc định hệ thống".into(),
        callback_data: "mdl:__default__".into(),
    }]);
    rows.push(vec![menu_back_button()]);
    let kb = InlineKeyboardMarkup {
        inline_keyboard: rows,
    };
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        "🧠 <b>Chọn model cho luồng này:</b>",
        &kb,
    )
    .await;
}

async fn send_thinking_picker_view(
    api: &TelegramApiClient,
    cfg: &TelegramConfig,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    thread: &TelegramThreadRecord,
    edit_message_id: Option<i64>,
) {
    let cur_model = resolve_thread_model(cfg, thread);
    let cur_effort = resolve_thread_effort(cfg, thread);
    let levels = [
        (ReasoningEffortLevel::Low, "⚡ Thấp (low)"),
        (ReasoningEffortLevel::Medium, "⚖️ Trung bình (medium)"),
        (ReasoningEffortLevel::High, "🧠 Cao (high)"),
    ];
    let level_row: Vec<InlineButton> = levels
        .into_iter()
        .map(|(lvl, label)| InlineButton {
            text: if thread.reasoning_effort == Some(lvl) {
                format!("✓ {label}")
            } else {
                label.to_string()
            },
            callback_data: format!("thk:{}", lvl.as_slug()),
        })
        .collect();
    let default_label = cfg.default_reasoning_effort.as_deref().unwrap_or("default");
    let html = [
        "💭 <b>Chọn mức độ thinking cho luồng này:</b>".to_string(),
        format!("• Model: <code>{}</code>", escape_telegram_html(&cur_model)),
        format!(
            "• Đang dùng: <b>{}</b>",
            escape_telegram_html(cur_effort.as_deref().unwrap_or(default_label))
        ),
    ]
    .join("\n");
    let kb = InlineKeyboardMarkup {
        inline_keyboard: vec![
            level_row,
            vec![InlineButton {
                text: format!("🔄 Mặc định hệ thống ({default_label})"),
                callback_data: "thk:__default__".into(),
            }],
            vec![menu_back_button()],
        ],
    };
    send_menu_view(api, token, chat_id, topic_id, edit_message_id, &html, &kb).await;
}

async fn send_skills_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    thread_key: &str,
    edit_message_id: Option<i64>,
) {
    let kb_back = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![menu_back_button()]],
    };
    let skills_enabled = inner
        .assistant
        .get_config()
        .map(|c| c.skills_enabled)
        .unwrap_or(true);
    if !skills_enabled {
        send_menu_view(
            api,
            token,
            chat_id,
            topic_id,
            edit_message_id,
            "ℹ️ Tính năng Skills cho Assistant đang tắt trong cài đặt (Assistant → Skills).",
            &kb_back,
        )
        .await;
        return;
    }
    let snap = match inner.assistant.skills().scan_skills() {
        Ok(s) => s,
        Err(e) => {
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                edit_message_id,
                &format!(
                    "❌ Không lấy được danh sách skill: {}",
                    escape_telegram_html(&e.to_string())
                ),
                &kb_back,
            )
            .await;
            return;
        }
    };
    let enabled: Vec<SkillItem> = snap.skills.into_iter().filter(|s| s.enabled).collect();
    if enabled.is_empty() {
        send_menu_view(
            api,
            token,
            chat_id,
            topic_id,
            edit_message_id,
            "ℹ️ Hiện chưa có skill nào đang bật.",
            &kb_back,
        )
        .await;
        return;
    }
    if let Ok(mut cache) = inner.skill_menu_cache.lock() {
        cache.insert(thread_key.to_string(), enabled.clone());
    }

    let mut lines = vec![
        "🧩 <b>Danh sách Skills đang bật</b>".to_string(),
        "<i>Bấm nút bên dưới để gắn skill cho tin nhắn kế tiếp, hoặc gõ</i> <code>$tên-skill yêu cầu...</code>".into(),
        String::new(),
    ];
    for s in &enabled {
        let desc = truncate_chars(&s.description, 80);
        if desc.is_empty() {
            lines.push(format!("• <code>{}</code>", escape_telegram_html(&s.name)));
        } else {
            lines.push(format!(
                "• <code>{}</code> — {}",
                escape_telegram_html(&s.name),
                escape_telegram_html(&desc)
            ));
        }
    }

    let mut rows = Vec::new();
    for pair in enabled.chunks(2).enumerate() {
        let (chunk_idx, items) = pair;
        let mut row = Vec::new();
        for (j, sk) in items.iter().enumerate() {
            let idx = chunk_idx * 2 + j;
            row.push(InlineButton {
                text: truncate_chars(&format!("🧩 {}", sk.name), 44),
                callback_data: build_skill_callback_data(&sk.name, idx),
            });
        }
        rows.push(row);
    }
    rows.push(vec![menu_back_button()]);
    let kb = InlineKeyboardMarkup {
        inline_keyboard: rows,
    };
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        &lines.join("\n"),
        &kb,
    )
    .await;
}

async fn send_mcp_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    edit_message_id: Option<i64>,
) {
    let kb = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![
            InlineButton {
                text: "🔄 Làm mới".into(),
                callback_data: "cmd:mcp".into(),
            },
            menu_back_button(),
        ]],
    };
    let servers = match list_mcp_servers(&inner.hub_home, None) {
        Ok(list) => list,
        Err(e) => {
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                edit_message_id,
                &format!(
                    "❌ Không đọc được danh sách MCP server: {}",
                    escape_telegram_html(&e.to_string())
                ),
                &kb,
            )
            .await;
            return;
        }
    };
    if servers.is_empty() {
        send_menu_view(
            api,
            token,
            chat_id,
            topic_id,
            edit_message_id,
            "ℹ️ Không có MCP server nào được cấu hình.",
            &kb,
        )
        .await;
        return;
    }

    let mut lines = vec!["🔌 <b>Trạng thái MCP Servers</b>".to_string()];
    for srv in servers {
        let state_lbl = if srv.enabled {
            "🟢 Bật"
        } else {
            "⏸ Tắt"
        };
        let tr = match srv.transport {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
        };
        let pol = match srv.policy {
            McpToolPolicy::Ask => "ask",
            McpToolPolicy::Allow => "allow",
            McpToolPolicy::Deny => "deny",
        };
        lines.push(format!(
            "• <b>{}</b>: {state_lbl} · <code>{tr}</code> · policy: <code>{pol}</code>",
            escape_telegram_html(&srv.name)
        ));
    }
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        &lines.join("\n"),
        &kb,
    )
    .await;
}

async fn send_memory_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    tab: MemoryTab,
    edit_message_id: Option<i64>,
) {
    let mem = match inner.assistant.memory().read_memories() {
        Ok(m) => m,
        Err(e) => {
            let kb = InlineKeyboardMarkup {
                inline_keyboard: vec![vec![menu_back_button()]],
            };
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                edit_message_id,
                &format!(
                    "❌ Lỗi đọc bộ nhớ: {}",
                    escape_telegram_html(&e.to_string())
                ),
                &kb,
            )
            .await;
            return;
        }
    };
    let content = match tab {
        MemoryTab::Notes => &mem.notes,
        MemoryTab::Profile => &mem.profile,
        MemoryTab::Preferences => &mem.preferences,
    };
    let (html, kb) = render_memory_message(tab, content);
    send_menu_view(api, token, chat_id, topic_id, edit_message_id, &html, &kb).await;
}

#[allow(clippy::too_many_arguments)]
async fn send_remember_result(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    thread_key: &str,
    note_text: &str,
    edit_message_id: Option<i64>,
) {
    let kb = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![menu_back_button()]],
    };
    if note_text.trim().is_empty() {
        send_menu_view(
            api,
            token,
            chat_id,
            topic_id,
            edit_message_id,
            "ℹ️ Cách dùng: <code>/remember nội dung cần ghi nhớ</code>",
            &kb,
        )
        .await;
        return;
    }
    match inner.assistant.memory().append_note(note_text) {
        Ok(entry) => {
            inner.assistant.append_audit(
                "telegram",
                "memory_remember",
                &format!("thread={thread_key}: {}", truncate_chars(note_text, 120)),
                true,
            );
            let _ = api
                .send_message(
                    token,
                    chat_id,
                    topic_id,
                    &format!(
                        "✅ Đã ghi vào <code>notes.md</code>:\n<code>{}</code>",
                        escape_telegram_html(&entry)
                    ),
                    Some(TelegramParseMode::Html),
                    Some(&format!("Đã ghi vào notes.md: {entry}")),
                    Some(&kb),
                    None,
                )
                .await;
        }
        Err(e) => {
            send_menu_view(
                api,
                token,
                chat_id,
                topic_id,
                edit_message_id,
                &format!(
                    "❌ Không ghi được ghi chú: {}",
                    escape_telegram_html(&e.to_string())
                ),
                &kb,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_limits_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    warn_threshold: u8,
    filter: LimitsFilter,
    page: usize,
    use_cache: bool,
    edit_message_id: Option<i64>,
) {
    let thread_key = build_thread_key(chat_id, topic_id);
    let now_ms = unix_now_ms();

    let cached = if use_cache {
        inner.limits_snapshot_cache.lock().ok().and_then(|map| {
            map.get(&thread_key).and_then(|(entries, fetched)| {
                (now_ms.saturating_sub(*fetched) <= LIMITS_SNAPSHOT_TTL_MS)
                    .then(|| (entries.clone(), *fetched))
            })
        })
    } else {
        None
    };

    let (entries, fetched_at_ms) = if let Some(hit) = cached {
        hit
    } else {
        // Nếu user bấm làm mới (`!use_cache`), chỉ gọi refresh_limits_with_options(..., false)
        // để tôn trọng cooldown 15p/30p và tránh spam `google.com/sorry`.
        if !use_cache {
            let engine = inner.assistant.engine();
            for p in ProviderId::ALL {
                let _ = engine.refresh_limits_with_options(*p, None, false).await;
            }
        }
        let profiles = ProfileStore::new(&inner.hub_home)
            .list_profiles(None)
            .unwrap_or_default();
        let limits = inner
            .assistant
            .engine()
            .limits()
            .list_all()
            .unwrap_or_default();
        let built = TelegramLimitEntry::from_sources(&profiles, &limits);
        let ts = unix_now_ms();
        if let Ok(mut cache) = inner.limits_snapshot_cache.lock() {
            if cache.len() >= LIMITS_SNAPSHOT_MAX_ENTRIES {
                if let Some(first_key) = cache.keys().next().cloned() {
                    cache.remove(&first_key);
                }
            }
            cache.insert(thread_key, (built.clone(), ts));
        }
        (built, ts)
    };

    let dash = format_limits_dashboard(&entries, warn_threshold, filter, page, fetched_at_ms, None);
    let kb = build_limits_reply_markup(dash.filter, dash.page, dash.total_pages);
    send_menu_view(
        api,
        token,
        chat_id,
        topic_id,
        edit_message_id,
        &dash.text_html,
        &kb,
    )
    .await;
}

async fn send_approval_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    user_id: i64,
    edit_message_id: Option<i64>,
) {
    let scope_key = build_approval_user_scope_key(user_id);
    let current = inner
        .state_store
        .lock()
        .map(|s| s.get_approval_mode(&scope_key))
        .unwrap_or(ApprovalMode::Ask);
    let session_tok = create_approval_session(inner, user_id, chat_id, topic_id);
    let (html, kb) = render_approval_mode_view(user_id, current, &session_tok);
    send_menu_view(api, token, chat_id, topic_id, edit_message_id, &html, &kb).await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_approval_callback(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    cb_id: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    message_id: Option<i64>,
    user_id: i64,
    rest: &str,
) {
    let now_ms = unix_now_ms();
    let Some((action, tail)) = rest.split_once(':') else {
        let _ = api
            .answer_callback_query(
                token,
                cb_id,
                Some("Thao tác chế độ duyệt không hợp lệ."),
                false,
            )
            .await;
        return;
    };

    match action {
        "s" => {
            let Some((mode_str, session_tok)) = tail.split_once(':') else {
                let _ = api
                    .answer_callback_query(token, cb_id, Some("Phiên duyệt không hợp lệ."), true)
                    .await;
                return;
            };
            let valid_session = inner
                .approval_menu_sessions
                .lock()
                .ok()
                .and_then(|mut map| {
                    prune_approval_maps(&mut map, now_ms);
                    let s = map.get(session_tok)?;
                    (s.user_id == user_id
                        && s.chat_id == chat_id
                        && s.topic_id == topic_id
                        && s.expires_at_ms > now_ms)
                        .then_some(())
                });
            if valid_session.is_none() {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Phiên chọn chế độ duyệt đã hết hạn. Hãy gõ /approval lại."),
                        true,
                    )
                    .await;
                return;
            }
            let Some(mode) = ApprovalMode::parse(mode_str) else {
                let _ = api
                    .answer_callback_query(token, cb_id, Some("Chế độ duyệt không hợp lệ."), true)
                    .await;
                return;
            };
            if mode == ApprovalMode::Full {
                let next_sess = create_approval_session(inner, user_id, chat_id, topic_id);
                let confirm_tok =
                    create_approval_full_confirm(inner, user_id, chat_id, topic_id, &next_sess);
                let (html, kb) =
                    render_approval_full_confirm_view(user_id, &confirm_tok, &next_sess);
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Vui lòng xác nhận bật chế độ Full access."),
                        false,
                    )
                    .await;
                send_menu_view(api, token, chat_id, topic_id, message_id, &html, &kb).await;
                return;
            }

            save_approval_mode_and_sync(inner, user_id, mode);
            let (html, kb) = render_approval_mode_saved_view(user_id, mode);
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some(&format!("Đã đặt chế độ duyệt: {}", mode.display_label())),
                    false,
                )
                .await;
            send_menu_view(api, token, chat_id, topic_id, message_id, &html, &kb).await;
        }
        "cf" => {
            let pending = inner
                .approval_full_confirmations
                .lock()
                .ok()
                .and_then(|mut map| {
                    map.retain(|_, v| v.expires_at_ms > now_ms);
                    map.remove(tail)
                });
            let Some(p) = pending else {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Yêu cầu xác nhận Full access đã hết hạn. Hãy gõ /approval lại."),
                        true,
                    )
                    .await;
                return;
            };
            if p.user_id != user_id || p.chat_id != chat_id || p.topic_id != topic_id {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Chỉ người dùng đã yêu cầu mới có thể xác nhận."),
                        true,
                    )
                    .await;
                return;
            }
            if let Ok(mut sessions) = inner.approval_menu_sessions.lock() {
                sessions.remove(&p.session_token);
            }
            save_approval_mode_and_sync(inner, user_id, ApprovalMode::Full);
            let (html, kb) = render_approval_mode_saved_view(user_id, ApprovalMode::Full);
            let _ = api
                .answer_callback_query(
                    token,
                    cb_id,
                    Some("Đã xác nhận bật chế độ duyệt: Full access"),
                    false,
                )
                .await;
            send_menu_view(api, token, chat_id, topic_id, message_id, &html, &kb).await;
        }
        "bk" => {
            let valid = inner.approval_menu_sessions.lock().ok().is_some_and(|map| {
                map.get(tail).is_some_and(|s| {
                    s.user_id == user_id
                        && s.chat_id == chat_id
                        && s.topic_id == topic_id
                        && s.expires_at_ms > now_ms
                })
            });
            if !valid {
                let _ = api
                    .answer_callback_query(
                        token,
                        cb_id,
                        Some("Phiên chọn chế độ duyệt đã hết hạn. Hãy gõ /approval lại."),
                        true,
                    )
                    .await;
                return;
            }
            let _ = api
                .answer_callback_query(token, cb_id, Some("Đã hủy chuyển sang Full access."), false)
                .await;
            send_approval_view(inner, api, token, chat_id, topic_id, user_id, message_id).await;
        }
        _ => {
            let _ = api
                .answer_callback_query(token, cb_id, Some("Thao tác không hợp lệ."), false)
                .await;
        }
    }
}

fn save_approval_mode_and_sync(inner: &BridgeInner, user_id: i64, mode: ApprovalMode) {
    let scope_key = build_approval_user_scope_key(user_id);
    if let Ok(mut s) = inner.state_store.lock() {
        s.set_approval_mode(&scope_key, mode);
    }
    if let Ok(mut cfg) = inner.assistant.get_config() {
        cfg.security_full_access = mode == ApprovalMode::Full;
        let _ = inner.assistant.save_config(&cfg);
    }
    inner.assistant.append_audit(
        "telegram",
        "approval_mode_changed",
        &format!("user={user_id}, mode={}", mode.as_slug()),
        true,
    );
}

fn create_approval_session(
    inner: &BridgeInner,
    user_id: i64,
    chat_id: i64,
    topic_id: Option<i64>,
) -> String {
    let now_ms = unix_now_ms();
    let tok = Uuid::new_v4().simple().to_string()[..12].to_string();
    if let Ok(mut map) = inner.approval_menu_sessions.lock() {
        prune_approval_maps(&mut map, now_ms);
        map.retain(|_, v| v.user_id != user_id);
        map.insert(
            tok.clone(),
            ApprovalMenuSession {
                user_id,
                chat_id,
                topic_id,
                expires_at_ms: now_ms.saturating_add(APPROVAL_MENU_TTL_MS),
            },
        );
    }
    if let Ok(mut confirms) = inner.approval_full_confirmations.lock() {
        confirms.retain(|_, v| v.user_id != user_id && v.expires_at_ms > now_ms);
    }
    tok
}

fn create_approval_full_confirm(
    inner: &BridgeInner,
    user_id: i64,
    chat_id: i64,
    topic_id: Option<i64>,
    session_token: &str,
) -> String {
    let now_ms = unix_now_ms();
    let tok = Uuid::new_v4().simple().to_string()[..12].to_string();
    if let Ok(mut confirms) = inner.approval_full_confirmations.lock() {
        confirms.retain(|_, v| v.user_id != user_id && v.expires_at_ms > now_ms);
        confirms.insert(
            tok.clone(),
            ApprovalFullConfirmation {
                user_id,
                chat_id,
                topic_id,
                session_token: session_token.to_string(),
                expires_at_ms: now_ms.saturating_add(APPROVAL_FULL_CONFIRM_TTL_MS),
            },
        );
    }
    tok
}

fn prune_approval_maps(map: &mut HashMap<String, ApprovalMenuSession>, now_ms: u64) {
    map.retain(|_, v| v.expires_at_ms > now_ms);
    if map.len() > 100 {
        map.clear();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_assistant_turn(
    inner: Arc<BridgeInner>,
    api: Arc<TelegramApiClient>,
    token: String,
    chat_id: i64,
    topic_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    thread: TelegramThreadRecord,
    model: String,
    effort: Option<String>,
    prompt_text: String,
    skill_instructions: Option<String>,
    inbox_images: Vec<hub_core::NormalizedImageAttachment>,
) {
    let thread_lock = get_thread_lock(&inner, &thread.thread_key);
    let _guard = thread_lock.lock().await;

    // Gate 1: Nếu người dùng đã /new hoặc đổi provider trong lúc lượt này chờ lock,
    // thoát ngay lập tức — không gửi placeholder, không ghi SQLite, không gọi AI.
    if is_thread_epoch_stale(&inner, &thread.thread_key, thread.epoch) {
        return;
    }

    let turn_id = format!("tg_{}", Uuid::new_v4().simple());
    let started_at = Instant::now();
    let started_at_ms = unix_now_ms();
    let (cancel_tx, cancel_rx) = watch::channel(false);

    // Đăng ký active turn TRƯỚC khi gửi placeholder ⏳ để /new hoặc /stop đến sớm vẫn hủy được ngay.
    if let Ok(mut act) = inner.active_turns_by_thread.lock() {
        act.insert(
            thread.thread_key.clone(),
            ActiveTelegramTurn {
                turn_id: turn_id.clone(),
                epoch: thread.epoch,
                status_line: "Đang xếp hàng...".into(),
                model: model.clone(),
                started_at_ms,
                cancel_tx,
            },
        );
    }

    let stop_kb = InlineKeyboardMarkup {
        inline_keyboard: vec![vec![InlineButton {
            text: "⏹ Dừng".into(),
            callback_data: format!("stop:{}", thread.thread_key),
        }]],
    };

    let placeholder_res = api
        .send_message(
            &token,
            chat_id,
            topic_id,
            "⏳ <b>Đang xếp hàng &amp; khởi chạy trợ lý...</b>",
            Some(TelegramParseMode::Html),
            Some("Đang xử lý..."),
            Some(&stop_kb),
            reply_to_message_id,
        )
        .await;
    let placeholder_id = placeholder_res
        .result
        .as_ref()
        .and_then(|v| v.get("message_id"))
        .and_then(Value::as_i64);

    if let Some(pid) = placeholder_id {
        if let Ok(mut m) = inner.active_placeholder_by_thread.lock() {
            m.insert(thread.thread_key.clone(), (pid, false));
        }
    }

    // Gate 2: Kiểm tra lại epoch & tín hiệu /stop sau khi send_message placeholder hoàn tất.
    if is_thread_epoch_stale(&inner, &thread.thread_key, thread.epoch) {
        clear_active_turn_if_match(&inner, &thread.thread_key, &turn_id);
        dismiss_stale_placeholder(
            &inner,
            &api,
            &token,
            chat_id,
            &thread.thread_key,
            placeholder_id,
        )
        .await;
        return;
    }
    if *cancel_rx.borrow() {
        clear_active_turn_if_match(&inner, &thread.thread_key, &turn_id);
        let empty_kb = InlineKeyboardMarkup::empty();
        if let Some(pid) = placeholder_id {
            if let Ok(mut m) = inner.active_placeholder_by_thread.lock() {
                if m.get(&thread.thread_key).is_some_and(|(id, _)| *id == pid) {
                    m.remove(&thread.thread_key);
                }
            }
            let _ = api
                .edit_message_text(
                    &token,
                    chat_id,
                    pid,
                    "Bạn đã dừng câu trả lời.",
                    Some(TelegramParseMode::Html),
                    Some("Bạn đã dừng câu trả lời."),
                    Some(&empty_kb),
                )
                .await;
        }
        return;
    }

    if let Ok(mut act) = inner.active_turns_by_thread.lock() {
        if let Some(a) = act.get_mut(&thread.thread_key) {
            if a.turn_id == turn_id {
                a.status_line = "Đang khởi chạy...".into();
            }
        }
    }

    // Bật typing indicator mỗi 4.5s.
    let (done_tx, mut done_rx) = watch::channel(false);
    let typing_task = {
        let api_t = api.clone();
        let token_t = token.clone();
        let mut rx_t = done_rx.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = rx_t.changed() => break,
                    _ = tokio::time::sleep(Duration::from_millis(4_500)) => {
                        let _ = api_t.send_chat_action(&token_t, chat_id, topic_id, "typing").await;
                    }
                }
            }
        })
    };

    // Theo dõi pha sống từ `WebTurnEngine::subscribe_live_turns()` và tool call từ `progress_tx`.
    let (tool_tx, mut tool_rx) = tokio::sync::mpsc::unbounded_channel::<AssistantTurnEvent>();
    let progress_task = {
        let mut live_rx = inner.assistant.engine().subscribe_live_turns();
        let api_p = api.clone();
        let token_p = token.clone();
        let inner_p = inner.clone();
        let turn_id_p = turn_id.clone();
        let thread_key_p = thread.thread_key.clone();
        let epoch_p = thread.epoch;
        let model_p = model.clone();
        let effort_label = effort.clone().unwrap_or_else(|| "default".into());
        let stop_kb_p = stop_kb.clone();
        tokio::spawn(async move {
            let mut last_phase = String::new();
            loop {
                let next_label: Option<String> = tokio::select! {
                    _ = done_rx.changed() => break,
                    tool_evt = tool_rx.recv() => match tool_evt {
                        Some(AssistantTurnEvent::ToolStart { step, tool_name, .. }) => {
                            Some(format!("🔧 Bước {step}: đang gọi {tool_name}..."))
                        }
                        Some(AssistantTurnEvent::ToolDone { step, tool_name, ok, .. }) => {
                            let mark = if ok { "✅" } else { "⚠️" };
                            Some(format!("{mark} Bước {step}: xong {tool_name}"))
                        }
                        Some(AssistantTurnEvent::FocusUpdated { text }) => {
                            Some(format!("⏳ {text}"))
                        }
                        Some(AssistantTurnEvent::StepsUpdated { .. })
                        | Some(AssistantTurnEvent::Attachment(_))
                        | None => None,
                    },
                    r = live_rx.recv() => match r {
                        Ok(LiveTurnEvent::Updated { turn_id: id, state }) if id == turn_id_p => {
                            Some(phase_label_vi(state).to_string())
                        }
                        Ok(LiveTurnEvent::Finished { turn_id: id }) if id == turn_id_p => break,
                        Ok(_) => None,
                        Err(_) => break,
                    }
                };
                if let Some(lbl) = next_label {
                    if lbl == last_phase {
                        continue;
                    }
                    last_phase = lbl.clone();
                    if let Ok(mut act) = inner_p.active_turns_by_thread.lock() {
                        if let Some(a) = act.get_mut(&thread_key_p) {
                            a.status_line = lbl.clone();
                        }
                    }
                    let is_dirty = inner_p
                        .active_placeholder_by_thread
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&thread_key_p).map(|(_, d)| *d))
                        .unwrap_or(true);
                    if let (Some(pid), false) = (placeholder_id, is_dirty) {
                        if is_thread_epoch_stale(&inner_p, &thread_key_p, epoch_p) {
                            break;
                        }
                        let html = format_live_progress_html(
                            &model_p,
                            &effort_label,
                            &lbl,
                            started_at.elapsed().as_millis() as u64,
                        );
                        let _ = api_p
                            .edit_message_text(
                                &token_p,
                                chat_id,
                                pid,
                                &html,
                                Some(TelegramParseMode::Html),
                                None,
                                Some(&stop_kb_p),
                            )
                            .await;
                    }
                }
            }
        })
    };

    let chat_key = format!(
        "tg:{chat_id}:{}:{}",
        thread.topic_id.unwrap_or(0),
        thread.epoch
    );
    let channel_context =
        build_telegram_channel_context(inner.assistant.hub_home(), chat_id, topic_id);
    let builtin_tools = Arc::new(builtin_tools::TelegramBuiltinTools::new(
        api.clone(),
        token.clone(),
        chat_id,
        topic_id,
    ));
    let explicit_model_override = thread
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effective_model_override = if explicit_model_override.is_some() {
        explicit_model_override
    } else if thread.agent_id.is_some() || prompt_text.trim_start().starts_with('@') {
        None
    } else {
        Some(model.as_str())
    };
    let outcome = inner
        .assistant
        .run_text_chat_with_options(
            &chat_key,
            &prompt_text,
            AssistantChatOptions {
                turn_id: Some(turn_id.clone()),
                model_override: effective_model_override,
                reasoning_effort: effort.as_deref(),
                agent_id_override: thread.agent_id.as_deref(),
                extra_instructions: skill_instructions.as_deref(),
                channel_context: Some(&channel_context),
                source: Some("telegram"),
                images: inbox_images,
                builtin_tools: Some(builtin_tools),
                progress_tx: Some(tool_tx),
                default_delivery_chat_id: Some(chat_id),
                default_delivery_topic_id: topic_id,
                cancel_rx: Some(cancel_rx),
                ..AssistantChatOptions::default()
            },
        )
        .await;

    let _ = done_tx.send(true);
    let _ = typing_task.await;
    let _ = progress_task.await;

    clear_active_turn_if_match(&inner, &thread.thread_key, &turn_id);

    // Gate 3: Nếu phiên đã đổi sang epoch mới trong lúc lượt này chạy, dọn placeholder và im lặng thoát.
    // Tuyệt đối không đẩy phản hồi của phiên cũ xuống dưới thông báo "Đã tạo phiên hội thoại mới".
    if is_thread_epoch_stale(&inner, &thread.thread_key, thread.epoch) {
        dismiss_stale_placeholder(
            &inner,
            &api,
            &token,
            chat_id,
            &thread.thread_key,
            placeholder_id,
        )
        .await;
        return;
    }

    inner.processed_messages.fetch_add(1, Ordering::Relaxed);

    let (final_body, used_effort, worked_ms) = match outcome {
        Ok(res) => (res.content, res.reasoning_effort, res.worked_ms),
        Err(e) => (
            format!("❌ Lỗi xử lý: {e}"),
            effort.unwrap_or_else(|| "default".into()),
            started_at.elapsed().as_millis() as u64,
        ),
    };

    let target_id = resolve_placeholder_for_final(
        &inner,
        &api,
        &token,
        chat_id,
        &thread.thread_key,
        placeholder_id,
    )
    .await;

    let md_with_footer = format!(
        "{}\n\n{}",
        final_body.trim(),
        format_turn_footer_markdown(&model, &used_effort, worked_ms)
    );
    let plain_with_footer = format!(
        "{}\n\n{}",
        final_body.trim(),
        format_turn_footer_plain(&model, &used_effort, worked_ms)
    );
    let html_with_footer = format!(
        "{}\n\n{}",
        escape_telegram_html(final_body.trim()),
        format_turn_footer_html(&model, &used_effort, worked_ms)
    );
    let empty_kb = InlineKeyboardMarkup::empty();

    if md_with_footer.chars().count() <= LONG_MESSAGE_THRESHOLD {
        if let Some(md_v2) = convert_markdown_to_telegram_v2(&md_with_footer) {
            if md_v2.chars().count() <= 4_096 {
                deliver_final_text(
                    &api,
                    &token,
                    chat_id,
                    topic_id,
                    reply_to_message_id,
                    target_id,
                    &md_v2,
                    Some(TelegramParseMode::MarkdownV2),
                    Some(&plain_with_footer),
                    &empty_kb,
                )
                .await;
                return;
            }
        }
        deliver_final_text(
            &api,
            &token,
            chat_id,
            topic_id,
            reply_to_message_id,
            target_id,
            &html_with_footer,
            Some(TelegramParseMode::Html),
            Some(&plain_with_footer),
            &empty_kb,
        )
        .await;
    } else {
        let excerpt: String = final_body.trim().chars().take(1_500).collect();
        let excerpt_html = format!(
            "{}...\n\n📄 <i>Nội dung đầy đủ được đính kèm bên dưới.</i>\n\n{}",
            escape_telegram_html(&excerpt),
            format_turn_footer_html(&model, &used_effort, worked_ms)
        );
        deliver_final_text(
            &api,
            &token,
            chat_id,
            topic_id,
            reply_to_message_id,
            target_id,
            &excerpt_html,
            Some(TelegramParseMode::Html),
            Some(&plain_with_footer),
            &empty_kb,
        )
        .await;
        let fname = format!("assistant-reply-{}.md", unix_now_ms());
        let _ = api
            .send_document_bytes(
                &token,
                chat_id,
                topic_id,
                &fname,
                "text/markdown; charset=utf-8",
                final_body.into_bytes(),
                None,
            )
            .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn deliver_final_text(
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    target_id: Option<i64>,
    text: &str,
    parse_mode: Option<TelegramParseMode>,
    fallback_plain: Option<&str>,
    empty_kb: &InlineKeyboardMarkup,
) {
    if let Some(tid) = target_id {
        let res = api
            .edit_message_text(
                token,
                chat_id,
                tid,
                text,
                parse_mode,
                fallback_plain,
                Some(empty_kb),
            )
            .await;
        if res.ok {
            return;
        }
    }
    let _ = api
        .send_message(
            token,
            chat_id,
            topic_id,
            text,
            parse_mode,
            fallback_plain,
            None,
            reply_to_message_id,
        )
        .await;
}

async fn resolve_placeholder_for_final(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    thread_key: &str,
    placeholder_id: Option<i64>,
) -> Option<i64> {
    let dirty = inner
        .active_placeholder_by_thread
        .lock()
        .ok()
        .and_then(|mut m| {
            let entry = m.get(thread_key).copied();
            if entry.is_some_and(|(id, _)| Some(id) == placeholder_id) {
                m.remove(thread_key);
            }
            entry.map(|(_, d)| d)
        })
        .unwrap_or(false);

    let pid = placeholder_id?;
    if !dirty {
        return Some(pid);
    }
    let del = api.delete_message(token, chat_id, pid).await;
    if !del.ok {
        let empty = InlineKeyboardMarkup::empty();
        let _ = api
            .edit_message_text(
                token,
                chat_id,
                pid,
                "✅ <i>Đã xử lý xong (xem kết quả bên dưới).</i>",
                Some(TelegramParseMode::Html),
                None,
                Some(&empty),
            )
            .await;
    }
    None
}

async fn extract_reply_context(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    msg: &Value,
    reply_msg: Option<&Value>,
    topic_id: Option<i64>,
) -> (String, bool, Vec<inbox::DownloadedInboxItem>) {
    let Some(rmsg) = reply_msg else {
        return (String::new(), false, Vec::new());
    };
    let is_fake_forum = rmsg.get("forum_topic_created").is_some()
        || (topic_id.is_some() && rmsg.get("message_id").and_then(Value::as_i64) == topic_id);
    if is_fake_forum {
        return (String::new(), false, Vec::new());
    }
    let quote_text = msg
        .get("quote")
        .and_then(|q| q.get("text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let fallback_text = rmsg
        .get("text")
        .or_else(|| rmsg.get("caption"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let chosen = if !quote_text.is_empty() {
        quote_text
    } else {
        fallback_text
    };
    let text = truncate_chars(chosen, REPLY_TEXT_MAX_CHARS);
    let atts = inner
        .inbox
        .download_message_attachments(api, token, rmsg)
        .await
        .unwrap_or_default();
    (text, !quote_text.is_empty(), atts)
}

fn append_attachment_notes(
    parts: &mut Vec<String>,
    items: &[inbox::DownloadedInboxItem],
    header: &str,
) {
    if items.is_empty() {
        return;
    }
    parts.push(String::new());
    parts.push(header.to_string());
    for att in items {
        if att.kind == "image" {
            parts.push(format!(
                "Ảnh đính kèm đã lưu tại: {}",
                att.file_path.display()
            ));
        } else {
            parts.push(format!(
                "Tệp đính kèm ({}, {} bytes) đã lưu tại: {}",
                att.original_name,
                att.size_bytes,
                att.file_path.display()
            ));
        }
    }
}

fn resolve_skill_selector(
    inner: &BridgeInner,
    thread_key: &str,
    selector: &str,
) -> Option<SkillItem> {
    let cached = inner
        .skill_menu_cache
        .lock()
        .ok()
        .and_then(|m| m.get(thread_key).cloned())
        .unwrap_or_default();
    if let Some(idx_str) = selector.strip_prefix('#') {
        if let Ok(idx) = idx_str.parse::<usize>() {
            return cached.get(idx).filter(|s| s.enabled).cloned();
        }
    }
    if let Some(hit) = cached.iter().find(|s| s.enabled && s.name == selector) {
        return Some(hit.clone());
    }
    inner
        .assistant
        .skills()
        .scan_skills()
        .ok()?
        .skills
        .into_iter()
        .find(|s| s.enabled && s.name == selector)
}

fn collect_turn_skill_instructions(
    inner: &BridgeInner,
    thread_key: &str,
    raw_text: &str,
) -> Option<String> {
    if !inner
        .assistant
        .get_config()
        .map(|c| c.skills_enabled)
        .unwrap_or(true)
    {
        return None;
    }
    let mut selected: Vec<(String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    let now = unix_now_ms();

    if let Ok(mut pending) = inner.pending_skill_by_thread.lock() {
        if let Some(sel) = pending.remove(thread_key) {
            if sel.expires_at_ms > now && seen.insert(sel.path.clone()) {
                selected.push((sel.name, sel.path));
            }
        }
    }

    let mentions = extract_skill_mentions(raw_text);
    if !mentions.is_empty() {
        if let Ok(snap) = inner.assistant.skills().scan_skills() {
            for m in mentions {
                let lower = m.to_ascii_lowercase();
                if let Some(sk) = snap
                    .skills
                    .iter()
                    .find(|s| s.enabled && (s.name == m || s.name.to_ascii_lowercase() == lower))
                {
                    if seen.insert(sk.path.clone()) {
                        selected.push((sk.name.clone(), sk.path.clone()));
                    }
                }
            }
        }
    }

    if selected.is_empty() {
        return None;
    }

    let mut blocks = Vec::new();
    for (name, path) in selected {
        if let Ok(body) = fs::read_to_string(&path) {
            let trimmed = body.trim();
            if !trimmed.is_empty() {
                let skill_dir = Path::new(&path)
                    .parent()
                    .map(|p| p.display().to_string())
                    .filter(|s| !s.is_empty() && s != ".");
                let mut meta = vec![
                    format!("- Tên skill: {name}"),
                    format!("- Đường dẫn SKILL.md: {path}"),
                ];
                if let Some(dir) = skill_dir.as_deref() {
                    meta.push(format!("- Thư mục gốc skill: {dir}"));
                }
                let effective =
                    hub_protocol::summarize_skill_body(trimmed, 4_000, &path, skill_dir.as_deref());
                blocks.push(format!("{}\n\n{effective}", meta.join("\n")));
            }
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n---\n\n"))
}

fn build_telegram_channel_context(hub_home: &Path, chat_id: i64, topic_id: Option<i64>) -> String {
    let inbox_dir = hub_home.join("assistant-inbox");
    let memory_dir = hub_home.join(hub_assistant::MEMORY_DIR_NAME);
    let mut lines = vec![
        "[KÊNH GIAO TIẾP TELEGRAM]".to_string(),
        format!("- chat_id: {chat_id}"),
    ];
    if let Some(tid) = topic_id {
        lines.push(format!("- topic_id: {tid}"));
    }
    lines.push(format!(
        "- Thư mục inbox tệp đính kèm: {}",
        inbox_dir.display()
    ));
    lines.push(format!(
        "- Thư mục ghi nhớ dài hạn: {}",
        memory_dir.display()
    ));
    lines.push(
        "- Để gửi ảnh/tệp/tin nhắn về đúng cuộc trò chuyện Telegram này (bot codex-hub-rs), hãy gọi trực tiếp các công cụ nội bộ `mcp__assistant_telegram__telegram_send_photo`, `mcp__assistant_telegram__telegram_send_file`, `mcp__assistant_telegram__telegram_send_message` (không cần truyền `chatId` khác và không gọi `codex_telegram`)."
            .to_string(),
    );
    lines.push(
        "- Khi được nhờ chụp ảnh màn hình hoặc thao tác cửa sổ ứng dụng: ưu tiên gọi `tool_search` với `\"agent-desktop\"` hoặc `\"desktop screenshot\"` để mở khóa `desktop_screenshot` (nếu nằm trong `Deferred`), truyền `output_path` lưu vào thư mục inbox/workspace rồi gửi ảnh qua `mcp__assistant_telegram__telegram_send_photo`. Nếu một tool MCP khác (như `cua-driver`) trả về ảnh nhị phân, cầu nối sẽ tự lưu tệp cục bộ và trả đường dẫn ngay trong `[[RESULT]]` để bạn gọi tiếp `telegram_send_photo`."
            .to_string(),
    );
    lines.join("\n")
}

fn load_inbox_images(
    items: &[&inbox::DownloadedInboxItem],
    max_images: usize,
) -> Vec<hub_core::NormalizedImageAttachment> {
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use base64::Engine;

    const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
    let mut out = Vec::new();
    for att in items {
        if out.len() >= max_images {
            break;
        }
        if att.kind != "image" {
            continue;
        }
        let Ok(meta) = fs::metadata(&att.file_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&att.file_path) else {
            continue;
        };
        let ext = att
            .file_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mime_type = match ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            _ => "image/png",
        };
        let b64 = BASE64_STANDARD.encode(&bytes);
        out.push(hub_core::NormalizedImageAttachment {
            name: att.original_name.clone(),
            mime_type: mime_type.to_string(),
            data_url: format!("data:{mime_type};base64,{b64}"),
            detail: None,
        });
    }
    out
}

fn phase_label_vi(phase: LiveTurnPhase) -> &'static str {
    match phase {
        LiveTurnPhase::Queued => "Đang xếp hàng...",
        LiveTurnPhase::Acquiring => "Đang mở phiên trình duyệt...",
        LiveTurnPhase::Navigating => "Đang điều hướng trang AI...",
        LiveTurnPhase::SelectingModel => "Đang chọn model...",
        LiveTurnPhase::Submitting => "Đang gửi yêu cầu...",
        LiveTurnPhase::Generating => "Đang sinh phản hồi...",
        LiveTurnPhase::Extracting => "Đang trích xuất kết quả...",
    }
}

fn get_or_create_thread(
    inner: &BridgeInner,
    chat_id: i64,
    topic_id: Option<i64>,
    topic_title: Option<&str>,
) -> TelegramThreadRecord {
    inner
        .state_store
        .lock()
        .map(|mut s| s.get_or_create_thread(chat_id, topic_id, topic_title))
        .unwrap_or_else(|_| TelegramThreadRecord {
            thread_key: build_thread_key(chat_id, topic_id),
            chat_id,
            topic_id,
            title: "Trợ lý cá nhân".into(),
            model_override: None,
            reasoning_effort: None,
            agent_id: None,
            epoch: 0,
            created_at_ms: unix_now_ms(),
            updated_at_ms: unix_now_ms(),
        })
}

fn apply_model_override(
    inner: &BridgeInner,
    cfg: &TelegramConfig,
    thread: &TelegramThreadRecord,
    target_model: Option<&str>,
) -> bool {
    let prev_model = resolve_thread_model(cfg, thread);
    let next_model = target_model
        .map(str::to_string)
        .unwrap_or_else(|| default_model_slug(cfg));
    let switched_provider =
        infer_provider_from_slug(&prev_model) != infer_provider_from_slug(&next_model);

    if let Ok(mut s) = inner.state_store.lock() {
        s.set_model_override(&thread.thread_key, target_model);
        if switched_provider {
            s.reset_session(&thread.thread_key);
        }
    }
    if switched_provider {
        let _ = stop_active_turn_for_thread(inner, &thread.thread_key);
    }
    switched_provider
}

fn resolve_thread_model(cfg: &TelegramConfig, thread: &TelegramThreadRecord) -> String {
    thread
        .model_override
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_model_slug(cfg))
}

fn default_model_slug(cfg: &TelegramConfig) -> String {
    cfg.default_model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "gemini/auto".to_string())
}

fn resolve_thread_effort(cfg: &TelegramConfig, thread: &TelegramThreadRecord) -> Option<String> {
    thread
        .reasoning_effort
        .map(|e| e.as_slug().to_string())
        .or_else(|| {
            cfg.default_reasoning_effort
                .clone()
                .filter(|s| !s.trim().is_empty())
        })
}

fn is_thread_epoch_stale(inner: &BridgeInner, thread_key: &str, expected_epoch: u64) -> bool {
    inner
        .state_store
        .lock()
        .ok()
        .and_then(|s| s.get_thread(thread_key))
        .is_some_and(|rec| rec.epoch != expected_epoch)
}

fn clear_active_turn_if_match(inner: &BridgeInner, thread_key: &str, turn_id: &str) {
    if let Ok(mut act) = inner.active_turns_by_thread.lock() {
        if act.get(thread_key).is_some_and(|a| a.turn_id == turn_id) {
            act.remove(thread_key);
        }
    }
}

fn stop_active_turn_for_thread(inner: &BridgeInner, thread_key: &str) -> bool {
    let active = inner.active_turns_by_thread.lock().ok().and_then(|m| {
        m.get(thread_key)
            .map(|a| (a.turn_id.clone(), a.cancel_tx.clone()))
    });
    match active {
        Some((id, tx)) => {
            let _ = tx.send(true);
            let _ = inner.assistant.engine().cancel_turn(&id);
            true
        }
        None => false,
    }
}

fn reset_session_and_cancel_active(
    inner: &BridgeInner,
    thread_key: &str,
) -> (Option<TelegramThreadRecord>, bool) {
    let updated = inner
        .state_store
        .lock()
        .ok()
        .and_then(|mut s| s.reset_session(thread_key));
    // Luôn nhả lock `state_store` trước khi lấy lock `active_turns_by_thread` để tránh deadlock.
    let stopped = stop_active_turn_for_thread(inner, thread_key);
    (updated, stopped)
}

async fn dismiss_stale_placeholder(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    thread_key: &str,
    placeholder_id: Option<i64>,
) {
    if let Some(pid) = placeholder_id {
        if let Ok(mut m) = inner.active_placeholder_by_thread.lock() {
            if m.get(thread_key).is_some_and(|(id, _)| *id == pid) {
                m.remove(thread_key);
            }
        }
        let del = api.delete_message(token, chat_id, pid).await;
        if !del.ok {
            let empty = InlineKeyboardMarkup::empty();
            let _ = api
                .edit_message_text(
                    token,
                    chat_id,
                    pid,
                    "⏹ <i>Đã hủy lượt của phiên trước do chuyển sang phiên mới.</i>",
                    Some(TelegramParseMode::Html),
                    None,
                    Some(&empty),
                )
                .await;
        }
    }
}

fn get_thread_lock(inner: &BridgeInner, thread_key: &str) -> Arc<tokio::sync::Mutex<()>> {
    if let Ok(mut map) = inner.thread_turn_locks.lock() {
        return map
            .entry(thread_key.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
    }
    Arc::new(tokio::sync::Mutex::new(()))
}

fn mark_thread_activity(inner: &BridgeInner, thread_key: &str) {
    if let Ok(mut map) = inner.active_placeholder_by_thread.lock() {
        if let Some((_, dirty)) = map.get_mut(thread_key) {
            *dirty = true;
        }
    }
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

async fn send_cron_view(
    inner: &BridgeInner,
    api: &TelegramApiClient,
    token: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    edit_message_id: Option<i64>,
) {
    let jobs = inner.assistant.schedules().list();
    let mut lines = vec!["⏰ <b>Lịch chạy tự động (Cron)</b>".to_string()];
    let mut rows: Vec<Vec<InlineButton>> = Vec::new();
    if jobs.is_empty() {
        lines.push("Hiện chưa có lịch nào. Bạn có thể nhắn tự nhiên: <i>\"Mỗi 8h sáng nhắc mình kiểm tra quota\"</i>.".into());
    } else {
        for j in jobs.iter().take(12) {
            let badge = if j.enabled { "🟢 ON" } else { "⏸ PAUSED" };
            let last = j.last_status.as_deref().unwrap_or("chưa chạy");
            lines.push(format!(
                "• {badge} <b>{}</b> (<code>{}</code>)\n  Lịch: <code>{}</code> ({}) · Gần nhất: {} · Lỗi: {}",
                escape_telegram_html(&j.title),
                escape_telegram_html(&j.id),
                escape_telegram_html(&j.cron_or_time),
                escape_telegram_html(&j.timezone),
                escape_telegram_html(last),
                j.failure_streak
            ));
            let toggle_label = if j.enabled {
                format!("⏸ {}", truncate_chars(&j.title, 12))
            } else {
                format!("▶️ {}", truncate_chars(&j.title, 12))
            };
            rows.push(vec![
                InlineButton {
                    text: toggle_label,
                    callback_data: format!("cron:tg:{}", j.id),
                },
                InlineButton {
                    text: "⚡ Chạy".into(),
                    callback_data: format!("cron:run:{}", j.id),
                },
                InlineButton {
                    text: "🗑".into(),
                    callback_data: format!("cron:del:{}", j.id),
                },
            ]);
        }
    }
    rows.push(vec![
        InlineButton {
            text: "🔄 Làm mới".into(),
            callback_data: "cron:rf".into(),
        },
        menu_back_button(),
    ]);
    let markup = InlineKeyboardMarkup {
        inline_keyboard: rows,
    };
    let text = lines.join("\n");
    if let Some(mid) = edit_message_id {
        let _ = api
            .edit_message_text(
                token,
                chat_id,
                mid,
                &text,
                Some(TelegramParseMode::Html),
                None,
                Some(&markup),
            )
            .await;
    } else {
        let _ = api
            .send_message(
                token,
                chat_id,
                topic_id,
                &text,
                Some(TelegramParseMode::Html),
                None,
                Some(&markup),
                None,
            )
            .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_cron_callback(
    inner: &Arc<BridgeInner>,
    api: &Arc<TelegramApiClient>,
    token: &str,
    cb_id: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    message_id: Option<i64>,
    rest: &str,
) {
    let store = inner.assistant.schedules();
    if rest == "rf" {
        let _ = api
            .answer_callback_query(token, cb_id, Some("Đã làm mới."), false)
            .await;
        send_cron_view(inner, api, token, chat_id, topic_id, message_id).await;
        return;
    }
    if let Some(id) = rest.strip_prefix("tg:") {
        let next_enabled = store.get(id).is_some_and(|j| !j.enabled);
        let msg = match store.set_enabled(id, next_enabled) {
            Ok(Some(_)) => {
                if next_enabled {
                    "Đã bật lại lịch."
                } else {
                    "Đã tạm dừng lịch."
                }
            }
            _ => "Không tìm thấy lịch.",
        };
        let _ = api
            .answer_callback_query(token, cb_id, Some(msg), false)
            .await;
        send_cron_view(inner, api, token, chat_id, topic_id, message_id).await;
        return;
    }
    if let Some(id) = rest.strip_prefix("del:") {
        let ok = store.delete(id).unwrap_or(false);
        let _ = api
            .answer_callback_query(
                token,
                cb_id,
                Some(if ok {
                    "Đã xóa lịch."
                } else {
                    "Không tìm thấy lịch."
                }),
                false,
            )
            .await;
        send_cron_view(inner, api, token, chat_id, topic_id, message_id).await;
        return;
    }
    if let Some(id) = rest.strip_prefix("run:") {
        let _ = api
            .answer_callback_query(token, cb_id, Some("Đang kích hoạt chạy ngay..."), false)
            .await;
        let asst = inner.assistant.clone();
        let job_id = id.to_string();
        tokio::spawn(async move {
            let _ = asst.run_schedule_now(&job_id).await;
        });
        return;
    }
    let _ = api.answer_callback_query(token, cb_id, None, false).await;
}

#[async_trait::async_trait]
impl ScheduleDeliverySink for TelegramBridge {
    async fn deliver_schedule_result(
        &self,
        job: &ScheduleEntry,
        text: &str,
        attachments: &[ChatAttachment],
        _is_alert: bool,
    ) -> Result<(), String> {
        let cfg = self.get_config().map_err(|e| e.to_string())?;
        let token = cfg.bot_token.trim();
        if token.is_empty() {
            return Err("Chưa cấu hình bot_token Telegram.".to_string());
        }
        let Some(chat_id) = job
            .delivery_chat_id
            .or_else(|| cfg.allowed_chat_ids.first().copied())
        else {
            return Err("Chưa có chat_id đích để gửi kết quả lịch chạy.".to_string());
        };
        let topic_id = job.delivery_topic_id;
        let api = TelegramApiClient::new(cfg.effective_api_base(), 30);
        let empty_kb = InlineKeyboardMarkup::empty();
        if text.chars().count() <= LONG_MESSAGE_THRESHOLD {
            if let Some(md_v2) = convert_markdown_to_telegram_v2(text) {
                if md_v2.chars().count() <= 4_096 {
                    deliver_final_text(
                        &api,
                        token,
                        chat_id,
                        topic_id,
                        None,
                        None,
                        &md_v2,
                        Some(TelegramParseMode::MarkdownV2),
                        Some(text),
                        &empty_kb,
                    )
                    .await;
                } else {
                    deliver_final_text(
                        &api,
                        token,
                        chat_id,
                        topic_id,
                        None,
                        None,
                        &escape_telegram_html(text),
                        Some(TelegramParseMode::Html),
                        Some(text),
                        &empty_kb,
                    )
                    .await;
                }
            } else {
                deliver_final_text(
                    &api,
                    token,
                    chat_id,
                    topic_id,
                    None,
                    None,
                    &escape_telegram_html(text),
                    Some(TelegramParseMode::Html),
                    Some(text),
                    &empty_kb,
                )
                .await;
            }
        } else {
            let excerpt: String = text.chars().take(1_500).collect();
            let _ = api
                .send_message(
                    token,
                    chat_id,
                    topic_id,
                    &format!(
                        "{}...\n\n📄 <i>Nội dung đầy đủ được đính kèm bên dưới.</i>",
                        escape_telegram_html(&excerpt)
                    ),
                    Some(TelegramParseMode::Html),
                    Some(text),
                    None,
                    None,
                )
                .await;
            let _ = api
                .send_document_bytes(
                    token,
                    chat_id,
                    topic_id,
                    &format!("cron-{}.md", job.id),
                    "text/markdown; charset=utf-8",
                    text.as_bytes().to_vec(),
                    None,
                )
                .await;
        }
        for att in attachments {
            if let Ok(full_path) =
                hub_assistant::resolve_safe_inbox_file(&self.inner.hub_home, &att.relative_path)
            {
                if let Ok(bytes) = fs::read(&full_path) {
                    if att.kind == "image" && bytes.len() <= 10 * 1024 * 1024 {
                        let _ = api
                            .send_photo_bytes(
                                token,
                                chat_id,
                                topic_id,
                                &att.file_name,
                                &att.mime_type,
                                bytes,
                                att.caption.as_deref(),
                            )
                            .await;
                    } else {
                        let _ = api
                            .send_document_bytes_plain(
                                token,
                                chat_id,
                                topic_id,
                                &att.file_name,
                                &att.mime_type,
                                bytes,
                                att.caption.as_deref(),
                            )
                            .await;
                    }
                }
            }
        }
        Ok(())
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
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
                raw_response: "[[RESP]]Phản hồi **Telegram giả lập OK**![[/RESP]]".into(),
                conversation_id: Some("tg-conv-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    fn setup_bridge(tmp: &Path) -> TelegramBridge {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(DummyAdapter));
        let asst = Arc::new(AssistantService::new(tmp, engine));
        TelegramBridge::new(tmp, asst)
    }

    async fn spawn_mock_telegram(
        initial_updates: Vec<Value>,
    ) -> (
        u16,
        Arc<Mutex<Vec<(String, String)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(initial_updates));
        let calls_c = calls.clone();
        let queue_c = queue.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let calls_i = calls_c.clone();
                let queue_i = queue_c.clone();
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
                    let req_line = hdr.lines().next().unwrap_or("").to_string();
                    let body_str = String::from_utf8_lossy(&buf[hdr_end..]).to_string();
                    let method = req_line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|p| p.rsplit('/').next())
                        .unwrap_or("")
                        .to_string();

                    if method != "getUpdates" {
                        if let Ok(mut g) = calls_i.lock() {
                            g.push((method.clone(), body_str));
                        }
                    } else if let Ok(mut g) = calls_i.lock() {
                        g.push(("getUpdates".into(), body_str));
                    }

                    let resp_json = match method.as_str() {
                        "getUpdates" => {
                            let batch = queue_i
                                .lock()
                                .ok()
                                .map(|mut q| std::mem::take(&mut *q))
                                .unwrap_or_default();
                            if batch.is_empty() {
                                tokio::time::sleep(Duration::from_millis(60)).await;
                            }
                            json!({ "ok": true, "result": batch }).to_string()
                        }
                        "getMe" => {
                            json!({ "ok": true, "result": { "id": 1, "username": "HubTestBot" } })
                                .to_string()
                        }
                        "sendMessage" => {
                            json!({ "ok": true, "result": { "message_id": 500 } }).to_string()
                        }
                        "editMessageText" => {
                            json!({ "ok": true, "result": { "message_id": 500 } }).to_string()
                        }
                        _ => json!({ "ok": true, "result": true }).to_string(),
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
        (port, calls, srv)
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
        let bridge = setup_bridge(&tmp);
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
        let (port, calls, srv) = spawn_mock_telegram(vec![
            json!({ "update_id": 1, "message": { "chat": { "id": 99 }, "from": { "id": 99 }, "text": "/status" } }),
            json!({ "update_id": 2, "message": { "chat": { "id": 99 }, "from": { "id": 99 }, "text": "chào bot" } }),
        ])
        .await;

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-e2e-{}", Uuid::new_v4()));
        let bridge = setup_bridge(&tmp);
        bridge
            .save_config(&TelegramConfig {
                enabled: true,
                bot_token: "test-token".into(),
                allowed_chat_ids: vec![99],
                default_model: Some("gemini/auto".into()),
                poll_timeout_secs: 1,
                api_base_url: Some(format!("http://127.0.0.1:{port}")),
                ..TelegramConfig::default()
            })
            .expect("save cfg");

        bridge.start().expect("start");
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while std::time::Instant::now() < deadline {
            let got_final = calls.lock().unwrap().iter().any(|(m, b)| {
                (m == "editMessageText" || m == "sendMessage") && b.contains("Telegram giả lập OK")
            });
            if got_final {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bridge.stop();
        srv.abort();

        let log = calls.lock().unwrap().clone();
        assert!(log
            .iter()
            .any(|(m, b)| m == "setMyCommands" && b.contains("\"menu\"")));
        assert!(log.iter().any(|(m, _)| m == "setChatMenuButton"));
        assert!(log
            .iter()
            .any(|(m, b)| m == "getUpdates" && b.contains("callback_query")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "sendMessage" && b.contains("in-process")));
        assert!(log.iter().any(
            |(m, b)| (m == "editMessageText" || m == "sendMessage") && b.contains("MarkdownV2")
        ));
        assert!(log
            .iter()
            .any(|(m, b)| (m == "editMessageText" || m == "sendMessage")
                && b.contains("Telegram giả lập OK")));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn handles_quick_menus_callbacks_memory_and_approval_flow() {
        let (port, calls, srv) = spawn_mock_telegram(vec![
            json!({ "update_id": 10, "message": { "chat": { "id": 77 }, "from": { "id": 77 }, "text": "/menu" } }),
            json!({ "update_id": 11, "message": { "chat": { "id": 77 }, "from": { "id": 77 }, "text": "/remember Ghi chú quan trọng" } }),
            json!({ "update_id": 12, "callback_query": { "id": "cb1", "from": { "id": 77 }, "data": "cmd:limits", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 13, "callback_query": { "id": "cb2", "from": { "id": 77 }, "data": "lim:f:gemini:0", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 14, "callback_query": { "id": "cb3", "from": { "id": 77 }, "data": "cmd:thinking", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 15, "callback_query": { "id": "cb4", "from": { "id": 77 }, "data": "thk:high", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 16, "callback_query": { "id": "cb5", "from": { "id": 77 }, "data": "cmd:memory", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 17, "callback_query": { "id": "cb6", "from": { "id": 77 }, "data": "mem:profile", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 18, "callback_query": { "id": "cb7", "from": { "id": 77 }, "data": "cmd:model", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 19, "callback_query": { "id": "cb8", "from": { "id": 77 }, "data": "mdl:gemini/auto", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 20, "callback_query": { "id": "cb9", "from": { "id": 77 }, "data": "cmd:threads", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 21, "callback_query": { "id": "cb10", "from": { "id": 77 }, "data": "cmd:mcp", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 22, "callback_query": { "id": "cb11", "from": { "id": 77 }, "data": "cmd:pin", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
            json!({ "update_id": 23, "callback_query": { "id": "cb12", "from": { "id": 77 }, "data": "cmd:new", "message": { "message_id": 500, "chat": { "id": 77 } } } }),
        ])
        .await;

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-menu-{}", Uuid::new_v4()));
        let bridge = setup_bridge(&tmp);
        bridge
            .save_config(&TelegramConfig {
                enabled: true,
                bot_token: "test-token".into(),
                allowed_chat_ids: vec![77],
                poll_timeout_secs: 1,
                api_base_url: Some(format!("http://127.0.0.1:{port}")),
                ..TelegramConfig::default()
            })
            .expect("save cfg");

        bridge.start().expect("start");
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while std::time::Instant::now() < deadline {
            let got_new = calls
                .lock()
                .unwrap()
                .iter()
                .any(|(m, b)| m == "editMessageText" && b.contains("phiên hội thoại mới"));
            if got_new {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bridge.stop();
        srv.abort();

        let log = calls.lock().unwrap().clone();
        assert!(log.iter().any(|(m, b)| m == "sendMessage"
            && b.contains("Menu lệnh nhanh")
            && b.contains("cmd:pin")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "sendMessage" && b.contains("notes.md")));
        assert!(log.iter().any(|(m, b)| m == "editMessageText"
            && b.contains("AI QUOTA DASHBOARD")
            && b.contains("lim:f:gemini:0")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "editMessageText" && b.contains("thinking") && b.contains("high")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "editMessageText" && b.contains("profile.md")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "editMessageText" && b.contains("gemini/auto")));
        assert!(log
            .iter()
            .any(|(m, b)| m == "editMessageText" && b.contains("Các luồng gần đây")));
        assert!(log.iter().any(|(m, _)| m == "pinChatMessage"));

        // Kiểm chứng notes.md đã ghi thật & offset đã lưu bền vững.
        let notes = fs::read_to_string(tmp.join("memory/notes.md")).expect("notes");
        assert!(notes.contains("Ghi chú quan trọng"));
        let reloaded = TelegramStateStore::load_or_default(&tmp);
        assert_eq!(reloaded.get_last_offset(), 24);
        assert_eq!(
            reloaded.list_threads()[0].reasoning_effort,
            Some(ReasoningEffortLevel::High)
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn approval_two_step_full_access_syncs_assistant_config() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-apr-{}", Uuid::new_v4()));
        let bridge = setup_bridge(&tmp);
        let (port, calls, srv) = spawn_mock_telegram(vec![]).await;
        let api = Arc::new(TelegramApiClient::new(
            format!("http://127.0.0.1:{port}"),
            10,
        ));

        // Tạo session duyệt & yêu cầu full -> phải sinh confirm token, chưa bật full ngay.
        let sess = create_approval_session(&bridge.inner, 55, 55, None);
        handle_approval_callback(
            &bridge.inner,
            &api,
            "tok",
            "cb_s",
            55,
            None,
            Some(10),
            55,
            &format!("s:full:{sess}"),
        )
        .await;
        assert!(
            !bridge
                .inner
                .assistant
                .get_config()
                .unwrap()
                .security_full_access
        );

        let confirm_tok = bridge
            .inner
            .approval_full_confirmations
            .lock()
            .unwrap()
            .keys()
            .next()
            .cloned()
            .expect("confirm token");

        handle_approval_callback(
            &bridge.inner,
            &api,
            "tok",
            "cb_cf",
            55,
            None,
            Some(10),
            55,
            &format!("cf:{confirm_tok}"),
        )
        .await;
        assert!(
            bridge
                .inner
                .assistant
                .get_config()
                .unwrap()
                .security_full_access
        );
        assert_eq!(
            bridge
                .inner
                .state_store
                .lock()
                .unwrap()
                .get_approval_mode(&build_approval_user_scope_key(55)),
            ApprovalMode::Full
        );

        srv.abort();
        assert!(!calls.lock().unwrap().is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn summarizes_long_skill_body_with_heading_toc() {
        let mut long_body = String::from("# Tiêu đề chính\n\n");
        long_body.push_str(&"Nội dung dài ".repeat(350));
        long_body.push_str("\n\n## Mục cấu hình\nChi tiết A\n\n### Mục kiểm thử\nChi tiết B\n");
        let short = hub_protocol::summarize_skill_body(
            "ngắn gọn",
            4_000,
            "/skills/demo/SKILL.md",
            Some("/skills/demo"),
        );
        assert_eq!(short, "ngắn gọn");

        let summarized = hub_protocol::summarize_skill_body(
            &long_body,
            1_200,
            "/skills/demo/SKILL.md",
            Some("/skills/demo"),
        );
        assert!(summarized.contains("[Mục lục các phần còn lại của SKILL.md]"));
        assert!(summarized.contains("- ## Mục cấu hình"));
        assert!(summarized.contains("- ### Mục kiểm thử"));
        assert!(summarized.contains("/skills/demo/SKILL.md"));
        assert!(summarized.contains("thư mục gốc: /skills/demo"));
    }

    #[test]
    fn builds_telegram_channel_context_and_loads_inbox_images() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-img-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let img_path = tmp.join("photo.png");
        fs::write(&img_path, b"\x89PNG\r\n\x1a\n").expect("write png");

        let ctx = build_telegram_channel_context(&tmp, 987654, Some(42));
        assert!(ctx.contains("chat_id: 987654"));
        assert!(ctx.contains("topic_id: 42"));
        assert!(ctx.contains("assistant-inbox"));
        assert!(ctx.contains(&tmp.join("memory").display().to_string()));
        assert!(!ctx.contains("assistant-memory"));
        assert!(ctx.contains("mcp__assistant_telegram__telegram_send_photo"));
        assert!(ctx.contains("không gọi `codex_telegram`"));

        let item = inbox::DownloadedInboxItem {
            kind: "image",
            original_name: "photo.png".into(),
            file_path: img_path,
            size_bytes: 8,
        };
        let loaded = load_inbox_images(&[&item], 3);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].mime_type, "image/png");
        assert!(loaded[0].data_url.starts_with("data:image/png;base64,"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn stale_epoch_turn_aborts_before_running_and_delivers_nothing() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-stale-{}", Uuid::new_v4()));
        let bridge = setup_bridge(&tmp);
        let (port, calls, srv) = spawn_mock_telegram(vec![]).await;
        let api = Arc::new(TelegramApiClient::new(
            format!("http://127.0.0.1:{port}"),
            10,
        ));

        let old_thread = get_or_create_thread(&bridge.inner, 777, None, Some("DM"));
        assert_eq!(old_thread.epoch, 0);

        let (updated, stopped) =
            reset_session_and_cancel_active(&bridge.inner, &old_thread.thread_key);
        assert_eq!(updated.expect("updated").epoch, 1);
        assert!(!stopped);

        run_assistant_turn(
            bridge.inner.clone(),
            api,
            "tok".into(),
            777,
            None,
            Some(1),
            old_thread,
            "gemini/auto".into(),
            None,
            "hi".into(),
            None,
            vec![],
        )
        .await;

        srv.abort();
        let log = calls.lock().unwrap().clone();
        assert!(
            log.is_empty(),
            "lượt của epoch cũ không được gửi bất kỳ request Telegram nào: {log:?}"
        );
        let msgs = bridge
            .inner
            .assistant
            .store()
            .expect("store")
            .list_messages("assistant:tg:777:0:0", None, 10)
            .expect("list");
        assert!(
            msgs.is_empty(),
            "lượt của epoch cũ không được ghi tin nhắn vào SQLite"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn reset_session_cancels_active_turn_and_suppresses_stale_reply() {
        struct SlowAdapter {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for SlowAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                _i: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.started.notify_one();
                let _ = tokio::time::timeout(Duration::from_secs(3), self.release.notified()).await;
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]\nPHAN_HOI_PHIEN_CU\n[[/RESP]]".into(),
                    extraction_source: "mock".into(),
                    conversation_id: Some("conv-old".into()),
                    elapsed_ms: 50,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-cancel-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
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
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        engine.register_text_provider(Arc::new(SlowAdapter {
            started: started.clone(),
            release: release.clone(),
        }));
        let asst = Arc::new(AssistantService::new(&tmp, engine));
        let bridge = TelegramBridge::new(&tmp, asst);

        let (port, calls, srv) = spawn_mock_telegram(vec![]).await;
        let api = Arc::new(TelegramApiClient::new(
            format!("http://127.0.0.1:{port}"),
            10,
        ));
        let thread = get_or_create_thread(&bridge.inner, 888, None, Some("DM"));
        let thread_key = thread.thread_key.clone();

        let inner_run = bridge.inner.clone();
        let api_run = api.clone();
        let handle = tokio::spawn(async move {
            run_assistant_turn(
                inner_run,
                api_run,
                "tok".into(),
                888,
                None,
                Some(2),
                thread,
                "gemini/auto".into(),
                None,
                "chụp ảnh màn hình".into(),
                None,
                vec![],
            )
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("adapter phải bắt đầu chạy");

        let (updated, stopped) = reset_session_and_cancel_active(&bridge.inner, &thread_key);
        assert!(stopped, "phải báo đã hủy lượt đang chạy của phiên trước");
        assert_eq!(updated.expect("updated").epoch, 1);

        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("task phải thoát nhanh")
            .expect("join ok");

        srv.abort();
        let log = calls.lock().unwrap().clone();
        assert!(
            log.iter().any(|(m, _)| m == "deleteMessage"),
            "phải xóa placeholder của lượt phiên cũ: {log:?}"
        );
        assert!(
            !log.iter()
                .any(|(m, b)| (m == "sendMessage" || m == "editMessageText")
                    && (b.contains("PHAN_HOI_PHIEN_CU") || b.contains("Lỗi xử lý"))),
            "tuyệt đối không được gửi phản hồi/lỗi của phiên cũ xuống Telegram: {log:?}"
        );
        assert_eq!(bridge.inner.processed_messages.load(Ordering::Relaxed), 0);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn provider_switch_reset_cancels_active_turn() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-switch-{}", Uuid::new_v4()));
        let bridge = setup_bridge(&tmp);
        let cfg = TelegramConfig::default();
        let thread = get_or_create_thread(&bridge.inner, 999, None, Some("DM"));
        assert_eq!(thread.epoch, 0);

        let (cancel_tx, cancel_rx) = watch::channel(false);
        bridge.inner.active_turns_by_thread.lock().unwrap().insert(
            thread.thread_key.clone(),
            ActiveTelegramTurn {
                turn_id: "tg_old".into(),
                epoch: thread.epoch,
                status_line: "Đang chạy...".into(),
                model: "gemini/helium".into(),
                started_at_ms: unix_now_ms(),
                cancel_tx,
            },
        );

        let switched = apply_model_override(&bridge.inner, &cfg, &thread, Some("claude/auto"));
        assert!(switched);
        assert!(
            *cancel_rx.borrow(),
            "đổi provider phải gửi tín hiệu hủy lượt cũ"
        );
        let after = bridge
            .inner
            .state_store
            .lock()
            .unwrap()
            .get_thread(&thread.thread_key)
            .expect("thread");
        assert_eq!(after.epoch, 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn voice_auto_transcribes_with_tinypar_off_and_echoes_transcript() {
        struct MockStt {
            saw_para: Arc<std::sync::Mutex<Option<bool>>>,
        }
        #[async_trait::async_trait]
        impl hub_core::SpeechTranscriptionProvider for MockStt {
            fn engine_id(&self) -> &'static str {
                "tinyasr"
            }
            fn status(&self) -> hub_core::SttStatusSnapshot {
                hub_core::SttStatusSnapshot {
                    engine: "tinyasr".into(),
                    enabled: true,
                    ready: true,
                    models_dir: "/tmp".into(),
                    loaded_models_count: 1,
                    total_disk_bytes: 0,
                    default_language: "auto".into(),
                    idle_ttl_secs: 300,
                    telegram_auto_transcribe: true,
                    telegram_echo_transcript: true,
                    threads: 4,
                    packs: Vec::new(),
                }
            }
            fn update_config(&self, _cfg: hub_core::SttConfig) {}
            fn update_low_resource(&self, _low: bool) {}
            async fn ensure_default_models(
                &self,
            ) -> Result<hub_core::SttDownloadSummary, HubError> {
                Err(HubError::Internal("unused".into()))
            }
            async fn download_packs(
                &self,
                _packs: Vec<String>,
            ) -> Result<hub_core::SttDownloadSummary, HubError> {
                Err(HubError::Internal("unused".into()))
            }
            async fn delete_pack(&self, _id: &str) -> Result<bool, HubError> {
                Ok(false)
            }
            async fn transcribe(
                &self,
                input: hub_core::TranscriptionInput,
            ) -> Result<hub_core::TranscriptionOutput, HubError> {
                *self.saw_para.lock().unwrap() = Some(input.enable_paragraphing);
                Ok(hub_core::TranscriptionOutput {
                    engine: "tinyasr".into(),
                    language: "vi".into(),
                    language_confidence: Some(0.97),
                    duration_sec: 3.2,
                    elapsed_ms: 80,
                    text: "Kiểm tra file routes.rs".into(),
                    formatted_output: "Kiểm tra file routes.rs".into(),
                    format: hub_core::SubtitleFormat::Text,
                    words: Vec::new(),
                    segments: Vec::new(),
                    aligned_to_reference: false,
                })
            }
            async fn evict_idle_models(&self) -> usize {
                0
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-voice-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let mut hub_cfg = hub_core::HubConfig::default();
        hub_cfg.stt.enabled = true;
        hub_cfg.stt.telegram_auto_transcribe = true;
        hub_cfg.stt.telegram_echo_transcript = true;
        hub_cfg.save(&tmp).unwrap();

        let bridge = setup_bridge(&tmp);
        let saw_para = Arc::new(std::sync::Mutex::new(None));
        bridge
            .inner
            .assistant
            .set_stt_provider(Some(Arc::new(MockStt {
                saw_para: saw_para.clone(),
            })));

        let voice_path = tmp.join("voice_test.oga");
        fs::write(&voice_path, b"OggSfake").unwrap();

        let (port, calls, srv) = spawn_mock_telegram(Vec::new()).await;
        let base_url = format!("http://127.0.0.1:{port}");
        let api = Arc::new(TelegramApiClient::new(base_url, 5));

        let voice_att = vec![inbox::DownloadedInboxItem {
            file_path: voice_path.clone(),
            kind: "voice",
            original_name: "voice_test.oga".into(),
            size_bytes: 8,
        }];
        let (texts, notice) = transcribe_telegram_audio_attachments(
            &bridge.inner,
            &api,
            "tok",
            123,
            None,
            Some(7),
            &voice_att,
            "",
        )
        .await;
        assert!(notice.is_none());
        assert_eq!(texts, vec!["Kiểm tra file routes.rs".to_string()]);
        assert_eq!(*saw_para.lock().unwrap(), Some(false));
        assert!(calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, b)| m == "sendMessage" && b.contains("Kiểm tra file routes.rs")));

        // Khi gửi file audio kèm caption xuất .srt thì giữ nguyên file inbox, không auto-transcribe.
        let audio_att = vec![inbox::DownloadedInboxItem {
            file_path: voice_path,
            kind: "audio",
            original_name: "podcast.mp3".into(),
            size_bytes: 8,
        }];
        let (texts_srt, notice_srt) = transcribe_telegram_audio_attachments(
            &bridge.inner,
            &api,
            "tok",
            123,
            None,
            Some(8),
            &audio_att,
            "xuất file .srt giúp mình nhé",
        )
        .await;
        assert!(texts_srt.is_empty());
        assert!(notice_srt.is_none());
        assert!(is_subtitle_export_request("Xuất phụ đề SRT"));
        assert!(!is_subtitle_export_request("nghe giúp đoạn này xem nói gì"));

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }
}
