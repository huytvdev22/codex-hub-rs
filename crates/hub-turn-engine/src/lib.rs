//! Động cơ điều phối lượt chạy Web AI dùng chung (`WebTurnEngine`), catalog model,
//! trạng thái hội thoại và telemetry cục bộ.

pub mod catalog;
pub mod conversation;
pub mod engine;
pub mod telemetry;

pub use catalog::{default_gemini_auto_entry, ModelCatalogEntry, ModelCatalogStore};
pub use conversation::{ConversationRegistry, ConversationTrackState, RecordConversationTurn};
pub use engine::{
    TokenUsageEstimate, TurnEngineConfig, TurnExecutionRequest, TurnOutcome, TurnStatusEvent,
    WebTurnEngine,
};
pub use telemetry::{
    PerformanceMetricsBreakdown, ResponseParseLogRecord, TelemetryStore, TurnTraceRecord,
};
