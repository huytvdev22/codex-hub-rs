//! Các kho trạng thái bền vững trên đĩa (`0600`) của `hub-turn-engine`:
//! `ThreadProviderBindingStore`, `V2ConversationStore`, và `ResponsesStateStore`.

use crate::telemetry::unix_now_ms;
use hub_core::{atomic_write_private_file, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_STATE_ENTRIES: usize = 500;
const THREAD_PROVIDER_FILE: &str = "thread-provider-bindings.json";
const V2_CONVERSATIONS_FILE: &str = "v2-conversations.json";
const RESPONSES_STATE_FILE: &str = "responses-state.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadProviderBinding {
    pub thread_id: String,
    pub provider: ProviderId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub updated_at_ms: u64,
}

/// Lưu ánh xạ `thread_id -> ProviderId` (tối đa 500 mục LRU).
#[derive(Clone)]
pub struct ThreadProviderBindingStore {
    path: PathBuf,
    entries: Arc<Mutex<HashMap<String, ThreadProviderBinding>>>,
}

impl ThreadProviderBindingStore {
    pub fn new(hub_home: &Path) -> Self {
        let path = hub_home.join(THREAD_PROVIDER_FILE);
        let entries = load_json_map(&path);
        Self {
            path,
            entries: Arc::new(Mutex::new(entries)),
        }
    }

    pub fn get(&self, thread_id: &str) -> Option<ProviderId> {
        self.get_binding(thread_id).map(|b| b.provider)
    }

    pub fn get_binding(&self, thread_id: &str) -> Option<ThreadProviderBinding> {
        let tid = thread_id.trim();
        if tid.is_empty() || tid == "default" {
            return None;
        }
        self.entries.lock().ok()?.get(tid).cloned()
    }

    pub fn bind(&self, thread_id: &str, provider: ProviderId) -> Result<(), HubError> {
        self.bind_internal(thread_id, provider, None)
    }

    pub fn bind_with_model(
        &self,
        thread_id: &str,
        provider: ProviderId,
        model_id: &str,
    ) -> Result<(), HubError> {
        let clean_model = model_id.trim();
        self.bind_internal(
            thread_id,
            provider,
            (!clean_model.is_empty()).then(|| clean_model.to_string()),
        )
    }

    fn bind_internal(
        &self,
        thread_id: &str,
        provider: ProviderId,
        model_id: Option<String>,
    ) -> Result<(), HubError> {
        let tid = thread_id.trim();
        if tid.is_empty() || tid == "default" {
            return Ok(());
        }
        let snapshot = {
            let mut map = self
                .entries
                .lock()
                .map_err(|_| HubError::Internal("Mutex thread_provider bị poison".into()))?;
            map.insert(
                tid.to_string(),
                ThreadProviderBinding {
                    thread_id: tid.to_string(),
                    provider,
                    model_id,
                    updated_at_ms: unix_now_ms(),
                },
            );
            prune_lru(&mut map, MAX_STATE_ENTRIES, |v| v.updated_at_ms);
            map.clone()
        };
        save_json_map(&self.path, &snapshot)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V2ConversationRecord {
    pub conversation_id: String,
    pub thread_id: Option<String>,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model: String,
    pub last_response_id: Option<String>,
    pub turn_count: u64,
    pub updated_at_ms: u64,
}

/// Lưu trạng thái hội thoại của endpoint `/v2/responses`.
#[derive(Clone)]
pub struct V2ConversationStore {
    path: PathBuf,
    entries: Arc<Mutex<HashMap<String, V2ConversationRecord>>>,
}

impl V2ConversationStore {
    pub fn new(hub_home: &Path) -> Self {
        let path = hub_home.join(V2_CONVERSATIONS_FILE);
        let entries = load_json_map(&path);
        Self {
            path,
            entries: Arc::new(Mutex::new(entries)),
        }
    }

    pub fn get(&self, conversation_id: &str) -> Option<V2ConversationRecord> {
        self.entries
            .lock()
            .ok()?
            .get(conversation_id.trim())
            .cloned()
    }

    pub fn upsert(&self, mut record: V2ConversationRecord) -> Result<(), HubError> {
        let cid = record.conversation_id.trim().to_string();
        if cid.is_empty() {
            return Ok(());
        }
        record.conversation_id = cid.clone();
        record.updated_at_ms = unix_now_ms();
        let snapshot = {
            let mut map = self
                .entries
                .lock()
                .map_err(|_| HubError::Internal("Mutex v2_conversations bị poison".into()))?;
            if let Some(prev) = map.get(&cid) {
                record.turn_count = prev.turn_count.saturating_add(1);
                if record.thread_id.is_none() {
                    record.thread_id = prev.thread_id.clone();
                }
            } else if record.turn_count == 0 {
                record.turn_count = 1;
            }
            map.insert(cid, record);
            prune_lru(&mut map, MAX_STATE_ENTRIES, |v| v.updated_at_ms);
            map.clone()
        };
        save_json_map(&self.path, &snapshot)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseStateRecord {
    pub response_id: String,
    pub previous_response_id: Option<String>,
    pub thread_id: Option<String>,
    pub provider: ProviderId,
    pub profile_id: String,
    pub model: String,
    pub output_preview: String,
    pub created_at_ms: u64,
}

/// Lưu trạng thái `response_id` để hỗ trợ nối tiếp `previous_response_id` qua restart.
#[derive(Clone)]
pub struct ResponsesStateStore {
    path: PathBuf,
    entries: Arc<Mutex<HashMap<String, ResponseStateRecord>>>,
}

impl ResponsesStateStore {
    pub fn new(hub_home: &Path) -> Self {
        let path = hub_home.join(RESPONSES_STATE_FILE);
        let entries = load_json_map(&path);
        Self {
            path,
            entries: Arc::new(Mutex::new(entries)),
        }
    }

    pub fn get(&self, response_id: &str) -> Option<ResponseStateRecord> {
        self.entries.lock().ok()?.get(response_id.trim()).cloned()
    }

    pub fn record(&self, mut rec: ResponseStateRecord) -> Result<(), HubError> {
        let rid = rec.response_id.trim().to_string();
        if rid.is_empty() {
            return Ok(());
        }
        rec.response_id = rid.clone();
        if rec.created_at_ms == 0 {
            rec.created_at_ms = unix_now_ms();
        }
        let snapshot = {
            let mut map = self
                .entries
                .lock()
                .map_err(|_| HubError::Internal("Mutex responses_state bị poison".into()))?;
            map.insert(rid, rec);
            prune_lru(&mut map, MAX_STATE_ENTRIES, |v| v.created_at_ms);
            map.clone()
        };
        save_json_map(&self.path, &snapshot)
    }
}

fn load_json_map<T: for<'de> Deserialize<'de>>(path: &Path) -> HashMap<String, T> {
    if !path.is_file() {
        return HashMap::new();
    }
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, T>>(&s).ok())
        .unwrap_or_default()
}

fn save_json_map<T: Serialize>(path: &Path, map: &HashMap<String, T>) -> Result<(), HubError> {
    let bytes = serde_json::to_vec_pretty(map)
        .map_err(|e| HubError::Internal(format!("Serialize state store lỗi: {e}")))?;
    atomic_write_private_file(path, &bytes)
}

fn prune_lru<V, F>(map: &mut HashMap<String, V>, max_entries: usize, ts_fn: F)
where
    F: Fn(&V) -> u64,
{
    if map.len() <= max_entries {
        return;
    }
    let mut keys: Vec<(String, u64)> = map.iter().map(|(k, v)| (k.clone(), ts_fn(v))).collect();
    keys.sort_by_key(|(_, ts)| *ts);
    let drop_count = map.len().saturating_sub(max_entries);
    for (k, _) in keys.into_iter().take(drop_count) {
        map.remove(&k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn persists_thread_provider_v2_conversation_and_response_state() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-state-{}", Uuid::new_v4()));

        let tp = ThreadProviderBindingStore::new(&tmp);
        tp.bind("thr-1", ProviderId::Claude).expect("bind tp");
        assert_eq!(
            ThreadProviderBindingStore::new(&tmp).get("thr-1"),
            Some(ProviderId::Claude)
        );

        let v2 = V2ConversationStore::new(&tmp);
        v2.upsert(V2ConversationRecord {
            conversation_id: "conv-v2".into(),
            thread_id: Some("thr-1".into()),
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            model: "gemini/auto".into(),
            last_response_id: Some("resp_1".into()),
            turn_count: 1,
            updated_at_ms: 0,
        })
        .expect("upsert v2");
        v2.upsert(V2ConversationRecord {
            conversation_id: "conv-v2".into(),
            thread_id: None,
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            model: "gemini/auto".into(),
            last_response_id: Some("resp_2".into()),
            turn_count: 1,
            updated_at_ms: 0,
        })
        .expect("upsert v2 second");
        let got_v2 = V2ConversationStore::new(&tmp)
            .get("conv-v2")
            .expect("get v2");
        assert_eq!(got_v2.turn_count, 2);
        assert_eq!(got_v2.thread_id.as_deref(), Some("thr-1"));

        let rs = ResponsesStateStore::new(&tmp);
        rs.record(ResponseStateRecord {
            response_id: "resp_2".into(),
            previous_response_id: Some("resp_1".into()),
            thread_id: Some("thr-1".into()),
            provider: ProviderId::Gemini,
            profile_id: "main".into(),
            model: "gemini/auto".into(),
            output_preview: "Xin chào".into(),
            created_at_ms: 0,
        })
        .expect("record rs");
        let got_rs = ResponsesStateStore::new(&tmp)
            .get("resp_2")
            .expect("get rs");
        assert_eq!(got_rs.previous_response_id.as_deref(), Some("resp_1"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
