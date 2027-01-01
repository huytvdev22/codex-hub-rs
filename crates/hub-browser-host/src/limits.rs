//! Kho lưu trữ trạng thái hạn mức và cooldown theo từng `(provider, profile_id)`.

use crate::profile::unix_now_ms;
use hub_core::{atomic_write_private_file, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Mốc mặc định cooldown khi provider trả lỗi quota mà không kèm `reset_at` (30 phút).
pub const DEFAULT_QUOTA_COOLDOWN_MS: u64 = 30 * 60 * 1000;
/// TTL hiệu lực của cảnh báo `Blocked` / unusual traffic (30 phút) tránh kẹt vĩnh viễn khi user đã chạy bình thường.
pub const BLOCKED_STATUS_TTL_MS: u64 = 30 * 60 * 1000;
const LIMITS_FILE_NAME: &str = "limits-state.json";

/// Trạng thái hạn mức tổng quát của một profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LimitStatus {
    #[default]
    Ok,
    Warning,
    Exhausted,
    SignedOut,
    Blocked,
    Unavailable,
    Error,
}

impl LimitStatus {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warning",
            Self::Exhausted => "exhausted",
            Self::SignedOut => "signed_out",
            Self::Blocked => "blocked",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
        }
    }
}

/// Kiểm tra chuỗi tóm tắt có mang dấu hiệu chặn bot / *unusual traffic* không.
pub fn is_unusual_traffic_summary(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    [
        "unusual traffic",
        "our systems have detected",
        "not a robot",
        "captcha",
        "verify you are human",
        "about this page",
        "just a moment",
        "stuck looping",
        "challenges.cloudflare.com",
        "cloudflare",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

/// Phân loại trạng thái hạn mức thực tế từ cờ `exhausted` và nội dung tóm tắt.
/// Không khóa nhầm chat routing khi `/usage` bị chặn bot (`Blocked`/`Unavailable`).
pub fn classify_limit_status(exhausted: bool, summary: &str) -> LimitStatus {
    let trimmed = summary.trim();
    if is_unusual_traffic_summary(trimmed) {
        return LimitStatus::Blocked;
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || [
            "unavailable",
            "failed to read",
            "could not load",
            "không thể đọc",
        ]
        .iter()
        .any(|m| lower.contains(m))
    {
        return LimitStatus::Unavailable;
    }
    if exhausted {
        return LimitStatus::Exhausted;
    }
    LimitStatus::Ok
}

/// Kiểm tra bản ghi `Blocked` / unusual traffic còn thực sự hiệu lực hay không:
/// chỉ coi là đang bị chặn nếu ghi trong vòng `BLOCKED_STATUS_TTL_MS` (30 phút)
/// VÀ profile chưa có lượt chạy thành công nào mới hơn (`last_used_at_ms > checked_at_ms`).
pub fn is_active_blocked_record(
    rec: &ProfileLimitRecord,
    last_used_at_ms: Option<u64>,
    now_ms: u64,
) -> bool {
    let looks_blocked =
        rec.status == LimitStatus::Blocked || is_unusual_traffic_summary(&rec.summary);
    if !looks_blocked || rec.checked_at_ms == 0 {
        return false;
    }
    if now_ms.saturating_sub(rec.checked_at_ms) >= BLOCKED_STATUS_TTL_MS {
        return false;
    }
    if let Some(used_ms) = last_used_at_ms {
        if used_ms > rec.checked_at_ms {
            return false;
        }
    }
    true
}

/// Kiểm tra bản ghi `LimitStatus::SignedOut` trong `limits-state.json` còn hiệu lực hay không:
/// nếu profile đã được xác nhận `SignedIn` mới hơn (`meta.updated_at_ms > rec.checked_at_ms`),
/// bản ghi `SignedOut` cũ được coi là lỗi thời (stale) và không đè trạng thái mới.
pub fn is_active_signed_out_record(
    rec: &ProfileLimitRecord,
    meta: &crate::profile::ProfileMeta,
) -> bool {
    if rec.status != LimitStatus::SignedOut {
        return false;
    }
    if meta.auth_status == crate::profile::ProfileAuthStatus::SignedIn
        && meta.updated_at_ms > rec.checked_at_ms
    {
        return false;
    }
    true
}

/// Phân loại trạng thái hạn mức kết hợp cả danh sách `buckets` có cấu trúc (ngưỡng cảnh báo 80%).
pub fn classify_limit_status_with_buckets(
    exhausted: bool,
    summary: &str,
    buckets: &[hub_core::UsageLimitBucket],
) -> LimitStatus {
    if is_unusual_traffic_summary(summary) {
        return LimitStatus::Blocked;
    }
    if exhausted
        || buckets
            .iter()
            .any(|b| b.severity == "exhausted" || b.percent_used.is_some_and(|p| p >= 100))
    {
        return LimitStatus::Exhausted;
    }
    if buckets.iter().any(|b| {
        b.severity == "warning"
            || b.percent_used
                .is_some_and(|p| p >= hub_core::DEFAULT_LIMIT_WARNING_THRESHOLD_PERCENT)
    }) {
        return LimitStatus::Warning;
    }
    if !buckets.is_empty() {
        return LimitStatus::Ok;
    }
    classify_limit_status(exhausted, summary)
}

/// Định dạng khoảng thời gian còn lại tới mốc reset (ví dụ `"2h 15m"`, `"45m"`, `"3d 4h"`).
pub fn format_reset_remaining_text(until_ms: u64, now_ms: u64) -> String {
    if until_ms <= now_ms {
        return "soon".to_string();
    }
    let total_minutes = (until_ms - now_ms).div_ceil(60_000).max(1);
    if total_minutes < 60 {
        return format!("{total_minutes}m");
    }
    let total_hours = total_minutes / 60;
    let mins = total_minutes % 60;
    if total_hours < 24 {
        return if mins > 0 {
            format!("{total_hours}h {mins}m")
        } else {
            format!("{total_hours}h")
        };
    }
    let days = total_hours / 24;
    let hours = total_hours % 24;
    if hours > 0 {
        format!("{days}d {hours}h")
    } else {
        format!("{days}d")
    }
}

/// Lấy độ lệch múi giờ local so với UTC (ms) một lần duy nhất (`+0700` -> `+25_200_000`).
fn local_tz_offset_ms() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        #[cfg(unix)]
        {
            let Ok(out) = std::process::Command::new("date").arg("+%z").output() else {
                return 0;
            };
            if !out.status.success() {
                return 0;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            parse_tz_offset_str(s.trim()).unwrap_or(0)
        }
        #[cfg(windows)]
        {
            let Ok(out) = hub_core::silent_command("powershell")
                .args(["-NoProfile", "-Command", "Get-Date -Format zzz"])
                .output()
            else {
                return 0;
            };
            if !out.status.success() {
                return 0;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            parse_tz_offset_str(s.trim()).unwrap_or(0)
        }
        #[cfg(not(any(unix, windows)))]
        {
            0
        }
    })
}

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
fn parse_tz_offset_str(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let normalized = if trimmed.len() == 6 && trimmed.as_bytes()[3] == b':' {
        format!("{}{}", &trimmed[0..3], &trimmed[4..6])
    } else {
        trimmed.to_string()
    };
    if normalized.len() != 5 {
        return None;
    }
    let sign = match normalized.as_bytes()[0] {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return None,
    };
    let hours: i64 = normalized[1..3].parse().ok()?;
    let mins: i64 = normalized[3..5].parse().ok()?;
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(sign * (hours * 60 + mins) * 60_000)
}

/// Phân tích chuỗi gợi ý mốc reset (epoch ms/s, relative duration `"in 2h 30m"`, hoặc `"HH:MM"` theo giờ local).
pub fn parse_quota_reset_at_ms(raw_text: &str, now_ms: u64) -> Option<u64> {
    parse_quota_reset_at_ms_with_tz_offset(raw_text, now_ms, local_tz_offset_ms())
}

/// Phân tích chuỗi gợi ý mốc reset với độ lệch múi giờ `tz_offset_ms` tường minh (`+07:00` = `+25_200_000`).
pub fn parse_quota_reset_at_ms_with_tz_offset(
    raw_text: &str,
    now_ms: u64,
    tz_offset_ms: i64,
) -> Option<u64> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Epoch ms / s dạng số thuần.
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        let num = trimmed.parse::<u64>().ok()?;
        return if num > 1_000_000_000_000 {
            Some(num)
        } else if num > 1_000_000_000 {
            Some(num.saturating_mul(1000))
        } else {
            None
        };
    }

    let lower = trimmed.to_ascii_lowercase();

    // 2. Relative duration EN/VI: "Resets in 2d 3h 15m" / "trong 2 giờ 30 phút".
    let ends_with_meridiem = lower.ends_with("am")
        || lower.ends_with("pm")
        || lower.contains("am\n")
        || lower.contains("pm\n");
    let has_rel_hint = lower.contains("in ")
        || lower.contains("trong ")
        || (!ends_with_meridiem && lower.ends_with('m'))
        || lower.ends_with('h')
        || lower.ends_with('d');
    if has_rel_hint {
        let mut total_ms: u64 = 0;
        let tokens: Vec<&str> = lower
            .split(|c: char| !(c.is_ascii_alphanumeric()))
            .filter(|t| !t.is_empty())
            .collect();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if let Some(pos) = tok.find(|c: char| !c.is_ascii_digit()) {
                let (num_s, unit) = tok.split_at(pos);
                if let Ok(n) = num_s.parse::<u64>() {
                    let mult = unit_to_ms(unit);
                    if mult > 0 {
                        total_ms = total_ms.saturating_add(n.saturating_mul(mult));
                    }
                }
            } else if i + 1 < tokens.len() {
                if let Ok(n) = tok.parse::<u64>() {
                    let mult = unit_to_ms(tokens[i + 1]);
                    if mult > 0 {
                        total_ms = total_ms.saturating_add(n.saturating_mul(mult));
                        i += 1;
                    }
                }
            }
            i += 1;
        }
        if total_ms > 0 {
            return Some(now_ms.saturating_add(total_ms));
        }
    }

    // 3. Thời điểm theo giờ địa phương: `HH:MM` (tùy chọn `am`/`pm`) hoặc giờ nguyên `H AM`/`H PM`.
    let explicit_tomorrow = lower.contains("tomorrow") || lower.contains("ngày mai");
    let compute_candidate = |hour: u64, min: u64| -> Option<u64> {
        let day_ms = 86_400_000i128;
        let target_offset = ((hour * 60 + min) * 60_000) as i128;
        let local_now = now_ms as i128 + tz_offset_ms as i128;
        let current_offset = local_now.rem_euclid(day_ms);
        let day_start_local = local_now - current_offset;
        let candidate_local = if explicit_tomorrow || target_offset <= current_offset {
            day_start_local + day_ms + target_offset
        } else {
            day_start_local + target_offset
        };
        let candidate_utc = candidate_local - tz_offset_ms as i128;
        (candidate_utc >= 0).then_some(candidate_utc as u64)
    };

    let bytes = lower.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b':' && i >= 1 && i + 2 < bytes.len() {
            let h_start = lower[..i]
                .rfind(|c: char| !c.is_ascii_digit())
                .map(|p| p + 1)
                .unwrap_or(0);
            let h_str = &lower[h_start..i];
            let m_end = lower[i + 1..]
                .find(|c: char| !c.is_ascii_digit())
                .map(|p| i + 1 + p)
                .unwrap_or(lower.len());
            let m_str = &lower[i + 1..m_end];
            if (1..=2).contains(&h_str.len()) && m_str.len() == 2 {
                if let (Ok(mut hour), Ok(min)) = (h_str.parse::<u64>(), m_str.parse::<u64>()) {
                    if min >= 60 || hour > 23 {
                        continue;
                    }
                    let tail = lower[m_end..].trim_start();
                    if tail.starts_with("pm") && hour < 12 {
                        hour += 12;
                    } else if tail.starts_with("am") && hour == 12 {
                        hour = 0;
                    }
                    return compute_candidate(hour, min);
                }
            }
        }
    }

    // 4. Fallback giờ nguyên kèm AM/PM (ví dụ: "until tomorrow at 4 AM", "at 3pm").
    let mut idx = 0usize;
    while idx < bytes.len() {
        if !bytes[idx].is_ascii_digit() {
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let end = idx;
        let preceded_ok =
            start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b':');
        if !preceded_ok || !(1..=2).contains(&(end - start)) {
            continue;
        }
        if let Ok(mut hour) = lower[start..end].parse::<u64>() {
            if !(1..=12).contains(&hour) {
                continue;
            }
            let mut m_pos = end;
            while m_pos < bytes.len() && (bytes[m_pos] == b' ' || bytes[m_pos] == b'\t') {
                m_pos += 1;
            }
            let tail = &bytes[m_pos..];
            let meridiem = if tail.starts_with(b"am") {
                Some(("am", 2usize))
            } else if tail.starts_with(b"pm") {
                Some(("pm", 2usize))
            } else {
                None
            };
            if let Some((tag, tag_len)) = meridiem {
                let after_ok =
                    m_pos + tag_len >= bytes.len() || !bytes[m_pos + tag_len].is_ascii_alphabetic();
                if after_ok {
                    if tag == "pm" && hour < 12 {
                        hour += 12;
                    } else if tag == "am" && hour == 12 {
                        hour = 0;
                    }
                    return compute_candidate(hour, 0);
                }
            }
        }
    }

    None
}

fn unit_to_ms(unit: &str) -> u64 {
    match unit {
        "d" | "day" | "days" | "ngày" => 86_400_000,
        "h" | "hr" | "hrs" | "hour" | "hours" | "giờ" => 3_600_000,
        "m" | "min" | "mins" | "minute" | "minutes" | "phút" => 60_000,
        "s" | "sec" | "secs" | "second" | "seconds" | "giây" => 1_000,
        _ => 0,
    }
}

/// Bản ghi hạn mức và cooldown từng model của một profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLimitRecord {
    pub provider: ProviderId,
    pub profile_id: String,
    pub status: LimitStatus,
    pub plan_name: Option<String>,
    pub reset_at_ms: Option<u64>,
    pub summary: String,
    pub checked_at_ms: u64,
    #[serde(default)]
    pub model_cooldowns: BTreeMap<String, u64>,
    #[serde(default)]
    pub buckets: Vec<hub_core::UsageLimitBucket>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitsStateFile {
    version: u32,
    updated_at_ms: u64,
    entries: BTreeMap<String, ProfileLimitRecord>,
}

impl Default for LimitsStateFile {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at_ms: 0,
            entries: BTreeMap::new(),
        }
    }
}

/// Kho quản lý `<hub_home>/limits-state.json` (ghi atomic với quyền `0600`).
#[derive(Debug, Clone)]
pub struct LimitStore {
    hub_home: PathBuf,
}

impl LimitStore {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        Self {
            hub_home: hub_home.into(),
        }
    }

    pub fn file_path(&self) -> PathBuf {
        self.hub_home.join(LIMITS_FILE_NAME)
    }

    pub fn get_record(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<Option<ProfileLimitRecord>, HubError> {
        let state = self.load_file()?;
        Ok(state.entries.get(&entry_key(provider, profile_id)).cloned())
    }

    pub fn list_all(&self) -> Result<Vec<ProfileLimitRecord>, HubError> {
        let state = self.load_file()?;
        Ok(state.entries.into_values().collect())
    }

    pub fn upsert_record(&self, record: ProfileLimitRecord) -> Result<(), HubError> {
        let mut state = self.load_file()?;
        state.updated_at_ms = unix_now_ms();
        state
            .entries
            .insert(entry_key(record.provider, &record.profile_id), record);
        self.save_file(&state)
    }

    /// Tự động xóa trạng thái `Blocked` / unusual traffic cũ ngay khi profile vừa chạy thành công 1 turn.
    pub fn clear_blocked_if_present(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError> {
        let mut state = self.load_file()?;
        let key = entry_key(provider, profile_id);
        let Some(rec) = state.entries.get_mut(&key) else {
            return Ok(false);
        };
        if rec.status == LimitStatus::Blocked || is_unusual_traffic_summary(&rec.summary) {
            rec.status = LimitStatus::Ok;
            rec.summary = "Hoạt động bình thường (xác nhận từ lượt chạy thành công)".to_string();
            rec.checked_at_ms = unix_now_ms();
            state.updated_at_ms = rec.checked_at_ms;
            self.save_file(&state)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Ghi nhận profile đang bị chặn CAPTCHA / unusual traffic (giữ nguyên `plan_name` & `model_cooldowns` cũ).
    pub fn record_blocked(
        &self,
        provider: ProviderId,
        profile_id: &str,
        summary: &str,
    ) -> Result<(), HubError> {
        let mut state = self.load_file()?;
        let key = entry_key(provider, profile_id);
        let now_ms = unix_now_ms();
        let (plan_name, model_cooldowns) = state
            .entries
            .get(&key)
            .map(|r| (r.plan_name.clone(), r.model_cooldowns.clone()))
            .unwrap_or_default();
        state.entries.insert(
            key,
            ProfileLimitRecord {
                provider,
                profile_id: profile_id.to_string(),
                status: LimitStatus::Blocked,
                plan_name,
                reset_at_ms: None,
                summary: summary.to_string(),
                checked_at_ms: now_ms,
                model_cooldowns,
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: Some(summary.to_string()),
            },
        );
        state.updated_at_ms = now_ms;
        self.save_file(&state)
    }

    /// Ghi nhận cooldown hết hạn mức cho `(provider, profile_id, model_slug)`.
    pub fn record_quota_cooldown(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        reset_at_ms: Option<u64>,
        summary: &str,
        now_ms: u64,
    ) -> Result<ProfileLimitRecord, HubError> {
        let mut state = self.load_file()?;
        let key = entry_key(provider, profile_id);
        let until_ms = reset_at_ms
            .filter(|&ts| ts > now_ms)
            .or_else(|| parse_quota_reset_at_ms(summary, now_ms).filter(|&ts| ts > now_ms))
            .unwrap_or(now_ms.saturating_add(DEFAULT_QUOTA_COOLDOWN_MS));
        let clean_model = normalize_model_slug(provider, model_slug);
        let account_wide = is_account_wide_quota_limit(provider, summary);

        let record = state
            .entries
            .entry(key)
            .or_insert_with(|| ProfileLimitRecord {
                provider,
                profile_id: profile_id.to_ascii_lowercase(),
                status: LimitStatus::Ok,
                plan_name: None,
                reset_at_ms: None,
                summary: String::new(),
                checked_at_ms: now_ms,
                model_cooldowns: BTreeMap::new(),
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: None,
            });
        record.status = LimitStatus::Exhausted;
        record.reset_at_ms = Some(until_ms);
        record.summary = summary.to_string();
        record.checked_at_ms = now_ms;
        record.model_cooldowns.insert(clean_model, until_ms);
        if account_wide {
            record.model_cooldowns.insert("*".to_string(), until_ms);
        }

        let cloned = record.clone();
        state.updated_at_ms = now_ms;
        self.save_file(&state)?;
        Ok(cloned)
    }

    /// Đánh dấu profile bị đăng xuất (`signed_out`).
    pub fn record_auth_signed_out(
        &self,
        provider: ProviderId,
        profile_id: &str,
        summary: &str,
        now_ms: u64,
    ) -> Result<ProfileLimitRecord, HubError> {
        let mut state = self.load_file()?;
        let key = entry_key(provider, profile_id);
        let record = state
            .entries
            .entry(key)
            .or_insert_with(|| ProfileLimitRecord {
                provider,
                profile_id: profile_id.to_ascii_lowercase(),
                status: LimitStatus::SignedOut,
                plan_name: None,
                reset_at_ms: None,
                summary: String::new(),
                checked_at_ms: now_ms,
                model_cooldowns: BTreeMap::new(),
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: Some(summary.to_string()),
            });
        record.status = LimitStatus::SignedOut;
        record.summary = summary.to_string();
        record.checked_at_ms = now_ms;

        let cloned = record.clone();
        state.updated_at_ms = now_ms;
        self.save_file(&state)?;
        Ok(cloned)
    }

    pub fn clear_auth_signed_out(
        &self,
        provider: ProviderId,
        profile_id: &str,
        now_ms: u64,
    ) -> Result<(), HubError> {
        let mut state = self.load_file()?;
        let key = entry_key(provider, profile_id);
        if let Some(record) = state.entries.get_mut(&key) {
            if record.status == LimitStatus::SignedOut {
                record.status = LimitStatus::Ok;
                record.summary.clear();
                record.checked_at_ms = now_ms;
                state.updated_at_ms = now_ms;
                self.save_file(&state)?;
            }
        }
        Ok(())
    }

    /// Trả về mốc `reset_at_ms` nếu model của profile đang bị cooldown tại thời điểm `now_ms`.
    pub fn active_cooldown_reset_at(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        now_ms: u64,
    ) -> Result<Option<u64>, HubError> {
        let Some(record) = self.get_record(provider, profile_id)? else {
            return Ok(None);
        };
        let clean_model = normalize_model_slug(provider, model_slug);
        if let Some(&until) = record.model_cooldowns.get(&clean_model) {
            if until > now_ms {
                return Ok(Some(until));
            }
        }
        if let Some(&until_all) = record.model_cooldowns.get("*") {
            if until_all > now_ms {
                return Ok(Some(until_all));
            }
        }
        if record.status == LimitStatus::Exhausted {
            if let Some(until) = record.reset_at_ms {
                if until > now_ms {
                    return Ok(Some(until));
                }
            }
        }
        Ok(None)
    }

    pub fn is_model_in_cooldown(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        now_ms: u64,
    ) -> Result<bool, HubError> {
        Ok(self
            .active_cooldown_reset_at(provider, profile_id, model_slug, now_ms)?
            .is_some())
    }

    pub fn is_signed_out(&self, provider: ProviderId, profile_id: &str) -> Result<bool, HubError> {
        Ok(self
            .get_record(provider, profile_id)?
            .is_some_and(|r| r.status == LimitStatus::SignedOut))
    }

    /// Xóa bản ghi giới hạn/trạng thái đăng nhập của 1 profile khi xóa tài khoản.
    pub fn delete_record(&self, provider: ProviderId, profile_id: &str) -> Result<bool, HubError> {
        let mut state = self.load_file()?;
        let removed = state
            .entries
            .remove(&entry_key(provider, profile_id))
            .is_some();
        if removed {
            state.updated_at_ms = unix_now_ms();
            self.save_file(&state)?;
        }
        Ok(removed)
    }

    fn load_file(&self) -> Result<LimitsStateFile, HubError> {
        let path = self.file_path();
        if !path.exists() {
            return Ok(LimitsStateFile::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("limits-state.json không hợp lệ: {e}")))
    }

    fn save_file(&self, state: &LimitsStateFile) -> Result<(), HubError> {
        let path: PathBuf = self.file_path();
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| HubError::Internal(format!("Serialize limits-state.json lỗi: {e}")))?;
        atomic_write_private_file(Path::new(&path), &bytes)
    }
}

fn entry_key(provider: ProviderId, profile_id: &str) -> String {
    format!(
        "{}:{}",
        provider.as_slug(),
        profile_id.trim().to_ascii_lowercase()
    )
}

pub fn is_account_wide_quota_limit(provider: ProviderId, summary: &str) -> bool {
    if provider == ProviderId::Claude {
        return true;
    }
    let lower = summary.to_ascii_lowercase();
    [
        "out of free messages",
        "out of messages",
        "free messages until",
        "message limit",
        "usage limit",
        "session limit",
        "5-hour limit",
        "weekly limit",
        "hết hạn mức",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

pub fn normalize_model_slug(provider: ProviderId, model_slug: &str) -> String {
    let clean = model_slug.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return "auto".to_string();
    }
    let prefix = format!("{}/", provider.as_slug());
    if let Some(rest) = clean.strip_prefix(&prefix) {
        return if rest.is_empty() { "auto" } else { rest }.to_string();
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn records_and_expires_model_cooldowns() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-lim-test-{}", Uuid::new_v4()));
        let store = LimitStore::new(&tmp);

        store
            .record_quota_cooldown(
                ProviderId::Gemini,
                "p1",
                "gemini/pro",
                Some(5_000),
                "Hết quota",
                1_000,
            )
            .expect("record");

        assert!(store
            .is_model_in_cooldown(ProviderId::Gemini, "p1", "pro", 2_000)
            .expect("check active"));
        assert!(!store
            .is_model_in_cooldown(ProviderId::Gemini, "p1", "pro", 5_000)
            .expect("check expired"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn classifies_unusual_traffic_as_blocked_never_ok() {
        assert_eq!(
            classify_limit_status(
                false,
                "About this page | Our systems have detected unusual traffic from your computer network."
            ),
            LimitStatus::Blocked
        );
        assert_eq!(
            classify_limit_status(false, "Just a moment... Verify you are human"),
            LimitStatus::Blocked
        );
        assert_eq!(
            classify_limit_status(false, "Stuck looping? Please troubleshoot."),
            LimitStatus::Blocked
        );
        assert_eq!(
            classify_limit_status(false, "Please verify you are human (CAPTCHA)"),
            LimitStatus::Blocked
        );
        assert_eq!(classify_limit_status(false, ""), LimitStatus::Unavailable);
        assert_eq!(
            classify_limit_status(false, "Usage page failed to read"),
            LimitStatus::Unavailable
        );
        assert_eq!(
            classify_limit_status(true, "Limit reached until 18:00"),
            LimitStatus::Exhausted
        );
        assert_eq!(
            classify_limit_status(false, "Pro plan · 20% used"),
            LimitStatus::Ok
        );
    }

    #[test]
    fn expires_stale_blocked_records_and_clears_on_success() {
        let now = 2_000_000_000u64;
        let fresh_rec = ProfileLimitRecord {
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            status: LimitStatus::Blocked,
            plan_name: None,
            reset_at_ms: None,
            summary: "unusual traffic".into(),
            checked_at_ms: now - 60_000,
            model_cooldowns: BTreeMap::new(),
            buckets: Vec::new(),
            source_url: None,
            source_kind: None,
            scope_note: None,
            provider_updated_text: None,
            last_error: None,
        };
        assert!(is_active_blocked_record(&fresh_rec, None, now));
        assert!(is_active_blocked_record(
            &fresh_rec,
            Some(now - 120_000),
            now
        ));
        // Đã có lượt chạy thành công mới hơn checked_at_ms -> hết blocked.
        assert!(!is_active_blocked_record(
            &fresh_rec,
            Some(now - 10_000),
            now
        ));
        // Bản ghi quá 30 phút -> hết blocked.
        let mut stale = fresh_rec.clone();
        stale.checked_at_ms = now - BLOCKED_STATUS_TTL_MS - 1_000;
        assert!(!is_active_blocked_record(&stale, None, now));

        let tmp = std::env::temp_dir().join(format!("codex-hub-lim-clr-{}", uuid::Uuid::new_v4()));
        let store = LimitStore::new(&tmp);
        store
            .record_blocked(ProviderId::Gemini, "main", "unusual traffic")
            .expect("record blocked");
        assert!(store
            .clear_blocked_if_present(ProviderId::Gemini, "main")
            .expect("clear blocked"));
        let after = store
            .get_record(ProviderId::Gemini, "main")
            .expect("get")
            .expect("some");
        assert_eq!(after.status, LimitStatus::Ok);
        assert!(!store
            .clear_blocked_if_present(ProviderId::Gemini, "main")
            .expect("idempotent clear"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_reset_durations_and_classifies_bucket_severity() {
        let now = 1_700_000_000_000u64;
        assert_eq!(
            parse_quota_reset_at_ms("Resets in 2h 30m", now),
            Some(now + 150 * 60_000)
        );
        assert_eq!(
            format_reset_remaining_text(now + 135 * 60_000, now),
            "2h 15m"
        );
        let warn_bucket = hub_core::UsageLimitBucket {
            id: "w".into(),
            label: "5-hour".into(),
            percent_used: Some(85),
            used_text: Some("85% used".into()),
            remaining_text: Some("15% left".into()),
            reset_at_ms: None,
            reset_text: None,
            severity: "warning".into(),
        };
        assert_eq!(
            classify_limit_status_with_buckets(false, "5-hour: 85%", &[warn_bucket]),
            LimitStatus::Warning
        );

        // 05:27 UTC == 12:27 +07:00 -> "Resets at 12:50 PM" phải là +23 phút.
        let now_0527_utc = 1_798_089_600_000u64 + 27 * 60_000; // 2026-12-24 05:27 UTC (wait: check exact modulo)
        let exact_0527 = now_0527_utc - (now_0527_utc % 86_400_000) + (5 * 60 + 27) * 60_000;
        let plus7 = 7 * 3_600_000i64;
        assert_eq!(parse_tz_offset_str("+0700"), Some(plus7));
        assert_eq!(parse_tz_offset_str("+07:00"), Some(plus7));
        assert_eq!(
            parse_tz_offset_str("-05:30"),
            Some(-((5 * 60 + 30) * 60_000))
        );
        assert_eq!(parse_tz_offset_str("+2400"), None);
        assert_eq!(parse_tz_offset_str("07:00"), None);
        assert_eq!(parse_tz_offset_str("invalid"), None);
        assert_eq!(
            parse_quota_reset_at_ms_with_tz_offset("Resets at 12:50 PM", exact_0527, plus7),
            Some(exact_0527 + 23 * 60_000)
        );
    }

    #[test]
    fn detects_active_vs_stale_signed_out_limit_record() {
        let base_meta = crate::profile::ProfileMeta {
            id: "main".into(),
            provider: ProviderId::Gemini,
            display_name: "Main".into(),
            disabled: false,
            auth_status: crate::profile::ProfileAuthStatus::SignedOut,
            created_at_ms: 0,
            updated_at_ms: 1_000,
            last_used_at_ms: None,
            session_refresh_reminder_at_ms: None,
            prefer_headed: false,
            disable_image_generation: false,
        };
        let signed_out_rec = ProfileLimitRecord {
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            status: LimitStatus::SignedOut,
            plan_name: None,
            reset_at_ms: None,
            summary: "signed out".into(),
            checked_at_ms: 2_000,
            model_cooldowns: BTreeMap::new(),
            buckets: Vec::new(),
            source_url: None,
            source_kind: None,
            scope_note: None,
            provider_updated_text: None,
            last_error: None,
        };

        // 1. LimitStatus::SignedOut + meta.auth_status == SignedOut -> true.
        assert!(is_active_signed_out_record(&signed_out_rec, &base_meta));

        // 2. LimitStatus::SignedOut mới hơn (2_000) meta SignedIn (1_000) -> true.
        let mut older_signed_in = base_meta.clone();
        older_signed_in.auth_status = crate::profile::ProfileAuthStatus::SignedIn;
        older_signed_in.updated_at_ms = 1_000;
        assert!(is_active_signed_out_record(
            &signed_out_rec,
            &older_signed_in
        ));

        // 3. meta SignedIn mới hơn (3_000) LimitStatus::SignedOut cũ (2_000) -> false (stale).
        let mut newer_signed_in = base_meta;
        newer_signed_in.auth_status = crate::profile::ProfileAuthStatus::SignedIn;
        newer_signed_in.updated_at_ms = 3_000;
        assert!(!is_active_signed_out_record(
            &signed_out_rec,
            &newer_signed_in
        ));

        // 4. LimitStatus::Ok -> false.
        let mut ok_rec = signed_out_rec;
        ok_rec.status = LimitStatus::Ok;
        assert!(!is_active_signed_out_record(&ok_rec, &newer_signed_in));
    }

    #[test]
    fn delete_record_removes_only_target_profile() {
        let tmp = std::env::temp_dir().join(format!("hub_limits_del_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = LimitStore::new(&tmp);
        store
            .record_auth_signed_out(ProviderId::Gemini, "p1", "signed out", 1_000)
            .expect("p1");
        store
            .record_auth_signed_out(ProviderId::Gemini, "p2", "signed out", 2_000)
            .expect("p2");

        assert!(store.delete_record(ProviderId::Gemini, "P1").expect("del"));
        assert!(!store
            .delete_record(ProviderId::Gemini, "p1")
            .expect("del again"));
        assert!(store
            .get_record(ProviderId::Gemini, "p1")
            .expect("get p1")
            .is_none());
        assert!(store
            .get_record(ProviderId::Gemini, "p2")
            .expect("get p2")
            .is_some());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_claude_tomorrow_am_reset_times_accurately() {
        let plus7 = 7 * 3_600_000i64;
        // 2027-01-01 23:01:00 +07:00 == 2027-01-01 16:01:00 UTC
        let base_2027_01_01_utc_ms: u64 = 1_798_761_600_000;
        let now_2301_local = base_2027_01_01_utc_ms + 16 * 3_600_000 + 60_000;
        let expected_0350_next_day = base_2027_01_01_utc_ms + 20 * 3_600_000 + 50 * 60_000;
        let msg = "Hết hạn mức claude (profile: huytvdev22): You are out of free messages until tomorrow at 3:50 AM\nKeep chatting now with Pro\n$20 billed monthly · Cancel anytime\nUpgrade";
        assert_eq!(
            parse_quota_reset_at_ms_with_tz_offset(msg, now_2301_local, plus7),
            Some(expected_0350_next_day)
        );

        let now_2305_local = base_2027_01_01_utc_ms + 16 * 3_600_000 + 5 * 60_000;
        let expected_0400_next_day = base_2027_01_01_utc_ms + 21 * 3_600_000;
        assert_eq!(
            parse_quota_reset_at_ms_with_tz_offset(
                "You are out of free messages until tomorrow at 4 AM",
                now_2305_local,
                plus7
            ),
            Some(expected_0400_next_day)
        );

        // 2027-01-01 00:10:00 +07:00 -> explicit "tomorrow at 3:50 AM" phải sang ngày 2027-01-02 03:50 +07:00.
        let now_0010_local = base_2027_01_01_utc_ms - 7 * 3_600_000 + 10 * 60_000;
        assert_eq!(
            parse_quota_reset_at_ms_with_tz_offset(
                "until tomorrow at 3:50 AM",
                now_0010_local,
                plus7
            ),
            Some(expected_0350_next_day)
        );
    }

    #[test]
    fn record_quota_cooldown_falls_back_to_parsing_summary_text() {
        let tmp = std::env::temp_dir().join(format!("hub_limits_claude_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = LimitStore::new(&tmp);
        let now_ms = unix_now_ms();
        let summary = "You are out of free messages until in 2h 15m";
        let rec = store
            .record_quota_cooldown(
                ProviderId::Claude,
                "p1",
                "claude-sonnet-5-6",
                None,
                summary,
                now_ms,
            )
            .expect("cooldown");
        let expected_min = now_ms + 2 * 3_600_000;
        assert!(rec.reset_at_ms.expect("reset_at_ms") >= expected_min);
        assert!(rec.model_cooldowns.contains_key("*"));
        assert!(store
            .is_model_in_cooldown(ProviderId::Claude, "p1", "claude-opus", now_ms + 1_000)
            .expect("wildcard cooldown"));
        assert!(store
            .is_model_in_cooldown(ProviderId::Claude, "p1", "auto", now_ms + 1_000)
            .expect("auto cooldown"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exhausted_status_with_future_reset_blocks_routing_even_without_model_cooldowns() {
        let tmp =
            std::env::temp_dir().join(format!("hub_limits_exhausted_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = LimitStore::new(&tmp);
        let now_ms = 2_000_000_000u64;
        store
            .upsert_record(ProfileLimitRecord {
                provider: ProviderId::Claude,
                profile_id: "p1".into(),
                status: LimitStatus::Exhausted,
                plan_name: Some("Claude Web".into()),
                reset_at_ms: Some(now_ms + 3_600_000),
                summary: "You are out of free messages until tomorrow at 3:50 AM".into(),
                checked_at_ms: now_ms,
                model_cooldowns: BTreeMap::new(),
                buckets: Vec::new(),
                source_url: None,
                source_kind: None,
                scope_note: None,
                provider_updated_text: None,
                last_error: None,
            })
            .expect("upsert");

        assert!(store
            .is_model_in_cooldown(ProviderId::Claude, "p1", "claude-sonnet-5-6", now_ms + 100)
            .expect("blocked before reset"));
        assert!(!store
            .is_model_in_cooldown(
                ProviderId::Claude,
                "p1",
                "claude-sonnet-5-6",
                now_ms + 3_600_001
            )
            .expect("unblocked after reset"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
