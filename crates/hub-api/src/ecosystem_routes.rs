//! Các route quản trị Chặng 8 (`v1.2`): MCP Servers, Personalization, Skills,
//! Assistant Threads/Audit, Telegram Pairing, Doctor và Codex auto-compact toggle.
//! Toàn bộ nằm dưới middleware `require_admin_bearer`.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hub_assistant::{
    MemoryTab, PersonalizationConfig, SkillItem, SkillsSnapshot, SuggestedSkillDir,
};
use hub_browser_host::{detect_available_browsers, ProfileStore};
use hub_codex_integration::{
    complete_mcp_oauth_flow, delete_mcp_server, detect_external_mcp_sources, get_mcp_oauth_status,
    import_external_mcp_json, import_from_external_source, inspect_codex_integration,
    list_mcp_servers, load_mcp_inspect_cache, logout_mcp_oauth, mask_sensitive_map,
    resolve_codex_config_path, save_mcp_inspect_cache, set_codex_auto_compact_disabled,
    set_mcp_policy, start_mcp_oauth_flow, test_mcp_server_with_hub_home, toggle_mcp_server,
    upsert_mcp_server, ExternalMcpSource, McpCachedInspect, McpOAuthState, McpOAuthStatus,
    McpServerConfig, McpToolPolicy, McpToolSummary, McpTransport, StartMcpOAuthOptions,
};
use hub_core::{HubConfig, HubError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

pub const ROUTE_ADMIN_MCP: &str = "/admin/mcp";
pub const ROUTE_ADMIN_MCP_IMPORT: &str = "/admin/mcp/import";
pub const ROUTE_ADMIN_MCP_EXTERNAL: &str = "/admin/mcp/external-sources";
pub const ROUTE_ADMIN_MCP_IMPORT_SOURCE: &str = "/admin/mcp/import-source";
pub const ROUTE_ADMIN_MCP_OPEN_CONFIG: &str = "/admin/mcp/open-config";
pub const ROUTE_ADMIN_MCP_DELETE: &str = "/admin/mcp/{name}";
pub const ROUTE_ADMIN_MCP_TOGGLE: &str = "/admin/mcp/{name}/toggle";
pub const ROUTE_ADMIN_MCP_POLICY: &str = "/admin/mcp/{name}/policy";
pub const ROUTE_ADMIN_MCP_TEST: &str = "/admin/mcp/{name}/test";
pub const ROUTE_ADMIN_MCP_OAUTH_START: &str = "/admin/mcp/{name}/oauth/start";
pub const ROUTE_ADMIN_MCP_OAUTH_STATUS: &str = "/admin/mcp/{name}/oauth/status";
pub const ROUTE_ADMIN_MCP_OAUTH_COMPLETE: &str = "/admin/mcp/{name}/oauth/complete";
pub const ROUTE_ADMIN_MCP_OAUTH_LOGOUT: &str = "/admin/mcp/{name}/oauth/logout";
pub const ROUTE_ADMIN_MCP_SYSTEM: &str = "/admin/mcp/system";
pub const ROUTE_ADMIN_MCP_ENV_CHECK: &str = "/admin/mcp/env-check";

pub const ROUTE_ADMIN_PERSONALIZATION: &str = "/admin/personalization";

pub const ROUTE_ADMIN_SKILLS: &str = "/admin/skills";
pub const ROUTE_ADMIN_SKILLS_TOGGLE: &str = "/admin/skills/toggle";
pub const ROUTE_ADMIN_SKILLS_DIRS: &str = "/admin/skills/dirs";
pub const ROUTE_ADMIN_SKILLS_SYNC: &str = "/admin/skills/sync-bundled";
pub const ROUTE_ADMIN_SKILLS_OPEN_DIR: &str = "/admin/skills/open-dir";

pub const ROUTE_ADMIN_ASSISTANT_THREADS: &str = "/admin/assistant/threads";
pub const ROUTE_ADMIN_ASSISTANT_THREAD_DELETE: &str = "/admin/assistant/threads/{thread_id}";
pub const ROUTE_ADMIN_ASSISTANT_MEMORY: &str = "/admin/assistant/memory";
pub const ROUTE_ADMIN_ASSISTANT_AUDIT: &str = "/admin/assistant/audit";
pub const ROUTE_ADMIN_ASSISTANT_AGENTS: &str = "/admin/assistant/agents";
pub const ROUTE_ADMIN_ASSISTANT_AGENT_ITEM: &str = "/admin/assistant/agents/{agent_id}";

pub const ROUTE_ADMIN_TG_PAIR_START: &str = "/admin/telegram/pair/start";
pub const ROUTE_ADMIN_TG_PAIR_STATUS: &str = "/admin/telegram/pair/status";
pub const ROUTE_ADMIN_TG_PAIR_CANCEL: &str = "/admin/telegram/pair/cancel";

pub const ROUTE_ADMIN_DOCTOR: &str = "/admin/doctor";
pub const ROUTE_ADMIN_CODEX_AUTO_COMPACT: &str = "/admin/codex/auto-compact";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpToolSummaryDto {
    pub name: String,
    pub description: String,
}

impl From<McpToolSummary> for McpToolSummaryDto {
    fn from(t: McpToolSummary) -> Self {
        Self {
            name: t.name,
            description: t.description,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpCachedInspectDto {
    pub ok: bool,
    pub server_info: Option<String>,
    #[serde(default)]
    pub tools: Vec<McpToolSummaryDto>,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub checked_at_ms: u64,
}

impl From<McpCachedInspect> for McpCachedInspectDto {
    fn from(c: McpCachedInspect) -> Self {
        Self {
            ok: c.ok,
            server_info: c.server_info,
            tools: c.tools.into_iter().map(Into::into).collect(),
            error: c.error,
            latency_ms: c.latency_ms,
            checked_at_ms: c.checked_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthStatusDto {
    /// `none` | `not_logged_in` | `pending` | `connected` | `expired`.
    pub state: String,
    pub expires_at_ms: Option<u64>,
    pub has_refresh_token: bool,
    pub scope: Option<String>,
    pub authorization_server: Option<String>,
    pub pending_auth_url: Option<String>,
    pub pending_redirect_uri: Option<String>,
    pub last_error: Option<String>,
}

impl From<McpOAuthStatus> for McpOAuthStatusDto {
    fn from(s: McpOAuthStatus) -> Self {
        let state = match s.state {
            McpOAuthState::None => "none",
            McpOAuthState::NotLoggedIn => "not_logged_in",
            McpOAuthState::Pending => "pending",
            McpOAuthState::Connected => "connected",
            McpOAuthState::Expired => "expired",
        }
        .to_string();
        Self {
            state,
            expires_at_ms: s.expires_at_ms,
            has_refresh_token: s.has_refresh_token,
            scope: s.scope,
            authorization_server: s.authorization_server,
            pending_auth_url: s.pending_auth_url,
            pending_redirect_uri: s.pending_redirect_uri,
            last_error: s.last_error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthStartRequest {
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub open_browser: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthStartResponse {
    pub server_name: String,
    pub status: McpOAuthStatusDto,
    pub auth_url: String,
    pub redirect_uri: String,
    pub browser_opened: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthCompleteRequest {
    #[serde(default)]
    pub callback_url: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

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
    #[serde(default)]
    pub cwd: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub bearer_token_env_var: Option<String>,
    #[serde(default = "default_policy")]
    pub policy: String,
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub managed_by_hub: bool,
    #[serde(default)]
    pub last_inspect: Option<McpCachedInspectDto>,
    #[serde(default)]
    pub oauth_status: Option<McpOAuthStatusDto>,
}

fn default_true() -> bool {
    true
}

fn default_policy() -> String {
    "ask".to_string()
}

impl McpServerDto {
    fn from_config_masked(
        c: McpServerConfig,
        last_inspect: Option<McpCachedInspect>,
        oauth_status: Option<McpOAuthStatus>,
    ) -> Self {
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
            cwd: c.cwd,
            url: c.url,
            env: mask_sensitive_map(&c.env),
            headers: mask_sensitive_map(&c.headers),
            bearer_token_env_var: c.bearer_token_env_var,
            policy: match c.policy {
                McpToolPolicy::Ask => "ask",
                McpToolPolicy::Allow => "allow",
                McpToolPolicy::Deny => "deny",
            }
            .to_string(),
            timeout_sec: c.timeout_sec,
            managed_by_hub: c.managed_by_hub,
            last_inspect: last_inspect.map(Into::into),
            oauth_status: oauth_status.map(Into::into),
        }
    }
}

impl From<McpServerConfig> for McpServerDto {
    fn from(c: McpServerConfig) -> Self {
        Self::from_config_masked(c, None, None)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerPreviewDto {
    pub name: String,
    pub transport: String,
    pub summary: String,
    pub already_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpSourceDto {
    pub source_id: String,
    pub label: String,
    pub path: String,
    pub servers: Vec<ExternalMcpServerPreviewDto>,
}

impl From<ExternalMcpSource> for ExternalMcpSourceDto {
    fn from(src: ExternalMcpSource) -> Self {
        Self {
            source_id: src.source_id,
            label: src.label,
            path: src.path,
            servers: src
                .servers
                .into_iter()
                .map(|s| ExternalMcpServerPreviewDto {
                    name: s.name,
                    transport: match s.transport {
                        McpTransport::Stdio => "stdio",
                        McpTransport::Http => "http",
                    }
                    .to_string(),
                    summary: s.summary,
                    already_installed: s.already_installed,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExternalMcpSourcesResponse {
    pub object: String,
    pub data: Vec<ExternalMcpSourceDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpImportSourceRequest {
    pub source_id: String,
    #[serde(default)]
    pub server_names: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SkillOpenDirRequest {
    pub path: String,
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
    #[serde(default)]
    pub tool_details: Vec<McpToolSummaryDto>,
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
pub struct SuggestedSkillDirDto {
    pub path: String,
    pub expanded_path: String,
    pub skill_count: usize,
    pub already_added: bool,
}

impl From<SuggestedSkillDir> for SuggestedSkillDirDto {
    fn from(s: SuggestedSkillDir) -> Self {
        Self {
            path: s.path,
            expanded_path: s.expanded_path,
            skill_count: s.skill_count,
            already_added: s.already_added,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshotDto {
    pub skills: Vec<SkillItemDto>,
    pub extra_dirs: Vec<String>,
    pub bundled_dir: String,
    #[serde(default)]
    pub suggested_dirs: Vec<SuggestedSkillDirDto>,
    #[serde(default)]
    pub prompt_preview: String,
}

impl SkillsSnapshotDto {
    fn from_snapshot(s: SkillsSnapshot, prompt_preview: String) -> Self {
        Self {
            skills: s.skills.into_iter().map(Into::into).collect(),
            extra_dirs: s.extra_dirs,
            bundled_dir: s.bundled_dir,
            suggested_dirs: s.suggested_dirs.into_iter().map(Into::into).collect(),
            prompt_preview,
        }
    }
}

impl From<SkillsSnapshot> for SkillsSnapshotDto {
    fn from(s: SkillsSnapshot) -> Self {
        Self::from_snapshot(s, String::new())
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
    #[serde(default)]
    pub source: String,
    pub last_model: String,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub message_count: u64,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_message_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfileDto {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub handle: String,
    pub description: String,
    pub instructions: String,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    pub allow_exec: bool,
    pub allow_delegate: bool,
    #[serde(default)]
    pub enabled_skills: Option<Vec<String>>,
    #[serde(default)]
    pub enabled_mcps: Option<Vec<String>>,
    pub is_default: bool,
    pub telegram_default: bool,
    #[serde(default)]
    pub use_root_memory: bool,
    pub builtin: bool,
}

impl From<hub_assistant::AgentProfile> for AgentProfileDto {
    fn from(a: hub_assistant::AgentProfile) -> Self {
        Self {
            id: a.id,
            name: a.name,
            icon: a.icon,
            handle: a.handle,
            description: a.description,
            instructions: a.instructions,
            default_model: a.default_model,
            default_reasoning_effort: a.default_reasoning_effort,
            allow_exec: a.allow_exec,
            allow_delegate: a.allow_delegate,
            enabled_skills: a.enabled_skills,
            enabled_mcps: a.enabled_mcps,
            is_default: a.is_default,
            telegram_default: a.telegram_default,
            use_root_memory: a.use_root_memory,
            builtin: a.builtin,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssistantAgentsResponse {
    pub object: String,
    pub data: Vec<AgentProfileDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertAgentRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub allow_exec: Option<bool>,
    #[serde(default)]
    pub allow_delegate: Option<bool>,
    #[serde(default)]
    pub enabled_skills: Option<Vec<String>>,
    #[serde(default)]
    pub enabled_mcps: Option<Vec<String>>,
    #[serde(default)]
    pub is_default: Option<bool>,
    #[serde(default)]
    pub telegram_default: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssistantThreadsResponse {
    pub object: String,
    pub data: Vec<AssistantThreadDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMemoryFilesDto {
    pub profile: String,
    pub preferences: String,
    pub notes: String,
    #[serde(default)]
    pub archive: String,
    #[serde(default)]
    pub scope: String,
    pub memory_dir: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MemoryScopeQuery {
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveAssistantMemoryRequest {
    /// `profile` | `preferences` | `playbook` | `notes`.
    pub tab: String,
    pub content: String,
    /// `shared` (mặc định) hoặc `<agent_id>` để lưu vào bộ nhớ riêng của chuyên gia.
    #[serde(default)]
    pub scope: Option<String>,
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
    let cache = load_mcp_inspect_cache(&state.hub_home);
    match list_mcp_servers(&state.hub_home, None) {
        Ok(list) => Json(McpServersListResponse {
            object: "list".to_string(),
            data: list
                .into_iter()
                .map(|c| {
                    let cached = cache.get(&c.name).cloned();
                    let oauth = if c.transport == McpTransport::Http {
                        Some(get_mcp_oauth_status(&state.hub_home, &c.name))
                    } else {
                        None
                    };
                    McpServerDto::from_config_masked(c, cached, oauth)
                })
                .collect(),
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
        cwd: dto.cwd,
        url: dto.url,
        env: dto.env,
        headers: dto.headers,
        bearer_token_env_var: dto.bearer_token_env_var,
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
    let res = test_mcp_server_with_hub_home(&target, Some(&state.hub_home)).await;
    let _ = save_mcp_inspect_cache(&state.hub_home, &res);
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
        tool_details: res.tool_details.into_iter().map(Into::into).collect(),
        error: res.error,
        latency_ms: res.latency_ms,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/mcp/{name}/oauth/start",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    request_body = McpOAuthStartRequest,
    responses((status = 200, body = McpOAuthStartResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_mcp_oauth_start(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
    body: Option<Json<McpOAuthStartRequest>>,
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
    if target.transport != McpTransport::Http {
        return err_resp(&HubError::InvalidRequest(format!(
            "MCP server '{name}' không phải HTTP nên không hỗ trợ OAuth 2.0."
        )));
    }
    let Some(server_url) = target.url.as_deref().filter(|s| !s.trim().is_empty()) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "MCP server '{name}' thiếu URL."
        )));
    };
    let req = body.map(|Json(v)| v).unwrap_or(McpOAuthStartRequest {
        client_id: None,
        client_secret: None,
        scopes: None,
        open_browser: true,
    });
    match start_mcp_oauth_flow(
        &state.hub_home,
        &target.name,
        server_url,
        StartMcpOAuthOptions {
            client_id: req.client_id,
            client_secret: req.client_secret,
            scopes: req.scopes,
            open_browser: req.open_browser,
        },
    )
    .await
    {
        Ok(res) => Json(McpOAuthStartResponse {
            server_name: res.server_name,
            status: res.status.into(),
            auth_url: res.auth_url,
            redirect_uri: res.redirect_uri,
            browser_opened: res.browser_opened,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/mcp/{name}/oauth/status",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    responses((status = 200, body = McpOAuthStatusDto))
)]
pub async fn admin_mcp_oauth_status(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
) -> Response {
    let status = get_mcp_oauth_status(&state.hub_home, &name);
    Json(McpOAuthStatusDto::from(status)).into_response()
}

#[utoipa::path(
    post,
    path = "/admin/mcp/{name}/oauth/complete",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    request_body = McpOAuthCompleteRequest,
    responses((status = 200, body = McpOAuthStatusDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_mcp_oauth_complete(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
    Json(req): Json<McpOAuthCompleteRequest>,
) -> Response {
    match complete_mcp_oauth_flow(
        &state.hub_home,
        &name,
        req.callback_url.as_deref(),
        req.code.as_deref(),
        req.state.as_deref(),
    )
    .await
    {
        Ok(status) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(McpOAuthStatusDto::from(status)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/mcp/{name}/oauth/logout",
    security(("BearerAuth" = [])),
    params(("name" = String, Path)),
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_mcp_oauth_logout(
    State(state): State<ApiAppState>,
    Path(name): Path<String>,
) -> Response {
    match logout_mcp_oauth(&state.hub_home, &name) {
        Ok(removed) => {
            state.assistant.invalidate_mcp_cache().await;
            Json(AdminActionResponse {
                ok: true,
                message: if removed {
                    format!("Đã đăng xuất OAuth cho MCP server '{name}'.")
                } else {
                    format!("Không có phiên OAuth nào đang lưu cho '{name}'.")
                },
                count: None,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/mcp/external-sources",
    security(("BearerAuth" = [])),
    responses((status = 200, body = ExternalMcpSourcesResponse))
)]
pub async fn admin_list_external_mcp(State(state): State<ApiAppState>) -> Response {
    let data = detect_external_mcp_sources(&state.hub_home, None)
        .into_iter()
        .map(Into::into)
        .collect();
    Json(ExternalMcpSourcesResponse {
        object: "list".to_string(),
        data,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/mcp/import-source",
    security(("BearerAuth" = [])),
    request_body = McpImportSourceRequest,
    responses((status = 200, body = McpServersListResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_import_external_mcp_source(
    State(state): State<ApiAppState>,
    Json(req): Json<McpImportSourceRequest>,
) -> Response {
    match import_from_external_source(
        &state.hub_home,
        None,
        &req.source_id,
        req.server_names.as_deref(),
    ) {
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
    post,
    path = "/admin/mcp/open-config",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_open_mcp_config() -> Response {
    let cfg_path = resolve_codex_config_path(None);
    let target = if cfg_path.is_file() {
        cfg_path.clone()
    } else if let Some(parent) = cfg_path.parent().filter(|p| p.is_dir()) {
        parent.to_path_buf()
    } else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Chưa tìm thấy file cấu hình: {}",
            cfg_path.display()
        )));
    };
    match crate::polish_routes::open_path_with_os(&target) {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã mở: {}", target.display()),
            count: None,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpToolDto {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpServerDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub tools: Vec<SystemMcpToolDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpListResponse {
    pub data: Vec<SystemMcpServerDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSystemMcpRequest {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpEnvToolStatusDto {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpEnvCheckResponse {
    pub platform: String,
    pub node: McpEnvToolStatusDto,
    pub npx: McpEnvToolStatusDto,
    pub uvx: McpEnvToolStatusDto,
    pub git: McpEnvToolStatusDto,
}

fn system_mcp_list_dto(assistant: &hub_assistant::AssistantService) -> SystemMcpListResponse {
    SystemMcpListResponse {
        data: assistant
            .list_system_mcp_servers()
            .into_iter()
            .map(|s| SystemMcpServerDto {
                id: s.id,
                name: s.name,
                description: s.description,
                enabled: s.enabled,
                tools: s
                    .tools
                    .into_iter()
                    .map(|t| SystemMcpToolDto {
                        name: t.name,
                        description: t.description,
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn probe_cli_tool(bin: &str) -> McpEnvToolStatusDto {
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.output() {
        Ok(out) if out.status.success() => {
            let ver = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            McpEnvToolStatusDto {
                available: true,
                version: ver,
            }
        }
        _ => McpEnvToolStatusDto {
            available: false,
            version: None,
        },
    }
}

#[utoipa::path(
    get,
    path = "/admin/mcp/system",
    security(("BearerAuth" = [])),
    responses((status = 200, body = SystemMcpListResponse))
)]
pub async fn admin_list_system_mcp(
    State(state): State<ApiAppState>,
) -> Json<SystemMcpListResponse> {
    Json(system_mcp_list_dto(&state.assistant))
}

#[utoipa::path(
    put,
    path = "/admin/mcp/system",
    security(("BearerAuth" = [])),
    request_body = UpdateSystemMcpRequest,
    responses(
        (status = 200, body = SystemMcpListResponse),
        (status = 400, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_update_system_mcp(
    State(state): State<ApiAppState>,
    Json(req): Json<UpdateSystemMcpRequest>,
) -> Response {
    let mut cfg = state.assistant.system_mcp_config();
    match req.id.trim() {
        hub_assistant::SYSTEM_MCP_MEDIA_ID => cfg.media_enabled = req.enabled,
        hub_assistant::SYSTEM_MCP_WEB_ID => cfg.web_enabled = req.enabled,
        hub_assistant::SYSTEM_MCP_SELF_ID => cfg.self_enabled = req.enabled,
        other => {
            return err_resp(&HubError::InvalidRequest(format!(
                "System MCP không hợp lệ: `{other}`"
            )));
        }
    }
    if let Err(err) = state.assistant.save_system_mcp_config(&cfg) {
        return err_resp(&err);
    }
    Json(system_mcp_list_dto(&state.assistant)).into_response()
}

#[utoipa::path(
    get,
    path = "/admin/mcp/env-check",
    security(("BearerAuth" = [])),
    responses((status = 200, body = McpEnvCheckResponse))
)]
pub async fn admin_check_mcp_env() -> Json<McpEnvCheckResponse> {
    let resp = tokio::task::spawn_blocking(|| {
        let npx_bin = if cfg!(windows) { "npx.cmd" } else { "npx" };
        McpEnvCheckResponse {
            platform: std::env::consts::OS.to_string(),
            node: probe_cli_tool("node"),
            npx: probe_cli_tool(npx_bin),
            uvx: probe_cli_tool("uvx"),
            git: probe_cli_tool("git"),
        }
    })
    .await
    .unwrap_or(McpEnvCheckResponse {
        platform: std::env::consts::OS.to_string(),
        node: McpEnvToolStatusDto {
            available: false,
            version: None,
        },
        npx: McpEnvToolStatusDto {
            available: false,
            version: None,
        },
        uvx: McpEnvToolStatusDto {
            available: false,
            version: None,
        },
        git: McpEnvToolStatusDto {
            available: false,
            version: None,
        },
    });
    Json(resp)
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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSkillsQuery {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/admin/skills",
    params(
        ("projectId" = Option<String>, Query, description = "ID dự án đang mở để quét tạm thời skill nội bộ mà không ghi vào cấu hình toàn cục")
    ),
    security(("BearerAuth" = [])),
    responses((status = 200, body = SkillsSnapshotDto))
)]
pub async fn admin_list_skills(
    State(state): State<ApiAppState>,
    Query(query): Query<ListSkillsQuery>,
) -> Response {
    let project_root = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|pid| {
            let store = state.assistant.store()?;
            let proj = store.get_project(pid).ok().flatten()?;
            let path = std::path::PathBuf::from(&proj.root_path);
            (path.is_dir() && !hub_assistant::local_tools::is_path_denied(&path)).then_some(path)
        });
    let mgr = state.assistant.skills();
    match mgr.scan_skills_with_project(project_root.as_deref()) {
        Ok(snap) => {
            let preview = mgr.build_prompt_preview(&snap);
            Json(SkillsSnapshotDto::from_snapshot(snap, preview)).into_response()
        }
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
    let mgr = state.assistant.skills();
    match mgr.toggle_skill(&req.skill_id, req.enabled) {
        Ok(snap) => {
            let preview = mgr.build_prompt_preview(&snap);
            Json(SkillsSnapshotDto::from_snapshot(snap, preview)).into_response()
        }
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
    let mgr = state.assistant.skills();
    let res = match req.action.trim().to_ascii_lowercase().as_str() {
        "add" => mgr.add_dir(&req.path),
        "remove" => mgr.remove_dir(&req.path),
        other => Err(HubError::InvalidRequest(format!(
            "Action '{other}' không hợp lệ (dùng 'add' hoặc 'remove')."
        ))),
    };
    match res {
        Ok(snap) => {
            let preview = mgr.build_prompt_preview(&snap);
            Json(SkillsSnapshotDto::from_snapshot(snap, preview)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/skills/open-dir",
    security(("BearerAuth" = [])),
    request_body = SkillOpenDirRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_open_skill_dir(
    State(state): State<ApiAppState>,
    Json(req): Json<SkillOpenDirRequest>,
) -> Response {
    let target = match state.assistant.skills().resolve_allowed_open_dir(&req.path) {
        Ok(p) => p,
        Err(err) => return err_resp(&err),
    };
    match crate::polish_routes::open_path_with_os(&target) {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã mở thư mục: {}", target.display()),
            count: None,
        })
        .into_response(),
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
    axum::extract::Query(q): axum::extract::Query<crate::assistant_chat_routes::ThreadsFilterQuery>,
) -> Json<AssistantThreadsResponse> {
    let agent_filter = q
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .map(str::to_ascii_lowercase);
    let requested_limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let fetch_limit = if agent_filter.is_some() {
        requested_limit.max(2000)
    } else {
        requested_limit
    };
    let items = if let Some(store) = state.assistant.store() {
        store.list_threads(q.source.as_deref(), q.q.as_deref(), fetch_limit)
    } else {
        state.assistant.list_threads()
    };
    let default_agent_id = state
        .assistant
        .agents()
        .default_desktop_agent()
        .map(|a| a.id)
        .unwrap_or_default();
    let data = items
        .into_iter()
        .filter(|t| {
            let Some(ref af) = agent_filter else {
                return true;
            };
            let eff = t.agent_id.as_deref().unwrap_or(default_agent_id.as_str());
            eff.eq_ignore_ascii_case(af)
        })
        .take(requested_limit)
        .map(|t| AssistantThreadDto {
            thread_id: t.thread_id,
            title: t.title,
            source: t.source,
            last_model: t.last_model,
            reasoning_effort: t.reasoning_effort,
            pinned: t.pinned,
            message_count: t.message_count,
            project_id: t.project_id,
            parent_thread_id: t.parent_thread_id,
            forked_from_message_id: t.forked_from_message_id,
            forked_from_model: t.forked_from_model,
            agent_id: t.agent_id,
            created_at_ms: t.created_at_ms,
            updated_at_ms: t.updated_at_ms,
        })
        .collect();
    Json(AssistantThreadsResponse {
        object: "list".to_string(),
        data,
    })
}

#[utoipa::path(
    delete,
    path = "/admin/assistant/threads/{thread_id}",
    params(("thread_id" = String, Path, description = "ID thread cần xóa")),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_delete_assistant_thread(
    State(state): State<ApiAppState>,
    Path(thread_id): Path<String>,
) -> Response {
    match state.assistant.delete_thread(&thread_id) {
        Ok(true) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã xóa thread '{thread_id}'."),
            count: Some(1),
        })
        .into_response(),
        Ok(false) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy thread '{thread_id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/assistant/memory",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AssistantMemoryFilesDto), (status = 500, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_assistant_memory(
    State(state): State<ApiAppState>,
    axum::extract::Query(q): axum::extract::Query<MemoryScopeQuery>,
) -> Response {
    let scope_label = q
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("shared")
        .to_string();
    let store = match state.assistant.memory_for_scope(q.scope.as_deref()) {
        Ok(s) => s,
        Err(err) => return err_resp(&err),
    };
    match store.read_memories() {
        Ok(files) => Json(AssistantMemoryFilesDto {
            profile: files.profile,
            preferences: files.preferences,
            notes: files.notes,
            archive: store.read_archive(),
            scope: scope_label,
            memory_dir: store.memory_dir().display().to_string(),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/assistant/memory",
    security(("BearerAuth" = [])),
    request_body = SaveAssistantMemoryRequest,
    responses((status = 200, body = AssistantMemoryFilesDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_save_assistant_memory(
    State(state): State<ApiAppState>,
    Json(req): Json<SaveAssistantMemoryRequest>,
) -> Response {
    let Some(tab) = MemoryTab::parse(&req.tab) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Tab bộ nhớ '{}' không hợp lệ (chỉ chấp nhận profile, preferences, playbook, notes).",
            req.tab
        )));
    };
    let scope_label = req
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("shared")
        .to_string();
    let store = match state.assistant.memory_for_scope(req.scope.as_deref()) {
        Ok(s) => s,
        Err(err) => return err_resp(&err),
    };
    if let Err(err) = store.write_memory_file(tab, &req.content) {
        return err_resp(&err);
    }
    if let Some(st) = state.assistant.store() {
        let _ = st.sync_memory_index(true);
    }
    state.assistant.append_audit(
        "admin",
        "save_memory",
        &format!(
            "Cập nhật tệp bộ nhớ {} (scope={scope_label})",
            store.display_file_name(tab)
        ),
        true,
    );
    match store.read_memories() {
        Ok(files) => Json(AssistantMemoryFilesDto {
            profile: files.profile,
            preferences: files.preferences,
            notes: files.notes,
            archive: store.read_archive(),
            scope: scope_label,
            memory_dir: store.memory_dir().display().to_string(),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/assistant/agents",
    security(("BearerAuth" = [])),
    responses((status = 200, body = AssistantAgentsResponse), (status = 500, body = OpenAiErrorEnvelope))
)]
pub async fn admin_list_assistant_agents(State(state): State<ApiAppState>) -> Response {
    match state.assistant.agents().list() {
        Ok(items) => Json(AssistantAgentsResponse {
            object: "list".to_string(),
            data: items.into_iter().map(Into::into).collect(),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/agents",
    security(("BearerAuth" = [])),
    request_body = UpsertAgentRequest,
    responses((status = 200, body = AgentProfileDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_create_assistant_agent(
    State(state): State<ApiAppState>,
    Json(req): Json<UpsertAgentRequest>,
) -> Response {
    match state
        .assistant
        .agents()
        .upsert(hub_assistant::UpsertAgentInput {
            id: req.id,
            name: req.name,
            icon: req.icon,
            handle: req.handle,
            description: req.description,
            instructions: req.instructions,
            default_model: req.default_model,
            default_reasoning_effort: req.default_reasoning_effort,
            allow_exec: req.allow_exec,
            allow_delegate: req.allow_delegate,
            enabled_skills: req.enabled_skills,
            enabled_mcps: req.enabled_mcps,
            is_default: req.is_default,
            telegram_default: req.telegram_default,
        }) {
        Ok(saved) => {
            state.assistant.append_audit(
                "admin",
                "agent_upsert",
                &format!("id={}, name={}", saved.id, saved.name),
                true,
            );
            state.assistant.emit_realtime_event(
                hub_assistant::AssistantRealtimeEvent::AgentsUpdated {
                    action: "created".to_string(),
                    agent_id: saved.id.clone(),
                },
            );
            Json(AgentProfileDto::from(saved)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/assistant/agents/{agent_id}",
    params(("agent_id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = UpsertAgentRequest,
    responses((status = 200, body = AgentProfileDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_assistant_agent(
    State(state): State<ApiAppState>,
    Path(agent_id): Path<String>,
    Json(req): Json<UpsertAgentRequest>,
) -> Response {
    match state
        .assistant
        .agents()
        .upsert(hub_assistant::UpsertAgentInput {
            id: Some(agent_id),
            name: req.name,
            icon: req.icon,
            handle: req.handle,
            description: req.description,
            instructions: req.instructions,
            default_model: req.default_model,
            default_reasoning_effort: req.default_reasoning_effort,
            allow_exec: req.allow_exec,
            allow_delegate: req.allow_delegate,
            enabled_skills: req.enabled_skills,
            enabled_mcps: req.enabled_mcps,
            is_default: req.is_default,
            telegram_default: req.telegram_default,
        }) {
        Ok(saved) => {
            state.assistant.append_audit(
                "admin",
                "agent_upsert",
                &format!("id={}, name={}", saved.id, saved.name),
                true,
            );
            state.assistant.emit_realtime_event(
                hub_assistant::AssistantRealtimeEvent::AgentsUpdated {
                    action: "updated".to_string(),
                    agent_id: saved.id.clone(),
                },
            );
            Json(AgentProfileDto::from(saved)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/assistant/agents/{agent_id}",
    params(("agent_id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_delete_assistant_agent(
    State(state): State<ApiAppState>,
    Path(agent_id): Path<String>,
) -> Response {
    match state.assistant.delete_agent(&agent_id) {
        Ok(true) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã xóa chuyên gia '{agent_id}'."),
            count: Some(1),
        })
        .into_response(),
        Ok(false) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy chuyên gia '{agent_id}'."
        ))),
        Err(err) => err_resp(&err),
    }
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
