//! Kiểm tra hạn mức sử dụng Gemini Web (`gemini.google.com/usage`) và nhận diện thông báo limit EN/VI.

use crate::url::{detect_gemini_signed_out_dom, is_gemini_auth_url, read_current_url};
use hub_cdp::CdpPageSession;
use hub_core::{HubError, ProfileUsageSnapshot, ProviderId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;

/// Một hạng mục hạn mức đọc được từ DOM trang `/usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageDomBucketItem {
    pub test_id: String,
    pub label: String,
    pub percent_text: Option<String>,
    pub css_width_percent: Option<f64>,
    pub reset_text: Option<String>,
    pub full_text: String,
}

/// Ảnh chụp DOM trang `/usage` của Gemini.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageDomSnapshot {
    pub url: String,
    pub plan_badge: Option<String>,
    pub updated_text: Option<String>,
    pub items: Vec<GeminiUsageDomBucketItem>,
    pub section_text: String,
}

/// Chuẩn hóa tên gói Gemini từ badge trên trang `/usage`.
pub fn format_gemini_plan_name(badge: Option<&str>) -> Option<String> {
    let clean = badge?.trim();
    if clean.is_empty() {
        return None;
    }
    let upper = clean.to_ascii_uppercase();
    let name = match upper.as_str() {
        "PRO" => "Gemini Pro".to_string(),
        "ULTRA" => "Gemini Ultra".to_string(),
        "PLUS" => "Gemini Plus".to_string(),
        "FREE" => "Gemini Free".to_string(),
        _ if clean.to_ascii_lowercase().starts_with("gemini") => clean.to_string(),
        _ => format!("Gemini {clean}"),
    };
    Some(name)
}

/// Nhận diện thông báo hết hạn mức EN/VI trong text ngắn ngoài vùng codeblock / `<webResponse>`.
pub fn detect_gemini_limit_reached_error(raw_text: &str) -> Option<String> {
    static LIMIT_RE: OnceLock<Regex> = OnceLock::new();
    static SUFFIX_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    let limit_re = LIMIT_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\blimit\s+reached\b|\blimit\s+resets\b|you['’]ve\s+reached.*limit|đạt\s+đến\s+giới\s+hạn|đã\s+đạt\s+giới\s+hạn|hết\s+hạn\s+mức",
        )
        .expect("static regex")
    });
    let suffix_re = SUFFIX_RE.get_or_init(|| {
        Regex::new(r"(?i)\s+(?:See\s+usage|Xem\s+mức\s+sử\s+dụng)\.?$").expect("static regex")
    });
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").expect("static regex"));

    let collapsed = ws_re.replace_all(raw_text, " ");
    let cleaned = suffix_re.replace(&collapsed, "").trim().to_string();
    if cleaned.is_empty()
        || cleaned.chars().count() > 400
        || cleaned.contains("<webResponse")
        || cleaned.contains("<tool_call")
        || cleaned.contains("```")
    {
        return None;
    }
    limit_re.is_match(&cleaned).then_some(cleaned)
}

/// Tách gợi ý mốc reset (ví dụ `"14:36"` hoặc `"7 Dec, 14:36"`) từ thông báo limit.
pub fn extract_reset_at_hint(raw_text: &str) -> Option<String> {
    static RESET_RE: OnceLock<Regex> = OnceLock::new();
    let re = RESET_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:resets?\s+(?:at\s+)?|đặt\s+lại\s+(?:vào\s+|lúc\s+)?)([A-Za-z0-9,:\s/]+?)(?:\.|$)",
        )
        .expect("static regex")
    });
    let caps = re.captures(raw_text)?;
    let hint = caps.get(1)?.as_str().trim();
    (!hint.is_empty()).then(|| hint.to_string())
}

fn extract_percent(raw: Option<&str>) -> Option<u32> {
    static PCT_RE: OnceLock<Regex> = OnceLock::new();
    let re = PCT_RE.get_or_init(|| Regex::new(r"(\d+(?:[.,]\d+)?)\s*%").expect("static regex"));
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    let caps = re.captures(text)?;
    let num_str = caps.get(1)?.as_str().replace(',', ".");
    let val: f64 = num_str.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some(val.round().clamp(0.0, 100.0) as u32)
}

/// Chuyển ảnh chụp DOM `/usage` sang `ProfileUsageSnapshot`.
pub fn parse_gemini_usage_dom_snapshot(
    dom: &GeminiUsageDomSnapshot,
    profile_id: &str,
) -> ProfileUsageSnapshot {
    let mut parts = Vec::new();
    let mut exhausted = false;
    let mut reset_at: Option<String> = None;

    for item in &dom.items {
        let label = item.label.trim();
        if label.is_empty() {
            continue;
        }
        let pct = extract_percent(item.percent_text.as_deref())
            .or_else(|| extract_percent(Some(&item.full_text)))
            .or_else(|| {
                item.css_width_percent
                    .filter(|v| v.is_finite())
                    .map(|v| v.round().clamp(0.0, 100.0) as u32)
            });
        let Some(percent_used) = pct else {
            continue;
        };
        if percent_used >= 100 {
            exhausted = true;
        }
        if reset_at.is_none() {
            reset_at = item.reset_text.as_deref().and_then(|s| {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            });
        }
        let reset_note = item
            .reset_text
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!(" ({})", s.trim()))
            .unwrap_or_default();
        parts.push(format!("{label}: {percent_used}% used{reset_note}"));
    }

    if parts.is_empty() {
        let fallback_lines: Vec<&str> = dom
            .section_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(8)
            .collect();
        let summary = if fallback_lines.is_empty() {
            "Không đọc được số liệu hạn mức trên trang /usage.".to_string()
        } else {
            fallback_lines.join(" | ")
        };
        if detect_gemini_limit_reached_error(&summary).is_some() {
            exhausted = true;
            if reset_at.is_none() {
                reset_at = extract_reset_at_hint(&summary);
            }
        }
        return ProfileUsageSnapshot {
            provider: ProviderId::Gemini,
            profile_id: profile_id.to_string(),
            plan_name: format_gemini_plan_name(dom.plan_badge.as_deref()),
            exhausted,
            reset_at,
            summary,
        };
    }

    ProfileUsageSnapshot {
        provider: ProviderId::Gemini,
        profile_id: profile_id.to_string(),
        plan_name: format_gemini_plan_name(dom.plan_badge.as_deref()),
        exhausted,
        reset_at,
        summary: parts.join(" · "),
    }
}

/// Kiểm tra hạn mức trực tiếp qua `CdpPageSession` trên trang `/usage`.
pub async fn check_usage_limit_on_session(
    session: &CdpPageSession,
    usage_url: &str,
    profile_id: &str,
) -> Result<ProfileUsageSnapshot, HubError> {
    session.navigate(usage_url, Duration::from_secs(20)).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let final_url = read_current_url(session).await.unwrap_or_default();
    if is_gemini_auth_url(&final_url)
        || detect_gemini_signed_out_dom(session).await.unwrap_or(false)
    {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: profile_id.to_string(),
            message: "Phiên Gemini đã đăng xuất khi kiểm tra hạn mức.".to_string(),
        });
    }

    let js = r#"(() => {
  const root =
    document.querySelector('[data-usage-island-root]') ||
    document.querySelector('section[data-host-theme]') ||
    document.querySelector('main') ||
    document.body;
  const h1 = root?.querySelector('h1');
  const planBadge = h1?.nextElementSibling?.textContent?.trim() || null;
  const updatedText = root?.querySelector('[data-testid="usage-updated"]')?.innerText?.trim() || null;
  const items = Array.from(root?.querySelectorAll('ul li[data-testid]') || []).map((li) => {
    const testId = li.getAttribute('data-testid') || '';
    const strongs = Array.from(li.querySelectorAll('strong'))
      .map((s) => (s.innerText || s.textContent || '').trim())
      .filter(Boolean);
    const label = strongs[0] || '';
    const percentText = strongs.find((t) => /%/.test(t)) || strongs[1] || null;
    const barEl = li.querySelector('[style*="--x-width"]');
    let cssWidthPercent = null;
    if (barEl) {
      const m = /--x-width\s*:\s*([\d.]+)\s*%/.exec(barEl.getAttribute('style') || '');
      if (m) cssWidthPercent = Number(m[1]);
    }
    const fullText = (li.innerText || li.textContent || '').trim();
    const resetMatch = /(?:resets?\s+(?:at\s+)?|đặt\s+lại\s+(?:vào\s+|lúc\s+)?)([^\n.]+)/i.exec(fullText);
    const resetText = resetMatch ? resetMatch[0].trim() : null;
    return { testId, label, percentText, cssWidthPercent, resetText, fullText };
  });
  return {
    url: String(location.href || ''),
    planBadge,
    updatedText,
    items,
    sectionText: (root?.innerText || root?.textContent || '').slice(0, 2000),
  };
})()"#;

    let snap: GeminiUsageDomSnapshot = session.eval_json(js, Duration::from_secs(5)).await?;
    Ok(parse_gemini_usage_dom_snapshot(&snap, profile_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_snapshot_and_detects_exhaustion() {
        let dom = GeminiUsageDomSnapshot {
            url: "https://gemini.google.com/usage".into(),
            plan_badge: Some("PRO".into()),
            updated_text: Some("Just now".into()),
            items: vec![
                GeminiUsageDomBucketItem {
                    test_id: "current-usage".into(),
                    label: "Current usage".into(),
                    percent_text: Some("100% used".into()),
                    css_width_percent: Some(100.0),
                    reset_text: Some("Resets at 14:36".into()),
                    full_text: "Current usage 100% used Resets at 14:36".into(),
                },
                GeminiUsageDomBucketItem {
                    test_id: "weekly-usage".into(),
                    label: "Weekly usage".into(),
                    percent_text: Some("42% used".into()),
                    css_width_percent: None,
                    reset_text: None,
                    full_text: "Weekly usage 42% used".into(),
                },
            ],
            section_text: String::new(),
        };

        let parsed = parse_gemini_usage_dom_snapshot(&dom, "main");
        assert_eq!(parsed.plan_name.as_deref(), Some("Gemini Pro"));
        assert!(parsed.exhausted);
        assert_eq!(parsed.reset_at.as_deref(), Some("Resets at 14:36"));
        assert!(parsed.summary.contains("Current usage: 100% used"));
    }

    #[test]
    fn detects_limit_reached_messages_and_ignores_protocol_responses() {
        let msg = detect_gemini_limit_reached_error("Limit reached. Resets at 14:36. See usage.")
            .expect("must detect");
        assert_eq!(extract_reset_at_hint(&msg).as_deref(), Some("14:36"));

        assert!(
            detect_gemini_limit_reached_error("Đã đạt giới hạn sử dụng. Xem mức sử dụng.")
                .is_some()
        );
        assert!(detect_gemini_limit_reached_error(
            "<webResponse>Limit reached is handled gracefully</webResponse>"
        )
        .is_none());
    }
}
