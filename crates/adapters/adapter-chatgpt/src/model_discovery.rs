//! Bộ khám phá và lựa chọn model thực tế trên Radix Model Picker của ChatGPT Web (`chatgpt.com`).

use crate::selectors::{
    CHATGPT_COMPOSER, CHATGPT_MODEL_BADGE_FALLBACK, CHATGPT_MODEL_PICKER_TRIGGER,
    CHATGPT_MODEL_RADIO_ITEM, CHATGPT_MODEL_VIEW_TOGGLE, CHATGPT_OPEN_PICKER_MENU,
    CHATGPT_POWER_MENU_ITEM, CHATGPT_REASONING_SLIDER_ITEM, CHATGPT_REASONING_SLIDER_THUMB,
    CHATGPT_THINK_TOGGLE_SELECTOR,
};
use crate::{
    detect_chatgpt_cloudflare_challenge, is_chatgpt_auth_url, press_key, read_chatgpt_page_diag,
};
use hub_cdp::{CdpPageSession, VerifiedCdpClick, VerifiedClickPolicy, VerifiedClickState};
use hub_core::{DiscoveredModel, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const READY_WAIT_TIMEOUT: Duration = Duration::from_secs(15);
const SELECTOR_READY_TIMEOUT: Duration = Duration::from_secs(10);
const SELECTOR_QUICK_TIMEOUT: Duration = Duration::from_secs(4);
const MENU_OPEN_POST_TIMEOUT_MS: u64 = 2_500;
const RADIO_WAIT_TIMEOUT: Duration = Duration::from_millis(2_500);
const SUBMENU_SETTLE_DELAY: Duration = Duration::from_millis(240);

/// Một mục thô đọc được từ Radix Model Picker của ChatGPT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawChatGptDomModelItem {
    pub ui_label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_checked: bool,
    #[serde(default)]
    pub is_account_default: bool,
    #[serde(default)]
    pub remote_model_id: Option<String>,
    #[serde(default)]
    pub is_disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatGptMenuMeta {
    has_view_toggle: bool,
    #[serde(default)]
    has_reset: bool,
    #[serde(default)]
    toggle_first_line: String,
}

#[derive(Debug, PartialEq, Eq)]
enum SelectorReadiness {
    PickerReady,
    PickerDisabled,
    ThinkOnly,
    None,
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn is_valid_remote_model_id(raw: &str) -> bool {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if raw.len() < 2 {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn strip_chatgpt_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("chatgpt/") {
        &trimmed[8..]
    } else {
        trimmed
    }
}

/// Chuẩn hóa nhãn model trên dropdown ChatGPT (`GPT-5.4`, `GPT-5.6 Sol`, `GPT-4o Mini`...)
/// thành slug không tiền tố (giữ dấu `.` phiên bản).
pub fn normalize_chatgpt_model_slug(label: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in label.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches(|c| c == '-' || c == '.').to_string()
}

/// Chuẩn hóa slug có ưu tiên `remote_model_id` hợp lệ từ thuộc tính DOM.
pub fn normalize_chatgpt_slug_with_remote(ui_label: &str, remote_model_id: Option<&str>) -> String {
    if let Some(remote) = remote_model_id {
        let cleaned = strip_chatgpt_prefix(remote);
        if is_valid_remote_model_id(cleaned) {
            return cleaned.to_ascii_lowercase();
        }
    }
    normalize_chatgpt_model_slug(ui_label)
}

/// Kiểm tra các tiêu đề điều hướng giả trong menu ChatGPT để không nhặt nhầm thành model.
pub fn is_ignored_chatgpt_menu_label(label: &str) -> bool {
    let clean = collapse_whitespace(label).to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "" | "legacy models" | "more models" | "select model" | "reset to default" | "power"
    )
}

fn chatgpt_default_reasoning_levels() -> Vec<String> {
    vec!["low".to_string(), "medium".to_string(), "high".to_string()]
}

fn chatgpt_free_think_levels() -> Vec<String> {
    vec!["low".to_string(), "high".to_string()]
}

/// Ánh xạ số nấc của thanh trượt ngang ChatGPT sang danh sách mức reasoning chuẩn.
pub fn chatgpt_levels_for_slider_steps(step_count: usize) -> Vec<String> {
    match step_count {
        0 | 1 => Vec::new(),
        2 => vec!["low".to_string(), "high".to_string()],
        3 => vec!["low".to_string(), "medium".to_string(), "high".to_string()],
        _ => vec![
            "low".to_string(),
            "medium".to_string(),
            "high".to_string(),
            "xhigh".to_string(),
        ],
    }
}

/// Ánh xạ mức reasoning yêu cầu sang chỉ số nấc trên thanh trượt ngang `[min, max]`.
pub fn map_chatgpt_effort_to_slider_step(effort: &str, min: i64, max: i64) -> Option<i64> {
    if max <= min {
        return None;
    }
    let steps = max - min + 1;
    let key = effort.trim().to_ascii_lowercase();
    match steps {
        2 => match key.as_str() {
            "none" | "minimal" | "low" | "instant" | "off" => Some(min),
            "medium" | "med" | "high" | "xhigh" | "max" | "extended" | "extra" | "on" => Some(max),
            _ => None,
        },
        3 => match key.as_str() {
            "none" | "minimal" | "low" | "instant" => Some(min),
            "medium" | "med" => Some(min + 1),
            "high" | "xhigh" | "max" | "extended" | "extra" => Some(max),
            _ => None,
        },
        _ => match key.as_str() {
            "none" | "minimal" | "low" | "instant" => Some(min),
            "medium" | "med" => Some(min + 1),
            "high" => Some(min + 2),
            "xhigh" | "max" | "extended" | "extra" => Some(max),
            _ => None,
        },
    }
}

/// Ánh xạ mức reasoning yêu cầu sang trạng thái nút pill `Think` trên tài khoản ChatGPT Free.
pub fn map_chatgpt_effort_to_free_think_pressed(effort: &str) -> Option<bool> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "none" | "minimal" | "low" | "instant" | "off" => Some(false),
        "medium" | "med" | "high" | "xhigh" | "max" | "extended" | "extra" | "on" => Some(true),
        _ => None,
    }
}

/// Chuẩn hóa danh sách mục đọc từ DOM thành `Vec<DiscoveredModel>` (mặc định 3 mức thinking cho Plus/Pro).
pub fn build_chatgpt_discovered_models(
    raw_items: &[RawChatGptDomModelItem],
) -> Vec<DiscoveredModel> {
    let default_levels = chatgpt_default_reasoning_levels();
    build_chatgpt_discovered_models_with_levels(raw_items, &default_levels)
}

/// Chuẩn hóa danh sách mục đọc từ DOM kèm danh sách mức thinking thực tế của từng tài khoản ChatGPT.
pub fn build_chatgpt_discovered_models_with_levels(
    raw_items: &[RawChatGptDomModelItem],
    reasoning_levels: &[String],
) -> Vec<DiscoveredModel> {
    let supports_reasoning = !reasoning_levels.is_empty();
    let mut results = vec![DiscoveredModel {
        provider: ProviderId::ChatGpt,
        slug: "auto".to_string(),
        remote_model_id: None,
        display_name: "ChatGPT Web - Auto".to_string(),
        supports_reasoning,
        supported_reasoning_levels: reasoning_levels.to_vec(),
        priority: 0,
    }];
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert("auto".to_string());

    for item in raw_items {
        if item.is_disabled {
            continue;
        }
        let ui_label = collapse_whitespace(&item.ui_label);
        if ui_label.is_empty() || is_ignored_chatgpt_menu_label(&ui_label) {
            continue;
        }
        let remote_clean = item
            .remote_model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let slug = normalize_chatgpt_slug_with_remote(&ui_label, remote_clean);
        if slug.is_empty() || slug == "auto" || !seen.insert(slug.clone()) {
            continue;
        }
        let display_name = if ui_label.len() >= 7 && ui_label[..7].eq_ignore_ascii_case("chatgpt") {
            ui_label.clone()
        } else {
            format!("ChatGPT - {ui_label}")
        };
        let remote_model_id = Some(
            remote_clean
                .map(ToString::to_string)
                .unwrap_or_else(|| ui_label.clone()),
        );
        results.push(DiscoveredModel {
            provider: ProviderId::ChatGpt,
            slug,
            remote_model_id,
            display_name,
            supports_reasoning,
            supported_reasoning_levels: reasoning_levels.to_vec(),
            priority: results.len() as u32,
        });
    }

    for (idx, model) in results.iter_mut().enumerate() {
        model.priority = idx as u32;
    }

    results
}

/// Kiểm tra một ứng viên model trong menu ChatGPT có khớp `target_slug` hay không
/// (hỗ trợ cả slug mới có dấu `.` như `gpt-5.4`, slug cũ `gpt-5-4`, và nhãn ngắn kiểu `6.2 Sol`).
pub fn match_chatgpt_model_candidate(
    candidate_text: &str,
    remote_attr: Option<&str>,
    target_slug: &str,
) -> bool {
    let target = strip_chatgpt_prefix(target_slug).to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    let target_no_gpt = target.strip_prefix("gpt-").unwrap_or(&target);
    let matches_slug = |cand: &str| -> bool {
        if cand.is_empty() {
            return false;
        }
        let cand_no_gpt = cand.strip_prefix("gpt-").unwrap_or(cand);
        let cand_dash = cand.replace('.', "-");
        let cand_no_gpt_dash = cand_no_gpt.replace('.', "-");
        let target_dash = target.replace('.', "-");
        let target_no_gpt_dash = target_no_gpt.replace('.', "-");
        cand == target
            || cand_dash == target_dash
            || (!target_no_gpt.is_empty()
                && (cand_no_gpt == target_no_gpt || cand_no_gpt_dash == target_no_gpt_dash))
    };

    if let Some(remote) = remote_attr.map(strip_chatgpt_prefix) {
        let remote_lower = remote.to_ascii_lowercase();
        if matches_slug(&remote_lower) {
            return true;
        }
    }

    let first_line = candidate_text
        .lines()
        .next()
        .unwrap_or(candidate_text)
        .trim();
    let norm = normalize_chatgpt_model_slug(first_line);
    if matches_slug(&norm) {
        return true;
    }
    let short_norm =
        normalize_chatgpt_model_slug(&normalize_chatgpt_short_version_label(first_line));
    if matches_slug(&short_norm) {
        return true;
    }

    let line_lower = collapse_whitespace(first_line).to_ascii_lowercase();
    let target_spaced = target.replace('-', " ");
    let target_no_gpt_spaced = target_no_gpt.replace('-', " ");
    !line_lower.is_empty()
        && (line_lower.contains(&target)
            || line_lower.contains(&target_spaced)
            || (!target_no_gpt.is_empty()
                && (line_lower.contains(target_no_gpt)
                    || line_lower.contains(&target_no_gpt_spaced))))
}

async fn check_auth_or_cloudflare(
    session: &CdpPageSession,
    profile_id: &str,
) -> Result<(), HubError> {
    let (url, title, body, has_dom) = read_chatgpt_page_diag(session).await;
    if is_chatgpt_auth_url(&url) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::ChatGpt,
            profile_id: profile_id.to_string(),
            message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
        });
    }
    if let Some(reason) = detect_chatgpt_cloudflare_challenge(&url, &title, &body, has_dom) {
        return Err(HubError::SafeguardBlocked {
            provider: ProviderId::ChatGpt,
            message: format!(
                "ChatGPT đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
            ),
        });
    }
    Ok(())
}

async fn wait_for_composer_or_trigger(
    session: &CdpPageSession,
    profile_id: &str,
    timeout: Duration,
) -> Result<(), HubError> {
    let combined = format!("{CHATGPT_COMPOSER}, {CHATGPT_MODEL_PICKER_TRIGGER}");
    let sel_json = serde_json::to_string(&combined).unwrap_or_else(|_| "\"body\"".to_string());
    let deadline = Instant::now() + timeout;
    let mut last_diag: Option<Instant> = None;
    loop {
        let ready: bool = session
            .eval_read_state(&format!(
                r#"(() => {{
  const els = Array.from(document.querySelectorAll({sel_json}));
  return els.some((el) => {{
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }});
}})()"#
            ))
            .await
            .unwrap_or(false);
        if ready {
            return Ok(());
        }
        if last_diag
            .map(|t| t.elapsed() >= Duration::from_secs(1))
            .unwrap_or(true)
        {
            last_diag = Some(Instant::now());
            check_auth_or_cloudflare(session, profile_id).await?;
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    check_auth_or_cloudflare(session, profile_id).await
}

async fn probe_selector_readiness_once(session: &CdpPageSession) -> SelectorReadiness {
    let trig_json =
        serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let think_json =
        serde_json::to_string(CHATGPT_THINK_TOGGLE_SELECTOR).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const triggers = Array.from(document.querySelectorAll({trig_json})).filter(isVis);
  if (triggers.length > 0) {{
    const enabled = triggers.find((el) => !el.disabled && el.getAttribute('aria-disabled') !== 'true');
    return enabled ? 'picker-ready' : 'picker-disabled';
  }}
  const thinkBtns = Array.from(document.querySelectorAll({think_json})).filter((el) => {{
    if (!isVis(el) || el.disabled || el.getAttribute('aria-disabled') === 'true') return false;
    const txt = (el.innerText || el.textContent || '').toLowerCase();
    const pressed = el.getAttribute('aria-pressed');
    return txt.includes('think') && (pressed === 'true' || pressed === 'false');
  }});
  if (thinkBtns.length === 1) return 'think-only';
  return 'none';
}})()"#
    );
    match session
        .eval_read_state::<String>(&js)
        .await
        .unwrap_or_default()
        .as_str()
    {
        "picker-ready" => SelectorReadiness::PickerReady,
        "picker-disabled" => SelectorReadiness::PickerDisabled,
        "think-only" => SelectorReadiness::ThinkOnly,
        _ => SelectorReadiness::None,
    }
}

async fn wait_for_selector_readiness(
    session: &CdpPageSession,
    timeout: Duration,
) -> SelectorReadiness {
    let deadline = Instant::now() + timeout;
    let mut saw_disabled = false;
    loop {
        match probe_selector_readiness_once(session).await {
            SelectorReadiness::PickerReady => return SelectorReadiness::PickerReady,
            SelectorReadiness::ThinkOnly => return SelectorReadiness::ThinkOnly,
            SelectorReadiness::PickerDisabled => saw_disabled = true,
            SelectorReadiness::None => {}
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    if saw_disabled {
        SelectorReadiness::PickerDisabled
    } else {
        SelectorReadiness::None
    }
}

async fn is_composer_visible(session: &CdpPageSession) -> bool {
    let comp_json = serde_json::to_string(CHATGPT_COMPOSER).unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_read_state::<bool>(&format!(
            r#"(() => {{
  const els = Array.from(document.querySelectorAll({comp_json}));
  return els.some((el) => {{
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }});
}})()"#
        ))
        .await
        .unwrap_or(false)
}

async fn read_account_default_fallback(
    session: &CdpPageSession,
    reasoning_levels: &[String],
) -> Vec<DiscoveredModel> {
    let badge_json =
        serde_json::to_string(CHATGPT_MODEL_BADGE_FALLBACK).unwrap_or_else(|_| "\"\"".to_string());
    let hint = session
        .eval_read_state::<String>(&format!(
            r#"(() => {{
  const el = document.querySelector({badge_json});
  if (!el) return '';
  return ((el.innerText || el.textContent || '').split(/\r?\n/)[0] || '').trim();
}})()"#
        ))
        .await
        .unwrap_or_default();
    if hint.is_empty() || is_ignored_chatgpt_menu_label(&hint) {
        return vec![DiscoveredModel {
            provider: ProviderId::ChatGpt,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "ChatGPT Web - Auto".to_string(),
            supports_reasoning: !reasoning_levels.is_empty(),
            supported_reasoning_levels: reasoning_levels.to_vec(),
            priority: 0,
        }];
    }
    build_chatgpt_discovered_models_with_levels(
        &[RawChatGptDomModelItem {
            ui_label: hint,
            description: None,
            is_checked: true,
            is_account_default: true,
            remote_model_id: None,
            is_disabled: false,
        }],
        reasoning_levels,
    )
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatGptSliderProbe {
    found: bool,
    min: i64,
    max: i64,
    now: i64,
    step_dots: usize,
}

async fn probe_chatgpt_slider_state(session: &CdpPageSession) -> ChatGptSliderProbe {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let row_json =
        serde_json::to_string(CHATGPT_REASONING_SLIDER_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let thumb_json = serde_json::to_string(CHATGPT_REASONING_SLIDER_THUMB)
        .unwrap_or_else(|_| "\"\"".to_string());
    let power_json =
        serde_json::to_string(CHATGPT_POWER_MENU_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let trig_json =
        serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());

    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const trig = Array.from(document.querySelectorAll({trig_json})).find(isVis) || null;
  const triggerEffortAttr = trig
    ? (trig.getAttribute('data-reasoning-effort') || trig.getAttribute('data-effort') || '').trim().toLowerCase()
    : '';
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) {{
    return {{ found: false, min: 0, max: 0, now: 0, stepDots: 0 }};
  }}
  const power = menu.querySelector({power_json});
  const hasPowerItem = Boolean(power && isVis(power));
  const row = menu.querySelector({row_json}) || (hasPowerItem ? power : null);
  const thumb = (row && row.querySelector({thumb_json})) || menu.querySelector({thumb_json}) || menu.querySelector('input[type="range"]');
  const parseIntOr = (raw, fb) => {{
    if (raw === null || raw === undefined || String(raw).trim() === '') return fb;
    const n = Number(raw);
    return Number.isFinite(n) ? Math.round(n) : fb;
  }};
  let min = 0;
  let max = 0;
  let now = 0;
  let found = false;
  if (thumb) {{
    found = true;
    const isRange = thumb.tagName === 'INPUT' && thumb.type === 'range';
    min = parseIntOr(isRange ? thumb.min : thumb.getAttribute('aria-valuemin'), 0);
    max = parseIntOr(isRange ? thumb.max : thumb.getAttribute('aria-valuemax'), 0);
    now = parseIntOr(isRange ? thumb.value : thumb.getAttribute('aria-valuenow'), min);
  }}
  // Đếm các chấm tròn đánh dấu nấc bên trong container thanh trượt (phòng khi DOM ẩn aria-valuemax).
  let stepDots = 0;
  const trackContainer = row || (thumb ? thumb.closest('div')?.parentElement : null);
  if (trackContainer) {{
    const dots = Array.from(trackContainer.querySelectorAll('span, div')).filter((el) => {{
      if (el.children.length > 0) return false;
      const r = el.getBoundingClientRect();
      if (r.width < 2 || r.width > 12 || r.height < 2 || r.height > 12) return false;
      if (Math.abs(r.width - r.height) > 2) return false;
      const st = getComputedStyle(el);
      return st.borderRadius && (st.borderRadius.includes('999') || st.borderRadius.includes('50%') || parseFloat(st.borderRadius) >= r.width / 2 - 1);
    }});
    if (dots.length >= 2 && dots.length <= 6) stepDots = dots.length;
  }}
  return {{ found, min, max, now, stepDots }};
}})()"#
    );
    session
        .eval_read_state::<ChatGptSliderProbe>(&js)
        .await
        .unwrap_or_default()
}

async fn is_chatgpt_menu_open(session: &CdpPageSession) -> bool {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_read_state::<bool>(&format!(
            r#"(() => {{
  const menus = Array.from(document.querySelectorAll({menu_json}));
  return menus.some((m) => {{
    const r = m.getBoundingClientRect();
    const st = getComputedStyle(m);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }});
}})()"#
        ))
        .await
        .unwrap_or(false)
}

async fn ensure_chatgpt_menu_open(session: &CdpPageSession) -> bool {
    if is_chatgpt_menu_open(session).await {
        return true;
    }

    let policy = VerifiedClickPolicy {
        max_attempts: 2,
        post_condition_timeout_ms: MENU_OPEN_POST_TIMEOUT_MS,
    };
    let click_res = VerifiedCdpClick::click_selector(
        session,
        CHATGPT_MODEL_PICKER_TRIGGER,
        None,
        &policy,
        || async {
            Ok(if is_chatgpt_menu_open(session).await {
                VerifiedClickState::Satisfied
            } else {
                VerifiedClickState::Ready
            })
        },
    )
    .await;

    if click_res.is_ok() {
        return true;
    }

    // Fallback DOM click khi CDP click gặp vấn đề trên tab cold-start hoặc WebView.
    let trig_json =
        serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let _: Result<bool, _> = session
        .eval_json(
            &format!(
                r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const el = Array.from(document.querySelectorAll({trig_json})).find(isVis);
  if (!el) return false;
  try {{ el.click(); return true; }} catch {{ return false; }}
}})()"#
            ),
            Duration::from_secs(2),
        )
        .await;

    let deadline = Instant::now() + Duration::from_millis(1_500);
    loop {
        if is_chatgpt_menu_open(session).await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

async fn read_chatgpt_menu_meta(session: &CdpPageSession) -> ChatGptMenuMeta {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let toggle_json =
        serde_json::to_string(CHATGPT_MODEL_VIEW_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) return {{ hasViewToggle: false, hasReset: false, toggleFirstLine: '' }};
  const toggle = Array.from(menu.querySelectorAll({toggle_json})).find(isVis) || null;
  const hasReset = Array.from(menu.querySelectorAll('[role="menuitem"]'))
    .some((el) => /reset to default/i.test(el.textContent || ''));
  const toggleFirstLine = toggle
    ? ((toggle.innerText || toggle.textContent || '').trim().split(/\r?\n/)[0] || '').trim()
    : '';
  return {{ hasViewToggle: Boolean(toggle), hasReset, toggleFirstLine }};
}})()"#
    );
    session
        .eval_read_state::<ChatGptMenuMeta>(&js)
        .await
        .unwrap_or(ChatGptMenuMeta {
            has_view_toggle: false,
            has_reset: false,
            toggle_first_line: String::new(),
        })
}

/// Chuẩn hóa nhãn phiên bản ngắn từ simple view của ChatGPT
/// (ví dụ `"6"` -> `"GPT-6"`, `"5.4"` -> `"GPT-5.4"`, `"6.2 Sol"` -> `"GPT-6.2 Sol"`).
pub fn normalize_chatgpt_short_version_label(raw: &str) -> String {
    let clean = collapse_whitespace(raw);
    if clean.is_empty() {
        return clean;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.starts_with("gpt") || lower.starts_with("chatgpt") {
        return clean;
    }
    if clean.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        format!("GPT-{clean}")
    } else {
        clean
    }
}

async fn has_visible_chatgpt_radios(session: &CdpPageSession) -> bool {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let radio_json =
        serde_json::to_string(CHATGPT_MODEL_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_read_state::<bool>(&format!(
            r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const root = menus[menus.length - 1] || null;
  if (!root) return false;
  return Array.from(root.querySelectorAll({radio_json})).some(isVis);
}})()"#
        ))
        .await
        .unwrap_or(false)
}

async fn click_view_toggle_and_wait_radios(session: &CdpPageSession, wait_timeout: Duration) {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let toggle_json =
        serde_json::to_string(CHATGPT_MODEL_VIEW_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());

    // Ưu tiên VerifiedCdpClick (trên WKWebView gửi đầy đủ pointerdown -> mousedown -> focus -> pointerup -> mouseup -> click).
    let policy = VerifiedClickPolicy {
        max_attempts: 2,
        post_condition_timeout_ms: 2_000,
    };
    let toggle_res = VerifiedCdpClick::click_selector(
        session,
        CHATGPT_MODEL_VIEW_TOGGLE,
        None,
        &policy,
        || async {
            Ok(if has_visible_chatgpt_radios(session).await {
                VerifiedClickState::Satisfied
            } else {
                VerifiedClickState::Ready
            })
        },
    )
    .await;

    if toggle_res.is_ok() {
        tokio::time::sleep(Duration::from_millis(180)).await;
        return;
    }

    // Fallback JS dispatch đầy đủ chuỗi pointer/mouse events cho Radix DropdownMenu.Item.
    let clicked = session
        .eval_json::<bool>(
            &format!(
                r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) return false;
  const toggle = Array.from(menu.querySelectorAll({toggle_json})).find(isVis);
  if (!toggle) return false;
  const r = toggle.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  try {{ toggle.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
  try {{ toggle.dispatchEvent(new MouseEvent('mousedown', opts)); }} catch {{}}
  if (typeof toggle.focus === 'function') toggle.focus();
  try {{ toggle.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
  try {{ toggle.dispatchEvent(new MouseEvent('mouseup', opts)); }} catch {{}}
  try {{ toggle.click(); return true; }} catch {{ return false; }}
}})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or(false);

    if !clicked {
        return;
    }

    let deadline = Instant::now() + wait_timeout;
    loop {
        if has_visible_chatgpt_radios(session).await {
            tokio::time::sleep(Duration::from_millis(180)).await;
            return;
        }
        if Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

async fn collect_chatgpt_radio_items(session: &CdpPageSession) -> Vec<RawChatGptDomModelItem> {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let radio_json =
        serde_json::to_string(CHATGPT_MODEL_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const targetRoot = menus[menus.length - 1] || null;
  if (!targetRoot) return [];
  const allRadios = Array.from(targetRoot.querySelectorAll({radio_json}));
  const visRadios = allRadios.filter(isVis);
  // Fallback cho 2-track picker mount sẵn radio nhưng bị transform/clip khi animation chưa xong.
  const radios = visRadios.length > 0
    ? visRadios
    : allRadios.filter((el) => el.isConnected && getComputedStyle(el).display !== 'none');
  const items = [];
  radios.forEach((el, index) => {{
    const lines = (el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (lines.length === 0) return;
    const primaryLabel = lines[0] || '';
    if (!primaryLabel || /^(?:legacy models|more models|select model|reset to default|power)$/i.test(primaryLabel)) {{
      return;
    }}
    const description = lines
      .slice(1)
      .filter((l) => !/^(?:default|new|legacy|beta)$/i.test(l))
      .join(' — ') || null;
    const remoteModelId = el.getAttribute('data-model-id') || el.getAttribute('data-value') || null;
    const isChecked = el.getAttribute('aria-checked') === 'true';
    const isDisabled = el.getAttribute('aria-disabled') === 'true' || el.hasAttribute('disabled');
    items.push({{
      uiLabel: primaryLabel,
      description,
      isChecked,
      isAccountDefault: index === 0,
      remoteModelId,
      isDisabled,
    }});
  }});
  return items;
}})()"#
    );
    session
        .eval_read_state::<Vec<RawChatGptDomModelItem>>(&js)
        .await
        .unwrap_or_default()
}

async fn open_legacy_or_more_submenu(session: &CdpPageSession) -> bool {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let clicked = session
        .eval_json::<bool>(
            &format!(
                r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) return false;
  const trigger = Array.from(menu.querySelectorAll('[role="menuitem"]'))
    .find((el) => isVis(el) && /(?:legacy|more\s+models)/i.test(el.innerText || el.textContent || ''));
  if (!trigger) return false;
  const r = trigger.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove', 'pointerdown', 'mousedown', 'pointerup', 'mouseup']) {{
    try {{ trigger.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
  }}
  if (typeof trigger.focus === 'function') trigger.focus();
  try {{ trigger.click(); return true; }} catch {{ return false; }}
}})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or(false);
    if clicked {
        tokio::time::sleep(SUBMENU_SETTLE_DELAY).await;
    }
    clicked
}

async fn close_chatgpt_menus(session: &CdpPageSession) {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    for attempt in 0..3 {
        if !is_chatgpt_menu_open(session).await {
            return;
        }
        let esc_js = format!(
            r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  const target = menu || document.activeElement || document.body;
  const init = {{ key: 'Escape', code: 'Escape', keyCode: 27, which: 27, bubbles: true, cancelable: true }};
  try {{ target.dispatchEvent(new KeyboardEvent('keydown', init)); }} catch {{}}
  try {{ target.dispatchEvent(new KeyboardEvent('keyup', init)); }} catch {{}}
  return Boolean(menu);
}})()"#
        );
        let _ = session
            .eval_json::<bool>(&esc_js, Duration::from_secs(1))
            .await;
        press_key(session, "Escape", "Escape", 27, None).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        if attempt == 2 && is_chatgpt_menu_open(session).await {
            let dismiss_js = format!(
                r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  const x = menu ? (menu.getBoundingClientRect().left > 24 ? 12 : Math.min(window.innerWidth - 12, menu.getBoundingClientRect().right + 24)) : 12;
  const y = 12;
  const hit = document.elementFromPoint(x, y) || document.body;
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: x, clientY: y }};
  try {{ hit.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mousedown', opts)); }} catch {{}}
  try {{ hit.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mouseup', opts)); }} catch {{}}
  try {{ hit.click(); }} catch {{}}
  return true;
}})()"#
            );
            let _ = session
                .eval_json::<bool>(&dismiss_js, Duration::from_secs(1))
                .await;
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
}

async fn read_chatgpt_trigger_summary(session: &CdpPageSession) -> String {
    let trig_json =
        serde_json::to_string(CHATGPT_MODEL_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const el = Array.from(document.querySelectorAll({trig_json})).find(isVis);
  if (!el) return '';
  return String(el.innerText || el.textContent || el.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim();
}})()"#
    );
    session
        .eval_read_state::<String>(&js)
        .await
        .unwrap_or_default()
}

/// Quét danh sách model thực tế trên giao diện ChatGPT Web qua `CdpPageSession`.
pub async fn discover_chatgpt_models_on_session(
    session: &CdpPageSession,
    base_url: &str,
    profile_id: &str,
) -> Result<Vec<DiscoveredModel>, HubError> {
    let base = base_url.trim_end_matches('/');
    let cur_url: String = session
        .eval_json("location.href", Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if !cur_url.starts_with(base) {
        session.navigate(base, Duration::from_secs(20)).await?;
    }

    wait_for_composer_or_trigger(session, profile_id, READY_WAIT_TIMEOUT).await?;
    check_auth_or_cloudflare(session, profile_id).await?;

    match wait_for_selector_readiness(session, SELECTOR_READY_TIMEOUT).await {
        SelectorReadiness::ThinkOnly => {
            return Ok(read_account_default_fallback(session, &chatgpt_free_think_levels()).await);
        }
        SelectorReadiness::PickerDisabled => {
            check_auth_or_cloudflare(session, profile_id).await?;
            return Err(HubError::Upstream(format!(
                "Model Switcher ChatGPT bị vô hiệu hóa khi đang tải trên profile '{profile_id}'. Hãy mở Show Browser kiểm tra trang sẵn sàng rồi quét lại."
            )));
        }
        SelectorReadiness::None => {
            check_auth_or_cloudflare(session, profile_id).await?;
            if !is_composer_visible(session).await {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: SELECTOR_READY_TIMEOUT.as_millis() as u64,
                    message: format!(
                        "Khung nhập ChatGPT chưa sẵn sàng khi quét model trên profile '{profile_id}'."
                    ),
                });
            }
            return Ok(read_account_default_fallback(session, &[]).await);
        }
        SelectorReadiness::PickerReady => {}
    }

    if !ensure_chatgpt_menu_open(session).await {
        return Err(HubError::Upstream(format!(
            "Không mở được Model Picker ChatGPT trên profile '{profile_id}'."
        )));
    }

    let result = async {
        // Phải đọc thanh trượt ngang TRƯỚC khi click viewToggle chuyển sang danh sách radio.
        let slider_probe = probe_chatgpt_slider_state(session).await;
        let reasoning_levels = if slider_probe.found && slider_probe.max > slider_probe.min {
            chatgpt_levels_for_slider_steps((slider_probe.max - slider_probe.min + 1) as usize)
        } else if slider_probe.step_dots >= 2 {
            chatgpt_levels_for_slider_steps(slider_probe.step_dots)
        } else {
            chatgpt_default_reasoning_levels()
        };

        let meta = read_chatgpt_menu_meta(session).await;
        if meta.has_view_toggle {
            click_view_toggle_and_wait_radios(session, RADIO_WAIT_TIMEOUT).await;
        }

        let mut raw_items = collect_chatgpt_radio_items(session).await;

        if open_legacy_or_more_submenu(session).await {
            let sub_items = collect_chatgpt_radio_items(session).await;
            for sub in sub_items {
                if !raw_items
                    .iter()
                    .any(|existing| existing.ui_label.eq_ignore_ascii_case(&sub.ui_label))
                {
                    raw_items.push(sub);
                }
            }
        }

        if raw_items.is_empty()
            && !meta.toggle_first_line.is_empty()
            && !is_ignored_chatgpt_menu_label(&meta.toggle_first_line)
        {
            raw_items.push(RawChatGptDomModelItem {
                ui_label: normalize_chatgpt_short_version_label(&meta.toggle_first_line),
                description: None,
                is_checked: true,
                is_account_default: !meta.has_reset,
                remote_model_id: None,
                is_disabled: false,
            });
        }

        if raw_items.is_empty() {
            return Err(HubError::Upstream(format!(
                "Không đọc được mục model nào trong Model Picker của ChatGPT trên profile '{profile_id}'."
            )));
        }

        Ok(build_chatgpt_discovered_models_with_levels(
            &raw_items,
            &reasoning_levels,
        ))
    }
    .await;

    close_chatgpt_menus(session).await;
    result
}

async fn try_click_matching_chatgpt_radio(session: &CdpPageSession, target_slug: &str) -> bool {
    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let radio_json =
        serde_json::to_string(CHATGPT_MODEL_RADIO_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let target_json = serde_json::to_string(strip_chatgpt_prefix(target_slug))
        .unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const normSlug = (s) => (s || '')
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9.]+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '');
  const target = ({target_json} || '').toLowerCase().trim();
  if (!target) return false;
  const targetNoGpt = target.replace(/^gpt-/, '');
  const targetDash = target.replace(/\./g, '-');
  const targetNoGptDash = targetNoGpt.replace(/\./g, '-');
  const targetSpaced = target.replace(/-/g, ' ');
  const targetNoGptSpaced = targetNoGpt.replace(/-/g, ' ');
  const matchSlug = (cand) => {{
    if (!cand) return false;
    const candNoGpt = cand.replace(/^gpt-/, '');
    return cand === target
      || cand.replace(/\./g, '-') === targetDash
      || (targetNoGpt && (candNoGpt === targetNoGpt || candNoGpt.replace(/\./g, '-') === targetNoGptDash));
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const root = menus[menus.length - 1] || null;
  if (!root) return false;
  const radios = Array.from(root.querySelectorAll({radio_json}))
    .filter((el) => isVis(el) && el.getAttribute('aria-disabled') !== 'true' && !el.hasAttribute('disabled'));
  const hit = radios.find((el) => {{
    const remote = (el.getAttribute('data-model-id') || el.getAttribute('data-value') || '')
      .toLowerCase()
      .replace(/^chatgpt\//, '')
      .trim();
    if (matchSlug(remote)) return true;
    const firstLine = ((el.innerText || el.textContent || '').split(/\r?\n/)[0] || '').trim();
    const slug = normSlug(firstLine);
    if (matchSlug(slug)) return true;
    const lineLower = firstLine.replace(/\s+/g, ' ').toLowerCase();
    return lineLower.includes(target)
      || lineLower.includes(targetSpaced)
      || (targetNoGpt && (lineLower.includes(targetNoGpt) || lineLower.includes(targetNoGptSpaced)));
  }});
  if (!hit) return false;
  const r = hit.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  try {{ hit.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mousedown', opts)); }} catch {{}}
  if (typeof hit.focus === 'function') hit.focus();
  try {{ hit.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mouseup', opts)); }} catch {{}}
  try {{ hit.click(); return true; }} catch {{ return false; }}
}})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

async fn ensure_chatgpt_free_think_toggle(session: &CdpPageSession, effort: &str) -> bool {
    let Some(desired_pressed) = map_chatgpt_effort_to_free_think_pressed(effort) else {
        return false;
    };
    let think_json =
        serde_json::to_string(CHATGPT_THINK_TOGGLE_SELECTOR).unwrap_or_else(|_| "\"\"".to_string());
    let read_pressed_js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const btn = Array.from(document.querySelectorAll({think_json})).find((el) => {{
    if (!isVis(el) || el.disabled || el.getAttribute('aria-disabled') === 'true') return false;
    const txt = (el.innerText || el.textContent || '').toLowerCase();
    const p = el.getAttribute('aria-pressed');
    return txt.includes('think') && (p === 'true' || p === 'false');
  }});
  if (!btn) return null;
  return btn.getAttribute('aria-pressed') === 'true';
}})()"#
    );

    match session
        .eval_read_state::<Option<bool>>(&read_pressed_js)
        .await
        .ok()
        .flatten()
    {
        Some(cur) if cur == desired_pressed => return true,
        None => return false,
        _ => {}
    }

    let click_js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const btn = Array.from(document.querySelectorAll({think_json})).find((el) => {{
    if (!isVis(el) || el.disabled || el.getAttribute('aria-disabled') === 'true') return false;
    const txt = (el.innerText || el.textContent || '').toLowerCase();
    const p = el.getAttribute('aria-pressed');
    return txt.includes('think') && (p === 'true' || p === 'false');
  }});
  if (!btn) return false;
  const r = btn.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  try {{ btn.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch {{}}
  try {{ btn.dispatchEvent(new MouseEvent('mousedown', opts)); }} catch {{}}
  if (typeof btn.focus === 'function') btn.focus();
  try {{ btn.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch {{}}
  try {{ btn.dispatchEvent(new MouseEvent('mouseup', opts)); }} catch {{}}
  try {{ btn.click(); return true; }} catch {{ return false; }}
}})()"#
    );
    let _ = session
        .eval_json::<bool>(&click_js, Duration::from_secs(2))
        .await;

    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        if let Some(updated) = session
            .eval_read_state::<Option<bool>>(&read_pressed_js)
            .await
            .ok()
            .flatten()
        {
            if updated == desired_pressed {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn ensure_chatgpt_slider_effort(session: &CdpPageSession, effort: &str) -> bool {
    if !ensure_chatgpt_menu_open(session).await {
        return false;
    }

    let mut probe = probe_chatgpt_slider_state(session).await;
    if !probe.found || probe.max <= probe.min {
        // Nếu vẫn đang ở view danh sách radio che mất thanh trượt ngang: đóng rồi mở lại 1 lần.
        close_chatgpt_menus(session).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        if !ensure_chatgpt_menu_open(session).await {
            return false;
        }
        probe = probe_chatgpt_slider_state(session).await;
    }
    if !probe.found || probe.max <= probe.min {
        return false;
    }

    let Some(desired_step) = map_chatgpt_effort_to_slider_step(effort, probe.min, probe.max) else {
        return false;
    };
    let slider_before = probe.now;
    if probe.now == desired_step {
        return true;
    }

    let menu_json =
        serde_json::to_string(CHATGPT_OPEN_PICKER_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let row_json =
        serde_json::to_string(CHATGPT_REASONING_SLIDER_ITEM).unwrap_or_else(|_| "\"\"".to_string());
    let thumb_json = serde_json::to_string(CHATGPT_REASONING_SLIDER_THUMB)
        .unwrap_or_else(|_| "\"\"".to_string());
    let power_json =
        serde_json::to_string(CHATGPT_POWER_MENU_ITEM).unwrap_or_else(|_| "\"\"".to_string());

    // Cách 1 (Ưu tiên): Điều khiển bàn phím trực tiếp trên `[role="slider"]` — không đóng menu Radix.
    for _ in 0..5 {
        if !ensure_chatgpt_menu_open(session).await {
            break;
        }
        let cur = probe_chatgpt_slider_state(session).await;
        if cur.now == desired_step {
            tracing::info!(
                effort,
                slider_before,
                desired_step,
                slider_after = cur.now,
                "Đã chọn mức Thinking ChatGPT qua phím mũi tên trên slider"
            );
            return true;
        }
        let (key_name, key_code) = if cur.now < desired_step {
            ("ArrowRight", 39u32)
        } else {
            ("ArrowLeft", 37u32)
        };
        let key_json = serde_json::to_string(key_name).unwrap_or_else(|_| "\"\"".to_string());
        let step_js = format!(
            r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) return false;
  const target = menu.querySelector({thumb_json})
    || menu.querySelector('input[type="range"]')
    || menu.querySelector({power_json});
  if (!target) return false;
  if (typeof target.focus === 'function') target.focus();
  const init = {{ key: {key_json}, code: {key_json}, keyCode: {key_code}, which: {key_code}, bubbles: true, cancelable: true }};
  try {{ target.dispatchEvent(new KeyboardEvent('keydown', init)); }} catch {{}}
  try {{ target.dispatchEvent(new KeyboardEvent('keyup', init)); }} catch {{}}
  return true;
}})()"#
        );
        let _ = session
            .eval_json::<bool>(&step_js, Duration::from_secs(1))
            .await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        let after = probe_chatgpt_slider_state(session).await;
        if after.now == desired_step {
            tracing::info!(
                effort,
                slider_before,
                desired_step,
                slider_after = after.now,
                "Đã chọn mức Thinking ChatGPT qua KeyboardEvent trực tiếp trên slider"
            );
            return true;
        }
        if after.now == cur.now {
            // Thử gửi thêm press_key cấp trang (CDP/WebView) khi sự kiện JS trực tiếp chưa đổi nấc.
            press_key(session, key_name, key_name, key_code, None).await;
            tokio::time::sleep(Duration::from_millis(120)).await;
            let after_page = probe_chatgpt_slider_state(session).await;
            if after_page.now == desired_step {
                tracing::info!(
                    effort,
                    slider_before,
                    desired_step,
                    slider_after = after_page.now,
                    "Đã chọn mức Thinking ChatGPT qua press_key trên slider"
                );
                return true;
            }
            if after_page.now == cur.now {
                break;
            }
        }
    }

    // Cách 2 (Fallback): Click chính xác trên thanh track con (hoặc dot nấc), KHÔNG click `[role="menuitem"]`.
    if !ensure_chatgpt_menu_open(session).await {
        return false;
    }
    let ratio = (desired_step - probe.min) as f64 / (probe.max - probe.min) as f64;
    let step_idx = (desired_step - probe.min).max(0);
    let expected_steps = (probe.max - probe.min + 1).max(0);
    let point_js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const menu = menus[menus.length - 1] || null;
  if (!menu) return null;
  const row = menu.querySelector({row_json});
  const thumb = (row && row.querySelector({thumb_json}))
    || menu.querySelector({thumb_json})
    || menu.querySelector('input[type="range"]');
  const track = (thumb && thumb.closest('[data-orientation="horizontal"]'))
    || (thumb && thumb.parentElement)
    || row;
  if (!track) return null;
  let x = 0;
  let y = 0;
  let usedDot = false;
  const dotScope = track.parentElement || track;
  const dots = Array.from(dotScope.querySelectorAll('span, div')).filter((el) => {{
    if (el.children.length > 0) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.width > 12 || r.height < 2 || r.height > 12) return false;
    if (Math.abs(r.width - r.height) > 2) return false;
    const st = getComputedStyle(el);
    return st.borderRadius && (st.borderRadius.includes('999') || st.borderRadius.includes('50%') || parseFloat(st.borderRadius) >= r.width / 2 - 1);
  }}).sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
  if (dots.length === {expected_steps} && {step_idx} < dots.length) {{
    const dr = dots[{step_idx}].getBoundingClientRect();
    x = dr.left + dr.width / 2;
    y = dr.top + dr.height / 2;
    usedDot = true;
  }} else {{
    const r = track.getBoundingClientRect();
    if (r.width <= 10 || r.height <= 0) return null;
    const inset = Math.min(8, r.width * 0.05);
    x = r.left + inset + Math.max(0, r.width - 2 * inset) * {ratio:.6};
    y = r.top + r.height / 2;
  }}
  const hit = (thumb && thumb.contains(document.elementFromPoint(x, y))) ? thumb : track;
  const baseOpts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: x, clientY: y }};
  try {{ hit.dispatchEvent(new PointerEvent('pointerdown', {{ ...baseOpts, buttons: 1 }})); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mousedown', {{ ...baseOpts, buttons: 1 }})); }} catch {{}}
  try {{ hit.dispatchEvent(new PointerEvent('pointermove', {{ ...baseOpts, buttons: 1 }})); }} catch {{}}
  try {{ hit.dispatchEvent(new PointerEvent('pointerup', {{ ...baseOpts, buttons: 0 }})); }} catch {{}}
  try {{ hit.dispatchEvent(new MouseEvent('mouseup', {{ ...baseOpts, buttons: 0 }})); }} catch {{}}
  return {{ x, y, usedDot }};
}})()"#
    );
    let clicked_pt = session
        .eval_value(&point_js, Duration::from_secs(2))
        .await
        .ok()
        .filter(|v| v.is_object());

    if let Some(pt) = clicked_pt {
        tokio::time::sleep(Duration::from_millis(160)).await;
        let after_js = probe_chatgpt_slider_state(session).await;
        if after_js.now == desired_step {
            tracing::info!(
                effort,
                slider_before,
                desired_step,
                slider_after = after_js.now,
                "Đã chọn mức Thinking ChatGPT qua pointer events trên track"
            );
            return true;
        }
        if let (Some(x), Some(y)) = (
            pt.get("x").and_then(|v| v.as_f64()),
            pt.get("y").and_then(|v| v.as_f64()),
        ) {
            let _ = session
                .dispatch_mouse_event(
                    hub_cdp::MouseEventInput {
                        event_type: "mouseMoved",
                        x,
                        y,
                        button: "none",
                        buttons: 0,
                        click_count: 0,
                    },
                    Duration::from_secs(1),
                )
                .await;
            let _ = session
                .dispatch_mouse_event(
                    hub_cdp::MouseEventInput {
                        event_type: "mousePressed",
                        x,
                        y,
                        button: "left",
                        buttons: 1,
                        click_count: 1,
                    },
                    Duration::from_secs(1),
                )
                .await;
            let _ = session
                .dispatch_mouse_event(
                    hub_cdp::MouseEventInput {
                        event_type: "mouseReleased",
                        x,
                        y,
                        button: "left",
                        buttons: 0,
                        click_count: 1,
                    },
                    Duration::from_secs(1),
                )
                .await;
            tokio::time::sleep(Duration::from_millis(160)).await;
            let after_mouse = probe_chatgpt_slider_state(session).await;
            if after_mouse.now == desired_step {
                tracing::info!(
                    effort,
                    slider_before,
                    desired_step,
                    slider_after = after_mouse.now,
                    "Đã chọn mức Thinking ChatGPT qua mouse click trên track"
                );
                return true;
            }
            tracing::warn!(
                effort,
                slider_before,
                desired_step,
                slider_after = after_mouse.now,
                "Không đổi được nấc thanh trượt Thinking ChatGPT"
            );
        }
    }
    false
}

/// Chọn đồng bộ cả Model lẫn mức độ Thinking (thanh trượt ngang 3/4 nấc cho Plus/Pro, nút pill `Think` cho Free).
pub async fn select_chatgpt_capability_on_session(
    session: &CdpPageSession,
    model_slug: &str,
    reasoning_effort: Option<&str>,
) -> bool {
    let target = strip_chatgpt_prefix(model_slug).to_ascii_lowercase();
    let want_model = !target.is_empty() && target != "auto";
    let want_effort = reasoning_effort.map(str::trim).filter(|s| !s.is_empty());

    if !want_model && want_effort.is_none() {
        return true;
    }

    match wait_for_selector_readiness(session, SELECTOR_QUICK_TIMEOUT).await {
        SelectorReadiness::ThinkOnly => {
            if let Some(effort) = want_effort {
                ensure_chatgpt_free_think_toggle(session, effort).await
            } else {
                true
            }
        }
        SelectorReadiness::PickerReady => {
            let mut ok = true;
            if want_model {
                if ensure_chatgpt_menu_open(session).await {
                    let meta = read_chatgpt_menu_meta(session).await;
                    let trigger_before = read_chatgpt_trigger_summary(session).await;
                    let simple_label =
                        normalize_chatgpt_short_version_label(&meta.toggle_first_line);
                    let already_matching = (!meta.toggle_first_line.is_empty()
                        && match_chatgpt_model_candidate(&simple_label, None, &target))
                        || (!trigger_before.is_empty()
                            && match_chatgpt_model_candidate(&trigger_before, None, &target));
                    if already_matching {
                        tracing::info!(
                            target_model = %target,
                            simple_label = %simple_label,
                            trigger_before = %trigger_before,
                            "Model ChatGPT hiện tại đã khớp; giữ nguyên Simple View"
                        );
                    } else {
                        if meta.has_view_toggle {
                            click_view_toggle_and_wait_radios(session, Duration::from_secs(2))
                                .await;
                        }
                        let mut selected = try_click_matching_chatgpt_radio(session, &target).await;
                        if !selected && open_legacy_or_more_submenu(session).await {
                            selected = try_click_matching_chatgpt_radio(session, &target).await;
                        }
                        if selected {
                            tokio::time::sleep(Duration::from_millis(180)).await;
                        } else {
                            tracing::warn!(
                                target_model = %target,
                                trigger_before = %trigger_before,
                                "Không khớp được model yêu cầu trong Model Picker ChatGPT"
                            );
                            ok = false;
                        }
                    }
                } else {
                    ok = false;
                }
            }

            if let Some(effort) = want_effort {
                if !ensure_chatgpt_slider_effort(session, effort).await {
                    ok = false;
                }
            }

            if is_chatgpt_menu_open(session).await {
                close_chatgpt_menus(session).await;
            }
            let trigger_after = read_chatgpt_trigger_summary(session).await;
            tracing::info!(
                target_model = %target,
                effort = ?want_effort,
                ok,
                trigger_after = %trigger_after,
                "Hoàn tất chọn capability ChatGPT"
            );
            ok
        }
        _ => false,
    }
}

/// Chọn model trên Radix Model Picker của ChatGPT Web (giữ tương thích ngược).
pub async fn select_chatgpt_model_on_session(session: &CdpPageSession, model_slug: &str) -> bool {
    select_chatgpt_capability_on_session(session, model_slug, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_chatgpt_slugs_preserving_version_dots() {
        assert_eq!(normalize_chatgpt_model_slug("GPT-4o Mini"), "gpt-4o-mini");
        assert_eq!(normalize_chatgpt_model_slug("GPT-5.4"), "gpt-5.4");
        assert_eq!(normalize_chatgpt_model_slug("GPT-5.6 Sol"), "gpt-5.6-sol");
        assert_eq!(
            normalize_chatgpt_slug_with_remote("GPT-5.6 Sol", Some("chatgpt/gpt-5.6-sol-pro")),
            "gpt-5.6-sol-pro"
        );
    }

    #[test]
    fn builds_chatgpt_models_filtering_ignored_disabled_and_duplicates() {
        let raw = vec![
            RawChatGptDomModelItem {
                ui_label: "Legacy models".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawChatGptDomModelItem {
                ui_label: "More models".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawChatGptDomModelItem {
                ui_label: "Select model".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawChatGptDomModelItem {
                ui_label: "GPT-5.4".to_string(),
                description: Some("Flagship".to_string()),
                is_checked: true,
                is_account_default: true,
                remote_model_id: Some("gpt-5.4".to_string()),
                is_disabled: false,
            },
            RawChatGptDomModelItem {
                ui_label: "GPT-5.4".to_string(),
                description: Some("Duplicate".to_string()),
                is_checked: false,
                is_account_default: false,
                remote_model_id: Some("gpt-5.4".to_string()),
                is_disabled: false,
            },
            RawChatGptDomModelItem {
                ui_label: "GPT-5.6 Pro".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: true,
            },
            RawChatGptDomModelItem {
                ui_label: "ChatGPT 4o".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
        ];

        let models = build_chatgpt_discovered_models(&raw);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].slug, "auto");
        assert_eq!(models[0].priority, 0);
        assert!(models[0].supports_reasoning);
        assert_eq!(
            models[0].supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );

        assert_eq!(models[1].slug, "gpt-5.4");
        assert_eq!(models[1].priority, 1);
        assert_eq!(models[1].display_name, "ChatGPT - GPT-5.4");
        assert_eq!(models[1].remote_model_id.as_deref(), Some("gpt-5.4"));
        assert!(models[1].supports_reasoning);
        assert_eq!(
            models[1].supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );

        assert_eq!(models[2].slug, "chatgpt-4o");
        assert_eq!(models[2].display_name, "ChatGPT 4o");
        assert_eq!(models[2].priority, 2);
    }

    #[test]
    fn matches_chatgpt_model_candidates_with_dot_and_legacy_dash() {
        assert!(match_chatgpt_model_candidate(
            "GPT-5.4\nFlagship model",
            None,
            "gpt-5.4"
        ));
        assert!(match_chatgpt_model_candidate(
            "GPT-5.4\nFlagship model",
            None,
            "chatgpt/gpt-5-4"
        ));
        assert!(match_chatgpt_model_candidate(
            "GPT-5.6 Sol",
            None,
            "gpt-5.6-sol"
        ));
        assert!(match_chatgpt_model_candidate(
            "Custom Label",
            Some("gpt-5.5-thinking"),
            "gpt-5.5-thinking"
        ));
        assert!(!match_chatgpt_model_candidate(
            "GPT-4o Mini",
            None,
            "gpt-5.4"
        ));
    }

    #[test]
    fn normalizes_short_version_labels_to_gpt_prefix() {
        assert_eq!(normalize_chatgpt_short_version_label("6"), "GPT-6");
        assert_eq!(normalize_chatgpt_short_version_label("5.4"), "GPT-5.4");
        assert_eq!(
            normalize_chatgpt_short_version_label("6.2 Sol"),
            "GPT-6.2 Sol"
        );
        assert_eq!(
            normalize_chatgpt_short_version_label("6.1 Terra"),
            "GPT-6.1 Terra"
        );
        assert_eq!(normalize_chatgpt_short_version_label("GPT-5.4"), "GPT-5.4");
        assert_eq!(normalize_chatgpt_short_version_label("o3"), "o3");
        assert!(match_chatgpt_model_candidate(
            "6.2 Sol",
            None,
            "chatgpt/gpt-6.2-sol"
        ));
        assert!(match_chatgpt_model_candidate(
            "6.2 Sol Instant",
            None,
            "chatgpt/gpt-6.2-sol"
        ));
        assert!(match_chatgpt_model_candidate(
            "6 Luna",
            None,
            "chatgpt/gpt-6-luna"
        ));
    }

    #[test]
    fn maps_chatgpt_slider_steps_and_free_think_toggle() {
        assert_eq!(chatgpt_levels_for_slider_steps(1), Vec::<String>::new());
        assert_eq!(chatgpt_levels_for_slider_steps(2), vec!["low", "high"]);
        assert_eq!(
            chatgpt_levels_for_slider_steps(3),
            vec!["low", "medium", "high"]
        );
        assert_eq!(
            chatgpt_levels_for_slider_steps(4),
            vec!["low", "medium", "high", "xhigh"]
        );

        assert_eq!(map_chatgpt_effort_to_slider_step("low", 0, 2), Some(0));
        assert_eq!(map_chatgpt_effort_to_slider_step("medium", 0, 2), Some(1));
        assert_eq!(map_chatgpt_effort_to_slider_step("high", 0, 2), Some(2));
        assert_eq!(map_chatgpt_effort_to_slider_step("low", 0, 3), Some(0));
        assert_eq!(map_chatgpt_effort_to_slider_step("medium", 0, 3), Some(1));
        assert_eq!(map_chatgpt_effort_to_slider_step("high", 0, 3), Some(2));
        assert_eq!(map_chatgpt_effort_to_slider_step("xhigh", 0, 3), Some(3));
        assert_eq!(map_chatgpt_effort_to_slider_step("low", 0, 0), None);

        assert_eq!(map_chatgpt_effort_to_free_think_pressed("low"), Some(false));
        assert_eq!(
            map_chatgpt_effort_to_free_think_pressed("instant"),
            Some(false)
        );
        assert_eq!(map_chatgpt_effort_to_free_think_pressed("high"), Some(true));
        assert_eq!(
            map_chatgpt_effort_to_free_think_pressed("medium"),
            Some(true)
        );
    }
}
