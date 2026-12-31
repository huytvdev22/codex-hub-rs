//! Lưu trữ telemetry cục bộ: `performance.jsonl`, `performance-sessions.json`,
//! `response-parse.jsonl`, `diagnostics-settings.json`, `usage-stats.json`,
//! `usage-settings.json` và `turn-traces/`.

use hub_core::{
    atomic_write_private_file, ensure_private_dir, HubError, ProviderId, WebProtocolErrorCode,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessesToUpdate, System};
use uuid::Uuid;

/// Suy luận `category` mặc định không bao giờ rỗng cho bản ghi chẩn đoán `rp_...`.
pub fn infer_diagnostic_category(status: &str, error_code: Option<WebProtocolErrorCode>) -> String {
    if matches!(error_code, Some(WebProtocolErrorCode::CannedRefusal)) {
        return "canned_refusal".to_string();
    }
    if status.eq_ignore_ascii_case("protocol_error") || error_code.is_some() {
        return "protocol".to_string();
    }
    "response".to_string()
}

/// Chuẩn hóa giá trị `category` đọc từ đĩa (kể cả bản ghi cũ `null` hoặc `"ok"`/`"protocol_error"`).
pub fn normalize_diagnostic_category(
    raw: Option<&str>,
    status: &str,
    error_code: Option<WebProtocolErrorCode>,
) -> String {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("ok") | Some("response") => "response".to_string(),
        Some("protocol_error") | Some("protocol") => "protocol".to_string(),
        Some("canned_refusal") => "canned_refusal".to_string(),
        Some("auth_error") | Some("auth") => "auth".to_string(),
        Some("quota_error") | Some("quota") => "quota".to_string(),
        Some("tts") | Some("speech") => "speech".to_string(),
        Some("blocked") | Some("browser") | Some("image") | Some("bridge") => {
            raw.unwrap_or("response").trim().to_ascii_lowercase()
        }
        Some(other) if !other.is_empty() => other.to_string(),
        _ => infer_diagnostic_category(status, error_code),
    }
}

fn canonical_filter_category(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ok" | "response" => "response".to_string(),
        "protocol_error" | "protocol" => "protocol".to_string(),
        "auth_error" | "auth" => "auth".to_string(),
        "quota_error" | "quota" => "quota".to_string(),
        "tts" | "speech" => "speech".to_string(),
        other => other.to_string(),
    }
}

const MAX_RAW_RESPONSE_STORED_CHARS: usize = 32_768;
const MAX_TRACE_PROMPT_PREVIEW_CHARS: usize = 2_000;
const MAX_TRACE_RESPONSE_CHARS: usize = 16_384;
const MAX_PERFORMANCE_SESSIONS: usize = 50;
const MAX_SESSION_TRACES: usize = 200;
const MAX_TRACE_STEPS: usize = 64;

/// Tính tốc độ sinh token đầu ra (`tok/s`), làm tròn 1 chữ số thập phân.
/// Trả về `None` nếu thiếu token đầu ra hoặc thời gian sinh bằng 0.
pub fn compute_tokens_per_sec(output_tokens: u64, duration_ms: u64) -> Option<f64> {
    if output_tokens == 0 || duration_ms == 0 {
        return None;
    }
    let rate = output_tokens as f64 / (duration_ms as f64 / 1000.0);
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    Some((rate * 10.0).round() / 10.0)
}

/// Phân rã thời gian từng pha của một turn để ghi vào `performance.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceMetricsBreakdown {
    pub acquire_ms: u64,
    pub cdp_connect_ms: u64,
    pub model_select_ms: u64,
    pub time_to_submit_ms: u64,
    #[serde(default)]
    pub generation_ms: u64,
    pub total_turn_ms: u64,
}

impl PerformanceMetricsBreakdown {
    /// Thời gian sinh LLM hiệu dụng (ưu tiên `generation_ms` đo thật; fallback cho bản ghi cũ).
    pub fn effective_generation_ms(&self) -> u64 {
        if self.generation_ms > 0 {
            self.generation_ms
        } else {
            self.total_turn_ms.saturating_sub(self.time_to_submit_ms)
        }
    }
}

/// Chi tiết một lần thử trong cùng một turn (failover hoặc protocol retry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTraceAttempt {
    pub attempt: u8,
    pub profile_id: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<WebProtocolErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub elapsed_ms: u64,
}

/// Tóm tắt một bước thực thi trong vòng lặp tool của cùng một `trace_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTraceStepRecord {
    pub step_index: u32,
    #[serde(default)]
    pub timestamp_ms: u64,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model_slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_reset_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub breakdown: PerformanceMetricsBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_response_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<TurnTraceAttempt>,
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
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_reset_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_envelope: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_web_response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted_response: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<TurnTraceAttempt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TurnTraceStepRecord>,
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
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub raw_response: Option<String>,
    #[serde(default)]
    pub extracted_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted_response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_reset_reason: Option<String>,
    #[serde(default)]
    pub total_ms: Option<u64>,
    #[serde(default)]
    pub extraction_source: Option<String>,
    #[serde(default)]
    pub has_envelope: Option<bool>,
}

/// Thống kê tổng hợp 24h gần nhất hiển thị trên Dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTodayStats {
    pub total_turns: u64,
    pub ok_count: u64,
    pub error_count: u64,
    pub blocked_count: u64,
    pub success_rate_pct: f64,
    pub avg_total_turn_ms: u64,
    pub total_tokens: u64,
    pub chat_requests: u64,
    pub image_requests: u64,
    pub tts_requests: u64,
}

/// Sự kiện gần nhất rút gọn từ `response-parse.jsonl` (dùng cho Dashboard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRecentEvent {
    pub timestamp_ms: u64,
    pub rp_id: String,
    pub status: String,
    pub category: String,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    pub total_ms: Option<u64>,
    pub extraction_source: Option<String>,
    pub has_envelope: bool,
}

/// Chi tiết bản ghi chẩn đoán kèm đường dẫn tệp trace (nếu có).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticDetailRecord {
    pub entry: ResponseParseLogRecord,
    pub trace_file_path: Option<String>,
}

/// Cấu hình lưu trữ & dọn tự động Diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsRetentionSettings {
    pub max_entries: usize,
    pub retention_days: u32,
}

impl Default for DiagnosticsRetentionSettings {
    fn default() -> Self {
        Self {
            max_entries: 500,
            retention_days: 14,
        }
    }
}

/// Bộ đếm thống kê usage cho từng loại tác vụ (Chat / Image / TTS).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucketStats {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub items_or_chars: u64,
}

/// Ảnh chụp toàn bộ usage đã tích lũy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageStatsSnapshot {
    pub chat: UsageBucketStats,
    pub image: UsageBucketStats,
    pub tts: UsageBucketStats,
    #[serde(default)]
    pub by_provider: BTreeMap<String, UsageBucketStats>,
    pub updated_at_ms: u64,
}

/// Cài đặt hiển thị footer usage trong Desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageFooterSettings {
    pub show_usage_footer: bool,
    pub show_provider: bool,
    pub show_tokens: bool,
}

impl Default for UsageFooterSettings {
    fn default() -> Self {
        Self {
            show_usage_footer: true,
            show_provider: true,
            show_tokens: true,
        }
    }
}

/// Mẫu tài nguyên CPU/RAM lấy qua `sysinfo` khi start/stop session benchmark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSample {
    pub timestamp_ms: u64,
    pub process_rss_mb: f64,
    pub system_used_ram_mb: u64,
    pub system_total_ram_mb: u64,
    /// System CPU (%) toàn máy (giữ tên trường `cpuPercent` để tương thích ngược).
    pub cpu_percent: f32,
    /// CPU (%) riêng của tiến trình `hub-desktop` / `codex-hub`.
    #[serde(default)]
    pub process_cpu_percent: f32,
}

/// Phiên benchmark hiệu năng (bắt đầu / dừng thủ công từ UI hoặc CLI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceSessionRecord {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub started_at_ms: u64,
    pub stopped_at_ms: Option<u64>,
    pub start_sample: ResourceSample,
    pub end_sample: Option<ResourceSample>,
    pub turn_count: usize,
    pub avg_acquire_ms: u64,
    pub avg_cdp_connect_ms: u64,
    pub avg_model_select_ms: u64,
    pub avg_time_to_submit_ms: u64,
    pub avg_total_turn_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_output_tokens_per_sec: Option<f64>,
    pub traces: Vec<TurnTraceRecord>,
}

/// Kho ghi telemetry dưới `<hub_home>/logs/` và `<hub_home>/`.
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

    pub fn hub_home(&self) -> &Path {
        &self.hub_home
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.hub_home.join("logs")
    }

    pub fn performance_log_path(&self) -> PathBuf {
        self.logs_dir().join("performance.jsonl")
    }

    pub fn performance_sessions_path(&self) -> PathBuf {
        self.logs_dir().join("performance-sessions.json")
    }

    pub fn response_parse_log_path(&self) -> PathBuf {
        self.logs_dir().join("response-parse.jsonl")
    }

    pub fn diagnostics_settings_path(&self) -> PathBuf {
        self.logs_dir().join("diagnostics-settings.json")
    }

    pub fn usage_stats_path(&self) -> PathBuf {
        self.logs_dir().join("usage-stats.json")
    }

    pub fn usage_settings_path(&self) -> PathBuf {
        self.logs_dir().join("usage-settings.json")
    }

    pub fn turn_traces_dir(&self) -> PathBuf {
        self.logs_dir().join("turn-traces")
    }

    pub fn append_performance(&self, record: &TurnTraceRecord) -> Result<(), HubError> {
        // Giữ `performance.jsonl` siêu gọn (không nhúng prompt/raw response lớn).
        let compact = TurnTraceRecord {
            trace_id: record.trace_id.clone(),
            provider: record.provider,
            profile_id: record.profile_id.clone(),
            model_slug: record.model_slug.clone(),
            breakdown: record.breakdown.clone(),
            extraction_source: record.extraction_source.clone(),
            timestamp_ms: record.timestamp_ms,
            conversation_id: record.conversation_id.clone(),
            thread_id: record.thread_id.clone(),
            session_action: record.session_action.clone(),
            session_reset_reason: record.session_reset_reason.clone(),
            status: record.status.clone(),
            has_envelope: record.has_envelope,
            input_tokens: record.input_tokens,
            output_tokens: record.output_tokens,
            prompt_preview: None,
            raw_web_response: None,
            extracted_response: None,
            attempts: Vec::new(),
            steps: Vec::new(),
        };
        let line = serde_json::to_string(&compact)
            .map_err(|e| HubError::Internal(format!("Serialize performance log lỗi: {e}")))?;
        append_private_jsonl(&self.performance_log_path(), &line)?;
        let _ = self.record_trace_into_active_session(&compact);
        Ok(())
    }

    pub fn append_response_parse(&self, record: &ResponseParseLogRecord) -> Result<(), HubError> {
        let mut stored = record.clone();
        stored.category = Some(normalize_diagnostic_category(
            stored.category.as_deref(),
            &stored.status,
            stored.error_code,
        ));
        if let Some(raw) = stored.raw_response.take() {
            stored.raw_response = Some(preview_text(&raw, MAX_RAW_RESPONSE_STORED_CHARS));
        }
        if let Some(ext) = stored.extracted_response.take() {
            stored.extracted_response = Some(preview_text(&ext, MAX_RAW_RESPONSE_STORED_CHARS));
        }
        let line = serde_json::to_string(&stored)
            .map_err(|e| HubError::Internal(format!("Serialize response-parse log lỗi: {e}")))?;
        append_private_jsonl(&self.response_parse_log_path(), &line)?;
        let _ = self.prune_diagnostics();
        Ok(())
    }

    pub fn write_turn_trace(&self, record: &TurnTraceRecord) -> Result<PathBuf, HubError> {
        let mut stored = record.clone();
        if stored.timestamp_ms == 0 {
            stored.timestamp_ms = unix_now_ms();
        }
        if let Some(p) = stored.prompt_preview.take() {
            stored.prompt_preview = Some(preview_text(&p, MAX_TRACE_PROMPT_PREVIEW_CHARS));
        }
        if let Some(r) = stored.raw_web_response.take() {
            stored.raw_web_response = Some(preview_text(&r, MAX_TRACE_RESPONSE_CHARS));
        }
        if let Some(e) = stored.extracted_response.take() {
            stored.extracted_response = Some(preview_text(&e, MAX_TRACE_RESPONSE_CHARS));
        }
        let file_name = sanitize_trace_filename(&stored.trace_id);
        let path = self.turn_traces_dir().join(file_name);

        // Chống ghi đè mất lịch sử các bước trước trong vòng lặp tool dùng chung `trace_id`.
        let mut steps = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<TurnTraceRecord>(&raw).ok())
                .filter(|prev| prev.trace_id == stored.trace_id)
                .map(|prev| {
                    if !prev.steps.is_empty() {
                        prev.steps
                    } else {
                        vec![TurnTraceStepRecord {
                            step_index: 1,
                            timestamp_ms: prev.timestamp_ms,
                            provider: prev.provider,
                            profile_id: prev.profile_id,
                            model_slug: prev.model_slug,
                            conversation_id: prev.conversation_id,
                            session_action: prev.session_action,
                            session_reset_reason: prev.session_reset_reason,
                            status: prev.status,
                            breakdown: prev.breakdown,
                            input_tokens: prev.input_tokens,
                            output_tokens: prev.output_tokens,
                            raw_response_preview: prev
                                .raw_web_response
                                .as_deref()
                                .map(|s| preview_text(s, 400)),
                            attempts: prev.attempts,
                        }]
                    }
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let next_index = steps
            .last()
            .map(|s| s.step_index.saturating_add(1))
            .unwrap_or(1);
        steps.push(TurnTraceStepRecord {
            step_index: next_index,
            timestamp_ms: stored.timestamp_ms,
            provider: stored.provider,
            profile_id: stored.profile_id.clone(),
            model_slug: stored.model_slug.clone(),
            conversation_id: stored.conversation_id.clone(),
            session_action: stored.session_action.clone(),
            session_reset_reason: stored.session_reset_reason.clone(),
            status: stored.status.clone(),
            breakdown: stored.breakdown.clone(),
            input_tokens: stored.input_tokens,
            output_tokens: stored.output_tokens,
            raw_response_preview: stored
                .raw_web_response
                .as_deref()
                .map(|s| preview_text(s, 400)),
            attempts: stored.attempts.clone(),
        });
        if steps.len() > MAX_TRACE_STEPS {
            let drop_n = steps.len().saturating_sub(MAX_TRACE_STEPS);
            steps.drain(0..drop_n);
        }
        stored.steps = steps;

        let bytes = serde_json::to_vec_pretty(&stored)
            .map_err(|e| HubError::Internal(format!("Serialize turn trace lỗi: {e}")))?;
        atomic_write_private_file(&path, &bytes)?;
        Ok(path)
    }

    // ------------------------------------------------------------------
    // Usage Stats & Footer Settings
    // ------------------------------------------------------------------

    pub fn get_usage_stats(&self) -> Result<UsageStatsSnapshot, HubError> {
        let path = self.usage_stats_path();
        if !path.is_file() {
            return Ok(UsageStatsSnapshot::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::Internal(format!("Đọc usage-stats.json lỗi: {e}")))
    }

    pub fn record_chat_usage(
        &self,
        provider: ProviderId,
        input_tokens: usize,
        output_tokens: usize,
    ) -> Result<(), HubError> {
        let mut snap = self.get_usage_stats().unwrap_or_default();
        let in_tok = input_tokens as u64;
        let out_tok = output_tokens as u64;
        let tot = in_tok.saturating_add(out_tok);
        snap.chat.requests = snap.chat.requests.saturating_add(1);
        snap.chat.input_tokens = snap.chat.input_tokens.saturating_add(in_tok);
        snap.chat.output_tokens = snap.chat.output_tokens.saturating_add(out_tok);
        snap.chat.total_tokens = snap.chat.total_tokens.saturating_add(tot);

        let prov = snap
            .by_provider
            .entry(provider.as_slug().to_string())
            .or_default();
        prov.requests = prov.requests.saturating_add(1);
        prov.input_tokens = prov.input_tokens.saturating_add(in_tok);
        prov.output_tokens = prov.output_tokens.saturating_add(out_tok);
        prov.total_tokens = prov.total_tokens.saturating_add(tot);
        snap.updated_at_ms = unix_now_ms();
        self.save_usage_stats(&snap)
    }

    pub fn record_image_usage(
        &self,
        provider: ProviderId,
        image_count: u64,
    ) -> Result<(), HubError> {
        let mut snap = self.get_usage_stats().unwrap_or_default();
        snap.image.requests = snap.image.requests.saturating_add(1);
        snap.image.items_or_chars = snap.image.items_or_chars.saturating_add(image_count.max(1));
        let prov = snap
            .by_provider
            .entry(provider.as_slug().to_string())
            .or_default();
        prov.requests = prov.requests.saturating_add(1);
        prov.items_or_chars = prov.items_or_chars.saturating_add(image_count.max(1));
        snap.updated_at_ms = unix_now_ms();
        self.save_usage_stats(&snap)
    }

    pub fn record_tts_usage(&self, provider: ProviderId, chars: u64) -> Result<(), HubError> {
        let mut snap = self.get_usage_stats().unwrap_or_default();
        snap.tts.requests = snap.tts.requests.saturating_add(1);
        snap.tts.items_or_chars = snap.tts.items_or_chars.saturating_add(chars);
        let prov = snap
            .by_provider
            .entry(provider.as_slug().to_string())
            .or_default();
        prov.requests = prov.requests.saturating_add(1);
        prov.items_or_chars = prov.items_or_chars.saturating_add(chars);
        snap.updated_at_ms = unix_now_ms();
        self.save_usage_stats(&snap)
    }

    pub fn clear_usage_stats(&self) -> Result<(), HubError> {
        self.save_usage_stats(&UsageStatsSnapshot {
            updated_at_ms: unix_now_ms(),
            ..UsageStatsSnapshot::default()
        })
    }

    fn save_usage_stats(&self, snap: &UsageStatsSnapshot) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(snap)
            .map_err(|e| HubError::Internal(format!("Serialize usage-stats lỗi: {e}")))?;
        atomic_write_private_file(&self.usage_stats_path(), &bytes)
    }

    pub fn get_usage_settings(&self) -> Result<UsageFooterSettings, HubError> {
        let path = self.usage_settings_path();
        if !path.is_file() {
            return Ok(UsageFooterSettings::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::Internal(format!("Đọc usage-settings.json lỗi: {e}")))
    }

    pub fn save_usage_settings(&self, settings: &UsageFooterSettings) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(settings)
            .map_err(|e| HubError::Internal(format!("Serialize usage-settings lỗi: {e}")))?;
        atomic_write_private_file(&self.usage_settings_path(), &bytes)
    }

    // ------------------------------------------------------------------
    // Performance Sessions (Benchmark + CPU/RAM sampling via sysinfo)
    // ------------------------------------------------------------------

    pub fn start_performance_session(
        &self,
        name: Option<&str>,
    ) -> Result<PerformanceSessionRecord, HubError> {
        let mut sessions = self.load_performance_sessions()?;
        let now_ms = unix_now_ms();
        let end_sample = sample_system_resources(now_ms);
        for s in &mut sessions {
            if s.active {
                s.active = false;
                s.stopped_at_ms = Some(now_ms);
                s.end_sample = Some(end_sample.clone());
            }
        }

        let label = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("session-{now_ms}"));
        let session = PerformanceSessionRecord {
            id: format!("ps_{}", Uuid::new_v4().simple()),
            name: label,
            active: true,
            started_at_ms: now_ms,
            stopped_at_ms: None,
            start_sample: end_sample,
            end_sample: None,
            turn_count: 0,
            avg_acquire_ms: 0,
            avg_cdp_connect_ms: 0,
            avg_model_select_ms: 0,
            avg_time_to_submit_ms: 0,
            avg_total_turn_ms: 0,
            avg_output_tokens_per_sec: None,
            traces: Vec::new(),
        };
        sessions.insert(0, session.clone());
        sessions.truncate(MAX_PERFORMANCE_SESSIONS);
        self.save_performance_sessions(&sessions)?;
        Ok(session)
    }

    pub fn stop_performance_session(&self) -> Result<Option<PerformanceSessionRecord>, HubError> {
        let mut sessions = self.load_performance_sessions()?;
        let now_ms = unix_now_ms();
        let sample = sample_system_resources(now_ms);
        let mut stopped = None;
        for s in &mut sessions {
            if s.active {
                s.active = false;
                s.stopped_at_ms = Some(now_ms);
                s.end_sample = Some(sample.clone());
                recompute_session_avgs(s);
                stopped = Some(s.clone());
                break;
            }
        }
        if stopped.is_some() {
            self.save_performance_sessions(&sessions)?;
        }
        Ok(stopped)
    }

    pub fn performance_session_status(&self) -> Result<Option<PerformanceSessionRecord>, HubError> {
        let sessions = self.load_performance_sessions()?;
        Ok(sessions.into_iter().find(|s| s.active))
    }

    pub fn list_performance_sessions(&self) -> Result<Vec<PerformanceSessionRecord>, HubError> {
        self.load_performance_sessions()
    }

    pub fn get_performance_session(
        &self,
        id: &str,
    ) -> Result<Option<PerformanceSessionRecord>, HubError> {
        let sessions = self.load_performance_sessions()?;
        Ok(sessions.into_iter().find(|s| s.id == id.trim()))
    }

    pub fn record_trace_into_active_session(
        &self,
        trace: &TurnTraceRecord,
    ) -> Result<(), HubError> {
        let path = self.performance_sessions_path();
        if !path.is_file() {
            return Ok(());
        }
        let mut sessions = self.load_performance_sessions()?;
        let Some(active) = sessions.iter_mut().find(|s| s.active) else {
            return Ok(());
        };
        active.traces.push(trace.clone());
        if active.traces.len() > MAX_SESSION_TRACES {
            let drain = active.traces.len().saturating_sub(MAX_SESSION_TRACES);
            active.traces.drain(0..drain);
        }
        recompute_session_avgs(active);
        self.save_performance_sessions(&sessions)
    }

    fn load_performance_sessions(&self) -> Result<Vec<PerformanceSessionRecord>, HubError> {
        let path = self.performance_sessions_path();
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&path)?;
        Ok(serde_json::from_str::<Vec<PerformanceSessionRecord>>(&raw).unwrap_or_default())
    }

    fn save_performance_sessions(
        &self,
        sessions: &[PerformanceSessionRecord],
    ) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(sessions)
            .map_err(|e| HubError::Internal(format!("Serialize performance-sessions lỗi: {e}")))?;
        atomic_write_private_file(&self.performance_sessions_path(), &bytes)
    }

    // ------------------------------------------------------------------
    // Diagnostics nâng cao (category filter, raw vs extracted, retention, clear)
    // ------------------------------------------------------------------

    pub fn get_diagnostics_settings(&self) -> Result<DiagnosticsRetentionSettings, HubError> {
        let path = self.diagnostics_settings_path();
        if !path.is_file() {
            return Ok(DiagnosticsRetentionSettings::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::Internal(format!("Đọc diagnostics-settings.json lỗi: {e}")))
    }

    pub fn save_diagnostics_settings(
        &self,
        settings: &DiagnosticsRetentionSettings,
    ) -> Result<DiagnosticsRetentionSettings, HubError> {
        let normalized = DiagnosticsRetentionSettings {
            max_entries: settings.max_entries.clamp(10, 5_000),
            retention_days: settings.retention_days.clamp(1, 365),
        };
        let bytes = serde_json::to_vec_pretty(&normalized)
            .map_err(|e| HubError::Internal(format!("Serialize diagnostics-settings lỗi: {e}")))?;
        atomic_write_private_file(&self.diagnostics_settings_path(), &bytes)?;
        let _ = self.prune_diagnostics();
        Ok(normalized)
    }

    pub fn list_diagnostics(
        &self,
        status: Option<&str>,
        category: Option<&str>,
        limit: usize,
    ) -> Vec<ResponseParseLogRecord> {
        let path = self.response_parse_log_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Vec::new();
        };
        let filter_status = status
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "all");
        let filter_cat = category
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(canonical_filter_category);

        let mut items = Vec::new();
        for line in raw.lines().rev() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(mut rec) = serde_json::from_str::<ResponseParseLogRecord>(line) else {
                continue;
            };
            let normalized_cat =
                normalize_diagnostic_category(rec.category.as_deref(), &rec.status, rec.error_code);
            rec.category = Some(normalized_cat.clone());
            if let Some(ref wanted) = filter_status {
                if rec.status.to_ascii_lowercase() != *wanted {
                    continue;
                }
            }
            if let Some(ref wanted_cat) = filter_cat {
                if normalized_cat != *wanted_cat {
                    continue;
                }
            }
            items.push(rec);
            if items.len() >= limit {
                break;
            }
        }
        items
    }

    pub fn get_diagnostic_by_id(&self, entry_id: &str) -> Option<DiagnosticDetailRecord> {
        let wanted = entry_id.trim();
        let path = self.response_parse_log_path();
        let raw = fs::read_to_string(&path).ok()?;
        for line in raw.lines().rev() {
            let Ok(mut rec) = serde_json::from_str::<ResponseParseLogRecord>(line) else {
                continue;
            };
            if rec.id == wanted {
                rec.category = Some(normalize_diagnostic_category(
                    rec.category.as_deref(),
                    &rec.status,
                    rec.error_code,
                ));
                let trace_file_path = rec.trace_id.as_deref().and_then(|tid| {
                    let candidate = self.turn_traces_dir().join(sanitize_trace_filename(tid));
                    candidate.is_file().then(|| candidate.display().to_string())
                });
                return Some(DiagnosticDetailRecord {
                    entry: rec,
                    trace_file_path,
                });
            }
        }
        None
    }

    /// Xác minh đường dẫn tệp trace nằm an toàn bên trong `<hub_home>/logs/turn-traces/`.
    pub fn resolve_safe_trace_path(&self, entry_id: &str) -> Result<PathBuf, HubError> {
        let detail = self.get_diagnostic_by_id(entry_id).ok_or_else(|| {
            HubError::InvalidRequest(format!("Không tìm thấy bản ghi diagnostic '{entry_id}'"))
        })?;
        let raw_path = detail.trace_file_path.ok_or_else(|| {
            HubError::InvalidRequest(format!("Bản ghi '{entry_id}' chưa có file trace trên đĩa"))
        })?;
        let base_dir = fs::canonicalize(self.turn_traces_dir())
            .map_err(|e| HubError::InvalidRequest(format!("Thư mục turn-traces lỗi: {e}")))?;
        let target = fs::canonicalize(&raw_path)
            .map_err(|e| HubError::InvalidRequest(format!("Không mở được file trace: {e}")))?;
        if !target.starts_with(&base_dir) {
            return Err(HubError::InvalidRequest(
                "Đường dẫn trace nằm ngoài thư mục cho phép".to_string(),
            ));
        }
        Ok(target)
    }

    pub fn clear_diagnostics(&self) -> Result<(), HubError> {
        let path = self.response_parse_log_path();
        if path.is_file() {
            atomic_write_private_file(&path, b"")?;
        }
        Ok(())
    }

    pub fn prune_diagnostics(&self) -> Result<usize, HubError> {
        let path = self.response_parse_log_path();
        if !path.is_file() {
            return Ok(0);
        }
        let settings = self.get_diagnostics_settings().unwrap_or_default();
        let cutoff_ms =
            unix_now_ms().saturating_sub(u64::from(settings.retention_days) * 86_400_000);
        let raw = fs::read_to_string(&path)?;
        let mut kept: Vec<String> = Vec::new();
        let mut total = 0usize;
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            total += 1;
            if let Ok(rec) = serde_json::from_str::<ResponseParseLogRecord>(line) {
                if rec.timestamp_ms >= cutoff_ms {
                    kept.push(line.to_string());
                }
            }
        }
        if kept.len() > settings.max_entries {
            let drop_n = kept.len().saturating_sub(settings.max_entries);
            kept.drain(0..drop_n);
        }
        let dropped = total.saturating_sub(kept.len());
        if dropped > 0 {
            let mut body = kept.join("\n");
            if !body.is_empty() {
                body.push('\n');
            }
            atomic_write_private_file(&path, body.as_bytes())?;
        }
        Ok(dropped)
    }

    /// Tổng hợp thống kê 24h gần nhất và `recent_limit` sự kiện mới nhất cho Dashboard.
    pub fn dashboard_today_and_recent(
        &self,
        now_ms: u64,
        recent_limit: usize,
    ) -> (DashboardTodayStats, Vec<DashboardRecentEvent>) {
        let mut trace_perf: BTreeMap<String, (u64, Option<String>)> = BTreeMap::new();
        if let Ok(perf_raw) = fs::read_to_string(self.performance_log_path()) {
            for line in perf_raw.lines().rev().take(200) {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(tr) = serde_json::from_str::<TurnTraceRecord>(line) {
                    trace_perf
                        .entry(tr.trace_id)
                        .or_insert((tr.breakdown.total_turn_ms, tr.extraction_source));
                }
            }
        }

        let cutoff_ms = now_ms.saturating_sub(86_400_000);
        let mut ok_count = 0u64;
        let mut error_count = 0u64;
        let mut blocked_count = 0u64;
        let mut latency_sum = 0u64;
        let mut latency_cnt = 0u64;
        let mut recent = Vec::with_capacity(recent_limit);

        if let Ok(diag_raw) = fs::read_to_string(self.response_parse_log_path()) {
            for line in diag_raw.lines().rev() {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(rec) = serde_json::from_str::<ResponseParseLogRecord>(line) else {
                    continue;
                };
                let perf_fallback = rec.trace_id.as_deref().and_then(|tid| trace_perf.get(tid));
                let total_ms = rec.total_ms.or_else(|| perf_fallback.map(|p| p.0));
                let extraction_source = rec
                    .extraction_source
                    .clone()
                    .or_else(|| perf_fallback.and_then(|p| p.1.clone()));
                let category = normalize_diagnostic_category(
                    rec.category.as_deref(),
                    &rec.status,
                    rec.error_code,
                );
                let status_lower = rec.status.trim().to_ascii_lowercase();
                let is_blocked =
                    status_lower == "blocked" || category == "blocked" || category == "quota";
                let is_ok = status_lower == "ok";

                if rec.timestamp_ms >= cutoff_ms {
                    if is_ok {
                        ok_count = ok_count.saturating_add(1);
                    } else if is_blocked {
                        blocked_count = blocked_count.saturating_add(1);
                    } else {
                        error_count = error_count.saturating_add(1);
                    }
                    if let Some(ms) = total_ms.filter(|&v| v > 0) {
                        latency_sum = latency_sum.saturating_add(ms);
                        latency_cnt = latency_cnt.saturating_add(1);
                    }
                }

                if recent.len() < recent_limit {
                    let has_envelope = rec.has_envelope.unwrap_or_else(|| {
                        is_ok
                            && rec
                                .raw_response
                                .as_deref()
                                .or(Some(rec.raw_response_preview.as_str()))
                                .is_some_and(hub_core::has_protocol_envelope_marker)
                    });
                    recent.push(DashboardRecentEvent {
                        timestamp_ms: rec.timestamp_ms,
                        rp_id: rec.id,
                        status: rec.status,
                        category,
                        provider: rec.provider.as_slug().to_string(),
                        profile_id: rec.profile_id,
                        model_slug: rec.model_slug,
                        total_ms,
                        extraction_source,
                        has_envelope,
                    });
                }
            }
        }

        let usage = self.get_usage_stats().unwrap_or_default();
        let total_turns = ok_count
            .saturating_add(error_count)
            .saturating_add(blocked_count);
        let success_rate_pct = if total_turns > 0 {
            ((ok_count as f64 / total_turns as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        let avg_total_turn_ms = latency_sum.checked_div(latency_cnt).unwrap_or(0);

        let stats = DashboardTodayStats {
            total_turns,
            ok_count,
            error_count,
            blocked_count,
            success_rate_pct,
            avg_total_turn_ms,
            total_tokens: usage
                .chat
                .total_tokens
                .saturating_add(usage.image.total_tokens)
                .saturating_add(usage.tts.total_tokens),
            chat_requests: usage.chat.requests,
            image_requests: usage.image.requests,
            tts_requests: usage.tts.requests,
        };
        (stats, recent)
    }
}

fn global_sysinfo() -> &'static Mutex<System> {
    static SYS: OnceLock<Mutex<System>> = OnceLock::new();
    SYS.get_or_init(|| {
        let mut sys = System::new();
        let pid = Pid::from_u32(std::process::id());
        sys.refresh_cpu_usage();
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        std::thread::sleep(std::time::Duration::from_millis(120));
        sys.refresh_cpu_usage();
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        Mutex::new(sys)
    })
}

pub fn sample_system_resources(timestamp_ms: u64) -> ResourceSample {
    let pid = Pid::from_u32(std::process::id());
    if let Ok(mut sys) = global_sysinfo().lock() {
        sys.refresh_memory();
        sys.refresh_cpu_usage();
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        let (process_rss_mb, process_cpu_percent) = sys
            .process(pid)
            .map(|p| {
                (
                    p.memory() as f64 / (1024.0 * 1024.0),
                    (p.cpu_usage() * 10.0).round() / 10.0,
                )
            })
            .unwrap_or((0.0, 0.0));
        let cpu_percent = (sys.global_cpu_usage() * 10.0).round() / 10.0;
        return ResourceSample {
            timestamp_ms,
            process_rss_mb: (process_rss_mb * 10.0).round() / 10.0,
            system_used_ram_mb: sys.used_memory() / (1024 * 1024),
            system_total_ram_mb: sys.total_memory() / (1024 * 1024),
            cpu_percent,
            process_cpu_percent,
        };
    }
    ResourceSample {
        timestamp_ms,
        process_rss_mb: 0.0,
        system_used_ram_mb: 0,
        system_total_ram_mb: 0,
        cpu_percent: 0.0,
        process_cpu_percent: 0.0,
    }
}

fn recompute_session_avgs(session: &mut PerformanceSessionRecord) {
    let n = session.traces.len();
    session.turn_count = n;
    if n == 0 {
        session.avg_acquire_ms = 0;
        session.avg_cdp_connect_ms = 0;
        session.avg_model_select_ms = 0;
        session.avg_time_to_submit_ms = 0;
        session.avg_total_turn_ms = 0;
        session.avg_output_tokens_per_sec = None;
        return;
    }
    let denom = n as u64;
    session.avg_acquire_ms = session
        .traces
        .iter()
        .map(|t| t.breakdown.acquire_ms)
        .sum::<u64>()
        / denom;
    session.avg_cdp_connect_ms = session
        .traces
        .iter()
        .map(|t| t.breakdown.cdp_connect_ms)
        .sum::<u64>()
        / denom;
    session.avg_model_select_ms = session
        .traces
        .iter()
        .map(|t| t.breakdown.model_select_ms)
        .sum::<u64>()
        / denom;
    session.avg_time_to_submit_ms = session
        .traces
        .iter()
        .map(|t| t.breakdown.time_to_submit_ms)
        .sum::<u64>()
        / denom;
    session.avg_total_turn_ms = session
        .traces
        .iter()
        .map(|t| t.breakdown.total_turn_ms)
        .sum::<u64>()
        / denom;
    let mut sum_out_tokens = 0u64;
    let mut sum_gen_ms = 0u64;
    for t in &session.traces {
        if let Some(out) = t.output_tokens.filter(|&v| v > 0) {
            let gen_ms = t.breakdown.effective_generation_ms();
            if gen_ms > 0 {
                sum_out_tokens = sum_out_tokens.saturating_add(out);
                sum_gen_ms = sum_gen_ms.saturating_add(gen_ms);
            }
        }
    }
    session.avg_output_tokens_per_sec = compute_tokens_per_sec(sum_out_tokens, sum_gen_ms);
}

fn sanitize_trace_filename(trace_id: &str) -> String {
    let safe_id: String = trace_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if safe_id.is_empty() {
        format!("trace-{}.json", unix_now_ms())
    } else {
        format!("{safe_id}.json")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_usage_performance_sessions_and_diagnostics_lifecycle() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tel-7b-{}", Uuid::new_v4()));
        let store = TelemetryStore::new(&tmp);

        // Usage chat / image / tts + clear.
        store
            .record_chat_usage(ProviderId::Gemini, 100, 40)
            .expect("chat usage");
        store
            .record_image_usage(ProviderId::Gemini, 2)
            .expect("img usage");
        store
            .record_tts_usage(ProviderId::AiStudio, 320)
            .expect("tts usage");
        let usage = store.get_usage_stats().expect("get usage");
        assert_eq!(usage.chat.requests, 1);
        assert_eq!(usage.chat.total_tokens, 140);
        assert_eq!(usage.image.items_or_chars, 2);
        assert_eq!(usage.tts.items_or_chars, 320);
        store.clear_usage_stats().expect("clear usage");
        assert_eq!(
            store.get_usage_stats().expect("after clear").chat.requests,
            0
        );

        // Performance session start -> append trace -> stop -> get.
        let started = store
            .start_performance_session(Some("bench-7b"))
            .expect("start session");
        assert!(started.active);
        let trace = TurnTraceRecord {
            trace_id: "tr_1".into(),
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            model_slug: "auto".into(),
            breakdown: PerformanceMetricsBreakdown {
                acquire_ms: 100,
                cdp_connect_ms: 20,
                model_select_ms: 30,
                time_to_submit_ms: 50,
                generation_ms: 400,
                total_turn_ms: 500,
            },
            extraction_source: Some("dom-markdown".into()),
            timestamp_ms: unix_now_ms(),
            conversation_id: Some("conv-tr-1".into()),
            thread_id: Some("assistant:thr_1".into()),
            session_action: Some("new".into()),
            session_reset_reason: Some("first_turn".into()),
            status: Some("ok".into()),
            has_envelope: Some(true),
            input_tokens: Some(120),
            output_tokens: Some(40),
            prompt_preview: Some("Prompt mẫu".into()),
            raw_web_response: Some("[[RESP]]Xin chào[[/RESP]]".into()),
            extracted_response: Some("Xin chào".into()),
            attempts: vec![TurnTraceAttempt {
                attempt: 1,
                profile_id: "main".into(),
                outcome: "ok".into(),
                error_code: None,
                extraction_source: Some("dom-markdown".into()),
                message: None,
                elapsed_ms: 500,
            }],
            steps: Vec::new(),
        };
        store.append_performance(&trace).expect("append perf");
        store.write_turn_trace(&trace).expect("write trace");
        let stopped = store
            .stop_performance_session()
            .expect("stop session")
            .expect("stopped some");
        assert!(!stopped.active);
        assert_eq!(stopped.turn_count, 1);
        assert_eq!(stopped.avg_total_turn_ms, 500);
        assert_eq!(stopped.avg_output_tokens_per_sec, Some(100.0));
        let perf_line =
            fs::read_to_string(store.performance_log_path()).expect("read performance.jsonl");
        let compact_json: serde_json::Value =
            serde_json::from_str(perf_line.lines().last().expect("last line"))
                .expect("parse compact");
        assert_eq!(compact_json["inputTokens"], 120);
        assert_eq!(compact_json["outputTokens"], 40);
        assert_eq!(compact_json["breakdown"]["generationMs"], 400);
        assert!(store
            .get_performance_session(&started.id)
            .expect("get session")
            .is_some());

        // Diagnostics retention, detail & clear.
        store
            .append_response_parse(&ResponseParseLogRecord {
                id: "rp_demo_1".into(),
                timestamp_ms: unix_now_ms(),
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                model_slug: "auto".into(),
                status: "ok".into(),
                error_code: None,
                raw_response_preview: "preview".into(),
                raw_response_chars: 7,
                category: Some("ok".into()),
                trace_id: Some("tr_1".into()),
                raw_response: Some("[[RESP]]Xin chào[[/RESP]]".into()),
                extracted_preview: Some("Xin chào".into()),
                extracted_response: Some("Xin chào".into()),
                conversation_id: Some("conv-tr-1".into()),
                thread_id: Some("assistant:thr_1".into()),
                session_action: Some("new".into()),
                session_reset_reason: Some("first_turn".into()),
                total_ms: Some(500),
                extraction_source: Some("dom-markdown".into()),
                has_envelope: Some(true),
            })
            .expect("append diag");
        let detail = store.get_diagnostic_by_id("rp_demo_1").expect("detail");
        assert!(detail.trace_file_path.is_some());
        assert_eq!(detail.entry.extracted_preview.as_deref(), Some("Xin chào"));
        assert_eq!(detail.entry.extracted_response.as_deref(), Some("Xin chào"));
        assert_eq!(detail.entry.conversation_id.as_deref(), Some("conv-tr-1"));
        assert_eq!(
            detail.entry.extraction_source.as_deref(),
            Some("dom-markdown")
        );
        assert_eq!(detail.entry.has_envelope, Some(true));
        assert_eq!(detail.entry.total_ms, Some(500));
        let trace_json: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(detail.trace_file_path.expect("path")).expect("read trace"),
        )
        .expect("parse trace");
        assert_eq!(trace_json["promptPreview"], "Prompt mẫu");
        assert_eq!(trace_json["attempts"].as_array().map(|a| a.len()), Some(1));
        assert_eq!(trace_json["rawWebResponse"], "[[RESP]]Xin chào[[/RESP]]");
        store.clear_diagnostics().expect("clear diag");
        assert!(store.list_diagnostics(None, None, 10).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn computes_dashboard_today_stats_and_recent_events() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tel-dash-{}", Uuid::new_v4()));
        let store = TelemetryStore::new(&tmp);
        let now = unix_now_ms();

        store
            .record_chat_usage(ProviderId::Gemini, 50, 25)
            .expect("chat");
        store
            .record_image_usage(ProviderId::Gemini, 1)
            .expect("img");
        store
            .record_tts_usage(ProviderId::AiStudio, 100)
            .expect("tts");

        let mk =
            |id: &str, ts: u64, status: &str, cat: &str, ms: Option<u64>, env: Option<bool>| {
                ResponseParseLogRecord {
                    id: id.into(),
                    timestamp_ms: ts,
                    provider: ProviderId::Gemini,
                    profile_id: "main".into(),
                    model_slug: "auto".into(),
                    status: status.into(),
                    error_code: None,
                    raw_response_preview: "p".into(),
                    raw_response_chars: 1,
                    category: Some(cat.into()),
                    trace_id: None,
                    raw_response: None,
                    extracted_preview: None,
                    extracted_response: None,
                    conversation_id: None,
                    thread_id: None,
                    session_action: None,
                    session_reset_reason: None,
                    total_ms: ms,
                    extraction_source: Some("clipboard-copy".into()),
                    has_envelope: env,
                }
            };

        store
            .append_response_parse(&mk(
                "rp_1",
                now - 10_000,
                "ok",
                "response",
                Some(400),
                Some(true),
            ))
            .expect("rp1");
        store
            .append_response_parse(&mk(
                "rp_2",
                now - 5_000,
                "error",
                "protocol",
                Some(800),
                Some(false),
            ))
            .expect("rp2");
        store
            .append_response_parse(&mk(
                "rp_3",
                now - 2_000,
                "blocked",
                "blocked",
                None,
                Some(false),
            ))
            .expect("rp3");
        // Bản ghi quá 24h không tính vào todayStats nhưng vẫn hiện trong recentEvents.
        store
            .append_response_parse(&mk(
                "rp_old",
                now.saturating_sub(90_000_000),
                "ok",
                "response",
                Some(9999),
                Some(true),
            ))
            .expect("old");

        let (stats, recent) = store.dashboard_today_and_recent(now, 8);
        assert_eq!(stats.total_turns, 3);
        assert_eq!(stats.ok_count, 1);
        assert_eq!(stats.error_count, 1);
        assert_eq!(stats.blocked_count, 1);
        assert_eq!(stats.success_rate_pct, 33.3);
        assert_eq!(stats.avg_total_turn_ms, 600);
        assert_eq!(stats.total_tokens, 75);
        assert_eq!(stats.chat_requests, 1);
        assert_eq!(stats.image_requests, 1);
        assert_eq!(stats.tts_requests, 1);
        assert_eq!(recent.len(), 4);
        assert_eq!(recent[0].rp_id, "rp_old");
        assert!(recent[0].has_envelope);
        assert_eq!(recent[1].rp_id, "rp_3");
        assert!(!recent[1].has_envelope);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn computes_tokens_per_sec_and_legacy_json_compat() {
        assert_eq!(compute_tokens_per_sec(0, 1000), None);
        assert_eq!(compute_tokens_per_sec(100, 0), None);
        assert_eq!(compute_tokens_per_sec(312, 4200), Some(74.3));

        // Đọc JSON cũ chưa có generationMs / inputTokens / outputTokens
        let legacy = r#"{
            "traceId": "tr_old",
            "provider": "gemini",
            "profileId": "main",
            "modelSlug": "auto",
            "breakdown": {
                "acquireMs": 100,
                "cdpConnectMs": 20,
                "modelSelectMs": 30,
                "timeToSubmitMs": 1000,
                "totalTurnMs": 5000
            },
            "extractionSource": "clipboard"
        }"#;
        let rec: TurnTraceRecord = serde_json::from_str(legacy).expect("parse legacy trace");
        assert_eq!(rec.breakdown.generation_ms, 0);
        assert_eq!(rec.breakdown.effective_generation_ms(), 4000);
        assert_eq!(rec.input_tokens, None);
        assert_eq!(rec.output_tokens, None);
        assert_eq!(rec.thread_id, None);
        assert_eq!(rec.session_action, None);
        assert_eq!(rec.session_reset_reason, None);
        assert!(rec.steps.is_empty());
    }

    #[test]
    fn preserves_all_tool_loop_steps_and_attempts_in_turn_trace() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tel-steps-{}", Uuid::new_v4()));
        let store = TelemetryStore::new(&tmp);

        let mk_step = |conv: &str,
                       action: &str,
                       reason: Option<&str>,
                       raw: &str,
                       attempts: Vec<TurnTraceAttempt>| TurnTraceRecord {
            trace_id: "desk_multi_1".into(),
            provider: ProviderId::Claude,
            profile_id: "hieuclaudpro".into(),
            model_slug: "claude-opus-5-6".into(),
            breakdown: PerformanceMetricsBreakdown {
                acquire_ms: 4,
                cdp_connect_ms: 0,
                model_select_ms: 100,
                time_to_submit_ms: 500,
                generation_ms: 2000,
                total_turn_ms: 2510,
            },
            extraction_source: Some("clipboard-copy".into()),
            timestamp_ms: unix_now_ms(),
            conversation_id: Some(conv.into()),
            thread_id: Some("assistant:desk_t1".into()),
            session_action: Some(action.into()),
            session_reset_reason: reason.map(ToOwned::to_owned),
            status: Some("ok".into()),
            has_envelope: Some(true),
            input_tokens: Some(120),
            output_tokens: Some(80),
            prompt_preview: None,
            raw_web_response: Some(raw.into()),
            extracted_response: Some("ok".into()),
            attempts,
            steps: Vec::new(),
        };

        store
            .write_turn_trace(&mk_step(
                "ephemeral:claude:wv-1:n1",
                "new",
                Some("first_turn"),
                "step 1",
                vec![TurnTraceAttempt {
                    attempt: 1,
                    profile_id: "hieuclaudpro".into(),
                    outcome: "tool_calls".into(),
                    error_code: None,
                    extraction_source: Some("clipboard-copy".into()),
                    message: None,
                    elapsed_ms: 2510,
                }],
            ))
            .expect("step 1");
        store
            .write_turn_trace(&mk_step(
                "ephemeral:claude:wv-1:n2",
                "reset_recovered",
                Some("conversation_not_found:force_reload"),
                "step 2",
                vec![
                    TurnTraceAttempt {
                        attempt: 1,
                        profile_id: "hieuclaudpro".into(),
                        outcome: "transient_retry_1".into(),
                        error_code: None,
                        extraction_source: None,
                        message: Some("submit failed".into()),
                        elapsed_ms: 15_000,
                    },
                    TurnTraceAttempt {
                        attempt: 2,
                        profile_id: "hieuclaudpro".into(),
                        outcome: "tool_calls".into(),
                        error_code: None,
                        extraction_source: Some("clipboard-copy".into()),
                        message: None,
                        elapsed_ms: 29_000,
                    },
                ],
            ))
            .expect("step 2");
        let trace_path = store
            .write_turn_trace(&mk_step(
                "ephemeral:claude:wv-1:n2",
                "reused",
                None,
                "step 3",
                vec![TurnTraceAttempt {
                    attempt: 1,
                    profile_id: "hieuclaudpro".into(),
                    outcome: "ok".into(),
                    error_code: None,
                    extraction_source: Some("clipboard-copy".into()),
                    message: None,
                    elapsed_ms: 2510,
                }],
            ))
            .expect("step 3");

        let saved: TurnTraceRecord =
            serde_json::from_str(&fs::read_to_string(trace_path).expect("read")).expect("parse");
        assert_eq!(saved.steps.len(), 3);
        assert_eq!(saved.steps[0].step_index, 1);
        assert_eq!(saved.steps[1].step_index, 2);
        assert_eq!(
            saved.steps[1].session_action.as_deref(),
            Some("reset_recovered")
        );
        assert_eq!(saved.steps[1].attempts.len(), 2);
        assert_eq!(saved.steps[1].attempts[0].outcome, "transient_retry_1");
        assert_eq!(saved.steps[2].step_index, 3);
        assert_eq!(
            saved.conversation_id.as_deref(),
            Some("ephemeral:claude:wv-1:n2")
        );
        assert_eq!(saved.session_action.as_deref(), Some("reused"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn counts_image_speech_and_bridge_diagnostics_on_dashboard() {
        let tmp = std::env::temp_dir().join(format!("hub-telemetry-media-{}", Uuid::new_v4()));
        let store = TelemetryStore::new(&tmp);
        let now_ms = unix_now_ms();

        store
            .append_response_parse(&ResponseParseLogRecord {
                id: "rp_img_ok".into(),
                timestamp_ms: now_ms,
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                model_slug: "image".into(),
                status: "ok".into(),
                error_code: None,
                raw_response_preview: "image/png 1234 bytes".into(),
                raw_response_chars: 20,
                category: Some("image".into()),
                trace_id: Some("img_1".into()),
                raw_response: None,
                extracted_preview: None,
                extracted_response: None,
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: None,
                total_ms: Some(4000),
                extraction_source: Some("gemini-image".into()),
                has_envelope: Some(false),
            })
            .expect("img");
        store
            .append_response_parse(&ResponseParseLogRecord {
                id: "rp_tts_err".into(),
                timestamp_ms: now_ms,
                provider: ProviderId::AiStudio,
                profile_id: "huytvdev25".into(),
                model_slug: "gemini-2.5-pro-preview-tts".into(),
                status: "error".into(),
                error_code: None,
                raw_response_preview: "timeout".into(),
                raw_response_chars: 7,
                category: Some("tts".into()),
                trace_id: Some("tts_1".into()),
                raw_response: None,
                extracted_preview: None,
                extracted_response: None,
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: None,
                total_ms: Some(180000),
                extraction_source: None,
                has_envelope: Some(false),
            })
            .expect("tts");
        store
            .append_response_parse(&ResponseParseLogRecord {
                id: "rp_bridge_err".into(),
                timestamp_ms: now_ms,
                provider: ProviderId::AiStudio,
                profile_id: "none".into(),
                model_slug: "auto".into(),
                status: "error".into(),
                error_code: None,
                raw_response_preview: "invalid json".into(),
                raw_response_chars: 12,
                category: Some("bridge".into()),
                trace_id: None,
                raw_response: None,
                extracted_preview: None,
                extracted_response: None,
                conversation_id: None,
                thread_id: None,
                session_action: None,
                session_reset_reason: None,
                total_ms: Some(0),
                extraction_source: None,
                has_envelope: Some(false),
            })
            .expect("bridge");

        let (stats, recent) = store.dashboard_today_and_recent(now_ms, 8);
        assert_eq!(stats.total_turns, 3);
        assert_eq!(stats.ok_count, 1);
        assert_eq!(stats.error_count, 2);
        assert_eq!(stats.blocked_count, 0);
        assert_eq!(recent.len(), 3);
        let speech_filtered = store.list_diagnostics(None, Some("speech"), 20);
        assert_eq!(speech_filtered.len(), 1);
        assert_eq!(speech_filtered[0].id, "rp_tts_err");
        assert_eq!(speech_filtered[0].category.as_deref(), Some("speech"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
