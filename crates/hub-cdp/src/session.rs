//! Phiên điều khiển 1 tab trình duyệt (`CdpPageSession`) hỗ trợ cả WebSocket CDP lẫn Native WebView.

use crate::connection::{CdpConnection, CdpEvent};
use crate::webview_bridge::{get_webview_page, NativeWebviewPage, WEBVIEW_URL_PREFIX};
use crate::CdpSessionConfig;
use hub_core::HubError;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use uuid::Uuid;

/// Biến toàn cục đánh dấu tài liệu cũ để `navigate()` không trả `Ok(())` sớm trên DOM trước khi reload.
pub const NAV_SENTINEL_JS_VAR: &str = "window.__codexHubNavToken";
const NAV_STALL_FALLBACK_AFTER: Duration = Duration::from_millis(3_500);

/// Sinh token sentinel duy nhất cho mỗi lần gọi `navigate()`.
pub fn generate_nav_sentinel_token() -> String {
    Uuid::new_v4().simple().to_string()
}

/// Kiểm tra điều hướng chỉ đổi `#hash` trên cùng một tài liệu (không tải lại trang).
pub fn is_same_document_hash_navigation(cur_href: &str, target_url: &str) -> bool {
    let Some((target_base, _)) = target_url.trim().split_once('#') else {
        return false;
    };
    let cur_base = cur_href
        .trim()
        .split_once('#')
        .map_or(cur_href.trim(), |(b, _)| b);
    !target_base.is_empty() && target_base.trim_end_matches('/') == cur_base.trim_end_matches('/')
}

/// Kiểm tra `cur_href` và `target_url` trỏ tới cùng một URL (bỏ qua dấu `/` cuối, không gồm `#hash`).
pub fn urls_match_for_reload(cur_href: &str, target_url: &str) -> bool {
    let cur = cur_href.trim();
    let target = target_url.trim();
    if cur.is_empty() || target.is_empty() || cur.contains('#') || target.contains('#') {
        return false;
    }
    cur.trim_end_matches('/') == target.trim_end_matches('/')
}

/// Tạo script gắn sentinel vào DOM hiện tại, tắt `onbeforeunload` và trả về `location.href`.
pub fn build_nav_sentinel_script(token: &str) -> String {
    let token_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "(() => {{ try {{ window.onbeforeunload = null; }} catch {{}} {NAV_SENTINEL_JS_VAR} = {token_json}; return location.href || ''; }})()"
    )
}

/// Tạo biểu thức JS chờ trang mới tải xong (chỉ trả `readyState` khi sentinel cũ đã bị xóa).
pub fn build_nav_ready_expr(expecting_non_blank: bool, sentinel_token: Option<&str>) -> String {
    let mut conds = Vec::new();
    if expecting_non_blank {
        conds.push("location.href !== 'about:blank'".to_string());
    }
    conds.push("document.readyState !== 'loading'".to_string());
    if let Some(token) = sentinel_token.filter(|s| !s.is_empty()) {
        let token_json = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
        conds.push(format!("{NAV_SENTINEL_JS_VAR} !== {token_json}"));
    }
    format!("({}) ? document.readyState : null", conds.join(" && "))
}

/// Tham số gửi sự kiện chuột thô qua CDP `Input.dispatchMouseEvent`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseEventInput<'a> {
    pub event_type: &'a str,
    pub x: f64,
    pub y: f64,
    pub button: &'a str,
    pub buttons: u8,
    pub click_count: u8,
}

#[derive(Clone)]
enum PageBackend {
    Cdp {
        conn: Arc<CdpConnection>,
        session_id: Option<String>,
    },
    Webview {
        page: Arc<dyn NativeWebviewPage>,
        dummy_events: broadcast::Sender<CdpEvent>,
    },
}

/// Phiên điều khiển gắn với một tab cụ thể (Chrome CDP WebSocket hoặc Native WebView Tauri v2).
#[derive(Clone)]
pub struct CdpPageSession {
    backend: PageBackend,
    config: CdpSessionConfig,
}

impl CdpPageSession {
    /// Kết nối trực tiếp tới Page WebSocket URL (`ws://...`) hoặc Native WebView (`webview://<id>`).
    pub async fn connect(ws_url: &str, mut config: CdpSessionConfig) -> Result<Self, HubError> {
        if let Some(surface_id) = ws_url.strip_prefix(WEBVIEW_URL_PREFIX) {
            let page = get_webview_page(surface_id).ok_or_else(|| {
                HubError::Upstream(format!(
                    "Không tìm thấy phiên Native WebView '{surface_id}'"
                ))
            })?;
            config.ws_url = ws_url.to_string();
            let (dummy_events, _) = broadcast::channel(8);
            return Ok(Self {
                backend: PageBackend::Webview { page, dummy_events },
                config,
            });
        }

        let timeout = Duration::from_millis(config.command_timeout_ms.max(1));
        let conn = Arc::new(CdpConnection::connect(ws_url, timeout).await?);
        config.ws_url = ws_url.to_string();
        Ok(Self {
            backend: PageBackend::Cdp {
                conn,
                session_id: None,
            },
            config,
        })
    }

    /// Gắn vào một target trên Browser WebSocket sẵn có bằng `Target.attachToTarget { flatten: true }`.
    pub async fn attach_target(
        conn: Arc<CdpConnection>,
        target_id: &str,
        config: CdpSessionConfig,
    ) -> Result<Self, HubError> {
        let timeout = Duration::from_millis(config.command_timeout_ms.max(1));
        let result = conn
            .send_command(
                "Target.attachToTarget",
                json!({
                    "targetId": target_id,
                    "flatten": true,
                }),
                None,
                timeout,
            )
            .await?;

        let session_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HubError::Upstream("Target.attachToTarget thiếu sessionId trong phản hồi".into())
            })?
            .to_string();

        Ok(Self {
            backend: PageBackend::Cdp {
                conn,
                session_id: Some(session_id),
            },
            config,
        })
    }

    pub fn is_webview(&self) -> bool {
        matches!(self.backend, PageBackend::Webview { .. })
    }

    pub fn is_closed(&self) -> bool {
        match &self.backend {
            PageBackend::Cdp { conn, .. } => conn.is_closed(),
            PageBackend::Webview { page, .. } => page.is_closed(),
        }
    }

    pub fn close(&self) {
        match &self.backend {
            PageBackend::Cdp { conn, .. } => conn.close(),
            PageBackend::Webview { page, .. } => page.close(),
        }
    }

    pub fn config(&self) -> &CdpSessionConfig {
        &self.config
    }

    pub fn session_id(&self) -> Option<&str> {
        match &self.backend {
            PageBackend::Cdp { session_id, .. } => session_id.as_deref(),
            PageBackend::Webview { .. } => None,
        }
    }

    pub fn connection(&self) -> Option<Arc<CdpConnection>> {
        match &self.backend {
            PageBackend::Cdp { conn, .. } => Some(Arc::clone(conn)),
            PageBackend::Webview { .. } => None,
        }
    }

    pub fn command_timeout(&self) -> Duration {
        Duration::from_millis(self.config.command_timeout_ms.max(1))
    }

    pub fn read_state_timeout(&self) -> Duration {
        Duration::from_millis(self.config.read_state_timeout_ms.max(1))
    }

    pub async fn send(&self, method: &str, params: Value) -> Result<Value, HubError> {
        self.send_with_timeout(method, params, self.command_timeout())
            .await
    }

    pub async fn send_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, HubError> {
        match &self.backend {
            PageBackend::Cdp { conn, session_id } => {
                conn.send_command(method, params, session_id.as_deref(), timeout)
                    .await
            }
            PageBackend::Webview { .. } => Err(HubError::Upstream(format!(
                "Lệnh CDP thô '{method}' không áp dụng cho Native WebView"
            ))),
        }
    }

    /// Bật các domain CDP cần thiết cho tab (no-op với Native WebView).
    pub async fn enable_domains(
        &self,
        page: bool,
        runtime: bool,
        network: bool,
        dom: bool,
    ) -> Result<(), HubError> {
        if self.is_webview() {
            return Ok(());
        }
        if page {
            self.send("Page.enable", json!({})).await?;
        }
        if runtime {
            self.send("Runtime.enable", json!({})).await?;
        }
        if network {
            self.send("Network.enable", json!({})).await?;
        }
        if dom {
            self.send("DOM.enable", json!({})).await?;
        }
        Ok(())
    }

    /// Điều hướng tab tới `url` và chờ `document.readyState !== "loading"` trong giới hạn `timeout`.
    pub async fn navigate(&self, url: &str, timeout: Duration) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.navigate(url, timeout).await;
        }

        let start = Instant::now();
        let expecting_non_blank = !url.trim().eq_ignore_ascii_case("about:blank");
        let mut cur_href = String::new();
        let mut sentinel: Option<String> = None;
        if expecting_non_blank {
            let token = generate_nav_sentinel_token();
            let sentinel_script = build_nav_sentinel_script(&token);
            if let Ok(href) = self
                .eval_json::<String>(&sentinel_script, Duration::from_millis(1_200))
                .await
            {
                cur_href = href;
                if !is_same_document_hash_navigation(&cur_href, url) {
                    sentinel = Some(token);
                }
            }
        }
        let is_same_url = sentinel.is_some() && urls_match_for_reload(&cur_href, url);
        let res = if is_same_url {
            self.send_with_timeout("Page.reload", json!({ "ignoreCache": true }), timeout)
                .await
        } else {
            self.send_with_timeout("Page.navigate", json!({ "url": url }), timeout)
                .await
        };
        let res = match res {
            Ok(v) => v,
            Err(err) if is_same_url => {
                tracing::warn!(
                    url = %url,
                    error = %err,
                    "Page.reload lỗi, fallback sang Page.navigate"
                );
                self.send_with_timeout("Page.navigate", json!({ "url": url }), timeout)
                    .await?
            }
            Err(err) => return Err(err),
        };
        if let Some(err_text) = res.get("errorText").and_then(Value::as_str) {
            if !err_text.is_empty() {
                return Err(HubError::Upstream(format!(
                    "Điều hướng tới {url} thất bại: {err_text}"
                )));
            }
        }

        let ready_expr = build_nav_ready_expr(expecting_non_blank, sentinel.as_deref());
        let mut did_stall_fallback = false;

        loop {
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: elapsed.as_millis() as u64,
                    message: format!("Quá thời gian chờ tải trang {url}"),
                });
            }
            if !did_stall_fallback && sentinel.is_some() && elapsed >= NAV_STALL_FALLBACK_AFTER {
                did_stall_fallback = true;
                let fallback_js = if is_same_url {
                    "(() => { try { window.onbeforeunload = null; } catch {} location.reload(); return true; })()".to_string()
                } else {
                    let url_json =
                        serde_json::to_string(url).unwrap_or_else(|_| "\"\"".to_string());
                    format!("(() => {{ try {{ window.onbeforeunload = null; }} catch {{}} location.replace({url_json}); return true; }})()")
                };
                tracing::warn!(
                    url = %url,
                    is_same_url,
                    "Sentinel chuyển trang chưa bị xóa sau 3.5s trên CDP; ép tải lại bằng JS fallback"
                );
                let _ = self
                    .eval_value(&fallback_js, Duration::from_millis(1_200))
                    .await;
            }
            let remaining = timeout.saturating_sub(elapsed);
            let step_timeout =
                remaining.min(self.read_state_timeout().max(Duration::from_millis(500)));
            let ready: Option<String> = self
                .eval_json(&ready_expr, step_timeout)
                .await
                .unwrap_or(None);
            if ready.is_some() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Đọc chuỗi header `Cookie` phù hợp với `url` từ phiên trình duyệt hiện tại (WebView hoặc CDP).
    pub async fn cookie_header_for_url(
        &self,
        url: &str,
        timeout: Duration,
    ) -> Result<Option<String>, HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.cookie_header_for_url(url).await;
        }
        let res = self
            .send_with_timeout("Network.getCookies", json!({ "urls": [url] }), timeout)
            .await?;
        let Some(cookies) = res.get("cookies").and_then(Value::as_array) else {
            return Ok(None);
        };
        let mut pairs = Vec::with_capacity(cookies.len());
        for c in cookies {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("").trim();
            let value = c.get("value").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() {
                pairs.push(format!("{name}={value}"));
            }
        }
        if pairs.is_empty() {
            Ok(None)
        } else {
            Ok(Some(pairs.join("; ")))
        }
    }

    /// Evaluate biểu thức JS ở mức `document` (`returnByValue: true`), không giữ handle phần tử.
    pub async fn eval_json<T: DeserializeOwned>(
        &self,
        expression: &str,
        timeout: Duration,
    ) -> Result<T, HubError> {
        let raw = self.eval_value(expression, timeout).await?;
        serde_json::from_value(raw)
            .map_err(|e| HubError::Upstream(format!("Không parse được kết quả JS evaluate: {e}")))
    }

    /// Evaluate biểu thức JS kiểm tra post-condition với `read_state_timeout_ms` ngắn tường minh.
    pub async fn eval_read_state<T: DeserializeOwned>(
        &self,
        expression: &str,
    ) -> Result<T, HubError> {
        self.eval_json(expression, self.read_state_timeout()).await
    }

    /// Evaluate biểu thức JS và trả về `serde_json::Value` thuần.
    pub async fn eval_value(&self, expression: &str, timeout: Duration) -> Result<Value, HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.eval_value(expression, timeout).await;
        }

        let res = self
            .send_with_timeout(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                    "userGesture": true,
                }),
                timeout,
            )
            .await?;

        if let Some(exception) = res.get("exceptionDetails") {
            let desc = exception
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("Lỗi ngoại lệ JavaScript");
            return Err(HubError::Upstream(format!("JS exception: {desc}")));
        }

        Ok(res
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Gửi sự kiện chuột (CDP `Input.dispatchMouseEvent` hoặc DOM click trên Native WebView khi `mouseReleased`).
    pub async fn dispatch_mouse_event(
        &self,
        input: MouseEventInput<'_>,
        timeout: Duration,
    ) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            if input.event_type == "mouseReleased" {
                return page.click_at(input.x, input.y, timeout).await;
            }
            return Ok(());
        }

        self.send_with_timeout(
            "Input.dispatchMouseEvent",
            json!({
                "type": input.event_type,
                "x": input.x,
                "y": input.y,
                "button": input.button,
                "buttons": input.buttons,
                "clickCount": input.click_count,
            }),
            timeout,
        )
        .await?;
        Ok(())
    }

    /// Gửi sự kiện bàn phím (CDP `Input.dispatchKeyEvent` hoặc DOM KeyboardEvent trên Native WebView).
    pub async fn dispatch_key_event(
        &self,
        event_type: &str,
        key: &str,
        code: &str,
        windows_virtual_key_code: Option<u32>,
        text: Option<&str>,
        timeout: Duration,
    ) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            if event_type == "keyDown" || event_type == "rawKeyDown" {
                return page.press_key(key, code, text, timeout).await;
            }
            return Ok(());
        }

        let mut params = json!({
            "type": event_type,
            "key": key,
            "code": code,
        });
        if let Some(vk) = windows_virtual_key_code {
            params["windowsVirtualKeyCode"] = json!(vk);
            params["nativeVirtualKeyCode"] = json!(vk);
        }
        if let Some(t) = text {
            params["text"] = json!(t);
        }
        self.send_with_timeout("Input.dispatchKeyEvent", params, timeout)
            .await?;
        Ok(())
    }

    /// Chọn toàn bộ nội dung trong phần tử đang focus và xóa (`selectAll` + `Backspace`).
    pub async fn select_all_and_delete(&self, timeout: Duration) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.select_all_and_delete(timeout).await;
        }

        let modifiers: u32 = if cfg!(target_os = "macos") { 4 } else { 2 };
        self.send_with_timeout(
            "Input.dispatchKeyEvent",
            json!({
                "type": "rawKeyDown",
                "modifiers": modifiers,
                "key": "a",
                "code": "KeyA",
                "windowsVirtualKeyCode": 65,
                "nativeVirtualKeyCode": 65,
                "commands": ["selectAll"],
            }),
            timeout,
        )
        .await?;
        let _ = self
            .send_with_timeout(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "modifiers": modifiers,
                    "key": "a",
                    "code": "KeyA",
                    "windowsVirtualKeyCode": 65,
                    "nativeVirtualKeyCode": 65,
                }),
                Duration::from_millis(500),
            )
            .await;

        // Chờ listener `selectionchange` của React Lexical đồng bộ RangeSelection trước khi xóa.
        tokio::time::sleep(Duration::from_millis(30)).await;

        self.dispatch_key_event("keyDown", "Backspace", "Backspace", Some(8), None, timeout)
            .await?;
        let _ = self
            .dispatch_key_event(
                "keyUp",
                "Backspace",
                "Backspace",
                Some(8),
                None,
                Duration::from_millis(500),
            )
            .await;
        Ok(())
    }

    /// Chèn chuỗi trực tiếp vào element đang focus (`Input.insertText` hoặc DOM insertText trên Native WebView).
    pub async fn insert_text_raw(&self, text: &str, timeout: Duration) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.insert_text(text, timeout).await;
        }

        self.send_with_timeout("Input.insertText", json!({ "text": text }), timeout)
            .await?;
        Ok(())
    }

    /// Chặn tải xuống tự động trên backend Native WebView.
    pub async fn webview_block_downloads(&self) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.block_downloads().await;
        }
        Ok(())
    }

    /// Cho phép tải xuống vào thư mục tạm `dir` trên backend Native WebView.
    pub async fn webview_allow_downloads_to(&self, dir: &std::path::Path) -> Result<(), HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.allow_downloads_to(dir).await;
        }
        Ok(())
    }

    /// Lấy đường dẫn tệp tải xuống vừa hoàn tất trên backend Native WebView.
    pub async fn webview_take_completed_download(
        &self,
    ) -> Result<Option<std::path::PathBuf>, HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.take_completed_download().await;
        }
        Ok(None)
    }

    /// Kiểm tra hook `on_download` trên Native WebView đã nhận sự kiện bắt đầu tải hay chưa.
    pub async fn webview_has_download_started(&self) -> Result<bool, HubError> {
        if let PageBackend::Webview { page, .. } = &self.backend {
            return page.has_download_started().await;
        }
        Ok(false)
    }

    /// Đăng ký lắng nghe sự kiện CDP từ kết nối gốc (với Native WebView trả kênh rỗng).
    pub fn subscribe_events(&self) -> broadcast::Receiver<CdpEvent> {
        match &self.backend {
            PageBackend::Cdp { conn, .. } => conn.subscribe_events(),
            PageBackend::Webview { dummy_events, .. } => dummy_events.subscribe(),
        }
    }

    /// Lọc sự kiện xem có thuộc phiên tab này không.
    pub fn matches_session(&self, event: &CdpEvent) -> bool {
        match &self.backend {
            PageBackend::Cdp { session_id, .. } => match (session_id, &event.session_id) {
                (Some(mine), Some(theirs)) => mine == theirs,
                (None, None) => true,
                (None, Some(_)) => true,
                (Some(_), None) => false,
            },
            PageBackend::Webview { .. } => false,
        }
    }

    /// Tách phiên target (nếu dùng flattened CDP session) với timeout ngắn 1s.
    pub async fn detach(&self) {
        if let PageBackend::Cdp {
            conn,
            session_id: Some(sid),
        } = &self.backend
        {
            let _ = conn
                .send_command(
                    "Target.detachFromTarget",
                    json!({ "sessionId": sid }),
                    None,
                    Duration::from_secs(1),
                )
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_same_document_hash_navigation_accurately() {
        assert!(is_same_document_hash_navigation(
            "https://claude.ai/new?incognito=true",
            "https://claude.ai/new?incognito=true#section"
        ));
        assert!(is_same_document_hash_navigation(
            "https://gemini.google.com/app/",
            "https://gemini.google.com/app#top"
        ));
        assert!(!is_same_document_hash_navigation(
            "https://claude.ai/new?incognito=true",
            "https://claude.ai/new?incognito=true"
        ));
        assert!(!is_same_document_hash_navigation(
            "https://claude.ai/new",
            "https://claude.ai/new?incognito=true#x"
        ));
    }

    #[test]
    fn matches_urls_for_same_url_reload() {
        assert!(urls_match_for_reload(
            "https://claude.ai/new?incognito=true",
            "https://claude.ai/new?incognito=true"
        ));
        assert!(urls_match_for_reload(
            "https://gemini.google.com/app/",
            "https://gemini.google.com/app"
        ));
        assert!(!urls_match_for_reload(
            "https://claude.ai/new",
            "https://claude.ai/new?incognito=true"
        ));
        assert!(!urls_match_for_reload(
            "https://claude.ai/new#a",
            "https://claude.ai/new#a"
        ));
        assert!(!urls_match_for_reload("", "https://claude.ai/new"));
    }

    #[test]
    fn builds_nav_ready_expr_with_and_without_sentinel() {
        let plain = build_nav_ready_expr(true, None);
        assert!(plain.contains("location.href !== 'about:blank'"));
        assert!(plain.contains("document.readyState !== 'loading'"));
        assert!(!plain.contains("__codexHubNavToken"));

        let guarded = build_nav_ready_expr(true, Some("tok123"));
        assert!(guarded.contains("window.__codexHubNavToken !== \"tok123\""));

        let blank = build_nav_ready_expr(false, None);
        assert!(!blank.contains("about:blank"));
        assert!(blank.contains("document.readyState !== 'loading'"));
    }
}
