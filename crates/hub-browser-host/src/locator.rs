//! Dò tìm trình duyệt nhân Chromium khả dụng trên macOS, Windows và Linux.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

/// Loại trình duyệt nhân Chromium được hỗ trợ qua CDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserKind {
    ManagedChromeForTesting,
    GoogleChrome,
    MicrosoftEdge,
    Brave,
    Chromium,
}

impl BrowserKind {
    pub fn display_name(self) -> &'static str {
        match self {
            BrowserKind::ManagedChromeForTesting => "Chrome for Testing (Managed)",
            BrowserKind::GoogleChrome => "Google Chrome",
            BrowserKind::MicrosoftEdge => "Microsoft Edge",
            BrowserKind::Brave => "Brave Browser",
            BrowserKind::Chromium => "Chromium",
        }
    }
}

/// Thông tin một trình duyệt phát hiện được trên máy hiện tại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedBrowser {
    pub kind: BrowserKind,
    pub display_name: String,
    pub executable_path: PathBuf,
    pub version: Option<String>,
}

/// Quét toàn bộ trình duyệt nhân Chromium khả dụng, ưu tiên bản portable quản lý riêng nếu có.
pub fn detect_available_browsers(hub_home: &Path) -> Vec<DetectedBrowser> {
    let candidates = candidate_browser_paths(hub_home);
    let mut found = Vec::new();
    let mut seen = Vec::<PathBuf>::new();

    for (kind, path) in candidates {
        if !path.is_file() {
            continue;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical);

        let version = probe_browser_version(&path);
        found.push(DetectedBrowser {
            kind,
            display_name: kind.display_name().to_string(),
            executable_path: path,
            version,
        });
    }

    found
}

/// Chọn trình duyệt tốt nhất hiện có (ưu tiên `ManagedChromeForTesting`, rồi Chrome, Edge, Brave, Chromium).
pub fn select_best_browser(hub_home: &Path) -> Option<DetectedBrowser> {
    detect_available_browsers(hub_home).into_iter().next()
}

fn candidate_browser_paths(hub_home: &Path) -> Vec<(BrowserKind, PathBuf)> {
    let mut list = Vec::new();

    // 1. Ưu tiên bản Chrome for Testing portable đặt tại `~/.codex-hub/browser/`
    for rel in [
        "browser/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "browser/chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "browser/chrome-win64/chrome.exe",
        "browser/chrome-linux64/chrome",
    ] {
        list.push((BrowserKind::ManagedChromeForTesting, hub_home.join(rel)));
    }

    // 2. Đường dẫn chuẩn theo từng hệ điều hành
    #[cfg(target_os = "macos")]
    {
        let system_entries = [
            (
                BrowserKind::GoogleChrome,
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ),
            (
                BrowserKind::MicrosoftEdge,
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            ),
            (
                BrowserKind::Brave,
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            ),
            (
                BrowserKind::Chromium,
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
            ),
        ];
        for (kind, p) in system_entries {
            list.push((kind, PathBuf::from(p)));
        }
        if let Some(home) = dirs::home_dir() {
            for (kind, p) in system_entries {
                if let Some(rel) = p.strip_prefix('/') {
                    list.push((kind, home.join(rel)));
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                list.push((
                    BrowserKind::GoogleChrome,
                    root.join("Google\\Chrome\\Application\\chrome.exe"),
                ));
                list.push((
                    BrowserKind::MicrosoftEdge,
                    root.join("Microsoft\\Edge\\Application\\msedge.exe"),
                ));
                list.push((
                    BrowserKind::Brave,
                    root.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe"),
                ));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let binaries = [
            (BrowserKind::GoogleChrome, "google-chrome"),
            (BrowserKind::GoogleChrome, "google-chrome-stable"),
            (BrowserKind::Chromium, "chromium"),
            (BrowserKind::Chromium, "chromium-browser"),
            (BrowserKind::MicrosoftEdge, "microsoft-edge"),
            (BrowserKind::Brave, "brave-browser"),
        ];
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                for (kind, bin) in binaries {
                    list.push((kind, dir.join(bin)));
                }
            }
        }
    }

    list
}

fn probe_browser_version(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        let output = Command::new(path).arg("--version").output().ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_always_include_managed_chrome_for_testing_first() {
        let home = PathBuf::from("/tmp/fake-codex-hub");
        let list = candidate_browser_paths(&home);
        assert!(!list.is_empty());
        assert_eq!(list[0].0, BrowserKind::ManagedChromeForTesting);
    }
}
