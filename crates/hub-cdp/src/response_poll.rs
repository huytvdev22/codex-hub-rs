//! Tầng điều phối polling DOM dùng chung (Template Method nhẹ theo hướng Composition)
//! cho các Web AI adapter: kiểm tra timeout kèm snapshot DOM, chống nuốt lỗi `eval_value`,
//! nhận diện tin mới đa tín hiệu, cảnh báo kẹt `is_new=false` và tự chốt khi nút Copy đã hiện.

use crate::CdpPageSession;
use hub_core::HubError;
use serde_json::Value;
use std::future::Future;
use std::time::{Duration, Instant};

/// Ảnh chụp baseline của DOM trước khi gửi prompt.
/// Lưu ý: giữ `assistant_count` là số node thô để khớp với các hàm `submit_*_prompt_verified`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomTurnBaseline {
    pub assistant_count: usize,
    pub non_empty_assistant_count: usize,
    pub assistant_turn_count: usize,
    pub user_count: usize,
    pub last_assistant_message_id: String,
    pub last_turn_id: String,
    pub last_assistant_text_sig: String,
}

/// Trạng thái tiến triển của DOM ở một nhịp poll để đối chiếu với `DomTurnBaseline`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DomTurnProgress<'a> {
    pub count: usize,
    pub non_empty_count: usize,
    pub turn_count: usize,
    pub user_count: usize,
    pub last_msg_id: &'a str,
    pub last_turn_id: &'a str,
    pub last_text_sig: &'a str,
}

/// Nhận diện tin nhắn trợ lý mới qua 6 tín hiệu độc lập (chống kẹt khi DOM ảo hóa/gộp node
/// hoặc xuất hiện node rỗng ở cuối DOM, đồng thời tránh đọc lặp tin cũ).
pub fn is_new_assistant_response(cur: &DomTurnProgress<'_>, base: &DomTurnBaseline) -> bool {
    if cur.count > base.assistant_count {
        return true;
    }
    if cur.non_empty_count > base.non_empty_assistant_count {
        return true;
    }
    if cur.turn_count > base.assistant_turn_count {
        return true;
    }
    if !cur.last_msg_id.is_empty() && cur.last_msg_id != base.last_assistant_message_id {
        return true;
    }
    if !cur.last_turn_id.is_empty() && cur.last_turn_id != base.last_turn_id {
        return true;
    }
    cur.non_empty_count > 0
        && !cur.last_text_sig.is_empty()
        && cur.last_text_sig != base.last_assistant_text_sig
        && (cur.user_count > base.user_count || !base.last_assistant_text_sig.is_empty())
}

/// Cấu hình cho vòng lặp `poll_dom_response`.
#[derive(Debug, Clone)]
pub struct DomPollConfig {
    pub provider_label: &'static str,
    pub profile_id: String,
    pub turn_start: Instant,
    pub hard_timeout: Duration,
    pub idle_timeout: Duration,
    pub no_start_timeout: Option<Duration>,
    pub no_start_message: Option<String>,
    pub poll_interval: Duration,
    pub max_consecutive_eval_errors: u32,
    pub stale_generating_with_copy_timeout: Option<Duration>,
    pub stuck_not_new_warn_after: Duration,
}

impl DomPollConfig {
    pub fn new(
        provider_label: &'static str,
        profile_id: impl Into<String>,
        turn_start: Instant,
        hard_timeout: Duration,
        idle_timeout: Duration,
    ) -> Self {
        Self {
            provider_label,
            profile_id: profile_id.into(),
            turn_start,
            hard_timeout,
            idle_timeout,
            no_start_timeout: None,
            no_start_message: None,
            poll_interval: Duration::from_millis(250),
            max_consecutive_eval_errors: 3,
            stale_generating_with_copy_timeout: None,
            stuck_not_new_warn_after: Duration::from_secs(15),
        }
    }
}

/// Gợi ý trạng thái từ nhịp poll trước (ví dụ để chỉ cuộn xuống đáy khi cần).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomPollLoopHints {
    pub last_len: usize,
    pub last_was_generating: bool,
    pub last_len_changed: bool,
}

impl Default for DomPollLoopHints {
    fn default() -> Self {
        Self {
            last_len: 0,
            last_was_generating: true,
            last_len_changed: true,
        }
    }
}

/// Kết quả một nhịp đọc DOM hợp lệ trả vào `DomPollStateMachine`.
#[derive(Debug, Clone)]
pub struct DomPollStep<T> {
    pub is_new: bool,
    pub generating: bool,
    pub text_len: usize,
    pub extra_activity_metric: usize,
    pub has_copy_action: bool,
    pub can_finalize: bool,
    pub required_stable_cycles: u32,
    pub payload: T,
    pub diag: String,
}

/// Kết cục của một lần probe DOM.
#[derive(Debug)]
pub enum DomPollProbeOutcome<T> {
    Sample(DomPollStep<T>),
    TransientError(HubError),
    FatalError(HubError),
}

/// Quyết định của `DomPollStateMachine` sau mỗi nhịp.
#[derive(Debug)]
pub enum DomPollDecision<T> {
    Continue,
    Done(T),
    Fail(HubError),
}

/// Phân loại lỗi khi gọi `eval_poll_json_object`.
#[derive(Debug)]
pub enum EvalPollError {
    Closed(HubError),
    Transient(HubError),
}

/// Đọc object JSON từ DOM; coi mọi giá trị khác object (như `null`) là lỗi tạm thời để tránh treo im 180s.
pub async fn eval_poll_json_object(
    session: &CdpPageSession,
    js: &str,
    timeout: Duration,
    provider_label: &str,
) -> Result<Value, EvalPollError> {
    match session.eval_value(js, timeout).await {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err(EvalPollError::Transient(HubError::Upstream(format!(
            "{provider_label} poll DOM trả về dữ liệu rỗng/không phải object."
        )))),
        Err(err) => {
            if session.is_closed() {
                Err(EvalPollError::Closed(HubError::Upstream(format!(
                    "Cửa sổ/phiên trình duyệt {provider_label} đã bị đóng giữa chừng."
                ))))
            } else {
                Err(EvalPollError::Transient(err))
            }
        }
    }
}

/// State machine thuần (có thể test xác định bằng `Instant` giả lập).
pub struct DomPollStateMachine {
    config: DomPollConfig,
    poll_started: Instant,
    last_activity: Instant,
    last_len: usize,
    last_extra_metric: usize,
    last_was_generating: bool,
    last_len_changed: bool,
    stable_cycles: u32,
    consecutive_eval_errors: u32,
    first_response_seen: bool,
    quiet_with_copy_since: Option<Instant>,
    stuck_not_new_since: Option<Instant>,
    warned_stuck_not_new: bool,
    last_poll_diag: String,
}

impl DomPollStateMachine {
    pub fn new(config: DomPollConfig, now: Instant) -> Self {
        Self {
            config,
            poll_started: now,
            last_activity: now,
            last_len: 0,
            last_extra_metric: 0,
            last_was_generating: true,
            last_len_changed: true,
            stable_cycles: 0,
            consecutive_eval_errors: 0,
            first_response_seen: false,
            quiet_with_copy_since: None,
            stuck_not_new_since: None,
            warned_stuck_not_new: false,
            last_poll_diag: String::from("no_valid_poll_yet"),
        }
    }

    pub fn hints(&self) -> DomPollLoopHints {
        DomPollLoopHints {
            last_len: self.last_len,
            last_was_generating: self.last_was_generating,
            last_len_changed: self.last_len_changed,
        }
    }

    pub fn check_timeouts(&self, now: Instant) -> Option<HubError> {
        let hard_elapsed = now.saturating_duration_since(self.config.turn_start);
        if hard_elapsed >= self.config.hard_timeout {
            tracing::warn!(
                provider = self.config.provider_label,
                profile_id = %self.config.profile_id,
                elapsed_ms = hard_elapsed.as_millis() as u64,
                last_poll_diag = %self.last_poll_diag,
                "DOM poll hard timeout"
            );
            return Some(HubError::BrowserHardTimeout {
                elapsed_ms: hard_elapsed.as_millis() as u64,
                message: format!(
                    "Quá thời gian tối đa chờ {} phản hồi ({}).",
                    self.config.provider_label, self.last_poll_diag
                ),
            });
        }

        if let Some(no_start) = self.config.no_start_timeout {
            let poll_elapsed = now.saturating_duration_since(self.poll_started);
            if !self.first_response_seen && poll_elapsed >= no_start {
                let base_msg = self.config.no_start_message.clone().unwrap_or_else(|| {
                    format!(
                        "{} không bắt đầu sinh phản hồi sau {} giây.",
                        self.config.provider_label,
                        no_start.as_secs()
                    )
                });
                tracing::warn!(
                    provider = self.config.provider_label,
                    profile_id = %self.config.profile_id,
                    elapsed_ms = poll_elapsed.as_millis() as u64,
                    last_poll_diag = %self.last_poll_diag,
                    "DOM poll no-start timeout"
                );
                return Some(HubError::BrowserIdleTimeout {
                    elapsed_ms: poll_elapsed.as_millis() as u64,
                    message: format!("{base_msg} ({})", self.last_poll_diag),
                });
            }
        }

        let idle_elapsed = now.saturating_duration_since(self.last_activity);
        if idle_elapsed >= self.config.idle_timeout {
            tracing::warn!(
                provider = self.config.provider_label,
                profile_id = %self.config.profile_id,
                elapsed_ms = idle_elapsed.as_millis() as u64,
                last_poll_diag = %self.last_poll_diag,
                "DOM poll idle timeout"
            );
            return Some(HubError::BrowserIdleTimeout {
                elapsed_ms: idle_elapsed.as_millis() as u64,
                message: format!(
                    "{} ngừng cập nhật quá thời gian chờ ({}).",
                    self.config.provider_label, self.last_poll_diag
                ),
            });
        }

        None
    }

    pub fn on_probe<T>(
        &mut self,
        now: Instant,
        outcome: DomPollProbeOutcome<T>,
    ) -> DomPollDecision<T> {
        let step = match outcome {
            DomPollProbeOutcome::Sample(s) => {
                self.consecutive_eval_errors = 0;
                s
            }
            DomPollProbeOutcome::TransientError(err) => {
                self.consecutive_eval_errors = self.consecutive_eval_errors.saturating_add(1);
                if self.consecutive_eval_errors >= self.config.max_consecutive_eval_errors.max(1) {
                    return DomPollDecision::Fail(err);
                }
                return DomPollDecision::Continue;
            }
            DomPollProbeOutcome::FatalError(err) => return DomPollDecision::Fail(err),
        };

        self.last_poll_diag = step.diag;
        if step.is_new && step.text_len > 0 {
            self.first_response_seen = true;
        }

        let len_changed = step.text_len != self.last_len;
        let extra_changed = step.extra_activity_metric != self.last_extra_metric;
        self.last_was_generating = step.generating;
        self.last_len_changed = len_changed;

        // Nếu đã có tin mới, có nút Copy và nội dung đứng yên (không đổi độ dài/thought)
        // suốt `stale_generating_with_copy_timeout`, chốt luôn kể cả khi nút Stop bị kẹt trên DOM.
        if step.is_new
            && step.text_len > 0
            && step.has_copy_action
            && step.can_finalize
            && !len_changed
            && !extra_changed
        {
            let since = *self.quiet_with_copy_since.get_or_insert(now);
            if let Some(limit) = self.config.stale_generating_with_copy_timeout {
                if now.saturating_duration_since(since) >= limit {
                    tracing::info!(
                        provider = self.config.provider_label,
                        profile_id = %self.config.profile_id,
                        elapsed_ms = now.saturating_duration_since(since).as_millis() as u64,
                        last_poll_diag = %self.last_poll_diag,
                        "Tự chốt câu trả lời vì nút Copy đã hiện và nội dung đứng yên"
                    );
                    return DomPollDecision::Done(step.payload);
                }
            }
        } else {
            self.quiet_with_copy_since = None;
        }

        if step.generating || len_changed || extra_changed {
            self.last_activity = now;
            self.last_len = step.text_len;
            self.last_extra_metric = step.extra_activity_metric;
            self.stable_cycles = 0;
            self.stuck_not_new_since = None;
            self.warned_stuck_not_new = false;
            return DomPollDecision::Continue;
        }

        if step.is_new && step.text_len > 0 && step.can_finalize {
            self.stuck_not_new_since = None;
            self.warned_stuck_not_new = false;
            self.stable_cycles = self.stable_cycles.saturating_add(1);
            if self.stable_cycles >= step.required_stable_cycles.max(1) {
                return DomPollDecision::Done(step.payload);
            }
            return DomPollDecision::Continue;
        }

        if step.text_len > 0 && !step.is_new {
            let since = *self.stuck_not_new_since.get_or_insert(now);
            if !self.warned_stuck_not_new
                && now.saturating_duration_since(since) >= self.config.stuck_not_new_warn_after
            {
                self.warned_stuck_not_new = true;
                tracing::warn!(
                    provider = self.config.provider_label,
                    profile_id = %self.config.profile_id,
                    last_poll_diag = %self.last_poll_diag,
                    "DOM đã có nội dung đứng yên nhưng is_new=false"
                );
            }
        } else {
            self.stuck_not_new_since = None;
            self.warned_stuck_not_new = false;
        }

        DomPollDecision::Continue
    }
}

/// Vòng lặp polling DOM dùng chung cho mọi Web AI adapter (không bao gồm Gemini có NetworkTracker riêng).
pub async fn poll_dom_response<T, F, Fut>(
    session: &CdpPageSession,
    config: DomPollConfig,
    mut probe: F,
) -> Result<T, HubError>
where
    F: FnMut(DomPollLoopHints) -> Fut,
    Fut: Future<Output = DomPollProbeOutcome<T>>,
{
    let provider_label = config.provider_label;
    let poll_interval = config.poll_interval;
    let mut sm = DomPollStateMachine::new(config, Instant::now());

    loop {
        let now = Instant::now();
        if let Some(err) = sm.check_timeouts(now) {
            return Err(err);
        }
        if session.is_closed() {
            return Err(HubError::Upstream(format!(
                "Cửa sổ/phiên trình duyệt {provider_label} đã bị đóng giữa chừng."
            )));
        }
        let outcome = probe(sm.hints()).await;
        match sm.on_probe(Instant::now(), outcome) {
            DomPollDecision::Done(payload) => return Ok(payload),
            DomPollDecision::Fail(err) => return Err(err),
            DomPollDecision::Continue => tokio::time::sleep(poll_interval).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_step(
        is_new: bool,
        generating: bool,
        text_len: usize,
        has_copy_action: bool,
        required_stable_cycles: u32,
    ) -> DomPollStep<&'static str> {
        DomPollStep {
            is_new,
            generating,
            text_len,
            extra_activity_metric: 0,
            has_copy_action,
            can_finalize: true,
            required_stable_cycles,
            payload: "ok",
            diag: format!(
                "isNew={is_new}, gen={generating}, len={text_len}, copy={has_copy_action}"
            ),
        }
    }

    fn base_config(start: Instant) -> DomPollConfig {
        DomPollConfig::new(
            "TestAI",
            "p1",
            start,
            Duration::from_secs(60),
            Duration::from_secs(10),
        )
    }

    #[test]
    fn recognizes_new_response_across_all_six_signals() {
        let base = DomTurnBaseline {
            assistant_count: 1,
            non_empty_assistant_count: 1,
            assistant_turn_count: 1,
            user_count: 1,
            last_assistant_message_id: "m1".into(),
            last_turn_id: "t1".into(),
            last_assistant_text_sig: "10:old:text".into(),
        };

        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 2,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "m1",
                last_turn_id: "t1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 2,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "m1",
                last_turn_id: "t1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 2,
                user_count: 1,
                last_msg_id: "m1",
                last_turn_id: "t1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "m2",
                last_turn_id: "t1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "m1",
                last_turn_id: "t2",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "",
                last_turn_id: "",
                last_text_sig: "20:new:reply",
            },
            &DomTurnBaseline {
                assistant_count: 1,
                non_empty_assistant_count: 1,
                assistant_turn_count: 1,
                user_count: 1,
                last_assistant_message_id: String::new(),
                last_turn_id: String::new(),
                last_assistant_text_sig: "10:old:text".into(),
            }
        ));
        assert!(!is_new_assistant_response(
            &DomTurnProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "m1",
                last_turn_id: "t1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
    }

    #[test]
    fn finalizes_after_required_stable_cycles() {
        let t0 = Instant::now();
        let mut sm = DomPollStateMachine::new(base_config(t0), t0);
        assert!(matches!(
            sm.on_probe(
                t0,
                DomPollProbeOutcome::Sample(sample_step(true, false, 42, true, 2))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_millis(250),
                DomPollProbeOutcome::Sample(sample_step(true, false, 42, true, 2))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_millis(500),
                DomPollProbeOutcome::Sample(sample_step(true, false, 42, true, 2))
            ),
            DomPollDecision::Done("ok")
        ));
    }

    #[test]
    fn transient_errors_preserve_state_and_fail_after_limit() {
        let t0 = Instant::now();
        let mut sm = DomPollStateMachine::new(base_config(t0), t0);
        assert!(matches!(
            sm.on_probe(
                t0,
                DomPollProbeOutcome::Sample(sample_step(true, false, 100, false, 2))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_millis(250),
                DomPollProbeOutcome::<&str>::TransientError(HubError::Upstream("null".into()))
            ),
            DomPollDecision::Continue
        ));
        assert_eq!(sm.hints().last_len, 100);
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_millis(500),
                DomPollProbeOutcome::<&str>::TransientError(HubError::Upstream("null".into()))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_millis(750),
                DomPollProbeOutcome::<&str>::TransientError(HubError::Upstream("null".into()))
            ),
            DomPollDecision::Fail(HubError::Upstream(_))
        ));
    }

    #[test]
    fn fatal_error_returns_immediately() {
        let t0 = Instant::now();
        let mut sm = DomPollStateMachine::new(base_config(t0), t0);
        assert!(matches!(
            sm.on_probe(
                t0,
                DomPollProbeOutcome::<&str>::FatalError(HubError::InvalidRequest("bad".into()))
            ),
            DomPollDecision::Fail(HubError::InvalidRequest(_))
        ));
    }

    #[test]
    fn stale_generating_with_copy_settles_after_timeout() {
        let t0 = Instant::now();
        let mut cfg = base_config(t0);
        cfg.stale_generating_with_copy_timeout = Some(Duration::from_secs(6));
        let mut sm = DomPollStateMachine::new(cfg, t0);
        assert!(matches!(
            sm.on_probe(
                t0,
                DomPollProbeOutcome::Sample(sample_step(true, true, 50, true, 2))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_secs(1),
                DomPollProbeOutcome::Sample(sample_step(true, true, 50, true, 2))
            ),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_secs(7),
                DomPollProbeOutcome::Sample(sample_step(true, true, 50, true, 2))
            ),
            DomPollDecision::Done("ok")
        ));
    }

    #[test]
    fn respects_can_finalize_and_extra_activity_metric() {
        let t0 = Instant::now();
        let mut sm = DomPollStateMachine::new(base_config(t0), t0);
        let mut step = sample_step(true, false, 80, false, 2);
        step.can_finalize = false;
        assert!(matches!(
            sm.on_probe(t0, DomPollProbeOutcome::Sample(step.clone())),
            DomPollDecision::Continue
        ));
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_secs(1),
                DomPollProbeOutcome::Sample(step.clone())
            ),
            DomPollDecision::Continue
        ));
        // Đổi thought_len (extra_activity_metric) phải reset last_activity & stable_cycles
        step.can_finalize = true;
        step.extra_activity_metric = 15;
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_secs(8),
                DomPollProbeOutcome::Sample(step.clone())
            ),
            DomPollDecision::Continue
        ));
        assert!(sm.check_timeouts(t0 + Duration::from_secs(12)).is_none());
    }

    #[test]
    fn idle_hard_and_no_start_timeouts_include_diag() {
        let t0 = Instant::now();
        let mut cfg = base_config(t0);
        cfg.no_start_timeout = Some(Duration::from_secs(5));
        let mut sm = DomPollStateMachine::new(cfg, t0);
        assert!(matches!(
            sm.on_probe(
                t0,
                DomPollProbeOutcome::Sample(sample_step(false, false, 0, false, 2))
            ),
            DomPollDecision::Continue
        ));
        let err = sm
            .check_timeouts(t0 + Duration::from_secs(5))
            .expect("no-start timeout expected");
        assert!(err.to_string().contains("isNew=false"), "err={err}");

        let mut sm2 = DomPollStateMachine::new(base_config(t0), t0);
        let _ = sm2.on_probe(
            t0,
            DomPollProbeOutcome::Sample(sample_step(true, false, 10, false, 2)),
        );
        let idle_err = sm2
            .check_timeouts(t0 + Duration::from_secs(10))
            .expect("idle timeout expected");
        assert!(idle_err.to_string().contains("len=10"), "err={idle_err}");
        let hard_err = sm2
            .check_timeouts(t0 + Duration::from_secs(60))
            .expect("hard timeout expected");
        assert!(matches!(hard_err, HubError::BrowserHardTimeout { .. }));
    }

    #[test]
    fn stale_generating_does_not_reset_when_copy_absent() {
        let t0 = Instant::now();
        let mut cfg = base_config(t0);
        cfg.stale_generating_with_copy_timeout = Some(Duration::from_secs(6));
        let mut sm = DomPollStateMachine::new(cfg, t0);
        let _ = sm.on_probe(
            t0,
            DomPollProbeOutcome::Sample(sample_step(true, true, 50, false, 2)),
        );
        assert!(matches!(
            sm.on_probe(
                t0 + Duration::from_secs(8),
                DomPollProbeOutcome::Sample(sample_step(true, true, 50, false, 2))
            ),
            DomPollDecision::Continue
        ));
    }

    #[test]
    fn tracks_stuck_not_new_warning_state_once() {
        let t0 = Instant::now();
        let mut sm = DomPollStateMachine::new(base_config(t0), t0);
        // Nhịp 1 cập nhật last_len từ 0 -> 30
        let _ = sm.on_probe(
            t0,
            DomPollProbeOutcome::Sample(sample_step(false, false, 30, false, 2)),
        );
        // Nhịp 2 độ dài đứng yên bắt đầu đếm stuck_not_new_since
        let _ = sm.on_probe(
            t0 + Duration::from_secs(1),
            DomPollProbeOutcome::Sample(sample_step(false, false, 30, false, 2)),
        );
        assert!(!sm.warned_stuck_not_new);
        let _ = sm.on_probe(
            t0 + Duration::from_secs(17),
            DomPollProbeOutcome::Sample(sample_step(false, false, 30, false, 2)),
        );
        assert!(sm.warned_stuck_not_new);
    }
}
