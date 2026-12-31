//! Các Capability Traits định nghĩa hợp đồng mở rộng đa adapter và trình duyệt.

use crate::canonical::NormalizedDocumentAttachment;
use crate::error::HubError;
use crate::provider::ProviderId;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Chế độ hiển thị của tiến trình trình duyệt do `hub-browser-host` quản lý.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserWindowMode {
    /// Chạy ngầm không hiện cửa sổ hay icon Dock/Taskbar (`--headless=new`).
    #[default]
    HeadlessNew,
    /// Mở cửa sổ thật để đăng nhập Google/Microsoft hoặc debug DOM trực tiếp.
    Headed,
}

/// Yêu cầu cấp phát một tab trình duyệt cho lượt chạy hiện tại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceAcquireRequest {
    pub provider: ProviderId,
    pub profile_id: String,
    pub conversation_key: Option<String>,
    pub existing_conversation_id: Option<String>,
    pub mode: BrowserWindowMode,
}

/// Mô tả tab trình duyệt đã sẵn sàng kết nối CDP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquiredSurfaceDescriptor {
    pub surface_id: String,
    pub provider: ProviderId,
    pub profile_id: String,
    pub cdp_ws_url: String,
    pub target_url: String,
    pub reused: bool,
    pub acquire_ms: u64,
}

fn default_true() -> bool {
    true
}

/// Tiền tố định danh phiên Temporary / Incognito Chat gắn với một surface WebView/tab cụ thể.
pub const EPHEMERAL_CONVERSATION_ID_PREFIX: &str = "ephemeral:";

/// Kiểm tra provider có hỗ trợ chế độ Cuộc trò chuyện tạm thời / Ẩn danh chính thức trên web hay không.
pub fn provider_supports_ephemeral_web_chat(provider: ProviderId) -> bool {
    matches!(
        provider,
        ProviderId::ChatGpt | ProviderId::Claude | ProviderId::Gemini
    )
}

/// Kiểm tra `id` có phải định danh phiên Temporary / Incognito Chat hay không.
pub fn is_ephemeral_conversation_id(id: &str) -> bool {
    id.trim().starts_with(EPHEMERAL_CONVERSATION_ID_PREFIX)
}

/// Sinh mã nonce ngẫu nhiên gắn lên `window.__codexHubEphemeralNonce` của DOM phiên tạm.
pub fn generate_ephemeral_dom_nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Tạo định danh phiên tạm tách biệt hoàn toàn với UUID/slug lịch sử thật của nền tảng web.
pub fn format_ephemeral_conversation_id(
    provider: ProviderId,
    surface_id: &str,
    dom_nonce: &str,
) -> String {
    format!(
        "{EPHEMERAL_CONVERSATION_ID_PREFIX}{}:{}:{}",
        provider.as_slug(),
        surface_id.trim(),
        dom_nonce.trim()
    )
}

/// Phân tách `(surface_id, dom_nonce)` từ định danh phiên tạm nếu đúng tiền tố & `expected_provider`.
pub fn parse_ephemeral_conversation_id(
    id: &str,
    expected_provider: ProviderId,
) -> Option<(&str, &str)> {
    let rest = id.trim().strip_prefix(EPHEMERAL_CONVERSATION_ID_PREFIX)?;
    let prefix = format!("{}:", expected_provider.as_slug());
    let after_provider = rest.strip_prefix(&prefix)?;
    let (surface_id, nonce) = after_provider.rsplit_once(':')?;
    if surface_id.is_empty() || nonce.is_empty() {
        return None;
    }
    Some((surface_id, nonce))
}

/// Yêu cầu gửi một prompt text xuống Web AI provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebTextTurnInput {
    pub prompt: String,
    pub model_slug: String,
    pub reasoning_effort: Option<String>,
    pub conversation_key: Option<String>,
    pub existing_conversation_id: Option<String>,
    pub documents: Vec<NormalizedDocumentAttachment>,
    pub fallback_prompt_without_documents: Option<String>,
    #[serde(default)]
    pub force_reload_conversation: bool,
    #[serde(default)]
    pub assistant_mode: bool,
    #[serde(default = "default_true")]
    pub use_saved_chats: bool,
}

/// Phân rã thời gian đo thật bên trong từng adapter khi thực thi một turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TurnTimingBreakdown {
    pub cdp_connect_ms: u64,
    pub model_select_ms: u64,
    pub time_to_submit_ms: u64,
}

/// Kết quả thô từ lượt chạy Web AI trước khi parse `[[RESP]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebTextTurnOutput {
    pub raw_response: String,
    pub conversation_id: Option<String>,
    pub extraction_source: String,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub timing: TurnTimingBreakdown,
}

/// Model được khám phá thực tế từ UI của một profile cụ thể.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub provider: ProviderId,
    pub slug: String,
    pub remote_model_id: Option<String>,
    pub display_name: String,
    pub supports_reasoning: bool,
    #[serde(default)]
    pub supported_reasoning_levels: Vec<String>,
    pub priority: u32,
}

/// Ngưỡng mặc định cảnh báo mức sử dụng hạn mức (% đã dùng).
pub const DEFAULT_LIMIT_WARNING_THRESHOLD_PERCENT: u32 = 80;

/// Phân loại mức độ nghiêm trọng cho một bucket hạn mức (`"info"` | `"ok"` | `"warning"` | `"exhausted"`).
pub fn compute_limit_bucket_severity(percent_used: Option<u32>) -> &'static str {
    match percent_used {
        None => "info",
        Some(p) if p >= 100 => "exhausted",
        Some(p) if p >= DEFAULT_LIMIT_WARNING_THRESHOLD_PERCENT => "warning",
        Some(_) => "ok",
    }
}

/// Một cửa sổ / hạng mục hạn mức có cấu trúc (5-hour, Weekly, Code Review, Credits, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitBucket {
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
    /// `"ok"` | `"warning"` | `"exhausted"` | `"info"`
    pub severity: String,
}

/// Trạng thái hạn mức đọc từ UI của một profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileUsageSnapshot {
    pub provider: ProviderId,
    pub profile_id: String,
    pub plan_name: Option<String>,
    pub exhausted: bool,
    pub reset_at: Option<String>,
    pub summary: String,
    #[serde(default)]
    pub reset_at_ms: Option<u64>,
    #[serde(default)]
    pub buckets: Vec<UsageLimitBucket>,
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

/// Ảnh tham chiếu đầu vào cho chế độ chỉnh sửa ảnh (`/v1/images/edits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageReferenceInput {
    pub filename: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// Yêu cầu tạo/sửa ảnh (Chặng 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageTurnInput {
    pub prompt: String,
    pub profile_id: Option<String>,
    pub size: Option<String>,
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    #[serde(default)]
    pub reference_images: Vec<ImageReferenceInput>,
    #[serde(default)]
    pub model_slug: Option<String>,
}

/// Kết quả tạo/sửa ảnh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageTurnOutput {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Cấu hình người nói và giọng đọc cho TTS đa nhân vật (AI Studio).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechSpeakerConfig {
    pub speaker: String,
    pub voice_name: String,
}

/// Yêu cầu tổng hợp giọng nói TTS (Chặng 5 — AI Studio).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechTurnInput {
    pub text: String,
    pub voice: Option<String>,
    pub model_slug: String,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub speakers: Vec<SpeechSpeakerConfig>,
}

/// Kết quả tổng hợp giọng nói TTS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechTurnOutput {
    pub mime_type: String,
    pub audio_bytes: Vec<u8>,
}

/// Trừu tượng hóa tầng quản lý trình duyệt (`ManagedChromeHost` hoặc backend tương lai).
#[async_trait]
pub trait BrowserSurfaceHost: Send + Sync {
    async fn acquire_surface(
        &self,
        req: SurfaceAcquireRequest,
    ) -> Result<AcquiredSurfaceDescriptor, HubError>;

    /// Cấp phát một tab Chrome/Chromium (CDP) kể cả khi engine mặc định của provider là Native WebView.
    /// Mặc định fallback về `acquire_surface` cho các host chỉ có 1 backend.
    async fn acquire_chrome_surface(
        &self,
        req: SurfaceAcquireRequest,
        initial_url: Option<&str>,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        let _ = initial_url;
        self.acquire_surface(req).await
    }

    /// Đóng Chrome CDP (nếu có) và mở cửa sổ Chrome đăng nhập sạch (không gắn `--remote-debugging-port`)
    /// trên `user-data/` của profile để vượt kiểm tra bảo mật của Google.
    async fn open_chrome_login(
        &self,
        _provider: ProviderId,
        _profile_id: &str,
        _url: &str,
    ) -> Result<bool, HubError> {
        Ok(false)
    }

    async fn release_surface(&self, surface_id: &str, retain: bool) -> Result<(), HubError>;

    async fn set_window_mode(
        &self,
        provider: ProviderId,
        profile_id: &str,
        mode: BrowserWindowMode,
    ) -> Result<(), HubError>;

    async fn update_low_resource(&self, _cfg: crate::LowResourceConfig) {}
}

/// Các pha thực thi bên trong một Web Adapter để hiển thị tiến độ live trên Dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnExecutionPhase {
    Navigating,
    SelectingModel,
    Submitting,
    Generating,
    Extracting,
}

/// Sink nhận cập nhật pha thực thi theo thời gian thực từ Web Adapter.
pub trait TurnPhaseSink: Send + Sync {
    fn on_phase(&self, phase: TurnExecutionPhase);

    fn on_model_selected(&self, _model_select_ms: u64) {}
}

/// Trait bắt buộc cho mọi Web Adapter chạy turn chat / tool-calling.
#[async_trait]
pub trait WebTextTurnProvider: Send + Sync {
    fn provider_id(&self) -> ProviderId;

    fn origin_url(&self) -> &'static str;

    /// Cho biết adapter có hỗ trợ đính kèm tệp văn bản (vd `conversation-history.txt`) hay không.
    fn supports_document_attachments(&self) -> bool {
        false
    }

    async fn run_text_turn(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
    ) -> Result<WebTextTurnOutput, HubError>;

    async fn run_text_turn_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
        phase_sink: Option<std::sync::Arc<dyn TurnPhaseSink>>,
    ) -> Result<WebTextTurnOutput, HubError> {
        let _ = phase_sink;
        self.run_text_turn(surface, input).await
    }
}

/// Trait tùy chọn: tự quét danh sách model khả dụng theo từng profile.
#[async_trait]
pub trait ModelDiscoveryProvider: Send + Sync {
    async fn discover_models(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<Vec<DiscoveredModel>, HubError>;
}

/// Trait tùy chọn: đọc hạn mức sử dụng và thời gian reset.
#[async_trait]
pub trait UsageLimitProvider: Send + Sync {
    async fn check_usage_limit(
        &self,
        surface: &AcquiredSurfaceDescriptor,
    ) -> Result<ProfileUsageSnapshot, HubError>;
}

/// Trait tùy chọn: tạo hoặc chỉnh sửa ảnh (Gemini Image, ...).
#[async_trait]
pub trait ImageGenerationProvider: Send + Sync {
    async fn generate_image(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError>;

    async fn generate_image_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: ImageTurnInput,
        _phase_sink: Option<Arc<dyn TurnPhaseSink>>,
    ) -> Result<ImageTurnOutput, HubError> {
        self.generate_image(surface, input).await
    }
}

/// Trait tùy chọn: tổng hợp giọng nói (AI Studio TTS).
#[async_trait]
pub trait SpeechSynthesisProvider: Send + Sync {
    async fn synthesize_speech(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: SpeechTurnInput,
    ) -> Result<SpeechTurnOutput, HubError>;

    async fn synthesize_speech_with_sink(
        &self,
        surface: &AcquiredSurfaceDescriptor,
        input: SpeechTurnInput,
        _phase_sink: Option<Arc<dyn TurnPhaseSink>>,
    ) -> Result<SpeechTurnOutput, HubError> {
        self.synthesize_speech(surface, input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_ephemeral_conversation_ids_safely() {
        assert!(provider_supports_ephemeral_web_chat(ProviderId::ChatGpt));
        assert!(provider_supports_ephemeral_web_chat(ProviderId::Claude));
        assert!(provider_supports_ephemeral_web_chat(ProviderId::Gemini));
        assert!(!provider_supports_ephemeral_web_chat(
            ProviderId::M365Copilot
        ));
        assert!(!provider_supports_ephemeral_web_chat(ProviderId::AiStudio));
        assert!(!provider_supports_ephemeral_web_chat(ProviderId::DuckAi));

        let cid = format_ephemeral_conversation_id(ProviderId::ChatGpt, "wv:tab:1", "abc123def");
        assert_eq!(cid, "ephemeral:chatgpt:wv:tab:1:abc123def");
        assert!(is_ephemeral_conversation_id(&cid));
        assert_eq!(
            parse_ephemeral_conversation_id(&cid, ProviderId::ChatGpt),
            Some(("wv:tab:1", "abc123def"))
        );
        assert_eq!(
            parse_ephemeral_conversation_id(&cid, ProviderId::Claude),
            None
        );
        assert_eq!(
            parse_ephemeral_conversation_id("ephemeral:chatgpt::abc", ProviderId::ChatGpt),
            None
        );
        assert_eq!(
            parse_ephemeral_conversation_id("ephemeral:chatgpt:sid:", ProviderId::ChatGpt),
            None
        );
        assert!(!is_ephemeral_conversation_id("67f8a9b0-saved-uuid"));
    }
}
