//! Bộ khám phá danh sách model thực tế trên Mode Picker của Gemini Web (Dual-UI EN/VI).

use crate::selectors::{
    strip_gemini_ui_icon_tokens, GEMINI_COMPOSER, GEMINI_MODE_MENU, GEMINI_MODE_PICKER_TRIGGER,
    GEMINI_MODE_RADIO_ITEM, GEMINI_THINKING_LABEL_JS_REGEX, GEMINI_THINKING_LEVEL_TRIGGER,
};
use crate::url::{detect_gemini_signed_out_dom, is_gemini_auth_url, read_current_url};
use hub_cdp::{CdpPageSession, VerifiedCdpClick, VerifiedClickPolicy, VerifiedClickState};
use hub_core::{DiscoveredModel, HubError, ProviderId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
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
    #[serde(default)]
    thinking_levels: Vec<String>,
    items: Vec<RawGeminiDomModeItem>,
}

const THINKING_LEVEL_ORDER: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];

/// Chuẩn hóa nhãn mức độ suy luận EN/VI về slug chuẩn (`minimal` | `low` | `medium` | `high` | `xhigh`).
pub fn normalize_gemini_thinking_level(raw: &str) -> Option<&'static str> {
    let clean = strip_gemini_ui_icon_tokens(raw);
    let lower = clean.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let first_line = lower.lines().next().unwrap_or(&lower).trim();
    if first_line.starts_with("xhigh")
        || first_line.starts_with("extra high")
        || first_line.starts_with("rất cao")
    {
        return Some("xhigh");
    }
    if first_line.starts_with("minimal") || first_line.starts_with("tối thiểu") {
        return Some("minimal");
    }
    if first_line.starts_with("low") || first_line.starts_with("thấp") {
        return Some("low");
    }
    if first_line.starts_with("medium") || first_line.starts_with("trung bình") {
        return Some("medium");
    }
    if first_line.starts_with("high") || first_line.starts_with("cao") {
        return Some("high");
    }
    None
}

fn is_pure_thinking_level_item(item: &RawGeminiDomModeItem) -> bool {
    // Không lọc bỏ nếu DOM có `data-mode-id` kiểu model thật (không trùng tên level).
    if let Some(mid) = item.mode_id.as_deref() {
        let lower_mid = mid.trim().to_ascii_lowercase();
        if !lower_mid.is_empty()
            && !THINKING_LEVEL_ORDER.contains(&lower_mid.as_str())
            && !lower_mid.contains("thinking_level")
            && !lower_mid.contains("effort")
        {
            return false;
        }
    }
    let clean_label = strip_gemini_ui_icon_tokens(&item.label);
    let first = clean_label
        .lines()
        .next()
        .unwrap_or(&clean_label)
        .trim()
        .to_ascii_lowercase();
    matches!(
        first.as_str(),
        "minimal" | "low" | "medium" | "high" | "xhigh" | "thấp" | "trung bình" | "cao" | "rất cao"
    )
}

fn normalize_thinking_levels(raw: &[String]) -> Vec<String> {
    let mut found = HashSet::new();
    for item in raw {
        if let Some(lvl) = normalize_gemini_thinking_level(item) {
            found.insert(lvl);
        }
    }
    THINKING_LEVEL_ORDER
        .iter()
        .filter(|lvl| found.contains(**lvl))
        .map(|lvl| (*lvl).to_string())
        .collect()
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
    let fallback_levels: Vec<String> = if has_thinking_submenu {
        vec!["low".to_string(), "medium".to_string(), "high".to_string()]
    } else {
        Vec::new()
    };
    build_gemini_discovered_models_with_levels(raw_items, has_thinking_submenu, &fallback_levels)
}

/// Chuẩn hóa danh sách model kèm danh sách mức thinking thực tế đọc được từ từng tài khoản Gemini.
pub fn build_gemini_discovered_models_with_levels(
    raw_items: &[RawGeminiDomModeItem],
    has_thinking_submenu: bool,
    thinking_levels: &[String],
) -> Vec<DiscoveredModel> {
    static LEGACY_RE: OnceLock<Regex> = OnceLock::new();
    let legacy_re = LEGACY_RE
        .get_or_init(|| Regex::new(r"(?i)^(?:fast|thinking|pro|flash)\b").expect("static"));

    let mut cleaned: Vec<(&RawGeminiDomModeItem, String)> = Vec::new();
    let mut inferred_levels: Vec<String> = Vec::new();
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
        // Chặn radio effort inline (vd `Low` / `Medium` / `High` trên `huytvdev27`) lọt thành model giả.
        if has_thinking_submenu && is_pure_thinking_level_item(item) {
            inferred_levels.push(item.label.clone());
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

    let resolved_levels: Vec<String> = if has_thinking_submenu {
        let mut combined: Vec<String> = thinking_levels.to_vec();
        combined.extend(inferred_levels);
        let norm = normalize_thinking_levels(&combined);
        if norm.is_empty() {
            vec!["low".to_string(), "medium".to_string(), "high".to_string()]
        } else {
            norm
        }
    } else {
        Vec::new()
    };

    // Giao diện cổ điển (Fast / Thinking / Pro không có submenu Thinking level): giữ `gemini/auto` mặc định.
    if !has_thinking_submenu && cleaned.iter().all(|(_, lbl)| legacy_re.is_match(lbl)) {
        let mode_names: Vec<&str> = cleaned.iter().map(|(_, lbl)| lbl.as_str()).collect();
        return vec![DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: format!("Gemini Web - Auto ({})", mode_names.join(" / ")),
            supports_reasoning: false,
            supported_reasoning_levels: Vec::new(),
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
        let supports_reasoning = !is_auto && has_thinking_submenu;
        results.push(DiscoveredModel {
            provider: ProviderId::Gemini,
            slug,
            remote_model_id: item.mode_id.clone(),
            display_name: format!("Gemini Web - {ui_label}"),
            supports_reasoning,
            supported_reasoning_levels: if supports_reasoning {
                resolved_levels.clone()
            } else {
                Vec::new()
            },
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
                supported_reasoning_levels: Vec::new(),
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

/// Chuẩn hóa danh sách model kèm danh sách mức thinking riêng cho TỪNG model (hỗ trợ trường hợp Gemini ẩn `Thinking level` khi đứng ở `Auto`).
pub fn build_gemini_discovered_models_per_model(
    raw_items: &[RawGeminiDomModeItem],
    per_model_levels: &HashMap<String, Vec<String>>,
) -> Vec<DiscoveredModel> {
    let any_has_thinking = per_model_levels.values().any(|lvls| !lvls.is_empty());
    let mut models = build_gemini_discovered_models_with_levels(raw_items, any_has_thinking, &[]);
    if !any_has_thinking {
        return models;
    }
    for m in &mut models {
        if m.slug == "auto" {
            m.supports_reasoning = false;
            m.supported_reasoning_levels.clear();
            continue;
        }
        if let Some(lvls) = per_model_levels.get(&m.slug) {
            let norm = normalize_thinking_levels(lvls);
            m.supports_reasoning = !norm.is_empty();
            m.supported_reasoning_levels = norm;
        } else {
            m.supports_reasoning = false;
            m.supported_reasoning_levels.clear();
        }
    }
    models
}

fn model_slug_from_raw_item(item: &RawGeminiDomModeItem) -> Option<String> {
    if item.is_disabled {
        return None;
    }
    if item
        .mode_id
        .as_deref()
        .is_some_and(|id| id.trim().to_ascii_lowercase().starts_with("upsell_"))
    {
        return None;
    }
    if item.label.trim().is_empty() {
        return None;
    }
    let ui_label = clean_gemini_ui_label(item);
    if ui_label.is_empty() || ui_label.eq_ignore_ascii_case("auto") {
        return None;
    }
    let full = normalize_gemini_slug_from_label(&ui_label);
    Some(full.strip_prefix("gemini/").unwrap_or(&full).to_string())
}

async fn ensure_mode_menu_open_for_discovery(
    session: &CdpPageSession,
    menu_json: &str,
) -> Result<bool, HubError> {
    let check_open_js = format!(
        r#"(() => {{
  const menus = Array.from(document.querySelectorAll({menu_json}));
  return menus.some((m) => {{
    const r = m.getBoundingClientRect();
    const st = getComputedStyle(m);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }});
}})()"#
    );
    if session
        .eval_read_state::<bool>(&check_open_js)
        .await
        .unwrap_or(false)
    {
        return Ok(true);
    }

    let policy = VerifiedClickPolicy {
        max_attempts: 2,
        post_condition_timeout_ms: 2_000,
    };
    let click_res = VerifiedCdpClick::click_selector(
        session,
        GEMINI_MODE_PICKER_TRIGGER,
        None,
        &policy,
        || async {
            let open: bool = session
                .eval_read_state(&check_open_js)
                .await
                .unwrap_or(false);
            Ok(if open {
                VerifiedClickState::Satisfied
            } else {
                VerifiedClickState::Ready
            })
        },
    )
    .await;

    if click_res.is_ok() {
        return Ok(true);
    }

    // Fallback DOM click cho tab WebView vừa cold-start.
    let trig_json = serde_json::to_string(GEMINI_MODE_PICKER_TRIGGER).unwrap_or_default();
    let dom_click_js = format!(
        "(() => {{ const el = document.querySelector({trig_json}); if (!el) return false; try {{ el.click(); return true; }} catch {{ return false; }} }})()"
    );
    let _: Result<bool, _> = session
        .eval_json(&dom_click_js, Duration::from_secs(2))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1_500);
    loop {
        if session
            .eval_read_state::<bool>(&check_open_js)
            .await
            .unwrap_or(false)
        {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

async fn click_model_option_in_menu(
    session: &CdpPageSession,
    target_slug: &str,
    mode_id: Option<&str>,
) -> bool {
    let menu_sel = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let radio_sel = serde_json::to_string(GEMINI_MODE_RADIO_ITEM).unwrap_or_default();
    let slug_json = serde_json::to_string(&target_slug.to_ascii_lowercase()).unwrap_or_default();
    let mid_json =
        serde_json::to_string(&mode_id.unwrap_or("").to_ascii_lowercase()).unwrap_or_default();
    let js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_sel}));
  const menu = menus.find(isVis) || menus[0];
  if (!menu) return false;
  const targetSlug = {slug_json};
  const targetMid = {mid_json};
  const items = Array.from(menu.querySelectorAll({radio_sel})).filter((el) => !el.closest('.submenu-container, [data-nested]'));
  const found = items.find((el) => {{
    const testId = el.getAttribute('data-test-id') || '';
    const m = /^bard-mode-option-(.+)$/i.exec(testId);
    const mid = (el.getAttribute('data-mode-id') || (m ? m[1] : '')).toLowerCase();
    const txt = (el.innerText || el.textContent || '').toLowerCase();
    if (targetSlug === 'auto') {{
      return mid === 'auto' || /(?:^|[\s\n])(?:auto|tự\s+động)(?:$|[\s\n])/i.test(txt);
    }}
    return (targetMid && mid === targetMid) || (mid && mid.includes(targetSlug)) || txt.includes(targetSlug);
  }});
  if (!found) return false;
  try {{ found.click(); return true; }} catch {{ return false; }}
}})()"#
    );
    session
        .eval_json::<bool>(&js, Duration::from_secs(2))
        .await
        .unwrap_or(false)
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

    let menu_json = serde_json::to_string(GEMINI_MODE_MENU)
        .map_err(|e| HubError::Internal(format!("Serialize menu lỗi: {e}")))?;

    // Chờ riêng Mode Picker (tăng lên 8s để an toàn cho tab WebView vừa cold-start).
    let has_trigger =
        wait_for_selector(session, GEMINI_MODE_PICKER_TRIGGER, Duration::from_secs(8)).await;
    if !has_trigger {
        return Ok(vec![DiscoveredModel {
            provider: ProviderId::Gemini,
            slug: "auto".to_string(),
            remote_model_id: None,
            display_name: "Gemini Web - Auto".to_string(),
            supports_reasoning: false,
            supported_reasoning_levels: Vec::new(),
            priority: 0,
        }]);
    }

    if !ensure_mode_menu_open_for_discovery(session, &menu_json).await? {
        return Err(HubError::Upstream(format!(
            "Không mở được Mode Picker Gemini trên profile '{profile_id}'."
        )));
    }

    let probe_js = build_menu_probe_js();
    let initial_probe: DomMenuProbe = session.eval_read_state(&probe_js).await?;

    // Ghi nhớ model đang được check ban đầu để khôi phục trước khi đóng menu.
    let initial_checked = initial_probe.items.iter().find(|it| it.is_checked);
    let initial_checked_slug = initial_checked.and_then(|it| {
        let lbl = clean_gemini_ui_label(it);
        if lbl.eq_ignore_ascii_case("auto") {
            Some("auto".to_string())
        } else {
            model_slug_from_raw_item(it)
        }
    });
    let initial_checked_mode_id = initial_checked.and_then(|it| it.mode_id.clone());

    let mut current_checked_slug = initial_checked_slug.clone();
    let mut per_model_levels: HashMap<String, Vec<String>> = HashMap::new();

    // Duyệt tối đa 4 model cụ thể (không phải `auto`, không phải radio effort) để đọc `Thinking level` thực tế.
    // Lý do: trên Gemini Web, khi đang đứng ở `Auto`, UI ẩn hoàn toàn mục `Thinking level`.
    let candidate_models: Vec<(String, Option<String>)> = initial_probe
        .items
        .iter()
        .filter(|it| !(initial_probe.has_thinking_submenu && is_pure_thinking_level_item(it)))
        .filter_map(|it| model_slug_from_raw_item(it).map(|slug| (slug, it.mode_id.clone())))
        .take(4)
        .collect();

    let is_legacy_only = !initial_probe.has_thinking_submenu
        && !candidate_models.is_empty()
        && candidate_models
            .iter()
            .all(|(s, _)| matches!(s.as_str(), "fast" | "thinking" | "pro" | "flash"));

    if !is_legacy_only {
        for (slug, mode_id) in &candidate_models {
            let mut cur_probe = if current_checked_slug.as_deref() == Some(slug.as_str()) {
                let _ = ensure_mode_menu_open_for_discovery(session, &menu_json).await;
                session
                    .eval_read_state::<DomMenuProbe>(&probe_js)
                    .await
                    .ok()
            } else {
                let _ = ensure_mode_menu_open_for_discovery(session, &menu_json).await;
                if click_model_option_in_menu(session, slug, mode_id.as_deref()).await {
                    current_checked_slug = Some(slug.clone());
                    tokio::time::sleep(Duration::from_millis(240)).await;
                    let _ = ensure_mode_menu_open_for_discovery(session, &menu_json).await;
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    session
                        .eval_read_state::<DomMenuProbe>(&probe_js)
                        .await
                        .ok()
                } else {
                    None
                }
            };

            if let Some(ref mut p) = cur_probe {
                if p.has_thinking_submenu {
                    if p.thinking_levels.is_empty() {
                        if let Ok(levels) = probe_thinking_flyout_levels(session).await {
                            if !levels.is_empty() {
                                p.thinking_levels = levels;
                            }
                        }
                    }
                    let norm = normalize_thinking_levels(&p.thinking_levels);
                    let final_levels = if norm.is_empty() {
                        vec!["low".to_string(), "medium".to_string(), "high".to_string()]
                    } else {
                        norm
                    };
                    per_model_levels.insert(slug.clone(), final_levels);
                } else {
                    per_model_levels.insert(slug.clone(), Vec::new());
                }
            }
        }
    }

    // Khôi phục lại lựa chọn ban đầu nếu đã chuyển model trong quá trình probe.
    if let Some(ref orig_slug) = initial_checked_slug {
        if current_checked_slug.as_deref() != Some(orig_slug.as_str())
            && ensure_mode_menu_open_for_discovery(session, &menu_json)
                .await
                .unwrap_or(false)
        {
            let _ =
                click_model_option_in_menu(session, orig_slug, initial_checked_mode_id.as_deref())
                    .await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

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

    let models = if is_legacy_only {
        build_gemini_discovered_models_with_levels(
            &initial_probe.items,
            initial_probe.has_thinking_submenu,
            &initial_probe.thinking_levels,
        )
    } else {
        build_gemini_discovered_models_per_model(&initial_probe.items, &per_model_levels)
    };

    for m in &models {
        if m.supports_reasoning || !m.supported_reasoning_levels.is_empty() {
            crate::capability::clear_known_without_thinking_level(profile_id, &m.slug);
        }
    }

    Ok(models)
}

async fn probe_thinking_flyout_levels(session: &CdpPageSession) -> Result<Vec<String>, HubError> {
    let menu_sel = serde_json::to_string(GEMINI_MODE_MENU).unwrap_or_default();
    let think_sel = serde_json::to_string(GEMINI_THINKING_LEVEL_TRIGGER).unwrap_or_default();
    let hover_js = format!(
        r#"(() => {{
  const menus = Array.from(document.querySelectorAll({menu_sel}));
  const menu = menus.find((m) => {{ const r = m.getBoundingClientRect(); const st = getComputedStyle(m); return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden'; }}) || menus[0];
  if (!menu) return false;
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  const trigger = menu.querySelector({think_sel}) || Array.from(menu.querySelectorAll('[role="menuitem"], gem-menu-item, button, [aria-expanded], [role="button"], summary, .thinking-level, [data-test-id*="thinking" i]')).find((el) => {{
    const txt = (el.innerText || el.textContent || '').trim();
    return txt.length > 0 && txt.length <= 80 && thinkLabelRe.test(txt);
  }});
  if (!trigger) return false;
  const r = trigger.getBoundingClientRect();
  const opts = {{ bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
  for (const name of ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'pointermove']) {{
    try {{ trigger.dispatchEvent(new (name.startsWith('pointer') ? PointerEvent : MouseEvent)(name, opts)); }} catch {{}}
  }}
  return true;
}})()"#
    );
    let hovered: bool = session
        .eval_json(&hover_js, Duration::from_secs(1))
        .await
        .unwrap_or(false);
    if !hovered {
        return Ok(Vec::new());
    }
    let read_js = format!(
        r#"(() => {{
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const iconTokRe = /\b(?:check_small|check|done|keyboard_arrow_down|keyboard_arrow_up|keyboard_arrow_right|expand_more|expand_less)\b/gi;
  const cleanFirstLine = (el) => {{
    const raw = (el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map((l) => l.replace(iconTokRe, ' ').replace(/\s+/g, ' ').trim())
      .find(Boolean);
    return (raw || '').trim();
  }};
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  const effortRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)\b/i;
  const strictEffortRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)$/i;
  const mainMenus = Array.from(document.querySelectorAll({menu_sel})).filter(isVis);
  const sub = Array.from(document.querySelectorAll('.submenu-container, [data-nested], [role="menu"], gem-menu'))
    .filter((m) => isVis(m) && !mainMenus.includes(m))
    .find((m) => Array.from(m.querySelectorAll('[role="menuitemradio"], [role="radio"], [role="menuitem"], gem-menu-item')).some((it) => effortRe.test(cleanFirstLine(it))));
  const root = sub || mainMenus[0];
  if (!root) return [];
  const isMain = !sub;
  return Array.from(root.querySelectorAll('[role="menuitemradio"], [role="radio"], [role="menuitem"], gem-menu-item'))
    .filter((el) => {{
      if (!isVis(el)) return false;
      const raw = (el.innerText || el.textContent || '').trim();
      if (raw.length <= 80 && thinkLabelRe.test(raw)) return false;
      const first = cleanFirstLine(el);
      return isMain ? strictEffortRe.test(first) : effortRe.test(first);
    }})
    .map((el) => cleanFirstLine(el));
}})()"#
    );
    let hover_deadline = tokio::time::Instant::now() + Duration::from_millis(320);
    loop {
        if let Ok(levels) = session.eval_read_state::<Vec<String>>(&read_js).await {
            let norm = normalize_thinking_levels(&levels);
            if !norm.is_empty() {
                return Ok(norm);
            }
        }
        if tokio::time::Instant::now() >= hover_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Nếu hover không mở (vd inline accordion `Cấp độ tư duy v` đang đóng), click mở 1 lần rồi đọc lại.
    let click_js = format!(
        r#"(() => {{
  const menus = Array.from(document.querySelectorAll({menu_sel}));
  const menu = menus.find((m) => {{ const r = m.getBoundingClientRect(); const st = getComputedStyle(m); return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden'; }}) || menus[0];
  if (!menu) return false;
  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  const trigger = menu.querySelector({think_sel}) || Array.from(menu.querySelectorAll('[role="menuitem"], gem-menu-item, button, [aria-expanded], [role="button"], summary, .thinking-level, [data-test-id*="thinking" i]')).find((el) => {{
    const txt = (el.innerText || el.textContent || '').trim();
    return txt.length > 0 && txt.length <= 80 && thinkLabelRe.test(txt);
  }});
  if (!trigger) return false;
  try {{ trigger.click(); return true; }} catch {{ return false; }}
}})()"#
    );
    let _: Result<bool, _> = session.eval_json(&click_js, Duration::from_secs(1)).await;
    let click_deadline = tokio::time::Instant::now() + Duration::from_millis(350);
    loop {
        if let Ok(levels) = session.eval_read_state::<Vec<String>>(&read_js).await {
            let norm = normalize_thinking_levels(&levels);
            if !norm.is_empty() {
                return Ok(norm);
            }
        }
        if tokio::time::Instant::now() >= click_deadline {
            return Ok(Vec::new());
        }
        tokio::time::sleep(Duration::from_millis(110)).await;
    }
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
  const isVis = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const st = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
  }};
  const menus = Array.from(document.querySelectorAll({menu_sel}));
  const menu = menus.find(isVis) || menus[0] || null;
  if (!menu) return {{ hasThinkingSubmenu: false, thinkingLevels: [], items: [] }};

  const thinkLabelRe = {GEMINI_THINKING_LABEL_JS_REGEX};
  const effortItemRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)\b/i;
  const strictEffortRe = /^(?:minimal|low|medium|high|xhigh|extra\s*high|tối\s*thiểu|thấp|trung\s*bình|cao|rất\s*cao)$/i;
  const iconTokRe = /\b(?:check_small|check|done|keyboard_arrow_down|keyboard_arrow_up|keyboard_arrow_right|expand_more|expand_less)\b/gi;
  const stripIcons = (s) => (s || '').replace(iconTokRe, ' ').replace(/\s+/g, ' ').trim();

  const rawRadios = Array.from(menu.querySelectorAll({radio_sel}));
  const hasSubmenuTrigger = Boolean(menu.querySelector({think_sel}));
  const hasInlineThinkingHeader = Array.from(
    menu.querySelectorAll('[role="menuitem"], gem-menu-item, button, [aria-expanded], [role="button"], summary, .thinking-level, [data-test-id*="thinking" i]')
  ).some((el) => {{
    if (!isVis(el)) return false;
    const txt = (el.innerText || el.textContent || '').trim();
    return txt.length > 0 && txt.length <= 80 && thinkLabelRe.test(txt);
  }});
  const hasInlineEffortItems = rawRadios.filter((el) => {{
    if (!isVis(el) || el.closest('.submenu-container, [data-nested]')) return false;
    const testId = el.getAttribute('data-test-id') || '';
    const m = /^bard-mode-option-(.+)$/i.exec(testId);
    const modeId = (el.getAttribute('data-mode-id') || (m ? m[1] : '')).toLowerCase();
    if (modeId && !/^(?:minimal|low|medium|high|xhigh|thinking_level|effort)/i.test(modeId)) return false;
    const labelEl = el.querySelector('.label');
    const lines = (el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map((l) => stripIcons(l))
      .filter(Boolean);
    const first = stripIcons(labelEl?.innerText || labelEl?.textContent || '') || lines[0] || '';
    return strictEffortRe.test(first);
  }}).length >= 2;
  const hasThinkingSubmenu = hasSubmenuTrigger || hasInlineThinkingHeader || hasInlineEffortItems;

  const nestedEffortRadios = rawRadios.filter((el) => el.closest('.submenu-container, [data-nested]'));
  const thinkingLevels = [];
  const items = [];

  for (const el of rawRadios) {{
    const labelEl = el.querySelector('.label');
    const sublabelEl = el.querySelector('.sublabel');
    const lines = (el.innerText || el.textContent || '')
      .split(/\r?\n/)
      .map((l) => stripIcons(l))
      .filter(Boolean);
    const label = stripIcons(labelEl?.innerText || labelEl?.textContent || '') || lines[0] || '';
    const sublabel = stripIcons(sublabelEl?.innerText || sublabelEl?.textContent || '') || (lines.length > 1 ? lines.slice(1).join(' ') : null);
    const testId = el.getAttribute('data-test-id') || '';
    const m = /^bard-mode-option-(.+)$/i.exec(testId);
    const modeId = el.getAttribute('data-mode-id') || (m ? m[1] : null);
    const isChecked = el.getAttribute('aria-checked') === 'true' || el.hasAttribute('data-selected');
    const isDisabled = el.getAttribute('aria-disabled') === 'true' || el.hasAttribute('disabled');

    if (el.closest('.submenu-container, [data-nested]')) {{
      if (effortItemRe.test(label)) thinkingLevels.push(label);
      continue;
    }}

    // Dạng C (inline accordion `Thinking level ^` / `Cấp độ tư duy ^`): các radio Low/Medium/High nằm cùng main menu.
    if (hasThinkingSubmenu && !isDisabled && effortItemRe.test(label) && (!modeId || /^(?:minimal|low|medium|high|xhigh)$/i.test(modeId))) {{
      thinkingLevels.push(label);
      continue;
    }}

    items.push({{ label, sublabel, modeId, isChecked, isDisabled }});
  }}

  // Bổ sung nếu submenu Thinking level là menu thứ 2 đang mở hoặc chứa item không phải radio.
  if (hasThinkingSubmenu && thinkingLevels.length === 0) {{
    for (const el of nestedEffortRadios) {{
      const txt = (el.innerText || el.textContent || '').trim();
      if (effortItemRe.test(txt)) thinkingLevels.push(txt);
    }}
  }}

  return {{ hasThinkingSubmenu, thinkingLevels, items }};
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

    #[test]
    fn account_a_flyout_keeps_thinking_levels() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Auto".into(),
                sublabel: Some("Adapts to your needs".into()),
                mode_id: Some("auto".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Everyday help".into(),
                sublabel: Some("Helium".into()),
                mode_id: Some("helium".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Deeper analysis".into(),
                sublabel: Some("Neon".into()),
                mode_id: Some("neon".into()),
                is_checked: false,
                is_disabled: false,
            },
        ];
        let models = build_gemini_discovered_models_with_levels(
            &items,
            true,
            &["low".into(), "medium".into(), "high".into()],
        );
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].slug, "auto");
        assert!(!models[0].supports_reasoning);
        assert_eq!(models[1].slug, "helium");
        assert!(models[1].supports_reasoning);
        assert_eq!(
            models[1].supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );
        assert_eq!(models[2].slug, "neon");
    }

    #[test]
    fn account_b_without_auto_or_thinking_adds_auto_fallback_and_no_reasoning() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Everyday help".into(),
                sublabel: Some("Helium".into()),
                mode_id: Some("helium".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Deeper analysis".into(),
                sublabel: Some("Neon".into()),
                mode_id: Some("neon".into()),
                is_checked: false,
                is_disabled: false,
            },
        ];
        let models = build_gemini_discovered_models_with_levels(&items, false, &[]);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].slug, "auto");
        assert!(!models[0].supports_reasoning);
        assert_eq!(models[1].slug, "helium");
        assert!(!models[1].supports_reasoning);
        assert!(models[1].supported_reasoning_levels.is_empty());
        assert_eq!(models[2].slug, "neon");
        assert!(!models[2].supports_reasoning);
    }

    #[test]
    fn account_c_inline_accordion_filters_effort_radios_from_models() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Auto".into(),
                sublabel: Some("Adapts to your needs".into()),
                mode_id: Some("auto".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Everyday help".into(),
                sublabel: Some("Helium".into()),
                mode_id: Some("helium".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Deeper analysis".into(),
                sublabel: Some("Neon".into()),
                mode_id: Some("neon".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Low".into(),
                sublabel: None,
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Medium".into(),
                sublabel: None,
                mode_id: None,
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "High".into(),
                sublabel: None,
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
        ];
        let models = build_gemini_discovered_models_with_levels(&items, true, &[]);
        assert_eq!(models.len(), 3);
        assert!(!models.iter().any(|m| m.slug == "low"));
        assert!(!models.iter().any(|m| m.slug == "medium"));
        assert!(!models.iter().any(|m| m.slug == "high"));
        assert_eq!(
            models[1].supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );
    }

    #[test]
    fn custom_thinking_levels_subset_is_preserved() {
        let items = vec![RawGeminiDomModeItem {
            label: "Deeper analysis".into(),
            sublabel: Some("Neon".into()),
            mode_id: Some("neon".into()),
            is_checked: true,
            is_disabled: false,
        }];
        let models = build_gemini_discovered_models_with_levels(
            &items,
            true,
            &["high".into(), "low".into(), "xhigh".into()],
        );
        let neon = models.iter().find(|m| m.slug == "neon").expect("neon");
        assert_eq!(
            neon.supported_reasoning_levels,
            vec!["low", "high", "xhigh"]
        );
    }

    #[test]
    fn builds_per_model_thinking_levels_when_models_differ() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Auto".into(),
                sublabel: Some("Adapts to your needs".into()),
                mode_id: Some("auto".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Everyday help".into(),
                sublabel: Some("Helium".into()),
                mode_id: Some("helium".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Deeper analysis".into(),
                sublabel: Some("Neon".into()),
                mode_id: Some("neon".into()),
                is_checked: false,
                is_disabled: false,
            },
        ];
        let mut map = HashMap::new();
        map.insert("helium".to_string(), vec![]);
        map.insert(
            "neon".to_string(),
            vec!["low".into(), "medium".into(), "high".into()],
        );
        let models = build_gemini_discovered_models_per_model(&items, &map);
        let helium = models.iter().find(|m| m.slug == "helium").expect("helium");
        let neon = models.iter().find(|m| m.slug == "neon").expect("neon");
        assert!(!helium.supports_reasoning);
        assert!(helium.supported_reasoning_levels.is_empty());
        assert!(neon.supports_reasoning);
        assert_eq!(
            neon.supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );
    }

    #[test]
    fn menu_probe_js_matches_vietnamese_cap_do_tu_duy_and_inline_effort_items() {
        let js = build_menu_probe_js();
        assert!(js.contains("cấp|mức"));
        assert!(js.contains("tư\\s*duy"));
        assert!(js.contains("hasInlineEffortItems"));
        assert!(js.contains("check_small"));
    }

    #[test]
    fn vietnamese_inline_effort_radios_with_check_token_are_filtered_from_models() {
        let items = vec![
            RawGeminiDomModeItem {
                label: "Tự động".into(),
                sublabel: Some("Thích ứng với nhu cầu của bạn".into()),
                mode_id: Some("auto".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Trợ giúp hằng ngày".into(),
                sublabel: Some("Helium".into()),
                mode_id: Some("helium".into()),
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Phân tích sâu hơn".into(),
                sublabel: Some("Neon".into()),
                mode_id: Some("neon".into()),
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "check_small Thấp".into(),
                sublabel: Some("Nhanh và hiệu quả".into()),
                mode_id: None,
                is_checked: true,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Trung bình".into(),
                sublabel: Some("Độ sâu cân bằng".into()),
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
            RawGeminiDomModeItem {
                label: "Cao".into(),
                sublabel: Some("Cực kỳ kỹ lưỡng".into()),
                mode_id: None,
                is_checked: false,
                is_disabled: false,
            },
        ];
        let models = build_gemini_discovered_models_with_levels(&items, true, &[]);
        assert_eq!(models.len(), 3);
        let helium = models.iter().find(|m| m.slug == "helium").expect("helium");
        assert!(helium.supports_reasoning);
        assert_eq!(
            helium.supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );
    }
}
