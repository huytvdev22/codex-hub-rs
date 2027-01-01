//! Khai báo đầy đủ routes Axum + `#[utoipa::path]` (một nguồn chân lý cho OpenAPI 3.0.3).

use crate::admin_extra::{
    self, ROUTE_ADMIN_BROWSERS, ROUTE_ADMIN_BROWSERS_INSTALL, ROUTE_ADMIN_DIAGNOSTICS,
    ROUTE_ADMIN_PERFORMANCE, ROUTE_ADMIN_PROFILES, ROUTE_ADMIN_PROFILE_DELETE,
    ROUTE_ADMIN_PROFILE_IMAGE_GEN, ROUTE_ADMIN_PROFILE_LOGIN, ROUTE_ADMIN_PROFILE_LOGIN_COMPLETE,
    ROUTE_ADMIN_PROFILE_PAUSE, ROUTE_ADMIN_PROFILE_RESUME, ROUTE_ADMIN_PROFILE_WINDOW_MODE,
    ROUTE_ADMIN_SETTINGS,
};
use crate::assistant_chat_routes::{
    self, ROUTE_ADMIN_ASST_ASYNC_JOBS, ROUTE_ADMIN_ASST_ASYNC_JOB_CANCEL,
    ROUTE_ADMIN_ASST_CHAT_SEND, ROUTE_ADMIN_ASST_CHAT_STOP, ROUTE_ADMIN_ASST_MEDIA,
    ROUTE_ADMIN_ASST_MEMORY_REMEMBER, ROUTE_ADMIN_ASST_MEMORY_SEARCH, ROUTE_ADMIN_ASST_SCHEDULES,
    ROUTE_ADMIN_ASST_SCHEDULE_ITEM, ROUTE_ADMIN_ASST_SCHEDULE_RUN,
    ROUTE_ADMIN_ASST_SCHEDULE_TOGGLE, ROUTE_ADMIN_ASST_SIDE_QUESTION,
    ROUTE_ADMIN_ASST_SIDE_QUESTION_PROMOTE, ROUTE_ADMIN_ASST_THREAD_CREATE,
    ROUTE_ADMIN_ASST_THREAD_FORK, ROUTE_ADMIN_ASST_THREAD_MESSAGES, ROUTE_ADMIN_ASST_THREAD_PATCH,
};
use crate::codex_routes::{
    self, CodexIntegrationStatusDto, ConnectCodexRequest, SetSubagentProtocolRequest,
    ROUTE_ADMIN_CODEX_CONNECT, ROUTE_ADMIN_CODEX_DISCONNECT, ROUTE_ADMIN_CODEX_STATUS,
    ROUTE_ADMIN_CODEX_SUBAGENTS,
};
use crate::dashboard_routes::{
    self, DashboardAlertDto, DashboardAssistantDto, DashboardGatewayDto, DashboardLiveTurnDto,
    DashboardProfileHealthDto, DashboardRecentEventDto, DashboardResourcesDto,
    DashboardSnapshotDto, DashboardTodayStatsDto, ROUTE_ADMIN_DASHBOARD_EVENTS,
    ROUTE_ADMIN_DASHBOARD_SNAPSHOT,
};
use crate::ecosystem_routes::{
    self, AgentProfileDto, AssistantAgentsResponse, AssistantAuditDto, AssistantAuditResponse,
    AssistantMemoryFilesDto, AssistantThreadDto, AssistantThreadsResponse, AutoCompactRequest,
    DoctorReportDto, ExternalMcpServerPreviewDto, ExternalMcpSourceDto, ExternalMcpSourcesResponse,
    McpCachedInspectDto, McpImportRequest, McpImportSourceRequest, McpInspectResultDto,
    McpOAuthCompleteRequest, McpOAuthStartRequest, McpOAuthStartResponse, McpOAuthStatusDto,
    McpPolicyRequest, McpServerDto, McpServersListResponse, McpToggleRequest, McpToolSummaryDto,
    PersonalizationDto, SaveAssistantMemoryRequest, SkillDirRequest, SkillItemDto,
    SkillOpenDirRequest, SkillToggleRequest, SkillsSnapshotDto, SuggestedSkillDirDto,
    TelegramPairingDto, UpsertAgentRequest, ROUTE_ADMIN_ASSISTANT_AGENTS,
    ROUTE_ADMIN_ASSISTANT_AGENT_ITEM, ROUTE_ADMIN_ASSISTANT_AUDIT, ROUTE_ADMIN_ASSISTANT_MEMORY,
    ROUTE_ADMIN_ASSISTANT_THREADS, ROUTE_ADMIN_ASSISTANT_THREAD_DELETE,
    ROUTE_ADMIN_CODEX_AUTO_COMPACT, ROUTE_ADMIN_DOCTOR, ROUTE_ADMIN_MCP, ROUTE_ADMIN_MCP_DELETE,
    ROUTE_ADMIN_MCP_EXTERNAL, ROUTE_ADMIN_MCP_IMPORT, ROUTE_ADMIN_MCP_IMPORT_SOURCE,
    ROUTE_ADMIN_MCP_OAUTH_COMPLETE, ROUTE_ADMIN_MCP_OAUTH_LOGOUT, ROUTE_ADMIN_MCP_OAUTH_START,
    ROUTE_ADMIN_MCP_OAUTH_STATUS, ROUTE_ADMIN_MCP_OPEN_CONFIG, ROUTE_ADMIN_MCP_POLICY,
    ROUTE_ADMIN_MCP_TEST, ROUTE_ADMIN_MCP_TOGGLE, ROUTE_ADMIN_PERSONALIZATION, ROUTE_ADMIN_SKILLS,
    ROUTE_ADMIN_SKILLS_DIRS, ROUTE_ADMIN_SKILLS_OPEN_DIR, ROUTE_ADMIN_SKILLS_SYNC,
    ROUTE_ADMIN_SKILLS_TOGGLE, ROUTE_ADMIN_TG_PAIR_CANCEL, ROUTE_ADMIN_TG_PAIR_START,
    ROUTE_ADMIN_TG_PAIR_STATUS,
};
use crate::media::{self, ROUTE_V1BETA_TTS_GENERATE, ROUTE_V1BETA_TTS_STREAM};
use crate::monitoring_routes::{
    self, ClearCachesRequest, DiagnosticDetailDto, DiagnosticsRetentionSettingsDto,
    FailoverSettingsDto, OrphanStorageItemDto, PerformanceSessionDto,
    PerformanceSessionsListResponse, PerformanceStatusResponse, ProfileStorageItemDto,
    ResourceSampleDto, StartPerformanceSessionRequest, StorageCleanupResultDto, StorageReportDto,
    UsageBucketDto, UsageFooterSettingsDto, UsageResponseDto, ROUTE_ADMIN_DIAG_CLEAR,
    ROUTE_ADMIN_DIAG_DETAIL, ROUTE_ADMIN_DIAG_SETTINGS, ROUTE_ADMIN_FAILOVER,
    ROUTE_ADMIN_PERF_SESSIONS, ROUTE_ADMIN_PERF_SESSION_GET, ROUTE_ADMIN_PERF_SESSION_START,
    ROUTE_ADMIN_PERF_SESSION_STOP, ROUTE_ADMIN_PERF_STATUS, ROUTE_ADMIN_STORAGE,
    ROUTE_ADMIN_STORAGE_CLEAR_CACHES, ROUTE_ADMIN_STORAGE_REMOVE_ORPHANS, ROUTE_ADMIN_USAGE,
    ROUTE_ADMIN_USAGE_CLEAR, ROUTE_ADMIN_USAGE_SETTINGS,
};
use crate::parity_routes::{
    self, AssistantConfigDto, ExportProfilesRequest, ExportProfilesResponse, ImportProfilesRequest,
    ImportProfilesResponse, TelegramConfigUpdateRequest, TelegramStatusDto, ROUTE_ADMIN_ASSISTANT,
    ROUTE_ADMIN_PROFILES_EXPORT, ROUTE_ADMIN_PROFILES_EXPORT_BINARY, ROUTE_ADMIN_PROFILES_IMPORT,
    ROUTE_ADMIN_PROFILES_IMPORT_BINARY, ROUTE_ADMIN_PROFILES_INSPECT_BINARY, ROUTE_ADMIN_TELEGRAM,
    ROUTE_ADMIN_TELEGRAM_START, ROUTE_ADMIN_TELEGRAM_STOP, ROUTE_ASSISTANT_IMAGES_EDIT,
    ROUTE_ASSISTANT_IMAGES_GEN, ROUTE_ASSISTANT_MODELS, ROUTE_ASSISTANT_RESPONSES,
    ROUTE_ASSISTANT_RESPONSES_COMPACT,
};
use crate::polish_routes::{
    self, IgnoreUpdateRequest, OpenExternalUrlRequest, UiStateDto, UpdateCheckResultDto,
    UpdaterSettingsDto, ROUTE_ADMIN_DIAG_OPEN_TRACE, ROUTE_ADMIN_OPEN_URL,
    ROUTE_ADMIN_PROFILE_REFRESH_REMINDER, ROUTE_ADMIN_UI_STATE, ROUTE_ADMIN_UPDATER_CHECK,
    ROUTE_ADMIN_UPDATER_IGNORE, ROUTE_ADMIN_UPDATER_SETTINGS,
};
use crate::schema::{
    hub_error_to_http, AdminActionResponse, BrowsersListResponse, CancelTurnRequest,
    CreateProfileRequest, DetectedBrowserDto, DiagnosticEntryDto, DiagnosticsListResponse,
    GeminiTtsRequest, GeminiTtsResponse, GeneratedImageDto, HealthzResponse, HubSettingsDto,
    ImageEditEntry, ImageEditInputItem, ImageGenerationToggleRequest, ImagesEditRequest,
    ImagesGenerateRequest, ImagesResponse, LimitBucketDto, LimitItemDto, LimitsListResponse,
    LowResourceDto, ModelObject, ModelOverrideRequest, ModelsListResponse, ModelsScanReportDto,
    NotificationSettingsDto, OpenAiErrorBody, OpenAiErrorEnvelope, PerformanceEntryDto,
    PerformanceListResponse, ProfileItemDto, ProfileScanResultDto, ProfilesListResponse,
    ProviderToggleRequest, QuotaCycleUsageDto, RefreshTargetRequest, ResponseObject, ResponseUsage,
    ResponsesCreateRequest, ScannedModelSummaryDto, SttSettingsDto, TtsSettingsDto,
    V2ResponsesRequest, WindowModeRequest,
};
use crate::sse::{
    build_response_object, collect_custom_tool_names, emit_error_sse_events,
    emit_outcome_sse_events, make_heartbeat_event, make_sse_event, unix_now_sec,
};
use crate::stt_routes::{
    self, SttDownloadRequest, SttDownloadResponse, SttModelPackDto, SttStatusDto,
    ROUTE_ADMIN_STT_DELETE_PACK, ROUTE_ADMIN_STT_DOWNLOAD, ROUTE_ADMIN_STT_STATUS,
    ROUTE_ADMIN_STT_STREAM, ROUTE_V1_AUDIO_TRANSCRIPTIONS,
};
use crate::terminal_pty::{self, ROUTE_ADMIN_PROJECT_TERMINAL_WS};
use crate::tts_routes::{
    self, SpeechCreateRequest, TtsInstallRequest, TtsInstallResponse, TtsStatusDto, TtsVoiceDto,
    ROUTE_ADMIN_TTS_INSTALL, ROUTE_ADMIN_TTS_STATUS, ROUTE_ADMIN_TTS_UNLOAD, ROUTE_V1_AUDIO_SPEECH,
};
use crate::workspace_routes::{
    self, CreateProjectRequest, GitActionResponse, GitCommitRequest, GitDiffFileDto,
    GitDiffResponse, GitDiscardRequest, OpenIdeRequest, ProjectFileActionResponse,
    ProjectFileCreateRequest, ProjectFileDeleteRequest, ProjectFileRenameRequest,
    ProjectFileResponse, ProjectItemDto, ProjectTreeEntryDto, ProjectTreeResponse,
    ProjectsListResponse, TerminalRunRequest, TerminalStopRequest, UpdateProjectRequest,
    ROUTE_ADMIN_PROJECTS, ROUTE_ADMIN_PROJECT_FILE, ROUTE_ADMIN_PROJECT_FILE_CREATE,
    ROUTE_ADMIN_PROJECT_FILE_DELETE, ROUTE_ADMIN_PROJECT_FILE_RAW, ROUTE_ADMIN_PROJECT_FILE_RENAME,
    ROUTE_ADMIN_PROJECT_GIT_COMMIT, ROUTE_ADMIN_PROJECT_GIT_DIFF, ROUTE_ADMIN_PROJECT_GIT_DISCARD,
    ROUTE_ADMIN_PROJECT_ITEM, ROUTE_ADMIN_PROJECT_OPEN_IDE, ROUTE_ADMIN_PROJECT_TERMINAL_RUN,
    ROUTE_ADMIN_PROJECT_TERMINAL_STOP, ROUTE_ADMIN_PROJECT_TREE,
};
use crate::ApiAppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use hub_core::{HubError, ProviderId};
use hub_protocol::CodexPayloadNormalizer;
use hub_turn_engine::{
    ResponseStateRecord, TurnClientType, TurnExecutionRequest, TurnOutcome, TurnStatusEvent,
    V2ConversationRecord,
};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use utoipa::OpenApi;
use uuid::Uuid;

pub const ROUTE_HEALTHZ: &str = "/healthz";
pub const ROUTE_OPENAPI_JSON: &str = "/openapi.json";
pub const ROUTE_SWAGGER_JSON: &str = "/swagger.json";
pub const ROUTE_SWAGGER_UI: &str = "/docs";
pub const ROUTE_SWAGGER_ALIAS: &str = "/swagger";
pub const ROUTE_V1_MODELS: &str = "/v1/models";
pub const ROUTE_V1_RESPONSES: &str = "/v1/responses";
pub const ROUTE_V1_RESPONSES_COMPACT: &str = "/v1/responses/compact";
pub const ROUTE_V2_RESPONSES: &str = "/v2/responses";
pub const ROUTE_V1_LIMITS: &str = "/v1/limits";
pub const ROUTE_V1_IMAGES_GENERATIONS: &str = "/v1/images/generations";
pub const ROUTE_V1_IMAGES_EDITS: &str = "/v1/images/edits";

pub const ROUTE_ADMIN_DRAIN: &str = "/admin/drain";
pub const ROUTE_ADMIN_RESUME: &str = "/admin/resume";
pub const ROUTE_ADMIN_SHUTDOWN: &str = "/admin/shutdown";
pub const ROUTE_ADMIN_CANCEL_TURN: &str = "/admin/cancel-turn";
pub const ROUTE_ADMIN_INTERRUPT_TURN: &str = "/admin/interrupt-turn";
pub const ROUTE_ADMIN_CANCEL_TURNS: &str = "/admin/cancel-turns";
pub const ROUTE_ADMIN_MODELS: &str = "/admin/models";
pub const ROUTE_ADMIN_MODELS_OVERRIDE: &str = "/admin/models/override";
pub const ROUTE_ADMIN_MODELS_PROVIDER_TOGGLE: &str = "/admin/models/provider-toggle";
pub const ROUTE_ADMIN_MODELS_RESET: &str = "/admin/models/reset";
pub const ROUTE_ADMIN_MODELS_REFRESH: &str = "/admin/models/refresh";
pub const ROUTE_ADMIN_LIMITS: &str = "/admin/limits";
pub const ROUTE_ADMIN_LIMITS_REFRESH: &str = "/admin/limits/refresh";

/// Danh sách route chuẩn để test tự động đối chiếu 100% với `/openapi.json`.
pub const REGISTERED_API_ROUTES: &[(&str, &str)] = &[
    ("get", ROUTE_HEALTHZ),
    ("get", ROUTE_V1_MODELS),
    ("get", ROUTE_V1_RESPONSES),
    ("post", ROUTE_V1_RESPONSES),
    ("post", ROUTE_V1_RESPONSES_COMPACT),
    ("post", ROUTE_V2_RESPONSES),
    ("get", ROUTE_V1_LIMITS),
    ("post", ROUTE_V1_IMAGES_GENERATIONS),
    ("post", ROUTE_V1_IMAGES_EDITS),
    ("post", ROUTE_V1_AUDIO_TRANSCRIPTIONS),
    ("get", ROUTE_ADMIN_STT_STATUS),
    ("post", ROUTE_ADMIN_STT_DOWNLOAD),
    ("delete", ROUTE_ADMIN_STT_DELETE_PACK),
    ("get", ROUTE_ADMIN_STT_STREAM),
    ("post", ROUTE_V1_AUDIO_SPEECH),
    ("get", ROUTE_ADMIN_TTS_STATUS),
    ("post", ROUTE_ADMIN_TTS_INSTALL),
    ("delete", ROUTE_ADMIN_TTS_INSTALL),
    ("post", ROUTE_ADMIN_TTS_UNLOAD),
    ("post", ROUTE_V1BETA_TTS_GENERATE),
    ("post", ROUTE_V1BETA_TTS_STREAM),
    ("post", ROUTE_ADMIN_DRAIN),
    ("post", ROUTE_ADMIN_RESUME),
    ("post", ROUTE_ADMIN_SHUTDOWN),
    ("post", ROUTE_ADMIN_CANCEL_TURN),
    ("post", ROUTE_ADMIN_INTERRUPT_TURN),
    ("post", ROUTE_ADMIN_CANCEL_TURNS),
    ("get", ROUTE_ADMIN_MODELS),
    ("put", ROUTE_ADMIN_MODELS_OVERRIDE),
    ("put", ROUTE_ADMIN_MODELS_PROVIDER_TOGGLE),
    ("post", ROUTE_ADMIN_MODELS_RESET),
    ("post", ROUTE_ADMIN_MODELS_REFRESH),
    ("get", ROUTE_ADMIN_LIMITS),
    ("post", ROUTE_ADMIN_LIMITS_REFRESH),
    ("get", ROUTE_ADMIN_PROFILES),
    ("post", ROUTE_ADMIN_PROFILES),
    ("post", ROUTE_ADMIN_PROFILE_PAUSE),
    ("post", ROUTE_ADMIN_PROFILE_RESUME),
    ("put", ROUTE_ADMIN_PROFILE_IMAGE_GEN),
    ("delete", ROUTE_ADMIN_PROFILE_DELETE),
    ("post", ROUTE_ADMIN_PROFILE_LOGIN),
    ("post", ROUTE_ADMIN_PROFILE_LOGIN_COMPLETE),
    ("put", ROUTE_ADMIN_PROFILE_WINDOW_MODE),
    ("get", ROUTE_ADMIN_PERFORMANCE),
    ("get", ROUTE_ADMIN_DIAGNOSTICS),
    ("get", ROUTE_ADMIN_SETTINGS),
    ("put", ROUTE_ADMIN_SETTINGS),
    ("get", ROUTE_ADMIN_BROWSERS),
    ("post", ROUTE_ADMIN_BROWSERS_INSTALL),
    ("post", ROUTE_ADMIN_PROFILES_EXPORT),
    ("post", ROUTE_ADMIN_PROFILES_EXPORT_BINARY),
    ("post", ROUTE_ADMIN_PROFILES_IMPORT),
    ("post", ROUTE_ADMIN_PROFILES_IMPORT_BINARY),
    ("post", ROUTE_ADMIN_PROFILES_INSPECT_BINARY),
    ("get", ROUTE_ASSISTANT_MODELS),
    ("get", ROUTE_ASSISTANT_RESPONSES),
    ("post", ROUTE_ASSISTANT_RESPONSES),
    ("post", ROUTE_ASSISTANT_RESPONSES_COMPACT),
    ("post", ROUTE_ASSISTANT_IMAGES_GEN),
    ("post", ROUTE_ASSISTANT_IMAGES_EDIT),
    ("get", ROUTE_ADMIN_ASSISTANT),
    ("put", ROUTE_ADMIN_ASSISTANT),
    ("get", ROUTE_ADMIN_TELEGRAM),
    ("put", ROUTE_ADMIN_TELEGRAM),
    ("post", ROUTE_ADMIN_TELEGRAM_START),
    ("post", ROUTE_ADMIN_TELEGRAM_STOP),
    ("get", ROUTE_ADMIN_CODEX_STATUS),
    ("post", ROUTE_ADMIN_CODEX_CONNECT),
    ("post", ROUTE_ADMIN_CODEX_DISCONNECT),
    ("put", ROUTE_ADMIN_CODEX_SUBAGENTS),
    ("get", ROUTE_ADMIN_STORAGE),
    ("post", ROUTE_ADMIN_STORAGE_CLEAR_CACHES),
    ("post", ROUTE_ADMIN_STORAGE_REMOVE_ORPHANS),
    ("get", ROUTE_ADMIN_FAILOVER),
    ("put", ROUTE_ADMIN_FAILOVER),
    ("get", ROUTE_ADMIN_USAGE),
    ("put", ROUTE_ADMIN_USAGE_SETTINGS),
    ("post", ROUTE_ADMIN_USAGE_CLEAR),
    ("get", ROUTE_ADMIN_PERF_STATUS),
    ("get", ROUTE_ADMIN_PERF_SESSIONS),
    ("get", ROUTE_ADMIN_PERF_SESSION_GET),
    ("post", ROUTE_ADMIN_PERF_SESSION_START),
    ("post", ROUTE_ADMIN_PERF_SESSION_STOP),
    ("get", ROUTE_ADMIN_DIAG_SETTINGS),
    ("put", ROUTE_ADMIN_DIAG_SETTINGS),
    ("post", ROUTE_ADMIN_DIAG_CLEAR),
    ("get", ROUTE_ADMIN_DIAG_DETAIL),
    ("get", ROUTE_ADMIN_MCP),
    ("post", ROUTE_ADMIN_MCP),
    ("post", ROUTE_ADMIN_MCP_IMPORT),
    ("get", ROUTE_ADMIN_MCP_EXTERNAL),
    ("post", ROUTE_ADMIN_MCP_IMPORT_SOURCE),
    ("post", ROUTE_ADMIN_MCP_OPEN_CONFIG),
    ("delete", ROUTE_ADMIN_MCP_DELETE),
    ("put", ROUTE_ADMIN_MCP_TOGGLE),
    ("put", ROUTE_ADMIN_MCP_POLICY),
    ("post", ROUTE_ADMIN_MCP_TEST),
    ("post", ROUTE_ADMIN_MCP_OAUTH_START),
    ("get", ROUTE_ADMIN_MCP_OAUTH_STATUS),
    ("post", ROUTE_ADMIN_MCP_OAUTH_COMPLETE),
    ("post", ROUTE_ADMIN_MCP_OAUTH_LOGOUT),
    ("get", ROUTE_ADMIN_PERSONALIZATION),
    ("put", ROUTE_ADMIN_PERSONALIZATION),
    ("get", ROUTE_ADMIN_SKILLS),
    ("put", ROUTE_ADMIN_SKILLS_TOGGLE),
    ("post", ROUTE_ADMIN_SKILLS_DIRS),
    ("post", ROUTE_ADMIN_SKILLS_SYNC),
    ("post", ROUTE_ADMIN_SKILLS_OPEN_DIR),
    ("get", ROUTE_ADMIN_ASSISTANT_THREADS),
    ("post", ROUTE_ADMIN_ASST_THREAD_CREATE),
    ("delete", ROUTE_ADMIN_ASSISTANT_THREAD_DELETE),
    ("patch", ROUTE_ADMIN_ASST_THREAD_PATCH),
    ("post", ROUTE_ADMIN_ASST_THREAD_FORK),
    ("get", ROUTE_ADMIN_ASST_THREAD_MESSAGES),
    ("post", ROUTE_ADMIN_ASST_CHAT_SEND),
    ("post", ROUTE_ADMIN_ASST_CHAT_STOP),
    ("post", ROUTE_ADMIN_ASST_SIDE_QUESTION),
    ("post", ROUTE_ADMIN_ASST_SIDE_QUESTION_PROMOTE),
    ("get", ROUTE_ADMIN_ASST_MEDIA),
    ("post", ROUTE_ADMIN_ASST_MEMORY_REMEMBER),
    ("get", ROUTE_ADMIN_ASST_MEMORY_SEARCH),
    ("get", ROUTE_ADMIN_ASST_SCHEDULES),
    ("post", ROUTE_ADMIN_ASST_SCHEDULES),
    ("put", ROUTE_ADMIN_ASST_SCHEDULE_ITEM),
    ("delete", ROUTE_ADMIN_ASST_SCHEDULE_ITEM),
    ("post", ROUTE_ADMIN_ASST_SCHEDULE_TOGGLE),
    ("post", ROUTE_ADMIN_ASST_SCHEDULE_RUN),
    ("get", ROUTE_ADMIN_ASST_ASYNC_JOBS),
    ("post", ROUTE_ADMIN_ASST_ASYNC_JOB_CANCEL),
    ("get", ROUTE_ADMIN_ASSISTANT_MEMORY),
    ("put", ROUTE_ADMIN_ASSISTANT_MEMORY),
    ("get", ROUTE_ADMIN_ASSISTANT_AGENTS),
    ("post", ROUTE_ADMIN_ASSISTANT_AGENTS),
    ("put", ROUTE_ADMIN_ASSISTANT_AGENT_ITEM),
    ("delete", ROUTE_ADMIN_ASSISTANT_AGENT_ITEM),
    ("get", ROUTE_ADMIN_ASSISTANT_AUDIT),
    ("post", ROUTE_ADMIN_TG_PAIR_START),
    ("get", ROUTE_ADMIN_TG_PAIR_STATUS),
    ("post", ROUTE_ADMIN_TG_PAIR_CANCEL),
    ("get", ROUTE_ADMIN_DOCTOR),
    ("put", ROUTE_ADMIN_CODEX_AUTO_COMPACT),
    ("post", ROUTE_ADMIN_DIAG_OPEN_TRACE),
    ("post", ROUTE_ADMIN_PROFILE_REFRESH_REMINDER),
    ("get", ROUTE_ADMIN_UI_STATE),
    ("put", ROUTE_ADMIN_UI_STATE),
    ("get", ROUTE_ADMIN_UPDATER_SETTINGS),
    ("put", ROUTE_ADMIN_UPDATER_SETTINGS),
    ("post", ROUTE_ADMIN_UPDATER_CHECK),
    ("post", ROUTE_ADMIN_UPDATER_IGNORE),
    ("post", ROUTE_ADMIN_OPEN_URL),
    ("get", ROUTE_ADMIN_DASHBOARD_SNAPSHOT),
    ("get", ROUTE_ADMIN_DASHBOARD_EVENTS),
    ("get", ROUTE_ADMIN_PROJECTS),
    ("post", ROUTE_ADMIN_PROJECTS),
    ("patch", ROUTE_ADMIN_PROJECT_ITEM),
    ("delete", ROUTE_ADMIN_PROJECT_ITEM),
    ("get", ROUTE_ADMIN_PROJECT_TREE),
    ("get", ROUTE_ADMIN_PROJECT_FILE),
    ("get", ROUTE_ADMIN_PROJECT_FILE_RAW),
    ("post", ROUTE_ADMIN_PROJECT_OPEN_IDE),
    ("post", ROUTE_ADMIN_PROJECT_FILE_DELETE),
    ("post", ROUTE_ADMIN_PROJECT_FILE_RENAME),
    ("post", ROUTE_ADMIN_PROJECT_FILE_CREATE),
    ("get", ROUTE_ADMIN_PROJECT_GIT_DIFF),
    ("post", ROUTE_ADMIN_PROJECT_GIT_COMMIT),
    ("post", ROUTE_ADMIN_PROJECT_GIT_DISCARD),
    ("post", ROUTE_ADMIN_PROJECT_TERMINAL_RUN),
    ("post", ROUTE_ADMIN_PROJECT_TERMINAL_STOP),
    ("get", ROUTE_ADMIN_PROJECT_TERMINAL_WS),
];

/// Khai báo security scheme `BearerAuth` chuẩn OpenAPI 3.0.3 cho nhóm `/admin/*`.
pub struct BearerAuthAddon;

impl utoipa::Modify for BearerAuthAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
        let components = openapi
            .components
            .get_or_insert_with(utoipa::openapi::Components::new);
        components.add_security_scheme(
            "BearerAuth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("token")
                    .description(Some(
                        "Control token đọc từ ~/.codex-hub/control-token (quyền 0600)",
                    ))
                    .build(),
            ),
        );

        // Tách path wildcard /v1beta/models/{model_and_method} thành 2 path rõ ràng trong OpenAPI 3.0.3.
        if let Some(item) = openapi.paths.paths.remove(crate::media::ROUTE_V1BETA_TTS) {
            let mut gen_item = item.clone();
            if let Some(op) = gen_item.post.as_mut() {
                op.operation_id = Some("gemini_tts_generate_content".to_string());
                op.description =
                    Some("Tổng hợp giọng nói Gemini TTS (trả JSON inlineData).".to_string());
            }
            let mut stream_item = item;
            if let Some(op) = stream_item.post.as_mut() {
                op.operation_id = Some("gemini_tts_stream_generate_content".to_string());
                op.description =
                    Some("Tổng hợp giọng nói Gemini TTS dạng SSE (text/event-stream).".to_string());
            }
            openapi
                .paths
                .paths
                .insert(ROUTE_V1BETA_TTS_GENERATE.to_string(), gen_item);
            openapi
                .paths
                .paths
                .insert(ROUTE_V1BETA_TTS_STREAM.to_string(), stream_item);
        }
    }
}

/// OpenAPI 3.0.3 Document duy nhất của `codex-hub-rs`.
#[derive(OpenApi)]
#[openapi(
    modifiers(&BearerAuthAddon),
    info(
        title = "Codex Hub API (Rust)",
        version = "1.8.29",
        description = "Cổng chuyển tiếp OpenAI Responses API cục bộ điều khiển 6 Web AI adapters, Image API, AI Studio TTS song song, Assistant & Telegram in-process."
    ),
    paths(
        healthz,
        list_models,
        responses_unsupported_get,
        create_response,
        compact_response,
        create_v2_response,
        list_limits,
        media::create_image_generation,
        media::create_image_edit,
        media::gemini_tts_generate,
        admin_drain,
        admin_resume,
        admin_shutdown,
        admin_cancel_turn,
        admin_interrupt_turn,
        admin_cancel_turns,
        admin_get_models,
        admin_model_override,
        admin_provider_toggle,
        admin_models_reset,
        admin_models_refresh,
        admin_get_limits,
        admin_limits_refresh,
        admin_extra::admin_list_profiles,
        admin_extra::admin_create_profile,
        admin_extra::admin_pause_profile,
        admin_extra::admin_resume_profile,
        admin_extra::admin_set_profile_image_generation,
        admin_extra::admin_delete_profile,
        admin_extra::admin_login_profile,
        admin_extra::admin_complete_login_profile,
        admin_extra::admin_set_window_mode,
        admin_extra::admin_get_performance,
        admin_extra::admin_get_diagnostics,
        admin_extra::admin_get_settings,
        admin_extra::admin_update_settings,
        admin_extra::admin_list_browsers,
        admin_extra::admin_install_browser,
        parity_routes::admin_export_profiles,
        parity_routes::admin_export_profiles_binary,
        parity_routes::admin_import_profiles,
        parity_routes::admin_import_profiles_binary,
        parity_routes::admin_inspect_profiles_binary,
        parity_routes::assistant_list_models,
        parity_routes::assistant_responses_unsupported_get,
        parity_routes::assistant_create_response,
        parity_routes::assistant_compact_response,
        parity_routes::assistant_image_generation,
        parity_routes::assistant_image_edit,
        parity_routes::admin_get_assistant,
        parity_routes::admin_update_assistant,
        parity_routes::admin_get_telegram,
        parity_routes::admin_update_telegram,
        parity_routes::admin_start_telegram,
        parity_routes::admin_stop_telegram,
        codex_routes::admin_codex_status,
        codex_routes::admin_codex_connect,
        codex_routes::admin_codex_disconnect,
        codex_routes::admin_codex_subagents,
        monitoring_routes::admin_get_storage,
        monitoring_routes::admin_clear_storage_caches,
        monitoring_routes::admin_remove_orphan_storage,
        monitoring_routes::admin_get_failover,
        monitoring_routes::admin_update_failover,
        monitoring_routes::admin_get_usage,
        monitoring_routes::admin_update_usage_settings,
        monitoring_routes::admin_clear_usage,
        monitoring_routes::admin_perf_status,
        monitoring_routes::admin_perf_list_sessions,
        monitoring_routes::admin_perf_get_session,
        monitoring_routes::admin_perf_start_session,
        monitoring_routes::admin_perf_stop_session,
        monitoring_routes::admin_get_diag_settings,
        monitoring_routes::admin_update_diag_settings,
        monitoring_routes::admin_clear_diagnostics,
        monitoring_routes::admin_get_diagnostic_detail,
        ecosystem_routes::admin_list_mcp,
        ecosystem_routes::admin_upsert_mcp,
        ecosystem_routes::admin_delete_mcp,
        ecosystem_routes::admin_toggle_mcp,
        ecosystem_routes::admin_policy_mcp,
        ecosystem_routes::admin_test_mcp,
        ecosystem_routes::admin_mcp_oauth_start,
        ecosystem_routes::admin_mcp_oauth_status,
        ecosystem_routes::admin_mcp_oauth_complete,
        ecosystem_routes::admin_mcp_oauth_logout,
        ecosystem_routes::admin_list_system_mcp,
        ecosystem_routes::admin_update_system_mcp,
        ecosystem_routes::admin_check_mcp_env,
        ecosystem_routes::admin_import_mcp,
        ecosystem_routes::admin_list_external_mcp,
        ecosystem_routes::admin_import_external_mcp_source,
        ecosystem_routes::admin_open_mcp_config,
        ecosystem_routes::admin_get_personalization,
        ecosystem_routes::admin_update_personalization,
        ecosystem_routes::admin_list_skills,
        ecosystem_routes::admin_toggle_skill,
        ecosystem_routes::admin_manage_skill_dirs,
        ecosystem_routes::admin_sync_bundled_skills,
        ecosystem_routes::admin_open_skill_dir,
        ecosystem_routes::admin_assistant_threads,
        assistant_chat_routes::admin_create_assistant_thread,
        ecosystem_routes::admin_delete_assistant_thread,
        assistant_chat_routes::admin_update_assistant_thread,
        assistant_chat_routes::admin_fork_assistant_thread,
        assistant_chat_routes::admin_get_assistant_messages,
        assistant_chat_routes::admin_assistant_events,
        assistant_chat_routes::admin_assistant_chat_send,
        assistant_chat_routes::admin_assistant_chat_stop,
        assistant_chat_routes::admin_assistant_side_question,
        assistant_chat_routes::admin_promote_side_question,
        assistant_chat_routes::admin_assistant_media,
        assistant_chat_routes::admin_assistant_memory_remember,
        assistant_chat_routes::admin_assistant_memory_search,
        assistant_chat_routes::admin_list_schedules,
        assistant_chat_routes::admin_create_schedule,
        assistant_chat_routes::admin_update_schedule,
        assistant_chat_routes::admin_delete_schedule,
        assistant_chat_routes::admin_toggle_schedule,
        assistant_chat_routes::admin_run_schedule_now,
        assistant_chat_routes::admin_list_async_jobs,
        assistant_chat_routes::admin_cancel_async_job,
        ecosystem_routes::admin_get_assistant_memory,
        ecosystem_routes::admin_save_assistant_memory,
        ecosystem_routes::admin_list_assistant_agents,
        ecosystem_routes::admin_create_assistant_agent,
        ecosystem_routes::admin_update_assistant_agent,
        ecosystem_routes::admin_delete_assistant_agent,
        ecosystem_routes::admin_assistant_audit,
        ecosystem_routes::admin_tg_pair_start,
        ecosystem_routes::admin_tg_pair_status,
        ecosystem_routes::admin_tg_pair_cancel,
        ecosystem_routes::admin_doctor,
        ecosystem_routes::admin_codex_auto_compact,
        polish_routes::admin_open_diagnostic_trace,
        polish_routes::admin_snooze_profile_reminder,
        polish_routes::admin_get_ui_state,
        polish_routes::admin_update_ui_state,
        polish_routes::admin_get_updater_settings,
        polish_routes::admin_update_updater_settings,
        polish_routes::admin_check_updates,
        polish_routes::admin_ignore_update,
        polish_routes::admin_open_external_url,
        dashboard_routes::admin_dashboard_snapshot,
        dashboard_routes::admin_dashboard_events,
        workspace_routes::admin_list_projects,
        workspace_routes::admin_create_project,
        workspace_routes::admin_update_project,
        workspace_routes::admin_delete_project,
        workspace_routes::admin_project_tree,
        workspace_routes::admin_project_file,
        workspace_routes::admin_project_file_raw,
        workspace_routes::admin_project_open_ide,
        workspace_routes::admin_project_file_delete,
        workspace_routes::admin_project_file_rename,
        workspace_routes::admin_project_file_create,
        workspace_routes::admin_project_git_diff,
        workspace_routes::admin_project_git_commit,
        workspace_routes::admin_project_git_discard,
        workspace_routes::admin_project_terminal_run,
        workspace_routes::admin_project_terminal_stop,
        terminal_pty::admin_project_terminal_ws,
        stt_routes::create_audio_transcription,
        stt_routes::admin_stt_status,
        stt_routes::admin_stt_download_models,
        stt_routes::admin_stt_delete_pack,
        stt_routes::admin_stt_stream_ws,
        tts_routes::create_audio_speech,
        tts_routes::admin_tts_status,
        tts_routes::admin_tts_install,
        tts_routes::admin_tts_uninstall,
        tts_routes::admin_tts_unload,
    ),
    components(schemas(
        OpenAiErrorBody,
        OpenAiErrorEnvelope,
        HealthzResponse,
        ModelObject,
        ScannedModelSummaryDto,
        ProfileScanResultDto,
        ModelsScanReportDto,
        ModelsListResponse,
        ResponseUsage,
        ResponseObject,
        LimitBucketDto,
        QuotaCycleUsageDto,
        LimitItemDto,
        LimitsListResponse,
        AdminActionResponse,
        CancelTurnRequest,
        ModelOverrideRequest,
        ProviderToggleRequest,
        RefreshTargetRequest,
        ResponsesCreateRequest,
        V2ResponsesRequest,
        ProfileItemDto,
        ProfilesListResponse,
        CreateProfileRequest,
        ImageGenerationToggleRequest,
        WindowModeRequest,
        PerformanceEntryDto,
        PerformanceListResponse,
        DiagnosticEntryDto,
        DiagnosticsListResponse,
        LowResourceDto,
        NotificationSettingsDto,
        SttSettingsDto,
        SttModelPackDto,
        SttStatusDto,
        SttDownloadRequest,
        SttDownloadResponse,
        TtsSettingsDto,
        TtsVoiceDto,
        TtsStatusDto,
        TtsInstallRequest,
        TtsInstallResponse,
        SpeechCreateRequest,
        HubSettingsDto,
        DetectedBrowserDto,
        BrowsersListResponse,
        ImagesGenerateRequest,
        ImageEditEntry,
        ImageEditInputItem,
        ImagesEditRequest,
        GeneratedImageDto,
        ImagesResponse,
        GeminiTtsRequest,
        GeminiTtsResponse,
        ExportProfilesRequest,
        ExportProfilesResponse,
        ImportProfilesRequest,
        ImportProfilesResponse,
        AssistantConfigDto,
        TelegramStatusDto,
        TelegramConfigUpdateRequest,
        CodexIntegrationStatusDto,
        ConnectCodexRequest,
        SetSubagentProtocolRequest,
        ProfileStorageItemDto,
        OrphanStorageItemDto,
        StorageReportDto,
        ClearCachesRequest,
        StorageCleanupResultDto,
        FailoverSettingsDto,
        UsageBucketDto,
        UsageFooterSettingsDto,
        UsageResponseDto,
        ResourceSampleDto,
        PerformanceSessionDto,
        PerformanceStatusResponse,
        PerformanceSessionsListResponse,
        StartPerformanceSessionRequest,
        DiagnosticsRetentionSettingsDto,
        DiagnosticDetailDto,
        McpToolSummaryDto,
        McpCachedInspectDto,
        McpServerDto,
        McpServersListResponse,
        ExternalMcpServerPreviewDto,
        ExternalMcpSourceDto,
        ExternalMcpSourcesResponse,
        McpImportSourceRequest,
        McpToggleRequest,
        McpPolicyRequest,
        McpImportRequest,
        McpInspectResultDto,
        McpOAuthStatusDto,
        McpOAuthStartRequest,
        McpOAuthStartResponse,
        McpOAuthCompleteRequest,
        ecosystem_routes::SystemMcpToolDto,
        ecosystem_routes::SystemMcpServerDto,
        ecosystem_routes::SystemMcpListResponse,
        ecosystem_routes::UpdateSystemMcpRequest,
        ecosystem_routes::McpEnvToolStatusDto,
        ecosystem_routes::McpEnvCheckResponse,
        PersonalizationDto,
        SkillItemDto,
        SuggestedSkillDirDto,
        SkillsSnapshotDto,
        SkillToggleRequest,
        SkillDirRequest,
        SkillOpenDirRequest,
        AssistantThreadDto,
        AssistantThreadsResponse,
        assistant_chat_routes::ChatAttachmentDto,
        assistant_chat_routes::DesktopThreadSummaryDto,
        assistant_chat_routes::CreateAssistantThreadRequest,
        assistant_chat_routes::UpdateAssistantThreadRequest,
        assistant_chat_routes::ForkAssistantThreadRequest,
        assistant_chat_routes::AssistantMessageDto,
        assistant_chat_routes::AssistantMessagesResponse,
        assistant_chat_routes::DesktopImageInputDto,
        assistant_chat_routes::DesktopChatQuoteInputDto,
        assistant_chat_routes::DesktopChatSendRequest,
        assistant_chat_routes::DesktopChatStopRequest,
        assistant_chat_routes::SideQuestionHistoryTurnDto,
        assistant_chat_routes::DesktopSideQuestionRequest,
        assistant_chat_routes::DesktopSideQuestionFinalDto,
        assistant_chat_routes::PromoteSideQuestionRequest,
        assistant_chat_routes::RememberRequest,
        assistant_chat_routes::MemorySearchHitDto,
        assistant_chat_routes::MemorySearchResponse,
        assistant_chat_routes::ScheduleEntryDto,
        assistant_chat_routes::SchedulesListResponse,
        assistant_chat_routes::UpsertScheduleRequest,
        assistant_chat_routes::ScheduleToggleRequest,
        assistant_chat_routes::AsyncJobDto,
        assistant_chat_routes::AsyncJobsListResponse,
        AssistantMemoryFilesDto,
        SaveAssistantMemoryRequest,
        AgentProfileDto,
        AssistantAgentsResponse,
        UpsertAgentRequest,
        AssistantAuditDto,
        AssistantAuditResponse,
        TelegramPairingDto,
        DoctorReportDto,
        AutoCompactRequest,
        UiStateDto,
        UpdaterSettingsDto,
        UpdateCheckResultDto,
        IgnoreUpdateRequest,
        OpenExternalUrlRequest,
        DashboardGatewayDto,
        DashboardAlertDto,
        DashboardLiveTurnDto,
        DashboardProfileHealthDto,
        DashboardResourcesDto,
        DashboardTodayStatsDto,
        DashboardRecentEventDto,
        DashboardAssistantDto,
        DashboardSnapshotDto,
        ProjectItemDto,
        ProjectsListResponse,
        CreateProjectRequest,
        UpdateProjectRequest,
        ProjectTreeEntryDto,
        ProjectTreeResponse,
        ProjectFileResponse,
        OpenIdeRequest,
        ProjectFileDeleteRequest,
        ProjectFileRenameRequest,
        ProjectFileCreateRequest,
        ProjectFileActionResponse,
        GitDiffFileDto,
        GitDiffResponse,
        GitCommitRequest,
        GitDiscardRequest,
        GitActionResponse,
        TerminalRunRequest,
        TerminalStopRequest,
    ))
)]
pub struct ApiDoc;

/// Xuất OpenAPI JSON đảm bảo trường `openapi` là `"3.0.3"` theo `AGENTS.md` mục 8.
pub fn build_openapi_3_0_3_json() -> Value {
    let mut val = serde_json::to_value(ApiDoc::openapi()).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("openapi".to_string(), Value::String("3.0.3".to_string()));
    }
    val
}

pub async fn openapi_json() -> Json<Value> {
    Json(build_openapi_3_0_3_json())
}

#[cfg(test)]
mod tests {
    use super::extract_reasoning_effort;
    use serde_json::json;

    #[test]
    fn extracts_reasoning_effort_from_string_object_and_aliases() {
        assert_eq!(
            extract_reasoning_effort(&json!({ "reasoning": "high" })).as_deref(),
            Some("high")
        );
        assert_eq!(
            extract_reasoning_effort(&json!({ "reasoning": { "effort": "medium" } })).as_deref(),
            Some("medium")
        );
        assert_eq!(
            extract_reasoning_effort(&json!({ "reasoning_effort": "low" })).as_deref(),
            Some("low")
        );
        assert_eq!(
            extract_reasoning_effort(&json!({ "reasoningEffort": "high" })).as_deref(),
            Some("high")
        );
        assert_eq!(
            extract_reasoning_effort(&json!({ "reasoning": "   " })),
            None
        );
    }
}

pub async fn swagger_ui_html() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html lang="vi">
<head>
  <meta charset="utf-8" />
  <title>Codex Hub API Docs</title>
  <link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css" />
</head>
<body>
  <div id="swagger-ui"></div>
  <script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
  <script>
    window.ui = SwaggerUIBundle({ url: '/openapi.json', dom_id: '#swagger-ui' });
  </script>
</body>
</html>"#,
    )
}

#[utoipa::path(
    get,
    path = "/healthz",
    responses((status = 200, description = "Trạng thái gateway", body = HealthzResponse))
)]
pub async fn healthz(State(state): State<ApiAppState>) -> Json<HealthzResponse> {
    let draining = state.engine.is_draining();
    Json(HealthzResponse {
        ok: true,
        status: if draining { "draining" } else { "running" }.to_string(),
        draining,
        active_turns: state.engine.active_turn_ids().len(),
        http_active_turns: state.http_turns.active(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

#[utoipa::path(
    get,
    path = "/v1/models",
    responses((status = 200, description = "Danh sách model khả dụng", body = ModelsListResponse))
)]
pub async fn list_models(State(state): State<ApiAppState>) -> Response {
    let codex_models = state
        .engine
        .catalog()
        .sync_codex_catalog_file()
        .unwrap_or_default();
    match state.engine.catalog().list_enabled_models() {
        Ok(models) => {
            let payload = ModelsListResponse {
                object: "list".to_string(),
                data: models.into_iter().map(ModelObject::from).collect(),
                models: Some(codex_models),
                provider_enabled: None,
                scan_report: None,
            };
            let body = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
            sha2::Digest::update(&mut hasher, body.as_bytes());
            let digest = sha2::Digest::finalize(hasher);
            let mut etag_hex = String::with_capacity(32);
            for b in &digest[..16] {
                use std::fmt::Write;
                let _ = write!(&mut etag_hex, "{b:02x}");
            }
            let etag = format!("W/\"{etag_hex}\"");
            (
                axum::http::StatusCode::OK,
                [
                    (
                        axum::http::header::CONTENT_TYPE,
                        "application/json".to_string(),
                    ),
                    (axum::http::header::ETAG, etag),
                ],
                body,
            )
                .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    get,
    path = "/v1/responses",
    responses((status = 426, description = "WebSocket transport chưa được bật"))
)]
pub async fn responses_unsupported_get() -> Response {
    let body = OpenAiErrorEnvelope {
        error: OpenAiErrorBody {
            message: "Responses WebSocket transport is not enabled on this local route; use HTTP SSE POST.".to_string(),
            error_type: "invalid_request_error".to_string(),
            code: "websocket_not_supported".to_string(),
            retryable: false,
        },
    };
    (
        StatusCode::UPGRADE_REQUIRED,
        [(axum::http::header::CONNECTION, "close")],
        Json(body),
    )
        .into_response()
}

#[utoipa::path(
    post,
    path = "/v1/responses",
    request_body = ResponsesCreateRequest,
    responses(
        (status = 200, description = "Kết quả Responses API (JSON hoặc SSE stream)", body = ResponseObject),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 401, body = OpenAiErrorEnvelope),
        (status = 429, body = OpenAiErrorEnvelope),
        (status = 502, body = OpenAiErrorEnvelope),
    )
)]
pub async fn create_response(
    State(state): State<ApiAppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let mut raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err = HubError::InvalidRequest(format!("JSON /v1/responses không hợp lệ: {e}"));
            state.engine.record_preflight_diagnostic(
                ProviderId::Gemini,
                None,
                "unknown",
                "bridge",
                &err.to_string(),
            );
            return error_response(&err);
        }
    };
    inject_header_thread_identity(&headers, &mut raw);
    let client_type = infer_client_type(&headers, &raw);
    execute_responses_flow(state, raw, false, false, client_type).await
}

#[utoipa::path(
    post,
    path = "/v1/responses/compact",
    request_body = ResponsesCreateRequest,
    responses(
        (status = 200, description = "Kết quả remote compaction", body = ResponseObject),
        (status = 400, body = OpenAiErrorEnvelope),
    )
)]
pub async fn compact_response(
    State(state): State<ApiAppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let mut raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err =
                HubError::InvalidRequest(format!("JSON /v1/responses/compact không hợp lệ: {e}"));
            state.engine.record_preflight_diagnostic(
                ProviderId::Gemini,
                None,
                "unknown",
                "bridge",
                &err.to_string(),
            );
            return error_response(&err);
        }
    };
    inject_header_thread_identity(&headers, &mut raw);
    let client_type = infer_client_type(&headers, &raw);
    execute_responses_flow(state, raw, true, false, client_type).await
}

#[utoipa::path(
    post,
    path = "/v2/responses",
    request_body = V2ResponsesRequest,
    responses(
        (status = 200, description = "Raw passthrough response", body = ResponseObject),
        (status = 400, body = OpenAiErrorEnvelope),
    )
)]
pub async fn create_v2_response(
    State(state): State<ApiAppState>,
    body: axum::body::Bytes,
) -> Response {
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err = HubError::InvalidRequest(format!("JSON /v2/responses không hợp lệ: {e}"));
            state.engine.record_preflight_diagnostic(
                ProviderId::Gemini,
                None,
                "unknown",
                "bridge",
                &err.to_string(),
            );
            return error_response(&err);
        }
    };
    let model = raw
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gemini/auto");
    let prompt_text = raw
        .get("prompt")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            raw.get("input")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default();
    let thread_id = raw
        .get("conversation_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            raw.get("conversation_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let mut payload = json!({
        "model": model,
        "stream": false,
        "input": prompt_text,
        "metadata": {
            "thread_id": thread_id
        }
    });
    if let Some(eff) = extract_reasoning_effort(&raw) {
        payload["reasoning"] = json!({ "effort": eff });
    }
    if let Some(pid) = raw
        .get("profile_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        payload["profile_id"] = json!(pid);
    }
    execute_responses_flow(state, payload, false, true, TurnClientType::Api).await
}

fn extract_reasoning_effort(raw: &Value) -> Option<String> {
    if let Some(r) = raw.get("reasoning") {
        if let Some(s) = r.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        if let Some(s) = r
            .get("effort")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
    }
    raw.get("reasoning_effort")
        .or_else(|| raw.get("reasoningEffort"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[utoipa::path(
    get,
    path = "/v1/limits",
    responses((status = 200, description = "Trạng thái hạn mức công khai", body = LimitsListResponse))
)]
pub async fn list_limits(State(state): State<ApiAppState>) -> Response {
    match state.engine.list_limits_snapshot() {
        Ok(items) => {
            let data = items
                .into_iter()
                .map(|r| LimitItemDto {
                    provider: r.provider.as_slug().to_string(),
                    profile_id: r.profile_id,
                    profile_name: r.profile_name,
                    authenticated: r.authenticated,
                    support: r.support,
                    status: r.status,
                    plan_name: r.plan_name,
                    reset_at_ms: r.reset_at_ms,
                    summary: r.summary,
                    checked_at_ms: r.checked_at_ms,
                    buckets: r
                        .buckets
                        .into_iter()
                        .map(|b| LimitBucketDto {
                            id: b.id,
                            label: b.label,
                            percent_used: b.percent_used,
                            used_text: b.used_text,
                            remaining_text: b.remaining_text,
                            reset_at_ms: b.reset_at_ms,
                            reset_text: b.reset_text,
                            severity: b.severity,
                        })
                        .collect(),
                    cycle_usage: r
                        .cycle_usage
                        .into_iter()
                        .map(|c| QuotaCycleUsageDto {
                            model_slug: c.model_slug,
                            hit_count: c.hit_count,
                            last_hit_at_ms: c.last_hit_at_ms,
                            last_reset_at_ms: c.last_reset_at_ms,
                            last_summary: c.last_summary,
                        })
                        .collect(),
                    source_url: r.source_url,
                    source_kind: r.source_kind,
                    scope_note: r.scope_note,
                    provider_updated_text: r.provider_updated_text,
                    last_error: r.last_error,
                })
                .collect();
            Json(LimitsListResponse {
                object: "list".to_string(),
                warning_threshold_percent: hub_core::DEFAULT_LIMIT_WARNING_THRESHOLD_PERCENT,
                data,
            })
            .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/drain",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_drain(State(state): State<ApiAppState>) -> Json<AdminActionResponse> {
    state.engine.drain();
    Json(AdminActionResponse {
        ok: true,
        message: "Đã bật chế độ drain (ngừng nhận turn mới).".to_string(),
        count: Some(state.engine.active_turn_ids().len()),
    })
}

#[utoipa::path(
    post,
    path = "/admin/resume",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_resume(State(state): State<ApiAppState>) -> Json<AdminActionResponse> {
    state.engine.resume();
    Json(AdminActionResponse {
        ok: true,
        message: "Đã mở lại nhận turn mới.".to_string(),
        count: None,
    })
}

#[utoipa::path(
    post,
    path = "/admin/shutdown",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_shutdown(State(state): State<ApiAppState>) -> Json<AdminActionResponse> {
    state.engine.drain();
    let cancelled = state.engine.cancel_all_turns();
    if let Some(tx) = &state.shutdown_tx {
        let _ = tx.send(true);
    }
    Json(AdminActionResponse {
        ok: true,
        message: "Đã nhận yêu cầu tắt gateway an toàn.".to_string(),
        count: Some(cancelled),
    })
}

#[utoipa::path(
    post,
    path = "/admin/cancel-turn",
    request_body = CancelTurnRequest,
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_cancel_turn(
    State(state): State<ApiAppState>,
    Json(req): Json<CancelTurnRequest>,
) -> Json<AdminActionResponse> {
    let ok = state.engine.cancel_turn(&req.turn_id);
    Json(AdminActionResponse {
        ok,
        message: if ok {
            format!("Đã gửi yêu cầu hủy turn '{}'.", req.turn_id)
        } else {
            format!("Không tìm thấy turn đang chạy '{}'.", req.turn_id)
        },
        count: None,
    })
}

#[utoipa::path(
    post,
    path = "/admin/interrupt-turn",
    request_body = CancelTurnRequest,
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_interrupt_turn(
    state: State<ApiAppState>,
    req: Json<CancelTurnRequest>,
) -> Json<AdminActionResponse> {
    admin_cancel_turn(state, req).await
}

#[utoipa::path(
    post,
    path = "/admin/cancel-turns",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_cancel_turns(State(state): State<ApiAppState>) -> Json<AdminActionResponse> {
    let count = state.engine.cancel_all_turns();
    Json(AdminActionResponse {
        ok: true,
        message: format!("Đã hủy {count} turn đang chạy."),
        count: Some(count),
    })
}

#[utoipa::path(
    get,
    path = "/admin/models",
    responses((status = 200, body = ModelsListResponse))
)]
pub async fn admin_get_models(State(state): State<ApiAppState>) -> Response {
    let provider_enabled = state.engine.catalog().list_provider_enabled().ok();
    match state.engine.catalog().list_models() {
        Ok(models) => Json(ModelsListResponse {
            object: "list".to_string(),
            data: models.into_iter().map(ModelObject::from).collect(),
            models: None,
            provider_enabled,
            scan_report: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/models/override",
    request_body = ModelOverrideRequest,
    responses((status = 200, body = ModelObject), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_model_override(
    State(state): State<ApiAppState>,
    Json(req): Json<ModelOverrideRequest>,
) -> Response {
    let override_val = req.reasoning_override.map(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    match state
        .engine
        .catalog()
        .set_model_override(&req.model_id, req.enabled, override_val)
    {
        Ok(entry) => Json(ModelObject::from(entry)).into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/models/provider-toggle",
    request_body = ProviderToggleRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_provider_toggle(
    State(state): State<ApiAppState>,
    Json(req): Json<ProviderToggleRequest>,
) -> Response {
    let Some(provider) = ProviderId::parse_slug(&req.provider) else {
        return error_response(&HubError::InvalidRequest(format!(
            "Provider '{}' không hợp lệ",
            req.provider
        )));
    };
    match state
        .engine
        .catalog()
        .set_provider_enabled(provider, req.enabled)
    {
        Ok(()) => Json(AdminActionResponse {
            ok: true,
            message: format!(
                "Đã {} provider '{}'.",
                if req.enabled { "bật" } else { "tắt" },
                provider.as_slug()
            ),
            count: None,
        })
        .into_response(),
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/models/reset",
    responses((status = 200, body = ModelsListResponse))
)]
pub async fn admin_models_reset(State(state): State<ApiAppState>) -> Response {
    match state.engine.catalog().reset_defaults() {
        Ok(models) => {
            let provider_enabled = state.engine.catalog().list_provider_enabled().ok();
            Json(ModelsListResponse {
                object: "list".to_string(),
                data: models.into_iter().map(ModelObject::from).collect(),
                models: None,
                provider_enabled,
                scan_report: None,
            })
            .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/models/refresh",
    request_body = RefreshTargetRequest,
    responses((status = 200, body = ModelsListResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_models_refresh(
    State(state): State<ApiAppState>,
    Json(req): Json<RefreshTargetRequest>,
) -> Response {
    let provider = req
        .provider
        .as_deref()
        .and_then(ProviderId::parse_slug)
        .unwrap_or(ProviderId::Gemini);
    match state
        .engine
        .refresh_models_detailed(provider, req.profile_id.as_deref())
        .await
    {
        Ok((_, report)) => {
            let provider_enabled = state.engine.catalog().list_provider_enabled().ok();
            match state.engine.catalog().list_models() {
                Ok(models) => Json(ModelsListResponse {
                    object: "list".to_string(),
                    data: models.into_iter().map(ModelObject::from).collect(),
                    models: None,
                    provider_enabled,
                    scan_report: Some(ModelsScanReportDto::from(report)),
                })
                .into_response(),
                Err(err) => error_response(&err),
            }
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/limits",
    responses((status = 200, body = LimitsListResponse))
)]
pub async fn admin_get_limits(state: State<ApiAppState>) -> Response {
    list_limits(state).await
}

#[utoipa::path(
    post,
    path = "/admin/limits/refresh",
    request_body = RefreshTargetRequest,
    responses((status = 200, body = LimitsListResponse), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_limits_refresh(
    State(state): State<ApiAppState>,
    Json(req): Json<RefreshTargetRequest>,
) -> Response {
    let provider = match req
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match ProviderId::parse_slug(raw) {
            Some(p) => Some(p),
            None => {
                return error_response(&HubError::InvalidRequest(format!(
                    "Provider '{raw}' không hợp lệ"
                )));
            }
        },
        None => None,
    };
    match state
        .engine
        .refresh_limits_batch(provider, req.profile_id.as_deref(), req.force)
        .await
    {
        Ok(_) => list_limits(State(state)).await,
        Err(err) => error_response(&err),
    }
}

fn infer_client_type(headers: &axum::http::HeaderMap, raw: &Value) -> TurnClientType {
    let ua = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ua.contains("codex")
        || raw.get("instructions").is_some()
        || raw.get("tools").is_some()
        || raw.get("previous_response_id").is_some()
    {
        TurnClientType::Codex
    } else {
        TurnClientType::Api
    }
}

fn inject_header_thread_identity(headers: &axum::http::HeaderMap, raw: &mut Value) {
    let Some(obj) = raw.as_object_mut() else {
        return;
    };
    let header_val = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "default")
            .map(ToOwned::to_owned)
    };
    let header_turn_meta = header_val("x-codex-turn-metadata");
    let header_conv_key =
        header_val("x-codex-conversation-key").or_else(|| header_val("x-codex-thread-id"));

    if header_turn_meta.is_none() && header_conv_key.is_none() {
        return;
    }

    let meta_entry = obj
        .entry("client_metadata".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if let Some(meta_obj) = meta_entry.as_object_mut() {
        if let Some(turn_meta) = header_turn_meta {
            meta_obj
                .entry("x-codex-turn-metadata".to_string())
                .or_insert_with(|| Value::String(turn_meta));
        }
        let has_existing_thread = meta_obj
            .get("thread_id")
            .or_else(|| meta_obj.get("threadId"))
            .or_else(|| meta_obj.get("session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && s != "default");
        if !has_existing_thread {
            if let Some(conv_key) = header_conv_key {
                meta_obj.insert("thread_id".to_string(), Value::String(conv_key));
            }
        }
    }
}

pub(crate) async fn execute_responses_flow(
    state: ApiAppState,
    raw: Value,
    compaction_mode: bool,
    raw_passthrough: bool,
    client_type: TurnClientType,
) -> Response {
    let _http_guard = state.http_turns.enter();
    let previous_response_id = raw
        .get("previous_response_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut normalized = match CodexPayloadNormalizer::normalize(&raw) {
        Ok(n) => n,
        Err(err) => {
            let model_raw = raw
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("gemini/auto");
            let (provider, slug) = ProviderId::from_model_identifier(model_raw);
            let explicit_profile = raw.get("profile_id").and_then(Value::as_str);
            state.engine.record_preflight_diagnostic(
                provider,
                explicit_profile,
                &slug,
                "bridge",
                &err.to_string(),
            );
            return error_response(&err);
        }
    };
    if normalized.thread_id.is_none() {
        if let Some(ref prev_id) = previous_response_id {
            if let Some(prev_rec) = state.engine.responses_state().get(prev_id) {
                normalized.thread_id = prev_rec.thread_id;
            }
        }
    }
    let reasoning_effort = extract_reasoning_effort(&raw);
    let explicit_profile_id = raw
        .get("profile_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let is_stream = normalized.stream && !raw_passthrough;
    let model = normalized.model.clone();
    let thread_id_for_state = normalized.thread_id.clone();
    let custom_tools = collect_custom_tool_names(&normalized.tools);
    let turn_id = format!("turn_{}", Uuid::new_v4());
    let response_id = format!("resp_{}", Uuid::new_v4());
    let created_at = unix_now_sec();

    let req = TurnExecutionRequest {
        turn_id,
        normalized,
        explicit_profile_id,
        reasoning_effort,
        retain_surface: true,
        raw_passthrough,
        client_type,
        project_root: None,
    };

    if !is_stream {
        return match state.engine.execute_turn(req, None).await {
            Ok(outcome) => {
                persist_turn_state(
                    &state,
                    &response_id,
                    previous_response_id.as_deref(),
                    thread_id_for_state.as_deref(),
                    &outcome,
                    raw_passthrough,
                );
                Json(build_response_object(
                    &response_id,
                    created_at,
                    &outcome,
                    &custom_tools,
                    compaction_mode,
                ))
                .into_response()
            }
            Err(err) => error_response(&err),
        };
    }

    let (sse_tx, sse_rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let (status_tx, mut status_rx) = mpsc::channel::<TurnStatusEvent>(32);

    let turn_id_for_cancel = req.turn_id.clone();
    tokio::spawn(async move {
        let _stream_http_guard = state.http_turns.enter();
        let mut seq = 0u64;
        if sse_tx
            .send(Ok(make_sse_event(
                "response.created",
                &mut seq,
                json!({
                    "response": {
                        "id": response_id,
                        "object": "response",
                        "created_at": created_at,
                        "status": "in_progress",
                        "model": model,
                        "output": [],
                        "usage": null,
                    }
                }),
            )))
            .await
            .is_err()
        {
            return;
        }

        let engine_fut = state.engine.execute_turn(req, Some(status_tx));
        tokio::pin!(engine_fut);

        let result = loop {
            tokio::select! {
                res = &mut engine_fut => break res,
                _ = sse_tx.closed() => {
                    tracing::info!(turn_id = %turn_id_for_cancel, "SSE client đã ngắt kết nối — tự động hủy turn.");
                    if state.engine.cancel_turn(&turn_id_for_cancel) {
                        let _ = tokio::time::timeout(Duration::from_secs(3), &mut engine_fut).await;
                    }
                    return;
                }
                maybe_ev = status_rx.recv() => {
                    if let Some(TurnStatusEvent::Heartbeat { .. }) = maybe_ev {
                        if sse_tx.send(Ok(make_heartbeat_event())).await.is_err() {
                            tracing::info!(turn_id = %turn_id_for_cancel, "Gửi SSE heartbeat thất bại — tự động hủy turn.");
                            if state.engine.cancel_turn(&turn_id_for_cancel) {
                                let _ = tokio::time::timeout(Duration::from_secs(3), &mut engine_fut).await;
                            }
                            return;
                        }
                    }
                }
            }
        };

        let final_events = match result {
            Ok(outcome) => {
                persist_turn_state(
                    &state,
                    &response_id,
                    previous_response_id.as_deref(),
                    thread_id_for_state.as_deref(),
                    &outcome,
                    raw_passthrough,
                );
                emit_outcome_sse_events(
                    &mut seq,
                    &response_id,
                    created_at,
                    &outcome,
                    &custom_tools,
                    compaction_mode,
                )
            }
            Err(err) => emit_error_sse_events(&mut seq, &response_id, created_at, &model, &err),
        };

        for ev in final_events {
            if sse_tx.send(Ok(ev)).await.is_err() {
                break;
            }
        }
    });

    Sse::new(ReceiverStream::new(sse_rx))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

fn persist_turn_state(
    state: &ApiAppState,
    response_id: &str,
    previous_response_id: Option<&str>,
    thread_id: Option<&str>,
    outcome: &TurnOutcome,
    is_v2: bool,
) {
    let (provider, profile_id, model, conv_id, preview) = match outcome {
        TurnOutcome::FinalAnswer {
            provider,
            profile_id,
            model,
            conversation_id,
            content,
            ..
        } => (
            *provider,
            profile_id.clone(),
            model.clone(),
            conversation_id.clone(),
            content.chars().take(400).collect::<String>(),
        ),
        TurnOutcome::ToolCalls {
            provider,
            profile_id,
            model,
            conversation_id,
            calls,
            ..
        } => (
            *provider,
            profile_id.clone(),
            model.clone(),
            conversation_id.clone(),
            format!("tool_calls:{}", calls.len()),
        ),
    };
    let _ = state.engine.responses_state().record(ResponseStateRecord {
        response_id: response_id.to_string(),
        previous_response_id: previous_response_id.map(ToOwned::to_owned),
        thread_id: thread_id.map(ToOwned::to_owned).or_else(|| conv_id.clone()),
        provider,
        profile_id: profile_id.clone(),
        model: model.clone(),
        output_preview: preview,
        created_at_ms: 0,
    });
    if is_v2 {
        if let Some(cid) = conv_id.or_else(|| thread_id.map(ToOwned::to_owned)) {
            let _ = state
                .engine
                .v2_conversations()
                .upsert(V2ConversationRecord {
                    conversation_id: cid,
                    thread_id: thread_id.map(ToOwned::to_owned),
                    provider,
                    profile_id,
                    model,
                    last_response_id: Some(response_id.to_string()),
                    turn_count: 1,
                    updated_at_ms: 0,
                });
        }
    }
}

fn error_response(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}
