//! Các route quản trị bổ sung cho Desktop Control Center (`apps/hub-desktop`):
//! profiles, chuyển đổi window mode, performance, diagnostics, settings & browsers.

use crate::schema::{
    hub_error_to_http, AdminActionResponse, BrowsersListResponse, CreateProfileRequest,
    DetectedBrowserDto, DiagnosticEntryDto, DiagnosticsListResponse, HubSettingsDto,
    ImageGenerationToggleRequest, LowResourceDto, NotificationSettingsDto, OpenAiErrorEnvelope,
    PerformanceEntryDto, PerformanceListResponse, ProfileItemDto, ProfilesListResponse,
    SttSettingsDto, WindowModeRequest,
};
use crate::ApiAppState;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_browser_host::{
    default_login_url, detect_available_browsers, download_chrome_for_testing,
    is_active_blocked_record, is_active_signed_out_record, CftPlatform, LimitStatus, LimitStore,
    ProfileAuthStatus, ProfileLimitRecord, ProfileMeta, ProfileStore,
};
use hub_core::{
    BrowserWindowMode, HubConfig, HubError, NotificationCompletionMode, NotificationSoundMode,
    ProviderId,
};
use hub_turn_engine::TurnTraceRecord;
use serde::Deserialize;
use std::fs;
use std::path::Path as StdPath;
use std::time::{SystemTime, UNIX_EPOCH};

pub const ROUTE_ADMIN_PROFILES: &str = "/admin/profiles";
pub const ROUTE_ADMIN_PROFILE_PAUSE: &str = "/admin/profiles/{provider}/{profile_id}/pause";
pub const ROUTE_ADMIN_PROFILE_RESUME: &str = "/admin/profiles/{provider}/{profile_id}/resume";
pub const ROUTE_ADMIN_PROFILE_IMAGE_GEN: &str =
    "/admin/profiles/{provider}/{profile_id}/image-generation";
pub const ROUTE_ADMIN_PROFILE_DELETE: &str = "/admin/profiles/{provider}/{profile_id}";
pub const ROUTE_ADMIN_PROFILE_LOGIN: &str = "/admin/profiles/{provider}/{profile_id}/login";
pub const ROUTE_ADMIN_PROFILE_LOGIN_COMPLETE: &str =
    "/admin/profiles/{provider}/{profile_id}/login-complete";
pub const ROUTE_ADMIN_PROFILE_WINDOW_MODE: &str =
    "/admin/profiles/{provider}/{profile_id}/window-mode";
pub const ROUTE_ADMIN_PERFORMANCE: &str = "/admin/performance";
pub const ROUTE_ADMIN_DIAGNOSTICS: &str = "/admin/diagnostics";
pub const ROUTE_ADMIN_SETTINGS: &str = "/admin/settings";
pub const ROUTE_ADMIN_BROWSERS: &str = "/admin/browsers";
pub const ROUTE_ADMIN_BROWSERS_INSTALL: &str = "/admin/browsers/install";

fn error_response(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

fn parse_provider(raw: &str) -> Result<ProviderId, HubError> {
    ProviderId::parse_slug(raw)
        .ok_or_else(|| HubError::InvalidRequest(format!("Provider '{raw}' không hợp lệ")))
}

fn auth_status_slug(status: ProfileAuthStatus) -> &'static str {
    match status {
        ProfileAuthStatus::Unknown => "unknown",
        ProfileAuthStatus::SignedIn => "signed_in",
        ProfileAuthStatus::SignedOut => "signed_out",
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Nguồn chân lý duy nhất để xác định trạng thái hiển thị của profile trên cả Setup và Dashboard.
/// Trả về `(status_slug, active_reset_at_ms, is_blocked, is_exhausted)`.
pub(crate) fn resolve_effective_profile_status(
    meta: &ProfileMeta,
    lim: Option<&ProfileLimitRecord>,
    login_in_progress: bool,
    now_ms: u64,
) -> (&'static str, Option<u64>, bool, bool) {
    let active_model_cooldown_until = lim.and_then(|r| {
        r.model_cooldowns
            .values()
            .copied()
            .filter(|&ts| ts > now_ms)
            .max()
    });
    let limit_exhausted_active = lim.is_some_and(|r| {
        r.status == LimitStatus::Exhausted && r.reset_at_ms.is_none_or(|ts| ts > now_ms)
    });
    let is_blocked = !meta.disabled
        && lim.is_some_and(|r| is_active_blocked_record(r, meta.last_used_at_ms, now_ms));
    let is_exhausted =
        !meta.disabled && (limit_exhausted_active || active_model_cooldown_until.is_some());
    let reset_at_ms = if is_exhausted {
        if limit_exhausted_active {
            lim.and_then(|r| r.reset_at_ms)
                .filter(|&ts| ts > now_ms)
                .or(active_model_cooldown_until)
        } else {
            active_model_cooldown_until
        }
    } else {
        None
    };

    let status = if login_in_progress {
        "signing_in"
    } else if meta.disabled {
        "paused"
    } else if is_blocked {
        "blocked"
    } else if meta.auth_status == ProfileAuthStatus::SignedOut
        || lim.is_some_and(|r| is_active_signed_out_record(r, meta))
    {
        "signed_out"
    } else if is_exhausted {
        "cooldown"
    } else if meta.auth_status == ProfileAuthStatus::Unknown && meta.provider != ProviderId::DuckAi
    {
        "needs_sign_in"
    } else {
        "ready"
    };

    (status, reset_at_ms, is_blocked, is_exhausted)
}

#[utoipa::path(
    get,
    path = "/admin/profiles",
    responses((status = 200, body = ProfilesListResponse))
)]
pub async fn admin_list_profiles(State(state): State<ApiAppState>) -> Response {
    let store = ProfileStore::new(&state.hub_home);
    let profiles = match store.list_profiles(None) {
        Ok(list) => list,
        Err(err) => return error_response(&err),
    };
    let now_ms = unix_now_ms();
    let runtime_stats = match &state.chrome_host {
        Some(host) => host.profile_runtime_stats().await,
        None => std::collections::HashMap::new(),
    };
    let mut items = Vec::with_capacity(profiles.len());
    for p in profiles {
        let lim = state
            .engine
            .limits()
            .get_record(p.provider, &p.id)
            .ok()
            .flatten();
        let login_in_progress = match &state.chrome_host {
            Some(host) => host.is_login_in_progress(p.provider, &p.id).await,
            None => false,
        };
        let (status, reset_at_ms, _, _) =
            resolve_effective_profile_status(&p, lim.as_ref(), login_in_progress, now_ms);
        let session_refresh_due = p.is_session_refresh_due(now_ms);
        let rt_key = (p.provider, p.id.trim().to_ascii_lowercase());
        let window_mode = runtime_stats.get(&rt_key).map(|r| {
            match r.mode {
                BrowserWindowMode::Headed => "headed",
                BrowserWindowMode::HeadlessNew => "headless-new",
            }
            .to_string()
        });
        items.push(ProfileItemDto {
            id: p.id,
            provider: p.provider.as_slug().to_string(),
            display_name: p.display_name,
            disabled: p.disabled,
            auth_status: auth_status_slug(p.auth_status).to_string(),
            status: status.to_string(),
            login_in_progress,
            reset_at_ms,
            last_used_at_ms: p.last_used_at_ms,
            session_refresh_reminder_at_ms: p.session_refresh_reminder_at_ms,
            session_refresh_due,
            window_mode,
            prefer_headed: p.prefer_headed,
            disable_image_generation: p.disable_image_generation,
        });
    }
    Json(ProfilesListResponse {
        object: "list".to_string(),
        data: items,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/profiles",
    request_body = CreateProfileRequest,
    responses((status = 200, body = ProfileItemDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_create_profile(
    State(state): State<ApiAppState>,
    Json(req): Json<CreateProfileRequest>,
) -> Response {
    let provider = match parse_provider(&req.provider) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    let store = ProfileStore::new(&state.hub_home);
    match store.create_profile(provider, &req.profile_id, req.display_name.as_deref()) {
        Ok(meta) => {
            let status = if meta.provider == ProviderId::DuckAi {
                "ready"
            } else {
                "needs_sign_in"
            };
            Json(ProfileItemDto {
                id: meta.id,
                provider: meta.provider.as_slug().to_string(),
                display_name: meta.display_name,
                disabled: meta.disabled,
                auth_status: auth_status_slug(meta.auth_status).to_string(),
                status: status.to_string(),
                login_in_progress: false,
                reset_at_ms: None,
                last_used_at_ms: meta.last_used_at_ms,
                session_refresh_reminder_at_ms: meta.session_refresh_reminder_at_ms,
                session_refresh_due: false,
                window_mode: None,
                prefer_headed: meta.prefer_headed,
                disable_image_generation: meta.disable_image_generation,
            })
            .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/{provider}/{profile_id}/pause",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_pause_profile(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    if let Some(host) = &state.chrome_host {
        host.stop_profile(provider, &profile_id).await;
    }
    let store = ProfileStore::new(&state.hub_home);
    match store.set_paused(provider, &profile_id, true) {
        Ok(_) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã tạm dừng profile '{provider}/{profile_id}'."),
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/{provider}/{profile_id}/resume",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_resume_profile(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    let store = ProfileStore::new(&state.hub_home);
    match store.set_paused(provider, &profile_id, false) {
        Ok(_) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã kích hoạt lại profile '{provider}/{profile_id}'."),
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/profiles/{provider}/{profile_id}/image-generation",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    request_body = ImageGenerationToggleRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_set_profile_image_generation(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
    Json(req): Json<ImageGenerationToggleRequest>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    let store = ProfileStore::new(&state.hub_home);
    match store.set_image_generation_disabled(provider, &profile_id, req.disabled) {
        Ok(_) => Json(AdminActionResponse {
            ok: true,
            message: if req.disabled {
                format!("Đã tắt tạo ảnh cho '{provider}/{profile_id}'.")
            } else {
                format!("Đã cho phép tạo ảnh cho '{provider}/{profile_id}'.")
            },
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/profiles/{provider}/{profile_id}",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_delete_profile(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    if let Some(host) = &state.chrome_host {
        if let Err(err) = host.purge_profile_data(provider, &profile_id).await {
            tracing::warn!(
                provider = provider.as_slug(),
                profile_id = %profile_id,
                %err,
                "Không thể xóa hoàn toàn dữ liệu WebView khi xóa profile"
            );
        }
    }
    let store = ProfileStore::new(&state.hub_home);
    match store.delete_profile(provider, &profile_id) {
        Ok(removed) => {
            if removed {
                let _ = LimitStore::new(&state.hub_home).delete_record(provider, &profile_id);
                let _ = hub_turn_engine::ModelCatalogStore::new(&state.hub_home)
                    .remove_profile(provider, &profile_id);
            }
            Json(AdminActionResponse {
                ok: removed,
                message: if removed {
                    format!("Đã xóa sạch profile '{provider}/{profile_id}'.")
                } else {
                    format!("Không tìm thấy profile '{provider}/{profile_id}'.")
                },
                count: None,
            })
            .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/{provider}/{profile_id}/login",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 503, body = OpenAiErrorEnvelope))
)]
pub async fn admin_login_profile(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    let Some(host) = state.chrome_host.clone() else {
        return error_response(&HubError::BrowserNotFound {
            message: "Chrome Host chưa được gắn vào API server".to_string(),
        });
    };
    let url = default_login_url(provider);
    let uses_webview = HubConfig::load_or_default(&state.hub_home)
        .unwrap_or_default()
        .browser_engine
        .uses_native_webview(provider);
    match host.start_managed_login(provider, &profile_id, url).await {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: if uses_webview {
                format!(
                    "Đã mở cửa sổ đăng nhập cho '{provider}/{profile_id}'. Đăng nhập xong chỉ cần đóng cửa sổ, trạng thái sẽ tự động cập nhật."
                )
            } else {
                format!(
                    "Đã mở Chrome đăng nhập cho '{provider}/{profile_id}'. Đăng nhập xong hãy đóng Chrome (Cmd+Q / X) hoặc bấm 'Hoàn tất'."
                )
            },
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/{provider}/{profile_id}/login-complete",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_complete_login_profile(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    if let Some(host) = &state.chrome_host {
        if let Err(err) = host.complete_managed_login(provider, &profile_id).await {
            return error_response(&err);
        }
    }
    let store = ProfileStore::new(&state.hub_home);
    let _ = store.set_auth_status(provider, &profile_id, ProfileAuthStatus::SignedIn);
    let _ = store.touch_last_used(provider, &profile_id);
    let _ = state
        .engine
        .limits()
        .clear_auth_signed_out(provider, &profile_id, unix_now_ms());
    Json(AdminActionResponse {
        ok: true,
        message: "Đã đóng cửa sổ đăng nhập và lưu phiên thành công.".to_string(),
        count: None,
    })
    .into_response()
}

#[utoipa::path(
    put,
    path = "/admin/profiles/{provider}/{profile_id}/window-mode",
    params(("provider" = String, Path), ("profile_id" = String, Path)),
    request_body = WindowModeRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_set_window_mode(
    State(state): State<ApiAppState>,
    Path((provider_raw, profile_id)): Path<(String, String)>,
    Json(req): Json<WindowModeRequest>,
) -> Response {
    let provider = match parse_provider(&provider_raw) {
        Ok(p) => p,
        Err(err) => return error_response(&err),
    };
    let mode = match req.mode.trim().to_ascii_lowercase().as_str() {
        "headless" | "headless-new" | "headless_new" => BrowserWindowMode::HeadlessNew,
        "headed" => BrowserWindowMode::Headed,
        other => {
            return error_response(&HubError::InvalidRequest(format!(
                "Chế độ cửa sổ '{other}' không hợp lệ (dùng 'headless-new' hoặc 'headed')"
            )));
        }
    };
    let Some(host) = &state.chrome_host else {
        return error_response(&HubError::BrowserNotFound {
            message: "Chrome Host chưa được gắn vào API server".to_string(),
        });
    };
    match host.set_window_mode(provider, &profile_id, mode).await {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã chuyển '{provider}/{profile_id}' sang chế độ {mode:?}."),
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/performance",
    responses((status = 200, body = PerformanceListResponse))
)]
pub async fn admin_get_performance(State(state): State<ApiAppState>) -> Response {
    let path = state.engine.telemetry().performance_log_path();
    let lines = read_tail_lines(&path, 100);
    let mut data = Vec::new();
    for line in lines.into_iter().rev() {
        if let Ok(rec) = serde_json::from_str::<TurnTraceRecord>(&line) {
            let generation_ms = rec.breakdown.effective_generation_ms();
            let output_tokens_per_sec = rec
                .output_tokens
                .and_then(|out| hub_turn_engine::compute_tokens_per_sec(out, generation_ms));
            data.push(PerformanceEntryDto {
                trace_id: rec.trace_id,
                timestamp_ms: rec.timestamp_ms,
                started_at_ms: rec.timestamp_ms.saturating_sub(rec.breakdown.total_turn_ms),
                provider: rec.provider.as_slug().to_string(),
                profile_id: rec.profile_id,
                model_slug: rec.model_slug,
                acquire_ms: rec.breakdown.acquire_ms,
                cdp_connect_ms: rec.breakdown.cdp_connect_ms,
                model_select_ms: rec.breakdown.model_select_ms,
                time_to_submit_ms: rec.breakdown.time_to_submit_ms,
                generation_ms,
                total_turn_ms: rec.breakdown.total_turn_ms,
                input_tokens: rec.input_tokens,
                output_tokens: rec.output_tokens,
                output_tokens_per_sec,
                extraction_source: rec.extraction_source,
            });
        }
    }
    Json(PerformanceListResponse {
        object: "list".to_string(),
        data,
    })
    .into_response()
}

#[derive(Debug, Default, Deserialize)]
pub struct DiagnosticsQuery {
    pub status: Option<String>,
    pub category: Option<String>,
    pub limit: Option<usize>,
}

#[utoipa::path(
    get,
    path = "/admin/diagnostics",
    security(("BearerAuth" = [])),
    responses((status = 200, body = DiagnosticsListResponse))
)]
pub async fn admin_get_diagnostics(
    State(state): State<ApiAppState>,
    Query(query): Query<DiagnosticsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(250).clamp(1, 500);
    let items = state.engine.telemetry().list_diagnostics(
        query.status.as_deref(),
        query.category.as_deref(),
        limit,
    );
    let data = items
        .into_iter()
        .map(|rec| DiagnosticEntryDto {
            id: rec.id,
            timestamp_ms: rec.timestamp_ms,
            provider: rec.provider.as_slug().to_string(),
            profile_id: rec.profile_id,
            model_slug: rec.model_slug,
            status: rec.status,
            error_code: rec.error_code.map(|c| format!("{c:?}")),
            category: rec.category,
            trace_id: rec.trace_id,
            raw_response_preview: rec.raw_response_preview,
            raw_response_chars: rec.raw_response_chars,
        })
        .collect();
    Json(DiagnosticsListResponse {
        object: "list".to_string(),
        data,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/admin/settings",
    responses((status = 200, body = HubSettingsDto))
)]
pub async fn admin_get_settings(State(state): State<ApiAppState>) -> Response {
    match HubConfig::load_or_default(&state.hub_home) {
        Ok(cfg) => Json(to_settings_dto(&cfg)).into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/settings",
    request_body = HubSettingsDto,
    responses((status = 200, body = HubSettingsDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_settings(
    State(state): State<ApiAppState>,
    Json(req): Json<HubSettingsDto>,
) -> Response {
    let mut cfg = match HubConfig::load_or_default(&state.hub_home) {
        Ok(c) => c,
        Err(err) => return error_response(&err),
    };
    cfg.host = req.host;
    cfg.port = req.port;
    cfg.default_model = req.default_model;
    cfg.mute_browser_audio = req.mute_browser_audio;
    cfg.stall_timeout_sec = req.stall_timeout_sec;
    cfg.show_browser_during_turns = req.show_browser_during_turns;
    cfg.experimental_bigger_context = req.experimental_bigger_context;
    cfg.experimental_skill_attachments = req.experimental_skill_attachments;
    cfg.experimental_fresh_conversation_per_turn = req.experimental_fresh_conversation_per_turn;
    cfg.use_saved_chats = req.use_saved_chats;
    if !req.connector_name.trim().is_empty() {
        cfg.connector_name = req.connector_name.trim().to_string();
    }
    cfg.disable_codex_auto_compact = req.disable_codex_auto_compact;
    cfg.max_concurrent_turns_per_profile = req.max_concurrent_turns_per_profile.clamp(1, 4);
    if !req.browser_engine.trim().is_empty() {
        let Some(engine_mode) = hub_core::BrowserEngineMode::from_slug(&req.browser_engine) else {
            return error_response(&HubError::InvalidRequest(format!(
                "browserEngine '{}' không hợp lệ (dùng 'auto', 'webview' hoặc 'chrome')",
                req.browser_engine
            )));
        };
        cfg.browser_engine = engine_mode;
    }
    cfg.low_resource.enabled = req.low_resource.enabled;
    cfg.low_resource.max_total_tabs = req.low_resource.max_total_tabs.clamp(1, 16);
    cfg.low_resource.max_idle_tabs = req
        .low_resource
        .max_idle_tabs
        .min(cfg.low_resource.max_total_tabs);
    cfg.low_resource.min_free_ram_mb = req.low_resource.min_free_ram_mb.max(256);

    let Some(completion_mode) =
        NotificationCompletionMode::from_slug(&req.notifications.completion_mode)
    else {
        return error_response(&HubError::InvalidRequest(format!(
            "notifications.completionMode '{}' không hợp lệ (dùng 'unfocused', 'always' hoặc 'never')",
            req.notifications.completion_mode
        )));
    };
    let Some(sound_mode) = NotificationSoundMode::from_slug(&req.notifications.sound) else {
        return error_response(&HubError::InvalidRequest(format!(
            "notifications.sound '{}' không hợp lệ (dùng 'default' hoặc 'none')",
            req.notifications.sound
        )));
    };
    cfg.notifications.completion_mode = completion_mode;
    cfg.notifications.on_error_or_alert = req.notifications.on_error_or_alert;
    cfg.notifications.on_cron_complete = req.notifications.on_cron_complete;
    cfg.notifications.unread_badge = req.notifications.unread_badge;
    cfg.notifications.sound = sound_mode;

    let stt_lang = req.stt.default_language.trim().to_ascii_lowercase();
    if !matches!(stt_lang.as_str(), "auto" | "vi" | "en") {
        return error_response(&HubError::InvalidRequest(format!(
            "stt.defaultLanguage '{}' không hợp lệ (dùng 'auto', 'vi' hoặc 'en')",
            req.stt.default_language
        )));
    }
    cfg.stt.engine = if req.stt.engine.trim().is_empty() {
        "tinyasr".to_string()
    } else {
        req.stt.engine.trim().to_ascii_lowercase()
    };
    cfg.stt.enabled = req.stt.enabled;
    cfg.stt.default_language = stt_lang;
    cfg.stt.idle_ttl_secs = req.stt.idle_ttl_secs.clamp(30, 3600);
    cfg.stt.telegram_auto_transcribe = req.stt.telegram_auto_transcribe;
    cfg.stt.telegram_echo_transcript = req.stt.telegram_echo_transcript;
    cfg.stt.threads = req.stt.threads.clamp(1, 8);

    let tts_model = hub_tts::normalize_tts_model(&req.tts.model);
    let tts_device = req.tts.device.trim().to_ascii_lowercase();
    if !matches!(tts_device.as_str(), "auto" | "cpu" | "gpu") {
        return error_response(&HubError::InvalidRequest(format!(
            "tts.device '{}' không hợp lệ (dùng 'auto', 'cpu' hoặc 'gpu')",
            req.tts.device
        )));
    }
    cfg.tts.engine = if req.tts.engine.trim().is_empty() {
        "vieneu".to_string()
    } else {
        req.tts.engine.trim().to_ascii_lowercase()
    };
    cfg.tts.enabled = req.tts.enabled;
    cfg.tts.model = tts_model;
    cfg.tts.voice = if req.tts.voice.trim().is_empty() {
        "Hải Đăng".to_string()
    } else {
        req.tts.voice.trim().to_string()
    };
    cfg.tts.speed = req.tts.speed.clamp(0.5, 2.0);
    cfg.tts.device = tts_device;
    cfg.tts.idle_ttl_secs = req.tts.idle_ttl_secs.clamp(30, 3600);

    match cfg.save(&state.hub_home) {
        Ok(_) => {
            state.stt.update_config(cfg.stt.clone());
            state.stt.update_low_resource(cfg.low_resource.enabled);
            if let Some(tts) = &state.tts {
                tts.update_config(cfg.tts.clone(), cfg.low_resource.enabled);
            }
            state
                .assistant
                .broadcast_notifications_updated(&cfg.notifications);
            state
                .engine
                .set_window_mode(if cfg.show_browser_during_turns {
                    BrowserWindowMode::Headed
                } else {
                    BrowserWindowMode::HeadlessNew
                });
            state
                .engine
                .set_max_concurrent_turns_per_profile(cfg.max_concurrent_turns_per_profile);
            state
                .engine
                .set_fresh_conversation_per_turn(cfg.experimental_fresh_conversation_per_turn);
            state.engine.set_use_saved_chats(cfg.use_saved_chats);
            if let Some(host) = &state.chrome_host {
                if !cfg.show_browser_during_turns {
                    let mut targets: Vec<(ProviderId, String)> = Vec::new();
                    let profiles_store = ProfileStore::new(&state.hub_home);
                    if let Ok(list) = profiles_store.list_profiles(None) {
                        for p in list {
                            if p.prefer_headed {
                                targets.push((p.provider, p.id));
                            }
                        }
                    }
                    let stats = host.profile_runtime_stats().await;
                    for ((prov, pid), info) in stats {
                        if info.mode == BrowserWindowMode::Headed
                            && !targets
                                .iter()
                                .any(|(tp, tid)| *tp == prov && tid.eq_ignore_ascii_case(&pid))
                        {
                            targets.push((prov, pid));
                        }
                    }
                    for (prov, pid) in targets {
                        let _ = host
                            .set_window_mode(prov, &pid, BrowserWindowMode::HeadlessNew)
                            .await;
                    }
                    let _ = profiles_store.clear_all_prefer_headed();
                }
                host.set_browser_engine(cfg.browser_engine).await;
                host.update_low_resource(cfg.low_resource.clone()).await;
            } else if !cfg.show_browser_during_turns {
                let _ = ProfileStore::new(&state.hub_home).clear_all_prefer_headed();
            }
            Json(to_settings_dto(&cfg)).into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/browsers",
    responses((status = 200, body = BrowsersListResponse))
)]
pub async fn admin_list_browsers(State(state): State<ApiAppState>) -> Json<BrowsersListResponse> {
    let found = detect_available_browsers(&state.hub_home);
    let data = found
        .into_iter()
        .map(|b| DetectedBrowserDto {
            kind: format!("{:?}", b.kind),
            display_name: b.display_name,
            executable_path: b.executable_path.display().to_string(),
            version: b.version,
        })
        .collect();
    Json(BrowsersListResponse {
        object: "list".to_string(),
        data,
    })
}

#[utoipa::path(
    post,
    path = "/admin/browsers/install",
    responses((status = 200, body = DetectedBrowserDto), (status = 502, body = OpenAiErrorEnvelope))
)]
pub async fn admin_install_browser(State(state): State<ApiAppState>) -> Response {
    let Some(platform) = CftPlatform::current() else {
        return error_response(&HubError::BrowserNotFound {
            message: "Không nhận diện được nền tảng cho Chrome for Testing".to_string(),
        });
    };
    match download_chrome_for_testing(&state.hub_home, platform, |_, _| {}).await {
        Ok(b) => Json(DetectedBrowserDto {
            kind: format!("{:?}", b.kind),
            display_name: b.display_name,
            executable_path: b.executable_path.display().to_string(),
            version: b.version,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

fn to_settings_dto(cfg: &HubConfig) -> HubSettingsDto {
    HubSettingsDto {
        host: cfg.host.clone(),
        port: cfg.port,
        default_model: cfg.default_model.clone(),
        mute_browser_audio: cfg.mute_browser_audio,
        stall_timeout_sec: cfg.stall_timeout_sec,
        low_resource: LowResourceDto {
            enabled: cfg.low_resource.enabled,
            max_total_tabs: cfg.low_resource.max_total_tabs,
            max_idle_tabs: cfg.low_resource.max_idle_tabs,
            min_free_ram_mb: cfg.low_resource.min_free_ram_mb,
        },
        show_browser_during_turns: cfg.show_browser_during_turns,
        experimental_bigger_context: cfg.experimental_bigger_context,
        experimental_skill_attachments: cfg.experimental_skill_attachments,
        experimental_fresh_conversation_per_turn: cfg.experimental_fresh_conversation_per_turn,
        use_saved_chats: cfg.use_saved_chats,
        connector_name: cfg.connector_name.clone(),
        disable_codex_auto_compact: cfg.disable_codex_auto_compact,
        max_concurrent_turns_per_profile: cfg.max_concurrent_turns_per_profile.clamp(1, 4),
        browser_engine: cfg.browser_engine.as_slug().to_string(),
        notifications: NotificationSettingsDto {
            completion_mode: cfg.notifications.completion_mode.as_slug().to_string(),
            on_error_or_alert: cfg.notifications.on_error_or_alert,
            on_cron_complete: cfg.notifications.on_cron_complete,
            unread_badge: cfg.notifications.unread_badge,
            sound: cfg.notifications.sound.as_slug().to_string(),
        },
        stt: SttSettingsDto {
            engine: cfg.stt.engine.clone(),
            enabled: cfg.stt.enabled,
            default_language: cfg.stt.default_language.clone(),
            idle_ttl_secs: cfg.stt.idle_ttl_secs,
            telegram_auto_transcribe: cfg.stt.telegram_auto_transcribe,
            telegram_echo_transcript: cfg.stt.telegram_echo_transcript,
            threads: cfg.stt.threads,
        },
        tts: crate::schema::TtsSettingsDto {
            engine: cfg.tts.engine.clone(),
            enabled: cfg.tts.enabled,
            model: cfg.tts.model.clone(),
            voice: cfg.tts.voice.clone(),
            speed: cfg.tts.speed,
            device: cfg.tts.device.clone(),
            idle_ttl_secs: cfg.tts.idle_ttl_secs,
        },
    }
}

fn read_tail_lines(path: &StdPath, limit: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let all: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = all.len().saturating_sub(limit);
    all[start..].iter().map(|s| (*s).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn sample_meta() -> ProfileMeta {
        ProfileMeta {
            provider: ProviderId::Gemini,
            id: "test".to_string(),
            display_name: "Test".to_string(),
            disabled: false,
            prefer_headed: false,
            disable_image_generation: false,
            auth_status: ProfileAuthStatus::SignedIn,
            created_at_ms: 0,
            updated_at_ms: 0,
            last_used_at_ms: None,
            session_refresh_reminder_at_ms: None,
        }
    }

    fn sample_limit(
        status: LimitStatus,
        reset_at_ms: Option<u64>,
        cooldowns: &[(&str, u64)],
    ) -> ProfileLimitRecord {
        let mut model_cooldowns = BTreeMap::new();
        for (k, v) in cooldowns {
            model_cooldowns.insert((*k).to_string(), *v);
        }
        ProfileLimitRecord {
            provider: ProviderId::Gemini,
            profile_id: "test".to_string(),
            status,
            plan_name: None,
            reset_at_ms,
            summary: String::new(),
            checked_at_ms: 1_000,
            model_cooldowns,
            buckets: Vec::new(),
            source_url: None,
            source_kind: None,
            scope_note: None,
            provider_updated_text: None,
            last_error: None,
        }
    }

    #[test]
    fn resolves_profile_status_without_false_cooldown_on_ok_reset_at() {
        let now = 10_000;
        let meta = sample_meta();

        // 1. LimitStatus::Ok có reset_at_ms ở tương lai (mốc reset chu kỳ kế tiếp) -> phải ready!
        let ok_lim = sample_limit(LimitStatus::Ok, Some(now + 60_000), &[]);
        assert_eq!(
            resolve_effective_profile_status(&meta, Some(&ok_lim), false, now),
            ("ready", None, false, false)
        );

        // 2. LimitStatus::Exhausted còn hạn -> cooldown kèm reset_at_ms
        let ex_lim = sample_limit(LimitStatus::Exhausted, Some(now + 60_000), &[]);
        assert_eq!(
            resolve_effective_profile_status(&meta, Some(&ex_lim), false, now),
            ("cooldown", Some(now + 60_000), false, true)
        );

        // 3. LimitStatus::Exhausted đã qua hạn reset -> ready
        let ex_past = sample_limit(LimitStatus::Exhausted, Some(now - 1), &[]);
        assert_eq!(
            resolve_effective_profile_status(&meta, Some(&ex_past), false, now),
            ("ready", None, false, false)
        );

        // 4. LimitStatus::Ok nhưng có model_cooldowns còn hạn -> cooldown
        let cd_lim = sample_limit(
            LimitStatus::Ok,
            Some(now + 90_000),
            &[("auto", now + 30_000)],
        );
        assert_eq!(
            resolve_effective_profile_status(&meta, Some(&cd_lim), false, now),
            ("cooldown", Some(now + 30_000), false, true)
        );
    }

    #[test]
    fn resolves_stale_vs_active_signed_out_status() {
        let now = 10_000;
        let so_lim = sample_limit(LimitStatus::SignedOut, None, &[]); // checked_at_ms = 1_000

        // 1. meta SignedIn mới hơn (5_000) bản ghi LimitStatus::SignedOut cũ (1_000) -> ready
        let mut newer_meta = sample_meta();
        newer_meta.auth_status = ProfileAuthStatus::SignedIn;
        newer_meta.updated_at_ms = 5_000;
        assert_eq!(
            resolve_effective_profile_status(&newer_meta, Some(&so_lim), false, now),
            ("ready", None, false, false)
        );

        // 2. meta SignedIn cũ hơn (500) bản ghi LimitStatus::SignedOut mới (1_000) -> signed_out
        let mut older_meta = sample_meta();
        older_meta.auth_status = ProfileAuthStatus::SignedIn;
        older_meta.updated_at_ms = 500;
        assert_eq!(
            resolve_effective_profile_status(&older_meta, Some(&so_lim), false, now),
            ("signed_out", None, false, false)
        );

        // 3. meta SignedOut + LimitStatus::Ok -> signed_out
        let mut signed_out_meta = sample_meta();
        signed_out_meta.auth_status = ProfileAuthStatus::SignedOut;
        let ok_lim = sample_limit(LimitStatus::Ok, None, &[]);
        assert_eq!(
            resolve_effective_profile_status(&signed_out_meta, Some(&ok_lim), false, now),
            ("signed_out", None, false, false)
        );
    }
}
