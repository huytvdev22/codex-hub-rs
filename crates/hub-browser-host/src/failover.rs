//! Điều phối chọn profile đầu lượt và tự động failover khi hết quota hoặc mất phiên đăng nhập.

use crate::failover_stores::{ProfileFailoverSettingsStore, ProfileQuotaCycleStore};
use crate::limits::LimitStore;
use crate::profile::{ProfileAuthStatus, ProfileMeta, ProfileStore};
use hub_core::{HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

/// Cấu hình điều phối failover giữa các profile của cùng provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverSettings {
    pub auto_switch_on_quota: bool,
    pub auto_switch_on_auth: bool,
    pub load_balance: bool,
    /// Danh sách provider được phép auto-switch (rỗng = áp dụng cho mọi provider).
    #[serde(default)]
    pub auto_switch_providers: Vec<ProviderId>,
    /// Danh sách provider được phép load-balance (rỗng = áp dụng cho mọi provider).
    #[serde(default)]
    pub load_balance_providers: Vec<ProviderId>,
}

impl FailoverSettings {
    pub fn allows_auto_switch(&self, provider: ProviderId) -> bool {
        self.auto_switch_providers.is_empty() || self.auto_switch_providers.contains(&provider)
    }

    pub fn allows_load_balance(&self, provider: ProviderId) -> bool {
        self.load_balance
            && (self.load_balance_providers.is_empty()
                || self.load_balance_providers.contains(&provider))
    }
}

impl Default for FailoverSettings {
    fn default() -> Self {
        Self {
            auto_switch_on_quota: true,
            auto_switch_on_auth: true,
            load_balance: false,
            auto_switch_providers: Vec::new(),
            load_balance_providers: Vec::new(),
        }
    }
}

/// Kết quả lựa chọn profile ban đầu trước khi chạy turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialProfileResolution {
    pub profile_id: Option<String>,
    pub pinned_by_caller: bool,
    pub switched_from_sticky: bool,
    pub eligible_profile_ids: Vec<String>,
}

/// Ngữ cảnh lỗi hết hạn mức cần xử lý failover.
#[derive(Debug, Clone)]
pub struct QuotaFailureContext<'a> {
    pub provider: ProviderId,
    pub failed_profile_id: &'a str,
    pub model_slug: &'a str,
    pub reset_at_ms: Option<u64>,
    pub summary: &'a str,
    pub excluded_ids: &'a HashSet<String>,
    pub now_ms: u64,
}

/// Quyết định failover sau lỗi quota/auth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverDecision {
    pub should_failover: bool,
    pub failed_profile_id: String,
    pub next_profile_id: Option<String>,
}

/// Guard RAII tự giảm bộ đếm `in_flight` khi turn kết thúc.
pub struct InFlightGuard {
    key: String,
    counts: Arc<Mutex<HashMap<String, usize>>>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.counts.lock() {
            if let Some(count) = map.get_mut(&self.key) {
                if *count <= 1 {
                    map.remove(&self.key);
                } else {
                    *count -= 1;
                }
            }
        }
    }
}

/// Bộ điều phối chọn profile và chuyển đổi dự phòng dựa trên `ProfileStore` + `LimitStore`.
#[derive(Clone)]
pub struct ProfileFailoverCoordinator {
    profiles: ProfileStore,
    limits: LimitStore,
    settings: Arc<RwLock<FailoverSettings>>,
    settings_store: Option<ProfileFailoverSettingsStore>,
    quota_cycles: Option<ProfileQuotaCycleStore>,
    in_flight: Arc<Mutex<HashMap<String, usize>>>,
    last_load_balanced: Arc<Mutex<HashMap<ProviderId, String>>>,
    /// Soft-cooldown trong RAM theo `(provider, profile_id)` -> `until_ms` khi gặp lỗi tạm thời/CannedRefusal.
    soft_cooldowns: Arc<Mutex<HashMap<String, u64>>>,
}

impl ProfileFailoverCoordinator {
    pub fn new(profiles: ProfileStore, limits: LimitStore, settings: FailoverSettings) -> Self {
        Self {
            profiles,
            limits,
            settings: Arc::new(RwLock::new(settings)),
            settings_store: None,
            quota_cycles: None,
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            last_load_balanced: Arc::new(Mutex::new(HashMap::new())),
            soft_cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Khởi tạo bộ điều phối kèm lưu trữ bền vững trên đĩa (`failover-settings.json`, `quota-cycles.json`).
    pub fn with_hub_home(hub_home: &Path, profiles: ProfileStore, limits: LimitStore) -> Self {
        let settings_store = ProfileFailoverSettingsStore::new(hub_home);
        let settings = settings_store.load().unwrap_or_default();
        let quota_cycles = ProfileQuotaCycleStore::new(hub_home);
        Self {
            profiles,
            limits,
            settings: Arc::new(RwLock::new(settings)),
            settings_store: Some(settings_store),
            quota_cycles: Some(quota_cycles),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            last_load_balanced: Arc::new(Mutex::new(HashMap::new())),
            soft_cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn soft_cooldown_key(provider: ProviderId, profile_id: &str) -> String {
        format!(
            "{}:{}",
            provider.as_slug(),
            profile_id.trim().to_ascii_lowercase()
        )
    }

    /// Ghi nhận soft-cooldown tạm thời trong RAM (không ghi vào `limits-state.json` và không phạt auth/quota).
    pub fn record_soft_cooldown(
        &self,
        provider: ProviderId,
        profile_id: &str,
        duration_ms: u64,
        now_ms: u64,
    ) {
        if duration_ms == 0 {
            return;
        }
        let key = Self::soft_cooldown_key(provider, profile_id);
        let until_ms = now_ms.saturating_add(duration_ms);
        if let Ok(mut map) = self.soft_cooldowns.lock() {
            map.retain(|_, exp| *exp > now_ms);
            map.insert(key, until_ms);
        }
    }

    /// Kiểm tra profile có đang nằm trong soft-cooldown không; tự dọn entry đã hết hạn.
    pub fn is_soft_cooled_down(&self, provider: ProviderId, profile_id: &str, now_ms: u64) -> bool {
        let key = Self::soft_cooldown_key(provider, profile_id);
        if let Ok(mut map) = self.soft_cooldowns.lock() {
            map.retain(|_, exp| *exp > now_ms);
            return map.get(&key).is_some_and(|exp| *exp > now_ms);
        }
        false
    }

    /// Thu hẹp danh sách ứng viên failover:
    /// 1) Ưu tiên giao với `preferred_profiles` (hỗ trợ model/thinking) nếu kết quả khác rỗng.
    /// 2) Ưu tiên các profile không nằm trong `soft_cooldown` nếu còn ít nhất 1 profile khỏe.
    fn narrow_failover_candidates(
        &self,
        provider: ProviderId,
        mut ids: Vec<String>,
        preferred_profiles: Option<&HashSet<String>>,
        now_ms: u64,
    ) -> Vec<String> {
        if let Some(preferred) = preferred_profiles {
            if !preferred.is_empty() {
                let narrowed: Vec<String> = ids
                    .iter()
                    .filter(|id| preferred.contains(*id))
                    .cloned()
                    .collect();
                if !narrowed.is_empty() {
                    ids = narrowed;
                }
            }
        }
        let healthy: Vec<String> = ids
            .iter()
            .filter(|id| !self.is_soft_cooled_down(provider, id, now_ms))
            .cloned()
            .collect();
        if !healthy.is_empty() {
            healthy
        } else {
            ids
        }
    }

    pub fn settings(&self) -> FailoverSettings {
        self.settings.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn update_settings(&self, next: FailoverSettings) -> Result<FailoverSettings, HubError> {
        if let Some(ref store) = self.settings_store {
            store.save(&next)?;
        }
        let mut guard = self
            .settings
            .write()
            .map_err(|_| HubError::Internal("RwLock failover settings bị poison".into()))?;
        *guard = next.clone();
        Ok(next)
    }

    pub fn quota_cycles(&self) -> Option<&ProfileQuotaCycleStore> {
        self.quota_cycles.as_ref()
    }

    pub fn profiles(&self) -> &ProfileStore {
        &self.profiles
    }

    pub fn acquire_in_flight(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
    ) -> InFlightGuard {
        let key = inflight_key(provider, profile_id, model_slug);
        if let Ok(mut map) = self.in_flight.lock() {
            *map.entry(key.clone()).or_insert(0) += 1;
        }
        InFlightGuard {
            key,
            counts: Arc::clone(&self.in_flight),
        }
    }

    pub fn in_flight_count(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
    ) -> usize {
        let key = inflight_key(provider, profile_id, model_slug);
        self.in_flight
            .lock()
            .ok()
            .and_then(|map| map.get(&key).copied())
            .unwrap_or(0)
    }

    /// Chọn profile khả dụng đầu lượt cho `(provider, model_slug)`.
    pub fn resolve_initial_profile(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        now_ms: u64,
    ) -> Result<InitialProfileResolution, HubError> {
        self.resolve_initial_profile_with_candidates(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            None,
            now_ms,
        )
    }

    /// Chọn profile khả dụng đầu lượt, bỏ qua toàn bộ profile nằm trong `excluded_ids`.
    pub fn resolve_initial_profile_excluding(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<InitialProfileResolution, HubError> {
        self.resolve_initial_profile_internal(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            None,
            excluded_ids,
            false,
            now_ms,
        )
    }

    /// Chọn profile khả dụng đầu lượt, ưu tiên giao với `preferred_profiles` (hỗ trợ model/thinking) nếu có.
    pub fn resolve_initial_profile_with_candidates(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        preferred_profiles: Option<&HashSet<String>>,
        now_ms: u64,
    ) -> Result<InitialProfileResolution, HubError> {
        let empty = HashSet::new();
        self.resolve_initial_profile_internal(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            preferred_profiles,
            &empty,
            false,
            now_ms,
        )
    }

    /// Chọn profile khả dụng đầu lượt, luôn ưu tiên profile đang rảnh (`in_flight == 0`)
    /// ngay cả khi công tắc `load_balance` toàn cục đang tắt (dùng cho Side Question song song).
    pub fn resolve_initial_profile_preferring_idle(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        preferred_profiles: Option<&HashSet<String>>,
        now_ms: u64,
    ) -> Result<InitialProfileResolution, HubError> {
        let empty = HashSet::new();
        self.resolve_initial_profile_internal(
            provider,
            model_slug,
            explicit_profile_id,
            sticky_profile_id,
            preferred_profiles,
            &empty,
            true,
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_initial_profile_internal(
        &self,
        provider: ProviderId,
        model_slug: &str,
        explicit_profile_id: Option<&str>,
        sticky_profile_id: Option<&str>,
        preferred_profiles: Option<&HashSet<String>>,
        excluded_ids: &HashSet<String>,
        prefer_idle: bool,
        now_ms: u64,
    ) -> Result<InitialProfileResolution, HubError> {
        if let Some(explicit) = explicit_profile_id.map(str::trim).filter(|s| !s.is_empty()) {
            let id = explicit.to_ascii_lowercase();
            return Ok(InitialProfileResolution {
                profile_id: Some(id.clone()),
                pinned_by_caller: true,
                switched_from_sticky: false,
                eligible_profile_ids: vec![id],
            });
        }

        let eligible = self.eligible_profiles(provider, model_slug, excluded_ids, now_ms)?;
        let mut eligible_ids: Vec<String> = eligible.iter().map(|m| m.id.clone()).collect();
        if let Some(preferred) = preferred_profiles {
            if !preferred.is_empty() {
                let narrowed: Vec<String> = eligible_ids
                    .iter()
                    .filter(|id| preferred.contains(*id))
                    .cloned()
                    .collect();
                if !narrowed.is_empty() {
                    eligible_ids = narrowed;
                }
            }
        }
        let sticky_clean = sticky_profile_id
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let healthy_ids: Vec<String> = eligible_ids
            .iter()
            .filter(|id| !self.is_soft_cooled_down(provider, id, now_ms))
            .cloned()
            .collect();
        let has_healthy_alternative = !healthy_ids.is_empty();
        let selection_pool = if has_healthy_alternative {
            healthy_ids
        } else {
            eligible_ids.clone()
        };

        let settings = self.settings();
        let lb_enabled = prefer_idle || settings.allows_load_balance(provider);
        if let Some(sticky) = &sticky_clean {
            let sticky_cooled = self.is_soft_cooled_down(provider, sticky, now_ms);
            let can_keep_sticky = eligible_ids.iter().any(|id| id == sticky)
                && !(sticky_cooled && has_healthy_alternative);
            if can_keep_sticky {
                if !lb_enabled {
                    return Ok(InitialProfileResolution {
                        profile_id: Some(sticky.clone()),
                        pinned_by_caller: false,
                        switched_from_sticky: false,
                        eligible_profile_ids: selection_pool,
                    });
                }
                let sticky_load = self.in_flight_count(provider, sticky, model_slug);
                let min_load = selection_pool
                    .iter()
                    .map(|id| self.in_flight_count(provider, id, model_slug))
                    .min()
                    .unwrap_or(0);
                // Giữ sticky khi profile đang rảnh để bảo toàn `conversation_id` trên thread cũ.
                // Chỉ san tải sang profile khác khi sticky đang bận và có profile rảnh hơn.
                if sticky_load == 0 || sticky_load <= min_load {
                    return Ok(InitialProfileResolution {
                        profile_id: Some(sticky.clone()),
                        pinned_by_caller: false,
                        switched_from_sticky: false,
                        eligible_profile_ids: selection_pool,
                    });
                }
            }
        }

        let selected = if lb_enabled {
            self.pick_load_balanced_profile(provider, &selection_pool)
        } else {
            selection_pool.first().cloned()
        };

        let switched_from_sticky = match (&sticky_clean, &selected) {
            (Some(st), Some(sel)) => st != sel,
            _ => false,
        };

        Ok(InitialProfileResolution {
            profile_id: selected,
            pinned_by_caller: false,
            switched_from_sticky,
            eligible_profile_ids: selection_pool,
        })
    }

    fn pick_load_balanced_profile(
        &self,
        provider: ProviderId,
        eligible_ids: &[String],
    ) -> Option<String> {
        if eligible_ids.is_empty() {
            return None;
        }
        let min_load = eligible_ids
            .iter()
            .map(|id| self.in_flight_count(provider, id, ""))
            .min()
            .unwrap_or(0);
        let tied: Vec<&String> = eligible_ids
            .iter()
            .filter(|id| self.in_flight_count(provider, id, "") == min_load)
            .collect();
        if tied.is_empty() {
            return eligible_ids.first().cloned();
        }
        if let Ok(mut last_map) = self.last_load_balanced.lock() {
            let start_idx = last_map
                .get(&provider)
                .and_then(|last| eligible_ids.iter().position(|id| id == last))
                .map(|idx| (idx + 1) % eligible_ids.len())
                .unwrap_or(0);
            for offset in 0..eligible_ids.len() {
                let candidate = &eligible_ids[(start_idx + offset) % eligible_ids.len()];
                if tied.contains(&candidate) {
                    last_map.insert(provider, candidate.clone());
                    return Some(candidate.clone());
                }
            }
        }
        tied.first().map(|s| (*s).clone())
    }

    /// Xử lý lỗi hết hạn mức: lưu cooldown vào `LimitStore` rồi trả profile dự phòng tiếp theo nếu có.
    pub fn handle_quota_failure(
        &self,
        ctx: QuotaFailureContext<'_>,
    ) -> Result<FailoverDecision, HubError> {
        self.handle_quota_failure_with_preferred(ctx, None)
    }

    /// Xử lý lỗi hết hạn mức kèm ưu tiên giao với `preferred_profiles` (hỗ trợ model/thinking) và né soft-cooldown.
    pub fn handle_quota_failure_with_preferred(
        &self,
        ctx: QuotaFailureContext<'_>,
        preferred_profiles: Option<&HashSet<String>>,
    ) -> Result<FailoverDecision, HubError> {
        let failed = ctx.failed_profile_id.trim().to_ascii_lowercase();
        self.limits.record_quota_cooldown(
            ctx.provider,
            &failed,
            ctx.model_slug,
            ctx.reset_at_ms,
            ctx.summary,
            ctx.now_ms,
        )?;
        if let Some(ref cycles) = self.quota_cycles {
            let _ = cycles.record_hit(
                ctx.provider,
                &failed,
                ctx.model_slug,
                ctx.reset_at_ms,
                ctx.summary,
                ctx.now_ms,
            );
        }

        let settings = self.settings();
        if !settings.auto_switch_on_quota || !settings.allows_auto_switch(ctx.provider) {
            return Ok(FailoverDecision {
                should_failover: false,
                failed_profile_id: failed,
                next_profile_id: None,
            });
        }

        let mut excluded = ctx.excluded_ids.clone();
        excluded.insert(failed.clone());
        let raw_next_ids: Vec<String> = self
            .eligible_profiles(ctx.provider, ctx.model_slug, &excluded, ctx.now_ms)?
            .into_iter()
            .map(|p| p.id)
            .collect();
        let next_ids = self.narrow_failover_candidates(
            ctx.provider,
            raw_next_ids,
            preferred_profiles,
            ctx.now_ms,
        );
        let next = if settings.allows_load_balance(ctx.provider) {
            self.pick_load_balanced_profile(ctx.provider, &next_ids)
        } else {
            next_ids.into_iter().next()
        };

        Ok(FailoverDecision {
            should_failover: next.is_some(),
            failed_profile_id: failed,
            next_profile_id: next,
        })
    }

    /// Xử lý lỗi mất phiên đăng nhập: đánh dấu `SignedOut` rồi trả profile dự phòng tiếp theo nếu có.
    pub fn handle_auth_failure(
        &self,
        provider: ProviderId,
        failed_profile_id: &str,
        model_slug: &str,
        summary: &str,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<FailoverDecision, HubError> {
        self.handle_auth_failure_with_preferred(
            provider,
            failed_profile_id,
            model_slug,
            summary,
            None,
            excluded_ids,
            now_ms,
        )
    }

    /// Xử lý lỗi mất phiên đăng nhập kèm ưu tiên giao với `preferred_profiles` (hỗ trợ model/thinking) và né soft-cooldown.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_auth_failure_with_preferred(
        &self,
        provider: ProviderId,
        failed_profile_id: &str,
        model_slug: &str,
        summary: &str,
        preferred_profiles: Option<&HashSet<String>>,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<FailoverDecision, HubError> {
        let failed = failed_profile_id.trim().to_ascii_lowercase();
        self.limits
            .record_auth_signed_out(provider, &failed, summary, now_ms)?;
        let _ = self
            .profiles
            .set_auth_status(provider, &failed, ProfileAuthStatus::SignedOut);

        let settings = self.settings();
        if !settings.auto_switch_on_auth || !settings.allows_auto_switch(provider) {
            return Ok(FailoverDecision {
                should_failover: false,
                failed_profile_id: failed,
                next_profile_id: None,
            });
        }

        let mut excluded = excluded_ids.clone();
        excluded.insert(failed.clone());
        let raw_next_ids: Vec<String> = self
            .eligible_profiles(provider, model_slug, &excluded, now_ms)?
            .into_iter()
            .map(|p| p.id)
            .collect();
        let next_ids =
            self.narrow_failover_candidates(provider, raw_next_ids, preferred_profiles, now_ms);
        let next = if settings.allows_load_balance(provider) {
            self.pick_load_balanced_profile(provider, &next_ids)
        } else {
            next_ids.into_iter().next()
        };

        Ok(FailoverDecision {
            should_failover: next.is_some(),
            failed_profile_id: failed,
            next_profile_id: next,
        })
    }

    /// Chọn profile dự phòng khác khi gặp lỗi tạm thời ở cấp hội thoại/mô hình (vd từ chối cầu nối, CannedRefusal, timeout)
    /// mà **không** đánh dấu cooldown hay `SignedOut` lên `limits-state.json`.
    pub fn pick_alternate_profile_without_penalty(
        &self,
        provider: ProviderId,
        current_profile_id: &str,
        model_slug: &str,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<Option<String>, HubError> {
        self.pick_alternate_profile_for_model(
            provider,
            current_profile_id,
            model_slug,
            None,
            excluded_ids,
            now_ms,
        )
    }

    /// Chọn profile dự phòng có lọc theo `preferred_profiles` (hỗ trợ model/thinking) và né soft-cooldown trong RAM.
    pub fn pick_alternate_profile_for_model(
        &self,
        provider: ProviderId,
        current_profile_id: &str,
        model_slug: &str,
        preferred_profiles: Option<&HashSet<String>>,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<Option<String>, HubError> {
        let settings = self.settings();
        if !settings.allows_auto_switch(provider) {
            return Ok(None);
        }
        let mut excluded = excluded_ids.clone();
        excluded.insert(current_profile_id.trim().to_ascii_lowercase());
        let raw_next_ids: Vec<String> = self
            .eligible_profiles(provider, model_slug, &excluded, now_ms)?
            .into_iter()
            .map(|p| p.id)
            .collect();
        if raw_next_ids.is_empty() {
            return Ok(None);
        }
        let next_ids =
            self.narrow_failover_candidates(provider, raw_next_ids, preferred_profiles, now_ms);
        let picked = if settings.allows_load_balance(provider) {
            self.pick_load_balanced_profile(provider, &next_ids)
        } else {
            next_ids.into_iter().next()
        };
        Ok(picked)
    }

    fn eligible_profiles(
        &self,
        provider: ProviderId,
        model_slug: &str,
        excluded_ids: &HashSet<String>,
        now_ms: u64,
    ) -> Result<Vec<ProfileMeta>, HubError> {
        let settings = self.settings();
        let auto_switch_allowed = settings.allows_auto_switch(provider);
        let all = self.profiles.list_profiles(Some(provider))?;
        let mut eligible = Vec::new();
        for profile in all {
            if profile.disabled || excluded_ids.contains(&profile.id) {
                continue;
            }
            if settings.auto_switch_on_auth
                && auto_switch_allowed
                && (profile.auth_status == ProfileAuthStatus::SignedOut
                    || self
                        .limits
                        .get_record(provider, &profile.id)?
                        .is_some_and(|r| crate::limits::is_active_signed_out_record(&r, &profile)))
            {
                continue;
            }
            if settings.auto_switch_on_quota
                && auto_switch_allowed
                && self
                    .limits
                    .is_model_in_cooldown(provider, &profile.id, model_slug, now_ms)?
            {
                continue;
            }
            eligible.push(profile);
        }
        Ok(eligible)
    }
}

fn inflight_key(provider: ProviderId, profile_id: &str, _model_slug: &str) -> String {
    format!(
        "{}:{}",
        provider.as_slug(),
        profile_id.trim().to_ascii_lowercase()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn skips_paused_and_fails_over_on_quota_and_auth() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-fo-test-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        profiles
            .create_profile(ProviderId::Gemini, "p3", None)
            .expect("p3");
        profiles
            .set_paused(ProviderId::Gemini, "p3", true)
            .expect("pause p3");

        let coord = ProfileFailoverCoordinator::new(profiles, limits, FailoverSettings::default());

        let init = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, None, 1_000)
            .expect("init");
        assert_eq!(init.profile_id.as_deref(), Some("p1"));
        assert_eq!(init.eligible_profile_ids, vec!["p1", "p2"]);

        let excluded = HashSet::new();
        let quota_dec = coord
            .handle_quota_failure(QuotaFailureContext {
                provider: ProviderId::Gemini,
                failed_profile_id: "p1",
                model_slug: "auto",
                reset_at_ms: Some(5_000),
                summary: "Quota hit",
                excluded_ids: &excluded,
                now_ms: 1_500,
            })
            .expect("quota failover");
        assert!(quota_dec.should_failover);
        assert_eq!(quota_dec.next_profile_id.as_deref(), Some("p2"));

        // Khi p2 mất phiên đăng nhập thì không còn profile dự phòng nào.
        let auth_dec = coord
            .handle_auth_failure(
                ProviderId::Gemini,
                "p2",
                "auto",
                "signed out",
                &HashSet::new(),
                2_000,
            )
            .expect("auth failover");
        assert!(!auth_dec.should_failover);
        assert!(auth_dec.next_profile_id.is_none());

        // Sau khi cooldown của p1 hết hạn, p1 hoạt động lại bình thường.
        let after_reset = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, None, 6_000)
            .expect("after reset");
        assert_eq!(after_reset.profile_id.as_deref(), Some("p1"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_balances_using_in_flight_guard() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-lb-test-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");

        let coord = ProfileFailoverCoordinator::new(
            profiles,
            limits,
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: true,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        let _g1 = coord.acquire_in_flight(ProviderId::Gemini, "p1", "auto");
        let picked = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, Some("p1"), 1_000)
            .expect("lb");
        assert_eq!(picked.profile_id.as_deref(), Some("p2"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn round_robins_sequential_new_threads_when_load_balance_enabled() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-rr-test-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        for id in ["p1", "p2", "p3"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
        }
        let coord = ProfileFailoverCoordinator::new(
            profiles,
            limits,
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: true,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        let picked: Vec<String> = (0..4)
            .map(|_| {
                coord
                    .resolve_initial_profile(ProviderId::Gemini, "auto", None, None, 1_000)
                    .expect("pick")
                    .profile_id
                    .expect("some")
            })
            .collect();
        assert_eq!(picked, vec!["p1", "p2", "p3", "p1"]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn keeps_idle_sticky_profile_even_when_load_balance_enabled() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-sticky-lb-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let coord = ProfileFailoverCoordinator::new(
            profiles,
            limits,
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: true,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        let picked = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, Some("p2"), 1_000)
            .expect("pick");
        assert_eq!(picked.profile_id.as_deref(), Some("p2"));
        assert!(!picked.switched_from_sticky);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn balances_across_different_models_on_same_profile() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-diff-model-lb-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let coord = ProfileFailoverCoordinator::new(
            profiles,
            limits,
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: true,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        let _g1 = coord.acquire_in_flight(ProviderId::Gemini, "p1", "helium");
        let picked = coord
            .resolve_initial_profile(ProviderId::Gemini, "neon", None, None, 1_000)
            .expect("pick");
        assert_eq!(picked.profile_id.as_deref(), Some("p2"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn re_enables_profile_when_meta_signed_in_is_newer_than_stale_signed_out_limit() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-stale-so-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let coord = ProfileFailoverCoordinator::new(
            profiles.clone(),
            limits.clone(),
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: false,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        coord
            .handle_auth_failure(
                ProviderId::Gemini,
                "p1",
                "auto",
                "signed out",
                &HashSet::new(),
                1_000,
            )
            .expect("auth fail");
        assert!(limits.is_signed_out(ProviderId::Gemini, "p1").expect("so"));

        // Cập nhật meta thành SignedIn (updated_at_ms = epoch hiện tại > 1_000) dù limits-state chưa xóa.
        profiles
            .set_auth_status(ProviderId::Gemini, "p1", ProfileAuthStatus::SignedIn)
            .expect("signed in");
        let picked = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, None, 2_000)
            .expect("pick");
        assert_eq!(picked.profile_id.as_deref(), Some("p1"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn prefers_idle_profile_even_when_load_balance_is_disabled() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-prefer-idle-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let coord = ProfileFailoverCoordinator::new(
            profiles,
            limits,
            FailoverSettings {
                auto_switch_on_quota: true,
                auto_switch_on_auth: true,
                load_balance: false,
                auto_switch_providers: Vec::new(),
                load_balance_providers: Vec::new(),
            },
        );
        let _busy = coord.acquire_in_flight(ProviderId::Gemini, "p1", "auto");
        let default_pick = coord
            .resolve_initial_profile(ProviderId::Gemini, "auto", None, None, 1_000)
            .expect("default pick");
        assert_eq!(default_pick.profile_id.as_deref(), Some("p1"));

        let idle_pick = coord
            .resolve_initial_profile_preferring_idle(
                ProviderId::Gemini,
                "auto",
                None,
                None,
                None,
                1_000,
            )
            .expect("idle pick");
        assert_eq!(idle_pick.profile_id.as_deref(), Some("p2"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn picks_alternate_profile_without_penalizing_current() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-alt-nopen-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        profiles
            .create_profile(ProviderId::Gemini, "p2", None)
            .expect("p2");
        let coord = ProfileFailoverCoordinator::new(
            profiles.clone(),
            limits.clone(),
            FailoverSettings::default(),
        );
        let alt = coord
            .pick_alternate_profile_without_penalty(
                ProviderId::Gemini,
                "p1",
                "auto",
                &HashSet::new(),
                1_000,
            )
            .expect("alt ok");
        assert_eq!(alt.as_deref(), Some("p2"));
        assert!(!limits
            .is_model_in_cooldown(ProviderId::Gemini, "p1", "auto", 1_000)
            .expect("cooldown check"));
        assert!(!limits.is_signed_out(ProviderId::Gemini, "p1").expect("so"));
        let p1 = profiles
            .get_profile(ProviderId::Gemini, "p1")
            .expect("get p1")
            .expect("exists");
        assert_ne!(p1.auth_status, ProfileAuthStatus::SignedOut);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolves_initial_profile_excluding_specified_ids() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-excl-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "a", None)
            .expect("a");
        profiles
            .create_profile(ProviderId::Gemini, "b", None)
            .expect("b");
        let coord = ProfileFailoverCoordinator::new(profiles, limits, FailoverSettings::default());
        let mut excluded = HashSet::new();
        excluded.insert("a".to_string());
        let picked = coord
            .resolve_initial_profile_excluding(
                ProviderId::Gemini,
                "image",
                None,
                None,
                &excluded,
                1_000,
            )
            .expect("pick");
        assert_eq!(picked.profile_id.as_deref(), Some("b"));

        excluded.insert("b".to_string());
        let none_picked = coord
            .resolve_initial_profile_excluding(
                ProviderId::Gemini,
                "image",
                None,
                None,
                &excluded,
                1_000,
            )
            .expect("pick none");
        assert!(none_picked.profile_id.is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pick_alternate_prefers_model_capable_profiles() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-pref-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        for id in ["p1", "p2", "p3"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
            profiles
                .set_auth_status(ProviderId::Gemini, id, ProfileAuthStatus::SignedIn)
                .expect("sign in");
        }
        let coord = ProfileFailoverCoordinator::new(profiles, limits, FailoverSettings::default());
        let mut preferred = HashSet::new();
        preferred.insert("p1".to_string());
        preferred.insert("p3".to_string());
        let alt = coord
            .pick_alternate_profile_for_model(
                ProviderId::Gemini,
                "p1",
                "helium",
                Some(&preferred),
                &HashSet::new(),
                1_000,
            )
            .expect("alt ok");
        assert_eq!(alt.as_deref(), Some("p3"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn soft_cooldown_avoids_flaky_profile_and_falls_back_when_all_cooled() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-softcd-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        for id in ["p1", "p2", "p3"] {
            profiles
                .create_profile(ProviderId::Gemini, id, None)
                .expect(id);
            profiles
                .set_auth_status(ProviderId::Gemini, id, ProfileAuthStatus::SignedIn)
                .expect("sign in");
        }
        let coord = ProfileFailoverCoordinator::new(profiles, limits, FailoverSettings::default());
        coord.record_soft_cooldown(ProviderId::Gemini, "p2", 90_000, 1_000);
        assert!(coord.is_soft_cooled_down(ProviderId::Gemini, "p2", 2_000));
        assert!(!coord.is_soft_cooled_down(ProviderId::Gemini, "p2", 91_000));

        // Khi p2 bị soft-cooldown, resolve initial (sticky p2) chuyển sang p1/p3.
        coord.record_soft_cooldown(ProviderId::Gemini, "p2", 90_000, 1_000);
        let init = coord
            .resolve_initial_profile(ProviderId::Gemini, "helium", None, Some("p2"), 2_000)
            .expect("init");
        assert_ne!(init.profile_id.as_deref(), Some("p2"));

        // Khi chọn dự phòng cho p1, bỏ qua p2 đang soft-cooldown và chọn p3.
        let alt = coord
            .pick_alternate_profile_for_model(
                ProviderId::Gemini,
                "p1",
                "helium",
                None,
                &HashSet::new(),
                2_000,
            )
            .expect("alt");
        assert_eq!(alt.as_deref(), Some("p3"));

        // Nếu tất cả đều soft-cooldown, vẫn fallback trả về ứng viên hợp lệ thay vì None.
        coord.record_soft_cooldown(ProviderId::Gemini, "p3", 90_000, 1_000);
        let fallback = coord
            .pick_alternate_profile_for_model(
                ProviderId::Gemini,
                "p1",
                "helium",
                None,
                &HashSet::new(),
                2_000,
            )
            .expect("fallback");
        assert!(fallback.is_some());
        let _ = fs::remove_dir_all(&tmp);
    }
}
