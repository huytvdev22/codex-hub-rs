//! Lưu trữ bền vững trên đĩa cho cấu hình Failover, lịch sử chu kỳ hết quota
//! và ánh xạ sticky `thread_id -> (provider, profile_id)` (quyền `0600`).

use crate::failover::FailoverSettings;
use hub_core::{atomic_write_private_file, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const FAILOVER_SETTINGS_FILE: &str = "failover-settings.json";
const QUOTA_CYCLES_FILE: &str = "quota-cycles.json";
const THREAD_PROFILE_BINDINGS_FILE: &str = "thread-profile-bindings.json";
const MAX_THREAD_BINDINGS: usize = 500;

/// Lưu/nạp `FailoverSettings` tại `~/.codex-hub/failover-settings.json`.
#[derive(Debug, Clone)]
pub struct ProfileFailoverSettingsStore {
    path: PathBuf,
}

impl ProfileFailoverSettingsStore {
    pub fn new(hub_home: &Path) -> Self {
        Self {
            path: hub_home.join(FAILOVER_SETTINGS_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<FailoverSettings, HubError> {
        if !self.path.is_file() {
            return Ok(FailoverSettings::default());
        }
        let raw = fs::read_to_string(&self.path)?;
        serde_json::from_str::<FailoverSettings>(&raw).map_err(|e| {
            HubError::InvalidRequest(format!("failover-settings.json không hợp lệ: {e}"))
        })
    }

    pub fn save(&self, settings: &FailoverSettings) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(settings)
            .map_err(|e| HubError::Internal(format!("Serialize failover settings lỗi: {e}")))?;
        atomic_write_private_file(&self.path, &bytes)
    }
}

/// Bản ghi lịch sử chu kỳ hết quota theo `(provider, profile_id, model_slug)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaCycleRecord {
    pub provider: ProviderId,
    pub profile_id: String,
    pub model_slug: String,
    pub hit_count: u64,
    pub last_hit_at_ms: u64,
    pub last_reset_at_ms: Option<u64>,
    pub last_summary: String,
}

/// Kho lưu chu kỳ hết quota tại `~/.codex-hub/quota-cycles.json`.
#[derive(Clone)]
pub struct ProfileQuotaCycleStore {
    path: PathBuf,
    records: Arc<Mutex<HashMap<String, QuotaCycleRecord>>>,
}

impl ProfileQuotaCycleStore {
    pub fn new(hub_home: &Path) -> Self {
        let path = hub_home.join(QUOTA_CYCLES_FILE);
        let records = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<HashMap<String, QuotaCycleRecord>>(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self {
            path,
            records: Arc::new(Mutex::new(records)),
        }
    }

    pub fn record_hit(
        &self,
        provider: ProviderId,
        profile_id: &str,
        model_slug: &str,
        reset_at_ms: Option<u64>,
        summary: &str,
        now_ms: u64,
    ) -> Result<QuotaCycleRecord, HubError> {
        let clean_profile = profile_id.trim().to_ascii_lowercase();
        let clean_model = model_slug.trim().to_ascii_lowercase();
        let key = format!("{}:{clean_profile}:{clean_model}", provider.as_slug());

        let (updated, snapshot) = {
            let mut map = self
                .records
                .lock()
                .map_err(|_| HubError::Internal("Mutex quota_cycles bị poison".into()))?;
            let entry = map.entry(key).or_insert_with(|| QuotaCycleRecord {
                provider,
                profile_id: clean_profile,
                model_slug: clean_model,
                hit_count: 0,
                last_hit_at_ms: now_ms,
                last_reset_at_ms: reset_at_ms,
                last_summary: String::new(),
            });
            entry.hit_count = entry.hit_count.saturating_add(1);
            entry.last_hit_at_ms = now_ms;
            if reset_at_ms.is_some() {
                entry.last_reset_at_ms = reset_at_ms;
            }
            entry.last_summary = summary.chars().take(400).collect();
            (entry.clone(), map.clone())
        };

        let bytes = serde_json::to_vec_pretty(&snapshot)
            .map_err(|e| HubError::Internal(format!("Serialize quota-cycles lỗi: {e}")))?;
        atomic_write_private_file(&self.path, &bytes)?;
        Ok(updated)
    }

    pub fn list(&self) -> Result<Vec<QuotaCycleRecord>, HubError> {
        let map = self
            .records
            .lock()
            .map_err(|_| HubError::Internal("Mutex quota_cycles bị poison".into()))?;
        let mut items: Vec<QuotaCycleRecord> = map.values().cloned().collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.last_hit_at_ms));
        Ok(items)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadProfileBinding {
    pub thread_id: String,
    pub provider: ProviderId,
    pub profile_id: String,
    pub updated_at_ms: u64,
}

/// Lưu sticky binding `thread_id -> (provider, profile_id)` (tối đa 500 mục LRU).
#[derive(Clone)]
pub struct ThreadProfileBindingStore {
    path: PathBuf,
    entries: Arc<Mutex<HashMap<String, ThreadProfileBinding>>>,
}

impl ThreadProfileBindingStore {
    pub fn new(hub_home: &Path) -> Self {
        let path = hub_home.join(THREAD_PROFILE_BINDINGS_FILE);
        let entries = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|s| {
                    serde_json::from_str::<HashMap<String, ThreadProfileBinding>>(&s).ok()
                })
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self {
            path,
            entries: Arc::new(Mutex::new(entries)),
        }
    }

    pub fn get(&self, thread_id: &str) -> Option<ThreadProfileBinding> {
        self.entries.lock().ok()?.get(thread_id).cloned()
    }

    pub fn bind(
        &self,
        thread_id: &str,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<(), HubError> {
        let tid = thread_id.trim();
        if tid.is_empty() {
            return Ok(());
        }
        let now_ms = unix_now_ms();
        let snapshot = {
            let mut map = self.entries.lock().map_err(|_| {
                HubError::Internal("Mutex thread_profile_bindings bị poison".into())
            })?;
            map.insert(
                tid.to_string(),
                ThreadProfileBinding {
                    thread_id: tid.to_string(),
                    provider,
                    profile_id: profile_id.trim().to_ascii_lowercase(),
                    updated_at_ms: now_ms,
                },
            );
            prune_lru_map(&mut map, MAX_THREAD_BINDINGS, |v| v.updated_at_ms);
            map.clone()
        };
        let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|e| {
            HubError::Internal(format!("Serialize thread-profile-bindings lỗi: {e}"))
        })?;
        atomic_write_private_file(&self.path, &bytes)
    }

    pub fn remove(&self, thread_id: &str) -> Result<(), HubError> {
        let snapshot = {
            let mut map = self.entries.lock().map_err(|_| {
                HubError::Internal("Mutex thread_profile_bindings bị poison".into())
            })?;
            if map.remove(thread_id.trim()).is_none() {
                return Ok(());
            }
            map.clone()
        };
        let bytes = serde_json::to_vec_pretty(&snapshot).map_err(|e| {
            HubError::Internal(format!("Serialize thread-profile-bindings lỗi: {e}"))
        })?;
        atomic_write_private_file(&self.path, &bytes)
    }
}

fn prune_lru_map<V, F>(map: &mut HashMap<String, V>, max_entries: usize, ts_fn: F)
where
    F: Fn(&V) -> u64,
{
    if map.len() <= max_entries {
        return;
    }
    let mut keys_by_age: Vec<(String, u64)> =
        map.iter().map(|(k, v)| (k.clone(), ts_fn(v))).collect();
    keys_by_age.sort_by_key(|(_, ts)| *ts);
    let to_remove = map.len().saturating_sub(max_entries);
    for (key, _) in keys_by_age.into_iter().take(to_remove) {
        map.remove(&key);
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn persists_failover_settings_quota_cycles_and_thread_bindings() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-fostores-{}", Uuid::new_v4()));

        let settings_store = ProfileFailoverSettingsStore::new(&tmp);
        let custom = FailoverSettings {
            auto_switch_on_quota: true,
            auto_switch_on_auth: false,
            load_balance: true,
            auto_switch_providers: vec![ProviderId::Gemini],
            load_balance_providers: vec![ProviderId::Gemini, ProviderId::ChatGpt],
        };
        settings_store.save(&custom).expect("save settings");
        let reloaded = settings_store.load().expect("reload settings");
        assert_eq!(reloaded, custom);
        assert!(reloaded.allows_auto_switch(ProviderId::Gemini));
        assert!(!reloaded.allows_auto_switch(ProviderId::Claude));
        assert!(reloaded.allows_load_balance(ProviderId::ChatGpt));
        assert!(!reloaded.allows_load_balance(ProviderId::DuckAi));

        let cycles = ProfileQuotaCycleStore::new(&tmp);
        cycles
            .record_hit(
                ProviderId::Gemini,
                "main",
                "auto",
                Some(9_000),
                "hit 1",
                1_000,
            )
            .expect("hit 1");
        cycles
            .record_hit(
                ProviderId::Gemini,
                "main",
                "auto",
                Some(12_000),
                "hit 2",
                2_000,
            )
            .expect("hit 2");
        let cycles_reloaded = ProfileQuotaCycleStore::new(&tmp);
        let list = cycles_reloaded.list().expect("list cycles");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].hit_count, 2);
        assert_eq!(list[0].last_reset_at_ms, Some(12_000));

        let bindings = ThreadProfileBindingStore::new(&tmp);
        bindings
            .bind("thr-1", ProviderId::Gemini, "Work")
            .expect("bind");
        let bindings_reloaded = ThreadProfileBindingStore::new(&tmp);
        let got = bindings_reloaded.get("thr-1").expect("get binding");
        assert_eq!(got.provider, ProviderId::Gemini);
        assert_eq!(got.profile_id, "work");
        bindings_reloaded.remove("thr-1").expect("remove binding");
        assert!(bindings_reloaded.get("thr-1").is_none());

        let _ = fs::remove_dir_all(&tmp);
    }
}
