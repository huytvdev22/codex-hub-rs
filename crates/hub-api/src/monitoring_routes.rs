//! Các route quản trị Đợt 7B (`Storage`, `Failover`, `Usage`, `Performance Sessions`,
//! và `Diagnostics` nâng cao). Toàn bộ nằm dưới middleware `require_admin_bearer`.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_browser_host::{
    clear_profile_caches, inspect_storage, remove_orphan_storage, FailoverSettings,
};
use hub_core::{HubError, ProviderId};
use hub_turn_engine::{
    sample_system_resources, DiagnosticsRetentionSettings, PerformanceSessionRecord,
    ResourceSample, UsageFooterSettings, UsageStatsSnapshot,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use utoipa::ToSchema;

pub const ROUTE_ADMIN_STORAGE: &str = "/admin/storage";
pub const ROUTE_ADMIN_STORAGE_CLEAR_CACHES: &str = "/admin/storage/clear-caches";
pub const ROUTE_ADMIN_STORAGE_REMOVE_ORPHANS: &str = "/admin/storage/remove-orphans";

pub const ROUTE_ADMIN_FAILOVER: &str = "/admin/failover";

pub const ROUTE_ADMIN_USAGE: &str = "/admin/usage";
pub const ROUTE_ADMIN_USAGE_SETTINGS: &str = "/admin/usage/settings";
pub const ROUTE_ADMIN_USAGE_CLEAR: &str = "/admin/usage/clear";

pub const ROUTE_ADMIN_PERF_STATUS: &str = "/admin/performance/status";
pub const ROUTE_ADMIN_PERF_SESSIONS: &str = "/admin/performance/sessions";
pub const ROUTE_ADMIN_PERF_SESSION_GET: &str = "/admin/performance/sessions/{session_id}";
pub const ROUTE_ADMIN_PERF_SESSION_START: &str = "/admin/performance/sessions/start";
pub const ROUTE_ADMIN_PERF_SESSION_STOP: &str = "/admin/performance/sessions/stop";

pub const ROUTE_ADMIN_DIAG_SETTINGS: &str = "/admin/diagnostics/settings";
pub const ROUTE_ADMIN_DIAG_CLEAR: &str = "/admin/diagnostics/clear";
pub const ROUTE_ADMIN_DIAG_DETAIL: &str = "/admin/diagnostics/{entry_id}";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileStorageItemDto {
    pub provider: String,
    pub profile_id: String,
    pub total_bytes: u64,
    pub cache_bytes: u64,
    pub session_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrphanStorageItemDto {
    pub path: String,
    pub size_bytes: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageReportDto {
    pub hub_home: String,
    pub total_bytes: u64,
    pub profiles_bytes: u64,
    pub cache_bytes: u64,
    pub logs_bytes: u64,
    pub browser_bytes: u64,
    #[serde(default)]
    pub stt_models_bytes: u64,
    #[serde(default)]
    pub tts_models_bytes: u64,
    pub profiles: Vec<ProfileStorageItemDto>,
    pub orphans: Vec<OrphanStorageItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClearCachesRequest {
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupResultDto {
    pub ok: bool,
    pub freed_bytes: u64,
    pub removed_entries: usize,
    pub skipped_profiles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FailoverSettingsDto {
    pub auto_switch_on_quota: bool,
    pub auto_switch_on_auth: bool,
    pub load_balance: bool,
    #[serde(default)]
    pub auto_switch_providers: Vec<String>,
    #[serde(default)]
    pub load_balance_providers: Vec<String>,
}

impl From<FailoverSettings> for FailoverSettingsDto {
    fn from(s: FailoverSettings) -> Self {
        Self {
            auto_switch_on_quota: s.auto_switch_on_quota,
            auto_switch_on_auth: s.auto_switch_on_auth,
            load_balance: s.load_balance,
            auto_switch_providers: s
                .auto_switch_providers
                .into_iter()
                .map(|p| p.as_slug().to_string())
                .collect(),
            load_balance_providers: s
                .load_balance_providers
                .into_iter()
                .map(|p| p.as_slug().to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucketDto {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub items_or_chars: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageFooterSettingsDto {
    pub show_usage_footer: bool,
    pub show_provider: bool,
    pub show_tokens: bool,
}

impl From<UsageFooterSettings> for UsageFooterSettingsDto {
    fn from(s: UsageFooterSettings) -> Self {
        Self {
            show_usage_footer: s.show_usage_footer,
            show_provider: s.show_provider,
            show_tokens: s.show_tokens,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageResponseDto {
    pub chat: UsageBucketDto,
    pub image: UsageBucketDto,
    pub tts: UsageBucketDto,
    pub updated_at_ms: u64,
    pub settings: UsageFooterSettingsDto,
}

impl UsageResponseDto {
    fn from_parts(stats: UsageStatsSnapshot, settings: UsageFooterSettings) -> Self {
        Self {
            chat: UsageBucketDto {
                requests: stats.chat.requests,
                input_tokens: stats.chat.input_tokens,
                output_tokens: stats.chat.output_tokens,
                total_tokens: stats.chat.total_tokens,
                items_or_chars: stats.chat.items_or_chars,
            },
            image: UsageBucketDto {
                requests: stats.image.requests,
                input_tokens: stats.image.input_tokens,
                output_tokens: stats.image.output_tokens,
                total_tokens: stats.image.total_tokens,
                items_or_chars: stats.image.items_or_chars,
            },
            tts: UsageBucketDto {
                requests: stats.tts.requests,
                input_tokens: stats.tts.input_tokens,
                output_tokens: stats.tts.output_tokens,
                total_tokens: stats.tts.total_tokens,
                items_or_chars: stats.tts.items_or_chars,
            },
            updated_at_ms: stats.updated_at_ms,
            settings: settings.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSampleDto {
    pub timestamp_ms: u64,
    pub process_rss_mb: f64,
    pub system_used_ram_mb: u64,
    pub system_total_ram_mb: u64,
    /// System CPU (%) toàn máy (giữ tên trường `cpuPercent` để tương thích ngược).
    pub cpu_percent: f32,
    pub system_cpu_percent: f32,
    pub process_cpu_percent: f32,
}

impl From<ResourceSample> for ResourceSampleDto {
    fn from(s: ResourceSample) -> Self {
        Self {
            timestamp_ms: s.timestamp_ms,
            process_rss_mb: s.process_rss_mb,
            system_used_ram_mb: s.system_used_ram_mb,
            system_total_ram_mb: s.system_total_ram_mb,
            cpu_percent: s.cpu_percent,
            system_cpu_percent: s.cpu_percent,
            process_cpu_percent: s.process_cpu_percent,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceSessionDto {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub started_at_ms: u64,
    pub stopped_at_ms: Option<u64>,
    pub start_sample: ResourceSampleDto,
    pub end_sample: Option<ResourceSampleDto>,
    pub turn_count: usize,
    pub avg_acquire_ms: u64,
    pub avg_cdp_connect_ms: u64,
    pub avg_model_select_ms: u64,
    pub avg_time_to_submit_ms: u64,
    pub avg_total_turn_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_output_tokens_per_sec: Option<f64>,
}

impl From<PerformanceSessionRecord> for PerformanceSessionDto {
    fn from(s: PerformanceSessionRecord) -> Self {
        Self {
            id: s.id,
            name: s.name,
            active: s.active,
            started_at_ms: s.started_at_ms,
            stopped_at_ms: s.stopped_at_ms,
            start_sample: s.start_sample.into(),
            end_sample: s.end_sample.map(Into::into),
            turn_count: s.turn_count,
            avg_acquire_ms: s.avg_acquire_ms,
            avg_cdp_connect_ms: s.avg_cdp_connect_ms,
            avg_model_select_ms: s.avg_model_select_ms,
            avg_time_to_submit_ms: s.avg_time_to_submit_ms,
            avg_total_turn_ms: s.avg_total_turn_ms,
            avg_output_tokens_per_sec: s.avg_output_tokens_per_sec,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceStatusResponse {
    pub active_session: Option<PerformanceSessionDto>,
    pub current_sample: ResourceSampleDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceSessionsListResponse {
    pub object: String,
    pub data: Vec<PerformanceSessionDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct StartPerformanceSessionRequest {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsRetentionSettingsDto {
    pub max_entries: usize,
    pub retention_days: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticDetailDto {
    pub id: String,
    pub timestamp_ms: u64,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    pub status: String,
    pub category: Option<String>,
    pub error_code: Option<String>,
    pub trace_id: Option<String>,
    pub trace_file_path: Option<String>,
    pub raw_response_preview: String,
    pub raw_response: Option<String>,
    pub extracted_preview: Option<String>,
    pub raw_response_chars: usize,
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

#[utoipa::path(
    get,
    path = "/admin/storage",
    security(("BearerAuth" = [])),
    responses((status = 200, body = StorageReportDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_storage(State(state): State<ApiAppState>) -> Response {
    match inspect_storage(&state.hub_home) {
        Ok(r) => {
            let stt_models_bytes = hub_stt::compute_stt_models_disk_bytes(&state.hub_home);
            let tts_models_bytes = hub_tts::compute_tts_disk_bytes(&state.hub_home);
            Json(StorageReportDto {
                hub_home: r.hub_home,
                total_bytes: r
                    .total_bytes
                    .saturating_add(stt_models_bytes)
                    .saturating_add(tts_models_bytes),
                profiles_bytes: r.profiles_bytes,
                cache_bytes: r.cache_bytes,
                logs_bytes: r.logs_bytes,
                browser_bytes: r.browser_bytes,
                stt_models_bytes,
                tts_models_bytes,
                profiles: r
                    .profiles
                    .into_iter()
                    .map(|p| ProfileStorageItemDto {
                        provider: p.provider.as_slug().to_string(),
                        profile_id: p.profile_id,
                        total_bytes: p.total_bytes,
                        cache_bytes: p.cache_bytes,
                        session_bytes: p.session_bytes,
                    })
                    .collect(),
                orphans: r
                    .orphans
                    .into_iter()
                    .map(|o| OrphanStorageItemDto {
                        path: o.path,
                        size_bytes: o.size_bytes,
                        reason: o.reason,
                    })
                    .collect(),
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/storage/clear-caches",
    security(("BearerAuth" = [])),
    request_body = ClearCachesRequest,
    responses((status = 200, body = StorageCleanupResultDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_clear_storage_caches(
    State(state): State<ApiAppState>,
    req: Option<Json<ClearCachesRequest>>,
) -> Response {
    let provider_filter = match req.and_then(|j| j.0.provider) {
        Some(raw) if !raw.trim().is_empty() => match ProviderId::parse_slug(&raw) {
            Some(p) => Some(p),
            None => {
                return err_resp(&HubError::InvalidRequest(format!(
                    "Provider '{raw}' không hợp lệ"
                )))
            }
        },
        _ => None,
    };
    let skip_keys = HashSet::new();
    match clear_profile_caches(&state.hub_home, provider_filter, &skip_keys) {
        Ok(res) => {
            crate::dashboard_routes::invalidate_dashboard_cache_bytes();
            Json(StorageCleanupResultDto {
                ok: true,
                freed_bytes: res.freed_bytes,
                removed_entries: res.removed_entries,
                skipped_profiles: res.skipped_profiles,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/storage/remove-orphans",
    security(("BearerAuth" = [])),
    responses((status = 200, body = StorageCleanupResultDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_remove_orphan_storage(State(state): State<ApiAppState>) -> Response {
    match remove_orphan_storage(&state.hub_home) {
        Ok(res) => {
            crate::dashboard_routes::invalidate_dashboard_cache_bytes();
            Json(StorageCleanupResultDto {
                ok: true,
                freed_bytes: res.freed_bytes,
                removed_entries: res.removed_entries,
                skipped_profiles: res.skipped_profiles,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/failover",
    security(("BearerAuth" = [])),
    responses((status = 200, body = FailoverSettingsDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_failover(State(state): State<ApiAppState>) -> Json<FailoverSettingsDto> {
    Json(state.engine.failover().settings().into())
}

#[utoipa::path(
    put,
    path = "/admin/failover",
    security(("BearerAuth" = [])),
    request_body = FailoverSettingsDto,
    responses((status = 200, body = FailoverSettingsDto), (status = 400, body = OpenAiErrorEnvelope), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_failover(
    State(state): State<ApiAppState>,
    Json(dto): Json<FailoverSettingsDto>,
) -> Response {
    let mut auto_switch_providers = Vec::new();
    for raw in dto.auto_switch_providers {
        if let Some(p) = ProviderId::parse_slug(&raw) {
            if !auto_switch_providers.contains(&p) {
                auto_switch_providers.push(p);
            }
        }
    }
    let mut load_balance_providers = Vec::new();
    for raw in dto.load_balance_providers {
        if let Some(p) = ProviderId::parse_slug(&raw) {
            if !load_balance_providers.contains(&p) {
                load_balance_providers.push(p);
            }
        }
    }
    let next = FailoverSettings {
        auto_switch_on_quota: dto.auto_switch_on_quota,
        auto_switch_on_auth: dto.auto_switch_on_auth,
        load_balance: dto.load_balance,
        auto_switch_providers,
        load_balance_providers,
    };
    match state.engine.failover().update_settings(next) {
        Ok(saved) => Json(FailoverSettingsDto::from(saved)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/usage",
    security(("BearerAuth" = [])),
    responses((status = 200, body = UsageResponseDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_usage(State(state): State<ApiAppState>) -> Response {
    let tel = state.engine.telemetry();
    match (tel.get_usage_stats(), tel.get_usage_settings()) {
        (Ok(stats), Ok(settings)) => {
            Json(UsageResponseDto::from_parts(stats, settings)).into_response()
        }
        (Err(err), _) | (_, Err(err)) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/usage/settings",
    security(("BearerAuth" = [])),
    request_body = UsageFooterSettingsDto,
    responses((status = 200, body = UsageFooterSettingsDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_usage_settings(
    State(state): State<ApiAppState>,
    Json(dto): Json<UsageFooterSettingsDto>,
) -> Response {
    let next = UsageFooterSettings {
        show_usage_footer: dto.show_usage_footer,
        show_provider: dto.show_provider,
        show_tokens: dto.show_tokens,
    };
    match state.engine.telemetry().save_usage_settings(&next) {
        Ok(()) => Json(UsageFooterSettingsDto::from(next)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/usage/clear",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_clear_usage(State(state): State<ApiAppState>) -> Response {
    match state.engine.telemetry().clear_usage_stats() {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: "Đã xóa thống kê Usage.".to_string(),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/performance/status",
    security(("BearerAuth" = [])),
    responses((status = 200, body = PerformanceStatusResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_perf_status(State(state): State<ApiAppState>) -> Response {
    let active_session = state
        .engine
        .telemetry()
        .performance_session_status()
        .ok()
        .flatten()
        .map(Into::into);
    let current_sample = sample_system_resources(unix_now_ms()).into();
    Json(PerformanceStatusResponse {
        active_session,
        current_sample,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/admin/performance/sessions",
    security(("BearerAuth" = [])),
    responses((status = 200, body = PerformanceSessionsListResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_perf_list_sessions(State(state): State<ApiAppState>) -> Response {
    match state.engine.telemetry().list_performance_sessions() {
        Ok(list) => Json(PerformanceSessionsListResponse {
            object: "list".to_string(),
            data: list.into_iter().map(Into::into).collect(),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/performance/sessions/{session_id}",
    security(("BearerAuth" = [])),
    params(("session_id" = String, Path)),
    responses((status = 200, body = PerformanceSessionDto), (status = 404, body = OpenAiErrorEnvelope), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_perf_get_session(
    State(state): State<ApiAppState>,
    Path(session_id): Path<String>,
) -> Response {
    match state
        .engine
        .telemetry()
        .get_performance_session(&session_id)
    {
        Ok(Some(s)) => Json(PerformanceSessionDto::from(s)).into_response(),
        Ok(None) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy performance session '{session_id}'"
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/performance/sessions/start",
    security(("BearerAuth" = [])),
    request_body = StartPerformanceSessionRequest,
    responses((status = 200, body = PerformanceSessionDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_perf_start_session(
    State(state): State<ApiAppState>,
    req: Option<Json<StartPerformanceSessionRequest>>,
) -> Response {
    let name = req.and_then(|j| j.0.name);
    match state
        .engine
        .telemetry()
        .start_performance_session(name.as_deref())
    {
        Ok(s) => Json(PerformanceSessionDto::from(s)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/performance/sessions/stop",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_perf_stop_session(State(state): State<ApiAppState>) -> Response {
    match state.engine.telemetry().stop_performance_session() {
        Ok(Some(s)) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã dừng session '{}' ({} turn).", s.name, s.turn_count),
            count: Some(s.turn_count),
        })
        .into_response(),
        Ok(None) => Json(AdminActionResponse {
            ok: false,
            message: "Hiện không có performance session nào đang chạy.".to_string(),
            count: Some(0),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/diagnostics/settings",
    security(("BearerAuth" = [])),
    responses((status = 200, body = DiagnosticsRetentionSettingsDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_diag_settings(State(state): State<ApiAppState>) -> Response {
    match state.engine.telemetry().get_diagnostics_settings() {
        Ok(s) => Json(DiagnosticsRetentionSettingsDto {
            max_entries: s.max_entries,
            retention_days: s.retention_days,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/diagnostics/settings",
    security(("BearerAuth" = [])),
    request_body = DiagnosticsRetentionSettingsDto,
    responses((status = 200, body = DiagnosticsRetentionSettingsDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_diag_settings(
    State(state): State<ApiAppState>,
    Json(dto): Json<DiagnosticsRetentionSettingsDto>,
) -> Response {
    let next = DiagnosticsRetentionSettings {
        max_entries: dto.max_entries,
        retention_days: dto.retention_days,
    };
    match state.engine.telemetry().save_diagnostics_settings(&next) {
        Ok(saved) => Json(DiagnosticsRetentionSettingsDto {
            max_entries: saved.max_entries,
            retention_days: saved.retention_days,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/diagnostics/clear",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_clear_diagnostics(State(state): State<ApiAppState>) -> Response {
    match state.engine.telemetry().clear_diagnostics() {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: "Đã xóa sạch lịch sử diagnostics.".to_string(),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/diagnostics/{entry_id}",
    security(("BearerAuth" = [])),
    params(("entry_id" = String, Path)),
    responses((status = 200, body = DiagnosticDetailDto), (status = 400, body = OpenAiErrorEnvelope), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_diagnostic_detail(
    State(state): State<ApiAppState>,
    Path(entry_id): Path<String>,
) -> Response {
    match state.engine.telemetry().get_diagnostic_by_id(&entry_id) {
        Some(detail) => Json(DiagnosticDetailDto {
            id: detail.entry.id,
            timestamp_ms: detail.entry.timestamp_ms,
            provider: detail.entry.provider.as_slug().to_string(),
            profile_id: detail.entry.profile_id,
            model_slug: detail.entry.model_slug,
            status: detail.entry.status,
            category: detail.entry.category,
            error_code: detail.entry.error_code.map(|c| format!("{c:?}")),
            trace_id: detail.entry.trace_id,
            trace_file_path: detail.trace_file_path,
            raw_response_preview: detail.entry.raw_response_preview,
            raw_response: detail.entry.raw_response,
            extracted_preview: detail.entry.extracted_preview,
            raw_response_chars: detail.entry.raw_response_chars,
        })
        .into_response(),
        None => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy diagnostic entry '{entry_id}'"
        ))),
    }
}
