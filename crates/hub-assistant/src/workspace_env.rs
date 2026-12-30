//! Tiện ích môi trường OS, thời gian Việt Nam (UTC+7) và chụp/so sánh trạng thái Git workspace.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const GIT_GROUND_TRUTH_MAX_CHARS: usize = 1_600;
pub(crate) const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

pub(crate) fn clip_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let clipped: String = trimmed.chars().take(max_chars).collect();
    format!("{clipped}...")
}

pub(crate) fn collect_git_ground_truth_for_resume(workspace: &Path) -> Option<String> {
    let status_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["status", "--short"])
        .output()
        .ok()?;
    if !status_out.status.success() {
        return None;
    }
    let status_text = String::from_utf8_lossy(&status_out.stdout)
        .trim()
        .to_string();
    let diff_stat = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["diff", "--stat"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let mut parts = Vec::new();
    if status_text.is_empty() {
        parts.push("git status --short: (clean)".to_string());
    } else {
        parts.push(format!("git status --short:\n{status_text}"));
    }
    if !diff_stat.is_empty() {
        parts.push(format!("git diff --stat:\n{diff_stat}"));
    }
    Some(clip_chars(&parts.join("\n\n"), GIT_GROUND_TRUTH_MAX_CHARS))
}

pub(crate) fn local_os_label() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

pub(crate) fn find_executable_in_path<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for &name in candidates {
            let full = dir.join(name);
            let Ok(meta) = fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            // Trên Windows, bỏ qua stub 0-byte trong Microsoft\WindowsApps.
            if cfg!(windows) && meta.len() == 0 {
                let lower = full.to_string_lossy().to_ascii_lowercase();
                if lower.contains("windowsapps") {
                    continue;
                }
            }
            return Some(name);
        }
    }
    None
}

pub(crate) fn detect_local_script_runtimes_note() -> &'static str {
    static NOTE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NOTE.get_or_init(|| {
        let node_candidates: &[&str] = if cfg!(windows) {
            &["node.exe", "node.cmd"]
        } else {
            &["node"]
        };
        let py_candidates: &[&str] = if cfg!(windows) {
            &["python3.exe", "python.exe"]
        } else {
            &["python3", "python"]
        };
        let has_node = find_executable_in_path(node_candidates).is_some();
        let py_bin = find_executable_in_path(py_candidates);
        match (has_node, py_bin) {
            (true, Some(py)) => {
                let label = py.strip_suffix(".exe").unwrap_or(py);
                format!("Script cục bộ: có sẵn node, {label}.")
            }
            (true, None) => {
                "Script cục bộ: có sẵn node (chưa có Python — ưu tiên Node.js `.mjs` thay vì Python)."
                    .to_string()
            }
            (false, Some(py)) => {
                let label = py.strip_suffix(".exe").unwrap_or(py);
                format!("Script cục bộ: có sẵn {label} (chưa có node).")
            }
            (false, None) => {
                "Script cục bộ: chưa phát hiện node hoặc python trong PATH.".to_string()
            }
        }
    })
}

pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn parse_git_porcelain_path(raw_line: &str) -> Option<(String, String)> {
    if raw_line.len() < 4 {
        return None;
    }
    let code = raw_line[..2].to_string();
    let mut path_part = raw_line[3..].trim().to_string();
    if let Some((_, rhs)) = path_part.split_once(" -> ") {
        path_part = rhs.trim().to_string();
    }
    if path_part.starts_with('"') && path_part.ends_with('"') && path_part.len() >= 2 {
        path_part = path_part[1..path_part.len() - 1].to_string();
    }
    let posix = path_part.replace('\\', "/");
    if posix.is_empty() {
        None
    } else {
        Some((code, posix))
    }
}

fn fingerprint_workspace_file(workspace: &Path, status_code: &str, rel_posix: &str) -> String {
    use std::io::Read;
    let full = workspace.join(rel_posix);
    let Ok(meta) = fs::metadata(&full) else {
        return format!("{status_code}|missing");
    };
    let len = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    if meta.is_file() && len <= 1024 * 1024 {
        if let Ok(file) = fs::File::open(&full) {
            let mut buf = Vec::with_capacity((len as usize).min(512 * 1024));
            if file.take(512 * 1024).read_to_end(&mut buf).is_ok() {
                return format!("{status_code}|{len}|{mtime_nanos}|{:016x}", fnv1a_64(&buf));
            }
        }
    }
    format!("{status_code}|{len}|{mtime_nanos}")
}

/// Chụp nhanh trạng thái dirty/untracked của git repo (kèm fingerprint) trước/sau 1 lượt Assistant.
pub fn capture_workspace_git_snapshot(workspace: &Path) -> Option<HashMap<String, String>> {
    let out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-uall",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some((code, rel)) = parse_git_porcelain_path(line) {
            let fp = fingerprint_workspace_file(workspace, &code, &rel);
            map.insert(rel, fp);
        }
    }
    Some(map)
}

/// Trả về danh sách đường dẫn (POSIX `/`) thực sự thay đổi trong lượt chat vừa xong.
pub fn diff_workspace_git_snapshots(
    before: &HashMap<String, String>,
    after: &HashMap<String, String>,
) -> Vec<String> {
    let mut changed: Vec<String> = after
        .iter()
        .filter(|(path, fp)| before.get(*path) != Some(*fp))
        .map(|(path, _)| path.clone())
        .collect();
    changed.sort();
    changed
}

/// Lấy nhanh nhánh Git và tóm tắt số tệp thay đổi (nếu `workspace` là một git repo).
pub fn collect_git_context_summary(workspace: &Path) -> Option<(String, String)> {
    let branch_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !branch_out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&branch_out.stdout)
        .trim()
        .to_string();
    if branch.is_empty() {
        return None;
    }
    let status_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
        .ok();
    let status_summary = match status_out {
        Some(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let count = text.lines().filter(|l| !l.trim().is_empty()).count();
            if count == 0 {
                "clean".to_string()
            } else {
                format!("{count} modified/untracked files")
            }
        }
        _ => "unknown".to_string(),
    };
    Some((branch, status_summary))
}

pub(crate) fn format_vn_datetime_now() -> String {
    let total_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + VN_UTC_OFFSET_SECS;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hh = secs_of_day / 3_600;
    let mm = (secs_of_day % 3_600) / 60;
    let ss = secs_of_day % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} (Asia/Ho_Chi_Minh)")
}

pub(crate) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
