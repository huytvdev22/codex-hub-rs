//! Cấu hình cá nhân hóa và gợi ý bộ nhớ (`Personalization & Memory Hint`),
//! lưu atomic quyền `0600` tại `~/.codex-hub/personalization.json`.

use hub_core::{atomic_write_private_file, HubError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const PERSONALIZATION_FILE: &str = "personalization.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalizationConfig {
    #[serde(default)]
    pub user_name: String,
    #[serde(default = "default_lang")]
    pub preferred_language: String,
    #[serde(default = "default_tone")]
    pub tone: String,
    #[serde(default)]
    pub custom_instructions: String,
    #[serde(default)]
    pub memory_hint: String,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
}

fn default_lang() -> String {
    "vi".to_string()
}

fn default_tone() -> String {
    "concise".to_string()
}

fn default_true() -> bool {
    true
}

impl Default for PersonalizationConfig {
    fn default() -> Self {
        Self {
            user_name: String::new(),
            preferred_language: default_lang(),
            tone: default_tone(),
            custom_instructions: String::new(),
            memory_hint: String::new(),
            memory_enabled: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PersonalizationStore {
    path: PathBuf,
}

impl PersonalizationStore {
    pub fn new(hub_home: &Path) -> Self {
        Self {
            path: hub_home.join(PERSONALIZATION_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<PersonalizationConfig, HubError> {
        if !self.path.is_file() {
            return Ok(PersonalizationConfig::default());
        }
        let raw = fs::read_to_string(&self.path)?;
        serde_json::from_str(&raw).map_err(|e| {
            HubError::InvalidRequest(format!("personalization.json không hợp lệ: {e}"))
        })
    }

    pub fn save(&self, cfg: &PersonalizationConfig) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(cfg)
            .map_err(|e| HubError::Internal(format!("Serialize personalization lỗi: {e}")))?;
        atomic_write_private_file(&self.path, &bytes)
    }

    /// Ghép ngữ cảnh cá nhân hóa ngắn gọn để nối vào instruction của Assistant khi user đã lưu cấu hình.
    pub fn build_prompt_prefix(&self) -> Option<String> {
        if !self.path.is_file() {
            return None;
        }
        let cfg = self.load().ok()?;
        let mut lines = Vec::new();
        if !cfg.user_name.trim().is_empty() {
            lines.push(format!("Người dùng: {}.", cfg.user_name.trim()));
        }
        if !cfg.preferred_language.trim().is_empty() {
            lines.push(format!(
                "Ngôn ngữ ưu tiên: {}.",
                cfg.preferred_language.trim()
            ));
        }
        if !cfg.tone.trim().is_empty() {
            lines.push(format!("Phong cách phản hồi: {}.", cfg.tone.trim()));
        }
        if !cfg.custom_instructions.trim().is_empty() {
            lines.push(cfg.custom_instructions.trim().to_string());
        }
        if cfg.memory_enabled && !cfg.memory_hint.trim().is_empty() {
            lines.push(format!("Ngữ cảnh ghi nhớ: {}", cfg.memory_hint.trim()));
        }
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn saves_loads_and_builds_personalization_prefix() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-pers-{}", Uuid::new_v4()));
        let store = PersonalizationStore::new(&tmp);
        let cfg = PersonalizationConfig {
            user_name: "Huy".into(),
            preferred_language: "vi".into(),
            tone: "direct".into(),
            custom_instructions: "Luôn phản biện thẳng thắn.".into(),
            memory_hint: "Dùng Mac M1 16GB, không có Python.".into(),
            memory_enabled: true,
        };
        store.save(&cfg).expect("save");
        assert_eq!(store.load().expect("load"), cfg);
        let prefix = store.build_prompt_prefix().expect("prefix");
        assert!(prefix.contains("Huy"));
        assert!(prefix.contains("Mac M1 16GB"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
