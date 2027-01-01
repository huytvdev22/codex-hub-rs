//! `WebTurnEngine`: điều phối lượt chạy Web AI (Retained Tab, Adaptive Re-Anchor,
//! Profile Failover, Protocol Retry, Cancel/Drain, SSE Heartbeat & Telemetry).

use crate::assistant_session::{
    canonical_tool_calls_signature, sha256_hex_full, AssistantPromptSessionStore,
};
use crate::catalog::ModelCatalogStore;
use crate::conversation::{ConversationRegistry, RecordConversationTurn};
use crate::state_stores::{ResponsesStateStore, ThreadProviderBindingStore, V2ConversationStore};
use crate::telemetry::{
    preview_text, unix_now_ms, PerformanceMetricsBreakdown, ResponseParseLogRecord, TelemetryStore,
    TurnTraceAttempt, TurnTraceRecord,
};
use hub_browser_host::{
    LimitStatus, LimitStore, ProfileFailoverCoordinator, ProfileLimitRecord, QuotaFailureContext,
    ThreadProfileBindingStore,
};
use hub_core::{
    BrowserSurfaceHost, BrowserWindowMode, CollaborationMode, DiscoveredModel, HubError,
    ImageGenerationProvider, ImageTurnInput, ImageTurnOutput, ModelDiscoveryProvider,
    NormalizedCodexRequest, NormalizedTool, ProfileUsageSnapshot, ProviderId,
    SpeechSynthesisProvider, SpeechTurnInput, SpeechTurnOutput, SurfaceAcquireRequest,
    TurnExecutionPhase, TurnPhaseSink, UsageLimitProvider, WebProtocolErrorCode, WebTextTurnInput,
    WebTextTurnProvider,
};
use hub_protocol::{
    build_assistant_bridge_refusal_retry_prompt_with_context, build_assistant_format_retry_prompt,
    build_assistant_repeated_failed_tool_prompt, build_format_retry_prompt_with_mode, count_tokens,
    describe_tools_payload, format_internal_bridge_followup_prompt, is_bridge_capability_refusal,
    is_hidden_assistant_tool, render_assistant_tool_delta, should_inject_bridge_refresh,
    synthesize_local_thread_title, AssistantPromptCompileInput, AssistantPromptCompiler,
    AssistantToolDelta, PromptCompileInput, StrictResponseParser, StrictWebResponseResult,
    StrictWebToolCall, WebPromptCompiler, ASSISTANT_MCP_TOOL_TURN_ANCHOR,
    ASSISTANT_TOOL_TURN_ANCHOR, DEFAULT_ASSISTANT_MAX_PROMPT_CHARS,
    DEFAULT_ASSISTANT_MAX_TOOL_TURN_PROMPT_CHARS,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;

/// Thời gian hạ ưu tiên tạm trong RAM (soft-cooldown) khi một profile gặp lỗi tạm thời / CannedRefusal.
const SOFT_COOLDOWN_ON_ERROR_MS: u64 = 90_000;

/// Các pha sống của một turn đang chạy hoặc đang xếp hàng chờ slot profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveTurnPhase {
    Queued,
    Acquiring,
    Navigating,
    SelectingModel,
    Submitting,
    Generating,
    Extracting,
}

impl From<TurnExecutionPhase> for LiveTurnPhase {
    fn from(value: TurnExecutionPhase) -> Self {
        match value {
            TurnExecutionPhase::Navigating => Self::Navigating,
            TurnExecutionPhase::SelectingModel => Self::SelectingModel,
            TurnExecutionPhase::Submitting => Self::Submitting,
            TurnExecutionPhase::Generating => Self::Generating,
            TurnExecutionPhase::Extracting => Self::Extracting,
        }
    }
}

/// Phân loại nguồn gửi yêu cầu để hiển thị trên Dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnClientType {
    Codex,
    Assistant,
    #[default]
    Api,
}

/// Ảnh chụp trạng thái một turn đang sống hoặc đang xếp hàng chờ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTurnSnapshot {
    pub turn_id: String,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model_slug: String,
    pub state: LiveTurnPhase,
    pub queue_position: Option<usize>,
    pub elapsed_ms: u64,
    pub acquire_ms: Option<u64>,
    pub model_select_ms: Option<u64>,
    pub started_at_ms: u64,
    pub client_type: TurnClientType,
}

/// Sự kiện gọn nhẹ phát qua broadcast mỗi khi trạng thái live turn thay đổi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveTurnEvent {
    Updated {
        turn_id: String,
        state: LiveTurnPhase,
    },
    Finished {
        turn_id: String,
    },
}

struct LiveTurnInternal {
    turn_id: String,
    seq: u64,
    provider: ProviderId,
    profile_id: String,
    model_slug: String,
    state: LiveTurnPhase,
    started_at: Instant,
    started_at_ms: u64,
    acquire_ms: Option<u64>,
    model_select_ms: Option<u64>,
    client_type: TurnClientType,
}

struct EnginePhaseSink {
    turn_id: String,
    live_turns: Arc<Mutex<HashMap<String, LiveTurnInternal>>>,
    live_turn_tx: broadcast::Sender<LiveTurnEvent>,
}

impl TurnPhaseSink for EnginePhaseSink {
    fn on_phase(&self, phase: TurnExecutionPhase) {
        let next_state = LiveTurnPhase::from(phase);
        let mut changed = false;
        if let Ok(mut map) = self.live_turns.lock() {
            if let Some(entry) = map.get_mut(&self.turn_id) {
                if entry.state != next_state {
                    entry.state = next_state;
                    changed = true;
                }
            }
        }
        if changed {
            let _ = self.live_turn_tx.send(LiveTurnEvent::Updated {
                turn_id: self.turn_id.clone(),
                state: next_state,
            });
        }
    }

    fn on_model_selected(&self, model_select_ms: u64) {
        if let Ok(mut map) = self.live_turns.lock() {
            if let Some(entry) = map.get_mut(&self.turn_id) {
                entry.model_select_ms = Some(model_select_ms);
            }
        }
    }
}

/// Ước lượng token đầu vào/ra bằng `tiktoken-rs` (`o200k_base`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TokenUsageEstimate {
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub total_tokens: usize,
}

/// Sự kiện tiến trình phát ra cho SSE Gateway trong khi chờ Web AI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnStatusEvent {
    Started {
        turn_id: String,
        provider: ProviderId,
        profile_id: String,
    },
    Heartbeat {
        elapsed_ms: u64,
    },
    ProfileFailover {
        from: String,
        to: String,
        reason: String,
    },
    ProtocolRetry {
        attempt: u8,
        code: WebProtocolErrorCode,
    },
}

/// Tùy chọn điều phối bổ sung cho một lượt chạy (dùng cho Side Question / Ephemeral Turn / Scoped Agent).
#[derive(Debug, Clone, Default)]
pub struct TurnExecutionOptions {
    /// Ép dùng chế độ Temporary / Ephemeral Web Chat bất kể cài đặt `use_saved_chats` toàn cục.
    pub force_ephemeral: bool,
    /// Ưu tiên chọn profile đang rảnh (`in_flight == 0`) kể cả khi `load_balance` toàn cục đang tắt.
    pub prefer_idle_profile: bool,
    /// Allowlist skills của Chuyên gia đang thực thi (`None` = mọi skill đang bật).
    pub allowed_skills: Option<Vec<String>>,
}

/// Đầu vào thực thi một turn.
#[derive(Debug, Clone)]
pub struct TurnExecutionRequest {
    pub turn_id: String,
    pub normalized: NormalizedCodexRequest,
    pub explicit_profile_id: Option<String>,
    pub reasoning_effort: Option<String>,
    pub retain_surface: bool,
    pub raw_passthrough: bool,
    pub client_type: TurnClientType,
    pub project_root: Option<std::path::PathBuf>,
}

/// Kết quả hoàn tất một turn.
#[derive(Debug, Clone)]
pub enum TurnOutcome {
    FinalAnswer {
        turn_id: String,
        model: String,
        provider: ProviderId,
        profile_id: String,
        conversation_id: Option<String>,
        content: String,
        extraction_source: String,
        usage: TokenUsageEstimate,
        breakdown: PerformanceMetricsBreakdown,
    },
    ToolCalls {
        turn_id: String,
        model: String,
        provider: ProviderId,
        profile_id: String,
        conversation_id: Option<String>,
        calls: Vec<StrictWebToolCall>,
        commentary: Option<String>,
        step_note: Option<String>,
        extraction_source: String,
        usage: TokenUsageEstimate,
        breakdown: PerformanceMetricsBreakdown,
    },
}

/// Cấu hình mặc định của `WebTurnEngine`.
#[derive(Debug, Clone)]
pub struct TurnEngineConfig {
    pub window_mode: BrowserWindowMode,
    pub heartbeat_interval_ms: u64,
    pub max_failover_hops: usize,
    pub max_protocol_retries: u8,
    pub is_windows_shell: bool,
    pub local_thread_title_synthesis: bool,
    /// Số turn đồng thời tối đa trên cùng một `(provider, profile_id)` (mặc định `1`).
    pub max_concurrent_turns_per_profile: usize,
    /// Khi `true`, mỗi lượt sẽ mở đoạn chat web mới kèm ngữ cảnh.
    pub fresh_conversation_per_turn: bool,
    /// Khi `false`, tự động dùng chế độ Cuộc trò chuyện tạm thời / Ẩn danh trên ChatGPT, Claude, Gemini.
    pub use_saved_chats: bool,
    /// Khoảng thời gian chờ ngẫu nhiên `(min_ms, max_ms)` khi reload tab Gemini sau `CANNED_REFUSAL`.
    pub refusal_reload_backoff_ms: (u64, u64),
}

impl Default for TurnEngineConfig {
    fn default() -> Self {
        Self {
            window_mode: BrowserWindowMode::HeadlessNew,
            heartbeat_interval_ms: 5_000,
            max_failover_hops: 4,
            max_protocol_retries: 1,
            is_windows_shell: cfg!(windows),
            local_thread_title_synthesis: true,
            max_concurrent_turns_per_profile: 1,
            fresh_conversation_per_turn: false,
            use_saved_chats: true,
            refusal_reload_backoff_ms: (1_500, 2_500),
        }
    }
}

struct ActiveTurnGuard {
    turn_id: String,
    turns: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    live_turns: Arc<Mutex<HashMap<String, LiveTurnInternal>>>,
    live_turn_tx: broadcast::Sender<LiveTurnEvent>,
}

impl Drop for ActiveTurnGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.turns.lock() {
            map.remove(&self.turn_id);
        }
        let removed_live = self
            .live_turns
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&self.turn_id))
            .is_some();
        if removed_live {
            let _ = self.live_turn_tx.send(LiveTurnEvent::Finished {
                turn_id: self.turn_id.clone(),
            });
        }
    }
}

/// RAII guard bảo đảm nhả surface nếu future `execute_turn` bị drop bất ngờ (client HTTP ngắt kết nối).
struct SurfaceReleaseGuard {
    host: Arc<dyn BrowserSurfaceHost>,
    surface_id: String,
    armed: bool,
}

impl SurfaceReleaseGuard {
    fn new(host: Arc<dyn BrowserSurfaceHost>, surface_id: String) -> Self {
        Self {
            host,
            surface_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

/// Báo cáo kết quả quét model của từng tài khoản trong một đợt `refresh_models_detailed`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileModelScanReport {
    pub profile_id: String,
    /// `"ok"` | `"warning"` | `"error"`
    pub status: String,
    pub duration_ms: u64,
    pub models: Vec<DiscoveredModel>,
    pub error: Option<String>,
    pub warnings: Vec<String>,
}

/// Báo cáo tổng hợp đợt quét model thủ công cho một provider (áp dụng cho cả 6 provider).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsRefreshReport {
    pub provider: ProviderId,
    pub scanned_at_ms: u64,
    pub duration_ms: u64,
    pub profiles: Vec<ProfileModelScanReport>,
}

fn evaluate_profile_scan_warnings(provider: ProviderId, models: &[DiscoveredModel]) -> Vec<String> {
    let mut warnings = Vec::new();
    if models.is_empty() {
        warnings.push("Không quét được model nào từ giao diện.".to_string());
        return warnings;
    }

    let expects_multiple_models = matches!(
        provider,
        ProviderId::Gemini
            | ProviderId::ChatGpt
            | ProviderId::Claude
            | ProviderId::AiStudio
            | ProviderId::M365Copilot
    );
    let has_only_auto = models.len() == 1 && models[0].slug.eq_ignore_ascii_case("auto");
    if expects_multiple_models && has_only_auto {
        warnings.push(
            "Chỉ phát hiện duy nhất model mặc định (auto) — tài khoản dùng giao diện cổ điển hoặc chưa mở được menu chọn model."
                .to_string(),
        );
        return warnings;
    }

    let expects_thinking = matches!(
        provider,
        ProviderId::Gemini | ProviderId::ChatGpt | ProviderId::Claude | ProviderId::M365Copilot
    );
    let non_auto_models: Vec<&DiscoveredModel> = models
        .iter()
        .filter(|m| !m.slug.eq_ignore_ascii_case("auto"))
        .collect();
    if expects_thinking && !non_auto_models.is_empty() {
        let any_has_thinking = non_auto_models
            .iter()
            .any(|m| m.supports_reasoning && !m.supported_reasoning_levels.is_empty());
        if !any_has_thinking {
            warnings.push(
                "Không phát hiện mức độ Thinking trên bất kỳ model nào — tài khoản không có mục Thinking hoặc nhãn UI đã thay đổi."
                    .to_string(),
            );
        }
    }

    warnings
}

fn annotate_cross_profile_scan_warnings(reports: &mut [ProfileModelScanReport]) {
    if reports.len() < 2 {
        return;
    }

    let mut slugs_with_thinking: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for report in reports.iter() {
        if report.status == "error" {
            continue;
        }
        for model in &report.models {
            if !model.slug.eq_ignore_ascii_case("auto")
                && model.supports_reasoning
                && !model.supported_reasoning_levels.is_empty()
            {
                slugs_with_thinking.insert(model.slug.to_ascii_lowercase());
            }
        }
    }
    if slugs_with_thinking.is_empty() {
        return;
    }

    for report in reports.iter_mut() {
        if report.status == "error" {
            continue;
        }
        let missing_thinking: Vec<String> = report
            .models
            .iter()
            .filter(|m| {
                let slug_lower = m.slug.to_ascii_lowercase();
                slugs_with_thinking.contains(&slug_lower)
                    && !(m.supports_reasoning && !m.supported_reasoning_levels.is_empty())
            })
            .map(|m| m.slug.clone())
            .collect();
        if !missing_thinking.is_empty() {
            let msg = format!(
                "Lệch khả năng Thinking so với các tài khoản khác cùng provider (thiếu Thinking trên: {}).",
                missing_thinking.join(", ")
            );
            if !report
                .warnings
                .iter()
                .any(|w| w.contains("Lệch khả năng Thinking"))
            {
                report.warnings.push(msg);
            }
            if report.status == "ok" {
                report.status = "warning".to_string();
            }
        }
    }
}

/// Dữ liệu hạn mức hợp nhất giữa `ProfileStore`, `LimitStore` và `ProfileQuotaCycleStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrichedProfileLimit {
    pub provider: ProviderId,
    pub profile_id: String,
    pub profile_name: String,
    pub authenticated: bool,
    pub support: String,
    pub status: String,
    pub plan_name: Option<String>,
    pub reset_at_ms: Option<u64>,
    pub summary: String,
    pub checked_at_ms: u64,
    #[serde(default)]
    pub buckets: Vec<hub_core::UsageLimitBucket>,
    #[serde(default)]
    pub cycle_usage: Vec<hub_browser_host::QuotaCycleRecord>,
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

#[allow(clippy::too_many_arguments)]
fn build_enriched_limit(
    provider: ProviderId,
    profile_id: String,
    profile_name: String,
    authenticated: bool,
    is_supported: bool,
    rec: Option<ProfileLimitRecord>,
    cycle_usage: Vec<hub_browser_host::QuotaCycleRecord>,
    now_ms: u64,
) -> EnrichedProfileLimit {
    let support = if is_supported {
        "supported".to_string()
    } else {
        "unsupported".to_string()
    };

    let Some(r) = rec else {
        let status = if !authenticated {
            "signed_out"
        } else if !is_supported {
            "unsupported"
        } else {
            "unchecked"
        };
        let summary = if !authenticated {
            "Chưa đăng nhập".to_string()
        } else if !is_supported {
            "Provider chưa hỗ trợ kiểm tra quota trực tiếp".to_string()
        } else {
            "Chưa kiểm tra hạn mức".to_string()
        };
        return EnrichedProfileLimit {
            provider,
            profile_id,
            profile_name,
            authenticated,
            support,
            status: status.to_string(),
            plan_name: None,
            reset_at_ms: None,
            summary,
            checked_at_ms: 0,
            buckets: Vec::new(),
            cycle_usage,
            source_url: None,
            source_kind: None,
            scope_note: None,
            provider_updated_text: None,
            last_error: None,
        };
    };

    let active_cooldowns: Vec<(String, u64)> = r
        .model_cooldowns
        .iter()
        .filter(|(_, until)| **until > now_ms)
        .map(|(m, until)| (m.clone(), *until))
        .collect();

    let mut buckets = r.buckets;
    for (model_slug, until_ms) in &active_cooldowns {
        let id = format!("cooldown:{model_slug}");
        if !buckets.iter().any(|b| b.id == id) {
            buckets.push(hub_core::UsageLimitBucket {
                id,
                label: model_slug.clone(),
                percent_used: Some(100),
                used_text: Some("100% used".to_string()),
                remaining_text: Some("0 remaining".to_string()),
                reset_at_ms: Some(*until_ms),
                reset_text: Some(format!(
                    "Resets in {}",
                    hub_browser_host::format_reset_remaining_text(*until_ms, now_ms)
                )),
                severity: "exhausted".to_string(),
            });
        }
    }

    let mut status = if r.status == LimitStatus::Ok
        && hub_browser_host::is_unusual_traffic_summary(&r.summary)
    {
        LimitStatus::Blocked
    } else if r.status == LimitStatus::Ok && r.summary.trim().is_empty() && buckets.is_empty() {
        LimitStatus::Unavailable
    } else {
        r.status
    };

    let mut summary = r.summary;
    let mut reset_at_ms = r.reset_at_ms;
    let expired_exhausted = status == LimitStatus::Exhausted
        && active_cooldowns.is_empty()
        && reset_at_ms.is_some_and(|ts| ts <= now_ms);
    let status_str = if !authenticated {
        "signed_out".to_string()
    } else if !is_supported && active_cooldowns.is_empty() && buckets.is_empty() {
        summary = "Provider chưa hỗ trợ kiểm tra quota trực tiếp".to_string();
        "unsupported".to_string()
    } else if expired_exhausted {
        buckets.clear();
        reset_at_ms = None;
        summary = "Cửa sổ giới hạn trước đó đã reset. Hãy kiểm tra lại.".to_string();
        "unchecked".to_string()
    } else {
        if !active_cooldowns.is_empty() && status == LimitStatus::Ok {
            status = LimitStatus::Exhausted;
        }
        status.as_slug().to_string()
    };

    EnrichedProfileLimit {
        provider,
        profile_id,
        profile_name,
        authenticated,
        support,
        status: status_str,
        plan_name: r.plan_name,
        reset_at_ms,
        summary,
        checked_at_ms: r.checked_at_ms,
        buckets,
        cycle_usage,
        source_url: r.source_url,
        source_kind: r.source_kind,
        scope_note: r.scope_note,
        provider_updated_text: r.provider_updated_text,
        last_error: r.last_error,
    }
}

impl Drop for SurfaceReleaseGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let host = Arc::clone(&self.host);
        let surface_id = std::mem::take(&mut self.surface_id);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = host.release_surface(&surface_id, false).await;
            });
        }
    }
}

/// Bộ điều phối turn dùng chung cho mọi Web Adapter.
pub struct WebTurnEngine {
    host: Arc<dyn BrowserSurfaceHost>,
    failover: ProfileFailoverCoordinator,
    limits: LimitStore,
    catalog: ModelCatalogStore,
    telemetry: TelemetryStore,
    conversations: ConversationRegistry,
    assistant_sessions: AssistantPromptSessionStore,
    thread_profiles: ThreadProfileBindingStore,
    thread_providers: ThreadProviderBindingStore,
    v2_conversations: V2ConversationStore,
    responses_state: ResponsesStateStore,
    config: TurnEngineConfig,
    default_headed: AtomicBool,
    fresh_conversation_per_turn: AtomicBool,
    use_saved_chats: AtomicBool,
    max_concurrent_per_profile: AtomicUsize,
    draining: AtomicBool,
    active_turns: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    live_turns: Arc<Mutex<HashMap<String, LiveTurnInternal>>>,
    live_turn_seq: AtomicU64,
    live_turn_tx: broadcast::Sender<LiveTurnEvent>,
    profile_semaphores: Mutex<HashMap<(ProviderId, String), Arc<tokio::sync::Semaphore>>>,
    text_providers: Mutex<HashMap<ProviderId, Arc<dyn WebTextTurnProvider>>>,
    model_providers: Mutex<HashMap<ProviderId, Arc<dyn ModelDiscoveryProvider>>>,
    limit_providers: Mutex<HashMap<ProviderId, Arc<dyn UsageLimitProvider>>>,
    image_providers: Mutex<HashMap<ProviderId, Arc<dyn ImageGenerationProvider>>>,
    speech_providers: Mutex<HashMap<ProviderId, Arc<dyn SpeechSynthesisProvider>>>,
}

fn is_captcha_or_verification_challenge(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("captcha")
        || lower.contains("unusual traffic")
        || lower.contains("not a robot")
        || lower.contains("turnstile")
        || lower.contains("cloudflare")
        || lower.contains("verify you are human")
        || lower.contains("xác minh")
        || hub_browser_host::is_unusual_traffic_summary(&lower)
}

fn is_transient_retryable_turn_error(err: &HubError, cancelled: bool) -> bool {
    if cancelled {
        return false;
    }
    match err {
        HubError::BrowserIdleTimeout { .. } => true,
        HubError::Upstream(msg) => {
            let lower = msg.to_ascii_lowercase();
            !is_captcha_or_verification_challenge(msg)
                && !lower.contains("đã bị hủy")
                && !lower.contains("cancelled")
                && !lower.contains("canceled")
        }
        _ => false,
    }
}

/// Quyết định có bật `force_reload_conversation` khi gặp lỗi tạm thời ở lượt chạy web hay không.
/// - Với Saved Chat: luôn giữ nguyên hành vi cũ (`true` ngay từ `transient_retry_1`).
/// - Với Temporary Chat (`ephemeral:...`): lần thử lại 1 (`retry_attempt == 1`) giữ nguyên DOM nếu
///   đây chỉ là lỗi submit/upstream/JS bridge timeout ngắn để tránh phá phiên Incognito đang sống;
///   chỉ buộc reload ngay khi tab đã đóng, mất kết nối hoặc model ngừng cập nhật (generation stall).
fn should_force_reload_on_transient_retry(
    active_conv_id: Option<&str>,
    err: &HubError,
    retry_attempt: u8,
) -> bool {
    let is_ephemeral = active_conv_id.is_some_and(hub_core::is_ephemeral_conversation_id);
    if !is_ephemeral || retry_attempt >= 2 {
        return true;
    }
    let msg_lower = err.to_string().to_lowercase();
    if msg_lower.contains("đã bị đóng")
        || msg_lower.contains("session closed")
        || msg_lower.contains("target closed")
        || msg_lower.contains("websocket")
    {
        return true;
    }
    matches!(err, HubError::BrowserIdleTimeout { .. })
        && (msg_lower.contains("ngừng cập nhật")
            || msg_lower.contains("quá hạn")
            || msg_lower.contains("generation"))
}

/// Trích lý do ngắn gọn từ thông điệp chẩn đoán `ConversationNotFound`.
fn classify_conversation_not_found_reason(msg: &str) -> String {
    if msg.contains("force_reload=true") {
        "conversation_not_found:force_reload".to_string()
    } else if msg.contains("sid_match=false") {
        "conversation_not_found:surface_changed".to_string()
    } else if msg.contains("nonce_present=false") {
        "conversation_not_found:nonce_missing".to_string()
    } else if msg.contains("nonce_match=false") {
        "conversation_not_found:nonce_mismatch".to_string()
    } else if msg.contains("assistant_count=0, user_count=0") || msg.contains("resp_count=0") {
        "conversation_not_found:empty_dom".to_string()
    } else {
        "conversation_not_found".to_string()
    }
}

/// Xác định nhãn hành động phiên (`new` | `reused` | `reset_recovered`) và lý do tương ứng.
fn resolve_session_action_and_reason(
    initial_existing_conv_id: Option<&str>,
    active_conv_id: Option<&str>,
    recovered_from_lost_conversation: bool,
    used_emergency_rollover: bool,
    raw_reason: Option<&str>,
) -> (&'static str, Option<String>) {
    if recovered_from_lost_conversation || used_emergency_rollover {
        let reason = raw_reason
            .map(ToOwned::to_owned)
            .or_else(|| Some("conversation_not_found".to_string()));
        return ("reset_recovered", reason);
    }
    if initial_existing_conv_id.is_some() && active_conv_id == initial_existing_conv_id {
        return ("reused", None);
    }
    (
        "new",
        raw_reason
            .map(ToOwned::to_owned)
            .or_else(|| Some("first_turn".to_string())),
    )
}

async fn sleep_cancel_aware(delay_ms: u64, cancel_rx: &mut watch::Receiver<bool>) -> bool {
    if *cancel_rx.borrow() {
        return true;
    }
    if delay_ms == 0 {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
        changed = cancel_rx.changed() => changed.is_ok() && *cancel_rx.borrow(),
    }
}

/// Thời gian cache mặc định cho lượt quét `/usage` (15 phút) tránh chạm cảnh báo *unusual traffic*.
pub const DEFAULT_LIMITS_REFRESH_COOLDOWN_MS: u64 = 15 * 60 * 1_000;
/// Thời gian backoff dài hơn (30 phút) nếu lần quét trước gặp cảnh báo *unusual traffic* / *not a robot*.
pub const UNUSUAL_TRAFFIC_BACKOFF_MS: u64 = 30 * 60 * 1_000;

impl WebTurnEngine {
    pub fn new(
        host: Arc<dyn BrowserSurfaceHost>,
        failover: ProfileFailoverCoordinator,
        limits: LimitStore,
        catalog: ModelCatalogStore,
        telemetry: TelemetryStore,
        config: TurnEngineConfig,
    ) -> Self {
        let hub_home = telemetry.hub_home().to_path_buf();
        let default_headed = AtomicBool::new(config.window_mode == BrowserWindowMode::Headed);
        let fresh_conversation_per_turn = AtomicBool::new(config.fresh_conversation_per_turn);
        let use_saved_chats = AtomicBool::new(config.use_saved_chats);
        let max_concurrent_per_profile =
            AtomicUsize::new(config.max_concurrent_turns_per_profile.clamp(1, 4));
        Self {
            host,
            failover,
            limits,
            catalog,
            telemetry,
            conversations: ConversationRegistry::with_hub_home(&hub_home),
            assistant_sessions: AssistantPromptSessionStore::new(),
            thread_profiles: ThreadProfileBindingStore::new(&hub_home),
            thread_providers: ThreadProviderBindingStore::new(&hub_home),
            v2_conversations: V2ConversationStore::new(&hub_home),
            responses_state: ResponsesStateStore::new(&hub_home),
            config,
            default_headed,
            fresh_conversation_per_turn,
            use_saved_chats,
            max_concurrent_per_profile,
            draining: AtomicBool::new(false),
            active_turns: Arc::new(Mutex::new(HashMap::new())),
            live_turns: Arc::new(Mutex::new(HashMap::new())),
            live_turn_seq: AtomicU64::new(1),
            live_turn_tx: broadcast::channel(64).0,
            profile_semaphores: Mutex::new(HashMap::new()),
            text_providers: Mutex::new(HashMap::new()),
            model_providers: Mutex::new(HashMap::new()),
            limit_providers: Mutex::new(HashMap::new()),
            image_providers: Mutex::new(HashMap::new()),
            speech_providers: Mutex::new(HashMap::new()),
        }
    }

    pub fn catalog(&self) -> &ModelCatalogStore {
        &self.catalog
    }

    pub fn host(&self) -> &Arc<dyn BrowserSurfaceHost> {
        &self.host
    }

    pub fn limits(&self) -> &LimitStore {
        &self.limits
    }

    pub fn telemetry(&self) -> &TelemetryStore {
        &self.telemetry
    }

    pub fn failover(&self) -> &ProfileFailoverCoordinator {
        &self.failover
    }

    pub fn v2_conversations(&self) -> &V2ConversationStore {
        &self.v2_conversations
    }

    pub fn responses_state(&self) -> &ResponsesStateStore {
        &self.responses_state
    }

    pub fn thread_providers(&self) -> &ThreadProviderBindingStore {
        &self.thread_providers
    }

    pub fn thread_profiles(&self) -> &ThreadProfileBindingStore {
        &self.thread_profiles
    }

    pub fn set_fresh_conversation_per_turn(&self, enabled: bool) {
        self.fresh_conversation_per_turn
            .store(enabled, Ordering::Relaxed);
    }

    pub fn fresh_conversation_per_turn(&self) -> bool {
        self.fresh_conversation_per_turn.load(Ordering::Relaxed)
    }

    pub fn set_use_saved_chats(&self, enabled: bool) {
        self.use_saved_chats.store(enabled, Ordering::Relaxed);
    }

    pub fn use_saved_chats(&self) -> bool {
        self.use_saved_chats.load(Ordering::Relaxed)
    }

    pub fn clear_remote_conversation_id(&self, key: &str) {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            self.conversations.clear_remote_conversation_id(trimmed);
            self.assistant_sessions.reset_by_conv_key(trimmed);
        }
    }

    pub fn clear_conversation(&self, key: &str) {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            self.conversations.remove(trimmed);
            self.assistant_sessions.reset_by_conv_key(trimmed);
        }
    }

    fn clear_conv_and_assistant_session(&self, conv_key: Option<&str>, session_key: Option<&str>) {
        if let Some(k) = conv_key {
            self.clear_remote_conversation_id(k);
        }
        if let Some(sk) = session_key {
            self.assistant_sessions.reset(sk);
        }
    }

    pub fn register_text_provider(&self, provider: Arc<dyn WebTextTurnProvider>) {
        if let Ok(mut map) = self.text_providers.lock() {
            map.insert(provider.provider_id(), provider);
        }
    }

    pub fn register_model_discovery(
        &self,
        provider_id: ProviderId,
        provider: Arc<dyn ModelDiscoveryProvider>,
    ) {
        if let Ok(mut map) = self.model_providers.lock() {
            map.insert(provider_id, provider);
        }
    }

    pub fn register_usage_limit(
        &self,
        provider_id: ProviderId,
        provider: Arc<dyn UsageLimitProvider>,
    ) {
        if let Ok(mut map) = self.limit_providers.lock() {
            map.insert(provider_id, provider);
        }
    }

    pub fn register_image_provider(
        &self,
        provider_id: ProviderId,
        provider: Arc<dyn ImageGenerationProvider>,
    ) {
        if let Ok(mut map) = self.image_providers.lock() {
            map.insert(provider_id, provider);
        }
    }

    pub fn register_speech_provider(
        &self,
        provider_id: ProviderId,
        provider: Arc<dyn SpeechSynthesisProvider>,
    ) {
        if let Ok(mut map) = self.speech_providers.lock() {
            map.insert(provider_id, provider);
        }
    }

    /// Thực thi yêu cầu tạo / chỉnh sửa ảnh kèm profile failover, live turn trên Dashboard và Diagnostics.
    pub async fn generate_image(
        &self,
        provider: ProviderId,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError> {
        self.generate_image_with_client(provider, input, TurnClientType::Api)
            .await
    }

    /// Thực thi yêu cầu tạo / chỉnh sửa ảnh với thông tin nguồn gọi (`api` / `assistant` / `codex`).
    pub async fn generate_image_with_client(
        &self,
        provider: ProviderId,
        input: ImageTurnInput,
        client_type: TurnClientType,
    ) -> Result<ImageTurnOutput, HubError> {
        let turn_id = format!("img_{}", Uuid::new_v4());
        let started_at = Instant::now();
        let model_slug = input
            .model_slug
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "image".to_string());
        let prompt_preview = preview_text(&input.prompt, 400);

        if self.is_draining() {
            let err = HubError::Upstream(
                "Gateway đang ở chế độ drain (tạm ngừng nhận yêu cầu mới).".to_string(),
            );
            self.record_media_failure(
                &turn_id,
                provider,
                input.profile_id.as_deref().unwrap_or("none"),
                &model_slug,
                "image",
                started_at.elapsed().as_millis() as u64,
                &err,
                Some(&prompt_preview),
                &[],
            );
            return Err(err);
        }
        let adapter = match self
            .image_providers
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned())
        {
            Some(a) => a,
            None => {
                let err = HubError::InvalidRequest(format!(
                    "Provider '{}' chưa đăng ký ImageGenerationProvider.",
                    provider.as_slug()
                ));
                self.record_media_failure(
                    &turn_id,
                    provider,
                    input.profile_id.as_deref().unwrap_or("none"),
                    &model_slug,
                    "image",
                    started_at.elapsed().as_millis() as u64,
                    &err,
                    Some(&prompt_preview),
                    &[],
                );
                return Err(err);
            }
        };
        let image_excluded: HashSet<String> = self
            .failover
            .profiles()
            .list_profiles(Some(provider))
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.disable_image_generation)
            .map(|p| p.id)
            .collect();
        let mut profile_id = if input.profile_id.is_some() {
            match self.pick_profile(provider, &model_slug, input.profile_id.as_deref(), None) {
                Ok(pid) => pid,
                Err(err) => {
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        input.profile_id.as_deref().unwrap_or("none"),
                        &model_slug,
                        "image",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &[],
                    );
                    return Err(err);
                }
            }
        } else {
            let resolution = match self.failover.resolve_initial_profile_excluding(
                provider,
                &model_slug,
                None,
                None,
                &image_excluded,
                unix_now_ms(),
            ) {
                Ok(res) => res,
                Err(err) => {
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        "none",
                        &model_slug,
                        "image",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &[],
                    );
                    return Err(err);
                }
            };
            match resolution.profile_id {
                Some(pid) => pid,
                None => {
                    let message = if !image_excluded.is_empty() {
                        format!(
                            "Không có tài khoản {provider} nào đang bật tạo ảnh khả dụng (tài khoản Free đang tắt tạo ảnh hoặc đang tạm dừng/cooldown)."
                        )
                    } else {
                        format!(
                            "Chưa có profile {provider} khả dụng (chưa đăng nhập, đang Paused hoặc đang cooldown). Hãy chạy: codex-hub profiles login {} main",
                            provider.as_slug()
                        )
                    };
                    let err = HubError::AuthRequired {
                        provider,
                        profile_id: "none".to_string(),
                        message,
                    };
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        "none",
                        &model_slug,
                        "image",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &[],
                    );
                    return Err(err);
                }
            }
        };

        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        {
            let mut map = self
                .active_turns
                .lock()
                .map_err(|_| HubError::Internal("Mutex active_turns bị poison".into()))?;
            map.insert(turn_id.clone(), cancel_tx);
        }
        let _turn_guard = ActiveTurnGuard {
            turn_id: turn_id.clone(),
            turns: Arc::clone(&self.active_turns),
            live_turns: Arc::clone(&self.live_turns),
            live_turn_tx: self.live_turn_tx.clone(),
        };
        self.register_live_turn(
            &turn_id,
            provider,
            &profile_id,
            &model_slug,
            client_type,
            started_at,
        );

        let mut tried = if input.profile_id.is_none() {
            image_excluded
        } else {
            HashSet::new()
        };
        let mut attempts: Vec<TurnTraceAttempt> = Vec::new();
        for hop in 0..=self.config.max_failover_hops {
            tried.insert(profile_id.clone());
            self.update_live_turn_phase(&turn_id, LiveTurnPhase::Acquiring);
            let surface = match self
                .host
                .acquire_surface(SurfaceAcquireRequest {
                    provider,
                    profile_id: profile_id.clone(),
                    conversation_key: None,
                    existing_conversation_id: None,
                    mode: self.window_mode(),
                })
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "error".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: started_at.elapsed().as_millis() as u64,
                    });
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "image",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
            };
            self.update_live_turn_acquire_ms(&turn_id, surface.acquire_ms);
            let phase_sink: Arc<dyn TurnPhaseSink> = Arc::new(EnginePhaseSink {
                turn_id: turn_id.clone(),
                live_turns: Arc::clone(&self.live_turns),
                live_turn_tx: self.live_turn_tx.clone(),
            });
            let attempt_started = Instant::now();
            let res = {
                let fut =
                    adapter.generate_image_with_sink(&surface, input.clone(), Some(phase_sink));
                tokio::pin!(fut);
                tokio::select! {
                    r = &mut fut => r,
                    changed = cancel_rx.changed() => {
                        if changed.is_ok() && *cancel_rx.borrow() {
                            Err(HubError::Upstream("Lượt tạo ảnh đã bị hủy theo yêu cầu.".into()))
                        } else {
                            fut.await
                        }
                    }
                }
            };
            let release_dirty = res.as_ref().is_err_and(|err| {
                is_retryable_image_failover_error(err)
                    || matches!(err, HubError::BrowserHardTimeout { .. })
            });
            let _ = self
                .host
                .release_surface(&surface.surface_id, release_dirty)
                .await;
            let total_ms = started_at.elapsed().as_millis() as u64;
            match res {
                Ok(out) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "ok".into(),
                        error_code: None,
                        extraction_source: Some("gemini-image".into()),
                        message: None,
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    let _ = self.telemetry.record_image_usage(provider, 1);
                    let summary = format!(
                        "Tạo ảnh thành công: {} · {} bytes · {}x{} · refs={}",
                        out.mime_type,
                        out.bytes.len(),
                        out.width
                            .map(|w| w.to_string())
                            .unwrap_or_else(|| "?".into()),
                        out.height
                            .map(|h| h.to_string())
                            .unwrap_or_else(|| "?".into()),
                        input.reference_images.len(),
                    );
                    self.record_media_success(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "image",
                        "gemini-image",
                        surface.acquire_ms,
                        total_ms,
                        &summary,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Ok(out);
                }
                Err(err) if err.triggers_profile_failover() => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "failover".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    if let Some(next_id) = self.resolve_failover_after_error(
                        provider,
                        &profile_id,
                        &model_slug,
                        &err,
                        &tried,
                    ) {
                        profile_id = next_id;
                        self.update_live_turn_profile(&turn_id, &profile_id);
                        continue;
                    }
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "image",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
                Err(err)
                    if input.profile_id.is_none() && is_retryable_image_failover_error(&err) =>
                {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "retry_failover".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    if let Ok(resolution) = self.failover.resolve_initial_profile_excluding(
                        provider,
                        &model_slug,
                        None,
                        None,
                        &tried,
                        unix_now_ms(),
                    ) {
                        if let Some(next_id) = resolution.profile_id {
                            eprintln!(
                                "[hub-turn-engine][image] failover sau lỗi tạm trên {}/{}: chuyển sang {} (err={})",
                                provider.as_slug(),
                                profile_id,
                                next_id,
                                preview_text(&err.to_string(), 160),
                            );
                            profile_id = next_id;
                            self.update_live_turn_profile(&turn_id, &profile_id);
                            continue;
                        }
                    }
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "image",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
                Err(err) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "error".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "image",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
            }
        }
        let err = HubError::Upstream(
            "Không hoàn tất được yêu cầu tạo ảnh sau khi thử hết profile.".to_string(),
        );
        self.record_media_failure(
            &turn_id,
            provider,
            &profile_id,
            &model_slug,
            "image",
            started_at.elapsed().as_millis() as u64,
            &err,
            Some(&prompt_preview),
            &attempts,
        );
        Err(err)
    }

    /// Thực thi tổng hợp giọng nói TTS (không khóa toàn cục, cho phép song song qua slot pool của adapter).
    pub async fn synthesize_speech(
        &self,
        provider: ProviderId,
        input: SpeechTurnInput,
        explicit_profile_id: Option<&str>,
    ) -> Result<SpeechTurnOutput, HubError> {
        self.synthesize_speech_with_client(
            provider,
            input,
            explicit_profile_id,
            TurnClientType::Api,
        )
        .await
    }

    /// Thực thi tổng hợp giọng nói TTS kèm live turn trên Dashboard, hủy lượt và Diagnostics đầy đủ.
    pub async fn synthesize_speech_with_client(
        &self,
        provider: ProviderId,
        input: SpeechTurnInput,
        explicit_profile_id: Option<&str>,
        client_type: TurnClientType,
    ) -> Result<SpeechTurnOutput, HubError> {
        let turn_id = format!("tts_{}", Uuid::new_v4());
        let started_at = Instant::now();
        let model_slug = if input.model_slug.trim().is_empty() {
            "gemini-2.5-pro-preview-tts".to_string()
        } else {
            input.model_slug.trim().to_string()
        };
        let char_count = input.text.chars().count();
        let prompt_preview = preview_text(&input.text, 400);

        if self.is_draining() {
            let err = HubError::Upstream(
                "Gateway đang ở chế độ drain (tạm ngừng nhận yêu cầu mới).".to_string(),
            );
            self.record_media_failure(
                &turn_id,
                provider,
                explicit_profile_id.unwrap_or("none"),
                &model_slug,
                "speech",
                started_at.elapsed().as_millis() as u64,
                &err,
                Some(&prompt_preview),
                &[],
            );
            return Err(err);
        }
        let adapter = match self
            .speech_providers
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned())
        {
            Some(a) => a,
            None => {
                let err = HubError::InvalidRequest(format!(
                    "Provider '{}' chưa đăng ký SpeechSynthesisProvider.",
                    provider.as_slug()
                ));
                self.record_media_failure(
                    &turn_id,
                    provider,
                    explicit_profile_id.unwrap_or("none"),
                    &model_slug,
                    "speech",
                    started_at.elapsed().as_millis() as u64,
                    &err,
                    Some(&prompt_preview),
                    &[],
                );
                return Err(err);
            }
        };
        let mut profile_id =
            match self.pick_profile(provider, &model_slug, explicit_profile_id, None) {
                Ok(pid) => pid,
                Err(err) => {
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        explicit_profile_id.unwrap_or("none"),
                        &model_slug,
                        "speech",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &[],
                    );
                    return Err(err);
                }
            };

        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        {
            let mut map = self
                .active_turns
                .lock()
                .map_err(|_| HubError::Internal("Mutex active_turns bị poison".into()))?;
            map.insert(turn_id.clone(), cancel_tx);
        }
        let _turn_guard = ActiveTurnGuard {
            turn_id: turn_id.clone(),
            turns: Arc::clone(&self.active_turns),
            live_turns: Arc::clone(&self.live_turns),
            live_turn_tx: self.live_turn_tx.clone(),
        };
        self.register_live_turn(
            &turn_id,
            provider,
            &profile_id,
            &model_slug,
            client_type,
            started_at,
        );

        let mut tried = HashSet::new();
        let mut attempts: Vec<TurnTraceAttempt> = Vec::new();
        for hop in 0..=self.config.max_failover_hops {
            tried.insert(profile_id.clone());
            self.update_live_turn_phase(&turn_id, LiveTurnPhase::Acquiring);
            let clean_tts_model = model_slug
                .strip_prefix("ai-studio/")
                .unwrap_or(&model_slug)
                .trim();
            let tts_model_param =
                if clean_tts_model.is_empty() || clean_tts_model.eq_ignore_ascii_case("auto") {
                    "gemini-2.5-pro-preview-tts"
                } else {
                    clean_tts_model
                };
            let speech_initial_url =
                format!("https://aistudio.google.com/generate-speech?model={tts_model_param}");
            let surface = match self
                .host
                .acquire_chrome_surface(
                    SurfaceAcquireRequest {
                        provider,
                        profile_id: profile_id.clone(),
                        conversation_key: Some("ai-studio-speech".to_string()),
                        existing_conversation_id: None,
                        mode: self.window_mode(),
                    },
                    Some(&speech_initial_url),
                )
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "error".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: started_at.elapsed().as_millis() as u64,
                    });
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        started_at.elapsed().as_millis() as u64,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
            };
            self.update_live_turn_acquire_ms(&turn_id, surface.acquire_ms);
            let phase_sink: Arc<dyn TurnPhaseSink> = Arc::new(EnginePhaseSink {
                turn_id: turn_id.clone(),
                live_turns: Arc::clone(&self.live_turns),
                live_turn_tx: self.live_turn_tx.clone(),
            });
            let attempt_started = Instant::now();
            let res = {
                let fut =
                    adapter.synthesize_speech_with_sink(&surface, input.clone(), Some(phase_sink));
                tokio::pin!(fut);
                tokio::select! {
                    r = &mut fut => r,
                    changed = cancel_rx.changed() => {
                        if changed.is_ok() && *cancel_rx.borrow() {
                            Err(HubError::Upstream("Lượt tổng hợp giọng nói đã bị hủy theo yêu cầu.".into()))
                        } else {
                            fut.await
                        }
                    }
                }
            };
            let retain = res.is_ok();
            let _ = self.host.release_surface(&surface.surface_id, retain).await;
            let total_ms = started_at.elapsed().as_millis() as u64;
            match res {
                Ok(out) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "ok".into(),
                        error_code: None,
                        extraction_source: Some("ai-studio-tts".into()),
                        message: None,
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    let _ = self.telemetry.record_tts_usage(provider, char_count as u64);
                    let summary = format!(
                        "Tổng hợp giọng nói thành công: {} · {} bytes · {} ký tự · speakers={}",
                        out.mime_type,
                        out.audio_bytes.len(),
                        char_count,
                        input.speakers.len(),
                    );
                    self.record_media_success(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        "ai-studio-tts",
                        surface.acquire_ms,
                        total_ms,
                        &summary,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Ok(out);
                }
                Err(HubError::AuthRequired {
                    provider: err_provider,
                    profile_id: err_profile,
                    message,
                }) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "auth_required".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&message, 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    // Toàn bộ AI Studio thống nhất chạy Chrome nên đánh dấu SignedOut trực tiếp lên LimitStore + ProfileStore.
                    let auth_err = HubError::AuthRequired {
                        provider: err_provider,
                        profile_id: err_profile.clone(),
                        message: message.clone(),
                    };
                    if let Some(next_id) = self.resolve_failover_after_error(
                        provider,
                        &profile_id,
                        &model_slug,
                        &auth_err,
                        &tried,
                    ) {
                        if explicit_profile_id.is_none() {
                            profile_id = next_id;
                            self.update_live_turn_profile(&turn_id, &profile_id);
                            continue;
                        }
                    }
                    let opened_login = self
                        .host
                        .open_chrome_login(
                            err_provider,
                            &err_profile,
                            "https://aistudio.google.com/generate-speech",
                        )
                        .await
                        .unwrap_or(false);
                    let friendly_msg = if opened_login {
                        format!(
                            "Tài khoản AI Studio '{err_profile}' chưa đăng nhập Chrome. Đã tự động mở cửa sổ Chrome sạch (không bật remote debugging) — hãy đăng nhập Google rồi đóng Chrome (Cmd+Q) hoặc bấm 'Hoàn tất' trong Codex Hub và chạy lại. Chi tiết: {message}"
                        )
                    } else {
                        format!(
                            "Tài khoản AI Studio '{err_profile}' chưa đăng nhập Chrome. Hãy đăng nhập trực tiếp trên cửa sổ Chrome đó (chỉ cần 1 lần, phiên dùng chung cho cả Chat & TTS) rồi thử lại. Chi tiết: {message}"
                        )
                    };
                    let friendly_err = HubError::AuthRequired {
                        provider: err_provider,
                        profile_id: err_profile.clone(),
                        message: friendly_msg,
                    };
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        total_ms,
                        &friendly_err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(friendly_err);
                }
                Err(err) if err.triggers_profile_failover() => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "failover".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    if let Some(next_id) = self.resolve_failover_after_error(
                        provider,
                        &profile_id,
                        &model_slug,
                        &err,
                        &tried,
                    ) {
                        profile_id = next_id;
                        self.update_live_turn_profile(&turn_id, &profile_id);
                        continue;
                    }
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
                Err(err)
                    if explicit_profile_id.is_none()
                        && is_retryable_speech_failover_error(&err) =>
                {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "retry_failover".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    if let Ok(resolution) = self.failover.resolve_initial_profile_excluding(
                        provider,
                        &model_slug,
                        None,
                        None,
                        &tried,
                        unix_now_ms(),
                    ) {
                        if let Some(next_id) = resolution.profile_id {
                            eprintln!(
                                "[hub-turn-engine][speech] failover sau lỗi tạm trên {}/{}: chuyển sang {} (err={})",
                                provider.as_slug(),
                                profile_id,
                                next_id,
                                preview_text(&err.to_string(), 160),
                            );
                            profile_id = next_id;
                            self.update_live_turn_profile(&turn_id, &profile_id);
                            continue;
                        }
                    }
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
                Err(err) => {
                    attempts.push(TurnTraceAttempt {
                        attempt: (hop + 1) as u8,
                        profile_id: profile_id.clone(),
                        outcome: "error".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some(preview_text(&err.to_string(), 300)),
                        elapsed_ms: attempt_started.elapsed().as_millis() as u64,
                    });
                    self.record_media_failure(
                        &turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        "speech",
                        total_ms,
                        &err,
                        Some(&prompt_preview),
                        &attempts,
                    );
                    return Err(err);
                }
            }
        }
        let err = HubError::Upstream(
            "Không hoàn tất được yêu cầu TTS sau khi thử hết profile.".to_string(),
        );
        self.record_media_failure(
            &turn_id,
            provider,
            &profile_id,
            &model_slug,
            "speech",
            started_at.elapsed().as_millis() as u64,
            &err,
            Some(&prompt_preview),
            &attempts,
        );
        Err(err)
    }

    fn resolve_failover_after_error(
        &self,
        provider: ProviderId,
        failed_profile_id: &str,
        model_slug: &str,
        err: &HubError,
        excluded_ids: &HashSet<String>,
    ) -> Option<String> {
        let now_ms = unix_now_ms();
        match err {
            HubError::QuotaExhausted {
                reset_at, message, ..
            } => {
                let parsed_reset_at_ms = reset_at
                    .as_deref()
                    .and_then(|h| hub_browser_host::parse_quota_reset_at_ms(h, now_ms))
                    .or_else(|| hub_browser_host::parse_quota_reset_at_ms(message, now_ms));
                self.failover
                    .handle_quota_failure(QuotaFailureContext {
                        provider,
                        failed_profile_id,
                        model_slug,
                        reset_at_ms: parsed_reset_at_ms,
                        summary: message,
                        excluded_ids,
                        now_ms,
                    })
                    .ok()
                    .and_then(|d| d.next_profile_id)
            }
            HubError::AuthRequired { message, .. } => self
                .failover
                .handle_auth_failure(
                    provider,
                    failed_profile_id,
                    model_slug,
                    message,
                    excluded_ids,
                    now_ms,
                )
                .ok()
                .and_then(|d| d.next_profile_id),
            _ => None,
        }
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub fn drain(&self) {
        self.draining.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.draining.store(false, Ordering::Release);
    }

    pub fn active_turn_ids(&self) -> Vec<String> {
        self.active_turns
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn window_mode(&self) -> BrowserWindowMode {
        if self.default_headed.load(Ordering::Relaxed) {
            BrowserWindowMode::Headed
        } else {
            BrowserWindowMode::HeadlessNew
        }
    }

    pub fn set_window_mode(&self, mode: BrowserWindowMode) {
        self.default_headed
            .store(mode == BrowserWindowMode::Headed, Ordering::Relaxed);
    }

    pub fn max_concurrent_turns_per_profile(&self) -> usize {
        self.max_concurrent_per_profile
            .load(Ordering::Relaxed)
            .clamp(1, 4)
    }

    /// Cập nhật nóng số lượt chạy song song tối đa trên mỗi profile (`1..=4`).
    /// Khi tăng sẽ `add_permits` ngay cho các semaphore hiện có; khi giảm sẽ thay thế semaphore mới.
    pub fn set_max_concurrent_turns_per_profile(&self, value: usize) {
        let next = value.clamp(1, 4);
        let prev = self
            .max_concurrent_per_profile
            .swap(next, Ordering::Relaxed)
            .clamp(1, 4);
        if next == prev {
            return;
        }
        if let Ok(mut map) = self.profile_semaphores.lock() {
            if next > prev {
                let delta = next - prev;
                for sem in map.values() {
                    sem.add_permits(delta);
                }
            } else {
                for sem in map.values_mut() {
                    *sem = Arc::new(tokio::sync::Semaphore::new(next));
                }
            }
        }
    }

    pub fn subscribe_live_turns(&self) -> broadcast::Receiver<LiveTurnEvent> {
        self.live_turn_tx.subscribe()
    }

    /// Ảnh chụp danh sách các turn đang chạy & đang xếp hàng kèm `queue_position` (FIFO theo từng profile).
    pub fn snapshot_live_turns(&self) -> Vec<LiveTurnSnapshot> {
        let Ok(map) = self.live_turns.lock() else {
            return Vec::new();
        };
        let mut items: Vec<&LiveTurnInternal> = map.values().collect();
        items.sort_by_key(|it| (it.state == LiveTurnPhase::Queued, it.seq));

        let mut queue_counters: HashMap<(ProviderId, String), usize> = HashMap::new();
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            let queue_position = if it.state == LiveTurnPhase::Queued {
                let key = (it.provider, it.profile_id.trim().to_ascii_lowercase());
                let pos = queue_counters.entry(key).or_insert(0);
                *pos += 1;
                Some(*pos)
            } else {
                None
            };
            out.push(LiveTurnSnapshot {
                turn_id: it.turn_id.clone(),
                provider: it.provider,
                profile_id: it.profile_id.clone(),
                model_slug: it.model_slug.clone(),
                state: it.state,
                queue_position,
                elapsed_ms: it.started_at.elapsed().as_millis() as u64,
                acquire_ms: it.acquire_ms,
                model_select_ms: it.model_select_ms,
                started_at_ms: it.started_at_ms,
                client_type: it.client_type,
            });
        }
        out
    }

    fn register_live_turn(
        &self,
        turn_id: &str,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        client_type: TurnClientType,
        started_at: Instant,
    ) {
        let seq = self.live_turn_seq.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = self.live_turns.lock() {
            map.insert(
                turn_id.to_string(),
                LiveTurnInternal {
                    turn_id: turn_id.to_string(),
                    seq,
                    provider,
                    profile_id: profile_id.to_string(),
                    model_slug: model_slug.to_string(),
                    state: LiveTurnPhase::Queued,
                    started_at,
                    started_at_ms: unix_now_ms(),
                    acquire_ms: None,
                    model_select_ms: None,
                    client_type,
                },
            );
        }
        let _ = self.live_turn_tx.send(LiveTurnEvent::Updated {
            turn_id: turn_id.to_string(),
            state: LiveTurnPhase::Queued,
        });
    }

    fn update_live_turn_phase(&self, turn_id: &str, state: LiveTurnPhase) {
        let mut changed = false;
        if let Ok(mut map) = self.live_turns.lock() {
            if let Some(entry) = map.get_mut(turn_id) {
                if entry.state != state {
                    entry.state = state;
                    changed = true;
                }
            }
        }
        if changed {
            let _ = self.live_turn_tx.send(LiveTurnEvent::Updated {
                turn_id: turn_id.to_string(),
                state,
            });
        }
    }

    fn update_live_turn_profile(&self, turn_id: &str, profile_id: &str) {
        if let Ok(mut map) = self.live_turns.lock() {
            if let Some(entry) = map.get_mut(turn_id) {
                entry.profile_id = profile_id.to_string();
                entry.state = LiveTurnPhase::Queued;
                entry.acquire_ms = None;
                entry.model_select_ms = None;
                entry.seq = self.live_turn_seq.fetch_add(1, Ordering::Relaxed);
            }
        }
        let _ = self.live_turn_tx.send(LiveTurnEvent::Updated {
            turn_id: turn_id.to_string(),
            state: LiveTurnPhase::Queued,
        });
    }

    fn update_live_turn_acquire_ms(&self, turn_id: &str, acquire_ms: u64) {
        if let Ok(mut map) = self.live_turns.lock() {
            if let Some(entry) = map.get_mut(turn_id) {
                entry.acquire_ms = Some(acquire_ms);
            }
        }
    }

    pub fn cancel_turn(&self, turn_id: &str) -> bool {
        let sender = self
            .active_turns
            .lock()
            .ok()
            .and_then(|m| m.get(turn_id).cloned());
        if let Some(tx) = sender {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    pub fn cancel_all_turns(&self) -> usize {
        let senders: Vec<watch::Sender<bool>> = self
            .active_turns
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        let count = senders.len();
        for tx in senders {
            let _ = tx.send(true);
        }
        count
    }

    /// Quét danh sách model thật từ giao diện của `provider` và lưu vào `ModelCatalogStore`.
    /// - Khi `profile_id` là `Some`: quét đúng 1 profile đó và cập nhật phần dữ liệu của profile đó.
    /// - Khi `profile_id` là `None`: quét toàn bộ profile khả dụng rồi hợp nhất (union) theo provider.
    pub async fn refresh_models(
        &self,
        provider: ProviderId,
        profile_id: Option<&str>,
    ) -> Result<Vec<DiscoveredModel>, HubError> {
        self.refresh_models_detailed(provider, profile_id)
            .await
            .map(|(models, _)| models)
    }

    /// Quét danh sách model và trả kèm báo cáo chi tiết từng tài khoản (kể cả cảnh báo Thinking / so sánh chéo).
    pub async fn refresh_models_detailed(
        &self,
        provider: ProviderId,
        profile_id: Option<&str>,
    ) -> Result<(Vec<DiscoveredModel>, ModelsRefreshReport), HubError> {
        let total_start = Instant::now();
        let discovery = self
            .model_providers
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned())
            .ok_or_else(|| {
                HubError::InvalidRequest(format!(
                    "Provider '{provider}' chưa hỗ trợ refresh models"
                ))
            })?;

        if let Some(pid) = profile_id.map(str::trim).filter(|s| !s.is_empty()) {
            let prof_start = Instant::now();
            let selected_profile = self.pick_profile(provider, "auto", Some(pid), None)?;
            let surface = self
                .host
                .acquire_surface(SurfaceAcquireRequest {
                    provider,
                    profile_id: selected_profile.clone(),
                    conversation_key: None,
                    existing_conversation_id: None,
                    mode: self.window_mode(),
                })
                .await?;
            let res = discovery.discover_models(&surface).await;
            let _ = self.host.release_surface(&surface.surface_id, false).await;
            let store = hub_browser_host::ProfileStore::new(self.telemetry.hub_home());
            let now_ms = unix_now_ms();
            let discovered = match res {
                Ok(models) => {
                    let _ = store.set_auth_status(
                        provider,
                        &selected_profile,
                        hub_browser_host::ProfileAuthStatus::SignedIn,
                    );
                    let _ = store.touch_last_used(provider, &selected_profile);
                    let _ = self
                        .limits
                        .clear_auth_signed_out(provider, &selected_profile, now_ms);
                    models
                }
                Err(err) => {
                    if matches!(err, HubError::AuthRequired { .. }) {
                        let _ = self.limits.record_auth_signed_out(
                            provider,
                            &selected_profile,
                            &preview_text(&err.to_string(), 240),
                            now_ms,
                        );
                        let _ = store.set_auth_status(
                            provider,
                            &selected_profile,
                            hub_browser_host::ProfileAuthStatus::SignedOut,
                        );
                    }
                    return Err(err);
                }
            };
            self.catalog.replace_provider_models_by_profiles(
                provider,
                &[(selected_profile.clone(), discovered.clone())],
                false,
            )?;
            let warnings = evaluate_profile_scan_warnings(provider, &discovered);
            let status = if warnings.is_empty() { "ok" } else { "warning" }.to_string();
            let report = ModelsRefreshReport {
                provider,
                scanned_at_ms: now_ms,
                duration_ms: total_start.elapsed().as_millis() as u64,
                profiles: vec![ProfileModelScanReport {
                    profile_id: selected_profile,
                    status,
                    duration_ms: prof_start.elapsed().as_millis() as u64,
                    models: discovered.clone(),
                    error: None,
                    warnings,
                }],
            };
            return Ok((discovered, report));
        }

        // Quét toàn bộ profile khả dụng (chưa tắt, chưa SignedOut) của provider.
        let store = hub_browser_host::ProfileStore::new(self.telemetry.hub_home());
        let candidates: Vec<String> = store
            .list_profiles(Some(provider))
            .unwrap_or_default()
            .into_iter()
            .filter(|p| {
                !p.disabled && p.auth_status != hub_browser_host::ProfileAuthStatus::SignedOut
            })
            .map(|p| p.id)
            .collect();
        let target_ids = if candidates.is_empty() {
            vec![self.pick_profile(provider, "auto", None, None)?]
        } else {
            candidates
        };

        let mut per_profile: Vec<(String, Vec<DiscoveredModel>)> = Vec::new();
        let mut profile_reports: Vec<ProfileModelScanReport> = Vec::new();
        let mut last_err: Option<HubError> = None;
        for pid in target_ids {
            let prof_start = Instant::now();
            let surface = match self
                .host
                .acquire_surface(SurfaceAcquireRequest {
                    provider,
                    profile_id: pid.clone(),
                    conversation_key: None,
                    existing_conversation_id: None,
                    mode: self.window_mode(),
                })
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    profile_reports.push(ProfileModelScanReport {
                        profile_id: pid,
                        status: "error".to_string(),
                        duration_ms: prof_start.elapsed().as_millis() as u64,
                        models: Vec::new(),
                        error: Some(err.to_string()),
                        warnings: Vec::new(),
                    });
                    last_err = Some(err);
                    continue;
                }
            };
            let res = discovery.discover_models(&surface).await;
            let _ = self.host.release_surface(&surface.surface_id, false).await;
            match res {
                Ok(models) => {
                    let _ = store.set_auth_status(
                        provider,
                        &pid,
                        hub_browser_host::ProfileAuthStatus::SignedIn,
                    );
                    let _ = store.touch_last_used(provider, &pid);
                    let _ = self
                        .limits
                        .clear_auth_signed_out(provider, &pid, unix_now_ms());
                    let warnings = evaluate_profile_scan_warnings(provider, &models);
                    let status = if warnings.is_empty() { "ok" } else { "warning" }.to_string();
                    profile_reports.push(ProfileModelScanReport {
                        profile_id: pid.clone(),
                        status,
                        duration_ms: prof_start.elapsed().as_millis() as u64,
                        models: models.clone(),
                        error: None,
                        warnings,
                    });
                    per_profile.push((pid, models));
                }
                Err(err) => {
                    if matches!(err, HubError::AuthRequired { .. }) {
                        let _ = self.limits.record_auth_signed_out(
                            provider,
                            &pid,
                            &preview_text(&err.to_string(), 240),
                            unix_now_ms(),
                        );
                        let _ = store.set_auth_status(
                            provider,
                            &pid,
                            hub_browser_host::ProfileAuthStatus::SignedOut,
                        );
                    }
                    tracing::warn!(%provider, profile_id = %pid, %err, "Bỏ qua profile lỗi khi quét models");
                    profile_reports.push(ProfileModelScanReport {
                        profile_id: pid,
                        status: "error".to_string(),
                        duration_ms: prof_start.elapsed().as_millis() as u64,
                        models: Vec::new(),
                        error: Some(err.to_string()),
                        warnings: Vec::new(),
                    });
                    last_err = Some(err);
                }
            }
        }

        if per_profile.is_empty() {
            return Err(last_err.unwrap_or_else(|| {
                HubError::Upstream(format!(
                    "Không quét được model nào cho provider '{provider}'"
                ))
            }));
        }

        annotate_cross_profile_scan_warnings(&mut profile_reports);

        let all_entries =
            self.catalog
                .replace_provider_models_by_profiles(provider, &per_profile, true)?;
        let merged = all_entries
            .into_iter()
            .filter(|e| e.provider == provider)
            .map(|e| DiscoveredModel {
                provider: e.provider,
                slug: e.slug,
                remote_model_id: e.remote_model_id,
                display_name: e.display_name,
                supports_reasoning: e.supports_reasoning,
                supported_reasoning_levels: e.supported_reasoning_levels,
                priority: e.priority,
            })
            .collect();
        let report = ModelsRefreshReport {
            provider,
            scanned_at_ms: unix_now_ms(),
            duration_ms: total_start.elapsed().as_millis() as u64,
            profiles: profile_reports,
        };
        Ok((merged, report))
    }

    /// Kiểm tra hạn mức thực tế từ giao diện của `provider` (tôn trọng cache 15 phút / backoff 30 phút nếu `!force`).
    pub async fn refresh_limits(
        &self,
        provider: ProviderId,
        profile_id: Option<&str>,
    ) -> Result<ProfileUsageSnapshot, HubError> {
        self.refresh_limits_with_options(provider, profile_id, false)
            .await
    }

    /// Kiểm tra hạn mức với tùy chọn `force = true` để bỏ qua cache cooldown 15/30 phút.
    pub async fn refresh_limits_with_options(
        &self,
        provider: ProviderId,
        profile_id: Option<&str>,
        force: bool,
    ) -> Result<ProfileUsageSnapshot, HubError> {
        let checker = self
            .limit_providers
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned())
            .ok_or_else(|| {
                HubError::InvalidRequest(format!("Provider '{provider}' chưa hỗ trợ check limits"))
            })?;

        let selected_profile = self.pick_profile(provider, "auto", profile_id, None)?;
        let now_ms = unix_now_ms();
        if !force {
            if let Ok(Some(rec)) = self.limits.get_record(provider, &selected_profile) {
                let cooldown_ms = if rec.status == LimitStatus::Blocked
                    || hub_browser_host::is_unusual_traffic_summary(&rec.summary)
                {
                    UNUSUAL_TRAFFIC_BACKOFF_MS
                } else {
                    DEFAULT_LIMITS_REFRESH_COOLDOWN_MS
                };
                if rec.status != LimitStatus::SignedOut
                    && rec.checked_at_ms > 0
                    && now_ms.saturating_sub(rec.checked_at_ms) < cooldown_ms
                {
                    let summary = if rec.summary.ends_with("(cached)") {
                        rec.summary
                    } else {
                        format!("{} (cached)", rec.summary)
                    };
                    return Ok(ProfileUsageSnapshot {
                        provider,
                        profile_id: selected_profile,
                        plan_name: rec.plan_name,
                        exhausted: rec.status == LimitStatus::Exhausted,
                        reset_at: rec.reset_at_ms.map(|ts| ts.to_string()),
                        summary,
                        reset_at_ms: rec.reset_at_ms,
                        buckets: rec.buckets,
                        source_url: rec.source_url,
                        source_kind: rec.source_kind,
                        scope_note: rec.scope_note,
                        provider_updated_text: rec.provider_updated_text,
                        last_error: rec.last_error,
                    });
                }
            }
        }

        let surface = self
            .host
            .acquire_surface(SurfaceAcquireRequest {
                provider,
                profile_id: selected_profile.clone(),
                conversation_key: None,
                existing_conversation_id: None,
                mode: self.window_mode(),
            })
            .await?;

        let res = checker.check_usage_limit(&surface).await;
        let _ = self.host.release_surface(&surface.surface_id, false).await;
        let snap = match res {
            Ok(s) => s,
            Err(err) => {
                let msg = err.to_string();
                if matches!(err, HubError::SafeguardBlocked { .. })
                    || hub_browser_host::is_unusual_traffic_summary(&msg)
                {
                    let _ = self.limits.record_blocked(
                        provider,
                        &selected_profile,
                        &preview_text(&msg, 240),
                    );
                } else if matches!(err, HubError::AuthRequired { .. }) {
                    let _ = self.limits.record_auth_signed_out(
                        provider,
                        &selected_profile,
                        &preview_text(&msg, 240),
                        unix_now_ms(),
                    );
                    let store = hub_browser_host::ProfileStore::new(self.telemetry.hub_home());
                    let _ = store.set_auth_status(
                        provider,
                        &selected_profile,
                        hub_browser_host::ProfileAuthStatus::SignedOut,
                    );
                }
                return Err(err);
            }
        };

        let checked_at = unix_now_ms();
        let reset_at_ms = snap
            .reset_at_ms
            .or_else(|| {
                snap.reset_at
                    .as_deref()
                    .and_then(|s| hub_browser_host::parse_quota_reset_at_ms(s, checked_at))
            })
            .or_else(|| hub_browser_host::parse_quota_reset_at_ms(&snap.summary, checked_at));
        let new_status = hub_browser_host::classify_limit_status_with_buckets(
            snap.exhausted,
            &snap.summary,
            &snap.buckets,
        );
        let has_exhausted_bucket = snap
            .buckets
            .iter()
            .any(|b| b.percent_used.is_some_and(|p| p >= 100) || b.severity == "exhausted");
        let mut prev_cooldowns: std::collections::BTreeMap<String, u64> =
            if force && new_status == LimitStatus::Ok && !has_exhausted_bucket {
                std::collections::BTreeMap::new()
            } else {
                self.limits
                    .get_record(provider, &selected_profile)
                    .ok()
                    .flatten()
                    .map(|r| {
                        r.model_cooldowns
                            .into_iter()
                            .filter(|(_, until)| *until > checked_at)
                            .collect()
                    })
                    .unwrap_or_default()
            };
        let mut buckets = snap.buckets.clone();
        let effective_reset_at_ms = if new_status == LimitStatus::Exhausted || has_exhausted_bucket
        {
            let until_ms = reset_at_ms
                .filter(|&ts| ts > checked_at)
                .unwrap_or(checked_at.saturating_add(hub_browser_host::DEFAULT_QUOTA_COOLDOWN_MS));
            prev_cooldowns.insert("*".to_string(), until_ms);
            for bucket in &mut buckets {
                if (bucket.severity == "exhausted" || bucket.percent_used.is_some_and(|p| p >= 100))
                    && bucket.reset_at_ms.is_none()
                {
                    bucket.reset_at_ms = Some(until_ms);
                }
            }
            Some(until_ms)
        } else {
            reset_at_ms
        };

        let record = ProfileLimitRecord {
            provider,
            profile_id: selected_profile,
            status: new_status,
            plan_name: snap.plan_name.clone(),
            reset_at_ms: effective_reset_at_ms,
            summary: snap.summary.clone(),
            checked_at_ms: checked_at,
            model_cooldowns: prev_cooldowns,
            buckets,
            source_url: snap.source_url.clone(),
            source_kind: snap.source_kind.clone(),
            scope_note: snap.scope_note.clone(),
            provider_updated_text: snap.provider_updated_text.clone(),
            last_error: snap.last_error.clone(),
        };
        self.limits.upsert_record(record)?;
        Ok(snap)
    }

    /// Kiểm tra hạn mức theo lô: 1 profile, 1 provider (mọi profile khả dụng), hoặc toàn bộ provider hỗ trợ.
    pub async fn refresh_limits_batch(
        &self,
        provider: Option<ProviderId>,
        profile_id: Option<&str>,
        force: bool,
    ) -> Result<Vec<ProfileUsageSnapshot>, HubError> {
        let clean_pid = profile_id.map(str::trim).filter(|s| !s.is_empty());
        if let (Some(prov), Some(pid)) = (provider, clean_pid) {
            return Ok(vec![
                self.refresh_limits_with_options(prov, Some(pid), force)
                    .await?,
            ]);
        }

        let target_providers: Vec<ProviderId> = if let Some(prov) = provider {
            vec![prov]
        } else {
            self.limit_providers
                .lock()
                .map(|m| m.keys().copied().collect())
                .unwrap_or_default()
        };

        let store = hub_browser_host::ProfileStore::new(self.telemetry.hub_home());
        let mut results = Vec::new();
        for prov in target_providers {
            let profiles: Vec<String> = store
                .list_profiles(Some(prov))
                .unwrap_or_default()
                .into_iter()
                .filter(|p| {
                    !p.disabled && p.auth_status != hub_browser_host::ProfileAuthStatus::SignedOut
                })
                .map(|p| p.id)
                .collect();
            for pid in profiles {
                match self
                    .refresh_limits_with_options(prov, Some(&pid), force)
                    .await
                {
                    Ok(snap) => results.push(snap),
                    Err(err) => {
                        tracing::warn!(%prov, profile_id = %pid, %err, "Lỗi kiểm tra hạn mức profile trong batch");
                        if !matches!(
                            err,
                            HubError::SafeguardBlocked { .. } | HubError::AuthRequired { .. }
                        ) {
                            let now_ms = unix_now_ms();
                            let prev = self.limits.get_record(prov, &pid).ok().flatten();
                            let _ = self.limits.upsert_record(ProfileLimitRecord {
                                provider: prov,
                                profile_id: pid.clone(),
                                status: LimitStatus::Error,
                                plan_name: prev.as_ref().and_then(|r| r.plan_name.clone()),
                                reset_at_ms: prev.as_ref().and_then(|r| r.reset_at_ms),
                                summary: preview_text(&err.to_string(), 240),
                                checked_at_ms: now_ms,
                                model_cooldowns: prev
                                    .as_ref()
                                    .map(|r| r.model_cooldowns.clone())
                                    .unwrap_or_default(),
                                buckets: prev
                                    .as_ref()
                                    .map(|r| r.buckets.clone())
                                    .unwrap_or_default(),
                                source_url: prev.as_ref().and_then(|r| r.source_url.clone()),
                                source_kind: prev.as_ref().and_then(|r| r.source_kind.clone()),
                                scope_note: prev.as_ref().and_then(|r| r.scope_note.clone()),
                                provider_updated_text: prev
                                    .as_ref()
                                    .and_then(|r| r.provider_updated_text.clone()),
                                last_error: Some(preview_text(&err.to_string(), 240)),
                            });
                        }
                    }
                }
            }
        }
        Ok(results)
    }

    /// Hợp nhất danh sách profile từ `ProfileStore` + `LimitStore` + `ProfileQuotaCycleStore`.
    pub fn list_limits_snapshot(&self) -> Result<Vec<EnrichedProfileLimit>, HubError> {
        let now_ms = unix_now_ms();
        let store = hub_browser_host::ProfileStore::new(self.telemetry.hub_home());
        let profiles = store.list_profiles(None).unwrap_or_default();
        let records = self.limits.list_all()?;
        let supported_providers: std::collections::HashSet<ProviderId> = self
            .limit_providers
            .lock()
            .map(|m| m.keys().copied().collect())
            .unwrap_or_default();
        let all_cycles = self
            .failover
            .quota_cycles()
            .and_then(|c| c.list().ok())
            .unwrap_or_default();

        let mut rec_map: std::collections::BTreeMap<(String, String), ProfileLimitRecord> =
            std::collections::BTreeMap::new();
        for r in records {
            rec_map.insert(
                (
                    r.provider.as_slug().to_string(),
                    r.profile_id.to_ascii_lowercase(),
                ),
                r,
            );
        }

        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for p in profiles {
            if p.disabled {
                continue;
            }
            let key = (p.provider.as_slug().to_string(), p.id.to_ascii_lowercase());
            seen.insert(key.clone());
            let rec = rec_map.remove(&key);
            let is_supported = supported_providers.contains(&p.provider);
            let authenticated = p.auth_status != hub_browser_host::ProfileAuthStatus::SignedOut;
            let cycle_usage: Vec<hub_browser_host::QuotaCycleRecord> = all_cycles
                .iter()
                .filter(|c| c.provider == p.provider && c.profile_id.eq_ignore_ascii_case(&p.id))
                .cloned()
                .collect();
            let profile_name = if p.display_name.trim().is_empty() {
                p.id.clone()
            } else {
                p.display_name.clone()
            };

            out.push(build_enriched_limit(
                p.provider,
                p.id,
                profile_name,
                authenticated,
                is_supported,
                rec,
                cycle_usage,
                now_ms,
            ));
        }

        // Bổ sung các bản ghi mồ côi trong limits-state.json (ví dụ trong unit test không tạo ProfileStore).
        for (_, r) in rec_map {
            let is_supported = supported_providers.contains(&r.provider);
            let cycle_usage: Vec<hub_browser_host::QuotaCycleRecord> = all_cycles
                .iter()
                .filter(|c| {
                    c.provider == r.provider && c.profile_id.eq_ignore_ascii_case(&r.profile_id)
                })
                .cloned()
                .collect();
            let pid = r.profile_id.clone();
            out.push(build_enriched_limit(
                r.provider,
                pid.clone(),
                pid,
                r.status != LimitStatus::SignedOut,
                is_supported,
                Some(r),
                cycle_usage,
                now_ms,
            ));
        }

        Ok(out)
    }

    /// Thực thi một turn đầy đủ kèm Failover, Adaptive Re-Anchor, Protocol Retry & Telemetry.
    pub async fn execute_turn(
        &self,
        req: TurnExecutionRequest,
        status_tx: Option<mpsc::Sender<TurnStatusEvent>>,
    ) -> Result<TurnOutcome, HubError> {
        self.execute_turn_with_options(req, TurnExecutionOptions::default(), status_tx)
            .await
    }

    /// Thực thi một turn tạm thời (ép Temporary/Incognito Web Chat và ưu tiên profile rảnh).
    pub async fn execute_ephemeral_turn(
        &self,
        req: TurnExecutionRequest,
        status_tx: Option<mpsc::Sender<TurnStatusEvent>>,
    ) -> Result<TurnOutcome, HubError> {
        self.execute_turn_with_options(
            req,
            TurnExecutionOptions {
                force_ephemeral: true,
                prefer_idle_profile: true,
                allowed_skills: None,
            },
            status_tx,
        )
        .await
    }

    /// Kiểm tra nhanh xem mọi profile khả dụng cho `model_id` có đang bận chạy lượt khác hay không.
    pub fn is_model_profile_busy(&self, model_id: &str) -> bool {
        let (provider, model_slug) = ProviderId::from_model_identifier(model_id);
        let preferred_profiles = self
            .catalog
            .get_model(&format!("{}/{}", provider.as_slug(), model_slug))
            .ok()
            .flatten()
            .and_then(|e| e.reasoning_override)
            .and_then(|eff| {
                self.catalog
                    .preferred_profiles_for_model(provider, &model_slug, Some(&eff))
            });
        let Ok(res) = self.failover.resolve_initial_profile_preferring_idle(
            provider,
            &model_slug,
            None,
            None,
            preferred_profiles.as_ref(),
            unix_now_ms(),
        ) else {
            return false;
        };
        let Some(pid) = res.profile_id else {
            return false;
        };
        let sem = self.profile_semaphore(provider, &pid);
        sem.available_permits() == 0
    }

    /// Thực thi một turn với tùy chọn điều phối mở rộng (`force_ephemeral`, `prefer_idle_profile`).
    pub async fn execute_turn_with_options(
        &self,
        req: TurnExecutionRequest,
        exec_opts: TurnExecutionOptions,
        status_tx: Option<mpsc::Sender<TurnStatusEvent>>,
    ) -> Result<TurnOutcome, HubError> {
        if self.is_draining() {
            let (provider, model_slug) = ProviderId::from_model_identifier(&req.normalized.model);
            let err = HubError::Upstream(
                "Gateway đang ở chế độ drain, tạm ngừng nhận turn mới".to_string(),
            );
            self.record_failure(
                &req.turn_id,
                provider,
                req.explicit_profile_id.as_deref().unwrap_or("none"),
                &model_slug,
                0,
                &err,
                req.normalized.thread_id.as_deref(),
                None,
                None,
                Some("gateway_draining"),
                &[],
            );
            return Err(err);
        }

        let turn_start = Instant::now();
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        {
            let mut map = self
                .active_turns
                .lock()
                .map_err(|_| HubError::Internal("Mutex active_turns bị poison".into()))?;
            map.insert(req.turn_id.clone(), cancel_tx);
        }
        let _turn_guard = ActiveTurnGuard {
            turn_id: req.turn_id.clone(),
            turns: Arc::clone(&self.active_turns),
            live_turns: Arc::clone(&self.live_turns),
            live_turn_tx: self.live_turn_tx.clone(),
        };

        let (provider, model_slug) = ProviderId::from_model_identifier(&req.normalized.model);
        if !req.raw_passthrough && self.config.local_thread_title_synthesis {
            if let Some(title) = synthesize_local_thread_title(&req.normalized) {
                let in_tok = req
                    .normalized
                    .latest_user_instruction
                    .as_deref()
                    .map(count_tokens)
                    .unwrap_or(0);
                let out_tok = count_tokens(&title);
                let usage = TokenUsageEstimate {
                    input_tokens: in_tok,
                    output_tokens: out_tok,
                    total_tokens: in_tok + out_tok,
                };
                return Ok(TurnOutcome::FinalAnswer {
                    turn_id: req.turn_id,
                    model: req.normalized.model,
                    provider,
                    profile_id: "local".to_string(),
                    conversation_id: req.normalized.thread_id,
                    content: title,
                    extraction_source: "local-thread-title".to_string(),
                    usage,
                    breakdown: PerformanceMetricsBreakdown::default(),
                });
            }
        }
        if !self.catalog.is_provider_enabled(provider)? {
            let err = HubError::InvalidRequest(format!(
                "Provider '{provider}' đang bị tắt trong cấu hình models."
            ));
            self.record_failure(
                &req.turn_id,
                provider,
                req.explicit_profile_id.as_deref().unwrap_or("none"),
                &model_slug,
                turn_start.elapsed().as_millis() as u64,
                &err,
                req.normalized.thread_id.as_deref(),
                None,
                None,
                Some("provider_disabled"),
                &[],
            );
            return Err(err);
        }

        let adapter = match self
            .text_providers
            .lock()
            .ok()
            .and_then(|m| m.get(&provider).cloned())
        {
            Some(a) => a,
            None => {
                let err = HubError::InvalidRequest(format!(
                    "Provider '{provider}' chưa được đăng ký adapter trong phiên hiện tại."
                ));
                self.record_failure(
                    &req.turn_id,
                    provider,
                    req.explicit_profile_id.as_deref().unwrap_or("none"),
                    &model_slug,
                    turn_start.elapsed().as_millis() as u64,
                    &err,
                    req.normalized.thread_id.as_deref(),
                    None,
                    None,
                    Some("adapter_missing"),
                    &[],
                );
                return Err(err);
            }
        };

        let catalog_entry =
            self.catalog
                .get_model(&format!("{}/{}", provider.as_slug(), model_slug))?;
        let effective_effort = req
            .reasoning_effort
            .clone()
            .or_else(|| catalog_entry.and_then(|e| e.reasoning_override));

        let conv_key = req.normalized.thread_id.clone().filter(|s| {
            let t = s.trim();
            !t.is_empty() && t != "default"
        });
        let raw_prev_conv = conv_key.as_deref().and_then(|k| self.conversations.get(k));
        let persisted_provider = conv_key
            .as_deref()
            .and_then(|k| self.thread_providers.get(k));
        let previous_provider = raw_prev_conv
            .as_ref()
            .map(|c| c.provider)
            .or(persisted_provider);
        let switched_from_provider = previous_provider.filter(|prev| *prev != provider);
        let fresh_per_turn = self.fresh_conversation_per_turn();
        // Chỉ giữ `prev_conv` nếu vẫn cùng provider và không bật fresh conversation mỗi lượt.
        let prev_conv = if fresh_per_turn {
            None
        } else {
            raw_prev_conv.filter(|c| c.provider == provider)
        };
        let persisted_profile = if prev_conv.is_none() {
            conv_key
                .as_deref()
                .and_then(|k| self.thread_profiles.get(k))
                .filter(|b| b.provider == provider)
                .map(|b| b.profile_id)
        } else {
            None
        };
        let sticky_profile = prev_conv
            .as_ref()
            .map(|c| c.profile_id.as_str())
            .or(persisted_profile.as_deref());

        let preferred_profiles = self.catalog.preferred_profiles_for_model(
            provider,
            &model_slug,
            effective_effort.as_deref(),
        );
        let mut profile_id = match if exec_opts.prefer_idle_profile {
            self.pick_profile_for_model_preferring_idle(
                provider,
                &model_slug,
                req.explicit_profile_id.as_deref(),
                sticky_profile,
                preferred_profiles.as_ref(),
            )
        } else {
            self.pick_profile_for_model(
                provider,
                &model_slug,
                req.explicit_profile_id.as_deref(),
                sticky_profile,
                preferred_profiles.as_ref(),
            )
        } {
            Ok(pid) => pid,
            Err(err) => {
                self.record_failure(
                    &req.turn_id,
                    provider,
                    req.explicit_profile_id.as_deref().unwrap_or("none"),
                    &model_slug,
                    turn_start.elapsed().as_millis() as u64,
                    &err,
                    conv_key.as_deref(),
                    None,
                    None,
                    Some("no_profile_available"),
                    &[],
                );
                return Err(err);
            }
        };
        self.register_live_turn(
            &req.turn_id,
            provider,
            &profile_id,
            &model_slug,
            req.client_type,
            turn_start,
        );

        let mut excluded_profiles = HashSet::new();
        let max_hops = self.config.max_failover_hops.max(1);
        let mut bridge_refusal_failovers_used = 0u8;
        let mut trace_attempts: Vec<TurnTraceAttempt> = Vec::new();
        let mut prompt_preview_for_trace: Option<String> = None;

        let is_assistant = matches!(req.client_type, TurnClientType::Assistant);
        // Chỉ coi là ephemeral stateless (không commit snapshot/delta) khi KHÔNG có `conv_key` (vd Side Question).
        // Các phiên có `conv_key` + `force_ephemeral: true` (vd `ask_agent` theo phiên cha) vẫn ép Temporary trên Web AI
        // nhưng tái sử dụng tab Temporary và gửi delta gọn ở Turn 2+.
        let is_assistant_ephemeral = is_assistant
            && conv_key.is_none()
            && (exec_opts.force_ephemeral || req.normalized.structured_json_output);

        for hop in 0..max_hops {
            let _in_flight_guard =
                self.failover
                    .acquire_in_flight(provider, &profile_id, &model_slug);
            let assistant_session_key = is_assistant.then(|| {
                let scope = if is_assistant_ephemeral {
                    format!(
                        "assistant:ephemeral:{}:{}:{}",
                        provider.as_slug(),
                        profile_id,
                        req.turn_id
                    )
                } else {
                    format!(
                        "assistant:{}:{}:{}",
                        provider.as_slug(),
                        profile_id,
                        conv_key.as_deref().unwrap_or(&req.turn_id)
                    )
                };
                sha256_hex_full(&scope)
            });
            let sem = self.profile_semaphore(provider, &profile_id);
            let heartbeat_ms_wait = self.config.heartbeat_interval_ms.max(200);
            let mut wait_hb = tokio::time::interval(Duration::from_millis(heartbeat_ms_wait));
            wait_hb.tick().await;
            let _profile_permit = loop {
                tokio::select! {
                    permit_res = sem.clone().acquire_owned() => {
                        match permit_res {
                            Ok(permit) => break permit,
                            Err(_) => return Err(HubError::Internal("Semaphore profile đã bị đóng".into())),
                        }
                    }
                    _ = wait_hb.tick() => {
                        if let Some(tx) = &status_tx {
                            let _ = tx.send(TurnStatusEvent::Heartbeat {
                                elapsed_ms: turn_start.elapsed().as_millis() as u64,
                            }).await;
                        }
                    }
                    changed = cancel_rx.changed() => {
                        if changed.is_ok() && *cancel_rx.borrow() {
                            return Err(HubError::Upstream("Lượt chạy đã bị hủy khi đang xếp hàng profile".into()));
                        }
                    }
                }
            };

            let _inflight = self
                .failover
                .acquire_in_flight(provider, &profile_id, &model_slug);
            self.update_live_turn_phase(&req.turn_id, LiveTurnPhase::Acquiring);

            if let Some(tx) = &status_tx {
                let _ = tx
                    .send(TurnStatusEvent::Started {
                        turn_id: req.turn_id.clone(),
                        provider,
                        profile_id: profile_id.clone(),
                    })
                    .await;
            }

            let effective_use_saved_chats = (!exec_opts.force_ephemeral && self.use_saved_chats())
                || !hub_core::provider_supports_ephemeral_web_chat(provider);
            let raw_existing_conv_id = prev_conv
                .as_ref()
                .filter(|c| c.provider == provider && c.profile_id == profile_id)
                .and_then(|c| c.remote_conversation_id.clone());
            let mode_switched_new_chat = raw_existing_conv_id.as_deref().is_some_and(|cid| {
                let is_eph = hub_core::is_ephemeral_conversation_id(cid);
                (effective_use_saved_chats && is_eph) || (!effective_use_saved_chats && !is_eph)
            });
            if mode_switched_new_chat {
                self.clear_conv_and_assistant_session(
                    conv_key.as_deref(),
                    assistant_session_key.as_deref(),
                );
            }
            let existing_conv_id = if mode_switched_new_chat {
                None
            } else {
                raw_existing_conv_id
            };

            let mut surface = match self
                .host
                .acquire_surface(SurfaceAcquireRequest {
                    provider,
                    profile_id: profile_id.clone(),
                    conversation_key: conv_key.clone(),
                    existing_conversation_id: existing_conv_id.clone(),
                    mode: self.window_mode(),
                })
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    let can_failover_acquire = req.explicit_profile_id.is_none()
                        && hop + 1 < max_hops
                        && !*cancel_rx.borrow()
                        && !matches!(
                            err,
                            HubError::BrowserNotFound { .. } | HubError::InvalidRequest(_)
                        );
                    if can_failover_acquire {
                        let now_ms = unix_now_ms();
                        self.failover.record_soft_cooldown(
                            provider,
                            &profile_id,
                            SOFT_COOLDOWN_ON_ERROR_MS,
                            now_ms,
                        );
                        excluded_profiles.insert(profile_id.clone());
                        if let Some(next_id) = self.failover.pick_alternate_profile_for_model(
                            provider,
                            &profile_id,
                            &model_slug,
                            preferred_profiles.as_ref(),
                            &excluded_profiles,
                            now_ms,
                        )? {
                            trace_attempts.push(TurnTraceAttempt {
                                attempt: trace_attempts.len().saturating_add(1) as u8,
                                profile_id: profile_id.clone(),
                                outcome: "failover_acquire_error".into(),
                                error_code: None,
                                extraction_source: None,
                                message: Some(preview_text(&err.to_string(), 400)),
                                elapsed_ms: turn_start.elapsed().as_millis() as u64,
                            });
                            tracing::warn!(
                                provider = %provider,
                                from = %profile_id,
                                to = %next_id,
                                error = %err,
                                "Lỗi acquire_surface; tự chuyển sang profile dự phòng"
                            );
                            self.clear_conv_and_assistant_session(
                                conv_key.as_deref(),
                                assistant_session_key.as_deref(),
                            );
                            if let Some(tx) = &status_tx {
                                let _ = tx
                                    .send(TurnStatusEvent::ProfileFailover {
                                        from: profile_id.clone(),
                                        to: next_id.clone(),
                                        reason: "acquire_surface_error".into(),
                                    })
                                    .await;
                            }
                            profile_id = next_id;
                            self.update_live_turn_profile(&req.turn_id, &profile_id);
                            continue;
                        }
                    }
                    let fail_reason = if hop > 0 {
                        Some("profile_failover")
                    } else if switched_from_provider.is_some() {
                        Some("switched_provider")
                    } else if mode_switched_new_chat {
                        Some("mode_switched")
                    } else if fresh_per_turn {
                        Some("fresh_per_turn")
                    } else {
                        None
                    };
                    self.record_failure(
                        &req.turn_id,
                        provider,
                        &profile_id,
                        &model_slug,
                        turn_start.elapsed().as_millis() as u64,
                        &err,
                        conv_key.as_deref(),
                        existing_conv_id.as_deref(),
                        None,
                        fail_reason,
                        &trace_attempts,
                    );
                    return Err(err);
                }
            };
            self.update_live_turn_acquire_ms(&req.turn_id, surface.acquire_ms);
            self.update_live_turn_phase(&req.turn_id, LiveTurnPhase::Navigating);
            let mut surface_guard =
                SurfaceReleaseGuard::new(Arc::clone(&self.host), surface.surface_id.clone());

            let include_refresh = prev_conv.as_ref().is_some_and(|c| {
                should_inject_bridge_refresh(
                    c.turns_since_refresh,
                    c.tokens_since_refresh,
                    c.last_turn_had_protocol_warning,
                )
            });

            let has_tool_executor = !is_assistant || !req.normalized.tools.is_empty();
            let image_docs = if !req.normalized.images.is_empty() {
                crate::prompt_context::decode_input_images_to_documents(&req.normalized.images)
            } else {
                Vec::new()
            };
            let has_tool_results = !req.normalized.trailing_tool_results.is_empty();
            let assistant_max_chars = if has_tool_results {
                DEFAULT_ASSISTANT_MAX_TOOL_TURN_PROMPT_CHARS
            } else {
                DEFAULT_ASSISTANT_MAX_PROMPT_CHARS
            };
            let mut assistant_avail_skills_digest = String::new();
            let mut assistant_sel_skills_digest = String::new();
            let mut assistant_has_tool_errors = false;
            let mut recovered_from_lost_conversation = false;
            let mut forced_new_chat = hop > 0
                || switched_from_provider.is_some()
                || fresh_per_turn
                || mode_switched_new_chat;
            if forced_new_chat {
                if let Some(sk) = assistant_session_key.as_deref() {
                    self.assistant_sessions.reset(sk);
                }
            }
            let supports_docs = adapter.supports_document_attachments();
            let hub_home = self.telemetry.hub_home();
            let compile_turn_prompt =
                |eff_existing_conv_id: Option<&str>,
                 force_new_chat: bool,
                 recovered: bool,
                 avail_digest_out: &mut String,
                 sel_digest_out: &mut String,
                 has_tool_errors_out: &mut bool| {
                    let eff_is_new_assistant = is_assistant
                        && (force_new_chat
                            || is_assistant_ephemeral
                            || (eff_existing_conv_id.is_none()
                                && assistant_session_key
                                    .as_deref()
                                    .is_none_or(|k| !self.assistant_sessions.has_snapshot(k))));
                    let is_recovery_handoff = (force_new_chat
                        || recovered
                        || (eff_existing_conv_id.is_none()
                            && !req.normalized.prior_history.is_empty()))
                        && switched_from_provider.is_none();
                    let (p, mut d, fb) = if req.raw_passthrough {
                        let raw_text = req
                            .normalized
                            .latest_user_instruction
                            .clone()
                            .unwrap_or_default();
                        (raw_text, Vec::new(), None)
                    } else if is_assistant {
                        let assistant_skills_enabled =
                            crate::prompt_context::is_assistant_skills_enabled(hub_home);
                        let (avail_skills, sel_skills_text, avail_digest, sel_digest) =
                            if assistant_skills_enabled && !req.normalized.structured_json_output {
                                crate::prompt_context::load_assistant_skills_context_for_project_filtered(
                                    hub_home,
                                    req.project_root.as_deref(),
                                    req.normalized.latest_user_instruction.as_deref(),
                                    assistant_max_chars,
                                    exec_opts.allowed_skills.as_deref(),
                                )
                            } else {
                                (Vec::new(), None, String::new(), String::new())
                            };
                        *avail_digest_out = avail_digest;
                        *sel_digest_out = sel_digest;
                        let directives = assistant_session_key
                            .as_deref()
                            .map(|k| {
                                self.assistant_sessions.resolve_turn_directives(
                                    k,
                                    eff_is_new_assistant,
                                    &req.normalized,
                                    avail_digest_out,
                                    sel_digest_out,
                                    None,
                                )
                            })
                            .unwrap_or_default();
                        let mut compile_input =
                            AssistantPromptCompileInput::new(&req.normalized, eff_is_new_assistant);
                        compile_input.has_tool_executor = has_tool_executor;
                        compile_input.allow_skills_describe = assistant_skills_enabled;
                        compile_input.max_prompt_chars = assistant_max_chars;
                        compile_input.directives = directives;
                        compile_input.available_skills = avail_skills;
                        compile_input.selected_skills_text = sel_skills_text;
                        compile_input.supports_document_attachments = supports_docs;
                        compile_input.force_attach_history_as_document = false;
                        compile_input.handoff_from_provider =
                            switched_from_provider.map(|pr| pr.as_slug().to_string());
                        compile_input.is_recovery_handoff = is_recovery_handoff;
                        let compiled = AssistantPromptCompiler::compile(&compile_input);
                        *has_tool_errors_out = compiled.has_tool_errors;
                        (
                            compiled.final_prompt,
                            compiled.document_attachments,
                            compiled.fallback_prompt_without_documents,
                        )
                    } else {
                        let is_new_codex = force_new_chat || eff_existing_conv_id.is_none();
                        let mut compile_input =
                            PromptCompileInput::new(&req.normalized, is_new_codex);
                        compile_input.is_windows_shell = self.config.is_windows_shell;
                        compile_input.include_bridge_refresh = include_refresh && !force_new_chat;
                        compile_input.has_tool_executor = has_tool_executor;
                        compile_input.include_system_instructions = false;
                        compile_input.supports_document_attachments = supports_docs;
                        compile_input.force_attach_history_as_document =
                            switched_from_provider.is_some() && supports_docs;
                        compile_input.handoff_from_provider =
                            switched_from_provider.map(|pr| pr.as_slug().to_string());
                        if !req.normalized.structured_json_output {
                            if is_new_codex {
                                compile_input.personalization_text =
                                    crate::prompt_context::load_personalization_prompt(hub_home);
                            }
                            let (skills, selected_skills_text) =
                                crate::prompt_context::load_codex_skills_context(
                                    hub_home,
                                    &req.normalized,
                                    is_new_codex,
                                );
                            compile_input.skills = skills;
                            compile_input.selected_skills_text = selected_skills_text;
                        }
                        let compiled = WebPromptCompiler::compile(&compile_input);
                        (
                            compiled.final_prompt,
                            compiled.document_attachments,
                            compiled.fallback_prompt_without_documents,
                        )
                    };
                    if !image_docs.is_empty() {
                        d.extend(image_docs.iter().cloned());
                    }
                    (p, d, fb)
                };

            let initial_existing_conv_id = if forced_new_chat {
                None
            } else {
                existing_conv_id.clone()
            };
            let mut session_reset_reason: Option<String> = if hop > 0 {
                Some("profile_failover".into())
            } else if switched_from_provider.is_some() {
                Some("switched_provider".into())
            } else if mode_switched_new_chat {
                Some("mode_switched".into())
            } else if fresh_per_turn {
                Some("fresh_per_turn".into())
            } else if initial_existing_conv_id.is_none() {
                Some("first_turn".into())
            } else {
                None
            };
            let (mut current_prompt, mut docs, mut fallback_prompt) = compile_turn_prompt(
                initial_existing_conv_id.as_deref(),
                forced_new_chat,
                recovered_from_lost_conversation,
                &mut assistant_avail_skills_digest,
                &mut assistant_sel_skills_digest,
                &mut assistant_has_tool_errors,
            );

            let input_tokens = count_tokens(&current_prompt);
            if prompt_preview_for_trace.is_none() || hop > 0 {
                prompt_preview_for_trace = Some(preview_text(&current_prompt, 2_000));
            }
            let initial_existing_conv_id_ref = initial_existing_conv_id.clone();
            let mut active_conv_id = initial_existing_conv_id;
            let mut proto_attempt = 0u8;
            let effective_max_retries = if is_assistant {
                self.config.max_protocol_retries.max(2)
            } else {
                self.config.max_protocol_retries
            };
            let mut describe_rounds_used = 0u8;
            let mut internal_bridge_rounds_used = 0u8;
            let mut bridge_refusal_nudges_used = 0u8;
            let mut bridge_refusal_reloads_used = 0u8;
            let mut resend_docs_next = false;
            let mut declared_tool_names: Vec<&str> = req
                .normalized
                .tools
                .iter()
                .map(|t| t.identity().name.as_str())
                .collect();
            if is_assistant
                && has_tool_executor
                && crate::prompt_context::is_assistant_skills_enabled(hub_home)
                && !declared_tool_names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case("skills.describe"))
            {
                declared_tool_names.push("skills.describe");
            }
            let mut did_repeated_failed_tool_nudge = false;
            let mut force_reload_next = mode_switched_new_chat;
            let mut transient_retry_attempt = 0u8;
            let mut used_emergency_rollover = false;
            let mut round_prompt = current_prompt.clone();
            let failover_next: Option<String>;

            loop {
                let turn_input = WebTextTurnInput {
                    prompt: current_prompt.clone(),
                    model_slug: model_slug.clone(),
                    reasoning_effort: effective_effort.clone(),
                    conversation_key: conv_key.clone(),
                    existing_conversation_id: active_conv_id.clone(),
                    documents: if (proto_attempt == 0 && internal_bridge_rounds_used == 0)
                        || resend_docs_next
                    {
                        docs.clone()
                    } else {
                        Vec::new()
                    },
                    fallback_prompt_without_documents: if (proto_attempt == 0
                        && internal_bridge_rounds_used == 0)
                        || resend_docs_next
                    {
                        fallback_prompt.clone()
                    } else {
                        None
                    },
                    force_reload_conversation: force_reload_next,
                    assistant_mode: is_assistant,
                    use_saved_chats: effective_use_saved_chats,
                };
                force_reload_next = false;
                resend_docs_next = false;

                let heartbeat_ms = self.config.heartbeat_interval_ms.max(200);
                let phase_sink: Arc<dyn TurnPhaseSink> = Arc::new(EnginePhaseSink {
                    turn_id: req.turn_id.clone(),
                    live_turns: Arc::clone(&self.live_turns),
                    live_turn_tx: self.live_turn_tx.clone(),
                });
                if *cancel_rx.borrow() {
                    surface_guard.disarm();
                    let _ = self.host.release_surface(&surface.surface_id, false).await;
                    return Err(HubError::Upstream(
                        "Lượt chạy đã bị hủy theo yêu cầu".into(),
                    ));
                }

                let turn_res = {
                    let run_fut =
                        adapter.run_text_turn_with_sink(&surface, turn_input, Some(phase_sink));
                    tokio::pin!(run_fut);
                    let mut hb_interval =
                        tokio::time::interval(Duration::from_millis(heartbeat_ms));
                    hb_interval.tick().await;

                    loop {
                        tokio::select! {
                            res = &mut run_fut => break res,
                            _ = hb_interval.tick() => {
                                if let Some(tx) = &status_tx {
                                    let _ = tx.send(TurnStatusEvent::Heartbeat {
                                        elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                    }).await;
                                }
                            }
                            changed = cancel_rx.changed() => {
                                if changed.is_ok() && *cancel_rx.borrow() {
                                    surface_guard.disarm();
                                    let _ = self.host.release_surface(&surface.surface_id, false).await;
                                    return Err(HubError::Upstream("Lượt chạy đã bị hủy theo yêu cầu".into()));
                                }
                            }
                        }
                    }
                };

                let output = match turn_res {
                    Ok(out) => out,
                    Err(err @ HubError::QuotaExhausted { .. }) => {
                        surface_guard.disarm();
                        let _ = self.host.release_surface(&surface.surface_id, false).await;
                        excluded_profiles.insert(profile_id.clone());
                        let now_ms = unix_now_ms();
                        let err_summary = err.to_string();
                        let parsed_reset_at_ms = match &err {
                            HubError::QuotaExhausted { reset_at, .. } => reset_at
                                .as_deref()
                                .and_then(|h| hub_browser_host::parse_quota_reset_at_ms(h, now_ms))
                                .or_else(|| {
                                    hub_browser_host::parse_quota_reset_at_ms(&err_summary, now_ms)
                                }),
                            _ => None,
                        };
                        let decision = self.failover.handle_quota_failure_with_preferred(
                            QuotaFailureContext {
                                provider,
                                failed_profile_id: &profile_id,
                                model_slug: &model_slug,
                                reset_at_ms: parsed_reset_at_ms,
                                summary: &err_summary,
                                excluded_ids: &excluded_profiles,
                                now_ms,
                            },
                            preferred_profiles.as_ref(),
                        )?;
                        if let Some(next_id) = decision.next_profile_id {
                            self.clear_conv_and_assistant_session(
                                conv_key.as_deref(),
                                assistant_session_key.as_deref(),
                            );
                            if let Some(tx) = &status_tx {
                                let _ = tx
                                    .send(TurnStatusEvent::ProfileFailover {
                                        from: profile_id.clone(),
                                        to: next_id.clone(),
                                        reason: "quota_exhausted".into(),
                                    })
                                    .await;
                            }
                            failover_next = Some(next_id);
                            break;
                        }
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_failure(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            turn_start.elapsed().as_millis() as u64,
                            &err,
                            conv_key.as_deref(),
                            active_conv_id.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            &trace_attempts,
                        );
                        return Err(err);
                    }
                    Err(err @ HubError::AuthRequired { .. }) => {
                        surface_guard.disarm();
                        let _ = self.host.release_surface(&surface.surface_id, false).await;
                        excluded_profiles.insert(profile_id.clone());
                        let decision = self.failover.handle_auth_failure_with_preferred(
                            provider,
                            &profile_id,
                            &model_slug,
                            &err.to_string(),
                            preferred_profiles.as_ref(),
                            &excluded_profiles,
                            unix_now_ms(),
                        )?;
                        if let Some(next_id) = decision.next_profile_id {
                            self.clear_conv_and_assistant_session(
                                conv_key.as_deref(),
                                assistant_session_key.as_deref(),
                            );
                            if let Some(tx) = &status_tx {
                                let _ = tx
                                    .send(TurnStatusEvent::ProfileFailover {
                                        from: profile_id.clone(),
                                        to: next_id.clone(),
                                        reason: "auth_required".into(),
                                    })
                                    .await;
                            }
                            failover_next = Some(next_id);
                            break;
                        }
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_failure(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            turn_start.elapsed().as_millis() as u64,
                            &err,
                            conv_key.as_deref(),
                            active_conv_id.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            &trace_attempts,
                        );
                        return Err(err);
                    }
                    Err(err @ HubError::SafeguardBlocked { .. }) => {
                        surface_guard.disarm();
                        let _ = self.host.release_surface(&surface.surface_id, false).await;
                        let msg = err.to_string();
                        if is_captcha_or_verification_challenge(&msg) {
                            tracing::info!(
                                provider = %provider,
                                profile_id = %profile_id,
                                "Tự động mở cửa sổ trình duyệt để người dùng xác minh CAPTCHA/unusual traffic"
                            );
                            let _ = self
                                .host
                                .set_window_mode(provider, &profile_id, BrowserWindowMode::Headed)
                                .await;
                        }
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_failure(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            turn_start.elapsed().as_millis() as u64,
                            &err,
                            conv_key.as_deref(),
                            active_conv_id.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            &trace_attempts,
                        );
                        return Err(err);
                    }
                    Err(err @ HubError::ConversationNotFound { .. }) => {
                        if !recovered_from_lost_conversation {
                            let cnf_msg = match &err {
                                HubError::ConversationNotFound { message, .. } => message.as_str(),
                                _ => "",
                            };
                            let cnf_reason = classify_conversation_not_found_reason(cnf_msg);
                            tracing::warn!(
                                provider = %provider,
                                profile_id = %profile_id,
                                reason = %cnf_reason,
                                error = %err,
                                "Cuộc trò chuyện cũ trên web không còn tồn tại; tự mở đoạn chat mới kèm ngữ cảnh"
                            );
                            self.clear_conv_and_assistant_session(
                                conv_key.as_deref(),
                                assistant_session_key.as_deref(),
                            );
                            session_reset_reason = Some(cnf_reason);
                            recovered_from_lost_conversation = true;
                            forced_new_chat = true;
                            active_conv_id = None;
                            proto_attempt = 0;
                            internal_bridge_rounds_used = 0;
                            let (new_prompt, new_docs, new_fb) = compile_turn_prompt(
                                None,
                                forced_new_chat,
                                recovered_from_lost_conversation,
                                &mut assistant_avail_skills_digest,
                                &mut assistant_sel_skills_digest,
                                &mut assistant_has_tool_errors,
                            );
                            current_prompt = new_prompt;
                            docs = new_docs;
                            fallback_prompt = new_fb;
                            round_prompt = current_prompt.clone();
                            continue;
                        }
                        surface_guard.disarm();
                        let _ = self.host.release_surface(&surface.surface_id, false).await;
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_failure(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            turn_start.elapsed().as_millis() as u64,
                            &err,
                            conv_key.as_deref(),
                            active_conv_id.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            &trace_attempts,
                        );
                        return Err(err);
                    }
                    Err(err) => {
                        let cancelled = *cancel_rx.borrow();
                        if is_transient_retryable_turn_error(&err, cancelled) {
                            let use_zero_backoff = self.config.refusal_reload_backoff_ms == (0, 0);
                            if transient_retry_attempt == 0 {
                                transient_retry_attempt = 1;
                                let should_force_reload = should_force_reload_on_transient_retry(
                                    active_conv_id.as_deref(),
                                    &err,
                                    1,
                                );
                                trace_attempts.push(TurnTraceAttempt {
                                    attempt: trace_attempts.len().saturating_add(1) as u8,
                                    profile_id: profile_id.clone(),
                                    outcome: "transient_retry_1".into(),
                                    error_code: None,
                                    extraction_source: None,
                                    message: Some(preview_text(&err.to_string(), 400)),
                                    elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                });
                                tracing::warn!(
                                    provider = %provider,
                                    profile_id = %profile_id,
                                    force_reload = should_force_reload,
                                    error = %err,
                                    "Lỗi tạm thời ở lượt web; thử lại lần 1/2"
                                );
                                let delay_ms = if use_zero_backoff { 0 } else { 1_500 };
                                if sleep_cancel_aware(delay_ms, &mut cancel_rx).await {
                                    surface_guard.disarm();
                                    let _ =
                                        self.host.release_surface(&surface.surface_id, false).await;
                                    return Err(HubError::Upstream(
                                        "Lượt chạy đã bị hủy theo yêu cầu".into(),
                                    ));
                                }
                                force_reload_next = should_force_reload;
                                proto_attempt = 0;
                                internal_bridge_rounds_used = 0;
                                current_prompt = round_prompt.clone();
                                continue;
                            } else if transient_retry_attempt == 1 {
                                transient_retry_attempt = 2;
                                let should_force_reload = should_force_reload_on_transient_retry(
                                    active_conv_id.as_deref(),
                                    &err,
                                    2,
                                );
                                trace_attempts.push(TurnTraceAttempt {
                                    attempt: trace_attempts.len().saturating_add(1) as u8,
                                    profile_id: profile_id.clone(),
                                    outcome: "transient_retry_2".into(),
                                    error_code: None,
                                    extraction_source: None,
                                    message: Some(preview_text(&err.to_string(), 400)),
                                    elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                });
                                tracing::warn!(
                                    provider = %provider,
                                    profile_id = %profile_id,
                                    force_reload = should_force_reload,
                                    error = %err,
                                    "Lỗi tạm thời tái diễn; thử lại lần 2/2 bằng cách nhả & acquire lại cùng URL"
                                );
                                surface_guard.disarm();
                                let _ = self.host.release_surface(&surface.surface_id, false).await;
                                let delay_ms = if use_zero_backoff { 0 } else { 3_000 };
                                if sleep_cancel_aware(delay_ms, &mut cancel_rx).await {
                                    return Err(HubError::Upstream(
                                        "Lượt chạy đã bị hủy theo yêu cầu".into(),
                                    ));
                                }
                                match self
                                    .host
                                    .acquire_surface(SurfaceAcquireRequest {
                                        provider,
                                        profile_id: profile_id.clone(),
                                        conversation_key: conv_key.clone(),
                                        existing_conversation_id: active_conv_id.clone(),
                                        mode: self.window_mode(),
                                    })
                                    .await
                                {
                                    Ok(new_surface) => {
                                        surface = new_surface;
                                        surface_guard = SurfaceReleaseGuard::new(
                                            Arc::clone(&self.host),
                                            surface.surface_id.clone(),
                                        );
                                        force_reload_next = should_force_reload;
                                        proto_attempt = 0;
                                        internal_bridge_rounds_used = 0;
                                        current_prompt = round_prompt.clone();
                                        continue;
                                    }
                                    Err(acquire_err) => {
                                        if req.explicit_profile_id.is_none()
                                            && hop + 1 < max_hops
                                            && !*cancel_rx.borrow()
                                            && !matches!(
                                                acquire_err,
                                                HubError::BrowserNotFound { .. }
                                                    | HubError::InvalidRequest(_)
                                            )
                                        {
                                            let now_ms = unix_now_ms();
                                            self.failover.record_soft_cooldown(
                                                provider,
                                                &profile_id,
                                                SOFT_COOLDOWN_ON_ERROR_MS,
                                                now_ms,
                                            );
                                            excluded_profiles.insert(profile_id.clone());
                                            if let Some(next_id) =
                                                self.failover.pick_alternate_profile_for_model(
                                                    provider,
                                                    &profile_id,
                                                    &model_slug,
                                                    preferred_profiles.as_ref(),
                                                    &excluded_profiles,
                                                    now_ms,
                                                )?
                                            {
                                                trace_attempts.push(TurnTraceAttempt {
                                                    attempt: trace_attempts.len().saturating_add(1)
                                                        as u8,
                                                    profile_id: profile_id.clone(),
                                                    outcome: "failover_browser_error".into(),
                                                    error_code: None,
                                                    extraction_source: None,
                                                    message: Some(preview_text(
                                                        &acquire_err.to_string(),
                                                        400,
                                                    )),
                                                    elapsed_ms: turn_start.elapsed().as_millis()
                                                        as u64,
                                                });
                                                self.clear_conv_and_assistant_session(
                                                    conv_key.as_deref(),
                                                    assistant_session_key.as_deref(),
                                                );
                                                if let Some(tx) = &status_tx {
                                                    let _ = tx
                                                        .send(TurnStatusEvent::ProfileFailover {
                                                            from: profile_id.clone(),
                                                            to: next_id.clone(),
                                                            reason: "acquire_surface_error".into(),
                                                        })
                                                        .await;
                                                }
                                                failover_next = Some(next_id);
                                                break;
                                            }
                                        }
                                        let (s_action, s_reason) =
                                            resolve_session_action_and_reason(
                                                initial_existing_conv_id_ref.as_deref(),
                                                active_conv_id.as_deref(),
                                                recovered_from_lost_conversation,
                                                used_emergency_rollover,
                                                session_reset_reason.as_deref(),
                                            );
                                        self.record_failure(
                                            &req.turn_id,
                                            provider,
                                            &profile_id,
                                            &model_slug,
                                            turn_start.elapsed().as_millis() as u64,
                                            &acquire_err,
                                            conv_key.as_deref(),
                                            active_conv_id.as_deref(),
                                            Some(s_action),
                                            s_reason.as_deref(),
                                            &trace_attempts,
                                        );
                                        return Err(acquire_err);
                                    }
                                }
                            } else {
                                // Ưu tiên failover sang profile dự phòng khác khi đã hết retry trên profile hiện tại.
                                if req.explicit_profile_id.is_none()
                                    && hop + 1 < max_hops
                                    && !*cancel_rx.borrow()
                                {
                                    let now_ms = unix_now_ms();
                                    let mut probe_excluded = excluded_profiles.clone();
                                    probe_excluded.insert(profile_id.clone());
                                    if let Some(next_id) =
                                        self.failover.pick_alternate_profile_for_model(
                                            provider,
                                            &profile_id,
                                            &model_slug,
                                            preferred_profiles.as_ref(),
                                            &probe_excluded,
                                            now_ms,
                                        )?
                                    {
                                        self.failover.record_soft_cooldown(
                                            provider,
                                            &profile_id,
                                            SOFT_COOLDOWN_ON_ERROR_MS,
                                            now_ms,
                                        );
                                        excluded_profiles.insert(profile_id.clone());
                                        trace_attempts.push(TurnTraceAttempt {
                                            attempt: trace_attempts.len().saturating_add(1) as u8,
                                            profile_id: profile_id.clone(),
                                            outcome: "failover_browser_error".into(),
                                            error_code: None,
                                            extraction_source: None,
                                            message: Some(preview_text(&err.to_string(), 400)),
                                            elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                        });
                                        tracing::warn!(
                                            provider = %provider,
                                            from = %profile_id,
                                            to = %next_id,
                                            error = %err,
                                            "Đã hết retry tạm thời trên profile hiện tại; ưu tiên chuyển sang profile dự phòng"
                                        );
                                        self.clear_conv_and_assistant_session(
                                            conv_key.as_deref(),
                                            assistant_session_key.as_deref(),
                                        );
                                        surface_guard.disarm();
                                        let _ = self
                                            .host
                                            .release_surface(&surface.surface_id, false)
                                            .await;
                                        if let Some(tx) = &status_tx {
                                            let _ = tx
                                                .send(TurnStatusEvent::ProfileFailover {
                                                    from: profile_id.clone(),
                                                    to: next_id.clone(),
                                                    reason: "browser_error".into(),
                                                })
                                                .await;
                                        }
                                        failover_next = Some(next_id);
                                        break;
                                    }
                                }
                                if !used_emergency_rollover
                                    && is_assistant
                                    && active_conv_id.is_some()
                                {
                                    // INV-07 (Backup/Emergency Fallback): chỉ chạy khi KHÔNG còn profile dự phòng nào khác.
                                    used_emergency_rollover = true;
                                    session_reset_reason = Some("emergency_rollover".into());
                                    trace_attempts.push(TurnTraceAttempt {
                                        attempt: trace_attempts.len().saturating_add(1) as u8,
                                        profile_id: profile_id.clone(),
                                        outcome: "emergency_rollover_backup".into(),
                                        error_code: None,
                                        extraction_source: None,
                                        message: Some(preview_text(&err.to_string(), 400)),
                                        elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                    });
                                    tracing::warn!(
                                        provider = %provider,
                                        profile_id = %profile_id,
                                        error = %err,
                                        "Cả 2 lần retry cùng URL đều thất bại; kích hoạt backup INV-07 rollover sang đoạn chat mới kèm ngữ cảnh"
                                    );
                                    self.clear_conv_and_assistant_session(
                                        conv_key.as_deref(),
                                        assistant_session_key.as_deref(),
                                    );
                                    surface_guard.disarm();
                                    let _ =
                                        self.host.release_surface(&surface.surface_id, false).await;
                                    let delay_ms = if use_zero_backoff { 0 } else { 1_500 };
                                    if sleep_cancel_aware(delay_ms, &mut cancel_rx).await {
                                        return Err(HubError::Upstream(
                                            "Lượt chạy đã bị hủy theo yêu cầu".into(),
                                        ));
                                    }
                                    match self
                                        .host
                                        .acquire_surface(SurfaceAcquireRequest {
                                            provider,
                                            profile_id: profile_id.clone(),
                                            conversation_key: conv_key.clone(),
                                            existing_conversation_id: None,
                                            mode: self.window_mode(),
                                        })
                                        .await
                                    {
                                        Ok(new_surface) => {
                                            surface = new_surface;
                                            surface_guard = SurfaceReleaseGuard::new(
                                                Arc::clone(&self.host),
                                                surface.surface_id.clone(),
                                            );
                                            recovered_from_lost_conversation = true;
                                            forced_new_chat = true;
                                            active_conv_id = None;
                                            proto_attempt = 0;
                                            internal_bridge_rounds_used = 0;
                                            let (new_prompt, new_docs, new_fb) =
                                                compile_turn_prompt(
                                                    None,
                                                    forced_new_chat,
                                                    recovered_from_lost_conversation,
                                                    &mut assistant_avail_skills_digest,
                                                    &mut assistant_sel_skills_digest,
                                                    &mut assistant_has_tool_errors,
                                                );
                                            current_prompt = new_prompt;
                                            docs = new_docs;
                                            fallback_prompt = new_fb;
                                            round_prompt = current_prompt.clone();
                                            continue;
                                        }
                                        Err(acquire_err) => {
                                            let (s_action, s_reason) =
                                                resolve_session_action_and_reason(
                                                    initial_existing_conv_id_ref.as_deref(),
                                                    active_conv_id.as_deref(),
                                                    recovered_from_lost_conversation,
                                                    used_emergency_rollover,
                                                    session_reset_reason.as_deref(),
                                                );
                                            self.record_failure(
                                                &req.turn_id,
                                                provider,
                                                &profile_id,
                                                &model_slug,
                                                turn_start.elapsed().as_millis() as u64,
                                                &acquire_err,
                                                conv_key.as_deref(),
                                                active_conv_id.as_deref(),
                                                Some(s_action),
                                                s_reason.as_deref(),
                                                &trace_attempts,
                                            );
                                            return Err(acquire_err);
                                        }
                                    }
                                }
                            }
                        } else if !cancelled
                            && matches!(err, HubError::BrowserHardTimeout { .. })
                            && req.explicit_profile_id.is_none()
                            && hop + 1 < max_hops
                        {
                            let now_ms = unix_now_ms();
                            let mut probe_excluded = excluded_profiles.clone();
                            probe_excluded.insert(profile_id.clone());
                            if let Some(next_id) = self.failover.pick_alternate_profile_for_model(
                                provider,
                                &profile_id,
                                &model_slug,
                                preferred_profiles.as_ref(),
                                &probe_excluded,
                                now_ms,
                            )? {
                                self.failover.record_soft_cooldown(
                                    provider,
                                    &profile_id,
                                    SOFT_COOLDOWN_ON_ERROR_MS,
                                    now_ms,
                                );
                                excluded_profiles.insert(profile_id.clone());
                                trace_attempts.push(TurnTraceAttempt {
                                    attempt: trace_attempts.len().saturating_add(1) as u8,
                                    profile_id: profile_id.clone(),
                                    outcome: "failover_browser_error".into(),
                                    error_code: None,
                                    extraction_source: None,
                                    message: Some(preview_text(&err.to_string(), 400)),
                                    elapsed_ms: turn_start.elapsed().as_millis() as u64,
                                });
                                self.clear_conv_and_assistant_session(
                                    conv_key.as_deref(),
                                    assistant_session_key.as_deref(),
                                );
                                surface_guard.disarm();
                                let _ = self.host.release_surface(&surface.surface_id, false).await;
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProfileFailover {
                                            from: profile_id.clone(),
                                            to: next_id.clone(),
                                            reason: "browser_error".into(),
                                        })
                                        .await;
                                }
                                failover_next = Some(next_id);
                                break;
                            }
                        }

                        surface_guard.disarm();
                        let _ = self.host.release_surface(&surface.surface_id, false).await;
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_failure(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            turn_start.elapsed().as_millis() as u64,
                            &err,
                            conv_key.as_deref(),
                            active_conv_id.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            &trace_attempts,
                        );
                        return Err(err);
                    }
                };

                if output.conversation_id.is_some() {
                    active_conv_id = output.conversation_id.clone();
                }

                self.update_live_turn_phase(&req.turn_id, LiveTurnPhase::Extracting);
                let parsed = if req.raw_passthrough {
                    StrictWebResponseResult::FinalAnswer {
                        content: output.raw_response.clone(),
                        raw_response: output.raw_response.clone(),
                        has_envelope: false,
                    }
                } else {
                    let effective_collab = if is_assistant {
                        CollaborationMode::Default
                    } else {
                        req.normalized.collaboration_mode
                    };
                    StrictResponseParser::parse_with_schema(
                        &output.raw_response,
                        effective_collab,
                        req.normalized.structured_json_output,
                        req.normalized.structured_json_schema.as_ref(),
                        req.normalized.structured_json_strict.unwrap_or(false),
                    )
                };

                match parsed {
                    StrictWebResponseResult::FinalAnswer {
                        content,
                        has_envelope,
                        ..
                    } => {
                        let is_bridge_refusal_answer = is_assistant
                            && has_tool_executor
                            && !req.normalized.structured_json_output
                            && is_bridge_capability_refusal(&content, &declared_tool_names);
                        if is_bridge_refusal_answer {
                            let elapsed_so_far = turn_start.elapsed().as_millis() as u64;
                            let (s_action, s_reason) = resolve_session_action_and_reason(
                                initial_existing_conv_id_ref.as_deref(),
                                active_conv_id.as_deref(),
                                recovered_from_lost_conversation,
                                used_emergency_rollover,
                                session_reset_reason.as_deref(),
                            );
                            if bridge_refusal_nudges_used == 0
                                && proto_attempt < effective_max_retries
                            {
                                let msg = "Mô hình phủ nhận nhầm công cụ cầu nối cục bộ đang bật; nhắc gọi [[CALL]] trực tiếp.";
                                trace_attempts.push(TurnTraceAttempt {
                                    attempt: proto_attempt.saturating_add(1),
                                    profile_id: profile_id.clone(),
                                    outcome: "protocol_error".into(),
                                    error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                    extraction_source: Some(output.extraction_source.clone()),
                                    message: Some(msg.into()),
                                    elapsed_ms: elapsed_so_far,
                                });
                                let _ =
                                    self.telemetry
                                        .append_response_parse(&ResponseParseLogRecord {
                                            id: format!("rp_{}", Uuid::new_v4()),
                                            timestamp_ms: unix_now_ms(),
                                            provider,
                                            profile_id: profile_id.clone(),
                                            model_slug: model_slug.clone(),
                                            status: "protocol_error".into(),
                                            error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                            raw_response_preview: preview_text(
                                                &output.raw_response,
                                                400,
                                            ),
                                            raw_response_chars: output.raw_response.chars().count(),
                                            category: Some("canned_refusal".into()),
                                            trace_id: Some(req.turn_id.clone()),
                                            raw_response: Some(output.raw_response.clone()),
                                            extracted_preview: Some(preview_text(&content, 800)),
                                            extracted_response: Some(content.clone()),
                                            conversation_id: active_conv_id.clone(),
                                            thread_id: conv_key.clone(),
                                            session_action: Some(s_action.to_string()),
                                            session_reset_reason: s_reason,
                                            total_ms: Some(elapsed_so_far),
                                            extraction_source: Some(
                                                output.extraction_source.clone(),
                                            ),
                                            has_envelope: Some(has_envelope),
                                        });
                                bridge_refusal_nudges_used += 1;
                                proto_attempt += 1;
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProtocolRetry {
                                            attempt: proto_attempt,
                                            code: WebProtocolErrorCode::CannedRefusal,
                                        })
                                        .await;
                                }
                                current_prompt =
                                    build_assistant_bridge_refusal_retry_prompt_with_context(
                                        &declared_tool_names,
                                        Some(&content),
                                    );
                                continue;
                            }
                            if bridge_refusal_reloads_used == 0
                                && proto_attempt < effective_max_retries
                            {
                                let msg = "Từ chối cầu nối lặp lại sau nudge; mở phiên web sạch trên cùng profile (Tầng 1).";
                                trace_attempts.push(TurnTraceAttempt {
                                    attempt: proto_attempt.saturating_add(1),
                                    profile_id: profile_id.clone(),
                                    outcome: "protocol_error".into(),
                                    error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                    extraction_source: Some(output.extraction_source.clone()),
                                    message: Some(msg.into()),
                                    elapsed_ms: elapsed_so_far,
                                });
                                let _ =
                                    self.telemetry
                                        .append_response_parse(&ResponseParseLogRecord {
                                            id: format!("rp_{}", Uuid::new_v4()),
                                            timestamp_ms: unix_now_ms(),
                                            provider,
                                            profile_id: profile_id.clone(),
                                            model_slug: model_slug.clone(),
                                            status: "protocol_error".into(),
                                            error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                            raw_response_preview: preview_text(
                                                &output.raw_response,
                                                400,
                                            ),
                                            raw_response_chars: output.raw_response.chars().count(),
                                            category: Some("canned_refusal".into()),
                                            trace_id: Some(req.turn_id.clone()),
                                            raw_response: Some(output.raw_response.clone()),
                                            extracted_preview: Some(preview_text(&content, 800)),
                                            extracted_response: Some(content.clone()),
                                            conversation_id: active_conv_id.clone(),
                                            thread_id: conv_key.clone(),
                                            session_action: Some(s_action.to_string()),
                                            session_reset_reason: s_reason,
                                            total_ms: Some(elapsed_so_far),
                                            extraction_source: Some(
                                                output.extraction_source.clone(),
                                            ),
                                            has_envelope: Some(has_envelope),
                                        });
                                bridge_refusal_reloads_used = 1;
                                proto_attempt += 1;
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProtocolRetry {
                                            attempt: proto_attempt,
                                            code: WebProtocolErrorCode::CannedRefusal,
                                        })
                                        .await;
                                }
                                active_conv_id = None;
                                self.clear_conv_and_assistant_session(
                                    conv_key.as_deref(),
                                    assistant_session_key.as_deref(),
                                );
                                force_reload_next = true;
                                resend_docs_next = true;
                                session_reset_reason = Some("bridge_refusal_reload".into());
                                let (p_rebuilt, d_rebuilt, fb_rebuilt) = compile_turn_prompt(
                                    None,
                                    true,
                                    true,
                                    &mut assistant_avail_skills_digest,
                                    &mut assistant_sel_skills_digest,
                                    &mut assistant_has_tool_errors,
                                );
                                current_prompt = p_rebuilt;
                                docs = d_rebuilt;
                                fallback_prompt = fb_rebuilt;
                                round_prompt = current_prompt.clone();
                                if provider == ProviderId::Gemini {
                                    let (min_ms, max_ms) = self.config.refusal_reload_backoff_ms;
                                    if max_ms > 0 {
                                        let delay_ms = if max_ms > min_ms {
                                            use rand::Rng;
                                            rand::thread_rng().gen_range(min_ms..=max_ms)
                                        } else {
                                            min_ms
                                        };
                                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                    }
                                }
                                continue;
                            }
                            if bridge_refusal_reloads_used >= 1
                                && bridge_refusal_failovers_used == 0
                                && req.explicit_profile_id.is_none()
                            {
                                if let Some(next_id) =
                                    self.failover.pick_alternate_profile_for_model(
                                        provider,
                                        &profile_id,
                                        &model_slug,
                                        preferred_profiles.as_ref(),
                                        &excluded_profiles,
                                        unix_now_ms(),
                                    )?
                                {
                                    let msg = "Từ chối cầu nối vẫn lặp lại sau khi mở phiên sạch; chuyển sang profile dự phòng không phạt (Tầng 2).";
                                    trace_attempts.push(TurnTraceAttempt {
                                        attempt: proto_attempt.saturating_add(1),
                                        profile_id: profile_id.clone(),
                                        outcome: "protocol_error".into(),
                                        error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                        extraction_source: Some(output.extraction_source.clone()),
                                        message: Some(msg.into()),
                                        elapsed_ms: elapsed_so_far,
                                    });
                                    let _ = self.telemetry.append_response_parse(
                                        &ResponseParseLogRecord {
                                            id: format!("rp_{}", Uuid::new_v4()),
                                            timestamp_ms: unix_now_ms(),
                                            provider,
                                            profile_id: profile_id.clone(),
                                            model_slug: model_slug.clone(),
                                            status: "protocol_error".into(),
                                            error_code: Some(WebProtocolErrorCode::CannedRefusal),
                                            raw_response_preview: preview_text(
                                                &output.raw_response,
                                                400,
                                            ),
                                            raw_response_chars: output.raw_response.chars().count(),
                                            category: Some("canned_refusal".into()),
                                            trace_id: Some(req.turn_id.clone()),
                                            raw_response: Some(output.raw_response.clone()),
                                            extracted_preview: Some(preview_text(&content, 800)),
                                            extracted_response: Some(content.clone()),
                                            conversation_id: active_conv_id.clone(),
                                            thread_id: conv_key.clone(),
                                            session_action: Some(s_action.to_string()),
                                            session_reset_reason: s_reason,
                                            total_ms: Some(elapsed_so_far),
                                            extraction_source: Some(
                                                output.extraction_source.clone(),
                                            ),
                                            has_envelope: Some(has_envelope),
                                        },
                                    );
                                    bridge_refusal_failovers_used += 1;
                                    self.clear_conv_and_assistant_session(
                                        conv_key.as_deref(),
                                        assistant_session_key.as_deref(),
                                    );
                                    surface_guard.disarm();
                                    let _ =
                                        self.host.release_surface(&surface.surface_id, false).await;
                                    excluded_profiles.insert(profile_id.clone());
                                    if let Some(tx) = &status_tx {
                                        let _ = tx
                                            .send(TurnStatusEvent::ProfileFailover {
                                                from: profile_id.clone(),
                                                to: next_id.clone(),
                                                reason: "bridge_refusal".into(),
                                            })
                                            .await;
                                    }
                                    failover_next = Some(next_id);
                                    break;
                                }
                            }
                        }
                        let output_tokens = count_tokens(&content);
                        let usage = TokenUsageEstimate {
                            input_tokens,
                            output_tokens,
                            total_tokens: input_tokens + output_tokens,
                        };
                        let breakdown = PerformanceMetricsBreakdown {
                            acquire_ms: surface.acquire_ms,
                            cdp_connect_ms: output.timing.cdp_connect_ms,
                            model_select_ms: output.timing.model_select_ms,
                            time_to_submit_ms: output.timing.time_to_submit_ms,
                            generation_ms: output
                                .elapsed_ms
                                .saturating_sub(output.timing.time_to_submit_ms),
                            total_turn_ms: turn_start.elapsed().as_millis() as u64,
                        };
                        trace_attempts.push(TurnTraceAttempt {
                            attempt: proto_attempt.saturating_add(1),
                            profile_id: profile_id.clone(),
                            outcome: "ok".into(),
                            error_code: None,
                            extraction_source: Some(output.extraction_source.clone()),
                            message: None,
                            elapsed_ms: breakdown.total_turn_ms,
                        });
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_success(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            &breakdown,
                            usage,
                            &output.extraction_source,
                            &output.raw_response,
                            &content,
                            has_envelope,
                            active_conv_id.as_deref(),
                            conv_key.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            prompt_preview_for_trace.as_deref(),
                            &trace_attempts,
                        );
                        let _ = self.telemetry.record_chat_usage(
                            provider,
                            usage.input_tokens,
                            usage.output_tokens,
                        );
                        if is_assistant
                            && !is_assistant_ephemeral
                            && !req.normalized.structured_json_output
                        {
                            if let Some(sk) = assistant_session_key.as_deref() {
                                if is_bridge_refusal_answer {
                                    self.assistant_sessions.reset(sk);
                                } else {
                                    self.assistant_sessions.commit_turn_prompt_with_conv_key(
                                        sk,
                                        conv_key.as_deref(),
                                        &req.normalized,
                                        &assistant_avail_skills_digest,
                                        &assistant_sel_skills_digest,
                                    );
                                }
                            }
                        }
                        if let Some(k) = &conv_key {
                            let persisted_conv_id = if is_bridge_refusal_answer {
                                self.clear_remote_conversation_id(k);
                                None
                            } else {
                                active_conv_id.clone()
                            };
                            self.conversations.record_turn(RecordConversationTurn {
                                key: k,
                                provider,
                                profile_id: &profile_id,
                                remote_conversation_id: persisted_conv_id,
                                injected_refresh: include_refresh,
                                turn_tokens: usage.total_tokens,
                                had_protocol_warning: proto_attempt > 0 || is_bridge_refusal_answer,
                            });
                            let _ = self.thread_profiles.bind(k, provider, &profile_id);
                            let _ = self.thread_providers.bind_with_model(
                                k,
                                provider,
                                &req.normalized.model,
                            );
                        }
                        surface_guard.disarm();
                        let _ = self
                            .host
                            .release_surface(&surface.surface_id, req.retain_surface)
                            .await;
                        return Ok(TurnOutcome::FinalAnswer {
                            turn_id: req.turn_id,
                            model: req.normalized.model,
                            provider,
                            profile_id,
                            conversation_id: active_conv_id,
                            content,
                            extraction_source: output.extraction_source,
                            usage,
                            breakdown,
                        });
                    }
                    StrictWebResponseResult::ToolCalls {
                        calls,
                        commentary,
                        step_note,
                        ..
                    } => {
                        if is_assistant && has_tool_executor {
                            // 1. Internal bridge: `tools.describe` / `skills.describe`.
                            let mut internal_calls = Vec::new();
                            let mut external_calls = Vec::new();
                            for c in &calls {
                                let bare = c
                                    .name
                                    .trim()
                                    .strip_prefix("functions.")
                                    .unwrap_or(c.name.trim());
                                if bare.eq_ignore_ascii_case("tools.describe")
                                    || bare.eq_ignore_ascii_case("skills.describe")
                                {
                                    internal_calls.push((bare.to_ascii_lowercase(), c));
                                } else {
                                    external_calls.push(c);
                                }
                            }
                            if !internal_calls.is_empty() && internal_bridge_rounds_used < 4 {
                                let has_tools_desc =
                                    internal_calls.iter().any(|(n, _)| n == "tools.describe");
                                if !has_tools_desc || describe_rounds_used < 2 {
                                    let mut entries = Vec::with_capacity(internal_calls.len());
                                    for (name, call) in &internal_calls {
                                        let payload = if name == "tools.describe" {
                                            let names: Vec<String> = call
                                                .arguments
                                                .get("names")
                                                .and_then(serde_json::Value::as_array)
                                                .map(|arr| {
                                                    arr.iter()
                                                        .filter_map(serde_json::Value::as_str)
                                                        .map(ToOwned::to_owned)
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            let q = call
                                                .arguments
                                                .get("query")
                                                .and_then(serde_json::Value::as_str);
                                            let list_all = call
                                                .arguments
                                                .get("list")
                                                .map(|v| {
                                                    v.as_bool().unwrap_or(false)
                                                        || v.as_i64().is_some_and(|n| n != 0)
                                                        || v.as_str().is_some_and(|s| {
                                                            s == "1"
                                                                || s.eq_ignore_ascii_case("true")
                                                        })
                                                })
                                                .unwrap_or(false);
                                            describe_tools_payload(
                                                &names,
                                                q,
                                                list_all,
                                                &req.normalized.tools,
                                            )
                                        } else {
                                            crate::prompt_context::describe_assistant_skills_payload_for_project_filtered(
                                                self.telemetry.hub_home(),
                                                req.project_root.as_deref(),
                                                &call.arguments,
                                                exec_opts.allowed_skills.as_deref(),
                                            )
                                        };
                                        entries.push((name.clone(), payload));
                                    }
                                    if has_tools_desc {
                                        describe_rounds_used += 1;
                                    }
                                    internal_bridge_rounds_used += 1;
                                    proto_attempt = 0;
                                    let anchor = if req.normalized.tools.iter().any(|t| {
                                        t.identity()
                                            .qualified_name
                                            .strip_prefix("functions.")
                                            .unwrap_or(&t.identity().qualified_name)
                                            .eq_ignore_ascii_case("apply_patch")
                                    }) {
                                        ASSISTANT_TOOL_TURN_ANCHOR
                                    } else {
                                        ASSISTANT_MCP_TOOL_TURN_ANCHOR
                                    };
                                    current_prompt = format_internal_bridge_followup_prompt(
                                        &entries,
                                        external_calls.len(),
                                        anchor,
                                    );
                                    round_prompt = current_prompt.clone();
                                    continue;
                                }
                            }

                            // 2. Validate tool call against declared tool inventory.
                            if let Some((failed_tool, err_code, err_msg)) =
                                validate_assistant_tool_calls(&calls, &req.normalized.tools)
                            {
                                if proto_attempt < effective_max_retries {
                                    let schema_delta = AssistantToolDelta {
                                        failed_tool_name: Some(failed_tool),
                                        failed_error_code: Some(format!("{err_code:?}")),
                                        failed_error_message: Some(err_msg.clone()),
                                        ..Default::default()
                                    };
                                    let schema_hint = render_assistant_tool_delta(
                                        &schema_delta,
                                        &req.normalized.tools,
                                    );
                                    if let Some(tx) = &status_tx {
                                        let _ = tx
                                            .send(TurnStatusEvent::ProtocolRetry {
                                                attempt: proto_attempt + 1,
                                                code: err_code,
                                            })
                                            .await;
                                    }
                                    current_prompt = build_assistant_format_retry_prompt(
                                        err_code,
                                        &err_msg,
                                        proto_attempt,
                                        Some(&schema_hint),
                                        None,
                                        true,
                                    );
                                    proto_attempt += 1;
                                    continue;
                                }
                            }

                            // 3. Chống lặp tool vừa lỗi (chạy tối đa 1 lần/turn).
                            let call_sig = canonical_tool_calls_signature(&calls);
                            if assistant_has_tool_errors && !did_repeated_failed_tool_nudge {
                                let prev_sig = assistant_session_key.as_deref().and_then(|k| {
                                    self.assistant_sessions.last_tool_call_signature(k)
                                });
                                if prev_sig.as_deref() == Some(call_sig.as_str()) {
                                    did_repeated_failed_tool_nudge = true;
                                    let err_snippet = req
                                        .normalized
                                        .trailing_tool_results
                                        .iter()
                                        .find(|r| !r.output.trim().is_empty())
                                        .map(|r| preview_text(&r.output, 300));
                                    let first_name =
                                        calls.first().map(|c| c.name.as_str()).unwrap_or("tool");
                                    current_prompt = build_assistant_repeated_failed_tool_prompt(
                                        first_name,
                                        err_snippet.as_deref(),
                                    );
                                    round_prompt = current_prompt.clone();
                                    continue;
                                }
                            }
                            if !is_assistant_ephemeral && !req.normalized.structured_json_output {
                                if let Some(sk) = assistant_session_key.as_deref() {
                                    self.assistant_sessions
                                        .set_last_tool_call_signature(sk, call_sig);
                                }
                            }
                        }

                        let output_tokens = count_tokens(&output.raw_response);
                        let usage = TokenUsageEstimate {
                            input_tokens,
                            output_tokens,
                            total_tokens: input_tokens + output_tokens,
                        };
                        let breakdown = PerformanceMetricsBreakdown {
                            acquire_ms: surface.acquire_ms,
                            cdp_connect_ms: output.timing.cdp_connect_ms,
                            model_select_ms: output.timing.model_select_ms,
                            time_to_submit_ms: output.timing.time_to_submit_ms,
                            generation_ms: output
                                .elapsed_ms
                                .saturating_sub(output.timing.time_to_submit_ms),
                            total_turn_ms: turn_start.elapsed().as_millis() as u64,
                        };
                        let extracted_label = format!("tool_calls:{}", calls.len());
                        trace_attempts.push(TurnTraceAttempt {
                            attempt: proto_attempt.saturating_add(1),
                            profile_id: profile_id.clone(),
                            outcome: "tool_calls".into(),
                            error_code: None,
                            extraction_source: Some(output.extraction_source.clone()),
                            message: Some(extracted_label.clone()),
                            elapsed_ms: breakdown.total_turn_ms,
                        });
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        self.record_success(
                            &req.turn_id,
                            provider,
                            &profile_id,
                            &model_slug,
                            &breakdown,
                            usage,
                            &output.extraction_source,
                            &output.raw_response,
                            &extracted_label,
                            true,
                            active_conv_id.as_deref(),
                            conv_key.as_deref(),
                            Some(s_action),
                            s_reason.as_deref(),
                            prompt_preview_for_trace.as_deref(),
                            &trace_attempts,
                        );
                        let _ = self.telemetry.record_chat_usage(
                            provider,
                            usage.input_tokens,
                            usage.output_tokens,
                        );
                        if is_assistant
                            && !is_assistant_ephemeral
                            && !req.normalized.structured_json_output
                        {
                            if let Some(sk) = assistant_session_key.as_deref() {
                                self.assistant_sessions.commit_turn_prompt_with_conv_key(
                                    sk,
                                    conv_key.as_deref(),
                                    &req.normalized,
                                    &assistant_avail_skills_digest,
                                    &assistant_sel_skills_digest,
                                );
                            }
                        }
                        if let Some(k) = &conv_key {
                            self.conversations.record_turn(RecordConversationTurn {
                                key: k,
                                provider,
                                profile_id: &profile_id,
                                remote_conversation_id: active_conv_id.clone(),
                                injected_refresh: include_refresh,
                                turn_tokens: usage.total_tokens,
                                had_protocol_warning: proto_attempt > 0,
                            });
                            let _ = self.thread_profiles.bind(k, provider, &profile_id);
                            let _ = self.thread_providers.bind_with_model(
                                k,
                                provider,
                                &req.normalized.model,
                            );
                        }
                        surface_guard.disarm();
                        let _ = self
                            .host
                            .release_surface(&surface.surface_id, req.retain_surface)
                            .await;
                        return Ok(TurnOutcome::ToolCalls {
                            turn_id: req.turn_id,
                            model: req.normalized.model,
                            provider,
                            profile_id,
                            conversation_id: active_conv_id,
                            calls,
                            commentary,
                            step_note,
                            extraction_source: output.extraction_source,
                            usage,
                            breakdown,
                        });
                    }
                    StrictWebResponseResult::ProtocolError { code, message, .. } => {
                        let elapsed_so_far = turn_start.elapsed().as_millis() as u64;
                        trace_attempts.push(TurnTraceAttempt {
                            attempt: proto_attempt.saturating_add(1),
                            profile_id: profile_id.clone(),
                            outcome: "protocol_error".into(),
                            error_code: Some(code),
                            extraction_source: Some(output.extraction_source.clone()),
                            message: Some(preview_text(&message, 400)),
                            elapsed_ms: elapsed_so_far,
                        });
                        let (s_action, s_reason) = resolve_session_action_and_reason(
                            initial_existing_conv_id_ref.as_deref(),
                            active_conv_id.as_deref(),
                            recovered_from_lost_conversation,
                            used_emergency_rollover,
                            session_reset_reason.as_deref(),
                        );
                        let _ = self
                            .telemetry
                            .append_response_parse(&ResponseParseLogRecord {
                                id: format!("rp_{}", Uuid::new_v4()),
                                timestamp_ms: unix_now_ms(),
                                provider,
                                profile_id: profile_id.clone(),
                                model_slug: model_slug.clone(),
                                status: "protocol_error".into(),
                                error_code: Some(code),
                                raw_response_preview: preview_text(&output.raw_response, 400),
                                raw_response_chars: output.raw_response.chars().count(),
                                category: Some(
                                    if matches!(code, WebProtocolErrorCode::CannedRefusal) {
                                        "canned_refusal".into()
                                    } else {
                                        "protocol".into()
                                    },
                                ),
                                trace_id: Some(req.turn_id.clone()),
                                raw_response: Some(output.raw_response.clone()),
                                extracted_preview: Some(preview_text(&message, 800)),
                                extracted_response: Some(message.clone()),
                                conversation_id: active_conv_id.clone(),
                                thread_id: conv_key.clone(),
                                session_action: Some(s_action.to_string()),
                                session_reset_reason: s_reason.clone(),
                                total_ms: Some(elapsed_so_far),
                                extraction_source: Some(output.extraction_source.clone()),
                                has_envelope: Some(false),
                            });

                        let is_bridge_refusal_err = is_assistant
                            && has_tool_executor
                            && !req.normalized.structured_json_output
                            && code != WebProtocolErrorCode::CannedRefusal
                            && is_bridge_capability_refusal(
                                &output.raw_response,
                                &declared_tool_names,
                            );
                        if is_bridge_refusal_err
                            && bridge_refusal_reloads_used >= 1
                            && bridge_refusal_failovers_used == 0
                            && req.explicit_profile_id.is_none()
                        {
                            if let Some(next_id) = self.failover.pick_alternate_profile_for_model(
                                provider,
                                &profile_id,
                                &model_slug,
                                preferred_profiles.as_ref(),
                                &excluded_profiles,
                                unix_now_ms(),
                            )? {
                                bridge_refusal_failovers_used += 1;
                                self.clear_conv_and_assistant_session(
                                    conv_key.as_deref(),
                                    assistant_session_key.as_deref(),
                                );
                                surface_guard.disarm();
                                let _ = self.host.release_surface(&surface.surface_id, false).await;
                                excluded_profiles.insert(profile_id.clone());
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProfileFailover {
                                            from: profile_id.clone(),
                                            to: next_id.clone(),
                                            reason: "bridge_refusal".into(),
                                        })
                                        .await;
                                }
                                failover_next = Some(next_id);
                                break;
                            }
                        }

                        // Với `CannedRefusal` trên Gemini Assistant: nếu đã reload 1 lần vẫn dính và còn profile dự phòng,
                        // chuyển thẳng sang profile mới thay vì kẹt thêm lần 3 trên cùng profile.
                        if is_assistant
                            && provider == ProviderId::Gemini
                            && code == WebProtocolErrorCode::CannedRefusal
                            && proto_attempt >= 1
                            && req.explicit_profile_id.is_none()
                            && hop + 1 < max_hops
                            && !*cancel_rx.borrow()
                        {
                            let now_ms = unix_now_ms();
                            let mut probe_excluded = excluded_profiles.clone();
                            probe_excluded.insert(profile_id.clone());
                            if let Some(next_id) = self.failover.pick_alternate_profile_for_model(
                                provider,
                                &profile_id,
                                &model_slug,
                                preferred_profiles.as_ref(),
                                &probe_excluded,
                                now_ms,
                            )? {
                                self.failover.record_soft_cooldown(
                                    provider,
                                    &profile_id,
                                    SOFT_COOLDOWN_ON_ERROR_MS,
                                    now_ms,
                                );
                                self.clear_conv_and_assistant_session(
                                    conv_key.as_deref(),
                                    assistant_session_key.as_deref(),
                                );
                                surface_guard.disarm();
                                let _ = self.host.release_surface(&surface.surface_id, false).await;
                                excluded_profiles.insert(profile_id.clone());
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProfileFailover {
                                            from: profile_id.clone(),
                                            to: next_id.clone(),
                                            reason: "canned_refusal".into(),
                                        })
                                        .await;
                                }
                                failover_next = Some(next_id);
                                break;
                            }
                        }

                        if proto_attempt < effective_max_retries {
                            let attempt_idx = proto_attempt;
                            proto_attempt += 1;
                            if let Some(tx) = &status_tx {
                                let _ = tx
                                    .send(TurnStatusEvent::ProtocolRetry {
                                        attempt: proto_attempt,
                                        code,
                                    })
                                    .await;
                            }
                            if is_assistant
                                && provider == ProviderId::Gemini
                                && code == WebProtocolErrorCode::CannedRefusal
                            {
                                force_reload_next = true;
                                let (min_ms, max_ms) = self.config.refusal_reload_backoff_ms;
                                if max_ms > 0 {
                                    let delay_ms = if max_ms > min_ms {
                                        use rand::Rng;
                                        rand::thread_rng().gen_range(min_ms..=max_ms)
                                    } else {
                                        min_ms
                                    };
                                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                }
                                current_prompt = round_prompt.clone();
                                continue;
                            }
                            if is_bridge_refusal_err {
                                if bridge_refusal_nudges_used == 0 {
                                    bridge_refusal_nudges_used += 1;
                                    current_prompt =
                                        build_assistant_bridge_refusal_retry_prompt_with_context(
                                            &declared_tool_names,
                                            Some(&output.raw_response),
                                        );
                                    continue;
                                }
                                if bridge_refusal_reloads_used == 0 {
                                    bridge_refusal_reloads_used = 1;
                                    active_conv_id = None;
                                    self.clear_conv_and_assistant_session(
                                        conv_key.as_deref(),
                                        assistant_session_key.as_deref(),
                                    );
                                    force_reload_next = true;
                                    resend_docs_next = true;
                                    session_reset_reason = Some("bridge_refusal_reload".into());
                                    let (p_rebuilt, d_rebuilt, fb_rebuilt) = compile_turn_prompt(
                                        None,
                                        true,
                                        true,
                                        &mut assistant_avail_skills_digest,
                                        &mut assistant_sel_skills_digest,
                                        &mut assistant_has_tool_errors,
                                    );
                                    current_prompt = p_rebuilt;
                                    docs = d_rebuilt;
                                    fallback_prompt = fb_rebuilt;
                                    round_prompt = current_prompt.clone();
                                    if provider == ProviderId::Gemini {
                                        let (min_ms, max_ms) =
                                            self.config.refusal_reload_backoff_ms;
                                        if max_ms > 0 {
                                            let delay_ms = if max_ms > min_ms {
                                                use rand::Rng;
                                                rand::thread_rng().gen_range(min_ms..=max_ms)
                                            } else {
                                                min_ms
                                            };
                                            tokio::time::sleep(Duration::from_millis(delay_ms))
                                                .await;
                                        }
                                    }
                                    continue;
                                }
                            }
                            if is_assistant {
                                let default_schema = serde_json::json!({ "type": "object" });
                                let structured_fmt =
                                    req.normalized.structured_json_output.then(|| {
                                        let sname = req
                                            .normalized
                                            .structured_json_schema_name
                                            .as_deref()
                                            .unwrap_or("response_schema");
                                        let schema = req
                                            .normalized
                                            .structured_json_schema
                                            .as_ref()
                                            .unwrap_or(&default_schema);
                                        (sname, schema)
                                    });
                                current_prompt = build_assistant_format_retry_prompt(
                                    code,
                                    &message,
                                    attempt_idx,
                                    None,
                                    structured_fmt,
                                    has_tool_executor,
                                );
                            } else {
                                current_prompt = build_format_retry_prompt_with_mode(
                                    code,
                                    &message,
                                    req.normalized.structured_json_output,
                                    has_tool_executor,
                                );
                            }
                            continue;
                        }

                        // Hết retry giao thức (gồm cả CannedRefusal, MissingResponseEnvelope, ...):
                        // ưu tiên failover sang profile dự phòng trước khi trả lỗi về user.
                        if req.explicit_profile_id.is_none()
                            && hop + 1 < max_hops
                            && !*cancel_rx.borrow()
                        {
                            let now_ms = unix_now_ms();
                            let mut probe_excluded = excluded_profiles.clone();
                            probe_excluded.insert(profile_id.clone());
                            if let Some(next_id) = self.failover.pick_alternate_profile_for_model(
                                provider,
                                &profile_id,
                                &model_slug,
                                preferred_profiles.as_ref(),
                                &probe_excluded,
                                now_ms,
                            )? {
                                self.failover.record_soft_cooldown(
                                    provider,
                                    &profile_id,
                                    SOFT_COOLDOWN_ON_ERROR_MS,
                                    now_ms,
                                );
                                self.clear_conv_and_assistant_session(
                                    conv_key.as_deref(),
                                    assistant_session_key.as_deref(),
                                );
                                surface_guard.disarm();
                                let _ = self.host.release_surface(&surface.surface_id, false).await;
                                excluded_profiles.insert(profile_id.clone());
                                let failover_reason = if code == WebProtocolErrorCode::CannedRefusal
                                {
                                    "canned_refusal"
                                } else {
                                    "protocol_error"
                                };
                                if let Some(tx) = &status_tx {
                                    let _ = tx
                                        .send(TurnStatusEvent::ProfileFailover {
                                            from: profile_id.clone(),
                                            to: next_id.clone(),
                                            reason: failover_reason.into(),
                                        })
                                        .await;
                                }
                                failover_next = Some(next_id);
                                break;
                            }
                        }

                        let _ = self.telemetry.write_turn_trace(&TurnTraceRecord {
                            trace_id: req.turn_id.clone(),
                            provider,
                            profile_id: profile_id.clone(),
                            model_slug: model_slug.clone(),
                            breakdown: PerformanceMetricsBreakdown {
                                acquire_ms: surface.acquire_ms,
                                cdp_connect_ms: output.timing.cdp_connect_ms,
                                model_select_ms: output.timing.model_select_ms,
                                time_to_submit_ms: output.timing.time_to_submit_ms,
                                generation_ms: output
                                    .elapsed_ms
                                    .saturating_sub(output.timing.time_to_submit_ms),
                                total_turn_ms: elapsed_so_far,
                            },
                            extraction_source: Some(output.extraction_source.clone()),
                            timestamp_ms: unix_now_ms(),
                            conversation_id: active_conv_id.clone(),
                            thread_id: conv_key.clone(),
                            session_action: Some(s_action.to_string()),
                            session_reset_reason: s_reason,
                            status: Some("protocol_error".into()),
                            has_envelope: Some(false),
                            input_tokens: Some(input_tokens as u64),
                            output_tokens: None,
                            prompt_preview: prompt_preview_for_trace.clone(),
                            raw_web_response: Some(output.raw_response.clone()),
                            extracted_response: Some(message.clone()),
                            attempts: trace_attempts.clone(),
                            steps: Vec::new(),
                        });
                        let is_poisoned_refusal =
                            code == WebProtocolErrorCode::CannedRefusal || is_bridge_refusal_err;
                        if is_poisoned_refusal {
                            self.clear_conv_and_assistant_session(
                                conv_key.as_deref(),
                                assistant_session_key.as_deref(),
                            );
                        } else if let Some(k) = &conv_key {
                            if let Some(cid) = active_conv_id.clone() {
                                self.conversations.record_turn(RecordConversationTurn {
                                    key: k,
                                    provider,
                                    profile_id: &profile_id,
                                    remote_conversation_id: Some(cid),
                                    injected_refresh: include_refresh,
                                    turn_tokens: input_tokens,
                                    had_protocol_warning: true,
                                });
                                let _ = self.thread_profiles.bind(k, provider, &profile_id);
                                let _ = self.thread_providers.bind_with_model(
                                    k,
                                    provider,
                                    &req.normalized.model,
                                );
                            }
                        }
                        surface_guard.disarm();
                        let _ = self
                            .host
                            .release_surface(&surface.surface_id, req.retain_surface)
                            .await;
                        return Err(HubError::Protocol { code, message });
                    }
                }
            }

            if let Some(next_id) = failover_next {
                profile_id = next_id;
                self.update_live_turn_profile(&req.turn_id, &profile_id);
                continue;
            }
            break;
        }

        let err = HubError::Upstream(
            "Không hoàn tất được lượt chạy sau khi đã thử hết profile dự phòng".to_string(),
        );
        self.record_failure(
            &req.turn_id,
            provider,
            &profile_id,
            &model_slug,
            turn_start.elapsed().as_millis() as u64,
            &err,
            conv_key.as_deref(),
            None,
            None,
            Some("failover_exhausted"),
            &trace_attempts,
        );
        Err(err)
    }

    fn profile_semaphore(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Arc<tokio::sync::Semaphore> {
        let cap = self.max_concurrent_turns_per_profile();
        let key = (provider, profile_id.trim().to_ascii_lowercase());
        if let Ok(mut map) = self.profile_semaphores.lock() {
            return map
                .entry(key)
                .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(cap)))
                .clone();
        }
        Arc::new(tokio::sync::Semaphore::new(cap))
    }

    fn pick_profile(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
    ) -> Result<String, HubError> {
        self.pick_profile_for_model(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            None,
        )
    }

    fn pick_profile_for_model_preferring_idle(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        preferred_profiles: Option<&HashSet<String>>,
    ) -> Result<String, HubError> {
        let resolution = self.failover.resolve_initial_profile_preferring_idle(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            preferred_profiles,
            unix_now_ms(),
        )?;
        resolution.profile_id.ok_or_else(|| HubError::AuthRequired {
            provider,
            profile_id: "none".to_string(),
            message: format!(
                "Chưa có profile {provider} khả dụng (chưa đăng nhập, đang Paused hoặc đang cooldown). Hãy chạy: codex-hub profiles login {} main",
                provider.as_slug()
            ),
        })
    }

    fn pick_profile_for_model(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        preferred_profiles: Option<&HashSet<String>>,
    ) -> Result<String, HubError> {
        let resolution = self.failover.resolve_initial_profile_with_candidates(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            preferred_profiles,
            unix_now_ms(),
        )?;
        resolution.profile_id.ok_or_else(|| HubError::AuthRequired {
            provider,
            profile_id: "none".to_string(),
            message: format!(
                "Chưa có profile {provider} khả dụng (chưa đăng nhập, đang Paused hoặc đang cooldown). Hãy chạy: codex-hub profiles login {} main",
                provider.as_slug()
            ),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_success(
        &self,
        trace_id: &str,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        breakdown: &PerformanceMetricsBreakdown,
        usage: TokenUsageEstimate,
        extraction_source: &str,
        raw_response: &str,
        extracted: &str,
        has_envelope: bool,
        conversation_id: Option<&str>,
        thread_id: Option<&str>,
        session_action: Option<&str>,
        session_reset_reason: Option<&str>,
        prompt_preview: Option<&str>,
        attempts: &[TurnTraceAttempt],
    ) {
        let now_ms = unix_now_ms();
        let trace = TurnTraceRecord {
            trace_id: trace_id.to_string(),
            provider,
            profile_id: profile_id.to_string(),
            model_slug: model_slug.to_string(),
            breakdown: breakdown.clone(),
            extraction_source: Some(extraction_source.to_string()),
            timestamp_ms: now_ms,
            conversation_id: conversation_id.map(ToOwned::to_owned),
            thread_id: thread_id.map(ToOwned::to_owned),
            session_action: session_action.map(ToOwned::to_owned),
            session_reset_reason: session_reset_reason.map(ToOwned::to_owned),
            status: Some("ok".into()),
            has_envelope: Some(has_envelope),
            input_tokens: Some(usage.input_tokens as u64),
            output_tokens: Some(usage.output_tokens as u64),
            prompt_preview: prompt_preview.map(ToOwned::to_owned),
            raw_web_response: Some(raw_response.to_string()),
            extracted_response: Some(extracted.to_string()),
            attempts: attempts.to_vec(),
            steps: Vec::new(),
        };
        let _ = self.telemetry.append_performance(&trace);
        let _ = self.telemetry.write_turn_trace(&trace);
        let _ = self.limits.clear_blocked_if_present(provider, profile_id);
        let _ = hub_browser_host::ProfileStore::new(self.telemetry.hub_home())
            .touch_last_used(provider, profile_id);
        let _ = self
            .telemetry
            .append_response_parse(&ResponseParseLogRecord {
                id: format!("rp_{}", Uuid::new_v4()),
                timestamp_ms: now_ms,
                provider,
                profile_id: profile_id.to_string(),
                model_slug: model_slug.to_string(),
                status: "ok".into(),
                error_code: None,
                raw_response_preview: preview_text(raw_response, 400),
                raw_response_chars: raw_response.chars().count(),
                category: Some("response".into()),
                trace_id: Some(trace_id.to_string()),
                raw_response: Some(raw_response.to_string()),
                extracted_preview: Some(preview_text(extracted, 800)),
                extracted_response: Some(extracted.to_string()),
                conversation_id: conversation_id.map(ToOwned::to_owned),
                thread_id: thread_id.map(ToOwned::to_owned),
                session_action: session_action.map(ToOwned::to_owned),
                session_reset_reason: session_reset_reason.map(ToOwned::to_owned),
                total_ms: Some(breakdown.total_turn_ms),
                extraction_source: Some(extraction_source.to_string()),
                has_envelope: Some(has_envelope),
            });
    }

    /// Ghi lỗi pre-flight / validation từ tầng HTTP API vào Diagnostics (`response-parse.jsonl`).
    pub fn record_preflight_diagnostic(
        &self,
        provider: ProviderId,
        profile_id: Option<&str>,
        model_slug: &str,
        category: &str,
        message: &str,
    ) {
        let now_ms = unix_now_ms();
        let pid = profile_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("none");
        let slug = if model_slug.trim().is_empty() {
            "unknown"
        } else {
            model_slug.trim()
        };
        let trace_id = format!("pre_{}", Uuid::new_v4());
        let _ = self
            .telemetry
            .append_response_parse(&ResponseParseLogRecord {
                id: format!("rp_{}", Uuid::new_v4()),
                timestamp_ms: now_ms,
                provider,
                profile_id: pid.to_string(),
                model_slug: slug.to_string(),
                status: "error".into(),
                error_code: None,
                raw_response_preview: preview_text(message, 400),
                raw_response_chars: message.chars().count(),
                category: Some(category.to_string()),
                trace_id: Some(trace_id),
                raw_response: Some(message.to_string()),
                extracted_preview: Some(preview_text(message, 800)),
                extracted_response: Some(message.to_string()),
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: Some("preflight_validation".into()),
                total_ms: Some(0),
                extraction_source: None,
                has_envelope: Some(false),
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn record_media_success(
        &self,
        trace_id: &str,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        category: &str,
        extraction_source: &str,
        acquire_ms: u64,
        total_ms: u64,
        summary: &str,
        prompt_preview: Option<&str>,
        attempts: &[TurnTraceAttempt],
    ) {
        let now_ms = unix_now_ms();
        let trace = TurnTraceRecord {
            trace_id: trace_id.to_string(),
            provider,
            profile_id: profile_id.to_string(),
            model_slug: model_slug.to_string(),
            breakdown: PerformanceMetricsBreakdown {
                acquire_ms,
                cdp_connect_ms: 0,
                model_select_ms: 0,
                time_to_submit_ms: acquire_ms,
                generation_ms: total_ms.saturating_sub(acquire_ms),
                total_turn_ms: total_ms,
            },
            extraction_source: Some(extraction_source.to_string()),
            timestamp_ms: now_ms,
            conversation_id: None,
            thread_id: None,
            session_action: None,
            session_reset_reason: None,
            status: Some("ok".into()),
            has_envelope: Some(false),
            input_tokens: None,
            output_tokens: None,
            prompt_preview: prompt_preview.map(ToOwned::to_owned),
            raw_web_response: Some(summary.to_string()),
            extracted_response: Some(summary.to_string()),
            attempts: attempts.to_vec(),
            steps: Vec::new(),
        };
        let _ = self.telemetry.append_performance(&trace);
        let _ = self.telemetry.write_turn_trace(&trace);
        let _ = self.limits.clear_blocked_if_present(provider, profile_id);
        let _ = hub_browser_host::ProfileStore::new(self.telemetry.hub_home())
            .touch_last_used(provider, profile_id);
        let _ = self
            .telemetry
            .append_response_parse(&ResponseParseLogRecord {
                id: format!("rp_{}", Uuid::new_v4()),
                timestamp_ms: now_ms,
                provider,
                profile_id: profile_id.to_string(),
                model_slug: model_slug.to_string(),
                status: "ok".into(),
                error_code: None,
                raw_response_preview: preview_text(summary, 400),
                raw_response_chars: summary.chars().count(),
                category: Some(category.to_string()),
                trace_id: Some(trace_id.to_string()),
                raw_response: Some(summary.to_string()),
                extracted_preview: Some(preview_text(summary, 800)),
                extracted_response: Some(summary.to_string()),
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: None,
                total_ms: Some(total_ms),
                extraction_source: Some(extraction_source.to_string()),
                has_envelope: Some(false),
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn record_media_failure(
        &self,
        trace_id: &str,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        media_category: &str,
        total_ms: u64,
        err: &HubError,
        prompt_preview: Option<&str>,
        attempts: &[TurnTraceAttempt],
    ) {
        let msg = err.to_string();
        let (status, category) = match err {
            HubError::QuotaExhausted { .. } => ("blocked", "quota"),
            HubError::SafeguardBlocked { .. } => ("blocked", "blocked"),
            HubError::AuthRequired { .. } => ("error", "auth"),
            _ if hub_browser_host::is_unusual_traffic_summary(&msg) => ("blocked", "blocked"),
            _ => ("error", media_category),
        };
        if status == "blocked" && category == "blocked" {
            let _ = self
                .limits
                .record_blocked(provider, profile_id, &preview_text(&msg, 240));
        }
        let now_ms = unix_now_ms();
        let trace = TurnTraceRecord {
            trace_id: trace_id.to_string(),
            provider,
            profile_id: profile_id.to_string(),
            model_slug: model_slug.to_string(),
            breakdown: PerformanceMetricsBreakdown {
                total_turn_ms: total_ms,
                ..PerformanceMetricsBreakdown::default()
            },
            extraction_source: None,
            timestamp_ms: now_ms,
            conversation_id: None,
            thread_id: None,
            session_action: None,
            session_reset_reason: None,
            status: Some(status.into()),
            has_envelope: Some(false),
            input_tokens: None,
            output_tokens: None,
            prompt_preview: prompt_preview.map(ToOwned::to_owned),
            raw_web_response: Some(msg.clone()),
            extracted_response: Some(msg.clone()),
            attempts: if attempts.is_empty() {
                vec![TurnTraceAttempt {
                    attempt: 1,
                    profile_id: profile_id.to_string(),
                    outcome: status.into(),
                    error_code: None,
                    extraction_source: None,
                    message: Some(preview_text(&msg, 400)),
                    elapsed_ms: total_ms,
                }]
            } else {
                attempts.to_vec()
            },
            steps: Vec::new(),
        };
        let _ = self.telemetry.append_performance(&trace);
        let _ = self.telemetry.write_turn_trace(&trace);
        let _ = self
            .telemetry
            .append_response_parse(&ResponseParseLogRecord {
                id: format!("rp_{}", Uuid::new_v4()),
                timestamp_ms: now_ms,
                provider,
                profile_id: profile_id.to_string(),
                model_slug: model_slug.to_string(),
                status: status.into(),
                error_code: None,
                raw_response_preview: preview_text(&msg, 400),
                raw_response_chars: msg.chars().count(),
                category: Some(category.into()),
                trace_id: Some(trace_id.to_string()),
                raw_response: Some(msg.clone()),
                extracted_preview: Some(preview_text(&msg, 800)),
                extracted_response: Some(msg),
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: None,
                total_ms: Some(total_ms),
                extraction_source: None,
                has_envelope: Some(false),
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn record_failure(
        &self,
        trace_id: &str,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        total_ms: u64,
        err: &HubError,
        thread_id: Option<&str>,
        conversation_id: Option<&str>,
        session_action: Option<&str>,
        session_reset_reason: Option<&str>,
        prior_attempts: &[TurnTraceAttempt],
    ) {
        let msg = err.to_string();
        let (status, category) = match err {
            HubError::QuotaExhausted { .. } => ("blocked", "quota"),
            HubError::SafeguardBlocked { .. } => ("blocked", "blocked"),
            HubError::AuthRequired { .. } => ("error", "auth"),
            _ if hub_browser_host::is_unusual_traffic_summary(&msg) => ("blocked", "blocked"),
            _ => ("error", "browser"),
        };
        if status == "blocked" && category == "blocked" {
            let _ = self
                .limits
                .record_blocked(provider, profile_id, &preview_text(&msg, 240));
        }
        let now_ms = unix_now_ms();
        let _ = self.telemetry.write_turn_trace(&TurnTraceRecord {
            trace_id: trace_id.to_string(),
            provider,
            profile_id: profile_id.to_string(),
            model_slug: model_slug.to_string(),
            breakdown: PerformanceMetricsBreakdown {
                total_turn_ms: total_ms,
                ..PerformanceMetricsBreakdown::default()
            },
            extraction_source: None,
            timestamp_ms: now_ms,
            conversation_id: conversation_id.map(ToOwned::to_owned),
            thread_id: thread_id.map(ToOwned::to_owned),
            session_action: session_action.map(ToOwned::to_owned),
            session_reset_reason: session_reset_reason.map(ToOwned::to_owned),
            status: Some(status.into()),
            has_envelope: Some(false),
            input_tokens: None,
            output_tokens: None,
            prompt_preview: None,
            raw_web_response: Some(msg.clone()),
            extracted_response: Some(msg.clone()),
            attempts: {
                let mut attempts = prior_attempts.to_vec();
                attempts.push(TurnTraceAttempt {
                    attempt: attempts.len().saturating_add(1) as u8,
                    profile_id: profile_id.to_string(),
                    outcome: status.into(),
                    error_code: None,
                    extraction_source: None,
                    message: Some(preview_text(&msg, 400)),
                    elapsed_ms: total_ms,
                });
                attempts
            },
            steps: Vec::new(),
        });
        let _ = self
            .telemetry
            .append_response_parse(&ResponseParseLogRecord {
                id: format!("rp_{}", Uuid::new_v4()),
                timestamp_ms: now_ms,
                provider,
                profile_id: profile_id.to_string(),
                model_slug: model_slug.to_string(),
                status: status.into(),
                error_code: None,
                raw_response_preview: preview_text(&msg, 400),
                raw_response_chars: msg.chars().count(),
                category: Some(category.into()),
                trace_id: Some(trace_id.to_string()),
                raw_response: Some(msg.clone()),
                extracted_preview: Some(preview_text(&msg, 800)),
                extracted_response: Some(msg),
                conversation_id: conversation_id.map(ToOwned::to_owned),
                thread_id: thread_id.map(ToOwned::to_owned),
                session_action: session_action.map(ToOwned::to_owned),
                session_reset_reason: session_reset_reason.map(ToOwned::to_owned),
                total_ms: Some(total_ms),
                extraction_source: None,
                has_envelope: Some(false),
            });
    }
}

fn validate_assistant_tool_calls(
    calls: &[StrictWebToolCall],
    tools: &[NormalizedTool],
) -> Option<(String, WebProtocolErrorCode, String)> {
    if tools.is_empty() {
        return None;
    }
    let visible: Vec<&NormalizedTool> = tools
        .iter()
        .filter(|t| !is_hidden_assistant_tool(t))
        .collect();
    if visible.is_empty() {
        return None;
    }
    for call in calls {
        let raw_name = call.name.trim();
        let bare_call = raw_name.strip_prefix("functions.").unwrap_or(raw_name);
        if bare_call.eq_ignore_ascii_case("tools.describe")
            || bare_call.eq_ignore_ascii_case("skills.describe")
        {
            continue;
        }
        let found = visible.iter().find(|t| {
            let ident = t.identity();
            let qual = ident.qualified_name.trim();
            let bare_tool = qual.strip_prefix("functions.").unwrap_or(qual);
            qual.eq_ignore_ascii_case(raw_name)
                || ident.name.eq_ignore_ascii_case(raw_name)
                || bare_tool.eq_ignore_ascii_case(bare_call)
        });
        let Some(matched) = found else {
            return Some((
                raw_name.to_string(),
                WebProtocolErrorCode::UnknownTool,
                format!("Công cụ `{raw_name}` không có trong danh sách hiện tại."),
            ));
        };
        if let NormalizedTool::Function(f) = matched {
            if let Some(required) = f
                .raw_parameters
                .get("required")
                .and_then(serde_json::Value::as_array)
            {
                let args_obj = call.arguments.as_object();
                let missing: Vec<&str> = required
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .filter(|req_key| {
                        args_obj.is_none_or(|m| !m.contains_key(*req_key) || m[*req_key].is_null())
                    })
                    .collect();
                if !missing.is_empty() {
                    return Some((
                        matched.identity().qualified_name.clone(),
                        WebProtocolErrorCode::InvalidToolCall,
                        format!(
                            "Công cụ `{}` thiếu tham số bắt buộc: {}.",
                            matched.identity().qualified_name,
                            missing.join(", ")
                        ),
                    ));
                }
            }
        }
    }
    None
}

fn is_retryable_image_failover_error(err: &HubError) -> bool {
    matches!(
        err,
        HubError::Upstream(_) | HubError::BrowserIdleTimeout { .. }
    )
}

fn is_retryable_speech_failover_error(err: &HubError) -> bool {
    if matches!(err, HubError::BrowserHardTimeout { .. }) {
        return true;
    }
    if let HubError::Upstream(msg) = err {
        let lower = msg.to_ascii_lowercase();
        if lower.contains("webview 60s limit") {
            return false;
        }
        return [
            "connection interrupted",
            "http status code: 403",
            "http status code:403",
            "permission denied",
            "failed to generate content",
            "transient_stopped_without_audio",
        ]
        .iter()
        .any(|s| lower.contains(s));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use hub_browser_host::{FailoverSettings, ProfileStore};
    use hub_core::{AcquiredSurfaceDescriptor, WebTextTurnOutput};
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::AtomicUsize;

    struct DummyHost;
    #[async_trait]
    impl BrowserSurfaceHost for DummyHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: format!("surf-{}", req.profile_id),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 5,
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

    struct QuotaThenOkAdapter {
        calls: AtomicUsize,
    }
    #[async_trait]
    impl WebTextTurnProvider for QuotaThenOkAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            surface: &AcquiredSurfaceDescriptor,
            _input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Gemini,
                    profile_id: surface.profile_id.clone(),
                    reset_at: Some("18:00".into()),
                    message: "Limit reached".into(),
                });
            }
            Ok(WebTextTurnOutput {
                raw_response: "[[RESP]]Thành công trên profile dự phòng![[/RESP]]".into(),
                conversation_id: Some("conv123456".into()),
                extraction_source: "clipboard-copy".into(),
                elapsed_ms: 12,
                timing: Default::default(),
            })
        }
    }

    struct RetryProtocolAdapter {
        calls: AtomicUsize,
    }
    #[async_trait]
    impl WebTextTurnProvider for RetryProtocolAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let raw = if n == 0 {
                "[[CALL]]{bad json[[/CALL]]"
            } else {
                "[[RESP]][[CALL]]{\"name\":\"shell_command\",\"arguments\":{\"command\":\"ls\"}}[[/CALL]][[/RESP]]"
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("conv999999".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 8,
                timing: Default::default(),
            })
        }
    }

    fn build_engine(tmp: &std::path::Path, adapter: Arc<dyn WebTextTurnProvider>) -> WebTurnEngine {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(adapter);
        engine
    }

    #[tokio::test]
    async fn fails_over_on_quota_and_writes_telemetry_logs() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-fo-{}", Uuid::new_v4()));
        let engine = build_engine(
            &tmp,
            Arc::new(QuotaThenOkAdapter {
                calls: AtomicUsize::new(0),
            }),
        );

        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "Chào bạn!"
        }))
        .expect("normalize");

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-fo-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Api,
                },
                None,
            )
            .await
            .expect("turn ok");

        match out {
            TurnOutcome::FinalAnswer {
                profile_id,
                content,
                ..
            } => {
                assert_eq!(profile_id, "p2");
                assert!(content.contains("dự phòng"));
            }
            _ => panic!("kỳ vọng FinalAnswer"),
        }

        assert!(engine.telemetry().performance_log_path().is_file());
        assert!(engine.telemetry().response_parse_log_path().is_file());
        assert!(engine
            .telemetry()
            .turn_traces_dir()
            .join("t-fo-1.json")
            .is_file());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn retries_once_on_protocol_error_and_parses_tool_calls() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-pr-{}", Uuid::new_v4()));
        let engine = build_engine(
            &tmp,
            Arc::new(RetryProtocolAdapter {
                calls: AtomicUsize::new(0),
            }),
        );

        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "Liệt kê file"
        }))
        .expect("normalize");

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-pr-1".into(),
                    normalized,
                    explicit_profile_id: Some("p1".into()),
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Api,
                },
                None,
            )
            .await
            .expect("turn ok");

        match out {
            TurnOutcome::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "shell_command");
            }
            _ => panic!("kỳ vọng ToolCalls"),
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn synthesizes_local_thread_title_without_calling_adapter() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-title-{}", Uuid::new_v4()));
        struct PanicIfCalled;
        #[async_trait]
        impl WebTextTurnProvider for PanicIfCalled {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                panic!("không được gọi adapter khi local_thread_title_synthesis khớp");
            }
        }
        let engine = build_engine(&tmp, Arc::new(PanicIfCalled));
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "Generate a concise title for this conversation.\nPrompt: Sửa lỗi hiển thị bảng Monitoring"
        }))
        .expect("normalize");

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-title-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: false,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Api,
                },
                None,
            )
            .await
            .expect("title ok");

        match out {
            TurnOutcome::FinalAnswer {
                extraction_source,
                profile_id,
                content,
                breakdown,
                ..
            } => {
                assert_eq!(extraction_source, "local-thread-title");
                assert_eq!(profile_id, "local");
                assert_eq!(breakdown.total_turn_ms, 0);
                assert!(content.contains("Sửa lỗi hiển thị"));
            }
            _ => panic!("kỳ vọng FinalAnswer cho thread_title"),
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn caches_limits_refresh_and_bypasses_when_forced() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-limcache-{}", Uuid::new_v4()));
        struct CountingLimitProvider {
            calls: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl UsageLimitProvider for CountingLimitProvider {
            async fn check_usage_limit(
                &self,
                surface: &AcquiredSurfaceDescriptor,
            ) -> Result<ProfileUsageSnapshot, HubError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(ProfileUsageSnapshot {
                    provider: surface.provider,
                    profile_id: surface.profile_id.clone(),
                    plan_name: Some("Pro".into()),
                    exhausted: false,
                    reset_at: None,
                    summary: format!("scan #{n}"),
                    reset_at_ms: None,
                    buckets: Vec::new(),
                    source_url: None,
                    source_kind: None,
                    scope_note: None,
                    provider_updated_text: None,
                    last_error: None,
                })
            }
        }
        struct NoopText;
        #[async_trait]
        impl WebTextTurnProvider for NoopText {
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
                unreachable!()
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let engine = build_engine(&tmp, Arc::new(NoopText));
        engine.register_usage_limit(
            ProviderId::Gemini,
            Arc::new(CountingLimitProvider {
                calls: calls.clone(),
            }),
        );

        let first = engine
            .refresh_limits_with_options(ProviderId::Gemini, Some("p1"), false)
            .await
            .expect("first");
        assert_eq!(first.summary, "scan #1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Lần 2 trong vòng 15 phút -> trả cache, KHÔNG gọi adapter.
        let cached = engine
            .refresh_limits_with_options(ProviderId::Gemini, Some("p1"), false)
            .await
            .expect("cached");
        assert!(cached.summary.contains("scan #1"));
        assert!(cached.summary.contains("(cached)"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Force = true -> quét mới thật sự.
        let forced = engine
            .refresh_limits_with_options(ProviderId::Gemini, Some("p1"), true)
            .await
            .expect("forced");
        assert_eq!(forced.summary, "scan #2");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn serializes_concurrent_turns_on_same_profile_but_allows_parallel_across_profiles() {
        struct SlowAdapter {
            active: Arc<AtomicUsize>,
            max_seen: Arc<AtomicUsize>,
            delay_ms: u64,
        }
        #[async_trait]
        impl WebTextTurnProvider for SlowAdapter {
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
                let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = self.max_seen.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
                self.active.fetch_sub(1, Ordering::SeqCst);
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]OK[[/RESP]]".into(),
                    conversation_id: None,
                    extraction_source: "mock".into(),
                    elapsed_ms: self.delay_ms,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-queue-{}", Uuid::new_v4()));
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(build_engine(
            &tmp,
            Arc::new(SlowAdapter {
                active: active.clone(),
                max_seen: max_seen.clone(),
                delay_ms: 150,
            }),
        ));

        let mk_req = |tid: &str, profile: &str| TurnExecutionRequest {
            turn_id: tid.into(),
            normalized: hub_protocol::CodexPayloadNormalizer::normalize(&json!({
                "model": "gemini/auto",
                "input": "ping"
            }))
            .expect("norm"),
            explicit_profile_id: Some(profile.into()),
            reasoning_effort: None,
            retain_surface: false,
            raw_passthrough: false,
            project_root: None,
            client_type: TurnClientType::Codex,
        };

        // Cùng profile p1 -> xếp hàng tuần tự (max_seen == 1).
        let (e1, e2) = (Arc::clone(&engine), Arc::clone(&engine));
        let (r1, r2) = tokio::join!(
            e1.execute_turn(mk_req("t1", "p1"), None),
            e2.execute_turn(mk_req("t2", "p1"), None),
        );
        assert!(r1.is_ok() && r2.is_ok());
        assert_eq!(max_seen.load(Ordering::SeqCst), 1);

        // Khác profile (p1 & p2) -> chạy song song (max_seen == 2).
        max_seen.store(0, Ordering::SeqCst);
        let (e1, e2) = (Arc::clone(&engine), Arc::clone(&engine));
        let (r1, r2) = tokio::join!(
            e1.execute_turn(mk_req("t3", "p1"), None),
            e2.execute_turn(mk_req("t4", "p2"), None),
        );
        assert!(r1.is_ok() && r2.is_ok());
        assert_eq!(max_seen.load(Ordering::SeqCst), 2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn cancels_queued_turn_while_waiting_for_profile_slot() {
        struct HoldAdapter;
        #[async_trait]
        impl WebTextTurnProvider for HoldAdapter {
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
                tokio::time::sleep(Duration::from_secs(10)).await;
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]late[[/RESP]]".into(),
                    conversation_id: None,
                    extraction_source: "mock".into(),
                    elapsed_ms: 0,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eng-qcancel-{}", Uuid::new_v4()));
        let engine = Arc::new(build_engine(&tmp, Arc::new(HoldAdapter)));
        let mk_req = |tid: &str| TurnExecutionRequest {
            turn_id: tid.into(),
            normalized: hub_protocol::CodexPayloadNormalizer::normalize(&json!({
                "model": "gemini/auto",
                "input": "wait"
            }))
            .expect("norm"),
            explicit_profile_id: Some("p1".into()),
            reasoning_effort: None,
            retain_surface: false,
            raw_passthrough: false,
            project_root: None,
            client_type: TurnClientType::Api,
        };

        let mut rx = engine.subscribe_live_turns();
        let e1 = Arc::clone(&engine);
        let t1 = tokio::spawn(async move { e1.execute_turn(mk_req("hold-1"), None).await });
        tokio::time::sleep(Duration::from_millis(40)).await;

        let e2 = Arc::clone(&engine);
        let t2 = tokio::spawn(async move { e2.execute_turn(mk_req("queued-2"), None).await });
        tokio::time::sleep(Duration::from_millis(40)).await;

        let snap = engine.snapshot_live_turns();
        assert_eq!(snap.len(), 2);
        let first = snap.iter().find(|x| x.turn_id == "hold-1").expect("hold-1");
        let second = snap
            .iter()
            .find(|x| x.turn_id == "queued-2")
            .expect("queued-2");
        assert_eq!(first.state, LiveTurnPhase::Navigating);
        assert_eq!(first.queue_position, None);
        assert_eq!(second.state, LiveTurnPhase::Queued);
        assert_eq!(second.queue_position, Some(1));

        let mut saw_update = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, LiveTurnEvent::Updated { .. }) {
                saw_update = true;
            }
        }
        assert!(saw_update);

        assert!(engine.cancel_turn("queued-2"));
        let res2 = tokio::time::timeout(Duration::from_millis(500), t2)
            .await
            .expect("queued turn phải hủy nhanh")
            .expect("join ok");
        assert!(res2.is_err());

        let _ = engine.cancel_turn("hold-1");
        let _ = tokio::time::timeout(Duration::from_millis(500), t1).await;
        assert!(engine.snapshot_live_turns().is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn codex_turn_receives_personalization_skills_dev_rules_env_and_images() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-ctx-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        fs::write(
            tmp.join("personalization.json"),
            r#"{"userName":"Huy","preferredLanguage":"vi","tone":"concise","customInstructions":"Ưu tiên code gọn.","memoryHint":"Đang phát triển codex-hub-rs","memoryEnabled":true}"#,
        )
        .expect("write personalization");
        let skill_dir = tmp.join("skills").join("my-check");
        fs::create_dir_all(&skill_dir).expect("mkdir skill");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: my-check\ndescription: Kiểm tra dự án.\n---\n# Quy trình kiểm tra\nChạy cargo test.",
        )
        .expect("write skill");

        struct CaptureAdapter {
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for CaptureAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                if let Ok(mut g) = self.captured.lock() {
                    g.push(input);
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]OK[[/RESP]]".into(),
                    conversation_id: Some("conv-ctx-1".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        );
        engine.register_text_provider(Arc::new(CaptureAdapter {
            captured: Arc::clone(&captured),
        }));

        let payload = serde_json::json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "codex-ctx-thread" },
            "input": [
                {
                    "role": "developer",
                    "content": "Luôn commit bằng tiếng Việt.\n<environment_context><cwd>/Users/demo/app</cwd><shell>zsh</shell></environment_context>"
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "Dùng $my-check xem ảnh lỗi giúp mình" },
                        { "type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo=" }
                    ]
                }
            ]
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let _ = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-ctx-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Codex,
                },
                None,
            )
            .await
            .expect("turn ok");

        let items = captured.lock().unwrap().clone();
        assert_eq!(items.len(), 1);
        let p = &items[0].prompt;
        assert!(p.contains("[HÌNH ẢNH ĐÍNH KÈM]"));
        assert!(p.contains("Môi trường làm việc:"));
        assert!(p.contains("/Users/demo/app"));
        assert!(p.contains("Luôn commit bằng tiếng Việt."));
        assert!(p.contains("[CÁ NHÂN HÓA]"));
        assert!(p.contains("Người dùng: Huy."));
        assert!(p.contains("`my-check`"));
        assert!(p.contains("Quy trình kiểm tra"));
        assert_eq!(items[0].documents.len(), 1);
        assert_eq!(items[0].documents[0].kind.as_deref(), Some("input_image"));
        assert_eq!(items[0].documents[0].mime_type, "image/png");
        assert!(!items[0].documents[0].bytes.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn updates_window_mode_dynamically_and_records_blocked_limit_check() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-engine-mode-{}", uuid::Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Claude, "main", Some("Main"))
            .expect("create profile");
        profiles
            .set_auth_status(
                ProviderId::Claude,
                "main",
                hub_browser_host::ProfileAuthStatus::SignedIn,
            )
            .expect("sign in");

        struct BlockedLimitProvider;
        #[async_trait::async_trait]
        impl UsageLimitProvider for BlockedLimitProvider {
            async fn check_usage_limit(
                &self,
                _surface: &hub_core::AcquiredSurfaceDescriptor,
            ) -> Result<ProfileUsageSnapshot, HubError> {
                Err(HubError::SafeguardBlocked {
                    provider: ProviderId::Claude,
                    message: "Claude đang bị Cloudflare chặn xác minh".into(),
                })
            }
        }

        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits.clone(),
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        );
        assert_eq!(engine.window_mode(), BrowserWindowMode::HeadlessNew);
        engine.set_window_mode(BrowserWindowMode::Headed);
        assert_eq!(engine.window_mode(), BrowserWindowMode::Headed);
        engine.set_window_mode(BrowserWindowMode::HeadlessNew);
        assert_eq!(engine.window_mode(), BrowserWindowMode::HeadlessNew);

        engine.register_usage_limit(ProviderId::Claude, Arc::new(BlockedLimitProvider));
        let err = engine
            .refresh_limits_with_options(ProviderId::Claude, Some("main"), true)
            .await
            .expect_err("should fail blocked");
        assert!(matches!(err, HubError::SafeguardBlocked { .. }));

        let rec = limits
            .get_record(ProviderId::Claude, "main")
            .expect("get record")
            .expect("record exists");
        assert_eq!(rec.status, LimitStatus::Blocked);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn claude_exhausted_limit_refresh_records_wildcard_cooldown_and_skips_in_routing() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-claude-lim-route-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        for id in ["p1", "p2"] {
            profiles
                .create_profile(ProviderId::Claude, id, Some(id))
                .expect("create");
            profiles
                .set_auth_status(
                    ProviderId::Claude,
                    id,
                    hub_browser_host::ProfileAuthStatus::SignedIn,
                )
                .expect("signin");
        }

        struct ExhaustedClaudeLimit;
        #[async_trait::async_trait]
        impl UsageLimitProvider for ExhaustedClaudeLimit {
            async fn check_usage_limit(
                &self,
                surface: &hub_core::AcquiredSurfaceDescriptor,
            ) -> Result<ProfileUsageSnapshot, HubError> {
                Ok(ProfileUsageSnapshot {
                    provider: ProviderId::Claude,
                    profile_id: surface.profile_id.clone(),
                    plan_name: Some("Claude Web".into()),
                    exhausted: true,
                    reset_at: Some("until tomorrow at 3:50 AM".into()),
                    summary: "You are out of free messages until tomorrow at 3:50 AM".into(),
                    reset_at_ms: None,
                    buckets: vec![hub_core::UsageLimitBucket {
                        id: "claude_usage".into(),
                        label: "Claude usage limit".into(),
                        percent_used: Some(100),
                        used_text: Some("100% used".into()),
                        remaining_text: Some("0% left".into()),
                        reset_at_ms: None,
                        reset_text: Some("until tomorrow at 3:50 AM".into()),
                        severity: "exhausted".into(),
                    }],
                    source_url: Some("https://claude.ai/new".into()),
                    source_kind: Some("dom".into()),
                    scope_note: None,
                    provider_updated_text: None,
                    last_error: None,
                })
            }
        }

        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover.clone(),
            limits.clone(),
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        );
        engine.register_usage_limit(ProviderId::Claude, Arc::new(ExhaustedClaudeLimit));

        let now_before = unix_now_ms();
        engine
            .refresh_limits_with_options(ProviderId::Claude, Some("p1"), true)
            .await
            .expect("refresh ok");

        let rec = limits
            .get_record(ProviderId::Claude, "p1")
            .expect("get")
            .expect("exists");
        assert_eq!(rec.status, LimitStatus::Exhausted);
        assert!(rec.reset_at_ms.is_some_and(|ts| ts > now_before));
        assert!(rec
            .model_cooldowns
            .get("*")
            .is_some_and(|&ts| ts > now_before));
        assert!(rec.buckets[0].reset_at_ms.is_some_and(|ts| ts > now_before));

        let resolution = failover
            .resolve_initial_profile(
                ProviderId::Claude,
                "claude-sonnet-5-6",
                None,
                Some("p1"),
                unix_now_ms(),
            )
            .expect("resolve");
        assert_eq!(resolution.profile_id.as_deref(), Some("p2"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn speech_respects_window_mode_and_marks_unauth_profile_signed_out() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tts-mode-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        for id in ["acc_a", "acc_b"] {
            profiles
                .create_profile(ProviderId::AiStudio, id, Some(id))
                .expect("create profile");
            profiles
                .set_auth_status(
                    ProviderId::AiStudio,
                    id,
                    hub_browser_host::ProfileAuthStatus::SignedIn,
                )
                .expect("sign in");
        }

        struct RecordingSpeechHost {
            modes: Mutex<Vec<(String, BrowserWindowMode)>>,
        }
        #[async_trait]
        impl BrowserSurfaceHost for RecordingSpeechHost {
            async fn acquire_surface(
                &self,
                req: SurfaceAcquireRequest,
            ) -> Result<AcquiredSurfaceDescriptor, HubError> {
                Ok(AcquiredSurfaceDescriptor {
                    surface_id: format!("surf-{}", req.profile_id),
                    provider: req.provider,
                    profile_id: req.profile_id,
                    cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                    target_url: "about:blank".into(),
                    reused: false,
                    acquire_ms: 5,
                })
            }
            async fn acquire_chrome_surface(
                &self,
                req: SurfaceAcquireRequest,
                initial_url: Option<&str>,
            ) -> Result<AcquiredSurfaceDescriptor, HubError> {
                self.modes
                    .lock()
                    .expect("lock modes")
                    .push((req.profile_id.clone(), req.mode));
                Ok(AcquiredSurfaceDescriptor {
                    surface_id: format!("chrome-{}", req.profile_id),
                    provider: req.provider,
                    profile_id: req.profile_id,
                    cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                    target_url: initial_url.unwrap_or("about:blank").to_string(),
                    reused: false,
                    acquire_ms: 5,
                })
            }
            async fn release_surface(
                &self,
                _surface_id: &str,
                _retain: bool,
            ) -> Result<(), HubError> {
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

        struct UnauthOnAAdapter {
            calls: Mutex<Vec<String>>,
        }
        #[async_trait]
        impl SpeechSynthesisProvider for UnauthOnAAdapter {
            async fn synthesize_speech(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                _input: SpeechTurnInput,
            ) -> Result<SpeechTurnOutput, HubError> {
                self.calls
                    .lock()
                    .expect("lock calls")
                    .push(surface.profile_id.clone());
                if surface.profile_id == "acc_a" {
                    return Err(HubError::AuthRequired {
                        provider: ProviderId::AiStudio,
                        profile_id: "acc_a".into(),
                        message: "Chưa đăng nhập Chrome".into(),
                    });
                }
                Ok(SpeechTurnOutput {
                    mime_type: "audio/wav".into(),
                    audio_bytes: vec![1, 2, 3, 4],
                })
            }
        }

        let host = Arc::new(RecordingSpeechHost {
            modes: Mutex::new(Vec::new()),
        });
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            host.clone(),
            failover,
            limits.clone(),
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                window_mode: BrowserWindowMode::HeadlessNew,
                ..TurnEngineConfig::default()
            },
        );
        let adapter = Arc::new(UnauthOnAAdapter {
            calls: Mutex::new(Vec::new()),
        });
        engine.register_speech_provider(ProviderId::AiStudio, adapter.clone());

        let mk_input = || SpeechTurnInput {
            model_slug: "gemini-2.5-pro-preview-tts".into(),
            text: "Xin chào".into(),
            temperature: None,
            voice: None,
            speakers: Vec::new(),
        };

        // Lượt 1 (HeadlessNew): acc_a trả AuthRequired -> failover sang acc_b.
        let out1 = engine
            .synthesize_speech_with_client(
                ProviderId::AiStudio,
                mk_input(),
                None,
                TurnClientType::Api,
            )
            .await
            .expect("turn 1 should failover to acc_b");
        assert_eq!(out1.mime_type, "audio/wav");

        let modes1 = host.modes.lock().expect("lock").clone();
        assert!(!modes1.is_empty());
        assert!(modes1
            .iter()
            .all(|(_, m)| *m == BrowserWindowMode::HeadlessNew));
        let first_failed = modes1[0].0.clone();

        // Chuyển sang Headed và chạy lượt 2: profile bị AuthRequired ở lượt 1 phải được bỏ qua ngay.
        engine.set_window_mode(BrowserWindowMode::Headed);
        let modes_before_2 = host.modes.lock().expect("lock").len();
        let out2 = engine
            .synthesize_speech_with_client(
                ProviderId::AiStudio,
                mk_input(),
                None,
                TurnClientType::Api,
            )
            .await
            .expect("turn 2 should succeed on signed-in profile");
        assert_eq!(out2.mime_type, "audio/wav");

        let modes_after_2 = host.modes.lock().expect("lock").clone();
        let modes2 = &modes_after_2[modes_before_2..];
        assert_eq!(modes2.len(), 1);
        assert_eq!(modes2[0].1, BrowserWindowMode::Headed);
        if first_failed == "acc_a" {
            assert_eq!(modes2[0].0, "acc_b");
            assert!(limits
                .is_signed_out(ProviderId::AiStudio, "acc_a")
                .expect("check signed out"));
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn updates_max_concurrent_turns_per_profile_hot_and_wakes_waiter() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-cap-test-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                max_concurrent_turns_per_profile: 1,
                ..TurnEngineConfig::default()
            },
        );
        assert_eq!(engine.max_concurrent_turns_per_profile(), 1);
        let sem = engine.profile_semaphore(ProviderId::Gemini, "main");
        let _p1 = sem.clone().acquire_owned().await.expect("first permit");
        assert!(sem.clone().try_acquire_owned().is_err());

        engine.set_max_concurrent_turns_per_profile(9);
        assert_eq!(engine.max_concurrent_turns_per_profile(), 4);
        let _p2 = sem
            .clone()
            .try_acquire_owned()
            .expect("expanded permits should be available immediately");

        engine.set_max_concurrent_turns_per_profile(0);
        assert_eq!(engine.max_concurrent_turns_per_profile(), 1);
        let new_sem = engine.profile_semaphore(ProviderId::Gemini, "main");
        assert_eq!(new_sem.available_permits(), 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    struct ScriptedAssistantAdapter {
        provider: ProviderId,
        responses: Mutex<std::collections::VecDeque<Result<String, HubError>>>,
        captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
    }

    #[async_trait]
    impl WebTextTurnProvider for ScriptedAssistantAdapter {
        fn provider_id(&self) -> ProviderId {
            self.provider
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            if let Ok(mut g) = self.captured.lock() {
                g.push(input);
            }
            let next = self
                .responses
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front())
                .unwrap_or_else(|| Ok("[[RESP]]\nDone\n[[/RESP]]".into()));
            let raw = next?;
            Ok(WebTextTurnOutput {
                raw_response: raw,
                conversation_id: Some("asst-conv-1".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    fn build_assistant_engine(
        tmp: &std::path::Path,
        adapter: Arc<dyn WebTextTurnProvider>,
    ) -> WebTurnEngine {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(adapter);
        engine
    }

    #[tokio::test]
    async fn assistant_gemini_canned_refusal_reloads_and_resends_round_prompt() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-ref-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                Ok("Tôi là một mô hình ngôn ngữ nên không thể thực hiện yêu cầu này.".into()),
                Ok("[[RESP]]\nOK sau khi reload!\n[[/RESP]]".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:ref-1" },
            "input": "Xin chào"
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-ref-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("should recover");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { content, .. } if content.contains("OK sau khi reload!"))
        );
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].assistant_mode);
        assert!(!sent[0].force_reload_conversation);
        assert!(sent[1].force_reload_conversation);
        assert_eq!(sent[0].prompt, sent[1].prompt);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_bridge_capability_refusal_nudges_model_into_emitting_read_file_call() {
        for first_resp in [
            // Ca 1: Thiếu [[RESP]] (ProtocolError) + phủ nhận read_file (y hệt rp_cdb5e9c6)
            "Đại ca, hiện tại trong môi trường này mình **không có công cụ `read_file` hay quyền truy cập trực tiếp vào đĩa cục bộ**, nên không thể tự đọc lại file.",
            // Ca 2: Đã bọc [[RESP]] (FinalAnswer) + phủ nhận read_file (y hệt rp_22c7dc1b)
            "[[RESP]]\nĐại ca, hiện tại trong môi trường này mình không có công cụ `read_file` hay quyền truy cập trực tiếp vào đĩa cục bộ.\n[[/RESP]]",
        ] {
            let tmp = std::env::temp_dir().join(format!("codex-hub-asst-brref-{}", Uuid::new_v4()));
            let captured = Arc::new(Mutex::new(Vec::new()));
            let adapter = Arc::new(ScriptedAssistantAdapter {
                provider: ProviderId::Gemini,
                responses: Mutex::new(std::collections::VecDeque::from([
                    Ok(first_resp.into()),
                    Ok("[[RESP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"src/Core/AQQuotaEngine.m\"}}[[/CALL]]\n[[/RESP]]".into()),
                ])),
                captured: Arc::clone(&captured),
            });
            let engine = build_assistant_engine(&tmp, adapter);
            let payload = json!({
                "model": "gemini/auto",
                "metadata": { "thread_id": "assistant:brref-1" },
                "tools": [
                    {
                        "type": "function",
                        "name": "read_file",
                        "description": "Đọc tệp văn bản",
                        "parameters": {
                            "type": "object",
                            "required": ["path"],
                            "properties": { "path": { "type": "string" } }
                        }
                    }
                ],
                "input": "Tự đọc lại src/Core/AQQuotaEngine.m để kiểm chứng giúp mình"
            });
            let normalized =
                hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
            let out = engine
                .execute_turn(
                    TurnExecutionRequest {
                        turn_id: "t-brref-1".into(),
                        normalized,
                        explicit_profile_id: None,
                        reasoning_effort: None,
                        retain_surface: true,
                        raw_passthrough: false,
                    project_root: None,
                        client_type: TurnClientType::Assistant,
                    },
                    None,
                )
                .await
                .expect("should nudge into read_file call");
            match out {
                TurnOutcome::ToolCalls { calls, .. } => {
                    assert_eq!(calls.len(), 1);
                    assert_eq!(calls[0].name, "read_file");
                }
                other => panic!("expected ToolCalls(read_file), got: {other:?}"),
            }
            let sent = captured.lock().unwrap().clone();
            assert_eq!(sent.len(), 2);
            assert!(sent[1].prompt.contains("Text-Relay của Codex Hub"));
            assert!(sent[1].prompt.contains("read_file"));
            assert!(!sent[1].force_reload_conversation);
            let _ = fs::remove_dir_all(&tmp);
        }
    }

    #[tokio::test]
    async fn assistant_bridge_refusal_tier1_reloads_fresh_session_after_nudge_fails() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-brt1-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                // Attempt 1: từ chối bọc [[RESP]] -> nudge in-place
                Ok("[[RESP]]\nMình không có công cụ `media_generate_image` trong phiên này.\n[[/RESP]]".into()),
                // Attempt 2: sau nudge vẫn từ chối và thiếu [[RESP]] -> Tầng 1 reload phiên mới sạch
                Ok("Mình không thể phát hành thẻ `[[CALL]]` hay `[[RESP]]` để thực thi cục bộ.".into()),
                // Attempt 3: phiên sạch -> gọi tool thành công
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"media_generate_image\",\"arguments\":{\"prompt\":\"Vietnam 2100\"}}[[/CALL]]\n[[/RESP]]".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:brt1-1" },
            "tools": [
                {
                    "type": "function",
                    "name": "media_generate_image",
                    "description": "Tạo ảnh",
                    "parameters": {
                        "type": "object",
                        "required": ["prompt"],
                        "properties": { "prompt": { "type": "string" } }
                    }
                }
            ],
            "input": "Tạo ảnh Việt Nam năm 2100"
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-brt1-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("should recover on tier 1 reload");
        match out {
            TurnOutcome::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "media_generate_image");
            }
            other => panic!("expected ToolCalls(media_generate_image), got: {other:?}"),
        }
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert!(!sent[1].force_reload_conversation);
        assert!(sent[2].force_reload_conversation);
        assert!(sent[2].existing_conversation_id.is_none());
        assert!(sent[2].prompt.contains("Tạo ảnh Việt Nam năm 2100"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_bridge_refusal_tier2_failovers_without_penalty_and_clears_poisoned_conv() {
        // Phần A: 2 profile (p1, p2) -> p1 từ chối cả sau reload phiên sạch -> failover sang p2 không phạt p1.
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-brt2-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                // p1 attempt 1 -> nudge
                Ok("[[RESP]]\nMình không xuất `[[CALL]]` để gọi công cụ cục bộ.\n[[/RESP]]".into()),
                // p1 attempt 2 -> Tầng 1 reload
                Ok("Mình vẫn không thể phát hành thẻ `[[CALL]]` hay `[[RESP]]`.".into()),
                // p1 attempt 3 (sau reload sạch) -> vẫn từ chối -> Tầng 2 failover sang p2
                Ok("Mình không xuất `[[CALL]]` hoặc `[[PATCH]]` trong phiên này.".into()),
                // p2 attempt 1 (Turn 1 sạch) -> thành công
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"media_generate_image\",\"arguments\":{\"prompt\":\"Vietnam 2100\"}}[[/CALL]]\n[[/RESP]]".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:brt2-1" },
            "tools": [
                {
                    "type": "function",
                    "name": "media_generate_image",
                    "description": "Tạo ảnh",
                    "parameters": {
                        "type": "object",
                        "required": ["prompt"],
                        "properties": { "prompt": { "type": "string" } }
                    }
                }
            ],
            "input": "Tạo ảnh Việt Nam năm 2100"
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-brt2-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("should recover on tier 2 failover");
        match out {
            TurnOutcome::ToolCalls {
                profile_id, calls, ..
            } => {
                assert_eq!(profile_id, "p2");
                assert_eq!(calls[0].name, "media_generate_image");
            }
            other => panic!("expected ToolCalls on p2, got: {other:?}"),
        }
        assert!(!engine
            .limits()
            .is_model_in_cooldown(ProviderId::Gemini, "p1", "auto", unix_now_ms())
            .expect("cooldown"));
        assert!(!engine
            .limits()
            .is_signed_out(ProviderId::Gemini, "p1")
            .expect("signed_out"));
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert!(sent[3].existing_conversation_id.is_none());
        assert!(sent[3].prompt.contains("Tạo ảnh Việt Nam năm 2100"));
        let _ = fs::remove_dir_all(&tmp);

        // Phần B: chỉ có 1 profile từ chối toàn bộ -> xóa remote_conversation_id bị nhiễm độc.
        let tmp_single =
            std::env::temp_dir().join(format!("codex-hub-asst-brt2-single-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp_single);
        profiles
            .create_profile(ProviderId::Gemini, "only", None)
            .expect("only");
        let limits = LimitStore::new(&tmp_single);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let single_engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp_single),
            TelemetryStore::new(&tmp_single),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        let single_adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                Ok("Mình không xuất `[[CALL]]` hay `[[RESP]]`.".into()),
                Ok("Mình vẫn không thể phát hành `[[CALL]]` hay `[[RESP]]`.".into()),
                Ok("Mình không xuất `[[CALL]]` hoặc `[[RESP]]`.".into()),
            ])),
            captured: Arc::new(Mutex::new(Vec::new())),
        });
        single_engine.register_text_provider(single_adapter);
        let single_payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:brt2-single" },
            "tools": [
                {
                    "type": "function",
                    "name": "media_generate_image",
                    "description": "Tạo ảnh",
                    "parameters": {
                        "type": "object",
                        "required": ["prompt"],
                        "properties": { "prompt": { "type": "string" } }
                    }
                }
            ],
            "input": "Tạo ảnh Việt Nam năm 2100"
        });
        let norm_single =
            hub_protocol::CodexPayloadNormalizer::normalize(&single_payload).expect("norm");
        let res = single_engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-brt2-single".into(),
                    normalized: norm_single,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await;
        assert!(res.is_err());
        let saved_conv = single_engine
            .conversations
            .get("assistant:brt2-single")
            .and_then(|c| c.remote_conversation_id);
        assert!(
            saved_conv.is_none(),
            "poisoned remote_conversation_id must be cleared, got: {saved_conv:?}"
        );
        let _ = fs::remove_dir_all(&tmp_single);
    }

    struct RecordingImageAdapter {
        used_profiles: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ImageGenerationProvider for RecordingImageAdapter {
        async fn generate_image(
            &self,
            surface: &AcquiredSurfaceDescriptor,
            _input: ImageTurnInput,
        ) -> Result<ImageTurnOutput, HubError> {
            if let Ok(mut g) = self.used_profiles.lock() {
                g.push(surface.profile_id.clone());
            }
            Ok(ImageTurnOutput {
                mime_type: "image/png".into(),
                bytes: vec![0x89, 0x50, 0x4E, 0x47],
                width: Some(2688),
                height: Some(1512),
            })
        }
    }

    #[tokio::test]
    async fn generate_image_skips_profiles_with_image_generation_disabled() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-img-skip-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "a-free", None)
            .expect("create a-free");
        profiles
            .create_profile(ProviderId::Gemini, "b-pro", None)
            .expect("create b-pro");
        profiles
            .set_image_generation_disabled(ProviderId::Gemini, "a-free", true)
            .expect("disable img on a-free");

        let limits = LimitStore::new(&tmp);
        let failover = ProfileFailoverCoordinator::new(
            profiles.clone(),
            limits.clone(),
            FailoverSettings::default(),
        );
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        );
        let adapter = Arc::new(RecordingImageAdapter {
            used_profiles: Mutex::new(Vec::new()),
        });
        engine.register_image_provider(ProviderId::Gemini, adapter.clone());

        let out = engine
            .generate_image(
                ProviderId::Gemini,
                ImageTurnInput {
                    prompt: "Vietnam 2100".into(),
                    profile_id: None,
                    size: None,
                    aspect_ratio: Some("16:9".into()),
                    reference_images: Vec::new(),
                    model_slug: Some("image".into()),
                },
            )
            .await
            .expect("should pick b-pro");
        assert_eq!(out.width, Some(2688));
        assert_eq!(
            adapter.used_profiles.lock().unwrap().as_slice(),
            &["b-pro".to_string()]
        );

        profiles
            .set_image_generation_disabled(ProviderId::Gemini, "b-pro", true)
            .expect("disable img on b-pro");
        let err = engine
            .generate_image(
                ProviderId::Gemini,
                ImageTurnInput {
                    prompt: "Vietnam 2100".into(),
                    profile_id: None,
                    size: None,
                    aspect_ratio: Some("16:9".into()),
                    reference_images: Vec::new(),
                    model_slug: Some("image".into()),
                },
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("đang bật tạo ảnh"),
            "unexpected error: {err}"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    struct RecordingReleaseHost {
        released: Mutex<Vec<(String, bool)>>,
    }

    #[async_trait::async_trait]
    impl BrowserSurfaceHost for RecordingReleaseHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: format!("s-{}", req.profile_id),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/mock".into(),
                target_url: "https://gemini.google.com/app".into(),
                reused: false,
                acquire_ms: 0,
            })
        }

        async fn release_surface(&self, surface_id: &str, dirty: bool) -> Result<(), HubError> {
            if let Ok(mut g) = self.released.lock() {
                g.push((surface_id.to_string(), dirty));
            }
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

    struct FailoverImageAdapter {
        used_profiles: Mutex<Vec<String>>,
        mode: &'static str,
    }

    #[async_trait::async_trait]
    impl ImageGenerationProvider for FailoverImageAdapter {
        async fn generate_image(
            &self,
            surface: &AcquiredSurfaceDescriptor,
            _input: ImageTurnInput,
        ) -> Result<ImageTurnOutput, HubError> {
            if let Ok(mut g) = self.used_profiles.lock() {
                g.push(surface.profile_id.clone());
            }
            if self.mode == "safeguard" {
                return Err(HubError::SafeguardBlocked {
                    provider: ProviderId::Gemini,
                    message: "safety policy".into(),
                });
            }
            if surface.profile_id == "b-stuck" {
                return Err(HubError::Upstream(
                    "Không thể xác nhận prompt tạo ảnh đã gửi lên Gemini (clickAttempted=false)"
                        .into(),
                ));
            }
            Ok(ImageTurnOutput {
                mime_type: "image/png".into(),
                bytes: vec![0x89, 0x50, 0x4E, 0x47],
                width: Some(2688),
                height: Some(1512),
            })
        }
    }

    #[tokio::test]
    async fn generate_image_fails_over_on_upstream_submit_error_and_respects_disabled_flag() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-img-fo-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "a-disabled", None)
            .expect("create a-disabled");
        profiles
            .create_profile(ProviderId::Gemini, "b-stuck", None)
            .expect("create b-stuck");
        profiles
            .create_profile(ProviderId::Gemini, "c-ok", None)
            .expect("create c-ok");
        profiles
            .set_image_generation_disabled(ProviderId::Gemini, "a-disabled", true)
            .expect("disable img on a-disabled");

        let limits = LimitStore::new(&tmp);
        let failover = ProfileFailoverCoordinator::new(
            profiles.clone(),
            limits.clone(),
            FailoverSettings::default(),
        );
        let host = Arc::new(RecordingReleaseHost {
            released: Mutex::new(Vec::new()),
        });
        let engine = WebTurnEngine::new(
            host.clone(),
            failover,
            limits.clone(),
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                max_failover_hops: 2,
                ..TurnEngineConfig::default()
            },
        );
        let adapter = Arc::new(FailoverImageAdapter {
            used_profiles: Mutex::new(Vec::new()),
            mode: "upstream",
        });
        engine.register_image_provider(ProviderId::Gemini, adapter.clone());

        let out = engine
            .generate_image(
                ProviderId::Gemini,
                ImageTurnInput {
                    prompt: "Vietnam 2050".into(),
                    profile_id: None,
                    size: None,
                    aspect_ratio: Some("16:9".into()),
                    reference_images: Vec::new(),
                    model_slug: Some("image".into()),
                },
            )
            .await
            .expect("should failover from b-stuck to c-ok");
        assert_eq!(out.width, Some(2688));
        assert_eq!(
            adapter.used_profiles.lock().unwrap().as_slice(),
            &["b-stuck".to_string(), "c-ok".to_string()]
        );
        assert_eq!(
            host.released.lock().unwrap().as_slice(),
            &[
                ("s-b-stuck".to_string(), true),
                ("s-c-ok".to_string(), false),
            ]
        );
        // Không phạt oan cooldown/auth lên profile gặp lỗi UI tạm thời.
        assert!(limits
            .get_record(ProviderId::Gemini, "b-stuck")
            .unwrap()
            .is_none());

        // SafeguardBlocked phải trả lỗi ngay, không failover.
        let safe_adapter = Arc::new(FailoverImageAdapter {
            used_profiles: Mutex::new(Vec::new()),
            mode: "safeguard",
        });
        engine.register_image_provider(ProviderId::Gemini, safe_adapter.clone());
        let err = engine
            .generate_image(
                ProviderId::Gemini,
                ImageTurnInput {
                    prompt: "blocked".into(),
                    profile_id: None,
                    size: None,
                    aspect_ratio: None,
                    reference_images: Vec::new(),
                    model_slug: Some("image".into()),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, HubError::SafeguardBlocked { .. }));
        assert_eq!(safe_adapter.used_profiles.lock().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_internal_bridge_dispatches_tools_and_skills_describe() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-br-{}", Uuid::new_v4()));
        let skill_dir = tmp.join("skills").join("demo-skill");
        fs::create_dir_all(&skill_dir).expect("mkdir");
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: Skill demo.\n---\nNoi dung demo skill",
        )
        .expect("write skill");

        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"tools.describe\",\"arguments\":{\"names\":[\"exec_command\"]}}[[/CALL]]\n[[CALL]]{\"name\":\"skills.describe\",\"arguments\":{\"names\":[\"demo-skill\"]}}[[/CALL]]\n[[/RESP]]".into()),
                Ok("[[RESP]]\nĐã tra cứu xong cả tool và skill!\n[[/RESP]]".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:br-1" },
            "tools": [
                {
                    "type": "function",
                    "name": "exec_command",
                    "description": "Run shell",
                    "parameters": {
                        "type": "object",
                        "required": ["cmd"],
                        "properties": { "cmd": { "type": "string" } }
                    }
                }
            ],
            "input": "Tra cứu schema và skill"
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-br-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("ok");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { content, .. } if content.contains("Đã tra cứu xong"))
        );
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert!(sent[1]
            .prompt
            .contains("Kết quả tra cứu #1 (tools.describe)"));
        assert!(sent[1]
            .prompt
            .contains("Kết quả tra cứu #2 (skills.describe)"));
        assert!(sent[1].prompt.contains("Noi dung demo skill"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_validates_tool_schema_and_nudges_repeated_failed_tool() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-val-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                // Lần 1: thiếu tham số bắt buộc `cmd` -> phải retry kèm [TOOL SCHEMA FIX]
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{}}[[/CALL]]\n[[/RESP]]".into()),
                // Lần 2: hợp lệ -> trả ToolCalls và lưu signature
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"ls /nope\"}}[[/CALL]]\n[[/RESP]]".into()),
                // Turn 2 (sau khi lỗi): lặp y hệt `ls /nope` -> phải bị nudge 1 lần
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"ls /nope\"}}[[/CALL]]\n[[/RESP]]".into()),
                // Sau nudge: đổi lệnh
                Ok("[[RESP]]\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"ls /tmp\"}}[[/CALL]]\n[[/RESP]]".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let base_payload = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:val-1" },
            "tools": [
                {
                    "type": "function",
                    "name": "exec_command",
                    "description": "Run shell",
                    "parameters": {
                        "type": "object",
                        "required": ["cmd"],
                        "properties": { "cmd": { "type": "string" } }
                    }
                }
            ],
            "input": "Kiểm tra thư mục"
        });
        let norm1 = hub_protocol::CodexPayloadNormalizer::normalize(&base_payload).expect("norm1");
        let out1 = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-val-1".into(),
                    normalized: norm1,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 1 ok");
        assert!(
            matches!(out1, TurnOutcome::ToolCalls { calls, .. } if calls[0].arguments["cmd"] == "ls /nope")
        );

        let payload2 = json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:val-1" },
            "tools": base_payload["tools"],
            "input": [
                { "role": "user", "content": "Kiểm tra thư mục" },
                { "type": "function_call", "call_id": "c1", "name": "exec_command", "arguments": "{\"cmd\":\"ls /nope\"}" },
                { "type": "function_call_output", "call_id": "c1", "output": "Process exited with code 1\nOutput:\nNo such file or directory" }
            ]
        });
        let norm2 = hub_protocol::CodexPayloadNormalizer::normalize(&payload2).expect("norm2");
        let out2 = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-val-2".into(),
                    normalized: norm2,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 2 ok");
        assert!(
            matches!(out2, TurnOutcome::ToolCalls { calls, .. } if calls[0].arguments["cmd"] == "ls /tmp")
        );

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert!(sent[1].prompt.contains("[TOOL SCHEMA FIX:"));
        assert!(sent[3]
            .prompt
            .contains("Bạn vừa lặp lại công cụ `exec_command`"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn assistant_structured_json_retries_with_full_schema_and_failover_rebuilds_turn1() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-json-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(ScriptedAssistantAdapter {
            provider: ProviderId::Gemini,
            responses: Mutex::new(std::collections::VecDeque::from([
                Err(HubError::QuotaExhausted {
                    provider: ProviderId::Gemini,
                    profile_id: "p1".into(),
                    reset_at: None,
                    message: "quota".into(),
                }),
                Ok("```json\n{\"ok\":true}\n```".into()),
                Ok("```json\n{\"ok\":true,\"title\":\"Xong\"}\n```".into()),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine = build_assistant_engine(&tmp, adapter);
        let payload = json!({
            "model": "gemini/auto",
            "input": "Xuất JSON",
            "text": {
                "format": {
                    "type": "json_schema",
                    "name": "summary_obj",
                    "strict": true,
                    "schema": {
                        "type": "object",
                        "required": ["ok", "title"],
                        "additionalProperties": false,
                        "properties": {
                            "ok": { "type": "boolean" },
                            "title": { "type": "string" }
                        }
                    }
                }
            }
        });
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&payload).expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-json-1".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("json ok");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { content, profile_id, .. } if profile_id == "p2" && content.contains("\"title\":\"Xong\""))
        );
        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert!(sent[1].prompt.contains("summary_obj"));
        assert!(sent[2].prompt.contains("chưa khớp schema \"summary_obj\""));
        assert!(sent[2].prompt.contains("\"required\":[\"ok\",\"title\"]"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn persists_conversation_across_restart_recovers_lost_chat_and_saves_id_on_protocol_error(
    ) {
        struct ConvFlowAdapter {
            responses: Mutex<std::collections::VecDeque<Result<WebTextTurnOutput, HubError>>>,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for ConvFlowAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            fn supports_document_attachments(&self) -> bool {
                true
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                if let Ok(mut g) = self.captured.lock() {
                    g.push(input);
                }
                self.responses
                    .lock()
                    .ok()
                    .and_then(|mut q| q.pop_front())
                    .expect("expected response")
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-persist-rec-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter1 = Arc::new(ConvFlowAdapter {
            responses: Mutex::new(std::collections::VecDeque::from([
                // Lượt 1: ProtocolError hết retry nhưng vẫn trả về conversation_id.
                Ok(WebTextTurnOutput {
                    raw_response: "Không có envelope".into(),
                    conversation_id: Some("gem_saved_001".into()),
                    extraction_source: "dom".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                }),
                Ok(WebTextTurnOutput {
                    raw_response: "Vẫn thiếu envelope".into(),
                    conversation_id: Some("gem_saved_001".into()),
                    extraction_source: "dom".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                }),
                Ok(WebTextTurnOutput {
                    raw_response: "Vẫn thiếu lần 3".into(),
                    conversation_id: Some("gem_saved_001".into()),
                    extraction_source: "dom".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                }),
            ])),
            captured: Arc::clone(&captured),
        });
        // Chỉ tạo 1 profile `p1` để kiểm chứng trường hợp không còn profile dự phòng:
        // hết retry ProtocolError vẫn lưu `gem_saved_001` qua restart và tự khôi phục khi chat bị xóa.
        let engine1 = {
            let profiles = ProfileStore::new(&tmp);
            profiles
                .create_profile(ProviderId::Gemini, "p1", None)
                .expect("p1");
            let limits = LimitStore::new(&tmp);
            let failover = ProfileFailoverCoordinator::new(
                profiles,
                limits.clone(),
                FailoverSettings::default(),
            );
            let e = WebTurnEngine::new(
                Arc::new(DummyHost),
                failover,
                limits,
                ModelCatalogStore::new(&tmp),
                TelemetryStore::new(&tmp),
                TurnEngineConfig {
                    heartbeat_interval_ms: 200,
                    refusal_reload_backoff_ms: (0, 0),
                    ..TurnEngineConfig::default()
                },
            );
            e.register_text_provider(adapter1);
            e
        };
        let req1 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:thr-persist" },
            "input": "Câu hỏi đầu tiên"
        }))
        .expect("norm1");
        let err1 = engine1
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-p1".into(),
                    normalized: req1,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await;
        assert!(matches!(err1, Err(HubError::Protocol { .. })));

        // Giả lập restart: tạo engine thứ 2 cùng `tmp`.
        let adapter2 = Arc::new(ConvFlowAdapter {
            responses: Mutex::new(std::collections::VecDeque::from([
                // Lượt 2 lần 1: giả lập chat cũ bị xóa/redirect.
                Err(HubError::ConversationNotFound {
                    provider: ProviderId::Gemini,
                    conversation_id: "gem_saved_001".into(),
                    message: "redirected".into(),
                }),
                // Lượt 2 lần 2 (tự khôi phục): mở chat mới kèm ngữ cảnh cũ.
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]\nĐã nắm ngữ cảnh mới\n[[/RESP]]".into(),
                    conversation_id: Some("gem_recovered_002".into()),
                    extraction_source: "dom".into(),
                    elapsed_ms: 12,
                    timing: Default::default(),
                }),
            ])),
            captured: Arc::clone(&captured),
        });
        let engine2 = {
            let profiles = ProfileStore::new(&tmp);
            let limits = LimitStore::new(&tmp);
            let failover = ProfileFailoverCoordinator::new(
                profiles,
                limits.clone(),
                FailoverSettings::default(),
            );
            let eng = WebTurnEngine::new(
                Arc::new(DummyHost),
                failover,
                limits,
                ModelCatalogStore::new(&tmp),
                TelemetryStore::new(&tmp),
                TurnEngineConfig {
                    heartbeat_interval_ms: 200,
                    refusal_reload_backoff_ms: (0, 0),
                    ..TurnEngineConfig::default()
                },
            );
            eng.register_text_provider(adapter2);
            eng
        };
        let mut req2 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:thr-persist" },
            "input": "Câu hỏi tiếp theo"
        }))
        .expect("norm2");
        req2.prior_history = vec![hub_core::NormalizedTurn {
            id: Some("1".into()),
            role: hub_core::NormalizedTurnRole::User,
            content: "Ngữ cảnh cũ cần giữ lại".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        }];
        let out2 = engine2
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-p2".into(),
                    normalized: req2,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("recovery ok");
        assert!(
            matches!(out2, TurnOutcome::FinalAnswer { conversation_id: Some(ref cid), .. } if cid == "gem_recovered_002")
        );

        let sent = captured.lock().unwrap().clone();
        // engine2 lần 1 phải truyền đúng ID đã lưu từ engine1 qua restart.
        let rec_try1 = &sent[sent.len() - 2];
        assert_eq!(
            rec_try1.existing_conversation_id.as_deref(),
            Some("gem_saved_001")
        );
        // engine2 lần 2 phải xóa ID cũ và kèm ngữ cảnh phục hồi.
        let rec_try2 = &sent[sent.len() - 1];
        assert_eq!(rec_try2.existing_conversation_id, None);
        assert!(rec_try2.prompt.contains("[KHÔI PHỤC PHIÊN LÀM VIỆC]"));
        assert!(rec_try2.prompt.contains("Ngữ cảnh cũ cần giữ lại"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn transient_idle_timeout_retries_same_url_with_force_reload_then_succeeds() {
        struct CaptureRetryAdapter {
            calls: AtomicUsize,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for CaptureRetryAdapter {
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
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push(input);
                if n == 0 {
                    return Err(HubError::BrowserIdleTimeout {
                        elapsed_ms: 45_000,
                        message: "Gemini bị đứng stream".into(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Hoàn tất sau retry 1![[/RESP]]".into(),
                    conversation_id: Some("gem_same_url_001".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-transient-retry-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(CaptureRetryAdapter {
            calls: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        });
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(adapter);
        engine.conversations.record_turn(RecordConversationTurn {
            key: "assistant:thr-retry",
            provider: ProviderId::Gemini,
            profile_id: "p1",
            remote_conversation_id: Some("gem_same_url_001".into()),
            injected_refresh: false,
            turn_tokens: 10,
            had_protocol_warning: false,
        });

        let req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:thr-retry" },
            "input": "Tiếp tục"
        }))
        .expect("norm");

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-retry-1".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("retry should succeed");
        assert!(matches!(out, TurnOutcome::FinalAnswer { .. }));

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0].existing_conversation_id.as_deref(),
            Some("gem_same_url_001")
        );
        assert!(!sent[0].force_reload_conversation);
        assert_eq!(
            sent[1].existing_conversation_id.as_deref(),
            Some("gem_same_url_001")
        );
        assert!(sent[1].force_reload_conversation);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn safeguard_and_cancelled_do_not_retry() {
        assert!(!is_transient_retryable_turn_error(
            &HubError::SafeguardBlocked {
                provider: ProviderId::Gemini,
                message: "blocked".into(),
            },
            false
        ));
        assert!(!is_transient_retryable_turn_error(
            &HubError::BrowserIdleTimeout {
                elapsed_ms: 45_000,
                message: "stall".into(),
            },
            true
        ));
        assert!(!is_transient_retryable_turn_error(
            &HubError::Upstream("Xác minh captcha".into()),
            false
        ));
        assert!(!is_transient_retryable_turn_error(
            &HubError::Upstream("Lượt chạy đã bị hủy theo yêu cầu".into()),
            false
        ));
        assert!(is_transient_retryable_turn_error(
            &HubError::BrowserIdleTimeout {
                elapsed_ms: 45_000,
                message: "stall".into(),
            },
            false
        ));
        assert!(is_transient_retryable_turn_error(
            &HubError::Upstream("Gemini vẫn đang sinh câu trả lời từ lượt trước".into()),
            false
        ));
    }

    #[tokio::test]
    async fn emergency_rollover_backup_triggers_only_after_two_failed_retries() {
        struct AlwaysFailTwiceThenOkAdapter {
            calls: AtomicUsize,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for AlwaysFailTwiceThenOkAdapter {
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
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push(input);
                if n < 3 {
                    return Err(HubError::BrowserIdleTimeout {
                        elapsed_ms: 45_000,
                        message: "Gemini stall".into(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Khôi phục thành công qua backup rollover![[/RESP]]"
                        .into(),
                    conversation_id: Some("gem_rollover_new".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-emergency-rollover-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let adapter = Arc::new(AlwaysFailTwiceThenOkAdapter {
            calls: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        });
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(adapter);
        engine.conversations.record_turn(RecordConversationTurn {
            key: "assistant:thr-rollover",
            provider: ProviderId::Gemini,
            profile_id: "p1",
            remote_conversation_id: Some("gem_stuck_old".into()),
            injected_refresh: false,
            turn_tokens: 10,
            had_protocol_warning: false,
        });

        let mut req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "metadata": { "thread_id": "assistant:thr-rollover" },
            "input": "Tiếp tục task"
        }))
        .expect("norm");
        req.prior_history = vec![hub_core::NormalizedTurn {
            id: Some("1".into()),
            role: hub_core::NormalizedTurnRole::User,
            content: "Mục tiêu gốc của tác vụ".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        }];

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-rollover".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("backup rollover should succeed");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { conversation_id: Some(ref cid), .. } if cid == "gem_rollover_new")
        );

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert_eq!(
            sent[0].existing_conversation_id.as_deref(),
            Some("gem_stuck_old")
        );
        assert_eq!(
            sent[1].existing_conversation_id.as_deref(),
            Some("gem_stuck_old")
        );
        assert_eq!(
            sent[2].existing_conversation_id.as_deref(),
            Some("gem_stuck_old")
        );
        assert_eq!(sent[3].existing_conversation_id, None);
        assert!(sent[3].prompt.contains("[KHÔI PHỤC PHIÊN LÀM VIỆC]"));
        assert!(sent[3].prompt.contains("Mục tiêu gốc của tác vụ"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn record_failure_preserves_all_prior_retry_and_rollover_attempts() {
        struct AlwaysTimeoutAdapter;
        #[async_trait]
        impl WebTextTurnProvider for AlwaysTimeoutAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::ChatGpt
            }
            fn origin_url(&self) -> &'static str {
                "https://chatgpt.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: 10_000,
                    message: "WebView JS timeout".into(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-trace-attempts-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::ChatGpt, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(AlwaysTimeoutAdapter));
        engine.conversations.record_turn(RecordConversationTurn {
            key: "assistant:trace-attempts-test",
            provider: ProviderId::ChatGpt,
            profile_id: "p1",
            remote_conversation_id: Some("cgpt_old_conv".into()),
            injected_refresh: false,
            turn_tokens: 10,
            had_protocol_warning: false,
        });
        let req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/gpt-6.2-sol",
            "input": "Nội dung dài bị timeout",
            "metadata": { "thread_id": "assistant:trace-attempts-test" }
        }))
        .expect("normalize");

        let res = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-all-timeout".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await;
        assert!(res.is_err());

        let trace_path = tmp.join("logs/turn-traces/t-all-timeout.json");
        let trace_raw = fs::read_to_string(&trace_path).expect("read trace");
        let trace: TurnTraceRecord = serde_json::from_str(&trace_raw).expect("parse trace");
        let outcomes: Vec<&str> = trace.attempts.iter().map(|a| a.outcome.as_str()).collect();
        assert_eq!(
            outcomes,
            vec![
                "transient_retry_1",
                "transient_retry_2",
                "emergency_rollover_backup",
                "error",
            ]
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn round_trip_provider_switch_chatgpt_to_claude_to_chatgpt_always_runs_first_handshake() {
        struct RecordingProvider {
            id: ProviderId,
            origin: &'static str,
            cid_prefix: &'static str,
            seq: AtomicUsize,
            captured: Arc<Mutex<Vec<(ProviderId, WebTextTurnInput)>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for RecordingProvider {
            fn provider_id(&self) -> ProviderId {
                self.id
            }
            fn origin_url(&self) -> &'static str {
                self.origin
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.seq.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push((self.id, input));
                Ok(WebTextTurnOutput {
                    raw_response: format!("[[RESP]]OK {} #{n}[[/RESP]]", self.id.as_slug()),
                    conversation_id: Some(format!("{}_{n}", self.cid_prefix)),
                    extraction_source: "mock".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-roundtrip-switch-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::ChatGpt, "p1", None)
            .expect("gpt");
        profiles
            .create_profile(ProviderId::Claude, "p1", None)
            .expect("claude");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        );
        engine.register_text_provider(Arc::new(RecordingProvider {
            id: ProviderId::ChatGpt,
            origin: "https://chatgpt.com",
            cid_prefix: "gpt",
            seq: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));
        engine.register_text_provider(Arc::new(RecordingProvider {
            id: ProviderId::Claude,
            origin: "https://claude.ai",
            cid_prefix: "cld",
            seq: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));

        // Lượt 1: ChatGPT
        let req1 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/auto",
            "metadata": { "thread_id": "assistant:thr-rt" },
            "input": "Khởi tạo dự án Rust"
        }))
        .expect("norm1");
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-rt-1".into(),
                    normalized: req1,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 1 ok");

        // Lượt 2: Chuyển sang Claude
        let mut req2 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "claude/auto",
            "metadata": { "thread_id": "assistant:thr-rt" },
            "input": "Phân tích kiến trúc tiếp"
        }))
        .expect("norm2");
        req2.prior_history = vec![hub_core::NormalizedTurn {
            id: Some("1".into()),
            role: hub_core::NormalizedTurnRole::User,
            content: "Khởi tạo dự án Rust".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        }];
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-rt-2".into(),
                    normalized: req2,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 2 ok");

        // Lượt 3: Quay lại ChatGPT -> BẮT BUỘC mở chat mới + FirstHandshake + banner từ `claude`.
        let mut req3 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/auto",
            "metadata": { "thread_id": "assistant:thr-rt" },
            "input": "Chốt lại hướng triển khai"
        }))
        .expect("norm3");
        req3.prior_history = vec![
            hub_core::NormalizedTurn {
                id: Some("1".into()),
                role: hub_core::NormalizedTurnRole::User,
                content: "Khởi tạo dự án Rust".into(),
                tool_name: None,
                call_id: None,
                is_user_text: true,
            },
            hub_core::NormalizedTurn {
                id: Some("2".into()),
                role: hub_core::NormalizedTurnRole::Assistant,
                content: "Claude vừa chốt kiến trúc A".into(),
                tool_name: None,
                call_id: None,
                is_user_text: false,
            },
        ];
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-rt-3".into(),
                    normalized: req3,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 3 ok");

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2].0, ProviderId::ChatGpt);
        assert_eq!(sent[2].1.existing_conversation_id, None);
        assert!(sent[2].1.prompt.contains("[CHUYỂN TIẾP PHIÊN LÀM VIỆC]"));
        assert!(sent[2].1.prompt.contains("claude"));
        assert!(sent[2].1.prompt.contains("Claude vừa chốt kiến trúc A"));
        assert!(sent[2].1.prompt.contains("Chốt lại hướng triển khai"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn toggling_use_saved_chats_switches_between_saved_and_ephemeral_with_handoff() {
        struct ModeCaptureProvider {
            id: ProviderId,
            origin: &'static str,
            seq: AtomicUsize,
            captured: Arc<Mutex<Vec<(ProviderId, WebTextTurnInput)>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for ModeCaptureProvider {
            fn provider_id(&self) -> ProviderId {
                self.id
            }
            fn origin_url(&self) -> &'static str {
                self.origin
            }
            async fn run_text_turn(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.seq.fetch_add(1, Ordering::SeqCst);
                let out_cid = if input.use_saved_chats {
                    format!("saved_{}_{n}", self.id.as_slug())
                } else {
                    input.existing_conversation_id.clone().unwrap_or_else(|| {
                        hub_core::format_ephemeral_conversation_id(
                            self.id,
                            &surface.surface_id,
                            &format!("nonce{n}"),
                        )
                    })
                };
                self.captured.lock().unwrap().push((self.id, input));
                Ok(WebTextTurnOutput {
                    raw_response: format!("[[RESP]]OK #{n}[[/RESP]]"),
                    conversation_id: Some(out_cid),
                    extraction_source: "mock".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-temp-mode-switch-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::ChatGpt, "p1", None)
            .expect("gpt");
        profiles
            .create_profile(ProviderId::M365Copilot, "p1", None)
            .expect("m365");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                use_saved_chats: false,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(ModeCaptureProvider {
            id: ProviderId::ChatGpt,
            origin: "https://chatgpt.com",
            seq: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));
        engine.register_text_provider(Arc::new(ModeCaptureProvider {
            id: ProviderId::M365Copilot,
            origin: "https://m365.cloud.microsoft",
            seq: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));

        // Lượt 1: ChatGPT ephemeral (use_saved_chats = false).
        let req1 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/auto",
            "metadata": { "thread_id": "assistant:thr-eph" },
            "input": "Nhớ mã EPH-123"
        }))
        .expect("norm1");
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-1".into(),
                    normalized: req1,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 1 ok");

        // Lượt 2: ChatGPT ephemeral tiếp theo -> giữ nguyên ID ephemeral từ lượt 1.
        let req2 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/auto",
            "metadata": { "thread_id": "assistant:thr-eph" },
            "input": "Mã vừa rồi là gì?"
        }))
        .expect("norm2");
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-2".into(),
                    normalized: req2,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 2 ok");

        // Lượt 3: Gạt nóng use_saved_chats = true -> tự xóa ID ephemeral và bơm handoff.
        engine.set_use_saved_chats(true);
        let mut req3 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "chatgpt/auto",
            "metadata": { "thread_id": "assistant:thr-eph" },
            "input": "Chuyển sang saved mode"
        }))
        .expect("norm3");
        req3.prior_history = vec![hub_core::NormalizedTurn {
            id: Some("1".into()),
            role: hub_core::NormalizedTurnRole::User,
            content: "Nhớ mã EPH-123".into(),
            tool_name: None,
            call_id: None,
            is_user_text: true,
        }];
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-3".into(),
                    normalized: req3,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 3 ok");

        // Lượt 4: Tắt lại use_saved_chats = false nhưng gọi M365Copilot -> vẫn effective use_saved_chats = true.
        engine.set_use_saved_chats(false);
        let req4 = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "m365/auto",
            "metadata": { "thread_id": "assistant:thr-m365" },
            "input": "Xin chào M365"
        }))
        .expect("norm4");
        engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-4".into(),
                    normalized: req4,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("turn 4 ok");

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert!(!sent[0].1.use_saved_chats);
        assert!(!sent[0].1.force_reload_conversation);
        assert_eq!(sent[0].1.existing_conversation_id, None);
        assert!(!sent[1].1.use_saved_chats);
        assert!(!sent[1].1.force_reload_conversation);
        assert!(sent[1]
            .1
            .existing_conversation_id
            .as_deref()
            .is_some_and(|cid| cid.starts_with("ephemeral:chatgpt:")));
        assert!(sent[2].1.use_saved_chats);
        assert!(sent[2].1.force_reload_conversation);
        assert_eq!(sent[2].1.existing_conversation_id, None);
        assert!(sent[2].1.prompt.contains("Nhớ mã EPH-123"));
        assert_eq!(sent[3].0, ProviderId::M365Copilot);
        assert!(sent[3].1.use_saved_chats);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn evaluate_and_annotate_model_scan_warnings_cover_all_cases() {
        let mk_model = |provider: ProviderId, slug: &str, levels: &[&str]| DiscoveredModel {
            provider,
            slug: slug.to_string(),
            remote_model_id: None,
            display_name: format!("Model {slug}"),
            supports_reasoning: !levels.is_empty(),
            supported_reasoning_levels: levels.iter().map(|s| (*s).to_string()).collect(),
            priority: 0,
        };

        // 1. Chỉ phát hiện `auto`
        let auto_only = vec![mk_model(ProviderId::Gemini, "auto", &[])];
        let w_auto = evaluate_profile_scan_warnings(ProviderId::Gemini, &auto_only);
        assert_eq!(w_auto.len(), 1);
        assert!(w_auto[0].contains("auto"));

        // 2. Có model cụ thể nhưng không có Thinking trên Gemini
        let no_think = vec![
            mk_model(ProviderId::Gemini, "auto", &[]),
            mk_model(ProviderId::Gemini, "helium", &[]),
            mk_model(ProviderId::Gemini, "neon", &[]),
        ];
        let w_no_think = evaluate_profile_scan_warnings(ProviderId::Gemini, &no_think);
        assert_eq!(w_no_think.len(), 1);
        assert!(w_no_think[0].contains("Thinking"));

        // 3. Duck.ai không cảnh báo giả về Thinking
        let duck_models = vec![mk_model(ProviderId::DuckAi, "gpt-4o-mini", &[])];
        assert!(evaluate_profile_scan_warnings(ProviderId::DuckAi, &duck_models).is_empty());

        // 4. So sánh chéo: profile A có Thinking trên helium, profile B không có
        let mut reports = vec![
            ProfileModelScanReport {
                profile_id: "acc_a".to_string(),
                status: "ok".to_string(),
                duration_ms: 500,
                models: vec![
                    mk_model(ProviderId::Gemini, "auto", &[]),
                    mk_model(ProviderId::Gemini, "helium", &["low", "medium", "high"]),
                    mk_model(ProviderId::Gemini, "neon", &["low", "medium", "high"]),
                ],
                error: None,
                warnings: Vec::new(),
            },
            ProfileModelScanReport {
                profile_id: "acc_b".to_string(),
                status: "ok".to_string(),
                duration_ms: 520,
                models: vec![
                    mk_model(ProviderId::Gemini, "auto", &[]),
                    mk_model(ProviderId::Gemini, "helium", &[]),
                    mk_model(ProviderId::Gemini, "neon", &["low", "medium", "high"]),
                ],
                error: None,
                warnings: Vec::new(),
            },
        ];
        annotate_cross_profile_scan_warnings(&mut reports);
        assert_eq!(reports[0].status, "ok");
        assert!(reports[0].warnings.is_empty());
        assert_eq!(reports[1].status, "warning");
        assert!(reports[1]
            .warnings
            .iter()
            .any(|w| w.contains("Lệch khả năng Thinking") && w.contains("helium")));
    }

    #[test]
    fn evaluates_transient_retry_reload_policy_and_cnf_reason() {
        let eph = Some("ephemeral:claude:wv-1:n1");
        let saved = Some("saved-conv-1");
        let submit_err = HubError::Upstream(
            "Không gửi được tin nhắn trên Claude Web (composer vẫn giữ nội dung).".into(),
        );
        let js_timeout = HubError::BrowserIdleTimeout {
            elapsed_ms: 10_000,
            message: "Quá thời gian chờ phản hồi JS từ Native WebView 'wv-chatgpt-hieupro-3'"
                .into(),
        };
        let stall_timeout = HubError::BrowserIdleTimeout {
            elapsed_ms: 180_000,
            message: "ChatGPT ngừng cập nhật quá thời gian chờ.".into(),
        };
        let closed_err =
            HubError::Upstream("Cửa sổ/phiên trình duyệt Claude đã bị đóng khi gửi tin.".into());

        // Saved chat: luôn force_reload ngay từ lần 1.
        assert!(should_force_reload_on_transient_retry(
            saved,
            &submit_err,
            1
        ));
        assert!(should_force_reload_on_transient_retry(None, &submit_err, 1));

        // Ephemeral chat: giữ nguyên DOM ở retry 1 cho lỗi submit / JS bridge timeout ngắn.
        assert!(!should_force_reload_on_transient_retry(eph, &submit_err, 1));
        assert!(!should_force_reload_on_transient_retry(eph, &js_timeout, 1));

        // Ephemeral chat: ngoại lệ buộc reload ngay ở retry 1 khi stall sinh dài hoặc đóng tab.
        assert!(should_force_reload_on_transient_retry(
            eph,
            &stall_timeout,
            1
        ));
        assert!(should_force_reload_on_transient_retry(eph, &closed_err, 1));

        // Ephemeral chat: retry 2 luôn buộc reload để fallback sạch.
        assert!(should_force_reload_on_transient_retry(eph, &submit_err, 2));

        assert_eq!(
            classify_conversation_not_found_reason("(... force_reload=true ...)"),
            "conversation_not_found:force_reload"
        );
        assert_eq!(
            classify_conversation_not_found_reason("(sid_match=false, nonce_present=true)"),
            "conversation_not_found:surface_changed"
        );
        assert_eq!(
            classify_conversation_not_found_reason("(sid_match=true, nonce_present=false)"),
            "conversation_not_found:nonce_missing"
        );
        assert_eq!(
            classify_conversation_not_found_reason(
                "(sid_match=true, nonce_present=true, nonce_match=false)"
            ),
            "conversation_not_found:nonce_mismatch"
        );
        assert_eq!(
            classify_conversation_not_found_reason(
                "(sid_match=true, nonce_present=true, nonce_match=true, assistant_count=0, user_count=0, force_reload=false)"
            ),
            "conversation_not_found:empty_dom"
        );
    }

    #[tokio::test]
    async fn ephemeral_transient_retry_1_preserves_dom_without_force_reload() {
        struct EphemeralSubmitFlakeAdapter {
            calls: AtomicUsize,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for EphemeralSubmitFlakeAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Claude
            }
            fn origin_url(&self) -> &'static str {
                "https://claude.ai"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push(input.clone());
                if n == 0 {
                    return Err(HubError::Upstream(
                        "Không gửi được tin nhắn trên Claude Web (composer vẫn giữ nội dung)."
                            .into(),
                    ));
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Giữ nguyên phiên Incognito![[/RESP]]".into(),
                    conversation_id: Some("ephemeral:claude:surf-p1:nonce1".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 15,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eph-r1-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Claude, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                use_saved_chats: false,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(EphemeralSubmitFlakeAdapter {
            calls: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));
        engine.conversations.record_turn(RecordConversationTurn {
            key: "assistant:thr-eph-1",
            provider: ProviderId::Claude,
            profile_id: "p1",
            remote_conversation_id: Some("ephemeral:claude:surf-p1:nonce1".into()),
            injected_refresh: false,
            turn_tokens: 10,
            had_protocol_warning: false,
        });

        let req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "claude/claude-sonnet-5-6",
            "metadata": { "thread_id": "assistant:thr-eph-1" },
            "input": "Tiếp tục"
        }))
        .expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-r1".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("ok");
        assert!(matches!(out, TurnOutcome::FinalAnswer { .. }));

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0].existing_conversation_id.as_deref(),
            Some("ephemeral:claude:surf-p1:nonce1")
        );
        assert!(!sent[0].force_reload_conversation);
        assert_eq!(
            sent[1].existing_conversation_id.as_deref(),
            Some("ephemeral:claude:surf-p1:nonce1")
        );
        assert!(!sent[1].force_reload_conversation);

        let perf_raw =
            fs::read_to_string(engine.telemetry().performance_log_path()).expect("read perf");
        let perf_json: serde_json::Value =
            serde_json::from_str(perf_raw.lines().last().expect("line")).expect("json");
        assert_eq!(perf_json["sessionAction"], "reused");
        assert_eq!(perf_json["threadId"], "assistant:thr-eph-1");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn ephemeral_transient_retry_2_falls_back_to_recovery_new_session() {
        struct EphemeralFailTwiceAdapter {
            calls: AtomicUsize,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for EphemeralFailTwiceAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Claude
            }
            fn origin_url(&self) -> &'static str {
                "https://claude.ai"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push(input.clone());
                match n {
                    0 | 1 => Err(HubError::Upstream("Lỗi submit tạm thời".into())),
                    2 => {
                        if input.force_reload_conversation {
                            Err(HubError::ConversationNotFound {
                                provider: ProviderId::Claude,
                                conversation_id: input
                                    .existing_conversation_id
                                    .unwrap_or_default(),
                                message: "Phiên Incognito không còn (url=https://claude.ai/new, sid_match=true, nonce_present=true, nonce_match=true, assistant_count=1, user_count=1, force_reload=true)".into(),
                            })
                        } else {
                            panic!("retry 2 phải bật force_reload_conversation=true");
                        }
                    }
                    _ => Ok(WebTextTurnOutput {
                        raw_response: "[[RESP]]Phiên tạm mới sau recovery![[/RESP]]".into(),
                        conversation_id: Some("ephemeral:claude:surf-p1:nonce2".into()),
                        extraction_source: "clipboard-copy".into(),
                        elapsed_ms: 15,
                        timing: Default::default(),
                    }),
                }
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eph-r2-{}", Uuid::new_v4()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Claude, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                use_saved_chats: false,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(EphemeralFailTwiceAdapter {
            calls: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));
        engine.conversations.record_turn(RecordConversationTurn {
            key: "assistant:thr-eph-2",
            provider: ProviderId::Claude,
            profile_id: "p1",
            remote_conversation_id: Some("ephemeral:claude:surf-p1:nonce1".into()),
            injected_refresh: false,
            turn_tokens: 10,
            had_protocol_warning: false,
        });

        let req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "claude/claude-sonnet-5-6",
            "metadata": { "thread_id": "assistant:thr-eph-2" },
            "input": "Tiếp tục"
        }))
        .expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-eph-r2".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("ok");
        assert!(matches!(out, TurnOutcome::FinalAnswer { .. }));

        let sent = captured.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert!(!sent[0].force_reload_conversation);
        assert!(!sent[1].force_reload_conversation);
        assert!(sent[2].force_reload_conversation);
        assert_eq!(sent[3].existing_conversation_id, None);

        let perf_raw =
            fs::read_to_string(engine.telemetry().performance_log_path()).expect("read perf");
        let perf_json: serde_json::Value =
            serde_json::from_str(perf_raw.lines().last().expect("line")).expect("json");
        assert_eq!(perf_json["sessionAction"], "reset_recovered");
        assert_eq!(
            perf_json["sessionResetReason"],
            "conversation_not_found:force_reload"
        );
        assert_eq!(
            perf_json["conversationId"],
            "ephemeral:claude:surf-p1:nonce2"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn execute_ephemeral_turn_forces_temporary_mode_without_persisting_conversation() {
        struct EphemeralCaptureAdapter {
            seen: Arc<Mutex<Vec<bool>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for EphemeralCaptureAdapter {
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
                self.seen.lock().unwrap().push(input.use_saved_chats);
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Câu trả lời nhanh.[[/RESP]]".to_string(),
                    conversation_id: Some("ephemeral:gemini:s1:nonce".to_string()),
                    extraction_source: "mock".to_string(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eph-exec-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                use_saved_chats: true,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(EphemeralCaptureAdapter {
            seen: Arc::clone(&seen),
        }));

        let req = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "Giải thích nhanh khái niệm này"
        }))
        .expect("norm");
        let out = engine
            .execute_ephemeral_turn(
                TurnExecutionRequest {
                    turn_id: "side_test_1".into(),
                    normalized: req,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: false,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await
            .expect("ok");
        assert!(matches!(out, TurnOutcome::FinalAnswer { .. }));
        assert_eq!(*seen.lock().unwrap(), vec![false]);
        assert!(engine.conversations.get("side_test_1").is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn force_ephemeral_with_conv_key_reuses_temporary_session_and_delta_prompt() {
        type SeenTurn = (bool, Option<String>, String);
        struct SessionEphAdapter {
            seen: Arc<Mutex<Vec<SeenTurn>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for SessionEphAdapter {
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
                self.seen.lock().unwrap().push((
                    input.use_saved_chats,
                    input.existing_conversation_id.clone(),
                    input.prompt.clone(),
                ));
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Đã xử lý xong.[[/RESP]]".to_string(),
                    conversation_id: Some("ephemeral:gemini:s1:sticky_nonce".to_string()),
                    extraction_source: "mock".to_string(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-eph-sticky-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                use_saved_chats: true,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(SessionEphAdapter {
            seen: Arc::clone(&seen),
        }));

        let make_req = |text: &str| {
            hub_protocol::CodexPayloadNormalizer::normalize(&json!({
                "model": "gemini/auto",
                "metadata": { "thread_id": "assistant:delegate_abc_studio" },
                "tools": [{
                    "type": "function",
                    "name": "read_file",
                    "description": "Đọc tệp",
                    "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
                }],
                "input": text
            }))
            .expect("norm")
        };

        let opts = TurnExecutionOptions {
            force_ephemeral: true,
            prefer_idle_profile: true,
            allowed_skills: None,
        };
        engine
            .execute_turn_with_options(
                TurnExecutionRequest {
                    turn_id: "del_t1".into(),
                    normalized: make_req("Lập dàn ý tập 1"),
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                opts.clone(),
                None,
            )
            .await
            .expect("t1 ok");

        engine
            .execute_turn_with_options(
                TurnExecutionRequest {
                    turn_id: "del_t2".into(),
                    normalized: make_req("Viết chi tiết mở đầu"),
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Assistant,
                },
                opts,
                None,
            )
            .await
            .expect("t2 ok");

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2);
        // Cả 2 lượt đều ép Temporary (use_saved_chats == false).
        assert!(!recorded[0].0);
        assert!(!recorded[1].0);
        // Lượt 1 mở mới; lượt 2 tái sử dụng đúng tab Temporary cũ.
        assert_eq!(recorded[0].1, None);
        assert_eq!(
            recorded[1].1.as_deref(),
            Some("ephemeral:gemini:s1:sticky_nonce")
        );
        // Lượt 1 khai báo công cụ; lượt 2 gửi delta gọn không lặp lại catalog.
        assert!(recorded[0].2.contains("[CÔNG CỤ KHẢ DỤNG]"));
        assert!(!recorded[1].2.contains("[CÔNG CỤ KHẢ DỤNG]"));
        let _ = fs::remove_dir_all(&tmp);
    }

    struct SlowSpeechAdapter {
        delay_ms: u64,
    }

    #[async_trait::async_trait]
    impl SpeechSynthesisProvider for SlowSpeechAdapter {
        async fn synthesize_speech(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: SpeechTurnInput,
        ) -> Result<SpeechTurnOutput, HubError> {
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            Ok(SpeechTurnOutput {
                mime_type: "audio/wav".into(),
                audio_bytes: vec![1, 2, 3, 4],
            })
        }
    }

    #[tokio::test]
    async fn media_and_early_turn_failures_emit_live_turns_and_diagnostics() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-media-diag-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "g1", None)
            .expect("g1");
        profiles
            .create_profile(ProviderId::AiStudio, "s1", None)
            .expect("s1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let telemetry = TelemetryStore::new(&tmp);
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            telemetry.clone(),
            TurnEngineConfig::default(),
        ));
        engine.register_image_provider(
            ProviderId::Gemini,
            Arc::new(RecordingImageAdapter {
                used_profiles: Mutex::new(Vec::new()),
            }),
        );
        engine.register_speech_provider(
            ProviderId::AiStudio,
            Arc::new(SlowSpeechAdapter { delay_ms: 0 }),
        );

        // 1. Tạo ảnh thành công -> ghi response-parse category=image + performance.jsonl.
        engine
            .generate_image_with_client(
                ProviderId::Gemini,
                ImageTurnInput {
                    prompt: "Test image".into(),
                    profile_id: None,
                    size: None,
                    aspect_ratio: None,
                    reference_images: Vec::new(),
                    model_slug: Some("image".into()),
                },
                TurnClientType::Assistant,
            )
            .await
            .expect("img ok");

        // 2. TTS thành công -> ghi response-parse category=speech.
        engine
            .synthesize_speech_with_client(
                ProviderId::AiStudio,
                SpeechTurnInput {
                    text: "Xin chào podcast".into(),
                    voice: Some("Umbriel".into()),
                    model_slug: "gemini-2.5-pro-preview-tts".into(),
                    temperature: Some(1.0),
                    speakers: Vec::new(),
                },
                None,
                TurnClientType::Api,
            )
            .await
            .expect("tts ok");

        // 3. TTS chậm có thể xem trong live_turns và hủy từ Dashboard.
        let engine_cancel = Arc::clone(&engine);
        engine_cancel.register_speech_provider(
            ProviderId::AiStudio,
            Arc::new(SlowSpeechAdapter { delay_ms: 5_000 }),
        );
        let engine_task = Arc::clone(&engine_cancel);
        let handle = tokio::spawn(async move {
            engine_task
                .synthesize_speech_with_client(
                    ProviderId::AiStudio,
                    SpeechTurnInput {
                        text: "Long speech".into(),
                        voice: None,
                        model_slug: "gemini-2.5-pro-preview-tts".into(),
                        temperature: None,
                        speakers: Vec::new(),
                    },
                    None,
                    TurnClientType::Api,
                )
                .await
        });
        let mut cancelled = false;
        for _ in 0..40 {
            let live = engine_cancel.snapshot_live_turns();
            if let Some(t) = live.iter().find(|x| x.turn_id.starts_with("tts_")) {
                assert!(engine_cancel.cancel_turn(&t.turn_id));
                cancelled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(cancelled, "expected TTS turn to appear in live_turns");
        assert!(handle.await.expect("join").is_err());

        // 4. execute_turn lỗi sớm (thiếu adapter) -> vẫn ghi Diagnostics.
        let normalized = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "claude/auto",
            "input": "hello"
        }))
        .expect("norm");
        let early_err = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t-missing-adapter".into(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: false,
                    raw_passthrough: false,
                    project_root: None,
                    client_type: TurnClientType::Api,
                },
                None,
            )
            .await;
        assert!(early_err.is_err());

        let img_diags = telemetry.list_diagnostics(None, Some("image"), 20);
        assert_eq!(img_diags.len(), 1);
        assert_eq!(img_diags[0].status, "ok");
        let speech_diags = telemetry.list_diagnostics(None, Some("speech"), 20);
        assert_eq!(speech_diags.len(), 2);
        assert!(speech_diags.iter().any(|d| d.status == "ok"));
        assert!(speech_diags.iter().any(|d| d.status == "error"));
        let browser_diags = telemetry.list_diagnostics(None, Some("browser"), 20);
        assert!(browser_diags
            .iter()
            .any(|d| d.trace_id.as_deref() == Some("t-missing-adapter")));
        let perf_raw = fs::read_to_string(telemetry.performance_log_path()).expect("perf log");
        assert!(perf_raw.lines().filter(|l| !l.trim().is_empty()).count() >= 3);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skips_speech_failover_for_macos_webview_60s_limit() {
        assert!(!is_retryable_speech_failover_error(&HubError::Upstream(
            "[AI Studio WebView 60s Limit] macOS WKWebView tự ngắt kết nối fetch sau 60s... Connection interrupted".into()
        )));
        assert!(is_retryable_speech_failover_error(&HubError::Upstream(
            "[AI Studio Web Error] Connection interrupted. Keep this app open...".into()
        )));
    }

    #[tokio::test]
    async fn single_profile_canned_refusal_resets_assistant_session_for_resume_handshake() {
        struct RefusalThenCaptureAdapter {
            calls: AtomicUsize,
            captured: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for RefusalThenCaptureAdapter {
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
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.captured.lock().unwrap().push(input);
                if n == 0 {
                    return Ok(WebTextTurnOutput {
                        raw_response: "[[RESP]]Tôi đã đọc xong bước 1.[[/RESP]]".into(),
                        conversation_id: Some("gem_conv_old".into()),
                        extraction_source: "clipboard-copy".into(),
                        elapsed_ms: 10,
                        timing: Default::default(),
                    });
                }
                if n <= 3 {
                    return Ok(WebTextTurnOutput {
                        raw_response: "Tôi không được lập trình để làm điều đó.".into(),
                        conversation_id: Some("gem_conv_old".into()),
                        extraction_source: "clipboard-copy".into(),
                        elapsed_ms: 10,
                        timing: Default::default(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Đã tiếp tục thành công.[[/RESP]]".into(),
                    conversation_id: Some("gem_conv_new".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-cr-single-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .set_auth_status(
                ProviderId::Gemini,
                "p1",
                hub_browser_host::ProfileAuthStatus::SignedIn,
            )
            .expect("sign in");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                max_protocol_retries: 2,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(RefusalThenCaptureAdapter {
            calls: AtomicUsize::new(0),
            captured: Arc::clone(&captured),
        }));

        let make_req = |turn_id: &str, input: &str, with_hist: bool| {
            let mut norm = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
                "model": "gemini/auto",
                "input": input,
                "metadata": { "thread_id": "assistant:t_rp_f99d" },
                "tools": [{
                    "type": "function",
                    "name": "read_file",
                    "description": "Đọc tệp",
                    "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
                }]
            }))
            .expect("norm");
            if with_hist {
                norm.prior_history.push(hub_core::NormalizedTurn {
                    id: Some("1".into()),
                    role: hub_core::NormalizedTurnRole::User,
                    content: "Rà soát dự án SyncPhoto".into(),
                    tool_name: None,
                    call_id: None,
                    is_user_text: true,
                });
            }
            TurnExecutionRequest {
                turn_id: turn_id.into(),
                normalized: norm,
                explicit_profile_id: None,
                reasoning_effort: None,
                retain_surface: true,
                raw_passthrough: false,
                client_type: TurnClientType::Assistant,
                project_root: None,
            }
        };

        // Turn 1 ok -> lưu remote_conversation_id & assistant_sessions snapshot.
        engine
            .execute_turn(make_req("t1", "Rà soát dự án SyncPhoto", false), None)
            .await
            .expect("turn 1 ok");
        // Turn 2 dính CannedRefusal hết retry -> xóa cả remote_conversation_id lẫn assistant_sessions.
        let err = engine
            .execute_turn(make_req("t2", "Đọc tiếp", true), None)
            .await
            .expect_err("turn 2 should fail with CannedRefusal");
        assert!(matches!(
            err,
            HubError::Protocol {
                code: WebProtocolErrorCode::CannedRefusal,
                ..
            }
        ));
        // Turn 3 (Resume) mở chat mới trên cùng profile p1 -> BẮT BUỘC là FirstHandshake đầy đủ [[CALL]] + công cụ + khôi phục.
        engine
            .execute_turn(make_req("t3", "Tiếp tục làm tiếp", true), None)
            .await
            .expect("turn 3 resume ok");

        let sent = captured.lock().unwrap().clone();
        let resume_input = sent.last().expect("resume prompt");
        assert_eq!(resume_input.existing_conversation_id, None);
        assert!(resume_input.prompt.contains("[CÔNG CỤ KHẢ DỤNG]"));
        assert!(resume_input.prompt.contains("[[CALL]]"));
        assert!(resume_input.prompt.contains("[KHÔI PHỤC PHIÊN LÀM VIỆC]"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn canned_refusal_auto_failovers_to_alternate_profile_with_handshake() {
        struct ProfileAwareRefusalAdapter {
            captured: Arc<Mutex<Vec<(String, WebTextTurnInput)>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for ProfileAwareRefusalAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.captured
                    .lock()
                    .unwrap()
                    .push((surface.profile_id.clone(), input));
                if surface.profile_id == "p1" {
                    return Ok(WebTextTurnOutput {
                        raw_response: "Tôi không thể giúp bạn việc đó, vì tôi chỉ là một mô hình ngôn ngữ nên không thể hiểu điều đó.".into(),
                        conversation_id: Some("gem_p1".into()),
                        extraction_source: "clipboard-copy".into(),
                        elapsed_ms: 10,
                        timing: Default::default(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Hoàn tất trên p2.[[/RESP]]".into(),
                    conversation_id: Some("gem_p2".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        let tmp =
            std::env::temp_dir().join(format!("codex-hub-cr-fo-{}", uuid::Uuid::new_v4().simple()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        for id in ["p1", "p2"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
            profiles
                .set_auth_status(
                    ProviderId::Gemini,
                    id,
                    hub_browser_host::ProfileAuthStatus::SignedIn,
                )
                .expect("sign in");
        }
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                max_protocol_retries: 2,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(ProfileAwareRefusalAdapter {
            captured: Arc::clone(&captured),
        }));

        let (tx, mut rx) = mpsc::channel(16);
        let norm = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "Phân tích kiến trúc",
            "metadata": { "thread_id": "assistant:t_cr_fo" },
            "tools": [{
                "type": "function",
                "name": "read_file",
                "description": "Đọc tệp",
                "parameters": { "type": "object", "properties": { "path": { "type": "string" } } }
            }]
        }))
        .expect("norm");

        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t_cr_fo".into(),
                    normalized: norm,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                    client_type: TurnClientType::Assistant,
                    project_root: None,
                },
                Some(tx),
            )
            .await
            .expect("should failover to p2 and succeed");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { ref profile_id, .. } if profile_id == "p2")
        );

        let mut saw_failover = false;
        while let Ok(ev) = rx.try_recv() {
            if let TurnStatusEvent::ProfileFailover { from, to, reason } = ev {
                if from == "p1" && to == "p2" && reason == "canned_refusal" {
                    saw_failover = true;
                }
            }
        }
        assert!(
            saw_failover,
            "expected ProfileFailover event canned_refusal"
        );

        let sent = captured.lock().unwrap().clone();
        // Trên Gemini Assistant, p1 chỉ thử tối đa 2 lần (reload 1 lần) trước khi nhảy sang p2.
        let p1_calls = sent.iter().filter(|(pid, _)| pid == "p1").count();
        assert!(p1_calls <= 2, "p1_calls={p1_calls}");
        let (last_pid, last_in) = sent.last().expect("p2 call");
        assert_eq!(last_pid, "p2");
        assert!(last_in.prompt.contains("[CÔNG CỤ KHẢ DỤNG]"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn browser_timeout_and_acquire_error_failover_to_backup_profile() {
        struct FailAcquireP1Host {
            fail_p1: bool,
        }
        #[async_trait]
        impl BrowserSurfaceHost for FailAcquireP1Host {
            async fn acquire_surface(
                &self,
                req: SurfaceAcquireRequest,
            ) -> Result<AcquiredSurfaceDescriptor, HubError> {
                if self.fail_p1 && req.profile_id == "p1" {
                    return Err(HubError::Upstream("tab crashed on p1".into()));
                }
                Ok(AcquiredSurfaceDescriptor {
                    surface_id: format!("surf_{}", req.profile_id),
                    provider: req.provider,
                    profile_id: req.profile_id,
                    cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                    target_url: "about:blank".into(),
                    reused: false,
                    acquire_ms: 1,
                })
            }
            async fn release_surface(&self, _id: &str, _retain: bool) -> Result<(), HubError> {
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
        struct TimeoutOnP1Adapter;
        #[async_trait]
        impl WebTextTurnProvider for TimeoutOnP1Adapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                if surface.profile_id == "p1" {
                    return Err(HubError::BrowserIdleTimeout {
                        elapsed_ms: 45_000,
                        message: "p1 hung".into(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]OK trên p2.[[/RESP]]".into(),
                    conversation_id: Some("gem_p2".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        for fail_acquire in [false, true] {
            let tmp = std::env::temp_dir().join(format!(
                "codex-hub-bfo-{fail_acquire}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            let profiles = ProfileStore::new(&tmp);
            for id in ["p1", "p2"] {
                profiles
                    .create_profile(ProviderId::Gemini, id, None)
                    .expect(id);
                profiles
                    .set_auth_status(
                        ProviderId::Gemini,
                        id,
                        hub_browser_host::ProfileAuthStatus::SignedIn,
                    )
                    .expect("sign in");
            }
            let limits = LimitStore::new(&tmp);
            let failover = ProfileFailoverCoordinator::new(
                profiles,
                limits.clone(),
                FailoverSettings::default(),
            );
            let engine = WebTurnEngine::new(
                Arc::new(FailAcquireP1Host {
                    fail_p1: fail_acquire,
                }),
                failover,
                limits,
                ModelCatalogStore::new(&tmp),
                TelemetryStore::new(&tmp),
                TurnEngineConfig {
                    heartbeat_interval_ms: 200,
                    refusal_reload_backoff_ms: (0, 0),
                    ..TurnEngineConfig::default()
                },
            );
            engine.register_text_provider(Arc::new(TimeoutOnP1Adapter));
            let norm = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
                "model": "gemini/auto",
                "input": "hello",
                "metadata": { "thread_id": "assistant:t_bfo" }
            }))
            .expect("norm");
            let out = engine
                .execute_turn(
                    TurnExecutionRequest {
                        turn_id: "t_bfo".into(),
                        normalized: norm,
                        explicit_profile_id: None,
                        reasoning_effort: None,
                        retain_surface: true,
                        raw_passthrough: false,
                        client_type: TurnClientType::Assistant,
                        project_root: None,
                    },
                    None,
                )
                .await
                .expect("should failover to p2");
            assert!(
                matches!(out, TurnOutcome::FinalAnswer { ref profile_id, .. } if profile_id == "p2")
            );
            let _ = fs::remove_dir_all(&tmp);
        }
    }

    #[tokio::test]
    async fn safeguard_blocked_does_not_failover_to_other_profiles() {
        struct SafeguardAdapter {
            called_profiles: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for SafeguardAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.called_profiles
                    .lock()
                    .unwrap()
                    .push(surface.profile_id.clone());
                Err(HubError::SafeguardBlocked {
                    provider: ProviderId::Gemini,
                    message: "google.com/sorry unusual traffic".into(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-sg-nofo-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let called = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        for id in ["p1", "p2"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
            profiles
                .set_auth_status(
                    ProviderId::Gemini,
                    id,
                    hub_browser_host::ProfileAuthStatus::SignedIn,
                )
                .expect("sign in");
        }
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(SafeguardAdapter {
            called_profiles: Arc::clone(&called),
        }));
        let norm = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/auto",
            "input": "hello"
        }))
        .expect("norm");
        let err = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t_sg_nofo".into(),
                    normalized: norm,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: false,
                    raw_passthrough: false,
                    client_type: TurnClientType::Assistant,
                    project_root: None,
                },
                None,
            )
            .await
            .expect_err("must fail-fast");
        assert!(matches!(err, HubError::SafeguardBlocked { .. }));
        assert_eq!(*called.lock().unwrap(), vec!["p1".to_string()]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn failover_filters_by_preferred_profiles_for_model() {
        struct ProOnlyRefusalAdapter {
            called: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait]
        impl WebTextTurnProvider for ProOnlyRefusalAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                surface: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.called.lock().unwrap().push(surface.profile_id.clone());
                if surface.profile_id == "p1" {
                    return Ok(WebTextTurnOutput {
                        raw_response: "Tôi không được lập trình để làm điều đó.".into(),
                        conversation_id: Some("gem_p1".into()),
                        extraction_source: "clipboard-copy".into(),
                        elapsed_ms: 10,
                        timing: Default::default(),
                    });
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]OK từ Pro p3.[[/RESP]]".into(),
                    conversation_id: Some("gem_p3".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 10,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "codex-hub-pref-fo-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let called = Arc::new(Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        for id in ["p1", "p2", "p3"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
            profiles
                .set_auth_status(
                    ProviderId::Gemini,
                    id,
                    hub_browser_host::ProfileAuthStatus::SignedIn,
                )
                .expect("sign in");
        }
        let catalog = ModelCatalogStore::new(&tmp);
        let helium = DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "helium".into(),
            display_name: "Helium".into(),
            remote_model_id: None,
            supports_reasoning: true,
            supported_reasoning_levels: vec!["high".into()],
            priority: 1,
        };
        let flash = DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "flash".into(),
            display_name: "Flash".into(),
            remote_model_id: None,
            supports_reasoning: false,
            supported_reasoning_levels: vec![],
            priority: 2,
        };
        catalog
            .replace_provider_models_by_profiles(
                ProviderId::Gemini,
                &[
                    ("p1".into(), vec![helium.clone()]),
                    ("p2".into(), vec![flash]),
                    ("p3".into(), vec![helium]),
                ],
                true,
            )
            .expect("catalog");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            catalog,
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                heartbeat_interval_ms: 200,
                refusal_reload_backoff_ms: (0, 0),
                max_protocol_retries: 2,
                ..TurnEngineConfig::default()
            },
        );
        engine.register_text_provider(Arc::new(ProOnlyRefusalAdapter {
            called: Arc::clone(&called),
        }));
        let norm = hub_protocol::CodexPayloadNormalizer::normalize(&json!({
            "model": "gemini/helium",
            "input": "hello",
            "metadata": { "thread_id": "assistant:t_pref_fo" }
        }))
        .expect("norm");
        let out = engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: "t_pref_fo".into(),
                    normalized: norm,
                    explicit_profile_id: None,
                    reasoning_effort: Some("high".into()),
                    retain_surface: false,
                    raw_passthrough: false,
                    client_type: TurnClientType::Assistant,
                    project_root: None,
                },
                None,
            )
            .await
            .expect("should jump straight to p3");
        assert!(
            matches!(out, TurnOutcome::FinalAnswer { ref profile_id, .. } if profile_id == "p3")
        );
        assert!(!called.lock().unwrap().iter().any(|p| p == "p2"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
