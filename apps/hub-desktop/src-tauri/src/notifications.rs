//! Bộ điều phối thông báo Desktop chạy trực tiếp ở tầng Rust (`src-tauri`).
//!
//! Vì cửa sổ `WKWebView` / `WebView2` bị destroy khi đóng xuống System Tray,
//! mọi quyết định lọc sự kiện, quản lý chấm chưa đọc (`unread_threads`), Dock badge
//! và bắn OS Notification đều thực thi tại đây thông qua `assistant.subscribe_realtime()`.

use hub_assistant::{AssistantMessageRecord, AssistantRealtimeEvent, AssistantService};
use hub_core::{
    sanitize_notification_preview, NotificationCompletionMode, NotificationConfig,
    NotificationSoundMode,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_notification::{NotificationExt, PermissionState};

/// Tên sự kiện Tauri emit về cửa sổ chính khi danh sách thread chưa đọc thay đổi.
pub const EVENT_UNREAD_CHANGED: &str = "notifications-unread-changed";

/// Khoảng debounce tối thiểu (ms) giữa 2 banner trên cùng 1 thread (chống double-noti `async_exec` Fan-in).
const THREAD_DEBOUNCE_MS: u64 = 2_500;

/// Khoảng cooldown (ms) cho cảnh báo lỗi tài khoản/quota lặp lại (15 phút).
const ALERT_COOLDOWN_MS: u64 = 15 * 60 * 1_000;

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn permission_state_slug(state: PermissionState) -> &'static str {
    match state {
        PermissionState::Granted => "granted",
        PermissionState::Denied => "denied",
        PermissionState::Prompt | PermissionState::PromptWithRationale => "prompt",
    }
}

/// Phân loại nguyên nhân lỗi để áp dụng cooldown 15 phút cho lỗi tài khoản / quota / Cloudflare.
fn classify_alert_cooldown_key(provider_hint: &str, error_text: &str) -> Option<String> {
    let lower = error_text.to_ascii_lowercase();
    let kind = if lower.contains("cloudflare")
        || lower.contains("unusual traffic")
        || lower.contains("google.com/sorry")
        || lower.contains("captcha")
    {
        "blocked"
    } else if lower.contains("auth")
        || lower.contains("sign in")
        || lower.contains("signed out")
        || lower.contains("đăng nhập")
        || lower.contains("hết phiên")
    {
        "auth"
    } else if lower.contains("quota")
        || lower.contains("limit")
        || lower.contains("429")
        || lower.contains("hạn mức")
    {
        "quota"
    } else {
        return None;
    };
    Some(format!("{provider_hint}:{kind}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchDecision {
    Skip,
    SendOs { is_error: bool },
}

/// Hàm thuần (dễ unit test) quyết định có bắn OS banner cho sự kiện `TurnFinished` hay không.
pub fn evaluate_turn_notification(
    cfg: &NotificationConfig,
    source: &str,
    ok: bool,
    cancelled: bool,
    app_focused: bool,
    viewing_same_thread: bool,
) -> DispatchDecision {
    if cancelled {
        return DispatchDecision::Skip;
    }
    let src = source.trim().to_ascii_lowercase();
    // Không bắn desktop noti trùng với Telegram hoặc subagent nội bộ.
    if src == "telegram" || src == "delegate" {
        return DispatchDecision::Skip;
    }
    if src == "cron" {
        return if cfg.on_cron_complete {
            DispatchDecision::SendOs { is_error: !ok }
        } else {
            DispatchDecision::Skip
        };
    }
    if !ok {
        return if cfg.on_error_or_alert {
            DispatchDecision::SendOs { is_error: true }
        } else {
            DispatchDecision::Skip
        };
    }
    // Lượt chat thành công.
    if viewing_same_thread {
        return DispatchDecision::Skip;
    }
    match cfg.completion_mode {
        NotificationCompletionMode::Never => DispatchDecision::Skip,
        NotificationCompletionMode::Unfocused => {
            if app_focused {
                DispatchDecision::Skip
            } else {
                DispatchDecision::SendOs { is_error: false }
            }
        }
        NotificationCompletionMode::Always => DispatchDecision::SendOs { is_error: false },
    }
}

/// Quản lý trạng thái thông báo Desktop in-memory (sống xuyên suốt vòng đời app, kể cả khi ẩn xuống Tray).
pub struct DesktopNotificationManager {
    config: Mutex<NotificationConfig>,
    active_route: Mutex<String>,
    active_thread_id: Mutex<Option<String>>,
    window_focused: AtomicBool,
    unread_threads: Mutex<Vec<String>>,
    last_thread_notify_ms: Mutex<HashMap<String, u64>>,
    last_alert_cooldown_ms: Mutex<HashMap<String, u64>>,
}

impl DesktopNotificationManager {
    pub fn new(initial_cfg: NotificationConfig) -> Self {
        Self {
            config: Mutex::new(initial_cfg),
            active_route: Mutex::new("chat".to_string()),
            active_thread_id: Mutex::new(None),
            window_focused: AtomicBool::new(true),
            unread_threads: Mutex::new(Vec::new()),
            last_thread_notify_ms: Mutex::new(HashMap::new()),
            last_alert_cooldown_ms: Mutex::new(HashMap::new()),
        }
    }

    pub fn config_snapshot(&self) -> NotificationConfig {
        self.config.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn update_config(&self, next: NotificationConfig) {
        if let Ok(mut g) = self.config.lock() {
            *g = next;
        }
    }

    pub fn unread_snapshot(&self) -> Vec<String> {
        self.unread_threads
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_window_focused(&self, focused: bool) -> (bool, Vec<String>) {
        self.window_focused.store(focused, Ordering::Release);
        if focused {
            let route = self
                .active_route
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let tid = self.active_thread_id.lock().ok().and_then(|g| g.clone());
            if route == "chat" {
                if let Some(id) = tid {
                    let removed = self.mark_thread_read(&id);
                    return (removed, self.unread_snapshot());
                }
            }
        }
        (false, self.unread_snapshot())
    }

    pub fn set_active_context(
        &self,
        route: &str,
        thread_id: Option<String>,
        focused: Option<bool>,
    ) -> Vec<String> {
        if let Some(f) = focused {
            self.window_focused.store(f, Ordering::Release);
        }
        if let Ok(mut r) = self.active_route.lock() {
            *r = route.trim().to_ascii_lowercase();
        }
        let clean_tid = thread_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Ok(mut t) = self.active_thread_id.lock() {
            *t = clean_tid.clone();
        }
        let is_focused = self.window_focused.load(Ordering::Acquire);
        if is_focused && route.trim().eq_ignore_ascii_case("chat") {
            if let Some(id) = clean_tid {
                self.mark_thread_read(&id);
            }
        }
        self.unread_snapshot()
    }

    pub fn mark_thread_unread(&self, thread_id: &str) -> bool {
        let clean = thread_id.trim();
        if clean.is_empty() {
            return false;
        }
        if let Ok(mut list) = self.unread_threads.lock() {
            if !list.iter().any(|x| x == clean) {
                list.push(clean.to_string());
                return true;
            }
        }
        false
    }

    pub fn mark_thread_read(&self, thread_id: &str) -> bool {
        let clean = thread_id.trim();
        if clean.is_empty() {
            return false;
        }
        if let Ok(mut list) = self.unread_threads.lock() {
            let before = list.len();
            list.retain(|x| x != clean);
            return list.len() != before;
        }
        false
    }

    pub fn mark_all_read(&self) -> bool {
        if let Ok(mut list) = self.unread_threads.lock() {
            let had_items = !list.is_empty();
            list.clear();
            return had_items;
        }
        false
    }

    fn is_viewing_same_thread(&self, thread_id: &str, app_focused: bool) -> bool {
        if !app_focused {
            return false;
        }
        let in_chat = self
            .active_route
            .lock()
            .map(|r| r.as_str() == "chat")
            .unwrap_or(false);
        if !in_chat {
            return false;
        }
        self.active_thread_id
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .is_some_and(|cur| cur == thread_id)
    }

    fn pass_debounce_and_cooldown(
        &self,
        thread_id: &str,
        error_text: Option<&str>,
        now_ms: u64,
    ) -> bool {
        if let Ok(mut map) = self.last_thread_notify_ms.lock() {
            if let Some(&prev) = map.get(thread_id) {
                if now_ms.saturating_sub(prev) < THREAD_DEBOUNCE_MS {
                    return false;
                }
            }
            map.insert(thread_id.to_string(), now_ms);
        }
        if let Some(err) = error_text {
            if let Some(key) = classify_alert_cooldown_key(thread_id, err) {
                if let Ok(mut map) = self.last_alert_cooldown_ms.lock() {
                    if let Some(&prev) = map.get(&key) {
                        if now_ms.saturating_sub(prev) < ALERT_COOLDOWN_MS {
                            return false;
                        }
                    }
                    map.insert(key, now_ms);
                }
            }
        }
        true
    }
}

/// Kiểm tra cửa sổ `main` hiện tại có đang mở, không thu nhỏ và đang được focus hay không.
pub fn is_main_window_focused<R: Runtime>(
    app: &AppHandle<R>,
    mgr: &DesktopNotificationManager,
) -> bool {
    let Some(win) = app.get_webview_window("main") else {
        return false;
    };
    if win.is_minimized().unwrap_or(false) {
        return false;
    }
    if !win.is_visible().unwrap_or(true) {
        return false;
    }
    win.is_focused()
        .unwrap_or_else(|_| mgr.window_focused.load(Ordering::Acquire))
}

/// Đồng bộ badge đếm số chưa đọc lên Dock / Taskbar và emit sự kiện xuống cửa sổ chính (nếu đang mở).
pub fn sync_badge_and_emit<R: Runtime>(
    app: &AppHandle<R>,
    mgr: &DesktopNotificationManager,
    unread: &[String],
) {
    let cfg = mgr.config_snapshot();
    if let Some(win) = app.get_webview_window("main") {
        let badge = (cfg.unread_badge && !unread.is_empty()).then_some(unread.len() as i64);
        let _ = win.set_badge_count(badge);
    }
    let _ = app.emit(EVENT_UNREAD_CHANGED, unread.to_vec());
}

/// Gửi OS Notification trực tiếp qua `tauri-plugin-notification` tôn trọng tùy chọn âm thanh.
pub fn dispatch_os_notification<R: Runtime>(
    app: &AppHandle<R>,
    title: &str,
    body: &str,
    sound: NotificationSoundMode,
) -> Result<(), String> {
    let mut builder = app.notification().builder().title(title).body(body);
    if sound == NotificationSoundMode::Default {
        #[cfg(target_os = "macos")]
        {
            builder = builder.sound("default");
        }
        #[cfg(target_os = "windows")]
        {
            builder = builder.sound("Default");
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            builder = builder.sound("message-new-instant");
        }
    }
    builder
        .show()
        .map_err(|e| format!("Không gửi được thông báo hệ điều hành: {e}"))
}

pub fn check_permission<R: Runtime>(app: &AppHandle<R>) -> String {
    match app.notification().permission_state() {
        Ok(st) => permission_state_slug(st).to_string(),
        Err(_) => "unknown".to_string(),
    }
}

pub fn ask_permission<R: Runtime>(app: &AppHandle<R>) -> String {
    match app.notification().request_permission() {
        Ok(st) => permission_state_slug(st).to_string(),
        Err(_) => "unknown".to_string(),
    }
}

pub fn open_system_notification_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
            .status();
        if status.as_ref().is_ok_and(|s| s.success()) {
            return Ok(());
        }
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.notifications")
            .status()
            .map_err(|e| format!("Không mở được System Settings: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        hub_core::silent_command("cmd")
            .args(["/C", "start", "", "ms-settings:notifications"])
            .spawn()
            .map_err(|e| format!("Không mở được Cài đặt thông báo Windows: {e}"))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::process::Command::new("gnome-control-center")
            .arg("notifications")
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        std::process::Command::new("systemsettings")
            .spawn()
            .map_err(|e| format!("Không mở được cài đặt thông báo hệ thống: {e}"))?;
        Ok(())
    }
}

fn build_notification_copy(
    assistant: &AssistantService,
    thread_id: &str,
    source: &str,
    ok: bool,
    assistant_message: Option<&AssistantMessageRecord>,
    error: Option<&str>,
) -> (String, String) {
    let thread_title = assistant
        .get_thread_title(thread_id)
        .filter(|s| !s.eq_ignore_ascii_case("Cuộc trò chuyện mới"))
        .map(|s| sanitize_notification_preview(&s, 64));

    if !ok {
        let title = match thread_title {
            Some(t) => format!("Cần chú ý · {t}"),
            None => "Cần chú ý · Codex Hub".to_string(),
        };
        let raw_err = error.unwrap_or("Phiên xử lý gặp lỗi hoặc bị gián đoạn.");
        let body = sanitize_notification_preview(raw_err, 120);
        return (title, body);
    }

    let title = thread_title.unwrap_or_else(|| {
        if source.eq_ignore_ascii_case("cron") {
            "Lịch chạy tự động · Codex Hub".to_string()
        } else {
            "Codex Hub".to_string()
        }
    });
    let raw_body = assistant_message.map(|m| m.content.as_str()).unwrap_or("");
    let cleaned = sanitize_notification_preview(raw_body, 115);
    let body = if cleaned.is_empty() {
        if source.eq_ignore_ascii_case("cron") {
            "Lịch chạy tự động đã hoàn tất.".to_string()
        } else {
            "Đã trả lời xong.".to_string()
        }
    } else {
        cleaned
    };
    (title, body)
}

/// Khởi chạy tác vụ nền lắng nghe `assistant.subscribe_realtime()` để bắn thông báo & cập nhật badge.
pub fn spawn_notification_listener<R: Runtime + 'static>(
    app: AppHandle<R>,
    assistant: Arc<AssistantService>,
    mgr: Arc<DesktopNotificationManager>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut rx = assistant.subscribe_realtime();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    match ev {
                        Ok(AssistantRealtimeEvent::NotificationsUpdated { notifications }) => {
                            mgr.update_config(notifications);
                            let unread = mgr.unread_snapshot();
                            sync_badge_and_emit(&app, &mgr, &unread);
                        }
                        Ok(AssistantRealtimeEvent::TurnFinished {
                            thread_id,
                            source,
                            ok,
                            cancelled,
                            assistant_message,
                            error,
                            ..
                        }) => {
                            if cancelled {
                                continue;
                            }
                            let src_lower = source.trim().to_ascii_lowercase();
                            if src_lower == "telegram" || src_lower == "delegate" {
                                continue;
                            }
                            let app_focused = is_main_window_focused(&app, &mgr);
                            let viewing_same = mgr.is_viewing_same_thread(&thread_id, app_focused);
                            let cfg = mgr.config_snapshot();

                            // Cập nhật chấm chưa đọc & badge Dock kể cả khi cửa sổ đang ở Tray.
                            if !viewing_same && (ok || error.is_some()) {
                                let changed = mgr.mark_thread_unread(&thread_id);
                                if changed {
                                    let unread = mgr.unread_snapshot();
                                    sync_badge_and_emit(&app, &mgr, &unread);
                                }
                            }

                            let decision = evaluate_turn_notification(
                                &cfg,
                                &source,
                                ok,
                                cancelled,
                                app_focused,
                                viewing_same,
                            );
                            if let DispatchDecision::SendOs { .. } = decision {
                                let now_ms = unix_now_ms();
                                if !mgr.pass_debounce_and_cooldown(&thread_id, error.as_deref(), now_ms) {
                                    continue;
                                }
                                let (title, body) = build_notification_copy(
                                    &assistant,
                                    &thread_id,
                                    &source,
                                    ok,
                                    assistant_message.as_ref(),
                                    error.as_deref(),
                                );
                                if let Err(err) = dispatch_os_notification(&app, &title, &body, cfg.sound) {
                                    eprintln!("[codex-hub-desktop] {err}");
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_completion_error_cron_and_cancel_rules() {
        let cfg = NotificationConfig::default(); // unfocused, errors=true, cron=true

        // Cancel & Telegram & Delegate luôn bỏ qua
        assert_eq!(
            evaluate_turn_notification(&cfg, "desktop", false, true, false, false),
            DispatchDecision::Skip
        );
        assert_eq!(
            evaluate_turn_notification(&cfg, "telegram", true, false, false, false),
            DispatchDecision::Skip
        );
        assert_eq!(
            evaluate_turn_notification(&cfg, "delegate", true, false, false, false),
            DispatchDecision::Skip
        );

        // Chế độ unfocused: bỏ qua khi đang focus app, bắn khi mất focus hoặc ở Tray
        assert_eq!(
            evaluate_turn_notification(&cfg, "desktop", true, false, true, false),
            DispatchDecision::Skip
        );
        assert_eq!(
            evaluate_turn_notification(&cfg, "desktop", true, false, false, false),
            DispatchDecision::SendOs { is_error: false }
        );

        // Chế độ always: bắn cả khi đang focus ở thread khác, nhưng không bắn khi đang nhìn đúng thread
        let mut always_cfg = cfg.clone();
        always_cfg.completion_mode = NotificationCompletionMode::Always;
        assert_eq!(
            evaluate_turn_notification(&always_cfg, "desktop", true, false, true, false),
            DispatchDecision::SendOs { is_error: false }
        );
        assert_eq!(
            evaluate_turn_notification(&always_cfg, "desktop", true, false, true, true),
            DispatchDecision::Skip
        );

        // Chế độ never: không bắn khi thành công, vẫn báo lỗi
        let mut never_cfg = cfg.clone();
        never_cfg.completion_mode = NotificationCompletionMode::Never;
        assert_eq!(
            evaluate_turn_notification(&never_cfg, "desktop", true, false, false, false),
            DispatchDecision::Skip
        );
        assert_eq!(
            evaluate_turn_notification(&never_cfg, "desktop", false, false, true, true),
            DispatchDecision::SendOs { is_error: true }
        );

        // Cron tôn trọng on_cron_complete
        assert_eq!(
            evaluate_turn_notification(&cfg, "cron", true, false, true, false),
            DispatchDecision::SendOs { is_error: false }
        );
        let mut no_cron = cfg;
        no_cron.on_cron_complete = false;
        assert_eq!(
            evaluate_turn_notification(&no_cron, "cron", true, false, false, false),
            DispatchDecision::Skip
        );
    }

    #[test]
    fn debounce_cooldown_and_unread_tracking_work() {
        let mgr = DesktopNotificationManager::new(NotificationConfig::default());

        assert!(mgr.mark_thread_unread("t1"));
        assert!(!mgr.mark_thread_unread("t1")); // không trùng
        assert!(mgr.mark_thread_unread("t2"));
        assert_eq!(mgr.unread_snapshot(), vec!["t1", "t2"]);

        // Chuyển context vào t1 khi đang focus -> tự xóa unread của t1
        let left = mgr.set_active_context("chat", Some("t1".into()), Some(true));
        assert_eq!(left, vec!["t2"]);

        // Đánh dấu đã đọc 1 thread và đọc hết
        assert!(mgr.mark_thread_unread("t4"));
        assert!(mgr.mark_thread_read("t2"));
        assert!(!mgr.mark_thread_read("t2"));
        assert_eq!(mgr.unread_snapshot(), vec!["t4"]);
        assert!(mgr.mark_all_read());
        assert!(!mgr.mark_all_read());
        assert!(mgr.unread_snapshot().is_empty());

        // Debounce 2.5s theo thread
        assert!(mgr.pass_debounce_and_cooldown("t2", None, 10_000));
        assert!(!mgr.pass_debounce_and_cooldown("t2", None, 11_000));
        assert!(mgr.pass_debounce_and_cooldown("t2", None, 13_000));

        // Cooldown 15p cho cảnh báo tài khoản
        assert!(mgr.pass_debounce_and_cooldown("t3", Some("Cần đăng nhập lại Google"), 20_000));
        assert!(!mgr.pass_debounce_and_cooldown("t3", Some("Cần đăng nhập lại Google"), 25_000));
        assert!(mgr.pass_debounce_and_cooldown(
            "t3",
            Some("Cần đăng nhập lại Google"),
            20_000 + ALERT_COOLDOWN_MS + 1
        ));
    }
}
