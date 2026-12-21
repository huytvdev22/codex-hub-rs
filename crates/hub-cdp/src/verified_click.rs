//! Click có kiểm chứng post-condition ở mức `document` kèm timeout ngắn tường minh.
//!
//! Tuyệt đối không giữ RemoteObject handle dễ detach khi dropdown/menu tự đóng sau click,
//! và luôn đảm bảo phát `mouseReleased` sau mỗi `mousePressed`.

use crate::session::{CdpPageSession, MouseEventInput};
use crate::VerifiedClickPolicy;
use hub_core::HubError;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::time::{Duration, Instant};

/// Trạng thái post-condition do adapter/caller cung cấp trước và sau click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerifiedClickState {
    /// Post-condition đã đạt (không click lại).
    Satisfied,
    /// An toàn để thực hiện click / lặp lại click.
    Ready,
    /// Trạng thái mơ hồ hoặc không an toàn — dừng ngay lập tức.
    Unsafe,
}

/// Kết quả trả về của `VerifiedCdpClick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerifiedClickOutcome {
    AlreadySatisfied,
    Clicked { attempts: u8 },
}

/// Tọa độ click theo CSS pixel trong viewport của main frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClickPoint {
    pub x: f64,
    pub y: f64,
}

/// Trình thực thi click an toàn với hậu kiểm post-condition ở mức `document`.
pub struct VerifiedCdpClick;

impl VerifiedCdpClick {
    /// Click phần tử khớp CSS `selector` và xác minh bằng callback `read_state`.
    pub async fn click_selector<F, Fut>(
        session: &CdpPageSession,
        selector: &str,
        custom_offset: Option<ClickPoint>,
        policy: &VerifiedClickPolicy,
        read_state: F,
    ) -> Result<VerifiedClickOutcome, HubError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<VerifiedClickState, HubError>>,
    {
        let selector_json = serde_json::to_string(selector)
            .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;
        let resolver_expr = format!("document.querySelector({selector_json})");
        Self::click_element_expr(session, &resolver_expr, custom_offset, policy, read_state).await
    }

    /// Click phần tử trả về từ biểu thức JS `element_expr` (ví dụ `document.querySelector(...)`)
    /// mà không giữ handle DOM nào giữa các bước.
    pub async fn click_element_expr<F, Fut>(
        session: &CdpPageSession,
        element_expr: &str,
        custom_offset: Option<ClickPoint>,
        policy: &VerifiedClickPolicy,
        mut read_state: F,
    ) -> Result<VerifiedClickOutcome, HubError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<VerifiedClickState, HubError>>,
    {
        let max_attempts = policy.max_attempts.max(1);
        let post_timeout = Duration::from_millis(policy.post_condition_timeout_ms.max(50));
        let state_timeout = session
            .read_state_timeout()
            .min(post_timeout)
            .max(Duration::from_millis(100));
        let dispatch_timeout = session
            .read_state_timeout()
            .max(Duration::from_millis(3_500));

        let initial_state = bounded_read_state(&mut read_state, post_timeout).await?;
        match initial_state {
            VerifiedClickState::Satisfied => return Ok(VerifiedClickOutcome::AlreadySatisfied),
            VerifiedClickState::Unsafe => {
                return Err(HubError::Upstream(
                    "Trạng thái hành động không an toàn để click".to_string(),
                ));
            }
            VerifiedClickState::Ready => {}
        }

        let probe_script = build_click_point_probe_js(element_expr, custom_offset);
        let mut last_err = String::from("Không xác nhận được post-condition sau khi click");

        for attempt in 1..=max_attempts {
            let point: Option<ClickPoint> = session
                .eval_json(&probe_script, state_timeout)
                .await
                .map_err(|e| {
                HubError::Upstream(format!("Không đọc được tọa độ click an toàn: {e}"))
            })?;

            let Some(coords) = point else {
                last_err = "Phần tử đích không hiển thị, bị vô hiệu hóa hoặc bị che khuất".into();
                if attempt < max_attempts {
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    continue;
                }
                return Err(HubError::Upstream(last_err));
            };

            let before_move = bounded_read_state(&mut read_state, post_timeout).await?;
            match before_move {
                VerifiedClickState::Satisfied => {
                    return Ok(VerifiedClickOutcome::AlreadySatisfied);
                }
                VerifiedClickState::Unsafe => {
                    return Err(HubError::Upstream(
                        "Trạng thái thay đổi sang không an toàn trước mouseMoved".into(),
                    ));
                }
                VerifiedClickState::Ready => {}
            }

            if let Err(err) = session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mouseMoved",
                        x: coords.x,
                        y: coords.y,
                        button: "none",
                        buttons: 0,
                        click_count: 0,
                    },
                    dispatch_timeout,
                )
                .await
            {
                if matches!(err, HubError::BrowserIdleTimeout { .. }) && attempt < max_attempts {
                    last_err = err.to_string();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    continue;
                }
                return Err(err);
            }

            let after_move = bounded_read_state(&mut read_state, post_timeout).await?;
            match after_move {
                VerifiedClickState::Satisfied => {
                    return Ok(VerifiedClickOutcome::AlreadySatisfied);
                }
                VerifiedClickState::Unsafe => {
                    return Err(HubError::Upstream(
                        "Trạng thái thay đổi sang không an toàn sau mouseMoved".into(),
                    ));
                }
                VerifiedClickState::Ready => {}
            }

            // Kiểm tra lại tọa độ trước khi nhấn (phòng layout shift).
            let current_point: Option<ClickPoint> =
                session.eval_json(&probe_script, state_timeout).await?;
            let Some(final_coords) = current_point else {
                last_err = "Phần tử đích bị detach hoặc che khuất sau mouseMoved".into();
                if attempt < max_attempts {
                    continue;
                }
                return Err(HubError::Upstream(last_err));
            };
            if (final_coords.x - coords.x).abs() > 1.0 || (final_coords.y - coords.y).abs() > 1.0 {
                last_err = "Phần tử đích bị dịch chuyển trước khi click".into();
                if attempt < max_attempts {
                    continue;
                }
                return Err(HubError::Upstream(last_err));
            }

            // Luôn đảm bảo phát mouseReleased dù mousePressed bị lỗi giữa chừng.
            let press_res = session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mousePressed",
                        x: final_coords.x,
                        y: final_coords.y,
                        button: "left",
                        buttons: 1,
                        click_count: 1,
                    },
                    dispatch_timeout,
                )
                .await;
            let release_timeout = Duration::from_millis(1_500);
            let release_res = session
                .dispatch_mouse_event(
                    MouseEventInput {
                        event_type: "mouseReleased",
                        x: final_coords.x,
                        y: final_coords.y,
                        button: "left",
                        buttons: 0,
                        click_count: 1,
                    },
                    release_timeout,
                )
                .await;
            if let Err(err) = press_res {
                if matches!(err, HubError::BrowserIdleTimeout { .. }) && attempt < max_attempts {
                    last_err = err.to_string();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    continue;
                }
                return Err(err);
            }
            if let Err(err) = release_res {
                if matches!(err, HubError::BrowserIdleTimeout { .. }) && attempt < max_attempts {
                    last_err = err.to_string();
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    continue;
                }
                return Err(err);
            }

            let deadline = Instant::now() + post_timeout;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let step_timeout = remaining.max(Duration::from_millis(50));
                let state = bounded_read_state(&mut read_state, step_timeout).await?;
                match state {
                    VerifiedClickState::Satisfied => {
                        return Ok(VerifiedClickOutcome::Clicked { attempts: attempt });
                    }
                    VerifiedClickState::Unsafe => {
                        return Err(HubError::Upstream(
                            "Post-condition chuyển sang trạng thái không an toàn sau click".into(),
                        ));
                    }
                    VerifiedClickState::Ready => {}
                }
                if Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(75).min(remaining)).await;
            }

            last_err = format!(
                "Hết thời gian chờ ({}ms) nhưng post-condition vẫn chưa đạt ở lần thử {attempt}/{max_attempts}",
                policy.post_condition_timeout_ms
            );
        }

        Err(HubError::BrowserIdleTimeout {
            elapsed_ms: policy.post_condition_timeout_ms,
            message: last_err,
        })
    }
}

async fn bounded_read_state<F, Fut>(
    read_state: &mut F,
    timeout: Duration,
) -> Result<VerifiedClickState, HubError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<VerifiedClickState, HubError>>,
{
    tokio::time::timeout(timeout, read_state())
        .await
        .map_err(|_| HubError::BrowserIdleTimeout {
            elapsed_ms: timeout.as_millis() as u64,
            message: "read_state() quá hạn khi kiểm tra post-condition click".to_string(),
        })?
}

/// Tạo biểu thức JS an toàn tìm tọa độ tâm (hoặc offset tùy chỉnh) và kiểm tra `elementFromPoint`.
pub fn build_click_point_probe_js(element_expr: &str, custom_offset: Option<ClickPoint>) -> String {
    let offset_js = match custom_offset {
        Some(p) if p.x.is_finite() && p.y.is_finite() => {
            format!("{{ x: {}, y: {} }}", p.x, p.y)
        }
        _ => "null".to_string(),
    };

    format!(
        r#"(() => {{
  const el = ({element_expr});
  if (!el || !el.isConnected || window !== window.top) return null;
  if (el.closest(':disabled, [aria-disabled="true"], [inert]')) return null;
  const style = getComputedStyle(el);
  if (style.visibility !== 'visible' || style.display === 'none' || style.pointerEvents === 'none') return null;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  const clickPos = {offset_js};
  const useCustom = Boolean(
    clickPos &&
    Number.isFinite(clickPos.x) &&
    Number.isFinite(clickPos.y) &&
    clickPos.x > 0 &&
    clickPos.x < rect.width &&
    clickPos.y > 0 &&
    clickPos.y < rect.height
  );
  const x = useCustom ? rect.left + clickPos.x : rect.left + rect.width / 2;
  const y = useCustom ? rect.top + clickPos.y : rect.top + rect.height / 2;
  if (!Number.isFinite(x) || !Number.isFinite(y) || x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) {{
    return null;
  }}
  const hit = document.elementFromPoint(x, y);
  if (!hit || (hit !== el && !el.contains(hit))) return null;
  return {{ x, y }};
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_script_checks_visibility_viewport_and_hit_target() {
        let js = build_click_point_probe_js(
            r##"document.querySelector("#btn")"##,
            Some(ClickPoint { x: 10.5, y: 8.0 }),
        );
        assert!(js.contains("document.elementFromPoint(x, y)"));
        assert!(js.contains("aria-disabled"));
        assert!(js.contains("pointerEvents"));
        assert!(js.contains("x: 10.5, y: 8"));
    }

    #[test]
    fn probe_script_defaults_to_center_when_no_offset() {
        let js = build_click_point_probe_js("document.querySelector('.item')", None);
        assert!(js.contains("const clickPos = null;"));
    }
}
