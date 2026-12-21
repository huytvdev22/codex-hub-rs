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
            .unwrap_or(now_ms.saturating_add(DEFAULT_QUOTA_COOLDOWN_MS));
        let clean_model = normalize_model_slug(provider, model_slug);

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
            });
        record.status = LimitStatus::Exhausted;
        record.reset_at_ms = Some(until_ms);
        record.summary = summary.to_string();
        record.checked_at_ms = now_ms;
        record.model_cooldowns.insert(clean_model, until_ms);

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
}
