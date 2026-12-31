//! Tauri v2 Control Center cho `codex-hub-rs` — chạy gateway, `TauriWebviewHost` & `ManagedChromeHost` in-process.
//! Khi đóng cửa sổ chính xuống System Tray, hủy cửa sổ WebView chính để giải phóng RAM WebKit helper
//! trong khi giữ nguyên Axum Gateway, `HybridDesktopHost` và `TelegramBridge` hoạt động 100%.

mod notifications;
mod webview_host;

use notifications::DesktopNotificationManager;

use adapter_ai_studio::AiStudioAdapter;
use adapter_chatgpt::ChatGptAdapter;
use adapter_claude::ClaudeAdapter;
use adapter_duck_ai::DuckAiAdapter;
use adapter_gemini::GeminiAdapter;
use adapter_m365::M365CopilotAdapter;
use hub_api::{serve_api_with_listener, ApiAppState, ApiServerConfig, HttpTurnCounter};
use hub_assistant::AssistantService;
use hub_browser_host::{
    export_profiles_bundle_with_options, parse_selected_profile_keys, BundleExportOptions,
    LimitStore, ManagedBrowserController, ManagedChromeHost, ManagedChromeHostConfig,
    PortableWebviewCookie, ProfileFailoverCoordinator, ProfileStore,
};
use hub_core::{
    atomic_write_private_file, ensure_private_dir, load_or_create_control_token, resolve_hub_home,
    BrowserWindowMode, HubConfig, ProviderId, SpeechTranscriptionProvider,
};
use hub_telegram::TelegramBridge;
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::watch;
use webview_host::{HybridDesktopHost, TauriWebviewHost};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayInfo {
    pub base_url: String,
    pub port: u16,
    pub hub_home: String,
    pub control_token: String,
    pub startup_error: Option<String>,
}

struct DesktopRuntimeState {
    info: GatewayInfo,
    startup_error: Arc<std::sync::Mutex<Option<String>>>,
    browser_host: Arc<dyn ManagedBrowserController>,
    telegram: Arc<TelegramBridge>,
    notifications: Arc<DesktopNotificationManager>,
    shutdown_tx: watch::Sender<bool>,
    quit_requested: Arc<AtomicBool>,
}

#[tauri::command]
fn get_notification_permission(app: tauri::AppHandle) -> String {
    notifications::check_permission(&app)
}

#[tauri::command]
fn request_notification_permission(app: tauri::AppHandle) -> String {
    notifications::ask_permission(&app)
}

#[tauri::command]
fn open_notification_system_settings() -> Result<(), String> {
    notifications::open_system_notification_settings()
}

#[tauri::command]
fn send_test_notification(
    app: tauri::AppHandle,
    state: State<'_, DesktopRuntimeState>,
) -> Result<(), String> {
    let cfg = state.notifications.config_snapshot();
    notifications::dispatch_os_notification(
        &app,
        "Codex Hub",
        "Thông báo thử nghiệm: bạn sẽ nhận được cảnh báo khi trả lời xong.",
        cfg.sound,
    )
}

#[tauri::command]
fn set_active_chat_context(
    app: tauri::AppHandle,
    state: State<'_, DesktopRuntimeState>,
    route: String,
    thread_id: Option<String>,
    focused: Option<bool>,
) -> Vec<String> {
    let unread = state
        .notifications
        .set_active_context(&route, thread_id, focused);
    notifications::sync_badge_and_emit(&app, &state.notifications, &unread);
    unread
}

#[tauri::command]
fn get_unread_threads(state: State<'_, DesktopRuntimeState>) -> Vec<String> {
    state.notifications.unread_snapshot()
}

#[tauri::command]
fn mark_thread_read(
    app: tauri::AppHandle,
    state: State<'_, DesktopRuntimeState>,
    thread_id: String,
) -> Vec<String> {
    let changed = state.notifications.mark_thread_read(&thread_id);
    let unread = state.notifications.unread_snapshot();
    if changed {
        notifications::sync_badge_and_emit(&app, &state.notifications, &unread);
    }
    unread
}

#[tauri::command]
fn mark_all_threads_read(
    app: tauri::AppHandle,
    state: State<'_, DesktopRuntimeState>,
) -> Vec<String> {
    let changed = state.notifications.mark_all_read();
    let unread = state.notifications.unread_snapshot();
    if changed {
        notifications::sync_badge_and_emit(&app, &state.notifications, &unread);
    }
    unread
}

#[tauri::command]
fn get_gateway_info(state: State<'_, DesktopRuntimeState>) -> GatewayInfo {
    let mut info = state.info.clone();
    info.startup_error = state.startup_error.lock().ok().and_then(|g| g.clone());
    info
}

#[tauri::command]
async fn pick_project_folder() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("osascript")
                .args([
                    "-e",
                    r#"POSIX path of (choose folder with prompt "Chọn thư mục Project")"#,
                ])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại Finder: {e}"))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let normalized = if raw.len() > 1 {
                    raw.trim_end_matches('/').to_string()
                } else {
                    raw
                };
                if normalized.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(normalized));
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("canceled") {
                return Ok(None);
            }
            Err(format!("Không thể chọn thư mục: {}", stderr.trim()))
        }
        #[cfg(target_os = "windows")]
        {
            let script = concat!(
                "Add-Type -AssemblyName System.Windows.Forms; ",
                "$d = New-Object System.Windows.Forms.FolderBrowserDialog; ",
                "$d.Description = 'Chọn thư mục Project'; ",
                "if ($d.ShowDialog() -eq 'OK') { Write-Output $d.SelectedPath }"
            );
            let output = hub_core::silent_command("powershell")
                .args(["-NoProfile", "-STA", "-Command", script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại chọn thư mục: {e}"))?;
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return Ok((!path.is_empty()).then_some(path));
            }
            Ok(None)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let try_zenity = std::process::Command::new("zenity")
                .args([
                    "--file-selection",
                    "--directory",
                    "--title=Chọn thư mục Project",
                ])
                .output();
            if let Ok(output) = try_zenity {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then_some(path));
                }
                if output.status.code() == Some(1) {
                    return Ok(None);
                }
            }
            let try_kdialog = std::process::Command::new("kdialog")
                .args([
                    "--getexistingdirectory",
                    ".",
                    "--title",
                    "Chọn thư mục Project",
                ])
                .output();
            if let Ok(output) = try_kdialog {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then_some(path));
                }
                return Ok(None);
            }
            Err("Không tìm thấy hộp thoại chọn thư mục hệ thống (zenity/kdialog).".to_string())
        }
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ chọn thư mục: {e}"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopExportProfilesResult {
    pub canceled: bool,
    pub saved_path: Option<String>,
    pub profile_count: usize,
    pub file_count: usize,
    pub webview_cookie_count: usize,
    pub byte_len: usize,
}

const DEFAULT_BUNDLE_EXPORT_NAME: &str = "codex-hub-backup.codexprofiles";
const BUNDLE_EXTENSION: &str = ".codexprofiles";

fn sanitize_bundle_default_filename(raw: Option<&str>) -> String {
    let filtered: String = raw
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let trimmed = filtered.trim_start_matches('.').trim();
    if trimmed.is_empty() {
        return DEFAULT_BUNDLE_EXPORT_NAME.to_string();
    }
    if trimmed.to_ascii_lowercase().ends_with(BUNDLE_EXTENSION) {
        trimmed.to_string()
    } else {
        format!("{trimmed}{BUNDLE_EXTENSION}")
    }
}

fn ensure_bundle_extension(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.to_ascii_lowercase().ends_with(BUNDLE_EXTENSION) {
        path.to_path_buf()
    } else {
        PathBuf::from(format!("{raw}{BUNDLE_EXTENSION}"))
    }
}

async fn pick_save_bundle_path(default_name: &str) -> Result<Option<PathBuf>, String> {
    let safe_name = sanitize_bundle_default_filename(Some(default_name));
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            let script = format!(
                r#"POSIX path of (choose file name with prompt "Chọn nơi lưu bản sao lưu .codexprofiles" default name "{safe_name}")"#
            );
            let output = std::process::Command::new("osascript")
                .args(["-e", &script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại lưu Finder: {e}"))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if raw.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(ensure_bundle_extension(Path::new(&raw))));
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("canceled") {
                return Ok(None);
            }
            Err(format!("Không thể chọn nơi lưu tệp: {}", stderr.trim()))
        }
        #[cfg(target_os = "windows")]
        {
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.SaveFileDialog; \
                 $d.Title = 'Chọn nơi lưu bản sao lưu .codexprofiles'; \
                 $d.Filter = 'Codex Hub Profiles (*.codexprofiles)|*.codexprofiles|All files (*.*)|*.*'; \
                 $d.DefaultExt = 'codexprofiles'; \
                 $d.AddExtension = $true; \
                 $d.FileName = '{safe_name}'; \
                 if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}"
            );
            let output = hub_core::silent_command("powershell")
                .args(["-NoProfile", "-STA", "-Command", &script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại lưu tệp: {e}"))?;
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return Ok((!path.is_empty()).then(|| ensure_bundle_extension(Path::new(&path))));
            }
            Ok(None)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let try_zenity = std::process::Command::new("zenity")
                .args([
                    "--file-selection",
                    "--save",
                    "--confirm-overwrite",
                    "--title=Chọn nơi lưu bản sao lưu .codexprofiles",
                    &format!("--filename={safe_name}"),
                ])
                .output();
            if let Ok(output) = try_zenity {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then(|| ensure_bundle_extension(Path::new(&path))));
                }
                if output.status.code() == Some(1) {
                    return Ok(None);
                }
            }
            let try_kdialog = std::process::Command::new("kdialog")
                .args([
                    "--getsavefilename",
                    &safe_name,
                    "*.codexprofiles|Codex Hub Profiles",
                    "--title",
                    "Chọn nơi lưu bản sao lưu .codexprofiles",
                ])
                .output();
            if let Ok(output) = try_kdialog {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then(|| ensure_bundle_extension(Path::new(&path))));
                }
                return Ok(None);
            }
            Err("Không tìm thấy hộp thoại lưu tệp hệ thống (zenity/kdialog).".to_string())
        }
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ chọn nơi lưu tệp: {e}"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSaveFileResult {
    pub canceled: bool,
    pub saved_path: Option<String>,
    pub byte_len: usize,
}

fn decode_percent_utf8(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn sanitize_generic_filename(raw: Option<&str>) -> String {
    let base = raw
        .unwrap_or("")
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let filtered: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = filtered
        .trim_matches([' ', '.'])
        .chars()
        .take(140)
        .collect::<String>();
    if trimmed.is_empty() {
        "image.png".to_string()
    } else {
        trimmed
    }
}

fn extract_file_extension(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?.trim();
    if ext.is_empty() || ext.len() > 10 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn ensure_extension_if_missing(path: &Path, default_ext: Option<&str>) -> PathBuf {
    if path.extension().is_some_and(|e| !e.is_empty()) {
        return path.to_path_buf();
    }
    let Some(ext) = default_ext.map(str::trim).filter(|s| !s.is_empty()) else {
        return path.to_path_buf();
    };
    PathBuf::from(format!("{}.{ext}", path.to_string_lossy()))
}

#[cfg(target_os = "macos")]
fn escape_applescript_string(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "windows")]
fn escape_powershell_single_quoted(raw: &str) -> String {
    raw.replace('\'', "''")
}

async fn pick_save_generic_file_path(
    default_name: &str,
    prompt: &str,
) -> Result<Option<PathBuf>, String> {
    let safe_name = sanitize_generic_filename(Some(default_name));
    let default_ext = extract_file_extension(&safe_name);
    let safe_prompt = if prompt.trim().is_empty() {
        "Chọn nơi lưu tệp".to_string()
    } else {
        prompt.trim().chars().take(120).collect()
    };
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            let script = format!(
                r#"POSIX path of (choose file name with prompt "{}" default name "{}")"#,
                escape_applescript_string(&safe_prompt),
                escape_applescript_string(&safe_name)
            );
            let output = std::process::Command::new("osascript")
                .args(["-e", &script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại lưu Finder: {e}"))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if raw.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(ensure_extension_if_missing(
                    Path::new(&raw),
                    default_ext.as_deref(),
                )));
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("canceled") {
                return Ok(None);
            }
            Err(format!("Không thể chọn nơi lưu tệp: {}", stderr.trim()))
        }
        #[cfg(target_os = "windows")]
        {
            let ext_filter = match default_ext.as_deref() {
                Some("png") => "PNG Image (*.png)|*.png|All files (*.*)|*.*",
                Some("jpg") | Some("jpeg") => "JPEG Image (*.jpg;*.jpeg)|*.jpg;*.jpeg|All files (*.*)|*.*",
                Some("webp") => "WebP Image (*.webp)|*.webp|All files (*.*)|*.*",
                Some("svg") => "SVG Image (*.svg)|*.svg|All files (*.*)|*.*",
                _ => "Images (*.png;*.jpg;*.jpeg;*.webp;*.gif;*.svg)|*.png;*.jpg;*.jpeg;*.webp;*.gif;*.svg|All files (*.*)|*.*",
            };
            let ext_ps = default_ext
                .as_deref()
                .map(|e| {
                    format!(
                        "$d.DefaultExt = '{}'; $d.AddExtension = $true; ",
                        escape_powershell_single_quoted(e)
                    )
                })
                .unwrap_or_default();
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.SaveFileDialog; \
                 $d.Title = '{}'; \
                 $d.Filter = '{}'; \
                 {} \
                 $d.FileName = '{}'; \
                 if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
                escape_powershell_single_quoted(&safe_prompt),
                escape_powershell_single_quoted(ext_filter),
                ext_ps,
                escape_powershell_single_quoted(&safe_name)
            );
            let output = hub_core::silent_command("powershell")
                .args(["-NoProfile", "-STA", "-Command", &script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại lưu tệp: {e}"))?;
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return Ok((!path.is_empty()).then(|| {
                    ensure_extension_if_missing(Path::new(&path), default_ext.as_deref())
                }));
            }
            Ok(None)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let try_zenity = std::process::Command::new("zenity")
                .args([
                    "--file-selection",
                    "--save",
                    "--confirm-overwrite",
                    &format!("--title={safe_prompt}"),
                    &format!("--filename={safe_name}"),
                ])
                .output();
            if let Ok(output) = try_zenity {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then(|| {
                        ensure_extension_if_missing(Path::new(&path), default_ext.as_deref())
                    }));
                }
                if output.status.code() == Some(1) {
                    return Ok(None);
                }
            }
            let try_kdialog = std::process::Command::new("kdialog")
                .args([
                    "--getsavefilename",
                    &safe_name,
                    "*|All files",
                    "--title",
                    &safe_prompt,
                ])
                .output();
            if let Ok(output) = try_kdialog {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then(|| {
                        ensure_extension_if_missing(Path::new(&path), default_ext.as_deref())
                    }));
                }
                return Ok(None);
            }
            Err("Không tìm thấy hộp thoại lưu tệp hệ thống (zenity/kdialog).".to_string())
        }
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ chọn nơi lưu tệp: {e}"))?
}

fn write_file_atomic_standard(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    if let Err(err) = std::fs::write(&tmp_path, bytes) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
async fn save_binary_file_with_dialog(
    request: tauri::ipc::Request<'_>,
) -> Result<DesktopSaveFileResult, String> {
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(data) => data.clone(),
        tauri::ipc::InvokeBody::Json(_) => {
            return Err("Yêu cầu lưu tệp phải truyền dữ liệu nhị phân (Raw bytes).".to_string());
        }
    };
    let raw_filename = request
        .headers()
        .get("x-save-filename")
        .and_then(|v| v.to_str().ok())
        .map(decode_percent_utf8);
    let raw_prompt = request
        .headers()
        .get("x-save-prompt")
        .and_then(|v| v.to_str().ok())
        .map(decode_percent_utf8)
        .unwrap_or_else(|| "Chọn nơi lưu tệp".to_string());
    let filename = sanitize_generic_filename(raw_filename.as_deref());

    let Some(output_path) = pick_save_generic_file_path(&filename, &raw_prompt).await? else {
        return Ok(DesktopSaveFileResult {
            canceled: true,
            saved_path: None,
            byte_len: 0,
        });
    };

    let byte_len = bytes.len();
    let path_for_write = output_path.clone();
    tokio::task::spawn_blocking(move || {
        write_file_atomic_standard(&path_for_write, &bytes)
            .map_err(|e| format!("Không thể ghi tệp đã chọn: {e}"))
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ ghi tệp: {e}"))??;

    Ok(DesktopSaveFileResult {
        canceled: false,
        saved_path: Some(output_path.to_string_lossy().to_string()),
        byte_len,
    })
}

#[tauri::command]
async fn export_profiles_with_save_dialog(
    state: State<'_, DesktopRuntimeState>,
    password: String,
    include_chrome_user_data: Option<bool>,
    default_filename: Option<String>,
    selected_profiles: Option<Vec<String>>,
) -> Result<DesktopExportProfilesResult, String> {
    if password.trim().len() < 4 {
        return Err("Mật khẩu mã hóa `.codexprofiles` phải có ít nhất 4 ký tự.".to_string());
    }
    let parsed_selected = match selected_profiles.as_deref() {
        Some(raw) => Some(parse_selected_profile_keys(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    let default_name = sanitize_bundle_default_filename(default_filename.as_deref());
    let Some(output_path) = pick_save_bundle_path(&default_name).await? else {
        return Ok(DesktopExportProfilesResult {
            canceled: true,
            saved_path: None,
            profile_count: 0,
            file_count: 0,
            webview_cookie_count: 0,
            byte_len: 0,
        });
    };

    let hub_home = PathBuf::from(&state.info.hub_home);
    let mut webview_cookies: HashMap<(ProviderId, String), Vec<PortableWebviewCookie>> =
        HashMap::new();
    let store = ProfileStore::new(&hub_home);
    if let Ok(mut profiles) = store.list_profiles(None) {
        if let Some(ref selected) = parsed_selected {
            profiles.retain(|p| {
                selected
                    .iter()
                    .any(|(sp, sid)| *sp == p.provider && sid.eq_ignore_ascii_case(&p.id))
            });
        }
        for p in profiles {
            match state
                .browser_host
                .export_profile_webview_cookies(p.provider, &p.id)
                .await
            {
                Ok(cookies) if !cookies.is_empty() => {
                    webview_cookies.insert((p.provider, p.id), cookies);
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!(
                        "[codex-hub-desktop] Bỏ qua cookie WebView khi export {}/{}: {err}",
                        p.provider.as_slug(),
                        p.id
                    );
                }
            }
        }
    }

    let options = BundleExportOptions {
        include_chrome_user_data: include_chrome_user_data.unwrap_or(true),
        selected_profiles: parsed_selected,
    };
    let path_for_write = output_path.clone();
    let (profile_count, file_count, webview_cookie_count, byte_len) =
        tokio::task::spawn_blocking(move || -> Result<(usize, usize, usize, usize), String> {
            let res = export_profiles_bundle_with_options(
                &hub_home,
                None,
                None,
                &password,
                &webview_cookies,
                options,
            )
            .map_err(|e| e.to_string())?;
            atomic_write_private_file(&path_for_write, &res.encrypted_bytes)
                .map_err(|e| format!("Không thể ghi tệp sao lưu: {e}"))?;
            Ok((
                res.profile_count,
                res.file_count,
                res.webview_cookie_count,
                res.encrypted_bytes.len(),
            ))
        })
        .await
        .map_err(|e| format!("Lỗi tác vụ nén & lưu profile: {e}"))??;

    Ok(DesktopExportProfilesResult {
        canceled: false,
        saved_path: Some(output_path.to_string_lossy().to_string()),
        profile_count,
        file_count,
        webview_cookie_count,
        byte_len,
    })
}

fn configure_main_window_chrome(win: &tauri::WebviewWindow) {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win.set_decorations(false);
        let _ = win.set_shadow(true);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = win.with_webview(|platform_wv| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            };
            use webview2_com::PermissionRequestedEventHandler;
            if let Ok(core) = platform_wv.controller().CoreWebView2() {
                let mut token: i64 = 0;
                let handler = PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND_MICROPHONE;
                        if args.PermissionKind(&mut kind).is_ok()
                            && kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                        {
                            let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW);
                        }
                    }
                    Ok(())
                }));
                let _ = core.add_PermissionRequested(&handler, &mut token);
            }
        });
    }
    #[cfg(target_os = "macos")]
    let _ = win;
}

fn sync_main_window_focus_listener(app_handle: &tauri::AppHandle, win: &tauri::WebviewWindow) {
    let handle = app_handle.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(focused) = event {
            if let Some(st) = handle.try_state::<DesktopRuntimeState>() {
                let (changed, unread) = st.notifications.set_window_focused(*focused);
                if changed || *focused {
                    notifications::sync_badge_and_emit(&handle, &st.notifications, &unread);
                }
            }
        }
    });
}

fn open_or_recreate_main_window(app_handle: &tauri::AppHandle) {
    if let Some(win) = app_handle.get_webview_window("main") {
        configure_main_window_chrome(&win);
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
            let unread = st.notifications.unread_snapshot();
            notifications::sync_badge_and_emit(app_handle, &st.notifications, &unread);
        }
        return;
    }
    let built = match app_handle.config().app.windows.first() {
        Some(cfg) => WebviewWindowBuilder::from_config(app_handle, cfg).and_then(|b| b.build()),
        None => {
            let builder =
                WebviewWindowBuilder::new(app_handle, "main", WebviewUrl::App("index.html".into()))
                    .title("Codex Hub")
                    .inner_size(1240.0, 820.0)
                    .min_inner_size(960.0, 640.0);
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.decorations(false).shadow(true);
            builder.build()
        }
    };
    if let Ok(win) = built {
        configure_main_window_chrome(&win);
        sync_main_window_focus_listener(app_handle, &win);
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
            let unread = st.notifications.unread_snapshot();
            notifications::sync_badge_and_emit(app_handle, &st.notifications, &unread);
        }
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let app_handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                open_or_recreate_main_window(&app_handle);
            });
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            get_gateway_info,
            pick_project_folder,
            export_profiles_with_save_dialog,
            save_binary_file_with_dialog,
            get_notification_permission,
            request_notification_permission,
            open_notification_system_settings,
            send_test_notification,
            set_active_chat_context,
            get_unread_threads,
            mark_thread_read,
            mark_all_threads_read
        ])
        .setup(move |app| {
            // Khởi tạo runtime sau khi single-instance plugin xác nhận đây là tiến trình duy nhất,
            // tránh instance thứ 2 chạm vào ~/.codex-hub, SQLite hoặc sync skills trước khi thoát.
            let hub_home = resolve_hub_home();
            let _ = ensure_private_dir(&hub_home);
            let config = HubConfig::load_or_default(&hub_home).unwrap_or_default();
            let control_token = load_or_create_control_token(&hub_home).unwrap_or_default();
            let api_cfg = ApiServerConfig {
                host: config.host.clone(),
                port: config.port,
            };

            let webview_host = Arc::new(TauriWebviewHost::new(
                &hub_home,
                config.low_resource.clone(),
            ));
            let chrome_host = Arc::new(ManagedChromeHost::new(ManagedChromeHostConfig::new(
                &hub_home,
                config.clone(),
            )));
            let hybrid_host = Arc::new(HybridDesktopHost::new(
                webview_host.clone(),
                chrome_host.clone(),
                config.browser_engine,
            ));
            let controller: Arc<dyn ManagedBrowserController> = hybrid_host.clone();
            let initial_engine_mode = config.browser_engine;

            let profiles = ProfileStore::new(&hub_home);
            if !config.show_browser_during_turns {
                let _ = profiles.clear_all_prefer_headed();
            }
            let limits = LimitStore::new(&hub_home);
            let failover =
                ProfileFailoverCoordinator::with_hub_home(&hub_home, profiles, limits.clone());
            let engine = Arc::new(WebTurnEngine::new(
                hybrid_host.clone(),
                failover,
                limits,
                ModelCatalogStore::new(&hub_home),
                TelemetryStore::new(&hub_home),
                TurnEngineConfig {
                    window_mode: if config.show_browser_during_turns {
                        BrowserWindowMode::Headed
                    } else {
                        BrowserWindowMode::HeadlessNew
                    },
                    max_concurrent_turns_per_profile: config
                        .max_concurrent_turns_per_profile
                        .clamp(1, 4),
                    fresh_conversation_per_turn: config.experimental_fresh_conversation_per_turn,
                    use_saved_chats: config.use_saved_chats,
                    ..TurnEngineConfig::default()
                },
            ));
            let gemini = Arc::new(GeminiAdapter::new());
            engine.register_text_provider(gemini.clone());
            engine.register_model_discovery(ProviderId::Gemini, gemini.clone());
            engine.register_usage_limit(ProviderId::Gemini, gemini.clone());
            engine.register_image_provider(ProviderId::Gemini, gemini);

            let chatgpt = Arc::new(ChatGptAdapter::new());
            engine.register_text_provider(chatgpt.clone());
            engine.register_model_discovery(ProviderId::ChatGpt, chatgpt.clone());
            engine.register_usage_limit(ProviderId::ChatGpt, chatgpt);

            let claude = Arc::new(ClaudeAdapter::new());
            engine.register_text_provider(claude.clone());
            engine.register_model_discovery(ProviderId::Claude, claude.clone());
            engine.register_usage_limit(ProviderId::Claude, claude);

            let ai_studio = Arc::new(AiStudioAdapter::new());
            engine.register_text_provider(ai_studio.clone());
            engine.register_model_discovery(ProviderId::AiStudio, ai_studio.clone());
            engine.register_speech_provider(ProviderId::AiStudio, ai_studio);

            let duck_ai = Arc::new(DuckAiAdapter::new());
            engine.register_text_provider(duck_ai.clone());
            engine.register_model_discovery(ProviderId::DuckAi, duck_ai);

            let m365 = Arc::new(M365CopilotAdapter::new());
            engine.register_text_provider(m365.clone());
            engine.register_model_discovery(ProviderId::M365Copilot, m365);

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let info = GatewayInfo {
                base_url: format!("http://{}:{}", api_cfg.host, api_cfg.port),
                port: api_cfg.port,
                hub_home: hub_home.display().to_string(),
                control_token: control_token.clone(),
                startup_error: None,
            };
            let startup_error = Arc::new(std::sync::Mutex::new(None::<String>));

            let assistant = Arc::new(AssistantService::new(&hub_home, engine.clone()));
            if let Err(err) = assistant.skills().sync_builtin_skills(false) {
                eprintln!("Cảnh báo: không đồng bộ được built-in skills: {err}");
            }
            let stt = Arc::new(hub_stt::TinyAsrProvider::new(&hub_home, config.stt.clone()));
            stt.update_low_resource(config.low_resource.enabled);
            assistant.set_stt_provider(Some(stt.clone()));
            let tts: Arc<dyn hub_core::LocalTtsProvider> =
                Arc::new(hub_tts::VieNeuTtsProvider::new(&hub_home, config.tts.clone()));
            tts.update_config(config.tts.clone(), config.low_resource.enabled);
            assistant.set_tts_provider(Some(tts.clone()));
            let telegram = Arc::new(TelegramBridge::new(&hub_home, assistant.clone()));

            let app_state = ApiAppState {
                hub_home: hub_home.clone(),
                engine,
                assistant,
                telegram: telegram.clone(),
                stt: stt.clone(),
                tts: Some(tts.clone()),
                chrome_host: Some(controller.clone()),
                shutdown_tx: Some(shutdown_tx.clone()),
                control_token,
                http_turns: Arc::new(HttpTurnCounter::default()),
                started_at: std::time::Instant::now(),
            };

            let notifications_mgr = Arc::new(DesktopNotificationManager::new(
                config.notifications.clone(),
            ));
            let quit_requested = Arc::new(AtomicBool::new(false));
            let server_shutdown_tx = shutdown_tx.clone();
            let runtime_state = DesktopRuntimeState {
                info,
                startup_error: startup_error.clone(),
                browser_host: controller.clone(),
                telegram: telegram.clone(),
                notifications: notifications_mgr.clone(),
                shutdown_tx,
                quit_requested: quit_requested.clone(),
            };
            app.manage(runtime_state);

            let server_host = controller;
            let server_wv = webview_host;
            let server_chrome = chrome_host;
            let server_tg = telegram;
            let server_noti = notifications_mgr;
            let server_quit = quit_requested;
            let server_err = startup_error;

            // Gắn AppHandle vào TauriWebviewHost trước khi mở HTTP listener để mọi request dùng được ngay.
            server_wv.attach_app_handle(app.handle().clone());
            if let Some(main_win) = app.get_webview_window("main") {
                configure_main_window_chrome(&main_win);
                sync_main_window_focus_listener(app.handle(), &main_win);
            }

            let handle_for_exit = app.handle().clone();
            let quit_for_exit = server_quit.clone();
            let err_store = server_err.clone();
            std::thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Runtime::new() else {
                    return;
                };
                let handle_for_emit = handle_for_exit.clone();
                let rx_check = shutdown_rx.clone();
                let mut reaper_shutdown = shutdown_rx.clone();
                let host = api_cfg.host.clone();
                let port = api_cfg.port;
                rt.block_on(async move {
                    let ctrl_c_tx = server_shutdown_tx;
                    tokio::spawn(async move {
                        if tokio::signal::ctrl_c().await.is_ok() {
                            let _ = ctrl_c_tx.send(true);
                        }
                    });
                    let bind_addr = format!("{host}:{port}");
                    let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
                        Ok(l) => l,
                        Err(err) => {
                            let lower = err.to_string().to_ascii_lowercase();
                            let msg = if lower.contains("address already in use")
                                || lower.contains("in use")
                                || lower.contains("eaddrinuse")
                            {
                                format!(
                                    "Cổng {port} đang bị tiến trình khác chiếm (ví dụ bản Electron cũ hoặc một phiên Codex Hub khác). Hãy tắt tiến trình đang dùng cổng {port} hoặc đổi cổng trong ~/.codex-hub/config.json."
                                )
                            } else {
                                format!("Không khởi chạy được Gateway cục bộ trên {bind_addr}: {err}")
                            };
                            eprintln!("[codex-hub-desktop] {msg}");
                            if let Ok(mut guard) = err_store.lock() {
                                *guard = Some(msg.clone());
                            }
                            let _ = handle_for_emit.emit("gateway-startup-error", msg);
                            server_host.shutdown().await;
                            return;
                        }
                    };

                    let _ = app_state.engine.catalog().sync_codex_catalog_file();
                    let _ = hub_codex_integration::sync_codex_model_catalog_config(
                        &app_state.hub_home,
                        None,
                        &format!("http://{host}:{port}/v1"),
                    );

                    // Dọn nền các tiến trình Chrome mồ côi của những provider đang chạy Native WebView.
                    let startup_chrome = server_chrome.clone();
                    tokio::spawn(async move {
                        startup_chrome
                            .cleanup_chrome_for_engine(initial_engine_mode)
                            .await;
                    });

                    // Thu hồi định kỳ các tab Native WebView ẩn và tiến trình Chrome nhàn rỗi quá TTL.
                    let reaper_wv = server_wv.clone();
                    let reaper_chrome = server_chrome.clone();
                    let reaper_stt = app_state.stt.clone();
                    let reaper_tts = app_state.tts.clone();
                    tokio::spawn(async move {
                        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
                        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                        ticker.tick().await;
                        loop {
                            tokio::select! {
                                _ = ticker.tick() => {
                                    let _ = reaper_wv.reap_idle_surfaces().await;
                                    let _ = reaper_chrome.reap_idle_processes().await;
                                    let _ = reaper_stt.evict_idle_models().await;
                                    if let Some(tts_ref) = &reaper_tts {
                                        let _ = tts_ref.evict_idle().await;
                                    }
                                }
                                res = reaper_shutdown.changed() => {
                                    if res.is_err() || *reaper_shutdown.borrow() {
                                        break;
                                    }
                                }
                            }
                        }
                    });

                    let scheduler_asst = app_state.assistant.clone();
                    scheduler_asst.set_delivery_sink(Some(server_tg.clone()));
                    scheduler_asst.start_scheduler(Some(server_tg.clone()));
                    notifications::spawn_notification_listener(
                        handle_for_emit.clone(),
                        scheduler_asst.clone(),
                        server_noti,
                        shutdown_rx.clone(),
                    );
                    if let Ok(tg_cfg) = server_tg.get_config() {
                        if tg_cfg.enabled && !tg_cfg.bot_token.trim().is_empty() {
                            if let Err(err) = server_tg.start() {
                                eprintln!("[codex-hub-desktop] Không khởi chạy được TelegramBridge: {err}");
                            }
                        }
                    }
                    let shutdown_tts = app_state.tts.clone();
                    if let Err(err) =
                        serve_api_with_listener(listener, app_state, shutdown_rx).await
                    {
                        let msg = format!(
                            "Gateway cục bộ trên {bind_addr} gặp lỗi runtime: {err}"
                        );
                        eprintln!("[codex-hub-desktop] {msg}");
                        if let Ok(mut guard) = err_store.lock() {
                            *guard = Some(msg.clone());
                        }
                        let _ = handle_for_emit.emit("gateway-startup-error", msg);
                    }
                    scheduler_asst.stop_scheduler();
                    server_tg.stop();
                    if let Some(tts_ref) = shutdown_tts {
                        tts_ref.shutdown().await;
                    }
                    server_host.shutdown().await;
                });
                if *rx_check.borrow() {
                    quit_for_exit.store(true, Ordering::Release);
                    handle_for_exit.exit(0);
                }
            });

            let open_item = MenuItem::with_id(app, "open", "Mở Codex Hub", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Thoát an toàn", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("Codex Hub — Running")
                .on_menu_event(|app_handle, event| match event.id().as_ref() {
                    "open" => open_or_recreate_main_window(app_handle),
                    "quit" => {
                        if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                            st.quit_requested.store(true, Ordering::Release);
                            st.telegram.stop();
                            let _ = st.shutdown_tx.send(true);
                            let bh = st.browser_host.clone();
                            let _ =
                                tokio::runtime::Runtime::new().map(|rt| rt.block_on(bh.shutdown()));
                        }
                        app_handle.exit(0);
                    }
                    _ => {}
                });
            #[cfg(not(target_os = "macos"))]
            {
                tray = tray
                    .show_menu_on_left_click(false)
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            open_or_recreate_main_window(tray.app_handle());
                        }
                    });
            }
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            let _ = tray.build(app)?;
            Ok(())
        })
        // Không prevent_close ở WindowEvent để WKWebView cửa sổ chính tự destroy, giải phóng RAM WebKit helpers.
        .build(tauri::generate_context!());

    if let Ok(built) = app {
        built.run(|app_handle, event| match event {
            tauri::RunEvent::ExitRequested { api, .. } => {
                let should_quit = app_handle
                    .try_state::<DesktopRuntimeState>()
                    .map(|st| st.quit_requested.load(Ordering::Acquire))
                    .unwrap_or(true);
                if !should_quit {
                    api.prevent_exit();
                } else if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                    st.telegram.stop();
                    let _ = st.shutdown_tx.send(true);
                    let bh = st.browser_host.clone();
                    let _ = tokio::runtime::Runtime::new().map(|rt| rt.block_on(bh.shutdown()));
                }
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                open_or_recreate_main_window(app_handle);
            }
            _ => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_bundle_filename_and_ensures_extension() {
        assert_eq!(
            sanitize_bundle_default_filename(None),
            "codex-hub-backup.codexprofiles"
        );
        assert_eq!(
            sanitize_bundle_default_filename(Some("  ../my backup\"2026  ")),
            "mybackup2026.codexprofiles"
        );
        assert_eq!(
            sanitize_bundle_default_filename(Some("codex-hub-backup-2026-12-25.codexprofiles")),
            "codex-hub-backup-2026-12-25.codexprofiles"
        );
        assert_eq!(
            ensure_bundle_extension(Path::new("/tmp/my-backup")),
            PathBuf::from("/tmp/my-backup.codexprofiles")
        );
        assert_eq!(
            ensure_bundle_extension(Path::new("/tmp/my-backup.CODEXPROFILES")),
            PathBuf::from("/tmp/my-backup.CODEXPROFILES")
        );
    }

    #[test]
    fn decodes_sanitizes_and_preserves_generic_save_filenames() {
        assert_eq!(
            decode_percent_utf8("Ch%E1%BB%8Dn%20n%C6%A1i%20l%C6%B0u%20%E1%BA%A3nh"),
            "Chọn nơi lưu ảnh"
        );
        assert_eq!(sanitize_generic_filename(None), "image.png");
        assert_eq!(
            sanitize_generic_filename(Some("../dir/ảnh:2026*.png")),
            "ảnh_2026_.png"
        );
        assert_eq!(
            extract_file_extension("future_2100.PNG"),
            Some("png".to_string())
        );
        assert_eq!(
            ensure_extension_if_missing(Path::new("/tmp/output"), Some("png")),
            PathBuf::from("/tmp/output.png")
        );
        assert_eq!(
            ensure_extension_if_missing(Path::new("/tmp/output.webp"), Some("png")),
            PathBuf::from("/tmp/output.webp")
        );
    }
}
