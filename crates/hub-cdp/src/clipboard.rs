//! Đọc / cứu hộ nội dung clipboard (salvage) cô lập khỏi clipboard hệ thống của user
//! và helper JS cuộn xuống đáy phần tử phản hồi dùng chung cho mọi Web Adapter.

use crate::session::CdpPageSession;
use hub_core::HubError;
use serde_json::json;
use std::time::{Duration, Instant};

/// Đoạn JS helper dùng chung cho mọi provider: ép nhẹ layout reflow và chỉ cuộn xuống đơn điệu
/// khi đáy phần tử phản hồi thực sự tràn khỏi vùng nhìn thấy (kèm đệm 72px để `WKWebView` / Chrome
/// layout action footer & nút Copy của phản hồi dài như tệp `.srt`), tuyệt đối không dùng
/// `scrollIntoView` hay gán cứng `scrollTop = scrollHeight` gây giật lên/xuống khi poll.
pub const JS_SCROLL_ELEMENT_TO_BOTTOM: &str = r#"const __codexScrollToBottom = (el, force = false) => {
  if (!el) return;
  try {
    const elHeight = el.offsetHeight;
    let scroller = null;
    let cur = el.parentElement;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      try {
        const st = getComputedStyle(cur);
        const oy = st.overflowY;
        if ((oy === 'auto' || oy === 'scroll' || oy === 'overlay') && cur.scrollHeight > cur.clientHeight + 8) {
          const r = cur.getBoundingClientRect();
          if (r.height > 0) {
            scroller = cur;
            break;
          }
        }
      } catch {}
      cur = cur.parentElement;
    }
    const targetScroller = scroller || document.scrollingElement || document.documentElement;
    if (!targetScroller || targetScroller.scrollHeight <= targetScroller.clientHeight + 8) return;
    const sig = elHeight + ':' + targetScroller.scrollHeight;
    if (!force && el.__codexLastScrollSig === sig) return;
    el.__codexLastScrollSig = sig;
    const elRect = el.getBoundingClientRect();
    if (elRect.width <= 0 && elRect.height <= 0) return;
    const winH = window.innerHeight || 0;
    let viewBottom = 0;
    if (scroller) {
      const scRect = scroller.getBoundingClientRect();
      viewBottom = winH > 0 ? Math.min(scRect.bottom, winH) : scRect.bottom;
    } else {
      viewBottom = winH || targetScroller.clientHeight || 0;
    }
    if (viewBottom <= 0) return;
    const overflow = (elRect.bottom + 72) - viewBottom;
    if (overflow > 8) {
      const maxTop = Math.max(0, targetScroller.scrollHeight - targetScroller.clientHeight);
      const nextTop = Math.min(maxTop, targetScroller.scrollTop + Math.ceil(overflow));
      if (nextTop > targetScroller.scrollTop + 2) {
        targetScroller.scrollTop = nextTop;
      }
    }
  } catch {}
};"#;

/// Dựng script JS cứu hộ clipboard 3 tầng:
/// 1) Async Clipboard API (`Clipboard.prototype` + instance `navigator.clipboard` qua `Object.defineProperty`),
/// 2) `Document.prototype.execCommand('copy')` (bắt fallback `<textarea>` ẩn của Angular CDK Clipboard trên WKWebView),
/// 3) `copy` event capture (`clipboardData.setData`).
pub fn build_clipboard_salvage_script(isolate_os_clipboard: bool) -> String {
    let isolate_flag = if isolate_os_clipboard {
        "true"
    } else {
        "false"
    };
    format!(
        r#"(() => {{
  const state = window.__codexHubClipboard || {{ lastText: null, installed: false }};
  state.isolate = {isolate_flag};
  window.__codexHubClipboard = state;
  if (state.installed) return true;
  state.installed = true;

  const extractClipboardItemsText = async (items) => {{
    for (const item of (items || [])) {{
      if (item && typeof item.getType === 'function' && item.types?.includes('text/plain')) {{
        const blob = await item.getType('text/plain');
        const txt = await blob.text();
        if (typeof txt === 'string' && txt.length > 0) return txt;
      }}
    }}
    return null;
  }};

  const patchTarget = (target) => {{
    if (!target) return;
    const origWriteText = typeof target.writeText === 'function' ? target.writeText : null;
    const origWrite = typeof target.write === 'function' ? target.write : null;

    if (origWriteText) {{
      try {{
        Object.defineProperty(target, 'writeText', {{
          configurable: true,
          writable: true,
          value: async function (text) {{
            const s = String(text ?? '');
            state.lastText = s;
            if (!state.isolate) {{
              return origWriteText.call(this, s);
            }}
          }},
        }});
      }} catch {{}}
    }}

    if (origWrite) {{
      try {{
        Object.defineProperty(target, 'write', {{
          configurable: true,
          writable: true,
          value: async function (items) {{
            try {{
              const txt = await extractClipboardItemsText(items);
              if (txt !== null) state.lastText = txt;
            }} catch {{}}
            if (!state.isolate) {{
              return origWrite.call(this, items);
            }}
          }},
        }});
      }} catch {{}}
    }}
  }};

  // Tầng 1: Hook cả Clipboard.prototype lẫn instance navigator.clipboard.
  try {{
    if (typeof Clipboard !== 'undefined' && Clipboard.prototype) {{
      patchTarget(Clipboard.prototype);
    }}
  }} catch {{}}

  const clip = navigator.clipboard;
  if (!clip) {{
    try {{
      Object.defineProperty(navigator, 'clipboard', {{
        configurable: true,
        value: {{
          writeText: async (text) => {{
            state.lastText = String(text ?? '');
          }},
          write: async (items) => {{
            try {{
              const txt = await extractClipboardItemsText(items);
              if (txt !== null) state.lastText = txt;
            }} catch {{}}
          }},
          readText: async () => state.lastText ?? '',
        }},
      }});
    }} catch {{}}
  }} else {{
    patchTarget(clip);
  }}

  // Tầng 2: Hook Document.prototype.execCommand('copy') để bắt fallback Angular CDK trên WKWebView.
  try {{
    const origExecCommand = typeof Document.prototype.execCommand === 'function'
      ? Document.prototype.execCommand
      : (typeof document.execCommand === 'function' ? document.execCommand : null);
    if (origExecCommand) {{
      const wrappedExec = function (cmd, showUI, value) {{
        const isCopy = String(cmd || '').toLowerCase() === 'copy';
        if (isCopy) {{
          let captured = '';
          try {{
            const ae = this.activeElement || document.activeElement;
            if (ae && (ae.tagName === 'TEXTAREA' || ae.tagName === 'INPUT') && typeof ae.value === 'string') {{
              const start = typeof ae.selectionStart === 'number' ? ae.selectionStart : 0;
              const end = typeof ae.selectionEnd === 'number' ? ae.selectionEnd : ae.value.length;
              captured = end > start ? ae.value.slice(start, end) : ae.value;
            }}
          }} catch {{}}
          if (!captured) {{
            try {{
              const sel = window.getSelection();
              if (sel) captured = String(sel.toString() || '');
            }} catch {{}}
          }}
          if (captured.length > 0) {{
            state.lastText = captured;
            if (state.isolate) {{
              return true;
            }}
          }}
        }}
        return origExecCommand.call(this, cmd, showUI, value);
      }};
      try {{
        Object.defineProperty(Document.prototype, 'execCommand', {{
          configurable: true,
          writable: true,
          value: wrappedExec,
        }});
      }} catch {{
        try {{
          Object.defineProperty(document, 'execCommand', {{
            configurable: true,
            writable: true,
            value: wrappedExec,
          }});
        }} catch {{}}
      }}
    }}
  }} catch {{}}

  // Tầng 3: Capture sự kiện 'copy' và bọc clipboardData.setData.
  try {{
    document.addEventListener(
      'copy',
      (e) => {{
        try {{
          const cd = e.clipboardData;
          if (!cd || typeof cd.setData !== 'function') return;
          const origSetData = cd.setData.bind(cd);
          cd.setData = (type, data) => {{
            const t = String(type || '').toLowerCase();
            if (t === 'text/plain' || t === 'text') {{
              state.lastText = String(data ?? '');
            }}
            if (!state.isolate) {{
              return origSetData(type, data);
            }}
          }};
          if (state.isolate) {{
            e.preventDefault();
          }}
        }} catch {{}}
      }},
      true
    );
  }} catch {{}}

  return true;
}})()"#
    )
}

/// Cài đặt interceptor cứu hộ clipboard trên trang hiện tại.
/// Khi `isolate_os_clipboard = true`, mọi lệnh copy sẽ lưu vào `window.__codexHubClipboard.lastText`
/// mà không ghi đè clipboard thật của người dùng.
pub async fn install_clipboard_salvage(
    session: &CdpPageSession,
    origin: Option<&str>,
    isolate_os_clipboard: bool,
    timeout: Duration,
) -> Result<(), HubError> {
    if !session.is_webview() {
        if let Some(orig) = origin {
            // Best-effort cấp quyền clipboard; bỏ qua nếu browser/profile không hỗ trợ.
            let _ = session
                .send_with_timeout(
                    "Browser.grantPermissions",
                    json!({
                        "origin": orig,
                        "permissions": ["clipboardReadWrite", "clipboardSanitizedWrite"],
                    }),
                    Duration::from_millis(1_000),
                )
                .await;
        }
    }

    let script = build_clipboard_salvage_script(isolate_os_clipboard);
    let _: bool = session.eval_json(&script, timeout).await?;
    Ok(())
}

/// Dựng script đọc bộ cứu hộ clipboard; không fallback sang OS clipboard khi hook đang bật chế độ cô lập.
pub fn build_read_salvaged_clipboard_script() -> &'static str {
    r#"(async () => {
  const st = window.__codexHubClipboard;
  if (st && typeof st.lastText === 'string') return st.lastText;
  if (st && st.installed && st.isolate) return null;
  if (navigator.clipboard && typeof navigator.clipboard.readText === 'function') {
    try {
      const txt = await navigator.clipboard.readText();
      return typeof txt === 'string' && txt.length > 0 ? txt : null;
    } catch {
      return null;
    }
  }
  return null;
})()"#
}

/// Đọc chuỗi văn bản đã được cứu hộ từ `window.__codexHubClipboard` (hoặc fallback `navigator.clipboard.readText()` khi chưa cô lập).
pub async fn read_salvaged_clipboard(
    session: &CdpPageSession,
    timeout: Duration,
) -> Result<Option<String>, HubError> {
    session
        .eval_json(build_read_salvaged_clipboard_script(), timeout)
        .await
}

/// Poll bộ cứu hộ clipboard mỗi `40ms` trong tối đa `max_wait` để trả về ngay khi có dữ liệu.
pub async fn poll_salvaged_clipboard(
    session: &CdpPageSession,
    max_wait: Duration,
) -> Option<String> {
    let deadline = Instant::now() + max_wait;
    loop {
        if let Ok(Some(text)) = read_salvaged_clipboard(session, Duration::from_millis(400)).await {
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    None
}

/// Xóa giá trị đệm trong bộ cứu hộ clipboard của tab hiện tại.
pub async fn clear_salvaged_clipboard(
    session: &CdpPageSession,
    timeout: Duration,
) -> Result<(), HubError> {
    let script = r#"(() => {
  if (window.__codexHubClipboard) window.__codexHubClipboard.lastText = null;
  return true;
})()"#;
    let _: bool = session.eval_json(script, timeout).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_helper_scrolls_monotonically_without_scroll_into_view() {
        assert!(JS_SCROLL_ELEMENT_TO_BOTTOM.contains("__codexScrollToBottom"));
        assert!(JS_SCROLL_ELEMENT_TO_BOTTOM.contains("getBoundingClientRect"));
        assert!(JS_SCROLL_ELEMENT_TO_BOTTOM.contains("scrollHeight"));
        assert!(JS_SCROLL_ELEMENT_TO_BOTTOM.contains("offsetHeight"));
        assert!(JS_SCROLL_ELEMENT_TO_BOTTOM.contains("__codexLastScrollSig"));
        assert!(!JS_SCROLL_ELEMENT_TO_BOTTOM.contains("scrollIntoView"));
    }

    #[test]
    fn clipboard_salvage_script_hooks_all_three_layers() {
        let script = build_clipboard_salvage_script(true);
        assert!(script.contains("Clipboard.prototype"));
        assert!(script.contains("Object.defineProperty"));
        assert!(script.contains("execCommand"));
        assert!(script.contains("addEventListener"));
        assert!(script.contains("'copy'"));
        assert!(script.contains("state.isolate = true"));
    }

    #[test]
    fn read_salvaged_clipboard_blocks_os_fallback_when_isolated() {
        let script = build_read_salvaged_clipboard_script();
        let isolate_guard = script
            .find("if (st && st.installed && st.isolate) return null;")
            .expect("missing isolate guard");
        let os_fallback = script
            .find("navigator.clipboard.readText()")
            .expect("missing fallback");
        assert!(isolate_guard < os_fallback);
    }
}
