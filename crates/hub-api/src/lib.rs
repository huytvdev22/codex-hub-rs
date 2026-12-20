//! Khung HTTP/SSE Gateway (`axum` + `utoipa` OpenAPI 3.0.3 sẽ gắn ở Chặng 3).

use hub_core::DEFAULT_API_PORT;
use serde::{Deserialize, Serialize};

/// Danh sách route chuẩn giữ tương thích ngược 100% với Codex CLI và Swagger UI.
pub const ROUTE_HEALTHZ: &str = "/healthz";
pub const ROUTE_OPENAPI_JSON: &str = "/openapi.json";
pub const ROUTE_SWAGGER_UI: &str = "/docs";
pub const ROUTE_V1_MODELS: &str = "/v1/models";
pub const ROUTE_V1_RESPONSES: &str = "/v1/responses";
pub const ROUTE_V1_RESPONSES_COMPACT: &str = "/v1/responses/compact";
pub const ROUTE_V2_RESPONSES: &str = "/v2/responses";
pub const ROUTE_V1_LIMITS: &str = "/v1/limits";
pub const ROUTE_V1_IMAGES_GENERATIONS: &str = "/v1/images/generations";
pub const ROUTE_V1_IMAGES_EDITS: &str = "/v1/images/edits";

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
