//! Cầu nối vận chuyển `NativeWebviewPage` (Tauri `WKWebView` / `WebView2`) không dùng CDP.

use async_trait::async_trait;
use hub_core::HubError;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Tiền tố URL giả định tuyến `CdpPageSession::connect` sang Native WebView thay vì WebSocket CDP.
pub const WEBVIEW_URL_PREFIX: &str = "webview://";

/// Kết quả bóc tách từ callback của `eval_with_callback` trên Native WebView.
#[derive(Debug, Clone, PartialEq)]
pub enum WebviewEvalOutcome {
    /// Biểu thức đã hoàn tất và trả về JSON `Value`.
    Ready(Value),
    /// Biểu thức trả về Promise đang chờ; cần poll lại qua `build_promise_poll_script(id)`.
    Pending(String),
}

/// Giao diện điều khiển một cửa sổ Native WebView (macOS `WKWebView` / Windows `WebView2`).
#[async_trait]
pub trait NativeWebviewPage: Send + Sync {
    fn is_closed(&self) -> bool;
    fn close(&self);
    async fn navigate(&self, url: &str, timeout: Duration) -> Result<(), HubError>;
    async fn eval_value(&self, expression: &str, timeout: Duration) -> Result<Value, HubError>;
    async fn click_at(&self, x: f64, y: f64, timeout: Duration) -> Result<(), HubError>;
    async fn insert_text(&self, text: &str, timeout: Duration) -> Result<(), HubError>;
    async fn press_key(
        &self,
        key: &str,
        code: &str,
        text: Option<&str>,
        timeout: Duration,
    ) -> Result<(), HubError>;
    async fn select_all_and_delete(&self, timeout: Duration) -> Result<(), HubError>;
    /// Đọc chuỗi header `Cookie` phù hợp với `url` từ cookie store cô lập của WebView.
    async fn cookie_header_for_url(&self, _url: &str) -> Result<Option<String>, HubError> {
        Ok(None)
    }
    /// Chặn toàn bộ hành vi tải xuống tự động trên WebView.
    async fn block_downloads(&self) -> Result<(), HubError> {
        Ok(())
    }
    /// Cho phép WebView điều hướng tệp tải xuống vào thư mục tạm `download_dir`.
    async fn allow_downloads_to(&self, _download_dir: &std::path::Path) -> Result<(), HubError> {
        Ok(())
    }
    /// Lấy đường dẫn tệp tải xuống vừa hoàn tất (nếu có) và xóa trạng thái để không đọc trùng.
    async fn take_completed_download(&self) -> Result<Option<std::path::PathBuf>, HubError> {
        Ok(None)
    }
    /// Kiểm tra hook `on_download` trên WebView đã nhận sự kiện bắt đầu tải (`Requested`) hay chưa.
    async fn has_download_started(&self) -> Result<bool, HubError> {
        Ok(false)
    }
}

fn webview_registry() -> &'static Mutex<HashMap<String, Arc<dyn NativeWebviewPage>>> {
    static REG: OnceLock<Mutex<HashMap<String, Arc<dyn NativeWebviewPage>>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Đăng ký một `NativeWebviewPage` vào registry để `CdpPageSession::connect("webview://<id>")` tra cứu.
pub fn register_webview_page(surface_id: impl Into<String>, page: Arc<dyn NativeWebviewPage>) {
    if let Ok(mut map) = webview_registry().lock() {
        map.insert(surface_id.into(), page);
    }
}

/// Gỡ một `NativeWebviewPage` khỏi registry khi đóng cửa sổ.
pub fn unregister_webview_page(surface_id: &str) {
    if let Ok(mut map) = webview_registry().lock() {
        map.remove(surface_id);
    }
}

/// Lấy `NativeWebviewPage` theo `surface_id`.
pub fn get_webview_page(surface_id: &str) -> Option<Arc<dyn NativeWebviewPage>> {
    webview_registry()
        .lock()
        .ok()
        .and_then(|map| map.get(surface_id).cloned())
}

/// Bọc biểu thức JS vào JSON envelope dạng chuỗi (`JSON.stringify(...)`) để tránh panic
/// `NSJSONSerialization` của `wry` trên macOS và hỗ trợ luôn cả Promise bất đồng bộ.
pub fn wrap_eval_script_for_envelope(expression: &str) -> String {
    format!(
        r#"(() => {{
  try {{
    const __v = ({expression});
    if (__v && typeof __v.then === 'function') {{
      const __store = window.__codexWvP || (window.__codexWvP = Object.create(null));
      const __seq = (window.__codexWvSeq = (window.__codexWvSeq || 0) + 1);
      const __id = '__codex_p_' + __seq + '_' + Date.now();
      __store[__id] = {{ done: false }};
      Promise.resolve(__v).then(
        (res) => {{ __store[__id] = {{ done: true, ok: true, value: res === undefined ? null : res }}; }},
        (err) => {{ __store[__id] = {{ done: true, ok: false, error: String((err && err.message) || err || 'Promise rejected') }}; }}
      );
      return JSON.stringify({{ ok: true, pending: __id }});
    }}
    return JSON.stringify({{ ok: true, value: __v === undefined ? null : __v }});
  }} catch (__e) {{
    return JSON.stringify({{ ok: false, error: String((__e && __e.message) || __e || 'JS error') }});
  }}
}})()"#
    )
}

/// Sinh JS poll trạng thái Promise đang chạy trong `window.__codexWvP`.
pub fn build_promise_poll_script(promise_id: &str) -> String {
    let id_json = serde_json::to_string(promise_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
  const __id = {id_json};
  const __store = window.__codexWvP;
  if (!__store || !__store[__id]) {{
    return JSON.stringify({{ ok: false, error: 'Promise state missing' }});
  }}
  const __st = __store[__id];
  if (!__st.done) {{
    return JSON.stringify({{ ok: true, pending: __id }});
  }}
  delete __store[__id];
  if (__st.ok) {{
    return JSON.stringify({{ ok: true, value: __st.value === undefined ? null : __st.value }});
  }}
  return JSON.stringify({{ ok: false, error: String(__st.error || 'Promise rejected') }});
}})()"#
    )
}

/// Parse chuỗi trả về từ `eval_with_callback` — xử lý cả trường hợp chuỗi JSON lồng
/// (macOS `NSJSONSerialization`) lẫn object JSON trực tiếp (Windows `WebView2`).
pub fn parse_webview_eval_callback(raw: &str) -> Result<WebviewEvalOutcome, HubError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(HubError::Upstream(
            "NativeWebview trả về phản hồi rỗng (lỗi thực thi JS hoặc WebView đang tải lại)."
                .to_string(),
        ));
    }
    if trimmed == "null" {
        return Ok(WebviewEvalOutcome::Ready(Value::Null));
    }
    let parsed: Value = serde_json::from_str(trimmed).map_err(|e| {
        HubError::Upstream(format!(
            "Không parse được JSON phản hồi từ NativeWebview: {e}"
        ))
    })?;
    let envelope = match parsed {
        Value::String(inner) => serde_json::from_str::<Value>(&inner).map_err(|e| {
            HubError::Upstream(format!(
                "Không parse được JSON envelope lồng từ NativeWebview: {e}"
            ))
        })?,
        other => other,
    };

    let ok = envelope.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok {
        let msg = envelope
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Lỗi ngoại lệ JavaScript trên NativeWebview");
        return Err(HubError::Upstream(format!("JS exception: {msg}")));
    }
    if let Some(pending_id) = envelope.get("pending").and_then(Value::as_str) {
        return Ok(WebviewEvalOutcome::Pending(pending_id.to_string()));
    }
    Ok(WebviewEvalOutcome::Ready(
        envelope.get("value").cloned().unwrap_or(Value::Null),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_nested_json_string_and_direct_object_envelopes() {
        let nested = r#""{\"ok\":true,\"value\":{\"count\":3}}""#;
        assert_eq!(
            parse_webview_eval_callback(nested).expect("nested ok"),
            WebviewEvalOutcome::Ready(json!({ "count": 3 }))
        );

        let direct = r#"{"ok":true,"value":"hello"}"#;
        assert_eq!(
            parse_webview_eval_callback(direct).expect("direct ok"),
            WebviewEvalOutcome::Ready(json!("hello"))
        );

        let pending = r#""{\"ok\":true,\"pending\":\"__codex_p_1\"}""#;
        assert_eq!(
            parse_webview_eval_callback(pending).expect("pending ok"),
            WebviewEvalOutcome::Pending("__codex_p_1".to_string())
        );

        let err = parse_webview_eval_callback(r#"{"ok":false,"error":"boom"}"#)
            .expect_err("should fail on ok=false");
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn rejects_empty_webview_eval_callback_as_error() {
        let empty = parse_webview_eval_callback("").expect_err("empty must error");
        assert!(empty.to_string().contains("rỗng"));

        let ws = parse_webview_eval_callback("   \n\t  ").expect_err("whitespace must error");
        assert!(ws.to_string().contains("rỗng"));

        assert_eq!(
            parse_webview_eval_callback("null").expect("literal null ok"),
            WebviewEvalOutcome::Ready(Value::Null)
        );
    }

    #[test]
    fn wraps_expression_and_promise_poll_safely() {
        let wrapped = wrap_eval_script_for_envelope("1 + 1");
        assert!(wrapped.contains("JSON.stringify"));
        assert!(wrapped.contains("(1 + 1)"));
        assert!(wrapped.contains("window.__codexWvP"));

        let poll = build_promise_poll_script("__codex_p_42");
        assert!(poll.contains("\"__codex_p_42\""));
        assert!(poll.contains("delete __store[__id]"));
    }
}
