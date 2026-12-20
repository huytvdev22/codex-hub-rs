//! HTTP/SSE Gateway (`axum` + `utoipa` OpenAPI 3.0.3) tương thích OpenAI Responses API & Codex CLI.

pub mod routes;
pub mod schema;
pub mod sse;

use axum::routing::{get, post, put};
use axum::Router;
use hub_core::{HubError, DEFAULT_API_PORT};
use hub_turn_engine::WebTurnEngine;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower_http::cors::{Any, CorsLayer};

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

/// Trạng thái chia sẻ cho toàn bộ Axum handlers.
#[derive(Clone)]
pub struct ApiAppState {
    pub engine: Arc<WebTurnEngine>,
    pub shutdown_tx: Option<watch::Sender<bool>>,
}

/// Khởi tạo Axum Router đầy đủ các route public, admin và OpenAPI docs.
pub fn build_router(state: ApiAppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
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
        .layer(cors)
        .with_state(state)
}

/// Khởi chạy HTTP server và dừng êm ái khi `shutdown_rx` được kích hoạt.
pub async fn serve_api(
    config: &ApiServerConfig,
    state: ApiAppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), HubError> {
    let addr = format!("{}:{}", config.host, config.port);
    let listener = TcpListener::bind(&addr).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, ProviderId,
        SurfaceAcquireRequest, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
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
                "<webResponse><custom_tool_call name=\"apply_patch\">*** Begin Patch\n*** End Patch</custom_tool_call></webResponse>"
            } else if input.prompt.contains("FUNC_TEST") {
                "<webResponse><tool_call>{\"name\":\"shell_command\",\"arguments\":{\"command\":\"pwd\"}}</tool_call></webResponse>"
            } else {
                "<webResponse>Xin chào từ hub-api!</webResponse>"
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

    fn setup_router(tmp: &std::path::Path) -> Router {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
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
        engine.register_text_provider(Arc::new(FakeGemini));
        let (tx, _rx) = watch::channel(false);
        build_router(ApiAppState {
            engine,
            shutdown_tx: Some(tx),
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
        let models: Value = serde_json::from_str(&read_body_string(r).await).unwrap();
        assert_eq!(models["data"][0]["id"], "gemini/auto");
        assert_eq!(models["data"][0]["priority"], 0);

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
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let _ = fs::remove_dir_all(&tmp);
    }
}
