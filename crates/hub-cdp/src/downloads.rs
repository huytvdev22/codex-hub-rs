//! Kiểm soát hộp thoại tải xuống (chặn download ngầm mặc định hoặc điều hướng về thư mục cụ thể).

use crate::session::CdpPageSession;
use hub_core::HubError;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

/// Chặn toàn bộ hành vi tải xuống để tránh bật hộp thoại hệ điều hành hoặc ghi file rác.
pub async fn block_downloads(session: &CdpPageSession, timeout: Duration) -> Result<(), HubError> {
    if session.is_webview() {
        return session.webview_block_downloads().await;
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
        return session.webview_allow_downloads_to(download_dir).await;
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

/// Lấy đường dẫn tệp tải xuống vừa hoàn tất từ hook `on_download` trên Native WebView.
pub async fn take_webview_completed_download(
    session: &CdpPageSession,
) -> Option<std::path::PathBuf> {
    if !session.is_webview() {
        return None;
    }
    session
        .webview_take_completed_download()
        .await
        .ok()
        .flatten()
}

/// Kiểm tra hook `on_download` trên Native WebView đã nhận sự kiện bắt đầu tải (`Requested`) hay chưa.
pub async fn has_webview_download_started(session: &CdpPageSession) -> bool {
    if !session.is_webview() {
        return false;
    }
    session
        .webview_has_download_started()
        .await
        .unwrap_or(false)
}
