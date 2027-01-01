//! Quản lý tác vụ chạy nền (`async_exec`) kèm SQLite persistence, hàng đợi callback tuần tự
//! theo `thread_id`, Fan-in Barrier theo `origin_turn_id` và khôi phục nguyên vẹn mục tiêu gốc + checklist.

use crate::desktop_tools::DesktopBuiltinTools;
use crate::local_tools;
use crate::scheduler::unix_now_ms;
use crate::store::{AssistantStore, PersistedAsyncJobRow};
use crate::{AssistantChatOptions, AssistantRealtimeEvent, AssistantService, StepChecklistItem};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::oneshot;
use uuid::Uuid;

pub const TOOL_ASYNC_EXEC: &str = "async_exec";
pub const MAX_CONCURRENT_ASYNC_JOBS: usize = 5;
pub const DEFAULT_ASYNC_TIMEOUT_SECS: u64 = 1_800;
pub const MAX_ASYNC_TIMEOUT_SECS: u64 = 3_600;
pub const MAX_OUTPUT_TAIL_CHARS: usize = 10_000;
pub const MAX_BATCH_OUTPUT_BUDGET_CHARS: usize = 14_000;
const MAX_STORED_JOBS: usize = 40;
const MAX_CALLBACK_WAIT_SECS: u64 = 1_800;
const CALLBACK_POLL_INTERVAL_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsyncJobStatus {
    Running,
    Completed,
    Failed,
    TimedOut,
    Canceled,
    Interrupted,
}

impl AsyncJobStatus {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Canceled => "canceled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn from_label(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "timed_out" => Self::TimedOut,
            "canceled" | "cancelled" => Self::Canceled,
            "interrupted" => Self::Interrupted,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsyncJobRecord {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub origin_turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub cmd: String,
    pub workdir: String,
    pub pid: Option<u32>,
    pub status: AsyncJobStatus,
    pub exit_code: Option<i32>,
    pub output_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_file_path: Option<String>,
    #[serde(default)]
    pub notify_each: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub timeout_secs: u64,
}

/// Ngữ cảnh tiếp nối kế hoạch gốc được đóng gói kèm theo các job nền cùng `origin_turn_id`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskContinuationContext {
    #[serde(default)]
    pub origin_turn_id: String,
    #[serde(default)]
    pub original_goal: String,
    #[serde(default)]
    pub checklist_steps: Vec<StepChecklistItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_message_id: Option<i64>,
}

/// Ngữ cảnh nguồn gốc để callback đánh thức đúng thread/channel và nối tiếp đúng kế hoạch ban đầu.
#[derive(Debug, Clone)]
pub struct AsyncJobContext {
    pub thread_id: String,
    pub workspace: PathBuf,
    pub allow_exec: bool,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub origin_turn_id: String,
    pub original_goal: String,
    pub active_steps: Vec<StepChecklistItem>,
    pub default_delivery_chat_id: Option<i64>,
    pub default_delivery_topic_id: Option<i64>,
}

pub struct AgentDelegationJobSpec {
    pub peer_id: String,
    pub peer_name: String,
    pub peer_handle: String,
    pub peer_glyph: String,
    pub sub_key: String,
    pub sub_prompt: String,
    pub task_preview: String,
    pub delegation_depth: u8,
    pub timeout_secs: u64,
    pub notify_each: bool,
}

struct ManagedJob {
    record: AsyncJobRecord,
    continuation: TaskContinuationContext,
    callback_dispatched: bool,
    cancel_tx: Option<oneshot::Sender<()>>,
    saved_output_ref: Option<crate::tool_output_store::SavedToolOutputRef>,
}

/// Trình quản lý tác vụ nền in-process của `AssistantService`.
#[derive(Default)]
pub struct AsyncExecManager {
    jobs: Mutex<HashMap<String, ManagedJob>>,
    realtime_tx: Option<tokio::sync::broadcast::Sender<AssistantRealtimeEvent>>,
    store: Option<Arc<AssistantStore>>,
    thread_callback_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl AsyncExecManager {
    pub fn new() -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
            realtime_tx: None,
            store: None,
            thread_callback_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_realtime(tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>) -> Self {
        Self::with_realtime_and_store(tx, None)
    }

    pub fn with_realtime_and_store(
        tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
        store: Option<Arc<AssistantStore>>,
    ) -> Self {
        let mut initial_jobs = HashMap::new();
        if let Some(st) = store.as_ref() {
            let now_ms = unix_now_ms();
            if let Err(err) = st.mark_stale_running_async_jobs_interrupted(now_ms) {
                eprintln!("[hub-assistant] Cảnh báo: không đánh dấu job cũ interrupted: {err}");
            }
            match st.list_async_jobs(None, MAX_STORED_JOBS) {
                Ok(rows) => {
                    for row in rows {
                        let status = AsyncJobStatus::from_label(&row.status);
                        let continuation: TaskContinuationContext = row
                            .continuation_json
                            .as_deref()
                            .and_then(|s| serde_json::from_str(s).ok())
                            .unwrap_or_else(|| TaskContinuationContext {
                                origin_turn_id: row.origin_turn_id.clone(),
                                ..TaskContinuationContext::default()
                            });
                        let record = AsyncJobRecord {
                            id: row.id.clone(),
                            thread_id: row.thread_id,
                            origin_turn_id: row.origin_turn_id,
                            purpose: row.purpose,
                            cmd: row.cmd,
                            workdir: row.workdir,
                            pid: row.pid,
                            status,
                            exit_code: row.exit_code,
                            output_tail: row.output_tail,
                            output_file_path: None,
                            notify_each: row.notify_each,
                            started_at_ms: row.started_at_ms,
                            finished_at_ms: row.finished_at_ms,
                            elapsed_ms: row.elapsed_ms,
                            timeout_secs: row.timeout_secs,
                        };
                        initial_jobs.insert(
                            row.id,
                            ManagedJob {
                                record,
                                continuation,
                                callback_dispatched: true,
                                cancel_tx: None,
                                saved_output_ref: None,
                            },
                        );
                    }
                }
                Err(err) => {
                    eprintln!(
                        "[hub-assistant] Cảnh báo: không nạp được async_jobs từ SQLite: {err}"
                    );
                }
            }
        }
        Self {
            jobs: Mutex::new(initial_jobs),
            realtime_tx: Some(tx),
            store,
            thread_callback_locks: Mutex::new(HashMap::new()),
        }
    }

    fn emit_update(&self, record: &AsyncJobRecord) {
        if let Some(tx) = &self.realtime_tx {
            let _ = tx.send(AssistantRealtimeEvent::AsyncJobUpdated {
                job: record.clone(),
            });
        }
    }

    fn persist_snapshot(&self, record: &AsyncJobRecord, continuation: &TaskContinuationContext) {
        let Some(store) = self.store.as_ref() else {
            return;
        };
        let continuation_json = serde_json::to_string(continuation).ok();
        let row = PersistedAsyncJobRow {
            id: record.id.clone(),
            thread_id: record.thread_id.clone(),
            origin_turn_id: record.origin_turn_id.clone(),
            purpose: record.purpose.clone(),
            cmd: record.cmd.clone(),
            workdir: record.workdir.clone(),
            pid: record.pid,
            status: record.status.as_label().to_string(),
            exit_code: record.exit_code,
            output_tail: record.output_tail.clone(),
            notify_each: record.notify_each,
            continuation_json,
            started_at_ms: record.started_at_ms,
            finished_at_ms: record.finished_at_ms,
            elapsed_ms: record.elapsed_ms,
            timeout_secs: record.timeout_secs,
        };
        if let Err(err) = store.upsert_async_job(&row) {
            eprintln!(
                "[hub-assistant] Cảnh báo: không lưu được async_job `{}` xuống SQLite: {err}",
                record.id
            );
        }
    }

    fn thread_callback_lock(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let key = thread_id.trim().to_string();
        if let Ok(mut guard) = self.thread_callback_locks.lock() {
            return guard
                .entry(key)
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone();
        }
        Arc::new(tokio::sync::Mutex::new(()))
    }

    pub fn list(&self, thread_filter: Option<&str>) -> Vec<AsyncJobRecord> {
        let Ok(guard) = self.jobs.lock() else {
            return Vec::new();
        };
        let mut out: Vec<AsyncJobRecord> = guard
            .values()
            .filter(|m| match thread_filter {
                Some(tid) if !tid.trim().is_empty() => m.record.thread_id == tid.trim(),
                _ => true,
            })
            .map(|m| m.record.clone())
            .collect();
        out.sort_by_key(|r| std::cmp::Reverse(r.started_at_ms));
        out
    }

    pub fn list_running(&self, thread_filter: Option<&str>) -> Vec<AsyncJobRecord> {
        self.list(thread_filter)
            .into_iter()
            .filter(|r| r.status == AsyncJobStatus::Running)
            .collect()
    }

    pub fn has_jobs_for_origin_turn(&self, origin_turn_id: &str) -> bool {
        let target = origin_turn_id.trim();
        if target.is_empty() {
            return false;
        }
        let Ok(guard) = self.jobs.lock() else {
            return false;
        };
        guard.values().any(|m| m.record.origin_turn_id == target)
    }

    pub fn has_running_jobs_for_origin_turn(&self, origin_turn_id: &str) -> bool {
        let target = origin_turn_id.trim();
        if target.is_empty() {
            return false;
        }
        let Ok(guard) = self.jobs.lock() else {
            return false;
        };
        guard.values().any(|m| {
            m.record.origin_turn_id == target && m.record.status == AsyncJobStatus::Running
        })
    }

    pub fn running_job_ids_for_origin_turn(&self, origin_turn_id: &str) -> Vec<String> {
        let target = origin_turn_id.trim();
        if target.is_empty() {
            return Vec::new();
        }
        let Ok(guard) = self.jobs.lock() else {
            return Vec::new();
        };
        let mut items: Vec<(u64, String)> = guard
            .values()
            .filter(|m| {
                m.record.origin_turn_id == target && m.record.status == AsyncJobStatus::Running
            })
            .map(|m| (m.record.started_at_ms, m.record.id.clone()))
            .collect();
        items.sort_by_key(|(ts, id)| (*ts, id.clone()));
        items.into_iter().map(|(_, id)| id).collect()
    }

    /// Cập nhật bản chụp mục tiêu gốc, checklist mới nhất và `origin_message_id` cho toàn bộ job
    /// thuộc `origin_turn_id` ngay sau khi lượt chính lưu phản hồi vào SQLite.
    pub fn update_origin_turn_continuation(
        &self,
        origin_turn_id: &str,
        original_goal: &str,
        steps: &[StepChecklistItem],
        origin_message_id: Option<i64>,
    ) {
        let target = origin_turn_id.trim();
        if target.is_empty() {
            return;
        }
        let snapshots: Vec<(AsyncJobRecord, TaskContinuationContext)> = {
            let Ok(mut guard) = self.jobs.lock() else {
                return;
            };
            let mut changed = Vec::new();
            for entry in guard.values_mut() {
                if entry.record.origin_turn_id != target {
                    continue;
                }
                if !original_goal.trim().is_empty() {
                    entry.continuation.original_goal = original_goal.trim().to_string();
                }
                if !steps.is_empty() {
                    entry.continuation.checklist_steps = steps.to_vec();
                }
                if origin_message_id.is_some() {
                    entry.continuation.origin_message_id = origin_message_id;
                }
                changed.push((entry.record.clone(), entry.continuation.clone()));
            }
            changed
        };
        for (rec, cont) in &snapshots {
            self.persist_snapshot(rec, cont);
        }
    }

    pub fn get(&self, job_id: &str) -> Option<AsyncJobRecord> {
        let target = job_id.trim();
        let guard = self.jobs.lock().ok()?;
        guard.get(target).map(|m| m.record.clone())
    }

    pub fn cancel(&self, job_id: &str) -> Result<AsyncJobRecord, String> {
        let target = job_id.trim();
        let (record, continuation, changed) = {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?;
            let entry = guard
                .get_mut(target)
                .ok_or_else(|| format!("Không tìm thấy tác vụ nền `{target}`."))?;
            if entry.record.status != AsyncJobStatus::Running {
                (entry.record.clone(), entry.continuation.clone(), false)
            } else {
                entry.record.status = AsyncJobStatus::Canceled;
                entry.record.finished_at_ms = Some(unix_now_ms());
                entry.callback_dispatched = true;
                if let Some(tx) = entry.cancel_tx.take() {
                    let _ = tx.send(());
                }
                (entry.record.clone(), entry.continuation.clone(), true)
            }
        };
        if changed {
            self.persist_snapshot(&record, &continuation);
            self.emit_update(&record);
        }
        Ok(record)
    }

    /// Thực thi tool `async_exec` với các action: `start` (mặc định nếu có `cmd`), `list`, `status`, `cancel`.
    pub async fn execute_tool(
        self: &Arc<Self>,
        assistant: AssistantService,
        ctx: AsyncJobContext,
        args: &Value,
    ) -> Result<String, String> {
        let raw_action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let action = if raw_action.is_empty() {
            if args
                .get("cmd")
                .or_else(|| args.get("command"))
                .and_then(Value::as_str)
                .is_some()
            {
                "start"
            } else {
                "list"
            }
        } else {
            raw_action.as_str()
        };

        match action {
            "list" => {
                let jobs = self.list(Some(&ctx.thread_id));
                if jobs.is_empty() {
                    return Ok("Hiện chưa có tác vụ nền (`async_exec`) nào trong luồng chat này."
                        .to_string());
                }
                let lines: Vec<String> = jobs
                    .into_iter()
                    .take(15)
                    .map(|j| {
                        let exit_part = j
                            .exit_code
                            .map(|c| format!(" | exit={c}"))
                            .unwrap_or_default();
                        let purpose_part = j
                            .purpose
                            .as_deref()
                            .map(|p| format!(" — {p}"))
                            .unwrap_or_default();
                        format!(
                            "- `{}` [{}]{exit_part}{purpose_part} `{}`",
                            j.id,
                            j.status.as_label(),
                            truncate_inline(&j.cmd, 80)
                        )
                    })
                    .collect();
                Ok(format!(
                    "Danh sách tác vụ nền ({} job):\n{}",
                    lines.len(),
                    lines.join("\n")
                ))
            }
            "status" => {
                let job_id = args
                    .get("job_id")
                    .or_else(|| args.get("jobId"))
                    .or_else(|| args.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if job_id.is_empty() {
                    return Err("Thiếu tham số `job_id`.".to_string());
                }
                let rec = self
                    .get(job_id)
                    .ok_or_else(|| format!("Không tìm thấy tác vụ nền `{job_id}`."))?;
                let exit_text = rec
                    .exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "—".to_string());
                let purpose_line = rec
                    .purpose
                    .as_deref()
                    .map(|p| format!("- Mục đích: {p}\n"))
                    .unwrap_or_default();
                let tail = if rec.output_tail.trim().is_empty() {
                    "(chưa có output)".to_string()
                } else {
                    rec.output_tail.clone()
                };
                let poll_hint = if rec.status == AsyncJobStatus::Running
                    && !ctx.origin_turn_id.is_empty()
                    && rec.origin_turn_id == ctx.origin_turn_id
                {
                    "\n\nLưu ý điều phối: Tác vụ nền vẫn đang chạy bình thường. **KHÔNG tiếp tục gọi lặp `async_exec(action: \"status\")`** để chờ trong cùng lượt này — hãy giữ bước hiện tại ở `[>]` và kết thúc phản hồi tạm thời ngay để hệ thống tự đánh thức kèm output khi job hoàn tất."
                } else {
                    ""
                };
                Ok(format!(
                    "Tác vụ `{}`:\n{purpose_line}- Trạng thái: `{}`\n- Lệnh: `{}`\n- Mã thoát: {exit_text}\n- Thư mục: `{}`\n- Output cuối:\n{tail}{poll_hint}",
                    rec.id,
                    rec.status.as_label(),
                    rec.cmd,
                    rec.workdir
                ))
            }
            "cancel" => {
                let job_id = args
                    .get("job_id")
                    .or_else(|| args.get("jobId"))
                    .or_else(|| args.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if job_id.is_empty() {
                    return Err("Thiếu tham số `job_id`.".to_string());
                }
                let rec = self.cancel(job_id)?;
                Ok(format!(
                    "Đã gửi yêu cầu dừng tác vụ `{}` (trạng thái: `{}`).",
                    rec.id,
                    rec.status.as_label()
                ))
            }
            "start" => {
                let cmd = args
                    .get("cmd")
                    .or_else(|| args.get("command"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if cmd.is_empty() {
                    return Err("Thiếu tham số `cmd` để khởi chạy tác vụ nền.".to_string());
                }
                if local_tools::is_command_denied(&cmd) {
                    return Err(
                        "Lệnh `async_exec` bị chặn bởi Hard Denylist bảo mật.".to_string(),
                    );
                }
                let workdir = resolve_safe_workdir(
                    args.get("workdir").and_then(Value::as_str),
                    &ctx.workspace,
                )?;
                let timeout_secs = args
                    .get("timeout_secs")
                    .or_else(|| args.get("timeoutSecs"))
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_ASYNC_TIMEOUT_SECS)
                    .clamp(10, MAX_ASYNC_TIMEOUT_SECS);
                let purpose = args
                    .get("purpose")
                    .or_else(|| args.get("label"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate_inline(s, 120));
                let notify_each = args
                    .get("notify_each")
                    .or_else(|| args.get("notifyEach"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let job = self.start_job_with_options(
                    assistant,
                    ctx,
                    cmd,
                    workdir,
                    timeout_secs,
                    purpose,
                    notify_each,
                )?;
                let mode_note = if job.notify_each {
                    "App sẽ tự đánh thức lại đúng luồng chat kèm mục tiêu gốc, checklist và output ngay khi tác vụ này kết thúc (chế độ `notify_each: true`). **KHÔNG gọi lặp `async_exec(action: \"status\")` để chờ trong cùng lượt** — nếu các bước kế tiếp phụ thuộc vào kết quả job này, hãy giữ bước hiện tại ở `[>]` và kết thúc phản hồi tạm thời ngay."
                } else {
                    "Nếu bạn khởi chạy nhiều tác vụ nền trong cùng lượt này, app sẽ mặc định gom và chỉ tự đánh thức lại 1 lần sau khi tất cả hoàn tất (trừ khi có job lỗi/timeout) kèm mục tiêu gốc, checklist và output để tổng kết trọn vẹn. **KHÔNG gọi lặp `async_exec(action: \"status\")` để chờ trong cùng lượt** — nếu các bước kế tiếp phụ thuộc vào kết quả job này, hãy giữ bước hiện tại ở `[>]` và kết thúc phản hồi tạm thời ngay."
                };
                Ok(format!(
                    "Đã khởi chạy tác vụ nền `{}` (pid: {}, timeout: {}s, cwd: `{}`). {mode_note}",
                    job.id,
                    job.pid
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "?".to_string()),
                    job.timeout_secs,
                    job.workdir
                ))
            }
            other => Err(format!(
                "action `{other}` không hợp lệ cho async_exec (dùng start, list, status hoặc cancel)."
            )),
        }
    }

    pub fn start_job(
        self: &Arc<Self>,
        assistant: AssistantService,
        ctx: AsyncJobContext,
        cmd_str: String,
        workdir: PathBuf,
        timeout_secs: u64,
    ) -> Result<AsyncJobRecord, String> {
        self.start_job_with_options(assistant, ctx, cmd_str, workdir, timeout_secs, None, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_job_with_options(
        self: &Arc<Self>,
        assistant: AssistantService,
        ctx: AsyncJobContext,
        cmd_str: String,
        workdir: PathBuf,
        timeout_secs: u64,
        purpose: Option<String>,
        notify_each: bool,
    ) -> Result<AsyncJobRecord, String> {
        let running_count = self
            .jobs
            .lock()
            .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?
            .values()
            .filter(|m| m.record.status == AsyncJobStatus::Running)
            .count();
        if running_count >= MAX_CONCURRENT_ASYNC_JOBS {
            return Err(format!(
                "Đã chạm giới hạn tối đa {MAX_CONCURRENT_ASYNC_JOBS} tác vụ nền đang chạy song song. Hãy đợi hoặc hủy bớt job cũ."
            ));
        }

        let job_id = format!("job_{}", &Uuid::new_v4().simple().to_string()[..8]);
        let started_at_ms = unix_now_ms();
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();

        #[cfg(target_os = "windows")]
        let mut command = {
            let mut c = Command::new("powershell");
            c.creation_flags(hub_core::CREATE_NO_WINDOW);
            c.args(["-NoProfile", "-Command", &cmd_str]);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let mut command = {
            let mut c = Command::new("sh");
            c.args(["-lc", &cmd_str]);
            c
        };

        command
            .current_dir(&workdir)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let child = command
            .spawn()
            .map_err(|e| format!("Không khởi chạy được tiến trình nền: {e}"))?;
        let pid = child.id();

        let origin_turn_id = ctx.origin_turn_id.trim().to_string();
        let continuation = TaskContinuationContext {
            origin_turn_id: origin_turn_id.clone(),
            original_goal: ctx.original_goal.trim().to_string(),
            checklist_steps: ctx.active_steps.clone(),
            reasoning_effort: ctx.reasoning_effort.clone(),
            origin_message_id: None,
        };
        let record = AsyncJobRecord {
            id: job_id.clone(),
            thread_id: ctx.thread_id.clone(),
            origin_turn_id: origin_turn_id.clone(),
            purpose,
            cmd: cmd_str.clone(),
            workdir: workdir.display().to_string(),
            pid,
            status: AsyncJobStatus::Running,
            exit_code: None,
            output_tail: String::new(),
            output_file_path: None,
            notify_each,
            started_at_ms,
            finished_at_ms: None,
            elapsed_ms: None,
            timeout_secs,
        };

        {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?;
            prune_finished_jobs(&mut guard);
            guard.insert(
                job_id.clone(),
                ManagedJob {
                    record: record.clone(),
                    continuation: continuation.clone(),
                    callback_dispatched: false,
                    cancel_tx: Some(cancel_tx),
                    saved_output_ref: None,
                },
            );
        }
        self.persist_snapshot(&record, &continuation);
        self.emit_update(&record);

        let manager = self.clone();
        let job_id_task = job_id.clone();
        let workdir_task = workdir.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let timeout_dur = Duration::from_secs(timeout_secs);
            let wait_fut = child.wait_with_output();

            let (final_status, exit_code, raw_output, should_callback) = tokio::select! {
                _ = cancel_rx => {
                    // `child` bị drop với `kill_on_drop(true)`.
                    (AsyncJobStatus::Canceled, None, "Tác vụ đã bị hủy bởi người dùng.".to_string(), false)
                }
                timed = tokio::time::timeout(timeout_dur, wait_fut) => {
                    match timed {
                        Ok(Ok(out)) => {
                            let stdout = String::from_utf8_lossy(&out.stdout);
                            let stderr = String::from_utf8_lossy(&out.stderr);
                            let combined_raw = join_raw_stdout_stderr(&stdout, &stderr);
                            let status = if out.status.success() {
                                AsyncJobStatus::Completed
                            } else {
                                AsyncJobStatus::Failed
                            };
                            (status, out.status.code(), combined_raw, true)
                        }
                        Ok(Err(err)) => {
                            (AsyncJobStatus::Failed, None, format!("Lỗi chờ tiến trình: {err}"), true)
                        }
                        Err(_) => {
                            (
                                AsyncJobStatus::TimedOut,
                                None,
                                format!("Tác vụ nền vượt quá thời gian tối đa {timeout_secs}s và đã bị dừng."),
                                true,
                            )
                        }
                    }
                }
            };

            let elapsed_ms = started.elapsed().as_millis() as u64;
            manager
                .finalize_and_dispatch_callback(
                    assistant,
                    ctx,
                    job_id_task,
                    workdir_task,
                    final_status,
                    exit_code,
                    raw_output,
                    elapsed_ms,
                    should_callback,
                )
                .await;
        });

        Ok(record)
    }

    /// Khởi chạy tác vụ ủy quyền chuyên gia (`ask_agent` với `background: true`) chạy nền,
    /// không chặn luồng chat chính, giữ mạch Temporary theo `(parent_thread_id, peer_id)`,
    /// và tự động gom báo cáo Fan-in về đúng luồng chat cha khi hoàn tất.
    pub fn start_agent_delegation_job(
        self: &Arc<Self>,
        assistant: AssistantService,
        ctx: AsyncJobContext,
        spec: AgentDelegationJobSpec,
    ) -> Result<AsyncJobRecord, String> {
        let running_count = self
            .jobs
            .lock()
            .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?
            .values()
            .filter(|m| m.record.status == AsyncJobStatus::Running)
            .count();
        if running_count >= MAX_CONCURRENT_ASYNC_JOBS {
            return Err(format!(
                "Đã chạm giới hạn tối đa {MAX_CONCURRENT_ASYNC_JOBS} tác vụ nền đang chạy song song. Hãy đợi hoặc hủy bớt job cũ."
            ));
        }

        let job_id = format!("agent_{}", &Uuid::new_v4().simple().to_string()[..8]);
        let started_at_ms = unix_now_ms();
        let timeout_secs = spec.timeout_secs.clamp(30, 1_800);
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();

        let origin_turn_id = ctx.origin_turn_id.trim().to_string();
        let continuation = TaskContinuationContext {
            origin_turn_id: origin_turn_id.clone(),
            original_goal: ctx.original_goal.trim().to_string(),
            checklist_steps: ctx.active_steps.clone(),
            reasoning_effort: ctx.reasoning_effort.clone(),
            origin_message_id: None,
        };
        let record = AsyncJobRecord {
            id: job_id.clone(),
            thread_id: ctx.thread_id.clone(),
            origin_turn_id,
            purpose: Some(format!(
                "{} {}: {}",
                spec.peer_glyph,
                spec.peer_name,
                truncate_inline(&spec.task_preview, 100)
            )),
            cmd: format!("ask_agent {} ({})", spec.peer_handle, spec.peer_name),
            workdir: ctx.workspace.display().to_string(),
            pid: None,
            status: AsyncJobStatus::Running,
            exit_code: None,
            output_tail: String::new(),
            output_file_path: None,
            notify_each: spec.notify_each,
            started_at_ms,
            finished_at_ms: None,
            elapsed_ms: None,
            timeout_secs,
        };

        {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?;
            prune_finished_jobs(&mut guard);
            guard.insert(
                job_id.clone(),
                ManagedJob {
                    record: record.clone(),
                    continuation: continuation.clone(),
                    callback_dispatched: false,
                    cancel_tx: Some(cancel_tx),
                    saved_output_ref: None,
                },
            );
        }
        self.persist_snapshot(&record, &continuation);
        self.emit_update(&record);

        let manager = self.clone();
        let job_id_task = job_id.clone();
        let workdir_task = ctx.workspace.clone();
        let bg_turn_id = format!("{}_bg_{}", ctx.origin_turn_id, job_id_task);
        tokio::spawn(async move {
            let started = Instant::now();
            let (cancel_watch_tx, cancel_watch_rx) = tokio::sync::watch::channel(false);
            let sub_fut = Box::pin(assistant.run_text_chat_with_options(
                &spec.sub_key,
                &spec.sub_prompt,
                AssistantChatOptions {
                    turn_id: Some(bg_turn_id),
                    agent_id_override: Some(&spec.peer_id),
                    delegation_depth: spec.delegation_depth,
                    ephemeral_subturn: true,
                    silent_user_prompt: true,
                    source: Some("delegate_bg"),
                    workspace_override: Some(workdir_task.clone()),
                    cancel_rx: Some(cancel_watch_rx),
                    ..AssistantChatOptions::default()
                },
            ));

            let (final_status, exit_code, output_tail, should_callback) = tokio::select! {
                _ = cancel_rx => {
                    let _ = cancel_watch_tx.send(true);
                    (
                        AsyncJobStatus::Canceled,
                        None,
                        format!("Tác vụ ủy quyền nền cho {} {} đã bị hủy bởi người dùng.", spec.peer_glyph, spec.peer_name),
                        false,
                    )
                }
                timed = tokio::time::timeout(Duration::from_secs(timeout_secs), sub_fut) => {
                    match timed {
                        Ok(Ok(ans)) => (
                            AsyncJobStatus::Completed,
                            Some(0),
                            format!(
                                "[Báo cáo từ {} {} ({})]:\n{}",
                                spec.peer_glyph,
                                spec.peer_name,
                                ans.model,
                                ans.content.trim()
                            ),
                            true,
                        ),
                        Ok(Err(e)) => (
                            AsyncJobStatus::Failed,
                            Some(1),
                            format!("Error từ {} {}: {e}", spec.peer_glyph, spec.peer_name),
                            true,
                        ),
                        Err(_) => {
                            let _ = cancel_watch_tx.send(true);
                            (
                                AsyncJobStatus::TimedOut,
                                None,
                                format!(
                                    "Chuyên gia {} {} vượt quá thời gian tối đa {timeout_secs}s.",
                                    spec.peer_glyph, spec.peer_name
                                ),
                                true,
                            )
                        }
                    }
                }
            };

            let elapsed_ms = started.elapsed().as_millis() as u64;
            manager
                .finalize_and_dispatch_callback(
                    assistant,
                    ctx,
                    job_id_task,
                    workdir_task,
                    final_status,
                    exit_code,
                    output_tail,
                    elapsed_ms,
                    should_callback,
                )
                .await;
        });

        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_and_dispatch_callback(
        self: Arc<Self>,
        assistant: AssistantService,
        ctx: AsyncJobContext,
        job_id_task: String,
        workdir_task: PathBuf,
        final_status: AsyncJobStatus,
        exit_code: Option<i32>,
        raw_output: String,
        elapsed_ms: u64,
        should_callback: bool,
    ) {
        let manager = self;
        let finished_at_ms = unix_now_ms();
        let output_tail = take_tail_chars(&raw_output, MAX_OUTPUT_TAIL_CHARS);
        let tool_label = if job_id_task.starts_with("agent_") {
            "ask_agent_bg"
        } else {
            "async_exec"
        };
        let saved_ref = if should_callback && !raw_output.trim().is_empty() {
            let turn_bucket = if ctx.origin_turn_id.trim().is_empty() {
                job_id_task.clone()
            } else {
                format!("{}_{}", ctx.origin_turn_id.trim(), job_id_task)
            };
            crate::tool_output_store::save_dynamic_tool_output(
                assistant.hub_home(),
                &turn_bucket,
                0,
                0,
                tool_label,
                &format!("job {job_id_task}"),
                &raw_output,
                final_status == AsyncJobStatus::Completed,
            )
        } else {
            None
        };
        let saved_path_opt = saved_ref.as_ref().map(|r| r.path.clone());
        let updated_pair = {
            if let Ok(mut guard) = manager.jobs.lock() {
                if let Some(entry) = guard.get_mut(&job_id_task) {
                    if entry.record.status == AsyncJobStatus::Canceled {
                        entry.cancel_tx = None;
                        return;
                    }
                    entry.record.status = final_status;
                    entry.record.exit_code = exit_code;
                    entry.record.output_tail = output_tail;
                    entry.record.output_file_path = saved_path_opt;
                    entry.record.finished_at_ms = Some(finished_at_ms);
                    entry.record.elapsed_ms = Some(elapsed_ms);
                    entry.cancel_tx = None;
                    entry.saved_output_ref = saved_ref;
                    Some((entry.record.clone(), entry.continuation.clone()))
                } else {
                    None
                }
            } else {
                None
            }
        };
        let Some((updated_record, updated_continuation)) = updated_pair else {
            return;
        };
        manager.persist_snapshot(&updated_record, &updated_continuation);
        manager.emit_update(&updated_record);

        if !should_callback {
            return;
        }

        // Hàng đợi callback tuần tự theo `thread_id` để các job xong gần nhau không bao giờ va chạm.
        let thread_lock = manager.thread_callback_lock(&ctx.thread_id);
        let _callback_guard = thread_lock.lock().await;

        // Chờ lượt đang chạy trên cùng thread hoàn tất (tối đa MAX_CALLBACK_WAIT_SECS).
        let max_polls = (MAX_CALLBACK_WAIT_SECS * 1000) / CALLBACK_POLL_INTERVAL_MS;
        for _ in 0..max_polls {
            if !assistant.is_thread_turn_active(&ctx.thread_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(CALLBACK_POLL_INTERVAL_MS)).await;
        }

        // Đánh giá Fan-in Barrier trong lúc đang giữ khóa tuần tự per-thread.
        let dispatch_plan = {
            let Ok(mut guard) = manager.jobs.lock() else {
                return;
            };
            let Some(current_entry) = guard.get(&job_id_task) else {
                return;
            };
            if current_entry.callback_dispatched
                || current_entry.record.status == AsyncJobStatus::Canceled
            {
                return;
            }
            let origin = current_entry.record.origin_turn_id.clone();
            let current_notify_each = current_entry.record.notify_each;
            let current_status = current_entry.record.status;

            let (still_running_jobs, ready_job_ids): (Vec<AsyncJobRecord>, Vec<String>) =
                if origin.is_empty() {
                    (Vec::new(), vec![job_id_task.clone()])
                } else {
                    let mut running = Vec::new();
                    let mut ready = Vec::new();
                    for (id, entry) in guard.iter() {
                        if entry.record.origin_turn_id != origin {
                            continue;
                        }
                        if entry.record.status == AsyncJobStatus::Running {
                            running.push(entry.record.clone());
                        } else if !entry.callback_dispatched
                            && entry.record.status != AsyncJobStatus::Canceled
                        {
                            ready.push(id.clone());
                        }
                    }
                    running.sort_by_key(|r| (r.started_at_ms, r.id.clone()));
                    (running, ready)
                };

            // Fan-in Barrier: còn job anh em đang chạy, không lỗi/timeout và không bật `notify_each`
            // -> nhường job cuối cùng gom trọn bộ kết quả đánh thức AI 1 lần duy nhất.
            if !origin.is_empty()
                && !still_running_jobs.is_empty()
                && !current_notify_each
                && current_status == AsyncJobStatus::Completed
            {
                return;
            }

            // Gom toàn bộ job đã hoàn tất chưa dispatch trong cùng nhóm `origin_turn_id`.
            let mut batch_records = Vec::new();
            let mut batch_saved_refs = Vec::new();
            let mut best_continuation = TaskContinuationContext {
                origin_turn_id: origin.clone(),
                ..TaskContinuationContext::default()
            };
            for id in &ready_job_ids {
                if let Some(entry) = guard.get_mut(id) {
                    entry.callback_dispatched = true;
                    batch_records.push(entry.record.clone());
                    if let Some(sr) = entry.saved_output_ref.clone() {
                        batch_saved_refs.push(sr);
                    }
                    if best_continuation.original_goal.trim().is_empty()
                        && !entry.continuation.original_goal.trim().is_empty()
                    {
                        best_continuation.original_goal = entry.continuation.original_goal.clone();
                    }
                    if best_continuation.checklist_steps.is_empty()
                        && !entry.continuation.checklist_steps.is_empty()
                    {
                        best_continuation.checklist_steps =
                            entry.continuation.checklist_steps.clone();
                    }
                    if best_continuation.origin_message_id.is_none()
                        && entry.continuation.origin_message_id.is_some()
                    {
                        best_continuation.origin_message_id = entry.continuation.origin_message_id;
                    }
                    if best_continuation.reasoning_effort.is_none()
                        && entry.continuation.reasoning_effort.is_some()
                    {
                        best_continuation.reasoning_effort =
                            entry.continuation.reasoning_effort.clone();
                    }
                }
            }
            batch_records.sort_by_key(|r| (r.started_at_ms, r.id.clone()));
            if batch_records.is_empty() {
                return;
            }
            Some((
                origin,
                batch_records,
                batch_saved_refs,
                still_running_jobs,
                best_continuation,
            ))
        };

        let Some((origin, batch_records, batch_saved_refs, still_running_jobs, continuation)) =
            dispatch_plan
        else {
            return;
        };

        let dispatched_job_ids: Vec<String> = batch_records.iter().map(|r| r.id.clone()).collect();
        let callback_prompt = build_async_callback_prompt(
            &batch_records,
            &still_running_jobs,
            &continuation,
            ctx.allow_exec,
        );
        let focus_text = if still_running_jobs.is_empty() {
            if batch_records.len() == 1 {
                format!(
                    "Tác vụ nền {} đã xong · Đang nối tiếp & tổng hợp kết quả...",
                    batch_records[0].id
                )
            } else {
                format!(
                    "Đã hoàn tất {}/{} tác vụ nền · Đang tổng hợp kết quả...",
                    batch_records.len(),
                    batch_records.len()
                )
            }
        } else {
            format!(
                "Cập nhật tác vụ nền {} (còn {} job đang chạy)...",
                job_id_task,
                still_running_jobs.len()
            )
        };

        let chat_key = ctx
            .thread_id
            .strip_prefix("assistant:")
            .unwrap_or(&ctx.thread_id);
        let attachments = Arc::new(Mutex::new(Vec::new()));
        let desktop_tools = Arc::new(DesktopBuiltinTools::new(
            assistant.hub_home(),
            attachments,
            None,
        ));

        let cont_goal_opt = (!continuation.original_goal.trim().is_empty())
            .then_some(continuation.original_goal.as_str());
        let cont_steps_opt = (!continuation.checklist_steps.is_empty())
            .then(|| continuation.checklist_steps.clone());
        let origin_turn_opt = (!origin.is_empty()).then_some(origin.as_str());

        let res = assistant
            .run_text_chat_with_options(
                chat_key,
                &callback_prompt,
                AssistantChatOptions {
                    turn_id: Some(format!("async_{job_id_task}_{finished_at_ms}")),
                    model_override: ctx.model.as_deref(),
                    reasoning_effort: continuation
                        .reasoning_effort
                        .as_deref()
                        .or(ctx.reasoning_effort.as_deref()),
                    source: Some("async_job"),
                    disable_memory_write: false,
                    allow_exec_override: Some(ctx.allow_exec),
                    workspace_override: Some(workdir_task),
                    builtin_tools: Some(desktop_tools),
                    default_delivery_chat_id: ctx.default_delivery_chat_id,
                    default_delivery_topic_id: ctx.default_delivery_topic_id,
                    silent_user_prompt: true,
                    initial_focus: Some(&focus_text),
                    continuation_goal: cont_goal_opt,
                    continuation_steps: cont_steps_opt,
                    origin_turn_id: origin_turn_opt,
                    origin_message_id: continuation.origin_message_id,
                    async_job_ids: dispatched_job_ids.clone(),
                    seed_saved_tool_outputs: batch_saved_refs,
                    ..AssistantChatOptions::default()
                },
            )
            .await;

        assistant.append_audit(
            "async_exec",
            if res.is_ok() {
                "async_callback_ok"
            } else {
                "async_callback_err"
            },
            &format!(
                "jobs={}, still_running={}, status={}, thread={}",
                dispatched_job_ids.join(","),
                still_running_jobs.len(),
                final_status.as_label(),
                ctx.thread_id
            ),
            res.is_ok(),
        );
    }
}

fn build_async_callback_prompt(
    batch_records: &[AsyncJobRecord],
    still_running_jobs: &[AsyncJobRecord],
    continuation: &TaskContinuationContext,
    allow_exec: bool,
) -> String {
    let per_job_budget = if batch_records.is_empty() {
        MAX_OUTPUT_TAIL_CHARS
    } else {
        (MAX_BATCH_OUTPUT_BUDGET_CHARS / batch_records.len()).clamp(800, MAX_OUTPUT_TAIL_CHARS)
    };

    let mut sections = Vec::new();
    let header = if still_running_jobs.is_empty() {
        format!(
            "[TÍN HIỆU TIẾP NỐI SAU TÁC VỤ NỀN — ĐÃ HOÀN TẤT {}/{} JOB]",
            batch_records.len(),
            batch_records.len()
        )
    } else {
        format!(
            "[CẬP NHẬT TÁC VỤ NỀN SỚM — {} JOB ĐÃ KẾT THÚC, CÒN {} JOB ĐANG CHẠY]",
            batch_records.len(),
            still_running_jobs.len()
        )
    };
    sections.push(header);

    for rec in batch_records {
        let elapsed_sec = rec
            .elapsed_ms
            .map(|ms| format!("{:.1}s", (ms as f64) / 1000.0))
            .unwrap_or_else(|| "—".to_string());
        let exit_label = rec
            .exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".to_string());
        let purpose_part = rec
            .purpose
            .as_deref()
            .map(|p| format!("\nMục đích: {p}"))
            .unwrap_or_default();
        let shown_output = if rec.output_tail.trim().is_empty() {
            "(output trống)".to_string()
        } else {
            take_tail_chars(&rec.output_tail, per_job_budget)
        };
        let full_file_note = rec
            .output_file_path
            .as_deref()
            .map(|p| {
                format!(
                    "\n- Bản đầy đủ đã lưu tạm (dùng `read_file` nếu cần xem phần bị cắt): `{p}`"
                )
            })
            .unwrap_or_default();
        if rec.id.starts_with("agent_") {
            sections.push(format!(
                "### Chuyên gia nền `{}`{purpose_part}\nTác vụ: `{}`\nTrạng thái: `{}` | Thời gian: `{elapsed_sec}`{full_file_note}\nBáo cáo:\n{shown_output}",
                rec.id,
                rec.cmd,
                rec.status.as_label()
            ));
        } else {
            sections.push(format!(
                "### Job `{}`{purpose_part}\nLệnh: `{}`\nTrạng thái: `{}` | Mã thoát: `{exit_label}` | Thời gian: `{elapsed_sec}`{full_file_note}\nOutput cuối:\n{shown_output}",
                rec.id,
                rec.cmd,
                rec.status.as_label()
            ));
        }
    }

    if !still_running_jobs.is_empty() {
        let mut waiting_lines = Vec::new();
        for job in still_running_jobs {
            let p = job
                .purpose
                .as_deref()
                .map(|s| format!(" — {s}"))
                .unwrap_or_default();
            waiting_lines.push(format!(
                "- `{}`{p}: `{}`",
                job.id,
                truncate_inline(&job.cmd, 80)
            ));
        }
        sections.push(format!(
            "Các tác vụ nền anh em vẫn đang chạy:\n{}",
            waiting_lines.join("\n")
        ));
    }

    let relay_note = if allow_exec {
        "Lưu ý cầu nối Text-Relay: Cầu nối cục bộ của Codex Hub **vẫn đang mở trực tiếp** trong lượt tiếp nối này (có sẵn `exec_command`, `apply_patch` qua `[[PATCH]]`, `read_file`, `async_exec`, MCP…). **TUYỆT ĐỐI KHÔNG** tự kết luận \"phiên web không có sẵn công cụ thực thi cục bộ\" hay dừng giữa chừng."
    } else {
        "Lưu ý cầu nối Text-Relay: Cầu nối cục bộ của Codex Hub cho các công cụ khả dụng (`read_file`, MCP…) **vẫn đang hoạt động trực tiếp** trong lượt tiếp nối này qua thẻ `[[CALL]]`."
    };

    let has_goal = !continuation.original_goal.trim().is_empty();
    let instruction = if still_running_jobs.is_empty() {
        if has_goal {
            format!(
                "Đây là tín hiệu hệ thống tiếp nối kế hoạch gốc (không hiển thị như tin nhắn người dùng). Toàn bộ tác vụ nền đã hoàn tất — hãy đối chiếu `[MỤC TIÊU ĐANG LÀM]` và checklist phía trên:\n\
{relay_note}\n\
- **Nếu còn bước dang dở cần thao tác trên máy** (tạo/sửa tệp, chạy lệnh kiểm chứng, gửi thông báo…): **xuất ngay `[[CALL]]` / `[[PATCH]]`** (kèm cập nhật `[[STEP]]`) bên trong đúng 1 codeblock 4-backtick ```` ```markdown ```` chứa `[[RESP]]...[[/RESP]]` để máy chạy hộ ngay lượt kế tiếp — **KHÔNG** viết bài tổng kết kết thúc sớm khi còn việc chưa làm xong.\n\
- **Không gọi `memory_manage` lưu quy tắc ưu tiên dài hạn quá sớm** nếu các điều kiện trong mục tiêu gốc (như kết nối MCP, kiểm thử thực tế hoặc so sánh đối chứng) chưa được kiểm chứng đầy đủ; chỉ lưu đúng trạng thái thực tế đã xác minh.\n\
- **Chỉ khi toàn bộ mục tiêu gốc và kiểm chứng đã hoàn tất**: cập nhật `[[STEP]]` đầy đủ và viết **một phản hồi tổng kết trọn vẹn, mạch lạc đáp ứng toàn bộ yêu cầu ban đầu** của người dùng bằng tiếng Việt tự nhiên (không lặp lại khung thô `[TÍN HIỆU TIẾP NỐI ...]`)."
            )
        } else {
            format!(
                "Đây là tín hiệu hệ thống xử lý ngầm (không hiển thị như tin nhắn của người dùng).\n\
{relay_note}\n\
Nếu còn bước thao tác tiếp theo trên máy thì gọi ngay `[[CALL]]` / `[[PATCH]]` trong codeblock 4-backtick ```` ```markdown ```` chứa `[[RESP]]...[[/RESP]]`; nếu đã xong hết thì tổng hợp gọn gàng và mạch lạc kết quả của toàn bộ tác vụ nền trên bằng tiếng Việt tự nhiên, không lặp lại khung thô `[TÍN HIỆU TIẾP NỐI ...]`."
            )
        }
    } else {
        format!(
            "Đây là cập nhật sớm từ hệ thống (chưa phải tất cả tác vụ nền đều xong — có job lỗi/timeout hoặc bật `notify_each`).\n\
{relay_note}\n\
Hãy báo rõ trạng thái/vướng mắc của job vừa kết thúc, nhắc còn tác vụ nào đang chạy nền, và tiếp tục xử lý hoặc đề xuất bước khắc phục theo `[MỤC TIÊU ĐANG LÀM]` (không lặp lại khung thô `[CẬP NHẬT TÁC VỤ NỀN ...]`)."
        )
    };
    sections.push(instruction);
    sections.join("\n\n")
}

fn resolve_safe_workdir(raw: Option<&str>, fallback: &Path) -> Result<PathBuf, String> {
    let candidate = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw_dir) => {
            let p = PathBuf::from(raw_dir);
            if p.is_absolute() {
                p
            } else {
                fallback.join(p)
            }
        }
        None => fallback.to_path_buf(),
    };
    if local_tools::is_path_denied(&candidate) {
        return Err("Thư mục `workdir` nằm trong vùng bị chặn bởi Hard Denylist.".to_string());
    }
    if !candidate.is_dir() {
        return Err(format!(
            "Thư mục `workdir` không tồn tại: {}",
            candidate.display()
        ));
    }
    Ok(candidate)
}

fn join_raw_stdout_stderr(stdout: &str, stderr: &str) -> String {
    let out = stdout.trim();
    let err = stderr.trim();
    match (out.is_empty(), err.is_empty()) {
        (true, true) => String::new(),
        (false, true) => out.to_string(),
        (true, false) => format!("[stderr]\n{err}"),
        (false, false) => format!("{out}\n\n[stderr]\n{err}"),
    }
}

fn take_tail_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let tail: String = text.chars().skip(total.saturating_sub(max_chars)).collect();
    format!("[... Đã lược bớt phần đầu output ...]\n{tail}")
}

fn truncate_inline(text: &str, max_chars: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = one_line.chars().count();
    if count <= max_chars {
        return one_line;
    }
    let head: String = one_line.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

fn prune_finished_jobs(map: &mut HashMap<String, ManagedJob>) {
    if map.len() < MAX_STORED_JOBS {
        return;
    }
    let mut finished: Vec<(String, u64)> = map
        .iter()
        .filter(|(_, v)| v.record.status != AsyncJobStatus::Running)
        .map(|(k, v)| (k.clone(), v.record.started_at_ms))
        .collect();
    finished.sort_by_key(|(_, ts)| *ts);
    let drop_count = (map.len() + 1).saturating_sub(MAX_STORED_JOBS);
    for (key, _) in finished.into_iter().take(drop_count) {
        map.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StepChecklistStatus;
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, HubError, ProviderId,
        SurfaceAcquireRequest, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DummyHost;
    #[async_trait::async_trait]
    impl BrowserSurfaceHost for DummyHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1".into(),
                target_url: "https://example.com".into(),
                reused: true,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _id: &str, _retain: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _p: ProviderId,
            _id: &str,
            _m: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    struct CaptureProvider {
        calls: Arc<AtomicUsize>,
        prompts: Arc<Mutex<Vec<String>>>,
        efforts: Arc<Mutex<Vec<Option<String>>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for CaptureProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com/app"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut g) = self.prompts.lock() {
                g.push(input.prompt);
            }
            if let Ok(mut g) = self.efforts.lock() {
                g.push(input.reasoning_effort);
            }
            Ok(WebTextTurnOutput {
                raw_response: "[[RESP]]Tác vụ nền đã hoàn tất OK![[/RESP]]".into(),
                conversation_id: Some("conv_async".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    fn make_test_assistant(
        tmp: &Path,
        calls: Arc<AtomicUsize>,
        prompts: Arc<Mutex<Vec<String>>>,
        efforts: Arc<Mutex<Vec<Option<String>>>>,
    ) -> AssistantService {
        let profiles = ProfileStore::new(tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(CaptureProvider {
            calls,
            prompts,
            efforts,
        }));
        let svc = AssistantService::new(tmp, engine);
        let mut asst_cfg = svc.get_config().expect("cfg");
        asst_cfg.security_full_access = true;
        asst_cfg.codex_mcp_enabled = false;
        asst_cfg.default_model = "gemini/auto".into();
        svc.save_config(&asst_cfg).expect("save cfg");
        svc
    }

    fn sample_steps() -> Vec<StepChecklistItem> {
        vec![
            StepChecklistItem {
                title: "Đọc mã nguồn".into(),
                status: StepChecklistStatus::Done,
                elapsed_ms: Some(120),
                started_at_ms: None,
            },
            StepChecklistItem {
                title: "Chạy 2 job nền".into(),
                status: StepChecklistStatus::InProgress,
                elapsed_ms: None,
                started_at_ms: Some(100),
            },
            StepChecklistItem {
                title: "Tổng hợp & gửi Telegram".into(),
                status: StepChecklistStatus::Pending,
                elapsed_ms: None,
                started_at_ms: None,
            },
        ]
    }

    #[tokio::test]
    async fn async_exec_returns_job_id_and_wakes_original_thread_on_completion() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), prompts.clone(), efforts.clone());

        let tid = "assistant:desk_origin_1";
        svc.record_thread_with_source(tid, "Luồng gốc", "desktop", "gemini/auto", None);
        let mut rt_rx = svc.subscribe_realtime();

        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: Some("high".into()),
            origin_turn_id: "turn_orig_1".into(),
            original_goal: "Ghi log 10 lần xong gửi Telegram cho mình".into(),
            active_steps: sample_steps(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };
        let reply = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({
                    "action": "start",
                    "purpose": "Ghi log thử nghiệm",
                    "cmd": "node -e \"setTimeout(() => console.log('ASYNC_CALLBACK_OK'), 150)\""
                }),
            )
            .await
            .expect("start ok");
        assert!(reply.contains("job_"));

        let jobs = svc.async_jobs().list(Some(tid));
        assert_eq!(jobs.len(), 1);
        let job_id = jobs[0].id.clone();
        assert_eq!(jobs[0].purpose.as_deref(), Some("Ghi log thử nghiệm"));
        assert_eq!(jobs[0].origin_turn_id, "turn_orig_1");

        let mut done = false;
        for _ in 0..300 {
            if calls.load(Ordering::SeqCst) >= 1
                && !svc.is_thread_turn_active(tid)
                && svc
                    .store()
                    .and_then(|s| s.list_messages(tid, None, 10).ok())
                    .is_some_and(|ms| ms.iter().any(|m| m.source == "async_job"))
            {
                done = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(done, "callback không được kích hoạt sau khi job nền thoát");

        let prompt_seen = prompts.lock().expect("lock")[0].clone();
        assert!(prompt_seen.contains(&job_id));
        assert!(prompt_seen.contains("ASYNC_CALLBACK_OK"));
        assert!(prompt_seen.contains("[MỤC TIÊU ĐANG LÀM]"));
        assert!(prompt_seen.contains("Ghi log 10 lần xong gửi Telegram cho mình"));
        assert!(prompt_seen.contains("Tổng hợp & gửi Telegram"));
        assert!(prompt_seen.contains("memory_manage"));
        assert_eq!(
            efforts.lock().expect("lock")[0].as_deref(),
            Some("high"),
            "phải truyền nguyên reasoning_effort sang callback"
        );

        let store = svc.store().expect("store");
        let thread = store.get_thread(tid).expect("get").expect("exists");
        assert_eq!(thread.source, "desktop");
        let msgs = store.list_messages(tid, None, 10).expect("msgs");
        assert!(
            !msgs.iter().any(|m| m.role == "user"),
            "callback tác vụ nền không được tạo bong bóng tin nhắn user"
        );
        let cb_msg = msgs
            .iter()
            .find(|m| m.role == "assistant" && m.source == "async_job")
            .expect("cb msg");
        assert!(cb_msg.content.contains("Tác vụ nền đã hoàn tất OK!"));
        let ts_json: Value =
            serde_json::from_str(cb_msg.tool_summary.as_deref().expect("tool_summary"))
                .expect("json");
        assert_eq!(ts_json["originTurnId"], "turn_orig_1");
        assert_eq!(ts_json["asyncJobIds"][0], job_id);

        // Kiểm chứng bản ghi đã được lưu xuống SQLite.
        let persisted = store.list_async_jobs(Some(tid), 10).expect("persisted");
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].status, "completed");

        let mut saw_running_ev = false;
        let mut saw_completed_ev = false;
        let mut saw_silent_turn_started = false;
        while let Ok(ev) = rt_rx.try_recv() {
            match ev {
                AssistantRealtimeEvent::AsyncJobUpdated { job } => {
                    if job.id == job_id && job.status == AsyncJobStatus::Running {
                        saw_running_ev = true;
                    }
                    if job.id == job_id && job.status == AsyncJobStatus::Completed {
                        saw_completed_ev = true;
                    }
                }
                AssistantRealtimeEvent::TurnStarted {
                    source,
                    user_message,
                    focus,
                    ..
                } if source == "async_job" => {
                    assert!(user_message.is_none());
                    assert!(focus.is_some());
                    saw_silent_turn_started = true;
                }
                _ => {}
            }
        }
        assert!(saw_running_ev, "phải phát AsyncJobUpdated(Running)");
        assert!(saw_completed_ev, "phải phát AsyncJobUpdated(Completed)");
        assert!(saw_silent_turn_started, "phải phát TurnStarted silent");

        let status_out = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({ "action": "status", "job_id": job_id }),
            )
            .await
            .expect("status");
        assert!(status_out.contains("completed"));
        assert!(status_out.contains("ASYNC_CALLBACK_OK"));

        let denied = svc
            .async_jobs()
            .execute_tool(
                svc,
                ctx,
                &serde_json::json!({ "action": "start", "cmd": "cat ~/.ssh/id_rsa" }),
            )
            .await;
        assert!(denied.is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn fan_in_batches_two_parallel_jobs_into_one_callback_with_goal_and_steps() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-fanin-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), prompts.clone(), efforts);

        let tid = "assistant:desk_fanin_1";
        svc.record_thread_with_source(tid, "Fan-in demo", "desktop", "gemini/auto", None);
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: Some("medium".into()),
            origin_turn_id: "turn_fanin_1".into(),
            original_goal: "Tính tổng điểm JOB_A + JOB_B và lập bảng kết luận".into(),
            active_steps: sample_steps(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };

        let _ = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({
                    "action": "start",
                    "purpose": "Job A",
                    "cmd": "node -e \"setTimeout(() => console.log('JOB_A=42'), 120)\""
                }),
            )
            .await
            .expect("start A");
        let _ = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx,
                &serde_json::json!({
                    "action": "start",
                    "purpose": "Job B",
                    "cmd": "node -e \"setTimeout(() => console.log('JOB_B=58'), 450)\""
                }),
            )
            .await
            .expect("start B");

        // Chờ cả 2 job kết thúc và callback chạy xong hoàn toàn.
        let mut ready = false;
        for _ in 0..300 {
            if !svc
                .async_jobs()
                .has_running_jobs_for_origin_turn("turn_fanin_1")
                && !svc.is_thread_turn_active(tid)
                && svc
                    .store()
                    .and_then(|s| s.list_messages(tid, None, 10).ok())
                    .is_some_and(|ms| ms.iter().any(|m| m.source == "async_job"))
            {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(ready, "fan-in callback chưa chạy");
        // Đợi thêm để chắc chắn không có callback thứ 2.
        tokio::time::sleep(Duration::from_millis(400)).await;
        let async_msgs: Vec<_> = svc
            .store()
            .expect("store")
            .list_messages(tid, None, 20)
            .expect("list")
            .into_iter()
            .filter(|m| m.source == "async_job")
            .collect();
        assert_eq!(
            async_msgs.len(),
            1,
            "Fan-in phải gom 2 job thành ĐÚNG 1 tin nhắn callback"
        );
        let all_prompts = prompts.lock().expect("lock").clone();
        let prompt_seen = all_prompts[0].clone();
        assert!(prompt_seen.contains("ĐÃ HOÀN TẤT 2/2 JOB"));
        assert!(prompt_seen.contains("JOB_A=42"));
        assert!(prompt_seen.contains("JOB_B=58"));
        assert!(prompt_seen.contains("Tính tổng điểm JOB_A + JOB_B"));
        assert!(
            all_prompts
                .iter()
                .skip(1)
                .all(|p| !p.contains("TÍN HIỆU TIẾP NỐI")),
            "Không được phát sinh callback async_job thứ 2"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn fan_in_wakes_early_when_sibling_fails() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-failfast-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), prompts.clone(), efforts);

        let tid = "assistant:desk_failfast_1";
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: None,
            origin_turn_id: "turn_failfast_1".into(),
            original_goal: "Kiểm tra build song song".into(),
            active_steps: sample_steps(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };

        let _ = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({
                    "action": "start",
                    "purpose": "Job lỗi",
                    "cmd": "node -e \"setTimeout(() => { console.error('BOOM'); process.exit(2); }, 100)\""
                }),
            )
            .await
            .expect("start fail job");
        let _ = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx,
                &serde_json::json!({
                    "action": "start",
                    "purpose": "Job dài",
                    "cmd": "node -e \"setTimeout(() => console.log('SLOW_OK'), 6000)\""
                }),
            )
            .await
            .expect("start slow job");

        let mut woke_early = false;
        for _ in 0..100 {
            if calls.load(Ordering::SeqCst) >= 1 {
                woke_early = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            woke_early,
            "job lỗi phải đánh thức sớm dù job anh em còn chạy"
        );
        assert!(svc
            .async_jobs()
            .has_running_jobs_for_origin_turn("turn_failfast_1"));
        let prompt_seen = prompts.lock().expect("lock")[0].clone();
        assert!(prompt_seen.contains("CẬP NHẬT TÁC VỤ NỀN SỚM"));
        assert!(prompt_seen.contains("BOOM"));
        assert!(prompt_seen.contains("vẫn đang chạy"));

        // Hủy job chậm để dọn sạch test.
        for j in svc.async_jobs().list_running(Some(tid)) {
            let _ = svc.async_jobs().cancel(&j.id);
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn async_exec_cancel_stops_job_without_callback() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-cancel-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), prompts, efforts);

        let tid = "assistant:desk_cancel_1";
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: None,
            origin_turn_id: "turn_cancel_1".into(),
            original_goal: "Hủy job nền".into(),
            active_steps: Vec::new(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };
        let _ = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({
                    "action": "start",
                    "cmd": "node -e \"setTimeout(() => console.log('SHOULD_NOT_FIRE'), 10000)\""
                }),
            )
            .await
            .expect("start ok");
        let job_id = svc.async_jobs().list(Some(tid))[0].id.clone();

        let cancel_msg = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx,
                &serde_json::json!({ "action": "cancel", "job_id": job_id }),
            )
            .await
            .expect("cancel ok");
        assert!(cancel_msg.contains("canceled"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_async_callback_prompt_preserves_text_relay_context_for_both_exec_modes() {
        let rec = AsyncJobRecord {
            id: "job_6e751582".into(),
            thread_id: "assistant:desk_test".into(),
            cmd: "node tham-khao/_fetch.mjs".into(),
            workdir: "/tmp/demo".into(),
            status: AsyncJobStatus::Completed,
            pid: None,
            exit_code: Some(0),
            output_tail: "Fetched 11 diagram images".into(),
            output_file_path: None,
            started_at_ms: 1000,
            finished_at_ms: Some(4500),
            elapsed_ms: Some(3500),
            origin_turn_id: "turn_1".into(),
            purpose: Some("Tải 11 ảnh sơ đồ".into()),
            notify_each: false,
            timeout_secs: 600,
        };
        let cont = TaskContinuationContext {
            origin_turn_id: "turn_1".into(),
            original_goal: "Sinh đủ 8 file HTML và kiểm chứng link/img".into(),
            checklist_steps: Vec::new(),
            reasoning_effort: None,
            origin_message_id: None,
        };

        let with_exec = build_async_callback_prompt(std::slice::from_ref(&rec), &[], &cont, true);
        assert!(with_exec.contains("Lưu ý cầu nối Text-Relay"));
        assert!(with_exec.contains("exec_command"));
        assert!(with_exec.contains("apply_patch"));
        assert!(with_exec.contains("[[PATCH]]"));
        assert!(with_exec.contains("KHÔNG** viết bài tổng kết kết thúc sớm"));

        let safe_mode = build_async_callback_prompt(&[rec], &[], &cont, false);
        assert!(safe_mode.contains("Lưu ý cầu nối Text-Relay"));
        assert!(safe_mode.contains("read_file"));
        assert!(!safe_mode.contains("có sẵn `exec_command`"));
        assert!(with_exec.contains("memory_manage"));
        assert!(with_exec.contains("chưa được kiểm chứng đầy đủ"));
    }

    #[tokio::test]
    async fn async_exec_start_and_status_warn_against_polling_in_same_turn() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-async-poll-hint-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls, prompts, efforts);

        let tid = "assistant:desk_poll_hint_1";
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: None,
            origin_turn_id: "turn_poll_hint_1".into(),
            original_goal: "Kiểm thử không poll lặp".into(),
            active_steps: Vec::new(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };
        let start_out = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({
                    "action": "start",
                    "cmd": "node -e \"setTimeout(() => console.log('DONE'), 5000)\""
                }),
            )
            .await
            .expect("start ok");
        assert!(start_out.contains("KHÔNG gọi lặp `async_exec(action: \"status\")`"));
        assert!(start_out.contains("kết thúc phản hồi tạm thời ngay"));

        let job_id = svc.async_jobs().list(Some(tid))[0].id.clone();
        let status_out = svc
            .async_jobs()
            .execute_tool(
                svc.clone(),
                ctx.clone(),
                &serde_json::json!({ "action": "status", "job_id": job_id }),
            )
            .await
            .expect("status ok");
        assert!(status_out.contains("KHÔNG tiếp tục gọi lặp `async_exec(action: \"status\")`"));

        let _ = svc
            .async_jobs()
            .execute_tool(
                svc,
                ctx,
                &serde_json::json!({ "action": "cancel", "job_id": job_id }),
            )
            .await;
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn async_job_saves_full_output_to_tier_b_store_and_references_it_in_callback_prompt() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-tb-{}", Uuid::new_v4()));
        let calls = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let efforts = Arc::new(Mutex::new(Vec::new()));
        let svc = make_test_assistant(&tmp, calls, prompts, efforts);
        let workdir = tmp.join("ws");
        fs::create_dir_all(&workdir).expect("ws");
        let tid = "assistant:desk_async_tb";
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: workdir,
            allow_exec: true,
            model: Some("gemini/auto".into()),
            reasoning_effort: None,
            origin_turn_id: "origin_tb_1".into(),
            original_goal: "Chạy lệnh in log dài".into(),
            active_steps: Vec::new(),
            default_delivery_chat_id: None,
            default_delivery_topic_id: None,
        };
        let long_out = format!("HEAD_MARKER\n{}\nTAIL_MARKER", "L".repeat(8_000));
        let job_id = "job_tb01".to_string();
        let rec = AsyncJobRecord {
            id: job_id.clone(),
            thread_id: tid.into(),
            origin_turn_id: "origin_tb_1".into(),
            purpose: Some("Test log dài".into()),
            cmd: "echo long".into(),
            workdir: tmp.display().to_string(),
            pid: None,
            status: AsyncJobStatus::Running,
            exit_code: None,
            output_tail: String::new(),
            output_file_path: None,
            notify_each: false,
            started_at_ms: unix_now_ms(),
            finished_at_ms: None,
            elapsed_ms: None,
            timeout_secs: 60,
        };
        let cont = TaskContinuationContext {
            origin_turn_id: "origin_tb_1".into(),
            original_goal: "Chạy lệnh in log dài".into(),
            checklist_steps: Vec::new(),
            reasoning_effort: None,
            origin_message_id: None,
        };
        svc.async_jobs().jobs.lock().expect("lock").insert(
            job_id.clone(),
            ManagedJob {
                record: rec,
                continuation: cont.clone(),
                callback_dispatched: false,
                cancel_tx: None,
                saved_output_ref: None,
            },
        );

        svc.async_jobs()
            .clone()
            .finalize_and_dispatch_callback(
                svc.clone(),
                ctx.clone(),
                job_id.clone(),
                ctx.workspace.clone(),
                AsyncJobStatus::Completed,
                Some(0),
                long_out,
                150,
                true,
            )
            .await;

        let jobs = svc.async_jobs().list(Some(tid));
        let done = jobs.iter().find(|j| j.id == job_id).expect("found");
        let saved_path = done
            .output_file_path
            .as_deref()
            .expect("expected output_file_path");
        let disk_content = fs::read_to_string(saved_path).expect("read saved output");
        assert!(disk_content.contains("HEAD_MARKER"));
        assert!(disk_content.contains("TAIL_MARKER"));

        let prompt = build_async_callback_prompt(std::slice::from_ref(done), &[], &cont, true);
        assert!(prompt.contains("Bản đầy đủ đã lưu tạm"));
        assert!(prompt.contains(saved_path));
        let _ = fs::remove_dir_all(&tmp);
    }
}
