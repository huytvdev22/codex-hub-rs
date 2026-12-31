//! Quản lý cấu hình và thao tác ghi file an toàn (`atomic`) cho `~/.codex-hub`.

use crate::error::HubError;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Tên biến môi trường cho phép ghi đè thư mục dữ liệu gốc của `codex-hub-rs`.
pub const HUB_HOME_ENV: &str = "CODEX_HUB_HOME";
/// Tên thư mục dữ liệu mặc định dưới thư mục home của user (tách biệt hẳn bản Electron cũ).
pub const DEFAULT_HUB_DIR_NAME: &str = ".codex-hub";
/// Model mặc định toàn hệ thống ở MVP 1.
pub const DEFAULT_MODEL_ID: &str = "gemini/auto";
/// Cổng HTTP mặc định của `hub-api`.
pub const DEFAULT_API_PORT: u16 = 17841;
/// Tên tệp lưu Bearer control token bảo vệ các endpoint `/admin/*` (quyền `0600`).
pub const CONTROL_TOKEN_FILE_NAME: &str = "control-token";

/// Đọc hoặc sinh mới control token ngẫu nhiên (64 ký tự hex, lưu atomic quyền `0600`).
pub fn load_or_create_control_token(hub_home: &Path) -> Result<String, HubError> {
    let path = hub_home.join(CONTROL_TOKEN_FILE_NAME);
    if path.is_file() {
        if let Ok(raw) = fs::read_to_string(&path) {
            let trimmed = raw.trim();
            if trimmed.len() >= 16 {
                return Ok(trimmed.to_string());
            }
        }
    }
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    atomic_write_private_file(&path, token.as_bytes())?;
    Ok(token)
}

/// So sánh 2 chuỗi byte theo thời gian hằng số để tránh rò rỉ timing attack khi kiểm tra token.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Chế độ chọn engine trình duyệt trên Desktop (`webview` | `auto` | `chrome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BrowserEngineMode {
    /// Tự động: Native WebView cho ChatGPT / Claude, Chrome CDP cho các provider còn lại (gồm AI Studio).
    Auto,
    /// Dùng Native WebView (Tauri `WKWebView` / `WebView2`) cho 5 provider; riêng AI Studio luôn thống nhất chạy Chrome CDP.
    #[default]
    Webview,
    /// Luôn dùng Chrome/Chromium bên ngoài qua CDP.
    Chrome,
}

impl BrowserEngineMode {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Webview => "webview",
            Self::Chrome => "chrome",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "webview" | "native" | "native-webview" => Some(Self::Webview),
            "chrome" | "cdp" | "chrome-cdp" => Some(Self::Chrome),
            _ => None,
        }
    }

    pub fn uses_native_webview(self, provider: crate::ProviderId) -> bool {
        if !cfg!(any(target_os = "macos", target_os = "windows")) {
            return false;
        }
        // Đồng nhất 1 phiên Chrome CDP duy nhất cho toàn bộ AI Studio (Chat, TTS, Model Discovery,
        // Sign in, Show Browser) để tránh tách đôi cookie và tránh trần cứng 60s NSURLSession trên macOS WKWebView.
        if provider == crate::ProviderId::AiStudio {
            return false;
        }
        match self {
            Self::Chrome => false,
            Self::Webview => true,
            Self::Auto => matches!(
                provider,
                crate::ProviderId::ChatGpt | crate::ProviderId::Claude
            ),
        }
    }
}

/// Hồ sơ môi trường chạy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeProfile {
    #[default]
    Production,
    Development,
}

/// Cấu hình tiết kiệm tài nguyên cho máy yếu (đồng bộ với bản Electron #227).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LowResourceConfig {
    pub enabled: bool,
    pub max_total_tabs: usize,
    pub max_idle_tabs: usize,
    pub min_free_ram_mb: u64,
}

impl Default for LowResourceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_total_tabs: 3,
            max_idle_tabs: 2,
            min_free_ram_mb: 1024,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_connector_name() -> String {
    "Codex Hub".to_string()
}

fn default_language() -> String {
    "vi".to_string()
}

fn default_sidebar_width() -> u16 {
    248
}

fn default_updater_channel() -> String {
    "stable".to_string()
}

fn default_updater_repo() -> String {
    "huytvdev22/codex-hub-rs".to_string()
}

fn default_max_concurrent_turns_per_profile() -> usize {
    1
}

/// Thời điểm gửi thông báo Desktop khi trợ lý trả lời xong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NotificationCompletionMode {
    /// Chỉ bắn thông báo khi cửa sổ mất focus hoặc ẩn xuống System Tray (mặc định).
    #[default]
    Unfocused,
    /// Luôn bắn thông báo khi xong lượt (trừ khi đang mở đúng cuộc trò chuyện).
    Always,
    /// Không bắn thông báo khi trả lời xong.
    Never,
}

impl NotificationCompletionMode {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Unfocused => "unfocused",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "unfocused"
            | "only_when_unfocused"
            | "background"
            | "khi không tập trung"
            | "chỉ khi không tập trung"
            | "chay nen"
            | "chạy nền" => Some(Self::Unfocused),
            "always" | "luôn gửi" | "luon gui" | "luôn bật" | "luon bat" | "on" => {
                Some(Self::Always)
            }
            "never" | "off" | "none" | "tắt" | "tat" | "không" | "khong" => Some(Self::Never),
            _ => None,
        }
    }
}

/// Kiểu âm thanh cho thông báo Desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NotificationSoundMode {
    /// Âm thanh thông báo mặc định của hệ điều hành.
    #[default]
    Default,
    /// Không phát âm thanh.
    None,
}

impl NotificationSoundMode {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::None => "none",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" | "on" | "mặc định" | "mac dinh" | "bật" | "bat" => {
                Some(Self::Default)
            }
            "none" | "off" | "silent" | "mute" | "im lặng" | "im lang" | "tắt" | "tat" => {
                Some(Self::None)
            }
            _ => None,
        }
    }
}

fn default_stt_engine() -> String {
    "tinyasr".to_string()
}

fn default_stt_language() -> String {
    "auto".to_string()
}

fn default_stt_idle_ttl_secs() -> u64 {
    300
}

fn default_stt_threads() -> usize {
    4
}

fn default_tts_engine() -> String {
    "vieneu".to_string()
}

fn default_tts_model() -> String {
    "q8".to_string()
}

fn default_tts_voice() -> String {
    "Hải Đăng".to_string()
}

fn default_tts_speed() -> f32 {
    1.0
}

fn default_tts_device() -> String {
    "auto".to_string()
}

fn default_tts_idle_ttl_secs() -> u64 {
    180
}

/// Cấu hình hệ thống tổng hợp giọng nói (Text-to-Speech) cục bộ chạy on-demand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsConfig {
    /// Engine TTS đang chọn (mặc định `"vieneu"`, chừa sẵn điểm mở rộng `"os"`, ...).
    #[serde(default = "default_tts_engine")]
    pub engine: String,
    /// Bật/tắt TTS cục bộ toàn hệ thống.
    #[serde(default)]
    pub enabled: bool,
    /// Biến thể model (`"q8"` | `"base"` | `"nano"`).
    #[serde(default = "default_tts_model")]
    pub model: String,
    /// Tên giọng mặc định (mặc định `"Hải Đăng"`).
    #[serde(default = "default_tts_voice")]
    pub voice: String,
    /// Tốc độ đọc (0.5..=2.0, mặc định `1.0`).
    #[serde(default = "default_tts_speed")]
    pub speed: f32,
    /// Thiết bị suy luận (`"auto"` | `"cpu"` | `"gpu"`).
    #[serde(default = "default_tts_device")]
    pub device: String,
    /// Thời gian giữ tiến trình sidecar TTS khi rảnh trước khi tắt hẳn (giây).
    #[serde(default = "default_tts_idle_ttl_secs")]
    pub idle_ttl_secs: u64,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            engine: default_tts_engine(),
            enabled: false,
            model: default_tts_model(),
            voice: default_tts_voice(),
            speed: default_tts_speed(),
            device: default_tts_device(),
            idle_ttl_secs: default_tts_idle_ttl_secs(),
        }
    }
}

/// Cấu hình hệ thống nhận dạng giọng nói (Speech-to-Text) chạy cục bộ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SttConfig {
    /// Engine STT đang chọn (mặc định `"tinyasr"`, chừa sẵn điểm mở rộng engine khác).
    #[serde(default = "default_stt_engine")]
    pub engine: String,
    /// Bật/tắt STT cục bộ toàn hệ thống.
    #[serde(default)]
    pub enabled: bool,
    /// Ngôn ngữ mặc định (`"auto"` | `"vi"` | `"en"`).
    #[serde(default = "default_stt_language")]
    pub default_language: String,
    /// Thời gian giữ model STT trong RAM khi rảnh trước khi tự giải phóng (giây).
    #[serde(default = "default_stt_idle_ttl_secs")]
    pub idle_ttl_secs: u64,
    /// Tự động gỡ băng tin nhắn thoại Telegram (`voice` / `video_note` / `audio`).
    #[serde(default = "default_true")]
    pub telegram_auto_transcribe: bool,
    /// Gửi lại 1 tin trích dẫn ngắn bản gỡ băng trên Telegram trước khi Assistant trả lời.
    #[serde(default = "default_true")]
    pub telegram_echo_transcript: bool,
    /// Số luồng CPU cho suy luận STT.
    #[serde(default = "default_stt_threads")]
    pub threads: usize,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self {
            engine: default_stt_engine(),
            enabled: false,
            default_language: default_stt_language(),
            idle_ttl_secs: default_stt_idle_ttl_secs(),
            telegram_auto_transcribe: true,
            telegram_echo_transcript: true,
            threads: default_stt_threads(),
        }
    }
}

/// Cấu hình thông báo Desktop tối giản (kiểu ChatGPT Desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationConfig {
    /// Thời điểm bắn banner khi trả lời xong (`unfocused` | `always` | `never`).
    #[serde(default)]
    pub completion_mode: NotificationCompletionMode,
    /// Báo khi phiên lỗi, bị gián đoạn hoặc tài khoản cần can thiệp.
    #[serde(default = "default_true")]
    pub on_error_or_alert: bool,
    /// Báo khi lịch chạy tự động (Cron) hoàn tất hoặc lỗi.
    #[serde(default = "default_true")]
    pub on_cron_complete: bool,
    /// Hiện chấm chưa đọc trên danh sách hội thoại và số chưa đọc trên Dock/Taskbar.
    #[serde(default = "default_true")]
    pub unread_badge: bool,
    /// Âm thanh thông báo (`default` | `none`).
    #[serde(default)]
    pub sound: NotificationSoundMode,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            completion_mode: NotificationCompletionMode::Unfocused,
            on_error_or_alert: true,
            on_cron_complete: true,
            unread_badge: true,
            sound: NotificationSoundMode::Default,
        }
    }
}

/// Làm sạch nội dung Markdown / tag nội bộ thành 1 dòng gọn để hiển thị trong OS Notification.
pub fn sanitize_notification_preview(raw: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    // 1. Bỏ toàn bộ khối [[STEP]]...[[/STEP]] để không lộ checklist kỹ thuật.
    let mut without_steps = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("[[STEP]]") {
        without_steps.push_str(&rest[..start]);
        let after_start = &rest[start + "[[STEP]]".len()..];
        if let Some(end) = after_start.find("[[/STEP]]") {
            rest = &after_start[end + "[[/STEP]]".len()..];
        } else {
            rest = "";
            break;
        }
    }
    without_steps.push_str(rest);

    // 2. Xử lý theo dòng: bỏ dấu fence code block, heading `#`, quote `>`, bullet đầu dòng.
    let mut cleaned_parts: Vec<String> = Vec::new();
    for line in without_steps.lines() {
        let mut s = line.trim();
        if s.is_empty() || s.starts_with("```") {
            continue;
        }
        while let Some(stripped) = s.strip_prefix('#') {
            s = stripped.trim_start();
        }
        if let Some(stripped) = s.strip_prefix('>') {
            s = stripped.trim_start();
        }
        if let Some(stripped) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
            s = stripped.trim_start();
        }
        // Chuyển link Markdown [nhãn](url) -> nhãn.
        let mut unlinked = String::with_capacity(s.len());
        let mut cur = s;
        while let Some(open_br) = cur.find('[') {
            unlinked.push_str(&cur[..open_br]);
            let after_open = &cur[open_br + 1..];
            if let Some(mid) = after_open.find("](") {
                let label = &after_open[..mid];
                let after_mid = &after_open[mid + 2..];
                if let Some(close_par) = after_mid.find(')') {
                    unlinked.push_str(label);
                    cur = &after_mid[close_par + 1..];
                    continue;
                }
            }
            unlinked.push('[');
            cur = after_open;
        }
        unlinked.push_str(cur);
        // Bỏ ký tự định dạng inline phổ biến.
        let flat: String = unlinked
            .replace("**", "")
            .replace("__", "")
            .replace("~~", "")
            .replace('`', "");
        let trimmed = flat.trim();
        if !trimmed.is_empty() {
            cleaned_parts.push(trimmed.to_string());
        }
    }

    // 3. Gom khoảng trắng liên tiếp thành 1 dấu cách đơn.
    let mut single_line = String::new();
    for token in cleaned_parts.join(" ").split_whitespace() {
        if !single_line.is_empty() {
            single_line.push(' ');
        }
        single_line.push_str(token);
    }

    let char_count = single_line.chars().count();
    if char_count <= max_chars {
        return single_line;
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = single_line.chars().take(keep).collect();
    if let Some(last_space) = out.rfind(' ') {
        if last_space > keep / 2 {
            out.truncate(last_space);
        }
    }
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// Cấu hình trung tâm được lưu tại `~/.codex-hub/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubConfig {
    pub version: u32,
    pub profile: RuntimeProfile,
    pub host: String,
    pub port: u16,
    pub default_model: String,
    pub low_resource: LowResourceConfig,
    pub mute_browser_audio: bool,
    pub stall_timeout_sec: u64,
    #[serde(default)]
    pub show_browser_during_turns: bool,
    #[serde(default)]
    pub experimental_bigger_context: bool,
    #[serde(default)]
    pub experimental_skill_attachments: bool,
    #[serde(default)]
    pub experimental_fresh_conversation_per_turn: bool,
    #[serde(default = "default_true")]
    pub use_saved_chats: bool,
    #[serde(default = "default_connector_name")]
    pub connector_name: String,
    #[serde(default)]
    pub disable_codex_auto_compact: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default = "default_true")]
    pub sidebar_open: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: u16,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default = "default_updater_channel")]
    pub updater_channel: String,
    #[serde(default = "default_true")]
    pub updater_auto_check: bool,
    #[serde(default)]
    pub updater_ignored_version: Option<String>,
    #[serde(default = "default_updater_repo")]
    pub updater_repo: String,
    /// Số turn tối đa chạy đồng thời trên cùng 1 profile (mặc định `1` để tránh `google.com/sorry`).
    #[serde(default = "default_max_concurrent_turns_per_profile")]
    pub max_concurrent_turns_per_profile: usize,
    /// Chế độ chọn engine trình duyệt trên Desktop (`auto` | `webview` | `chrome`).
    #[serde(default)]
    pub browser_engine: BrowserEngineMode,
    /// Chế độ màu giao diện Desktop (`light` | `dark` | `system`). `None` = chưa đồng bộ từ UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<String>,
    /// Màu nhấn giao diện Desktop (`emerald` | `blue` | `indigo` | `rose` | `amber` | `graphite`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    /// Tông nền giao diện Desktop (`default` | `slate` | `warm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_preset: Option<String>,
    /// Bộ font giao diện Desktop (`system` | `sans` | `mono`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_preset: Option<String>,
    /// Cỡ chữ giao diện Desktop (`compact` | `default` | `comfortable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_scale: Option<String>,
    /// Cấu hình thông báo Desktop tối giản.
    #[serde(default)]
    pub notifications: NotificationConfig,
    /// Cấu hình nhận dạng giọng nói cục bộ (STT).
    #[serde(default)]
    pub stt: SttConfig,
    /// Cấu hình tổng hợp giọng nói cục bộ (TTS).
    #[serde(default)]
    pub tts: TtsConfig,
}

/// Chuẩn hóa chế độ màu giao diện (`light` | `dark` | `system`).
pub fn normalize_theme_mode(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    match key.as_str() {
        "light" | "sáng" | "sang" => Some("light"),
        "dark" | "tối" | "toi" => Some("dark"),
        "system" | "auto" | "os" | "hệ thống" | "he thong" => Some("system"),
        _ => None,
    }
}

/// Chuẩn hóa màu nhấn giao diện (`emerald` | `blue` | `indigo` | `rose` | `amber` | `graphite`).
pub fn normalize_accent_color(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    match key.as_str() {
        "emerald" | "green" | "default" | "xanh ngọc" | "xanh ngoc" | "xanh lá" | "xanh la" => {
            Some("emerald")
        }
        "blue"
        | "ocean"
        | "sky"
        | "xanh dương"
        | "xanh duong"
        | "xanh đại dương"
        | "xanh dai duong" => Some("blue"),
        "indigo" | "purple" | "violet" | "tím" | "tim" | "tím indigo" => Some("indigo"),
        "rose" | "pink" | "red" | "hồng" | "hong" | "đỏ" | "do" => Some("rose"),
        "amber" | "yellow" | "orange" | "gold" | "vàng" | "vang" | "cam" | "vàng hổ phách" => {
            Some("amber")
        }
        "graphite" | "neutral" | "monochrome" | "mono" | "gray" | "grey" | "trung tính"
        | "trung tinh" | "xám" | "xam" | "chatgpt" => Some("graphite"),
        _ => None,
    }
}

/// Chuẩn hóa tông nền giao diện (`default` | `slate` | `warm`).
pub fn normalize_surface_preset(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    match key.as_str() {
        "default" | "neutral" | "mặc định" | "mac dinh" | "trung tính" | "trung tinh" => {
            Some("default")
        }
        "slate" | "cool" | "xanh xám" | "xanh xam" => Some("slate"),
        "warm" | "paper" | "ấm" | "am" => Some("warm"),
        _ => None,
    }
}

/// Chuẩn hóa bộ font giao diện (`system` | `sans` | `mono`).
pub fn normalize_font_preset(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    match key.as_str() {
        "system" | "hệ thống" | "he thong" => Some("system"),
        "sans" | "inter" => Some("sans"),
        "mono" | "monospace" => Some("mono"),
        _ => None,
    }
}

/// Chuẩn hóa cỡ chữ giao diện (`compact` | `default` | `comfortable`).
pub fn normalize_font_scale(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_lowercase();
    match key.as_str() {
        "compact" | "small" | "nhỏ" | "nho" => Some("compact"),
        "default" | "normal" | "medium" | "vừa" | "vua" | "mặc định" | "mac dinh" => {
            Some("default")
        }
        "comfortable" | "large" | "lớn" | "lon" | "thoải mái" | "thoai mai" => {
            Some("comfortable")
        }
        _ => None,
    }
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            version: 1,
            profile: RuntimeProfile::Production,
            host: "127.0.0.1".to_string(),
            port: DEFAULT_API_PORT,
            default_model: DEFAULT_MODEL_ID.to_string(),
            low_resource: LowResourceConfig::default(),
            mute_browser_audio: true,
            stall_timeout_sec: 180,
            show_browser_during_turns: false,
            experimental_bigger_context: false,
            experimental_skill_attachments: false,
            experimental_fresh_conversation_per_turn: false,
            use_saved_chats: true,
            connector_name: default_connector_name(),
            disable_codex_auto_compact: false,
            language: default_language(),
            onboarding_completed: false,
            sidebar_open: true,
            sidebar_width: default_sidebar_width(),
            auto_start: false,
            updater_channel: default_updater_channel(),
            updater_auto_check: true,
            updater_ignored_version: None,
            updater_repo: default_updater_repo(),
            max_concurrent_turns_per_profile: default_max_concurrent_turns_per_profile(),
            browser_engine: BrowserEngineMode::default(),
            theme_mode: None,
            accent_color: None,
            surface_preset: None,
            font_preset: None,
            font_scale: None,
            notifications: NotificationConfig::default(),
            stt: SttConfig::default(),
            tts: TtsConfig::default(),
        }
    }
}

impl HubConfig {
    /// Nạp cấu hình từ `<hub_home>/config.json`; nếu chưa tồn tại thì trả về cấu hình mặc định.
    pub fn load_or_default(hub_home: &Path) -> Result<Self, HubError> {
        let path = hub_home.join("config.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("config.json không hợp lệ: {e}")))
    }

    /// Lưu cấu hình theo cơ chế atomic với quyền file `0600` trên Unix.
    pub fn save(&self, hub_home: &Path) -> Result<PathBuf, HubError> {
        let path = hub_home.join("config.json");
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| HubError::Internal(format!("Không serialize được config.json: {e}")))?;
        atomic_write_private_file(&path, &bytes)?;
        Ok(path)
    }
}

/// Mở rộng ký tự `~` ở đầu đường dẫn.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Xác định thư mục dữ liệu gốc `~/.codex-hub` (ưu tiên `CODEX_HUB_HOME`).
pub fn resolve_hub_home() -> PathBuf {
    if let Ok(raw) = std::env::var(HUB_HOME_ENV) {
        if !raw.trim().is_empty() {
            return expand_user_path(&raw);
        }
    }
    dirs::home_dir()
        .map(|h| h.join(DEFAULT_HUB_DIR_NAME))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_HUB_DIR_NAME))
}

/// Đảm bảo thư mục tồn tại và siết quyền `0700` trên Unix.
pub fn ensure_private_dir(dir: &Path) -> Result<(), HubError> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Ghi file atomic vào file tạm cùng thư mục rồi đổi tên, siết quyền `0600` trên Unix.
pub fn atomic_write_private_file(path: &Path, data: &[u8]) -> Result<(), HubError> {
    let parent = path
        .parent()
        .ok_or_else(|| HubError::InvalidRequest("Đường dẫn file thiếu thư mục cha".to_string()))?;
    ensure_private_dir(parent)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.tmp");
    let temp_path = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));

    let write_result = (|| -> Result<(), HubError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&temp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    if let Err(err) = rename_with_windows_retry(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(HubError::Io(err));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

fn rename_with_windows_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let delays_ms = [25u64, 50, 100, 150, 250];
        let mut attempt = 0;
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < delays_ms.len() => {
                    std::thread::sleep(std::time::Duration::from_millis(delays_ms[attempt]));
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_config_atomically() {
        let temp_dir = std::env::temp_dir().join(format!("codex-hub-cfg-test-{}", Uuid::new_v4()));
        let cfg = HubConfig::default();
        cfg.save(&temp_dir).expect("lưu config");
        let loaded = HubConfig::load_or_default(&temp_dir).expect("đọc config");
        assert_eq!(loaded, cfg);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&temp_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(temp_dir.join("config.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn creates_reuses_and_compares_control_token_privately() {
        let temp_dir = std::env::temp_dir().join(format!("codex-hub-tok-test-{}", Uuid::new_v4()));
        let t1 = load_or_create_control_token(&temp_dir).expect("t1");
        let t2 = load_or_create_control_token(&temp_dir).expect("t2");
        assert_eq!(t1.len(), 64);
        assert_eq!(t1, t2);
        assert!(constant_time_eq(t1.as_bytes(), t2.as_bytes()));
        assert!(!constant_time_eq(t1.as_bytes(), b"wrong-token"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(temp_dir.join(CONTROL_TOKEN_FILE_NAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn defaults_to_native_webview_browser_engine() {
        assert_eq!(BrowserEngineMode::default(), BrowserEngineMode::Webview);
        assert_eq!(
            HubConfig::default().browser_engine,
            BrowserEngineMode::Webview
        );
        let expected_webview = cfg!(any(target_os = "macos", target_os = "windows"));
        for provider in [
            crate::ProviderId::Gemini,
            crate::ProviderId::ChatGpt,
            crate::ProviderId::Claude,
            crate::ProviderId::DuckAi,
            crate::ProviderId::M365Copilot,
        ] {
            assert_eq!(
                BrowserEngineMode::Webview.uses_native_webview(provider),
                expected_webview
            );
            assert!(!BrowserEngineMode::Chrome.uses_native_webview(provider));
        }
        // Riêng AI Studio luôn thống nhất chạy Chrome CDP ở mọi chế độ.
        for mode in [
            BrowserEngineMode::Webview,
            BrowserEngineMode::Auto,
            BrowserEngineMode::Chrome,
        ] {
            assert!(!mode.uses_native_webview(crate::ProviderId::AiStudio));
        }
    }

    #[test]
    fn normalizes_appearance_values_and_roundtrips_optional_fields() {
        assert_eq!(normalize_theme_mode("sáng"), Some("light"));
        assert_eq!(normalize_theme_mode("TỐI"), Some("dark"));
        assert_eq!(normalize_theme_mode("hệ thống"), Some("system"));
        assert_eq!(normalize_theme_mode("invalid"), None);

        assert_eq!(normalize_accent_color("xanh đại dương"), Some("blue"));
        assert_eq!(normalize_accent_color("purple"), Some("indigo"));
        assert_eq!(normalize_accent_color("hồng"), Some("rose"));
        assert_eq!(normalize_accent_color("vàng"), Some("amber"));
        assert_eq!(normalize_accent_color("ChatGPT"), Some("graphite"));
        assert_eq!(normalize_accent_color("green"), Some("emerald"));
        assert_eq!(normalize_accent_color("cyan-neon"), None);

        assert_eq!(normalize_surface_preset("paper"), Some("warm"));
        assert_eq!(normalize_surface_preset("cool"), Some("slate"));
        assert_eq!(normalize_surface_preset("mặc định"), Some("default"));
        assert_eq!(normalize_surface_preset("unknown"), None);

        assert_eq!(normalize_font_preset("MONO"), Some("mono"));
        assert_eq!(normalize_font_preset("sans"), Some("sans"));
        assert_eq!(normalize_font_preset("system"), Some("system"));
        assert_eq!(normalize_font_preset("comic"), None);

        assert_eq!(normalize_font_scale("nhỏ"), Some("compact"));
        assert_eq!(normalize_font_scale("medium"), Some("default"));
        assert_eq!(normalize_font_scale("thoải mái"), Some("comfortable"));
        assert_eq!(normalize_font_scale("huge"), None);

        let temp_dir =
            std::env::temp_dir().join(format!("codex-hub-cfg-ui-test-{}", Uuid::new_v4()));
        let cfg = HubConfig {
            theme_mode: Some("dark".to_string()),
            accent_color: Some("blue".to_string()),
            surface_preset: Some("slate".to_string()),
            font_preset: Some("mono".to_string()),
            font_scale: Some("compact".to_string()),
            ..HubConfig::default()
        };
        cfg.save(&temp_dir).expect("save ui cfg");
        let loaded = HubConfig::load_or_default(&temp_dir).expect("load ui cfg");
        assert_eq!(loaded.theme_mode.as_deref(), Some("dark"));
        assert_eq!(loaded.accent_color.as_deref(), Some("blue"));
        assert_eq!(loaded.surface_preset.as_deref(), Some("slate"));
        assert_eq!(loaded.font_preset.as_deref(), Some("mono"));
        assert_eq!(loaded.font_scale.as_deref(), Some("compact"));

        // Tương thích ngược: JSON cũ không có 5 trường giao diện vẫn nạp ra None.
        let legacy_json = serde_json::to_string(&HubConfig::default()).expect("serialize");
        assert!(!legacy_json.contains("themeMode"));
        assert!(!legacy_json.contains("accentColor"));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn notification_config_roundtrips_and_defaults_on_legacy_json() {
        let legacy_raw = r#"{"version":1,"profile":"production","host":"127.0.0.1","port":17841,"defaultModel":"gemini/auto","lowResource":{"enabled":false,"maxTotalTabs":3,"maxIdleTabs":2,"minFreeRamMb":1024},"muteBrowserAudio":true,"stallTimeoutSec":180}"#;
        let parsed: HubConfig = serde_json::from_str(legacy_raw).expect("parse legacy config");
        assert_eq!(parsed.notifications, NotificationConfig::default());
        assert_eq!(
            parsed.notifications.completion_mode,
            NotificationCompletionMode::Unfocused
        );
        assert!(parsed.notifications.on_error_or_alert);
        assert!(parsed.notifications.on_cron_complete);
        assert!(parsed.notifications.unread_badge);
        assert_eq!(parsed.notifications.sound, NotificationSoundMode::Default);

        assert_eq!(
            NotificationCompletionMode::from_slug("chỉ khi không tập trung"),
            Some(NotificationCompletionMode::Unfocused)
        );
        assert_eq!(
            NotificationCompletionMode::from_slug("always"),
            Some(NotificationCompletionMode::Always)
        );
        assert_eq!(
            NotificationCompletionMode::from_slug("tắt"),
            Some(NotificationCompletionMode::Never)
        );
        assert_eq!(
            NotificationSoundMode::from_slug("im lặng"),
            Some(NotificationSoundMode::None)
        );
        assert_eq!(
            NotificationSoundMode::from_slug("default"),
            Some(NotificationSoundMode::Default)
        );
    }

    #[test]
    fn sanitizes_notification_preview_for_vietnamese_and_markdown() {
        let raw = "[[STEP]]\n- [ ] Bước 1\n[[/STEP]]\n## **Hoàn tất**\n\nĐã sửa [config.rs](file:///tmp/config.rs) với `NotificationConfig`.\n```rust\nlet x = 1;\n```\n> Mọi test đều đạt!";
        let cleaned = sanitize_notification_preview(raw, 120);
        assert_eq!(
            cleaned,
            "Hoàn tất Đã sửa config.rs với NotificationConfig. let x = 1; Mọi test đều đạt!"
        );
        let truncated = sanitize_notification_preview(
            "Xin chào bạn mình đã kiểm tra toàn bộ hệ thống thông báo trên máy macOS",
            32,
        );
        assert!(truncated.ends_with('…'));
        assert!(truncated.chars().count() <= 32);
    }
}
