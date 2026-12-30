//! Driver tương tác mô phỏng thao tác người dùng trên CDP (quỹ đạo Bézier, jitter, chèn prompt dài an toàn).

use crate::session::{CdpPageSession, MouseEventInput};
use crate::verified_click::{
    build_click_point_probe_js, ClickPoint, VerifiedCdpClick, VerifiedClickOutcome,
    VerifiedClickState,
};
use crate::VerifiedClickPolicy;
use hub_core::HubError;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DEFAULT_MAX_KEYBOARD_INSERT_CHARS: usize = 2_000;
const DEFAULT_MAX_KEYBOARD_INSERT_LINES: usize = 40;
const DEFAULT_SHORT_TYPE_MAX_NEWLINES: usize = 3;
const LONG_PROMPT_CHUNK_CHARS: usize = 8_192;

/// Hồ sơ nhịp tương tác người dùng.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HumanInteractionProfileName {
    Strict,
    #[default]
    Balanced,
    Instant,
}

/// Cấu hình thông số cho từng hồ sơ tương tác.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HumanInteractionProfileConfig {
    pub delay_scale: f64,
    pub mouse_curve_steps: (u32, u32),
    pub mouse_step_delay_ms: (u64, u64),
    pub pre_click_pause_ms: (u64, u64),
    pub typing_char_delay_ms: (u64, u64),
    pub punctuation_pause_ms: (u64, u64),
    pub short_type_threshold: usize,
    pub max_keyboard_insert_chars: usize,
    pub max_keyboard_insert_lines: usize,
}

impl HumanInteractionProfileConfig {
    pub fn from_name(name: HumanInteractionProfileName) -> Self {
        match name {
            HumanInteractionProfileName::Strict => Self {
                delay_scale: 1.0,
                mouse_curve_steps: (7, 12),
                mouse_step_delay_ms: (10, 22),
                pre_click_pause_ms: (120, 260),
                typing_char_delay_ms: (28, 72),
                punctuation_pause_ms: (45, 110),
                short_type_threshold: 120,
                max_keyboard_insert_chars: DEFAULT_MAX_KEYBOARD_INSERT_CHARS,
                max_keyboard_insert_lines: DEFAULT_MAX_KEYBOARD_INSERT_LINES,
            },
            HumanInteractionProfileName::Balanced => Self {
                delay_scale: 0.5,
                mouse_curve_steps: (2, 4),
                mouse_step_delay_ms: (5, 10),
                pre_click_pause_ms: (40, 80),
                typing_char_delay_ms: (12, 28),
                punctuation_pause_ms: (20, 45),
                short_type_threshold: 60,
                max_keyboard_insert_chars: DEFAULT_MAX_KEYBOARD_INSERT_CHARS,
                max_keyboard_insert_lines: DEFAULT_MAX_KEYBOARD_INSERT_LINES,
            },
            HumanInteractionProfileName::Instant => Self {
                delay_scale: 0.0,
                mouse_curve_steps: (0, 0),
                mouse_step_delay_ms: (0, 0),
                pre_click_pause_ms: (0, 0),
                typing_char_delay_ms: (0, 0),
                punctuation_pause_ms: (0, 0),
                short_type_threshold: 0,
                max_keyboard_insert_chars: DEFAULT_MAX_KEYBOARD_INSERT_CHARS,
                max_keyboard_insert_lines: DEFAULT_MAX_KEYBOARD_INSERT_LINES,
            },
        }
    }
}

/// Chiến lược chèn văn bản vào ô nhập liệu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PromptInsertMode {
    /// Tự chọn: gõ từng ký tự cho text ngắn, hybrid cho text vừa, bulk chunked cho prompt dài.
    #[default]
    Auto,
    /// Luôn gõ từng chunk nhỏ 1–2 ký tự.
    TypeOnly,
    /// Head 6 ký tự + `Input.insertText` + tail 4 ký tự.
    PasteHybrid,
    /// Chèn nhanh theo từng khối lớn (an toàn cho prompt 10KB–100KB, không đụng clipboard OS).
    BulkInsert,
}

/// Tùy chọn cho `HumanInteractionDriver::insert_text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertTextOptions {
    pub mode: PromptInsertMode,
    pub clear_existing: bool,
    pub verify_value: bool,
    pub chunk_chars: usize,
}

impl Default for InsertTextOptions {
    fn default() -> Self {
        Self {
            mode: PromptInsertMode::Auto,
            clear_existing: true,
            verify_value: true,
            chunk_chars: LONG_PROMPT_CHUNK_CHARS,
        }
    }
}

/// PRNG nhẹ `SplitMix64` nội bộ để tránh phụ thuộc crate `rand`.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn from_clock() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Self::new(nanos ^ u64::from(std::process::id()).rotate_left(17))
    }

    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

/// Lấy mẫu độ trễ theo phân phối tam giác tập trung quanh trung vị.
pub fn sample_triangular_delay<F: FnMut() -> f64>(min_ms: u64, max_ms: u64, mut rng: F) -> u64 {
    if min_ms >= max_ms {
        return min_ms;
    }
    let u = ((rng() + rng()) / 2.0).clamp(0.0, 1.0);
    (min_ms as f64 + u * (max_ms - min_ms) as f64).round() as u64
}

/// Tính offset có jitter tự nhiên quanh tâm bounding box, kẹp chặt trong `[20%, 80%]`.
pub fn compute_jittered_target_offset<F: FnMut() -> f64>(
    width: f64,
    height: f64,
    mut rng: F,
) -> ClickPoint {
    let safe_w = width.max(1.0);
    let safe_h = height.max(1.0);
    let max_jx = (safe_w * 0.22).min(12.0);
    let max_jy = (safe_h * 0.22).min(8.0);
    let raw_x = safe_w / 2.0 + (rng() * 2.0 - 1.0) * max_jx;
    let raw_y = safe_h / 2.0 + (rng() * 2.0 - 1.0) * max_jy;
    ClickPoint {
        x: raw_x.clamp(safe_w * 0.2, safe_w * 0.8),
        y: raw_y.clamp(safe_h * 0.2, safe_h * 0.8),
    }
}

/// Sinh quỹ đạo chuột Bézier bậc hai với ease-out ở cuối hành trình; điểm cuối trùng khít `end`.
pub fn compute_quadratic_bezier_points<F: FnMut() -> f64>(
    start: ClickPoint,
    end: ClickPoint,
    steps: u32,
    mut rng: F,
) -> Vec<ClickPoint> {
    let count = steps.max(1);
    if count == 1 {
        return vec![end];
    }

    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let dist = dx.hypot(dy);
    let mid_x = (start.x + end.x) / 2.0;
    let mid_y = (start.y + end.y) / 2.0;

    let (ctrl_x, ctrl_y) = if dist > 1.0 {
        let perp_x = -dy / dist;
        let perp_y = dx / dist;
        let sign = if rng() >= 0.5 { 1.0 } else { -1.0 };
        let curve_scale = 0.08 + rng() * 0.12;
        let offset = sign * (dist * curve_scale).min(45.0);
        (
            (mid_x + perp_x * offset).max(0.0),
            (mid_y + perp_y * offset).max(0.0),
        )
    } else {
        (mid_x, mid_y)
    };

    let mut points = Vec::with_capacity(count as usize);
    for i in 1..=count {
        if i == count {
            points.push(end);
            continue;
        }
        let linear_t = (i as f64) / (count as f64);
        let t = 1.0 - (1.0 - linear_t) * (1.0 - linear_t);
        let inv = 1.0 - t;
        let x = inv * inv * start.x + 2.0 * inv * t * ctrl_x + t * t * end.x;
        let y = inv * inv * start.y + 2.0 * inv * t * ctrl_y + t * t * end.y;
        points.push(ClickPoint {
            x: (x * 10.0).round() / 10.0,
            y: (y * 10.0).round() / 10.0,
        });
    }
    points
}

#[derive(Debug, Deserialize)]
struct ElementBox {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectorReadState {
    found: bool,
    tag: String,
    editor_kind: String,
    data_test_id: String,
    value: String,
    #[serde(default)]
    text_content: String,
    inner_text_len: usize,
    text_content_len: usize,
}

fn js_resolve_visible_element_helper() -> &'static str {
    r#"const __resolveEl = (sel) => {
  const all = Array.from(document.querySelectorAll(sel));
  return all.find((el) => {
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }) || all[0] || null;
};
const __detectEditorKind = (el) => {
  if (!el) return 'none';
  if ('value' in el && (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT')) return 'input';
  if (el.isContentEditable) {
    if (el.classList && (el.classList.contains('ql-editor') || Boolean(el.closest && el.closest('rich-textarea')))) {
      return 'quill';
    }
    if ((el.classList && el.classList.contains('ProseMirror'))
      || (el.getAttribute && el.getAttribute('data-testid') === 'chat-input')
      || Boolean(el.closest && el.closest('.ProseMirror'))) {
      return 'prosemirror';
    }
    return 'contenteditable';
  }
  return 'other';
};"#
}

/// Driver tương tác người dùng trên `CdpPageSession`.
pub struct HumanInteractionDriver {
    profile: HumanInteractionProfileConfig,
    rng: Mutex<SplitMix64>,
    last_cursor: Mutex<Option<ClickPoint>>,
}

impl HumanInteractionDriver {
    pub fn new(profile: HumanInteractionProfileName) -> Self {
        Self::with_config(
            HumanInteractionProfileConfig::from_name(profile),
            SplitMix64::from_clock(),
        )
    }

    pub fn with_config(profile: HumanInteractionProfileConfig, rng: SplitMix64) -> Self {
        Self {
            profile,
            rng: Mutex::new(rng),
            last_cursor: Mutex::new(None),
        }
    }

    pub fn profile(&self) -> HumanInteractionProfileConfig {
        self.profile
    }

    fn next_rand(&self) -> f64 {
        match self.rng.lock() {
            Ok(mut g) => g.next_f64(),
            Err(p) => p.into_inner().next_f64(),
        }
    }

    async fn wait_raw(&self, min_ms: u64, max_ms: u64) {
        if self.profile.delay_scale <= 0.0 {
            return;
        }
        let duration = sample_triangular_delay(min_ms, max_ms, || self.next_rand());
        if duration > 0 {
            tokio::time::sleep(Duration::from_millis(duration)).await;
        }
    }

    pub async fn pause(&self, min_ms: u64, max_ms: u64) {
        if self.profile.delay_scale <= 0.0 {
            return;
        }
        let scaled_min = ((min_ms as f64) * self.profile.delay_scale)
            .round()
            .max(0.0) as u64;
        let scaled_max = ((max_ms as f64) * self.profile.delay_scale)
            .round()
            .max(scaled_min as f64) as u64;
        self.wait_raw(scaled_min, scaled_max).await;
    }

    /// Cuộn và lấy bounding box của phần tử hiển thị đầu tiên ở mức `document` (kèm timeout ngắn).
    async fn scroll_and_read_box(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<Option<ElementBox>, HubError> {
        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let helper = js_resolve_visible_element_helper();
        let js = format!(
            r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el || !el.isConnected) return null;
  if (typeof el.scrollIntoView === 'function') {{
    el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
  }}
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  return {{ x: rect.left, y: rect.top, width: rect.width, height: rect.height }};
}})()"#
        );
        session.eval_json(&js, timeout).await
    }

    /// Di chuyển chuột theo đường cong Bézier tới phần tử và hover có timeout.
    pub async fn hover_selector(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<Option<ClickPoint>, HubError> {
        let Some(el_box) = self.scroll_and_read_box(session, selector, timeout).await? else {
            return Ok(None);
        };
        let offset =
            compute_jittered_target_offset(el_box.width, el_box.height, || self.next_rand());
        let target = ClickPoint {
            x: el_box.x + offset.x,
            y: el_box.y + offset.y,
        };

        let (_, max_steps) = self.profile.mouse_curve_steps;
        if max_steps > 0 {
            let start = {
                let prev = self.last_cursor.lock().ok().and_then(|g| *g);
                prev.unwrap_or_else(|| ClickPoint {
                    x: (target.x
                        + if self.next_rand() >= 0.5 { 1.0 } else { -1.0 }
                            * (40.0 + self.next_rand() * 90.0))
                        .max(2.0),
                    y: (target.y
                        + if self.next_rand() >= 0.5 { 1.0 } else { -1.0 }
                            * (40.0 + self.next_rand() * 90.0))
                        .max(2.0),
                })
            };
            let steps = sample_triangular_delay(
                u64::from(self.profile.mouse_curve_steps.0),
                u64::from(max_steps),
                || self.next_rand(),
            ) as u32;
            let points = compute_quadratic_bezier_points(start, target, steps, || self.next_rand());
            let (min_step_delay, max_step_delay) = self.profile.mouse_step_delay_ms;
            for (idx, pt) in points.iter().enumerate() {
                session
                    .dispatch_mouse_event(
                        MouseEventInput {
                            event_type: "mouseMoved",
                            x: pt.x,
                            y: pt.y,
                            button: "none",
                            buttons: 0,
                            click_count: 0,
                        },
                        timeout,
                    )
                    .await?;
                if idx + 1 < points.len() && max_step_delay > 0 {
                    self.wait_raw(min_step_delay, max_step_delay).await;
                }
            }
        } else {
            session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mouseMoved",
                        x: target.x,
                        y: target.y,
                        button: "none",
                        buttons: 0,
                        click_count: 0,
                    },
                    timeout,
                )
                .await?;
        }

        if let Ok(mut g) = self.last_cursor.lock() {
            *g = Some(target);
        }
        Ok(Some(offset))
    }

    /// Focus an toàn vào ô nhập liệu (scroll + click tọa độ hoặc `el.focus()` dự phòng).
    pub async fn focus_selector(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let offset = self.hover_selector(session, selector, timeout).await?;
        let helper = js_resolve_visible_element_helper();
        let el_expr = format!("(() => {{ {helper} return __resolveEl({sel}); }})()");
        let probe_js = build_click_point_probe_js(&el_expr, offset);
        let point: Option<ClickPoint> = session.eval_json(&probe_js, timeout).await.unwrap_or(None);
        if let Some(coords) = point {
            let press = session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mousePressed",
                        x: coords.x,
                        y: coords.y,
                        button: "left",
                        buttons: 1,
                        click_count: 1,
                    },
                    timeout,
                )
                .await;
            let _ = session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mouseReleased",
                        x: coords.x,
                        y: coords.y,
                        button: "left",
                        buttons: 0,
                        click_count: 1,
                    },
                    Duration::from_millis(500),
                )
                .await;
            press?;
        }

        let focus_js = format!(
            r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  if (document.activeElement !== el && typeof el.focus === 'function') {{
    el.focus({{ preventScroll: true }});
  }}
  return true;
}})()"#
        );
        let focused: bool = session.eval_json(&focus_js, timeout).await?;
        if !focused {
            return Err(HubError::Upstream(format!(
                "Không tìm thấy phần tử để focus: {selector}"
            )));
        }
        Ok(())
    }

    /// Click phần tử trực tiếp bằng chuột CDP (kèm hover + jitter + đảm bảo `mouseReleased`).
    pub async fn click_selector(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let offset = self.hover_selector(session, selector, timeout).await?;
        if self.profile.pre_click_pause_ms.1 > 0 {
            self.wait_raw(
                self.profile.pre_click_pause_ms.0,
                self.profile.pre_click_pause_ms.1,
            )
            .await;
        }
        let probe_js =
            build_click_point_probe_js(&format!("document.querySelector({sel})"), offset);
        let point: Option<ClickPoint> = session.eval_json(&probe_js, timeout).await?;
        let Some(coords) = point else {
            return Err(HubError::Upstream(format!(
                "Không thể click an toàn vào {selector} (ẩn, disabled hoặc bị che)"
            )));
        };

        let press_res = session
            .dispatch_mouse_event(
                MouseEventInput {
                    event_type: "mousePressed",
                    x: coords.x,
                    y: coords.y,
                    button: "left",
                    buttons: 1,
                    click_count: 1,
                },
                timeout,
            )
            .await;
        let release_res = session
            .dispatch_mouse_event(
                MouseEventInput {
                    event_type: "mouseReleased",
                    x: coords.x,
                    y: coords.y,
                    button: "left",
                    buttons: 0,
                    click_count: 1,
                },
                timeout.max(Duration::from_millis(1_500)),
            )
            .await;
        press_res?;
        release_res?;
        Ok(())
    }

    /// Click phần tử có kiểm chứng post-condition qua `VerifiedCdpClick`.
    pub async fn click_selector_verified<F, Fut>(
        &self,
        session: &CdpPageSession,
        selector: &str,
        policy: &VerifiedClickPolicy,
        read_state: F,
    ) -> Result<VerifiedClickOutcome, HubError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<VerifiedClickState, HubError>>,
    {
        let timeout = Duration::from_millis(policy.post_condition_timeout_ms.max(500));
        let offset = self
            .hover_selector(session, selector, timeout)
            .await
            .ok()
            .flatten();
        if self.profile.pre_click_pause_ms.1 > 0 {
            self.wait_raw(
                self.profile.pre_click_pause_ms.0,
                self.profile.pre_click_pause_ms.1,
            )
            .await;
        }
        VerifiedCdpClick::click_selector(session, selector, offset, policy, read_state).await
    }

    /// Nhập văn bản an toàn vào `<textarea>`, `<input>` hoặc `contenteditable` (kể cả prompt dài 10KB–100KB).
    /// Tuyệt đối không đụng clipboard hệ thống của user.
    pub async fn insert_text(
        &self,
        session: &CdpPageSession,
        selector: &str,
        text: &str,
        options: InsertTextOptions,
        timeout: Duration,
    ) -> Result<(), HubError> {
        self.focus_selector(session, selector, timeout).await?;

        if options.clear_existing {
            self.clear_selector_value(session, selector, timeout)
                .await?;
        }

        if text.is_empty() {
            return Ok(());
        }

        let char_count = text.chars().count();
        let newline_count = count_newlines_up_to(text, self.profile.max_keyboard_insert_lines);
        let strategy = match options.mode {
            PromptInsertMode::Auto => {
                // Trên Native WebView (`WKWebView`/`WebView2`), chèn nguyên khối 1 lần qua `BulkInsert`
                // nhanh hơn, ổn định hơn và tránh lỗi lặp ký tự / lệch con trỏ khi xé lẻ 1–2 ký tự.
                if session.is_webview() {
                    PromptInsertMode::BulkInsert
                } else if char_count <= self.profile.short_type_threshold
                    && newline_count <= DEFAULT_SHORT_TYPE_MAX_NEWLINES
                    && self.profile.short_type_threshold > 0
                {
                    PromptInsertMode::TypeOnly
                } else if char_count <= self.profile.max_keyboard_insert_chars
                    && newline_count < self.profile.max_keyboard_insert_lines
                {
                    PromptInsertMode::PasteHybrid
                } else {
                    PromptInsertMode::BulkInsert
                }
            }
            other => other,
        };

        let insert_res = match strategy {
            PromptInsertMode::TypeOnly => self.type_chunked(session, text, timeout).await,
            PromptInsertMode::PasteHybrid => {
                let chars: Vec<char> = text.chars().collect();
                let head: String = chars.iter().take(6).collect();
                let middle: String = if chars.len() > 10 {
                    chars[6..chars.len() - 4].iter().collect()
                } else {
                    String::new()
                };
                let tail: String = if chars.len() > 6 {
                    chars[chars.len().saturating_sub(4).max(6)..]
                        .iter()
                        .collect()
                } else {
                    String::new()
                };

                let mut res = self.type_chunked(session, &head, timeout).await;
                if res.is_ok() && !middle.is_empty() {
                    self.pause(60, 140).await;
                    res = session.insert_text_raw(&middle, timeout).await;
                    if res.is_ok() {
                        self.pause(50, 120).await;
                    }
                }
                if res.is_ok() && !tail.is_empty() {
                    res = self.type_chunked(session, &tail, timeout).await;
                }
                res
            }
            PromptInsertMode::BulkInsert | PromptInsertMode::Auto => {
                // Trên Native WebView (`WKWebView`/`WebView2`), ưu tiên gửi nguyên khối 1 lần lên tới 30k ký tự
                // để tránh cắt nhiều chunk giữa chừng gây lệch reconciliation trên React Lexical.
                let chunk_size = if session.is_webview() && char_count <= 30_000 {
                    char_count.max(options.chunk_chars).max(512)
                } else {
                    options.chunk_chars.max(512)
                };
                self.insert_text_bulk(session, text, chunk_size, timeout)
                    .await
            }
        };

        if let Err(err) = insert_res {
            if matches!(err, HubError::BrowserIdleTimeout { .. }) {
                // Chrome compositor có thể khựng khi `Input.insertText` chuỗi dài vào `contenteditable`
                // (vd Quill/Lexical của Gemini); fallback sang gán trực tiếp qua JS để tránh đứt stream.
                let _ = self.clear_selector_value(session, selector, timeout).await;
                self.assign_value_fallback(session, selector, text, timeout)
                    .await?;
            } else {
                return Err(err);
            }
        }

        if options.verify_value {
            let state = self.read_selector_state(session, selector, timeout).await?;
            if !composer_candidates_match(&state.value, &state.text_content, text) {
                // Fallback an toàn cho contenteditable / textarea đặc biệt (Quill / Lexical / React).
                self.assign_value_fallback(session, selector, text, timeout)
                    .await?;
                let retried = self.read_selector_state(session, selector, timeout).await?;
                if !composer_candidates_match(&retried.value, &retried.text_content, text) {
                    return Err(HubError::Upstream(format!(
                        "Nội dung sau khi nhập vào {selector} không khớp (độ dài thực {} / kỳ vọng {}, editorKind={}, tag={}, dataTestId={}, found={}, innerTextLen={}, textContentLen={})",
                        retried.value.chars().count(),
                        char_count,
                        retried.editor_kind,
                        retried.tag,
                        retried.data_test_id,
                        retried.found,
                        retried.inner_text_len,
                        retried.text_content_len,
                    )));
                }
            }
        }

        Ok(())
    }

    /// Đánh thức vòng paint khi tab nền bị trình duyệt throttle.
    pub async fn wake_up_background_page(
        &self,
        session: &CdpPageSession,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let js = r#"new Promise(resolve => {
  if (typeof requestAnimationFrame === 'function') {
    requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)));
  } else {
    setTimeout(() => resolve(true), 32);
  }
})"#;
        let _: bool = session.eval_json(js, timeout).await?;
        Ok(())
    }

    async fn type_chunked(
        &self,
        session: &CdpPageSession,
        text: &str,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let chars: Vec<char> = text.chars().collect();
        let (min_char, max_char) = self.profile.typing_char_delay_ms;
        let (min_punct, max_punct) = self.profile.punctuation_pause_ms;

        let mut idx = 0;
        while idx < chars.len() {
            let chunk_len = if idx + 1 < chars.len() && self.next_rand() < 0.35 {
                2
            } else {
                1
            };
            let piece: String = chars[idx..idx + chunk_len].iter().collect();
            idx += chunk_len;

            session.insert_text_raw(&piece, timeout).await?;

            if idx < chars.len() {
                let ends_punct = piece
                    .chars()
                    .last()
                    .is_some_and(|c| matches!(c, '.' | ',' | '!' | '?' | ':' | ';' | '\n'));
                if ends_punct && max_punct > 0 {
                    self.wait_raw(min_char + min_punct, max_char + max_punct)
                        .await;
                } else if max_char > 0 {
                    self.wait_raw(min_char, max_char).await;
                }
            }
        }
        Ok(())
    }

    async fn insert_text_bulk(
        &self,
        session: &CdpPageSession,
        text: &str,
        chunk_chars: usize,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let mut buf = String::new();
        let mut count = 0usize;
        for ch in text.chars() {
            buf.push(ch);
            count += 1;
            if count >= chunk_chars {
                session.insert_text_raw(&buf, timeout).await?;
                buf.clear();
                count = 0;
            }
        }
        if !buf.is_empty() {
            session.insert_text_raw(&buf, timeout).await?;
        }
        Ok(())
    }

    async fn clear_selector_value(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let state = self.read_selector_state(session, selector, timeout).await?;
        if !state.found || (state.value.trim().is_empty() && state.text_content.trim().is_empty()) {
            return Ok(());
        }

        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let helper = js_resolve_visible_element_helper();

        if matches!(
            state.editor_kind.as_str(),
            "contenteditable" | "prosemirror"
        ) {
            // Focus phần tử hiển thị rồi dùng trusted CDP `selectAll` + chờ `selectionchange` + `Backspace`
            // để React Lexical xóa đúng `EditorState` nội bộ (tránh cộng dồn +10 chars hoặc nhân đôi 2x).
            let focus_js = format!(
                r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  el.focus({{ preventScroll: true }});
  return true;
}})()"#
            );
            let _: bool = session.eval_json(&focus_js, timeout).await?;
            session.select_all_and_delete(timeout).await?;
            tokio::time::sleep(Duration::from_millis(30)).await;
            let after = self.read_selector_state(session, selector, timeout).await?;
            if after.value.trim().is_empty() && after.text_content.trim().is_empty() {
                return Ok(());
            }

            // Fallback: chọn toàn bộ bằng Range, chờ 30ms rồi `execCommand('delete')` / `replaceChildren()`.
            let select_js = format!(
                r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  el.focus({{ preventScroll: true }});
  const selObj = window.getSelection();
  if (selObj) {{
    const range = document.createRange();
    range.selectNodeContents(el);
    selObj.removeAllRanges();
    selObj.addRange(range);
  }}
  return true;
}})()"#
            );
            let _: bool = session.eval_json(&select_js, timeout).await?;
            tokio::time::sleep(Duration::from_millis(30)).await;
            let delete_js = format!(
                r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  try {{
    document.execCommand('delete', false, undefined);
  }} catch {{}}
  const remaining = Math.max(String(el.innerText ?? '').trim().length, String(el.textContent ?? '').trim().length);
  if (remaining > 0) {{
    el.replaceChildren();
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'deleteContentBackward' }}));
  }}
  const selObj = window.getSelection();
  if (selObj) {{
    const caret = document.createRange();
    caret.selectNodeContents(el);
    caret.collapse(false);
    selObj.removeAllRanges();
    selObj.addRange(caret);
  }}
  return true;
}})()"#
            );
            let _: bool = session.eval_json(&delete_js, timeout).await?;
            return Ok(());
        }

        let js = format!(
            r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  const kind = __detectEditorKind(el);
  if (kind === 'input') {{
    el.value = '';
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return true;
  }}
  if (kind === 'quill') {{
    el.focus({{ preventScroll: true }});
    el.replaceChildren();
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    return true;
  }}
  return false;
}})()"#
        );
        let _: bool = session.eval_json(&js, timeout).await?;
        Ok(())
    }

    async fn read_selector_state(
        &self,
        session: &CdpPageSession,
        selector: &str,
        timeout: Duration,
    ) -> Result<SelectorReadState, HubError> {
        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let helper = js_resolve_visible_element_helper();
        let js = format!(
            r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) {{
    return {{
      found: false,
      tag: '',
      editorKind: 'none',
      dataTestId: '',
      value: '',
      textContent: '',
      innerTextLen: 0,
      textContentLen: 0,
    }};
  }}
  const kind = __detectEditorKind(el);
  const tag = String(el.tagName || '').toLowerCase();
  const dataTestId = String(el.getAttribute && (el.getAttribute('data-test-id') || el.getAttribute('data-testid')) || '');
  if (kind === 'input') {{
    const val = String(el.value ?? '');
    return {{
      found: true,
      tag,
      editorKind: kind,
      dataTestId,
      value: val,
      textContent: val,
      innerTextLen: val.length,
      textContentLen: val.length,
    }};
  }}
  const inner = String(el.innerText ?? '');
  const text = String(el.textContent ?? '');
  return {{
    found: true,
    tag,
    editorKind: kind,
    dataTestId,
    value: inner.length > 0 ? inner : text,
    textContent: text,
    innerTextLen: inner.length,
    textContentLen: text.length,
  }};
}})()"#
        );
        session.eval_json(&js, timeout).await
    }

    async fn apply_contenteditable_strategy(
        &self,
        session: &CdpPageSession,
        selector: &str,
        text: &str,
        strategy: &str,
        timeout: Duration,
    ) -> Result<bool, HubError> {
        let sel = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let text_json = serde_json::to_string(text)
            .map_err(|e| HubError::Internal(format!("Serialize text lỗi: {e}")))?;
        let strat_json = serde_json::to_string(strategy)
            .map_err(|e| HubError::Internal(format!("Serialize strategy lỗi: {e}")))?;
        let helper = js_resolve_visible_element_helper();
        let js = format!(
            r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el || !el.isContentEditable) return false;
  const val = {text_json};
  const strategy = {strat_json};
  el.focus({{ preventScroll: true }});
  try {{
    const selObj = window.getSelection();
    if (selObj) {{
      const target = el.querySelector('p') || el;
      const range = document.createRange();
      range.selectNodeContents(target);
      range.collapse(false);
      selObj.removeAllRanges();
      selObj.addRange(range);
    }}
    document.dispatchEvent(new Event('selectionchange'));
  }} catch (_e) {{}}

  if (strategy === 'quill_fragment') {{
    const fragment = document.createDocumentFragment();
    for (const line of val.split(/\r?\n/)) {{
      const p = document.createElement('p');
      if (line.length > 0) p.textContent = line;
      else p.appendChild(document.createElement('br'));
      fragment.appendChild(p);
    }}
    el.replaceChildren(fragment);
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText' }}));
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return true;
  }}

  if (strategy === 'exec_command_insert') {{
    let ok = false;
    try {{
      ok = document.execCommand('insertText', false, val);
    }} catch (_e) {{
      ok = false;
    }}
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText' }}));
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return ok;
  }}

  if (strategy === 'paste_event') {{
    try {{
      const dt = new DataTransfer();
      dt.setData('text/plain', val);
      const evt = new ClipboardEvent('paste', {{
        bubbles: true,
        cancelable: true,
        clipboardData: dt,
      }});
      const notCanceled = el.dispatchEvent(evt);
      return !notCanceled;
    }} catch (_e) {{
      return false;
    }}
  }}

  if (strategy === 'beforeinput_paste') {{
    try {{
      const dt = new DataTransfer();
      dt.setData('text/plain', val);
      const evt = new InputEvent('beforeinput', {{
        bubbles: true,
        cancelable: true,
        inputType: 'insertFromPaste',
        data: val,
        dataTransfer: dt,
      }});
      const notCanceled = el.dispatchEvent(evt);
      return !notCanceled;
    }} catch (_e) {{
      return false;
    }}
  }}

  if (strategy === 'raw_text_content') {{
    el.textContent = val;
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertFromPaste', data: val }}));
    return true;
  }}

  return false;
}})()"#
        );
        session.eval_json(&js, timeout).await
    }

    async fn assign_value_fallback(
        &self,
        session: &CdpPageSession,
        selector: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<(), HubError> {
        let state = self.read_selector_state(session, selector, timeout).await?;
        if !state.found {
            return Ok(());
        }

        if state.editor_kind == "input" {
            let sel = serde_json::to_string(selector)
                .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
            let text_json = serde_json::to_string(text)
                .map_err(|e| HubError::Internal(format!("Serialize text lỗi: {e}")))?;
            let helper = js_resolve_visible_element_helper();
            let js = format!(
                r#"(() => {{
{helper}
  const el = __resolveEl({sel});
  if (!el) return false;
  const val = {text_json};
  if ('value' in el && (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT')) {{
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
    if (setter) setter.call(el, val);
    else el.value = val;
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return true;
  }}
  return false;
}})()"#
            );
            let _: bool = session.eval_json(&js, timeout).await?;
            return Ok(());
        }

        if matches!(
            state.editor_kind.as_str(),
            "quill" | "prosemirror" | "contenteditable"
        ) {
            let char_count = text.chars().count();
            let strategies = contenteditable_fallback_strategies(&state.editor_kind);

            for (strat, base_wait_ms) in strategies {
                // Luôn xóa sạch trước mỗi lớp fallback để tuyệt đối không nối đuôi `head+tail` hay nhân đôi `2x`.
                self.clear_selector_value(session, selector, timeout)
                    .await?;
                self.apply_contenteditable_strategy(session, selector, text, strat, timeout)
                    .await?;
                let wait_ms = contenteditable_settle_wait_ms(*base_wait_ms, char_count);
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                let check = self.read_selector_state(session, selector, timeout).await?;
                if composer_candidates_match(&check.value, &check.text_content, text) {
                    return Ok(());
                }
            }
        }

        Ok(())
    }
}

fn contenteditable_fallback_strategies(editor_kind: &str) -> &'static [(&'static str, u64)] {
    match editor_kind {
        "quill" => &[
            ("quill_fragment", 60),
            ("exec_command_insert", 60),
            ("paste_event", 80),
            ("raw_text_content", 30),
        ],
        // ProseMirror (Claude / ChatGPT): tránh bắn `paste` trước vì Claude tự biến paste dài thành chip `Pasted · N lines`
        // khiến composer rỗng và gây lặp gửi 2–3 bản prompt.
        "prosemirror" => &[
            ("exec_command_insert", 80),
            ("raw_text_content", 40),
            ("paste_event", 100),
        ],
        // Trên non-Quill/non-ProseMirror contenteditable (vd React Lexical của Gemini mới), ưu tiên `paste_event`
        // -> `beforeinput_paste` -> `execCommand('insertText')` để Lexical cập nhật `EditorState` và không mất ký tự cuối.
        _ => &[
            ("paste_event", 100),
            ("beforeinput_paste", 100),
            ("exec_command_insert", 80),
            ("raw_text_content", 40),
        ],
    }
}

fn contenteditable_settle_wait_ms(base_ms: u64, char_count: usize) -> u64 {
    if char_count > 10_000 {
        base_ms + 260
    } else if char_count > 2_000 {
        base_ms + 120
    } else {
        base_ms
    }
}

fn count_newlines_up_to(text: &str, limit: usize) -> usize {
    let mut count = 0;
    for b in text.bytes() {
        if b == b'\n' {
            count += 1;
            if count >= limit {
                return count;
            }
        }
    }
    count
}

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Rút gọn xuống dòng & khoảng trắng NBSP (`\u{00a0}`) để so khớp an toàn với `contenteditable`
/// (Quill/Lexical thường biến `\n` thành `<p>` khiến `innerText` nhân đôi thành `\n\n`).
fn compact_composer_text(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .map(|c| if c == '\u{00a0}' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Loại bỏ toàn bộ khoảng trắng và ký tự zero-width để dung thứ sai lệch nhỏ của Lexical/Quill.
fn strip_whitespace_and_zero_width(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{200B}' | '\u{FEFF}'))
        .collect()
}

/// Chấp nhận khớp qua `innerText` hoặc `textContent` để không báo lỗi giả khi
/// ProseMirror/Chromium bật `content-visibility: auto` khiến `innerText` bị cắt ở phần ngoài khung nhìn.
fn composer_candidates_match(inner_value: &str, text_content: &str, expected: &str) -> bool {
    composer_text_matches(inner_value, expected)
        || (!text_content.is_empty() && composer_text_matches(text_content, expected))
}

/// Khớp với chuẩn kiểm tra của `codex-chatgpt-web/src/adapters/gemini/composer-input.ts`:
/// chấp nhận sai khác xuống dòng / NBSP / zero-width do editor sinh ra, chỉ báo lỗi khi bị rỗng,
/// cắt cụt (< 90%) hoặc nhân đôi / dư bất thường (> 125%).
fn composer_text_matches(actual: &str, expected: &str) -> bool {
    if normalize_line_endings(actual) == normalize_line_endings(expected) {
        return true;
    }
    let exp_compact = compact_composer_text(expected);
    let act_compact = compact_composer_text(actual);
    if act_compact == exp_compact {
        return true;
    }
    let exp_no_ws = strip_whitespace_and_zero_width(expected);
    let act_no_ws = strip_whitespace_and_zero_width(actual);
    if !exp_no_ws.is_empty() && act_no_ws == exp_no_ws {
        return true;
    }
    let exp_chars: Vec<char> = exp_no_ws.chars().collect();
    let act_chars: Vec<char> = act_no_ws.chars().collect();
    let exp_len = exp_chars.len();
    let act_len = act_chars.len();
    if exp_len == 0 {
        return false;
    }
    // Với chuỗi ngắn, bắt buộc khớp chính xác để bắt lỗi lặp/thiếu dù chỉ 1 ký tự (`hhaha` vs `haha`).
    if exp_len <= 64 {
        return false;
    }
    if act_len * 10 < exp_len * 9 || act_len * 4 > exp_len * 5 {
        return false;
    }
    let edge_len = 8.min(exp_len / 4);
    if edge_len == 0 || act_len < edge_len {
        return true;
    }
    let tail_ok = act_chars[act_len - edge_len..] == exp_chars[exp_len - edge_len..];
    if !tail_ok {
        return false;
    }
    let head_ok = act_chars[..edge_len] == exp_chars[..edge_len];
    if head_ok {
        return true;
    }
    // Dung thứ rich editor tự ẩn dấu Markdown đầu dòng (`#`, `-`, `*`, `>`) khi độ dài không tăng.
    if act_len <= exp_len {
        let stripped_exp: Vec<char> = exp_chars
            .iter()
            .copied()
            .skip_while(|c| matches!(c, '#' | '-' | '*' | '>'))
            .collect();
        if stripped_exp.len() >= edge_len && act_chars[..edge_len] == stripped_exp[..edge_len] {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangular_delay_stays_within_bounds() {
        let mut rng = SplitMix64::new(42);
        for _ in 0..100 {
            let v = sample_triangular_delay(20, 80, || rng.next_f64());
            assert!((20..=80).contains(&v));
        }
        assert_eq!(sample_triangular_delay(50, 50, || 0.5), 50);
    }

    #[test]
    fn jittered_offset_clamps_to_safe_inner_box() {
        let p_low = compute_jittered_target_offset(100.0, 40.0, || 0.0);
        let p_high = compute_jittered_target_offset(100.0, 40.0, || 1.0);
        assert!(p_low.x >= 20.0 && p_low.y >= 8.0);
        assert!(p_high.x <= 80.0 && p_high.y <= 32.0);
    }

    #[test]
    fn bezier_curve_ends_precisely_at_target() {
        let start = ClickPoint { x: 10.0, y: 20.0 };
        let end = ClickPoint { x: 250.0, y: 140.0 };
        let mut rng = SplitMix64::new(99);
        let pts = compute_quadratic_bezier_points(start, end, 6, || rng.next_f64());
        assert_eq!(pts.len(), 6);
        assert_eq!(pts.last().copied(), Some(end));
    }

    #[test]
    fn counts_newlines_with_early_exit() {
        assert_eq!(count_newlines_up_to("a\nb\nc\nd\ne", 3), 3);
        assert_eq!(count_newlines_up_to("no-newline", 10), 0);
    }

    #[test]
    fn composer_text_matches_ignores_editor_newlines_and_nbsp() {
        let expected = "Dòng một\nDòng hai\nDòng ba";
        let actual_quill = "Dòng\u{00a0}một\n\nDòng hai\n\nDòng ba\n";
        assert!(composer_text_matches(actual_quill, expected));
        assert!(composer_text_matches(
            "  Dòng một\u{200B}  \n\tDòng hai\u{FEFF}\nDòng ba ",
            expected
        ));
        assert!(!composer_text_matches("Dòng một", expected));
        assert!(!composer_text_matches("", expected));
        // Chặn tuyệt đối lỗi lặp/lệch ký tự đầu-cuối kiểu thẻ #33 trên Native WebView (`hhaha... .)h`).
        assert!(!composer_text_matches("hhaha, so fun", "haha, so fun"));
        let expected_33 = "haha, so fun\n\n(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick chứa đúng 1 cặp [[RESP]]...[[/RESP]] trên dòng riêng.)";
        let buggy_33 = "hhaha, so fun\n\n(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick chứa đúng 1 cặp [[RESP]]...[[/RESP]] trên dòng riêng.)h";
        assert!(!composer_text_matches(buggy_33, expected_33));
        // Chặn tuyệt đối cắt cụt và nhân đôi 2x trên Lexical.
        assert!(!composer_text_matches(&"x".repeat(25), &"x".repeat(606)));
        assert!(!composer_text_matches(&"x".repeat(75), &"x".repeat(606)));
        assert!(!composer_text_matches(&"x".repeat(1212), &"x".repeat(606)));
        assert!(!composer_text_matches(
            &"x".repeat(10351),
            &"x".repeat(5177)
        ));
    }

    #[test]
    fn composer_candidates_match_handles_virtualized_inner_text_truncation() {
        let lines: Vec<String> = (0..120)
            .map(|i| format!(".\\library\\msp-library\\MSP-Module-{i:03}\\build.gradle"))
            .collect();
        let expected = format!("[[RESULT]]\n{}\n[[/RESULT]]", lines.join("\n"));
        // Mô phỏng ProseMirror/Chromium chỉ render ~5KB cuối trong `innerText` nhưng `textContent` đủ nội dung
        // (không có `\n` giữa các thẻ `<p>`).
        let truncated_inner = format!("{}\n[[/RESULT]]", lines[lines.len() - 18..].join("\n"));
        let full_text_content = format!("[[RESULT]]{}[[/RESULT]]", lines.join(""));
        assert!(!composer_text_matches(&truncated_inner, &expected));
        assert!(composer_candidates_match(
            &truncated_inner,
            &full_text_content,
            &expected
        ));
        // Cả hai đều bị cắt cụt hoặc nhân đôi 2x -> vẫn phải từ chối.
        assert!(!composer_candidates_match(
            &truncated_inner,
            &truncated_inner,
            &expected
        ));
        let doubled = format!("{full_text_content}{full_text_content}");
        assert!(!composer_candidates_match(
            &truncated_inner,
            &doubled,
            &expected
        ));
    }

    #[test]
    fn scales_contenteditable_settle_wait_with_prompt_length() {
        assert_eq!(contenteditable_settle_wait_ms(80, 120), 80);
        assert_eq!(contenteditable_settle_wait_ms(80, 2_000), 80);
        assert_eq!(contenteditable_settle_wait_ms(80, 2_001), 200);
        assert_eq!(contenteditable_settle_wait_ms(100, 10_000), 220);
        assert_eq!(contenteditable_settle_wait_ms(100, 17_943), 360);
    }

    #[test]
    fn prioritizes_exec_command_for_prosemirror_and_paste_for_lexical() {
        assert_eq!(
            contenteditable_fallback_strategies("prosemirror")
                .first()
                .map(|s| s.0),
            Some("exec_command_insert")
        );
        assert_eq!(
            contenteditable_fallback_strategies("contenteditable")
                .first()
                .map(|s| s.0),
            Some("paste_event")
        );
        assert_eq!(
            contenteditable_fallback_strategies("quill")
                .first()
                .map(|s| s.0),
            Some("quill_fragment")
        );
    }
}
