//! Các route quản trị Chặng 8 (`v1.2`): MCP Servers, Personalization, Skills,
//! Assistant Threads/Audit, Telegram Pairing, Doctor và Codex auto-compact toggle.
//! Toàn bộ nằm dưới middleware `require_admin_bearer`.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_assistant::{PersonalizationConfig, SkillItem, SkillsSnapshot};
use hub_browser_host::{detect_available_browsers, ProfileStore};
use hub_codex_integration::{
    delete_mcp_server, import_external_mcp_json, inspect_codex_integration, list_mcp_servers,
    set_codex_auto_compact_disabled, set_mcp_policy, test_mcp_server, toggle_mcp_server,
    upsert_mcp_server, McpServerConfig, McpToolPolicy, McpTransport,
};
use hub_core::{HubConfig, HubError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

pub const ROUTE_ADMIN_MCP: &str = "/admin/mcp";
pub const ROUTE_ADMIN_MCP_IMPORT: &str = "/admin/mcp/import";
pub const ROUTE_ADMIN_MCP_DELETE: &str = "/admin/mcp/{name}";
pub const ROUTE_ADMIN_MCP_TOGGLE: &str = "/admin/mcp/{name}/toggle";
pub const ROUTE_ADMIN_MCP_POLICY: &str = "/admin/mcp/{name}/policy";
pub const ROUTE_ADMIN_MCP_TEST: &str = "/admin/mcp/{name}/test";

pub const ROUTE_ADMIN_PERSONALIZATION: &str = "/admin/personalization";

pub const ROUTE_ADMIN_SKILLS: &str = "/admin/skills";
pub const ROUTE_ADMIN_SKILLS_TOGGLE: &str = "/admin/skills/toggle";
pub const ROUTE_ADMIN_SKILLS_DIRS: &str = "/admin/skills/dirs";
pub const ROUTE_ADMIN_SKILLS_SYNC: &str = "/admin/skills/sync-bundled";

pub const ROUTE_ADMIN_ASSISTANT_THREADS: &str = "/admin/assistant/threads";
pub const ROUTE_ADMIN_ASSISTANT_AUDIT: &str = "/admin/assistant/audit";

pub const ROUTE_ADMIN_TG_PAIR_START: &str = "/admin/telegram/pair/start";
pub const ROUTE_ADMIN_TG_PAIR_STATUS: &str = "/admin/telegram/pair/status";
pub const ROUTE_ADMIN_TG_PAIR_CANCEL: &str = "/admin/telegram/pair/cancel";

pub const ROUTE_ADMIN_DOCTOR: &str = "/admin/doctor";
pub const ROUTE_ADMIN_CODEX_AUTO_COMPACT: &str = "/admin/codex/auto-compact";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpServerDto {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub transport: String,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_policy")]
    pub policy: String,
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub managed_by_hub: bool,
}

fn default_true() -> bool {
    true
}

fn default_policy() -> String {
    "ask".to_string()
}

impl From<McpServerConfig> for McpServerDto {
    fn from(c: McpServerConfig) -> Self {
        Self {
            name: c.name,
            enabled: c.enabled,
            transport: match c.transport {
                McpTransport::Stdio => "stdio",
                McpTransport::Http => "http",
            }
            .to_string(),
            command: c.command,
            args: c.args,
            url: c.url,
            env: c.env,
            headers: c.headers,
            policy: match c.policy {
                McpToolPolicy::Ask => "ask",
                McpToolPolicy::Allow => "allow",
                McpToolPolicy::Deny => "deny",
            }
            .to_string(),
            timeout_sec: c.timeout_sec,
            managed_by_hub: c.managed_by_hub,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct McpServersListResponse {
    pub object: String,
    pub data: Vec<McpServerDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct McpToggleRequest {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct McpPolicyRequest {
    pub policy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpImportRequest {
    pub raw_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpInspectResultDto {
    pub ok: bool,
    pub server_name: String,
    pub transport: String,
    pub server_info: Option<String>,
    pub tools: Vec<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PersonalizationDto {
    pub user_name: String,
    pub preferred_language: String,
    pub tone: String,
    pub custom_instructions: String,
    pub memory_hint: String,
    pub memory_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillItemDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: String,
    pub source: String,
    pub enabled: bool,
    pub bundled: bool,
}

impl From<SkillItem> for SkillItemDto {
    fn from(s: SkillItem) -> Self {
        Self {
            id: s.id,
            name: s.name,
            description: s.description,
            path: s.path,
            source: s.source,
            enabled: s.enabled,
            bundled: s.bundled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshotDto {
    pub skills: Vec<SkillItemDto>,
    pub extra_dirs: Vec<String>,
    pub bundled_dir: String,
}

impl From<SkillsSnapshot> for SkillsSnapshotDto {
    fn from(s: SkillsSnapshot) -> Self {
        Self {
            skills: s.skills.into_iter().map(Into::into).collect(),
            extra_dirs: s.extra_dirs,
            bundled_dir: s.bundled_dir,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillToggleRequest {
    pub skill_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SkillDirRequest {
    /// `add` hoặc `remove`.
    pub action: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantThreadDto {
    pub thread_id: String,
    pub title: String,
    pub last_model: String,
    pub message_count: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssistantThreadsResponse {
    pub object: String,
    pub data: Vec<AssistantThreadDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAuditDto {
    pub id: String,
    pub timestamp_ms: u64,
    pub source: String,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssistantAuditResponse {
    pub object: String,
    pub data: Vec<AssistantAuditDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TelegramPairingDto {
    pub active: bool,
    pub code: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub paired_chat_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReportDto {
    pub ok: bool,
    pub os: String,
    pub hub_home: String,
    pub browser_count: usize,
    pub profile_count: usize,
    pub codex_connected: bool,
    pub codex_config_path: String,
    pub active_turns: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AutoCompactRequest {
    pub disabled: bool,
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

fn parse_policy(raw: &str) -> McpToolPolicy {
    match raw.trim().to_ascii_lowercase().as_str() {
        "allow" => McpToolPolicy::Allow,
        "deny" => McpToolPolicy::Deny,
        _ => McpToolPolicy::Ask,
    }
}

fn parse_transport(raw: &str) -> McpTransport {
    if raw.trim().eq_ignore_ascii_case("http") {
        McpTransport::Http
    } else {
        McpTransport::Stdio
    }
}

#[utoipa::path(
    get,
    path = "/admin/mcp",
    security(("BearerAuth" = [])),
    responses((status = 200, body = McpServersListResponse))
)]
pub async fn admin_list_mcp(State(state): State<ApiAppState>) -> Response {
    match list_mcp_servers(&state.hub_home, None) {
        Ok(list) => Json(McpServersListResponse {
            object: "list".to_string(),
            data: list.into_iter().map(Into::into).collect(),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/mcp",
    security(("BearerAuth" = [])),
    request_body = McpServerDto,
    responses((status = 200, body = McpServerDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_upsert_mcp(
    State(state): State<ApiAppState>,
    Json(dto): Json<McpServerDto>,
) -> Response {
    let cfg = McpServerConfig {
        name: dto.name,
        enabled: dto.enabled,
        transport: parse_transport(&dto.transport),
        command: dto.command,
        args: dto.args,
        url: dto.url,
        env: dto.env,
        headers: dto.headers,
        policy: parse_policy(&dto.policy),
        timeout_sec: dto.timeout_sec,
        managed_by_hub: true,
    };
    match upsert_mcp_server(&state.hub_home, None, cfg) {
        Ok(saved) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(McpServerDto::from(saved)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/mcp/{name}",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_delete_mcp(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
) -> Response {
    match delete_mcp_server(&state.hub_home, None, &name) {
        Ok(removed) => {
            if removed {
                state.assistant.invalidate_mcp_cache().await;
            }
            Json(AdminActionResponse {
                ok: removed,
                message: if removed {
                    format!("Đã xóa MCP server '{name}'.")
                } else {
                    format!("Không tìm thấy MCP server '{name}'.")
                },
                count: None,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/mcp/{name}/toggle",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    request_body = McpToggleRequest,
    responses((status = 200, body = McpServerDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_toggle_mcp(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
    Json(req): Json<McpToggleRequest>,
) -> Response {
    match toggle_mcp_server(&state.hub_home, None, &name, req.enabled) {
        Ok(saved) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(McpServerDto::from(saved)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/mcp/{name}/policy",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    request_body = McpPolicyRequest,
    responses((status = 200, body = McpServerDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_policy_mcp(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
    Json(req): Json<McpPolicyRequest>,
) -> Response {
    match set_mcp_policy(&state.hub_home, None, &name, parse_policy(&req.policy)) {
        Ok(saved) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(McpServerDto::from(saved)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/mcp/{name}/test",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    responses((status = 200, body = McpInspectResultDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_test_mcp(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
) -> Response {
    let list = match list_mcp_servers(&state.hub_home, None) {
        Ok(l) => l,
        Err(err) => return err_resp(&err),
    };
    let Some(target) = list.into_iter().find(|s| s.name == name) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy MCP server '{name}'."
        )));
    };
    let res = test_mcp_server(&target).await;
    Json(McpInspectResultDto {
        ok: res.ok,
        server_name: res.server_name,
        transport: match res.transport {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
        }
        .to_string(),
        server_info: res.server_info,
        tools: res.tools,
        error: res.error,
        latency_ms: res.latency_ms,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/mcp/import",
    security(("BearerAuth" = [])),
    request_body = McpImportRequest,
    responses((status = 200, body = McpServersListResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_import_mcp(
    State(state): State<ApiAppState>,
    Json(req): Json<McpImportRequest>,
) -> Response {
    match import_external_mcp_json(&state.hub_home, None, &req.raw_json) {
        Ok(list) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(McpServersListResponse {
                object: "list".to_string(),
                data: list.into_iter().map(Into::into).collect(),
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/personalization",
    security(("BearerAuth" = [])),
    responses((status = 200, body = PersonalizationDto))
)]
pub async fn admin_get_personalization(State(state): State<ApiAppState>) -> Response {
    match state.assistant.personalization().load() {
        Ok(c) => Json(PersonalizationDto {
            user_name: c.user_name,
            preferred_language: c.preferred_language,
            tone: c.tone,
            custom_instructions: c.custom_instructions,
            memory_hint: c.memory_hint,
            memory_enabled: c.memory_enabled,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/personalization",
    security(("BearerAuth" = [])),
    request_body = PersonalizationDto,
    responses((status = 200, body = PersonalizationDto))
)]
pub async fn admin_update_personalization(
    State(state): State<ApiAppState>,
    Json(dto): Json<PersonalizationDto>,
) -> Response {
    let cfg = PersonalizationConfig {
        user_name: dto.user_name,
        preferred_language: dto.preferred_language,
        tone: dto.tone,
        custom_instructions: dto.custom_instructions,
        memory_hint: dto.memory_hint,
        memory_enabled: dto.memory_enabled,
    };
    match state.assistant.personalization().save(&cfg) {
        Ok(()) => Json(PersonalizationDto {
            user_name: cfg.user_name,
            preferred_language: cfg.preferred_language,
            tone: cfg.tone,
            custom_instructions: cfg.custom_instructions,
            memory_hint: cfg.memory_hint,
            memory_enabled: cfg.memory_enabled,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/skills",
    security(("BearerAuth" = [])),
    responses((status = 200, body = SkillsSnapshotDto))
)]
pub async fn admin_list_skills(State(state): State<ApiAppState>) -> Response {
    match state.assistant.skills().scan_skills() {
        Ok(snap) => Json(SkillsSnapshotDto::from(snap)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/skills/toggle",
    security(("BearerAuth" = [])),
    request_body = SkillToggleRequest,
    responses((status = 200, body = SkillsSnapshotDto))
)]
pub async fn admin_toggle_skill(
    State(state): State<ApiAppState>,
    Json(req): Json<SkillToggleRequest>,
) -> Response {
    match state
        .assistant
        .skills()
        .toggle_skill(&req.skill_id, req.enabled)
    {
        Ok(snap) => Json(SkillsSnapshotDto::from(snap)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/skills/dirs",
    security(("BearerAuth" = [])),
    request_body = SkillDirRequest,
    responses((status = 200, body = SkillsSnapshotDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_manage_skill_dirs(
    State(state): State<ApiAppState>,
    Json(req): Json<SkillDirRequest>,
) -> Response {
    let res = match req.action.trim().to_ascii_lowercase().as_str() {
        "add" => state.assistant.skills().add_dir(&req.path),
        "remove" => state.assistant.skills().remove_dir(&req.path),
        other => Err(HubError::InvalidRequest(format!(
            "Action '{other}' không hợp lệ (dùng 'add' hoặc 'remove')."
        ))),
    };
    match res {
        Ok(snap) => Json(SkillsSnapshotDto::from(snap)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/skills/sync-bundled",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_sync_bundled_skills(State(state): State<ApiAppState>) -> Response {
    match state.assistant.skills().sync_bundled_skills(false) {
        Ok(written) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã đồng bộ {} bundled skill mới.", written.len()),
            count: Some(written.len()),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/assistant/threads",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AssistantThreadsResponse))
)]
pub async fn admin_assistant_threads(
    State(state): State<ApiAppState>,
) -> Json<AssistantThreadsResponse> {
    let data = state
        .assistant
        .list_threads()
        .into_iter()
        .map(|t| AssistantThreadDto {
            thread_id: t.thread_id,
            title: t.title,
            last_model: t.last_model,
            message_count: t.message_count,
            updated_at_ms: t.updated_at_ms,
        })
        .collect();
    Json(AssistantThreadsResponse {
        object: "list".to_string(),
        data,
    })
}

#[utoipa::path(
    get,
    path = "/admin/assistant/audit",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AssistantAuditResponse))
)]
pub async fn admin_assistant_audit(
    State(state): State<ApiAppState>,
) -> Json<AssistantAuditResponse> {
    let data = state
        .assistant
        .list_audit(100)
        .into_iter()
        .map(|a| AssistantAuditDto {
            id: a.id,
            timestamp_ms: a.timestamp_ms,
            source: a.source,
            action: a.action,
            detail: a.detail,
            ok: a.ok,
        })
        .collect();
    Json(AssistantAuditResponse {
        object: "list".to_string(),
        data,
    })
}

#[utoipa::path(
    post,
    path = "/admin/telegram/pair/start",
    security(("BearerAuth" = [])),
    responses((status = 200, body = TelegramPairingDto))
)]
pub async fn admin_tg_pair_start(State(state): State<ApiAppState>) -> Json<TelegramPairingDto> {
    let st = state.telegram.start_pairing();
    Json(TelegramPairingDto {
        active: st.active,
        code: st.code,
        expires_at_ms: st.expires_at_ms,
        paired_chat_id: st.paired_chat_id,
    })
}

#[utoipa::path(
    get,
    path = "/admin/telegram/pair/status",
    security(("BearerAuth" = [])),
    responses((status = 200, body = TelegramPairingDto))
)]
pub async fn admin_tg_pair_status(State(state): State<ApiAppState>) -> Json<TelegramPairingDto> {
    let st = state.telegram.pairing_status();
    Json(TelegramPairingDto {
        active: st.active,
        code: st.code,
        expires_at_ms: st.expires_at_ms,
        paired_chat_id: st.paired_chat_id,
    })
}

#[utoipa::path(
    post,
    path = "/admin/telegram/pair/cancel",
    security(("BearerAuth" = [])),
    responses((status = 200, body = TelegramPairingDto))
)]
pub async fn admin_tg_pair_cancel(State(state): State<ApiAppState>) -> Json<TelegramPairingDto> {
    let st = state.telegram.cancel_pairing();
    Json(TelegramPairingDto {
        active: st.active,
        code: st.code,
        expires_at_ms: st.expires_at_ms,
        paired_chat_id: st.paired_chat_id,
    })
}

#[utoipa::path(
    get,
    path = "/admin/doctor",
    security(("BearerAuth" = [])),
    responses((status = 200, body = DoctorReportDto))
)]
pub async fn admin_doctor(State(state): State<ApiAppState>) -> Json<DoctorReportDto> {
    let browsers = detect_available_browsers(&state.hub_home);
    let profiles = ProfileStore::new(&state.hub_home)
        .list_profiles(None)
        .unwrap_or_default();
    let cfg = HubConfig::load_or_default(&state.hub_home).unwrap_or_default();
    let base_url = format!("http://{}:{}/v1", cfg.host, cfg.port);
    let codex = inspect_codex_integration(&state.hub_home, None, &base_url).ok();

    let mut warnings = Vec::new();
    if browsers.is_empty() {
        warnings.push("Chưa tìm thấy trình duyệt Chromium nào (Chrome/Edge/Brave/CfT).".into());
    }
    if profiles.is_empty() {
        warnings.push("Chưa có profile trình duyệt nào được tạo.".into());
    }
    if let Some(ref c) = codex {
        if let Some(ref w) = c.warning {
            warnings.push(w.clone());
        }
    }

    Json(DoctorReportDto {
        ok: warnings.is_empty(),
        os: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        hub_home: state.hub_home.display().to_string(),
        browser_count: browsers.len(),
        profile_count: profiles.len(),
        codex_connected: codex.as_ref().is_some_and(|c| c.connected),
        codex_config_path: codex.map(|c| c.config_path).unwrap_or_default(),
        active_turns: state.engine.active_turn_ids().len(),
        warnings,
    })
}

#[utoipa::path(
    put,
    path = "/admin/codex/auto-compact",
    security(("BearerAuth" = [])),
    request_body = AutoCompactRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_codex_auto_compact(
    State(state): State<ApiAppState>,
    Json(req): Json<AutoCompactRequest>,
) -> Response {
    if let Err(err) = set_codex_auto_compact_disabled(None, req.disabled) {
        return err_resp(&err);
    }
    if let Ok(mut cfg) = HubConfig::load_or_default(&state.hub_home) {
        cfg.disable_codex_auto_compact = req.disabled;
        let _ = cfg.save(&state.hub_home);
    }
    Json(AdminActionResponse {
        ok: true,
        message: if req.disabled {
            "Đã tắt Codex auto-compact trong ~/.codex/config.toml."
        } else {
            "Đã bật lại Codex auto-compact mặc định."
        }
        .to_string(),
        count: None,
    })
    .into_response()
}
