//! Xử lý URL hội thoại, kiểm tra trạng thái đăng nhập (Auth / Guest DOM) và đóng hộp thoại phụ trên Gemini Web.

use crate::selectors::{GEMINI_DISCOVERY_CARD_DIALOG, GEMINI_DISCOVERY_CARD_DISMISS_BUTTON};
use hub_cdp::CdpPageSession;
use hub_core::HubError;
use regex::Regex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const GEMINI_ORIGIN: &str = "https://gemini.google.com";
pub const GEMINI_HOME_URL: &str = "https://gemini.google.com/app";
pub const GEMINI_USAGE_URL: &str = "https://gemini.google.com/usage";
pub const GEMINI_CONVERSATION_ID_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

const RESERVED_IDS: &[&str] = &[
    "new",
    "download",
    "extensions",
    "gems",
    "settings",
    "mystuff",
    "saved-info",
    "updates",
    "faq",
];

fn conversation_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{6,128}$").expect("static regex valid"))
}

fn conversation_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^/(?:u/\d+/)?app/([^/]+)/?$").expect("static regex valid"))
}

/// Chuẩn hóa và kiểm tra `conversation_id` của Gemini (loại bỏ id đặt trước như `new`, `settings`...).
pub fn normalize_gemini_conversation_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if RESERVED_IDS.contains(&lower.as_str()) {
        return None;
    }
    conversation_id_regex()
        .is_match(trimmed)
        .then(|| trimmed.to_string())
}

/// Tạo URL hội thoại chuẩn `https://gemini.google.com/app/<id>`.
pub fn build_gemini_conversation_url(base_origin: &str, conversation_id: &str) -> Option<String> {
    let normalized = normalize_gemini_conversation_id(conversation_id)?;
    let origin = base_origin.trim_end_matches('/');
    Some(format!("{origin}/app/{normalized}"))
}

/// Tách `conversation_id` từ URL Gemini.
pub fn parse_gemini_conversation_id(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path = if let Some(rest) = without_query.strip_prefix("https://") {
        let (host, p) = rest.split_once('/')?;
        if host != "gemini.google.com"
            && !host.starts_with("127.0.0.1")
            && !host.starts_with("localhost")
        {
            return None;
        }
        format!("/{p}")
    } else {
        let rest = without_query.strip_prefix("http://")?;
        let (host, p) = rest.split_once('/')?;
        if !host.starts_with("127.0.0.1") && !host.starts_with("localhost") {
            return None;
        }
        format!("/{p}")
    };

    let caps = conversation_path_regex().captures(&path)?;
    let id = caps.get(1)?.as_str();
    normalize_gemini_conversation_id(id)
}

/// Quyết định có cần điều hướng tab tới `target_url` hay không.
/// - Nếu có `existing_conversation_id`: chỉ điều hướng khi ID trên URL hiện tại không khớp
///   (chấp nhận `/u/0/app/<id>`, query `?hl=vi`, fragment `#...`, dấu `/` cuối).
/// - Nếu là cuộc trò chuyện mới (`None`): điều hướng khi đang ngoài `base_origin` hoặc đang ở 1 hội thoại cũ.
pub fn should_navigate_to_gemini_target(
    cur_url: &str,
    base_origin: &str,
    existing_conversation_id: Option<&str>,
) -> bool {
    let trimmed_url = cur_url.trim();
    let trimmed_origin = base_origin.trim().trim_end_matches('/');
    let cur_conv_id = parse_gemini_conversation_id(trimmed_url);

    if let Some(expected_id) = existing_conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return cur_conv_id.as_deref() != Some(expected_id);
    }

    !trimmed_url.starts_with(trimmed_origin) || cur_conv_id.is_some()
}

/// Kiểm tra URL có phải trang đăng nhập Google hay không.
pub fn is_gemini_auth_url(raw_url: &str) -> bool {
    let lower = raw_url.trim().to_ascii_lowercase();
    let host_part = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .and_then(|s| s.split('/').next())
        .unwrap_or("");
    matches!(
        host_part,
        "accounts.google.com" | "myaccount.google.com" | "gds.google.com" | "consent.google.com"
    )
}

/// Đọc URL hiện tại của tab từ `location.href`.
pub async fn read_current_url(session: &CdpPageSession) -> Result<String, HubError> {
    session.eval_read_state("String(location.href || '')").await
}

/// Phát hiện trạng thái Guest / đã đăng xuất ngay trên DOM `gemini.google.com/app`.
pub async fn detect_gemini_signed_out_dom(session: &CdpPageSession) -> Result<bool, HubError> {
    let js = r#"(() => {
  const host = (location.hostname || '').toLowerCase();
  if (
    host === 'accounts.google.com' ||
    host === 'myaccount.google.com' ||
    host === 'gds.google.com' ||
    host === 'consent.google.com'
  ) {
    return true;
  }
  const hasExplicitAttr = document.body?.getAttribute('data-gemini-signed-out') === 'true';
  if (hasExplicitAttr) return true;
  if (!host.includes('gemini.google.com')) return false;
  const accountControl = Boolean(
    document.querySelector(
      'a[href*="accounts.google.com/SignOutOptions"], a[aria-label*="Google Account" i], img[alt*="Google Account" i], button[aria-label*="Google Account" i]',
    ),
  );
  const hasGuestPromptText = Array.from(
    document.querySelectorAll('a, button, span, div, p'),
  ).some((el) => /sign in to save activity/i.test((el.textContent || '').trim()));
  const signInButton = Boolean(
    document.querySelector(
      'a[href*="accounts.google.com/ServiceLogin"], a[href*="accounts.google.com/InteractiveLogin"], a[href*="accounts.google.com/v3/signin"], a[aria-label*="Sign in" i], button[aria-label*="Sign in" i]',
    ) ||
      hasGuestPromptText ||
      Array.from(
        document.querySelectorAll(
          'a[href*="accounts.google.com"]:not([href*="SignOutOptions"]), button',
        ),
      ).some((el) =>
        /^(?:sign in|log in|đăng nhập)$/i.test((el.textContent || '').trim()),
      ),
  );
  return Boolean(signInButton && !accountControl);
})()"#;
    session.eval_read_state(js).await
}

/// Đóng hộp thoại giới thiệu tính năng (`discovery-card-dialog`) nếu đang hiển thị.
pub async fn dismiss_discovery_dialog_if_visible(
    session: &CdpPageSession,
) -> Result<bool, HubError> {
    let dialog_sel = serde_json::to_string(GEMINI_DISCOVERY_CARD_DIALOG)
        .map_err(|e| HubError::Internal(format!("Serialize dialog selector lỗi: {e}")))?;
    let dismiss_sel = serde_json::to_string(GEMINI_DISCOVERY_CARD_DISMISS_BUTTON)
        .map_err(|e| HubError::Internal(format!("Serialize dismiss selector lỗi: {e}")))?;
    let js = format!(
        r#"(() => {{
  const dlg = document.querySelector({dialog_sel});
  if (!dlg) return false;
  const style = getComputedStyle(dlg);
  if (style.display === 'none' || style.visibility === 'hidden') return false;
  const btn = document.querySelector({dismiss_sel});
  if (btn && typeof btn.click === 'function') {{
    btn.click();
    return true;
  }}
  return false;
}})()"#
    );
    Ok(session.eval_read_state(&js).await.unwrap_or(false))
}

/// Chờ Gemini cập nhật URL sang `/app/<conversation_id>` sau khi gửi prompt đầu tiên.
pub async fn wait_for_gemini_conversation_id(
    session: &CdpPageSession,
    timeout: Duration,
) -> Option<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(url) = read_current_url(session).await {
            if let Some(id) = parse_gemini_conversation_id(&url) {
                return Some(id);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_gemini_conversation_urls() {
        assert_eq!(
            parse_gemini_conversation_id("https://gemini.google.com/app/abc123def456?hl=vi"),
            Some("abc123def456".to_string())
        );
        assert_eq!(
            parse_gemini_conversation_id("https://gemini.google.com/u/1/app/xyz987654"),
            Some("xyz987654".to_string())
        );
        assert_eq!(
            parse_gemini_conversation_id("https://gemini.google.com/app/settings"),
            None
        );
        assert_eq!(
            parse_gemini_conversation_id("https://evil.example/app/abc123def456"),
            None
        );
    }

    #[test]
    fn detects_google_auth_urls() {
        assert!(is_gemini_auth_url(
            "https://accounts.google.com/ServiceLogin"
        ));
        assert!(is_gemini_auth_url("https://myaccount.google.com/intro"));
        assert!(!is_gemini_auth_url("https://gemini.google.com/app"));
    }

    #[test]
    fn avoids_unnecessary_navigation_for_retained_conversation_urls() {
        assert!(!should_navigate_to_gemini_target(
            "https://gemini.google.com/u/0/app/abc123456?hl=vi",
            "https://gemini.google.com",
            Some("abc123456"),
        ));
        assert!(should_navigate_to_gemini_target(
            "https://gemini.google.com/app/other12345",
            "https://gemini.google.com",
            Some("abc123456"),
        ));
        assert!(should_navigate_to_gemini_target(
            "https://gemini.google.com/app/abc123456",
            "https://gemini.google.com",
            None,
        ));
        assert!(!should_navigate_to_gemini_target(
            "https://gemini.google.com/app?hl=vi",
            "https://gemini.google.com",
            None,
        ));
    }
}
