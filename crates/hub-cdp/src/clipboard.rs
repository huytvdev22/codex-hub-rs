//! Đọc / cứu hộ nội dung clipboard (salvage) cô lập khỏi clipboard hệ thống của user.

use crate::session::CdpPageSession;
use hub_core::HubError;
use serde_json::json;
use std::time::Duration;

/// Cài đặt interceptor cứu hộ clipboard trên trang hiện tại.
/// Khi `isolate_os_clipboard = true`, lệnh `navigator.clipboard.writeText/write` sẽ lưu vào
/// `window.__codexHubClipboard.lastText` mà không ghi đè clipboard thật của người dùng.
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

    let isolate_flag = if isolate_os_clipboard {
        "true"
    } else {
        "false"
    };
    let script = format!(
        r#"(() => {{
  const state = window.__codexHubClipboard || {{ lastText: null, installed: false }};
  state.isolate = {isolate_flag};
  window.__codexHubClipboard = state;
  if (state.installed) return true;
  state.installed = true;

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
            for (const item of (items || [])) {{
              if (item && typeof item.getType === 'function' && item.types?.includes('text/plain')) {{
                const blob = await item.getType('text/plain');
                state.lastText = await blob.text();
                break;
              }}
            }}
          }},
          readText: async () => state.lastText ?? '',
        }},
      }});
    }} catch {{}}
    return true;
  }}

  const origWriteText = typeof clip.writeText === 'function' ? clip.writeText.bind(clip) : null;
  const origWrite = typeof clip.write === 'function' ? clip.write.bind(clip) : null;

  try {{
    clip.writeText = async (text) => {{
      state.lastText = String(text ?? '');
      if (!state.isolate && origWriteText) {{
        return origWriteText(text);
      }}
    }};
    clip.write = async (items) => {{
      for (const item of (items || [])) {{
        if (item && typeof item.getType === 'function' && item.types?.includes('text/plain')) {{
          const blob = await item.getType('text/plain');
          state.lastText = await blob.text();
          break;
        }}
      }}
      if (!state.isolate && origWrite) {{
        return origWrite(items);
      }}
    }};
  }} catch {{}}

  return true;
}})()"#
    );

    let _: bool = session.eval_json(&script, timeout).await?;
    Ok(())
}

/// Đọc chuỗi văn bản đã được cứu hộ từ `window.__codexHubClipboard` (hoặc fallback `navigator.clipboard.readText()`).
pub async fn read_salvaged_clipboard(
    session: &CdpPageSession,
    timeout: Duration,
) -> Result<Option<String>, HubError> {
    let script = r#"(async () => {
  const st = window.__codexHubClipboard;
  if (st && typeof st.lastText === 'string') return st.lastText;
  if (navigator.clipboard && typeof navigator.clipboard.readText === 'function') {
    try {
      const txt = await navigator.clipboard.readText();
      return typeof txt === 'string' && txt.length > 0 ? txt : null;
    } catch {
      return null;
    }
  }
  return null;
})()"#;
    session.eval_json(script, timeout).await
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
