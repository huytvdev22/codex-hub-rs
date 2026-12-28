//! Điều khiển Mode Picker & Thinking Level submenu trên Gemini Web (0-click fast-path + Dual-UI EN/VI).

use crate::selectors::{
    strip_gemini_ui_icon_tokens, GEMINI_MODE_MENU, GEMINI_MODE_PICKER_PRIMARY_TEXT,
    GEMINI_MODE_PICKER_SECONDARY_TEXT, GEMINI_MODE_RADIO_ITEM, GEMINI_SUBMENU_FALLBACK,
    GEMINI_TEMP_CHAT_OFF, GEMINI_TEMP_CHAT_ON, GEMINI_THINKING_LABEL_JS_REGEX,
    GEMINI_THINKING_LEVEL_TRIGGER,
};
use hub_cdp::{
    CdpPageSession, HumanInteractionDriver, VerifiedCdpClick, VerifiedClickPolicy,
    VerifiedClickState,
};
use hub_core::{HubError, ProviderId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const NO_THINKING_LEVEL_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
static NO_THINKING_LEVEL_CACHE: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn no_thinking_cache() -> &'static Mutex<HashMap<String, Instant>> {
    NO_THINKING_LEVEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn no_thinking_cache_key(profile_id: &str, clean_slug: &str) -> String {
    format!(
        "{}:{}",
        profile_id.trim().to_ascii_lowercase(),
        clean_slug.trim().to_ascii_lowercase()
    )
}

fn is_known_without_thinking_level(profile_id: &str, clean_slug: &str) -> bool {
    let key = no_thinking_cache_key(profile_id, clean_slug);
    let Ok(mut map) = no_thinking_cache().lock() else {
        return false;
    };
    if let Some(&saved_at) = map.get(&key) {
        if saved_at.elapsed() < NO_THINKING_LEVEL_CACHE_TTL {
            return true;
        }
        map.remove(&key);
    }
    false
}

fn mark_known_without_thinking_level(profile_id: &str, clean_slug: &str) {
    let key = no_thinking_cache_key(profile_id, clean_slug);
    if let Ok(mut map) = no_thinking_cache().lock() {
        map.insert(key, Instant::now());
    }
}

pub(crate) fn clear_known_without_thinking_level(profile_id: &str, clean_slug: &str) {
    let key = no_thinking_cache_key(profile_id, clean_slug);
    if let Ok(mut map) = no_thinking_cache().lock() {
        map.remove(&key);
    }
}

fn should_stop_waiting_auto_item(
    is_auto: bool,
    item_count: usize,
    stable_non_auto_polls: u8,
) -> bool {
    is_auto && item_count >= 2 && stable_non_auto_polls >= 2
}

fn should_skip_reopen_for_thinking(
    current_is_auto: bool,
    item_count: usize,
    has_thinking_trigger: bool,
) -> bool {
    !current_is_auto && item_count > 0 && !has_thinking_trigger
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThinkingSelectOutcome {
    Selected,
    TriggerMissing,
    Failed,
}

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
/// Trả về `None` nếu chuỗi chứa từ 2 mức khác nhau (ví dụ container gộp `Low / Medium / High`).
pub fn parse_effort_from_ui_text(raw: &str) -> Option<GeminiThinkingEffort> {
    let cleaned = strip_gemini_ui_icon_tokens(raw).to_lowercase();
    let mut found: Option<GeminiThinkingEffort> = None;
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
            if let Some(eff) = GeminiThinkingEffort::parse(Some(token)) {
                match found {
                    None => found = Some(eff),
                    Some(prev) if prev == eff => {}
                    Some(_) => return None,
                }
            }
        }
    }
    found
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

        let current_is_auto = is_auto_mode_label(&combined_label);
        let parsed_ui_effort = parse_effort_from_ui_text(&combined_label);
        if parsed_ui_effort.is_some() && !is_auto_target {
            clear_known_without_thinking_level(profile_id, &clean_slug);
        }

        let model_already_matches = if is_auto_target {
            current_is_auto
        } else {
            strip_gemini_ui_icon_tokens(&combined_label)
                .to_ascii_lowercase()
                .contains(&clean_slug)
        };

        let effort_already_matches = match target.reasoning_effort {
            None => true,
            Some(req_eff) => {
                parsed_ui_effort == Some(req_eff)
                    || (!is_auto_target && is_known_without_thinking_level(profile_id, &clean_slug))
            }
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
            ensure_mode_menu_open(session, &trig_expr, &menu_open_js, &policy).await
        {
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

        // Tìm radio item khớp model mục tiêu (chờ render menu ngắn nếu radio items hydrate chậm).
        let mut model_selected = model_already_matches;
        let mut skip_reopen_for_thinking = false;
        if !model_selected {
            let match_info = wait_for_model_item_state(
                session,
                &clean_slug,
                is_auto_target,
                MODE_MENU_ITEM_WAIT_TIMEOUT,
                MODE_MENU_ITEM_POLL_INTERVAL,
            )
            .await?;
            skip_reopen_for_thinking = !is_auto_target
                && should_skip_reopen_for_thinking(
                    current_is_auto,
                    match_info.item_count,
                    match_info.has_thinking_trigger,
                );
            if skip_reopen_for_thinking {
                mark_known_without_thinking_level(profile_id, &clean_slug);
            }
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
            if !thinking_selected && !skip_reopen_for_thinking {
                match try_select_thinking_level(
                    session,
                    driver,
                    effort,
                    &trig_expr,
                    &visible_menu_expr,
                    &menu_open_js,
                    &policy,
                    !model_already_matches,
                )
                .await
                {
                    ThinkingSelectOutcome::Selected => {
                        thinking_selected = true;
                        if !is_auto_target {
                            clear_known_without_thinking_level(profile_id, &clean_slug);
                        }
                    }
                    ThinkingSelectOutcome::TriggerMissing => {
                        if !is_auto_target {
                            mark_known_without_thinking_level(profile_id, &clean_slug);
                        }
                    }
                    ThinkingSelectOutcome::Failed => {}
                }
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
    item_count: usize,
    has_thinking_trigger: bool,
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
    let mut stable_non_auto_polls: u8 = 0;
    let mut prev_item_count: usize = 0;
    loop {
        let info = find_model_item_state(session, clean_slug, is_auto).await?;
        if info.is_quota_locked || info.element_expr.is_some() {
            return Ok(info);
        }
        if is_auto && info.item_count >= 2 {
            if info.item_count == prev_item_count {
                stable_non_auto_polls = stable_non_auto_polls.saturating_add(1);
            } else {
                prev_item_count = info.item_count;
                stable_non_auto_polls = 1;
            }
            if should_stop_waiting_auto_item(is_auto, info.item_count, stable_non_auto_polls) {
                return Ok(info);
            }
        } else {
            prev_item_count = info.item_count;
            stable_non_auto_polls = 0;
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

const JS_EFFORT_ITEM_SEL: &str =
    "[role=\"menuitemradio\"], [role=\"radio\"], [role=\"menuitem\"], gem-menu-item";

const JS_INLINE_EFFORT_HELPER: &str = r#"
  const iconTokRe = /\b(?:check_small|check_circle|check|done|radio_button_checked|radio_button_unchecked|keyboard_arrow_down|keyboard_arrow_up|keyboard_arrow_right|chevron_right|arrow_drop_down|expand_more|expand_less)\b/gi;
  const stripIcons = (s) => (s || '').replace(iconTokRe, ' ').replace(/\s+/g, ' ').trim();
  const ownFirstLine = (el) => {
    const raw = (el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map((l) => stripIcons(l))
      .find(Boolean);
    return (raw || '').toLowerCase();
  };
  const cleanFirstLine = (el) => {
    const labelEl = el.querySelector && el.querySelector('.label, .mode-title, .gds-label-l, [data-test-id*="label" i]');
    if (labelEl) {
      const fromLabel = stripIcons(labelEl.innerText || labelEl.textContent || '').toLowerCase();
      if (fromLabel) return fromLabel;
    }
    return ownFirstLine(el);
  };
  const strictEffortRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)$/i;
  const effortWithDescRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)\s+(?:fast\s+and\s+efficient|balanced\s+depth|extra\s+thorough|nhanh\s+và\s+hiệu\s+quả|độ\s+sâu\s+cân\s+bằng|cực\s+kỳ\s+kỹ\s+lưỡng)\b/i;
  const isEffortLabel = (s) => strictEffortRe.test(s) || effortWithDescRe.test(s);
  const effortBucket = (s) => {
    if (/^(?:minimal|low|tối\s*thiểu|thấp)\b/i.test(s)) return 'low';
    if (/^(?:medium|trung\s*bình)\b/i.test(s)) return 'medium';
    if (/^(?:high|xhigh|extra\s*high|cao|rất\s*cao)\b/i.test(s)) return 'high';
    return '';
  };
  const isModelModeId = (mid) => Boolean(mid && !/^(?:minimal|low|medium|high|xhigh|thinking_level|effort)/i.test(mid));
  const isSubmenuTriggerAttr = (el) => {
    const hp = (el.getAttribute('aria-haspopup') || '').toLowerCase();
    return hp === 'menu' || hp === 'true' || hp === 'listbox' || el.hasAttribute('aria-expanded');
  };
"#;

fn js_has_inline_effort_radios_expr(menu_var: &str) -> String {
    let think_trig_sel = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    let effort_sel = serde_json::to_string(JS_EFFORT_ITEM_SEL).unwrap_or_default();
    format!(
        r#"(() => {{
  const root = {menu_var};
  if (!root) return false;
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  {JS_INLINE_EFFORT_HELPER}
  const matched = new Set();
  for (const el of root.querySelectorAll({effort_sel})) {{
    if (!isVis(el)) continue;
    if (el.matches({think_trig_sel}) || isSubmenuTriggerAttr(el)) continue;
    const hdr = ownFirstLine(el);
    if (hdr.length > 0 && hdr.length <= 80 && thinkLabelRe.test(hdr)) continue;
    const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
    if (isModelModeId(modeId)) continue;
    const first = cleanFirstLine(el);
    if (isEffortLabel(first)) {{
      const b = effortBucket(first);
      if (b) matched.add(b);
    }}
  }}
  return matched.size >= 2;
}})()"#
    )
}

async fn read_menu_item_labels(session: &CdpPageSession) -> Vec<String> {
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_json = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let visible_menu_expr = js_find_visible_mode_menu(&menu_json);
    let thinking_trig_expr = js_find_thinking_trigger_expr(&visible_menu_expr);
    let inline_effort_expr = js_has_inline_effort_radios_expr("menu");
    let js = format!(
        r#"(() => {{
  const menu = {visible_menu_expr};
  if (!menu) return [];
  const hasInlineEffortRadios = {inline_effort_expr};
  const hasThinkingTrigger = Boolean(({thinking_trig_expr})) || hasInlineEffortRadios;
  {JS_INLINE_EFFORT_HELPER}
  return Array.from(menu.querySelectorAll({radio_json}))
    .filter((el) => {{
      if (el.closest('.submenu-container, [data-nested]')) return false;
      if (!hasThinkingTrigger) return true;
      const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
      if (isEffortLabel(cleanFirstLine(el)) && !isModelModeId(modeId)) return false;
      return true;
    }})
    .map((el) => (el.innerText || el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 60))
    .filter(Boolean);
}})()"#
    );
    session.eval_read_state(&js).await.unwrap_or_default()
}

fn js_filter_model_items_expr(visible_menu_expr: &str, radio_json: &str) -> String {
    let thinking_trig_expr = js_find_thinking_trigger_expr(visible_menu_expr);
    let inline_effort_expr = js_has_inline_effort_radios_expr("menu");
    format!(
        r#"(() => {{
  const menu = ({visible_menu_expr}) || document;
  const hasInlineEffortRadios = {inline_effort_expr};
  const hasThinkingTrigger = Boolean(({thinking_trig_expr})) || hasInlineEffortRadios;
  {JS_INLINE_EFFORT_HELPER}
  return Array.from(menu.querySelectorAll({radio_json})).filter((el) => {{
    if (el.closest('.submenu-container, [data-nested]')) return false;
    if (!hasThinkingTrigger) return true;
    const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
    if (isEffortLabel(cleanFirstLine(el)) && !isModelModeId(modeId)) return false;
    return true;
  }});
}})()"#
    )
}

fn build_model_item_probe_js(clean_slug: &str, is_auto: bool) -> String {
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_json = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let slug_json = serde_json::to_string(clean_slug).unwrap_or_default();
    let is_auto_js = if is_auto { "true" } else { "false" };
    let visible_menu_expr = js_find_visible_mode_menu(&menu_json);
    let thinking_trig_expr = js_find_thinking_trigger_expr(&visible_menu_expr);
    let inline_effort_expr = js_has_inline_effort_radios_expr("menu");
    let items_expr = js_filter_model_items_expr(&visible_menu_expr, &radio_json);

    format!(
        r#"(() => {{
  const menu = {visible_menu_expr};
  if (!menu) return {{ foundIndex: -1, isQuotaLocked: false, itemCount: 0, hasThinkingTrigger: false }};
  const items = {items_expr};
  const hasInlineEffortRadios = {inline_effort_expr};
  const hasThinkingTrigger = Boolean(({thinking_trig_expr})) || hasInlineEffortRadios;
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
      return {{ foundIndex: i, isQuotaLocked: locked, itemCount: items.length, hasThinkingTrigger }};
    }}
  }}
  return {{ foundIndex: -1, isQuotaLocked: false, itemCount: items.length, hasThinkingTrigger }};
}})()"#
    )
}

async fn find_model_item_state(
    session: &CdpPageSession,
    clean_slug: &str,
    is_auto: bool,
) -> Result<MatchedModelItem, HubError> {
    let menu_json = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_json = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let visible_menu_expr = js_find_visible_mode_menu(&menu_json);
    let items_expr = js_filter_model_items_expr(&visible_menu_expr, &radio_json);
    let js = build_model_item_probe_js(clean_slug, is_auto);

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProbeRes {
        found_index: i64,
        is_quota_locked: bool,
        #[serde(default)]
        item_count: usize,
        #[serde(default)]
        has_thinking_trigger: bool,
    }

    let res: ProbeRes = session.eval_read_state(&js).await?;
    let element_expr = if res.found_index >= 0 {
        Some(format!(
            "(() => {{ const el = ({items_expr})[{}]; if (el && typeof el.scrollIntoView === 'function') {{ try {{ el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }}); }} catch {{}} }} return el || null; }})()",
            res.found_index
        ))
    } else {
        None
    };

    Ok(MatchedModelItem {
        is_quota_locked: res.is_quota_locked,
        element_expr,
        item_count: res.item_count,
        has_thinking_trigger: res.has_thinking_trigger,
    })
}

async fn ensure_mode_menu_open(
    session: &CdpPageSession,
    trig_expr: &str,
    menu_open_js: &str,
    policy: &VerifiedClickPolicy,
) -> Result<(), String> {
    let already_open: bool = session.eval_read_state(menu_open_js).await.unwrap_or(false);
    if already_open {
        return Ok(());
    }
    if let Err(click_err) =
        VerifiedCdpClick::click_element_expr(session, trig_expr, None, policy, || async {
            let is_open: bool = session.eval_read_state(menu_open_js).await.unwrap_or(false);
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
        let is_open_after_fallback: bool =
            session.eval_read_state(menu_open_js).await.unwrap_or(false);
        if !is_open_after_fallback {
            return Err(click_err.to_string());
        }
    }
    Ok(())
}

/// Dựng biểu thức JS tìm dòng trigger `Thinking level` / `Cấp độ tư duy` bên trong `visible_menu` đang mở (EN/VI).
fn js_find_thinking_trigger_expr(visible_menu_expr: &str) -> String {
    let trigger_json = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    format!(
        r#"(() => {{
  const menu = ({visible_menu_expr});
  if (!menu) return null;
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  {JS_INLINE_EFFORT_HELPER}
  const preferred = Array.from(menu.querySelectorAll({trigger_json})).filter((el) => isVis(el) && !el.closest('.submenu-container, [data-nested]'));
  if (preferred.length > 0) {{
    const byText = preferred.find((el) => thinkLabelRe.test(ownFirstLine(el)) || thinkLabelRe.test(el.innerText || el.textContent || ''));
    return byText || preferred[0];
  }}
  const candidates = Array.from(menu.querySelectorAll('[role="menuitem"], gem-menu-item, button, [aria-expanded], [role="button"], summary, .thinking-level, [data-test-id*="thinking" i]')).filter((el) => isVis(el) && !el.closest('.submenu-container, [data-nested]'));
  return candidates.find((el) => {{
    const hdr = ownFirstLine(el);
    return hdr.length > 0 && hdr.length <= 80 && thinkLabelRe.test(hdr);
  }}) || null;
}})()"#
    )
}

/// Dựng biểu thức JS tìm submenu Thinking level (hỗ trợ `[data-nested]`, `.submenu-container`, menu thứ 2, trigger bọc trực tiếp item con dạng `huytvdev27`, và inline accordion trong `mainMenu`).
fn js_find_thinking_submenu_expr(visible_menu_expr: &str) -> String {
    let submenu_json = serde_json::to_string(GEMINI_SUBMENU_FALLBACK).unwrap_or_default();
    let effort_sel_json = serde_json::to_string(JS_EFFORT_ITEM_SEL).unwrap_or_default();
    let trigger_json = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    let trigger_in_main_expr = js_find_thinking_trigger_expr("mainMenu");
    format!(
        r#"(() => {{
  const mainMenu = ({visible_menu_expr});
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  {JS_INLINE_EFFORT_HELPER}
  const isTriggerEl = (el) => {{
    if (el.matches({trigger_json}) || isSubmenuTriggerAttr(el)) return true;
    const hdr = ownFirstLine(el);
    return hdr.length > 0 && hdr.length <= 80 && thinkLabelRe.test(hdr);
  }};
  const hasEffortItems = (container) => {{
    const matched = new Set();
    for (const it of container.querySelectorAll({effort_sel_json})) {{
      if (it === container || !isVis(it) || isTriggerEl(it)) continue;
      const modeId = (it.getAttribute('data-mode-id') || '').toLowerCase();
      if (isModelModeId(modeId)) continue;
      const first = cleanFirstLine(it);
      if (isEffortLabel(first)) {{
        const b = effortBucket(first);
        if (b) matched.add(b);
      }}
    }}
    return matched.size >= 2;
  }};

  // 1. Ưu tiên selector submenu chuẩn đang visible (kể cả `.submenu-container` / `[data-nested]` không bọc thêm `[role="menu"]`)
  const direct = Array.from(document.querySelectorAll({submenu_json} + ', [role="menu"][data-nested], .submenu-container, [data-nested]')).filter(isVis);
  const directMatch = direct.find(hasEffortItems);
  if (directMatch) return directMatch;

  // 2. Fallback tìm mọi menu thứ 2 đang visible khác mainMenu và chứa mục Low/Medium/High
  const allMenus = Array.from(document.querySelectorAll('[role="menu"], gem-menu')).filter((m) => m !== mainMenu && isVis(m));
  const secondMenu = allMenus.find(hasEffortItems);
  if (secondMenu) return secondMenu;

  // 3. Fallback trigger bọc trực tiếp các item Low/Medium/High (như `AXMenuItem "Thinking level"` trên `huytvdev27`)
  if (mainMenu && isVis(mainMenu)) {{
    const trig = ({trigger_in_main_expr});
    if (trig && isVis(trig) && hasEffortItems(trig)) return trig;
  }}

  // 4. Fallback inline accordion / mobile thay thế nội dung tại chỗ bên trong mainMenu
  if (mainMenu && isVis(mainMenu)) {{
    const matchingRadios = new Set();
    for (const el of mainMenu.querySelectorAll({effort_sel_json})) {{
      if (!isVis(el) || isTriggerEl(el)) continue;
      const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
      if (isModelModeId(modeId)) continue;
      const first = cleanFirstLine(el);
      if (isEffortLabel(first)) {{
        const b = effortBucket(first);
        if (b) matchingRadios.add(b);
      }}
    }}
    if (matchingRadios.size >= 2) return mainMenu;
  }}
  return null;
}})()"#
    )
}

#[allow(clippy::too_many_arguments)]
async fn try_select_thinking_level(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    effort: GeminiThinkingEffort,
    trig_expr: &str,
    visible_menu_expr: &str,
    menu_open_js: &str,
    policy: &VerifiedClickPolicy,
    just_switched_model: bool,
) -> ThinkingSelectOutcome {
    // 2a. Sau khi chọn model (vd Helium), Gemini tự đóng Mode Picker -> mở lại nếu cần.
    let menu_open: bool = session.eval_read_state(menu_open_js).await.unwrap_or(false);
    if !menu_open {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Err(err) = ensure_mode_menu_open(session, trig_expr, menu_open_js, policy).await {
            tracing::warn!(%err, ?effort, "Không mở lại được Mode Picker để chọn Thinking level");
            return ThinkingSelectOutcome::Failed;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    // 2b. Chuẩn bị probe cả dòng trigger lẫn submenu/inline accordion (không thoát sớm nếu inline đã mở sẵn).
    let thinking_trig_expr = js_find_thinking_trigger_expr(visible_menu_expr);
    let probe_trig_js = format!(
        r#"(() => {{
  const el = ({thinking_trig_expr});
  if (!el) return {{ found: false, text: '' }};
  let headerText = '';
  try {{
    const clone = el.cloneNode(true);
    for (const child of clone.querySelectorAll('.submenu-container, [data-nested], [role="menuitemradio"], [role="radio"], [role="menuitem"], gem-menu-item')) {{
      child.remove();
    }}
    headerText = (clone.innerText || clone.textContent || '').replace(/\s+/g, ' ').trim();
  }} catch {{}}
  if (!headerText) {{
    headerText = (el.innerText || el.textContent || '').split(/\r?\n/).map((l) => l.trim()).find(Boolean) || '';
  }}
  return {{ found: true, text: headerText }};
}})()"#
    );
    #[derive(Deserialize)]
    struct ThinkingTrigProbe {
        found: bool,
        text: String,
    }

    let submenu_expr = js_find_thinking_submenu_expr(visible_menu_expr);
    let effort_sel_json = serde_json::to_string(JS_EFFORT_ITEM_SEL).unwrap_or_default();
    let trigger_json = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    let eff_key = match effort {
        GeminiThinkingEffort::Low => "low",
        GeminiThinkingEffort::Medium => "medium",
        GeminiThinkingEffort::High => "high",
    };

    let probe_item_js = format!(
        r#"(() => {{
  const mainMenu = ({visible_menu_expr});
  const sub = ({submenu_expr});
  if (!sub) return {{ subOpen: false, idx: -1, checked: false }};
  const isInlineMain = Boolean(mainMenu && sub === mainMenu);
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  {JS_INLINE_EFFORT_HELPER}
  const items = Array.from(sub.querySelectorAll({effort_sel_json}));
  const widePatterns = {{
    low: /^(?:low|fast|minimal|thấp|nhanh|tối\s*thiểu)\b/i,
    medium: /^(?:medium|thinking|trung\s*bình)\b/i,
    high: /^(?:high|xhigh|pro|cao|rất\s*cao)\b/i,
  }};
  const re = widePatterns['{eff_key}'];
  for (let i = 0; i < items.length; i += 1) {{
    const el = items[i];
    if (el === sub || !isVis(el)) continue;
    if (el.matches({trigger_json}) || isSubmenuTriggerAttr(el)) continue;
    const hdr = ownFirstLine(el);
    if (hdr.length > 0 && hdr.length <= 80 && thinkLabelRe.test(hdr)) continue;
    const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
    if (isInlineMain && isModelModeId(modeId)) continue;
    const first = cleanFirstLine(el);
    if (isInlineMain && !isEffortLabel(first)) continue;
    if (re.test(first)) {{
      const checked = el.getAttribute('aria-checked') === 'true'
        || el.getAttribute('aria-selected') === 'true'
        || el.hasAttribute('data-selected')
        || el.hasAttribute('data-checked')
        || el.getAttribute('data-state') === 'checked'
        || Boolean(el.querySelector && el.querySelector('[aria-checked="true"], [aria-selected="true"]'));
      return {{ subOpen: true, idx: i, checked }};
    }}
  }}
  return {{ subOpen: true, idx: -1, checked: false }};
}})()"#
    );

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SubmenuProbe {
        sub_open: bool,
        idx: i64,
        checked: bool,
    }

    let mut trig_probe: ThinkingTrigProbe = session
        .eval_read_state(&probe_trig_js)
        .await
        .unwrap_or(ThinkingTrigProbe {
            found: false,
            text: String::new(),
        });
    let mut sub_probe: SubmenuProbe =
        session
            .eval_read_state(&probe_item_js)
            .await
            .unwrap_or(SubmenuProbe {
                sub_open: false,
                idx: -1,
                checked: false,
            });

    // Nếu vừa chuyển từ model khác (vd Tự động -> Helium), chờ ngắn để React hydrate mục Thinking level.
    if just_switched_model && !trig_probe.found && !sub_probe.sub_open {
        let hydrate_deadline = std::time::Instant::now() + Duration::from_millis(500);
        while std::time::Instant::now() < hydrate_deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
            trig_probe =
                session
                    .eval_read_state(&probe_trig_js)
                    .await
                    .unwrap_or(ThinkingTrigProbe {
                        found: false,
                        text: String::new(),
                    });
            sub_probe = session
                .eval_read_state(&probe_item_js)
                .await
                .unwrap_or(SubmenuProbe {
                    sub_open: false,
                    idx: -1,
                    checked: false,
                });
            if trig_probe.found || sub_probe.sub_open {
                break;
            }
        }
    }

    // Chỉ coi là không có Thinking level khi CẢ trigger lẫn inline effort radios đều vắng mặt.
    if !trig_probe.found && !sub_probe.sub_open {
        tracing::debug!(?effort, "Mode Picker không có mục Thinking level (bỏ qua)");
        return ThinkingSelectOutcome::TriggerMissing;
    }

    // 2c. Fast-path bên trong menu:
    // Nếu submenu/inline đang mở sẵn thì chỉ tin trạng thái `checked` trên đúng radio mục tiêu.
    // Chỉ tin text trên header trigger khi submenu chưa mở (và text đã được lọc bỏ node con).
    if sub_probe.sub_open && sub_probe.idx >= 0 && sub_probe.checked {
        return ThinkingSelectOutcome::Selected;
    }
    if !sub_probe.sub_open
        && trig_probe.found
        && parse_effort_from_ui_text(&trig_probe.text) == Some(effort)
    {
        return ThinkingSelectOutcome::Selected;
    }

    // 2d. Nếu inline accordion / submenu chưa mở sẵn thì mới hover/click trigger.
    // Tuyệt đối không hover/click trigger nếu đã mở sẵn vì click sẽ làm đóng sập accordion!
    if !sub_probe.sub_open {
        // Mở submenu đa tầng: Thử 1 = DOM hover + CDP hover_selector
        let dom_hover_js = format!(
            r#"(() => {{
  const el = ({thinking_trig_expr});
  if (!el) return false;
  const r = el.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove']) {{
    try {{ el.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
  }}
  return true;
}})()"#
        );
        let _: Result<bool, _> = session
            .eval_json(&dom_hover_js, Duration::from_secs(1))
            .await;
        let _ = driver
            .hover_selector(
                session,
                GEMINI_THINKING_LEVEL_TRIGGER,
                Duration::from_millis(450),
            )
            .await;

        let hover_deadline = std::time::Instant::now() + Duration::from_millis(320);
        loop {
            if let Ok(p) = session
                .eval_read_state::<SubmenuProbe>(&probe_item_js)
                .await
            {
                sub_probe = p;
                if sub_probe.sub_open {
                    break;
                }
            }
            if std::time::Instant::now() >= hover_deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    // Thử 2 (quan trọng cho Native WebView & Base UI React ở cửa sổ hẹp): click trực tiếp + ArrowRight.
    if !sub_probe.sub_open {
        let sub_policy = VerifiedClickPolicy {
            max_attempts: 1,
            post_condition_timeout_ms: 800,
        };
        let click_open = VerifiedCdpClick::click_element_expr(
            session,
            &thinking_trig_expr,
            None,
            &sub_policy,
            || async {
                let open = session
                    .eval_read_state::<SubmenuProbe>(&probe_item_js)
                    .await
                    .map(|p| p.sub_open)
                    .unwrap_or(false);
                Ok(if open {
                    VerifiedClickState::Satisfied
                } else {
                    VerifiedClickState::Ready
                })
            },
        )
        .await;
        if click_open.is_err() {
            // Chỉ fallback DOM click nếu accordion chưa mở (aria-expanded !== 'true'), tránh double-toggle đóng sập lại.
            let dom_click_open_js = format!(
                r#"(() => {{
  const el = ({thinking_trig_expr});
  if (!el) return false;
  if (el.getAttribute('aria-expanded') === 'true') return true;
  try {{ el.focus(); }} catch {{}}
  try {{ el.click(); }} catch {{}}
  if (el.getAttribute('aria-expanded') !== 'true') {{
    try {{ el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'ArrowRight', code: 'ArrowRight', bubbles: true }})); }} catch {{}}
  }}
  return true;
}})()"#
            );
            let _: Result<bool, _> = session
                .eval_json(&dom_click_open_js, Duration::from_secs(1))
                .await;
        }
        let click_deadline = std::time::Instant::now() + Duration::from_millis(600);
        loop {
            if let Ok(p) = session
                .eval_read_state::<SubmenuProbe>(&probe_item_js)
                .await
            {
                sub_probe = p;
                if sub_probe.sub_open {
                    break;
                }
            }
            if std::time::Instant::now() >= click_deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    if !sub_probe.sub_open || sub_probe.idx < 0 {
        tracing::warn!(
            ?effort,
            sub_open = sub_probe.sub_open,
            idx = sub_probe.idx,
            "Không mở được hoặc không tìm thấy mục trong submenu Thinking level"
        );
        return ThinkingSelectOutcome::Failed;
    }

    if sub_probe.checked {
        return ThinkingSelectOutcome::Selected;
    }

    // 2f. Click chọn effort + post-condition tương thích cửa sổ hẹp (không chỉ đòi chữ trên header).
    // TUYỆT ĐỐI không fallback sang `document` nếu submenu biến mất giữa 2 lần eval, và kiểm chứng lại
    // đúng nhãn effort trước khi trả về phần tử (ngăn bấm nhầm `Auto` / `Helium` / `Neon` / `Thinking level`).
    let item_expr = format!(
        r#"(() => {{
  const mainMenu = ({visible_menu_expr});
  const sub = ({submenu_expr});
  if (!sub) return null;
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  {JS_INLINE_EFFORT_HELPER}
  const widePatterns = {{
    low: /^(?:low|fast|minimal|thấp|nhanh|tối\s*thiểu)\b/i,
    medium: /^(?:medium|thinking|trung\s*bình)\b/i,
    high: /^(?:high|xhigh|pro|cao|rất\s*cao)\b/i,
  }};
  const isValidEffortItem = (el) => {{
    if (!el || el === sub) return false;
    if (el.matches({trigger_json}) || isSubmenuTriggerAttr(el)) return false;
    const hdr = ownFirstLine(el);
    if (hdr.length > 0 && hdr.length <= 80 && thinkLabelRe.test(hdr)) return false;
    const modeId = (el.getAttribute('data-mode-id') || '').toLowerCase();
    if (isModelModeId(modeId)) return false;
    const first = cleanFirstLine(el);
    if (mainMenu && sub === mainMenu && !isEffortLabel(first)) return false;
    return widePatterns['{eff_key}'].test(first);
  }};
  const items = Array.from(sub.querySelectorAll({effort_sel_json}));
  let el = items[{}] || null;
  if (!isValidEffortItem(el)) {{
    el = items.find(isValidEffortItem) || null;
  }}
  if (el && typeof el.scrollIntoView === 'function') {{
    try {{ el.scrollIntoView({{ block: 'nearest', inline: 'nearest', behavior: 'instant' }}); }} catch {{}}
  }}
  return el || null;
}})()"#,
        sub_probe.idx
    );
    let verify_effort_applied = || async {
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
        let combined = format!(
            "{} {} {} {}",
            s.primary_text, s.secondary_text, s.aria_label, s.raw_text
        );
        if parse_effort_from_ui_text(&combined) == Some(effort) {
            return true;
        }
        if let Ok(p) = session
            .eval_read_state::<SubmenuProbe>(&probe_item_js)
            .await
        {
            if !p.sub_open || p.checked {
                return true;
            }
        } else {
            return true;
        }
        let main_open: bool = session.eval_read_state(menu_open_js).await.unwrap_or(false);
        if !main_open {
            return true;
        }
        if let Ok(t) = session
            .eval_read_state::<ThinkingTrigProbe>(&probe_trig_js)
            .await
        {
            if t.found && parse_effort_from_ui_text(&t.text) == Some(effort) {
                return true;
            }
        }
        false
    };

    let click_policy = VerifiedClickPolicy {
        max_attempts: 1,
        post_condition_timeout_ms: 1_200,
    };
    let clicked =
        VerifiedCdpClick::click_element_expr(session, &item_expr, None, &click_policy, || async {
            Ok(if verify_effort_applied().await {
                VerifiedClickState::Satisfied
            } else {
                VerifiedClickState::Ready
            })
        })
        .await;
    if clicked.is_ok() {
        return ThinkingSelectOutcome::Selected;
    }

    let fallback_click_js = format!(
        "(() => {{ const el = ({item_expr}); if (!el) return false; try {{ el.click(); return true; }} catch {{ return false; }} }})()"
    );
    let _: Result<bool, _> = session
        .eval_json(&fallback_click_js, Duration::from_secs(2))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ok = verify_effort_applied().await;
    if !ok {
        tracing::warn!(?effort, "Không xác nhận được Thinking level sau khi click");
        ThinkingSelectOutcome::Failed
    } else {
        ThinkingSelectOutcome::Selected
    }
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

    #[test]
    fn thinking_trigger_and_submenu_finders_handle_dual_ui_and_narrow_webview() {
        let trig_js = js_find_thinking_trigger_expr("document.body");
        assert!(trig_js.contains("thinking\\s*level"));
        assert!(trig_js.contains("cấp|mức"));
        assert!(trig_js.contains("tư\\s*duy"));
        assert!(trig_js.contains("suy\\s*(?:luận|nghĩ)"));
        assert!(trig_js.contains("hdr.length <= 80"));
        assert!(trig_js.contains("visible") || trig_js.contains("isVis"));

        let sub_js = js_find_thinking_submenu_expr("document.body");
        assert!(sub_js.contains("[role=\"menu\"][data-nested]"));
        assert!(sub_js.contains(".submenu-container, [data-nested]"));
        assert!(sub_js.contains("m !== mainMenu"));
        assert!(sub_js.contains("hasEffortItems(trig)"));
        assert!(sub_js.contains("matchingRadios.size >= 2"));
        assert!(sub_js.contains("check_small"));
        assert!(sub_js.contains("isTriggerEl"));
        assert!(sub_js.contains("isEffortLabel"));
        assert!(!sub_js.contains("|| direct[0]"));
    }

    #[test]
    fn parse_effort_from_ui_text_rejects_multi_effort_container_text() {
        assert_eq!(
            parse_effort_from_ui_text(
                "Thinking level\nLow\nFast and efficient\nMedium\nBalanced depth\nHigh\nExtra thorough"
            ),
            None
        );
        assert_eq!(
            parse_effort_from_ui_text("Cấp độ tư duy Thấp Trung bình Cao"),
            None
        );
        assert_eq!(
            parse_effort_from_ui_text("Thinking level · High"),
            Some(GeminiThinkingEffort::High)
        );
        assert_eq!(
            parse_effort_from_ui_text("Low Fast and efficient"),
            Some(GeminiThinkingEffort::Low)
        );
        assert_eq!(
            parse_effort_from_ui_text("Cấp độ tư duy: Trung bình"),
            Some(GeminiThinkingEffort::Medium)
        );
    }

    #[test]
    fn inline_effort_radios_expr_allows_nested_submenu_container() {
        let js = js_has_inline_effort_radios_expr("menu");
        assert!(js.contains("isEffortLabel"));
        assert!(js.contains("matched.size >= 2"));
        assert!(!js.contains("el.closest('.submenu-container, [data-nested]')"));
    }

    #[test]
    fn ignores_aria_haspopup_false_on_gemini_effort_items() {
        let inline_js = js_has_inline_effort_radios_expr("menu");
        let sub_js = js_find_thinking_submenu_expr("document.body");
        assert!(inline_js.contains("isSubmenuTriggerAttr"));
        assert!(sub_js.contains("isSubmenuTriggerAttr"));
        assert!(!inline_js.contains("hasAttribute('aria-haspopup')"));
        assert!(!sub_js.contains("hasAttribute('aria-haspopup')"));
    }

    #[test]
    fn stops_waiting_early_when_auto_absent_from_populated_menu() {
        assert!(!should_stop_waiting_auto_item(false, 2, 2));
        assert!(!should_stop_waiting_auto_item(true, 1, 3));
        assert!(!should_stop_waiting_auto_item(true, 2, 1));
        assert!(should_stop_waiting_auto_item(true, 2, 2));
        assert!(should_stop_waiting_auto_item(true, 3, 2));
    }

    #[test]
    fn skips_reopen_for_thinking_only_when_current_model_is_non_auto() {
        assert!(should_skip_reopen_for_thinking(false, 2, false));
        assert!(!should_skip_reopen_for_thinking(true, 2, false));
        assert!(!should_skip_reopen_for_thinking(false, 0, false));
        assert!(!should_skip_reopen_for_thinking(false, 2, true));
    }

    #[test]
    fn caches_missing_thinking_level_per_profile_and_model() {
        let profile = "test-no-thinking-profile-u4";
        clear_known_without_thinking_level(profile, "helium");
        clear_known_without_thinking_level(profile, "neon");
        assert!(!is_known_without_thinking_level(profile, "helium"));

        mark_known_without_thinking_level(profile, "Helium");
        assert!(is_known_without_thinking_level(profile, "helium"));
        assert!(is_known_without_thinking_level(
            " TEST-NO-THINKING-PROFILE-U4 ",
            "HELIUM"
        ));
        assert!(!is_known_without_thinking_level(profile, "neon"));

        clear_known_without_thinking_level(profile, "helium");
        assert!(!is_known_without_thinking_level(profile, "helium"));
    }

    #[test]
    fn model_item_probe_js_reports_item_count_and_thinking_trigger() {
        let js = build_model_item_probe_js("helium", false);
        assert!(js.contains("itemCount: items.length"));
        assert!(js.contains("hasThinkingTrigger"));
        assert!(js.contains("hasInlineEffortRadios"));
        assert!(js.contains("thinking\\s*level"));
        assert!(js.contains("cấp|mức"));
        assert!(js.contains("tư\\s*duy"));
    }
}
