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

const BUILTIN_VERSION_FILE: &str = ".builtin-version";

include!(concat!(env!("OUT_DIR"), "/builtin_skills_gen.rs"));

const IGNORED_DIR_NAMES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".idea",
    ".vscode",
    ".next",
    ".nuxt",
    ".venv",
    ".archive",
    "venv",
    "node_modules",
    "dist",
    "build",
    "target",
    "vendor",
    "__pycache__",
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

    pub fn builtin_skills_dir(&self) -> PathBuf {
        self.hub_home.join("builtin-skills")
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

    /// Quét đệ quy `SKILL.md` (tối đa 3 tầng) từ nguồn chân lý thống nhất (`hub-turn-engine::prompt_context`).
    /// Thứ tự ưu tiên: `~/CodexAssistant/skills/` > `~/.codex-hub/skills/` > `extra_dirs` > `~/.codex/skills/` (bỏ `.system/`).
    pub fn scan_skills(&self) -> Result<SkillsSnapshot, HubError> {
        self.scan_skills_with_project(None)
    }

    /// Quét skills kèm skill tạm thời của dự án đang mở (KHÔNG ghi vào `skills-config.json`).
    pub fn scan_skills_with_project(
        &self,
        project_root: Option<&Path>,
    ) -> Result<SkillsSnapshot, HubError> {
        let cfg = self.load_config()?;
        let home = dirs::home_dir();

        let mut active_root_keys = BTreeSet::new();
        if let Some(ws_dir) =
            hub_turn_engine::prompt_context::resolve_assistant_workspace_skills_dir(home.as_deref())
        {
            active_root_keys.insert(normalize_path_key(&ws_dir));
        }
        active_root_keys.insert(normalize_path_key(&self.bundled_dir()));
        active_root_keys.insert(normalize_path_key(&self.builtin_skills_dir()));
        if let Some(ref h) = home {
            let codex_skills = h.join(".codex").join("skills");
            if codex_skills.is_dir() {
                active_root_keys.insert(normalize_path_key(&codex_skills));
            }
        }
        for raw in &cfg.extra_dirs {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let expanded = expand_tilde_path(trimmed);
                active_root_keys.insert(normalize_path_key(&expanded));
            }
        }

        let skills: Vec<SkillItem> =
            hub_turn_engine::prompt_context::scan_unified_skills_with_project(
                &self.hub_home,
                project_root,
                false,
            )
            .into_iter()
            .map(|s| SkillItem {
                bundled: s.source == "builtin",
                id: s.id,
                name: s.name,
                description: s.description,
                path: s.path.display().to_string(),
                source: s.source,
                enabled: s.enabled,
            })
            .collect();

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
        allowed_keys.insert(normalize_path_key(&self.builtin_skills_dir()));
        if let Some(home) = dirs::home_dir() {
            if let Some(ws_dir) =
                hub_turn_engine::prompt_context::resolve_assistant_workspace_skills_dir(Some(&home))
            {
                allowed_keys.insert(normalize_path_key(&ws_dir));
            }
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

    /// Tự động giải nén bộ built-in skills nhúng trong binary ra `~/.codex-hub/builtin-skills/`
    /// theo marker `<version>:<fnv1a64>` (đồng bộ cả khi đổi nội dung skill mà chưa bump version,
    /// chạy đồng nhất trên Windows/macOS/Linux, không chạm `~/.codex-hub/skills/`).
    pub fn sync_builtin_skills(&self, force: bool) -> Result<Vec<String>, HubError> {
        let root = self.builtin_skills_dir();
        ensure_private_dir(&root)?;
        let app_ver = env!("CARGO_PKG_VERSION");
        let mut hash: u64 = 0xcbf29ce484222325;
        for (rel, bytes) in EMBEDDED_BUILTIN_SKILLS {
            for b in rel.as_bytes() {
                hash ^= u64::from(*b);
                hash = hash.wrapping_mul(0x100000001b3);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x100000001b3);
            for b in *bytes {
                hash ^= u64::from(*b);
                hash = hash.wrapping_mul(0x100000001b3);
            }
            hash ^= 0xfe;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let expected_marker = format!("{app_ver}:{hash:016x}");
        let version_path = root.join(BUILTIN_VERSION_FILE);
        let version_matches = fs::read_to_string(&version_path)
            .ok()
            .is_some_and(|v| v.trim() == expected_marker);
        let all_files_exist = EMBEDDED_BUILTIN_SKILLS.iter().all(|(rel, _)| {
            let mut p = root.clone();
            for part in rel.split('/') {
                if !part.is_empty() {
                    p.push(part);
                }
            }
            p.is_file()
        });
        if !force && version_matches && all_files_exist {
            return Ok(Vec::new());
        }

        let mut written = Vec::new();
        for (rel, bytes) in EMBEDDED_BUILTIN_SKILLS {
            let mut target = root.clone();
            for part in rel.split('/') {
                if !part.is_empty() {
                    target.push(part);
                }
            }
            if let Some(parent) = target.parent() {
                ensure_private_dir(parent)?;
            }
            atomic_write_private_file(&target, bytes)?;
            written.push((*rel).to_string());
        }

        // Dọn các thư mục skill cũ không còn trong bản nhúng hiện tại (chỉ bên trong builtin-skills/).
        let valid_slugs: BTreeSet<&str> = EMBEDDED_BUILTIN_SKILL_SLUGS.iter().copied().collect();
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if !valid_slugs.contains(name.as_str()) {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        }

        atomic_write_private_file(&version_path, expected_marker.as_bytes())?;
        Ok(written)
    }

    /// Alias giữ tương thích cho API `/admin/skills/sync-bundled` và CLI.
    pub fn sync_bundled_skills(&self, overwrite: bool) -> Result<Vec<String>, HubError> {
        self.sync_builtin_skills(overwrite)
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

    /// Xuất danh sách skill đang bật cho Assistant (đồng bộ 100% với `scan_skills()`).
    pub fn enabled_assistant_catalog_entries(&self) -> Vec<SkillCatalogEntry> {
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

    /// Tạo mới skill do Assistant tự đúc kết — CHỈ cho phép ghi vào `~/.codex-hub/skills/<name>/SKILL.md`.
    pub fn create_skill(
        &self,
        raw_name: &str,
        raw_description: &str,
        raw_body: &str,
    ) -> Result<SkillItem, String> {
        let name = validate_managed_skill_name(raw_name)?;
        let desc = raw_description
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if desc.is_empty() {
            return Err("Thiếu `description` ngắn gọn cho skill mới.".to_string());
        }
        if desc.chars().count() > 120 {
            return Err("`description` của skill tối đa 120 ký tự.".to_string());
        }
        let body = raw_body.trim();
        if body.is_empty() {
            return Err("Thiếu nội dung `content` hướng dẫn cho skill mới.".to_string());
        }
        validate_skill_body(body)?;

        let root = self.bundled_dir();
        ensure_private_dir(&root).map_err(|e| e.to_string())?;
        let skill_dir = root.join(&name);
        let skill_md = skill_dir.join("SKILL.md");
        if skill_md.exists() {
            return Err(format!(
                "Skill `{name}` đã tồn tại trong ~/.codex-hub/skills/. Hãy dùng action=`patch` để cập nhật."
            ));
        }
        ensure_private_dir(&skill_dir).map_err(|e| e.to_string())?;
        let safe_desc = desc.replace('"', "'");
        let full_md = format!("---\nname: {name}\ndescription: \"{safe_desc}\"\n---\n\n{body}\n");
        atomic_write_private_file(&skill_md, full_md.as_bytes()).map_err(|e| e.to_string())?;

        Ok(SkillItem {
            id: format!("hub:{name}"),
            name,
            description: desc,
            path: skill_md.display().to_string(),
            source: "hub".to_string(),
            enabled: true,
            bundled: false,
        })
    }

    /// Cập nhật một đoạn trong `SKILL.md` — CHỈ cho phép sửa skill thuộc `~/.codex-hub/skills/`.
    pub fn patch_skill(
        &self,
        raw_name: &str,
        old_text: &str,
        new_text: &str,
    ) -> Result<SkillItem, String> {
        let name = validate_managed_skill_name(raw_name)?;
        let target = self.bundled_dir().join(&name).join("SKILL.md");
        if !target.is_file() {
            return Err(format!(
                "Chỉ được sửa skill thuộc ~/.codex-hub/skills/. Không tìm thấy `{name}` trong thư mục hub."
            ));
        }
        let needle = old_text.trim();
        if needle.is_empty() {
            return Err("Thiếu `old_text` cần thay thế trong SKILL.md.".to_string());
        }
        validate_skill_body(new_text)?;
        let existing = fs::read_to_string(&target)
            .map_err(|e| format!("Không đọc được SKILL.md của `{name}`: {e}"))?;
        let count = existing.matches(needle).count();
        if count == 0 {
            return Err(format!(
                "Không tìm thấy đoạn `old_text` trong skill `{name}`."
            ));
        }
        if count > 1 {
            return Err(format!(
                "Đoạn `old_text` xuất hiện {count} lần trong skill `{name}`. Hãy truyền ngữ cảnh dài hơn."
            ));
        }
        let updated = existing.replacen(needle, new_text, 1);
        atomic_write_private_file(&target, updated.as_bytes()).map_err(|e| e.to_string())?;
        let (parsed_name, parsed_desc) = parse_frontmatter_inline(&updated, &name);
        Ok(SkillItem {
            id: format!("hub:{name}"),
            name: parsed_name,
            description: parsed_desc,
            path: target.display().to_string(),
            source: "hub".to_string(),
            enabled: true,
            bundled: false,
        })
    }

    /// Lưu trữ skill (chuyển sang `~/.codex-hub/skills/.archive/<name>-<ts>/`) — không xóa vĩnh viễn.
    pub fn delete_skill(&self, raw_name: &str) -> Result<String, String> {
        let name = validate_managed_skill_name(raw_name)?;
        if EMBEDDED_BUILTIN_SKILL_SLUGS.contains(&name.as_str()) {
            return Err(format!(
                "Không thể xóa system skill `{name}`. Bạn có thể tắt nó trong Ecosystem → Skills hoặc ghi đè bằng skill cùng tên."
            ));
        }
        let skill_dir = self.bundled_dir().join(&name);
        if !skill_dir.is_dir() {
            return Err(format!(
                "Chỉ được xóa skill thuộc ~/.codex-hub/skills/. Không tìm thấy `{name}`."
            ));
        }
        let archive_root = self.bundled_dir().join(".archive");
        ensure_private_dir(&archive_root).map_err(|e| e.to_string())?;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let dest = archive_root.join(format!("{name}-{ts}"));
        fs::rename(&skill_dir, &dest)
            .map_err(|e| format!("Không lưu trữ được skill `{name}`: {e}"))?;
        Ok(format!(
            "Đã lưu trữ skill `{name}` tại {} (có thể khôi phục khi cần).",
            dest.display()
        ))
    }
}

fn validate_managed_skill_name(raw: &str) -> Result<String, String> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() || name.len() > 64 {
        return Err("Tên skill phải dài từ 1..64 ký tự.".to_string());
    }
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("Tên skill không được chứa `/`, `\\` hoặc `..`.".to_string());
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("Tên skill rỗng.".to_string());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("Tên skill phải bắt đầu bằng chữ cái hoặc chữ số ASCII.".to_string());
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err("Tên skill chỉ chấp nhận chữ thường a-z, số 0-9, `.`, `_`, `-`.".to_string());
    }
    Ok(name)
}

fn parse_frontmatter_inline(raw: &str, fallback_name: &str) -> (String, String) {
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
                    description = v.trim().trim_matches('"').trim_matches('\'').to_string();
                }
            }
        }
    }
    (name, description)
}

fn validate_skill_body(body: &str) -> Result<(), String> {
    if body.chars().count() > 24_000 {
        return Err("Nội dung skill quá dài (tối đa 24.000 ký tự).".to_string());
    }
    let lower = body.replace('\\', "/").to_ascii_lowercase();
    let blocked = [
        ".ssh/id_rsa",
        ".ssh/id_ed25519",
        ".codex-hub/telegram.json",
        ".codex/auth.json",
        ".codex/config.toml",
        "rm -rf /",
        "rm -rf ~",
        "mkfs.",
        "curl ",
        "-----begin ",
    ];
    for pat in blocked {
        if lower.contains(pat) {
            if pat == "curl " && !(lower.contains("| sh") || lower.contains("| bash")) {
                continue;
            }
            return Err(format!(
                "Từ chối lưu skill: phát hiện mẫu không an toàn (`{pat}`)."
            ));
        }
    }
    Ok(())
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
        if IGNORED_DIR_NAMES.contains(&name.as_str()) || name.eq_ignore_ascii_case(".system") {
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

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn syncs_scans_nested_toggles_previews_and_guards_open_dir() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-skills-{}", Uuid::new_v4()));
        let mgr = SkillsManager::new(&tmp);
        let synced = mgr.sync_builtin_skills(false).expect("sync");
        assert_eq!(synced.len(), EMBEDDED_BUILTIN_SKILLS.len());
        // Chạy lần 2 idempotent theo .builtin-version -> không ghi lại file nào.
        let resynced = mgr.sync_builtin_skills(false).expect("resync");
        assert!(resynced.is_empty());

        let snap = mgr.scan_skills().expect("scan");
        assert!(snap
            .skills
            .iter()
            .any(|s| s.name == "skill-creator" && s.source == "builtin" && s.bundled));
        assert!(snap
            .skills
            .iter()
            .any(|s| s.name == "creative-media-studio" && s.source == "builtin" && s.bundled));
        assert!(snap
            .skills
            .iter()
            .any(|s| s.name == "codex-hub-guide" && s.source == "builtin" && s.bundled));

        let toggled = mgr
            .toggle_skill("builtin:codex-hub-guide", false)
            .expect("toggle off");
        let guide = toggled
            .skills
            .iter()
            .find(|s| s.id == "builtin:codex-hub-guide")
            .expect("find guide");
        assert!(!guide.enabled);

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
        assert!(!preview.contains("`codex-hub-guide`"));

        // Whitelist mở thư mục.
        assert!(mgr
            .resolve_allowed_open_dir(&nested_skill.display().to_string())
            .is_ok());
        assert!(mgr
            .resolve_allowed_open_dir(&mgr.builtin_skills_dir().display().to_string())
            .is_ok());
        assert!(mgr.resolve_allowed_open_dir("/etc").is_err());

        // User skill trong ~/.codex-hub/skills/ không bị sync_builtin_skills đụng vào.
        let created = mgr
            .create_skill(
                "daily-digest",
                "Tóm tắt tin tức sáng",
                "# Daily Digest\nBước 1",
            )
            .expect("create skill");
        assert_eq!(created.source, "hub");
        let _ = mgr.sync_builtin_skills(true).expect("force sync");
        assert!(mgr
            .bundled_dir()
            .join("daily-digest")
            .join("SKILL.md")
            .is_file());

        let patched = mgr
            .patch_skill("daily-digest", "Bước 1", "Bước 1: Đọc RSS")
            .expect("patch skill");
        assert!(fs::read_to_string(&patched.path)
            .expect("read")
            .contains("Đọc RSS"));
        assert!(mgr.create_skill("../escape", "bad", "body").is_err());
        assert!(mgr.delete_skill("codex-hub-guide").is_err());
        mgr.delete_skill("daily-digest").expect("archive skill");
        assert!(!mgr
            .scan_skills()
            .expect("rescan")
            .skills
            .iter()
            .any(|s| s.name == "daily-digest"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scan_skills_with_project_does_not_leak_to_global_config() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-skills-proj-{}", Uuid::new_v4()));
        let hub_home = tmp.join("hub");
        let project_root = tmp.join("sample-project");
        let proj_skill = project_root
            .join(".agents")
            .join("skills")
            .join("diag-demo");
        fs::create_dir_all(&hub_home).expect("mkdir hub");
        fs::create_dir_all(&proj_skill).expect("mkdir proj skill");
        fs::write(
            proj_skill.join("SKILL.md"),
            "---\nname: diag-demo\ndescription: Demo project skill\n---\nBody\n",
        )
        .expect("write skill");

        let mgr = SkillsManager::new(&hub_home);
        let with_proj = mgr
            .scan_skills_with_project(Some(&project_root))
            .expect("scan with project");
        assert!(with_proj
            .skills
            .iter()
            .any(|s| s.name == "diag-demo" && s.source == "project" && s.enabled));

        let global_snap = mgr.scan_skills().expect("scan global");
        assert!(!global_snap.skills.iter().any(|s| s.name == "diag-demo"));
        assert!(mgr.load_config().expect("load cfg").extra_dirs.is_empty());
        assert!(!mgr.config_path().exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
