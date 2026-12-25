//! Bộ khám phá và lựa chọn model thực tế trên Model Selector của Claude Web (`claude.ai`).

use crate::selectors::{CLAUDE_MODEL_SELECTOR_TRIGGER, CLAUDE_OPEN_MENU};
use crate::{
    detect_claude_cloudflare_challenge, is_claude_auth_url, press_key, read_claude_page_diag,
};
use hub_cdp::{CdpPageSession, VerifiedCdpClick, VerifiedClickPolicy, VerifiedClickState};
use hub_core::{DiscoveredModel, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const TRIGGER_READY_TIMEOUT: Duration = Duration::from_secs(12);
const MENU_OPEN_POST_TIMEOUT_MS: u64 = 3_000;
const SUBMENU_SETTLE_DELAY: Duration = Duration::from_millis(220);

/// Một mục thô đọc được từ dropdown chọn Model của Claude (`[role="menuitemradio"]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawClaudeDomModelItem {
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

fn strip_claude_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("claude/") {
        &trimmed[7..]
    } else {
        trimmed
    }
}

fn is_valid_remote_model_id(raw: &str) -> bool {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() || raw.len() < 2 {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Chuẩn hóa nhãn model trên dropdown Claude (`Sonnet 4.5`, `Claude 3.7 Sonnet`, `Opus 4.6`...)
/// thành slug không tiền tố (giữ dấu `.` phiên bản).
pub fn normalize_claude_model_slug(label: &str) -> String {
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
pub fn normalize_claude_slug_with_remote(ui_label: &str, remote_model_id: Option<&str>) -> String {
    if let Some(remote) = remote_model_id {
        let cleaned = strip_claude_prefix(remote);
        if is_valid_remote_model_id(cleaned) {
            return cleaned.to_ascii_lowercase();
        }
    }
    normalize_claude_model_slug(ui_label)
}

/// Loại bỏ các nhãn mức độ effort hoặc mục điều hướng submenu trong dropdown Claude.
pub fn is_claude_effort_label(label: &str) -> bool {
    let clean = collapse_whitespace(label).to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "" | "low" | "medium" | "high" | "extra" | "max" | "more models" | "effort"
    )
}

/// Tách tên model từ `aria-label` hoặc `innerText` của nút trigger Claude (vd `"Model: Sonnet 4.5 High"` -> `Some("Sonnet 4.5")`).
pub fn parse_claude_trigger_model_label(raw: &str) -> Option<String> {
    let cleaned = collapse_whitespace(raw);
    if cleaned.is_empty() {
        return None;
    }
    let without_prefix = if cleaned.len() >= 6 && cleaned[..6].eq_ignore_ascii_case("model:") {
        cleaned[6..].trim()
    } else {
        cleaned.as_str()
    };
    if without_prefix.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = without_prefix.split_whitespace().collect();
    if let Some(last) = parts.last() {
        let lower = last.to_ascii_lowercase();
        if matches!(lower.as_str(), "low" | "medium" | "high" | "extra" | "max") {
            parts.pop();
        }
    }
    let joined = parts.join(" ");
    let trimmed = joined.trim();
    if trimmed.is_empty() || is_claude_effort_label(trimmed) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn claude_default_reasoning_levels() -> Vec<String> {
    vec![
        "low".to_string(),
        "medium".to_string(),
        "high".to_string(),
        "xhigh".to_string(),
    ]
}

fn default_auto_model() -> DiscoveredModel {
    DiscoveredModel {
        provider: ProviderId::Claude,
        slug: "auto".to_string(),
        remote_model_id: None,
        display_name: "Claude Web - Auto".to_string(),
        supports_reasoning: true,
        supported_reasoning_levels: claude_default_reasoning_levels(),
        priority: 0,
    }
}

/// Chuẩn hóa danh sách mục đọc từ DOM thành `Vec<DiscoveredModel>` (luôn giữ `claude/auto` ở `priority: 0`).
pub fn build_claude_discovered_models(raw_items: &[RawClaudeDomModelItem]) -> Vec<DiscoveredModel> {
    let mut results = vec![default_auto_model()];
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert("auto".to_string());

    for item in raw_items {
        if item.is_disabled {
            continue;
        }
        let ui_label = collapse_whitespace(&item.ui_label);
        if ui_label.is_empty() || is_claude_effort_label(&ui_label) {
            continue;
        }
        let remote_clean = item
            .remote_model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let slug = normalize_claude_slug_with_remote(&ui_label, remote_clean);
        if slug.is_empty() || slug == "auto" || !seen.insert(slug.clone()) {
            continue;
        }
        let display_name = if ui_label.len() >= 6 && ui_label[..6].eq_ignore_ascii_case("claude") {
            ui_label.clone()
        } else {
            format!("Claude Web - {ui_label}")
        };
        let remote_model_id = Some(
            remote_clean
                .map(ToString::to_string)
                .unwrap_or_else(|| ui_label.clone()),
        );
        results.push(DiscoveredModel {
            provider: ProviderId::Claude,
            slug,
            remote_model_id,
            display_name,
            supports_reasoning: true,
            supported_reasoning_levels: claude_default_reasoning_levels(),
            priority: results.len() as u32,
        });
    }

    for (idx, model) in results.iter_mut().enumerate() {
        model.priority = idx as u32;
    }

    results
}

/// Kiểm tra một ứng viên model trong menu Claude có khớp `target_slug` hay không
/// (hỗ trợ cả slug mới có dấu `.` như `sonnet-4.5` lẫn tương thích ngược `sonnet-4-5`).
pub fn match_claude_model_candidate(candidate_text: &str, target_slug: &str) -> bool {
    let target = strip_claude_prefix(target_slug).to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    let first_line = candidate_text
        .lines()
        .next()
        .unwrap_or(candidate_text)
        .trim();
    let norm = normalize_claude_model_slug(first_line);
    if !norm.is_empty() && (norm == target || norm.replace('.', "-") == target) {
        return true;
    }
    let line_lower = collapse_whitespace(first_line).to_ascii_lowercase();
    let target_spaced = target.replace('-', " ");
    !line_lower.is_empty() && (line_lower.contains(&target) || line_lower.contains(&target_spaced))
}

async fn check_auth_or_cloudflare(
    session: &CdpPageSession,
    profile_id: &str,
) -> Result<(), HubError> {
    let (url, title, body, has_dom) = read_claude_page_diag(session).await;
    if is_claude_auth_url(&url) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Claude,
            profile_id: profile_id.to_string(),
            message: "Phiên Claude chưa đăng nhập hoặc đã hết hạn.".to_string(),
        });
    }
    if let Some(reason) = detect_claude_cloudflare_challenge(&url, &title, &body, has_dom) {
        return Err(HubError::SafeguardBlocked {
            provider: ProviderId::Claude,
            message: format!(
                "Claude đang bị Cloudflare chặn xác minh ({reason}; url={url}, title={title}). Hãy bấm Show Browser trên Dashboard/Setup để tự xác minh và giữ chế độ Headed."
            ),
        });
    }
    Ok(())
}

async fn wait_for_trigger_ready(
    session: &CdpPageSession,
    profile_id: &str,
    timeout: Duration,
) -> Result<bool, HubError> {
    let trig_json =
        serde_json::to_string(CLAUDE_MODEL_SELECTOR_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + timeout;
    let mut last_diag: Option<Instant> = None;
    loop {
        let ready: bool = session
            .eval_read_state(&format!(
                r#"(() => {{
  const els = Array.from(document.querySelectorAll({trig_json}));
  return els.some((el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden'
      && !el.disabled && el.getAttribute('aria-disabled') !== 'true';
  }});
}})()"#
            ))
            .await
            .unwrap_or(false);
        if ready {
            return Ok(true);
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
    check_auth_or_cloudflare(session, profile_id).await?;
    Ok(false)
}

async fn is_claude_menu_open(session: &CdpPageSession) -> bool {
    let menu_json = serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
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

async fn ensure_claude_menu_open(session: &CdpPageSession) -> bool {
    if is_claude_menu_open(session).await {
        return true;
    }

    let policy = VerifiedClickPolicy {
        max_attempts: 2,
        post_condition_timeout_ms: MENU_OPEN_POST_TIMEOUT_MS,
    };
    let click_res = VerifiedCdpClick::click_selector(
        session,
        CLAUDE_MODEL_SELECTOR_TRIGGER,
        None,
        &policy,
        || async {
            Ok(if is_claude_menu_open(session).await {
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
        serde_json::to_string(CLAUDE_MODEL_SELECTOR_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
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
        if is_claude_menu_open(session).await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

async fn collect_claude_radio_items(session: &CdpPageSession) -> Vec<RawClaudeDomModelItem> {
    let menu_json = serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  const items = [];
  for (const menu of menus) {{
    const ariaLabel = menu.getAttribute('aria-label') || '';
    if (/^effort\b/i.test(ariaLabel)) continue;
    for (const radio of menu.querySelectorAll('[role="menuitemradio"]')) {{
      if (!isVis(radio)) continue;
      const lines = (radio.innerText || radio.textContent || '')
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
      const uiLabel = lines[0] || '';
      if (!uiLabel || /^(?:low|medium|high|extra|max|more models|effort)$/i.test(uiLabel)) continue;
      const description = lines.slice(1).join(' — ').trim() || null;
      const isChecked = radio.getAttribute('aria-checked') === 'true';
      const isDisabled = radio.getAttribute('aria-disabled') === 'true' || radio.hasAttribute('disabled');
      const remoteModelId = radio.getAttribute('data-model-id') || radio.getAttribute('data-value') || null;
      items.push({{
        uiLabel,
        description,
        isChecked,
        isAccountDefault: isChecked,
        remoteModelId,
        isDisabled,
      }});
    }}
  }}
  return items;
}})()"#
    );
    session
        .eval_read_state::<Vec<RawClaudeDomModelItem>>(&js)
        .await
        .unwrap_or_default()
}

async fn open_more_models_submenu(session: &CdpPageSession) -> bool {
    let menu_json = serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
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
  for (const menu of menus) {{
    const trigger = Array.from(menu.querySelectorAll('[role="menuitem"][aria-haspopup="menu"]'))
      .find((el) => isVis(el) && /more\s+models/i.test(el.innerText || el.textContent || ''));
    if (!trigger) continue;
    const r = trigger.getBoundingClientRect();
    const opts = {{ bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
    for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove']) {{
      try {{ trigger.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
    }}
    try {{ trigger.click(); return true; }} catch {{ return false; }}
  }}
  return false;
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

async fn read_trigger_fallback_label(session: &CdpPageSession) -> Option<String> {
    let trig_json =
        serde_json::to_string(CLAUDE_MODEL_SELECTOR_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let raw = session
        .eval_read_state::<String>(&format!(
            r#"(() => {{
  const el = document.querySelector({trig_json});
  if (!el) return '';
  return (el.getAttribute('aria-label') || el.innerText || el.textContent || '').trim();
}})()"#
        ))
        .await
        .unwrap_or_default();
    parse_claude_trigger_model_label(&raw)
}

async fn close_claude_menus(session: &CdpPageSession, opened_submenu: bool) {
    press_key(session, "Escape", "Escape", 27, None).await;
    if opened_submenu {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if is_claude_menu_open(session).await {
            press_key(session, "Escape", "Escape", 27, None).await;
        }
    }
}

/// Quét danh sách model thực tế trên giao diện Claude Web qua `CdpPageSession`.
pub async fn discover_claude_models_on_session(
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
        session
            .navigate(&format!("{base}/new"), Duration::from_secs(20))
            .await?;
    }

    let trigger_ready = wait_for_trigger_ready(session, profile_id, TRIGGER_READY_TIMEOUT).await?;
    if !trigger_ready {
        return Err(HubError::Upstream(format!(
            "Không tìm thấy nút Model Selector của Claude để quét danh sách model trên profile '{profile_id}'."
        )));
    }

    if !ensure_claude_menu_open(session).await {
        return Err(HubError::Upstream(format!(
            "Không mở được Model Selector của Claude trên profile '{profile_id}'."
        )));
    }

    let mut opened_submenu = false;
    let result = async {
        let mut collected = collect_claude_radio_items(session).await;

        if open_more_models_submenu(session).await {
            opened_submenu = true;
            let extra = collect_claude_radio_items(session).await;
            for item in extra {
                if !collected
                    .iter()
                    .any(|existing| existing.ui_label.eq_ignore_ascii_case(&item.ui_label))
                {
                    collected.push(item);
                }
            }
        }

        if collected.is_empty() {
            if let Some(fallback_label) = read_trigger_fallback_label(session).await {
                collected.push(RawClaudeDomModelItem {
                    ui_label: fallback_label,
                    description: None,
                    is_checked: true,
                    is_account_default: true,
                    remote_model_id: None,
                    is_disabled: false,
                });
            }
        }

        if collected.is_empty() {
            return Err(HubError::Upstream(format!(
                "Không đọc được danh sách model từ Model Selector của Claude trên profile '{profile_id}'."
            )));
        }

        Ok(build_claude_discovered_models(&collected))
    }
    .await;

    close_claude_menus(session, opened_submenu).await;
    result
}

async fn try_click_matching_claude_radio(session: &CdpPageSession, target_slug: &str) -> bool {
    let menu_json = serde_json::to_string(CLAUDE_OPEN_MENU).unwrap_or_else(|_| "\"\"".to_string());
    let target_json = serde_json::to_string(strip_claude_prefix(target_slug))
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
  const targetSpaced = target.replace(/-/g, ' ');
  const menus = Array.from(document.querySelectorAll({menu_json})).filter(isVis);
  for (const menu of menus) {{
    const ariaLabel = menu.getAttribute('aria-label') || '';
    if (/^effort\b/i.test(ariaLabel)) continue;
    const radios = Array.from(menu.querySelectorAll('[role="menuitemradio"]'))
      .filter((el) => isVis(el) && el.getAttribute('aria-disabled') !== 'true' && !el.hasAttribute('disabled'));
    const hit = radios.find((el) => {{
      const remote = (el.getAttribute('data-model-id') || el.getAttribute('data-value') || '')
        .toLowerCase()
        .replace(/^claude\//, '')
        .trim();
      if (remote && (remote === target || remote.replace(/\./g, '-') === target)) return true;
      const firstLine = ((el.innerText || el.textContent || '').split(/\r?\n/)[0] || '').trim();
      const slug = normSlug(firstLine);
      if (slug && (slug === target || slug.replace(/\./g, '-') === target)) return true;
      const lineLower = firstLine.replace(/\s+/g, ' ').toLowerCase();
      return lineLower.includes(target) || lineLower.includes(targetSpaced);
    }});
    if (hit) {{
      try {{ hit.click(); return true; }} catch {{ return false; }}
    }}
  }}
  return false;
}})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
}

/// Chọn model trên Model Selector của Claude Web (0-click fast-path nếu đã khớp trigger, quét `[role="menuitemradio"]` và submenu `More models`).
pub async fn select_claude_model_on_session(session: &CdpPageSession, model_slug: &str) -> bool {
    let target = strip_claude_prefix(model_slug).to_ascii_lowercase();
    if target.is_empty() || target == "auto" {
        return true;
    }

    // Fast-path 0-click: nếu trigger hiện tại đã đúng model đích.
    if let Some(current_label) = read_trigger_fallback_label(session).await {
        if match_claude_model_candidate(&current_label, &target) {
            return true;
        }
    }

    if !ensure_claude_menu_open(session).await {
        return false;
    }

    let mut opened_submenu = false;
    let mut selected = try_click_matching_claude_radio(session, &target).await;
    if !selected && open_more_models_submenu(session).await {
        opened_submenu = true;
        selected = try_click_matching_claude_radio(session, &target).await;
    }

    if is_claude_menu_open(session).await {
        close_claude_menus(session, opened_submenu).await;
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_claude_slugs_preserving_version_dots() {
        assert_eq!(
            normalize_claude_model_slug("Claude 3.7 Sonnet"),
            "claude-3.7-sonnet"
        );
        assert_eq!(normalize_claude_model_slug("Sonnet 4.5"), "sonnet-4.5");
        assert_eq!(normalize_claude_model_slug("Opus 4.6"), "opus-4.6");
        assert_eq!(
            normalize_claude_slug_with_remote("Sonnet 4.5", Some("claude/claude-sonnet-4-5")),
            "claude-sonnet-4-5"
        );
    }

    #[test]
    fn parses_claude_trigger_model_label() {
        assert_eq!(
            parse_claude_trigger_model_label("Model: Sonnet 4.5 High").as_deref(),
            Some("Sonnet 4.5")
        );
        assert_eq!(
            parse_claude_trigger_model_label("Opus 4.6 Extra").as_deref(),
            Some("Opus 4.6")
        );
        assert_eq!(
            parse_claude_trigger_model_label("Claude 3.7 Sonnet").as_deref(),
            Some("Claude 3.7 Sonnet")
        );
        assert!(parse_claude_trigger_model_label("High").is_none());
    }

    #[test]
    fn builds_claude_models_filtering_effort_more_models_and_disabled() {
        let raw = vec![
            RawClaudeDomModelItem {
                ui_label: "Low".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawClaudeDomModelItem {
                ui_label: "Medium".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawClaudeDomModelItem {
                ui_label: "More models".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawClaudeDomModelItem {
                ui_label: "Sonnet 4.5".to_string(),
                description: Some("Most capable".to_string()),
                is_checked: true,
                is_account_default: true,
                remote_model_id: None,
                is_disabled: false,
            },
            RawClaudeDomModelItem {
                ui_label: "Claude 3.7 Sonnet".to_string(),
                description: None,
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: false,
            },
            RawClaudeDomModelItem {
                ui_label: "Opus 4.6".to_string(),
                description: Some("Upgrade".to_string()),
                is_checked: false,
                is_account_default: false,
                remote_model_id: None,
                is_disabled: true,
            },
        ];

        let models = build_claude_discovered_models(&raw);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].slug, "auto");
        assert_eq!(models[0].priority, 0);
        assert_eq!(
            models[0].supported_reasoning_levels,
            vec!["low", "medium", "high", "xhigh"]
        );

        assert_eq!(models[1].slug, "sonnet-4.5");
        assert_eq!(models[1].display_name, "Claude Web - Sonnet 4.5");
        assert_eq!(models[1].priority, 1);

        assert_eq!(models[2].slug, "claude-3.7-sonnet");
        assert_eq!(models[2].display_name, "Claude 3.7 Sonnet");
        assert_eq!(models[2].priority, 2);
    }

    #[test]
    fn matches_claude_model_candidates_with_dot_and_legacy_dash() {
        assert!(match_claude_model_candidate(
            "Sonnet 4.5\nSmartest model for everyday use",
            "sonnet-4.5"
        ));
        assert!(match_claude_model_candidate(
            "Sonnet 4.5\nSmartest model",
            "claude/sonnet-4-5"
        ));
        assert!(match_claude_model_candidate(
            "Claude 3.7 Sonnet",
            "claude-3.7-sonnet"
        ));
        assert!(!match_claude_model_candidate("Haiku 4.5", "sonnet-4.5"));
    }
}
