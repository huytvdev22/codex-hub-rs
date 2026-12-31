//! Các endpoint Full Parity v1.0: Export/Import `.codexprofiles`, Assistant API (`/clients/assistant/v1/*`),
//! và quản trị Assistant / Telegram Bridge in-process (`/admin/assistant`, `/admin/telegram*`).

use crate::media;
use crate::routes;
use crate::schema::{
    hub_error_to_http, AdminActionResponse, ImagesEditRequest, ImagesGenerateRequest,
    ImagesResponse, ModelsListResponse, OpenAiErrorEnvelope, ResponseObject,
};
use crate::ApiAppState;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_assistant::AssistantConfig;
use hub_browser_host::{
    export_profiles_bundle_with_options, import_profiles_bundle_with_options,
    inspect_profiles_bundle, parse_selected_profile_keys, BundleExportOptions, LimitStore,
    PortableWebviewCookie, ProfileAuthStatus, ProfileStore,
};
use hub_core::{HubError, ProviderId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use utoipa::ToSchema;

pub const ROUTE_ADMIN_PROFILES_EXPORT: &str = "/admin/profiles/export";
pub const ROUTE_ADMIN_PROFILES_IMPORT: &str = "/admin/profiles/import";
pub const ROUTE_ADMIN_PROFILES_EXPORT_BINARY: &str = "/admin/profiles/export-binary";
pub const ROUTE_ADMIN_PROFILES_IMPORT_BINARY: &str = "/admin/profiles/import-binary";
pub const ROUTE_ADMIN_PROFILES_INSPECT_BINARY: &str = "/admin/profiles/inspect-binary";
pub const HEADER_BUNDLE_PROFILE_COUNT: &str = "x-codex-profile-count";
pub const HEADER_BUNDLE_FILE_COUNT: &str = "x-codex-file-count";
pub const HEADER_BUNDLE_WEBVIEW_COOKIE_COUNT: &str = "x-codex-webview-cookie-count";
pub const HEADER_BUNDLE_FILENAME: &str = "x-codex-filename";
pub const HEADER_BUNDLE_PASSWORD_B64: &str = "x-codex-bundle-password-b64";
pub const HEADER_BUNDLE_PASSWORD: &str = "x-codex-bundle-password";
pub const HEADER_BUNDLE_OVERWRITE: &str = "x-codex-bundle-overwrite";
pub const HEADER_BUNDLE_SELECTED_B64: &str = "x-codex-bundle-selected-b64";
const DEFAULT_BUNDLE_FILENAME: &str = "codex-hub-backup.codexprofiles";
pub const ROUTE_ASSISTANT_MODELS: &str = "/clients/assistant/v1/models";
pub const ROUTE_ASSISTANT_RESPONSES: &str = "/clients/assistant/v1/responses";
pub const ROUTE_ASSISTANT_RESPONSES_COMPACT: &str = "/clients/assistant/v1/responses/compact";
pub const ROUTE_ASSISTANT_IMAGES_GEN: &str = "/clients/assistant/v1/images/generations";
pub const ROUTE_ASSISTANT_IMAGES_EDIT: &str = "/clients/assistant/v1/images/edits";
pub const ROUTE_ADMIN_ASSISTANT: &str = "/admin/assistant";
pub const ROUTE_ADMIN_TELEGRAM: &str = "/admin/telegram";
pub const ROUTE_ADMIN_TELEGRAM_START: &str = "/admin/telegram/start";
pub const ROUTE_ADMIN_TELEGRAM_STOP: &str = "/admin/telegram/stop";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportProfilesRequest {
    pub password: String,
    pub provider: Option<String>,
    pub profile_id: Option<String>,
    #[serde(default = "default_asst_true")]
    pub include_chrome_user_data: bool,
    #[serde(default)]
    pub selected_profiles: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExportProfilesResponse {
    pub ok: bool,
    pub profile_count: usize,
    pub file_count: usize,
    #[serde(default)]
    pub webview_cookie_count: usize,
    pub filename: String,
    pub b64_bundle: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportProfilesRequest {
    pub password: String,
    pub b64_bundle: String,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub selected_profiles: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InspectProfileItemDto {
    pub provider: String,
    pub profile_id: String,
    pub exists: bool,
    pub file_count: usize,
    pub webview_cookie_count: usize,
    pub has_chrome_user_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InspectProfilesResponse {
    pub ok: bool,
    pub version: u32,
    pub has_webview_cookies: bool,
    pub profiles: Vec<InspectProfileItemDto>,
    pub total_files: usize,
    pub total_webview_cookies: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportProfilesResponse {
    pub ok: bool,
    pub imported_profiles: Vec<String>,
    pub skipped_profiles: Vec<String>,
    pub files_written: usize,
    #[serde(default)]
    pub webview_cookies_imported: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConfigDto {
    pub enabled: bool,
    pub default_model: String,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    pub persona_prompt: Option<String>,
    pub max_history_turns: usize,
    #[serde(default)]
    pub codex_mcp_enabled: bool,
    #[serde(default = "default_asst_true")]
    pub memory_enabled: bool,
    #[serde(default = "default_asst_true")]
    pub skills_enabled: bool,
    #[serde(default)]
    pub security_full_access: bool,
    #[serde(default = "default_asst_true")]
    pub learning_tools_enabled: bool,
}

fn default_asst_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TelegramStatusDto {
    pub running: bool,
    pub enabled: bool,
    pub has_bot_token: bool,
    pub allowed_chat_ids: Vec<i64>,
    pub default_model: Option<String>,
    pub processed_messages: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TelegramConfigUpdateRequest {
    pub enabled: bool,
    /// Để trống/None nếu muốn giữ nguyên bot_token đã lưu.
    pub bot_token: Option<String>,
    #[serde(default)]
    pub allowed_chat_ids: Vec<i64>,
    pub default_model: Option<String>,
}

async fn collect_export_webview_cookies(
    state: &ApiAppState,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    selected_profiles: Option<&[(ProviderId, String)]>,
) -> HashMap<(ProviderId, String), Vec<PortableWebviewCookie>> {
    let mut webview_cookies: HashMap<(ProviderId, String), Vec<PortableWebviewCookie>> =
        HashMap::new();
    let Some(ctrl) = state.chrome_host.as_ref() else {
        return webview_cookies;
    };
    let store = ProfileStore::new(&state.hub_home);
    let Ok(mut profiles) = store.list_profiles(filter_provider) else {
        return webview_cookies;
    };
    if let Some(pid) = filter_profile_id.map(str::trim).filter(|s| !s.is_empty()) {
        let want = pid.to_ascii_lowercase();
        profiles.retain(|p| p.id.to_ascii_lowercase() == want);
    }
    if let Some(selected) = selected_profiles {
        profiles.retain(|p| {
            selected
                .iter()
                .any(|(sp, sid)| *sp == p.provider && sid.eq_ignore_ascii_case(&p.id))
        });
    }
    for p in profiles {
        match ctrl.export_profile_webview_cookies(p.provider, &p.id).await {
            Ok(cookies) if !cookies.is_empty() => {
                webview_cookies.insert((p.provider, p.id), cookies);
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(
                    provider = p.provider.as_slug(),
                    profile_id = %p.id,
                    %err,
                    "Bỏ qua cookie WebView khi export profile"
                );
            }
        }
    }
    webview_cookies
}

async fn run_export_bundle(
    state: &ApiAppState,
    req: &ExportProfilesRequest,
) -> Result<hub_browser_host::BundleExportResult, HubError> {
    let filter_provider = match req.provider.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match ProviderId::parse_slug(raw) {
            Some(p) => Some(p),
            None => {
                return Err(HubError::InvalidRequest(format!(
                    "Provider '{raw}' không hợp lệ"
                )))
            }
        },
        None => None,
    };
    let selected_profiles = match req.selected_profiles.as_deref() {
        Some(raw) => Some(parse_selected_profile_keys(raw)?),
        None => None,
    };
    let webview_cookies = collect_export_webview_cookies(
        state,
        filter_provider,
        req.profile_id.as_deref(),
        selected_profiles.as_deref(),
    )
    .await;
    let hub_home = state.hub_home.clone();
    let profile_id = req.profile_id.clone();
    let password = req.password.clone();
    let options = BundleExportOptions {
        include_chrome_user_data: req.include_chrome_user_data,
        selected_profiles,
    };
    tokio::task::spawn_blocking(move || {
        export_profiles_bundle_with_options(
            &hub_home,
            filter_provider,
            profile_id.as_deref(),
            &password,
            &webview_cookies,
            options,
        )
    })
    .await
    .map_err(|e| HubError::Internal(format!("Lỗi tác vụ nén profile: {e}")))?
}

async fn run_import_bundle(
    state: &ApiAppState,
    bytes: Vec<u8>,
    password: String,
    overwrite: bool,
    selected_profiles: Option<Vec<(ProviderId, String)>>,
) -> Result<ImportProfilesResponse, HubError> {
    let hub_home = state.hub_home.clone();
    let (s, cookie_batches) = tokio::task::spawn_blocking(move || {
        import_profiles_bundle_with_options(
            &hub_home,
            &bytes,
            &password,
            overwrite,
            selected_profiles.as_deref(),
        )
    })
    .await
    .map_err(|e| HubError::Internal(format!("Lỗi tác vụ giải nén profile: {e}")))??;

    let mut webview_cookies_imported = 0usize;
    if let Some(ctrl) = state.chrome_host.as_ref() {
        let store = ProfileStore::new(&state.hub_home);
        let limits_store = LimitStore::new(&state.hub_home);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        for (provider, profile_id, cookies) in cookie_batches {
            // Đóng tab cũ (nếu đang kẹt ở ServiceLogin) trước khi nạp cookie mới.
            ctrl.stop_profile(provider, &profile_id).await;
            match ctrl
                .import_profile_webview_cookies(provider, &profile_id, &cookies)
                .await
            {
                Ok(n) => {
                    webview_cookies_imported += n;
                    if n > 0 {
                        let _ = store.set_auth_status(
                            provider,
                            &profile_id,
                            ProfileAuthStatus::SignedIn,
                        );
                        let _ = store.touch_last_used(provider, &profile_id);
                        let _ = limits_store.clear_auth_signed_out(provider, &profile_id, now_ms);
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        provider = provider.as_slug(),
                        profile_id = %profile_id,
                        %err,
                        "Không nạp được cookie WebView cho profile"
                    );
                }
            }
        }
    }
    Ok(ImportProfilesResponse {
        ok: true,
        imported_profiles: s.imported_profiles,
        skipped_profiles: s.skipped_profiles,
        files_written: s.files_written,
        webview_cookies_imported,
    })
}

fn parse_binary_import_password(headers: &HeaderMap) -> Result<String, HubError> {
    let raw = if let Some(b64_val) = headers
        .get(HEADER_BUNDLE_PASSWORD_B64)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let decoded = BASE64_STANDARD.decode(b64_val).map_err(|e| {
            HubError::InvalidRequest(format!("Header mật khẩu base64 không hợp lệ: {e}"))
        })?;
        String::from_utf8(decoded).map_err(|e| {
            HubError::InvalidRequest(format!("Header mật khẩu UTF-8 không hợp lệ: {e}"))
        })?
    } else if let Some(plain) = headers
        .get(HEADER_BUNDLE_PASSWORD)
        .and_then(|v| v.to_str().ok())
    {
        plain.to_string()
    } else {
        return Err(HubError::InvalidRequest(
            "Thiếu header mật khẩu giải mã `.codexprofiles`.".to_string(),
        ));
    };
    if raw.trim().len() < 4 {
        return Err(HubError::InvalidRequest(
            "Mật khẩu giải mã `.codexprofiles` phải có ít nhất 4 ký tự.".to_string(),
        ));
    }
    Ok(raw)
}

#[utoipa::path(
    post,
    path = "/admin/profiles/export",
    request_body = ExportProfilesRequest,
    responses((status = 200, body = ExportProfilesResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_export_profiles(
    State(state): State<ApiAppState>,
    Json(req): Json<ExportProfilesRequest>,
) -> Response {
    match run_export_bundle(&state, &req).await {
        Ok(res) => Json(ExportProfilesResponse {
            ok: true,
            profile_count: res.profile_count,
            file_count: res.file_count,
            webview_cookie_count: res.webview_cookie_count,
            filename: DEFAULT_BUNDLE_FILENAME.to_string(),
            b64_bundle: BASE64_STANDARD.encode(&res.encrypted_bytes),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/export-binary",
    request_body = ExportProfilesRequest,
    responses(
        (status = 200, description = "Gói .codexprofiles nhị phân mã hóa AES-256-GCM", content_type = "application/octet-stream"),
        (status = 400, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_export_profiles_binary(
    State(state): State<ApiAppState>,
    Json(req): Json<ExportProfilesRequest>,
) -> Response {
    match run_export_bundle(&state, &req).await {
        Ok(res) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            headers.insert(
                CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"codex-hub-backup.codexprofiles\""),
            );
            if let Ok(v) = HeaderValue::from_str(&res.profile_count.to_string()) {
                headers.insert(HEADER_BUNDLE_PROFILE_COUNT, v);
            }
            if let Ok(v) = HeaderValue::from_str(&res.file_count.to_string()) {
                headers.insert(HEADER_BUNDLE_FILE_COUNT, v);
            }
            if let Ok(v) = HeaderValue::from_str(&res.webview_cookie_count.to_string()) {
                headers.insert(HEADER_BUNDLE_WEBVIEW_COOKIE_COUNT, v);
            }
            headers.insert(
                HEADER_BUNDLE_FILENAME,
                HeaderValue::from_static(DEFAULT_BUNDLE_FILENAME),
            );
            (StatusCode::OK, headers, Body::from(res.encrypted_bytes)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

fn parse_binary_selected_profiles(
    headers: &HeaderMap,
) -> Result<Option<Vec<(ProviderId, String)>>, HubError> {
    let Some(b64_val) = headers
        .get(HEADER_BUNDLE_SELECTED_B64)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let decoded = BASE64_STANDARD.decode(b64_val).map_err(|e| {
        HubError::InvalidRequest(format!("Header danh sách profile base64 không hợp lệ: {e}"))
    })?;
    let list: Vec<String> = serde_json::from_slice(&decoded).map_err(|e| {
        HubError::InvalidRequest(format!("Header danh sách profile JSON không hợp lệ: {e}"))
    })?;
    Ok(Some(parse_selected_profile_keys(&list)?))
}

#[utoipa::path(
    post,
    path = "/admin/profiles/inspect-binary",
    request_body(
        content = Vec<u8>,
        content_type = "application/octet-stream",
        description = "Nội dung nhị phân của tệp .codexprofiles để giải mã xem trước manifest trong RAM"
    ),
    responses((status = 200, body = InspectProfilesResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_inspect_profiles_binary(
    State(state): State<ApiAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let password = match parse_binary_import_password(&headers) {
        Ok(p) => p,
        Err(err) => return err_resp(&err),
    };
    let hub_home = state.hub_home.clone();
    let bytes = body.to_vec();
    let res =
        tokio::task::spawn_blocking(move || inspect_profiles_bundle(&hub_home, &bytes, &password))
            .await
            .map_err(|e| HubError::Internal(format!("Lỗi tác vụ đọc manifest profile: {e}")))
            .and_then(|r| r);

    match res {
        Ok(info) => Json(InspectProfilesResponse {
            ok: true,
            version: info.version,
            has_webview_cookies: info.has_webview_cookies,
            profiles: info
                .profiles
                .into_iter()
                .map(|p| InspectProfileItemDto {
                    provider: p.provider,
                    profile_id: p.profile_id,
                    exists: p.exists,
                    file_count: p.file_count,
                    webview_cookie_count: p.webview_cookie_count,
                    has_chrome_user_data: p.has_chrome_user_data,
                })
                .collect(),
            total_files: info.total_files,
            total_webview_cookies: info.total_webview_cookies,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/import",
    request_body = ImportProfilesRequest,
    responses((status = 200, body = ImportProfilesResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_import_profiles(
    State(state): State<ApiAppState>,
    Json(req): Json<ImportProfilesRequest>,
) -> Response {
    let bytes = match BASE64_STANDARD.decode(req.b64_bundle.trim()) {
        Ok(b) => b,
        Err(e) => {
            return err_resp(&HubError::InvalidRequest(format!(
                "Dữ liệu base64 `.codexprofiles` không hợp lệ: {e}"
            )))
        }
    };
    let selected = match req.selected_profiles.as_deref() {
        Some(raw) => match parse_selected_profile_keys(raw) {
            Ok(v) => Some(v),
            Err(err) => return err_resp(&err),
        },
        None => None,
    };
    match run_import_bundle(&state, bytes, req.password, req.overwrite, selected).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/profiles/import-binary",
    request_body(
        content = Vec<u8>,
        content_type = "application/octet-stream",
        description = "Nội dung nhị phân của tệp .codexprofiles đã mã hóa AES-256-GCM"
    ),
    responses((status = 200, body = ImportProfilesResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_import_profiles_binary(
    State(state): State<ApiAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let password = match parse_binary_import_password(&headers) {
        Ok(p) => p,
        Err(err) => return err_resp(&err),
    };
    let selected = match parse_binary_selected_profiles(&headers) {
        Ok(v) => v,
        Err(err) => return err_resp(&err),
    };
    let overwrite = headers
        .get(HEADER_BUNDLE_OVERWRITE)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            let trimmed = s.trim();
            trimmed.eq_ignore_ascii_case("true") || trimmed == "1"
        })
        .unwrap_or(false);
    match run_import_bundle(&state, body.to_vec(), password, overwrite, selected).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/clients/assistant/v1/models",
    responses((status = 200, body = ModelsListResponse))
)]
pub async fn assistant_list_models(state: State<ApiAppState>) -> Response {
    routes::list_models(state).await
}

#[utoipa::path(
    get,
    path = "/clients/assistant/v1/responses",
    responses((status = 426, description = "WebSocket transport chưa được bật"))
)]
pub async fn assistant_responses_unsupported_get() -> Response {
    routes::responses_unsupported_get().await
}

#[utoipa::path(
    post,
    path = "/clients/assistant/v1/responses",
    request_body = Value,
    responses((status = 200, body = ResponseObject), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn assistant_create_response(State(state): State<ApiAppState>, body: Bytes) -> Response {
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err = HubError::InvalidRequest(format!(
                "JSON /clients/assistant/v1/responses không hợp lệ: {e}"
            ));
            state.engine.record_preflight_diagnostic(
                ProviderId::Gemini,
                None,
                "unknown",
                "bridge",
                &err.to_string(),
            );
            return err_resp(&err);
        }
    };
    let prepared = state.assistant.prepare_payload(raw);
    routes::execute_responses_flow(
        state,
        prepared,
        false,
        false,
        hub_turn_engine::TurnClientType::Assistant,
    )
    .await
}

#[utoipa::path(
    post,
    path = "/clients/assistant/v1/responses/compact",
    request_body = Value,
    responses((status = 200, body = ResponseObject), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn assistant_compact_response(State(state): State<ApiAppState>, body: Bytes) -> Response {
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err = HubError::InvalidRequest(format!(
                "JSON /clients/assistant/v1/responses/compact không hợp lệ: {e}"
            ));
            state.engine.record_preflight_diagnostic(
                ProviderId::Gemini,
                None,
                "unknown",
                "bridge",
                &err.to_string(),
            );
            return err_resp(&err);
        }
    };
    let prepared = state.assistant.prepare_payload(raw);
    routes::execute_responses_flow(
        state,
        prepared,
        true,
        false,
        hub_turn_engine::TurnClientType::Assistant,
    )
    .await
}

#[utoipa::path(
    post,
    path = "/clients/assistant/v1/images/generations",
    request_body = ImagesGenerateRequest,
    responses((status = 200, body = ImagesResponse))
)]
pub async fn assistant_image_generation(State(state): State<ApiAppState>, body: Bytes) -> Response {
    media::create_image_generation_with_client(
        state,
        body,
        hub_turn_engine::TurnClientType::Assistant,
    )
    .await
}

#[utoipa::path(
    post,
    path = "/clients/assistant/v1/images/edits",
    request_body = ImagesEditRequest,
    responses((status = 200, body = ImagesResponse))
)]
pub async fn assistant_image_edit(
    State(state): State<ApiAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    media::create_image_edit_with_client(
        state,
        headers,
        body,
        hub_turn_engine::TurnClientType::Assistant,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/assistant",
    responses((status = 200, body = AssistantConfigDto))
)]
pub async fn admin_get_assistant(State(state): State<ApiAppState>) -> Response {
    match state.assistant.get_config() {
        Ok(c) => Json(AssistantConfigDto {
            enabled: c.enabled,
            default_model: c.default_model,
            default_reasoning_effort: c.default_reasoning_effort,
            persona_prompt: c.persona_prompt,
            max_history_turns: c.max_history_turns,
            codex_mcp_enabled: c.codex_mcp_enabled,
            memory_enabled: c.memory_enabled,
            skills_enabled: c.skills_enabled,
            security_full_access: c.security_full_access,
            learning_tools_enabled: c.learning_tools_enabled,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/assistant",
    request_body = AssistantConfigDto,
    responses((status = 200, body = AssistantConfigDto))
)]
pub async fn admin_update_assistant(
    State(state): State<ApiAppState>,
    Json(dto): Json<AssistantConfigDto>,
) -> Response {
    let normalized_effort = match dto
        .default_reasoning_effort
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(ref eff) if matches!(eff.as_str(), "low" | "medium" | "high" | "xhigh") => {
            Some(eff.clone())
        }
        Some(other) => {
            return err_resp(&HubError::InvalidRequest(format!(
                "defaultReasoningEffort '{other}' không hợp lệ (chỉ chấp nhận low, medium, high, xhigh)."
            )));
        }
    };
    let cfg = AssistantConfig {
        enabled: dto.enabled,
        default_model: dto.default_model,
        default_reasoning_effort: normalized_effort,
        persona_prompt: dto.persona_prompt,
        max_history_turns: dto.max_history_turns.max(1),
        codex_mcp_enabled: dto.codex_mcp_enabled,
        memory_enabled: dto.memory_enabled,
        skills_enabled: dto.skills_enabled,
        security_full_access: dto.security_full_access,
        learning_tools_enabled: dto.learning_tools_enabled,
    };
    match state.assistant.save_config(&cfg) {
        Ok(()) => Json(AssistantConfigDto {
            enabled: cfg.enabled,
            default_model: cfg.default_model,
            default_reasoning_effort: cfg.default_reasoning_effort,
            persona_prompt: cfg.persona_prompt,
            max_history_turns: cfg.max_history_turns,
            codex_mcp_enabled: cfg.codex_mcp_enabled,
            memory_enabled: cfg.memory_enabled,
            skills_enabled: cfg.skills_enabled,
            security_full_access: cfg.security_full_access,
            learning_tools_enabled: cfg.learning_tools_enabled,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/telegram",
    responses((status = 200, body = TelegramStatusDto))
)]
pub async fn admin_get_telegram(State(state): State<ApiAppState>) -> Json<TelegramStatusDto> {
    let st = state.telegram.status();
    Json(TelegramStatusDto {
        running: st.running,
        enabled: st.enabled,
        has_bot_token: st.has_bot_token,
        allowed_chat_ids: st.allowed_chat_ids,
        default_model: st.default_model,
        processed_messages: st.processed_messages,
        last_error: st.last_error,
    })
}

#[utoipa::path(
    put,
    path = "/admin/telegram",
    request_body = TelegramConfigUpdateRequest,
    responses((status = 200, body = TelegramStatusDto))
)]
pub async fn admin_update_telegram(
    State(state): State<ApiAppState>,
    Json(req): Json<TelegramConfigUpdateRequest>,
) -> Response {
    let mut cfg = match state.telegram.get_config() {
        Ok(c) => c,
        Err(err) => return err_resp(&err),
    };
    cfg.enabled = req.enabled;
    if let Some(tok) = req
        .bot_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.bot_token = tok;
    }
    cfg.allowed_chat_ids = req.allowed_chat_ids;
    cfg.default_model = req.default_model.filter(|s| !s.trim().is_empty());

    if let Err(err) = state.telegram.save_config(&cfg) {
        return err_resp(&err);
    }
    Json(admin_get_telegram(State(state)).await.0).into_response()
}

#[utoipa::path(
    post,
    path = "/admin/telegram/start",
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_start_telegram(State(state): State<ApiAppState>) -> Response {
    match state.telegram.start() {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: "Đã khởi động Telegram Bridge in-process.".to_string(),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/telegram/stop",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_stop_telegram(State(state): State<ApiAppState>) -> Json<AdminActionResponse> {
    state.telegram.stop();
    Json(AdminActionResponse {
        ok: true,
        message: "Đã dừng Telegram Bridge.".to_string(),
        count: None,
    })
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}
