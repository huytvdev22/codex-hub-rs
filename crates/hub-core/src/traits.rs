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

/// Định dạng đầu ra cho nhận dạng giọng nói (STT).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleFormat {
    #[default]
    Text,
    Srt,
    Vtt,
    Json,
    VerboseJson,
}

impl SubtitleFormat {
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "txt" | "plain" => Some(Self::Text),
            "srt" => Some(Self::Srt),
            "vtt" | "webvtt" => Some(Self::Vtt),
            "json" => Some(Self::Json),
            "verbose_json" | "verbosejson" => Some(Self::VerboseJson),
            _ => None,
        }
    }

    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
            Self::VerboseJson => "verbose_json",
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json | Self::VerboseJson => "json",
        }
    }
}

/// Một từ nhận dạng được kèm mốc thời gian (giây tính từ đầu tệp audio).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptWord {
    pub text: String,
    pub start: f32,
    pub end: f32,
    #[serde(default)]
    pub join: bool,
}

/// Một đoạn/cue phụ đề hoàn chỉnh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSegment {
    pub index: usize,
    pub start: f32,
    pub end: f32,
    pub text: String,
}

/// Ngưỡng mặc định cho chia cue phụ đề SRT/VTT (~82 ký tự, tối đa 6.0s).
pub const DEFAULT_SRT_MAX_CHARS_PER_CUE: usize = 82;
pub const DEFAULT_SRT_MAX_CUE_DURATION_SEC: f32 = 6.0;

/// Yêu cầu gỡ băng âm thanh sang văn bản / phụ đề.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionInput {
    pub audio_bytes: Vec<u8>,
    #[serde(default)]
    pub file_name: Option<String>,
    /// `"auto"` | `"vi"` | `"en"` (hoặc `None` = tự nhận diện bằng `tinylid`).
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub format: SubtitleFormat,
    /// Danh sách từ khóa/tên riêng bơm vào `ContextGraph` (luôn dùng `DEFAULT_CONTEXT_SCORE`).
    #[serde(default)]
    pub context_hints: Vec<String>,
    /// Kịch bản gốc tùy chọn để vừa bơm từ khóa `ContextGraph`, vừa gióng text chuẩn 100% vào timestamps.
    #[serde(default)]
    pub reference_script: Option<String>,
    /// Bật chia đoạn `tinypar` (chỉ có hiệu lực khi `format == Text` và không có `reference_script`).
    #[serde(default)]
    pub enable_paragraphing: bool,
    #[serde(default)]
    pub max_chars_per_cue: Option<usize>,
    #[serde(default)]
    pub max_cue_duration_sec: Option<f32>,
}

/// Kết quả gỡ băng STT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionOutput {
    pub engine: String,
    pub language: String,
    pub language_confidence: Option<f32>,
    pub duration_sec: f32,
    pub elapsed_ms: u64,
    pub text: String,
    pub formatted_output: String,
    pub format: SubtitleFormat,
    pub words: Vec<TranscriptWord>,
    pub segments: Vec<TranscriptSegment>,
    pub aligned_to_reference: bool,
}

/// Thông tin một gói model STT có thể tải/xóa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SttModelPackInfo {
    pub id: String,
    pub display_name: String,
    pub languages: Vec<String>,
    pub required: bool,
    pub installed: bool,
    pub size_bytes: u64,
    pub estimated_download_mb: u32,
    pub files: Vec<String>,
}

/// Trạng thái tức thời của engine STT cục bộ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SttStatusSnapshot {
    pub engine: String,
    pub enabled: bool,
    pub ready: bool,
    pub models_dir: String,
    pub loaded_models_count: usize,
    pub total_disk_bytes: u64,
    pub default_language: String,
    pub idle_ttl_secs: u64,
    pub telegram_auto_transcribe: bool,
    pub telegram_echo_transcript: bool,
    pub threads: usize,
    pub packs: Vec<SttModelPackInfo>,
}

/// Kết quả sau khi tải gói model STT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SttDownloadSummary {
    pub downloaded_packs: Vec<String>,
    pub skipped_packs: Vec<String>,
    pub downloaded_files: Vec<String>,
    pub total_bytes_written: u64,
    pub status: SttStatusSnapshot,
}

/// Sự kiện phát ra từ phiên nhận dạng giọng nói trực tiếp (WebSocket Mic Desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SttStreamEvent {
    Ready { language: String },
    Partial { open: String, tail: String },
    Commit { text: String },
    Done,
    Error { message: String },
}

/// Kênh điều khiển phiên live STT: gửi PCM `f32` mono `16 kHz` (gửi slice rỗng để chốt) và nhận sự kiện.
pub struct SttLiveStreamHandle {
    pub audio_tx: tokio::sync::mpsc::Sender<Vec<f32>>,
    pub event_rx: tokio::sync::mpsc::UnboundedReceiver<SttStreamEvent>,
}

/// Capability Trait cho engine nhận dạng giọng nói cục bộ (STT).
#[async_trait]
pub trait SpeechTranscriptionProvider: Send + Sync {
    fn engine_id(&self) -> &'static str;

    fn status(&self) -> SttStatusSnapshot;

    fn update_config(&self, cfg: crate::SttConfig);

    fn update_low_resource(&self, low_resource: bool);

    async fn ensure_default_models(&self) -> Result<SttDownloadSummary, HubError>;

    async fn download_packs(&self, pack_ids: Vec<String>) -> Result<SttDownloadSummary, HubError>;

    async fn delete_pack(&self, pack_id: &str) -> Result<bool, HubError>;

    async fn transcribe(&self, input: TranscriptionInput) -> Result<TranscriptionOutput, HubError>;

    async fn start_live_stream(
        &self,
        _language: Option<String>,
        _context_hints: Vec<String>,
    ) -> Result<SttLiveStreamHandle, HubError> {
        Err(HubError::InvalidRequest(
            "Engine STT hiện tại chưa hỗ trợ live streaming.".to_string(),
        ))
    }

    async fn evict_idle_models(&self) -> usize;
}

/// Thông tin một giọng đọc TTS cục bộ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsVoiceInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub gender: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub featured: Option<u32>,
    #[serde(default)]
    pub is_custom: bool,
}

/// Trạng thái tức thời của engine TTS cục bộ (sidecar on-demand).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsStatusSnapshot {
    pub engine: String,
    pub enabled: bool,
    pub ready: bool,
    pub binary_installed: bool,
    pub binary_version: Option<String>,
    pub model_installed: bool,
    pub sidecar_running: bool,
    pub sidecar_port: Option<u16>,
    pub tts_dir: String,
    pub total_disk_bytes: u64,
    pub model: String,
    pub voice: String,
    pub speed: f32,
    pub device: String,
    pub idle_ttl_secs: u64,
    pub install_phase: String,
    pub install_progress_pct: u8,
    pub install_message: Option<String>,
    pub last_error: Option<String>,
    pub voices: Vec<TtsVoiceInfo>,
}

/// Kết quả cài đặt binary + model TTS cục bộ.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsInstallSummary {
    pub binary_downloaded: bool,
    pub model_downloaded: bool,
    pub binary_version: String,
    pub model: String,
    pub total_bytes_written: u64,
    pub status: TtsStatusSnapshot,
}

/// Tham số đầu vào để tổng hợp giọng nói cục bộ.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsSynthesizeInput {
    pub text: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default = "default_tts_output_format")]
    pub format: String,
    #[serde(default = "default_true_bool")]
    pub preprocess_markdown: bool,
    #[serde(default)]
    pub stream: bool,
}

fn default_tts_output_format() -> String {
    "wav".to_string()
}

fn default_true_bool() -> bool {
    true
}

/// Kết quả tổng hợp giọng nói cục bộ (không stream).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtsSynthesizeOutput {
    pub audio_bytes: Vec<u8>,
    pub content_type: String,
    pub format: String,
    pub sample_rate: u32,
    pub voice: String,
    pub cleaned_text: String,
    pub elapsed_ms: u64,
}

/// Luồng audio tổng hợp cuốn chiếu (streaming).
pub struct TtsAudioStream {
    pub content_type: String,
    pub format: String,
    pub sample_rate: u32,
    pub voice: String,
    pub cleaned_text: String,
    pub chunks: tokio::sync::mpsc::Receiver<Result<Vec<u8>, HubError>>,
}

/// Capability Trait cho engine tổng hợp giọng nói cục bộ (TTS on-demand).
#[async_trait]
pub trait LocalTtsProvider: Send + Sync {
    fn engine_id(&self) -> &'static str;

    fn status(&self) -> TtsStatusSnapshot;

    fn update_config(&self, config: crate::TtsConfig, low_resource: bool);

    async fn install(&self, model: Option<String>) -> Result<TtsInstallSummary, HubError>;

    async fn uninstall(&self) -> Result<u64, HubError>;

    async fn synthesize(&self, input: TtsSynthesizeInput) -> Result<TtsSynthesizeOutput, HubError>;

    async fn synthesize_stream(
        &self,
        input: TtsSynthesizeInput,
    ) -> Result<TtsAudioStream, HubError>;

    async fn evict_idle(&self) -> bool;

    async fn shutdown(&self);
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
