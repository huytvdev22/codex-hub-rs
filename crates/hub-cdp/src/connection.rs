//! Kết nối WebSocket CDP bất đồng bộ thuần Tokio với kiểm soát lifecycle, timeout và multiplexing.

use futures_util::{SinkExt, StreamExt};
use hub_core::HubError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

const EVENT_CHANNEL_CAPACITY: usize = 512;
const OUTBOUND_CHANNEL_CAPACITY: usize = 256;

/// Sự kiện CDP được trình duyệt đẩy xuống.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdpEvent {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

type PendingResult = Result<Value, HubError>;
type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<PendingResult>>>>;

struct PendingGuard {
    id: u64,
    pending: PendingMap,
    disarmed: bool,
}

impl PendingGuard {
    fn new(id: u64, pending: PendingMap) -> Self {
        Self {
            id,
            pending,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&self.id);
            }
        }
    }
}

struct CdpConnectionInner {
    ws_url: String,
    next_id: AtomicU64,
    closed: AtomicBool,
    outbound_tx: mpsc::Sender<String>,
    pending: PendingMap,
    events_tx: broadcast::Sender<CdpEvent>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl CdpConnectionInner {
    fn fail_all_pending(&self, reason: &str) {
        self.closed.store(true, Ordering::SeqCst);
        let senders: Vec<oneshot::Sender<PendingResult>> = match self.pending.lock() {
            Ok(mut map) => map.drain().map(|(_, tx)| tx).collect(),
            Err(poisoned) => poisoned.into_inner().drain().map(|(_, tx)| tx).collect(),
        };
        for tx in senders {
            let _ = tx.send(Err(HubError::Upstream(reason.to_string())));
        }
    }

    fn abort_tasks(&self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            for handle in tasks.drain(..) {
                handle.abort();
            }
        }
    }
}

impl Drop for CdpConnectionInner {
    fn drop(&mut self) {
        self.fail_all_pending("Kết nối CDP đã bị đóng");
        self.abort_tasks();
    }
}

/// Kết nối WebSocket CDP (dùng chung cho cả Browser WS lẫn Page WS trực tiếp).
#[derive(Clone)]
pub struct CdpConnection {
    inner: Arc<CdpConnectionInner>,
}

impl std::fmt::Debug for CdpConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpConnection")
            .field("ws_url", &self.inner.ws_url)
            .field("closed", &self.inner.closed.load(Ordering::Relaxed))
            .finish()
    }
}

impl CdpConnection {
    /// Mở kết nối WebSocket tới địa chỉ CDP `ws://127.0.0.1:<port>/devtools/...`.
    pub async fn connect(ws_url: &str, connect_timeout: Duration) -> Result<Self, HubError> {
        let trimmed = ws_url.trim();
        if trimmed.is_empty() {
            return Err(HubError::InvalidRequest(
                "CDP WebSocket URL không được để trống".to_string(),
            ));
        }

        let (ws_stream, _) = tokio::time::timeout(connect_timeout, connect_async(trimmed))
            .await
            .map_err(|_| HubError::BrowserIdleTimeout {
                elapsed_ms: connect_timeout.as_millis() as u64,
                message: format!("Quá thời gian kết nối CDP tới {trimmed}"),
            })?
            .map_err(|e| HubError::Upstream(format!("Không kết nối được CDP ({trimmed}): {e}")))?;

        let (mut sink, mut stream) = ws_stream.split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(OUTBOUND_CHANNEL_CAPACITY);
        let (events_tx, _) = broadcast::channel::<CdpEvent>(EVENT_CHANNEL_CAPACITY);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

        let inner = Arc::new(CdpConnectionInner {
            ws_url: trimmed.to_string(),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            outbound_tx,
            pending: Arc::clone(&pending),
            events_tx: events_tx.clone(),
            tasks: Mutex::new(Vec::new()),
        });

        let writer_inner = Arc::clone(&inner);
        let writer_task = tokio::spawn(async move {
            while let Some(payload) = outbound_rx.recv().await {
                if let Err(err) = sink.send(Message::Text(payload.into())).await {
                    tracing::debug!("CDP write error ({}): {err}", writer_inner.ws_url);
                    writer_inner.fail_all_pending(&format!("Lỗi ghi WebSocket CDP: {err}"));
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let reader_inner = Arc::clone(&inner);
        let reader_task = tokio::spawn(async move {
            while let Some(item) = stream.next().await {
                match item {
                    Ok(Message::Text(text)) => {
                        handle_incoming_message(
                            &text,
                            &reader_inner.pending,
                            &reader_inner.events_tx,
                        );
                    }
                    Ok(Message::Binary(bin)) => {
                        if let Ok(text) = std::str::from_utf8(&bin) {
                            handle_incoming_message(
                                text,
                                &reader_inner.pending,
                                &reader_inner.events_tx,
                            );
                        }
                    }
                    Ok(Message::Close(_)) => {
                        reader_inner.fail_all_pending("Trình duyệt đã đóng kết nối CDP");
                        break;
                    }
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
                    Err(err) => {
                        tracing::debug!("CDP read error ({}): {err}", reader_inner.ws_url);
                        reader_inner.fail_all_pending(&format!("Lỗi đọc WebSocket CDP: {err}"));
                        break;
                    }
                }
            }
            reader_inner.fail_all_pending("Luồng nhận CDP đã kết thúc");
        });

        if let Ok(mut tasks) = inner.tasks.lock() {
            tasks.push(writer_task);
            tasks.push(reader_task);
        }

        Ok(Self { inner })
    }

    pub fn ws_url(&self) -> &str {
        &self.inner.ws_url
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Gửi lệnh CDP kèm timeout tường minh; tự động dọn pending entry khi bị timeout/cancel.
    pub async fn send_command(
        &self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, HubError> {
        if self.is_closed() {
            return Err(HubError::Upstream("Kết nối CDP đã đóng".to_string()));
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut envelope = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            envelope["sessionId"] = Value::String(sid.to_string());
        }
        let encoded = serde_json::to_string(&envelope)
            .map_err(|e| HubError::Internal(format!("Không serialize được lệnh CDP: {e}")))?;

        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .inner
                .pending
                .lock()
                .map_err(|_| HubError::Internal("Mutex pending CDP bị poison".to_string()))?;
            map.insert(id, tx);
        }
        let mut guard = PendingGuard::new(id, Arc::clone(&self.inner.pending));

        tokio::time::timeout(timeout, self.inner.outbound_tx.send(encoded))
            .await
            .map_err(|_| HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!("Quá thời gian xếp hàng gửi lệnh CDP {method}"),
            })?
            .map_err(|_| HubError::Upstream("Kênh gửi CDP đã đóng".to_string()))?;

        let result = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| HubError::BrowserIdleTimeout {
                elapsed_ms: timeout.as_millis() as u64,
                message: format!("Quá thời gian chờ phản hồi lệnh CDP {method}"),
            })?
            .map_err(|_| {
                HubError::Upstream(format!("Kênh phản hồi lệnh CDP {method} bị hủy bất ngờ"))
            })?;

        guard.disarm();
        result
    }

    /// Đăng ký lắng nghe sự kiện CDP broadcast.
    pub fn subscribe_events(&self) -> broadcast::Receiver<CdpEvent> {
        self.inner.events_tx.subscribe()
    }

    /// Đóng kết nối và dừng các background task ngay lập tức.
    pub fn close(&self) {
        self.inner.fail_all_pending("Kết nối CDP đã đóng chủ động");
        self.inner.abort_tasks();
    }
}

fn handle_incoming_message(
    raw: &str,
    pending: &PendingMap,
    events_tx: &broadcast::Sender<CdpEvent>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        tracing::debug!("Bỏ qua frame CDP không phải JSON hợp lệ");
        return;
    };

    if let Some(id) = val.get("id").and_then(Value::as_u64) {
        let sender = pending.lock().ok().and_then(|mut map| map.remove(&id));
        if let Some(tx) = sender {
            if let Some(err_obj) = val.get("error") {
                let code = err_obj.get("code").and_then(Value::as_i64).unwrap_or(-1);
                let msg = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Lỗi CDP không xác định");
                let _ = tx.send(Err(HubError::Upstream(format!("CDP error {code}: {msg}"))));
            } else {
                let result = val.get("result").cloned().unwrap_or_else(|| json!({}));
                let _ = tx.send(Ok(result));
            }
        }
        return;
    }

    if let Some(method) = val.get("method").and_then(Value::as_str) {
        let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
        let session_id = val
            .get("sessionId")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let _ = events_tx.send(CdpEvent {
            method: method.to_string(),
            params,
            session_id,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatches_response_and_event_frames() {
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, mut events_rx) = broadcast::channel(8);

        let (tx, mut rx) = oneshot::channel();
        pending.lock().expect("lock").insert(7, tx);

        handle_incoming_message(r#"{"id":7,"result":{"value":42}}"#, &pending, &events_tx);
        let res = rx.try_recv().expect("response").expect("ok");
        assert_eq!(res["value"], 42);
        assert!(pending.lock().expect("lock").is_empty());

        handle_incoming_message(
            r#"{"method":"Network.loadingFinished","sessionId":"s1","params":{"requestId":"r1"}}"#,
            &pending,
            &events_tx,
        );
        let ev = events_rx.try_recv().expect("event");
        assert_eq!(ev.method, "Network.loadingFinished");
        assert_eq!(ev.session_id.as_deref(), Some("s1"));
        assert_eq!(ev.params["requestId"], "r1");
    }

    #[test]
    fn maps_cdp_error_frame_to_upstream_error() {
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel(4);

        let (tx, mut rx) = oneshot::channel();
        pending.lock().expect("lock").insert(9, tx);

        handle_incoming_message(
            r#"{"id":9,"error":{"code":-32000,"message":"Node not found"}}"#,
            &pending,
            &events_tx,
        );
        let err = rx.try_recv().expect("response").expect_err("must be error");
        assert!(matches!(err, HubError::Upstream(_)));
        assert!(err.to_string().contains("Node not found"));
    }

    #[test]
    fn pending_guard_cleans_up_on_drop() {
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx, _rx) = oneshot::channel();
        pending.lock().expect("lock").insert(11, tx);
        {
            let _guard = PendingGuard::new(11, Arc::clone(&pending));
        }
        assert!(pending.lock().expect("lock").is_empty());
    }
}
