//! Kiểm soát hộp thoại tải xuống (chặn download ngầm mặc định hoặc điều hướng về thư mục cụ thể).

use crate::session::CdpPageSession;
use hub_core::HubError;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

/// Chặn toàn bộ hành vi tải xuống để tránh bật hộp thoại hệ điều hành hoặc ghi file rác.
pub async fn block_downloads(session: &CdpPageSession, timeout: Duration) -> Result<(), HubError> {
    if session.is_webview() {
        return Ok(());
    }
    let browser_res = session
        .send_with_timeout(
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "deny",
                "eventsEnabled": true,
            }),
            timeout,
        )
        .await;

    if browser_res.is_ok() {
        return Ok(());
    }

    session
        .send_with_timeout(
            "Page.setDownloadBehavior",
            json!({
                "behavior": "deny",
            }),
            timeout,
        )
        .await?;
    Ok(())
}

/// Cho phép tải xuống vào thư mục cô lập `download_dir` theo chế độ `allowAndName`.
pub async fn allow_downloads_to(
    session: &CdpPageSession,
    download_dir: &Path,
    timeout: Duration,
) -> Result<(), HubError> {
    if session.is_webview() {
        return Ok(());
    }
    let path_str = download_dir.to_string_lossy().to_string();
    let browser_res = session
        .send_with_timeout(
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "allowAndName",
                "downloadPath": path_str,
                "eventsEnabled": true,
            }),
            timeout,
        )
        .await;

    if browser_res.is_ok() {
        return Ok(());
    }

    session
        .send_with_timeout(
            "Page.setDownloadBehavior",
            json!({
                "behavior": "allow",
                "downloadPath": path_str,
            }),
            timeout,
        )
        .await?;
    Ok(())
}
