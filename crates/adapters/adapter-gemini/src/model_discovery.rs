//! Bộ khám phá danh sách model thực tế trên Mode Picker của Gemini Web (Dual-UI EN/VI).

use crate::selectors::{
    strip_gemini_ui_icon_tokens, GEMINI_COMPOSER, GEMINI_MODE_MENU, GEMINI_MODE_PICKER_TRIGGER,
    GEMINI_MODE_RADIO_ITEM, GEMINI_THINKING_LEVEL_TRIGGER,
};
use crate::url::{detect_gemini_signed_out_dom, is_gemini_auth_url, read_current_url};
use hub_cdp::{CdpPageSession, VerifiedCdpClick, VerifiedClickPolicy, VerifiedClickState};
use hub_core::{DiscoveredModel, HubError, ProviderId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

/// Một mục thô đọc được từ Mode Picker DOM của Gemini.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawGeminiDomModeItem {
    pub label: String,
    pub sublabel: Option<String>,
    pub mode_id: Option<String>,
    pub is_checked: bool,
    pub is_disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomMenuProbe {
    has_thinking_submenu: bool,
    items: Vec<RawGeminiDomModeItem>,
}

/// Chuẩn hóa slug model từ nhãn UI (ví dụ `"Helium 2.5"` -> `"gemini/helium-2.5"`).
pub fn normalize_gemini_slug_from_label(ui_label: &str) -> String {
    static NON_SLUG: OnceLock<Regex> = OnceLock::new();
    let re = NON_SLUG.get_or_init(|| Regex::new(r"[^a-z0-9.]+").expect("static regex valid"));
    let lower = ui_label.trim().to_ascii_lowercase();
    let part = re.replace_all(&lower, "-");
    let clean = part.trim_matches('-');
    if clean.is_empty() {
        "gemini/custom".to_string()
    } else {
        format!("gemini/{clean}")
    }
}

/// Chuyển nhãn UI EN/VI sang tên hiển thị sạch, loại bỏ token `New`/`Beta`/`Mới`/icon.
pub fn clean_gemini_ui_label(raw: &RawGeminiDomModeItem) -> String {
    static BADGE_RE: OnceLock<Regex> = OnceLock::new();
    static AUTO_RE: OnceLock<Regex> = OnceLock::new();
    static ADAPT_RE: OnceLock<Regex> = OnceLock::new();
    let badge_re = BADGE_RE
        .get_or_init(|| Regex::new(r"(?i)\b(?:new|beta|default|mới)\b").expect("static regex"));
    let auto_re = AUTO_RE.get_or_init(|| Regex::new(r"(?i)^(?:auto|tự\s*động)$").expect("static"));
    let adapt_re = ADAPT_RE.get_or_init(|| {
        Regex::new(r"(?i)adapts to your needs|thích ứng với nhu cầu").expect("static")
    });

    let lbl_stripped = strip_gemini_ui_icon_tokens(&raw.label);
    let lbl = badge_re.replace_all(&lbl_stripped, "").trim().to_string();
    if auto_re.is_match(&lbl) {
        return "Auto".to_string();
    }

    if let Some(sub_raw) = &raw.sublabel {
        let sub_stripped = strip_gemini_ui_icon_tokens(sub_raw);
        let sub = badge_re.replace_all(&sub_stripped, "").trim().to_string();
        if !sub.is_empty() && !adapt_re.is_match(&sub) {
            return sub;
        }
    }
    lbl
}

/// Chuẩn hóa danh sách mục đọc từ DOM thành `Vec<DiscoveredModel>`.
/// Luôn ưu tiên `gemini/auto` đứng đầu với `priority: 0`.
pub fn build_gemini_discovered_models(
    raw_items: &[RawGeminiDomModeItem],
    has_thinking_submenu: bool,
) -> Vec<DiscoveredModel> {
    static LEGACY_RE: OnceLock<Regex> = OnceLock::new();
    let legacy_re = LEGACY_RE
        .get_or_init(|| Regex::new(r"(?i)^(?:fast|thinking|pro|flash)\b").expect("static"));

    let mut cleaned: Vec<(&RawGeminiDomModeItem, String)> = Vec::new();
    for item in raw_items {
        if item.is_disabled {
            continue;
        }
        if item
            .mode_id
            .as_deref()
            .is_some_and(|id| id.trim().to_ascii_lowercase().starts_with("upsell_"))
        {
            continue;
        }
        if item.label.trim().is_empty() {
            continue;
        }
        let ui_label = clean_gemini_ui_label(item);
        if !ui_label.is_empty() {
            cleaned.push((item, ui_label));
        }
    }

    if cleaned.is_empty() {
        return Vec::new();
    }

    // Giao diện cổ điển (Fast / Thinking / Pro không có submenu Thinking level): giữ `gemini/auto` mặc định.
    if !has_thinking_submenu && cleaned.iter().all(|(_, lbl)| legacy_re.is_match(lbl)) {
        let mode_names: Vec<&str> = cleaned.iter().map(|(_, lbl)| lbl.as_str()).collect();
        return vec![DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: format!("Gemini Web - Auto ({})", mode_names.join(" / ")),
            supports_reasoning: false,
            priority: 0,
        }];
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    for (item, ui_label) in cleaned {
        let is_auto = ui_label.eq_ignore_ascii_case("auto");
        let full_slug = if is_auto {
            "gemini/auto".to_string()
        } else {
            normalize_gemini_slug_from_label(&ui_label)
        };
        if !seen.insert(full_slug.clone()) {
            continue;
        }
        let slug = full_slug
            .strip_prefix("gemini/")
            .unwrap_or(&full_slug)
            .to_string();
        results.push(DiscoveredModel {
            provider: ProviderId::Gemini,
            slug,
            remote_model_id: item.mode_id.clone(),
            display_name: format!("Gemini Web - {ui_label}"),
            supports_reasoning: !is_auto && has_thinking_submenu,
            priority: if is_auto { 0 } else { 10 },
        });
    }

    // Nếu menu không có mục Auto riêng (như Gemini Pro hiện Helium/Neon), luôn giữ `auto` làm mặc định ở priority 0.
    if !results.iter().any(|m| m.slug == "auto") {
        results.insert(
            0,
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "auto".to_string(),
                remote_model_id: None,
                display_name: "Gemini Web - Auto".to_string(),
                supports_reasoning: false,
                priority: 0,
            },
        );
    }

    // Đảm bảo `auto` đứng đầu và gán priority liên tục 0, 1, 2...
    results.sort_by_key(|m| if m.slug == "auto" { 0 } else { 1 });
    for (idx, model) in results.iter_mut().enumerate() {
        model.priority = idx as u32;
    }

    results
}

/// Quét danh sách model thực tế trên trang `/app` của Gemini qua `CdpPageSession`.
pub async fn discover_models_on_session(
    session: &CdpPageSession,
    home_url: &str,
    profile_id: &str,
) -> Result<Vec<DiscoveredModel>, HubError> {
    let cur = read_current_url(session).await.unwrap_or_default();
    if !cur.starts_with(home_url.trim_end_matches('/')) && !cur.contains("/app") {
        session.navigate(home_url, Duration::from_secs(20)).await?;
    }

    // Chờ composer hoặc mode picker hiển thị.
    wait_for_ready_control(session, Duration::from_secs(12)).await;

    let final_url = read_current_url(session).await.unwrap_or_default();
    if is_gemini_auth_url(&final_url)
        || detect_gemini_signed_out_dom(session).await.unwrap_or(false)
    {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: profile_id.to_string(),
            message: "Phiên Gemini đã đăng xuất. Chạy `codex-hub profiles login gemini main` để đăng nhập lại.".to_string(),
        });
    }

    let trigger_json = serde_json::to_string(GEMINI_MODE_PICKER_TRIGGER)
        .map_err(|e| HubError::Internal(format!("Serialize trigger lỗi: {e}")))?;
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU)
        .map_err(|e| HubError::Internal(format!("Serialize menu lỗi: {e}")))?;

    // Chờ riêng Mode Picker (trên Gemini Pro SPA nút picker thường hydrate chậm hơn composer 1-3s).
    let has_trigger =
        wait_for_selector(session, GEMINI_MODE_PICKER_TRIGGER, Duration::from_secs(5)).await;
    if !has_trigger {
        return Ok(vec![DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "Gemini Web - Auto".to_string(),
            supports_reasoning: false,
            priority: 0,
        }]);
    }
    let _ = trigger_json;

    let policy = VerifiedClickPolicy {
        max_attempts: 2,
        post_condition_timeout_ms: 2_000,
    };
    let _ = VerifiedCdpClick::click_selector(
        session,
        GEMINI_MODE_PICKER_TRIGGER,
        None,
        &policy,
        || async {
            let open: bool = session
                .eval_read_state(&format!(
                    "(() => {{ const m = document.querySelector({menu_json}); if (!m) return false; const st = getComputedStyle(m); return st.display !== 'none' && st.visibility !== 'hidden'; }})()"
                ))
                .await
                .unwrap_or(false);
            Ok(if open {
                VerifiedClickState::Satisfied
            } else {
                VerifiedClickState::Ready
            })
        },
    )
    .await?;

    let probe_js = build_menu_probe_js();
    let probe: DomMenuProbe = session.eval_read_state(&probe_js).await?;

    // Đóng menu gọn gàng bằng Escape.
    let _ = session
        .dispatch_key_event(
            "keyDown",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;
    let _ = session
        .dispatch_key_event(
            "keyUp",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;

    Ok(build_gemini_discovered_models(
        &probe.items,
        probe.has_thinking_submenu,
    ))
}

async fn wait_for_selector(session: &CdpPageSession, selector: &str, timeout: Duration) -> bool {
    let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"body\"".to_string());
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let ready: bool = session
            .eval_read_state(&format!(
                "(() => {{ const el = document.querySelector({sel_json}); if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }})()"
            ))
            .await
            .unwrap_or(false);
        if ready {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn wait_for_ready_control(session: &CdpPageSession, timeout: Duration) {
    let combined = format!("{GEMINI_COMPOSER}, {GEMINI_MODE_PICKER_TRIGGER}");
    let _ = wait_for_selector(session, &combined, timeout).await;
}

fn build_menu_probe_js() -> String {
    let menu_sel = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_sel = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let think_sel = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();

    format!(
        r#"(() => {{
  const menu = document.querySelector({menu_sel});
  if (!menu) return {{ hasThinkingSubmenu: false, items: [] }};
  const hasThinkingSubmenu = Boolean(menu.querySelector({think_sel}));
  const items = Array.from(menu.querySelectorAll({radio_sel}))
    .filter((el) => !el.closest('.submenu-container, [data-nested]'))
    .map((el) => {{
      const labelEl = el.querySelector('.label');
      const sublabelEl = el.querySelector('.sublabel');
      const lines = (el.innerText || el.textContent || '')
        .split(/\r?\n/)
        .map((l) => l.trim())
        .filter((l) => l.length > 0 && !/^(?:check(?:_small)?|done)$/i.test(l));
      const label = (labelEl?.innerText || labelEl?.textContent || '').trim() || lines[0] || '';
      const sublabel = (sublabelEl?.innerText || sublabelEl?.textContent || '').trim() || (lines.length > 1 ? lines.slice(1).join(' ') : null);
      const testId = el.getAttribute('data-test-id') || '';
      const m = /^bard-mode-option-(.+)$/i.exec(testId);
      const modeId = el.getAttribute('data-mode-id') || (m ? m[1] : null);
      const isChecked = el.getAttribute('aria-checked') === 'true' || el.hasAttribute('data-selected');
      const isDisabled = el.getAttribute('aria-disabled') === 'true' || el.hasAttribute('disabled');
      return {{ label, sublabel, modeId, isChecked, isDisabled }};
    }});
  return {{ hasThinkingSubmenu, items }};
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_modern_models_with_auto_first_and_filters_upsell() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Helium".into(),
                sublabel: Some("Deep reasoning".into()),
                mode_id: Some("helium".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Tự động".into(),
                sublabel: Some("Thích ứng với nhu cầu của bạn".into()),
                mode_id: Some("auto".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Ultra".into(),
                sublabel: None,
                mode_id: Some("upsell_ultra".into()),
                is_checked: false,
                is_disabled: false,
            },
        ];

        let models = build_gemini_discovered_models(&items, true);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slug, "auto");
        assert_eq!(models[0].priority, 0);
        assert!(!models[0].supports_reasoning);
        assert_eq!(models[1].slug, "deep-reasoning");
        assert_eq!(models[1].priority, 1);
        assert!(models[1].supports_reasoning);
    }

    #[test]
    fn collapses_legacy_fast_thinking_pro_without_submenu_to_auto() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Fast".into(),
                sublabel: None,
                mode_id: None,
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Thinking".into(),
                sublabel: None,
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Pro".into(),
                sublabel: None,
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
        ];
        let models = build_gemini_discovered_models(&items, false);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "auto");
        assert_eq!(models[0].priority, 0);
        assert!(models[0].display_name.contains("Fast / Thinking / Pro"));
    }
}
