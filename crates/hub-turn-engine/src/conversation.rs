//! Theo dõi trạng thái hội thoại theo `conversation_key` để tái sử dụng tab & Adaptive Re-Anchor (#223).

use crate::telemetry::unix_now_ms;
use hub_core::{atomic_write_private_file, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const CONVERSATIONS_STATE_FILE: &str = "conversations.json";
const MAX_CONVERSATION_ENTRIES: usize = 500;

/// Trạng thái một hội thoại đang hoạt động.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationTrackState {
    pub provider: ProviderId,
    pub profile_id: String,
    pub remote_conversation_id: Option<String>,
    pub turns_since_refresh: u32,
    pub tokens_since_refresh: usize,
    pub last_turn_had_protocol_warning: bool,
    pub updated_at_ms: u64,
}

/// Dữ liệu cập nhật một turn vào `ConversationRegistry`.
#[derive(Debug, Clone)]
pub struct RecordConversationTurn<'a> {
    pub key: &'a str,
    pub provider: ProviderId,
    pub profile_id: &'a str,
    pub remote_conversation_id: Option<String>,
    pub injected_refresh: bool,
    pub turn_tokens: usize,
    pub had_protocol_warning: bool,
}

/// Bộ nhớ lưu trạng thái hội thoại (có thể đồng bộ bền vững ra `conversations.json` quyền `0600`).
#[derive(Default)]
pub struct ConversationRegistry {
    path: Option<PathBuf>,
    entries: Mutex<HashMap<String, ConversationTrackState>>,
}

impl ConversationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_hub_home(hub_home: &Path) -> Self {
        let path = hub_home.join(CONVERSATIONS_STATE_FILE);
        let entries = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|s| {
                    serde_json::from_str::<HashMap<String, ConversationTrackState>>(&s).ok()
                })
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        Self {
            path: Some(path),
            entries: Mutex::new(entries),
        }
    }

    pub fn get(&self, key: &str) -> Option<ConversationTrackState> {
        self.entries.lock().ok()?.get(key).cloned()
    }

    pub fn record_turn(&self, input: RecordConversationTurn<'_>) {
        let snapshot = {
            let Ok(mut map) = self.entries.lock() else {
                return;
            };
            let now = unix_now_ms();
            let entry =
                map.entry(input.key.to_string())
                    .or_insert_with(|| ConversationTrackState {
                        provider: input.provider,
                        profile_id: input.profile_id.to_string(),
                        remote_conversation_id: None,
                        turns_since_refresh: 0,
                        tokens_since_refresh: 0,
                        last_turn_had_protocol_warning: false,
                        updated_at_ms: now,
                    });
            let switched_target =
                entry.provider != input.provider || entry.profile_id != input.profile_id;
            entry.provider = input.provider;
            entry.profile_id = input.profile_id.to_string();
            if switched_target {
                entry.remote_conversation_id = input.remote_conversation_id;
                entry.turns_since_refresh = 0;
                entry.tokens_since_refresh = 0;
            } else {
                if input.remote_conversation_id.is_some() {
                    entry.remote_conversation_id = input.remote_conversation_id;
                }
                if input.injected_refresh {
                    entry.turns_since_refresh = 0;
                    entry.tokens_since_refresh = 0;
                } else {
                    entry.turns_since_refresh = entry.turns_since_refresh.saturating_add(1);
                    entry.tokens_since_refresh =
                        entry.tokens_since_refresh.saturating_add(input.turn_tokens);
                }
            }
            entry.last_turn_had_protocol_warning = input.had_protocol_warning;
            entry.updated_at_ms = now;
            prune_lru(&mut map, MAX_CONVERSATION_ENTRIES);
            self.path.is_some().then(|| map.clone())
        };
        if let Some(snap) = snapshot {
            self.persist(&snap);
        }
    }

    pub fn clear_remote_conversation_id(&self, key: &str) {
        let snapshot = {
            let Ok(mut map) = self.entries.lock() else {
                return;
            };
            let Some(entry) = map.get_mut(key) else {
                return;
            };
            if entry.remote_conversation_id.is_none() {
                return;
            }
            entry.remote_conversation_id = None;
            entry.turns_since_refresh = 0;
            entry.tokens_since_refresh = 0;
            entry.updated_at_ms = unix_now_ms();
            self.path.is_some().then(|| map.clone())
        };
        if let Some(snap) = snapshot {
            self.persist(&snap);
        }
    }

    pub fn remove(&self, key: &str) {
        let snapshot = {
            let Ok(mut map) = self.entries.lock() else {
                return;
            };
            if map.remove(key).is_none() {
                return;
            }
            self.path.is_some().then(|| map.clone())
        };
        if let Some(snap) = snapshot {
            self.persist(&snap);
        }
    }

    fn persist(&self, snapshot: &HashMap<String, ConversationTrackState>) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec_pretty(snapshot) else {
            return;
        };
        let _ = atomic_write_private_file(path, &bytes);
    }
}

fn prune_lru(map: &mut HashMap<String, ConversationTrackState>, max_entries: usize) {
    if map.len() <= max_entries {
        return;
    }
    let mut keys: Vec<(String, u64)> = map
        .iter()
        .map(|(k, v)| (k.clone(), v.updated_at_ms))
        .collect();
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
    fn persists_conversations_across_restart_and_clears_remote_id() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-conv-{}", Uuid::new_v4()));
        let reg = ConversationRegistry::with_hub_home(&tmp);
        reg.record_turn(RecordConversationTurn {
            key: "assistant:thread-1",
            provider: ProviderId::Gemini,
            profile_id: "main",
            remote_conversation_id: Some("gem_abc123456".into()),
            injected_refresh: false,
            turn_tokens: 120,
            had_protocol_warning: false,
        });

        let reloaded = ConversationRegistry::with_hub_home(&tmp);
        let state = reloaded.get("assistant:thread-1").expect("reloaded");
        assert_eq!(state.provider, ProviderId::Gemini);
        assert_eq!(state.profile_id, "main");
        assert_eq!(
            state.remote_conversation_id.as_deref(),
            Some("gem_abc123456")
        );
        assert_eq!(state.turns_since_refresh, 1);

        reloaded.clear_remote_conversation_id("assistant:thread-1");
        let after_clear = ConversationRegistry::with_hub_home(&tmp)
            .get("assistant:thread-1")
            .expect("still present");
        assert_eq!(after_clear.remote_conversation_id, None);
        assert_eq!(after_clear.turns_since_refresh, 0);

        reloaded.remove("assistant:thread-1");
        assert!(ConversationRegistry::with_hub_home(&tmp)
            .get("assistant:thread-1")
            .is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn prunes_conversations_by_lru() {
        let mut map = HashMap::new();
        for i in 0..505 {
            map.insert(
                format!("k{i}"),
                ConversationTrackState {
                    provider: ProviderId::Gemini,
                    profile_id: "main".into(),
                    remote_conversation_id: Some(format!("cid_{i}")),
                    turns_since_refresh: 1,
                    tokens_since_refresh: 10,
                    last_turn_had_protocol_warning: false,
                    updated_at_ms: i as u64,
                },
            );
        }
        prune_lru(&mut map, MAX_CONVERSATION_ENTRIES);
        assert_eq!(map.len(), MAX_CONVERSATION_ENTRIES);
        assert!(!map.contains_key("k0"));
        assert!(map.contains_key("k504"));
    }
}
