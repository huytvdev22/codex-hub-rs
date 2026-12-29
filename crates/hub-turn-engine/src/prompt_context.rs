//! Đọc ngữ cảnh cá nhân hóa, danh mục/nội dung Skills (`$tên-skill`) và giải mã ảnh đính kèm
//! cho luồng Codex CLI bên trong `WebTurnEngine`.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_core::{NormalizedDocumentAttachment, NormalizedImageAttachment, DEFAULT_MAX_INPUT_IMAGES};
use hub_protocol::{
    extract_explicit_skill_mentions, extract_explicit_skill_mentions_assistant,
    summarize_skill_body, AssistantSkillEntry, SkillCatalogEntry,
};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const PERSONALIZATION_FILE: &str = "personalization.json";
const ASSISTANT_CONFIG_FILE: &str = "assistant.json";
const SKILLS_CONFIG_FILE: &str = "skills-config.json";
const MAX_CODEX_SKILLS_IN_PROMPT: usize = 25;
const MAX_SKILL_BODY_CHARS: usize = 4_000;
const MAX_SCAN_DEPTH: usize = 3;
const MAX_SKILLS_PER_DIR: usize = 200;
const PROJECT_SKILL_REL_DIRS: &[&str] = &[".agents/skills", ".agent/skills", ".claude/skills"];

const IGNORED_SKILL_DIR_NAMES: &[&str] = &[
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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantSkillsToggleRaw {
    #[serde(default = "default_true")]
    skills_enabled: bool,
}

/// Thông tin skill đã quét thống nhất từ một nguồn chân lý duy nhất.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedScannedSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub source: String,
    pub enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonalizationRaw {
    #[serde(default)]
    user_name: String,
    #[serde(default)]
    preferred_language: String,
    #[serde(default)]
    tone: String,
    #[serde(default)]
    custom_instructions: String,
    #[serde(default)]
    memory_hint: String,
    #[serde(default = "default_true")]
    memory_enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillsConfigRaw {
    #[serde(default)]
    extra_dirs: Vec<String>,
    #[serde(default)]
    disabled_skills: Vec<String>,
}

/// Mở rộng tiền tố `~/` theo `home_dir` truyền vào (hỗ trợ test deterministic).
pub fn expand_tilde_path_with_home(raw: &str, home_dir: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home) = home_dir {
        if trimmed == "~" {
            return home.to_path_buf();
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

/// Trả về `<home>/CodexAssistant/skills` nếu thư mục tồn tại.
pub fn resolve_assistant_workspace_skills_dir(home_dir: Option<&Path>) -> Option<PathBuf> {
    let candidate = home_dir?.join("CodexAssistant").join("skills");
    candidate.is_dir().then_some(candidate)
}

/// Đọc cờ `skillsEnabled` trong `<hub_home>/assistant.json` (mặc định `true`).
pub fn is_assistant_skills_enabled(hub_home: &Path) -> bool {
    let path = hub_home.join(ASSISTANT_CONFIG_FILE);
    if !path.is_file() {
        return true;
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return true;
    };
    serde_json::from_str::<AssistantSkillsToggleRaw>(&raw)
        .map(|cfg| cfg.skills_enabled)
        .unwrap_or(true)
}

fn normalize_path_key_local(p: &Path) -> String {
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

fn source_priority_rank(source: &str) -> u8 {
    match source {
        "project" => 0,
        "workspace" => 1,
        "hub" => 2,
        "custom" => 3,
        "codex" => 4,
        "builtin" => 5,
        _ => 6,
    }
}

fn is_system_skill_path(p: &Path) -> bool {
    let norm = p.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    norm.contains("/.system/") || norm.ends_with("/.system")
}

fn collect_skill_files_recursive(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_count: usize,
    include_system: bool,
    out: &mut Vec<PathBuf>,
) {
    if out.len() >= max_count {
        return;
    }
    let skill_md = dir.join("SKILL.md");
    if skill_md.is_file() && (include_system || !is_system_skill_path(&skill_md)) {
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
        if IGNORED_SKILL_DIR_NAMES.contains(&name.as_str()) {
            continue;
        }
        if !include_system && name.eq_ignore_ascii_case(".system") {
            continue;
        }
        subdirs.push(path);
    }
    subdirs.sort();
    for sub in subdirs {
        collect_skill_files_recursive(&sub, depth + 1, max_depth, max_count, include_system, out);
        if out.len() >= max_count {
            break;
        }
    }
}

/// Quét skills thống nhất (đệ quy 3 tầng) theo đúng thứ tự ưu tiên:
/// `project` (`<project_root>/.agents/skills`, `.agent/skills`, `.claude/skills`, tạm thời trong RAM)
/// > `workspace` (`~/CodexAssistant/skills`) > `hub` (`<hub_home>/skills`) > `custom` (`extra_dirs`) > `codex` (`~/.codex/skills`).
pub fn scan_unified_skills(hub_home: &Path, include_system: bool) -> Vec<UnifiedScannedSkill> {
    scan_unified_skills_with_project(hub_home, None, include_system)
}

/// Quét skills thống nhất kèm skill tạm thời của dự án đang mở (KHÔNG ghi vào `skills-config.json`).
pub fn scan_unified_skills_with_project(
    hub_home: &Path,
    project_root: Option<&Path>,
    include_system: bool,
) -> Vec<UnifiedScannedSkill> {
    let home = dirs::home_dir();
    scan_unified_skills_with_home_and_project(
        hub_home,
        home.as_deref(),
        project_root,
        include_system,
    )
}

/// Bản deterministic phục vụ test có thể truyền `home_dir` tùy ý (không gắn project).
pub fn scan_unified_skills_with_home(
    hub_home: &Path,
    home_dir: Option<&Path>,
    include_system: bool,
) -> Vec<UnifiedScannedSkill> {
    scan_unified_skills_with_home_and_project(hub_home, home_dir, None, include_system)
}

/// Bản deterministic phục vụ test có thể truyền cả `home_dir` và `project_root`.
pub fn scan_unified_skills_with_home_and_project(
    hub_home: &Path,
    home_dir: Option<&Path>,
    project_root: Option<&Path>,
    include_system: bool,
) -> Vec<UnifiedScannedSkill> {
    let cfg: SkillsConfigRaw = fs::read_to_string(hub_home.join(SKILLS_CONFIG_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let disabled: BTreeSet<String> = cfg.disabled_skills.iter().cloned().collect();
    let disabled_lower: BTreeSet<String> = cfg
        .disabled_skills
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut roots: Vec<(PathBuf, &str)> = Vec::new();
    if let Some(proj_root) = project_root.filter(|p| p.is_dir()) {
        for rel in PROJECT_SKILL_REL_DIRS {
            let candidate = proj_root.join(rel);
            if candidate.is_dir() {
                roots.push((candidate, "project"));
            }
        }
    }
    if let Some(ws_dir) = resolve_assistant_workspace_skills_dir(home_dir) {
        roots.push((ws_dir, "workspace"));
    }
    roots.push((hub_home.join("skills"), "hub"));
    for raw in &cfg.extra_dirs {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            roots.push((expand_tilde_path_with_home(trimmed, home_dir), "custom"));
        }
    }
    if let Some(home) = home_dir {
        let codex_skills = home.join(".codex").join("skills");
        if codex_skills.is_dir() {
            roots.push((codex_skills, "codex"));
        }
    }
    let builtin_skills = hub_home.join("builtin-skills");
    if builtin_skills.is_dir() {
        roots.push((builtin_skills, "builtin"));
    }

    let mut out = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut seen_ids = BTreeSet::new();
    let mut seen_names_lower = BTreeSet::new();
    for (root, source) in roots {
        if !root.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        collect_skill_files_recursive(
            &root,
            0,
            MAX_SCAN_DEPTH,
            MAX_SKILLS_PER_DIR,
            include_system,
            &mut found,
        );
        for skill_md in found {
            if !include_system && is_system_skill_path(&skill_md) {
                continue;
            }
            let path_key = normalize_path_key_local(&skill_md);
            if !seen_paths.insert(path_key) {
                continue;
            }
            let slug = skill_md
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "skill".to_string());
            let content = fs::read_to_string(&skill_md).unwrap_or_default();
            let (name, description) = parse_skill_frontmatter(&content, &slug);
            let name_lower = name.trim().to_ascii_lowercase();
            if name_lower.is_empty() || !seen_names_lower.insert(name_lower.clone()) {
                continue;
            }
            let mut id = format!("{source}:{slug}");
            if !seen_ids.insert(id.clone()) {
                id = format!("{source}:{name}:{slug}");
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
            }
            let enabled = if source == "project" {
                true
            } else {
                !disabled.contains(&id)
                    && !disabled.contains(&name)
                    && !disabled_lower.contains(&name_lower)
            };
            out.push(UnifiedScannedSkill {
                id,
                name,
                description,
                path: skill_md,
                source: source.to_string(),
                enabled,
            });
        }
    }

    out.sort_by(|a, b| {
        source_priority_rank(&a.source)
            .cmp(&source_priority_rank(&b.source))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Đọc `<hub_home>/personalization.json` và chuyển thành đoạn prefix gọn cho Turn 1.
pub fn load_personalization_prompt(hub_home: &Path) -> Option<String> {
    let path = hub_home.join(PERSONALIZATION_FILE);
    if !path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&path).ok()?;
    let cfg: PersonalizationRaw = serde_json::from_str(&raw).ok()?;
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
        lines.push(format!("Giọng điệu: {}.", cfg.tone.trim()));
    }
    if !cfg.custom_instructions.trim().is_empty() {
        lines.push(cfg.custom_instructions.trim().to_string());
    }
    if cfg.memory_enabled && !cfg.memory_hint.trim().is_empty() {
        lines.push(format!("Gợi ý bộ nhớ: {}", cfg.memory_hint.trim()));
    }
    (!lines.is_empty()).then(|| format!("[CÁ NHÂN HÓA]\n{}", lines.join("\n")))
}

/// Nạp danh mục & nội dung skills cho luồng Codex CLI / ChatGPT Desktop bằng cách hợp nhất **2 nguồn**:
/// 1. Skills do chính Codex Host gửi lên (`req.available_skills` từ `<skills_instructions>`, ưu tiên `workspace` trước `user`, lọc bỏ `system` & `disabled_skills`).
/// 2. Toàn bộ skills đang BẬT trên giao diện cấu hình `Ecosystem → Skills` (`scan_unified_skills(hub_home, false)`).
///
/// Khử trùng theo tên (ưu tiên Nguồn 1 trước Nguồn 2) và tôn trọng `disabled_skills`.
pub fn load_codex_skills_context(
    hub_home: &Path,
    req: &hub_core::NormalizedCodexRequest,
    is_new_conversation: bool,
) -> (Vec<SkillCatalogEntry>, Option<String>) {
    let home = dirs::home_dir();
    load_codex_skills_context_with_home(hub_home, home.as_deref(), req, is_new_conversation)
}

/// Bản deterministic cho unit test có thể chỉ định `home_dir`.
pub fn load_codex_skills_context_with_home(
    hub_home: &Path,
    home_dir: Option<&Path>,
    req: &hub_core::NormalizedCodexRequest,
    is_new_conversation: bool,
) -> (Vec<SkillCatalogEntry>, Option<String>) {
    let mentions = req
        .latest_user_instruction
        .as_deref()
        .map(extract_explicit_skill_mentions)
        .unwrap_or_default();
    if !is_new_conversation && mentions.is_empty() && req.selected_skills.is_empty() {
        return (Vec::new(), None);
    }

    let cfg: SkillsConfigRaw = fs::read_to_string(hub_home.join(SKILLS_CONFIG_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let disabled_lower: BTreeSet<String> = cfg
        .disabled_skills
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    // Nguồn 2: danh sách skills cấu hình trên giao diện `Ecosystem → Skills`.
    let ui_skills = scan_unified_skills_with_home(hub_home, home_dir, false);

    let catalog = if is_new_conversation {
        let mut merged: Vec<SkillCatalogEntry> = Vec::new();
        let mut seen_catalog_names = BTreeSet::new();

        // Ưu tiên Nguồn 1: skills từ Codex Host (`workspace` trước `user`, bỏ `system` & `disabled_skills`).
        let mut host_entries: Vec<&hub_core::NormalizedHostSkill> = req
            .available_skills
            .iter()
            .filter(|s| {
                let src = s.source.trim().to_ascii_lowercase();
                let name_lower = s.name.trim().to_ascii_lowercase();
                src != "system" && !name_lower.is_empty() && !disabled_lower.contains(&name_lower)
            })
            .collect();
        host_entries.sort_by_key(|s| match s.source.trim().to_ascii_lowercase().as_str() {
            "workspace" => 0u8,
            "user" => 1u8,
            _ => 2u8,
        });
        for s in host_entries {
            let key = s.name.trim().to_ascii_lowercase();
            if seen_catalog_names.insert(key) {
                merged.push(SkillCatalogEntry {
                    name: s.name.clone(),
                    description: s.description.clone(),
                });
            }
        }

        // Bổ sung Nguồn 2: skills đang BẬT trên giao diện cấu hình `Ecosystem → Skills`.
        for s in ui_skills.iter().filter(|s| s.enabled) {
            let key = s.name.trim().to_ascii_lowercase();
            if !key.is_empty() && seen_catalog_names.insert(key) {
                merged.push(SkillCatalogEntry {
                    name: s.name.clone(),
                    description: s.description.clone(),
                });
            }
        }

        merged.truncate(MAX_CODEX_SKILLS_IN_PROMPT);
        merged
    } else {
        Vec::new()
    };

    let mut selected_blocks = Vec::new();
    let mut seen_names_lower = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();

    // Bước A: Ưu tiên các `<skill>` do Codex Host đã đóng gói sẵn trong lượt này.
    for sel in &req.selected_skills {
        let name_lower = sel.name.trim().to_ascii_lowercase();
        if name_lower.is_empty() || !seen_names_lower.insert(name_lower) {
            continue;
        }
        let body = sel.body.trim();
        if body.is_empty() {
            continue;
        }
        let path_str = sel.path.trim();
        if !path_str.is_empty() {
            seen_paths.insert(PathBuf::from(path_str));
        }
        let skill_dir = (!path_str.is_empty())
            .then(|| Path::new(path_str))
            .and_then(Path::parent)
            .map(|p| p.display().to_string())
            .filter(|s| !s.is_empty() && s != ".");
        let mut meta = vec![format!("- Tên skill: {}", sel.name)];
        if !path_str.is_empty() {
            meta.push(format!("- Đường dẫn SKILL.md: {path_str}"));
        }
        if let Some(dir) = skill_dir.as_deref() {
            meta.push(format!("- Thư mục gốc skill: {dir}"));
        }
        let effective =
            summarize_skill_body(body, MAX_SKILL_BODY_CHARS, path_str, skill_dir.as_deref());
        selected_blocks.push(format!("{}\n\n{effective}", meta.join("\n")));
    }

    // Bước B: Quét thêm `$tên-skill` tường minh (ưu tiên Nguồn 1, sau đó Nguồn 2).
    for mention in mentions {
        let lower = mention.to_ascii_lowercase();
        if seen_names_lower.contains(&lower) {
            continue;
        }
        let resolved: Option<(String, PathBuf)> = req
            .available_skills
            .iter()
            .find(|s| s.name == mention || s.name.to_ascii_lowercase() == lower)
            .filter(|s| !s.absolute_path.trim().is_empty())
            .map(|s| (s.name.clone(), PathBuf::from(&s.absolute_path)))
            .or_else(|| {
                ui_skills
                    .iter()
                    .find(|s| {
                        s.enabled && (s.name == mention || s.name.to_ascii_lowercase() == lower)
                    })
                    .map(|s| (s.name.clone(), s.path.clone()))
            });
        let Some((skill_name, skill_path)) = resolved else {
            continue;
        };
        if !seen_paths.insert(skill_path.clone()) {
            continue;
        }
        let Ok(raw_body) = fs::read_to_string(&skill_path) else {
            continue;
        };
        let trimmed = raw_body.trim();
        if trimmed.is_empty() {
            continue;
        }
        seen_names_lower.insert(lower);
        let path_str = skill_path.display().to_string();
        let skill_dir = skill_path
            .parent()
            .map(|p| p.display().to_string())
            .filter(|s| !s.is_empty() && s != ".");
        let mut meta = vec![
            format!("- Tên skill: {skill_name}"),
            format!("- Đường dẫn SKILL.md: {path_str}"),
        ];
        if let Some(dir) = skill_dir.as_deref() {
            meta.push(format!("- Thư mục gốc skill: {dir}"));
        }
        let effective = summarize_skill_body(
            trimmed,
            MAX_SKILL_BODY_CHARS,
            &path_str,
            skill_dir.as_deref(),
        );
        selected_blocks.push(format!("{}\n\n{effective}", meta.join("\n")));
    }

    let selected_text = (!selected_blocks.is_empty()).then(|| {
        format!(
            "[Skill được người dùng kích hoạt trực tiếp cho lượt này]:\n\n{}",
            selected_blocks.join("\n\n---\n\n")
        )
    });

    (catalog, selected_text)
}

fn parse_skill_frontmatter(raw: &str, fallback_name: &str) -> (String, String) {
    let mut name = fallback_name.to_string();
    let mut description = String::new();
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        if let Some((front, _)) = rest.split_once("\n---") {
            let lines: Vec<&str> = front.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                let raw_line = lines[i];
                let l = raw_line.trim();
                if let Some(v) = l.strip_prefix("name:") {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        name = val.to_string();
                    }
                    i += 1;
                    continue;
                }
                if let Some(v) = l.strip_prefix("description:") {
                    let val = v.trim();
                    let is_folded = matches!(val, ">" | ">-" | ">+");
                    let is_literal = matches!(val, "|" | "|-" | "|+");
                    if is_folded || is_literal {
                        let base_indent = raw_line.len() - raw_line.trim_start().len();
                        let mut collected = Vec::new();
                        let mut j = i + 1;
                        while j < lines.len() {
                            let next = lines[j];
                            if next.trim().is_empty() {
                                if is_literal {
                                    collected.push(String::new());
                                }
                                j += 1;
                                continue;
                            }
                            let next_indent = next.len() - next.trim_start().len();
                            if next_indent <= base_indent {
                                break;
                            }
                            collected.push(next.trim().to_string());
                            j += 1;
                        }
                        let joined = if is_folded {
                            collected
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ")
                        } else {
                            collected
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ")
                        };
                        description = joined.trim().to_string();
                        i = j;
                        continue;
                    }
                    description = val.trim_matches('"').trim_matches('\'').to_string();
                    i += 1;
                    continue;
                }
                i += 1;
            }
        }
    }
    (name, description)
}

/// Giải mã danh sách ảnh data-URL (`data:image/...;base64,...`) thành `NormalizedDocumentAttachment` in-memory.
pub fn decode_input_images_to_documents(
    images: &[NormalizedImageAttachment],
) -> Vec<NormalizedDocumentAttachment> {
    let mut docs = Vec::new();
    for img in images.iter().take(DEFAULT_MAX_INPUT_IMAGES) {
        let Some((header, b64)) = img.data_url.split_once(',') else {
            continue;
        };
        if !header.to_ascii_lowercase().contains(";base64") {
            continue;
        }
        let mime_type = header
            .strip_prefix("data:")
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&img.mime_type)
            .to_string();
        let Ok(bytes) = BASE64_STANDARD.decode(b64.trim()) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        docs.push(NormalizedDocumentAttachment {
            name: img.name.clone(),
            mime_type,
            bytes,
            kind: Some("input_image".to_string()),
            original_chars: None,
        });
    }
    docs
}

/// Nạp danh mục skills, selected skills (`$skill` / `/skill`) và 2 digest SHA-256 (16 hex)
/// dành riêng cho luồng Assistant từ nguồn chân lý thống nhất (loại bỏ `.system/`).
pub fn load_assistant_skills_context(
    hub_home: &Path,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    load_assistant_skills_context_for_project(
        hub_home,
        None,
        latest_user_instruction,
        max_prompt_chars,
    )
}

/// Nạp danh mục skills cho Assistant kèm skill tạm thời của dự án đang mở (không ghi vào global).
pub fn load_assistant_skills_context_for_project(
    hub_home: &Path,
    project_root: Option<&Path>,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    load_assistant_skills_context_for_project_filtered(
        hub_home,
        project_root,
        latest_user_instruction,
        max_prompt_chars,
        None,
    )
}

/// Nạp danh mục skills cho Assistant có lọc theo allowlist chuyên gia (`allowed_skills`).
pub fn load_assistant_skills_context_for_project_filtered(
    hub_home: &Path,
    project_root: Option<&Path>,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
    allowed_skills: Option<&[String]>,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    let home = dirs::home_dir();
    load_assistant_skills_context_with_home_project_and_filter(
        hub_home,
        home.as_deref(),
        project_root,
        latest_user_instruction,
        max_prompt_chars,
        allowed_skills,
    )
}

/// Bản deterministic cho unit test có thể chỉ định `home_dir` (không gắn project).
pub fn load_assistant_skills_context_with_home(
    hub_home: &Path,
    home_dir: Option<&Path>,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    load_assistant_skills_context_with_home_and_project(
        hub_home,
        home_dir,
        None,
        latest_user_instruction,
        max_prompt_chars,
    )
}

/// Bản deterministic cho unit test có thể chỉ định cả `home_dir` và `project_root`.
pub fn load_assistant_skills_context_with_home_and_project(
    hub_home: &Path,
    home_dir: Option<&Path>,
    project_root: Option<&Path>,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    load_assistant_skills_context_with_home_project_and_filter(
        hub_home,
        home_dir,
        project_root,
        latest_user_instruction,
        max_prompt_chars,
        None,
    )
}

pub fn load_assistant_skills_context_with_home_project_and_filter(
    hub_home: &Path,
    home_dir: Option<&Path>,
    project_root: Option<&Path>,
    latest_user_instruction: Option<&str>,
    max_prompt_chars: usize,
    allowed_skills: Option<&[String]>,
) -> (Vec<AssistantSkillEntry>, Option<String>, String, String) {
    if !is_assistant_skills_enabled(hub_home) {
        return (Vec::new(), None, String::new(), String::new());
    }

    let scanned =
        scan_unified_skills_with_home_and_project(hub_home, home_dir, project_root, false);
    if scanned.is_empty() {
        return (Vec::new(), None, String::new(), String::new());
    }
    let is_skill_allowed = |name: &str| -> bool {
        allowed_skills.is_none_or(|allow| {
            allow
                .iter()
                .any(|item| item.trim().eq_ignore_ascii_case(name))
        })
    };

    let available: Vec<AssistantSkillEntry> = scanned
        .iter()
        .filter(|s| s.enabled && is_skill_allowed(&s.name))
        .map(|s| AssistantSkillEntry {
            name: s.name.clone(),
            description: s.description.clone(),
            source: s.source.clone(),
        })
        .collect();

    let avail_digest = if available.is_empty() {
        String::new()
    } else {
        let sig = available
            .iter()
            .map(|s| format!("{}:{}:{}", s.source, s.name, s.description))
            .collect::<Vec<_>>()
            .join("\n");
        crate::assistant_session::sha256_hex_16(&sig)
    };

    let mentions = latest_user_instruction
        .map(extract_explicit_skill_mentions_assistant)
        .unwrap_or_default();
    let total_budget = 2_000usize.max(((max_prompt_chars as f64) * 0.35).floor() as usize);
    let per_skill_budget = if mentions.is_empty() {
        total_budget
    } else {
        (total_budget / mentions.len()).max(800)
    };

    let mut selected_blocks = Vec::new();
    let mut selected_names = Vec::new();
    let mut seen_paths = BTreeSet::new();
    for mention in mentions {
        let lower = mention.to_ascii_lowercase();
        let Some(hit) = scanned.iter().find(|s| {
            s.enabled
                && is_skill_allowed(&s.name)
                && (s.name == mention || s.name.to_ascii_lowercase() == lower)
        }) else {
            continue;
        };
        if !seen_paths.insert(hit.path.clone()) {
            continue;
        }
        let Ok(raw_body) = fs::read_to_string(&hit.path) else {
            continue;
        };
        let trimmed = raw_body.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path_str = hit.path.display().to_string();
        let skill_dir = hit
            .path
            .parent()
            .map(|p| p.display().to_string())
            .filter(|s| !s.is_empty() && s != ".");
        let mut meta = vec![
            format!("- Tên skill: {}", hit.name),
            format!("- Đường dẫn SKILL.md: {path_str}"),
        ];
        if let Some(dir) = skill_dir.as_deref() {
            meta.push(format!(
                "- Thư mục gốc skill (cho scripts/ hoặc references/ tương đối): {dir}"
            ));
        }
        let effective =
            summarize_skill_body(trimmed, per_skill_budget, &path_str, skill_dir.as_deref());
        selected_names.push(hit.name.clone());
        selected_blocks.push(format!("{}\n\n{effective}", meta.join("\n")));
    }

    let selected_text = (!selected_blocks.is_empty()).then(|| {
        format!(
            "[Skill được người dùng kích hoạt trực tiếp cho lượt này]:\n\n{}",
            selected_blocks.join("\n\n---\n\n")
        )
    });
    let sel_digest = if selected_names.is_empty() {
        String::new()
    } else {
        crate::assistant_session::sha256_hex_16(&selected_names.join("\n"))
    };

    (available, selected_text, avail_digest, sel_digest)
}

/// Thực thi nội bộ `skills.describe` cho luồng Assistant (hỗ trợ `list`, `query`, `names`).
pub fn describe_assistant_skills_payload(
    hub_home: &Path,
    args: &serde_json::Value,
) -> serde_json::Value {
    describe_assistant_skills_payload_for_project(hub_home, None, args)
}

/// Thực thi nội bộ `skills.describe` cho Assistant kèm skill tạm thời của dự án đang mở.
pub fn describe_assistant_skills_payload_for_project(
    hub_home: &Path,
    project_root: Option<&Path>,
    args: &serde_json::Value,
) -> serde_json::Value {
    describe_assistant_skills_payload_for_project_filtered(hub_home, project_root, args, None)
}

pub fn describe_assistant_skills_payload_for_project_filtered(
    hub_home: &Path,
    project_root: Option<&Path>,
    args: &serde_json::Value,
    allowed_skills: Option<&[String]>,
) -> serde_json::Value {
    let home = dirs::home_dir();
    describe_assistant_skills_payload_with_home_project_and_filter(
        hub_home,
        home.as_deref(),
        project_root,
        args,
        allowed_skills,
    )
}

/// Bản deterministic cho unit test có thể chỉ định `home_dir` (không gắn project).
pub fn describe_assistant_skills_payload_with_home(
    hub_home: &Path,
    home_dir: Option<&Path>,
    args: &serde_json::Value,
) -> serde_json::Value {
    describe_assistant_skills_payload_with_home_and_project(hub_home, home_dir, None, args)
}

/// Bản deterministic cho unit test có thể chỉ định cả `home_dir` và `project_root`.
pub fn describe_assistant_skills_payload_with_home_and_project(
    hub_home: &Path,
    home_dir: Option<&Path>,
    project_root: Option<&Path>,
    args: &serde_json::Value,
) -> serde_json::Value {
    describe_assistant_skills_payload_with_home_project_and_filter(
        hub_home,
        home_dir,
        project_root,
        args,
        None,
    )
}

pub fn describe_assistant_skills_payload_with_home_project_and_filter(
    hub_home: &Path,
    home_dir: Option<&Path>,
    project_root: Option<&Path>,
    args: &serde_json::Value,
    allowed_skills: Option<&[String]>,
) -> serde_json::Value {
    if !is_assistant_skills_enabled(hub_home) {
        return serde_json::json!({ "count": 0, "skills": [], "disabled": true });
    }
    let scanned =
        scan_unified_skills_with_home_and_project(hub_home, home_dir, project_root, false);
    let enabled: Vec<&UnifiedScannedSkill> = scanned
        .iter()
        .filter(|s| {
            s.enabled
                && allowed_skills.is_none_or(|allow| {
                    allow
                        .iter()
                        .any(|item| item.trim().eq_ignore_ascii_case(&s.name))
                })
        })
        .collect();

    let names: Vec<String> = args
        .get("names")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let query = args
        .get("query")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let list_all = args
        .get("list")
        .map(|v| {
            v.as_bool().unwrap_or(false)
                || v.as_i64().is_some_and(|n| n != 0)
                || v.as_str()
                    .is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
        })
        .unwrap_or(false);

    if !names.is_empty() {
        let items: Vec<serde_json::Value> = enabled
            .into_iter()
            .filter(|s| names.iter().any(|w| w == &s.name.to_ascii_lowercase()))
            .map(|s| {
                let body = fs::read_to_string(&s.path).unwrap_or_default();
                let path_str = s.path.display().to_string();
                let dir = s.path.parent().map(|p| p.display().to_string());
                let summarized =
                    summarize_skill_body(body.trim(), 4_000, &path_str, dir.as_deref());
                serde_json::json!({
                    "name": s.name,
                    "source": s.source,
                    "description": s.description,
                    "path": path_str,
                    "body": summarized,
                })
            })
            .collect();
        return serde_json::json!({ "count": items.len(), "skills": items });
    }

    let filtered: Vec<serde_json::Value> = enabled
        .into_iter()
        .filter(|s| {
            if let Some(ref q) = query {
                s.name.to_ascii_lowercase().contains(q)
                    || s.description.to_ascii_lowercase().contains(q)
            } else {
                list_all || true
            }
        })
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "source": s.source,
                "description": s.description,
                "path": s.path.display().to_string(),
            })
        })
        .collect();
    serde_json::json!({ "count": filtered.len(), "skills": filtered })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn write_skill(root: &Path, rel: &str, name: &str, desc: &str, body: &str) {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).expect("mkdir skill");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n{body}\n"),
        )
        .expect("write skill");
    }

    #[test]
    fn scans_unified_sources_with_priority_filters_system_and_respects_toggles() {
        let base = std::env::temp_dir().join(format!("codex-hub-unified-sk-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        let fake_home = base.join("home");
        fs::create_dir_all(&hub_home).expect("mkdir hub");

        // Workspace > Hub > Custom > Codex (và bỏ qua .system).
        let ws_root = fake_home.join("CodexAssistant").join("skills");
        write_skill(&ws_root, "agy", "agy", "Workspace agy", "WS body");
        write_skill(&ws_root, "dup", "dup-skill", "From workspace", "WS dup");

        write_skill(
            &hub_home.join("skills"),
            "hub-one",
            "hub-one",
            "Hub skill",
            "Hub body",
        );

        let extra_root = base.join("extra-skills");
        write_skill(
            &extra_root,
            "nested/custom-one",
            "custom-one",
            "Custom nested",
            "Custom body",
        );

        let codex_root = fake_home.join(".codex").join("skills");
        write_skill(
            &codex_root,
            "gemini-image",
            "gemini-image",
            "Gemini image",
            "Codex body",
        );
        write_skill(&codex_root, "dup", "dup-skill", "From codex", "Codex dup");
        write_skill(
            &codex_root,
            ".system/openai-docs",
            "openai-docs",
            "System docs",
            "Should skip",
        );

        fs::write(
            hub_home.join(SKILLS_CONFIG_FILE),
            serde_json::json!({
                "extraDirs": [extra_root.display().to_string()],
                "disabledSkills": ["hub-one"]
            })
            .to_string(),
        )
        .expect("write skills config");

        let scanned = scan_unified_skills_with_home(&hub_home, Some(&fake_home), false);
        assert!(scanned
            .iter()
            .any(|s| s.name == "agy" && s.source == "workspace" && s.enabled));
        assert!(scanned
            .iter()
            .any(|s| s.name == "custom-one" && s.source == "custom" && s.enabled));
        assert!(scanned
            .iter()
            .any(|s| s.name == "gemini-image" && s.source == "codex" && s.enabled));
        assert!(scanned.iter().any(|s| s.name == "hub-one" && !s.enabled));
        assert!(!scanned.iter().any(|s| s.name == "openai-docs"));

        // Trùng tên: giữ nguồn ưu tiên cao hơn (workspace thắng codex).
        let dup_items: Vec<_> = scanned.iter().filter(|s| s.name == "dup-skill").collect();
        assert_eq!(dup_items.len(), 1);
        assert_eq!(dup_items[0].source, "workspace");

        // load_assistant_skills_context + describe_assistant_skills_payload đồng nhất.
        let (avail, sel, avail_dig, sel_dig) = load_assistant_skills_context_with_home(
            &hub_home,
            Some(&fake_home),
            Some("Dùng $gemini-image giúp mình"),
            36_000,
        );
        assert!(avail
            .iter()
            .any(|s| s.name == "agy" && s.source == "workspace"));
        assert!(avail
            .iter()
            .any(|s| s.name == "gemini-image" && s.source == "codex"));
        assert!(avail
            .iter()
            .any(|s| s.name == "custom-one" && s.source == "custom"));
        assert!(!avail.iter().any(|s| s.name == "hub-one"));
        assert!(!avail.iter().any(|s| s.name == "openai-docs"));
        assert!(!avail_dig.is_empty());
        assert!(!sel_dig.is_empty());
        assert!(sel.unwrap_or_default().contains("Codex body"));

        let desc_list = describe_assistant_skills_payload_with_home(
            &hub_home,
            Some(&fake_home),
            &serde_json::json!({ "list": 1 }),
        );
        assert_eq!(desc_list["count"], 4);

        let desc_one = describe_assistant_skills_payload_with_home(
            &hub_home,
            Some(&fake_home),
            &serde_json::json!({ "names": ["agy"] }),
        );
        assert!(desc_one["skills"][0]["body"]
            .as_str()
            .unwrap_or_default()
            .contains("WS body"));

        // Khi tắt skillsEnabled trong assistant.json -> tất cả trả rỗng.
        fs::write(
            hub_home.join(ASSISTANT_CONFIG_FILE),
            r#"{"skillsEnabled":false}"#,
        )
        .expect("write assistant.json");
        assert!(!is_assistant_skills_enabled(&hub_home));
        let (avail_off, sel_off, _, _) = load_assistant_skills_context_with_home(
            &hub_home,
            Some(&fake_home),
            Some("$agy"),
            36_000,
        );
        assert!(avail_off.is_empty());
        assert!(sel_off.is_none());
        let desc_off = describe_assistant_skills_payload_with_home(
            &hub_home,
            Some(&fake_home),
            &serde_json::json!({ "list": 1 }),
        );
        assert_eq!(desc_off["count"], 0);
        assert_eq!(desc_off["disabled"], true);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scans_project_skills_ephemerally_without_writing_global_config() {
        let base = std::env::temp_dir().join(format!("codex-hub-proj-sk-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        let fake_home = base.join("home");
        let project_root = base.join("my-project");
        fs::create_dir_all(&hub_home).expect("mkdir hub");

        // Global hub skill trùng tên và đang bị disabled toàn cục.
        write_skill(
            &hub_home.join("skills"),
            "diagnostics-analyzer",
            "diagnostics-analyzer",
            "Global disabled copy",
            "Global body",
        );
        fs::write(
            hub_home.join(SKILLS_CONFIG_FILE),
            serde_json::json!({
                "extraDirs": [],
                "disabledSkills": ["diagnostics-analyzer"]
            })
            .to_string(),
        )
        .expect("write skills config");

        // 3 chuẩn thư mục skill nội bộ trong project.
        write_skill(
            &project_root.join(".agents").join("skills"),
            "diagnostics-analyzer",
            "diagnostics-analyzer",
            "Project diagnostics skill",
            "Project diagnostics body",
        );
        write_skill(
            &project_root.join(".agent").join("skills"),
            "singular-agent-skill",
            "singular-agent-skill",
            "Singular agent skill",
            "Singular body",
        );
        write_skill(
            &project_root.join(".claude").join("skills"),
            "claude-project-skill",
            "claude-project-skill",
            "Claude project skill",
            "Claude body",
        );

        let before_cfg =
            fs::read_to_string(hub_home.join(SKILLS_CONFIG_FILE)).expect("read cfg before");

        let with_proj = scan_unified_skills_with_home_and_project(
            &hub_home,
            Some(&fake_home),
            Some(&project_root),
            false,
        );
        let diag = with_proj
            .iter()
            .find(|s| s.name == "diagnostics-analyzer")
            .expect("diagnostics-analyzer present");
        assert_eq!(diag.source, "project");
        assert!(
            diag.enabled,
            "project skill must stay enabled despite global disable"
        );
        assert!(with_proj
            .iter()
            .any(|s| s.name == "singular-agent-skill" && s.source == "project" && s.enabled));
        assert!(with_proj
            .iter()
            .any(|s| s.name == "claude-project-skill" && s.source == "project" && s.enabled));

        // Zero leak: global scan không chứa skill project, config file không đổi.
        let global_only = scan_unified_skills_with_home(&hub_home, Some(&fake_home), false);
        assert!(!global_only.iter().any(|s| s.source == "project"));
        let global_diag = global_only
            .iter()
            .find(|s| s.name == "diagnostics-analyzer")
            .expect("global diag");
        assert_eq!(global_diag.source, "hub");
        assert!(!global_diag.enabled);
        let after_cfg =
            fs::read_to_string(hub_home.join(SKILLS_CONFIG_FILE)).expect("read cfg after");
        assert_eq!(before_cfg, after_cfg);

        // Nạp nội dung qua $mention và /mention + skills.describe.
        let (_avail, sel_dollar, _, _) = load_assistant_skills_context_with_home_and_project(
            &hub_home,
            Some(&fake_home),
            Some(&project_root),
            Some("Dùng $diagnostics-analyzer nhé"),
            36_000,
        );
        assert!(sel_dollar
            .unwrap_or_default()
            .contains("Project diagnostics body"));

        let (_avail, sel_slash, _, _) = load_assistant_skills_context_with_home_and_project(
            &hub_home,
            Some(&fake_home),
            Some(&project_root),
            Some("/diagnostics-analyzer kiểm tra giúp"),
            36_000,
        );
        assert!(sel_slash
            .unwrap_or_default()
            .contains("Project diagnostics body"));

        let desc_proj = describe_assistant_skills_payload_with_home_and_project(
            &hub_home,
            Some(&fake_home),
            Some(&project_root),
            &serde_json::json!({ "names": ["diagnostics-analyzer"] }),
        );
        assert!(desc_proj["skills"][0]["body"]
            .as_str()
            .unwrap_or_default()
            .contains("Project diagnostics body"));

        let desc_none = describe_assistant_skills_payload_with_home_and_project(
            &hub_home,
            Some(&fake_home),
            None,
            &serde_json::json!({ "names": ["diagnostics-analyzer"] }),
        );
        assert_eq!(desc_none["count"], 0);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_yaml_block_scalar_description_and_builtin_priority() {
        let folded = "---\nname: diagnostics-analyzer\ndescription: >-\n  Tra cứu và phân tích nhanh\n  bản ghi Diagnostics của codex-hub-rs.\n---\n# Body\n";
        let (name, desc) = parse_skill_frontmatter(folded, "fallback");
        assert_eq!(name, "diagnostics-analyzer");
        assert_eq!(
            desc,
            "Tra cứu và phân tích nhanh bản ghi Diagnostics của codex-hub-rs."
        );

        let literal = "---\nname: multi\ndescription: |\n  Dòng 1.\n  Dòng 2.\n---\n# Body\n";
        let (_, desc_lit) = parse_skill_frontmatter(literal, "fallback");
        assert_eq!(desc_lit, "Dòng 1. Dòng 2.");

        let base = std::env::temp_dir().join(format!("codex-hub-builtin-sk-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        let fake_home = base.join("home");
        write_skill(
            &hub_home.join("builtin-skills"),
            "skill-creator",
            "skill-creator",
            "Builtin skill creator",
            "Builtin body",
        );
        write_skill(
            &hub_home.join("builtin-skills"),
            "codebase-reviewer",
            "codebase-reviewer",
            "Builtin reviewer",
            "Builtin reviewer body",
        );
        write_skill(
            &hub_home.join("builtin-skills"),
            "disabled-builtin",
            "disabled-builtin",
            "Disabled builtin",
            "Disabled body",
        );
        // User skill trong ~/.codex-hub/skills/ override builtin skill cùng tên.
        write_skill(
            &hub_home.join("skills"),
            "skill-creator",
            "skill-creator",
            "User override creator",
            "User body",
        );
        fs::write(
            hub_home.join(SKILLS_CONFIG_FILE),
            serde_json::json!({
                "extraDirs": [],
                "disabledSkills": ["builtin:disabled-builtin"]
            })
            .to_string(),
        )
        .expect("write cfg");

        let scanned = scan_unified_skills_with_home(&hub_home, Some(&fake_home), false);
        let creator = scanned
            .iter()
            .find(|s| s.name == "skill-creator")
            .expect("creator");
        assert_eq!(creator.source, "hub");
        assert_eq!(creator.description, "User override creator");
        assert!(creator.enabled);

        let reviewer = scanned
            .iter()
            .find(|s| s.name == "codebase-reviewer")
            .expect("reviewer");
        assert_eq!(reviewer.source, "builtin");
        assert!(reviewer.enabled);

        let dis = scanned
            .iter()
            .find(|s| s.name == "disabled-builtin")
            .expect("disabled builtin");
        assert_eq!(dis.source, "builtin");
        assert!(!dis.enabled);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn codex_skills_merge_host_payload_and_ui_configured_skills_deduplicated() {
        let base = std::env::temp_dir().join(format!("codex-hub-codex-sk-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        let fake_home = base.join("home");
        fs::create_dir_all(&hub_home).expect("mkdir hub");

        // Nguồn 2 (giao diện Ecosystem -> Skills): workspace + extra_dirs + codex + 1 skill đã tắt.
        let asst_ws = fake_home.join("CodexAssistant").join("skills");
        write_skill(&asst_ws, "agy", "agy", "Assistant agy", "AGY body");

        let extra_root = base.join("extra-skills");
        write_skill(
            &extra_root,
            "extra-ui-skill",
            "extra-ui-skill",
            "Extra UI skill",
            "Extra UI body",
        );
        write_skill(
            &extra_root,
            "disabled-skill",
            "disabled-skill",
            "Should be hidden",
            "Hidden body",
        );
        fs::write(
            hub_home.join(SKILLS_CONFIG_FILE),
            serde_json::json!({
                "extraDirs": [extra_root.display().to_string()],
                "disabledSkills": ["disabled-skill"]
            })
            .to_string(),
        )
        .expect("write skills-config.json");

        let codex_root = fake_home.join(".codex").join("skills");
        write_skill(
            &codex_root,
            "gemini-image",
            "gemini-image",
            "UI gemini-image desc",
            "Img body",
        );

        let mut host_req = hub_protocol::CodexPayloadNormalizer::normalize(&serde_json::json!({
            "model": "gemini/auto",
            "input": "hãy chạy $extra-ui-skill giúp mình"
        }))
        .expect("norm");
        // Nguồn 1: Codex Host gửi lên.
        host_req.available_skills = vec![
            hub_core::NormalizedHostSkill {
                name: "gemini-image".into(),
                description: "Host user img desc".into(),
                short_path: "home/gemini-image/SKILL.md".into(),
                absolute_path: codex_root
                    .join("gemini-image")
                    .join("SKILL.md")
                    .display()
                    .to_string(),
                source: "user".into(),
            },
            hub_core::NormalizedHostSkill {
                name: "daily-podcast-operator".into(),
                description: "Podcast ws".into(),
                short_path: "ws/daily-podcast-operator/SKILL.md".into(),
                absolute_path: "/demo/podcast/.agents/skills/daily-podcast-operator/SKILL.md"
                    .into(),
                source: "workspace".into(),
            },
            hub_core::NormalizedHostSkill {
                name: "openai-docs".into(),
                description: "System".into(),
                short_path: "sys/openai-docs/SKILL.md".into(),
                absolute_path: "/demo/.codex/skills/.system/openai-docs/SKILL.md".into(),
                source: "system".into(),
            },
        ];
        host_req.selected_skills = vec![hub_core::NormalizedSelectedSkill {
            name: "daily-podcast-operator".into(),
            path: "/demo/podcast/.agents/skills/daily-podcast-operator/SKILL.md".into(),
            body: "Quy trình Podcast".into(),
        }];

        let (host_cat, sel_text) =
            load_codex_skills_context_with_home(&hub_home, Some(&fake_home), &host_req, true);
        let names: Vec<&str> = host_cat.iter().map(|s| s.name.as_str()).collect();
        // Nguồn 1 (workspace -> user) đứng trước, sau đó bổ sung Nguồn 2 (khử trùng tên gemini-image).
        assert_eq!(
            names,
            vec![
                "daily-podcast-operator",
                "gemini-image",
                "agy",
                "extra-ui-skill"
            ]
        );
        // Trùng tên gemini-image giữ mô tả từ Nguồn 1 (Codex Host).
        assert_eq!(host_cat[1].description, "Host user img desc");
        assert!(!names.contains(&"openai-docs"));
        assert!(!names.contains(&"disabled-skill"));

        // Selected skills gồm cả `<skill>` từ Nguồn 1 lẫn `$extra-ui-skill` từ Nguồn 2.
        let sel = sel_text.unwrap_or_default();
        assert!(sel.contains("Quy trình Podcast"));
        assert!(sel.contains("Extra UI body"));

        let _ = fs::remove_dir_all(&base);
    }
}
