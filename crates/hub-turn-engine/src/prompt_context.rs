//! Đọc ngữ cảnh cá nhân hóa, danh mục/nội dung Skills (`$tên-skill`) và giải mã ảnh đính kèm
//! cho luồng Codex CLI bên trong `WebTurnEngine`.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_core::{NormalizedDocumentAttachment, NormalizedImageAttachment, DEFAULT_MAX_INPUT_IMAGES};
use hub_protocol::{extract_explicit_skill_mentions, summarize_skill_body, SkillCatalogEntry};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const PERSONALIZATION_FILE: &str = "personalization.json";
const SKILLS_CONFIG_FILE: &str = "skills-config.json";
const MAX_CODEX_SKILLS_IN_PROMPT: usize = 25;
const MAX_SKILL_BODY_CHARS: usize = 4_000;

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

struct ScannedSkill {
    name: String,
    description: String,
    path: PathBuf,
    enabled: bool,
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

/// Quét danh mục skill đang bật (chỉ gửi ở Turn 1) và tự bung nội dung `$tên-skill` (ở mọi lượt).
pub fn load_codex_skills_context(
    hub_home: &Path,
    is_new_conversation: bool,
    latest_user_instruction: Option<&str>,
) -> (Vec<SkillCatalogEntry>, Option<String>) {
    let mentions = latest_user_instruction
        .map(extract_explicit_skill_mentions)
        .unwrap_or_default();
    if !is_new_conversation && mentions.is_empty() {
        return (Vec::new(), None);
    }

    let scanned = scan_skills_light(hub_home);
    if scanned.is_empty() {
        return (Vec::new(), None);
    }

    let catalog = if is_new_conversation {
        scanned
            .iter()
            .filter(|s| s.enabled)
            .take(MAX_CODEX_SKILLS_IN_PROMPT)
            .map(|s| SkillCatalogEntry {
                name: s.name.clone(),
                description: s.description.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut selected_blocks = Vec::new();
    let mut seen_paths = BTreeSet::new();
    for mention in mentions {
        let lower = mention.to_ascii_lowercase();
        let Some(hit) = scanned
            .iter()
            .find(|s| s.enabled && (s.name == mention || s.name.to_ascii_lowercase() == lower))
        else {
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

fn scan_skills_light(hub_home: &Path) -> Vec<ScannedSkill> {
    let cfg: SkillsConfigRaw = fs::read_to_string(hub_home.join(SKILLS_CONFIG_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let disabled: BTreeSet<String> = cfg.disabled_skills.into_iter().collect();

    let mut roots: Vec<(PathBuf, &str)> = vec![(hub_home.join("skills"), "hub")];
    if let Some(home) = dirs::home_dir() {
        let codex_skills = home.join(".codex").join("skills");
        if codex_skills.is_dir() {
            roots.push((codex_skills, "codex"));
        }
    }
    for dir in cfg.extra_dirs {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            roots.push((PathBuf::from(trimmed), "custom"));
        }
    }

    let mut out = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for (root, source) in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let skill_md = dir.join("SKILL.md");
            if !skill_md.is_file() {
                continue;
            }
            let slug = entry.file_name().to_string_lossy().to_string();
            let id = format!("{source}:{slug}");
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let content = fs::read_to_string(&skill_md).unwrap_or_default();
            let (name, description) = parse_skill_frontmatter(&content, &slug);
            let enabled = !disabled.contains(&id) && !disabled.contains(&name);
            out.push(ScannedSkill {
                name,
                description,
                path: skill_md,
                enabled,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn parse_skill_frontmatter(raw: &str, fallback_name: &str) -> (String, String) {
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
