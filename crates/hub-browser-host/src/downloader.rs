//! Bộ tải tự động *Chrome for Testing* đa nền tảng vào `~/.codex-hub/browser/`
//! làm fallback khi máy chưa có sẵn Google Chrome / Edge / Brave / Chromium.

use crate::locator::{BrowserKind, DetectedBrowser};
use futures_util::StreamExt;
use hub_core::{ensure_private_dir, HubError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;
use zip::ZipArchive;

/// Endpoint JSON chính thức từ Google Chrome Labs.
pub const CFT_JSON_ENDPOINT: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";

/// Nền tảng *Chrome for Testing* được hỗ trợ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CftPlatform {
    MacArm64,
    MacX64,
    Win64,
    Linux64,
}

impl CftPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            CftPlatform::MacArm64 => "mac-arm64",
            CftPlatform::MacX64 => "mac-x64",
            CftPlatform::Win64 => "win64",
            CftPlatform::Linux64 => "linux64",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mac-arm64" => Some(CftPlatform::MacArm64),
            "mac-x64" => Some(CftPlatform::MacX64),
            "win64" => Some(CftPlatform::Win64),
            "linux64" => Some(CftPlatform::Linux64),
            _ => None,
        }
    }

    pub fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(CftPlatform::MacArm64),
            ("macos", "x86_64") => Some(CftPlatform::MacX64),
            ("windows", "x86_64" | "aarch64") => Some(CftPlatform::Win64),
            ("linux", "x86_64") => Some(CftPlatform::Linux64),
            _ => None,
        }
    }

    /// Tên thư mục gốc bên trong file zip giải nén.
    pub fn archive_root_dir(self) -> &'static str {
        match self {
            CftPlatform::MacArm64 => "chrome-mac-arm64",
            CftPlatform::MacX64 => "chrome-mac-x64",
            CftPlatform::Win64 => "chrome-win64",
            CftPlatform::Linux64 => "chrome-linux64",
        }
    }

    /// Đường dẫn thực thi tương đối dưới `<hub_home>/browser/`.
    pub fn expected_relative_binary_path(self) -> &'static str {
        match self {
            CftPlatform::MacArm64 => {
                "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
            }
            CftPlatform::MacX64 => {
                "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
            }
            CftPlatform::Win64 => "chrome-win64/chrome.exe",
            CftPlatform::Linux64 => "chrome-linux64/chrome",
        }
    }
}

/// Thông tin tải xuống bản Stable của *Chrome for Testing*.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CftDownloadInfo {
    pub version: String,
    pub platform: CftPlatform,
    pub url: String,
}

/// Phân tích JSON từ endpoint `last-known-good-versions-with-downloads.json`.
pub fn parse_cft_stable_download(
    json_bytes: &[u8],
    platform: CftPlatform,
) -> Result<CftDownloadInfo, HubError> {
    let root: Value = serde_json::from_slice(json_bytes).map_err(|e| {
        HubError::Upstream(format!(
            "Phản hồi Chrome for Testing JSON không hợp lệ: {e}"
        ))
    })?;
    let stable = root
        .get("channels")
        .and_then(|c| c.get("Stable"))
        .ok_or_else(|| HubError::Upstream("JSON thiếu channels.Stable".into()))?;
    let version = stable
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| HubError::Upstream("JSON thiếu channels.Stable.version".into()))?
        .to_string();
    let downloads = stable
        .get("downloads")
        .and_then(|d| d.get("chrome"))
        .and_then(Value::as_array)
        .ok_or_else(|| HubError::Upstream("JSON thiếu channels.Stable.downloads.chrome".into()))?;

    let target = platform.as_str();
    let url = downloads
        .iter()
        .find(|item| item.get("platform").and_then(Value::as_str) == Some(target))
        .and_then(|item| item.get("url"))
        .and_then(Value::as_str)
        .ok_or_else(|| HubError::BrowserNotFound {
            message: format!("Không có bản Chrome for Testing cho nền tảng '{target}'"),
        })?
        .to_string();

    Ok(CftDownloadInfo {
        version,
        platform,
        url,
    })
}

/// Giải nén file zip an toàn: chống zip-slip, bảo toàn quyền thực thi và symlink trên Unix.
pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<(), HubError> {
    fs::create_dir_all(dest_dir)?;
    let dest_canonical = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| HubError::Upstream(format!("Không mở được file zip: {e}")))?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| HubError::Upstream(format!("Lỗi đọc entry #{idx} trong zip: {e}")))?;

        let raw_name = entry.name().to_string();
        let rel_path = sanitize_zip_entry_path(&raw_name)?;
        let out_path = dest_canonical.join(&rel_path);
        if !out_path.starts_with(&dest_canonical) {
            return Err(HubError::InvalidRequest(format!(
                "Phát hiện zip-slip tại entry: {raw_name}"
            )));
        }

        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        #[cfg(unix)]
        let unix_mode = entry.unix_mode();

        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            if (mode & 0o170000) == 0o120000 {
                use std::io::Read;
                let mut target_buf = String::new();
                entry.read_to_string(&mut target_buf)?;
                let target_path = Path::new(target_buf.trim());
                if target_path.is_absolute() {
                    return Err(HubError::InvalidRequest(format!(
                        "Từ chối symlink tuyệt đối trong zip: {raw_name} -> {}",
                        target_path.display()
                    )));
                }
                let parent = out_path.parent().unwrap_or(&dest_canonical);
                let resolved_target = normalize_lexical(&parent.join(target_path));
                if !resolved_target.starts_with(&dest_canonical) {
                    return Err(HubError::InvalidRequest(format!(
                        "Từ chối symlink thoát khỏi thư mục đích: {raw_name} -> {}",
                        target_path.display()
                    )));
                }
                if out_path.exists() || out_path.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&out_path);
                }
                std::os::unix::fs::symlink(target_path, &out_path)?;
                continue;
            }
        }

        let mut out_file = File::create(&out_path)?;
        io::copy(&mut entry, &mut out_file)?;
        out_file.flush()?;

        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            use std::os::unix::fs::PermissionsExt;
            let perm_bits = mode & 0o777;
            if perm_bits != 0 {
                fs::set_permissions(&out_path, fs::Permissions::from_mode(perm_bits))?;
            }
        }
    }

    Ok(())
}

fn sanitize_zip_entry_path(raw: &str) -> Result<PathBuf, HubError> {
    let mut clean = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(HubError::InvalidRequest(format!(
                    "Đường dẫn không an toàn trong file zip: {raw}"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(HubError::InvalidRequest(
            "Entry trong file zip có đường dẫn rỗng".to_string(),
        ));
    }
    Ok(clean)
}

#[cfg(unix)]
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Tải và cài đặt *Chrome for Testing* vào `<hub_home>/browser/chrome-<platform>/`.
pub async fn download_chrome_for_testing<F>(
    hub_home: &Path,
    platform: CftPlatform,
    mut on_progress: F,
) -> Result<DetectedBrowser, HubError>
where
    F: FnMut(u64, Option<u64>),
{
    let browser_root = hub_home.join("browser");
    ensure_private_dir(&browser_root)?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| HubError::Internal(format!("Không tạo được HTTP client: {e}")))?;

    let meta_bytes = client
        .get(CFT_JSON_ENDPOINT)
        .send()
        .await
        .map_err(|e| {
            HubError::Upstream(format!("Không tải được metadata Chrome for Testing: {e}"))
        })?
        .error_for_status()
        .map_err(|e| HubError::Upstream(format!("HTTP lỗi khi tải metadata CfT: {e}")))?
        .bytes()
        .await
        .map_err(|e| HubError::Upstream(format!("Lỗi đọc body metadata CfT: {e}")))?;

    let info = parse_cft_stable_download(&meta_bytes, platform)?;

    let work_dir = browser_root.join(format!(".tmp-{}", Uuid::new_v4()));
    ensure_private_dir(&work_dir)?;
    let _cleanup = TempDirGuard(work_dir.clone());

    let zip_path = work_dir.join("chrome.zip");
    let response = client
        .get(&info.url)
        .send()
        .await
        .map_err(|e| HubError::Upstream(format!("Không tải được gói CfT: {e}")))?
        .error_for_status()
        .map_err(|e| HubError::Upstream(format!("HTTP lỗi khi tải gói CfT: {e}")))?;

    let total_bytes = response.content_length();
    let mut downloaded = 0u64;
    let mut file = File::create(&zip_path)?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| HubError::Upstream(format!("Lỗi stream tải CfT: {e}")))?;
        file.write_all(&bytes)?;
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        on_progress(downloaded, total_bytes);
    }
    file.sync_all()?;
    drop(file);

    let extract_dir = work_dir.join("extract");
    let zip_clone = zip_path.clone();
    let extract_clone = extract_dir.clone();
    tokio::task::spawn_blocking(move || extract_zip_safely(&zip_clone, &extract_clone))
        .await
        .map_err(|e| HubError::Internal(format!("Lỗi task giải nén CfT: {e}")))??;

    let src_folder = extract_dir.join(platform.archive_root_dir());
    let dest_folder = browser_root.join(platform.archive_root_dir());
    if !src_folder.is_dir() {
        return Err(HubError::Upstream(format!(
            "Gói giải nén thiếu thư mục dự kiến '{}'",
            platform.archive_root_dir()
        )));
    }
    if dest_folder.exists() {
        fs::remove_dir_all(&dest_folder)?;
    }
    fs::rename(&src_folder, &dest_folder)?;

    let exe_path = browser_root.join(platform.expected_relative_binary_path());
    if !exe_path.is_file() {
        return Err(HubError::BrowserNotFound {
            message: format!(
                "Không tìm thấy binary sau khi giải nén tại {}",
                exe_path.display()
            ),
        });
    }

    Ok(DetectedBrowser {
        kind: BrowserKind::ManagedChromeForTesting,
        display_name: BrowserKind::ManagedChromeForTesting
            .display_name()
            .to_string(),
        executable_path: exe_path,
        version: Some(format!("Chrome for Testing {}", info.version)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn parses_cft_stable_download_for_all_platforms() {
        let sample = serde_json::json!({
            "channels": {
                "Stable": {
                    "version": "159.0.0.1",
                    "downloads": {
                        "chrome": [
                            { "platform": "mac-arm64", "url": "https://example.test/mac-arm64.zip" },
                            { "platform": "mac-x64", "url": "https://example.test/mac-x64.zip" },
                            { "platform": "win64", "url": "https://example.test/win64.zip" },
                            { "platform": "linux64", "url": "https://example.test/linux64.zip" }
                        ]
                    }
                }
            }
        });
        let bytes = serde_json::to_vec(&sample).expect("json");
        for p in [
            CftPlatform::MacArm64,
            CftPlatform::MacX64,
            CftPlatform::Win64,
            CftPlatform::Linux64,
        ] {
            let info = parse_cft_stable_download(&bytes, p).expect("parse");
            assert_eq!(info.version, "159.0.0.1");
            assert!(info.url.contains(p.as_str()));
        }
    }

    #[test]
    fn extracts_zip_preserving_mode_and_blocks_zip_slip() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-zip-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let zip_path = tmp.join("ok.zip");
        {
            let f = File::create(&zip_path).expect("create");
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default().unix_permissions(0o755);
            zw.start_file("chrome-linux64/chrome", opts).expect("entry");
            zw.write_all(b"#!/bin/sh\necho ok\n").expect("write");
            zw.finish().expect("finish");
        }
        let dest = tmp.join("out");
        extract_zip_safely(&zip_path, &dest).expect("extract");
        let bin = dest.join("chrome-linux64/chrome");
        assert!(bin.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&bin).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        // Kiểm tra chống zip-slip.
        let evil_zip = tmp.join("evil.zip");
        {
            let f = File::create(&evil_zip).expect("create");
            let mut zw = ZipWriter::new(f);
            zw.start_file("../escape.txt", SimpleFileOptions::default())
                .expect("entry");
            zw.write_all(b"boom").expect("write");
            zw.finish().expect("finish");
        }
        assert!(extract_zip_safely(&evil_zip, &tmp.join("evil-out")).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
