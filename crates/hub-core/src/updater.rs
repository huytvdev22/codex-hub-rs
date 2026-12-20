//! Kiểu dữ liệu và logic thuần kiểm tra phiên bản cập nhật từ GitHub Releases.
//! Lưu ý: Bản build hiện tại chưa gắn Tauri updater signing key nên chỉ kiểm tra
//! và hiển thị link tải thủ công minh bạch cho người dùng.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Cấu hình Auto-Updater lưu trong `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterSettings {
    pub channel: String,
    pub auto_check: bool,
    pub ignored_version: Option<String>,
    pub repo: String,
    pub signing_key_configured: bool,
}

impl Default for UpdaterSettings {
    fn default() -> Self {
        Self {
            channel: "stable".to_string(),
            auto_check: true,
            ignored_version: None,
            repo: "huytvdev22/codex-hub-rs".to_string(),
            signing_key_configured: false,
        }
    }
}

/// Kết quả kiểm tra phiên bản mới từ GitHub Releases API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub ignored: bool,
    pub channel: String,
    pub repo: String,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub checked_at_ms: u64,
    pub signing_key_configured: bool,
    pub status_message: String,
}

/// Tách chuỗi semver (`v1.3.0-beta.1` → `(1, 3, 0, true)`).
pub fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, is_prerelease) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, is_prerelease))
}

/// So sánh `latest` có mới hơn `current` theo chuẩn semver thực dụng không.
pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let (Some(cur), Some(lat)) = (parse_semver_tuple(current), parse_semver_tuple(latest)) else {
        return false;
    };
    if (lat.0, lat.1, lat.2) != (cur.0, cur.1, cur.2) {
        return (lat.0, lat.1, lat.2) > (cur.0, cur.1, cur.2);
    }
    // Cùng major.minor.patch: bản stable mới hơn bản prerelease.
    cur.3 && !lat.3
}

/// Phân tích payload JSON từ `https://api.github.com/repos/<owner>/<repo>/releases/latest`
/// (hoặc mảng releases khi ở kênh `beta`).
pub fn parse_github_release_json(
    current_version: &str,
    settings: &UpdaterSettings,
    payload: &Value,
    checked_at_ms: u64,
) -> UpdateCheckResult {
    let allow_prerelease = settings.channel.eq_ignore_ascii_case("beta");
    let release_obj = if let Some(arr) = payload.as_array() {
        arr.iter().find(|item| {
            let is_draft = item.get("draft").and_then(Value::as_bool).unwrap_or(false);
            let is_pre = item
                .get("prerelease")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            !is_draft && (allow_prerelease || !is_pre)
        })
    } else if payload.is_object() {
        let is_pre = payload
            .get("prerelease")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !allow_prerelease && is_pre {
            None
        } else {
            Some(payload)
        }
    } else {
        None
    };

    let latest_version = release_obj
        .and_then(|o| o.get("tag_name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let release_url = release_obj
        .and_then(|o| o.get("html_url"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let release_notes = release_obj
        .and_then(|o| o.get("body"))
        .and_then(Value::as_str)
        .map(|s| s.chars().take(1200).collect::<String>());

    let newer = latest_version
        .as_deref()
        .is_some_and(|lat| is_newer_semver(current_version, lat));
    let ignored = match (
        latest_version.as_deref(),
        settings.ignored_version.as_deref(),
    ) {
        (Some(lat), Some(ign)) => {
            lat.trim_start_matches(['v', 'V']) == ign.trim_start_matches(['v', 'V'])
        }
        _ => false,
    };
    let update_available = newer && !ignored;
    let status_message = if update_available {
        format!(
            "Có phiên bản mới {}. Bản build hiện tại chưa gắn signing key Tauri updater nên vui lòng tải thủ công từ GitHub Releases.",
            latest_version.as_deref().unwrap_or("")
        )
    } else if newer && ignored {
        "Bạn đã bỏ qua phiên bản mới này.".to_string()
    } else if latest_version.is_some() {
        "Bạn đang dùng phiên bản mới nhất.".to_string()
    } else {
        "Chưa có release phù hợp trên kênh đã chọn.".to_string()
    };

    UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version,
        update_available,
        ignored,
        channel: settings.channel.clone(),
        repo: settings.repo.clone(),
        release_url,
        release_notes,
        checked_at_ms,
        signing_key_configured: settings.signing_key_configured,
        status_message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_semver_and_handles_ignored_versions() {
        assert!(is_newer_semver("1.0.0", "v1.3.0"));
        assert!(!is_newer_semver("1.2.0", "1.2.0"));
        assert!(!is_newer_semver("1.3.0", "1.2.9"));
        assert!(is_newer_semver("1.3.0-beta.1", "1.3.0"));

        let settings = UpdaterSettings {
            channel: "stable".into(),
            auto_check: true,
            ignored_version: Some("1.3.0".into()),
            repo: "huytvdev22/codex-hub-rs".into(),
            signing_key_configured: false,
        };
        let payload = json!({
            "tag_name": "v1.3.0",
            "html_url": "https://github.com/huytvdev22/codex-hub-rs/releases/tag/v1.3.0",
            "body": "Release notes"
        });
        let res = parse_github_release_json("1.2.0", &settings, &payload, 1000);
        assert!(res.ignored);
        assert!(!res.update_available);
        assert!(!res.signing_key_configured);

        let mut beta_settings = settings;
        beta_settings.channel = "beta".into();
        beta_settings.ignored_version = None;
        let list = json!([
            {
                "tag_name": "v1.4.0-beta.1",
                "prerelease": true,
                "draft": false,
                "html_url": "https://example.test/beta",
                "body": "Beta"
            }
        ]);
        let beta = parse_github_release_json("1.2.0", &beta_settings, &list, 2000);
        assert!(beta.update_available);
        assert_eq!(beta.latest_version.as_deref(), Some("v1.4.0-beta.1"));
    }
}
