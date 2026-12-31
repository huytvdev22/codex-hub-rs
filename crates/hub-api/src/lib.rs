//! HTTP/SSE Gateway (`axum` + `utoipa` OpenAPI 3.0.3) tương thích OpenAI Responses API & Codex CLI.

pub mod admin_extra;
pub mod assistant_chat_routes;
pub mod codex_routes;
pub mod dashboard_routes;
pub mod ecosystem_routes;
pub mod media;
pub mod monitoring_routes;
pub mod parity_routes;
pub mod polish_routes;
pub mod routes;
pub mod schema;
pub mod sse;
pub mod stt_routes;
pub mod terminal_pty;
pub mod tts_routes;
pub mod workspace_routes;

pub use assistant_chat_routes::{
    ROUTE_ADMIN_ASST_ASYNC_JOBS, ROUTE_ADMIN_ASST_ASYNC_JOB_CANCEL, ROUTE_ADMIN_ASST_CHAT_SEND,
    ROUTE_ADMIN_ASST_CHAT_STOP, ROUTE_ADMIN_ASST_EVENTS, ROUTE_ADMIN_ASST_MEDIA,
    ROUTE_ADMIN_ASST_MEMORY_REMEMBER, ROUTE_ADMIN_ASST_MEMORY_SEARCH, ROUTE_ADMIN_ASST_SCHEDULES,
    ROUTE_ADMIN_ASST_SCHEDULE_ITEM, ROUTE_ADMIN_ASST_SCHEDULE_RUN,
    ROUTE_ADMIN_ASST_SCHEDULE_TOGGLE, ROUTE_ADMIN_ASST_SIDE_QUESTION,
    ROUTE_ADMIN_ASST_SIDE_QUESTION_PROMOTE, ROUTE_ADMIN_ASST_THREAD_CREATE,
    ROUTE_ADMIN_ASST_THREAD_FORK, ROUTE_ADMIN_ASST_THREAD_MESSAGES, ROUTE_ADMIN_ASST_THREAD_PATCH,
};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use hub_assistant::AssistantService;
use hub_browser_host::ManagedBrowserController;
use hub_core::{constant_time_eq, HubError, DEFAULT_API_PORT};
use hub_telegram::TelegramBridge;
use hub_turn_engine::WebTurnEngine;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower_http::cors::{Any, CorsLayer};

pub use admin_extra::{
    ROUTE_ADMIN_BROWSERS, ROUTE_ADMIN_BROWSERS_INSTALL, ROUTE_ADMIN_DIAGNOSTICS,
    ROUTE_ADMIN_PERFORMANCE, ROUTE_ADMIN_PROFILES, ROUTE_ADMIN_PROFILE_DELETE,
    ROUTE_ADMIN_PROFILE_IMAGE_GEN, ROUTE_ADMIN_PROFILE_LOGIN, ROUTE_ADMIN_PROFILE_LOGIN_COMPLETE,
    ROUTE_ADMIN_PROFILE_PAUSE, ROUTE_ADMIN_PROFILE_RESUME, ROUTE_ADMIN_PROFILE_WINDOW_MODE,
    ROUTE_ADMIN_SETTINGS,
};
pub use codex_routes::{
    ROUTE_ADMIN_CODEX_CONNECT, ROUTE_ADMIN_CODEX_DISCONNECT, ROUTE_ADMIN_CODEX_STATUS,
    ROUTE_ADMIN_CODEX_SUBAGENTS,
};
pub use dashboard_routes::{ROUTE_ADMIN_DASHBOARD_EVENTS, ROUTE_ADMIN_DASHBOARD_SNAPSHOT};
pub use ecosystem_routes::{
    ROUTE_ADMIN_ASSISTANT_AGENTS, ROUTE_ADMIN_ASSISTANT_AGENT_ITEM, ROUTE_ADMIN_ASSISTANT_AUDIT,
    ROUTE_ADMIN_ASSISTANT_MEMORY, ROUTE_ADMIN_ASSISTANT_THREADS,
    ROUTE_ADMIN_ASSISTANT_THREAD_DELETE, ROUTE_ADMIN_CODEX_AUTO_COMPACT, ROUTE_ADMIN_DOCTOR,
    ROUTE_ADMIN_MCP, ROUTE_ADMIN_MCP_DELETE, ROUTE_ADMIN_MCP_EXTERNAL, ROUTE_ADMIN_MCP_IMPORT,
    ROUTE_ADMIN_MCP_IMPORT_SOURCE, ROUTE_ADMIN_MCP_OAUTH_COMPLETE, ROUTE_ADMIN_MCP_OAUTH_LOGOUT,
    ROUTE_ADMIN_MCP_OAUTH_START, ROUTE_ADMIN_MCP_OAUTH_STATUS, ROUTE_ADMIN_MCP_OPEN_CONFIG,
    ROUTE_ADMIN_MCP_POLICY, ROUTE_ADMIN_MCP_TEST, ROUTE_ADMIN_MCP_TOGGLE,
    ROUTE_ADMIN_PERSONALIZATION, ROUTE_ADMIN_SKILLS, ROUTE_ADMIN_SKILLS_DIRS,
    ROUTE_ADMIN_SKILLS_OPEN_DIR, ROUTE_ADMIN_SKILLS_SYNC, ROUTE_ADMIN_SKILLS_TOGGLE,
    ROUTE_ADMIN_TG_PAIR_CANCEL, ROUTE_ADMIN_TG_PAIR_START, ROUTE_ADMIN_TG_PAIR_STATUS,
};
pub use media::{ROUTE_V1BETA_TTS, ROUTE_V1BETA_TTS_GENERATE, ROUTE_V1BETA_TTS_STREAM};
pub use monitoring_routes::{
    ROUTE_ADMIN_DIAG_CLEAR, ROUTE_ADMIN_DIAG_DETAIL, ROUTE_ADMIN_DIAG_SETTINGS,
    ROUTE_ADMIN_FAILOVER, ROUTE_ADMIN_PERF_SESSIONS, ROUTE_ADMIN_PERF_SESSION_GET,
    ROUTE_ADMIN_PERF_SESSION_START, ROUTE_ADMIN_PERF_SESSION_STOP, ROUTE_ADMIN_PERF_STATUS,
    ROUTE_ADMIN_STORAGE, ROUTE_ADMIN_STORAGE_CLEAR_CACHES, ROUTE_ADMIN_STORAGE_REMOVE_ORPHANS,
    ROUTE_ADMIN_USAGE, ROUTE_ADMIN_USAGE_CLEAR, ROUTE_ADMIN_USAGE_SETTINGS,
};
pub use parity_routes::{
    HEADER_BUNDLE_FILENAME, HEADER_BUNDLE_FILE_COUNT, HEADER_BUNDLE_OVERWRITE,
    HEADER_BUNDLE_PASSWORD, HEADER_BUNDLE_PASSWORD_B64, HEADER_BUNDLE_PROFILE_COUNT,
    HEADER_BUNDLE_SELECTED_B64, HEADER_BUNDLE_WEBVIEW_COOKIE_COUNT, ROUTE_ADMIN_ASSISTANT,
    ROUTE_ADMIN_PROFILES_EXPORT, ROUTE_ADMIN_PROFILES_EXPORT_BINARY, ROUTE_ADMIN_PROFILES_IMPORT,
    ROUTE_ADMIN_PROFILES_IMPORT_BINARY, ROUTE_ADMIN_PROFILES_INSPECT_BINARY, ROUTE_ADMIN_TELEGRAM,
    ROUTE_ADMIN_TELEGRAM_START, ROUTE_ADMIN_TELEGRAM_STOP, ROUTE_ASSISTANT_IMAGES_EDIT,
    ROUTE_ASSISTANT_IMAGES_GEN, ROUTE_ASSISTANT_MODELS, ROUTE_ASSISTANT_RESPONSES,
    ROUTE_ASSISTANT_RESPONSES_COMPACT,
};
pub use polish_routes::{
    ROUTE_ADMIN_DIAG_OPEN_TRACE, ROUTE_ADMIN_OPEN_URL, ROUTE_ADMIN_PROFILE_REFRESH_REMINDER,
    ROUTE_ADMIN_UI_STATE, ROUTE_ADMIN_UPDATER_CHECK, ROUTE_ADMIN_UPDATER_IGNORE,
    ROUTE_ADMIN_UPDATER_SETTINGS,
};
pub use routes::{
    build_openapi_3_0_3_json, ApiDoc, REGISTERED_API_ROUTES, ROUTE_ADMIN_CANCEL_TURN,
    ROUTE_ADMIN_CANCEL_TURNS, ROUTE_ADMIN_DRAIN, ROUTE_ADMIN_INTERRUPT_TURN, ROUTE_ADMIN_LIMITS,
    ROUTE_ADMIN_LIMITS_REFRESH, ROUTE_ADMIN_MODELS, ROUTE_ADMIN_MODELS_OVERRIDE,
    ROUTE_ADMIN_MODELS_PROVIDER_TOGGLE, ROUTE_ADMIN_MODELS_REFRESH, ROUTE_ADMIN_MODELS_RESET,
    ROUTE_ADMIN_RESUME, ROUTE_ADMIN_SHUTDOWN, ROUTE_HEALTHZ, ROUTE_OPENAPI_JSON,
    ROUTE_SWAGGER_ALIAS, ROUTE_SWAGGER_JSON, ROUTE_SWAGGER_UI, ROUTE_V1_IMAGES_EDITS,
    ROUTE_V1_IMAGES_GENERATIONS, ROUTE_V1_LIMITS, ROUTE_V1_MODELS, ROUTE_V1_RESPONSES,
    ROUTE_V1_RESPONSES_COMPACT, ROUTE_V2_RESPONSES,
};
pub use schema::{
    hub_error_to_http, AdminActionResponse, CancelTurnRequest, HealthzResponse, LimitsListResponse,
    ModelObject, ModelsListResponse, OpenAiErrorBody, OpenAiErrorEnvelope, ResponseObject,
};
pub use stt_routes::{
    ROUTE_ADMIN_STT_DELETE_PACK, ROUTE_ADMIN_STT_DOWNLOAD, ROUTE_ADMIN_STT_STATUS,
    ROUTE_ADMIN_STT_STREAM, ROUTE_V1_AUDIO_TRANSCRIPTIONS,
};
pub use terminal_pty::ROUTE_ADMIN_PROJECT_TERMINAL_WS;
pub use tts_routes::{
    HEADER_TTS_ENGINE, HEADER_TTS_SAMPLE_RATE, HEADER_TTS_VOICE, ROUTE_ADMIN_TTS_INSTALL,
    ROUTE_ADMIN_TTS_STATUS, ROUTE_ADMIN_TTS_UNLOAD, ROUTE_V1_AUDIO_SPEECH,
};
pub use workspace_routes::{
    ROUTE_ADMIN_PROJECTS, ROUTE_ADMIN_PROJECT_FILE, ROUTE_ADMIN_PROJECT_FILE_CREATE,
    ROUTE_ADMIN_PROJECT_FILE_DELETE, ROUTE_ADMIN_PROJECT_FILE_RAW, ROUTE_ADMIN_PROJECT_FILE_RENAME,
    ROUTE_ADMIN_PROJECT_GIT_COMMIT, ROUTE_ADMIN_PROJECT_GIT_DIFF, ROUTE_ADMIN_PROJECT_GIT_DISCARD,
    ROUTE_ADMIN_PROJECT_ITEM, ROUTE_ADMIN_PROJECT_OPEN_IDE, ROUTE_ADMIN_PROJECT_TERMINAL_RUN,
    ROUTE_ADMIN_PROJECT_TERMINAL_STOP, ROUTE_ADMIN_PROJECT_TREE,
};

/// Cấu hình bind cho HTTP Gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiServerConfig {
    pub host: String,
    pub port: u16,
}

impl Default for ApiServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_API_PORT,
        }
    }
}

/// Bộ đếm độc lập các HTTP request thực thi turn đang bay (RAII `HttpTurnGuard`).
#[derive(Debug, Default)]
pub struct HttpTurnCounter(AtomicUsize);

impl HttpTurnCounter {
    pub fn enter(self: &Arc<Self>) -> HttpTurnGuard {
        self.0.fetch_add(1, Ordering::Relaxed);
        HttpTurnGuard {
            counter: Arc::clone(self),
        }
    }

    pub fn active(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

pub struct HttpTurnGuard {
    counter: Arc<HttpTurnCounter>,
}

impl Drop for HttpTurnGuard {
    fn drop(&mut self) {
        self.counter.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Trạng thái chia sẻ cho toàn bộ Axum handlers.
#[derive(Clone)]
pub struct ApiAppState {
    pub hub_home: PathBuf,
    pub engine: Arc<WebTurnEngine>,
    pub assistant: Arc<AssistantService>,
    pub telegram: Arc<TelegramBridge>,
    pub stt: Arc<dyn hub_core::SpeechTranscriptionProvider>,
    pub tts: Option<Arc<dyn hub_core::LocalTtsProvider>>,
    pub chrome_host: Option<Arc<dyn ManagedBrowserController>>,
    pub shutdown_tx: Option<watch::Sender<bool>>,
    /// Control token bảo vệ toàn bộ `/admin/*` qua `Authorization: Bearer <token>`.
    pub control_token: String,
    /// Bộ đếm số HTTP turn đang xử lý song song (báo qua `/healthz`).
    pub http_turns: Arc<HttpTurnCounter>,
    /// Thời điểm khởi chạy gateway (dùng tính `uptimeSec` trên Dashboard).
    pub started_at: std::time::Instant,
}

fn extract_query_token(query: Option<&str>) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "token" && !v.is_empty() {
                let mut out = Vec::with_capacity(v.len());
                let bytes = v.as_bytes();
                let mut i = 0;
                while i < bytes.len() {
                    if bytes[i] == b'%' && i + 2 < bytes.len() {
                        if let (Some(a), Some(b)) = (
                            (bytes[i + 1] as char).to_digit(16),
                            (bytes[i + 2] as char).to_digit(16),
                        ) {
                            out.push(((a << 4) | b) as u8);
                            i += 3;
                            continue;
                        }
                    } else if bytes[i] == b'+' {
                        out.push(b' ');
                        i += 1;
                        continue;
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                return Some(String::from_utf8_lossy(&out).into_owned());
            }
        }
    }
    None
}

async fn require_admin_bearer(
    State(state): State<ApiAppState>,
    req: Request,
    next: Next,
) -> Response {
    if state.control_token.is_empty() {
        return next.run(req).await;
    }
    let auth_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .map(str::trim)
        .unwrap_or("");

    let is_ws_upgrade = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    let query_token = if bearer.is_empty() && is_ws_upgrade {
        extract_query_token(req.uri().query())
    } else {
        None
    };
    let supplied = if !bearer.is_empty() {
        bearer
    } else {
        query_token.as_deref().unwrap_or("")
    };

    if supplied.is_empty() || !constant_time_eq(supplied.as_bytes(), state.control_token.as_bytes())
    {
        let env = OpenAiErrorEnvelope {
            error: OpenAiErrorBody {
                message: "Thiếu hoặc sai Control Bearer token cho endpoint /admin/* (đọc tại ~/.codex-hub/control-token).".to_string(),
                error_type: "authentication_error".to_string(),
                code: "unauthorized".to_string(),
                retryable: false,
            },
        };
        return (StatusCode::UNAUTHORIZED, Json(env)).into_response();
    }
    next.run(req).await
}

/// Giới hạn kích thước JSON/body tối đa cho mọi HTTP route (64 MiB).
/// Mặc định của Axum chỉ là 2 MiB nên dễ gây `413 Payload Too Large` khi Codex đính kèm nhiều ảnh base64.
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Khởi tạo Axum Router đầy đủ các route public, admin (bảo vệ Bearer Auth) và OpenAPI docs.
pub fn build_router(state: ApiAppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers([
            axum::http::header::CONTENT_DISPOSITION,
            axum::http::HeaderName::from_static(HEADER_BUNDLE_PROFILE_COUNT),
            axum::http::HeaderName::from_static(HEADER_BUNDLE_FILE_COUNT),
            axum::http::HeaderName::from_static(HEADER_BUNDLE_WEBVIEW_COOKIE_COUNT),
            axum::http::HeaderName::from_static(HEADER_BUNDLE_FILENAME),
            axum::http::HeaderName::from_static(HEADER_TTS_ENGINE),
            axum::http::HeaderName::from_static(HEADER_TTS_VOICE),
            axum::http::HeaderName::from_static(HEADER_TTS_SAMPLE_RATE),
        ]);

    let public_routes = Router::new()
        .route(ROUTE_HEALTHZ, get(routes::healthz))
        .route(ROUTE_OPENAPI_JSON, get(routes::openapi_json))
        .route(ROUTE_SWAGGER_JSON, get(routes::openapi_json))
        .route(ROUTE_SWAGGER_UI, get(routes::swagger_ui_html))
        .route(ROUTE_SWAGGER_ALIAS, get(routes::swagger_ui_html))
        .route(ROUTE_V1_MODELS, get(routes::list_models))
        .route(
            ROUTE_V1_RESPONSES,
            get(routes::responses_unsupported_get).post(routes::create_response),
        )
        .route(ROUTE_V1_RESPONSES_COMPACT, post(routes::compact_response))
        .route(ROUTE_V2_RESPONSES, post(routes::create_v2_response))
        .route(ROUTE_V1_LIMITS, get(routes::list_limits))
        .route(
            ROUTE_V1_IMAGES_GENERATIONS,
            post(media::create_image_generation),
        )
        .route(ROUTE_V1_IMAGES_EDITS, post(media::create_image_edit))
        .route(
            ROUTE_V1_AUDIO_TRANSCRIPTIONS,
            post(stt_routes::create_audio_transcription)
                .layer(DefaultBodyLimit::max(stt_routes::MAX_AUDIO_UPLOAD_BYTES)),
        )
        .route(ROUTE_V1_AUDIO_SPEECH, post(tts_routes::create_audio_speech))
        .route(ROUTE_V1BETA_TTS, post(media::gemini_tts_generate))
        .route(
            ROUTE_ASSISTANT_MODELS,
            get(parity_routes::assistant_list_models),
        )
        .route(
            ROUTE_ASSISTANT_RESPONSES,
            get(parity_routes::assistant_responses_unsupported_get)
                .post(parity_routes::assistant_create_response),
        )
        .route(
            ROUTE_ASSISTANT_RESPONSES_COMPACT,
            post(parity_routes::assistant_compact_response),
        )
        .route(
            ROUTE_ASSISTANT_IMAGES_GEN,
            post(parity_routes::assistant_image_generation),
        )
        .route(
            ROUTE_ASSISTANT_IMAGES_EDIT,
            post(parity_routes::assistant_image_edit),
        );

    let admin_routes = Router::new()
        .route(
            ROUTE_ADMIN_DASHBOARD_SNAPSHOT,
            get(dashboard_routes::admin_dashboard_snapshot),
        )
        .route(
            ROUTE_ADMIN_DASHBOARD_EVENTS,
            get(dashboard_routes::admin_dashboard_events),
        )
        .route(ROUTE_ADMIN_DRAIN, post(routes::admin_drain))
        .route(ROUTE_ADMIN_RESUME, post(routes::admin_resume))
        .route(ROUTE_ADMIN_SHUTDOWN, post(routes::admin_shutdown))
        .route(ROUTE_ADMIN_CANCEL_TURN, post(routes::admin_cancel_turn))
        .route(
            ROUTE_ADMIN_INTERRUPT_TURN,
            post(routes::admin_interrupt_turn),
        )
        .route(ROUTE_ADMIN_CANCEL_TURNS, post(routes::admin_cancel_turns))
        .route(ROUTE_ADMIN_MODELS, get(routes::admin_get_models))
        .route(
            ROUTE_ADMIN_MODELS_OVERRIDE,
            put(routes::admin_model_override),
        )
        .route(
            ROUTE_ADMIN_MODELS_PROVIDER_TOGGLE,
            put(routes::admin_provider_toggle),
        )
        .route(ROUTE_ADMIN_MODELS_RESET, post(routes::admin_models_reset))
        .route(
            ROUTE_ADMIN_MODELS_REFRESH,
            post(routes::admin_models_refresh),
        )
        .route(ROUTE_ADMIN_LIMITS, get(routes::admin_get_limits))
        .route(
            ROUTE_ADMIN_LIMITS_REFRESH,
            post(routes::admin_limits_refresh),
        )
        .route(
            ROUTE_ADMIN_PROFILES,
            get(admin_extra::admin_list_profiles).post(admin_extra::admin_create_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_PAUSE,
            post(admin_extra::admin_pause_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_RESUME,
            post(admin_extra::admin_resume_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_IMAGE_GEN,
            put(admin_extra::admin_set_profile_image_generation),
        )
        .route(
            ROUTE_ADMIN_PROFILE_DELETE,
            delete(admin_extra::admin_delete_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_LOGIN,
            post(admin_extra::admin_login_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_LOGIN_COMPLETE,
            post(admin_extra::admin_complete_login_profile),
        )
        .route(
            ROUTE_ADMIN_PROFILE_WINDOW_MODE,
            put(admin_extra::admin_set_window_mode),
        )
        .route(
            ROUTE_ADMIN_PERFORMANCE,
            get(admin_extra::admin_get_performance),
        )
        .route(
            ROUTE_ADMIN_DIAGNOSTICS,
            get(admin_extra::admin_get_diagnostics),
        )
        .route(
            ROUTE_ADMIN_SETTINGS,
            get(admin_extra::admin_get_settings).put(admin_extra::admin_update_settings),
        )
        .route(ROUTE_ADMIN_STT_STATUS, get(stt_routes::admin_stt_status))
        .route(
            ROUTE_ADMIN_STT_DOWNLOAD,
            post(stt_routes::admin_stt_download_models),
        )
        .route(
            ROUTE_ADMIN_STT_DELETE_PACK,
            delete(stt_routes::admin_stt_delete_pack),
        )
        .route(ROUTE_ADMIN_STT_STREAM, get(stt_routes::admin_stt_stream_ws))
        .route(ROUTE_ADMIN_TTS_STATUS, get(tts_routes::admin_tts_status))
        .route(
            ROUTE_ADMIN_TTS_INSTALL,
            post(tts_routes::admin_tts_install).delete(tts_routes::admin_tts_uninstall),
        )
        .route(ROUTE_ADMIN_TTS_UNLOAD, post(tts_routes::admin_tts_unload))
        .route(ROUTE_ADMIN_BROWSERS, get(admin_extra::admin_list_browsers))
        .route(
            ROUTE_ADMIN_BROWSERS_INSTALL,
            post(admin_extra::admin_install_browser),
        )
        .route(
            ROUTE_ADMIN_PROFILES_EXPORT,
            post(parity_routes::admin_export_profiles),
        )
        .route(
            ROUTE_ADMIN_PROFILES_EXPORT_BINARY,
            post(parity_routes::admin_export_profiles_binary),
        )
        .route(
            ROUTE_ADMIN_PROFILES_IMPORT,
            post(parity_routes::admin_import_profiles),
        )
        .route(
            ROUTE_ADMIN_PROFILES_IMPORT_BINARY,
            post(parity_routes::admin_import_profiles_binary),
        )
        .route(
            ROUTE_ADMIN_PROFILES_INSPECT_BINARY,
            post(parity_routes::admin_inspect_profiles_binary),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT,
            get(parity_routes::admin_get_assistant).put(parity_routes::admin_update_assistant),
        )
        .route(
            ROUTE_ADMIN_TELEGRAM,
            get(parity_routes::admin_get_telegram).put(parity_routes::admin_update_telegram),
        )
        .route(
            ROUTE_ADMIN_TELEGRAM_START,
            post(parity_routes::admin_start_telegram),
        )
        .route(
            ROUTE_ADMIN_TELEGRAM_STOP,
            post(parity_routes::admin_stop_telegram),
        )
        .route(
            ROUTE_ADMIN_CODEX_STATUS,
            get(codex_routes::admin_codex_status),
        )
        .route(
            ROUTE_ADMIN_CODEX_CONNECT,
            post(codex_routes::admin_codex_connect),
        )
        .route(
            ROUTE_ADMIN_CODEX_DISCONNECT,
            post(codex_routes::admin_codex_disconnect),
        )
        .route(
            ROUTE_ADMIN_CODEX_SUBAGENTS,
            put(codex_routes::admin_codex_subagents),
        )
        .route(
            ROUTE_ADMIN_STORAGE,
            get(monitoring_routes::admin_get_storage),
        )
        .route(
            ROUTE_ADMIN_STORAGE_CLEAR_CACHES,
            post(monitoring_routes::admin_clear_storage_caches),
        )
        .route(
            ROUTE_ADMIN_STORAGE_REMOVE_ORPHANS,
            post(monitoring_routes::admin_remove_orphan_storage),
        )
        .route(
            ROUTE_ADMIN_FAILOVER,
            get(monitoring_routes::admin_get_failover)
                .put(monitoring_routes::admin_update_failover),
        )
        .route(ROUTE_ADMIN_USAGE, get(monitoring_routes::admin_get_usage))
        .route(
            ROUTE_ADMIN_USAGE_SETTINGS,
            put(monitoring_routes::admin_update_usage_settings),
        )
        .route(
            ROUTE_ADMIN_USAGE_CLEAR,
            post(monitoring_routes::admin_clear_usage),
        )
        .route(
            ROUTE_ADMIN_PERF_STATUS,
            get(monitoring_routes::admin_perf_status),
        )
        .route(
            ROUTE_ADMIN_PERF_SESSIONS,
            get(monitoring_routes::admin_perf_list_sessions),
        )
        .route(
            ROUTE_ADMIN_PERF_SESSION_GET,
            get(monitoring_routes::admin_perf_get_session),
        )
        .route(
            ROUTE_ADMIN_PERF_SESSION_START,
            post(monitoring_routes::admin_perf_start_session),
        )
        .route(
            ROUTE_ADMIN_PERF_SESSION_STOP,
            post(monitoring_routes::admin_perf_stop_session),
        )
        .route(
            ROUTE_ADMIN_DIAG_SETTINGS,
            get(monitoring_routes::admin_get_diag_settings)
                .put(monitoring_routes::admin_update_diag_settings),
        )
        .route(
            ROUTE_ADMIN_DIAG_CLEAR,
            post(monitoring_routes::admin_clear_diagnostics),
        )
        .route(
            ROUTE_ADMIN_DIAG_DETAIL,
            get(monitoring_routes::admin_get_diagnostic_detail),
        )
        .route(
            ROUTE_ADMIN_MCP,
            get(ecosystem_routes::admin_list_mcp).post(ecosystem_routes::admin_upsert_mcp),
        )
        .route(
            ROUTE_ADMIN_MCP_IMPORT,
            post(ecosystem_routes::admin_import_mcp),
        )
        .route(
            ROUTE_ADMIN_MCP_EXTERNAL,
            get(ecosystem_routes::admin_list_external_mcp),
        )
        .route(
            ROUTE_ADMIN_MCP_IMPORT_SOURCE,
            post(ecosystem_routes::admin_import_external_mcp_source),
        )
        .route(
            ROUTE_ADMIN_MCP_OPEN_CONFIG,
            post(ecosystem_routes::admin_open_mcp_config),
        )
        .route(
            ROUTE_ADMIN_MCP_DELETE,
            delete(ecosystem_routes::admin_delete_mcp),
        )
        .route(
            ROUTE_ADMIN_MCP_TOGGLE,
            put(ecosystem_routes::admin_toggle_mcp),
        )
        .route(
            ROUTE_ADMIN_MCP_POLICY,
            put(ecosystem_routes::admin_policy_mcp),
        )
        .route(ROUTE_ADMIN_MCP_TEST, post(ecosystem_routes::admin_test_mcp))
        .route(
            ROUTE_ADMIN_MCP_OAUTH_START,
            post(ecosystem_routes::admin_mcp_oauth_start),
        )
        .route(
            ROUTE_ADMIN_MCP_OAUTH_STATUS,
            get(ecosystem_routes::admin_mcp_oauth_status),
        )
        .route(
            ROUTE_ADMIN_MCP_OAUTH_COMPLETE,
            post(ecosystem_routes::admin_mcp_oauth_complete),
        )
        .route(
            ROUTE_ADMIN_MCP_OAUTH_LOGOUT,
            post(ecosystem_routes::admin_mcp_oauth_logout),
        )
        .route(
            ecosystem_routes::ROUTE_ADMIN_MCP_SYSTEM,
            get(ecosystem_routes::admin_list_system_mcp)
                .put(ecosystem_routes::admin_update_system_mcp),
        )
        .route(
            ecosystem_routes::ROUTE_ADMIN_MCP_ENV_CHECK,
            get(ecosystem_routes::admin_check_mcp_env),
        )
        .route(
            ROUTE_ADMIN_PERSONALIZATION,
            get(ecosystem_routes::admin_get_personalization)
                .put(ecosystem_routes::admin_update_personalization),
        )
        .route(ROUTE_ADMIN_SKILLS, get(ecosystem_routes::admin_list_skills))
        .route(
            ROUTE_ADMIN_SKILLS_TOGGLE,
            put(ecosystem_routes::admin_toggle_skill),
        )
        .route(
            ROUTE_ADMIN_SKILLS_DIRS,
            post(ecosystem_routes::admin_manage_skill_dirs),
        )
        .route(
            ROUTE_ADMIN_SKILLS_SYNC,
            post(ecosystem_routes::admin_sync_bundled_skills),
        )
        .route(
            ROUTE_ADMIN_SKILLS_OPEN_DIR,
            post(ecosystem_routes::admin_open_skill_dir),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_THREADS,
            get(ecosystem_routes::admin_assistant_threads)
                .post(assistant_chat_routes::admin_create_assistant_thread),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_THREAD_DELETE,
            delete(ecosystem_routes::admin_delete_assistant_thread)
                .patch(assistant_chat_routes::admin_update_assistant_thread),
        )
        .route(
            ROUTE_ADMIN_ASST_THREAD_FORK,
            post(assistant_chat_routes::admin_fork_assistant_thread),
        )
        .route(
            ROUTE_ADMIN_ASST_THREAD_MESSAGES,
            get(assistant_chat_routes::admin_get_assistant_messages),
        )
        .route(
            ROUTE_ADMIN_ASST_EVENTS,
            get(assistant_chat_routes::admin_assistant_events),
        )
        .route(
            ROUTE_ADMIN_ASST_CHAT_SEND,
            post(assistant_chat_routes::admin_assistant_chat_send),
        )
        .route(
            ROUTE_ADMIN_ASST_CHAT_STOP,
            post(assistant_chat_routes::admin_assistant_chat_stop),
        )
        .route(
            ROUTE_ADMIN_ASST_SIDE_QUESTION,
            post(assistant_chat_routes::admin_assistant_side_question),
        )
        .route(
            ROUTE_ADMIN_ASST_SIDE_QUESTION_PROMOTE,
            post(assistant_chat_routes::admin_promote_side_question),
        )
        .route(
            ROUTE_ADMIN_ASST_MEDIA,
            get(assistant_chat_routes::admin_assistant_media),
        )
        .route(
            ROUTE_ADMIN_ASST_MEMORY_REMEMBER,
            post(assistant_chat_routes::admin_assistant_memory_remember),
        )
        .route(
            ROUTE_ADMIN_ASST_MEMORY_SEARCH,
            get(assistant_chat_routes::admin_assistant_memory_search),
        )
        .route(
            ROUTE_ADMIN_ASST_SCHEDULES,
            get(assistant_chat_routes::admin_list_schedules)
                .post(assistant_chat_routes::admin_create_schedule),
        )
        .route(
            ROUTE_ADMIN_ASST_SCHEDULE_ITEM,
            put(assistant_chat_routes::admin_update_schedule)
                .delete(assistant_chat_routes::admin_delete_schedule),
        )
        .route(
            ROUTE_ADMIN_ASST_SCHEDULE_TOGGLE,
            post(assistant_chat_routes::admin_toggle_schedule),
        )
        .route(
            ROUTE_ADMIN_ASST_SCHEDULE_RUN,
            post(assistant_chat_routes::admin_run_schedule_now),
        )
        .route(
            ROUTE_ADMIN_ASST_ASYNC_JOBS,
            get(assistant_chat_routes::admin_list_async_jobs),
        )
        .route(
            ROUTE_ADMIN_ASST_ASYNC_JOB_CANCEL,
            post(assistant_chat_routes::admin_cancel_async_job),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_MEMORY,
            get(ecosystem_routes::admin_get_assistant_memory)
                .put(ecosystem_routes::admin_save_assistant_memory),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_AGENTS,
            get(ecosystem_routes::admin_list_assistant_agents)
                .post(ecosystem_routes::admin_create_assistant_agent),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_AGENT_ITEM,
            put(ecosystem_routes::admin_update_assistant_agent)
                .delete(ecosystem_routes::admin_delete_assistant_agent),
        )
        .route(
            ROUTE_ADMIN_ASSISTANT_AUDIT,
            get(ecosystem_routes::admin_assistant_audit),
        )
        .route(
            ROUTE_ADMIN_TG_PAIR_START,
            post(ecosystem_routes::admin_tg_pair_start),
        )
        .route(
            ROUTE_ADMIN_TG_PAIR_STATUS,
            get(ecosystem_routes::admin_tg_pair_status),
        )
        .route(
            ROUTE_ADMIN_TG_PAIR_CANCEL,
            post(ecosystem_routes::admin_tg_pair_cancel),
        )
        .route(ROUTE_ADMIN_DOCTOR, get(ecosystem_routes::admin_doctor))
        .route(
            ROUTE_ADMIN_CODEX_AUTO_COMPACT,
            put(ecosystem_routes::admin_codex_auto_compact),
        )
        .route(
            ROUTE_ADMIN_DIAG_OPEN_TRACE,
            post(polish_routes::admin_open_diagnostic_trace),
        )
        .route(
            ROUTE_ADMIN_PROFILE_REFRESH_REMINDER,
            post(polish_routes::admin_snooze_profile_reminder),
        )
        .route(
            ROUTE_ADMIN_UI_STATE,
            get(polish_routes::admin_get_ui_state).put(polish_routes::admin_update_ui_state),
        )
        .route(
            ROUTE_ADMIN_UPDATER_SETTINGS,
            get(polish_routes::admin_get_updater_settings)
                .put(polish_routes::admin_update_updater_settings),
        )
        .route(
            ROUTE_ADMIN_UPDATER_CHECK,
            post(polish_routes::admin_check_updates),
        )
        .route(
            ROUTE_ADMIN_UPDATER_IGNORE,
            post(polish_routes::admin_ignore_update),
        )
        .route(
            ROUTE_ADMIN_OPEN_URL,
            post(polish_routes::admin_open_external_url),
        )
        .route(
            ROUTE_ADMIN_PROJECTS,
            get(workspace_routes::admin_list_projects).post(workspace_routes::admin_create_project),
        )
        .route(
            ROUTE_ADMIN_PROJECT_ITEM,
            axum::routing::patch(workspace_routes::admin_update_project)
                .delete(workspace_routes::admin_delete_project),
        )
        .route(
            ROUTE_ADMIN_PROJECT_TREE,
            get(workspace_routes::admin_project_tree),
        )
        .route(
            ROUTE_ADMIN_PROJECT_FILE,
            get(workspace_routes::admin_project_file),
        )
        .route(
            ROUTE_ADMIN_PROJECT_FILE_RAW,
            get(workspace_routes::admin_project_file_raw),
        )
        .route(
            ROUTE_ADMIN_PROJECT_OPEN_IDE,
            post(workspace_routes::admin_project_open_ide),
        )
        .route(
            ROUTE_ADMIN_PROJECT_FILE_DELETE,
            post(workspace_routes::admin_project_file_delete),
        )
        .route(
            ROUTE_ADMIN_PROJECT_FILE_RENAME,
            post(workspace_routes::admin_project_file_rename),
        )
        .route(
            ROUTE_ADMIN_PROJECT_FILE_CREATE,
            post(workspace_routes::admin_project_file_create),
        )
        .route(
            ROUTE_ADMIN_PROJECT_GIT_DIFF,
            get(workspace_routes::admin_project_git_diff),
        )
        .route(
            ROUTE_ADMIN_PROJECT_GIT_COMMIT,
            post(workspace_routes::admin_project_git_commit),
        )
        .route(
            ROUTE_ADMIN_PROJECT_GIT_DISCARD,
            post(workspace_routes::admin_project_git_discard),
        )
        .route(
            ROUTE_ADMIN_PROJECT_TERMINAL_WS,
            get(terminal_pty::admin_project_terminal_ws),
        )
        .route(
            ROUTE_ADMIN_PROJECT_TERMINAL_RUN,
            post(workspace_routes::admin_project_terminal_run),
        )
        .route(
            ROUTE_ADMIN_PROJECT_TERMINAL_STOP,
            post(workspace_routes::admin_project_terminal_stop),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_admin_bearer,
        ));

    public_routes
        .merge(admin_routes)
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(cors)
        .with_state(state)
}

/// Khởi chạy HTTP server trên `TcpListener` đã bind sẵn và dừng êm ái khi `shutdown_rx` được kích hoạt.
pub async fn serve_api_with_listener(
    listener: TcpListener,
    state: ApiAppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), HubError> {
    let router = build_router(state);

    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            while !*shutdown_rx.borrow() {
                if shutdown_rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await
        .map_err(|e| HubError::Internal(format!("HTTP server lỗi: {e}")))
}

/// Khởi chạy HTTP server và dừng êm ái khi `shutdown_rx` được kích hoạt.
pub async fn serve_api(
    config: &ApiServerConfig,
    state: ApiAppState,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<(), HubError> {
    let addr = format!("{}:{}", config.host, config.port);
    let listener = TcpListener::bind(&addr).await?;
    serve_api_with_listener(listener, state, shutdown_rx).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, ImageGenerationProvider,
        ImageTurnInput, ImageTurnOutput, ProviderId, SpeechSynthesisProvider, SpeechTurnInput,
        SpeechTurnOutput, SurfaceAcquireRequest, WebTextTurnInput, WebTextTurnOutput,
        WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};
    use serde_json::{json, Value};
    use std::fs;
    use tower::ServiceExt;
    use uuid::Uuid;

    struct FakeHost;
    #[async_trait::async_trait]
    impl BrowserSurfaceHost for FakeHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "fake-s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _surface_id: &str, _retain: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _provider: ProviderId,
            _profile_id: &str,
            _mode: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    struct FakeGemini;
    #[async_trait::async_trait]
    impl WebTextTurnProvider for FakeGemini {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let raw = if input.prompt.contains("PATCH_TEST") {
                "[[RESP]][[PATCH]]*** Begin Patch\n*** End Patch[[/PATCH]][[/RESP]]"
            } else if input.prompt.contains("FUNC_TEST") {
                "[[RESP]][[CALL]]{\"name\":\"shell_command\",\"arguments\":{\"command\":\"pwd\"}}[[/CALL]][[/RESP]]"
            } else {
                "[[RESP]]Xin chào từ hub-api![[/RESP]]"
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("conv-api-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 3,
                timing: Default::default(),
            })
        }
    }

    #[async_trait::async_trait]
    impl ImageGenerationProvider for FakeGemini {
        async fn generate_image(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: ImageTurnInput,
        ) -> Result<ImageTurnOutput, HubError> {
            let tag = format!("img:{}:refs={}", input.prompt, input.reference_images.len());
            Ok(ImageTurnOutput {
                mime_type: "image/png".into(),
                bytes: tag.into_bytes(),
                width: Some(1024),
                height: Some(1024),
            })
        }
    }

    struct FakeAiStudio;
    #[async_trait::async_trait]
    impl SpeechSynthesisProvider for FakeAiStudio {
        async fn synthesize_speech(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: SpeechTurnInput,
        ) -> Result<SpeechTurnOutput, HubError> {
            Ok(SpeechTurnOutput {
                mime_type: "audio/wav".into(),
                audio_bytes: format!("wav:{}", input.text).into_bytes(),
            })
        }
    }

    fn setup_router(tmp: &std::path::Path) -> Router {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        profiles
            .create_profile(ProviderId::AiStudio, "tts", Some("TTS"))
            .expect("tts profile");
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig::default(),
        ));
        let fg = Arc::new(FakeGemini);
        engine.register_text_provider(fg.clone());
        engine.register_image_provider(ProviderId::Gemini, fg);
        engine.register_speech_provider(ProviderId::AiStudio, Arc::new(FakeAiStudio));
        let (tx, _rx) = watch::channel(false);
        let assistant = Arc::new(AssistantService::new(tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(tmp, assistant.clone()));
        build_router(ApiAppState {
            hub_home: tmp.to_path_buf(),
            engine,
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: Some(tx),
            control_token: "test-control-token-123456".to_string(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        })
    }

    async fn read_body_string(resp: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("bytes");
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    #[tokio::test]
    async fn openapi_3_0_3_matches_every_registered_axum_route() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-oa-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);

        let resp = app
            .oneshot(
                Request::builder()
                    .uri(ROUTE_OPENAPI_JSON)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(resp.status(), StatusCode::OK);
        let spec: Value = serde_json::from_str(&read_body_string(resp).await).expect("json");
        assert_eq!(spec["openapi"], "3.0.3");
        let paths = spec["paths"].as_object().expect("paths object");

        for (method, path) in REGISTERED_API_ROUTES {
            let entry = paths
                .get(*path)
                .unwrap_or_else(|| panic!("OpenAPI thiếu path '{path}'"));
            assert!(
                entry.get(*method).is_some(),
                "OpenAPI thiếu method '{method}' cho path '{path}'"
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn binary_profile_export_import_round_trip_supports_utf8_password() {
        use base64::engine::general_purpose::STANDARD as B64;
        use base64::Engine;

        let src = std::env::temp_dir().join(format!("codex-hub-api-exp-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-api-imp-{}", Uuid::new_v4()));
        let app_src = setup_router(&src);
        let profiles = ProfileStore::new(&src);
        let ud = profiles
            .profile_dir(ProviderId::Gemini, "main")
            .expect("dir")
            .join("user-data/Default");
        fs::create_dir_all(&ud).expect("mkdir");
        fs::write(ud.join("Cookies"), b"bin-cookie").expect("cookie");
        let password = "mật-khẩu-tiếng-Việt-123";
        let export_resp = app_src
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_EXPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "password": password,
                            "includeChromeUserData": true
                        })
                        .to_string(),
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(export_resp.status(), StatusCode::OK);
        assert_eq!(
            export_resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/octet-stream")
        );
        assert_eq!(
            export_resp
                .headers()
                .get(HEADER_BUNDLE_PROFILE_COUNT)
                .and_then(|v| v.to_str().ok()),
            Some("2")
        );
        let bundle_bytes = axum::body::to_bytes(export_resp.into_body(), 10 * 1024 * 1024)
            .await
            .expect("bytes");
        assert!(bundle_bytes.starts_with(hub_browser_host::bundle::BUNDLE_MAGIC));

        let app_dst = setup_router(&dst);
        let bad_resp = app_dst
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_IMPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/octet-stream")
                    .header(HEADER_BUNDLE_PASSWORD_B64, B64.encode("sai-mật-khẩu"))
                    .body(Body::from(bundle_bytes.clone()))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        let imp_resp = app_dst
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_IMPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/octet-stream")
                    .header(HEADER_BUNDLE_PASSWORD_B64, B64.encode(password))
                    .header(HEADER_BUNDLE_OVERWRITE, "true")
                    .body(Body::from(bundle_bytes))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(imp_resp.status(), StatusCode::OK);
        let body_json: Value =
            serde_json::from_str(&read_body_string(imp_resp).await).expect("json");
        assert_eq!(body_json["ok"], true);
        let imported = body_json["importedProfiles"]
            .as_array()
            .expect("imported array");
        assert!(imported.iter().any(|v| v == "gemini/main"));
        assert_eq!(
            fs::read(dst.join("profiles/gemini/main/user-data/Default/Cookies")).expect("cookie"),
            b"bin-cookie"
        );

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[tokio::test]
    async fn binary_profile_export_filters_selected_profiles() {
        let src = std::env::temp_dir().join(format!("codex-hub-api-sel-exp-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-api-sel-imp-{}", Uuid::new_v4()));
        let app_src = setup_router(&src);
        let export_resp = app_src
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_EXPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "password": "secret-password",
                            "includeChromeUserData": false,
                            "selectedProfiles": ["gemini/main"]
                        })
                        .to_string(),
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(export_resp.status(), StatusCode::OK);
        assert_eq!(
            export_resp
                .headers()
                .get(HEADER_BUNDLE_PROFILE_COUNT)
                .and_then(|v| v.to_str().ok()),
            Some("1")
        );
        let bytes = axum::body::to_bytes(export_resp.into_body(), 10 * 1024 * 1024)
            .await
            .expect("bytes");
        let summary =
            hub_browser_host::import_profiles_bundle(&dst, &bytes, "secret-password", false)
                .expect("import");
        assert_eq!(summary.imported_profiles, vec!["gemini/main"]);
        assert!(!dst.join("profiles/ai-studio/tts").exists());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[tokio::test]
    async fn binary_profile_inspect_and_selective_import_works() {
        use base64::engine::general_purpose::STANDARD as B64;
        use base64::Engine;

        let src = std::env::temp_dir().join(format!("codex-hub-api-ins-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-api-ins-dst-{}", Uuid::new_v4()));
        let app_src = setup_router(&src);
        let export_resp = app_src
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_EXPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "password": "secret-password",
                            "includeChromeUserData": false
                        })
                        .to_string(),
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        let bundle = axum::body::to_bytes(export_resp.into_body(), 10 * 1024 * 1024)
            .await
            .expect("bytes");

        let app_dst = setup_router(&dst);
        // Xóa ai-studio/tts ở dst để kiểm tra phân biệt exists=true/false
        let _ = fs::remove_dir_all(dst.join("profiles/ai-studio/tts"));

        let bad_resp = app_dst
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_INSPECT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/octet-stream")
                    .header(HEADER_BUNDLE_PASSWORD_B64, B64.encode("wrong-pass"))
                    .body(Body::from(bundle.clone()))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        let inspect_resp = app_dst
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_INSPECT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/octet-stream")
                    .header(HEADER_BUNDLE_PASSWORD_B64, B64.encode("secret-password"))
                    .body(Body::from(bundle.clone()))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(inspect_resp.status(), StatusCode::OK);
        let preview: Value =
            serde_json::from_str(&read_body_string(inspect_resp).await).expect("json");
        assert_eq!(preview["ok"], true);
        let items = preview["profiles"].as_array().expect("profiles");
        assert_eq!(items.len(), 2);
        assert!(items
            .iter()
            .any(|p| p["provider"] == "gemini" && p["exists"] == true));
        assert!(items
            .iter()
            .any(|p| p["provider"] == "ai-studio" && p["exists"] == false));

        let selected_b64 = B64.encode(serde_json::json!(["ai-studio/tts"]).to_string());
        let imp_resp = app_dst
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(ROUTE_ADMIN_PROFILES_IMPORT_BINARY)
                    .header("authorization", "Bearer test-control-token-123456")
                    .header("content-type", "application/octet-stream")
                    .header(HEADER_BUNDLE_PASSWORD_B64, B64.encode("secret-password"))
                    .header(HEADER_BUNDLE_SELECTED_B64, selected_b64)
                    .body(Body::from(bundle))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(imp_resp.status(), StatusCode::OK);
        let imp_json: Value =
            serde_json::from_str(&read_body_string(imp_resp).await).expect("json");
        assert_eq!(
            imp_json["importedProfiles"],
            serde_json::json!(["ai-studio/tts"])
        );
        assert!(dst.join("profiles/ai-studio/tts/meta.json").exists());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[tokio::test]
    async fn v2_responses_forwards_reasoning_effort_and_conversation_key() {
        #[derive(Default)]
        struct CaptureGemini(std::sync::Mutex<Vec<WebTextTurnInput>>);
        #[async_trait::async_trait]
        impl WebTextTurnProvider for CaptureGemini {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.0.lock().unwrap().push(input);
                Ok(WebTextTurnOutput {
                    raw_response: "ok".into(),
                    conversation_id: Some("conv-v2-1".into()),
                    extraction_source: "dom-markdown".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-api-v2-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let capture = Arc::new(CaptureGemini::default());
        engine.register_text_provider(capture.clone());
        let (tx, _rx) = watch::channel(false);
        let assistant = Arc::new(AssistantService::new(&tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(&tmp, assistant.clone()));
        let app = build_router(ApiAppState {
            hub_home: tmp.clone(),
            engine,
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                &tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                &tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: Some(tx),
            control_token: "test-control-token-123456".to_string(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        });

        let r = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/responses")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "model": "gemini/helium",
                            "prompt": "Xin chào",
                            "reasoning": "high",
                            "conversation_key": "ck_1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let calls = capture.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].reasoning_effort.as_deref(), Some("high"));
        assert_eq!(calls[0].conversation_key.as_deref(), Some("ck_1"));
        assert_eq!(calls[0].model_slug, "helium");
        drop(calls);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serves_models_responses_sse_tools_compact_and_admin_flow() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-e2e-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);

        // /healthz
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // /v1/models (gemini/auto đứng đầu với priority 0)
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let has_etag = r.headers().get("etag").is_some();
        let models: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert!(has_etag, "/v1/models phải trả header ETag");
        assert_eq!(models["data"][0]["id"], "gemini/auto");
        assert_eq!(models["data"][0]["priority"], 0);
        assert_eq!(models["models"][0]["slug"], "gemini/auto");
        assert!(tmp.join("catalog.json").is_file());

        // GET /v1/responses -> 426
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/responses")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UPGRADE_REQUIRED);

        // POST /v1/responses (non-stream)
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/responses")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "model": "gemini/auto", "stream": false, "input": "hi" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(body["status"], "completed");
        assert!(body["output"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("hub-api"));

        // POST /v1/responses (SSE stream với apply_patch custom_tool_call)
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/responses")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "model": "gemini/auto",
                            "stream": true,
                            "input": "PATCH_TEST",
                            "tools": [{ "type": "custom", "name": "apply_patch", "description": "patch" }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let sse_text = read_body_string(r).await;
        assert!(sse_text.contains("response.created"));
        assert!(sse_text.contains("custom_tool_call"));
        assert!(sse_text.contains("response.custom_tool_call_input.delta"));
        assert!(sse_text.contains("response.completed"));
        assert!(sse_text.contains("[DONE]"));

        // POST /v1/responses/compact
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/responses/compact")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "model": "gemini/auto", "input": "compact me" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cmp: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(cmp["output"][0]["type"], "compaction");

        // Drain -> chặn turn mới -> Resume
        let _ = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/drain")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let blocked = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/responses")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "model": "gemini/auto", "input": "blocked" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::BAD_GATEWAY);
        let _ = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/resume")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serves_control_center_admin_endpoints() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-cc-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);

        // Thiếu hoặc sai Bearer token -> phải trả 401
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/models")
                    .header("authorization", "Bearer wrong-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        // OpenAPI có securitySchemes.BearerAuth
        let oa = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let oa_json: Value = serde_json::from_str(&read_body_string(oa).await).unwrap();
        assert!(oa_json["components"]["securitySchemes"]["BearerAuth"].is_object());

        // Create & list profile
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/profiles")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::from(
                        json!({ "provider": "gemini", "profileId": "work", "displayName": "Work" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/profiles")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(list["data"].as_array().unwrap().len(), 3);

        // Settings GET & PUT
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/settings")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let mut settings: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        settings["lowResource"]["enabled"] = json!(true);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/admin/settings")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer test-control-token-123456")
                    .body(Body::from(settings.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // Performance, Diagnostics, Browsers, Codex Status
        for path in [
            "/admin/performance",
            "/admin/diagnostics",
            "/admin/browsers",
            "/admin/codex/status",
        ] {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("authorization", "Bearer test-control-token-123456")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "failed {path}");
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serves_images_generations_edits_and_gemini_tts() {
        use base64::Engine;
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-media-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);

        // POST /v1/images/generations
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/generations")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "prompt": "meo", "size": "1024x1024" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let b64 = body["data"][0]["b64_json"].as_str().unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "img:meo:refs=0");

        // POST /v1/images/edits (JSON)
        let ref_b64 = base64::engine::general_purpose::STANDARD.encode(b"ref-img");
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "prompt": "doi nen", "image_base64": ref_b64 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body["data"][0]["b64_json"].as_str().unwrap())
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "img:doi nen:refs=1");

        // POST /v1/images/edits (JSON - tương thích payload image_url của Podcast Studio / OpenAI)
        let ref_data_url = format!("data:image/png;base64,{ref_b64}");
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "model": "gemini/auto",
                            "prompt": "doi nen podcast",
                            "output_format": "png",
                            "size": "1536x1024",
                            "images": [{ "image_url": ref_data_url }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body["data"][0]["b64_json"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "img:doi nen podcast:refs=1"
        );

        // POST /v1/images/edits (JSON - hỗ trợ mảng chuỗi data URL + trường đơn `image` kèm newline base64)
        let wrapped_b64 = format!("{}\n{}", &ref_b64[..4], &ref_b64[4..]);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "prompt": "ghep hai anh",
                            "image": { "b64_json": wrapped_b64 },
                            "images": [format!("data:image/jpeg;base64,{ref_b64}")]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body["data"][0]["b64_json"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "img:ghep hai anh:refs=2"
        );

        // POST /v1/images/edits (JSON - báo 400 rõ ràng khi thiếu ảnh nguồn hoặc thiếu field dữ liệu ảnh)
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "prompt": "khong co anh" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let err_body = read_body_string(r).await;
        assert!(err_body.contains("ít nhất 1 ảnh nguồn"));

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "prompt": "thieu du lieu", "images": [{}] }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let err_body = read_body_string(r).await;
        assert!(err_body.contains("image_url") && err_body.contains("b64_json"));

        // POST /v1/images/edits (multipart/form-data)
        let boundary = "----CodexHubBoundary";
        let mp_body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nve lai\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"src.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--{boundary}--\r\n"
        );
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/edits")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(mp_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body["data"][0]["b64_json"].as_str().unwrap())
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "img:ve lai:refs=1");

        // POST /v1beta/models/gemini-2.5-pro-preview-tts:generateContent
        let r = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1beta/models/gemini-2.5-pro-preview-tts:generateContent")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "contents": [{ "parts": [{ "text": "Xin chao TTS" }] }],
                            "generationConfig": {
                                "temperature": 0.7,
                                "speechConfig": {
                                    "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": "Puck" } }
                                }
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let tts: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let inline = tts["candidates"][0]["content"]["parts"][0]["inlineData"]["data"]
            .as_str()
            .unwrap();
        let wav = base64::engine::general_purpose::STANDARD
            .decode(inline)
            .unwrap();
        assert_eq!(String::from_utf8(wav).unwrap(), "wav:Xin chao TTS");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serves_phase_7b_monitoring_storage_failover_and_sse_tts() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-7b-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);
        let auth = "Bearer test-control-token-123456";

        // GET /clients/assistant/v1/responses -> 426 Upgrade Required
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ASSISTANT_RESPONSES)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UPGRADE_REQUIRED);

        // POST /v1beta/models/...:streamGenerateContent -> SSE text/event-stream
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1beta/models/gemini-2.5-pro-preview-tts:streamGenerateContent?alt=sse")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "contents": [{ "parts": [{ "text": "Stream TTS" }] }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let ct = r
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("text/event-stream"));
        let sse_body = read_body_string(r).await;
        assert!(sse_body.contains("data:"));
        assert!(sse_body.contains("inlineData"));

        // Thiếu Bearer token trên /admin/storage -> 401
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_STORAGE)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        // Có Bearer token -> storage, failover, usage, perf sessions, diagnostics settings OK
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_STORAGE)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_FAILOVER)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "autoSwitchOnQuota": true,
                            "autoSwitchOnAuth": false,
                            "loadBalance": true,
                            "autoSwitchProviders": ["gemini"],
                            "loadBalanceProviders": ["gemini"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(ROUTE_ADMIN_PERF_SESSION_START)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "name": "api-bench" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(ROUTE_ADMIN_PERF_SESSION_STOP)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_USAGE)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let usage: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(usage["tts"]["requests"], 1);

        let r = app
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_DIAG_SETTINGS)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serves_phase_8_ecosystem_personalization_skills_pairing_and_doctor() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-8-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);
        let auth = "Bearer test-control-token-123456";

        // Personalization PUT -> GET
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_PERSONALIZATION)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "userName": "Huy",
                            "preferredLanguage": "vi",
                            "tone": "direct",
                            "customInstructions": "Phản biện thẳng thắn",
                            "memoryHint": "Mac M1 16GB",
                            "memoryEnabled": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // Skills sync bundled -> list
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(ROUTE_ADMIN_SKILLS_SYNC)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_SKILLS)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let snap: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert!(snap["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "codex-hub-guide" && s["source"] == "builtin"));
        assert!(snap["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "skill-creator" && s["source"] == "builtin"));

        // System MCP list -> toggle off -> verify -> env-check
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ecosystem_routes::ROUTE_ADMIN_MCP_SYSTEM)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sys_list: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(sys_list["data"].as_array().unwrap().len(), 3);
        assert!(sys_list["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "hub_self"));

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ecosystem_routes::ROUTE_ADMIN_MCP_SYSTEM)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"id":"hub_media","enabled":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sys_after: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(sys_after["data"][0]["id"], "hub_media");
        assert_eq!(sys_after["data"][0]["enabled"], false);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ecosystem_routes::ROUTE_ADMIN_MCP_ENV_CHECK)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let env_json: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert!(env_json["platform"].is_string());

        // Telegram pairing start -> status -> cancel
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(ROUTE_ADMIN_TG_PAIR_START)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let pair: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(pair["active"], true);
        assert!(pair["code"].as_str().is_some());

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(ROUTE_ADMIN_TG_PAIR_CANCEL)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // Assistant threads / memory / audit / doctor
        for path in [
            ROUTE_ADMIN_ASSISTANT_THREADS,
            ROUTE_ADMIN_ASSISTANT_MEMORY,
            ROUTE_ADMIN_ASSISTANT_AUDIT,
            ROUTE_ADMIN_DOCTOR,
        ] {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("authorization", auth)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "path failed: {path}");
        }

        // PUT /admin/assistant/memory -> GET kiểm chứng lưu đúng nội dung.
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_ASSISTANT_MEMORY)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "tab": "notes",
                            "content": "# Ghi chú\n- Test Dot 2"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let mem: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert!(mem["notes"].as_str().unwrap_or("").contains("Test Dot 2"));
        assert!(mem["memoryDir"].as_str().is_some());

        // PUT /admin/assistant với defaultReasoningEffort hợp lệ + không hợp lệ.
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_ASSISTANT)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "enabled": true,
                            "defaultModel": "gemini/auto",
                            "defaultReasoningEffort": "high",
                            "personaPrompt": null,
                            "maxHistoryTurns": 20,
                            "codexMcpEnabled": false,
                            "memoryEnabled": true,
                            "skillsEnabled": true,
                            "securityFullAccess": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let asst_cfg: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(asst_cfg["defaultReasoningEffort"], "high");

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_ASSISTANT)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "enabled": true,
                            "defaultModel": "gemini/auto",
                            "defaultReasoningEffort": "invalid-level",
                            "personaPrompt": null,
                            "maxHistoryTurns": 20
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);

        // GET /admin/models trả providerEnabled map phản ánh đúng trạng thái toggle.
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(ROUTE_ADMIN_MODELS_PROVIDER_TOGGLE)
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "provider": "chatgpt", "enabled": false }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_MODELS)
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let models_resp: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(models_resp["providerEnabled"]["chatgpt"], false);
        assert_eq!(models_resp["providerEnabled"]["gemini"], true);

        // DELETE thread không tồn tại -> 400.
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/admin/assistant/threads/non-existent")
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn cancels_backend_turn_immediately_when_sse_client_disconnects() {
        struct HangingAdapter;
        #[async_trait::async_trait]
        impl WebTextTurnProvider for HangingAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                _i: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]never[[/RESP]]".into(),
                    conversation_id: None,
                    extraction_source: "mock".into(),
                    elapsed_ms: 0,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-api-sse-cancel-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", None)
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                ..TurnEngineConfig::default()
            },
        ));
        engine.register_text_provider(Arc::new(HangingAdapter));
        let assistant = Arc::new(AssistantService::new(&tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(&tmp, assistant.clone()));
        let state = ApiAppState {
            hub_home: tmp.clone(),
            engine: engine.clone(),
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                &tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                &tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: None,
            control_token: String::new(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = build_router(state.clone());
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .expect("client");
        let mut resp = client
            .post(format!("http://{addr}/v1/responses"))
            .json(&json!({
                "model": "gemini/auto",
                "stream": true,
                "input": "hang please"
            }))
            .send()
            .await
            .expect("send");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);

        // Đọc đúng chunk đầu (response.created) rồi drop response để ngắt TCP/SSE ngay lập tức.
        let chunk = resp.chunk().await.expect("chunk");
        assert!(chunk.is_some());
        drop(resp);

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
        loop {
            let h: Value = client
                .get(format!("http://{addr}/healthz"))
                .send()
                .await
                .expect("healthz")
                .json()
                .await
                .expect("json");
            if h["activeTurns"] == 0 && h["httpActiveTurns"] == 0 {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("Turn không tự hủy sau khi SSE client ngắt kết nối: {h}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn dashboard_snapshot_requires_bearer_and_returns_all_sections() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-dash-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);

        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_DASHBOARD_SNAPSHOT)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let ok_resp = app
            .oneshot(
                Request::builder()
                    .uri(ROUTE_ADMIN_DASHBOARD_SNAPSHOT)
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&read_body_string(ok_resp).await).expect("json");
        for key in [
            "generatedAtMs",
            "gateway",
            "alerts",
            "liveTurns",
            "profiles",
            "resources",
            "todayStats",
            "recentEvents",
            "assistant",
        ] {
            assert!(body.get(key).is_some(), "snapshot thiếu trường '{key}'");
        }
        assert!(
            body["gateway"]["maxConcurrentTurnsPerProfile"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dashboard_alerts_builder_covers_all_conditions() {
        use dashboard_routes::{
            build_dashboard_alerts, DashboardAlertInput, DashboardProfileHealthDto,
            HIGH_CACHE_THRESHOLD_BYTES,
        };
        let profiles = vec![DashboardProfileHealthDto {
            provider: "gemini".into(),
            id: "main".into(),
            status: "signed_out".into(),
            reset_at_ms: None,
            active_tabs: 0,
            last_used_at_ms: None,
            session_refresh_due: false,
            window_mode: None,
            prefer_headed: false,
            disable_image_generation: false,
        }];
        let blocked = vec![(
            "gemini".to_string(),
            "b1".to_string(),
            "unusual traffic".to_string(),
        )];
        let exhausted = vec![("chatgpt".to_string(), "q1".to_string())];
        let alerts = build_dashboard_alerts(&DashboardAlertInput {
            startup_error: Some("Port 17841 busy"),
            chrome_missing: true,
            codex_connected: false,
            profiles: &profiles,
            blocked_profiles: &blocked,
            exhausted_profiles: &exhausted,
            defunct_count: 2,
            cache_bytes: HIGH_CACHE_THRESHOLD_BYTES + 1024,
        });
        let codes: Vec<&str> = alerts.iter().map(|a| a.code.as_str()).collect();
        for expected in [
            "port_conflict",
            "chrome_missing",
            "profile_blocked_captcha",
            "profile_signed_out",
            "profile_quota_exhausted",
            "zombie_detected",
            "high_cache",
            "codex_disconnected",
        ] {
            assert!(
                codes.contains(&expected),
                "thiếu alert '{expected}' trong {codes:?}"
            );
        }
    }

    #[tokio::test]
    async fn dashboard_events_sse_streams_initial_snapshot_and_closes_cleanly() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-dsse-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let assistant = Arc::new(AssistantService::new(&tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(&tmp, assistant.clone()));
        let state = ApiAppState {
            hub_home: tmp.clone(),
            engine,
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                &tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                &tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: None,
            control_token: "dash-sse-tok".to_string(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = build_router(state);
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .build()
            .expect("client");
        let mut resp = client
            .get(format!("http://{addr}{ROUTE_ADMIN_DASHBOARD_EVENTS}"))
            .header("authorization", "Bearer dash-sse-tok")
            .send()
            .await
            .expect("sse");
        assert_eq!(resp.status(), StatusCode::OK);
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ct.contains("text/event-stream"),
            "unexpected content-type: {ct}"
        );

        let chunk = tokio::time::timeout(std::time::Duration::from_secs(3), resp.chunk())
            .await
            .expect("first sse chunk timeout")
            .expect("chunk ok")
            .expect("some bytes");
        let text = String::from_utf8_lossy(&chunk);
        assert!(
            text.contains("event: snapshot"),
            "chunk missing event: snapshot => {text}"
        );
        assert!(
            text.contains("\"gateway\""),
            "chunk missing gateway => {text}"
        );
        drop(resp);

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn setup_and_dashboard_share_effective_blocked_status_with_ttl() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-sync-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        profiles
            .set_auth_status(
                ProviderId::Gemini,
                "main",
                hub_browser_host::ProfileAuthStatus::SignedIn,
            )
            .expect("signed_in");
        let limits = LimitStore::new(&tmp);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("epoch")
            .as_millis() as u64;
        // 1. Bản ghi blocked mới (< 30 phút, chưa có turn thành công) -> cả Setup & Dashboard cùng báo "blocked".
        limits
            .upsert_record(hub_browser_host::ProfileLimitRecord {
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                status: hub_browser_host::LimitStatus::Ok,
                plan_name: None,
                reset_at_ms: None,
                summary: "About this page | Our systems have detected unusual traffic".into(),
                checked_at_ms: now_ms - 60_000,
                model_cooldowns: Default::default(),
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: None,
            })
            .expect("upsert active blocked");

        let failover = ProfileFailoverCoordinator::new(
            profiles.clone(),
            limits.clone(),
            FailoverSettings::default(),
        );
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits.clone(),
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let assistant = Arc::new(AssistantService::new(&tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(&tmp, assistant.clone()));
        let app = build_router(ApiAppState {
            hub_home: tmp.clone(),
            engine,
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                &tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                &tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: None,
            control_token: "sync-tok".to_string(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        });

        let get_statuses = |app: Router| async move {
            let p_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(ROUTE_ADMIN_PROFILES)
                        .header(header::AUTHORIZATION, "Bearer sync-tok")
                        .body(Body::empty())
                        .expect("req"),
                )
                .await
                .expect("resp");
            let p_json: Value =
                serde_json::from_str(&read_body_string(p_resp).await).expect("json");
            let d_resp = app
                .oneshot(
                    Request::builder()
                        .uri(ROUTE_ADMIN_DASHBOARD_SNAPSHOT)
                        .header(header::AUTHORIZATION, "Bearer sync-tok")
                        .body(Body::empty())
                        .expect("req"),
                )
                .await
                .expect("resp");
            let d_json: Value =
                serde_json::from_str(&read_body_string(d_resp).await).expect("json");
            (
                p_json["data"][0]["status"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                d_json["profiles"][0]["status"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            )
        };

        let (setup_st, dash_st) = get_statuses(app.clone()).await;
        assert_eq!(setup_st, "blocked");
        assert_eq!(dash_st, "blocked");

        // 2. Bản ghi blocked đã quá 30 phút (stale) -> cả Setup & Dashboard cùng tự hạ về "ready".
        limits
            .upsert_record(hub_browser_host::ProfileLimitRecord {
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                status: hub_browser_host::LimitStatus::Blocked,
                plan_name: None,
                reset_at_ms: None,
                summary: "unusual traffic".into(),
                checked_at_ms: now_ms - hub_browser_host::BLOCKED_STATUS_TTL_MS - 5_000,
                model_cooldowns: Default::default(),
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: None,
            })
            .expect("upsert stale blocked");

        let (setup_st2, dash_st2) = get_statuses(app).await;
        assert_eq!(setup_st2, "ready");
        assert_eq!(dash_st2, "ready");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn accepts_request_body_larger_than_axum_2mb_default() {
        let tmp = std::env::temp_dir().join(format!("hub-api-body-limit-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(FakeHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let assistant = Arc::new(AssistantService::new(&tmp, engine.clone()));
        let telegram = Arc::new(TelegramBridge::new(&tmp, assistant.clone()));
        let app = build_router(ApiAppState {
            hub_home: tmp.clone(),
            engine,
            assistant,
            telegram,
            stt: Arc::new(hub_stt::TinyAsrProvider::new(
                &tmp,
                hub_core::SttConfig::default(),
            )),
            tts: Some(Arc::new(hub_tts::VieNeuTtsProvider::new(
                &tmp,
                hub_core::TtsConfig::default(),
            ))),
            chrome_host: None,
            shutdown_tx: None,
            control_token: "limit-tok".to_string(),
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        });

        // Payload ~3 MiB (> 2 MiB mặc định của Axum) không bị trả 413 Payload Too Large.
        let large_text = "a".repeat(3 * 1024 * 1024);
        let body = serde_json::json!({
            "model": "gemini/auto",
            "input": [{ "role": "user", "content": large_text }]
        });
        let req = Request::builder()
            .method("POST")
            .uri(ROUTE_V1_RESPONSES)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("build req");
        let res = app.oneshot(req).await.expect("response");
        assert_ne!(
            res.status(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "Request 3 MiB không được trả 413 Payload Too Large"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_desktop_chat_memory_media_and_schedules_work() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-desk-{}", Uuid::new_v4()));
        let app = setup_router(&tmp);
        let auth = "Bearer test-control-token-123456";

        // 1. Tạo thread Desktop + cập nhật tiêu đề/ghim
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/threads")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "Phiên test", "model": "gemini/auto" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let created_thread: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let tid = created_thread["threadId"].as_str().unwrap().to_string();
        assert_eq!(created_thread["source"], "desktop");

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri(format!("/admin/assistant/threads/{tid}"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "pinned": true, "title": "Đã ghim" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let patched: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(patched["pinned"], true);
        assert_eq!(patched["title"], "Đã ghim");

        // 2. Gửi chat Desktop SSE -> nhận event meta + final + lưu lịch sử SQLite
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/chat/send")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "threadId": tid, "message": "Xin chào từ Desktop" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sse = read_body_string(r).await;
        assert!(sse.contains("event: meta"));
        assert!(sse.contains("event: final"));

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/assistant/threads/{tid}/messages"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let msgs: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(msgs["data"].as_array().unwrap().len(), 2);

        // 3. Media chặn path traversal
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/media?path=../../control-token")
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);

        // 4. Memory remember + FTS5 search bỏ dấu
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/memory/remember")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "note": "Lịch họp review sản phẩm thứ Hai", "tag": "work" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/memory/search?q=lich+hop")
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let mem_res: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert!(!mem_res["data"].as_array().unwrap().is_empty());

        // 5. Schedules CRUD + toggle
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/schedules")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "title": "Báo cáo sáng",
                            "cronOrTime": "0 8 * * *",
                            "prompt": "Tóm tắt công việc",
                            "deliveryMode": "desktop_only"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sched: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let sid = sched["id"].as_str().unwrap().to_string();
        assert_eq!(sched["allowExec"], false);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/admin/assistant/schedules/{sid}/toggle"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "enabled": false }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let tog: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(tog["enabled"], false);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/admin/assistant/schedules/{sid}"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn workspace_projects_tree_file_git_and_terminal_sse_work() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-api-ws-{}", Uuid::new_v4()));
        let repo = tmp.join("demo-repo");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(repo.join(".ssh")).unwrap();
        fs::write(repo.join(".ssh/id_rsa"), "fake-key").unwrap();
        fs::write(
            repo.join("src/main.rs"),
            "fn main() {\n    println!(\"v1\");\n}\n",
        )
        .unwrap();

        let git_ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-b", "main"])
            .output()
            .expect("git init")
            .status
            .success();
        assert!(git_ok);
        for args in [
            vec!["config", "user.name", "QA Bot"],
            vec!["config", "user.email", "qa@example.local"],
            vec!["add", "src/main.rs"],
            vec!["commit", "-m", "init"],
        ] {
            let st = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(&args)
                .output()
                .expect("git step")
                .status;
            assert!(st.success(), "git {:?} failed", args);
        }

        // Tạo thay đổi modified + untracked
        fs::write(
            repo.join("src/main.rs"),
            "fn main() {\n    println!(\"v2\");\n    println!(\"extra\");\n}\n",
        )
        .unwrap();
        fs::write(repo.join("NOTES.md"), "# Ghi chú QA\nDòng mới\n").unwrap();

        let app = setup_router(&tmp.join("hub-home"));
        let auth = "Bearer test-control-token-123456";

        // 1. Tạo project
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/projects")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "name": "Demo QA",
                            "rootPath": repo.to_string_lossy(),
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let proj: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let pid = proj["id"].as_str().unwrap().to_string();
        assert_eq!(proj["gitBranch"], "main");
        assert_eq!(proj["dirtyCount"], 2);

        // 2. Tạo thread gắn project
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/threads")
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "title": "Thread trong project", "projectId": pid }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let th: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let tid = th["threadId"].as_str().unwrap().to_string();
        assert_eq!(th["projectId"], pid);

        // 3. Tree bỏ qua .git / .ssh
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/projects/{pid}/tree"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let tree: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let paths: Vec<&str> = tree["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert!(paths.contains(&"src/main.rs"));
        assert!(!paths
            .iter()
            .any(|p| p.contains(".ssh") || p.contains(".git")));

        // 4. Read file OK + chặn path traversal + chặn denylist
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/projects/{pid}/file?path=src/main.rs"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let file_json: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(file_json["language"], "rust");
        assert!(file_json["content"].as_str().unwrap().contains("v2"));

        let r_trav = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/projects/{pid}/file?path=../../etc/passwd"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r_trav.status().is_client_error());

        let r_deny = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/projects/{pid}/file?path=.ssh/id_rsa"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r_deny.status().is_client_error());

        // 5. Git diff thấy cả modified và untracked
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/projects/{pid}/git-diff"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let diff_json: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(diff_json["isGitRepo"], true);
        assert_eq!(diff_json["files"].as_array().unwrap().len(), 2);
        assert!(diff_json["totalAdded"].as_u64().unwrap() >= 3);
        assert!(diff_json["totalDeleted"].as_u64().unwrap() >= 1);

        // 6. Git discard xóa file untracked NOTES.md, rồi commit src/main.rs
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/admin/projects/{pid}/git-discard"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "path": "NOTES.md" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert!(!repo.join("NOTES.md").exists());

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/admin/projects/{pid}/git-commit"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "message": "feat: cập nhật demo main.rs" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // 7. Terminal SSE: chạy echo OK + chặn lệnh phá hoại rm -rf /
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/admin/projects/{pid}/terminal/run"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "command": "echo TERM_QA_OK" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let sse_body = read_body_string(r).await;
        assert!(sse_body.contains("TERM_QA_OK"), "SSE body: {sse_body}");
        assert!(sse_body.contains("event: exit"), "SSE body: {sse_body}");

        let r_bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/admin/projects/{pid}/terminal/run"))
                    .header("authorization", auth)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "command": "rm -rf /" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let bad_sse = read_body_string(r_bad).await;
        assert!(bad_sse.contains("event: error"), "bad SSE: {bad_sse}");

        // 8. Xóa project không làm mất thread
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/admin/projects/{pid}"))
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/threads")
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list_json: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        let found = list_json["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["threadId"] == tid)
            .expect("thread preserved");
        assert!(found["projectId"].is_null());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_events_requires_auth_and_streams_initial_snapshot() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-sse-{}", uuid::Uuid::new_v4()));
        let app = setup_router(&tmp);
        let auth = "Bearer test-control-token-123456";

        // Thiếu token -> 401
        let r_unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

        // Có token -> 200 text/event-stream và phát frame snapshot đầu tiên ngay
        let r_ok = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/events")
                    .header("authorization", auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ok.status(), StatusCode::OK);
        let ct = r_ok
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("text/event-stream"), "content-type: {ct}");

        use futures_util::StreamExt;
        let mut data_stream = r_ok.into_body().into_data_stream();
        let bytes = tokio::time::timeout(std::time::Duration::from_secs(2), data_stream.next())
            .await
            .expect("first SSE frame timeout")
            .expect("stream ended")
            .expect("frame ok");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("event: snapshot"), "first frame: {text}");
        assert!(text.contains("activeTurns"), "first frame: {text}");
        assert!(text.contains("asyncJobs"), "first frame: {text}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn ws_query_token_only_accepted_for_websocket_upgrade() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-ws-auth-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);

        // Thiếu Upgrade: websocket -> ?token= bị từ chối 401
        let r_http = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/assistant/events?token=test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_http.status(), StatusCode::UNAUTHORIZED);

        // Có Upgrade: websocket nhưng token sai -> 401
        let r_bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/projects/default/terminal/ws?token=wrong-token")
                    .header(header::UPGRADE, "websocket")
                    .header(header::CONNECTION, "upgrade")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad.status(), StatusCode::UNAUTHORIZED);

        // Có Upgrade: websocket và token đúng -> vượt qua auth middleware (trả 400 vì thiếu Sec-WebSocket-Key)
        let r_ok = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/projects/default/terminal/ws?token=test-control-token-123456")
                    .header(header::UPGRADE, "websocket")
                    .header(header::CONNECTION, "upgrade")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(r_ok.status(), StatusCode::UNAUTHORIZED);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn mcp_oauth_routes_never_leak_tokens_or_secrets() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-mcp-oauth-api-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let oauth_path = hub_codex_integration::mcp_oauth_store_path(&tmp);
        let synthetic_store = serde_json::json!({
            "version": 1,
            "servers": {
                "trello-secret-test": {
                    "serverName": "trello-secret-test",
                    "serverUrl": "https://mcp.trello.com/v1",
                    "authorizationServer": "https://auth.example.com",
                    "authorizationEndpoint": "https://auth.example.com/authorize",
                    "tokenEndpoint": "https://auth.example.com/token",
                    "clientId": "cid-123",
                    "clientSecret": "SUPER_SECRET_CLIENT_XYZ",
                    "accessToken": "SUPER_SECRET_ACCESS_ABC",
                    "refreshToken": "SUPER_SECRET_REFRESH_DEF",
                    "tokenType": "Bearer",
                    "scope": "boards:read",
                    "expiresAtMs": 4_102_444_800_000u64,
                    "updatedAtMs": 1_700_000_000_000u64
                }
            }
        });
        hub_core::atomic_write_private_file(
            &oauth_path,
            serde_json::to_vec(&synthetic_store).unwrap().as_slice(),
        )
        .unwrap();

        let app = setup_router(&tmp);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/mcp/trello-secret-test/oauth/status")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("\"state\":\"connected\""));
        assert!(text.contains("\"hasRefreshToken\":true"));
        assert!(!text.contains("SUPER_SECRET_ACCESS_ABC"));
        assert!(!text.contains("SUPER_SECRET_REFRESH_DEF"));
        assert!(!text.contains("SUPER_SECRET_CLIENT_XYZ"));

        let list_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/mcp")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = axum::body::to_bytes(list_resp.into_body(), 1024 * 256)
            .await
            .unwrap();
        let list_text = String::from_utf8_lossy(&list_body);
        assert!(!list_text.contains("SUPER_SECRET_ACCESS_ABC"));
        assert!(!list_text.contains("SUPER_SECRET_REFRESH_DEF"));
        assert!(!list_text.contains("SUPER_SECRET_CLIENT_XYZ"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn side_question_and_promote_routes_work_end_to_end() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-side-q-api-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);

        let sse_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/side-question")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "selectedText": "write-through cache",
                            "question": "Giải thích ngắn gọn giúp mình",
                            "model": "gemini/auto",
                            "history": []
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sse_resp.status(), StatusCode::OK);
        let sse_bytes = axum::body::to_bytes(sse_resp.into_body(), 1024 * 256)
            .await
            .unwrap();
        let sse_text = String::from_utf8_lossy(&sse_bytes);
        assert!(sse_text.contains("event: meta"));
        assert!(sse_text.contains("event: final"));
        assert!(sse_text.contains("Xin chào từ hub-api!"));

        let promote_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/admin/assistant/side-question/promote")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "selectedText": "write-through cache",
                            "anchorAuthorLabel": "Gemini",
                            "anchorRole": "assistant",
                            "model": "gemini/auto",
                            "turns": [
                                { "role": "user", "content": "Giải thích ngắn gọn" },
                                { "role": "assistant", "content": "Write-through ghi đồng thời vào cache và DB." }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(promote_resp.status(), StatusCode::OK);
        let promo_bytes = axum::body::to_bytes(promote_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let promo_json: serde_json::Value = serde_json::from_slice(&promo_bytes).unwrap();
        let new_tid = promo_json["threadId"].as_str().expect("threadId");

        let msgs_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/admin/assistant/threads/{new_tid}/messages"))
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(msgs_resp.status(), StatusCode::OK);
        let msgs_bytes = axum::body::to_bytes(msgs_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let msgs_json: serde_json::Value = serde_json::from_slice(&msgs_bytes).unwrap();
        let data = msgs_json["data"].as_array().expect("data");
        assert_eq!(data.len(), 2);
        assert_eq!(data[0]["role"], "user");
        assert!(data[0]["attachments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "quote_ref"));
        assert_eq!(data[1]["role"], "assistant");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn preflight_errors_on_media_tts_and_v2_record_diagnostics() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-preflight-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);

        // 1. JSON hỏng ở /v1/images/generations
        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/images/generations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{invalid"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::BAD_REQUEST);

        // 2. Thiếu contents ở /v1beta/models/gemini-2.5-pro-preview-tts:generateContent
        let r2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1beta/models/gemini-2.5-pro-preview-tts:generateContent")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"contents":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::BAD_REQUEST);

        // 3. JSON hỏng ở /v2/responses
        let r3 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/responses")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("not-json"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::BAD_REQUEST);

        // Xác nhận cả 3 lỗi xuất hiện trên GET /admin/diagnostics.
        let diag_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/diagnostics?limit=50")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(diag_resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(diag_resp.into_body(), 1024 * 128)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let arr = json["data"].as_array().expect("data array");
        assert!(arr.iter().any(|x| x["category"] == "image"));
        assert!(arr.iter().any(|x| x["category"] == "speech"));
        assert!(arr.iter().any(|x| x["category"] == "bridge"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn tts_stream_generate_content_matches_legacy_json_array_and_sse_parity() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-tts-parity-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);

        let payload = json!({
            "contents": [{ "role": "user", "parts": [{ "text": "Hello parity" }] }],
            "generationConfig": {
                "responseModalities": ["audio"],
                "temperature": 1,
                "speech_config": {
                    "multi_speaker_voice_config": {
                        "speaker_voice_configs": [
                            { "speaker": "Speaker 1", "voice_config": { "prebuilt_voice_config": { "voice_name": "Umbriel" } } },
                            { "speaker": "Speaker 2", "voice_config": { "prebuilt_voice_config": { "voice_name": "Callirrhoe" } } }
                        ]
                    }
                }
            }
        })
        .to_string();

        // 1. Không có ?alt=sse -> JSON array `[candidateChunk]` (chuẩn codex-chatgpt-web)
        let r_arr = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1beta/models/gemini-2.5-pro-preview-tts:streamGenerateContent")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_arr.status(), StatusCode::OK);
        let ct_arr = r_arr
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct_arr.contains("application/json"), "got {ct_arr}");
        let body_arr = axum::body::to_bytes(r_arr.into_body(), 1024 * 64)
            .await
            .unwrap();
        let parsed_arr: serde_json::Value = serde_json::from_slice(&body_arr).unwrap();
        assert!(
            parsed_arr.is_array(),
            "expected JSON array, got {parsed_arr}"
        );
        assert_eq!(parsed_arr.as_array().unwrap().len(), 1);
        assert!(
            parsed_arr[0]["candidates"][0]["content"]["parts"][0]["inlineData"]["data"].is_string()
        );

        // 2. Có ?alt=sse -> text/event-stream
        let r_sse = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1beta/models/gemini-2.5-pro-preview-tts:streamGenerateContent?alt=sse")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_sse.status(), StatusCode::OK);
        let ct_sse = r_sse
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct_sse.contains("text/event-stream"), "got {ct_sse}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn admin_stt_status_and_transcriptions_route_smoke() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-stt-api-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/stt/status")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 1024 * 64)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(val["engine"], "tinyasr");
        assert_eq!(val["ready"], false);
        assert!(val["packs"].as_array().is_some_and(|a| a.len() == 3));

        // Thiếu trường `file` -> 400 invalid_request_error.
        let boundary = "codexhubboundary";
        let multipart_body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\nsrt\r\n--{boundary}--\r\n"
        );
        let r_bad = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/audio/transcriptions")
                    .header(
                        header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(multipart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn admin_tts_status_and_speech_route_smoke() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tts-api-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let app = setup_router(&tmp);
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/admin/tts/status")
                    .header(header::AUTHORIZATION, "Bearer test-control-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 1024 * 64)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(val["engine"], "vieneu");
        assert_eq!(val["ready"], false);
        assert_eq!(val["model"], "q8");

        let r_bad = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/audio/speech")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "input": "Xin chào",
                            "response_format": "ogg_invalid"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

        let _ = fs::remove_dir_all(&tmp);
    }
}
