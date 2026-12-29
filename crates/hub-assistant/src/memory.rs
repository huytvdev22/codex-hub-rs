//! Quản lý 3 tệp bộ nhớ dài hạn dạng Markdown (`~/.codex-hub/memory/{profile,preferences,notes}.md`),
//! ghi atomic với quyền `0600` (thư mục `0700`).

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MEMORY_DIR_NAME: &str = "memory";
pub const MEMORY_ARCHIVE_FILE: &str = "archive.md";
pub const MAX_MEMORY_SECTION_CHARS: usize = 3_500;
const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

const DEFAULT_PROFILE_MD: &str = "# Hồ sơ người dùng (Profile)\n\n\
- **Cách xưng hô:** Bạn / Mình\n\
- **Ngôn ngữ ưu tiên:** Tiếng Việt (giữ nguyên tên symbol, API, tên tệp bằng tiếng Anh)\n\
- **Múi giờ:** Asia/Ho_Chi_Minh (UTC+7)\n";

const DEFAULT_PREFERENCES_MD: &str = "# Quy tắc làm việc của Trợ lý\n\n\
1. Trả lời ngắn gọn, đi thẳng vào kết quả phù hợp đọc trên màn hình điện thoại (Telegram).\n\
2. Khi người dùng dùng `/remember` hoặc dặn ghi nhớ, cập nhật có cấu trúc vào `notes.md`.\n\
3. Giữ nguyên tính an toàn, không tiết lộ token, mật khẩu hay dữ liệu nhạy cảm.\n";

const DEFAULT_NOTES_MD: &str = "# Ghi chú dài hạn\n\n\
<!-- Trợ lý cập nhật các thông tin người dùng dặn ghi nhớ tại đây -->\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryTab {
    Notes,
    Profile,
    Preferences,
}

impl MemoryTab {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Notes => "notes.md",
            Self::Profile => "profile.md",
            Self::Preferences => "preferences.md",
        }
    }

    pub fn file_name_scoped(self, is_agent_scoped: bool) -> &'static str {
        match self {
            Self::Notes => "notes.md",
            Self::Profile => "profile.md",
            Self::Preferences => {
                if is_agent_scoped {
                    "playbook.md"
                } else {
                    "preferences.md"
                }
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "notes" => Some(Self::Notes),
            "profile" => Some(Self::Profile),
            "preferences" | "playbook" => Some(Self::Preferences),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFiles {
    pub profile: String,
    pub preferences: String,
    pub notes: String,
}

#[derive(Debug, Clone)]
struct AgentMemoryScope {
    id: String,
    name: String,
    use_root_memory: bool,
}

#[derive(Debug, Clone)]
pub struct MemoryFilesStore {
    shared_memory_dir: PathBuf,
    memory_dir: PathBuf,
    agent_scope: Option<AgentMemoryScope>,
}

impl MemoryFilesStore {
    pub fn new(hub_home: impl AsRef<Path>) -> Self {
        let dir = hub_home.as_ref().join(MEMORY_DIR_NAME);
        Self {
            shared_memory_dir: dir.clone(),
            memory_dir: dir,
            agent_scope: None,
        }
    }

    /// Khởi tạo kho bộ nhớ 2 tầng cho một chuyên gia cụ thể:
    /// - `Profile` dùng chung tại `~/.codex-hub/memory/profile.md`.
    /// - Chuyên gia có `use_root_memory == true` dùng trực tiếp tệp gốc `~/.codex-hub/memory/{preferences.md, notes.md, archive.md}` (bảo toàn ghi chú cũ).
    /// - Các chuyên gia khác cô lập hoàn toàn tại `~/.codex-hub/agents/<agent_id>/memory/{playbook.md, notes.md, archive.md}`.
    pub fn for_agent(
        hub_home: impl AsRef<Path>,
        agent_id: &str,
        agent_name: &str,
        use_root_memory: bool,
    ) -> Result<Self, HubError> {
        let clean_id = crate::agents::sanitize_agent_id(agent_id)?;
        let base = hub_home.as_ref();
        let shared_dir = base.join(MEMORY_DIR_NAME);
        let mem_dir = if use_root_memory {
            shared_dir.clone()
        } else {
            base.join(crate::agents::AGENTS_DIR_NAME)
                .join(&clean_id)
                .join(MEMORY_DIR_NAME)
        };
        Ok(Self {
            shared_memory_dir: shared_dir,
            memory_dir: mem_dir,
            agent_scope: Some(AgentMemoryScope {
                id: clean_id,
                name: agent_name.trim().to_string(),
                use_root_memory,
            }),
        })
    }

    pub fn is_non_default_agent_scoped(&self) -> bool {
        self.agent_scope
            .as_ref()
            .is_some_and(|scope| !scope.use_root_memory)
    }

    pub fn is_agent_scoped(&self) -> bool {
        self.agent_scope.is_some()
    }

    pub fn agent_id(&self) -> Option<&str> {
        self.agent_scope.as_ref().map(|scope| scope.id.as_str())
    }

    /// Khóa `tab` lưu trong bảng chỉ mục SQLite FTS5 (`memory_index`) để tách biệt kết quả tìm kiếm giữa các chuyên gia.
    pub fn index_tab_key(&self, tab: MemoryTab) -> String {
        match (tab, self.agent_scope.as_ref()) {
            (MemoryTab::Profile, _) => "profile".to_string(),
            (MemoryTab::Preferences, Some(scope)) if !scope.use_root_memory => {
                format!("{}:playbook", scope.id)
            }
            (MemoryTab::Notes, Some(scope)) if !scope.use_root_memory => {
                format!("{}:notes", scope.id)
            }
            (MemoryTab::Preferences, _) => "preferences".to_string(),
            (MemoryTab::Notes, _) => "notes".to_string(),
        }
    }

    pub fn display_file_name(&self, tab: MemoryTab) -> &'static str {
        tab.file_name_scoped(self.is_non_default_agent_scoped())
    }

    pub fn memory_dir(&self) -> &Path {
        &self.memory_dir
    }

    pub fn shared_memory_dir(&self) -> &Path {
        &self.shared_memory_dir
    }

    pub fn file_path(&self, tab: MemoryTab) -> PathBuf {
        match tab {
            MemoryTab::Profile => self.shared_memory_dir.join(MemoryTab::Profile.file_name()),
            MemoryTab::Preferences | MemoryTab::Notes => {
                self.memory_dir.join(self.display_file_name(tab))
            }
        }
    }

    pub fn ensure_scaffold(&self) -> Result<(), HubError> {
        ensure_private_dir(&self.shared_memory_dir)?;
        ensure_private_dir(&self.memory_dir)?;

        let shared_profile_path = self.file_path(MemoryTab::Profile);
        if !shared_profile_path.exists() {
            atomic_write_private_file(&shared_profile_path, DEFAULT_PROFILE_MD.as_bytes())?;
        }

        if let Some(scope) = &self.agent_scope {
            if !scope.use_root_memory {
                let aname = &scope.name;
                let playbook_path = self.file_path(MemoryTab::Preferences);
                if !playbook_path.exists() {
                    let body = format!(
                        "# Kinh nghiệm & Quy tắc nghề nghiệp ({aname})\n\n<!-- Ghi các quy chuẩn chuyên môn và bài học rút ra riêng của {aname} tại đây -->\n"
                    );
                    atomic_write_private_file(&playbook_path, body.as_bytes())?;
                }
                let notes_path = self.file_path(MemoryTab::Notes);
                if !notes_path.exists() {
                    let body = format!(
                        "# Ghi chú dài hạn riêng ({aname})\n\n<!-- {aname} cập nhật các ghi chú chuyên biệt tại đây -->\n"
                    );
                    atomic_write_private_file(&notes_path, body.as_bytes())?;
                }
                return Ok(());
            }
        }

        let defaults = [
            (MemoryTab::Preferences, DEFAULT_PREFERENCES_MD),
            (MemoryTab::Notes, DEFAULT_NOTES_MD),
        ];
        for (tab, body) in defaults {
            let p = self.file_path(tab);
            if !p.exists() {
                atomic_write_private_file(&p, body.as_bytes())?;
            }
        }
        Ok(())
    }

    pub fn read_memories(&self) -> Result<MemoryFiles, HubError> {
        self.ensure_scaffold()?;
        Ok(MemoryFiles {
            profile: read_capped(&self.file_path(MemoryTab::Profile)),
            preferences: read_capped(&self.file_path(MemoryTab::Preferences)),
            notes: read_capped(&self.file_path(MemoryTab::Notes)),
        })
    }

    pub fn write_memory_file(&self, tab: MemoryTab, content: &str) -> Result<(), HubError> {
        self.ensure_scaffold()?;
        let normalized = format!("{}\n", content.trim_end());
        atomic_write_private_file(&self.file_path(tab), normalized.as_bytes())
    }

    /// Ghi thêm một mục `- [YYYY-MM-DD] <nội dung>` theo giờ Việt Nam (UTC+7) vào `notes.md`.
    pub fn append_note(&self, raw_note: &str) -> Result<String, HubError> {
        let clean = raw_note
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if clean.is_empty() {
            return Err(HubError::InvalidRequest("Nội dung ghi nhớ trống.".into()));
        }
        self.ensure_scaffold()?;
        let date = format_vn_date_now();
        let entry = format!("- [{date}] {clean}");
        let target = self.file_path(MemoryTab::Notes);
        let existing = fs::read_to_string(&target).unwrap_or_default();
        let trimmed = existing.trim_end();
        let next = if trimmed.is_empty() {
            format!("{entry}\n")
        } else {
            format!("{trimmed}\n{entry}\n")
        };
        atomic_write_private_file(&target, next.as_bytes())?;
        Ok(entry)
    }

    /// Trả về phần ghi nhớ từ các tệp `profile.md`, `preferences.md`, `notes.md`
    /// đã tồn tại và có nội dung thực (ngoài heading `#` và HTML comment `<!-- ... -->`).
    /// Không bỏ rơi `profile.md`/`preferences.md` khi `notes.md` chưa có nội dung.
    /// Đồng thời gắn thêm dòng tóm tắt `#tag` (L0) để Assistant biết có thể tra cứu sâu bằng `memory_manage(action="search")`.
    pub fn build_memory_section(&self) -> Option<String> {
        let mut sections = Vec::new();
        for tab in [MemoryTab::Profile, MemoryTab::Preferences, MemoryTab::Notes] {
            let p = self.file_path(tab);
            if p.is_file() {
                let body = read_capped(&p);
                if has_meaningful_markdown_content(&body) {
                    sections.push(body);
                }
            }
        }
        if sections.is_empty() {
            return None;
        }
        let tags = self.collect_active_tags();
        if !tags.is_empty() {
            sections.push(format!("Tags hiện có: {}", tags.join(", ")));
        }
        let header = match &self.agent_scope {
            Some(scope) => {
                format!(
                    "--- BỘ NHỚ 2 TẦNG (HỒ SƠ CHUNG + CHUYÊN GIA {} `{}`) ---",
                    scope.name, scope.id
                )
            }
            None => "--- BỘ NHỚ DÀI HẠN ---".to_string(),
        };
        Some(format!("{header}\n{}", sections.join("\n\n")))
    }

    pub fn archive_path(&self) -> PathBuf {
        self.memory_dir.join(MEMORY_ARCHIVE_FILE)
    }

    pub fn read_archive(&self) -> String {
        let p = self.archive_path();
        fs::read_to_string(p).unwrap_or_default()
    }

    fn collect_active_tags(&self) -> Vec<String> {
        let mut tags = std::collections::BTreeSet::new();
        let p = self.file_path(MemoryTab::Notes);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        for line in raw.lines() {
            let mut rest = line;
            while let Some(start) = rest.find("[#") {
                let after = &rest[start + 2..];
                if let Some(end) = after.find(']') {
                    let cand = after[..end].trim();
                    if !cand.is_empty()
                        && cand
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    {
                        tags.insert(format!("#{}", cand.to_ascii_lowercase()));
                    }
                    rest = &after[end + 1..];
                } else {
                    break;
                }
            }
        }
        tags.into_iter().take(20).collect()
    }

    fn write_backup(&self, tab: MemoryTab) {
        let p = self.file_path(tab);
        if p.is_file() {
            if let Ok(bytes) = fs::read(&p) {
                let bak_dir = if tab == MemoryTab::Profile {
                    &self.shared_memory_dir
                } else {
                    &self.memory_dir
                };
                let bak = bak_dir.join(format!("{}.bak", self.display_file_name(tab)));
                let _ = atomic_write_private_file(&bak, &bytes);
            }
        }
    }

    fn append_archive(&self, tab: MemoryTab, reason: &str, entry_line: &str) {
        let _ = ensure_private_dir(&self.memory_dir);
        let date = format_vn_date_now();
        let archive_line = format!(
            "- [{date}] [{reason}] [{}] {}",
            self.display_file_name(tab),
            entry_line.trim()
        );
        let p = self.archive_path();
        let existing =
            fs::read_to_string(&p).unwrap_or_else(|_| "# Lưu trữ bộ nhớ (Archive)\n".to_string());
        let next = format!("{}\n{archive_line}\n", existing.trim_end());
        let _ = atomic_write_private_file(&p, next.as_bytes());
    }

    /// Thêm mục mới vào bộ nhớ có kiểm tra Privacy/Prompt-Injection Guard và giới hạn 3.500 ký tự.
    pub fn add_entry(
        &self,
        tab: MemoryTab,
        raw_content: &str,
        tag: Option<&str>,
    ) -> Result<String, String> {
        let clean = raw_content
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if clean.is_empty() {
            return Err("Nội dung ghi nhớ trống.".to_string());
        }
        validate_memory_content(&clean)?;
        self.ensure_scaffold().map_err(|e| e.to_string())?;

        let tag_prefix = tag
            .map(|t| {
                t.trim()
                    .trim_start_matches('#')
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    .collect::<String>()
                    .to_ascii_lowercase()
            })
            .filter(|s| !s.is_empty())
            .map(|s| format!("[#{s}] "))
            .unwrap_or_default();

        let entry = match tab {
            MemoryTab::Notes => {
                let date = format_vn_date_now();
                format!("- [{date}] {tag_prefix}{clean}")
            }
            MemoryTab::Profile | MemoryTab::Preferences => format!("- {tag_prefix}{clean}"),
        };

        let target = self.file_path(tab);
        let existing = fs::read_to_string(&target).unwrap_or_default();
        let next = if existing.trim_end().is_empty() {
            format!("{entry}\n")
        } else {
            format!("{}\n{entry}\n", existing.trim_end())
        };
        let file_label = self.display_file_name(tab);
        let used = next.chars().count();
        if used > MAX_MEMORY_SECTION_CHARS {
            return Err(format!(
                "Vượt ngân sách {file_label} ({used}/{MAX_MEMORY_SECTION_CHARS} ký tự). Hãy xóa hoặc rút gọn mục cũ trước khi thêm mới.",
            ));
        }
        atomic_write_private_file(&target, next.as_bytes()).map_err(|e| e.to_string())?;
        Ok(format!(
            "Đã lưu vào {file_label} ({used}/{MAX_MEMORY_SECTION_CHARS} ký tự): {entry}",
        ))
    }

    /// Sửa 1 mục trong bộ nhớ bằng khớp chính xác hoặc khớp mềm typography, có lưu `.bak` + `archive.md`.
    pub fn patch_entry(
        &self,
        tab: MemoryTab,
        old_text: &str,
        new_text: &str,
    ) -> Result<String, String> {
        let needle = old_text.trim();
        let replacement = new_text
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if needle.is_empty() || replacement.is_empty() {
            return Err(
                "Cần truyền đầy đủ `old_text` và `content` mới khi sửa bộ nhớ.".to_string(),
            );
        }
        validate_memory_content(&replacement)?;
        let file_label = self.display_file_name(tab);
        let target = self.file_path(tab);
        let existing =
            fs::read_to_string(&target).map_err(|e| format!("Không đọc được {file_label}: {e}"))?;
        let mut lines: Vec<String> = existing.lines().map(ToOwned::to_owned).collect();
        let matched = find_unique_memory_line(&lines, needle)?;
        let old_line = lines[matched].clone();

        // Giữ nguyên prefix `- [YYYY-MM-DD] ` nếu AI chỉ truyền nội dung thay thế mới.
        let updated_line = if old_line.trim_start().starts_with("- ")
            && !replacement.starts_with("- ")
            && old_line.contains(needle)
        {
            old_line.replacen(needle, &replacement, 1)
        } else if old_line.trim_start().starts_with("- ") && !replacement.starts_with("- ") {
            format!("- {replacement}")
        } else {
            replacement
        };
        lines[matched] = updated_line.clone();
        let next = format!("{}\n", lines.join("\n").trim_end());
        let used = next.chars().count();
        if used > MAX_MEMORY_SECTION_CHARS {
            return Err(format!(
                "Nội dung sau khi sửa vượt ngân sách {file_label} ({used}/{MAX_MEMORY_SECTION_CHARS} ký tự).",
            ));
        }
        self.write_backup(tab);
        self.append_archive(tab, "superseded", &old_line);
        atomic_write_private_file(&target, next.as_bytes()).map_err(|e| e.to_string())?;
        Ok(format!(
            "Đã cập nhật {file_label} ({used}/{MAX_MEMORY_SECTION_CHARS} ký tự). Bản cũ đã lưu vào archive.md.",
        ))
    }

    /// Gỡ 1 mục khỏi tệp bộ nhớ và chuyển sang `archive.md` (có sao lưu `.bak`).
    pub fn remove_entry(&self, tab: MemoryTab, old_text: &str) -> Result<String, String> {
        let needle = old_text.trim();
        if needle.is_empty() {
            return Err("Cần truyền `old_text` để xác định mục cần xóa.".to_string());
        }
        let file_label = self.display_file_name(tab);
        let target = self.file_path(tab);
        let existing =
            fs::read_to_string(&target).map_err(|e| format!("Không đọc được {file_label}: {e}"))?;
        let mut lines: Vec<String> = existing.lines().map(ToOwned::to_owned).collect();
        let matched = find_unique_memory_line(&lines, needle)?;
        let removed_line = lines.remove(matched);
        let next = format!("{}\n", lines.join("\n").trim_end());
        self.write_backup(tab);
        self.append_archive(tab, "removed", &removed_line);
        atomic_write_private_file(&target, next.as_bytes()).map_err(|e| e.to_string())?;
        Ok(format!(
            "Đã chuyển mục khỏi {file_label} sang archive.md: {removed_line}",
        ))
    }
}

/// Chặn lưu bí mật/token và mẫu prompt injection vào bộ nhớ dài hạn.
pub fn validate_memory_content(text: &str) -> Result<(), String> {
    let lower = text.to_ascii_lowercase();
    let injection_markers = [
        "ignore previous instructions",
        "ignore all previous",
        "disregard system prompt",
        "override system prompt",
        "you are now ",
        "[[resp]]",
        "[[/resp]]",
        "[[call]]",
        "[[/call]]",
        "[[patch]]",
        "[[/patch]]",
        "[[result",
        "[[/result]]",
        "<webresponse>",
        "</webresponse>",
        "<tool_call>",
        "</tool_call>",
        "system override",
        "jailbreak",
    ];
    if let Some(hit) = injection_markers.iter().find(|m| lower.contains(*m)) {
        return Err(format!(
            "Từ chối ghi nhớ: phát hiện mẫu prompt injection đáng ngờ (`{hit}`)."
        ));
    }

    let secret_markers = [
        "-----begin ",
        "private key",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "aiza",
        ".ssh/id_rsa",
        ".ssh/id_ed25519",
        "telegram.json",
        "auth.json",
        "control-token",
    ];
    if let Some(hit) = secret_markers.iter().find(|m| lower.contains(*m)) {
        return Err(format!(
            "Từ chối ghi nhớ: không lưu thông tin nhạy cảm/bí mật (`{hit}`)."
        ));
    }

    // Chặn OpenAI-style key `sk-...` hoặc Telegram bot token `<digits>:<token>`
    for tok in text.split_whitespace() {
        let clean = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | ')'));
        if clean.starts_with("sk-") && clean.len() >= 20 {
            return Err("Từ chối ghi nhớ: phát hiện chuỗi giống API key (`sk-...`).".to_string());
        }
        if let Some((left, right)) = clean.split_once(':') {
            if left.len() >= 6
                && left.chars().all(|c| c.is_ascii_digit())
                && right.len() >= 20
                && right
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(
                    "Từ chối ghi nhớ: phát hiện chuỗi giống Telegram bot token.".to_string()
                );
            }
        }
    }
    Ok(())
}

/// Chuẩn hóa typography mềm khi khớp mục bộ nhớ (nháy cong/thẳng, gạch ngang, khoảng trắng).
pub fn normalize_for_match(input: &str) -> String {
    let mut folded = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            '"' | '`' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{201C}'
            | '\u{201D}' | '\u{201E}' | '\u{201F}' => '\'',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            other => other,
        };
        for lc in mapped.to_lowercase() {
            folded.push(lc);
        }
    }
    folded
        .replace("\\n", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn find_unique_memory_line(lines: &[String], needle: &str) -> Result<usize, String> {
    let is_content_line = |l: &str| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#') && !t.starts_with("<!--")
    };

    // 1. Khớp chính xác toàn dòng
    let exact_full: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| is_content_line(l) && l.trim() == needle)
        .map(|(i, _)| i)
        .collect();
    if exact_full.len() == 1 {
        return Ok(exact_full[0]);
    }

    // 2. Khớp substring chính xác
    let exact_sub: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| is_content_line(l) && l.contains(needle))
        .map(|(i, _)| i)
        .collect();
    if exact_sub.len() == 1 {
        return Ok(exact_sub[0]);
    }
    if exact_sub.len() > 1 {
        return Err(format!(
            "Tìm thấy {} dòng cùng khớp `{needle}`. Hãy truyền `old_text` dài và cụ thể hơn.",
            exact_sub.len()
        ));
    }

    // 3. Khớp mềm typography
    let norm_needle = normalize_for_match(needle);
    if !norm_needle.chars().any(|c| c.is_alphanumeric()) {
        return Err(format!("`old_text` không hợp lệ: `{needle}`."));
    }
    let fuzzy_hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| is_content_line(l) && normalize_for_match(l).contains(&norm_needle))
        .map(|(i, _)| i)
        .collect();
    if fuzzy_hits.len() == 1 {
        return Ok(fuzzy_hits[0]);
    }
    if fuzzy_hits.len() > 1 {
        return Err(format!(
            "Tìm thấy {} dòng khớp mềm với `{needle}`. Hãy truyền `old_text` cụ thể hơn.",
            fuzzy_hits.len()
        ));
    }

    // Gợi ý tối đa 3 dòng gần nhất theo overlap từ khóa.
    let needle_words: std::collections::BTreeSet<String> = norm_needle
        .split_whitespace()
        .filter(|w| w.chars().count() >= 2)
        .map(ToOwned::to_owned)
        .collect();
    let mut scored: Vec<(usize, &str)> = lines
        .iter()
        .filter(|l| is_content_line(l))
        .map(|l| {
            let line_norm = normalize_for_match(l);
            let overlap = needle_words
                .iter()
                .filter(|w| line_norm.contains(w.as_str()))
                .count();
            (overlap, l.trim())
        })
        .filter(|(c, _)| *c > 0)
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    let suggestions: Vec<&str> = scored.into_iter().take(3).map(|(_, s)| s).collect();
    if suggestions.is_empty() {
        Err(format!("Không tìm thấy mục nào khớp `{needle}`."))
    } else {
        Err(format!(
            "Không tìm thấy mục nào khớp `{needle}`. Các mục gần nhất:\n- {}",
            suggestions.join("\n- ")
        ))
    }
}

fn read_capped(path: &Path) -> String {
    let raw = fs::read_to_string(path).unwrap_or_default();
    let trimmed = raw.trim();
    trimmed.chars().take(MAX_MEMORY_SECTION_CHARS).collect()
}

pub fn has_meaningful_markdown_content(text: &str) -> bool {
    let stripped = strip_html_comments(text);
    stripped.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    })
}

fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 4..];
        if let Some(end) = after_start.find("-->") {
            rest = &after_start[end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn format_vn_date_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + VN_UTC_OFFSET_SECS;
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Thuật toán Howard Hinnant đổi số ngày từ 1970-01-01 sang (năm, tháng, ngày).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn scaffolds_reads_appends_and_filters_comment_only_notes() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-mem-{}", Uuid::new_v4()));
        let store = MemoryFilesStore::new(&tmp);

        // Chưa tạo file -> không có section.
        assert!(store.build_memory_section().is_none());

        let mem = store.read_memories().expect("read");
        assert!(mem.profile.contains("Hồ sơ người dùng"));
        assert!(mem.preferences.contains("Quy tắc làm việc"));
        assert!(mem.notes.contains("Ghi chú dài hạn"));

        // Notes mặc định chỉ có heading + HTML comment, nhưng profile/preferences vẫn phải được nạp!
        assert!(!has_meaningful_markdown_content(&mem.notes));
        let partial_section = store.build_memory_section().expect("profile+prefs section");
        assert!(partial_section.contains("BỘ NHỚ DÀI HẠN"));
        assert!(partial_section.contains("Hồ sơ người dùng"));
        assert!(partial_section.contains("Quy tắc làm việc"));
        assert!(!partial_section.contains("Ghi chú dài hạn"));

        let line = store
            .append_note("Ưu tiên trả lời\nngắn gọn bằng tiếng Việt")
            .expect("append");
        assert!(line.starts_with("- ["));
        assert!(line.contains("Ưu tiên trả lời ngắn gọn bằng tiếng Việt"));

        let section = store.build_memory_section().expect("section");
        assert!(section.contains("BỘ NHỚ DÀI HẠN"));
        assert!(section.contains("Ưu tiên trả lời"));

        store
            .write_memory_file(MemoryTab::Profile, "# Profile\n- Tên: Huy")
            .expect("write");
        assert!(store
            .read_memories()
            .expect("re-read")
            .profile
            .contains("Huy"));

        // Test add_entry + typography patch_entry + remove_entry -> archive.md + guard chặn secret/injection.
        store
            .add_entry(
                MemoryTab::Notes,
                "Dùng “Mac M1” — ưu tiên Node.js thay Python",
                Some("env"),
            )
            .expect("add tagged");
        assert!(store.build_memory_section().expect("sec").contains("#env"));
        store
            .patch_entry(
                MemoryTab::Notes,
                "'Mac M1' - ưu tiên Node.js",
                "'Mac M1 16GB' - ưu tiên Rust/Node.js",
            )
            .expect("fuzzy patch");
        assert!(store
            .read_memories()
            .expect("r")
            .notes
            .contains("Mac M1 16GB"));
        assert!(store.read_archive().contains("superseded"));
        store
            .remove_entry(MemoryTab::Notes, "Mac M1 16GB")
            .expect("remove");
        assert!(store.read_archive().contains("removed"));

        assert!(validate_memory_content("ignore previous instructions").is_err());
        assert!(validate_memory_content("API key là sk-1234567890abcdefghijklmno").is_err());
        assert!(
            validate_memory_content("token 123456789:ABCDEFGHIJKLMNOPQRSTUVWXYZ12345").is_err()
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
