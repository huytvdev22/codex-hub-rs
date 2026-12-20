//! Khung điều phối lượt chạy Web AI dùng chung (`WebTurnEngine`, hiện thực hóa ở Chặng 3).

use hub_core::ProviderId;
use serde::{Deserialize, Serialize};

/// Phân rã thời gian từng pha của một turn để ghi vào `performance.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceMetricsBreakdown {
    pub acquire_ms: u64,
    pub cdp_connect_ms: u64,
    pub model_select_ms: u64,
    pub time_to_submit_ms: u64,
    pub total_turn_ms: u64,
}

/// Bản ghi truy vết cho từng lượt chạy (`turn-traces/`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTraceRecord {
    pub trace_id: String,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model_slug: String,
    pub breakdown: PerformanceMetricsBreakdown,
    pub extraction_source: Option<String>,
}
