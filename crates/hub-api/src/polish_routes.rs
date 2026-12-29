//! Các route Chặng 9 (`v1.3`): mở file trace an toàn, gia hạn nhắc phiên 48h,
//! trạng thái UI/Sidebar/Onboarding/`autoStart`, và kiểm tra cập nhật GitHub Releases.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_assistant::AssistantRealtimeEvent;
use hub_browser_host::ProfileStore;
use hub_core::{
    apply_autostart, normalize_accent_color, normalize_font_preset, normalize_font_scale,
    normalize_surface_preset, normalize_theme_mode, parse_github_release_json, HubConfig, HubError,
    ProviderId, ServiceOptions, UpdateCheckResult, UpdaterSettings,
};
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "windows"))]
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use utoipa::ToSchema;

pub const ROUTE_ADMIN_DIAG_OPEN_TRACE: &str = "/admin/diagnostics/{entry_id}/open-trace";
pub const ROUTE_ADMIN_PROFILE_REFRESH_REMINDER: &str =
    "/admin/profiles/{provider}/{profile_id}/refresh-reminder";
pub const ROUTE_ADMIN_UI_STATE: &str = "/admin/ui-state";
pub const ROUTE_ADMIN_UPDATER_SETTINGS: &str = "/admin/updater/settings";
pub const ROUTE_ADMIN_UPDATER_CHECK: &str = "/admin/updater/check";
pub const ROUTE_ADMIN_UPDATER_IGNORE: &str = "/admin/updater/ignore";
pub const ROUTE_ADMIN_OPEN_URL: &str = "/admin/open-url";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenExternalUrlRequest {
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UiStateDto {
    pub language: String,
    pub onboarding_completed: bool,
    pub sidebar_open: bool,
    pub sidebar_width: u16,
    pub auto_start: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_scale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterSettingsDto {
    pub channel: String,
    pub auto_check: bool,
    pub ignored_version: Option<String>,
    pub repo: String,
    pub signing_key_configured: bool,
}

impl From<UpdaterSettings> for UpdaterSettingsDto {
    fn from(s: UpdaterSettings) -> Self {
        Self {
            channel: s.channel,
            auto_check: s.auto_check,
            ignored_version: s.ignored_version,
            repo: s.repo,
            signing_key_configured: s.signing_key_configured,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResultDto {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub ignored: bool,
    pub channel: String,
    pub repo: String,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub checked_at_ms: u64,
    pub signing_key_configured: bool,
    pub status_message: String,
}

impl From<UpdateCheckResult> for UpdateCheckResultDto {
    fn from(r: UpdateCheckResult) -> Self {
        Self {
            current_version: r.current_version,
            latest_version: r.latest_version,
            update_available: r.update_available,
            ignored: r.ignored,
            channel: r.channel,
            repo: r.repo,
            release_url: r.release_url,
            release_notes: r.release_notes,
            checked_at_ms: r.checked_at_ms,
            signing_key_configured: r.signing_key_configured,
            status_message: r.status_message,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreUpdateRequest {
    pub version: Option<String>,
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn updater_settings_from_cfg(cfg: &HubConfig) -> UpdaterSettings {
    UpdaterSettings {
        channel: if cfg.updater_channel.eq_ignore_ascii_case("beta") {
            "beta".to_string()
        } else {
            "stable".to_string()
        },
        auto_check: cfg.updater_auto_check,
        ignored_version: cfg.updater_ignored_version.clone(),
        repo: {
            let trimmed = cfg.updater_repo.trim();
            if trimmed.is_empty() || trimmed == "huytv/codex-hub-rs" {
                "huytvdev22/codex-hub-rs".to_string()
            } else {
                trimmed.to_string()
            }
        },
        signing_key_configured: true,
    }
}

pub(crate) fn open_path_with_os(path: &std::path::Path) -> Result<(), HubError> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = hub_core::silent_command("cmd");
        c.args(["/C", "start", ""]).arg(path);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.spawn()
        .map_err(|e| HubError::Internal(format!("Không thể mở file bằng ứng dụng OS: {e}")))?;
    Ok(())
}

#[utoipa::path(
    post,
    path = "/admin/diagnostics/{entry_id}/open-trace",
    security(("BearerAuth" = [])),
    params(("entry_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_open_diagnostic_trace(
    State(state): State<ApiAppState>,
    Path(entry_id): Path<String>,
) -> Response {
    let safe_path = match state.engine.telemetry().resolve_safe_trace_path(&entry_id) {
        Ok(p) => p,
        Err(err) => return err_resp(&err),
    };
    match open_path_with_os(&safe_path) {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã mở file trace: {}", safe_path.display()),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/{provider}/{profile_id}/refresh-reminder",
    security(("BearerAuth" = [])),
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_snooze_profile_reminder(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let Some(provider) = ProviderId::parse_slug(&provider_raw) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Provider '{provider_raw}' không hợp lệ"
        )));
    };
    let store = ProfileStore::new(&state.hub_home);
    match store.snooze_session_refresh_reminder(provider, &profile_id) {
        Ok(_) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã gia hạn nhắc làm mới phiên 48h cho '{provider}/{profile_id}'."),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/ui-state",
    security(("BearerAuth" = [])),
    responses((status = 200, body = UiStateDto))
)]
pub async fn admin_get_ui_state(State(state): State<ApiAppState>) -> Response {
    match HubConfig::load_or_default(&state.hub_home) {
        Ok(cfg) => Json(UiStateDto {
            language: if cfg.language.eq_ignore_ascii_case("en") {
                "en".to_string()
            } else {
                "vi".to_string()
            },
            onboarding_completed: cfg.onboarding_completed,
            sidebar_open: cfg.sidebar_open,
            sidebar_width: cfg.sidebar_width.clamp(240, 420),
            auto_start: cfg.auto_start,
            theme_mode: cfg.theme_mode,
            accent: cfg.accent_color,
            surface: cfg.surface_preset,
            font: cfg.font_preset,
            font_scale: cfg.font_scale,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/ui-state",
    security(("BearerAuth" = [])),
    request_body = UiStateDto,
    responses((status = 200, body = UiStateDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_ui_state(
    State(state): State<ApiAppState>,
    Json(req): Json<UiStateDto>,
) -> Response {
    let mut cfg = match HubConfig::load_or_default(&state.hub_home) {
        Ok(c) => c,
        Err(err) => return err_resp(&err),
    };
    let prev_auto_start = cfg.auto_start;
    cfg.language = if req.language.eq_ignore_ascii_case("en") {
        "en".to_string()
    } else {
        "vi".to_string()
    };
    cfg.onboarding_completed = req.onboarding_completed;
    cfg.sidebar_open = req.sidebar_open;
    cfg.sidebar_width = req.sidebar_width.clamp(240, 420);
    cfg.auto_start = req.auto_start;
    if let Some(raw) = req.theme_mode.as_deref() {
        if let Some(norm) = normalize_theme_mode(raw) {
            cfg.theme_mode = Some(norm.to_string());
        } else {
            return err_resp(&HubError::InvalidRequest(format!(
                "themeMode không hợp lệ: `{raw}`"
            )));
        }
    }
    if let Some(raw) = req.accent.as_deref() {
        if let Some(norm) = normalize_accent_color(raw) {
            cfg.accent_color = Some(norm.to_string());
        } else {
            return err_resp(&HubError::InvalidRequest(format!(
                "accent không hợp lệ: `{raw}`"
            )));
        }
    }
    if let Some(raw) = req.surface.as_deref() {
        if let Some(norm) = normalize_surface_preset(raw) {
            cfg.surface_preset = Some(norm.to_string());
        } else {
            return err_resp(&HubError::InvalidRequest(format!(
                "surface không hợp lệ: `{raw}`"
            )));
        }
    }
    if let Some(raw) = req.font.as_deref() {
        if let Some(norm) = normalize_font_preset(raw) {
            cfg.font_preset = Some(norm.to_string());
        } else {
            return err_resp(&HubError::InvalidRequest(format!(
                "font không hợp lệ: `{raw}`"
            )));
        }
    }
    if let Some(raw) = req.font_scale.as_deref() {
        if let Some(norm) = normalize_font_scale(raw) {
            cfg.font_scale = Some(norm.to_string());
        } else {
            return err_resp(&HubError::InvalidRequest(format!(
                "fontScale không hợp lệ: `{raw}`"
            )));
        }
    }

    if prev_auto_start != cfg.auto_start {
        let opts = ServiceOptions::for_current_os(
            state.hub_home.clone(),
            cfg.host.clone(),
            cfg.port,
            false,
        );
        // Áp dụng OS autoStart an toàn, không làm sập API nếu môi trường không cho phép ghi LaunchAgent.
        let _ = apply_autostart(cfg.auto_start, &opts);
    }

    match cfg.save(&state.hub_home) {
        Ok(_) => {
            state
                .assistant
                .emit_realtime_event(AssistantRealtimeEvent::UiStateUpdated {
                    theme_mode: cfg
                        .theme_mode
                        .clone()
                        .unwrap_or_else(|| "system".to_string()),
                    accent: cfg
                        .accent_color
                        .clone()
                        .unwrap_or_else(|| "emerald".to_string()),
                    surface: cfg
                        .surface_preset
                        .clone()
                        .unwrap_or_else(|| "default".to_string()),
                    font: cfg
                        .font_preset
                        .clone()
                        .unwrap_or_else(|| "system".to_string()),
                    font_scale: cfg
                        .font_scale
                        .clone()
                        .unwrap_or_else(|| "default".to_string()),
                    language: cfg.language.clone(),
                    sidebar_open: cfg.sidebar_open,
                    sidebar_width: cfg.sidebar_width,
                });
            Json(UiStateDto {
                language: cfg.language,
                onboarding_completed: cfg.onboarding_completed,
                sidebar_open: cfg.sidebar_open,
                sidebar_width: cfg.sidebar_width,
                auto_start: cfg.auto_start,
                theme_mode: cfg.theme_mode,
                accent: cfg.accent_color,
                surface: cfg.surface_preset,
                font: cfg.font_preset,
                font_scale: cfg.font_scale,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/updater/settings",
    security(("BearerAuth" = [])),
    responses((status = 200, body = UpdaterSettingsDto))
)]
pub async fn admin_get_updater_settings(State(state): State<ApiAppState>) -> Response {
    match HubConfig::load_or_default(&state.hub_home) {
        Ok(cfg) => Json(UpdaterSettingsDto::from(updater_settings_from_cfg(&cfg))).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/updater/settings",
    security(("BearerAuth" = [])),
    request_body = UpdaterSettingsDto,
    responses((status = 200, body = UpdaterSettingsDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_updater_settings(
    State(state): State<ApiAppState>,
    Json(req): Json<UpdaterSettingsDto>,
) -> Response {
    let mut cfg = match HubConfig::load_or_default(&state.hub_home) {
        Ok(c) => c,
        Err(err) => return err_resp(&err),
    };
    cfg.updater_channel = if req.channel.eq_ignore_ascii_case("beta") {
        "beta".to_string()
    } else {
        "stable".to_string()
    };
    cfg.updater_auto_check = req.auto_check;
    cfg.updater_ignored_version = req
        .ignored_version
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let clean_repo = req.repo.trim();
    if !clean_repo.is_empty() && clean_repo.contains('/') && !clean_repo.contains(' ') {
        cfg.updater_repo = clean_repo.to_string();
    }
    match cfg.save(&state.hub_home) {
        Ok(_) => Json(UpdaterSettingsDto::from(updater_settings_from_cfg(&cfg))).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/updater/check",
    security(("BearerAuth" = [])),
    responses((status = 200, body = UpdateCheckResultDto))
)]
pub async fn admin_check_updates(State(state): State<ApiAppState>) -> Response {
    let cfg = HubConfig::load_or_default(&state.hub_home).unwrap_or_default();
    let settings = updater_settings_from_cfg(&cfg);
    let current = env!("CARGO_PKG_VERSION");
    let now_ms = unix_now_ms();
    let url = if settings.channel.eq_ignore_ascii_case("beta") {
        format!(
            "https://api.github.com/repos/{}/releases?per_page=10",
            settings.repo
        )
    } else {
        format!(
            "https://api.github.com/repos/{}/releases/latest",
            settings.repo
        )
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent(format!("codex-hub/{current}"))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return Json(UpdateCheckResultDto {
                current_version: current.to_string(),
                latest_version: None,
                update_available: false,
                ignored: false,
                channel: settings.channel,
                repo: settings.repo,
                release_url: None,
                release_notes: None,
                checked_at_ms: now_ms,
                signing_key_configured: true,
                status_message: format!("Không khởi tạo được HTTP client: {e}"),
            })
            .into_response();
        }
    };

    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
            Ok(payload) => {
                let parsed = parse_github_release_json(current, &settings, &payload, now_ms);
                Json(UpdateCheckResultDto::from(parsed)).into_response()
            }
            Err(e) => Json(UpdateCheckResultDto {
                current_version: current.to_string(),
                latest_version: None,
                update_available: false,
                ignored: false,
                channel: settings.channel,
                repo: settings.repo,
                release_url: None,
                release_notes: None,
                checked_at_ms: now_ms,
                signing_key_configured: true,
                status_message: format!("Không phân tích được phản hồi GitHub Releases: {e}"),
            })
            .into_response(),
        },
        Ok(resp) => Json(UpdateCheckResultDto {
            current_version: current.to_string(),
            latest_version: None,
            update_available: false,
            ignored: false,
            channel: settings.channel.clone(),
            repo: settings.repo.clone(),
            release_url: Some(format!("https://github.com/{}/releases", settings.repo)),
            release_notes: None,
            checked_at_ms: now_ms,
            signing_key_configured: true,
            status_message: format!(
                "GitHub Releases trả HTTP {} (repo chưa publish hoặc giới hạn API). Signing key Tauri updater chưa được cấu hình.",
                resp.status()
            ),
        })
        .into_response(),
        Err(e) => Json(UpdateCheckResultDto {
            current_version: current.to_string(),
            latest_version: None,
            update_available: false,
            ignored: false,
            channel: settings.channel,
            repo: settings.repo,
            release_url: None,
            release_notes: None,
            checked_at_ms: now_ms,
            signing_key_configured: true,
            status_message: format!(
                "Không kết nối được GitHub Releases ({e}). Vui lòng kiểm tra mạng."
            ),
        })
        .into_response(),
    }
}

#[utoipa::path(
    post,
    path = "/admin/updater/ignore",
    security(("BearerAuth" = [])),
    request_body = IgnoreUpdateRequest,
    responses((status = 200, body = UpdaterSettingsDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_ignore_update(
    State(state): State<ApiAppState>,
    Json(req): Json<IgnoreUpdateRequest>,
) -> Response {
    let mut cfg = match HubConfig::load_or_default(&state.hub_home) {
        Ok(c) => c,
        Err(err) => return err_resp(&err),
    };
    cfg.updater_ignored_version = req
        .version
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match cfg.save(&state.hub_home) {
        Ok(_) => Json(UpdaterSettingsDto::from(updater_settings_from_cfg(&cfg))).into_response(),
        Err(err) => err_resp(&err),
    }
}

/// Kiểm tra URL an toàn để mở bằng trình duyệt/ứng dụng mặc định của hệ điều hành.
/// Chỉ cho phép `http://`, `https://`, `mailto:` và chặn ký tự điều khiển.
pub fn validate_external_url(raw: &str) -> Result<String, HubError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidRequest("URL không được để trống.".into()));
    }
    if trimmed.len() > 4096 {
        return Err(HubError::InvalidRequest(
            "URL vượt quá độ dài tối đa cho phép (4096 ký tự).".into(),
        ));
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err(HubError::InvalidRequest(
            "URL chứa ký tự điều khiển không hợp lệ.".into(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:");
    if !allowed {
        return Err(HubError::InvalidRequest(
            "Chỉ cho phép mở URL với scheme http://, https:// hoặc mailto:.".into(),
        ));
    }
    Ok(trimmed.to_string())
}

#[utoipa::path(
    post,
    path = "/admin/open-url",
    security(("BearerAuth" = [])),
    request_body = OpenExternalUrlRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_open_external_url(Json(req): Json<OpenExternalUrlRequest>) -> Response {
    let url = match validate_external_url(&req.url) {
        Ok(u) => u,
        Err(err) => return err_resp(&err),
    };

    let spawn_res = {
        #[cfg(target_os = "macos")]
        {
            Command::new("open").arg(&url).spawn()
        }
        #[cfg(target_os = "windows")]
        {
            hub_core::silent_command("rundll32")
                .args(["url.dll,FileProtocolHandler", &url])
                .spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            Command::new("xdg-open").arg(&url).spawn()
        }
    };

    match spawn_res {
        Ok(_) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã mở liên kết ngoài: {url}"),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&HubError::Internal(format!(
            "Không thể mở trình duyệt ngoài: {err}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_external_url_accepts_safe_schemes_and_rejects_dangerous() {
        assert_eq!(
            validate_external_url(" https://example.com/a?b=1 ").unwrap(),
            "https://example.com/a?b=1"
        );
        assert!(validate_external_url("http://localhost:3000").is_ok());
        assert!(validate_external_url("mailto:test@example.com").is_ok());
        assert!(validate_external_url("HTTPS://EXAMPLE.COM").is_ok());

        assert!(validate_external_url("").is_err());
        assert!(validate_external_url("   ").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("data:text/html,hi").is_err());
        assert!(validate_external_url("https://example.com\nfoo").is_err());
        assert!(
            validate_external_url(&format!("https://example.com/{}", "a".repeat(4100))).is_err()
        );
    }
}
