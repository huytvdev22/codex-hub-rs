//! Kho lịch `~/.codex-hub/schedules.json` (quyền `0600`, tương thích ngược `codex-hub mcp schedule`)
//! + Parser 5-field cron / interval / one-shot ISO theo múi giờ (mặc định `Asia/Ho_Chi_Minh`)
//! + `SchedulerRunner` in-process bảo đảm an toàn cho Web AI & máy Mac ngủ dậy.

use crate::media_inbox::ChatAttachment;
use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;
use uuid::Uuid;

pub const SCHEDULES_FILE: &str = "schedules.json";
pub const CRON_LOCK_FILE: &str = ".cron.lock";
pub const SCRIPTS_DIR_NAME: &str = "scripts";
pub const DEFAULT_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
pub const DEFAULT_GRACE_MINUTES: u32 = 15;
pub const MAX_FAILURE_STREAK_BEFORE_PAUSE: u32 = 3;
pub const PRE_SCRIPT_TIMEOUT_SECS: u64 = 60;
pub const MAX_PRE_SCRIPT_OUTPUT_CHARS: usize = 12_000;
pub const JOB_HARD_TIMEOUT_SECS: u64 = 300;

fn default_true() -> bool {
    true
}

fn default_tz() -> String {
    DEFAULT_TIMEZONE.to_string()
}

fn default_delivery_mode() -> String {
    "telegram".to_string()
}

fn default_grace_minutes() -> u32 {
    DEFAULT_GRACE_MINUTES
}

/// Một công việc lập lịch trong `~/.codex-hub/schedules.json` (tương thích ngược schema cũ).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleEntry {
    pub id: String,
    pub title: String,
    #[serde(alias = "cron_or_time")]
    pub cron_or_time: String,
    #[serde(default = "default_tz")]
    pub timezone: String,
    pub prompt: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub model: Option<String>,
    /// Mã chuyên gia (`agent_id`) phụ trách chạy lịch tự động này (`None` = chuyên gia mặc định).
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Tên tệp `.mjs` nằm bên trong `~/.codex-hub/scripts/` chạy bằng `node` trước khi gọi AI.
    #[serde(default)]
    pub pre_script: Option<String>,
    /// Lệnh shell/PowerShell inline chạy trước khi gọi AI (chỉ hoạt động khi `allow_exec = true`).
    #[serde(default)]
    pub pre_command: Option<String>,
    /// Thread đích để đẩy kết quả cron thẳng về cuộc trò chuyện gốc (thay vì tách thread `cron:<id>`).
    #[serde(default)]
    pub target_thread_id: Option<String>,
    /// `"telegram"` | `"desktop_only"`.
    #[serde(default = "default_delivery_mode")]
    pub delivery_mode: String,
    #[serde(default)]
    pub delivery_chat_id: Option<i64>,
    #[serde(default)]
    pub delivery_topic_id: Option<i64>,
    /// Cửa sổ chạy bù (phút). `0` = qua giờ là bỏ qua, tuyệt đối không chạy dồn.
    #[serde(default = "default_grace_minutes")]
    pub grace_minutes: u32,
    /// Quyền chạy `exec_command` riêng cho job (mặc định `false` để bảo vệ khi chạy ngầm).
    #[serde(default)]
    pub allow_exec: bool,
    #[serde(default)]
    pub next_run_at_ms: Option<u64>,
    #[serde(default)]
    pub last_run_at_ms: Option<u64>,
    #[serde(default)]
    pub last_status: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub failure_streak: u32,
    #[serde(default)]
    pub run_count: u64,
}

#[derive(Debug, Clone, Default)]
pub struct NewScheduleInput {
    pub title: String,
    pub cron_or_time: String,
    pub timezone: Option<String>,
    pub prompt: String,
    pub model: Option<String>,
    pub agent_id: Option<String>,
    pub pre_script: Option<String>,
    pub pre_command: Option<String>,
    pub target_thread_id: Option<String>,
    pub delivery_mode: Option<String>,
    pub delivery_chat_id: Option<i64>,
    pub delivery_topic_id: Option<i64>,
    pub grace_minutes: Option<u32>,
    pub allow_exec: bool,
    pub enabled: bool,
}

/// Giao diện giao hàng kết quả cron (triển khai bởi `TelegramBridge`).
#[async_trait::async_trait]
pub trait ScheduleDeliverySink: Send + Sync {
    async fn deliver_schedule_result(
        &self,
        job: &ScheduleEntry,
        text: &str,
        attachments: &[ChatAttachment],
        is_alert: bool,
    ) -> Result<(), String>;
}

/// Kho lưu trữ đồng bộ `~/.codex-hub/schedules.json` dùng chung cho `hub-assistant`, `hub-api`, `hub-telegram` và `hub-cli`.
#[derive(Debug, Clone)]
pub struct ScheduleStore {
    hub_home: PathBuf,
    path: PathBuf,
}

impl ScheduleStore {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        let hub_home = hub_home.into();
        let path = hub_home.join(SCHEDULES_FILE);
        Self { hub_home, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn scripts_dir(&self) -> PathBuf {
        self.hub_home.join(SCRIPTS_DIR_NAME)
    }

    pub fn list(&self) -> Vec<ScheduleEntry> {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<ScheduleEntry>>(&raw).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<ScheduleEntry> {
        let target = id.trim();
        self.list().into_iter().find(|s| s.id == target)
    }

    pub fn save_all(&self, items: &[ScheduleEntry]) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(items)
            .map_err(|e| HubError::Internal(format!("Serialize schedules.json lỗi: {e}")))?;
        atomic_write_private_file(&self.path, &bytes)
    }

    pub fn clear_deleted_agent_references(&self, agent_id: &str) -> Result<(), HubError> {
        let clean = agent_id.trim();
        if clean.is_empty() || !self.path.is_file() {
            return Ok(());
        }
        let mut items = self.list();
        let mut changed = false;
        for item in &mut items {
            if item
                .agent_id
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(clean))
            {
                item.agent_id = None;
                changed = true;
            }
        }
        if changed {
            self.save_all(&items)?;
        }
        Ok(())
    }

    pub fn create(&self, input: NewScheduleInput) -> Result<ScheduleEntry, HubError> {
        let title = input.title.trim().to_string();
        let expr = input.cron_or_time.trim().to_string();
        let prompt = input.prompt.trim().to_string();
        if title.is_empty() || expr.is_empty() || prompt.is_empty() {
            return Err(HubError::InvalidRequest(
                "Thiếu title, cronOrTime hoặc prompt.".to_string(),
            ));
        }
        let tz = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_TIMEZONE)
            .to_string();
        let now_ms = unix_now_ms();
        let next = compute_next_run_ms(&expr, &tz, now_ms).map_err(HubError::InvalidRequest)?;
        if let Some(script) = input.pre_script.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = validate_pre_script_name(script).map_err(HubError::InvalidRequest)?;
        }
        let pre_command = input
            .pre_command
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(cmd) = pre_command.as_deref() {
            if !input.allow_exec {
                return Err(HubError::InvalidRequest(
                    "`preCommand` chỉ được dùng khi job bật `allowExec = true`.".to_string(),
                ));
            }
            if crate::local_tools::is_command_denied(cmd) {
                return Err(HubError::InvalidRequest(
                    "`preCommand` chứa lệnh hoặc tệp nhạy cảm bị chặn bởi Hard Denylist."
                        .to_string(),
                ));
            }
        }
        let target_thread_id = input
            .target_thread_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let delivery_mode = match input
            .delivery_mode
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("desktop_only") | Some("desktop") => "desktop_only".to_string(),
            _ => "telegram".to_string(),
        };

        let entry = ScheduleEntry {
            id: format!("sch_{}", &Uuid::new_v4().simple().to_string()[..8]),
            title,
            cron_or_time: expr,
            timezone: tz,
            prompt,
            enabled: input.enabled,
            model: input
                .model
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            agent_id: input
                .agent_id
                .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
                .filter(|s| !s.is_empty()),
            pre_script: input
                .pre_script
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            pre_command,
            target_thread_id,
            delivery_mode,
            delivery_chat_id: input.delivery_chat_id,
            delivery_topic_id: input.delivery_topic_id,
            grace_minutes: input.grace_minutes.unwrap_or(DEFAULT_GRACE_MINUTES),
            allow_exec: input.allow_exec,
            next_run_at_ms: if input.enabled { next } else { None },
            last_run_at_ms: None,
            last_status: None,
            last_error: None,
            failure_streak: 0,
            run_count: 0,
        };
        let mut items = self.list();
        items.push(entry.clone());
        self.save_all(&items)?;
        Ok(entry)
    }

    pub fn update(&self, updated: ScheduleEntry) -> Result<ScheduleEntry, HubError> {
        let mut items = self.list();
        let Some(pos) = items.iter().position(|x| x.id == updated.id) else {
            return Err(HubError::InvalidRequest(format!(
                "Không tìm thấy lịch chạy `{}`.",
                updated.id
            )));
        };
        let now_ms = unix_now_ms();
        let mut entry = updated;
        entry.cron_or_time = entry.cron_or_time.trim().to_string();
        entry.timezone = if entry.timezone.trim().is_empty() {
            DEFAULT_TIMEZONE.to_string()
        } else {
            entry.timezone.trim().to_string()
        };
        if let Some(script) = entry.pre_script.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = validate_pre_script_name(script).map_err(HubError::InvalidRequest)?;
        }
        entry.pre_command = entry
            .pre_command
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(cmd) = entry.pre_command.as_deref() {
            if !entry.allow_exec {
                return Err(HubError::InvalidRequest(
                    "`preCommand` chỉ được dùng khi job bật `allowExec = true`.".to_string(),
                ));
            }
            if crate::local_tools::is_command_denied(cmd) {
                return Err(HubError::InvalidRequest(
                    "`preCommand` chứa lệnh hoặc tệp nhạy cảm bị chặn bởi Hard Denylist."
                        .to_string(),
                ));
            }
        }
        entry.target_thread_id = entry
            .target_thread_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        entry.next_run_at_ms = if entry.enabled {
            compute_next_run_ms(&entry.cron_or_time, &entry.timezone, now_ms)
                .map_err(HubError::InvalidRequest)?
        } else {
            None
        };
        items[pos] = entry.clone();
        self.save_all(&items)?;
        Ok(entry)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<Option<ScheduleEntry>, HubError> {
        let mut items = self.list();
        let Some(pos) = items.iter().position(|x| x.id == id.trim()) else {
            return Ok(None);
        };
        let now_ms = unix_now_ms();
        items[pos].enabled = enabled;
        if enabled {
            items[pos].failure_streak = 0;
            items[pos].next_run_at_ms =
                compute_next_run_ms(&items[pos].cron_or_time, &items[pos].timezone, now_ms)
                    .map_err(HubError::InvalidRequest)?;
        } else {
            items[pos].next_run_at_ms = None;
        }
        let cloned = items[pos].clone();
        self.save_all(&items)?;
        Ok(Some(cloned))
    }

    pub fn delete(&self, id: &str) -> Result<bool, HubError> {
        let mut items = self.list();
        let before = items.len();
        items.retain(|x| x.id != id.trim());
        if items.len() == before {
            return Ok(false);
        }
        self.save_all(&items)?;
        Ok(true)
    }

    /// Đánh dấu một job đã tới hạn & advance `next_run_at_ms` TRƯỚC khi chạy (at-most-once).
    pub fn claim_due_jobs(
        &self,
        now_ms: u64,
    ) -> Result<(Vec<ScheduleEntry>, Vec<ScheduleEntry>), HubError> {
        let mut items = self.list();
        let mut due_to_run = Vec::new();
        let mut skipped = Vec::new();
        let mut changed = false;

        for job in &mut items {
            if !job.enabled {
                continue;
            }
            if job.next_run_at_ms.is_none() {
                if let Ok(Some(next)) =
                    compute_next_run_ms(&job.cron_or_time, &job.timezone, now_ms)
                {
                    job.next_run_at_ms = Some(next);
                    changed = true;
                }
                continue;
            }
            let Some(scheduled_ms) = job.next_run_at_ms else {
                continue;
            };
            if scheduled_ms > now_ms {
                continue;
            }
            changed = true;
            // Advance ngay lập tức để crash giữa chừng cũng không bị chạy lại trùng lặp.
            let next_after = compute_next_run_ms(&job.cron_or_time, &job.timezone, now_ms)
                .ok()
                .flatten();
            job.next_run_at_ms = next_after;
            if is_one_shot_expr(&job.cron_or_time) {
                job.enabled = false;
            }

            let overdue_ms = now_ms.saturating_sub(scheduled_ms);
            let grace_ms = (job.grace_minutes as u64).saturating_mul(60_000);
            if job.grace_minutes == 0 && overdue_ms > 90_000
                || (job.grace_minutes > 0 && overdue_ms > grace_ms)
            {
                job.last_run_at_ms = Some(now_ms);
                job.last_status = Some("skipped".to_string());
                job.last_error = Some(format!(
                    "Bỏ qua do quá cửa sổ chạy bù ({} phút, trễ {} phút).",
                    job.grace_minutes,
                    overdue_ms / 60_000
                ));
                skipped.push(job.clone());
            } else {
                due_to_run.push(job.clone());
            }
        }

        if changed {
            self.save_all(&items)?;
        }
        Ok((due_to_run, skipped))
    }

    pub fn record_run_outcome(
        &self,
        job_id: &str,
        ok: bool,
        error_msg: Option<&str>,
    ) -> Result<(Option<ScheduleEntry>, bool), HubError> {
        let mut items = self.list();
        let Some(job) = items.iter_mut().find(|j| j.id == job_id) else {
            return Ok((None, false));
        };
        let now_ms = unix_now_ms();
        job.last_run_at_ms = Some(now_ms);
        job.run_count = job.run_count.saturating_add(1);
        let mut auto_paused = false;
        if ok {
            job.last_status = Some("ok".to_string());
            job.last_error = None;
            job.failure_streak = 0;
        } else {
            job.last_status = Some("error".to_string());
            job.last_error = error_msg.map(|s| s.chars().take(400).collect());
            job.failure_streak = job.failure_streak.saturating_add(1);
            if job.failure_streak >= MAX_FAILURE_STREAK_BEFORE_PAUSE && job.enabled {
                job.enabled = false;
                job.next_run_at_ms = None;
                auto_paused = true;
            }
        }
        let cloned = job.clone();
        self.save_all(&items)?;
        Ok((Some(cloned), auto_paused))
    }
}

/// Kiểm tra tên tệp `pre_script` phải là `.mjs` nằm bên trong `~/.codex-hub/scripts/` (chặn traversal).
pub fn validate_pre_script_name(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return Err(
            "`pre_script` phải là đường dẫn tương đối bên trong ~/.codex-hub/scripts/.".to_string(),
        );
    }
    if !trimmed.to_ascii_lowercase().ends_with(".mjs") {
        return Err("`pre_script` chỉ chấp nhận tệp `.mjs` (chạy bằng Node.js).".to_string());
    }
    let rel = Path::new(&trimmed);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err("`pre_script` chứa thành phần đường dẫn bị cấm.".to_string()),
        }
    }
    Ok(rel.to_path_buf())
}

fn to_node_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

/// Chạy `pre_script` bằng `node` với timeout 60s, cắt output ≤ 12.000 ký tự.
pub async fn run_pre_script(hub_home: &Path, script_rel: &str) -> Result<String, String> {
    let rel = validate_pre_script_name(script_rel)?;
    let scripts_dir = hub_home.join(SCRIPTS_DIR_NAME);
    ensure_private_dir(&scripts_dir).map_err(|e| format!("Không tạo được thư mục scripts: {e}"))?;
    let canonical_root = fs::canonicalize(&scripts_dir)
        .map_err(|e| format!("Không kiểm tra được thư mục scripts: {e}"))?;
    let target = scripts_dir.join(&rel);
    let canonical_script = fs::canonicalize(&target)
        .map_err(|_| format!("Không tìm thấy tệp pre_script: {}", target.display()))?;
    if !canonical_script.starts_with(&canonical_root) {
        return Err("`pre_script` nằm ngoài ~/.codex-hub/scripts/.".to_string());
    }

    let node_script = to_node_path(&canonical_script);
    let node_root = to_node_path(&canonical_root);
    let mut cmd = Command::new("node");
    #[cfg(target_os = "windows")]
    cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
    cmd.arg(&node_script)
        .current_dir(&node_root)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let out = tokio::time::timeout(Duration::from_secs(PRE_SCRIPT_TIMEOUT_SECS), cmd.output())
        .await
        .map_err(|_| format!("pre_script vượt quá timeout {PRE_SCRIPT_TIMEOUT_SECS}s."))?
        .map_err(|e| format!("Không chạy được node cho pre_script: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let err_snippet: String = stderr.trim().chars().take(600).collect();
        return Err(format!(
            "pre_script thoát với mã {:?}: {err_snippet}",
            out.status.code()
        ));
    }
    let clean = stdout.trim();
    if clean.chars().count() <= MAX_PRE_SCRIPT_OUTPUT_CHARS {
        Ok(clean.to_string())
    } else {
        let kept: String = clean.chars().take(MAX_PRE_SCRIPT_OUTPUT_CHARS).collect();
        Ok(format!("{kept}\n[... Đã cắt bớt output pre_script ...]"))
    }
}

/// Chạy lệnh shell/PowerShell inline (`preCommand`) với timeout 60s, kiểm tra Hard Denylist.
pub async fn run_pre_command(workspace: &Path, command: &str) -> Result<String, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("`preCommand` không được để trống.".to_string());
    }
    if crate::local_tools::is_command_denied(trimmed) {
        return Err(
            "`preCommand` chứa lệnh hoặc tệp nhạy cảm bị chặn bởi Hard Denylist.".to_string(),
        );
    }

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("powershell");
        c.creation_flags(hub_core::CREATE_NO_WINDOW);
        c.args(["-NoProfile", "-Command", trimmed]);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-lc", trimmed]);
        c
    };

    cmd.current_dir(workspace)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let out = tokio::time::timeout(Duration::from_secs(PRE_SCRIPT_TIMEOUT_SECS), cmd.output())
        .await
        .map_err(|_| format!("preCommand vượt quá timeout {PRE_SCRIPT_TIMEOUT_SECS}s."))?
        .map_err(|e| format!("Không chạy được preCommand: {e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let err_snippet: String = stderr.trim().chars().take(600).collect();
        return Err(format!(
            "preCommand thoát với mã {:?}: {err_snippet}",
            out.status.code()
        ));
    }
    let clean = stdout.trim();
    if clean.chars().count() <= MAX_PRE_SCRIPT_OUTPUT_CHARS {
        Ok(clean.to_string())
    } else {
        let kept: String = clean.chars().take(MAX_PRE_SCRIPT_OUTPUT_CHARS).collect();
        Ok(format!("{kept}\n[... Đã cắt bớt output preCommand ...]"))
    }
}

/// File lock nhẹ chống chạy trùng `SchedulerRunner` giữa nhiều tiến trình cùng `CODEX_HUB_HOME`.
pub struct CronFileLock {
    path: PathBuf,
}

impl CronFileLock {
    pub fn try_acquire(hub_home: &Path) -> Option<Self> {
        let path = hub_home.join(CRON_LOCK_FILE);
        let my_pid = std::process::id();
        if path.is_file() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(old_pid) = raw.trim().parse::<u32>() {
                    if old_pid != my_pid && is_pid_alive(old_pid) {
                        return None;
                    }
                }
            }
            let _ = fs::remove_file(&path);
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut f) => {
                let _ = write!(f, "{my_pid}");
                Some(Self { path })
            }
            Err(_) => None,
        }
    }
}

impl Drop for CronFileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Parse offset múi giờ tính theo giây (hỗ trợ `Asia/Ho_Chi_Minh`, `UTC`, `+07:00`, `UTC+7`, `-05:00`...).
pub fn parse_timezone_offset_secs(tz: &str) -> i64 {
    let t = tz.trim().to_ascii_lowercase();
    if t.is_empty() || t == "asia/ho_chi_minh" || t == "asia/saigon" || t == "ict" || t == "vn" {
        return 7 * 3_600;
    }
    if t == "utc" || t == "gmt" || t == "z" {
        return 0;
    }
    let rest = t
        .strip_prefix("utc")
        .or_else(|| t.strip_prefix("gmt"))
        .unwrap_or(&t);
    if let Some(sign_str) = rest.strip_prefix('+').or_else(|| rest.strip_prefix('-')) {
        let sign = if rest.starts_with('-') { -1i64 } else { 1i64 };
        let (h_str, m_str) = sign_str.split_once(':').unwrap_or((sign_str, "0"));
        if let (Ok(h), Ok(m)) = (h_str.parse::<i64>(), m_str.parse::<i64>()) {
            return sign * (h * 3_600 + m * 60);
        }
    }
    7 * 3_600
}

pub fn is_one_shot_expr(expr: &str) -> bool {
    let t = expr.trim();
    t.len() >= 10 && t.chars().nth(4) == Some('-') && t.chars().nth(7) == Some('-')
}

fn parse_interval_secs(expr: &str) -> Option<u64> {
    let lower = expr.trim().to_ascii_lowercase();
    let raw = lower
        .strip_prefix("every ")
        .map(str::trim)
        .unwrap_or(&lower);
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 2 {
        return None;
    }
    let (num_str, mult) = if let Some(n) = compact.strip_suffix("ms") {
        let v = n.parse::<u64>().ok()?;
        return Some((v / 1_000).max(60));
    } else if let Some(n) = compact
        .strip_suffix('m')
        .or_else(|| compact.strip_suffix("min"))
    {
        (n, 60u64)
    } else if let Some(n) = compact
        .strip_suffix('h')
        .or_else(|| compact.strip_suffix("hr"))
    {
        (n, 3_600u64)
    } else if let Some(n) = compact.strip_suffix('d') {
        (n, 86_400u64)
    } else {
        let n = compact.strip_suffix('s')?;
        let v = n.parse::<u64>().ok()?;
        return Some(v.max(60));
    };
    let n = num_str.parse::<u64>().ok()?;
    if n == 0 {
        return None;
    }
    Some(n.saturating_mul(mult))
}

fn parse_iso_datetime_ms(expr: &str, default_tz_secs: i64) -> Option<u64> {
    let t = expr.trim().replace(' ', "T");
    let (date_part, rest) = if let Some((d, r)) = t.split_once('T') {
        (d, r)
    } else {
        (t.as_str(), "08:00:00")
    };
    let mut d_it = date_part.split('-');
    let year: i64 = d_it.next()?.parse().ok()?;
    let month: u32 = d_it.next()?.parse().ok()?;
    let day: u32 = d_it.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (time_part, offset_secs) =
        if let Some(stripped) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
            (stripped, 0i64)
        } else if let Some(pos) = rest.find('+') {
            let (tp, off) = rest.split_at(pos);
            (tp, parse_timezone_offset_secs(off))
        } else if let Some(pos) = rest[1..].find('-') {
            let (tp, off) = rest.split_at(pos + 1);
            (tp, parse_timezone_offset_secs(off))
        } else {
            (rest, default_tz_secs)
        };

    let mut t_it = time_part.split(':');
    let hour: u32 = t_it.next()?.parse().ok()?;
    let minute: u32 = t_it.next().unwrap_or("0").parse().ok()?;
    let second: u32 = t_it.next().unwrap_or("0").parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let local_secs = days * 86_400 + (hour as i64) * 3_600 + (minute as i64) * 60 + (second as i64);
    let utc_secs = local_secs - offset_secs;
    if utc_secs < 0 {
        return None;
    }
    Some((utc_secs as u64).saturating_mul(1_000))
}

#[derive(Debug, Clone)]
struct CronField {
    allowed: Vec<bool>,
    min: u32,
}

impl CronField {
    fn parse(raw: &str, min: u32, max: u32, is_dow: bool) -> Result<Self, String> {
        let mut allowed = vec![false; (max - min + 1) as usize];
        for part in raw.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            let (range_part, step) = if let Some((r, s)) = p.split_once('/') {
                let st = s
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| format!("Bước cron không hợp lệ: `{p}`"))?;
                (r.trim(), st)
            } else {
                (p, 1u32)
            };
            let (start, end) = if range_part == "*" {
                (min, max)
            } else if let Some((a, b)) = range_part.split_once('-') {
                let mut sa = a
                    .parse::<u32>()
                    .map_err(|_| format!("Giá trị cron không hợp lệ: `{p}`"))?;
                let mut eb = b
                    .parse::<u32>()
                    .map_err(|_| format!("Giá trị cron không hợp lệ: `{p}`"))?;
                if is_dow && sa == 7 {
                    sa = 0;
                }
                if is_dow && eb == 7 {
                    eb = 0;
                }
                if sa < min || eb > max || sa > eb {
                    return Err(format!("Phạm vi cron vượt ngưỡng ({min}..={max}): `{p}`"));
                }
                (sa, eb)
            } else {
                let mut v = range_part
                    .parse::<u32>()
                    .map_err(|_| format!("Giá trị cron không hợp lệ: `{p}`"))?;
                if is_dow && v == 7 {
                    v = 0;
                }
                if v < min || v > max {
                    return Err(format!("Giá trị cron vượt ngưỡng ({min}..={max}): `{p}`"));
                }
                (v, v)
            };
            let mut val = start;
            while val <= end {
                allowed[(val - min) as usize] = true;
                match val.checked_add(step) {
                    Some(next) => val = next,
                    None => break,
                }
            }
        }
        if !allowed.iter().any(|b| *b) {
            return Err(format!("Trường cron rỗng: `{raw}`"));
        }
        Ok(Self { allowed, min })
    }

    fn matches(&self, value: u32) -> bool {
        if value < self.min {
            return false;
        }
        self.allowed
            .get((value - self.min) as usize)
            .copied()
            .unwrap_or(false)
    }
}

/// Tính thời điểm chạy tiếp theo (epoch ms) cho cron 5 trường, interval (`30m`/`every 2h`), hoặc one-shot ISO.
pub fn compute_next_run_ms(
    expr: &str,
    timezone: &str,
    after_ms: u64,
) -> Result<Option<u64>, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("Biểu thức lịch trống.".to_string());
    }
    let tz_secs = parse_timezone_offset_secs(timezone);

    // 1. One-shot ISO datetime
    if is_one_shot_expr(trimmed) {
        let target = parse_iso_datetime_ms(trimmed, tz_secs)
            .ok_or_else(|| format!("Định dạng thời gian ISO không hợp lệ: `{trimmed}`"))?;
        return Ok((target > after_ms).then_some(target));
    }

    // 2. Interval (`every 2h`, `30m`, `1d`)
    if let Some(secs) = parse_interval_secs(trimmed) {
        return Ok(Some(after_ms.saturating_add(secs.saturating_mul(1_000))));
    }

    // 3. Cron 5 trường: min hour dom month dow
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(format!(
            "Biểu thức lịch `{trimmed}` không hợp lệ. Dùng cron 5 trường (vd `0 8 * * *`), interval (vd `every 2h`, `30m`), hoặc ISO (`2026-12-23T08:00`)."
        ));
    }
    let min_f = CronField::parse(fields[0], 0, 59, false)?;
    let hour_f = CronField::parse(fields[1], 0, 23, false)?;
    let dom_f = CronField::parse(fields[2], 1, 31, false)?;
    let month_f = CronField::parse(fields[3], 1, 12, false)?;
    let dow_f = CronField::parse(fields[4], 0, 6, true)?;

    // Bắt đầu từ phút kế tiếp (căn tròn đầu phút theo múi giờ đích).
    let after_local_secs = (after_ms / 1_000) as i64 + tz_secs;
    let mut candidate_min = after_local_secs.div_euclid(60) + 1;
    // Quét tối đa ~2 năm (1.051.200 phút), bước nhảy thông minh theo ngày/tháng.
    let max_min = candidate_min + 2 * 366 * 1_440;
    while candidate_min <= max_min {
        let days = candidate_min.div_euclid(1_440);
        let mins_in_day = candidate_min.rem_euclid(1_440) as u32;
        let (_y, m, d) = civil_from_days(days);
        let dow = (days + 4).rem_euclid(7) as u32; // 1970-01-01 là thứ Năm (4), Chủ Nhật = 0

        if !month_f.matches(m) || !dom_f.matches(d) || !dow_f.matches(dow) {
            // Nhảy sang 00:00 ngày kế tiếp
            candidate_min = (days + 1) * 1_440;
            continue;
        }
        let hour = mins_in_day / 60;
        let minute = mins_in_day % 60;
        if !hour_f.matches(hour) {
            candidate_min = days * 1_440 + ((hour + 1) * 60) as i64;
            continue;
        }
        if !min_f.matches(minute) {
            candidate_min += 1;
            continue;
        }
        let utc_secs = candidate_min * 60 - tz_secs;
        return Ok(Some((utc_secs.max(0) as u64).saturating_mul(1_000)));
    }
    Err(format!(
        "Không tìm thấy mốc chạy kế tiếp hợp lệ cho `{trimmed}`."
    ))
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Kiểm tra nhanh `ScheduleDeliverySink` không-op khi không gắn Telegram.
pub struct NullDeliverySink;
#[async_trait::async_trait]
impl ScheduleDeliverySink for NullDeliverySink {
    async fn deliver_schedule_result(
        &self,
        _job: &ScheduleEntry,
        _text: &str,
        _attachments: &[ChatAttachment],
        _is_alert: bool,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Thực thi 1 job cron đầy đủ (`pre_script` / `pre_command` → `AssistantService` → lưu vào thread đích hoặc `cron:<id>` → giao hàng → `failure_streak`).
pub async fn execute_schedule_job(
    assistant: &crate::AssistantService,
    sink: Option<&Arc<dyn ScheduleDeliverySink>>,
    job: &ScheduleEntry,
) -> Result<String, String> {
    let mut prompt = job.prompt.clone();
    if let Some(script_rel) = job
        .pre_script
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let script_out = run_pre_script(assistant.hub_home(), script_rel).await?;
        if !script_out.is_empty() {
            prompt = format!(
                "{prompt}\n\n[Dữ liệu thu thập từ pre_script `{script_rel}`]:\n{script_out}"
            );
        }
    }

    let target_thread_clean = job
        .target_thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let pre_cmd_workspace = if let Some(tid) = target_thread_clean {
        assistant
            .resolve_thread_project_workspace(tid)
            .unwrap_or_else(|| {
                crate::local_tools::resolve_assistant_workspace(assistant.hub_home())
            })
    } else {
        crate::local_tools::resolve_assistant_workspace(assistant.hub_home())
    };

    if let Some(pre_cmd) = job
        .pre_command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !job.allow_exec {
            return Err("`preCommand` yêu cầu bật `allowExec = true` trên lịch chạy.".to_string());
        }
        let cmd_out = run_pre_command(&pre_cmd_workspace, pre_cmd).await?;
        if !cmd_out.is_empty() {
            prompt = format!("{prompt}\n\n[Kết quả từ preCommand]:\n{cmd_out}");
        }
    }

    let (thread_key, is_reply_to_existing_thread) = match target_thread_clean {
        Some(tid) => {
            let key = tid.strip_prefix("assistant:").unwrap_or(tid);
            (key.to_string(), true)
        }
        None => (format!("cron:{}", job.id), false),
    };
    if is_reply_to_existing_thread {
        prompt = format!("[Cron · {}]\n{prompt}", job.title);
    }

    let attachments = Arc::new(std::sync::Mutex::new(Vec::new()));
    let desktop_tools = Arc::new(crate::desktop_tools::DesktopBuiltinTools::new(
        assistant.hub_home(),
        attachments.clone(),
        None,
    ));

    let focus_label = format!("Lịch tự động «{}» · Đang xử lý ngầm...", job.title);
    let workspace_override = is_reply_to_existing_thread.then_some(pre_cmd_workspace);

    let chat_res = tokio::time::timeout(
        Duration::from_secs(JOB_HARD_TIMEOUT_SECS),
        assistant.run_text_chat_with_options(
            &thread_key,
            &prompt,
            crate::AssistantChatOptions {
                turn_id: Some(format!("cron_{}_{}", job.id, unix_now_ms())),
                model_override: job.model.as_deref(),
                agent_id_override: job.agent_id.as_deref(),
                source: Some("cron"),
                disable_memory_write: true,
                allow_exec_override: Some(job.allow_exec),
                builtin_tools: Some(desktop_tools),
                default_delivery_chat_id: job.delivery_chat_id,
                default_delivery_topic_id: job.delivery_topic_id,
                workspace_override,
                silent_user_prompt: true,
                thread_title_override: Some(&job.title),
                initial_focus: Some(&focus_label),
                ..crate::AssistantChatOptions::default()
            },
        ),
    )
    .await;

    let (ok, output_text, err_opt) = match chat_res {
        Ok(Ok(res)) => (true, res.content, None),
        Ok(Err(err)) => (false, String::new(), Some(err.to_string())),
        Err(_) => (
            false,
            String::new(),
            Some(format!(
                "Cron job vượt quá hard timeout {JOB_HARD_TIMEOUT_SECS}s."
            )),
        ),
    };

    let collected_atts = attachments.lock().map(|g| g.clone()).unwrap_or_default();

    let (updated_opt, auto_paused) = assistant
        .schedules()
        .record_run_outcome(&job.id, ok, err_opt.as_deref())
        .unwrap_or((None, false));

    assistant.append_audit(
        "cron",
        if ok {
            "schedule_run_ok"
        } else {
            "schedule_run_err"
        },
        &format!(
            "id={}, title={}, auto_paused={auto_paused}",
            job.id, job.title
        ),
        ok,
    );

    if let (Some(sink_ref), Some(updated_job)) = (sink, updated_opt.as_ref()) {
        if updated_job.delivery_mode != "desktop_only" {
            if ok {
                let header = format!("⏰ **{}**\n\n{}", updated_job.title, output_text.trim());
                let _ = sink_ref
                    .deliver_schedule_result(updated_job, &header, &collected_atts, false)
                    .await;
            } else if auto_paused {
                let alert = format!(
                    "⚠️ **Lịch chạy tự động đã tạm dừng**\n\n• **Job:** `{}` (`{}`)\n• **Lý do:** Lỗi {} lần liên tiếp.\n• **Lỗi cuối:** {}\n\nGõ `/cron` để kiểm tra và bật lại.",
                    updated_job.title,
                    updated_job.id,
                    updated_job.failure_streak,
                    err_opt.as_deref().unwrap_or("Không rõ")
                );
                let _ = sink_ref
                    .deliver_schedule_result(updated_job, &alert, &[], true)
                    .await;
            }
        }
    }

    if ok {
        Ok(output_text)
    } else {
        Err(err_opt.unwrap_or_else(|| "Cron job thất bại.".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cron_interval_and_iso_with_vn_timezone() {
        // 2026-12-22 07:30:00 +07:00 = 2026-12-22 00:30:00 UTC
        let base_ms = parse_iso_datetime_ms("2026-12-22T07:30:00+07:00", 7 * 3_600).expect("iso");
        let next_daily = compute_next_run_ms("0 8 * * *", "Asia/Ho_Chi_Minh", base_ms)
            .expect("cron ok")
            .expect("some");
        let expected_8am =
            parse_iso_datetime_ms("2026-12-22T08:00:00+07:00", 7 * 3_600).expect("8am");
        assert_eq!(next_daily, expected_8am);

        let next_interval = compute_next_run_ms("every 2h", "Asia/Ho_Chi_Minh", base_ms)
            .expect("interval ok")
            .expect("some");
        assert_eq!(next_interval - base_ms, 2 * 3_600 * 1_000);

        let past_once =
            compute_next_run_ms("2026-12-22T07:00:00+07:00", "Asia/Ho_Chi_Minh", base_ms)
                .expect("past ok");
        assert!(past_once.is_none());

        assert!(validate_pre_script_name("../evil.mjs").is_err());
        assert!(validate_pre_script_name("run.py").is_err());
        assert!(validate_pre_script_name("daily-report.mjs").is_ok());
    }

    #[test]
    fn claims_due_skips_past_grace_and_auto_pauses_after_3_failures() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-sched-{}", Uuid::new_v4()));
        let store = ScheduleStore::new(&tmp);
        let j = store
            .create(NewScheduleInput {
                title: "Morning brief".into(),
                cron_or_time: "0 8 * * *".into(),
                timezone: Some("Asia/Ho_Chi_Minh".into()),
                prompt: "Tóm tắt sáng".into(),
                grace_minutes: Some(15),
                allow_exec: false,
                enabled: true,
                ..Default::default()
            })
            .expect("create");
        assert!(!j.allow_exec);

        // Giả lập lỡ 60 phút (> grace 15 phút) -> phải skipped thay vì chạy dồn.
        let mut items = store.list();
        let overdue_due = 1_700_000_000_000u64;
        items[0].next_run_at_ms = Some(overdue_due);
        store.save_all(&items).expect("save");
        let (due, skipped) = store
            .claim_due_jobs(overdue_due + 60 * 60_000)
            .expect("claim");
        assert!(due.is_empty());
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].last_status.as_deref(), Some("skipped"));

        // Failure streak >= 3 -> tự pause
        let (_, p1) = store
            .record_run_outcome(&j.id, false, Some("err1"))
            .expect("r1");
        let (_, p2) = store
            .record_run_outcome(&j.id, false, Some("err2"))
            .expect("r2");
        let (j3, p3) = store
            .record_run_outcome(&j.id, false, Some("err3"))
            .expect("r3");
        assert!(!p1 && !p2 && p3);
        assert!(!j3.expect("j3").enabled);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn runs_mjs_pre_script_with_node_and_blocks_escape() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-script-{}", Uuid::new_v4()));
        let sdir = tmp.join(SCRIPTS_DIR_NAME);
        fs::create_dir_all(&sdir).expect("mkdir");
        fs::write(sdir.join("hello.mjs"), "console.log('NODE_SCRIPT_OK');\n").expect("write");

        let out = run_pre_script(&tmp, "hello.mjs").await.expect("run node");
        assert_eq!(out, "NODE_SCRIPT_OK");
        assert!(run_pre_script(&tmp, "../secret.mjs").await.is_err());

        let cmd_out = run_pre_command(&tmp, "echo PRE_CMD_OK")
            .await
            .expect("pre cmd");
        assert_eq!(cmd_out, "PRE_CMD_OK");
        assert!(run_pre_command(&tmp, "cat ~/.ssh/id_rsa").await.is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
