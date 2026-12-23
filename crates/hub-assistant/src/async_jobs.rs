//! Quản lý tác vụ chạy nền (`async_exec`) kèm callback đánh thức đúng `thread_id` gốc ngay khi hoàn tất.
//!
//! Thay vì phải tách lệnh dài ra chạy ngầm rồi đặt `cronjob_manage` theo phút cố định,
//! `async_exec` trả về `job_id` ngay lập tức; khi tiến trình thoát (hoặc hết timeout),
//! `AsyncExecManager` tự gọi lại `AssistantService::run_text_chat_with_options` trên đúng luồng chat gốc.

use crate::desktop_tools::DesktopBuiltinTools;
use crate::local_tools;
use crate::scheduler::unix_now_ms;
use crate::{AssistantChatOptions, AssistantRealtimeEvent, AssistantService};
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
const MAX_STORED_JOBS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsyncJobStatus {
    Running,
    Completed,
    Failed,
    TimedOut,
    Canceled,
}

impl AsyncJobStatus {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Canceled => "canceled",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsyncJobRecord {
    pub id: String,
    pub thread_id: String,
    pub cmd: String,
    pub workdir: String,
    pub pid: Option<u32>,
    pub status: AsyncJobStatus,
    pub exit_code: Option<i32>,
    pub output_tail: String,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub timeout_secs: u64,
}

/// Ngữ cảnh nguồn gốc để callback đánh thức đúng thread/channel ban đầu.
#[derive(Debug, Clone)]
pub struct AsyncJobContext {
    pub thread_id: String,
    pub workspace: PathBuf,
    pub allow_exec: bool,
    pub model: Option<String>,
    pub default_delivery_chat_id: Option<i64>,
    pub default_delivery_topic_id: Option<i64>,
}

struct ManagedJob {
    record: AsyncJobRecord,
    cancel_tx: Option<oneshot::Sender<()>>,
}

/// Trình quản lý tác vụ nền in-process của `AssistantService`.
#[derive(Default)]
pub struct AsyncExecManager {
    jobs: Mutex<HashMap<String, ManagedJob>>,
    realtime_tx: Option<tokio::sync::broadcast::Sender<AssistantRealtimeEvent>>,
}

impl AsyncExecManager {
    pub fn new() -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
            realtime_tx: None,
        }
    }

    pub fn with_realtime(tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>) -> Self {
        Self {
            jobs: Mutex::new(HashMap::new()),
            realtime_tx: Some(tx),
        }
    }

    fn emit_update(&self, record: &AsyncJobRecord) {
        if let Some(tx) = &self.realtime_tx {
            let _ = tx.send(AssistantRealtimeEvent::AsyncJobUpdated {
                job: record.clone(),
            });
        }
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

    pub fn get(&self, job_id: &str) -> Option<AsyncJobRecord> {
        let target = job_id.trim();
        let guard = self.jobs.lock().ok()?;
        guard.get(target).map(|m| m.record.clone())
    }

    pub fn cancel(&self, job_id: &str) -> Result<AsyncJobRecord, String> {
        let target = job_id.trim();
        let (record, changed) = {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "Khóa AsyncExecManager bị lỗi.".to_string())?;
            let entry = guard
                .get_mut(target)
                .ok_or_else(|| format!("Không tìm thấy tác vụ nền `{target}`."))?;
            if entry.record.status != AsyncJobStatus::Running {
                (entry.record.clone(), false)
            } else {
                entry.record.status = AsyncJobStatus::Canceled;
                entry.record.finished_at_ms = Some(unix_now_ms());
                if let Some(tx) = entry.cancel_tx.take() {
                    let _ = tx.send(());
                }
                (entry.record.clone(), true)
            }
        };
        if changed {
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
            if args.get("cmd").and_then(Value::as_str).is_some() {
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
                        format!(
                            "- `{}` [{}]{exit_part} `{}`",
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
                let tail = if rec.output_tail.trim().is_empty() {
                    "(chưa có output)".to_string()
                } else {
                    rec.output_tail.clone()
                };
                Ok(format!(
                    "Tác vụ `{}`:\n- Trạng thái: `{}`\n- Lệnh: `{}`\n- Mã thoát: {exit_text}\n- Thư mục: `{}`\n- Output cuối:\n{tail}",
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
                let job = self.start_job(assistant, ctx, cmd, workdir, timeout_secs)?;
                Ok(format!(
                    "Đã khởi chạy tác vụ nền `{}` (pid: {}, timeout: {}s, cwd: `{}`). Khi tiến trình kết thúc, app sẽ tự động gửi output cuối lại đúng cuộc trò chuyện này để mình báo ngay cho bạn — không cần tạo cron hẹn giờ.",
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

        let record = AsyncJobRecord {
            id: job_id.clone(),
            thread_id: ctx.thread_id.clone(),
            cmd: cmd_str.clone(),
            workdir: workdir.display().to_string(),
            pid,
            status: AsyncJobStatus::Running,
            exit_code: None,
            output_tail: String::new(),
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
                    cancel_tx: Some(cancel_tx),
                },
            );
        }
        self.emit_update(&record);

        let manager = self.clone();
        let job_id_task = job_id.clone();
        let workdir_task = workdir.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let timeout_dur = Duration::from_secs(timeout_secs);
            let wait_fut = child.wait_with_output();

            let (final_status, exit_code, output_tail, should_callback) = tokio::select! {
                _ = cancel_rx => {
                    // `child` bị drop với `kill_on_drop(true)`.
                    (AsyncJobStatus::Canceled, None, "Tác vụ đã bị hủy bởi người dùng.".to_string(), false)
                }
                timed = tokio::time::timeout(timeout_dur, wait_fut) => {
                    match timed {
                        Ok(Ok(out)) => {
                            let stdout = String::from_utf8_lossy(&out.stdout);
                            let stderr = String::from_utf8_lossy(&out.stderr);
                            let combined = format_combined_output(&stdout, &stderr);
                            let status = if out.status.success() {
                                AsyncJobStatus::Completed
                            } else {
                                AsyncJobStatus::Failed
                            };
                            (status, out.status.code(), combined, true)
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
            let finished_at_ms = unix_now_ms();
            let updated_record = {
                if let Ok(mut guard) = manager.jobs.lock() {
                    if let Some(entry) = guard.get_mut(&job_id_task) {
                        if entry.record.status == AsyncJobStatus::Canceled {
                            entry.cancel_tx = None;
                            return;
                        }
                        entry.record.status = final_status;
                        entry.record.exit_code = exit_code;
                        entry.record.output_tail = output_tail.clone();
                        entry.record.finished_at_ms = Some(finished_at_ms);
                        entry.record.elapsed_ms = Some(elapsed_ms);
                        entry.cancel_tx = None;
                        Some(entry.record.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(rec) = updated_record.as_ref() {
                manager.emit_update(rec);
            }

            if !should_callback {
                return;
            }

            // Chờ gọn tối đa 30s nếu lượt chat gốc trên cùng thread chưa kết thúc để tránh tranh chấp `active_turns`.
            for _ in 0..120 {
                if !assistant.is_thread_turn_active(&ctx.thread_id) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }

            let elapsed_sec = format!("{:.1}s", (elapsed_ms as f64) / 1000.0);
            let exit_label = exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "none".to_string());
            let shown_output = if output_tail.trim().is_empty() {
                "(output trống)".to_string()
            } else {
                output_tail.clone()
            };
            let callback_prompt = format!(
                "[KẾT QUẢ TÁC VỤ NỀN · {job_id_task}]\n\
Lệnh: `{cmd_str}`\n\
Trạng thái: `{}` | Mã thoát: `{exit_label}` | Thời gian: `{elapsed_sec}`\n\
Output cuối:\n{shown_output}\n\n\
Đây là kết quả hệ thống xử lý ngầm (không hiển thị như tin nhắn của người dùng). Hãy báo thẳng và tóm tắt ngắn gọn kết quả tác vụ nền này bằng tiếng Việt tự nhiên, không cần lặp lại khung thô `[KẾT QUẢ TÁC VỤ NỀN ...]`.",
                final_status.as_label()
            );
            let focus_text =
                format!("Tác vụ nền {job_id_task} hoàn tất · Đang tổng hợp kết quả...");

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

            let res = assistant
                .run_text_chat_with_options(
                    chat_key,
                    &callback_prompt,
                    AssistantChatOptions {
                        turn_id: Some(format!("async_{job_id_task}_{finished_at_ms}")),
                        model_override: ctx.model.as_deref(),
                        source: Some("async_job"),
                        disable_memory_write: true,
                        allow_exec_override: Some(ctx.allow_exec),
                        workspace_override: Some(workdir_task),
                        builtin_tools: Some(desktop_tools),
                        default_delivery_chat_id: ctx.default_delivery_chat_id,
                        default_delivery_topic_id: ctx.default_delivery_topic_id,
                        silent_user_prompt: true,
                        initial_focus: Some(&focus_text),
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
                    "job_id={job_id_task}, status={}, exit={exit_label}, thread={}",
                    final_status.as_label(),
                    ctx.thread_id
                ),
                res.is_ok(),
            );
        });

        Ok(record)
    }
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

fn format_combined_output(stdout: &str, stderr: &str) -> String {
    let out = stdout.trim();
    let err = stderr.trim();
    let joined = match (out.is_empty(), err.is_empty()) {
        (true, true) => String::new(),
        (false, true) => out.to_string(),
        (true, false) => format!("[stderr]\n{err}"),
        (false, false) => format!("{out}\n\n[stderr]\n{err}"),
    };
    take_tail_chars(&joined, MAX_OUTPUT_TAIL_CHARS)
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
        last_prompt: Arc<Mutex<String>>,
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
            if let Ok(mut g) = self.last_prompt.lock() {
                *g = input.prompt;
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
        last_prompt: Arc<Mutex<String>>,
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
        engine.register_text_provider(Arc::new(CaptureProvider { calls, last_prompt }));
        let svc = AssistantService::new(tmp, engine);
        let mut asst_cfg = svc.get_config().expect("cfg");
        asst_cfg.security_full_access = true;
        asst_cfg.codex_mcp_enabled = false;
        asst_cfg.default_model = "gemini/auto".into();
        svc.save_config(&asst_cfg).expect("save cfg");
        svc
    }

    #[tokio::test]
    async fn async_exec_returns_job_id_and_wakes_original_thread_on_completion() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let last_prompt = Arc::new(Mutex::new(String::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), last_prompt.clone());

        let tid = "assistant:desk_origin_1";
        svc.record_thread_with_source(tid, "Luồng gốc", "desktop", "gemini/auto", None);
        let mut rt_rx = svc.subscribe_realtime();

        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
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
                    "cmd": "node -e \"setTimeout(() => console.log('ASYNC_CALLBACK_OK'), 200)\""
                }),
            )
            .await
            .expect("start ok");
        assert!(reply.contains("job_"));

        let jobs = svc.async_jobs().list(Some(tid));
        assert_eq!(jobs.len(), 1);
        let job_id = jobs[0].id.clone();

        // Chờ callback đánh thức thread gốc (nới rộng lên 15s cho runner Windows tải cao).
        let mut done = false;
        for _ in 0..300 {
            if calls.load(Ordering::SeqCst) >= 1 {
                done = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(done, "callback không được kích hoạt sau khi job nền thoát");

        let prompt_seen = last_prompt.lock().expect("lock").clone();
        assert!(prompt_seen.contains(&job_id));
        assert!(prompt_seen.contains("ASYNC_CALLBACK_OK"));

        let store = svc.store().expect("store");
        let thread = store.get_thread(tid).expect("get").expect("exists");
        // Đảm bảo không làm mất source desktop gốc.
        assert_eq!(thread.source, "desktop");
        let msgs = store.list_messages(tid, None, 10).expect("msgs");
        assert!(
            !msgs.iter().any(|m| m.role == "user"),
            "callback tác vụ nền không được tạo bong bóng tin nhắn user"
        );
        assert!(msgs.iter().any(|m| {
            m.role == "assistant"
                && m.source == "async_job"
                && m.content.contains("Tác vụ nền đã hoàn tất OK!")
        }));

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

        // Kiểm tra chặn lệnh denylist.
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
    async fn async_exec_cancel_stops_job_without_callback() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-cancel-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let calls = Arc::new(AtomicUsize::new(0));
        let last_prompt = Arc::new(Mutex::new(String::new()));
        let svc = make_test_assistant(&tmp, calls.clone(), last_prompt);

        let tid = "assistant:desk_cancel_1";
        let ctx = AsyncJobContext {
            thread_id: tid.into(),
            workspace: tmp.clone(),
            allow_exec: true,
            model: Some("gemini/auto".into()),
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
}
