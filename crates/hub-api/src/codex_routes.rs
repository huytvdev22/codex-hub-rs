//! Các endpoint `/admin/codex/*` quản lý tích hợp `~/.codex/config.toml` (được bảo vệ bởi Bearer Auth).

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_codex_integration::{
    connect_codex_route, disconnect_codex_route, inspect_codex_integration, set_subagent_protocol,
    ConnectCodexOptions, SubagentProtocol,
};
use hub_core::{HubConfig, HubError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub const ROUTE_ADMIN_CODEX_STATUS: &str = "/admin/codex/status";
pub const ROUTE_ADMIN_CODEX_CONNECT: &str = "/admin/codex/connect";
pub const ROUTE_ADMIN_CODEX_DISCONNECT: &str = "/admin/codex/disconnect";
pub const ROUTE_ADMIN_CODEX_SUBAGENTS: &str = "/admin/codex/subagents";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodexIntegrationStatusDto {
    pub connected: bool,
    pub journal_active: bool,
    pub config_path: String,
    pub config_exists: bool,
    pub current_base_url: Option<String>,
    pub expected_base_url: String,
    pub model_provider: Option<String>,
    pub subagent_protocol: String,
    pub interrupt_hook_installed: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectCodexRequest {
    #[serde(default)]
    pub replace_existing_route: bool,
    pub subagent_protocol: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetSubagentProtocolRequest {
    /// `compatibility-v1` hoặc `native`.
    pub protocol: String,
}

fn default_base_url(state: &ApiAppState) -> String {
    let cfg = HubConfig::load_or_default(&state.hub_home).unwrap_or_default();
    format!("http://{}:{}/v1", cfg.host, cfg.port)
}

fn to_dto(s: hub_codex_integration::CodexIntegrationStatus) -> CodexIntegrationStatusDto {
    CodexIntegrationStatusDto {
        connected: s.connected,
        journal_active: s.journal_active,
        config_path: s.config_path,
        config_exists: s.config_exists,
        current_base_url: s.current_base_url,
        expected_base_url: s.expected_base_url,
        model_provider: s.model_provider,
        subagent_protocol: s.subagent_protocol.as_str().to_string(),
        interrupt_hook_installed: s.interrupt_hook_installed,
        warning: s.warning,
    }
}

#[utoipa::path(
    get,
    path = "/admin/codex/status",
    security(("BearerAuth" = [])),
    responses((status = 200, body = CodexIntegrationStatusDto))
)]
pub async fn admin_codex_status(State(state): State<ApiAppState>) -> Response {
    let expected = default_base_url(&state);
    match inspect_codex_integration(&state.hub_home, None, &expected) {
        Ok(s) => Json(to_dto(s)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/codex/connect",
    security(("BearerAuth" = [])),
    request_body = ConnectCodexRequest,
    responses((status = 200, body = CodexIntegrationStatusDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_codex_connect(
    State(state): State<ApiAppState>,
    Json(req): Json<ConnectCodexRequest>,
) -> Response {
    let protocol = match req.subagent_protocol.as_deref() {
        Some(raw) => match SubagentProtocol::parse(raw) {
            Some(p) => p,
            None => {
                return err_resp(&HubError::InvalidRequest(format!(
                    "subagent_protocol '{raw}' không hợp lệ (dùng 'compatibility-v1' hoặc 'native')"
                )))
            }
        },
        None => SubagentProtocol::CompatibilityV1,
    };
    let base_url = default_base_url(&state);
    match connect_codex_route(
        &state.hub_home,
        None,
        ConnectCodexOptions {
            base_url,
            replace_existing_route: req.replace_existing_route,
            subagent_protocol: protocol,
            runtime_binary_for_hook: std::env::current_exe().ok(),
        },
    ) {
        Ok(s) => Json(to_dto(s)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/codex/disconnect",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_codex_disconnect(State(state): State<ApiAppState>) -> Response {
    match disconnect_codex_route(&state.hub_home, None) {
        Ok(disconnected) => Json(AdminActionResponse {
            ok: true,
            message: if disconnected {
                "Đã gỡ route khỏi ~/.codex/config.toml và khôi phục cấu hình cũ.".to_string()
            } else {
                "Codex CLI hiện chưa gắn route được quản lý.".to_string()
            },
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/codex/subagents",
    security(("BearerAuth" = [])),
    request_body = SetSubagentProtocolRequest,
    responses((status = 200, body = CodexIntegrationStatusDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_codex_subagents(
    State(state): State<ApiAppState>,
    Json(req): Json<SetSubagentProtocolRequest>,
) -> Response {
    let Some(protocol) = SubagentProtocol::parse(&req.protocol) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "protocol '{}' không hợp lệ (dùng 'compatibility-v1' hoặc 'native')",
            req.protocol
        )));
    };
    let expected = default_base_url(&state);
    match set_subagent_protocol(&state.hub_home, None, protocol, &expected) {
        Ok(s) => Json(to_dto(s)).into_response(),
        Err(err) => err_resp(&err),
    }
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}
