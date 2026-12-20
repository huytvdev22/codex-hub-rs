//! Theo dõi request sinh nội dung đang bay / đã hoàn tất qua sự kiện CDP `Network.*`.

use crate::connection::CdpEvent;
use hub_core::HubError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, Notify};
use tokio::task::JoinHandle;

/// Ảnh chụp trạng thái các request được theo dõi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetworkTrackerSnapshot {
    pub in_flight_count: usize,
    pub completed_count: u64,
    pub failed_count: u64,
    pub total_seen: u64,
    pub last_activity_ms: Option<u64>,
}

#[derive(Default)]
struct TrackerState {
    in_flight: HashSet<String>,
    completed_count: u64,
    failed_count: u64,
    total_seen: u64,
    last_activity_ms: Option<u64>,
}

impl TrackerState {
    fn snapshot(&self) -> NetworkTrackerSnapshot {
        NetworkTrackerSnapshot {
            in_flight_count: self.in_flight.len(),
            completed_count: self.completed_count,
            failed_count: self.failed_count,
            total_seen: self.total_seen,
            last_activity_ms: self.last_activity_ms,
        }
    }

    fn apply_event(
        &mut self,
        event: &CdpEvent,
        session_filter: Option<&str>,
        url_patterns: &[String],
        now_ms: u64,
    ) -> bool {
        if let Some(expected_sid) = session_filter {
            if event.session_id.as_deref() != Some(expected_sid) {
                return false;
            }
        }

        let request_id = event
            .params
            .get("requestId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if request_id.is_empty() {
            return false;
        }

        match event.method.as_str() {
            "Network.requestWillBeSent" => {
                let url = event
                    .params
                    .get("request")
                    .and_then(|r| r.get("url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !matches_url_patterns(url, url_patterns) {
                    return false;
                }
                if self.in_flight.insert(request_id.to_string()) {
                    self.total_seen += 1;
                }
                self.last_activity_ms = Some(now_ms);
                true
            }
            "Network.responseReceived" => {
                if !self.in_flight.contains(request_id) {
                    return false;
                }
                self.last_activity_ms = Some(now_ms);
                true
            }
            "Network.loadingFinished" => {
                if !self.in_flight.remove(request_id) {
                    return false;
                }
                self.completed_count += 1;
                self.last_activity_ms = Some(now_ms);
                true
            }
            "Network.loadingFailed" => {
                if !self.in_flight.remove(request_id) {
                    return false;
                }
                self.failed_count += 1;
                self.last_activity_ms = Some(now_ms);
                true
            }
            _ => false,
        }
    }
}

fn matches_url_patterns(url: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return true;
    }
    patterns.iter().any(|p| url.contains(p.as_str()))
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Theo dõi lifecycle các request sinh nội dung (ví dụ `StreamGenerate`) trên một tab CDP.
pub struct GenerationNetworkTracker {
    state: Arc<Mutex<TrackerState>>,
    notify: Arc<Notify>,
    task: JoinHandle<()>,
}

impl GenerationNetworkTracker {
    /// Tạo tracker từ luồng broadcast của `CdpConnection`.
    /// Nếu `url_patterns` rỗng, tracker theo dõi mọi request có phát `Network.requestWillBeSent`.
    pub fn start(
        mut rx: broadcast::Receiver<CdpEvent>,
        session_id: Option<String>,
        url_patterns: Vec<String>,
    ) -> Self {
        let state = Arc::new(Mutex::new(TrackerState::default()));
        let notify = Arc::new(Notify::new());
        let task_state = Arc::clone(&state);
        let task_notify = Arc::clone(&notify);

        let task = tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let changed = task_state
                            .lock()
                            .map(|mut st| {
                                st.apply_event(
                                    &event,
                                    session_id.as_deref(),
                                    &url_patterns,
                                    unix_now_ms(),
                                )
                            })
                            .unwrap_or(false);
                        if changed {
                            task_notify.notify_waiters();
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Self {
            state,
            notify,
            task,
        }
    }

    pub fn snapshot(&self) -> NetworkTrackerSnapshot {
        match self.state.lock() {
            Ok(st) => st.snapshot(),
            Err(p) => p.into_inner().snapshot(),
        }
    }

    pub fn has_in_flight(&self) -> bool {
        self.snapshot().in_flight_count > 0
    }

    /// Chờ cho tới khi phát hiện request khớp đầu tiên (tối thiểu `total_seen >= 1`).
    pub async fn wait_for_first_request(&self, timeout: Duration) -> Result<(), HubError> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.snapshot().total_seen > 0 {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: timeout.as_millis() as u64,
                    message: "Không thấy request sinh nội dung nào khởi phát".to_string(),
                });
            }
            let _ = tokio::time::timeout(remaining, self.notify.notified()).await;
        }
    }

    /// Chờ cho tới khi đã có ít nhất 1 request được ghi nhận, không còn request in-flight,
    /// và yên tĩnh đủ `quiet_window`.
    pub async fn wait_for_idle(
        &self,
        quiet_window: Duration,
        timeout: Duration,
    ) -> Result<NetworkTrackerSnapshot, HubError> {
        let deadline = Instant::now() + timeout;
        let mut idle_since: Option<Instant> = None;

        loop {
            let snap = self.snapshot();
            if snap.total_seen > 0 && snap.in_flight_count == 0 {
                let since = *idle_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= quiet_window {
                    return Ok(snap);
                }
                let wait_left = quiet_window.saturating_sub(since.elapsed());
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    return Ok(snap);
                }
                let _ = tokio::time::timeout(wait_left.min(rem), self.notify.notified()).await;
                continue;
            }

            idle_since = None;
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(HubError::BrowserIdleTimeout {
                    elapsed_ms: timeout.as_millis() as u64,
                    message: format!(
                        "Quá thời gian chờ request mạng hoàn tất (in_flight={}, completed={}, failed={})",
                        snap.in_flight_count, snap.completed_count, snap.failed_count
                    ),
                });
            }
            let _ =
                tokio::time::timeout(rem.min(Duration::from_millis(100)), self.notify.notified())
                    .await;
        }
    }
}

impl Drop for GenerationNetworkTracker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn tracks_in_flight_completion_and_waits_for_idle() {
        let (tx, rx) = broadcast::channel(16);
        let tracker =
            GenerationNetworkTracker::start(rx, Some("s1".into()), vec!["/api/generate".into()]);

        // Sự kiện khác pattern hoặc khác session phải bị bỏ qua.
        tx.send(CdpEvent {
            method: "Network.requestWillBeSent".into(),
            session_id: Some("s1".into()),
            params: json!({ "requestId": "other", "request": { "url": "http://127.0.0.1/static.js" } }),
        })
        .expect("send");
        tx.send(CdpEvent {
            method: "Network.requestWillBeSent".into(),
            session_id: Some("s2".into()),
            params: json!({ "requestId": "other2", "request": { "url": "http://127.0.0.1/api/generate" } }),
        })
        .expect("send");

        // Request hợp lệ.
        tx.send(CdpEvent {
            method: "Network.requestWillBeSent".into(),
            session_id: Some("s1".into()),
            params: json!({ "requestId": "req-1", "request": { "url": "http://127.0.0.1/api/generate" } }),
        })
        .expect("send");
        tracker
            .wait_for_first_request(Duration::from_secs(1))
            .await
            .expect("first request");
        assert!(tracker.has_in_flight());

        tx.send(CdpEvent {
            method: "Network.loadingFinished".into(),
            session_id: Some("s1".into()),
            params: json!({ "requestId": "req-1" }),
        })
        .expect("send");

        let snap = tracker
            .wait_for_idle(Duration::from_millis(20), Duration::from_secs(1))
            .await
            .expect("idle");
        assert_eq!(snap.total_seen, 1);
        assert_eq!(snap.completed_count, 1);
        assert_eq!(snap.failed_count, 0);
        assert_eq!(snap.in_flight_count, 0);
    }

    #[test]
    fn counts_failed_requests() {
        let mut st = TrackerState::default();
        let patterns = vec!["StreamGenerate".to_string()];
        st.apply_event(
            &CdpEvent {
                method: "Network.requestWillBeSent".into(),
                session_id: None,
                params: json!({ "requestId": "r1", "request": { "url": "https://example.test/StreamGenerate" } }),
            },
            None,
            &patterns,
            100,
        );
        st.apply_event(
            &CdpEvent {
                method: "Network.loadingFailed".into(),
                session_id: None,
                params: json!({ "requestId": "r1" }),
            },
            None,
            &patterns,
            200,
        );
        let snap = st.snapshot();
        assert_eq!(snap.total_seen, 1);
        assert_eq!(snap.failed_count, 1);
        assert_eq!(snap.in_flight_count, 0);
        assert_eq!(snap.last_activity_ms, Some(200));
    }
}
