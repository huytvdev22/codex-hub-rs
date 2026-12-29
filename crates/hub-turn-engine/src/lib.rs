//! Động cơ điều phối lượt chạy Web AI dùng chung (`WebTurnEngine`), catalog model,
//! trạng thái hội thoại và telemetry cục bộ.

pub mod assistant_session;
pub mod catalog;
pub mod conversation;
pub mod engine;
pub mod prompt_context;
pub mod state_stores;
pub mod telemetry;

pub use assistant_session::{
    canonical_tool_calls_signature, normalize_environment_for_digest, sha256_hex_16,
    sha256_hex_full, AssistantPromptSessionStore,
};

pub use catalog::{default_gemini_auto_entry, ModelCatalogEntry, ModelCatalogStore};
pub use conversation::{ConversationRegistry, ConversationTrackState, RecordConversationTurn};
pub use engine::{
    EnrichedProfileLimit, LiveTurnEvent, LiveTurnPhase, LiveTurnSnapshot, ModelsRefreshReport,
    ProfileModelScanReport, TokenUsageEstimate, TurnClientType, TurnEngineConfig,
    TurnExecutionOptions, TurnExecutionRequest, TurnOutcome, TurnStatusEvent, WebTurnEngine,
};
pub use state_stores::{
    ResponseStateRecord, ResponsesStateStore, ThreadProviderBinding, ThreadProviderBindingStore,
    V2ConversationRecord, V2ConversationStore,
};
pub use telemetry::{
    compute_tokens_per_sec, sample_system_resources, DashboardRecentEvent, DashboardTodayStats,
    DiagnosticDetailRecord, DiagnosticsRetentionSettings, PerformanceMetricsBreakdown,
    PerformanceSessionRecord, ResourceSample, ResponseParseLogRecord, TelemetryStore,
    TurnTraceAttempt, TurnTraceRecord, TurnTraceStepRecord, UsageBucketStats, UsageFooterSettings,
    UsageStatsSnapshot,
};
