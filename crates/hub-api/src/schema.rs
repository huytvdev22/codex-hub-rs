//! Định nghĩa OpenAPI DTO (`utoipa::ToSchema`) và ánh xạ lỗi `HubError` -> HTTP.

use axum::http::StatusCode;
use hub_core::HubError;
use hub_turn_engine::ModelCatalogEntry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// Cấu trúc lỗi thống nhất tương thích OpenAI (`DESIGN.md` mục 5).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OpenAiErrorBody {
    pub message: String,
    #[serde(rename = "type")]
    pub error_type: String,
    pub code: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OpenAiErrorEnvelope {
    pub error: OpenAiErrorBody,
}

/// Ánh xạ trực tiếp `HubError` sang HTTP status và envelope chuẩn.
pub fn hub_error_to_http(err: &HubError) -> (StatusCode, OpenAiErrorEnvelope) {
    let status =
        StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let code = match err {
        HubError::AuthRequired { .. } => "auth_required",
        HubError::QuotaExhausted { .. } => "quota_exhausted",
        HubError::SafeguardBlocked { .. } => "safeguard_blocked",
        HubError::Protocol { .. } => "protocol_error",
        HubError::BrowserNotFound { .. } => "browser_not_found",
        HubError::BrowserIdleTimeout { .. } => "browser_idle_timeout",
        HubError::BrowserHardTimeout { .. } => "browser_hard_timeout",
        HubError::InvalidRequest(_) => "invalid_request",
        HubError::ConversationNotFound { .. } => "conversation_not_found",
        HubError::Upstream(_) => "upstream_error",
        HubError::Io(_) => "io_error",
        HubError::Internal(_) => "internal_error",
    };

    (
        status,
        OpenAiErrorEnvelope {
            error: OpenAiErrorBody {
                message: err.to_string(),
                error_type: err.openai_error_type().to_string(),
                code: code.to_string(),
                retryable: err.is_retryable(),
            },
        },
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HealthzResponse {
    pub ok: bool,
    pub status: String,
    pub draining: bool,
    pub active_turns: usize,
    #[serde(default)]
    pub http_active_turns: usize,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModelObject {
    pub id: String,
    pub object: String,
    pub owned_by: String,
    pub display_name: String,
    pub priority: u32,
    pub supports_reasoning: bool,
    #[serde(default)]
    pub supported_reasoning_levels: Vec<String>,
    #[serde(default)]
    pub supported_profiles: Vec<String>,
    #[serde(default)]
    pub profile_reasoning_levels: BTreeMap<String, Vec<String>>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_override: Option<String>,
}

impl From<ModelCatalogEntry> for ModelObject {
    fn from(entry: ModelCatalogEntry) -> Self {
        let supported_reasoning_levels = entry.effective_reasoning_levels();
        Self {
            id: entry.id,
            object: "model".to_string(),
            owned_by: entry.provider.as_slug().to_string(),
            display_name: entry.display_name,
            priority: entry.priority,
            supports_reasoning: entry.supports_reasoning,
            supported_reasoning_levels,
            supported_profiles: entry.supported_profiles,
            profile_reasoning_levels: entry.profile_reasoning_levels,
            enabled: entry.enabled,
            reasoning_override: entry.reasoning_override,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScannedModelSummaryDto {
    pub id: String,
    pub slug: String,
    pub display_name: String,
    pub supports_reasoning: bool,
    #[serde(default)]
    pub supported_reasoning_levels: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileScanResultDto {
    pub profile_id: String,
    pub status: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub models: Vec<ScannedModelSummaryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelsScanReportDto {
    pub provider: String,
    pub scanned_at_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub profiles: Vec<ProfileScanResultDto>,
}

impl From<hub_turn_engine::ModelsRefreshReport> for ModelsScanReportDto {
    fn from(report: hub_turn_engine::ModelsRefreshReport) -> Self {
        let provider_slug = report.provider.as_slug().to_string();
        let profiles = report
            .profiles
            .into_iter()
            .map(|p| ProfileScanResultDto {
                profile_id: p.profile_id,
                status: p.status,
                duration_ms: p.duration_ms,
                models: p
                    .models
                    .into_iter()
                    .map(|m| ScannedModelSummaryDto {
                        id: format!("{provider_slug}/{}", m.slug),
                        slug: m.slug,
                        display_name: m.display_name,
                        supports_reasoning: m.supports_reasoning,
                        supported_reasoning_levels: m.supported_reasoning_levels,
                    })
                    .collect(),
                error: p.error,
                warnings: p.warnings,
            })
            .collect();
        Self {
            provider: provider_slug,
            scanned_at_ms: report.scanned_at_ms,
            duration_ms: report.duration_ms,
            profiles,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModelsListResponse {
    pub object: String,
    pub data: Vec<ModelObject>,
    /// Danh sách model chuẩn Codex Desktop/CLI (chỉ trả ở `/v1/models` và `/clients/assistant/v1/models`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<Value>>,
    /// Trạng thái bật/tắt của từng provider (chỉ trả ở `/admin/models*`, bỏ qua ở `/v1/models`).
    #[serde(
        rename = "providerEnabled",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub provider_enabled: Option<BTreeMap<String, bool>>,
    /// Báo cáo chi tiết kết quả quét model theo từng tài khoản (chỉ trả ở `POST /admin/models/refresh`).
    #[serde(
        rename = "scanReport",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub scan_report: Option<ModelsScanReportDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResponseUsage {
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub total_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResponseObject {
    pub id: String,
    pub object: String,
    pub created_at: u64,
    pub status: String,
    pub model: String,
    pub output: Vec<Value>,
    pub usage: ResponseUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LimitBucketDto {
    pub id: String,
    pub label: String,
    pub percent_used: Option<u32>,
    #[serde(default)]
    pub used_text: Option<String>,
    #[serde(default)]
    pub remaining_text: Option<String>,
    #[serde(default)]
    pub reset_at_ms: Option<u64>,
    #[serde(default)]
    pub reset_text: Option<String>,
    pub severity: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuotaCycleUsageDto {
    pub model_slug: String,
    pub hit_count: u64,
    pub last_hit_at_ms: u64,
    #[serde(default)]
    pub last_reset_at_ms: Option<u64>,
    pub last_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LimitItemDto {
    pub provider: String,
    pub profile_id: String,
    #[serde(default)]
    pub profile_name: String,
    #[serde(default)]
    pub authenticated: bool,
    #[serde(default)]
    pub support: String,
    pub status: String,
    pub plan_name: Option<String>,
    pub reset_at_ms: Option<u64>,
    pub summary: String,
    pub checked_at_ms: u64,
    #[serde(default)]
    pub buckets: Vec<LimitBucketDto>,
    #[serde(default)]
    pub cycle_usage: Vec<QuotaCycleUsageDto>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub source_kind: Option<String>,
    #[serde(default)]
    pub scope_note: Option<String>,
    #[serde(default)]
    pub provider_updated_text: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LimitsListResponse {
    pub object: String,
    #[serde(default)]
    pub warning_threshold_percent: u32,
    pub data: Vec<LimitItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminActionResponse {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CancelTurnRequest {
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelOverrideRequest {
    pub model_id: String,
    pub enabled: Option<bool>,
    pub reasoning_override: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderToggleRequest {
    pub provider: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RefreshTargetRequest {
    pub provider: Option<String>,
    #[serde(alias = "profile_id")]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResponsesCreateRequest {
    pub model: Option<String>,
    pub stream: Option<bool>,
    pub input: Option<Value>,
    pub instructions: Option<String>,
    pub tools: Option<Vec<Value>>,
    pub metadata: Option<Value>,
    pub reasoning: Option<Value>,
    pub text: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct V2ResponsesRequest {
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub input: Option<Value>,
    pub reasoning: Option<Value>,
    pub reasoning_effort: Option<String>,
    pub conversation_key: Option<String>,
    pub conversation_id: Option<String>,
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItemDto {
    pub id: String,
    pub provider: String,
    pub display_name: String,
    pub disabled: bool,
    pub auth_status: String,
    /// Trạng thái hiển thị: `ready`, `needs_sign_in`, `signing_in`, `signed_out`, `cooldown`, `paused`.
    pub status: String,
    #[serde(default)]
    pub login_in_progress: bool,
    pub reset_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
    #[serde(default)]
    pub session_refresh_reminder_at_ms: Option<u64>,
    #[serde(default)]
    pub session_refresh_due: bool,
    /// Chế độ cửa sổ Chrome đang sống (`headed` | `headless-new` | `null` nếu chưa chạy).
    #[serde(default)]
    pub window_mode: Option<String>,
    /// Profile đang ghim ưu tiên chạy ở chế độ cửa sổ thật (`Headed`).
    #[serde(default)]
    pub prefer_headed: bool,
    /// Đã tắt tạo ảnh cho riêng profile này (bỏ qua khi auto chọn & failover ảnh).
    #[serde(default)]
    pub disable_image_generation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenerationToggleRequest {
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProfilesListResponse {
    pub object: String,
    pub data: Vec<ProfileItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateProfileRequest {
    pub provider: String,
    pub profile_id: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WindowModeRequest {
    /// `headless-new` hoặc `headed`.
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceEntryDto {
    pub trace_id: String,
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default)]
    pub started_at_ms: u64,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    pub acquire_ms: u64,
    pub cdp_connect_ms: u64,
    pub model_select_ms: u64,
    pub time_to_submit_ms: u64,
    #[serde(default)]
    pub generation_ms: u64,
    pub total_turn_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens_per_sec: Option<f64>,
    pub extraction_source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PerformanceListResponse {
    pub object: String,
    pub data: Vec<PerformanceEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticEntryDto {
    pub id: String,
    pub timestamp_ms: u64,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    pub status: String,
    pub error_code: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    pub raw_response_preview: String,
    pub raw_response_chars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DiagnosticsListResponse {
    pub object: String,
    pub data: Vec<DiagnosticEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LowResourceDto {
    pub enabled: bool,
    pub max_total_tabs: usize,
    pub max_idle_tabs: usize,
    pub min_free_ram_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettingsDto {
    #[serde(default = "default_notification_completion_dto")]
    pub completion_mode: String,
    #[serde(default = "default_true_dto")]
    pub on_error_or_alert: bool,
    #[serde(default = "default_true_dto")]
    pub on_cron_complete: bool,
    #[serde(default = "default_true_dto")]
    pub unread_badge: bool,
    #[serde(default = "default_notification_sound_dto")]
    pub sound: String,
}

impl Default for NotificationSettingsDto {
    fn default() -> Self {
        Self {
            completion_mode: default_notification_completion_dto(),
            on_error_or_alert: true,
            on_cron_complete: true,
            unread_badge: true,
            sound: default_notification_sound_dto(),
        }
    }
}

fn default_notification_completion_dto() -> String {
    "unfocused".to_string()
}

fn default_notification_sound_dto() -> String {
    "default".to_string()
}

fn default_stt_engine_dto() -> String {
    "tinyasr".to_string()
}

fn default_stt_lang_dto() -> String {
    "auto".to_string()
}

fn default_stt_ttl_dto() -> u64 {
    300
}

fn default_stt_threads_dto() -> usize {
    4
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SttSettingsDto {
    #[serde(default = "default_stt_engine_dto")]
    pub engine: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_stt_lang_dto")]
    pub default_language: String,
    #[serde(default = "default_stt_ttl_dto")]
    pub idle_ttl_secs: u64,
    #[serde(default = "default_true_dto")]
    pub telegram_auto_transcribe: bool,
    #[serde(default = "default_true_dto")]
    pub telegram_echo_transcript: bool,
    #[serde(default = "default_stt_threads_dto")]
    pub threads: usize,
}

impl Default for SttSettingsDto {
    fn default() -> Self {
        Self {
            engine: default_stt_engine_dto(),
            enabled: false,
            default_language: default_stt_lang_dto(),
            idle_ttl_secs: default_stt_ttl_dto(),
            telegram_auto_transcribe: true,
            telegram_echo_transcript: true,
            threads: default_stt_threads_dto(),
        }
    }
}

fn default_tts_engine_dto() -> String {
    "vieneu".to_string()
}

fn default_tts_model_dto() -> String {
    "q8".to_string()
}

fn default_tts_voice_dto() -> String {
    "Hải Đăng".to_string()
}

fn default_tts_speed_dto() -> f32 {
    1.0
}

fn default_tts_device_dto() -> String {
    "auto".to_string()
}

fn default_tts_ttl_dto() -> u64 {
    180
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsSettingsDto {
    #[serde(default = "default_tts_engine_dto")]
    pub engine: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_tts_model_dto")]
    pub model: String,
    #[serde(default = "default_tts_voice_dto")]
    pub voice: String,
    #[serde(default = "default_tts_speed_dto")]
    pub speed: f32,
    #[serde(default = "default_tts_device_dto")]
    pub device: String,
    #[serde(default = "default_tts_ttl_dto")]
    pub idle_ttl_secs: u64,
}

impl Default for TtsSettingsDto {
    fn default() -> Self {
        Self {
            engine: default_tts_engine_dto(),
            enabled: false,
            model: default_tts_model_dto(),
            voice: default_tts_voice_dto(),
            speed: default_tts_speed_dto(),
            device: default_tts_device_dto(),
            idle_ttl_secs: default_tts_ttl_dto(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HubSettingsDto {
    pub host: String,
    pub port: u16,
    pub default_model: String,
    pub mute_browser_audio: bool,
    pub stall_timeout_sec: u64,
    pub low_resource: LowResourceDto,
    #[serde(default)]
    pub show_browser_during_turns: bool,
    #[serde(default)]
    pub experimental_bigger_context: bool,
    #[serde(default)]
    pub experimental_skill_attachments: bool,
    #[serde(default)]
    pub experimental_fresh_conversation_per_turn: bool,
    #[serde(default = "default_true_dto")]
    pub use_saved_chats: bool,
    #[serde(default = "default_connector_dto")]
    pub connector_name: String,
    #[serde(default)]
    pub disable_codex_auto_compact: bool,
    #[serde(default = "default_max_concurrent_turns_dto")]
    pub max_concurrent_turns_per_profile: usize,
    /// Chế độ chọn engine trình duyệt (`auto` | `webview` | `chrome`).
    #[serde(default = "default_browser_engine_dto")]
    pub browser_engine: String,
    /// Cấu hình thông báo Desktop tối giản.
    #[serde(default)]
    pub notifications: NotificationSettingsDto,
    /// Cấu hình nhận dạng giọng nói cục bộ (STT).
    #[serde(default)]
    pub stt: SttSettingsDto,
    /// Cấu hình tổng hợp giọng nói cục bộ (TTS).
    #[serde(default)]
    pub tts: TtsSettingsDto,
}

fn default_true_dto() -> bool {
    true
}

fn default_connector_dto() -> String {
    "Codex Hub".to_string()
}

fn default_max_concurrent_turns_dto() -> usize {
    1
}

fn default_browser_engine_dto() -> String {
    "webview".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DetectedBrowserDto {
    pub kind: String,
    pub display_name: String,
    pub executable_path: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BrowsersListResponse {
    pub object: String,
    pub data: Vec<DetectedBrowserDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ImagesGenerateRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub size: Option<String>,
    pub aspect_ratio: Option<String>,
    pub profile_id: Option<String>,
    #[serde(default)]
    pub output_format: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub conversation_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ImageEditInputItem {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default, alias = "mimeType")]
    pub mime_type: Option<String>,
    #[serde(default, alias = "base64")]
    pub b64_json: Option<String>,
    #[serde(
        default,
        alias = "imageUrl",
        alias = "data_url",
        alias = "dataUrl",
        alias = "url"
    )]
    pub image_url: Option<String>,
    #[serde(default)]
    pub file_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum ImageEditEntry {
    /// Chuỗi `data:image/*;base64,...` hoặc chuỗi base64 thuần.
    Raw(String),
    /// Object ảnh hỗ trợ cả `image_url` (chuẩn OpenAI / Podcast Studio) lẫn `b64_json`.
    Object(ImageEditInputItem),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ImagesEditRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub size: Option<String>,
    pub aspect_ratio: Option<String>,
    pub profile_id: Option<String>,
    #[serde(default)]
    pub output_format: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub conversation_url: Option<String>,
    pub image_base64: Option<String>,
    #[serde(default)]
    pub image: Option<ImageEditEntry>,
    #[serde(default)]
    pub images: Vec<ImageEditEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GeneratedImageDto {
    pub b64_json: String,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ImagesResponse {
    pub created: u64,
    pub data: Vec<GeneratedImageDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GeminiTtsRequest {
    pub contents: serde_json::Value,
    #[serde(rename = "generationConfig", alias = "generation_config")]
    pub generation_config: Option<serde_json::Value>,
    #[serde(default, alias = "profileId")]
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GeminiTtsResponse {
    pub candidates: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_target_request_accepts_camel_and_snake_profile_id() {
        let camel: RefreshTargetRequest =
            serde_json::from_str(r#"{"provider":"m365-copilot","profileId":"huytv","force":true}"#)
                .expect("camelCase");
        assert_eq!(camel.provider.as_deref(), Some("m365-copilot"));
        assert_eq!(camel.profile_id.as_deref(), Some("huytv"));
        assert!(camel.force);

        let snake: RefreshTargetRequest =
            serde_json::from_str(r#"{"provider":"m365-copilot","profile_id":"huytv"}"#)
                .expect("snake_case");
        assert_eq!(snake.provider.as_deref(), Some("m365-copilot"));
        assert_eq!(snake.profile_id.as_deref(), Some("huytv"));
        assert!(!snake.force);
    }
}
