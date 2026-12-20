//! Điều phối chọn profile đầu lượt và tự động failover khi hết quota hoặc mất phiên đăng nhập.

use crate::failover_stores::{ProfileFailoverSettingsStore, ProfileQuotaCycleStore};
use crate::limits::{normalize_model_slug, LimitStore};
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
        if let Some(explicit) = explicit_profile_id.map(str::trim).filter(|s| !s.is_empty()) {
            let id = explicit.to_ascii_lowercase();
            return Ok(InitialProfileResolution {
                profile_id: Some(id.clone()),
                pinned_by_caller: true,
                switched_from_sticky: false,
                eligible_profile_ids: vec![id],
            });
        }

        let eligible = self.eligible_profiles(provider, model_slug, &HashSet::new(), now_ms)?;
        let eligible_ids: Vec<String> = eligible.iter().map(|m| m.id.clone()).collect();
        let sticky_clean = sticky_profile_id
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let settings = self.settings();
        if let Some(sticky) = &sticky_clean {
            if eligible_ids.iter().any(|id| id == sticky) && !settings.allows_load_balance(provider)
            {
                return Ok(InitialProfileResolution {
                    profile_id: Some(sticky.clone()),
                    pinned_by_caller: false,
                    switched_from_sticky: false,
                    eligible_profile_ids: eligible_ids,
                });
            }
        }

        let selected = if settings.allows_load_balance(provider) {
            eligible_ids
                .iter()
                .min_by_key(|id| self.in_flight_count(provider, id, model_slug))
                .cloned()
        } else {
            eligible_ids.first().cloned()
        };

        let switched_from_sticky = match (&sticky_clean, &selected) {
            (Some(st), Some(sel)) => st != sel,
            _ => false,
        };

        Ok(InitialProfileResolution {
            profile_id: selected,
            pinned_by_caller: false,
            switched_from_sticky,
            eligible_profile_ids: eligible_ids,
        })
    }

    /// Xử lý lỗi hết hạn mức: lưu cooldown vào `LimitStore` rồi trả profile dự phòng tiếp theo nếu có.
    pub fn handle_quota_failure(
        &self,
        ctx: QuotaFailureContext<'_>,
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
        let next = self
            .eligible_profiles(ctx.provider, ctx.model_slug, &excluded, ctx.now_ms)?
            .into_iter()
            .next()
            .map(|p| p.id);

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
        let next = self
            .eligible_profiles(provider, model_slug, &excluded, now_ms)?
            .into_iter()
            .next()
            .map(|p| p.id);

        Ok(FailoverDecision {
            should_failover: next.is_some(),
            failed_profile_id: failed,
            next_profile_id: next,
        })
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
                    || self.limits.is_signed_out(provider, &profile.id)?)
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

fn inflight_key(provider: ProviderId, profile_id: &str, model_slug: &str) -> String {
    format!(
        "{}:{}:{}",
        provider.as_slug(),
        profile_id.trim().to_ascii_lowercase(),
        normalize_model_slug(provider, model_slug)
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
}
