//! Kiểm tra hạn mức sử dụng Gemini Web (`gemini.google.com/usage`) và nhận diện thông báo limit EN/VI.

use crate::detect_gemini_unusual_traffic;
use crate::url::{detect_gemini_signed_out_dom, is_gemini_auth_url, read_current_url};
use hub_cdp::CdpPageSession;
use hub_core::{
    compute_limit_bucket_severity, HubError, ProfileUsageSnapshot, ProviderId, UsageLimitBucket,
};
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

/// Nhận diện thông báo hết hạn mức EN/VI trong text ngắn ngoài vùng codeblock / `[[RESP]]`.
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
        || hub_core::has_protocol_envelope_marker(&cleaned)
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

/// Chuyển ảnh chụp DOM `/usage` sang `ProfileUsageSnapshot` kèm `buckets` có cấu trúc.
pub fn parse_gemini_usage_dom_snapshot(
    dom: &GeminiUsageDomSnapshot,
    profile_id: &str,
) -> ProfileUsageSnapshot {
    let mut buckets = Vec::new();
    let mut parts = Vec::new();
    let mut exhausted = false;
    let mut reset_at: Option<String> = None;

    for (idx, item) in dom.items.iter().enumerate() {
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
        let item_reset = item.reset_text.as_deref().and_then(|s| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        });
        if reset_at.is_none() {
            reset_at = item_reset.clone();
        }
        let remaining_pct = 100u32.saturating_sub(percent_used);
        let used_text = item
            .percent_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{percent_used}% used"));
        let id = item
            .test_id
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let bucket_id = if id.is_empty() {
            format!("bucket_{}", idx + 1)
        } else {
            id
        };
        let severity = compute_limit_bucket_severity(Some(percent_used)).to_string();
        let reset_note = item_reset
            .as_deref()
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        parts.push(format!("{label}: {used_text}{reset_note}"));
        buckets.push(UsageLimitBucket {
            id: bucket_id,
            label: label.to_string(),
            percent_used: Some(percent_used),
            used_text: Some(used_text),
            remaining_text: Some(format!("{remaining_pct}% left")),
            reset_at_ms: None,
            reset_text: item_reset,
            severity,
        });
    }

    let lines: Vec<&str> = dom
        .section_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    // Fallback nếu Google thay đổi `data-testid` trên thẻ `<li>`.
    if buckets.is_empty() && !lines.is_empty() {
        for (i, line) in lines.iter().enumerate() {
            let Some(pct) = extract_percent(Some(line)) else {
                continue;
            };
            if pct >= 100 {
                exhausted = true;
            }
            let prev = if i > 0 { lines[i - 1] } else { "" };
            let label = if !prev.is_empty() && !prev.contains('%') && prev != "info" {
                prev.to_string()
            } else {
                format!("Gemini quota {}", buckets.length_or_idx())
            };
            let severity = compute_limit_bucket_severity(Some(pct)).to_string();
            parts.push(format!("{label}: {pct}% used"));
            buckets.push(UsageLimitBucket {
                id: format!("fallback_{}", buckets.len() + 1),
                label,
                percent_used: Some(pct),
                used_text: Some((*line).to_string()),
                remaining_text: Some(format!("{}% left", 100u32.saturating_sub(pct))),
                reset_at_ms: None,
                reset_text: None,
                severity,
            });
        }
    }

    if buckets.is_empty() {
        let fallback_lines: Vec<&str> = lines.into_iter().take(8).collect();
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
            reset_at_ms: None,
            buckets: Vec::new(),
            source_url: Some(dom.url.clone()),
            source_kind: Some("dom-fallback".to_string()),
            scope_note: None,
            provider_updated_text: dom.updated_text.clone(),
            last_error: Some("Không tìm thấy chỉ số hạn mức trên trang Gemini Usage.".to_string()),
        };
    }

    let source_kind = if buckets.iter().any(|b| b.id.starts_with("fallback_")) {
        "dom-fallback"
    } else {
        "dom"
    };
    ProfileUsageSnapshot {
        provider: ProviderId::Gemini,
        profile_id: profile_id.to_string(),
        plan_name: format_gemini_plan_name(dom.plan_badge.as_deref()),
        exhausted,
        reset_at,
        summary: parts.join(" · "),
        reset_at_ms: None,
        buckets,
        source_url: Some(dom.url.clone()),
        source_kind: Some(source_kind.to_string()),
        scope_note: None,
        provider_updated_text: dom.updated_text.clone(),
        last_error: None,
    }
}

trait BucketNextIdx {
    fn length_or_idx(&self) -> usize;
}

impl BucketNextIdx for Vec<UsageLimitBucket> {
    fn length_or_idx(&self) -> usize {
        self.len() + 1
    }
}

/// Kiểm tra hạn mức trực tiếp qua `CdpPageSession` trên trang `/usage`.
pub async fn check_usage_limit_on_session(
    session: &CdpPageSession,
    usage_url: &str,
    profile_id: &str,
) -> Result<ProfileUsageSnapshot, HubError> {
    session.navigate(usage_url, Duration::from_secs(20)).await?;

    // Chờ island [data-usage-island-root] hydrate (tối đa 10s), đồng thời phát hiện sớm signed-out / unusual traffic.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let state = session
            .eval_value(
                r#"(() => ({
                  url: String(location.href || ''),
                  title: String(document.title || ''),
                  preview: ((document.body && document.body.innerText) || '').slice(0, 300),
                  hasItems: Boolean(document.querySelector('[data-usage-island-root] ul li[data-testid]')),
                  hasHeading: Boolean(document.querySelector('[data-usage-island-root] h1, section[data-host-theme] h1'))
                }))()"#,
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let url = state.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let title = state.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let preview = state.get("preview").and_then(|v| v.as_str()).unwrap_or("");
        let has_items = state
            .get("hasItems")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let has_heading = state
            .get("hasHeading")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if is_gemini_auth_url(url) || detect_gemini_signed_out_dom(session).await.unwrap_or(false) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::Gemini,
                profile_id: profile_id.to_string(),
                message: "Phiên Gemini đã đăng xuất khi kiểm tra hạn mức.".to_string(),
            });
        }
        if detect_gemini_unusual_traffic(url, title, preview) {
            return Err(HubError::SafeguardBlocked {
                provider: ProviderId::Gemini,
                message: format!(
                    "Google tạm chặn truy cập (unusual traffic/CAPTCHA) khi kiểm tra hạn mức tại {url}."
                ),
            });
        }
        if has_items {
            break;
        }
        if has_heading && tokio::time::Instant::now() + Duration::from_secs(6) >= deadline {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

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
    const spans = Array.from(li.querySelectorAll('span'))
      .filter((s) => s.getAttribute('aria-hidden') !== 'true')
      .map((s) => (s.innerText || s.textContent || '').trim())
      .filter(Boolean);
    const resetCandidates = spans.filter((t) => t !== 'info' && !t.includes('%') && t !== label && !t.includes('\n'));
    const resetMatch = /(?:resets?\s+(?:at\s+)?|đặt\s+lại\s+(?:vào\s+|lúc\s+)?)([^\n.]+)/i.exec(fullText);
    const resetText = resetCandidates[resetCandidates.length - 1] || (resetMatch ? resetMatch[0].trim() : null);
    return { testId, label, percentText, cssWidthPercent, resetText, fullText };
  });
  return {
    url: String(location.href || ''),
    planBadge,
    updatedText,
    items,
    sectionText: (root?.innerText || root?.textContent || '').slice(0, 6000),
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
            "[[RESP]]Limit reached is handled gracefully[[/RESP]]"
        )
        .is_none());
    }
}
