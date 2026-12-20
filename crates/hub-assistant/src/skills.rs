//! Quản lý Skills (`SKILL.md`): quét thư mục, bật/tắt, thêm/bớt thư mục ngoài
//! và đồng bộ các skill đi kèm (`bundled skill sync`) vào `~/.codex-hub/skills/`.

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use hub_protocol::SkillCatalogEntry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

pub const SKILLS_CONFIG_FILE: &str = "skills-config.json";

const BUNDLED_SKILLS: &[(&str, &str)] = &[
    (
        "codex-hub-bridge",
        "---\nname: codex-hub-bridge\ndescription: Hướng dẫn điều phối Codex CLI qua cổng cục bộ codex-hub-rs.\n---\n\n# Codex Hub Bridge\n\nDùng `codex-hub doctor` để kiểm tra sức khỏe gateway và `codex-hub route status` để kiểm tra kết nối `~/.codex/config.toml`.\n",
    ),
    (
        "codex-hub-mcp",
        "---\nname: codex-hub-mcp\ndescription: Hướng dẫn kết nối các MCP server đi kèm (schedule, telegram, assistant-telegram).\n---\n\n# Codex Hub MCP\n\nChạy `codex-hub mcp schedule`, `codex-hub mcp telegram` hoặc `codex-hub mcp assistant-telegram` qua giao thức stdio JSON-RPC 2.0.\n",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsConfig {
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    #[serde(default)]
    pub disabled_skills: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: String,
    pub source: String,
    pub enabled: bool,
    pub bundled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshot {
    pub skills: Vec<SkillItem>,
    pub extra_dirs: Vec<String>,
    pub bundled_dir: String,
}

#[derive(Debug, Clone)]
pub struct SkillsManager {
    hub_home: PathBuf,
}

impl SkillsManager {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        Self {
            hub_home: hub_home.into(),
        }
    }

    pub fn bundled_dir(&self) -> PathBuf {
        self.hub_home.join("skills")
    }

    pub fn config_path(&self) -> PathBuf {
        self.hub_home.join(SKILLS_CONFIG_FILE)
    }

    pub fn load_config(&self) -> Result<SkillsConfig, HubError> {
        let p = self.config_path();
        if !p.is_file() {
            return Ok(SkillsConfig::default());
        }
        let raw = fs::read_to_string(&p)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("skills-config.json không hợp lệ: {e}")))
    }

    pub fn save_config(&self, cfg: &SkillsConfig) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(cfg)
            .map_err(|e| HubError::Internal(format!("Serialize skills-config lỗi: {e}")))?;
        atomic_write_private_file(&self.config_path(), &bytes)
    }

    /// Quét `SKILL.md` trong `~/.codex-hub/skills/`, `~/.codex/skills/` và các `extra_dirs`.
    pub fn scan_skills(&self) -> Result<SkillsSnapshot, HubError> {
        let cfg = self.load_config()?;
        let disabled: BTreeSet<String> = cfg.disabled_skills.iter().cloned().collect();
        let bundled_names: BTreeSet<&str> = BUNDLED_SKILLS.iter().map(|(n, _)| *n).collect();

        let mut roots: Vec<(PathBuf, String)> = vec![(self.bundled_dir(), "hub".to_string())];
        if let Some(home) = dirs::home_dir() {
            let codex_skills = home.join(".codex").join("skills");
            if codex_skills.is_dir() {
                roots.push((codex_skills, "codex".to_string()));
            }
        }
        for raw in &cfg.extra_dirs {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                roots.push((PathBuf::from(trimmed), "custom".to_string()));
            }
        }

        let mut skills = Vec::new();
        let mut seen_ids = BTreeSet::new();
        for (root, source) in roots {
            if !root.is_dir() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let skill_md = path.join("SKILL.md");
                if !skill_md.is_file() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                let content = fs::read_to_string(&skill_md).unwrap_or_default();
                let (parsed_name, parsed_desc) = parse_frontmatter(&content, &slug);
                let id = format!("{source}:{slug}");
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
                skills.push(SkillItem {
                    enabled: !disabled.contains(&id) && !disabled.contains(&parsed_name),
                    bundled: source == "hub" && bundled_names.contains(slug.as_str()),
                    id,
                    name: parsed_name,
                    description: parsed_desc,
                    path: skill_md.display().to_string(),
                    source: source.clone(),
                });
            }
        }

        skills.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(SkillsSnapshot {
            skills,
            extra_dirs: cfg.extra_dirs,
            bundled_dir: self.bundled_dir().display().to_string(),
        })
    }

    pub fn toggle_skill(&self, skill_id: &str, enabled: bool) -> Result<SkillsSnapshot, HubError> {
        let mut cfg = self.load_config()?;
        let id = skill_id.trim();
        cfg.disabled_skills.retain(|x| x != id);
        if !enabled && !id.is_empty() {
            cfg.disabled_skills.push(id.to_string());
        }
        self.save_config(&cfg)?;
        self.scan_skills()
    }

    pub fn add_dir(&self, dir: &str) -> Result<SkillsSnapshot, HubError> {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return Err(HubError::InvalidRequest("Đường dẫn thư mục trống.".into()));
        }
        let mut cfg = self.load_config()?;
        if !cfg.extra_dirs.iter().any(|d| d == trimmed) {
            cfg.extra_dirs.push(trimmed.to_string());
        }
        self.save_config(&cfg)?;
        self.scan_skills()
    }

    pub fn remove_dir(&self, dir: &str) -> Result<SkillsSnapshot, HubError> {
        let trimmed = dir.trim();
        let mut cfg = self.load_config()?;
        cfg.extra_dirs.retain(|d| d != trimmed);
        self.save_config(&cfg)?;
        self.scan_skills()
    }

    /// Đồng bộ các bundled skills vào `~/.codex-hub/skills/<name>/SKILL.md`.
    pub fn sync_bundled_skills(&self, overwrite: bool) -> Result<Vec<String>, HubError> {
        let root = self.bundled_dir();
        ensure_private_dir(&root)?;
        let mut written = Vec::new();
        for (name, body) in BUNDLED_SKILLS {
            let skill_dir = root.join(name);
            ensure_private_dir(&skill_dir)?;
            let target = skill_dir.join("SKILL.md");
            if overwrite || !target.is_file() {
                atomic_write_private_file(&target, body.as_bytes())?;
                written.push((*name).to_string());
            }
        }
        Ok(written)
    }

    /// Xuất danh sách skill đang bật dạng `SkillCatalogEntry` cho `WebPromptCompiler`.
    pub fn enabled_catalog_entries(&self) -> Vec<SkillCatalogEntry> {
        self.scan_skills()
            .map(|snap| {
                snap.skills
                    .into_iter()
                    .filter(|s| s.enabled)
                    .map(|s| SkillCatalogEntry {
                        name: s.name,
                        description: s.description,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn parse_frontmatter(raw: &str, fallback_name: &str) -> (String, String) {
    let mut name = fallback_name.to_string();
    let mut description = String::new();
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        if let Some((front, _)) = rest.split_once("\n---") {
            for line in front.lines() {
                let l = line.trim();
                if let Some(v) = l.strip_prefix("name:") {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        name = val.to_string();
                    }
                } else if let Some(v) = l.strip_prefix("description:") {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    description = val.to_string();
                }
            }
        }
    }
    (name, description)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn syncs_scans_toggles_and_manages_extra_skill_dirs() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-skills-{}", Uuid::new_v4()));
        let mgr = SkillsManager::new(&tmp);
        let synced = mgr.sync_bundled_skills(false).expect("sync");
        assert_eq!(synced.len(), 2);

        let snap = mgr.scan_skills().expect("scan");
        assert!(snap.skills.iter().any(|s| s.name == "codex-hub-bridge"));

        let toggled = mgr
            .toggle_skill("hub:codex-hub-bridge", false)
            .expect("toggle off");
        let bridge = toggled
            .skills
            .iter()
            .find(|s| s.id == "hub:codex-hub-bridge")
            .expect("find bridge");
        assert!(!bridge.enabled);

        let extra_dir = tmp.join("extra-skills");
        let custom_skill = extra_dir.join("demo-skill");
        fs::create_dir_all(&custom_skill).expect("mkdir");
        fs::write(
            custom_skill.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: Custom test skill\n---\nBody\n",
        )
        .expect("write");

        let added = mgr
            .add_dir(&extra_dir.display().to_string())
            .expect("add dir");
        assert!(added.skills.iter().any(|s| s.name == "demo-skill"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
