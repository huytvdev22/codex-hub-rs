//! Lưu bền vững trạng thái Telegram (`~/.codex-hub/telegram-state.json`, quyền `0600`):
//! `last_update_offset`, danh sách luồng (DM/Topic) và chế độ duyệt (`ask`/`auto`/`full`).

use hub_core::{atomic_write_private_file, HubError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TELEGRAM_STATE_FILE: &str = "telegram-state.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    #[default]
    Ask,
    Auto,
    Full,
}

impl ApprovalMode {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Full => "full",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Ask => "Ask for approval",
            Self::Auto => "Approve for me",
            Self::Full => "Full access",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "auto" => Some(Self::Auto),
            "full" => Some(Self::Full),
            _ => None,
        }
    }
}

pub fn build_approval_user_scope_key(user_id: i64) -> String {
    format!("tg_user:{user_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffortLevel {
    Low,
    Medium,
    High,
}

impl ReasoningEffortLevel {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

pub fn build_thread_key(chat_id: i64, topic_id: Option<i64>) -> String {
    match topic_id {
        Some(tid) => format!("{chat_id}:topic:{tid}"),
        None => format!("{chat_id}:dm"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramThreadRecord {
    pub thread_key: String,
    pub chat_id: i64,
    pub topic_id: Option<i64>,
    pub title: String,
    pub model_override: Option<String>,
    pub reasoning_effort: Option<ReasoningEffortLevel>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub epoch: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTelegramState {
    #[serde(default)]
    last_update_offset: i64,
    #[serde(default)]
    threads: BTreeMap<String, TelegramThreadRecord>,
    #[serde(default)]
    approval_modes: BTreeMap<String, ApprovalMode>,
}

#[derive(Debug, Clone)]
pub struct TelegramStateStore {
    path: PathBuf,
    data: PersistedTelegramState,
}

impl TelegramStateStore {
    pub fn load_or_default(hub_home: &Path) -> Self {
        let path = hub_home.join(TELEGRAM_STATE_FILE);
        let data = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<PersistedTelegramState>(&raw).ok())
                .unwrap_or_default()
        } else {
            PersistedTelegramState::default()
        };
        Self { path, data }
    }

    fn save(&self) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(&self.data)
            .map_err(|e| HubError::Internal(format!("Serialize telegram-state.json lỗi: {e}")))?;
        atomic_write_private_file(&self.path, &bytes)
    }

    pub fn get_last_offset(&self) -> i64 {
        self.data.last_update_offset
    }

    pub fn set_last_offset(&mut self, offset: i64) {
        if offset > self.data.last_update_offset {
            self.data.last_update_offset = offset;
            let _ = self.save();
        }
    }

    pub fn get_or_create_thread(
        &mut self,
        chat_id: i64,
        topic_id: Option<i64>,
        title: Option<&str>,
    ) -> TelegramThreadRecord {
        let key = build_thread_key(chat_id, topic_id);
        let now = unix_now_ms();
        let clean_title = title.map(str::trim).filter(|s| !s.is_empty());

        if let Some(existing) = self.data.threads.get_mut(&key) {
            let mut changed = false;
            if let Some(t) = clean_title {
                if existing.title != t {
                    existing.title = t.to_string();
                    existing.updated_at_ms = now;
                    changed = true;
                }
            }
            let out = existing.clone();
            if changed {
                let _ = self.save();
            }
            return out;
        }

        let fallback_title = match topic_id {
            Some(tid) => format!("Topic #{tid}"),
            None => "Trợ lý cá nhân".to_string(),
        };
        let rec = TelegramThreadRecord {
            thread_key: key.clone(),
            chat_id,
            topic_id,
            title: clean_title.map(str::to_string).unwrap_or(fallback_title),
            model_override: None,
            reasoning_effort: None,
            agent_id: None,
            epoch: 0,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.data.threads.insert(key, rec.clone());
        let _ = self.save();
        rec
    }

    pub fn set_model_override(
        &mut self,
        thread_key: &str,
        model: Option<&str>,
    ) -> Option<TelegramThreadRecord> {
        let rec = self.data.threads.get_mut(thread_key)?;
        rec.model_override = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        rec.updated_at_ms = unix_now_ms();
        let out = rec.clone();
        let _ = self.save();
        Some(out)
    }

    pub fn set_reasoning_effort(
        &mut self,
        thread_key: &str,
        effort: Option<ReasoningEffortLevel>,
    ) -> Option<TelegramThreadRecord> {
        let rec = self.data.threads.get_mut(thread_key)?;
        rec.reasoning_effort = effort;
        rec.updated_at_ms = unix_now_ms();
        let out = rec.clone();
        let _ = self.save();
        Some(out)
    }

    pub fn set_agent_id(
        &mut self,
        thread_key: &str,
        agent_id: Option<&str>,
    ) -> Option<TelegramThreadRecord> {
        let rec = self.data.threads.get_mut(thread_key)?;
        rec.agent_id = agent_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        rec.updated_at_ms = unix_now_ms();
        let out = rec.clone();
        let _ = self.save();
        Some(out)
    }

    pub fn reset_session(&mut self, thread_key: &str) -> Option<TelegramThreadRecord> {
        let rec = self.data.threads.get_mut(thread_key)?;
        rec.epoch = rec.epoch.saturating_add(1);
        rec.updated_at_ms = unix_now_ms();
        let out = rec.clone();
        let _ = self.save();
        Some(out)
    }

    pub fn get_thread(&self, thread_key: &str) -> Option<TelegramThreadRecord> {
        self.data.threads.get(thread_key).cloned()
    }

    pub fn list_threads(&self) -> Vec<TelegramThreadRecord> {
        let mut items: Vec<TelegramThreadRecord> = self.data.threads.values().cloned().collect();
        items.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        items
    }

    pub fn get_approval_mode(&self, scope_key: &str) -> ApprovalMode {
        self.data
            .approval_modes
            .get(scope_key)
            .copied()
            .unwrap_or(ApprovalMode::Ask)
    }

    pub fn set_approval_mode(&mut self, scope_key: &str, mode: ApprovalMode) -> ApprovalMode {
        self.data.approval_modes.insert(scope_key.to_string(), mode);
        let _ = self.save();
        mode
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
    fn persists_offset_threads_and_approval_mode() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tg-state-{}", Uuid::new_v4()));
        {
            let mut store = TelegramStateStore::load_or_default(&tmp);
            store.set_last_offset(42);
            let th = store.get_or_create_thread(100, Some(7), Some("Dev Topic"));
            assert_eq!(th.thread_key, "100:topic:7");
            store.set_model_override(&th.thread_key, Some("gemini/helium"));
            store.set_reasoning_effort(&th.thread_key, Some(ReasoningEffortLevel::High));
            let reset = store.reset_session(&th.thread_key).expect("reset");
            assert_eq!(reset.epoch, 1);
            store.set_approval_mode(&build_approval_user_scope_key(99), ApprovalMode::Auto);
        }

        let reloaded = TelegramStateStore::load_or_default(&tmp);
        assert_eq!(reloaded.get_last_offset(), 42);
        let threads = reloaded.list_threads();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].model_override.as_deref(), Some("gemini/helium"));
        assert_eq!(
            threads[0].reasoning_effort,
            Some(ReasoningEffortLevel::High)
        );
        assert_eq!(threads[0].epoch, 1);
        assert_eq!(
            reloaded.get_approval_mode(&build_approval_user_scope_key(99)),
            ApprovalMode::Auto
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
