//! Quản lý 3 tệp bộ nhớ dài hạn dạng Markdown (`~/.codex-hub/memory/{profile,preferences,notes}.md`),
//! ghi atomic với quyền `0600` (thư mục `0700`).

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MEMORY_DIR_NAME: &str = "memory";
const MAX_MEMORY_SECTION_CHARS: usize = 3_500;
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

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "notes" => Some(Self::Notes),
            "profile" => Some(Self::Profile),
            "preferences" => Some(Self::Preferences),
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
pub struct MemoryFilesStore {
    memory_dir: PathBuf,
}

impl MemoryFilesStore {
    pub fn new(hub_home: impl AsRef<Path>) -> Self {
        Self {
            memory_dir: hub_home.as_ref().join(MEMORY_DIR_NAME),
        }
    }

    pub fn memory_dir(&self) -> &Path {
        &self.memory_dir
    }

    pub fn file_path(&self, tab: MemoryTab) -> PathBuf {
        self.memory_dir.join(tab.file_name())
    }

    pub fn ensure_scaffold(&self) -> Result<(), HubError> {
        ensure_private_dir(&self.memory_dir)?;
        let defaults = [
            (MemoryTab::Profile, DEFAULT_PROFILE_MD),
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

    /// Trả về phần ghi nhớ để nạp vào instructions khi `notes.md` đã tồn tại
    /// và có nội dung thực (ngoài heading `#` và HTML comment `<!-- ... -->`).
    pub fn build_memory_section(&self) -> Option<String> {
        let notes_path = self.file_path(MemoryTab::Notes);
        if !notes_path.is_file() {
            return None;
        }
        let notes = read_capped(&notes_path);
        if !has_meaningful_markdown_content(&notes) {
            return None;
        }
        let mut sections = Vec::new();
        let profile_path = self.file_path(MemoryTab::Profile);
        if profile_path.is_file() {
            let p = read_capped(&profile_path);
            if has_meaningful_markdown_content(&p) {
                sections.push(p);
            }
        }
        let prefs_path = self.file_path(MemoryTab::Preferences);
        if prefs_path.is_file() {
            let p = read_capped(&prefs_path);
            if has_meaningful_markdown_content(&p) {
                sections.push(p);
            }
        }
        sections.push(notes);
        Some(format!("--- BỘ NHỚ DÀI HẠN ---\n{}", sections.join("\n\n")))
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

        // Notes mặc định chỉ có heading + HTML comment -> không nạp thừa.
        assert!(!has_meaningful_markdown_content(&mem.notes));
        assert!(store.build_memory_section().is_none());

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

        let _ = fs::remove_dir_all(&tmp);
    }
}
