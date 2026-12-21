//! Động cơ điều phối lượt chạy Web AI dùng chung (`WebTurnEngine`), catalog model,
//! trạng thái hội thoại và telemetry cục bộ.

pub mod catalog;
pub mod conversation;
pub mod engine;
pub mod prompt_context;
pub mod state_stores;
pub mod telemetry;

pub use catalog::{default_gemini_auto_entry, ModelCatalogEntry, ModelCatalogStore};
pub use conversation::{ConversationRegistry, ConversationTrackState, RecordConversationTurn};
pub use engine::{
    LiveTurnEvent, LiveTurnPhase, LiveTurnSnapshot, TokenUsageEstimate, TurnClientType,
    TurnEngineConfig, TurnExecutionRequest, TurnOutcome, TurnStatusEvent, WebTurnEngine,
};
pub use state_stores::{
    ResponseStateRecord, ResponsesStateStore, ThreadProviderBinding, ThreadProviderBindingStore,
    V2ConversationRecord, V2ConversationStore,
};
pub use telemetry::{
    sample_system_resources, DashboardRecentEvent, DashboardTodayStats, DiagnosticDetailRecord,
    DiagnosticsRetentionSettings, PerformanceMetricsBreakdown, PerformanceSessionRecord,
    ResourceSample, ResponseParseLogRecord, TelemetryStore, TurnTraceAttempt, TurnTraceRecord,
    UsageBucketStats, UsageFooterSettings, UsageStatsSnapshot,
};
