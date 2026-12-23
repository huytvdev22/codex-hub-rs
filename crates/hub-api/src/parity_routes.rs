//! Các endpoint Full Parity v1.0: Export/Import `.codexprofiles`, Assistant API (`/clients/assistant/v1/*`),
//! và quản trị Assistant / Telegram Bridge in-process (`/admin/assistant`, `/admin/telegram*`).

use crate::media;
use crate::routes;
use crate::schema::{
    hub_error_to_http, AdminActionResponse, ImagesEditRequest, ImagesGenerateRequest,
    ImagesResponse, ModelsListResponse, OpenAiErrorEnvelope, ResponseObject,
};
use crate::ApiAppState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_assistant::AssistantConfig;
use hub_browser_host::{
    export_profiles_bundle_with_cookies, import_profiles_bundle_with_cookies,
    PortableWebviewCookie, ProfileStore,
};
use hub_core::{HubError, ProviderId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use utoipa::ToSchema;

pub const ROUTE_ADMIN_PROFILES_EXPORT: &str = "/admin/profiles/export";
pub const ROUTE_ADMIN_PROFILES_IMPORT: &str = "/admin/profiles/import";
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
    let filter_provider = match req.provider.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match ProviderId::parse_slug(raw) {
            Some(p) => Some(p),
            None => {
                return err_resp(&HubError::InvalidRequest(format!(
                    "Provider '{raw}' không hợp lệ"
                )))
            }
        },
        None => None,
    };
    let mut webview_cookies: HashMap<(ProviderId, String), Vec<PortableWebviewCookie>> =
        HashMap::new();
    if let Some(ctrl) = state.chrome_host.as_ref() {
        let store = ProfileStore::new(&state.hub_home);
        if let Ok(mut profiles) = store.list_profiles(filter_provider) {
            if let Some(pid) = req
                .profile_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let want = pid.to_ascii_lowercase();
                profiles.retain(|p| p.id.to_ascii_lowercase() == want);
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
        }
    }
    match export_profiles_bundle_with_cookies(
        &state.hub_home,
        filter_provider,
        req.profile_id.as_deref(),
        &req.password,
        &webview_cookies,
    ) {
        Ok(res) => Json(ExportProfilesResponse {
            ok: true,
            profile_count: res.profile_count,
            file_count: res.file_count,
            webview_cookie_count: res.webview_cookie_count,
            filename: "codex-hub-backup.codexprofiles".to_string(),
            b64_bundle: BASE64_STANDARD.encode(&res.encrypted_bytes),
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
    match import_profiles_bundle_with_cookies(&state.hub_home, &bytes, &req.password, req.overwrite)
    {
        Ok((s, cookie_batches)) => {
            let mut webview_cookies_imported = 0usize;
            if let Some(ctrl) = state.chrome_host.as_ref() {
                for (provider, profile_id, cookies) in cookie_batches {
                    match ctrl
                        .import_profile_webview_cookies(provider, &profile_id, &cookies)
                        .await
                    {
                        Ok(n) => webview_cookies_imported += n,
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
            Json(ImportProfilesResponse {
                ok: true,
                imported_profiles: s.imported_profiles,
                skipped_profiles: s.skipped_profiles,
                files_written: s.files_written,
                webview_cookies_imported,
            })
            .into_response()
        }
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
pub async fn assistant_create_response(
    State(state): State<ApiAppState>,
    Json(raw): Json<Value>,
) -> Response {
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
pub async fn assistant_compact_response(
    State(state): State<ApiAppState>,
    Json(raw): Json<Value>,
) -> Response {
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
pub async fn assistant_image_generation(
    state: State<ApiAppState>,
    req: Json<ImagesGenerateRequest>,
) -> Response {
    media::create_image_generation(state, req).await
}

#[utoipa::path(
    post,
    path = "/clients/assistant/v1/images/edits",
    request_body = ImagesEditRequest,
    responses((status = 200, body = ImagesResponse))
)]
pub async fn assistant_image_edit(
    state: State<ApiAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    media::create_image_edit(state, headers, body).await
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
