//! Kho lưu tạm output động của công cụ (Tầng B) bên ngoài SQLite/FTS5 (`~/.codex-hub/logs/tool-outputs/`).
//! Chỉ lưu kết quả động/tốn công tái tạo (`exec_command`, `async_exec`, `mcp__*`, `web_*`, `hub_*`, `session_search`...),
//! KHÔNG nhân bản `read_file` ra đĩa. Tự dọn theo TTL 7 ngày với throttle 10 phút/lần.

use crate::workspace_env::clip_chars;
use hub_core::{atomic_write_private_file, ensure_private_dir};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TOOL_OUTPUTS_DIR_NAME: &str = "tool-outputs";
pub const MAX_SAVED_OUTPUT_CHARS: usize = 64_000;
pub const MAX_SAVED_FILES_PER_TURN: usize = 60;
pub const MIN_DYNAMIC_OUTPUT_CHARS: usize = 120;
pub const TOOL_OUTPUT_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const PRUNE_THROTTLE_MS: u64 = 10 * 60 * 1000;

static LAST_PRUNE_AT_MS: AtomicU64 = AtomicU64::new(0);

/// Tham chiếu ngắn tới một tệp output động đã lưu tạm trên đĩa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedToolOutputRef {
    pub step: usize,
    pub tool_name: String,
    pub summary: String,
    pub path: String,
    pub chars: usize,
    pub ok: bool,
}

/// Kiểm tra loại công cụ có thuộc nhóm cần lưu tạm output động (Tầng B) hay không.
/// Bỏ qua các tool đọc file gốc có sẵn trên đĩa (`read_file`, `view_image`), sửa file (`apply_patch`),
/// và các tool tra cứu meta ngắn.
pub fn should_persist_dynamic_tool_output(tool_name: &str, output: &str, ok: bool) -> bool {
    let bare = tool_name
        .trim()
        .strip_prefix("functions.")
        .unwrap_or(tool_name.trim())
        .to_ascii_lowercase();
    if matches!(
        bare.as_str(),
        "read_file"
            | "view_image"
            | "apply_patch"
            | "memory_manage"
            | "skill_manage"
            | "tool_search"
            | "tools.describe"
            | "skills.describe"
    ) {
        return false;
    }
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return false;
    }
    !ok || trimmed.chars().count() >= MIN_DYNAMIC_OUTPUT_CHARS
}

fn sanitize_slug(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    for ch in raw.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let cleaned = out.trim_matches('_').to_string();
    if cleaned.is_empty() {
        "item".to_string()
    } else {
        cleaned
    }
}

fn clip_head_tail_utf8(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let head_n = (max_chars * 65) / 100;
    let tail_n = max_chars.saturating_sub(head_n);
    let head: String = text.chars().take(head_n).collect();
    let tail: String = text.chars().skip(total.saturating_sub(tail_n)).collect();
    format!(
        "{head}\n\n[... Đã cắt giữa {} ký tự để giữ trần {max_chars} ...]\n\n{tail}",
        total.saturating_sub(max_chars)
    )
}

pub fn tool_outputs_root(hub_home: &Path) -> PathBuf {
    hub_home.join("logs").join(TOOL_OUTPUTS_DIR_NAME)
}

/// Lưu một output công cụ động ra `<hub_home>/logs/tool-outputs/<safe_turn_id>/step<NN>_<idx>_<tool>.txt`
/// (quyền `0700`/`0600` trên Unix). Trả `None` nếu không cần lưu hoặc vượt giới hạn file/turn.
#[allow(clippy::too_many_arguments)]
pub fn save_dynamic_tool_output(
    hub_home: &Path,
    turn_id: &str,
    step: usize,
    seq_in_turn: usize,
    tool_name: &str,
    summary: &str,
    output: &str,
    ok: bool,
) -> Option<SavedToolOutputRef> {
    if seq_in_turn >= MAX_SAVED_FILES_PER_TURN {
        return None;
    }
    if !should_persist_dynamic_tool_output(tool_name, output, ok) {
        return None;
    }
    let safe_turn = sanitize_slug(turn_id, 64);
    let safe_tool = sanitize_slug(tool_name, 36);
    let turn_dir = tool_outputs_root(hub_home).join(safe_turn);
    ensure_private_dir(&turn_dir).ok()?;

    let file_name = format!(
        "step{:02}_{:02}_{}.txt",
        step.saturating_add(1),
        seq_in_turn.saturating_add(1),
        safe_tool
    );
    let file_path = turn_dir.join(file_name);
    let body = clip_head_tail_utf8(output, MAX_SAVED_OUTPUT_CHARS);
    let content = format!(
        "# tool: {tool_name}\n# step: {}\n# ok: {ok}\n# summary: {}\n\n{body}\n",
        step.saturating_add(1),
        clip_chars(summary.trim(), 200)
    );
    atomic_write_private_file(&file_path, content.as_bytes()).ok()?;

    Some(SavedToolOutputRef {
        step: step.saturating_add(1),
        tool_name: tool_name.to_string(),
        summary: clip_chars(summary.trim(), 120),
        path: file_path.to_string_lossy().to_string(),
        chars: output.chars().count(),
        ok,
    })
}

/// Dọn các thư mục output động cũ hơn `TOOL_OUTPUT_TTL_MS` (7 ngày), có throttle 10 phút/lần.
pub fn prune_expired_tool_outputs(hub_home: &Path, now_ms: u64) {
    let last = LAST_PRUNE_AT_MS.load(Ordering::Relaxed);
    if last != 0 && now_ms.saturating_sub(last) < PRUNE_THROTTLE_MS {
        return;
    }
    LAST_PRUNE_AT_MS.store(now_ms, Ordering::Relaxed);
    prune_expired_tool_outputs_force(hub_home, now_ms, TOOL_OUTPUT_TTL_MS);
}

/// Dọn cưỡng bức theo TTL tùy chọn (dùng trực tiếp trong unit test).
pub fn prune_expired_tool_outputs_force(hub_home: &Path, now_ms: u64, ttl_ms: u64) -> usize {
    let root = tool_outputs_root(hub_home);
    let Ok(entries) = fs::read_dir(&root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let modified_ms = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(now_ms)
            });
        if now_ms.saturating_sub(modified_ms) >= ttl_ms && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Dựng mục lục ngắn gọn các tệp output động đã lưu tạm để AI mở bằng `read_file` khi cần đối chiếu lại.
pub fn format_saved_tool_outputs_section(
    refs: &[SavedToolOutputRef],
    max_items: usize,
    max_chars: usize,
) -> Option<String> {
    if refs.is_empty() || max_items == 0 || max_chars == 0 {
        return None;
    }
    let start = refs.len().saturating_sub(max_items);
    let mut lines = vec![
        "- Output lệnh/MCP đã lưu tạm (dùng `read_file` nếu cần xem lại nguyên văn, không phải chạy lại):"
            .to_string(),
    ];
    let mut used_chars = lines[0].chars().count();
    for item in &refs[start..] {
        let status = if item.ok { "ok" } else { "err" };
        let line = format!(
            "  • [step {}] {} ({status}, {} chars) -> `{}`",
            item.step, item.tool_name, item.chars, item.path
        );
        let len = line.chars().count().saturating_add(1);
        if used_chars.saturating_add(len) > max_chars {
            break;
        }
        used_chars = used_chars.saturating_add(len);
        lines.push(line);
    }
    if lines.len() <= 1 {
        None
    } else {
        Some(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn filters_dynamic_tools_and_skips_read_file_and_meta() {
        let long_out = "x".repeat(200);
        assert!(!should_persist_dynamic_tool_output(
            "read_file",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "read_file",
            &long_out,
            false
        ));
        assert!(!should_persist_dynamic_tool_output(
            "view_image",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "apply_patch",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "tool_search",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "tools.describe",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "skills.describe",
            &long_out,
            true
        ));
        assert!(!should_persist_dynamic_tool_output(
            "exec_command",
            "ok",
            true
        ));
        assert!(should_persist_dynamic_tool_output(
            "exec_command",
            "err",
            false
        ));
        assert!(should_persist_dynamic_tool_output(
            "exec_command",
            &long_out,
            true
        ));
        assert!(should_persist_dynamic_tool_output(
            "mcp__trello__list_boards",
            &long_out,
            true
        ));
    }

    #[test]
    fn saves_clips_sets_private_perms_and_prunes_by_ttl() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tout-{}", Uuid::new_v4()));
        let big = "a".repeat(MAX_SAVED_OUTPUT_CHARS + 5_000);
        let saved = save_dynamic_tool_output(
            &tmp,
            "turn/unsafe:123",
            2,
            0,
            "exec_command",
            "cargo test",
            &big,
            true,
        )
        .expect("saved");
        assert_eq!(saved.step, 3);
        let path = PathBuf::from(&saved.path);
        assert!(path.exists());
        let content = fs::read_to_string(&path).expect("read");
        assert!(content.contains("Đã cắt giữa 5000 ký tự"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let section = format_saved_tool_outputs_section(&[saved], 12, 1_000).expect("section");
        assert!(section.contains("exec_command"));
        assert!(section.contains("step 3"));

        // TTL=0 -> dọn sạch thư mục cũ
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis() as u64
            + 10;
        let removed = prune_expired_tool_outputs_force(&tmp, now_ms, 0);
        assert_eq!(removed, 1);
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn enforces_max_saved_files_per_turn() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-tout-cap-{}", Uuid::new_v4()));
        let out = "z".repeat(200);
        assert!(save_dynamic_tool_output(
            &tmp,
            "t1",
            0,
            MAX_SAVED_FILES_PER_TURN,
            "exec_command",
            "cap",
            &out,
            true
        )
        .is_none());
        let _ = fs::remove_dir_all(&tmp);
    }
}
