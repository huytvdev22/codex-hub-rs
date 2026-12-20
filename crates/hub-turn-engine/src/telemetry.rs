//! Lưu trữ telemetry cục bộ (`performance.jsonl`, `response-parse.jsonl`, `turn-traces/`).

use hub_core::{
    atomic_write_private_file, ensure_private_dir, HubError, ProviderId, WebProtocolErrorCode,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// Bản ghi truy vết cho từng lượt chạy (`turn-traces/<trace_id>.json`).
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

/// Bản ghi chẩn đoán parse (`response-parse.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseParseLogRecord {
    pub id: String,
    pub timestamp_ms: u64,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model_slug: String,
    pub status: String,
    pub error_code: Option<WebProtocolErrorCode>,
    pub raw_response_preview: String,
    pub raw_response_chars: usize,
}

/// Kho ghi telemetry dưới `<hub_home>/logs/`.
#[derive(Debug, Clone)]
pub struct TelemetryStore {
    hub_home: PathBuf,
}

impl TelemetryStore {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        Self {
            hub_home: hub_home.into(),
        }
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.hub_home.join("logs")
    }

    pub fn performance_log_path(&self) -> PathBuf {
        self.logs_dir().join("performance.jsonl")
    }

    pub fn response_parse_log_path(&self) -> PathBuf {
        self.logs_dir().join("response-parse.jsonl")
    }

    pub fn turn_traces_dir(&self) -> PathBuf {
        self.logs_dir().join("turn-traces")
    }

    pub fn append_performance(&self, record: &TurnTraceRecord) -> Result<(), HubError> {
        let line = serde_json::to_string(record)
            .map_err(|e| HubError::Internal(format!("Serialize performance log lỗi: {e}")))?;
        append_private_jsonl(&self.performance_log_path(), &line)
    }

    pub fn append_response_parse(&self, record: &ResponseParseLogRecord) -> Result<(), HubError> {
        let line = serde_json::to_string(record)
            .map_err(|e| HubError::Internal(format!("Serialize response-parse log lỗi: {e}")))?;
        append_private_jsonl(&self.response_parse_log_path(), &line)
    }

    pub fn write_turn_trace(&self, record: &TurnTraceRecord) -> Result<PathBuf, HubError> {
        let safe_id: String = record
            .trace_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        let file_name = if safe_id.is_empty() {
            format!("trace-{}.json", unix_now_ms())
        } else {
            format!("{safe_id}.json")
        };
        let path = self.turn_traces_dir().join(file_name);
        let bytes = serde_json::to_vec_pretty(record)
            .map_err(|e| HubError::Internal(format!("Serialize turn trace lỗi: {e}")))?;
        atomic_write_private_file(&path, &bytes)?;
        Ok(path)
    }
}

fn append_private_jsonl(path: &Path, line: &str) -> Result<(), HubError> {
    let parent = path
        .parent()
        .ok_or_else(|| HubError::InvalidRequest("Đường dẫn log thiếu thư mục cha".into()))?;
    ensure_private_dir(parent)?;

    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    writeln!(file, "{line}")?;
    file.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(crate) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn preview_text(raw: &str, max_chars: usize) -> String {
    raw.chars().take(max_chars).collect()
}
