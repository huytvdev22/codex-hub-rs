//! Quản lý Skills (`SKILL.md`): quét đệ quy 3 tầng, gợi ý thư mục chuẩn trên máy,
//! bật/tắt, thêm/bớt thư mục ngoài, đồng bộ bundled skill, preview prompt và mở thư mục an toàn.

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use hub_protocol::SkillCatalogEntry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const SKILLS_CONFIG_FILE: &str = "skills-config.json";
const MAX_SCAN_DEPTH: usize = 3;
const MAX_SKILLS_PER_DIR: usize = 200;
const MAX_SKILLS_IN_PREVIEW: usize = 25;

const SUGGESTED_SKILL_PATHS: &[&str] = &[
    "~/.codex/skills",
    "~/.agents/skills",
    "~/.claude/skills",
    "~/.gemini/config/skills",
];

const IGNORED_DIR_NAMES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".idea",
    ".vscode",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "node_modules",
    "dist",
    "build",
    "target",
    "vendor",
    "__pycache__",
];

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
pub struct SuggestedSkillDir {
    pub path: String,
    pub expanded_path: String,
    pub skill_count: usize,
    pub already_added: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshot {
    pub skills: Vec<SkillItem>,
    pub extra_dirs: Vec<String>,
    pub bundled_dir: String,
    #[serde(default)]
    pub suggested_dirs: Vec<SuggestedSkillDir>,
}

#[derive(Debug, Clone)]
pub struct SkillsManager {
    hub_home: PathBuf,
}

/// Mở rộng tiền tố `~/` sang thư mục HOME của người dùng.
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home) = dirs::home_dir() {
        if trimmed == "~" {
            return home;
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn normalize_path_key(p: &Path) -> String {
    let canonical = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = canonical
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        s.to_ascii_lowercase()
    } else {
        s
    }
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

    /// Quét đệ quy `SKILL.md` (tối đa 3 tầng) trong `~/.codex-hub/skills/`, `~/.codex/skills/` và các `extra_dirs`.
    pub fn scan_skills(&self) -> Result<SkillsSnapshot, HubError> {
        let cfg = self.load_config()?;
        let disabled: BTreeSet<String> = cfg.disabled_skills.iter().cloned().collect();
        let bundled_names: BTreeSet<&str> = BUNDLED_SKILLS.iter().map(|(n, _)| *n).collect();

        let mut roots: Vec<(PathBuf, String)> = vec![(self.bundled_dir(), "hub".to_string())];
        let mut active_root_keys = BTreeSet::new();
        active_root_keys.insert(normalize_path_key(&self.bundled_dir()));

        if let Some(home) = dirs::home_dir() {
            let codex_skills = home.join(".codex").join("skills");
            if codex_skills.is_dir() {
                active_root_keys.insert(normalize_path_key(&codex_skills));
                roots.push((codex_skills, "codex".to_string()));
            }
        }
        for raw in &cfg.extra_dirs {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let expanded = expand_tilde_path(trimmed);
                active_root_keys.insert(normalize_path_key(&expanded));
                roots.push((expanded, "custom".to_string()));
            }
        }

        let mut skills = Vec::new();
        let mut seen_ids = BTreeSet::new();
        let mut seen_paths = BTreeSet::new();
        for (root, source) in roots {
            if !root.is_dir() {
                continue;
            }
            let mut found = Vec::new();
            collect_skill_files(&root, 0, MAX_SCAN_DEPTH, MAX_SKILLS_PER_DIR, &mut found);
            for skill_md in found {
                let path_key = normalize_path_key(&skill_md);
                if !seen_paths.insert(path_key) {
                    continue;
                }
                let slug = skill_md
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "skill".to_string());
                let content = fs::read_to_string(&skill_md).unwrap_or_default();
                let (parsed_name, parsed_desc) = parse_frontmatter(&content, &slug);
                let mut id = format!("{source}:{slug}");
                if !seen_ids.insert(id.clone()) {
                    id = format!("{source}:{parsed_name}:{slug}");
                    if !seen_ids.insert(id.clone()) {
                        continue;
                    }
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

        let mut suggested_dirs = Vec::new();
        for raw_sug in SUGGESTED_SKILL_PATHS {
            let expanded = expand_tilde_path(raw_sug);
            if !expanded.is_dir() {
                continue;
            }
            let mut found = Vec::new();
            collect_skill_files(&expanded, 0, MAX_SCAN_DEPTH, MAX_SKILLS_PER_DIR, &mut found);
            let key = normalize_path_key(&expanded);
            suggested_dirs.push(SuggestedSkillDir {
                path: (*raw_sug).to_string(),
                expanded_path: expanded.display().to_string(),
                skill_count: found.len(),
                already_added: active_root_keys.contains(&key),
            });
        }

        Ok(SkillsSnapshot {
            skills,
            extra_dirs: cfg.extra_dirs,
            bundled_dir: self.bundled_dir().display().to_string(),
            suggested_dirs,
        })
    }

    /// Dựng đoạn preview giống phần `[KỸ NĂNG KHẢ DỤNG]` được bơm vào prompt Turn 1.
    pub fn build_prompt_preview(&self, snap: &SkillsSnapshot) -> String {
        let active: Vec<&SkillItem> = snap
            .skills
            .iter()
            .filter(|s| s.enabled && !s.name.trim().is_empty())
            .collect();
        if active.is_empty() {
            return "(Chưa có kỹ năng nào đang bật — prompt Turn 1 sẽ không chèn danh mục skills.)"
                .to_string();
        }
        let mut lines = vec![
            "[KỸ NĂNG KHẢ DỤNG — người dùng có thể gắn qua /skills hoặc gõ $tên-skill]".to_string(),
        ];
        let overflow = active.len().saturating_sub(MAX_SKILLS_IN_PREVIEW);
        for sk in active.into_iter().take(MAX_SKILLS_IN_PREVIEW) {
            let desc = sk.description.lines().next().unwrap_or("").trim();
            let short_desc: String = desc.chars().take(140).collect();
            if short_desc.is_empty() {
                lines.push(format!("- `{}`", sk.name.trim()));
            } else {
                lines.push(format!("- `{}` — {short_desc}", sk.name.trim()));
            }
        }
        if overflow > 0 {
            lines.push(format!(
                "- ... và +{overflow} kỹ năng khác (dùng /skills để xem toàn bộ)."
            ));
        }
        lines.join("\n")
    }

    /// Xác thực đường dẫn thư mục skill nằm trong danh sách cho phép trước khi mở bằng OS.
    pub fn resolve_allowed_open_dir(&self, raw_path: &str) -> Result<PathBuf, HubError> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return Err(HubError::InvalidRequest("Đường dẫn thư mục trống.".into()));
        }
        let target = expand_tilde_path(trimmed);
        let target_key = normalize_path_key(&target);
        let snap = self.scan_skills()?;

        let mut allowed_keys = BTreeSet::new();
        allowed_keys.insert(normalize_path_key(&self.bundled_dir()));
        if let Some(home) = dirs::home_dir() {
            allowed_keys.insert(normalize_path_key(&home.join(".codex").join("skills")));
        }
        for d in &snap.extra_dirs {
            allowed_keys.insert(normalize_path_key(&expand_tilde_path(d)));
        }
        for s in &snap.suggested_dirs {
            allowed_keys.insert(normalize_path_key(Path::new(&s.expanded_path)));
        }
        for sk in &snap.skills {
            if let Some(parent) = Path::new(&sk.path).parent() {
                allowed_keys.insert(normalize_path_key(parent));
            }
        }

        if !allowed_keys.contains(&target_key) {
            return Err(HubError::InvalidRequest(
                "Đường dẫn nằm ngoài danh sách thư mục skills được phép mở.".into(),
            ));
        }
        if !target.exists() {
            return Err(HubError::InvalidRequest(format!(
                "Thư mục không tồn tại: {}",
                target.display()
            )));
        }
        Ok(target)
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
        let target_key = normalize_path_key(&expand_tilde_path(trimmed));
        let mut cfg = self.load_config()?;
        if !cfg
            .extra_dirs
            .iter()
            .any(|d| normalize_path_key(&expand_tilde_path(d)) == target_key)
        {
            cfg.extra_dirs.push(trimmed.to_string());
        }
        self.save_config(&cfg)?;
        self.scan_skills()
    }

    pub fn remove_dir(&self, dir: &str) -> Result<SkillsSnapshot, HubError> {
        let trimmed = dir.trim();
        let target_key = normalize_path_key(&expand_tilde_path(trimmed));
        let mut cfg = self.load_config()?;
        cfg.extra_dirs
            .retain(|d| d != trimmed && normalize_path_key(&expand_tilde_path(d)) != target_key);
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

    /// Xuất danh sách skill cách ly riêng cho Assistant (chỉ nguồn `hub`, bỏ `codex` và `custom`).
    pub fn enabled_assistant_catalog_entries(&self) -> Vec<SkillCatalogEntry> {
        self.scan_skills()
            .map(|snap| {
                snap.skills
                    .into_iter()
                    .filter(|s| s.enabled && s.source == "hub")
                    .map(|s| SkillCatalogEntry {
                        name: s.name,
                        description: s.description,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn collect_skill_files(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_count: usize,
    out: &mut Vec<PathBuf>,
) {
    if out.len() >= max_count {
        return;
    }
    let skill_md = dir.join("SKILL.md");
    if skill_md.is_file() {
        out.push(skill_md);
        if out.len() >= max_count {
            return;
        }
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if IGNORED_DIR_NAMES.contains(&name.as_str()) {
            continue;
        }
        subdirs.push(path);
    }
    subdirs.sort();
    for sub in subdirs {
        collect_skill_files(&sub, depth + 1, max_depth, max_count, out);
        if out.len() >= max_count {
            break;
        }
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
    fn syncs_scans_nested_toggles_previews_and_guards_open_dir() {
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

        // Thư mục con lồng 2 tầng.
        let extra_dir = tmp.join("extra-skills");
        let nested_skill = extra_dir.join("group").join("demo-skill");
        fs::create_dir_all(&nested_skill).expect("mkdir");
        fs::write(
            nested_skill.join("SKILL.md"),
            "---\nname: demo-skill\ndescription: Custom nested skill\n---\nBody\n",
        )
        .expect("write");

        let added = mgr
            .add_dir(&extra_dir.display().to_string())
            .expect("add dir");
        assert!(added.skills.iter().any(|s| s.name == "demo-skill"));

        let preview = mgr.build_prompt_preview(&added);
        assert!(preview.contains("`demo-skill`"));
        assert!(!preview.contains("`codex-hub-bridge`"));

        // Whitelist mở thư mục.
        assert!(mgr
            .resolve_allowed_open_dir(&nested_skill.display().to_string())
            .is_ok());
        assert!(mgr.resolve_allowed_open_dir("/etc").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
