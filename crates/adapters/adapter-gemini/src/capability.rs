//! Điều khiển Mode Picker & Thinking Level submenu trên Gemini Web (0-click fast-path + Dual-UI EN/VI).

use crate::selectors::{
    strip_gemini_ui_icon_tokens, GEMINI_MODE_MENU, GEMINI_MODE_PICKER_PRIMARY_TEXT,
    GEMINI_MODE_PICKER_SECONDARY_TEXT, GEMINI_MODE_RADIO_ITEM, GEMINI_SUBMENU_FALLBACK,
    GEMINI_TEMP_CHAT_OFF, GEMINI_TEMP_CHAT_ON, GEMINI_THINKING_LEVEL_TRIGGER,
};
use hub_cdp::{
    CdpPageSession, HumanInteractionDriver, VerifiedCdpClick, VerifiedClickPolicy,
    VerifiedClickState,
};
use hub_core::{HubError, ProviderId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;

/// Mức độ suy luận (Thinking level) trên Gemini Web.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GeminiThinkingEffort {
    Low,
    Medium,
    High,
}

impl GeminiThinkingEffort {
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        let lower = raw?.trim().to_ascii_lowercase();
        match lower.as_str() {
            "low" | "fast" | "minimal" | "thấp" | "nhanh" => Some(Self::Low),
            "medium" | "balanced" | "thinking" | "trung bình" | "trung binh" => Some(Self::Medium),
            "high" | "xhigh" | "pro" | "cao" => Some(Self::High),
            _ => None,
        }
    }

    pub fn matches_label(self, raw_label: &str) -> bool {
        let clean = strip_gemini_ui_icon_tokens(raw_label).to_ascii_lowercase();
        match self {
            Self::Low => {
                clean.starts_with("low")
                    || clean.starts_with("fast")
                    || clean.starts_with("thấp")
                    || clean.starts_with("nhanh")
            }
            Self::Medium => {
                clean.starts_with("medium")
                    || clean.starts_with("thinking")
                    || clean.starts_with("trung bình")
            }
            Self::High => {
                clean.starts_with("high") || clean.starts_with("pro") || clean.starts_with("cao")
            }
        }
    }
}

/// Mục tiêu chọn model/thinking cho lượt chạy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiCapabilityTarget {
    pub model_slug: String,
    pub reasoning_effort: Option<GeminiThinkingEffort>,
}

/// Kết quả chi tiết sau khi chạy `GeminiCapabilityPicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiCapabilityResult {
    pub fast_path_hit: bool,
    pub model_selected: bool,
    pub thinking_selected: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TriggerSnapshot {
    visible: bool,
    disabled: bool,
    primary_text: String,
    secondary_text: String,
    aria_label: String,
    raw_text: String,
}

/// Kiểm tra nhanh chuỗi UI có khớp `Auto` / `Tự động` hay không.
pub fn is_auto_mode_label(raw: &str) -> bool {
    static AUTO_RE: OnceLock<Regex> = OnceLock::new();
    let re = AUTO_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s\n])(?:auto|tự\s+động)(?:$|[\s\n])|adapts\s+to\s+your\s+needs|thích\s+ứng\s+với\s+nhu\s+cầu")
            .expect("static regex")
    });
    re.is_match(raw)
}

/// Rút trích effort hiện tại từ nhãn nút trigger (EN/VI).
pub fn parse_effort_from_ui_text(raw: &str) -> Option<GeminiThinkingEffort> {
    let cleaned = strip_gemini_ui_icon_tokens(raw).to_lowercase();
    for token in [
        "trung bình",
        "low",
        "fast",
        "medium",
        "high",
        "thấp",
        "nhanh",
        "cao",
    ] {
        if cleaned.contains(token) {
            return GeminiThinkingEffort::parse(Some(token));
        }
    }
    None
}

/// Bộ điều khiển Mode Picker trên Gemini Web.
pub struct GeminiCapabilityPicker;

impl GeminiCapabilityPicker {
    /// Bật Temporary Chat (best-effort) cho các lượt không retain tab.
    pub async fn ensure_temporary_chat(
        session: &CdpPageSession,
        driver: &HumanInteractionDriver,
    ) -> bool {
        let off_json = serde_json::to_string(GEMINI_TEMP_CHAT_OFF).unwrap_or_default();
        let on_json = serde_json::to_string(GEMINI_TEMP_CHAT_ON).unwrap_or_default();

        let already_on: bool = session
            .eval_read_state(&format!("Boolean(document.querySelector({off_json}))"))
            .await
            .unwrap_or(false);
        if already_on {
            return true;
        }

        let has_btn: bool = session
            .eval_read_state(&format!("Boolean(document.querySelector({on_json}))"))
            .await
            .unwrap_or(false);
        if !has_btn {
            return false;
        }

        if driver
            .click_selector(session, GEMINI_TEMP_CHAT_ON, Duration::from_secs(2))
            .await
            .is_err()
        {
            return false;
        }

        session
            .eval_read_state(&format!("Boolean(document.querySelector({off_json}))"))
            .await
            .unwrap_or(false)
    }

    /// Đảm bảo Mode Picker và Thinking level khớp `target`.
    /// Trả về `fast_path_hit = true` (0 click!) khi trạng thái hiện tại đã khớp.
    pub async fn ensure_capability(
        session: &CdpPageSession,
        driver: &HumanInteractionDriver,
        target: &GeminiCapabilityTarget,
        profile_id: &str,
    ) -> Result<GeminiCapabilityResult, HubError> {
        let is_auto_target = target.model_slug.is_empty()
            || target.model_slug.eq_ignore_ascii_case("auto")
            || target.model_slug.eq_ignore_ascii_case("gemini/auto");

        let wait_timeout = if is_auto_target {
            MODE_PICKER_AUTO_WAIT_TIMEOUT
        } else {
            MODE_PICKER_WAIT_TIMEOUT
        };
        let snap =
            wait_for_trigger_snapshot(session, wait_timeout, MODE_PICKER_POLL_INTERVAL).await?;

        if !snap.visible {
            // Nếu không thấy nút picker nhưng target là auto mặc định thì cho qua.
            if is_auto_target {
                return Ok(GeminiCapabilityResult {
                    fast_path_hit: true,
                    model_selected: true,
                    thinking_selected: target.reasoning_effort.is_none(),
                });
            }
            return Err(HubError::Upstream(format!(
                "Không tìm thấy nút Mode Picker của Gemini để chọn model '{}'",
                target.model_slug
            )));
        }

        if snap.disabled {
            return Err(HubError::Upstream(
                "Mode Picker của Gemini đang bị vô hiệu hóa".to_string(),
            ));
        }

        let combined_label = format!(
            "{} {} {} {}",
            snap.primary_text, snap.secondary_text, snap.aria_label, snap.raw_text
        );
        let clean_slug = target
            .model_slug
            .strip_prefix("gemini/")
            .unwrap_or(&target.model_slug)
            .to_ascii_lowercase();

        let model_already_matches = if is_auto_target {
            is_auto_mode_label(&combined_label)
        } else {
            strip_gemini_ui_icon_tokens(&combined_label)
                .to_ascii_lowercase()
                .contains(&clean_slug)
        };

        let effort_already_matches = match target.reasoning_effort {
            None => true,
            Some(req_eff) => parse_effort_from_ui_text(&combined_label) == Some(req_eff),
        };

        // 0-click fast-path!
        if model_already_matches && effort_already_matches {
            return Ok(GeminiCapabilityResult {
                fast_path_hit: true,
                model_selected: true,
                thinking_selected: true,
            });
        }

        let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
        let policy = VerifiedClickPolicy {
            max_attempts: 2,
            post_condition_timeout_ms: 2_000,
        };

        // Mở Mode Picker menu với VerifiedCdpClick (ưu tiên nút trigger đang hit-testable — tránh trúng nút bị ẩn/inert khi thu hẹp cửa sổ).
        let trig_expr = visible_trigger_element_expr();
        let visible_menu_expr = js_find_visible_mode_menu(&menu_json);
        let menu_open_js = format!("Boolean({visible_menu_expr})");
        if let Err(click_err) =
            VerifiedCdpClick::click_element_expr(session, &trig_expr, None, &policy, || async {
                let is_open: bool = session
                    .eval_read_state(&menu_open_js)
                    .await
                    .unwrap_or(false);
                Ok(if is_open {
                    VerifiedClickState::Satisfied
                } else {
                    VerifiedClickState::Ready
                })
            })
            .await
        {
            close_menu_escape(session).await;
            let dom_click_js = format!(
                "(() => {{ const el = ({trig_expr}); if (!el) return false; try {{ el.click(); return true; }} catch {{ return false; }} }})()"
            );
            let _: Result<bool, _> = session
                .eval_json(&dom_click_js, Duration::from_secs(2))
                .await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            let is_open_after_fallback: bool = session
                .eval_read_state(&menu_open_js)
                .await
                .unwrap_or(false);
            if !is_open_after_fallback {
                if is_auto_target {
                    return Ok(GeminiCapabilityResult {
                        fast_path_hit: false,
                        model_selected: true,
                        thinking_selected: target.reasoning_effort.is_none(),
                    });
                }
                return Err(HubError::Upstream(format!(
                    "Không mở được Mode Picker Gemini: {click_err}"
                )));
            }
        }

        // Tìm radio item khớp model mục tiêu (chờ render menu ngắn nếu radio items hydrate chậm).
        let mut model_selected = model_already_matches;
        if !model_selected {
            let match_info = wait_for_model_item_state(
                session,
                &clean_slug,
                is_auto_target,
                MODE_MENU_ITEM_WAIT_TIMEOUT,
                MODE_MENU_ITEM_POLL_INTERVAL,
            )
            .await?;
            if match_info.is_quota_locked {
                close_menu_escape(session).await;
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Gemini,
                    profile_id: profile_id.to_string(),
                    reset_at: None,
                    message: format!(
                        "Model '{}' đang bị khóa hoặc hết hạn mức trên tài khoản Gemini này",
                        target.model_slug
                    ),
                });
            }
            if let Some(target_expr) = match_info.element_expr {
                let item_click_res = VerifiedCdpClick::click_element_expr(
                    session,
                    &target_expr,
                    None,
                    &policy,
                    || async {
                        let s = read_trigger_snapshot(session)
                            .await
                            .unwrap_or(TriggerSnapshot {
                                visible: false,
                                disabled: false,
                                primary_text: String::new(),
                                secondary_text: String::new(),
                                aria_label: String::new(),
                                raw_text: String::new(),
                            });
                        let text =
                            format!("{} {} {}", s.primary_text, s.secondary_text, s.raw_text);
                        let ok = if is_auto_target {
                            is_auto_mode_label(&text)
                        } else {
                            strip_gemini_ui_icon_tokens(&text)
                                .to_ascii_lowercase()
                                .contains(&clean_slug)
                        };
                        Ok(if ok {
                            VerifiedClickState::Satisfied
                        } else {
                            VerifiedClickState::Ready
                        })
                    },
                )
                .await;
                if let Err(click_err) = item_click_res {
                    let dom_click_js = format!(
                        "(() => {{ const el = ({target_expr}); if (!el) return false; try {{ el.click(); return true; }} catch {{ return false; }} }})()"
                    );
                    let _: Result<bool, _> = session
                        .eval_json(&dom_click_js, Duration::from_secs(2))
                        .await;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    let s = read_trigger_snapshot(session)
                        .await
                        .unwrap_or(TriggerSnapshot {
                            visible: false,
                            disabled: false,
                            primary_text: String::new(),
                            secondary_text: String::new(),
                            aria_label: String::new(),
                            raw_text: String::new(),
                        });
                    let text = format!("{} {} {}", s.primary_text, s.secondary_text, s.raw_text);
                    let matched_after_fallback = if is_auto_target {
                        is_auto_mode_label(&text)
                    } else {
                        strip_gemini_ui_icon_tokens(&text)
                            .to_ascii_lowercase()
                            .contains(&clean_slug)
                    };
                    let menu_closed_after_fallback = !session
                        .eval_read_state::<bool>(&menu_open_js)
                        .await
                        .unwrap_or(false);
                    if !matched_after_fallback && !menu_closed_after_fallback {
                        close_menu_escape(session).await;
                        if !is_auto_target {
                            return Err(HubError::Upstream(format!(
                                "Không bấm được mục model '{}' trong Mode Picker: {click_err}",
                                target.model_slug
                            )));
                        }
                    }
                }
                model_selected = true;
            } else if !is_auto_target {
                let labels = read_menu_item_labels(session).await;
                close_menu_escape(session).await;
                return Err(HubError::Upstream(format!(
                    "Không tìm thấy mục model '{}' trong Mode Picker Gemini (các mục hiện có: {})",
                    target.model_slug,
                    if labels.is_empty() {
                        "trống".to_string()
                    } else {
                        labels.join(", ")
                    }
                )));
            }
        }

        // Chọn Thinking level nếu được yêu cầu và có submenu.
        let mut thinking_selected = effort_already_matches;
        if let Some(effort) = target.reasoning_effort {
            if !thinking_selected {
                thinking_selected = try_select_thinking_level(session, driver, effort).await;
            }
        }

        close_menu_escape(session).await;
        Ok(GeminiCapabilityResult {
            fast_path_hit: false,
            model_selected,
            thinking_selected,
        })
    }
}

struct MatchedModelItem {
    is_quota_locked: bool,
    element_expr: Option<String>,
}

/// Thời gian tối đa chờ nút `bard-mode-menu-button` hydrate trên tab mới (chọn model cụ thể).
const MODE_PICKER_WAIT_TIMEOUT: Duration = Duration::from_secs(7);
/// Thời gian chờ ngắn khi target là `auto` mặc định (vẫn giữ fast-path 0-click).
const MODE_PICKER_AUTO_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
const MODE_PICKER_POLL_INTERVAL: Duration = Duration::from_millis(150);
const MODE_MENU_ITEM_WAIT_TIMEOUT: Duration = Duration::from_millis(1_500);
const MODE_MENU_ITEM_POLL_INTERVAL: Duration = Duration::from_millis(120);

async fn wait_for_trigger_snapshot(
    session: &CdpPageSession,
    timeout: Duration,
    interval: Duration,
) -> Result<TriggerSnapshot, HubError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let snap = read_trigger_snapshot(session).await?;
        if snap.visible && !snap.disabled {
            return Ok(snap);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(snap);
        }
        tokio::time::sleep(interval).await;
    }
}

async fn wait_for_model_item_state(
    session: &CdpPageSession,
    clean_slug: &str,
    is_auto: bool,
    timeout: Duration,
    interval: Duration,
) -> Result<MatchedModelItem, HubError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let info = find_model_item_state(session, clean_slug, is_auto).await?;
        if info.is_quota_locked || info.element_expr.is_some() {
            return Ok(info);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(info);
        }
        tokio::time::sleep(interval).await;
    }
}

fn js_find_visible_mode_menu(menu_json: &str) -> String {
    format!(
        r#"(() => {{
  const menus = Array.from(document.querySelectorAll({menu_json}));
  for (const m of menus) {{
    const r = m.getBoundingClientRect();
    const st = getComputedStyle(m);
    if (r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden') {{
      return m;
    }}
  }}
  return document.querySelector({menu_json});
}})()"#
    )
}

async fn read_menu_item_labels(session: &CdpPageSession) -> Vec<String> {
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_json = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let visible_menu_expr = js_find_visible_mode_menu(&menu_json);
    let js = format!(
        r#"(() => {{
  const menu = {visible_menu_expr};
  if (!menu) return [];
  return Array.from(menu.querySelectorAll({radio_json}))
    .filter((el) => !el.closest('.submenu-container, [data-nested]'))
    .map((el) => (el.innerText || el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 60))
    .filter(Boolean);
}})()"#
    );
    session.eval_read_state(&js).await.unwrap_or_default()
}

async fn find_model_item_state(
    session: &CdpPageSession,
    clean_slug: &str,
    is_auto: bool,
) -> Result<MatchedModelItem, HubError> {
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_json = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let slug_json = serde_json::to_string(clean_slug).unwrap_or_default();
    let is_auto_js = if is_auto { "true" } else { "false" };
    let visible_menu_expr = js_find_visible_mode_menu(&menu_json);

    let js = format!(
        r#"(() => {{
  const menu = {visible_menu_expr};
  if (!menu) return {{ foundIndex: -1, isQuotaLocked: false }};
  const items = Array.from(menu.querySelectorAll({radio_json}))
    .filter((el) => !el.closest('.submenu-container, [data-nested]'));
  const targetSlug = {slug_json};
  const isAuto = {is_auto_js};
  for (let i = 0; i < items.length; i += 1) {{
    const el = items[i];
    const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
    const txt = (el.innerText || el.textContent || '').toLowerCase();
    const matched = isAuto
      ? /(?:^|[\s\n])(?:auto|tự\s+động)(?:$|[\s\n])/i.test(txt) || modeId === 'auto'
      : (modeId && modeId.includes(targetSlug)) || txt.includes(targetSlug);
    if (matched) {{
      const locked =
        modeId.startsWith('upsell_') ||
        el.getAttribute('aria-disabled') === 'true' ||
        el.hasAttribute('disabled');
      return {{ foundIndex: i, isQuotaLocked: locked }};
    }}
  }}
  return {{ foundIndex: -1, isQuotaLocked: false }};
}})()"#
    );

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProbeRes {
        found_index: i64,
        is_quota_locked: bool,
    }

    let res: ProbeRes = session.eval_read_state(&js).await?;
    let element_expr = if res.found_index >= 0 {
        Some(format!(
            "(() => {{ const menu = ({visible_menu_expr}) || document; const el = Array.from(menu.querySelectorAll({radio_json})).filter((item) => !item.closest('.submenu-container, [data-nested]'))[{}]; if (el && typeof el.scrollIntoView === 'function') {{ try {{ el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }}); }} catch {{}} }} return el || null; }})()",
            res.found_index
        ))
    } else {
        None
    };

    Ok(MatchedModelItem {
        is_quota_locked: res.is_quota_locked,
        element_expr,
    })
}

async fn try_select_thinking_level(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    effort: GeminiThinkingEffort,
) -> bool {
    let trigger_json = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    let submenu_json = serde_json::to_string(GEMINI_SUBMENU_FALLBACK).unwrap_or_default();

    let has_trigger: bool = session
        .eval_read_state(&format!("Boolean(document.querySelector({trigger_json}))"))
        .await
        .unwrap_or(false);
    if !has_trigger {
        return false;
    }

    // Hover trigger với timeout ngắn 450ms để mở submenu Thinking level.
    let _ = driver
        .hover_selector(
            session,
            GEMINI_THINKING_LEVEL_TRIGGER,
            Duration::from_millis(450),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(120)).await;

    let eff_key = match effort {
        GeminiThinkingEffort::Low => "low",
        GeminiThinkingEffort::Medium => "medium",
        GeminiThinkingEffort::High => "high",
    };

    let idx_js = format!(
        r#"(() => {{
  const sub = document.querySelector({submenu_json});
  if (!sub) return -1;
  const items = Array.from(sub.querySelectorAll('[role="menuitemradio"], [role="menuitem"], gem-menu-item'));
  const patterns = {{
    low: /^(?:low|fast|thấp|nhanh)\b/i,
    medium: /^(?:medium|thinking|trung\s*bình)\b/i,
    high: /^(?:high|pro|cao)\b/i,
  }};
  const re = patterns['{eff_key}'];
  for (let i = 0; i < items.length; i += 1) {{
    const txt = (items[i].innerText || items[i].textContent || '').trim();
    if (re.test(txt)) return i;
  }}
  return -1;
}})()"#
    );

    let idx: i64 = session.eval_read_state(&idx_js).await.unwrap_or(-1);
    if idx < 0 {
        return false;
    }

    let expr = format!(
        "Array.from((document.querySelector({submenu_json}) || document).querySelectorAll('[role=\"menuitemradio\"], [role=\"menuitem\"], gem-menu-item'))[{idx}]"
    );
    let policy = VerifiedClickPolicy {
        max_attempts: 1,
        post_condition_timeout_ms: 1_200,
    };
    VerifiedCdpClick::click_element_expr(session, &expr, None, &policy, || async {
        let s = read_trigger_snapshot(session)
            .await
            .unwrap_or(TriggerSnapshot {
                visible: false,
                disabled: false,
                primary_text: String::new(),
                secondary_text: String::new(),
                aria_label: String::new(),
                raw_text: String::new(),
            });
        let combined = format!("{} {} {}", s.primary_text, s.secondary_text, s.aria_label);
        Ok(if parse_effort_from_ui_text(&combined) == Some(effort) {
            VerifiedClickState::Satisfied
        } else {
            VerifiedClickState::Ready
        })
    })
    .await
    .is_ok()
}

/// Đoạn JS chọn nút Mode Picker theo đúng thứ tự ưu tiên (tránh fallback `aria-label` bắt nhầm nút khác
/// đứng trước trong DOM khi Gemini đổi layout responsive / WKWebView).
fn js_find_preferred_mode_trigger() -> &'static str {
    r#"(() => {
    const groups = [
      'button[data-test-id="bard-mode-menu-button"]',
      'button[data-test-id="mobile-mode-menu-button"]',
      'bard-mode-switcher button',
      'button[aria-haspopup="menu"][aria-label*="model" i], button[aria-haspopup="menu"][aria-label*="mô hình" i], button[aria-haspopup="menu"][aria-label*="mode" i], button[aria-haspopup="menu"][aria-label*="chế độ" i]',
    ];
    const isVis = (el) => {
      const r = el.getBoundingClientRect();
      const st = getComputedStyle(el);
      return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
    };
    const isInertOrDisabled = (el) => Boolean(
      el.disabled
      || el.getAttribute('aria-disabled') === 'true'
      || el.closest(':disabled, [aria-disabled="true"], [inert]')
    );
    const isHitTestable = (el) => {
      if (!isVis(el) || isInertOrDisabled(el)) return false;
      const st = getComputedStyle(el);
      if (st.pointerEvents === 'none') return false;
      const r = el.getBoundingClientRect();
      const x = r.left + r.width / 2;
      const y = r.top + r.height / 2;
      if (!Number.isFinite(x) || !Number.isFinite(y) || x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) {
        return false;
      }
      const hit = document.elementFromPoint(x, y);
      return Boolean(hit && (hit === el || el.contains(hit)));
    };
    let firstMatch = null;
    let firstVisible = null;
    for (const sel of groups) {
      const els = Array.from(document.querySelectorAll(sel));
      if (!firstMatch && els.length > 0) firstMatch = els[0];
      for (const el of els) {
        if (isHitTestable(el)) {
          return { el, visible: true };
        }
        if (!firstVisible && isVis(el) && !isInertOrDisabled(el)) {
          firstVisible = el;
        }
      }
    }
    if (firstVisible) return { el: firstVisible, visible: true };
    return { el: firstMatch, visible: false };
  })()"#
}

fn visible_trigger_element_expr() -> String {
    let finder = js_find_preferred_mode_trigger();
    format!(
        "(() => {{ const found = {finder}; const el = found && found.el; if (el && typeof el.scrollIntoView === 'function') {{ try {{ el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }}); }} catch {{}} }} return el || null; }})()"
    )
}

async fn read_trigger_snapshot(session: &CdpPageSession) -> Result<TriggerSnapshot, HubError> {
    let finder = js_find_preferred_mode_trigger();
    let pri = serde_json::to_string(GEMINI_MODE_PICKER_PRIMARY_TEXT).unwrap_or_default();
    let sec = serde_json::to_string(GEMINI_MODE_PICKER_SECONDARY_TEXT).unwrap_or_default();

    let js = format!(
        r#"(() => {{
  const found = {finder};
  const el = found && found.el;
  const visible = Boolean(found && found.visible);
  if (!el) return {{ visible: false, disabled: false, primaryText: '', secondaryText: '', ariaLabel: '', rawText: '' }};
  const disabled = Boolean(el.disabled || el.getAttribute('aria-disabled') === 'true');
  const p = el.querySelector({pri}) || document.querySelector({pri});
  const s = el.querySelector({sec}) || document.querySelector({sec});
  return {{
    visible,
    disabled,
    primaryText: (p?.innerText || p?.textContent || '').trim(),
    secondaryText: (s?.innerText || s?.textContent || '').trim(),
    ariaLabel: el.getAttribute('aria-label') || '',
    rawText: (el.innerText || el.textContent || '').trim(),
  }};
}})()"#
    );
    session.eval_read_state(&js).await
}

async fn close_menu_escape(session: &CdpPageSession) {
    let _ = session
        .dispatch_key_event(
            "keyDown",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(400),
        )
        .await;
    let _ = session
        .dispatch_key_event(
            "keyUp",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(400),
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_thinking_effort_bilingual() {
        assert_eq!(
            GeminiThinkingEffort::parse(Some("low")),
            Some(GeminiThinkingEffort::Low)
        );
        assert_eq!(
            GeminiThinkingEffort::parse(Some("Nhanh")),
            Some(GeminiThinkingEffort::Low)
        );
        assert_eq!(
            GeminiThinkingEffort::parse(Some("trung bình")),
            Some(GeminiThinkingEffort::Medium)
        );
        assert_eq!(
            GeminiThinkingEffort::parse(Some("high")),
            Some(GeminiThinkingEffort::High)
        );
        assert_eq!(
            GeminiThinkingEffort::parse(Some("Cao")),
            Some(GeminiThinkingEffort::High)
        );
    }

    #[test]
    fn detects_auto_mode_label_en_and_vi() {
        assert!(is_auto_mode_label("Auto"));
        assert!(is_auto_mode_label("Tự động — Thích ứng với nhu cầu"));
        assert!(!is_auto_mode_label("Pro 2.5"));
    }

    #[test]
    fn mode_trigger_finder_checks_inert_and_element_from_point() {
        let js = js_find_preferred_mode_trigger();
        assert!(js.contains("[inert]"));
        assert!(js.contains("document.elementFromPoint(x, y)"));
        assert!(js.contains("isHitTestable"));
        assert!(js.contains("pointerEvents"));
    }

    #[test]
    fn visible_mode_menu_finder_uses_query_selector_all_and_visibility() {
        let js = js_find_visible_mode_menu("\"[role='menu']\"");
        assert!(js.contains("querySelectorAll"));
        assert!(js.contains("getBoundingClientRect"));
        assert!(js.contains("display !== 'none'"));
        assert!(js.contains("visibility !== 'hidden'"));
    }
}
