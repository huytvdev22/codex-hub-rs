//! Theo dõi trạng thái hội thoại theo `conversation_key` để tái sử dụng tab & Adaptive Re-Anchor (#223).

use crate::telemetry::unix_now_ms;
use hub_core::ProviderId;
use std::collections::HashMap;
use std::sync::Mutex;

/// Trạng thái một hội thoại đang hoạt động.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Bộ nhớ in-process giữ trạng thái hội thoại.
#[derive(Default)]
pub struct ConversationRegistry {
    entries: Mutex<HashMap<String, ConversationTrackState>>,
}

impl ConversationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Option<ConversationTrackState> {
        self.entries.lock().ok()?.get(key).cloned()
    }

    pub fn record_turn(&self, input: RecordConversationTurn<'_>) {
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        let now = unix_now_ms();
        let entry = map
            .entry(input.key.to_string())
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
    }

    pub fn remove(&self, key: &str) {
        if let Ok(mut map) = self.entries.lock() {
            map.remove(key);
        }
    }
}
