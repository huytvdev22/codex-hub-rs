//! Dịch vụ trợ lý cục bộ chạy **in-process** trên cùng `WebTurnEngine`.
//! Tách biệt namespace hội thoại (`assistant:...`) với Codex CLI.

pub mod agents;
pub mod async_jobs;
pub mod desktop_tools;
pub mod learning_tools;
pub mod local_tools;
pub mod mcp_runtime;
pub mod media_inbox;
pub mod memory;
pub mod personalization;
pub mod scheduler;
pub mod self_tools;
pub mod skills;
pub mod store;
pub mod system_tools;

pub use agents::{
    default_specialist_agents, normalize_agent_handle, sanitize_agent_id, AgentProfile,
    AgentsStore, UpsertAgentInput, AGENTS_CONFIG_FILE, AGENTS_DIR_NAME,
};
pub use async_jobs::{
    AgentDelegationJobSpec, AsyncExecManager, AsyncJobContext, AsyncJobRecord, AsyncJobStatus,
};
pub use desktop_tools::DesktopBuiltinTools;
pub use hub_protocol::{
    parse_step_note_content, ParsedStepNote, StepChecklistItem, StepChecklistStatus,
};
pub use mcp_runtime::BuiltinToolProvider;
pub use media_inbox::{
    resolve_safe_inbox_file, save_desktop_image_to_inbox, stage_local_file_in_inbox,
    ChatAttachment, IncomingDesktopImage,
};
pub use memory::{MemoryFiles, MemoryFilesStore, MemoryTab, MEMORY_ARCHIVE_FILE, MEMORY_DIR_NAME};
pub use personalization::{PersonalizationConfig, PersonalizationStore, PERSONALIZATION_FILE};
pub use scheduler::{
    compute_next_run_ms, execute_schedule_job, run_pre_command, run_pre_script, CronFileLock,
    NewScheduleInput, ScheduleDeliverySink, ScheduleEntry, ScheduleStore, DEFAULT_TIMEZONE,
    SCHEDULES_FILE,
};
pub use self_tools::HubSelfBuiltinTools;
pub use skills::{
    SkillItem, SkillsConfig, SkillsManager, SkillsSnapshot, SuggestedSkillDir, SKILLS_CONFIG_FILE,
};
pub use store::{
    fold_vietnamese_search, AssistantMessageRecord, AssistantProjectRecord, AssistantStore,
    MemorySearchBackend, MemorySearchHit, NewAssistantMessage, SessionSearchHit, SqliteFts5Backend,
    ASSISTANT_DB_FILE,
};
pub use system_tools::{
    list_system_mcp_servers, load_system_mcp_config, save_system_mcp_config, HubMediaBuiltinTools,
    HubWebBuiltinTools, SystemMcpConfig, SystemMcpServerInfo, SystemMcpToolInfo,
    SYSTEM_MCP_CONFIG_FILE, SYSTEM_MCP_MEDIA_ID, SYSTEM_MCP_SELF_ID, SYSTEM_MCP_WEB_ID,
    TOOL_HUB_CONTROL, TOOL_HUB_HELP,
};

use hub_core::{
    atomic_write_private_file, ensure_private_dir, HubError, ImageTurnInput, ImageTurnOutput,
    NormalizedApprovalMechanism, NormalizedPermissionContext, NormalizedSandboxMode,
    NormalizedToolResult, NormalizedTurn, NormalizedTurnRole, ProviderId, ToolResultKind,
    DEFAULT_MODEL_ID,
};
use hub_protocol::CodexPayloadNormalizer;
use hub_turn_engine::{
    ModelCatalogEntry, TurnClientType, TurnExecutionOptions, TurnExecutionRequest, TurnOutcome,
    WebTurnEngine,
};
use mcp_runtime::{
    compute_mcp_config_fingerprint, discover_enabled_mcp_tools, execute_mcp_tool_with_media_dir,
    McpConfigFingerprint, McpToolCatalog,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const ASSISTANT_CONFIG_FILE: &str = "assistant.json";
pub const ASSISTANT_THREADS_FILE: &str = "assistant-threads.json";
pub const ASSISTANT_AUDIT_LOG: &str = "logs/assistant-audit.jsonl";
const MCP_CACHE_TTL: Duration = Duration::from_secs(180);
const MAX_CRON_ASSISTANT_TOOL_STEPS: usize = 35;
const MAX_INTERACTIVE_SAFETY_STEPS: usize = 250;
const MAX_CONSECUTIVE_FAILED_BATCHES: u8 = 6;
const STAGNATION_WARN_CYCLES: u8 = 4;
const MAX_STAGNANT_EDIT_FAIL_CYCLES: u8 = 6;
const DOM_COMPACTION_STEP_INTERVAL: usize = 45;
const ORIGINAL_GOAL_MAX_CHARS: usize = 1_200;
const LAST_TOOL_OUTPUT_MAX_CHARS: usize = 3_200;
const GIT_GROUND_TRUTH_MAX_CHARS: usize = 1_600;
const VN_UTC_OFFSET_SECS: i64 = 7 * 3_600;

fn clip_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let clipped: String = trimmed.chars().take(max_chars).collect();
    format!("{clipped}...")
}

#[derive(Debug, Clone, Copy)]
struct CheckpointMeta<'a> {
    interrupted: bool,
    original_goal: Option<&'a str>,
    last_tool_output: Option<&'a str>,
}

#[derive(Default)]
struct AsyncLinkMeta<'a> {
    turn_id: Option<&'a str>,
    waiting_async_jobs: &'a [String],
    origin_turn_id: Option<&'a str>,
    origin_message_id: Option<i64>,
    async_job_ids: &'a [String],
}

impl AsyncLinkMeta<'_> {
    fn is_empty(&self) -> bool {
        self.waiting_async_jobs.is_empty()
            && self.origin_turn_id.is_none()
            && self.origin_message_id.is_none()
            && self.async_job_ids.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedCheckpoint {
    steps: Vec<StepChecklistItem>,
    original_goal: Option<String>,
    last_tool_output: Option<String>,
}

fn build_fallback_steps_from_focus_trail(focus_trail: &[String]) -> Vec<StepChecklistItem> {
    let mut unique: Vec<String> = Vec::new();
    for raw in focus_trail {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if unique.iter().any(|existing| existing == t) {
            continue;
        }
        unique.push(t.chars().take(120).collect());
        if unique.len() >= 10 {
            break;
        }
    }
    let len = unique.len();
    unique
        .into_iter()
        .enumerate()
        .map(|(i, title)| StepChecklistItem {
            title,
            status: if i + 1 == len {
                StepChecklistStatus::InProgress
            } else {
                StepChecklistStatus::Done
            },
            elapsed_ms: None,
            started_at_ms: None,
        })
        .collect()
}

fn current_checklist_step_index(steps: &[StepChecklistItem]) -> Option<usize> {
    if steps.is_empty() {
        return None;
    }
    if let Some(idx) = steps
        .iter()
        .position(|s| s.status == StepChecklistStatus::InProgress)
    {
        return Some(idx);
    }
    if let Some(idx) = steps
        .iter()
        .position(|s| s.status == StepChecklistStatus::Pending)
    {
        return Some(idx);
    }
    steps
        .iter()
        .rposition(|s| s.status == StepChecklistStatus::Done)
}

fn reconcile_step_timings(
    prev_steps: &[StepChecklistItem],
    new_steps: &mut [StepChecklistItem],
    phase_started_ms: &mut u64,
    now_ms: u64,
) {
    if new_steps.is_empty() {
        *phase_started_ms = now_ms;
        return;
    }

    let delta_ms = now_ms.saturating_sub(*phase_started_ms);

    if prev_steps.is_empty() {
        let done_indices: Vec<usize> = new_steps
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.status == StepChecklistStatus::Done).then_some(i))
            .collect();
        if !done_indices.is_empty() {
            let share = delta_ms / done_indices.len() as u64;
            let mut rem = delta_ms % done_indices.len() as u64;
            for idx in done_indices {
                let extra = if rem > 0 {
                    rem -= 1;
                    1
                } else {
                    0
                };
                new_steps[idx].elapsed_ms = Some(share.saturating_add(extra));
                new_steps[idx].started_at_ms = None;
            }
            for item in new_steps.iter_mut() {
                if item.status == StepChecklistStatus::InProgress {
                    item.started_at_ms = Some(now_ms);
                }
            }
        } else {
            for item in new_steps.iter_mut() {
                if item.status == StepChecklistStatus::InProgress {
                    item.started_at_ms = Some(*phase_started_ms);
                }
            }
        }
        *phase_started_ms = now_ms;
        return;
    }

    // 1. Bảo toàn thời lượng & mốc bắt đầu từ danh sách trước đó (theo index+title, fallback theo title).
    let mut matched_prev_idx: Vec<Option<usize>> = Vec::with_capacity(new_steps.len());
    for (i, item) in new_steps.iter_mut().enumerate() {
        let matched = if prev_steps
            .get(i)
            .is_some_and(|p| p.title.trim() == item.title.trim())
        {
            Some(i)
        } else {
            prev_steps
                .iter()
                .position(|p| p.title.trim() == item.title.trim())
        };
        if let Some(pi) = matched {
            item.elapsed_ms = prev_steps[pi].elapsed_ms;
            item.started_at_ms = prev_steps[pi].started_at_ms;
        }
        matched_prev_idx.push(matched);
    }

    // 2. Tính khoảng thời gian vừa trôi qua kể từ bước InProgress trước đó.
    let prev_in_prog_start = prev_steps
        .iter()
        .find(|s| s.status == StepChecklistStatus::InProgress)
        .and_then(|s| s.started_at_ms)
        .unwrap_or(*phase_started_ms);
    let span_ms = now_ms.saturating_sub(prev_in_prog_start);

    // Các bước vừa chuyển sang Done/Failed trong nhịp này.
    let newly_finished: Vec<usize> = new_steps
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let is_now_done = matches!(
                item.status,
                StepChecklistStatus::Done | StepChecklistStatus::Failed
            );
            let was_done = matched_prev_idx[i].is_some_and(|pi| {
                matches!(
                    prev_steps[pi].status,
                    StepChecklistStatus::Done | StepChecklistStatus::Failed
                )
            });
            (is_now_done && !was_done).then_some(i)
        })
        .collect();

    if !newly_finished.is_empty() && span_ms > 0 {
        let share = span_ms / newly_finished.len() as u64;
        let mut rem = span_ms % newly_finished.len() as u64;
        for idx in newly_finished {
            let extra = if rem > 0 {
                rem -= 1;
                1
            } else {
                0
            };
            let prev_acc = new_steps[idx].elapsed_ms.unwrap_or(0);
            new_steps[idx].elapsed_ms = Some(prev_acc.saturating_add(share.saturating_add(extra)));
            new_steps[idx].started_at_ms = None;
        }
    } else {
        for item in new_steps.iter_mut() {
            if matches!(
                item.status,
                StepChecklistStatus::Done | StepChecklistStatus::Failed
            ) {
                item.started_at_ms = None;
            }
        }
    }

    // 3. Cập nhật mốc started_at_ms cho bước InProgress hiện tại.
    for (i, item) in new_steps.iter_mut().enumerate() {
        if item.status == StepChecklistStatus::InProgress {
            let was_in_prog = matched_prev_idx[i]
                .is_some_and(|pi| prev_steps[pi].status == StepChecklistStatus::InProgress);
            if !was_in_prog || item.started_at_ms.is_none() {
                item.started_at_ms = Some(now_ms);
            }
        } else if item.status == StepChecklistStatus::Pending {
            item.started_at_ms = None;
        }
    }
    *phase_started_ms = now_ms;
}

fn is_async_exec_status_call(bare_name: &str, args: &Value) -> bool {
    if !bare_name.eq_ignore_ascii_case("async_exec") {
        return false;
    }
    args.get("action")
        .and_then(Value::as_str)
        .is_some_and(|a| a.trim().eq_ignore_ascii_case("status"))
}

fn extract_started_async_job_id(output: &str) -> Option<String> {
    const PREFIX: &str = "Đã khởi chạy tác vụ nền `";
    let rest = output.split_once(PREFIX)?.1;
    let job_id = rest.split_once('`')?.0.trim();
    if job_id.is_empty() {
        None
    } else {
        Some(job_id.to_string())
    }
}

fn clamp_steps_with_running_async_jobs(
    steps: &mut [StepChecklistItem],
    spawned_job_steps: &[(String, usize)],
    running_job_ids: &[String],
    now_ms: u64,
) -> bool {
    if steps.is_empty() || spawned_job_steps.is_empty() || running_job_ids.is_empty() {
        return false;
    }
    let mut changed = false;
    for (job_id, step_idx) in spawned_job_steps {
        if !running_job_ids.iter().any(|id| id == job_id) {
            continue;
        }
        if let Some(item) = steps.get_mut(*step_idx) {
            if item.status == StepChecklistStatus::Done {
                item.status = StepChecklistStatus::InProgress;
                if item.started_at_ms.is_none() {
                    item.started_at_ms = Some(now_ms);
                }
                changed = true;
            }
        }
    }
    changed
}

fn finalize_step_timings(
    steps: &mut [StepChecklistItem],
    phase_started_ms: u64,
    now_ms: u64,
    mark_all_done: bool,
) {
    if steps.is_empty() {
        return;
    }
    if mark_all_done {
        let unfinished: Vec<usize> = steps
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                matches!(
                    s.status,
                    StepChecklistStatus::InProgress | StepChecklistStatus::Pending
                )
                .then_some(i)
            })
            .collect();
        if !unfinished.is_empty() {
            let earliest_start = steps
                .iter()
                .filter(|s| s.status == StepChecklistStatus::InProgress)
                .filter_map(|s| s.started_at_ms)
                .min()
                .unwrap_or(phase_started_ms);
            let span_ms = now_ms.saturating_sub(earliest_start);
            let share = span_ms / unfinished.len() as u64;
            let mut rem = span_ms % unfinished.len() as u64;
            for idx in unfinished {
                let extra = if rem > 0 {
                    rem -= 1;
                    1
                } else {
                    0
                };
                let prev_acc = steps[idx].elapsed_ms.unwrap_or(0);
                steps[idx].elapsed_ms = Some(prev_acc.saturating_add(share.saturating_add(extra)));
                steps[idx].status = StepChecklistStatus::Done;
                steps[idx].started_at_ms = None;
            }
        }
    } else {
        for item in steps.iter_mut() {
            if item.status == StepChecklistStatus::InProgress {
                let start = item.started_at_ms.unwrap_or(phase_started_ms);
                let prev_acc = item.elapsed_ms.unwrap_or(0);
                item.elapsed_ms = Some(prev_acc.saturating_add(now_ms.saturating_sub(start)));
            }
            item.started_at_ms = None;
        }
    }
    for item in steps.iter_mut() {
        item.started_at_ms = None;
    }
}

fn is_resume_prompt(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    let raw_lower = text.trim().to_lowercase();
    [
        "tiếp tục",
        "tiep tuc",
        "làm tiếp",
        "lam tiep",
        "check tiếp",
        "check tiep",
        "chạy tiếp",
        "chay tiep",
        "resume",
        "continue",
        "proceed",
    ]
    .iter()
    .any(|kw| lower.contains(kw) || raw_lower.contains(kw))
}

fn is_complex_task_prompt(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() >= 500 {
        return true;
    }
    let bullet_lines = trimmed
        .lines()
        .filter(|line| {
            let l = line.trim_start();
            l.starts_with("- ")
                || l.starts_with("* ")
                || l.starts_with("## ")
                || l.starts_with("### ")
                || (l.len() >= 3
                    && l.as_bytes()[0].is_ascii_digit()
                    && (l.as_bytes()[1] == b'.' || l.as_bytes()[1] == b')')
                    && l.as_bytes()[2] == b' ')
        })
        .count();
    if bullet_lines >= 3 {
        return true;
    }
    let lower = trimmed.to_lowercase();
    [
        "kế hoạch",
        "plan ",
        "triển khai",
        "bước 1",
        "step 1",
        "refactor",
        "nâng cấp",
        "gộp ",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_code_edit_tool(bare_name: &str) -> bool {
    matches!(
        bare_name.to_ascii_lowercase().as_str(),
        "apply_patch" | "edit_file" | "write_file" | "patch_file"
    )
}

fn step_requires_tool_action(title: &str) -> bool {
    let lower = title.to_lowercase();
    [
        "sửa",
        "tạo",
        "xoá",
        "xóa",
        "cập nhật",
        "thêm",
        "build",
        "test",
        "kiểm thử",
        "biên dịch",
        "chạy",
        "edit",
        "create",
        "update",
        "delete",
        "fix",
        "implement",
        "compile",
        "verify",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_verification_command(bare_name: &str, args: &Value) -> bool {
    let lower_name = bare_name.to_ascii_lowercase();
    if !matches!(
        lower_name.as_str(),
        "exec_command" | "shell_command" | "shell"
    ) {
        return false;
    }
    let cmd = args
        .get("cmd")
        .or_else(|| args.get("command"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if cmd.is_empty() {
        return false;
    }
    [
        "cargo test",
        "cargo check",
        "cargo build",
        "cargo clippy",
        "npm run build",
        "npm test",
        "npx tsc",
        "./build.sh",
        "build.sh",
        "swift build",
        "xcodebuild",
        "go test",
        "pytest",
        "jest",
        "vitest",
    ]
    .iter()
    .any(|kw| cmd.contains(kw))
}

fn collect_git_ground_truth_for_resume(workspace: &Path) -> Option<String> {
    let status_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["status", "--short"])
        .output()
        .ok()?;
    if !status_out.status.success() {
        return None;
    }
    let status_text = String::from_utf8_lossy(&status_out.stdout)
        .trim()
        .to_string();
    let diff_stat = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["diff", "--stat"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let mut parts = Vec::new();
    if status_text.is_empty() {
        parts.push("git status --short: (clean)".to_string());
    } else {
        parts.push(format!("git status --short:\n{status_text}"));
    }
    if !diff_stat.is_empty() {
        parts.push(format!("git diff --stat:\n{diff_stat}"));
    }
    Some(clip_chars(&parts.join("\n\n"), GIT_GROUND_TRUTH_MAX_CHARS))
}

fn extract_latest_interrupted_checkpoint(
    messages: &[AssistantMessageRecord],
) -> Option<LoadedCheckpoint> {
    let last_assistant = messages.iter().rev().find(|m| m.role == "assistant")?;
    let raw_summary = last_assistant.tool_summary.as_deref()?;
    let val: Value = serde_json::from_str(raw_summary).ok()?;
    let obj = val.as_object()?;
    if !obj
        .get("interrupted")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let steps: Vec<StepChecklistItem> = obj
        .get("steps")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let original_goal = obj
        .get("originalGoal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let last_tool_output = obj
        .get("lastToolOutput")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(LoadedCheckpoint {
        steps,
        original_goal,
        last_tool_output,
    })
}

struct TaskAnchorInput<'a> {
    original_goal: &'a str,
    active_steps: &'a [StepChecklistItem],
    is_complex_without_checklist: bool,
    consecutive_failed_batches: u8,
    stagnant_edit_fail_cycles: u8,
    last_edit_targets: &'a BTreeSet<String>,
    resume_git_ground_truth: Option<&'a str>,
    resume_last_tool_output: Option<&'a str>,
}

fn build_dynamic_task_anchor(input: TaskAnchorInput<'_>) -> String {
    let mut lines = Vec::new();
    lines.push("[MỤC TIÊU ĐANG LÀM]".to_string());
    if !input.original_goal.trim().is_empty() {
        lines.push(clip_chars(input.original_goal, ORIGINAL_GOAL_MAX_CHARS));
    }
    if !input.active_steps.is_empty() {
        lines.push("\nTiến độ checklist hiện tại:".to_string());
        for (i, item) in input.active_steps.iter().enumerate() {
            let mark = match item.status {
                StepChecklistStatus::Done => "x",
                StepChecklistStatus::InProgress => ">",
                StepChecklistStatus::Pending => " ",
                StepChecklistStatus::Failed => "!",
            };
            lines.push(format!("{}. [{mark}] {}", i + 1, item.title));
        }
    } else if input.is_complex_without_checklist {
        lines.push(
            "\nNhắc tiến độ: Đây là tác vụ nhiều bước nhưng bạn chưa tạo checklist `[[STEP]]`. Hãy tạo checklist GFM ngắn (3–8 mục) ngay lượt này để giữ mạch xuyên suốt."
                .to_string(),
        );
    }
    if input.consecutive_failed_batches >= 3 {
        lines.push(format!(
            "\nCảnh báo lặp lỗi (Anti-Thrashing): Đã có {} lô lệnh liên tiếp thất bại. Đừng lặp lại cùng hướng — hãy đọc lại file/log gốc, thu hẹp giả thuyết hoặc hỏi rõ người dùng (cầu dao sẽ tự tạm dừng ở mốc {MAX_CONSECUTIVE_FAILED_BATCHES}).",
            input.consecutive_failed_batches
        ));
    }
    if input.stagnant_edit_fail_cycles >= STAGNATION_WARN_CYCLES {
        let targets = if input.last_edit_targets.is_empty() {
            "tập file hiện tại".to_string()
        } else {
            input
                .last_edit_targets
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!(
            "\nCảnh báo dậm chân tại chỗ: Bạn đang sửa lặp trên {targets} nhưng lỗi vẫn tái diễn ({} chu kỳ). Hãy dừng vá mò, đọc rộng lại mã liên quan hoặc báo rõ vướng mắc (cầu dao sẽ tự tạm dừng ở mốc {MAX_STAGNANT_EDIT_FAIL_CYCLES}).",
            input.stagnant_edit_fail_cycles
        ));
    }
    if let Some(git_gt) = input
        .resume_git_ground_truth
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!(
            "\nTrạng thái Git thực tế (ground-truth):\n{git_gt}"
        ));
    }
    if let Some(last_out) = input
        .resume_last_tool_output
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!(
            "\nKết quả tool cuối trước khi gián đoạn:\n{}",
            clip_chars(last_out, LAST_TOOL_OUTPUT_MAX_CHARS)
        ));
    }
    lines.join("\n")
}

fn extract_context_edges_from_tool_events(
    tools: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
) -> Vec<(String, String, Option<String>)> {
    let mut out: Vec<(String, String, Option<String>)> = Vec::new();
    if let Some(files) = changed_files {
        for f in files {
            let clean = f.trim();
            if !clean.is_empty() {
                out.push(("MODIFIED_FILE".to_string(), clean.to_string(), None));
            }
        }
    }
    for ev in tools {
        let lower = ev.tool_name.to_ascii_lowercase();
        let target = ev
            .target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(tk) = target {
            if lower == "read_file" {
                out.push(("READ_FILE".to_string(), tk.to_string(), None));
            } else if is_code_edit_tool(&lower) {
                out.push(("MODIFIED_FILE".to_string(), tk.to_string(), None));
            } else if lower == "exec_command" || lower == "async_exec" || lower == "shell_command" {
                out.push((
                    "RAN_CMD".to_string(),
                    tk.to_string(),
                    Some(ev.summary.clone()),
                ));
            }
        }
        if !ev.ok {
            let err_key = target.unwrap_or(&ev.tool_name).to_string();
            out.push((
                "TOOL_ERROR".to_string(),
                err_key,
                Some(format!("{}: {}", ev.tool_name, ev.summary)),
            ));
        }
    }
    out
}

fn format_tool_batch_summary_for_history(tools: &[ToolExecutionRecord]) -> String {
    let parts: Vec<String> = tools
        .iter()
        .take(6)
        .map(|ev| {
            let tgt = ev
                .target
                .as_deref()
                .map(|t| format!("({t})"))
                .unwrap_or_default();
            let flag = if ev.ok { "" } else { " [ERR]" };
            format!("{}{tgt}{flag}", ev.tool_name)
        })
        .collect();
    if parts.is_empty() {
        "Đã gọi công cụ nội bộ.".to_string()
    } else {
        let extra = tools.len().saturating_sub(parts.len());
        if extra > 0 {
            format!("Đã chạy: {}, +{extra}", parts.join(", "))
        } else {
            format!("Đã chạy: {}", parts.join(", "))
        }
    }
}

fn local_os_label() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

fn find_executable_in_path<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for &name in candidates {
            let full = dir.join(name);
            let Ok(meta) = fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            // Trên Windows, bỏ qua stub 0-byte trong Microsoft\WindowsApps.
            if cfg!(windows) && meta.len() == 0 {
                let lower = full.to_string_lossy().to_ascii_lowercase();
                if lower.contains("windowsapps") {
                    continue;
                }
            }
            return Some(name);
        }
    }
    None
}

fn detect_local_script_runtimes_note() -> &'static str {
    static NOTE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NOTE.get_or_init(|| {
        let node_candidates: &[&str] = if cfg!(windows) {
            &["node.exe", "node.cmd"]
        } else {
            &["node"]
        };
        let py_candidates: &[&str] = if cfg!(windows) {
            &["python3.exe", "python.exe"]
        } else {
            &["python3", "python"]
        };
        let has_node = find_executable_in_path(node_candidates).is_some();
        let py_bin = find_executable_in_path(py_candidates);
        match (has_node, py_bin) {
            (true, Some(py)) => {
                let label = py.strip_suffix(".exe").unwrap_or(py);
                format!("Script cục bộ: có sẵn node, {label}.")
            }
            (true, None) => {
                "Script cục bộ: có sẵn node (chưa có Python — ưu tiên Node.js `.mjs` thay vì Python)."
                    .to_string()
            }
            (false, Some(py)) => {
                let label = py.strip_suffix(".exe").unwrap_or(py);
                format!("Script cục bộ: có sẵn {label} (chưa có node).")
            }
            (false, None) => {
                "Script cục bộ: chưa phát hiện node hoặc python trong PATH.".to_string()
            }
        }
    })
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn parse_git_porcelain_path(raw_line: &str) -> Option<(String, String)> {
    if raw_line.len() < 4 {
        return None;
    }
    let code = raw_line[..2].to_string();
    let mut path_part = raw_line[3..].trim().to_string();
    if let Some((_, rhs)) = path_part.split_once(" -> ") {
        path_part = rhs.trim().to_string();
    }
    if path_part.starts_with('"') && path_part.ends_with('"') && path_part.len() >= 2 {
        path_part = path_part[1..path_part.len() - 1].to_string();
    }
    let posix = path_part.replace('\\', "/");
    if posix.is_empty() {
        None
    } else {
        Some((code, posix))
    }
}

fn fingerprint_workspace_file(workspace: &Path, status_code: &str, rel_posix: &str) -> String {
    use std::io::Read;
    let full = workspace.join(rel_posix);
    let Ok(meta) = fs::metadata(&full) else {
        return format!("{status_code}|missing");
    };
    let len = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    if meta.is_file() && len <= 1024 * 1024 {
        if let Ok(file) = fs::File::open(&full) {
            let mut buf = Vec::with_capacity((len as usize).min(512 * 1024));
            if file.take(512 * 1024).read_to_end(&mut buf).is_ok() {
                return format!("{status_code}|{len}|{mtime_nanos}|{:016x}", fnv1a_64(&buf));
            }
        }
    }
    format!("{status_code}|{len}|{mtime_nanos}")
}

/// Chụp nhanh trạng thái dirty/untracked của git repo (kèm fingerprint) trước/sau 1 lượt Assistant.
pub fn capture_workspace_git_snapshot(workspace: &Path) -> Option<HashMap<String, String>> {
    let out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-uall",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some((code, rel)) = parse_git_porcelain_path(line) {
            let fp = fingerprint_workspace_file(workspace, &code, &rel);
            map.insert(rel, fp);
        }
    }
    Some(map)
}

/// Trả về danh sách đường dẫn (POSIX `/`) thực sự thay đổi trong lượt chat vừa xong.
pub fn diff_workspace_git_snapshots(
    before: &HashMap<String, String>,
    after: &HashMap<String, String>,
) -> Vec<String> {
    let mut changed: Vec<String> = after
        .iter()
        .filter(|(path, fp)| before.get(*path) != Some(*fp))
        .map(|(path, _)| path.clone())
        .collect();
    changed.sort();
    changed
}

fn build_tool_summary_json(
    steps: &[StepChecklistItem],
    tools: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
    checkpoint: Option<CheckpointMeta<'_>>,
) -> Option<String> {
    build_tool_summary_json_with_async_meta(steps, tools, changed_files, checkpoint, None)
}

fn build_tool_summary_json_with_async_meta(
    steps: &[StepChecklistItem],
    tools: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
    checkpoint: Option<CheckpointMeta<'_>>,
    async_meta: Option<AsyncLinkMeta<'_>>,
) -> Option<String> {
    let is_interrupted = checkpoint.is_some_and(|c| c.interrupted);
    let has_async_meta = async_meta.as_ref().is_some_and(|m| !m.is_empty());
    if steps.is_empty()
        && tools.is_empty()
        && changed_files.is_none()
        && !is_interrupted
        && !has_async_meta
    {
        return None;
    }
    if is_interrupted || has_async_meta {
        let mut obj = serde_json::Map::new();
        obj.insert("version".to_string(), json!(2));
        if is_interrupted {
            obj.insert("interrupted".to_string(), json!(true));
        }
        obj.insert("steps".to_string(), json!(steps));
        obj.insert("tools".to_string(), json!(tools));
        if let Some(files) = changed_files {
            obj.insert("changedFiles".to_string(), json!(files));
        }
        if let Some(cp) = checkpoint {
            if let Some(goal) = cp.original_goal.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert(
                    "originalGoal".to_string(),
                    json!(clip_chars(goal, ORIGINAL_GOAL_MAX_CHARS)),
                );
            }
            if let Some(out) = cp.last_tool_output.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert(
                    "lastToolOutput".to_string(),
                    json!(clip_chars(out, LAST_TOOL_OUTPUT_MAX_CHARS)),
                );
            }
        }
        if let Some(meta) = async_meta {
            if let Some(tid) = meta.turn_id.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("turnId".to_string(), json!(tid));
            }
            if !meta.waiting_async_jobs.is_empty() {
                obj.insert(
                    "waitingAsyncJobs".to_string(),
                    json!(meta.waiting_async_jobs),
                );
            }
            if let Some(otid) = meta.origin_turn_id.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("originTurnId".to_string(), json!(otid));
            }
            if let Some(omid) = meta.origin_message_id {
                obj.insert("originMessageId".to_string(), json!(omid));
            }
            if !meta.async_job_ids.is_empty() {
                obj.insert("asyncJobIds".to_string(), json!(meta.async_job_ids));
            }
        }
        return serde_json::to_string(&Value::Object(obj)).ok();
    }
    if let Some(files) = changed_files {
        return serde_json::to_string(&json!({
            "version": 2,
            "steps": steps,
            "tools": tools,
            "changedFiles": files,
        }))
        .ok();
    }
    if steps.is_empty() {
        serde_json::to_string(tools).ok()
    } else {
        serde_json::to_string(&json!({
            "version": 2,
            "steps": steps,
            "tools": tools,
        }))
        .ok()
    }
}

/// Lấy nhanh nhánh Git và tóm tắt số tệp thay đổi (nếu `workspace` là một git repo).
pub fn collect_git_context_summary(workspace: &Path) -> Option<(String, String)> {
    let branch_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !branch_out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&branch_out.stdout)
        .trim()
        .to_string();
    if branch.is_empty() {
        return None;
    }
    let status_out = hub_core::silent_command("git")
        .arg("-C")
        .arg(workspace)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
        .ok();
    let status_summary = match status_out {
        Some(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let count = text.lines().filter(|l| !l.trim().is_empty()).count();
            if count == 0 {
                "clean".to_string()
            } else {
                format!("{count} modified/untracked files")
            }
        }
        _ => "unknown".to_string(),
    };
    Some((branch, status_summary))
}

struct CachedMcpCatalog {
    fingerprint: McpConfigFingerprint,
    fetched_at: Instant,
    catalog: McpToolCatalog,
}

fn default_true() -> bool {
    true
}

/// Cấu hình Assistant cục bộ (`~/.codex-hub/assistant.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConfig {
    pub enabled: bool,
    pub default_model: String,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    pub persona_prompt: Option<String>,
    pub max_history_turns: usize,
    #[serde(default)]
    pub codex_mcp_enabled: bool,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
    #[serde(default = "default_true")]
    pub skills_enabled: bool,
    #[serde(default)]
    pub security_full_access: bool,
    #[serde(default = "default_true")]
    pub learning_tools_enabled: bool,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_model: DEFAULT_MODEL_ID.to_string(),
            default_reasoning_effort: None,
            persona_prompt: None,
            max_history_turns: 20,
            codex_mcp_enabled: false,
            memory_enabled: true,
            skills_enabled: true,
            security_full_access: false,
            learning_tools_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantThreadSummary {
    pub thread_id: String,
    pub title: String,
    #[serde(default = "default_thread_source")]
    pub source: String,
    pub last_model: String,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub message_count: u64,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_message_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

fn default_thread_source() -> String {
    "api".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAuditEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub source: String,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

impl AssistantConfig {
    pub fn file_path(hub_home: &Path) -> PathBuf {
        hub_home.join(ASSISTANT_CONFIG_FILE)
    }

    pub fn load_or_default(hub_home: &Path) -> Result<Self, HubError> {
        let path = Self::file_path(hub_home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("assistant.json không hợp lệ: {e}")))
    }

    pub fn save(&self, hub_home: &Path) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| HubError::Internal(format!("Serialize assistant.json lỗi: {e}")))?;
        atomic_write_private_file(&Self::file_path(hub_home), &bytes)
    }
}

/// Sự kiện tiến độ trực tiếp trong lúc Assistant thực thi vòng lặp công cụ.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantTurnEvent {
    ToolStart {
        step: usize,
        tool_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
    },
    ToolDone {
        step: usize,
        tool_name: String,
        ok: bool,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    FocusUpdated {
        text: String,
    },
    StepsUpdated {
        steps: Vec<StepChecklistItem>,
    },
    Attachment(ChatAttachment),
}

/// Tùy chọn chi tiết khi chạy lượt chat trợ lý (dùng cho `hub-telegram`, Desktop Chat & Cron).
#[derive(Default, Clone)]
pub struct AssistantChatOptions<'a> {
    pub turn_id: Option<String>,
    pub model_override: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    /// Mã chuyên gia (`agent_id` hoặc `@handle`) chỉ định trực tiếp cho lượt này.
    pub agent_id_override: Option<&'a str>,
    /// Độ sâu ủy quyền chéo qua `ask_agent` (`0` = luồng chính, `>= 1` = luồng con không gọi đệ quy).
    pub delegation_depth: u8,
    /// Chạy sub-turn tạm thời không ghi vào `assistant.db` và không chiếm `ActiveTurnGuard` của luồng chính.
    pub ephemeral_subturn: bool,
    pub extra_instructions: Option<&'a str>,
    /// Ngữ cảnh tham chiếu trực tiếp từ `@file` / `@conversation` (không lưu vào bong bóng user trong SQLite).
    pub referenced_context: Option<&'a str>,
    /// Ngữ cảnh kênh giao tiếp (ví dụ Telegram `chat_id`, `topic_id`, thư mục `inbox`/`memory`).
    pub channel_context: Option<&'a str>,
    /// Nguồn gọi (`"telegram"` | `"desktop"` | `"cron"` | `"api"`).
    pub source: Option<&'a str>,
    /// Danh sách ảnh đính kèm thật (ví dụ từ Telegram inbox / Desktop upload) để tải lên Web AI.
    pub images: Vec<hub_core::NormalizedImageAttachment>,
    /// Danh sách ảnh/tệp đính kèm của tin user để lưu kèm trong `assistant.db`.
    pub user_attachments: Vec<ChatAttachment>,
    /// Công cụ nội bộ gắn trực tiếp theo phiên (ưu tiên hơn và có thể shadow MCP bên ngoài).
    pub builtin_tools: Option<Arc<dyn BuiltinToolProvider>>,
    /// Kênh phát tiến độ từng bước tool call & attachment trực tiếp.
    pub progress_tx: Option<tokio::sync::mpsc::UnboundedSender<AssistantTurnEvent>>,
    /// Tắt quyền ghi vào bộ nhớ/skill (dùng cho phiên Cron chạy tự động).
    pub disable_memory_write: bool,
    /// Tắt toàn bộ built-in learning/cron tools (dùng cho test text-only thuần).
    pub disable_learning_tools: bool,
    /// Ghi đè quyền `exec_command` riêng cho lượt này (Cron truyền `Some(job.allow_exec)`).
    pub allow_exec_override: Option<bool>,
    /// Chat/Topic mặc định khi `cronjob_manage` tạo lịch mới từ Telegram.
    pub default_delivery_chat_id: Option<i64>,
    pub default_delivery_topic_id: Option<i64>,
    /// Ghi đè thư mục làm việc (`cwd`) cho lượt chat thuộc một Project cục bộ.
    pub workspace_override: Option<PathBuf>,
    /// Khi `true`, không ghi `prompt` vào DB dưới dạng bong bóng `role: "user"` và phát `userMessage: null`
    /// (dùng cho tác vụ nền / lịch tự động xử lý ngầm rồi chỉ gửi phản hồi của Assistant).
    pub silent_user_prompt: bool,
    /// Tiêu đề sạch khi tạo/cập nhật thread mới thay vì lấy nguyên `prompt` kích hoạt ngầm.
    pub thread_title_override: Option<&'a str>,
    /// Nhãn focus ban đầu để UI hiển thị ngay lý do đang xử lý ngầm.
    pub initial_focus: Option<&'a str>,
    /// Mục tiêu gốc được giữ xuyên suốt khi nối tiếp từ tác vụ nền (`async_job`).
    pub continuation_goal: Option<&'a str>,
    /// Checklist các bước của lượt gốc để callback `async_job` tiếp nối đúng tiến độ.
    pub continuation_steps: Option<Vec<StepChecklistItem>>,
    /// `turn_id` của lượt gốc đã sinh ra lô `async_exec`.
    pub origin_turn_id: Option<&'a str>,
    /// ID tin nhắn `assistant` của lượt gốc trong `assistant.db` (phục vụ gom UI).
    pub origin_message_id: Option<i64>,
    /// Danh sách `job_id` được gom trong lượt callback `async_job` này.
    pub async_job_ids: Vec<String>,
    /// Tín hiệu hủy sớm (ví dụ từ Telegram `/new` hoặc `/stop`) để ngắt cả trước khi vào `execute_turn`.
    pub cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
}

impl std::fmt::Debug for AssistantChatOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssistantChatOptions")
            .field("turn_id", &self.turn_id)
            .field("model_override", &self.model_override)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("extra_instructions", &self.extra_instructions)
            .field(
                "referenced_context_len",
                &self.referenced_context.map(str::len),
            )
            .field("channel_context", &self.channel_context)
            .field("source", &self.source)
            .field("images_len", &self.images.len())
            .field("disable_memory_write", &self.disable_memory_write)
            .field("disable_learning_tools", &self.disable_learning_tools)
            .field("allow_exec_override", &self.allow_exec_override)
            .field("silent_user_prompt", &self.silent_user_prompt)
            .field("has_continuation_goal", &self.continuation_goal.is_some())
            .field(
                "continuation_steps_len",
                &self.continuation_steps.as_ref().map(Vec::len),
            )
            .field("origin_turn_id", &self.origin_turn_id)
            .field("origin_message_id", &self.origin_message_id)
            .field("async_job_ids_len", &self.async_job_ids.len())
            .field(
                "builtin_server",
                &self.builtin_tools.as_ref().map(|b| b.server_name()),
            )
            .field("has_cancel_rx", &self.cancel_rx.is_some())
            .finish()
    }
}

/// Bản tóm tắt một lời gọi tool để hiển thị trong Desktop Chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolExecutionRecord {
    pub step: usize,
    pub tool_name: String,
    pub ok: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_step_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Snapshot công cụ đang thực thi trong một lượt Assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningToolSnapshot {
    pub step: usize,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_step_index: Option<usize>,
}

/// Ảnh chụp trạng thái hiện tại của một lượt Assistant đang chạy (dùng cho đồng bộ realtime Telegram ↔ Desktop).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveAssistantTurnSnapshot {
    pub thread_id: String,
    pub turn_id: String,
    pub source: String,
    pub model: String,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default)]
    pub steps: Vec<StepChecklistItem>,
    #[serde(default)]
    pub tools: Vec<ToolExecutionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_tool: Option<RunningToolSnapshot>,
    #[serde(default)]
    pub attachments: Vec<ChatAttachment>,
}

/// Sự kiện realtime phát cho mọi client (Desktop Chat SSE) bất kể lượt chạy xuất phát từ Telegram, Desktop hay Cron.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantRealtimeEvent {
    TurnStarted {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        source: String,
        model: String,
        #[serde(rename = "startedAtMs")]
        started_at_ms: u64,
        #[serde(rename = "userMessage", skip_serializing_if = "Option::is_none")]
        user_message: Option<AssistantMessageRecord>,
        #[serde(skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
    },
    FocusUpdated {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        text: String,
    },
    StepsUpdated {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        steps: Vec<StepChecklistItem>,
    },
    ToolStart {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        step: usize,
        #[serde(rename = "toolName")]
        tool_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(rename = "checklistStepIndex", skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
    },
    ToolDone {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        record: ToolExecutionRecord,
    },
    AttachmentAdded {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        attachment: ChatAttachment,
    },
    TurnFinished {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        source: String,
        ok: bool,
        #[serde(default)]
        cancelled: bool,
        #[serde(rename = "assistantMessage", skip_serializing_if = "Option::is_none")]
        assistant_message: Option<AssistantMessageRecord>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    NotificationsUpdated {
        notifications: hub_core::NotificationConfig,
    },
    AsyncJobUpdated {
        job: AsyncJobRecord,
    },
    UiStateUpdated {
        #[serde(rename = "themeMode")]
        theme_mode: String,
        accent: String,
        surface: String,
        font: String,
        #[serde(rename = "fontScale")]
        font_scale: String,
        language: String,
        #[serde(rename = "sidebarOpen")]
        sidebar_open: bool,
        #[serde(rename = "sidebarWidth")]
        sidebar_width: u16,
    },
    AgentsUpdated {
        action: String,
        #[serde(rename = "agentId")]
        agent_id: String,
    },
}

/// RAII Guard bảo đảm `active_turns` luôn được dọn sạch và phát `TurnFinished` khi lượt kết thúc/lỗi/hủy.
struct ActiveTurnGuard {
    thread_id: String,
    turn_id: String,
    source: String,
    active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
    realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    finished: bool,
}

impl ActiveTurnGuard {
    fn noop(
        active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
        realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    ) -> Self {
        Self {
            thread_id: String::new(),
            turn_id: String::new(),
            source: String::new(),
            active_turns,
            realtime_tx,
            finished: true,
        }
    }

    fn start(
        active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
        realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
        snapshot: ActiveAssistantTurnSnapshot,
        user_message: Option<AssistantMessageRecord>,
    ) -> Self {
        let thread_id = snapshot.thread_id.clone();
        let turn_id = snapshot.turn_id.clone();
        let source = snapshot.source.clone();
        let model = snapshot.model.clone();
        let started_at_ms = snapshot.started_at_ms;
        let focus = snapshot.focus.clone();
        if let Ok(mut guard) = active_turns.lock() {
            guard.insert(thread_id.clone(), snapshot);
        }
        let _ = realtime_tx.send(AssistantRealtimeEvent::TurnStarted {
            thread_id: thread_id.clone(),
            turn_id: turn_id.clone(),
            source: source.clone(),
            model,
            started_at_ms,
            user_message,
            focus,
        });
        Self {
            thread_id,
            turn_id,
            source,
            active_turns,
            realtime_tx,
            finished: false,
        }
    }

    fn update_focus(&self, text: &str) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.focus = Some(text.to_string());
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::FocusUpdated {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            text: text.to_string(),
        });
    }

    fn update_steps(&self, steps: Vec<StepChecklistItem>) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.steps = steps.clone();
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::StepsUpdated {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            steps,
        });
    }

    fn tool_start(
        &self,
        step: usize,
        tool_name: &str,
        target: Option<String>,
        checklist_step_index: Option<usize>,
    ) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.running_tool = Some(RunningToolSnapshot {
                        step,
                        tool_name: tool_name.to_string(),
                        target: target.clone(),
                        checklist_step_index,
                    });
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::ToolStart {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            step,
            tool_name: tool_name.to_string(),
            target,
            checklist_step_index,
        });
    }

    fn tool_done(&self, record: ToolExecutionRecord) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.running_tool = None;
                    snap.tools.push(record.clone());
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::ToolDone {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            record,
        });
    }

    fn add_attachment(&self, attachment: ChatAttachment) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.attachments.push(attachment.clone());
                }
            }
        }
        let _ = self
            .realtime_tx
            .send(AssistantRealtimeEvent::AttachmentAdded {
                thread_id: self.thread_id.clone(),
                turn_id: self.turn_id.clone(),
                attachment,
            });
    }

    fn finish_ok(mut self, assistant_message: Option<AssistantMessageRecord>) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: true,
            cancelled: false,
            assistant_message,
            error: None,
        });
    }

    fn finish_err(
        &mut self,
        error: String,
        cancelled: bool,
        assistant_message: Option<AssistantMessageRecord>,
    ) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: false,
            cancelled,
            assistant_message,
            error: Some(error),
        });
    }
}

impl Drop for ActiveTurnGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: false,
            cancelled: false,
            assistant_message: None,
            error: Some("Lượt xử lý đã kết thúc hoặc bị hủy.".to_string()),
        });
    }
}

/// Một lượt hỏi/đáp trong khung Side Question (phục vụ hỏi bồi multi-turn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestionTurn {
    pub role: String,
    pub content: String,
}

/// Tham số chạy câu hỏi bên lề (`Side Question`) — text-only, ephemeral, ưu tiên profile rảnh.
#[derive(Debug, Clone, Default)]
pub struct SideQuestionParams<'a> {
    pub turn_id: Option<String>,
    pub thread_id: Option<&'a str>,
    pub anchor_message_id: Option<i64>,
    pub selected_text: &'a str,
    pub question: &'a str,
    pub model_override: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub history: &'a [SideQuestionTurn],
}

/// Kết quả trả về của câu hỏi bên lề (`Side Question`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestionResult {
    pub turn_id: String,
    pub content: String,
    pub model: String,
    pub reasoning_effort: String,
    pub worked_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_ms: Option<u64>,
}

const SIDE_Q_MAX_SELECTED_CHARS: usize = 3_000;
const SIDE_Q_MAX_ANCHOR_MSG_CHARS: usize = 3_200;
const SIDE_Q_MAX_PREV_MSG_CHARS: usize = 1_200;
const SIDE_Q_MAX_HISTORY_TURNS: usize = 10;

/// Trích cửa sổ văn bản quanh `needle` trong `full` (an toàn UTF-8) tối đa `max_chars` ký tự.
fn slice_context_around_selection(full: &str, needle: &str, max_chars: usize) -> String {
    let trimmed_full = full.trim();
    if trimmed_full.chars().count() <= max_chars {
        return trimmed_full.to_string();
    }
    let clean_needle = needle.trim();
    if clean_needle.is_empty() {
        return clip_chars(trimmed_full, max_chars);
    }
    let match_byte = trimmed_full.find(clean_needle);
    let Some(byte_pos) = match_byte else {
        return clip_chars(trimmed_full, max_chars);
    };
    let start_char = trimmed_full[..byte_pos].chars().count();
    let needle_chars = clean_needle.chars().count();
    let total_chars = trimmed_full.chars().count();
    let pad = max_chars.saturating_sub(needle_chars) / 2;
    let slice_start = start_char.saturating_sub(pad);
    let slice_end = (slice_start + max_chars).min(total_chars);
    let adjusted_start = slice_end.saturating_sub(max_chars);
    let body: String = trimmed_full
        .chars()
        .skip(adjusted_start)
        .take(slice_end.saturating_sub(adjusted_start))
        .collect();
    let mut out = String::new();
    if adjusted_start > 0 {
        out.push_str("...");
    }
    out.push_str(body.trim());
    if slice_end < total_chars {
        out.push_str("...");
    }
    out
}

/// Xây dựng bản tóm tắt quote đính kèm trong tin nhắn user để giữ ngữ cảnh khi handoff model.
fn format_user_quote_prefix(attachments: &[ChatAttachment]) -> Option<String> {
    let mut parts = Vec::new();
    for att in attachments {
        if att.kind != "quote_ref" {
            continue;
        }
        let Some(raw) = att.caption.as_deref() else {
            continue;
        };
        let clean = raw.trim();
        if clean.is_empty() {
            continue;
        }
        parts.push(format!(
            "[Trích dẫn đang phản hồi: \"{}\"]",
            clip_chars(clean, 500)
        ));
        if parts.len() >= 3 {
            break;
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Kết quả chi tiết của một lượt chat trợ lý kèm metadata hiệu năng.
#[derive(Debug, Clone)]
pub struct AssistantChatResult {
    pub turn_id: String,
    pub agent_id: String,
    pub content: String,
    pub model: String,
    pub reasoning_effort: String,
    pub worked_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub generation_ms: u64,
    pub extraction_source: String,
    pub user_message_id: Option<i64>,
    pub assistant_message_id: Option<i64>,
    pub tool_events: Vec<ToolExecutionRecord>,
    pub steps: Vec<StepChecklistItem>,
}

const TOOL_TARGET_MAX_CHARS: usize = 140;

fn parse_exec_command_failed(output: &str) -> bool {
    let Some(first_line) = output.lines().next().map(str::trim) else {
        return false;
    };
    let rest = first_line
        .strip_prefix("Exit code:")
        .or_else(|| first_line.strip_prefix("exit code:"));
    let Some(code_str) = rest else {
        return false;
    };
    let token = code_str.split_whitespace().next().unwrap_or("");
    matches!(token.parse::<i32>(), Ok(code) if code != 0)
}

fn short_single_line(raw: &str, max_chars: usize) -> String {
    let first = raw
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = first.chars().count();
    if count <= max_chars {
        first
    } else {
        let head: String = first.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn extract_patch_target(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        for prefix in [
            "*** Update File:",
            "*** Add File:",
            "*** Delete File:",
            "*** Move to:",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let p = rest.trim();
                if !p.is_empty() {
                    return Some(p.to_string());
                }
            }
        }
    }
    None
}

fn non_empty_arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = args.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn extract_tool_target(bare_name: &str, args: &Value) -> Option<String> {
    let lower = bare_name.to_ascii_lowercase();
    let owned: Option<String> = if lower == "exec_command" || lower == "shell_command" {
        non_empty_arg_str(args, &["cmd", "command"]).map(str::to_string)
    } else if lower == "read_file"
        || lower == local_tools::TOOL_VIEW_IMAGE
        || lower == "write_file"
        || lower == "edit_file"
    {
        non_empty_arg_str(args, &["path", "file_path", "file", "target_file"]).map(str::to_string)
    } else if lower == "apply_patch" {
        non_empty_arg_str(args, &["path", "file_path", "file"])
            .map(str::to_string)
            .or_else(|| args.as_str().and_then(extract_patch_target))
            .or_else(|| {
                non_empty_arg_str(args, &["input", "patch", "diff"]).and_then(extract_patch_target)
            })
    } else if lower == "session_search" || lower == "tool_search" {
        non_empty_arg_str(args, &["query", "pattern"]).map(str::to_string)
    } else if lower == learning_tools::TOOL_ASK_AGENT {
        let ag = non_empty_arg_str(args, &["agent", "agent_id"]);
        let task = non_empty_arg_str(args, &["task", "prompt"]);
        match (ag, task) {
            (Some(a), Some(t)) => Some(format!("{a} · {t}")),
            (Some(a), None) => Some(a.to_string()),
            _ => None,
        }
    } else if lower == "memory_manage" {
        let action = non_empty_arg_str(args, &["action"]);
        let extra = non_empty_arg_str(args, &["content", "target", "tab", "query"]);
        match (action, extra) {
            (Some(a), Some(e)) => Some(format!("{a} · {e}")),
            (Some(a), None) => Some(a.to_string()),
            (None, Some(e)) => Some(e.to_string()),
            (None, None) => None,
        }
    } else if lower == "skill_manage" {
        let action = non_empty_arg_str(args, &["action"]);
        let name = non_empty_arg_str(args, &["name", "skill_name", "id"]);
        match (action, name) {
            (Some(a), Some(n)) => Some(format!("{a} · {n}")),
            (Some(a), None) => Some(a.to_string()),
            (None, Some(n)) => Some(n.to_string()),
            (None, None) => None,
        }
    } else if lower == "cronjob_manage" {
        let action = non_empty_arg_str(args, &["action"]);
        let label = non_empty_arg_str(args, &["title", "id", "name"]);
        match (action, label) {
            (Some(a), Some(l)) => Some(format!("{a} · {l}")),
            (Some(a), None) => Some(a.to_string()),
            (None, Some(l)) => Some(l.to_string()),
            (None, None) => None,
        }
    } else if lower == "ask_agent" {
        let agent = non_empty_arg_str(args, &["agent", "agent_id"]).unwrap_or("agent");
        let bg = args
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let task = non_empty_arg_str(args, &["task", "prompt"]).unwrap_or("");
        let tag = if bg { " [bg]" } else { "" };
        if task.is_empty() {
            Some(format!("{agent}{tag}"))
        } else {
            Some(format!("{agent}{tag} · {task}"))
        }
    } else if lower == "async_exec" {
        let action = non_empty_arg_str(args, &["action"]);
        let label = non_empty_arg_str(args, &["cmd", "command", "job_id", "jobId", "id"]);
        match (action, label) {
            (Some(a), Some(l)) => Some(format!("{a} · {l}")),
            (Some(a), None) => Some(a.to_string()),
            (None, Some(l)) => Some(l.to_string()),
            (None, None) => None,
        }
    } else if lower == "assistant_send_photo" || lower == "assistant_send_file" {
        non_empty_arg_str(args, &["path", "file_path", "caption"]).map(str::to_string)
    } else if lower == "media_generate_image" {
        non_empty_arg_str(args, &["prompt", "caption"]).map(str::to_string)
    } else if lower == "media_synthesize_speech" {
        non_empty_arg_str(args, &["text", "caption", "voice"]).map(str::to_string)
    } else if lower == "web_fetch" {
        non_empty_arg_str(args, &["url"]).map(str::to_string)
    } else if lower == "hub_help" {
        non_empty_arg_str(args, &["topic"]).map(str::to_string)
    } else if lower == "hub_control" {
        let action = non_empty_arg_str(args, &["action"]);
        let extra = non_empty_arg_str(args, &["name", "skillId", "themeMode", "accent"]);
        match (action, extra) {
            (Some(a), Some(e)) => Some(format!("{a} · {e}")),
            (Some(a), None) => Some(a.to_string()),
            (None, Some(e)) => Some(e.to_string()),
            (None, None) => None,
        }
    } else {
        non_empty_arg_str(
            args,
            &[
                "command",
                "cmd",
                "path",
                "file_path",
                "url",
                "query",
                "pattern",
                "action",
                "title",
                "name",
                "text",
                "app",
                "window",
                "target",
            ],
        )
        .map(str::to_string)
        .or_else(|| {
            let map = args.as_object()?;
            for (k, v) in map {
                match v {
                    Value::String(s) if !s.trim().is_empty() => {
                        return Some(format!("{k}={}", s.trim()));
                    }
                    Value::Number(n) => return Some(format!("{k}={n}")),
                    Value::Bool(b) => return Some(format!("{k}={b}")),
                    _ => continue,
                }
            }
            None
        })
    };
    owned
        .map(|s| short_single_line(&s, TOOL_TARGET_MAX_CHARS))
        .filter(|s| !s.is_empty())
}

fn describe_tool_focus(bare_name: &str, args: &Value) -> String {
    let lower = bare_name.to_ascii_lowercase();
    let target = extract_tool_target(bare_name, args);
    match lower.as_str() {
        "read_file" => match target {
            Some(p) => {
                let name = Path::new(&p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&p);
                format!("Đọc tệp {name}")
            }
            None => "Đọc tệp trong workspace".to_string(),
        },
        "view_image" => match target {
            Some(p) => {
                let name = Path::new(&p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&p);
                format!("Quan sát ảnh {name}")
            }
            None => "Quan sát ảnh cục bộ".to_string(),
        },
        "apply_patch" => match target {
            Some(p) => {
                let name = Path::new(&p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&p);
                format!("Cập nhật tệp {name}")
            }
            None => "Áp dụng bản vá tệp".to_string(),
        },
        "exec_command" | "shell_command" => match target {
            Some(c) => format!("Chạy lệnh: {c}"),
            None => "Chạy lệnh cục bộ".to_string(),
        },
        "memory_manage" => "Cập nhật/tra cứu bộ nhớ".to_string(),
        "session_search" => match target {
            Some(q) => format!("Tìm hội thoại: {q}"),
            None => "Tìm kiếm hội thoại cũ".to_string(),
        },
        "skill_manage" => "Quản lý kỹ năng".to_string(),
        "cronjob_manage" => "Quản lý lịch chạy tự động".to_string(),
        "async_exec" => match target {
            Some(c) => format!("Tác vụ nền: {c}"),
            None => "Quản lý tác vụ chạy nền".to_string(),
        },
        "tool_search" => match target {
            Some(q) => format!("Mở khóa công cụ: {q}"),
            None => "Mở khóa công cụ MCP".to_string(),
        },
        "media_generate_image" => "Tạo/sửa ảnh (Gemini Image)".to_string(),
        "media_synthesize_speech" => "Tổng hợp giọng nói (AI Studio TTS)".to_string(),
        "web_fetch" => match target {
            Some(u) => format!("Đọc trang web: {u}"),
            None => "Đọc trang web".to_string(),
        },
        "hub_help" => match target {
            Some(t) => format!("Tra cứu hướng dẫn Codex Hub: {t}"),
            None => "Tra cứu hướng dẫn Codex Hub".to_string(),
        },
        "hub_control" => match target {
            Some(a) => format!("Điều khiển Codex Hub: {a}"),
            None => "Điều khiển Codex Hub".to_string(),
        },
        _ => format!("Đang chạy {bare_name}"),
    }
}

/// Áp dụng `[[STEP]]` đã phân tích vào danh sách checklist hiện tại của lượt chat.
/// Trả về `(checklist_changed, focus_text)`.
pub fn apply_parsed_step_note(
    active_steps: &mut Vec<StepChecklistItem>,
    parsed: ParsedStepNote,
) -> (bool, Option<String>) {
    match parsed {
        ParsedStepNote::Checklist { items } => {
            *active_steps = items;
            let current_title = active_steps
                .iter()
                .find(|s| s.status == StepChecklistStatus::InProgress)
                .map(|s| s.title.clone());
            (true, current_title)
        }
        ParsedStepNote::AdvanceTo { step_index } => {
            if active_steps.is_empty() || step_index == 0 || step_index > active_steps.len() {
                return (false, None);
            }
            let target_idx = step_index - 1;
            for (i, item) in active_steps.iter_mut().enumerate() {
                if i < target_idx {
                    item.status = StepChecklistStatus::Done;
                } else if i == target_idx {
                    item.status = StepChecklistStatus::InProgress;
                } else if item.status == StepChecklistStatus::InProgress {
                    item.status = StepChecklistStatus::Pending;
                }
            }
            let title = active_steps.get(target_idx).map(|s| s.title.clone());
            (true, title)
        }
        ParsedStepNote::Focus { text } => (false, Some(text)),
    }
}

/// Áp dụng `[[STEP]]` kèm cơ chế cứu hộ khi model đặt checklist GFM trần ngay bên ngoài
/// `[[STEP]]...[[/STEP]]` (nằm trong `commentary` phía trước `[[STEP]]step: N[[/STEP]]` / `[[CALL]]`).
pub fn apply_step_note_with_commentary_fallback(
    active_steps: &mut Vec<StepChecklistItem>,
    step_note: Option<&str>,
    commentary: Option<&str>,
) -> (bool, Option<String>) {
    let parsed_note = step_note.and_then(parse_step_note_content);
    let note_is_checklist = matches!(parsed_note, Some(ParsedStepNote::Checklist { .. }));
    let commentary_checklist = if !note_is_checklist {
        commentary
            .and_then(parse_step_note_content)
            .filter(|p| matches!(p, ParsedStepNote::Checklist { .. }))
    } else {
        None
    };

    let mut steps_changed = false;
    let mut focus_out: Option<String> = None;

    if let Some(cl) = commentary_checklist {
        let (changed, focus) = apply_parsed_step_note(active_steps, cl);
        steps_changed |= changed;
        if focus.is_some() {
            focus_out = focus;
        }
    }
    if let Some(parsed) = parsed_note {
        let (changed, focus) = apply_parsed_step_note(active_steps, parsed);
        steps_changed |= changed;
        if focus.is_some() {
            focus_out = focus;
        }
    }

    (steps_changed, focus_out)
}

/// Dịch vụ Assistant dùng chung cho `/clients/assistant/v1/*`, Desktop Chat, `hub-telegram` và Cron.
#[derive(Clone)]
pub struct AssistantService {
    hub_home: PathBuf,
    engine: Arc<WebTurnEngine>,
    store: Option<Arc<AssistantStore>>,
    mcp_cache: Arc<tokio::sync::Mutex<Option<CachedMcpCatalog>>>,
    unlocked_tools_by_thread: Arc<tokio::sync::Mutex<HashMap<String, Vec<String>>>>,
    delivery_sink: Arc<std::sync::Mutex<Option<Arc<dyn ScheduleDeliverySink>>>>,
    scheduler_stop_tx: Arc<std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>>,
    scheduler_run_lock: Arc<tokio::sync::Mutex<()>>,
    realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
    async_jobs: Arc<AsyncExecManager>,
}

impl AssistantService {
    pub fn new(hub_home: impl Into<PathBuf>, engine: Arc<WebTurnEngine>) -> Self {
        let home: PathBuf = hub_home.into();
        let store = match AssistantStore::open(&home) {
            Ok(s) => Some(Arc::new(s)),
            Err(err) => {
                eprintln!("[hub-assistant] Cảnh báo: không mở được assistant.db: {err}");
                None
            }
        };
        let (realtime_tx, _) = tokio::sync::broadcast::channel(256);
        let async_jobs = Arc::new(AsyncExecManager::with_realtime_and_store(
            realtime_tx.clone(),
            store.clone(),
        ));
        Self {
            hub_home: home,
            engine,
            store,
            mcp_cache: Arc::new(tokio::sync::Mutex::new(None)),
            unlocked_tools_by_thread: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            delivery_sink: Arc::new(std::sync::Mutex::new(None)),
            scheduler_stop_tx: Arc::new(std::sync::Mutex::new(None)),
            scheduler_run_lock: Arc::new(tokio::sync::Mutex::new(())),
            realtime_tx,
            active_turns: Arc::new(std::sync::Mutex::new(HashMap::new())),
            async_jobs,
        }
    }

    /// Trình quản lý tác vụ chạy nền (`async_exec`) kèm callback tự đánh thức thread gốc.
    pub fn async_jobs(&self) -> Arc<AsyncExecManager> {
        self.async_jobs.clone()
    }

    /// Trả về danh sách tác vụ nền `async_exec` đang ở trạng thái `Running`.
    pub fn list_active_async_jobs(&self) -> Vec<AsyncJobRecord> {
        self.async_jobs.list_running(None)
    }

    /// Kiểm tra xem một thread có lượt Assistant đang chạy dở dang hay không.
    pub fn is_thread_turn_active(&self, thread_id: &str) -> bool {
        let target = if thread_id.starts_with("assistant:") {
            thread_id.to_string()
        } else {
            format!("assistant:{thread_id}")
        };
        self.active_turns
            .lock()
            .map(|g| g.contains_key(&target))
            .unwrap_or(false)
    }

    /// Tìm thư mục gốc dự án được gắn với `thread_id` (nếu có và không nằm trong Hard Denylist).
    pub fn resolve_thread_project_workspace(&self, thread_id: &str) -> Option<PathBuf> {
        let scoped = if thread_id.starts_with("assistant:") {
            thread_id.to_string()
        } else {
            format!("assistant:{thread_id}")
        };
        self.store
            .as_ref()?
            .get_thread(&scoped)
            .ok()
            .flatten()
            .and_then(|t| t.project_id)
            .and_then(|pid| {
                self.store
                    .as_ref()?
                    .get_project(&pid)
                    .ok()
                    .flatten()
                    .and_then(|p| {
                        let path = PathBuf::from(&p.root_path);
                        (path.is_dir() && !local_tools::is_path_denied(&path)).then_some(path)
                    })
            })
    }

    /// Đăng ký nhận luồng sự kiện realtime cho mọi lượt Assistant (Telegram, Desktop, Cron).
    pub fn subscribe_realtime(&self) -> tokio::sync::broadcast::Receiver<AssistantRealtimeEvent> {
        self.realtime_tx.subscribe()
    }

    /// Phát một sự kiện realtime tùy ý (ví dụ đồng bộ giao diện Desktop tức thì qua SSE).
    pub fn emit_realtime_event(&self, ev: AssistantRealtimeEvent) {
        let _ = self.realtime_tx.send(ev);
    }

    /// Phát sự kiện cập nhật cấu hình thông báo Desktop realtime (cho cả Tauri Rust & UI).
    pub fn broadcast_notifications_updated(&self, cfg: &hub_core::NotificationConfig) {
        let _ = self
            .realtime_tx
            .send(AssistantRealtimeEvent::NotificationsUpdated {
                notifications: cfg.clone(),
            });
    }

    /// Lấy tiêu đề hiển thị của một thread để dựng tiêu đề thông báo Desktop.
    pub fn get_thread_title(&self, thread_id: &str) -> Option<String> {
        self.store
            .as_ref()?
            .get_thread(thread_id)
            .ok()
            .flatten()
            .map(|t| t.title.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Trả về snapshot các lượt Assistant đang chạy để client vừa mở app đồng bộ ngay lập tức.
    pub fn list_active_turns(&self) -> Vec<ActiveAssistantTurnSnapshot> {
        self.active_turns
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Tìm `thread_id` tương ứng với một `turn_id` đang chạy.
    pub fn active_thread_id_for_turn(&self, turn_id: &str) -> Option<String> {
        self.active_turns.lock().ok().and_then(|g| {
            g.values()
                .find(|s| s.turn_id == turn_id)
                .map(|s| s.thread_id.clone())
        })
    }

    /// Cập nhật nhãn phase hiện tại của một lượt đang chạy.
    pub fn update_active_turn_phase(&self, turn_id: &str, phase_label: &str) {
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.values_mut().find(|s| s.turn_id == turn_id) {
                snap.phase = Some(phase_label.to_string());
            }
        }
    }

    pub fn store(&self) -> Option<&Arc<AssistantStore>> {
        self.store.as_ref()
    }

    pub fn schedules(&self) -> ScheduleStore {
        ScheduleStore::new(&self.hub_home)
    }

    pub fn set_delivery_sink(&self, sink: Option<Arc<dyn ScheduleDeliverySink>>) {
        if let Ok(mut g) = self.delivery_sink.lock() {
            *g = sink;
        }
    }

    pub fn get_delivery_sink(&self) -> Option<Arc<dyn ScheduleDeliverySink>> {
        self.delivery_sink.lock().ok().and_then(|g| g.clone())
    }

    /// Khởi chạy `SchedulerRunner` in-process (ticker 30s, file lock `.cron.lock`, chạy tuần tự).
    pub fn start_scheduler(&self, sink: Option<Arc<dyn ScheduleDeliverySink>>) {
        if let Some(s) = sink {
            self.set_delivery_sink(Some(s));
        }
        let Ok(mut guard) = self.scheduler_stop_tx.lock() else {
            return;
        };
        if guard.is_some() {
            return;
        }
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        *guard = Some(tx);
        drop(guard);

        let svc = self.clone();
        tokio::spawn(async move {
            let _lock = match CronFileLock::try_acquire(&svc.hub_home) {
                Some(l) => l,
                None => return,
            };
            let mut ticker = tokio::time::interval(Duration::from_secs(30));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        let now_ms = unix_now_ms();
                        let Ok((due, skipped)) = svc.schedules().claim_due_jobs(now_ms) else {
                            continue;
                        };
                        for sk in skipped {
                            svc.append_audit(
                                "cron",
                                "schedule_skipped",
                                &format!("id={}, title={}", sk.id, sk.title),
                                true,
                            );
                        }
                        if due.is_empty() {
                            continue;
                        }
                        let _run_guard = svc.scheduler_run_lock.lock().await;
                        for job in due {
                            // Ưu tiên lượt chat người dùng / Codex: chờ tối đa 30s nếu engine đang bận.
                            for _ in 0..10 {
                                if svc.engine.active_turn_ids().is_empty() {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                            let sink_now = svc.get_delivery_sink();
                            let _ = execute_schedule_job(&svc, sink_now.as_ref(), &job).await;
                        }
                    }
                    res = rx.changed() => {
                        if res.is_err() || *rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }

    pub fn stop_scheduler(&self) {
        if let Ok(mut guard) = self.scheduler_stop_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(true);
            }
        }
    }

    /// Chạy ngay 1 lịch cron (bỏ qua due time, vẫn giữ lock tuần tự).
    pub async fn run_schedule_now(&self, job_id: &str) -> Result<String, HubError> {
        let job = self
            .schedules()
            .get(job_id)
            .ok_or_else(|| HubError::InvalidRequest(format!("Không tìm thấy lịch `{job_id}`.")))?;
        let _run_guard = self.scheduler_run_lock.lock().await;
        let sink = self.get_delivery_sink();
        execute_schedule_job(self, sink.as_ref(), &job)
            .await
            .map_err(HubError::Upstream)
    }

    /// Lấy danh mục MCP tool từ cache (TTL 180s + tự vô hiệu khi fingerprint file đổi) hoặc discovery song song.
    pub async fn get_or_discover_mcp_tools(&self) -> McpToolCatalog {
        let fingerprint = compute_mcp_config_fingerprint(&self.hub_home);
        {
            let guard = self.mcp_cache.lock().await;
            if let Some(cached) = guard.as_ref() {
                if cached.fingerprint == fingerprint && cached.fetched_at.elapsed() < MCP_CACHE_TTL
                {
                    return cached.catalog.clone();
                }
            }
        }
        let catalog = discover_enabled_mcp_tools(&self.hub_home).await;
        let mut guard = self.mcp_cache.lock().await;
        *guard = Some(CachedMcpCatalog {
            fingerprint,
            fetched_at: Instant::now(),
            catalog: catalog.clone(),
        });
        catalog
    }

    /// Xóa cache danh mục MCP (gọi sau khi thêm/sửa/bật/tắt/đổi policy MCP).
    pub async fn invalidate_mcp_cache(&self) {
        let mut guard = self.mcp_cache.lock().await;
        *guard = None;
    }

    pub fn get_config(&self) -> Result<AssistantConfig, HubError> {
        AssistantConfig::load_or_default(&self.hub_home)
    }

    pub fn save_config(&self, cfg: &AssistantConfig) -> Result<(), HubError> {
        cfg.save(&self.hub_home)?;
        self.append_audit("admin", "save_config", "Cập nhật cấu hình Assistant", true);
        Ok(())
    }

    pub fn hub_home(&self) -> &Path {
        &self.hub_home
    }

    pub fn engine(&self) -> &Arc<WebTurnEngine> {
        &self.engine
    }

    pub fn memory(&self) -> MemoryFilesStore {
        MemoryFilesStore::new(&self.hub_home)
    }

    pub fn agents(&self) -> AgentsStore {
        AgentsStore::new(&self.hub_home)
    }

    /// Lấy kho bộ nhớ 2 tầng theo phạm vi (`None` / `"shared"` = toàn cục; `Some(agent_id)` = `profile.md` chung + bộ nhớ riêng của chuyên gia).
    pub fn memory_for_scope(&self, scope: Option<&str>) -> Result<MemoryFilesStore, HubError> {
        let Some(raw) = scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("shared"))
        else {
            return Ok(self.memory());
        };
        if let Some(agent) = self.agents().find(raw)? {
            MemoryFilesStore::for_agent(
                &self.hub_home,
                &agent.id,
                &agent.name,
                agent.use_root_memory,
            )
        } else {
            let clean = sanitize_agent_id(raw)?;
            MemoryFilesStore::for_agent(&self.hub_home, &clean, &clean, false)
        }
    }

    pub fn delete_agent(&self, agent_id: &str) -> Result<bool, HubError> {
        let clean = sanitize_agent_id(agent_id)?;
        let deleted = self.agents().delete(&clean)?;
        if deleted {
            if let Some(st) = &self.store {
                let _ = st.clear_deleted_agent_references(&clean);
            }
            let _ = self.schedules().clear_deleted_agent_references(&clean);
            self.append_audit(
                "admin",
                "delete_agent",
                &format!("Xóa chuyên gia {clean}"),
                true,
            );
            self.emit_realtime_event(AssistantRealtimeEvent::AgentsUpdated {
                action: "deleted".to_string(),
                agent_id: clean.clone(),
            });
        }
        Ok(deleted)
    }

    pub fn personalization(&self) -> PersonalizationStore {
        PersonalizationStore::new(&self.hub_home)
    }

    pub fn skills(&self) -> SkillsManager {
        SkillsManager::new(&self.hub_home)
    }

    pub fn system_mcp_config(&self) -> SystemMcpConfig {
        system_tools::load_system_mcp_config(&self.hub_home)
    }

    pub fn save_system_mcp_config(&self, cfg: &SystemMcpConfig) -> Result<(), HubError> {
        system_tools::save_system_mcp_config(&self.hub_home, cfg)
    }

    pub fn list_system_mcp_servers(&self) -> Vec<SystemMcpServerInfo> {
        system_tools::list_system_mcp_servers(&self.hub_home)
    }

    pub fn list_threads(&self) -> Vec<AssistantThreadSummary> {
        if let Some(store) = &self.store {
            return store.list_threads(None, None, 100);
        }
        let p = self.hub_home.join(ASSISTANT_THREADS_FILE);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        let mut list: Vec<AssistantThreadSummary> = serde_json::from_str(&raw).unwrap_or_default();
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list
    }

    pub fn record_thread(&self, thread_id: &str, title: &str, model: &str) {
        self.record_thread_with_source(thread_id, title, "api", model, None);
    }

    pub fn record_thread_with_source(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
    ) {
        self.record_thread_with_source_and_agent(
            thread_id,
            title,
            source,
            model,
            reasoning_effort,
            None,
        );
    }

    pub fn record_thread_with_source_and_agent(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
        agent_id: Option<&str>,
    ) {
        if let Some(store) = &self.store {
            let _ = store.upsert_thread_with_agent(
                thread_id,
                title,
                source,
                model,
                reasoning_effort,
                agent_id,
            );
            return;
        }
        let mut list = self.list_threads();
        let now_ms = unix_now_ms();
        if let Some(existing) = list.iter_mut().find(|t| t.thread_id == thread_id) {
            existing.message_count = existing.message_count.saturating_add(1);
            existing.last_model = model.to_string();
            if existing.agent_id.is_none() {
                existing.agent_id = agent_id.map(str::to_string);
            }
            existing.updated_at_ms = now_ms;
        } else {
            list.push(AssistantThreadSummary {
                thread_id: thread_id.to_string(),
                title: title.chars().take(60).collect(),
                source: source.to_string(),
                last_model: model.to_string(),
                reasoning_effort: reasoning_effort.map(str::to_string),
                pinned: false,
                message_count: 1,
                project_id: None,
                parent_thread_id: None,
                forked_from_message_id: None,
                forked_from_model: None,
                agent_id: agent_id.map(str::to_string),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            });
        }
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list.truncate(100);
        if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let _ = atomic_write_private_file(&self.hub_home.join(ASSISTANT_THREADS_FILE), &bytes);
        }
    }

    fn delegate_sub_key(parent_thread_id: &str, peer_id: &str) -> String {
        // Băm FNV-1a 64-bit ổn định theo thread cha để giữ mạch tab Temporary giữa nhiều lần gọi `ask_agent` trong cùng 1 phiên.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in parent_thread_id.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("delegate_{hash:016x}_{peer_id}")
    }

    pub fn delete_thread(&self, thread_id: &str) -> Result<bool, HubError> {
        let target = thread_id.trim();
        if target.is_empty() {
            return Err(HubError::InvalidRequest(
                "thread_id không được rỗng.".into(),
            ));
        }
        let deleted = if let Some(store) = &self.store {
            store.delete_thread(target)?
        } else {
            let mut list = self.list_threads();
            let before = list.len();
            list.retain(|t| t.thread_id != target);
            if list.len() == before {
                false
            } else {
                let bytes = serde_json::to_vec_pretty(&list).map_err(|e| {
                    HubError::Internal(format!("Serialize assistant-threads.json lỗi: {e}"))
                })?;
                atomic_write_private_file(&self.hub_home.join(ASSISTANT_THREADS_FILE), &bytes)?;
                true
            }
        };
        if !deleted {
            return Ok(false);
        }
        self.engine.clear_conversation(target);
        if let Some(stripped) = target.strip_prefix("assistant:") {
            self.engine.clear_conversation(stripped);
        } else {
            self.engine
                .clear_conversation(&format!("assistant:{target}"));
        }
        // Dọn sạch các phiên Temporary ủy quyền con gắn với thread cha này.
        let canonical_parent = if target.starts_with("assistant:") {
            target.to_string()
        } else {
            format!("assistant:{target}")
        };
        for ag in self.agents().list().unwrap_or_default() {
            let sub_key = Self::delegate_sub_key(&canonical_parent, &ag.id);
            self.engine
                .clear_conversation(&format!("assistant:{sub_key}"));
        }
        self.append_audit(
            "admin",
            "delete_thread",
            &format!("Xóa thread {target}"),
            true,
        );
        Ok(true)
    }

    /// Nạp lịch sử hội thoại đã lưu trong SQLite (chạy trước khi ghi tin nhắn user hiện tại).
    /// Giữ luôn tin User #1 nếu vượt cửa sổ phân trang và nối kèm tóm tắt kỹ thuật từ `tool_summary`.
    #[cfg(test)]
    fn load_thread_prior_history(&self, scoped_thread_id: &str) -> Vec<NormalizedTurn> {
        self.load_thread_prior_history_with_limit(scoped_thread_id, 200)
    }

    fn load_thread_prior_history_with_limit(
        &self,
        scoped_thread_id: &str,
        recent_limit: usize,
    ) -> Vec<NormalizedTurn> {
        let Some(store) = self.store.as_ref() else {
            return Vec::new();
        };
        let Ok(records) = store.list_messages(scoped_thread_id, None, recent_limit) else {
            return Vec::new();
        };
        let mut combined = records;
        if let Ok(Some(first_user)) = store.first_user_message(scoped_thread_id) {
            if !first_user.content.trim().is_empty()
                && !combined.iter().any(|r| r.id == first_user.id)
            {
                combined.insert(0, first_user);
            }
        }
        combined
            .into_iter()
            .filter_map(|rec| {
                let text = rec.content.trim();
                let (role, is_user_text) = match rec.role.as_str() {
                    "user" => (NormalizedTurnRole::User, true),
                    "assistant" => (NormalizedTurnRole::Assistant, false),
                    _ => return None,
                };
                let tool_note = if role == NormalizedTurnRole::Assistant {
                    learning_tools::summarize_message_tool_activity(
                        rec.tool_summary.as_deref(),
                        &rec.attachments,
                        360,
                    )
                } else {
                    None
                };
                let quote_prefix = if role == NormalizedTurnRole::User {
                    format_user_quote_prefix(&rec.attachments)
                } else {
                    None
                };
                let content = match (role, text.is_empty(), quote_prefix, tool_note) {
                    (NormalizedTurnRole::User, true, Some(qp), _) => qp,
                    (NormalizedTurnRole::User, false, Some(qp), _) => format!("{qp}\n{text}"),
                    (_, true, _, None) => return None,
                    (_, true, _, Some(note)) => format!("[Hoạt động kỹ thuật lượt này: {note}]"),
                    (_, false, _, None) => text.to_string(),
                    (_, false, _, Some(note)) => {
                        format!("{text}\n[Hoạt động kỹ thuật lượt này: {note}]")
                    }
                };
                Some(NormalizedTurn {
                    id: Some(rec.id.to_string()),
                    role,
                    content,
                    tool_name: None,
                    call_id: None,
                    is_user_text,
                })
            })
            .collect()
    }

    fn build_thread_handoff_graph_summary(&self, scoped_thread_id: &str) -> Option<String> {
        let store = self.store.as_ref()?;
        let thread = store.get_thread(scoped_thread_id).ok().flatten()?;
        if thread.message_count == 0 && thread.parent_thread_id.is_none() {
            return None;
        }
        let mut lines = Vec::new();
        lines.push(format!(
            "[CHỈ MỤC ĐỒ THỊ HỘI THOẠI]\n- Thread: `{}` ({} tin nhắn đã lưu)",
            thread.thread_id, thread.message_count
        ));
        let chain = store.get_thread_lineage(scoped_thread_id, 4);
        if chain.len() > 1 {
            let parent = &chain[1];
            let msg_mark = thread
                .forked_from_message_id
                .map(|m| format!(" tại msg #{m}"))
                .unwrap_or_default();
            let model_mark = thread
                .forked_from_model
                .as_deref()
                .map(|m| format!(" từ `{m}`"))
                .unwrap_or_default();
            lines.push(format!(
                "- FORKED_FROM: `{}`{msg_mark}{model_mark}",
                parent.thread_id
            ));
        }
        let art = store.summarize_thread_artifact_graph(scoped_thread_id, 6);
        if !art.modified_files.is_empty() {
            lines.push(format!("- File đã sửa: {}", art.modified_files.join(", ")));
        }
        if !art.read_files.is_empty() {
            lines.push(format!("- File đã đọc: {}", art.read_files.join(", ")));
        }
        if !art.recent_errors.is_empty() {
            lines.push(format!("- Lỗi gần đây: {}", art.recent_errors.join(", ")));
        }
        Some(clip_chars(&lines.join("\n"), 900))
    }

    pub fn list_audit(&self, limit: usize) -> Vec<AssistantAuditEntry> {
        let p = self.hub_home.join(ASSISTANT_AUDIT_LOG);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for line in raw.lines().rev() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<AssistantAuditEntry>(line) {
                items.push(entry);
                if items.len() >= limit {
                    break;
                }
            }
        }
        items
    }

    pub fn append_audit(&self, source: &str, action: &str, detail: &str, ok: bool) {
        let p = self.hub_home.join(ASSISTANT_AUDIT_LOG);
        if let Some(parent) = p.parent() {
            let _ = ensure_private_dir(parent);
        }
        let entry = AssistantAuditEntry {
            id: format!("aud_{}", Uuid::new_v4().simple()),
            timestamp_ms: unix_now_ms(),
            source: source.to_string(),
            action: action.to_string(),
            detail: detail.chars().take(400).collect(),
            ok,
        };
        let Ok(line) = serde_json::to_string(&entry) else {
            return;
        };
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&p) {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }

    pub fn list_models(&self) -> Result<Vec<ModelCatalogEntry>, HubError> {
        self.engine.catalog().list_enabled_models()
    }

    /// Chuẩn hóa payload request theo cấu hình Assistant và cô lập `thread_id` với prefix `assistant:`.
    pub fn prepare_payload(&self, raw: Value) -> Value {
        self.prepare_payload_for_agent(raw, None)
    }

    pub fn prepare_payload_for_agent(
        &self,
        mut raw: Value,
        agent_opt: Option<&AgentProfile>,
    ) -> Value {
        let cfg = self.get_config().unwrap_or_default();
        if let Some(obj) = raw.as_object_mut() {
            let needs_model = obj
                .get("model")
                .and_then(Value::as_str)
                .map(|s| s.trim().is_empty())
                .unwrap_or(true);
            if needs_model {
                let fallback_model = agent_opt
                    .and_then(|a| a.default_model.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&cfg.default_model);
                obj.insert(
                    "model".to_string(),
                    Value::String(fallback_model.to_string()),
                );
            }
            if let Some(default_effort) = agent_opt
                .and_then(|a| a.default_reasoning_effort.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    cfg.default_reasoning_effort
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
            {
                let has_effort = obj
                    .get("reasoning")
                    .and_then(|r| r.get("effort"))
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if !has_effort {
                    let reasoning = obj
                        .entry("reasoning".to_string())
                        .or_insert_with(|| json!({}));
                    if let Some(reasoning_obj) = reasoning.as_object_mut() {
                        reasoning_obj.insert(
                            "effort".to_string(),
                            Value::String(default_effort.to_string()),
                        );
                    }
                }
            }

            let has_tools = obj
                .get("tools")
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty());
            let agent_allows_exec = agent_opt.is_none_or(|a| a.allow_exec);
            let full_exec_active = cfg.security_full_access && agent_allows_exec;
            let mut instruction_parts = Vec::new();
            let os_label = local_os_label();
            let workspace = local_tools::resolve_assistant_workspace(&self.hub_home);
            let tool_scope_note = if full_exec_active {
                "Mình đang bật Full access: bạn có thể dùng `exec_command`, `apply_patch`, `read_file` và các công cụ MCP đã khai báo / mở khóa qua `tool_search`."
            } else if has_tools {
                "Phiên này chỉ được gọi đúng các công cụ đã khai báo (hoặc mở khóa qua `tool_search`)."
            } else {
                "Phiên chat này chỉ trả lời văn bản trực tiếp, không có công cụ chạy lệnh trên máy."
            };
            let runtime_note = detect_local_script_runtimes_note();
            let runtime_seg = if runtime_note.is_empty() {
                String::new()
            } else {
                format!(" {runtime_note}")
            };
            instruction_parts.push(format!(
                "Môi trường cục bộ: OS: {os_label} ({}). Workspace: {}.{runtime_seg} {tool_scope_note}",
                std::env::consts::ARCH,
                workspace.display()
            ));
            if has_tools || full_exec_active {
                instruction_parts.push(
                    "Vùng cấm cứng (TUYỆT ĐỐI không đọc/sửa/gửi ra ngoài): ~/.ssh, ~/.gnupg, ~/.aws, ~/.kube, ~/.codex (trừ ~/.codex/skills), ~/.codex-hub/telegram.json, ~/Library/Keychains, .env*, *.pem, *.key, id_rsa*."
                        .to_string(),
                );
            }
            if let Some(persona) = cfg
                .persona_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                instruction_parts.push(persona.trim().to_string());
            }
            if let Some(agent) = agent_opt {
                if !agent.instructions.trim().is_empty() {
                    instruction_parts.push(format!(
                        "[CHUYÊN GIA ĐANG PHỤ TRÁCH: {} {} ({})]\n{}",
                        agent.text_glyph(),
                        agent.name,
                        agent.handle,
                        agent.instructions.trim()
                    ));
                }
            }
            if cfg.memory_enabled {
                let mem_store = agent_opt
                    .and_then(|a| {
                        MemoryFilesStore::for_agent(
                            &self.hub_home,
                            &a.id,
                            &a.name,
                            a.use_root_memory,
                        )
                        .ok()
                    })
                    .unwrap_or_else(|| self.memory());
                if let Some(mem_section) = mem_store.build_memory_section() {
                    instruction_parts.push(mem_section);
                }
            }
            // Danh mục skills của Assistant được `AssistantPromptCompiler` (hub-turn-engine) biên dịch thống nhất
            // từ `scan_unified_skills` — không bơm lặp `[KỸ NĂNG KHẢ DỤNG]` tại đây.
            if !instruction_parts.is_empty() {
                let has_instructions = obj
                    .get("instructions")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if !has_instructions {
                    obj.insert(
                        "instructions".to_string(),
                        Value::String(instruction_parts.join("\n\n")),
                    );
                }
            }

            let raw_tid = obj
                .get("metadata")
                .and_then(|m| m.get("thread_id"))
                .and_then(Value::as_str)
                .or_else(|| obj.get("prompt_cache_key").and_then(Value::as_str))
                .unwrap_or("default")
                .to_string();
            let scoped_tid = if raw_tid.starts_with("assistant:") {
                raw_tid
            } else {
                format!("assistant:{raw_tid}")
            };

            let meta = obj
                .entry("metadata".to_string())
                .or_insert_with(|| json!({}));
            if let Some(meta_obj) = meta.as_object_mut() {
                meta_obj.insert("thread_id".to_string(), Value::String(scoped_tid));
            }
        }
        raw
    }

    fn resolve_active_agent_for_turn<'a>(
        &self,
        scoped_thread_id: &str,
        prompt: &'a str,
        source_label: &str,
        opts: &AssistantChatOptions<'_>,
    ) -> (AgentProfile, &'a str, bool) {
        let agents_store = self.agents();
        if opts.delegation_depth == 0 && !opts.silent_user_prompt {
            if let Ok(Some((mentioned, stripped))) = agents_store.extract_leading_mention(prompt) {
                return (mentioned, stripped, true);
            }
        }
        if let Some(explicit) = opts
            .agent_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(Some(found)) = agents_store.find(explicit) {
                return (found, prompt, false);
            }
        }
        if let Some(st) = &self.store {
            if let Ok(Some(th)) = st.get_thread(scoped_thread_id) {
                if let Some(aid) = th.agent_id.as_deref() {
                    if let Ok(Some(found)) = agents_store.find(aid) {
                        return (found, prompt, false);
                    }
                }
                if let Some(pid) = th.project_id.as_deref() {
                    if let Ok(Some(proj)) = st.get_project(pid) {
                        if let Some(paid) = proj.default_agent_id.as_deref() {
                            if let Ok(Some(found)) = agents_store.find(paid) {
                                return (found, prompt, false);
                            }
                        }
                    }
                }
            }
        }
        let fallback = if source_label.eq_ignore_ascii_case("telegram") {
            agents_store.default_telegram_agent()
        } else {
            agents_store.default_desktop_agent()
        }
        .unwrap_or_else(|_| {
            default_specialist_agents()
                .into_iter()
                .next()
                .expect("seed")
        });
        (fallback, prompt, false)
    }

    /// Thực thi lượt chat văn bản với đầy đủ tùy chọn (`turn_id`, `reasoning_effort`, `extra_instructions`).
    pub async fn run_text_chat_with_options(
        &self,
        chat_key: &str,
        prompt: &str,
        opts: AssistantChatOptions<'_>,
    ) -> Result<AssistantChatResult, HubError> {
        let cfg = self.get_config()?;
        let source_label = opts
            .source
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("api");
        let scoped_thread_id = if chat_key.starts_with("assistant:") {
            chat_key.to_string()
        } else {
            format!("assistant:{chat_key}")
        };
        let (active_agent, effective_prompt_text, is_one_shot_mention) =
            self.resolve_active_agent_for_turn(&scoped_thread_id, prompt, source_label, &opts);
        let active_agent_memory = MemoryFilesStore::for_agent(
            &self.hub_home,
            &active_agent.id,
            &active_agent.name,
            active_agent.use_root_memory,
        )
        .unwrap_or_else(|_| self.memory());
        let all_agents = self.agents().list().unwrap_or_default();

        let model = opts
            .model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                active_agent
                    .default_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&cfg.default_model)
            .to_string();
        let effort_opt = opts
            .reasoning_effort
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                active_agent
                    .default_reasoning_effort
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                cfg.default_reasoning_effort
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string);
        let turn_id = opts
            .turn_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("asst_{}", Uuid::new_v4()));
        let mut cancel_rx = opts.cancel_rx.clone();
        let is_pre_cancelled = |rx: &Option<tokio::sync::watch::Receiver<bool>>| -> bool {
            rx.as_ref().is_some_and(|r| *r.borrow())
        };
        let cancel_err = || HubError::Internal("Turn đã bị hủy bởi người dùng.".to_string());
        if is_pre_cancelled(&cancel_rx) {
            return Err(cancel_err());
        }

        let extra_skill_block = opts
            .extra_instructions
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let ref_ctx_block = opts
            .referenced_context
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // User-first (đối chiếu ConversationScenarioBuilder): đặt yêu cầu thật lên đầu, ngữ cảnh @mention & skill kích hoạt theo sau.
        let mut turn_input = effective_prompt_text.to_string();
        if let Some(ref_ctx) = ref_ctx_block {
            turn_input.push_str("\n\n");
            turn_input.push_str(ref_ctx);
        }
        if let Some(extra) = extra_skill_block {
            turn_input.push_str("\n\n[Skill được người dùng kích hoạt trực tiếp cho lượt này]:\n");
            turn_input.push_str(extra);
        }

        let raw_base_catalog = if cfg.codex_mcp_enabled {
            if let Some(rx) = cancel_rx.as_mut() {
                if *rx.borrow() {
                    return Err(cancel_err());
                }
                let wait_cancel = async {
                    while rx.changed().await.is_ok() {
                        if *rx.borrow() {
                            return true;
                        }
                    }
                    false
                };
                tokio::select! {
                    cancelled = wait_cancel => {
                        if cancelled {
                            return Err(cancel_err());
                        }
                        self.get_or_discover_mcp_tools().await
                    }
                    cat = self.get_or_discover_mcp_tools() => cat,
                }
            } else {
                self.get_or_discover_mcp_tools().await
            }
        } else {
            McpToolCatalog::default()
        };
        let base_catalog = match active_agent.enabled_mcps.as_deref() {
            Some(allow) => raw_base_catalog.filter_by_allowlist(allow),
            None => raw_base_catalog,
        };
        let is_mcp_allowed = |srv_id: &str| -> bool {
            active_agent
                .enabled_mcps
                .as_ref()
                .is_none_or(|allow| allow.iter().any(|x| x.trim().eq_ignore_ascii_case(srv_id)))
        };
        let effective_allow_exec = match opts.allow_exec_override {
            Some(explicit) => explicit,
            None => cfg.security_full_access && active_agent.allow_exec,
        };
        let enable_learning = cfg.learning_tools_enabled && !opts.disable_learning_tools;
        let allow_memory_write = !opts.disable_memory_write && !opts.ephemeral_subturn;
        let resolved_project_workspace: Option<(Option<String>, PathBuf)> =
            if let Some(ws) = opts.workspace_override.clone() {
                if ws.is_dir() {
                    Some((None, ws))
                } else {
                    None
                }
            } else if let Some(store) = &self.store {
                store
                    .get_thread(&scoped_thread_id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id)
                    .and_then(|pid| {
                        store.get_project(&pid).ok().flatten().and_then(|p| {
                            let path = PathBuf::from(&p.root_path);
                            if path.is_dir() && !local_tools::is_path_denied(&path) {
                                Some((Some(p.name), path))
                            } else {
                                None
                            }
                        })
                    })
            } else {
                None
            };
        let is_project_workspace = resolved_project_workspace.is_some();
        let active_project_name = resolved_project_workspace
            .as_ref()
            .and_then(|(n, _)| n.clone());
        let active_project_root = resolved_project_workspace.as_ref().map(|(_, p)| p.clone());
        let workspace = resolved_project_workspace
            .map(|(_, p)| p)
            .unwrap_or_else(|| local_tools::resolve_assistant_workspace(&self.hub_home));

        let sys_cfg = system_tools::load_system_mcp_config(&self.hub_home);
        let mut active_builtins: Vec<Arc<dyn BuiltinToolProvider>> = Vec::new();
        if let Some(builtin) = opts.builtin_tools.clone() {
            active_builtins.push(builtin);
        }
        if !opts.disable_learning_tools {
            if sys_cfg.media_enabled && is_mcp_allowed(system_tools::SYSTEM_MCP_MEDIA_ID) {
                active_builtins.push(Arc::new(system_tools::HubMediaBuiltinTools::new(
                    &self.hub_home,
                    self.engine.clone(),
                    opts.progress_tx.clone(),
                )));
            }
            if sys_cfg.web_enabled && is_mcp_allowed(system_tools::SYSTEM_MCP_WEB_ID) {
                active_builtins.push(Arc::new(system_tools::HubWebBuiltinTools::new()));
            }
            if sys_cfg.self_enabled && is_mcp_allowed(system_tools::SYSTEM_MCP_SELF_ID) {
                let allow_agent_manage = allow_memory_write
                    && opts.delegation_depth == 0
                    && !opts.ephemeral_subturn
                    && !source_label.eq_ignore_ascii_case("cron");
                active_builtins.push(Arc::new(
                    self_tools::HubSelfBuiltinTools::new(
                        self.clone(),
                        active_project_root.clone(),
                        allow_memory_write,
                        effective_allow_exec,
                    )
                    .with_agent_manage(allow_agent_manage),
                ));
            }
        }
        let mut mcp_catalog = if active_builtins.is_empty() {
            base_catalog
        } else {
            base_catalog.with_builtin_providers(&active_builtins)
        };
        {
            let persisted = self
                .store
                .as_ref()
                .map(|s| s.load_unlocked_tools(&format!("assistant:{chat_key}")))
                .unwrap_or_default();
            let mut guard = self.unlocked_tools_by_thread.lock().await;
            let entry = guard.entry(chat_key.to_string()).or_default();
            for p in persisted {
                if !entry.iter().any(|existing| existing == &p) {
                    entry.push(p);
                }
            }
            if !entry.is_empty() {
                mcp_catalog.restore_unlocked_tools(entry);
            }
        }
        let has_deferred = !mcp_catalog.deferred_servers.is_empty();
        let mut learning_tool_schemas = if enable_learning {
            learning_tools::build_learning_tool_schemas(
                cfg.memory_enabled,
                allow_memory_write,
                cfg.skills_enabled,
                self.store.is_some(),
                !opts.ephemeral_subturn,
            )
        } else {
            Vec::new()
        };
        if enable_learning && active_agent.allow_delegate && opts.delegation_depth == 0 {
            if let Some(ask_schema) =
                learning_tools::build_ask_agent_tool_schema(&active_agent.id, &all_agents)
            {
                learning_tool_schemas.push(ask_schema);
            }
        }
        let enable_tools_mode = mcp_catalog.has_active_or_deferred()
            || effective_allow_exec
            || !learning_tool_schemas.is_empty();
        let media_dir = self.hub_home.join("assistant-inbox");

        let build_turn_tools_json = |catalog: &McpToolCatalog| -> Vec<Value> {
            if !enable_tools_mode {
                return Vec::new();
            }
            let mut list =
                local_tools::build_local_tool_schemas(effective_allow_exec, has_deferred);
            list.extend(learning_tool_schemas.iter().cloned());
            list.extend(catalog.tools_json.iter().cloned());
            list
        };
        let initial_tools_json = build_turn_tools_json(&mcp_catalog);

        let mut base_payload = json!({
            "model": model,
            "stream": false,
            "input": turn_input,
            "metadata": { "thread_id": chat_key }
        });
        if !initial_tools_json.is_empty() {
            if let Some(obj) = base_payload.as_object_mut() {
                obj.insert("tools".to_string(), Value::Array(initial_tools_json));
            }
        }
        let mut payload = self.prepare_payload_for_agent(base_payload, Some(&active_agent));
        if let Some(obj) = payload.as_object_mut() {
            let mut extra_sys_parts = Vec::new();
            if let Some(ch) = opts
                .channel_context
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                extra_sys_parts.push(ch.to_string());
            }
            if enable_learning && allow_memory_write {
                let async_hint = if effective_allow_exec {
                    "\n- Với lệnh dài > 20s (build/test/script nền), hãy dùng `async_exec` (trả `job_id` ngay và tự báo lại đúng luồng chat khi kết thúc) thay vì đặt `cronjob_manage` hẹn giờ."
                } else {
                    ""
                };
                let self_hint = if sys_cfg.self_enabled {
                    "\n- Khi người dùng hỏi về trạng thái/cấu hình Codex Hub hoặc nhờ tự chỉnh giao diện (Dark/Light/màu nhấn), kiểm tra/bật/tắt MCP, skills, profiles, hãy dùng `hub_help` / `hub_control`."
                } else {
                    ""
                };
                extra_sys_parts.push(format!(
                    "[VÒNG LẶP TỰ HỌC]\n- Khi người dùng dặn ghi nhớ hoặc nêu sở thích/thói quen dài hạn, hãy chủ động gọi `memory_manage` (action=\"add\"/\"patch\").\n- Khi cần nhớ lại cuộc trao đổi trước, hãy gọi `session_search` (0 tốn lượt nền).\n- Khi người dùng muốn đóng gói quy trình hoặc vừa hoàn thành quy trình lặp lại hữu ích, dùng `skill_manage` để tạo/cập nhật skill trong ~/.codex-hub/skills/.\n- Khi người dùng muốn nhắc việc hoặc chạy tác vụ định kỳ, dùng `cronjob_manage` (mặc định trả kết quả về đúng luồng hiện tại trên Desktop).\n- Để trực tiếp quan sát ảnh bitmap/screenshot cục bộ (PNG/JPEG/WebP/GIF), hãy gọi `view_image` (hoặc `assistant_send_photo` kèm `sendToModel: true`).\n- Tệp `~/.codex/config.toml` nằm trong vùng cấm cứng: quản lý MCP hiện có qua `hub_control`, còn để thêm MCP server mới hãy hướng dẫn người dùng vào `Settings → MCP Servers`.{async_hint}{self_hint}"
                ));
            }
            if mcp_catalog.has_active_or_deferred() {
                if let Some(mcp_block) = mcp_catalog
                    .build_instruction_block_for_mode(effective_allow_exec, enable_tools_mode)
                {
                    extra_sys_parts.push(mcp_block);
                }
            }
            if !extra_sys_parts.is_empty() {
                let tail = extra_sys_parts.join("\n\n");
                let merged = match obj.get("instructions").and_then(Value::as_str) {
                    Some(prev) if !prev.trim().is_empty() => format!("{prev}\n\n{tail}"),
                    _ => tail,
                };
                obj.insert("instructions".to_string(), Value::String(merged));
            }
        }

        let mut normalized = CodexPayloadNormalizer::normalize(&payload)?;
        if normalized.environment_context.is_none() {
            let shell_name = if cfg!(windows) { "powershell" } else { "zsh" };
            let perm_label = if effective_allow_exec {
                "Mình đang mở toàn quyền (Full access) nên bạn có thể dùng `exec_command`, `read_file` và MCP thoải mái trong phạm vi an toàn."
            } else {
                "Chế độ an toàn: đọc tệp qua `read_file` và gọi công cụ trong danh sách (chưa bật `exec_command`)."
            };
            let mut env_lines = vec![
                format!("- Thư mục làm việc (cwd): {}", workspace.display()),
                format!("- Shell: {shell_name}"),
                format!("- Thời gian: {}", format_vn_datetime_now()),
                format!("- Quyền chạy lệnh: {perm_label}"),
            ];
            if is_project_workspace {
                if let Some(name) = active_project_name.as_deref() {
                    env_lines.push(format!("- Project: {name}"));
                }
                if let Some((branch, status_summary)) = collect_git_context_summary(&workspace) {
                    env_lines.push(format!("- Git branch: {branch}"));
                    env_lines.push(format!("- Git status: {status_summary}"));
                }
                env_lines.push(
                    "- Khi trích dẫn tệp mã nguồn trong phản hồi, hãy dùng link Markdown dạng `[tên_tệp](đường_dẫn_tương_đối#L10-L20)` để người dùng bấm mở thẳng ở Side Pane bên phải."
                        .to_string(),
                );
            }
            normalized.environment_context = Some(env_lines.join("\n"));
        }
        if normalized.permission_context.is_none() && enable_tools_mode {
            normalized.permission_context = Some(NormalizedPermissionContext {
                sandbox_mode: if effective_allow_exec {
                    NormalizedSandboxMode::DangerFullAccess
                } else {
                    NormalizedSandboxMode::ReadOnly
                },
                approval_mechanism: NormalizedApprovalMechanism::Never,
                protected_read_only_subpaths: Vec::new(),
                has_request_permissions_tool: false,
            });
        }
        normalized.deferred_namespaces = mcp_catalog.deferred_namespaces();
        if !opts.images.is_empty() {
            normalized.images = opts
                .images
                .into_iter()
                .take(hub_core::DEFAULT_MAX_INPUT_IMAGES)
                .collect();
        }
        let is_text_only = !enable_tools_mode;
        let thread_title = opts
            .thread_title_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if opts.silent_user_prompt { "" } else { prompt });
        if is_pre_cancelled(&cancel_rx) {
            return Err(cancel_err());
        }
        if !opts.ephemeral_subturn {
            let thread_agent_to_record = if is_one_shot_mention {
                // Nếu luồng chưa tồn tại thì gắn chuyên gia được @mention; nếu đã có luồng thì giữ nguyên chuyên gia gốc của luồng.
                self.store
                    .as_ref()
                    .and_then(|st| st.get_thread(&scoped_thread_id).ok().flatten())
                    .and_then(|th| th.agent_id)
                    .unwrap_or_else(|| active_agent.id.clone())
            } else {
                active_agent.id.clone()
            };
            self.record_thread_with_source_and_agent(
                &scoped_thread_id,
                thread_title,
                source_label,
                &model,
                effort_opt.as_deref(),
                Some(&thread_agent_to_record),
            );
            if !is_one_shot_mention && opts.agent_id_override.is_some() {
                if let Some(st) = &self.store {
                    let _ = st.set_thread_agent(&scoped_thread_id, Some(&active_agent.id));
                }
            }
        }
        let loaded_checkpoint = if !opts.ephemeral_subturn && is_resume_prompt(prompt) {
            self.store
                .as_ref()
                .and_then(|s| s.list_messages(&scoped_thread_id, None, 10).ok())
                .and_then(|msgs| extract_latest_interrupted_checkpoint(&msgs))
        } else {
            None
        };
        let has_session_search_tool = normalized.tools.iter().any(|t| {
            t.identity()
                .name
                .eq_ignore_ascii_case(learning_tools::TOOL_SESSION_SEARCH)
        });
        let history_recent_limit = if has_session_search_tool { 40 } else { 200 };
        let prior_history = if opts.ephemeral_subturn {
            Vec::new()
        } else {
            self.load_thread_prior_history_with_limit(&scoped_thread_id, history_recent_limit)
        };
        if !prior_history.is_empty() && normalized.prior_history.is_empty() {
            normalized.prior_history = prior_history;
        }
        if has_session_search_tool && !opts.ephemeral_subturn {
            normalized.handoff_context_summary =
                self.build_thread_handoff_graph_summary(&scoped_thread_id);
        }
        let continuation_goal_opt = opts
            .continuation_goal
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let original_goal = continuation_goal_opt
            .map(|g| clip_chars(g, ORIGINAL_GOAL_MAX_CHARS))
            .or_else(|| {
                loaded_checkpoint
                    .as_ref()
                    .and_then(|cp| cp.original_goal.clone())
            })
            .unwrap_or_else(|| clip_chars(prompt, ORIGINAL_GOAL_MAX_CHARS));
        let resume_git_ground_truth = if loaded_checkpoint.is_some() && is_project_workspace {
            collect_git_ground_truth_for_resume(&workspace)
        } else {
            None
        };
        let resume_last_tool_output = loaded_checkpoint
            .as_ref()
            .and_then(|cp| cp.last_tool_output.clone());
        let is_complex_task = is_complex_task_prompt(&original_goal);
        let turn_started_wall_ms = unix_now_ms();
        let mut step_phase_started_ms = turn_started_wall_ms;
        let mut active_steps: Vec<StepChecklistItem> = opts
            .continuation_steps
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| loaded_checkpoint.as_ref().map(|cp| cp.steps.clone()))
            .unwrap_or_default();
        for item in &mut active_steps {
            if item.status == StepChecklistStatus::InProgress {
                item.started_at_ms = Some(turn_started_wall_ms);
            } else {
                item.started_at_ms = None;
            }
        }
        if is_pre_cancelled(&cancel_rx) {
            return Err(cancel_err());
        }
        let user_message_record = if opts.silent_user_prompt || opts.ephemeral_subturn {
            None
        } else {
            self.store.as_ref().and_then(|s| {
                s.append_message(NewAssistantMessage {
                    thread_id: &scoped_thread_id,
                    role: "user",
                    source: source_label,
                    content: prompt,
                    tool_summary: None,
                    attachments: &opts.user_attachments,
                    model: Some(&model),
                    reasoning_effort: effort_opt.as_deref(),
                    worked_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    generation_ms: None,
                })
                .ok()
            })
        };
        let initial_focus = opts
            .initial_focus
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let user_message_id = user_message_record.as_ref().map(|r| r.id);
        let mut turn_guard = if opts.ephemeral_subturn {
            ActiveTurnGuard::noop(self.active_turns.clone(), self.realtime_tx.clone())
        } else {
            ActiveTurnGuard::start(
                self.active_turns.clone(),
                self.realtime_tx.clone(),
                ActiveAssistantTurnSnapshot {
                    thread_id: scoped_thread_id.clone(),
                    turn_id: turn_id.clone(),
                    source: source_label.to_string(),
                    model: model.clone(),
                    started_at_ms: unix_now_ms(),
                    phase: None,
                    focus: initial_focus,
                    steps: active_steps.clone(),
                    tools: Vec::new(),
                    running_tool: None,
                    attachments: Vec::new(),
                },
                user_message_record,
            )
        };
        if !active_steps.is_empty() {
            if let Some(tx) = &opts.progress_tx {
                let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                    steps: active_steps.clone(),
                });
            }
        }
        let started = Instant::now();
        let is_async_job_turn = source_label.eq_ignore_ascii_case("async_job");
        let is_automated_cron = source_label.eq_ignore_ascii_case("cron")
            || (opts.silent_user_prompt && !allow_memory_write && !is_async_job_turn);
        let max_mcp_steps = if is_text_only {
            1usize
        } else if opts.ephemeral_subturn {
            12usize
        } else if is_automated_cron {
            MAX_CRON_ASSISTANT_TOOL_STEPS
        } else {
            MAX_INTERACTIVE_SAFETY_STEPS
        };
        let mut current_normalized = normalized;
        let mut last_extraction = "mcp_loop".to_string();
        let mut final_content: Option<String> = None;
        let mut total_input_tokens: u64 = 0;
        let mut total_output_tokens: u64 = 0;
        let mut total_generation_ms: u64 = 0;
        let mut tool_call_counts: HashMap<String, usize> = HashMap::new();
        let mut spawned_async_job_steps: Vec<(String, usize)> = Vec::new();
        let mut tool_events: Vec<ToolExecutionRecord> = Vec::new();
        let mut focus_trail: Vec<String> = Vec::new();
        let mut last_tool_output_raw: Option<String> = None;
        let mut consecutive_failed_batches: u8 = 0;
        let mut stagnant_edit_fail_cycles: u8 = 0;
        let mut last_edit_targets: BTreeSet<String> = BTreeSet::new();
        let mut last_done_step_count: usize = active_steps
            .iter()
            .filter(|s| s.status == StepChecklistStatus::Done)
            .count();
        let mut has_unverified_code_edits = false;
        let mut ever_edited_code = false;
        let mut did_verification_nudge = false;
        let mut hit_step_cap = false;
        let mut collected_assistant_atts: Vec<ChatAttachment> = Vec::new();
        let git_snap_before = if is_project_workspace {
            capture_workspace_git_snapshot(&workspace)
        } else {
            None
        };

        for step in 0..max_mcp_steps {
            let should_attach_anchor = !is_text_only
                && (step >= 1
                    || !active_steps.is_empty()
                    || (is_complex_task && step >= 1 && active_steps.is_empty())
                    || consecutive_failed_batches >= 3
                    || stagnant_edit_fail_cycles >= STAGNATION_WARN_CYCLES
                    || (step == 0 && loaded_checkpoint.is_some())
                    || (step == 0 && continuation_goal_opt.is_some()));
            current_normalized.task_anchor = if should_attach_anchor {
                Some(build_dynamic_task_anchor(TaskAnchorInput {
                    original_goal: &original_goal,
                    active_steps: &active_steps,
                    is_complex_without_checklist: is_complex_task && active_steps.is_empty(),
                    consecutive_failed_batches,
                    stagnant_edit_fail_cycles,
                    last_edit_targets: &last_edit_targets,
                    resume_git_ground_truth: if step <= 1 {
                        resume_git_ground_truth.as_deref()
                    } else {
                        None
                    },
                    resume_last_tool_output: if step <= 1 {
                        resume_last_tool_output.as_deref()
                    } else {
                        None
                    },
                }))
            } else {
                None
            };
            // Giữ nguyên `turn_id` xuyên suốt vòng lặp để Telegram /stop, nút ⏹ Dừng và live progress hoạt động liền mạch.
            let out = if is_pre_cancelled(&cancel_rx) {
                Err(cancel_err())
            } else {
                let cancel_watcher = cancel_rx.clone().map(|mut rx| {
                    let engine_c = self.engine.clone();
                    let turn_id_c = turn_id.clone();
                    tokio::spawn(async move {
                        if *rx.borrow() {
                            let _ = engine_c.cancel_turn(&turn_id_c);
                            return;
                        }
                        while rx.changed().await.is_ok() {
                            if *rx.borrow() {
                                let _ = engine_c.cancel_turn(&turn_id_c);
                                break;
                            }
                        }
                    })
                });
                let res = self
                    .engine
                    .execute_turn_with_options(
                        TurnExecutionRequest {
                            turn_id: turn_id.clone(),
                            normalized: current_normalized.clone(),
                            explicit_profile_id: None,
                            reasoning_effort: effort_opt.clone(),
                            retain_surface: true,
                            raw_passthrough: false,
                            client_type: TurnClientType::Assistant,
                            project_root: active_project_root.clone(),
                        },
                        TurnExecutionOptions {
                            force_ephemeral: opts.ephemeral_subturn,
                            prefer_idle_profile: opts.ephemeral_subturn,
                            allowed_skills: active_agent.enabled_skills.clone(),
                        },
                        None,
                    )
                    .await;
                if let Some(handle) = cancel_watcher {
                    handle.abort();
                }
                res
            };
            if step == 0 {
                self.append_audit(
                    source_label,
                    "chat_turn",
                    &format!(
                        "model={model}, thread={scoped_thread_id}, mcp_tools={}, deferred_servers={}",
                        mcp_catalog.tools_json.len(),
                        mcp_catalog.deferred_servers.len(),
                    ),
                    out.is_ok(),
                );
            }
            let out = match out {
                Ok(v) => v,
                Err(err) => {
                    let err_lower = err.to_string().to_lowercase();
                    let is_cancel = err_lower.contains("cancel")
                        || err_lower.contains("đã hủy")
                        || err_lower.contains("bị hủy")
                        || err_lower.contains("đã dừng");
                    let has_partial = !tool_events.is_empty()
                        || !active_steps.is_empty()
                        || !collected_assistant_atts.is_empty();
                    // Lưu lại thông báo dừng chủ động (hoặc tiến độ tool/steps dở dang) vào SQLite
                    // để UI luôn hiển thị rõ "Bạn đã dừng câu trả lời." kể cả sau khi tải lại thread.
                    let mut saved_partial_msg: Option<AssistantMessageRecord> = None;
                    if !opts.ephemeral_subturn && (is_cancel || has_partial) {
                        let partial_changed_files = if !tool_events.is_empty() {
                            git_snap_before.as_ref().and_then(|before| {
                                capture_workspace_git_snapshot(&workspace)
                                    .map(|after| diff_workspace_git_snapshots(before, &after))
                            })
                        } else {
                            None
                        };
                        let mut checkpoint_steps =
                            if active_steps.is_empty() && !focus_trail.is_empty() {
                                build_fallback_steps_from_focus_trail(&focus_trail)
                            } else {
                                active_steps.clone()
                            };
                        finalize_step_timings(
                            &mut checkpoint_steps,
                            step_phase_started_ms,
                            unix_now_ms(),
                            false,
                        );
                        let summary_json = if has_partial || !checkpoint_steps.is_empty() {
                            build_tool_summary_json(
                                &checkpoint_steps,
                                &tool_events,
                                partial_changed_files.as_deref(),
                                Some(CheckpointMeta {
                                    interrupted: true,
                                    original_goal: Some(&original_goal),
                                    last_tool_output: last_tool_output_raw.as_deref(),
                                }),
                            )
                        } else {
                            None
                        };
                        let partial_text = if is_cancel && !has_partial {
                            "Bạn đã dừng câu trả lời.".to_string()
                        } else if is_cancel {
                            format!(
                                "Đã dừng giữa chừng (đã chạy {} lệnh/công cụ). Nhắn \"check tiếp\" hoặc \"tiếp tục\" để AI làm tiếp từ tiến độ này.",
                                tool_events.len()
                            )
                        } else {
                            format!(
                                "Lượt chạy bị gián đoạn (đã chạy {} lệnh/công cụ): {err}",
                                tool_events.len()
                            )
                        };
                        let used_effort = effort_opt.unwrap_or_else(|| "default".to_string());
                        if let Some(s) = self.store.as_ref() {
                            let saved_msg = s
                                .append_message(NewAssistantMessage {
                                    thread_id: &scoped_thread_id,
                                    role: "assistant",
                                    source: source_label,
                                    content: &partial_text,
                                    tool_summary: summary_json.as_deref(),
                                    attachments: &collected_assistant_atts,
                                    model: Some(&model),
                                    reasoning_effort: Some(&used_effort),
                                    worked_ms: Some(started.elapsed().as_millis() as u64),
                                    input_tokens: (total_input_tokens > 0)
                                        .then_some(total_input_tokens),
                                    output_tokens: (total_output_tokens > 0)
                                        .then_some(total_output_tokens),
                                    generation_ms: (total_generation_ms > 0)
                                        .then_some(total_generation_ms),
                                })
                                .ok();
                            let raw_edges = extract_context_edges_from_tool_events(
                                &tool_events,
                                partial_changed_files.as_deref(),
                            );
                            if !raw_edges.is_empty() {
                                let edge_refs: Vec<store::ContextEdgeInput<'_>> = raw_edges
                                    .iter()
                                    .map(|(et, tk, dt)| store::ContextEdgeInput {
                                        edge_type: et.as_str(),
                                        target_key: tk.as_str(),
                                        detail: dt.as_deref(),
                                    })
                                    .collect();
                                let _ = s.record_context_edges(
                                    &scoped_thread_id,
                                    saved_msg.as_ref().map(|r| r.id),
                                    &edge_refs,
                                );
                            }
                            saved_partial_msg = saved_msg;
                        }
                    }
                    turn_guard.finish_err(err.to_string(), is_cancel, saved_partial_msg);
                    return Err(err);
                }
            };

            match out {
                TurnOutcome::FinalAnswer {
                    content,
                    extraction_source,
                    usage,
                    breakdown,
                    ..
                } => {
                    total_input_tokens =
                        total_input_tokens.saturating_add(usage.input_tokens as u64);
                    total_output_tokens =
                        total_output_tokens.saturating_add(usage.output_tokens as u64);
                    total_generation_ms =
                        total_generation_ms.saturating_add(breakdown.effective_generation_ms());
                    let has_waiting_async =
                        self.async_jobs.has_running_jobs_for_origin_turn(&turn_id);
                    if !is_text_only
                        && !did_verification_nudge
                        && !has_waiting_async
                        && step + 1 < max_mcp_steps
                    {
                        let unfinished_steps: Vec<&StepChecklistItem> = active_steps
                            .iter()
                            .filter(|s| {
                                matches!(
                                    s.status,
                                    StepChecklistStatus::InProgress | StepChecklistStatus::Pending
                                )
                            })
                            .collect();
                        let has_pending = unfinished_steps
                            .iter()
                            .any(|s| s.status == StepChecklistStatus::Pending);
                        let unfinished_count = unfinished_steps.len();
                        let has_actionable_unfinished = ever_edited_code
                            || unfinished_steps
                                .iter()
                                .any(|s| step_requires_tool_action(&s.title));
                        if has_unverified_code_edits
                            || (has_pending && unfinished_count >= 2 && has_actionable_unfinished)
                        {
                            did_verification_nudge = true;
                            let reason = if has_unverified_code_edits {
                                "bạn đã chỉnh sửa mã nguồn nhưng chưa chạy lệnh kiểm chứng (build/test/typecheck) thành công"
                            } else {
                                "checklist vẫn còn từ 2 bước đang chờ chưa hoàn tất"
                            };
                            current_normalized.trailing_tool_results.clear();
                            current_normalized.latest_user_instruction = Some(format!(
                                "Khoan đã hoàn tất nhé — {reason}. Bạn giúp mình kiểm tra/chạy lệnh build hoặc test để xác nhận thực tế (hoặc hoàn tất các mục còn lại trong `[[STEP]]`) rồi mới chốt câu trả lời cuối cùng nha. Nhớ bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]`."
                            ));
                            continue;
                        }
                    }
                    if !active_steps.is_empty() {
                        finalize_step_timings(
                            &mut active_steps,
                            step_phase_started_ms,
                            unix_now_ms(),
                            !has_waiting_async,
                        );
                        if let Some(tx) = &opts.progress_tx {
                            let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                                steps: active_steps.clone(),
                            });
                        }
                    }
                    final_content = Some(content);
                    last_extraction = extraction_source;
                    break;
                }
                TurnOutcome::ToolCalls {
                    commentary,
                    step_note,
                    calls,
                    extraction_source,
                    usage,
                    breakdown,
                    ..
                } => {
                    total_input_tokens =
                        total_input_tokens.saturating_add(usage.input_tokens as u64);
                    total_output_tokens =
                        total_output_tokens.saturating_add(usage.output_tokens as u64);
                    total_generation_ms =
                        total_generation_ms.saturating_add(breakdown.effective_generation_ms());
                    last_extraction = extraction_source;
                    let mut emitted_focus = false;
                    let prev_steps = active_steps.clone();
                    let (steps_changed, focus_opt) = apply_step_note_with_commentary_fallback(
                        &mut active_steps,
                        step_note.as_deref(),
                        commentary.as_deref(),
                    );
                    if steps_changed {
                        let step_now_ms = unix_now_ms();
                        let running_now = self.async_jobs.running_job_ids_for_origin_turn(&turn_id);
                        clamp_steps_with_running_async_jobs(
                            &mut active_steps,
                            &spawned_async_job_steps,
                            &running_now,
                            step_now_ms,
                        );
                        reconcile_step_timings(
                            &prev_steps,
                            &mut active_steps,
                            &mut step_phase_started_ms,
                            step_now_ms,
                        );
                        if prev_steps.is_empty() && !active_steps.is_empty() {
                            for ev in &mut tool_events {
                                if ev.checklist_step_index.is_none() {
                                    ev.checklist_step_index = Some(0);
                                }
                            }
                        }
                        turn_guard.update_steps(active_steps.clone());
                    }
                    if let Some(text) = focus_opt {
                        emitted_focus = true;
                        if focus_trail.len() < 20
                            && !focus_trail.iter().any(|existing| existing == &text)
                        {
                            focus_trail.push(text.clone());
                        }
                        turn_guard.update_focus(&text);
                        if let Some(tx) = &opts.progress_tx {
                            let _ = tx.send(AssistantTurnEvent::FocusUpdated { text });
                        }
                    }
                    if steps_changed {
                        if let Some(tx) = &opts.progress_tx {
                            let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                                steps: active_steps.clone(),
                            });
                        }
                    }
                    if !emitted_focus {
                        if let Some(first_call) = calls.first() {
                            let bare_first = first_call
                                .name
                                .trim()
                                .strip_prefix("functions.")
                                .unwrap_or(first_call.name.trim());
                            let fallback_focus =
                                describe_tool_focus(bare_first, &first_call.arguments);
                            turn_guard.update_focus(&fallback_focus);
                            if let Some(tx) = &opts.progress_tx {
                                let _ = tx.send(AssistantTurnEvent::FocusUpdated {
                                    text: fallback_focus,
                                });
                            }
                        }
                    }
                    if !is_text_only && step + 1 < max_mcp_steps {
                        let mut results = Vec::new();
                        let mut pending_step_images: Vec<hub_core::NormalizedImageAttachment> =
                            Vec::new();
                        let mut did_unlock = false;
                        let mut batch_any_ok = false;
                        let mut batch_any_fail = false;
                        for (idx, call) in calls.iter().enumerate() {
                            let call_id = call
                                .id
                                .clone()
                                .unwrap_or_else(|| format!("mcp_{step}_{idx}"));
                            let bare_name = call
                                .name
                                .trim()
                                .strip_prefix("functions.")
                                .unwrap_or(call.name.trim());
                            let target = extract_tool_target(bare_name, &call.arguments);
                            let active_step_idx = current_checklist_step_index(&active_steps);
                            let tool_t0 = Instant::now();
                            turn_guard.tool_start(
                                step + 1,
                                bare_name,
                                target.clone(),
                                active_step_idx,
                            );
                            if let Some(tx) = &opts.progress_tx {
                                let _ = tx.send(AssistantTurnEvent::ToolStart {
                                    step: step + 1,
                                    tool_name: bare_name.to_string(),
                                    target: target.clone(),
                                    checklist_step_index: active_step_idx,
                                });
                            }
                            let sig = format!(
                                "{}::{}",
                                bare_name.to_ascii_lowercase(),
                                serde_json::to_string(&call.arguments).unwrap_or_default()
                            );
                            let seen_count = tool_call_counts.entry(sig).or_insert(0);
                            *seen_count += 1;
                            let (ok, output) = if is_async_exec_status_call(
                                bare_name,
                                &call.arguments,
                            ) && *seen_count >= 2
                            {
                                (
                                    true,
                                    "Tác vụ nền vẫn đang chạy bình thường ở hậu trường (không phải lỗi). Đã bỏ qua lệnh kiểm tra `status` lặp trong cùng lượt — hãy giữ bước hiện tại ở `[>]` và kết thúc câu trả lời tạm thời ngay để hệ thống tự đánh thức khi job hoàn tất.".to_string(),
                                )
                            } else if *seen_count > 2 {
                                (
                                    false,
                                    format!(
                                        "Error: Bạn vừa gọi lặp `{bare_name}` với cùng tham số quá 2 lần trong lượt này. Hãy đổi cách tiếp cận hoặc kết thúc câu trả lời cho người dùng."
                                    ),
                                )
                            } else if bare_name.eq_ignore_ascii_case("tool_search") {
                                let query = call
                                    .arguments
                                    .get("query")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let limit = call
                                    .arguments
                                    .get("limit")
                                    .and_then(Value::as_u64)
                                    .map(|n| n as usize)
                                    .unwrap_or(mcp_runtime::TOOL_SEARCH_MAX_UNLOCK);
                                let (msg, newly_unlocked) =
                                    mcp_catalog.unlock_tools_by_search(query, limit);
                                if !newly_unlocked.is_empty() {
                                    did_unlock = true;
                                    let snapshot = {
                                        let mut guard = self.unlocked_tools_by_thread.lock().await;
                                        let entry = guard.entry(chat_key.to_string()).or_default();
                                        for name in newly_unlocked {
                                            if !entry.iter().any(|existing| existing == &name) {
                                                entry.push(name);
                                            }
                                        }
                                        entry.clone()
                                    };
                                    if let Some(st) = &self.store {
                                        st.save_unlocked_tools(&scoped_thread_id, &snapshot);
                                    }
                                }
                                (true, msg)
                            } else if bare_name.eq_ignore_ascii_case("memory_manage") {
                                if let Some(st) = &self.store {
                                    match learning_tools::execute_memory_manage_with_thread(
                                        &active_agent_memory,
                                        st,
                                        &call.arguments,
                                        allow_memory_write,
                                        Some(&scoped_thread_id),
                                    ) {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                } else {
                                    (false, "Error: assistant.db chưa sẵn sàng.".to_string())
                                }
                            } else if bare_name.eq_ignore_ascii_case(learning_tools::TOOL_ASK_AGENT)
                            {
                                if opts.delegation_depth > 0 || !active_agent.allow_delegate {
                                    (
                                        false,
                                        "Error: Không cho phép gọi `ask_agent` lồng nhau hoặc chuyên gia hiện tại chưa bật quyền ủy quyền.".to_string(),
                                    )
                                } else {
                                    let target_raw = call
                                        .arguments
                                        .get("agent")
                                        .or_else(|| call.arguments.get("agent_id"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .trim();
                                    let task_raw = call
                                        .arguments
                                        .get("task")
                                        .or_else(|| call.arguments.get("prompt"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .trim();
                                    if target_raw.is_empty() || task_raw.is_empty() {
                                        (
                                            false,
                                            "Error: Cần truyền đầy đủ `agent` và `task` cho `ask_agent`.".to_string(),
                                        )
                                    } else {
                                        match self.agents().find(target_raw) {
                                            Ok(Some(peer)) if peer.id != active_agent.id => {
                                                let background = call
                                                    .arguments
                                                    .get("background")
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false);
                                                let notify_each = call
                                                    .arguments
                                                    .get("notify_each")
                                                    .or_else(|| call.arguments.get("notifyEach"))
                                                    .and_then(Value::as_bool)
                                                    .unwrap_or(false);
                                                let sub_key = Self::delegate_sub_key(
                                                    &scoped_thread_id,
                                                    &peer.id,
                                                );
                                                let sub_prompt = format!(
                                                    "[Yêu cầu phối hợp nội bộ từ {} {}]:\n{task_raw}\n\nHãy xử lý theo đúng chuyên môn và bộ nhớ riêng của bạn, trả về kết quả súc tích, chính xác để mình tổng hợp cho người dùng.",
                                                    active_agent.text_glyph(), active_agent.name
                                                );
                                                if background {
                                                    let ctx = AsyncJobContext {
                                                        thread_id: scoped_thread_id.clone(),
                                                        workspace: workspace.clone(),
                                                        allow_exec: effective_allow_exec,
                                                        model: Some(model.clone()),
                                                        reasoning_effort: effort_opt.clone(),
                                                        origin_turn_id: turn_id.clone(),
                                                        original_goal: original_goal.clone(),
                                                        active_steps: active_steps.clone(),
                                                        default_delivery_chat_id: opts
                                                            .default_delivery_chat_id,
                                                        default_delivery_topic_id: opts
                                                            .default_delivery_topic_id,
                                                    };
                                                    let timeout_secs = call
                                                        .arguments
                                                        .get("timeout_secs")
                                                        .or_else(|| {
                                                            call.arguments.get("timeoutSecs")
                                                        })
                                                        .and_then(Value::as_u64)
                                                        .unwrap_or(600);
                                                    match self
                                                        .async_jobs
                                                        .start_agent_delegation_job(
                                                            self.clone(),
                                                            ctx,
                                                            AgentDelegationJobSpec {
                                                                peer_id: peer.id.clone(),
                                                                peer_name: peer.name.clone(),
                                                                peer_handle: peer.handle.clone(),
                                                                peer_glyph: peer.text_glyph(),
                                                                sub_key,
                                                                sub_prompt,
                                                                task_preview: task_raw.to_string(),
                                                                delegation_depth: opts
                                                                    .delegation_depth
                                                                    .saturating_add(1),
                                                                timeout_secs,
                                                                notify_each,
                                                            },
                                                        ) {
                                                        Ok(job) => (
                                                            true,
                                                            format!(
                                                                "Đã giao việc chạy nền cho {} {} (job_id: `{}`). Luồng chat chính không bị chặn — hãy phản hồi ngắn gọn xác nhận đã giao việc với người dùng ngay; khi chuyên gia hoàn tất, hệ thống sẽ tự đánh thức luồng này kèm báo cáo chi tiết (hỗ trợ gom fan-in nếu giao nhiều chuyên gia cùng lúc).",
                                                                peer.text_glyph(),
                                                                peer.name,
                                                                job.id
                                                            ),
                                                        ),
                                                        Err(err) => (
                                                            false,
                                                            format!("Error: {err}"),
                                                        ),
                                                    }
                                                } else {
                                                    let sub_turn_id = format!(
                                                        "{turn_id}_sub_{}_{}",
                                                        peer.id, step
                                                    );
                                                    let sub_res =
                                                        Box::pin(self.run_text_chat_with_options(
                                                            &sub_key,
                                                            &sub_prompt,
                                                            AssistantChatOptions {
                                                                turn_id: Some(sub_turn_id),
                                                                agent_id_override: Some(&peer.id),
                                                                delegation_depth: opts
                                                                    .delegation_depth
                                                                    .saturating_add(1),
                                                                ephemeral_subturn: true,
                                                                silent_user_prompt: true,
                                                                source: Some("delegate"),
                                                                workspace_override: Some(
                                                                    workspace.clone(),
                                                                ),
                                                                cancel_rx: cancel_rx.clone(),
                                                                ..AssistantChatOptions::default()
                                                            },
                                                        ))
                                                        .await;
                                                    match sub_res {
                                                        Ok(ans) => (
                                                            true,
                                                            format!(
                                                                "[Báo cáo từ {} {} ({})]:\n{}",
                                                                peer.text_glyph(),
                                                                peer.name,
                                                                ans.model,
                                                                ans.content.trim()
                                                            ),
                                                        ),
                                                        Err(e) => (
                                                            false,
                                                            format!(
                                                                "Error từ {} {}: {e}",
                                                                peer.text_glyph(),
                                                                peer.name
                                                            ),
                                                        ),
                                                    }
                                                }
                                            }
                                            Ok(Some(_)) => (
                                                false,
                                                "Error: Không tự ủy quyền `ask_agent` cho chính mình.".to_string(),
                                            ),
                                            Ok(None) => (
                                                false,
                                                format!(
                                                    "Error: Không tìm thấy chuyên gia `{target_raw}`."
                                                ),
                                            ),
                                            Err(e) => (false, format!("Error: {e}")),
                                        }
                                    }
                                }
                            } else if bare_name.eq_ignore_ascii_case("session_search") {
                                if let Some(st) = &self.store {
                                    match learning_tools::execute_session_search(
                                        st,
                                        &call.arguments,
                                    ) {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                } else {
                                    (false, "Error: assistant.db chưa sẵn sàng.".to_string())
                                }
                            } else if bare_name.eq_ignore_ascii_case("skill_manage") {
                                if !allow_memory_write {
                                    (
                                        false,
                                        "Error: Phiên tự động không được sửa/tạo skill."
                                            .to_string(),
                                    )
                                } else {
                                    match learning_tools::execute_skill_manage(
                                        &self.skills(),
                                        &call.arguments,
                                    ) {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                }
                            } else if bare_name.eq_ignore_ascii_case("cronjob_manage") {
                                if !allow_memory_write {
                                    (
                                        false,
                                        "Error: Phiên tự động không được tự sửa lịch chạy."
                                            .to_string(),
                                    )
                                } else {
                                    let sink = self.get_delivery_sink();
                                    match learning_tools::execute_cronjob_manage(
                                        self,
                                        sink.as_ref(),
                                        &call.arguments,
                                        opts.default_delivery_chat_id,
                                        opts.default_delivery_topic_id,
                                        Some(&scoped_thread_id),
                                        effective_allow_exec,
                                    )
                                    .await
                                    {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                }
                            } else if bare_name.eq_ignore_ascii_case("async_exec") {
                                if effective_allow_exec {
                                    let ctx = AsyncJobContext {
                                        thread_id: scoped_thread_id.clone(),
                                        workspace: workspace.clone(),
                                        allow_exec: effective_allow_exec,
                                        model: Some(model.clone()),
                                        reasoning_effort: effort_opt.clone(),
                                        origin_turn_id: turn_id.clone(),
                                        original_goal: original_goal.clone(),
                                        active_steps: active_steps.clone(),
                                        default_delivery_chat_id: opts.default_delivery_chat_id,
                                        default_delivery_topic_id: opts.default_delivery_topic_id,
                                    };
                                    match self
                                        .async_jobs
                                        .execute_tool(self.clone(), ctx, &call.arguments)
                                        .await
                                    {
                                        Ok(out) => {
                                            if let (Some(jid), Some(s_idx)) = (
                                                extract_started_async_job_id(&out),
                                                active_step_idx,
                                            ) {
                                                spawned_async_job_steps.push((jid, s_idx));
                                            }
                                            (true, out)
                                        }
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                } else {
                                    (
                                        false,
                                        "Error: Chế độ hiện tại chưa bật Full access nên không thể chạy `async_exec`.".to_string(),
                                    )
                                }
                            } else if bare_name.eq_ignore_ascii_case("read_file") {
                                match local_tools::execute_read_file(&call.arguments, &workspace) {
                                    Ok(out) => (true, out),
                                    Err(err) => (false, format!("Error: {err}")),
                                }
                            } else if bare_name.eq_ignore_ascii_case(local_tools::TOOL_VIEW_IMAGE) {
                                match local_tools::execute_view_image(
                                    &call.arguments,
                                    &workspace,
                                    Some(&media_dir),
                                ) {
                                    Ok((out, img)) => {
                                        if pending_step_images.len()
                                            < hub_core::DEFAULT_MAX_INPUT_IMAGES
                                        {
                                            pending_step_images.push(img);
                                        }
                                        (true, out)
                                    }
                                    Err(err) => (false, format!("Error: {err}")),
                                }
                            } else if bare_name.eq_ignore_ascii_case("apply_patch") {
                                if effective_allow_exec {
                                    match local_tools::execute_apply_patch(
                                        &call.arguments,
                                        &workspace,
                                    ) {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, err),
                                    }
                                } else {
                                    (
                                        false,
                                        "Error: Chế độ hiện tại chưa bật Full access (hoặc cron job tắt allow_exec) nên không thể chạy `apply_patch`.".to_string(),
                                    )
                                }
                            } else if bare_name.eq_ignore_ascii_case("exec_command") {
                                if effective_allow_exec {
                                    match local_tools::execute_exec_command(
                                        &call.arguments,
                                        &workspace,
                                    )
                                    .await
                                    {
                                        Ok(out) => {
                                            let ok = !parse_exec_command_failed(&out);
                                            (ok, out)
                                        }
                                        Err(err) => (false, format!("Error: {err}")),
                                    }
                                } else {
                                    (
                                        false,
                                        "Error: Chế độ hiện tại chưa bật Full access (hoặc cron job tắt allow_exec) nên không thể chạy `exec_command`.".to_string(),
                                    )
                                }
                            } else {
                                let mut builtin_res: Option<Result<String, String>> = None;
                                for builtin in &active_builtins {
                                    if let Some(res) =
                                        builtin.execute(&call.name, call.arguments.clone()).await
                                    {
                                        builtin_res = Some(res);
                                        break;
                                    }
                                }
                                match builtin_res {
                                    Some(Ok(out)) => {
                                        // Thu nhận attachment nếu tool Desktop trả về relativePath.
                                        if let Ok(v) = serde_json::from_str::<Value>(&out) {
                                            if v.get("attachedTo").and_then(Value::as_str)
                                                == Some("desktop_chat")
                                            {
                                                if let (Some(rp), Some(fnm), Some(knd)) = (
                                                    v.get("relativePath").and_then(Value::as_str),
                                                    v.get("fileName").and_then(Value::as_str),
                                                    v.get("kind").and_then(Value::as_str),
                                                ) {
                                                    let att = ChatAttachment {
                                                        relative_path: rp.to_string(),
                                                        file_name: fnm.to_string(),
                                                        kind: knd.to_string(),
                                                        mime_type:
                                                            media_inbox::guess_mime_from_path(
                                                                Path::new(fnm),
                                                            )
                                                            .to_string(),
                                                        caption: v
                                                            .get("caption")
                                                            .and_then(Value::as_str)
                                                            .map(str::to_string),
                                                        size_bytes: v
                                                            .get("sizeBytes")
                                                            .and_then(Value::as_u64)
                                                            .unwrap_or(0),
                                                    };
                                                    turn_guard.add_attachment(att.clone());
                                                    collected_assistant_atts.push(att);
                                                    if knd == "image"
                                                        && v.get("sendToModel")
                                                            .and_then(Value::as_bool)
                                                            == Some(true)
                                                        && pending_step_images.len()
                                                            < hub_core::DEFAULT_MAX_INPUT_IMAGES
                                                    {
                                                        if let Ok(img) =
                                                            local_tools::load_image_file_for_vision(
                                                                &media_dir.join(rp),
                                                            )
                                                        {
                                                            pending_step_images.push(img);
                                                        }
                                                    }
                                                }
                                            }
                                            if bare_name.eq_ignore_ascii_case(TOOL_HUB_CONTROL)
                                                && v.get("mcpCatalogChanged")
                                                    .and_then(Value::as_bool)
                                                    == Some(true)
                                            {
                                                let refreshed_base = if cfg.codex_mcp_enabled {
                                                    self.get_or_discover_mcp_tools().await
                                                } else {
                                                    McpToolCatalog::default()
                                                };
                                                mcp_catalog = if active_builtins.is_empty() {
                                                    refreshed_base
                                                } else {
                                                    refreshed_base
                                                        .with_builtin_providers(&active_builtins)
                                                };
                                                let unlocked = {
                                                    let guard =
                                                        self.unlocked_tools_by_thread.lock().await;
                                                    guard.get(chat_key).cloned().unwrap_or_default()
                                                };
                                                if !unlocked.is_empty() {
                                                    mcp_catalog.restore_unlocked_tools(&unlocked);
                                                }
                                                did_unlock = true;
                                            }
                                        }
                                        (true, out)
                                    }
                                    Some(Err(err)) => (false, format!("Error: {err}")),
                                    None => match execute_mcp_tool_with_media_dir(
                                        &mcp_catalog,
                                        &call.name,
                                        call.arguments.clone(),
                                        effective_allow_exec,
                                        Some(&media_dir),
                                    )
                                    .await
                                    {
                                        Ok(out) => (true, out),
                                        Err(err) => (false, format!("Error: {err}")),
                                    },
                                }
                            };
                            let short_summary: String = output
                                .lines()
                                .next()
                                .unwrap_or("")
                                .chars()
                                .take(140)
                                .collect();
                            let tool_duration_ms = tool_t0.elapsed().as_millis() as u64;
                            let record = ToolExecutionRecord {
                                step: step + 1,
                                tool_name: bare_name.to_string(),
                                ok,
                                summary: short_summary.clone(),
                                target: target.clone(),
                                checklist_step_index: active_step_idx,
                                duration_ms: Some(tool_duration_ms),
                            };
                            tool_events.push(record.clone());
                            turn_guard.tool_done(record);
                            if let Some(tx) = &opts.progress_tx {
                                let _ = tx.send(AssistantTurnEvent::ToolDone {
                                    step: step + 1,
                                    tool_name: bare_name.to_string(),
                                    ok,
                                    summary: short_summary,
                                    target,
                                    checklist_step_index: active_step_idx,
                                    duration_ms: Some(tool_duration_ms),
                                });
                            }
                            self.append_audit(
                                source_label,
                                "mcp_tool_call",
                                &format!("tool={}, thread={scoped_thread_id}", call.name),
                                ok,
                            );
                            if ok {
                                batch_any_ok = true;
                                if is_code_edit_tool(bare_name) {
                                    has_unverified_code_edits = true;
                                    ever_edited_code = true;
                                } else if is_verification_command(bare_name, &call.arguments) {
                                    has_unverified_code_edits = false;
                                }
                            } else {
                                batch_any_fail = true;
                            }
                            if !output.trim().is_empty() {
                                last_tool_output_raw =
                                    Some(clip_chars(&output, LAST_TOOL_OUTPUT_MAX_CHARS));
                            }
                            let res_kind = if bare_name.eq_ignore_ascii_case("apply_patch") {
                                ToolResultKind::Custom
                            } else {
                                ToolResultKind::Function
                            };
                            results.push(NormalizedToolResult {
                                call_id,
                                tool_name: Some(call.name.clone()),
                                call_summary: Some(format!("Tool {}", bare_name)),
                                kind: res_kind,
                                output,
                            });
                        }
                        if step == 0 && !prompt.trim().is_empty() {
                            current_normalized.prior_history.push(NormalizedTurn {
                                id: user_message_id.map(|id| id.to_string()),
                                role: NormalizedTurnRole::User,
                                content: clip_chars(prompt, ORIGINAL_GOAL_MAX_CHARS),
                                tool_name: None,
                                call_id: None,
                                is_user_text: true,
                            });
                        }
                        let batch_start_idx = tool_events.len().saturating_sub(results.len());
                        let batch_records = &tool_events[batch_start_idx..];
                        current_normalized.prior_history.push(NormalizedTurn {
                            id: None,
                            role: NormalizedTurnRole::Assistant,
                            content: format_tool_batch_summary_for_history(batch_records),
                            tool_name: None,
                            call_id: None,
                            is_user_text: false,
                        });
                        for r in results.iter().take(4) {
                            current_normalized.prior_history.push(NormalizedTurn {
                                id: None,
                                role: NormalizedTurnRole::Tool,
                                content: clip_chars(&r.output, 500),
                                tool_name: r.tool_name.clone(),
                                call_id: Some(r.call_id.clone()),
                                is_user_text: false,
                            });
                        }
                        if current_normalized.prior_history.len() > 60 {
                            let drop_n = current_normalized.prior_history.len().saturating_sub(50);
                            current_normalized.prior_history.drain(1..=drop_n);
                        }

                        if batch_any_ok {
                            consecutive_failed_batches = 0;
                        } else if batch_any_fail {
                            consecutive_failed_batches =
                                consecutive_failed_batches.saturating_add(1);
                        }

                        let done_step_count = active_steps
                            .iter()
                            .filter(|s| s.status == StepChecklistStatus::Done)
                            .count();
                        let made_checklist_progress = done_step_count > last_done_step_count;
                        last_done_step_count = done_step_count;
                        let mut batch_edit_targets: BTreeSet<String> = BTreeSet::new();
                        let mut batch_read_or_search_ok = false;
                        let mut batch_verify_ok = false;
                        for (ev, call) in batch_records.iter().zip(calls.iter()) {
                            let lower = ev.tool_name.to_ascii_lowercase();
                            if is_code_edit_tool(&lower) {
                                if let Some(t) = ev
                                    .target
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    batch_edit_targets.insert(t.to_string());
                                }
                            } else if ev.ok
                                && matches!(
                                    lower.as_str(),
                                    "read_file" | "session_search" | "view_image"
                                )
                            {
                                batch_read_or_search_ok = true;
                            } else if ev.ok && is_verification_command(&lower, &call.arguments) {
                                batch_verify_ok = true;
                            }
                        }
                        if made_checklist_progress || batch_verify_ok {
                            stagnant_edit_fail_cycles = 0;
                            last_edit_targets.clear();
                        } else if !batch_edit_targets.is_empty() {
                            if !last_edit_targets.is_empty()
                                && batch_edit_targets.is_subset(&last_edit_targets)
                                && !batch_read_or_search_ok
                            {
                                stagnant_edit_fail_cycles =
                                    stagnant_edit_fail_cycles.saturating_add(1);
                            } else {
                                stagnant_edit_fail_cycles = 0;
                            }
                            last_edit_targets = batch_edit_targets;
                        } else if batch_any_fail && !batch_read_or_search_ok {
                            stagnant_edit_fail_cycles = stagnant_edit_fail_cycles.saturating_add(1);
                        }

                        if consecutive_failed_batches >= MAX_CONSECUTIVE_FAILED_BATCHES
                            || stagnant_edit_fail_cycles >= MAX_STAGNANT_EDIT_FAIL_CYCLES
                        {
                            hit_step_cap = true;
                            let reason = if consecutive_failed_batches
                                >= MAX_CONSECUTIVE_FAILED_BATCHES
                            {
                                format!(
                                    "phát hiện {consecutive_failed_batches} lô gọi công cụ liên tiếp thất bại"
                                )
                            } else {
                                let tgt_desc = if last_edit_targets.is_empty() {
                                    "cùng một bước xử lý".to_string()
                                } else {
                                    last_edit_targets
                                        .iter()
                                        .take(3)
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                };
                                format!(
                                    "phát hiện vòng lặp dậm chân tại chỗ ({stagnant_edit_fail_cycles} chu kỳ trên {tgt_desc})"
                                )
                            };
                            let err_preview = last_tool_output_raw
                                .as_deref()
                                .map(|s| format!("\n\nLỗi gần nhất:\n{}", clip_chars(s, 360)))
                                .unwrap_or_default();
                            final_content = Some(format!(
                                "Cầu dao chống lặp đã tự tạm dừng an toàn sau {} bước ({reason}).{err_preview}\n\nBạn kiểm tra giúp hoặc bấm \"Tiếp tục làm tiếp\" để AI đổi hướng từ checkpoint này nhé.",
                                step + 1
                            ));
                            break;
                        }

                        if !is_text_only && (step + 1) % DOM_COMPACTION_STEP_INTERVAL == 0 {
                            // Cuốn chiếu DOM để giữ nhẹ RAM tab web khi tác vụ chạy dài.
                            self.engine.clear_remote_conversation_id(&scoped_thread_id);
                        }

                        if did_unlock {
                            let refreshed_tools = build_turn_tools_json(&mcp_catalog);
                            let temp_payload = json!({ "tools": refreshed_tools });
                            if let Ok(temp_norm) = CodexPayloadNormalizer::normalize(&temp_payload)
                            {
                                current_normalized.tools = temp_norm.tools;
                            }
                            current_normalized.deferred_namespaces =
                                mcp_catalog.deferred_namespaces();
                        }
                        current_normalized.latest_user_instruction = None;
                        current_normalized.trailing_tool_results = results;
                        current_normalized.images = pending_step_images;
                        continue;
                    }

                    let os_label = local_os_label();
                    let prompt_excerpt: String = prompt.trim().chars().take(600).collect();
                    let retry_outcome = if is_text_only {
                        let retry_prompt = format!(
                            "Lưu ý: Phiên chat này chỉ hỗ trợ trả lời văn bản trực tiếp (không có công cụ thực thi lệnh cục bộ trên máy, OS: {os_label}). Bạn vui lòng trả lời lại yêu cầu bên dưới bằng tiếng Việt tự nhiên, không xuất thẻ lệnh nhé. Nếu việc đó cần thao tác trực tiếp trên máy (như chụp màn hình, chạy lệnh, đọc file), cứ nói rõ mình chưa chạy hộ được và gợi ý cách tự làm ngắn gọn trên {os_label}.\n\n[Yêu cầu gốc]: {prompt_excerpt}"
                        );
                        let retry_payload = self.prepare_payload(json!({
                            "model": model,
                            "stream": false,
                            "input": retry_prompt,
                            "metadata": { "thread_id": chat_key }
                        }));
                        if let Ok(retry_normalized) =
                            CodexPayloadNormalizer::normalize(&retry_payload)
                        {
                            self.engine
                                .execute_turn(
                                    TurnExecutionRequest {
                                        turn_id: turn_id.clone(),
                                        normalized: retry_normalized,
                                        explicit_profile_id: None,
                                        reasoning_effort: effort_opt.clone(),
                                        retain_surface: true,
                                        raw_passthrough: false,
                                        client_type: TurnClientType::Assistant,
                                        project_root: active_project_root.clone(),
                                    },
                                    None,
                                )
                                .await
                                .ok()
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    if let Some(TurnOutcome::FinalAnswer {
                        content,
                        extraction_source: retry_source,
                        usage: retry_usage,
                        breakdown: retry_breakdown,
                        ..
                    }) = retry_outcome
                    {
                        total_input_tokens =
                            total_input_tokens.saturating_add(retry_usage.input_tokens as u64);
                        total_output_tokens =
                            total_output_tokens.saturating_add(retry_usage.output_tokens as u64);
                        total_generation_ms = total_generation_ms
                            .saturating_add(retry_breakdown.effective_generation_ms());
                        final_content = Some(content);
                        last_extraction = retry_source;
                    } else if let Some(c) = commentary.filter(|s| !s.trim().is_empty()) {
                        final_content = Some(c);
                    } else if !is_text_only {
                        hit_step_cap = true;
                        final_content = Some(format!(
                            "Đã chạm giới hạn {} vòng gọi MCP cho lượt này. Bạn hãy bấm \"Tiếp tục làm tiếp\" để AI làm nốt từ checkpoint này nhé.",
                            max_mcp_steps
                        ));
                    } else {
                        final_content = Some(format!(
                            "Phiên trò chuyện này chỉ hỗ trợ trả lời văn bản nên mình chưa thể thực thi trực tiếp {} yêu cầu lệnh cục bộ trên {os_label} được. Bạn có thể tự chạy thao tác đó trên máy hoặc tạo cuộc trò chuyện mới (gõ /new trên Telegram) nếu thread cũ đang vướng ngữ cảnh lệnh nhé.",
                            calls.len()
                        ));
                    }
                    break;
                }
            }
        }
        let content = final_content.unwrap_or_else(|| {
            "Không nhận được phản hồi cuối cùng từ trợ lý trong lượt này.".to_string()
        });
        let extraction_source = last_extraction;
        let worked_ms = started.elapsed().as_millis() as u64;
        let used_effort = effort_opt.unwrap_or_else(|| "default".to_string());
        let session_changed_files = if !tool_events.is_empty() {
            git_snap_before.as_ref().and_then(|before| {
                capture_workspace_git_snapshot(&workspace)
                    .map(|after| diff_workspace_git_snapshots(before, &after))
            })
        } else {
            None
        };
        let mut final_steps = if hit_step_cap && active_steps.is_empty() && !focus_trail.is_empty()
        {
            build_fallback_steps_from_focus_trail(&focus_trail)
        } else {
            active_steps.clone()
        };
        let pending_async_ids = self.async_jobs.running_job_ids_for_origin_turn(&turn_id);
        let mark_all_steps_done = !hit_step_cap && pending_async_ids.is_empty();
        let final_now_ms = unix_now_ms();
        clamp_steps_with_running_async_jobs(
            &mut final_steps,
            &spawned_async_job_steps,
            &pending_async_ids,
            final_now_ms,
        );
        finalize_step_timings(
            &mut final_steps,
            step_phase_started_ms,
            final_now_ms,
            mark_all_steps_done,
        );
        let async_meta = AsyncLinkMeta {
            turn_id: (!pending_async_ids.is_empty() || opts.origin_turn_id.is_some())
                .then_some(turn_id.as_str()),
            waiting_async_jobs: &pending_async_ids,
            origin_turn_id: opts.origin_turn_id,
            origin_message_id: opts.origin_message_id,
            async_job_ids: &opts.async_job_ids,
        };
        let tool_summary_json = build_tool_summary_json_with_async_meta(
            &final_steps,
            &tool_events,
            session_changed_files.as_deref(),
            hit_step_cap.then_some(CheckpointMeta {
                interrupted: true,
                original_goal: Some(&original_goal),
                last_tool_output: last_tool_output_raw.as_deref(),
            }),
            (!async_meta.is_empty()).then_some(async_meta),
        );
        let assistant_message_record = if opts.ephemeral_subturn {
            None
        } else {
            self.store.as_ref().and_then(|s| {
                let rec = s
                    .append_message(NewAssistantMessage {
                        thread_id: &scoped_thread_id,
                        role: "assistant",
                        source: source_label,
                        content: &content,
                        tool_summary: tool_summary_json.as_deref(),
                        attachments: &collected_assistant_atts,
                        model: Some(&model),
                        reasoning_effort: Some(&used_effort),
                        worked_ms: Some(worked_ms),
                        input_tokens: (total_input_tokens > 0).then_some(total_input_tokens),
                        output_tokens: (total_output_tokens > 0).then_some(total_output_tokens),
                        generation_ms: (total_generation_ms > 0).then_some(total_generation_ms),
                    })
                    .ok()?;
                let raw_edges = extract_context_edges_from_tool_events(
                    &tool_events,
                    session_changed_files.as_deref(),
                );
                if !raw_edges.is_empty() {
                    let edge_refs: Vec<store::ContextEdgeInput<'_>> = raw_edges
                        .iter()
                        .map(|(et, tk, dt)| store::ContextEdgeInput {
                            edge_type: et.as_str(),
                            target_key: tk.as_str(),
                            detail: dt.as_deref(),
                        })
                        .collect();
                    let _ = s.record_context_edges(&scoped_thread_id, Some(rec.id), &edge_refs);
                }
                Some(rec)
            })
        };
        let assistant_message_id = assistant_message_record.as_ref().map(|r| r.id);
        if !pending_async_ids.is_empty() || self.async_jobs.has_jobs_for_origin_turn(&turn_id) {
            self.async_jobs.update_origin_turn_continuation(
                &turn_id,
                &original_goal,
                &final_steps,
                assistant_message_id,
            );
        }
        turn_guard.finish_ok(assistant_message_record);

        Ok(AssistantChatResult {
            turn_id,
            agent_id: active_agent.id,
            content,
            model,
            reasoning_effort: used_effort,
            worked_ms,
            input_tokens: total_input_tokens,
            output_tokens: total_output_tokens,
            generation_ms: total_generation_ms,
            extraction_source,
            user_message_id,
            assistant_message_id,
            tool_events,
            steps: active_steps,
        })
    }

    /// Thực thi một lượt chat văn bản ngắn (dùng trực tiếp bởi `hub-telegram`).
    pub async fn run_text_chat(
        &self,
        chat_key: &str,
        prompt: &str,
        model_override: Option<&str>,
    ) -> Result<String, HubError> {
        let res = self
            .run_text_chat_with_options(
                chat_key,
                prompt,
                AssistantChatOptions {
                    model_override,
                    ..AssistantChatOptions::default()
                },
            )
            .await?;
        Ok(res.content)
    }

    /// Dựng lát cắt ngữ cảnh gọn (Smart Context Slice) chỉ đọc từ `assistant.db` cho Side Question.
    fn build_side_question_context_slice(
        &self,
        thread_id: Option<&str>,
        anchor_message_id: Option<i64>,
        selected_text: &str,
    ) -> Option<String> {
        let store = self.store.as_ref()?;
        let raw_tid = thread_id.map(str::trim).filter(|s| !s.is_empty())?;
        let scoped_tid = if raw_tid.starts_with("assistant:") {
            raw_tid.to_string()
        } else {
            format!("assistant:{raw_tid}")
        };
        let thread_title = store
            .get_thread(&scoped_tid)
            .ok()
            .flatten()
            .map(|t| t.title.trim().to_string())
            .filter(|s| !s.is_empty());
        let msgs = store.list_messages(&scoped_tid, None, 60).ok()?;
        if msgs.is_empty() {
            return None;
        }
        let needle = selected_text.trim();
        let anchor_idx = anchor_message_id
            .and_then(|mid| msgs.iter().position(|m| m.id == mid))
            .or_else(|| {
                (!needle.is_empty())
                    .then(|| msgs.iter().rposition(|m| m.content.contains(needle)))?
            });
        let idx = anchor_idx?;

        let mut sections = Vec::new();
        if let Some(title) = thread_title {
            sections.push(format!("- Chủ đề luồng chính: {title}"));
        }
        let prev_start = idx.saturating_sub(2);
        if prev_start < idx {
            let mut prev_lines = Vec::new();
            for m in &msgs[prev_start..idx] {
                let txt = m.content.trim();
                if txt.is_empty() {
                    continue;
                }
                let who = if m.role == "user" {
                    "Mình"
                } else {
                    "Bạn (luồng chính)"
                };
                prev_lines.push(format!(
                    "**{who}:** {}",
                    clip_chars(txt, SIDE_Q_MAX_PREV_MSG_CHARS)
                ));
            }
            if !prev_lines.is_empty() {
                sections.push(prev_lines.join("\n"));
            }
        }
        let anchor_msg = &msgs[idx];
        let anchor_who = if anchor_msg.role == "user" {
            "Mình"
        } else {
            "Bạn (luồng chính)"
        };
        let anchor_excerpt = slice_context_around_selection(
            &anchor_msg.content,
            needle,
            SIDE_Q_MAX_ANCHOR_MSG_CHARS,
        );
        sections.push(format!("**{anchor_who}:** {anchor_excerpt}"));
        Some(sections.join("\n\n"))
    }

    /// Thực thi câu hỏi bên lề (`Side Question`): text-only, ép ephemeral web chat và ưu tiên profile rảnh.
    /// Không ghi vào bảng `threads` hay `messages` của luồng chính.
    pub async fn run_side_question(
        &self,
        params: SideQuestionParams<'_>,
    ) -> Result<SideQuestionResult, HubError> {
        let question = params.question.trim();
        if question.is_empty() {
            return Err(HubError::InvalidRequest(
                "Nội dung câu hỏi bên lề không được trống.".to_string(),
            ));
        }
        let cfg = self.get_config()?;
        let model = params
            .model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.default_model)
            .to_string();
        let effort_opt = params
            .reasoning_effort
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
            .map(str::to_string);
        let turn_id = params
            .turn_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("side_{}", Uuid::new_v4().simple()));

        let selected_clipped = clip_chars(params.selected_text, SIDE_Q_MAX_SELECTED_CHARS);
        let context_slice = self.build_side_question_context_slice(
            params.thread_id,
            params.anchor_message_id,
            &selected_clipped,
        );

        let mut context_block = String::new();
        if !selected_clipped.is_empty() {
            context_block.push_str("[Đoạn mình đang bôi đen cần hỏi riêng]\n> ");
            context_block.push_str(&selected_clipped.replace('\n', "\n> "));
        }
        if let Some(ctx) = context_slice {
            if !context_block.is_empty() {
                context_block.push_str("\n\n");
            }
            context_block.push_str("[Ngữ cảnh tin nhắn gốc trong cuộc trò chuyện chính]\n");
            context_block.push_str(&ctx);
        }

        let side_note = "Đây là câu hỏi phụ bên lề để mình làm rõ nhanh ý trên mà không làm loãng luồng việc chính — bạn giải thích trực diện, cô đọng, đi thẳng vào trọng tâm giúp mình nhé.";

        let clean_history: Vec<&SideQuestionTurn> = params
            .history
            .iter()
            .filter(|h| !h.content.trim().is_empty())
            .collect();
        let start_idx = clean_history.len().saturating_sub(SIDE_Q_MAX_HISTORY_TURNS);
        let recent_history = &clean_history[start_idx..];

        let (prompt_for_turn, prior_turns) = if recent_history.is_empty() {
            let mut full_prompt = question.to_string();
            if !context_block.is_empty() {
                full_prompt.push_str("\n\n");
                full_prompt.push_str(&context_block);
            }
            full_prompt.push_str("\n\n");
            full_prompt.push_str(side_note);
            (full_prompt, Vec::new())
        } else {
            let mut prior = Vec::with_capacity(recent_history.len());
            let mut attached_ctx = false;
            for (i, h) in recent_history.iter().enumerate() {
                let role = if h.role.eq_ignore_ascii_case("user") {
                    NormalizedTurnRole::User
                } else {
                    NormalizedTurnRole::Assistant
                };
                let is_user_text = role == NormalizedTurnRole::User;
                let mut content = h.content.trim().to_string();
                if !attached_ctx && is_user_text && !context_block.is_empty() {
                    content.push_str("\n\n");
                    content.push_str(&context_block);
                    attached_ctx = true;
                }
                prior.push(NormalizedTurn {
                    id: Some(format!("side_hist_{i}")),
                    role,
                    content,
                    tool_name: None,
                    call_id: None,
                    is_user_text,
                });
            }
            let mut full_prompt = question.to_string();
            if !attached_ctx && !context_block.is_empty() {
                full_prompt.push_str("\n\n");
                full_prompt.push_str(&context_block);
            }
            full_prompt.push_str("\n\n");
            full_prompt.push_str(side_note);
            (full_prompt, prior)
        };

        let payload = self.prepare_payload(json!({
            "model": model,
            "stream": false,
            "input": prompt_for_turn,
        }));
        let mut normalized = CodexPayloadNormalizer::normalize(&payload)?;
        // Khóa cứng Side Question ở chế độ text-only và không gắn thread_id để tránh đụng conversation chính.
        normalized.thread_id = None;
        normalized.tools.clear();
        normalized.prior_history = prior_turns;

        let started = Instant::now();
        let outcome = self
            .engine
            .execute_ephemeral_turn(
                TurnExecutionRequest {
                    turn_id: turn_id.clone(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: effort_opt.clone(),
                    retain_surface: false,
                    raw_passthrough: false,
                    client_type: TurnClientType::Assistant,
                    project_root: None,
                },
                None,
            )
            .await;

        self.append_audit(
            "desktop",
            "side_question",
            &format!(
                "model={model}, anchor_thread={}, history_len={}",
                params.thread_id.unwrap_or("none"),
                recent_history.len()
            ),
            outcome.is_ok(),
        );

        let used_effort = effort_opt.unwrap_or_else(|| "default".to_string());
        match outcome? {
            TurnOutcome::FinalAnswer {
                content,
                model: actual_model,
                usage,
                breakdown,
                ..
            } => Ok(SideQuestionResult {
                turn_id,
                content,
                model: actual_model,
                reasoning_effort: used_effort,
                worked_ms: started.elapsed().as_millis() as u64,
                input_tokens: (usage.input_tokens > 0).then_some(usage.input_tokens as u64),
                output_tokens: (usage.output_tokens > 0).then_some(usage.output_tokens as u64),
                generation_ms: (breakdown.generation_ms > 0).then_some(breakdown.generation_ms),
            }),
            TurnOutcome::ToolCalls { commentary, .. } => Ok(SideQuestionResult {
                turn_id,
                content: commentary.unwrap_or_else(|| {
                    "Câu hỏi bên lề đang chạy ở chế độ chỉ trả lời văn bản (không gọi công cụ)."
                        .to_string()
                }),
                model,
                reasoning_effort: used_effort,
                worked_ms: started.elapsed().as_millis() as u64,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            }),
        }
    }

    pub async fn generate_image(
        &self,
        provider: ProviderId,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError> {
        self.engine.generate_image(provider, input).await
    }
}

fn format_vn_datetime_now() -> String {
    let total_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + VN_UTC_OFFSET_SECS;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hh = secs_of_day / 3_600;
    let mm = (secs_of_day % 3_600) / 60;
    let ss = secs_of_day % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} (Asia/Ho_Chi_Minh)")
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, SurfaceAcquireRequest,
        WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};

    struct MockHost;
    #[async_trait::async_trait]
    impl BrowserSurfaceHost for MockHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _: &str, _: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _: ProviderId,
            _: &str,
            _: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    struct MockProvider;
    #[async_trait::async_trait]
    impl WebTextTurnProvider for MockProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _: &AcquiredSurfaceDescriptor,
            _: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            Ok(WebTextTurnOutput {
                raw_response: "[[RESP]]Xin chào từ Assistant in-process![[/RESP]]".into(),
                conversation_id: Some("asst-conv-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 2,
                timing: Default::default(),
            })
        }
    }

    #[tokio::test]
    async fn saves_config_isolates_namespace_and_runs_text_chat() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(MockProvider));

        let svc = AssistantService::new(&tmp, engine);
        let cfg = AssistantConfig {
            enabled: true,
            default_model: "gemini/auto".into(),
            default_reasoning_effort: Some("high".into()),
            persona_prompt: Some("Bạn là trợ lý ngắn gọn.".into()),
            max_history_turns: 12,
            codex_mcp_enabled: false,
            memory_enabled: true,
            skills_enabled: true,
            security_full_access: false,
            learning_tools_enabled: true,
        };
        svc.save_config(&cfg).expect("save cfg");
        assert_eq!(svc.get_config().expect("load cfg"), cfg);
        svc.skills()
            .sync_bundled_skills(false)
            .expect("sync skills");

        let prepared =
            svc.prepare_payload(json!({ "input": "hi", "metadata": { "thread_id": "t1" } }));
        assert_eq!(prepared["model"], "gemini/auto");
        assert_eq!(prepared["reasoning"]["effort"], "high");
        assert_eq!(prepared["metadata"]["thread_id"], "assistant:t1");

        // Kiểm tra ghi & xóa thread.
        svc.record_thread("t-del-1", "Thread 1", "gemini/auto");
        svc.record_thread("t-del-2", "Thread 2", "gemini/auto");
        assert_eq!(svc.list_threads().len(), 2);
        assert!(svc.delete_thread("t-del-1").expect("delete existing"));
        assert!(!svc.delete_thread("t-del-1").expect("delete missing"));
        let remain = svc.list_threads();
        assert_eq!(remain.len(), 1);
        assert_eq!(remain[0].thread_id, "t-del-2");
        let instructions = prepared["instructions"].as_str().expect("instructions str");
        assert!(instructions.contains("Môi trường cục bộ: OS:"));
        assert!(instructions.contains("Bạn là trợ lý ngắn gọn."));
        assert!(!instructions.contains("[KỸ NĂNG KHẢ DỤNG"));

        let reply = svc
            .run_text_chat("chat42", "chào bạn", None)
            .await
            .expect("reply");
        assert!(reply.contains("Assistant in-process"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn prepare_payload_respects_tools_presence_and_caps_skills() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-cap-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let svc = AssistantService::new(&tmp, engine);

        let hub_skills = tmp.join("skills");
        for i in 0..30 {
            let d = hub_skills.join(format!("skill-{i:02}"));
            fs::create_dir_all(&d).expect("mkdir");
            fs::write(
                d.join("SKILL.md"),
                format!("---\nname: skill-{i:02}\ndescription: Mô tả {i}\n---\nBody"),
            )
            .expect("write skill");
        }
        let extra_skills = tmp.join("extra-skills");
        let ext_d = extra_skills.join("codex-only-skill");
        fs::create_dir_all(&ext_d).expect("mkdir ext");
        fs::write(
            ext_d.join("SKILL.md"),
            "---\nname: codex-only-skill\ndescription: Skill riêng Codex\n---\nBody",
        )
        .expect("write ext skill");
        svc.skills()
            .add_dir(&extra_skills.display().to_string())
            .expect("add extra dir");

        let no_tools = svc.prepare_payload(json!({ "input": "hi" }));
        let no_tools_instr = no_tools["instructions"].as_str().expect("instr");
        assert!(no_tools_instr.contains("chỉ trả lời văn bản trực tiếp"));
        assert!(!no_tools_instr.contains("[KỸ NĂNG KHẢ DỤNG"));
        assert!(svc
            .skills()
            .enabled_assistant_catalog_entries()
            .iter()
            .any(|s| s.name == "codex-only-skill"));

        let with_tools = svc.prepare_payload(json!({
            "input": "hi",
            "tools": [{ "type": "function", "name": "mcp__demo__ping", "parameters": {} }]
        }));
        let with_tools_instr = with_tools["instructions"].as_str().expect("instr");
        assert!(!with_tools_instr.contains("chỉ trả lời văn bản trực tiếp"));
        assert!(with_tools_instr.contains("chỉ được gọi đúng các công cụ đã khai báo"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn runs_two_step_mcp_loop_preserves_turn_id_context_and_retries_text_only() {
        use hub_core::NormalizedTool;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let list_calls = Arc::new(AtomicUsize::new(0));
        let list_calls_srv = Arc::clone(&list_calls);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    continue;
                };
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let method = val.get("method").and_then(Value::as_str).unwrap_or("");
                let (status, resp_body) = match method {
                    "initialize" => (
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"loop-mock"}}}"#.to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/list" => {
                        list_calls_srv.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"Echo tool","inputSchema":{"type":"object","properties":{"msg":{"type":"string"}}}}]}}"#.to_string(),
                        )
                    }
                    "tools/call" => {
                        let msg = val
                            .pointer("/params/arguments/msg")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        (
                            "200 OK",
                            format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":"TOOL_RESULT:{msg}"}}]}}}}"#),
                        )
                    }
                    _ => ("200 OK", "{}".to_string()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });

        struct CaptureProvider {
            prompts: Arc<Mutex<Vec<String>>>,
            step: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for CaptureProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                if let Ok(mut p) = self.prompts.lock() {
                    p.push(input.prompt);
                }
                let n = self.step.fetch_add(1, Ordering::SeqCst);
                let raw = match n {
                    0 => {
                        r#"[[RESP]][[CALL]]{"name":"mcp__demo__echo","arguments":{"msg":"hello"}}[[/CALL]][[/RESP]]"#
                    }
                    1 => "[[RESP]]Đã nhận kết quả TOOL_RESULT:hello![[/RESP]]",
                    2 => {
                        r#"[[RESP]][[CALL]]{"name":"exec_command","arguments":{"cmd":"ls"}}[[/CALL]][[/RESP]]"#
                    }
                    _ => "[[RESP]]Mình chỉ chat văn bản thôi nhé.[[/RESP]]",
                };
                Ok(WebTextTurnOutput {
                    raw_response: raw.to_string(),
                    conversation_id: Some("conv-loop".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-loop-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(CaptureProvider {
            prompts: Arc::clone(&prompts),
            step: AtomicUsize::new(0),
        }));

        let svc = AssistantService::new(&tmp, engine);
        svc.save_config(&AssistantConfig {
            enabled: true,
            default_model: "gemini/auto".into(),
            default_reasoning_effort: None,
            persona_prompt: Some("Bạn là trợ lý test.".into()),
            max_history_turns: 10,
            codex_mcp_enabled: true,
            memory_enabled: true,
            skills_enabled: false,
            security_full_access: true,
            learning_tools_enabled: true,
        })
        .expect("save cfg");

        // Nạp sẵn cache MCP để không động vào ~/.codex/config.toml thật của máy.
        let mut catalog = McpToolCatalog::default();
        catalog.active_servers.push("demo".into());
        catalog.tools_json.push(json!({
            "type": "function",
            "name": "mcp__demo__echo",
            "description": "Echo tool",
            "parameters": { "type": "object", "properties": { "msg": { "type": "string" } } }
        }));
        catalog.bindings.insert(
            "mcp__demo__echo".into(),
            mcp_runtime::McpToolBinding {
                server: hub_codex_integration::McpServerConfig {
                    name: "demo".into(),
                    enabled: true,
                    transport: hub_codex_integration::McpTransport::Http,
                    command: None,
                    args: Vec::new(),
                    cwd: None,
                    url: Some(format!("http://{addr}/mcp")),
                    env: std::collections::BTreeMap::new(),
                    headers: std::collections::BTreeMap::new(),
                    bearer_token_env_var: None,
                    policy: hub_codex_integration::McpToolPolicy::Allow,
                    timeout_sec: Some(5),
                    managed_by_hub: true,
                },
                tool_name: "echo".into(),
                description: "Echo tool".into(),
            },
        );
        let _ = NormalizedTool::Function;
        {
            let mut g = svc.mcp_cache.lock().await;
            *g = Some(CachedMcpCatalog {
                fingerprint: compute_mcp_config_fingerprint(&tmp),
                fetched_at: Instant::now(),
                catalog,
            });
        }

        // 1. Test 2-step MCP tool loop kèm extra_instructions (User-first) và giữ nguyên turn_id.
        let res = svc
            .run_text_chat_with_options(
                "mcp-thread",
                "gọi echo giúp mình",
                AssistantChatOptions {
                    turn_id: Some("tg_keep_id".into()),
                    extra_instructions: Some("Hướng dẫn skill demo"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("mcp loop");
        assert_eq!(res.turn_id, "tg_keep_id");
        assert!(res.content.contains("TOOL_RESULT:hello"));

        let captured = prompts.lock().unwrap().clone();
        assert_eq!(captured.len(), 2);
        // User-first: câu hỏi gốc xuất hiện trước skill block.
        let pos_q = captured[0].find("gọi echo giúp mình").expect("prompt q");
        let pos_sk = captured[0]
            .find("Hướng dẫn skill demo")
            .expect("skill block");
        assert!(pos_q < pos_sk);
        assert!(captured[0].contains("Hướng dẫn & Ghi nhớ Trợ lý:"));
        assert!(captured[0].contains("Bạn là trợ lý test."));
        assert!(captured[0].contains("mcp__demo__echo"));
        assert!(captured[0].contains("apply_patch"));
        assert!(captured[1].contains("TOOL_RESULT:hello"));
        assert_eq!(list_calls.load(Ordering::SeqCst), 0); // hit cache

        let audit = svc.list_audit(10);
        let mcp_audit = audit
            .iter()
            .find(|a| a.action == "mcp_tool_call")
            .expect("mcp audit");
        assert!(mcp_audit.ok);

        // 2. Test text-only retry: tắt MCP, Full access và learning tools -> retry có trích đoạn yêu cầu gốc.
        let mut cfg2 = svc.get_config().expect("cfg");
        cfg2.codex_mcp_enabled = false;
        cfg2.security_full_access = false;
        cfg2.learning_tools_enabled = false;
        svc.save_config(&cfg2).expect("save cfg2");
        let retry_res = svc
            .run_text_chat_with_options(
                "text-retry-thread",
                "chụp màn hình macOS giúp mình",
                AssistantChatOptions {
                    turn_id: Some("tg_retry_id".into()),
                    disable_learning_tools: true,
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("retry ok");
        assert_eq!(retry_res.turn_id, "tg_retry_id");
        assert!(retry_res.content.contains("chỉ chat văn bản"));
        let captured2 = prompts.lock().unwrap().clone();
        assert!(captured2.len() >= 4);
        assert!(captured2[3].contains("[Yêu cầu gốc]: chụp màn hình macOS giúp mình"));

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn forwards_channel_context_and_images_to_adapter() {
        use std::sync::Mutex;

        struct ImgCaptureProvider {
            inputs: Arc<Mutex<Vec<WebTextTurnInput>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for ImgCaptureProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                if let Ok(mut g) = self.inputs.lock() {
                    g.push(input);
                }
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Đã xem ảnh![[/RESP]]".into(),
                    conversation_id: Some("conv-img".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-img-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let inputs = Arc::new(Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(ImgCaptureProvider {
            inputs: Arc::clone(&inputs),
        }));
        let svc = AssistantService::new(&tmp, engine);

        let res = svc
            .run_text_chat_with_options(
                "img-thread",
                "Ảnh này có lỗi gì?",
                AssistantChatOptions {
                    channel_context: Some("[KÊNH TELEGRAM]\n- chat_id: 123456"),
                    images: vec![hub_core::NormalizedImageAttachment {
                        name: "err.png".into(),
                        mime_type: "image/png".into(),
                        data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
                        detail: None,
                    }],
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("img chat");
        assert!(res.content.contains("Đã xem ảnh"));
        let captured = inputs.lock().unwrap().clone();
        assert_eq!(captured.len(), 1);
        assert!(captured[0].prompt.contains("chat_id: 123456"));
        assert!(captured[0].prompt.contains("Ảnh đính kèm:"));
        assert_eq!(captured[0].documents.len(), 1);
        assert_eq!(captured[0].documents[0].name, "err.png");

        let _ = fs::remove_dir_all(&tmp);
    }

    struct BuiltinLoopProvider {
        step: std::sync::atomic::AtomicUsize,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for BuiltinLoopProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            self.prompts.lock().unwrap().push(input.prompt);
            let n = self.step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let raw_response = if n == 0 {
                r#"[[RESP]][[CALL]]{"id":"tc_1","name":"mcp__assistant_telegram__telegram_send_photo","arguments":{"filePath":"/tmp/a.png"}}[[/CALL]][[/RESP]]"#.into()
            } else {
                "[[RESP]]Đã gửi ảnh về đúng bot![[/RESP]]".into()
            };
            Ok(WebTextTurnOutput {
                raw_response,
                conversation_id: Some("conv-builtin-1".into()),
                extraction_source: "clipboard-copy".into(),
                elapsed_ms: 2,
                timing: Default::default(),
            })
        }
    }

    struct TestBuiltinTool {
        calls: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    }
    #[async_trait::async_trait]
    impl BuiltinToolProvider for TestBuiltinTool {
        fn server_name(&self) -> &str {
            "assistant_telegram"
        }
        fn tool_schemas(&self) -> Vec<Value> {
            vec![json!({
                "type": "function",
                "name": "mcp__assistant_telegram__telegram_send_photo",
                "description": "Send photo to current chat",
                "parameters": {
                    "type": "object",
                    "required": ["filePath"],
                    "properties": { "filePath": { "type": "string" } }
                }
            })]
        }
        fn shadowed_mcp_servers(&self) -> Vec<String> {
            vec!["codex_telegram".into()]
        }
        async fn execute(
            &self,
            wire_name: &str,
            arguments: Value,
        ) -> Option<Result<String, String>> {
            if wire_name == "mcp__assistant_telegram__telegram_send_photo" {
                self.calls
                    .lock()
                    .unwrap()
                    .push((wire_name.to_string(), arguments));
                return Some(Ok(r#"{"ok":true,"sent":true}"#.into()));
            }
            None
        }
    }

    #[tokio::test]
    async fn executes_builtin_tools_without_full_access_or_codex_mcp() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-builtin-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(BuiltinLoopProvider {
            step: std::sync::atomic::AtomicUsize::new(0),
            prompts: Arc::clone(&prompts),
        }));

        let svc = AssistantService::new(&tmp, engine);
        svc.save_config(&AssistantConfig {
            codex_mcp_enabled: false,
            security_full_access: false,
            ..AssistantConfig::default()
        })
        .expect("save cfg");

        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let builtin = Arc::new(TestBuiltinTool {
            calls: Arc::clone(&calls),
        });
        let res = svc
            .run_text_chat_with_options(
                "tg-builtin",
                "chụp màn hình gửi tôi",
                AssistantChatOptions {
                    builtin_tools: Some(builtin),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("builtin chat");

        assert!(res.content.contains("Đã gửi ảnh về đúng bot!"));
        let recorded = calls.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].0,
            "mcp__assistant_telegram__telegram_send_photo"
        );
        let captured_prompts = prompts.lock().unwrap().clone();
        assert_eq!(captured_prompts.len(), 2);
        assert!(captured_prompts[0].contains("mcp__assistant_telegram__telegram_send_photo"));
        assert!(captured_prompts[1].contains(r#"{"ok":true,"sent":true}"#));
        assert!(captured_prompts[0].contains("Môi trường làm việc:"));
        assert!(!captured_prompts[1].contains("Môi trường làm việc:"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn runs_deferred_mcp_tool_search_emits_delta_and_saves_media() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let url = format!("http://{addr}/mcp");
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    continue;
                };
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let method = val.get("method").and_then(Value::as_str).unwrap_or("");
                let (status, resp_body) = match method {
                    "initialize" => (
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"desktop"}}}"#.to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/list" => {
                        let mut tools = vec![json!({
                            "name": "desktop_screenshot",
                            "description": "Take a PNG screenshot of the screen",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "screen": { "type": "integer" } }
                            }
                        })];
                        for i in 1..10 {
                            tools.push(json!({
                                "name": format!("action_{i}"),
                                "description": format!("Action {i}"),
                                "inputSchema": { "type": "object", "properties": {} }
                            }));
                        }
                        (
                            "200 OK",
                            json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": tools } }).to_string(),
                        )
                    }
                    "tools/call" => (
                        "200 OK",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "result": {
                                "content": [
                                    { "type": "image", "mimeType": "image/png", "data": png_b64 }
                                ]
                            }
                        })
                        .to_string(),
                    ),
                    _ => ("200 OK", "{}".to_string()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });

        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-def-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                refusal_reload_backoff_ms: (0, 0),
                ..TurnEngineConfig::default()
            },
        ));

        struct DeferredLoopAdapter {
            step: AtomicUsize,
            prompts: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for DeferredLoopAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &hub_core::AcquiredSurfaceDescriptor,
                input: hub_core::WebTextTurnInput,
            ) -> Result<hub_core::WebTextTurnOutput, HubError> {
                self.prompts.lock().unwrap().push(input.prompt);
                let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                    0 => "[[RESP]]\n[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"desktop screenshot\"}}[[/CALL]]\n[[/RESP]]",
                    1 => "[[RESP]]\n[[CALL]]{\"name\":\"mcp__agent-desktop__desktop_screenshot\",\"arguments\":{}}[[/CALL]]\n[[/RESP]]",
                    _ => "[[RESP]]\nĐã chụp và lưu tệp cục bộ xong!\n[[/RESP]]",
                };
                Ok(hub_core::WebTextTurnOutput {
                    raw_response: raw.into(),
                    conversation_id: Some("def-conv-1".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let prompts = Arc::new(Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(DeferredLoopAdapter {
            step: AtomicUsize::new(0),
            prompts: Arc::clone(&prompts),
        }));

        // Đăng ký MCP server 10 tool (vượt ngưỡng 8 -> Deferred) qua config.toml tạm.
        let codex_home = tmp.join(".codex");
        fs::create_dir_all(&codex_home).expect("mkdir codex");
        fs::write(
            codex_home.join("config.toml"),
            format!("[mcp_servers.agent-desktop]\nurl = \"{url}\"\nenabled = true\n"),
        )
        .expect("write config");
        let discovered =
            mcp_runtime::discover_enabled_mcp_tools_with_codex_home(&tmp, Some(&codex_home)).await;
        assert_eq!(discovered.deferred_servers.len(), 1);
        assert!(discovered.tools_json.is_empty());

        let svc = AssistantService::new(&tmp, engine);
        svc.save_config(&AssistantConfig {
            codex_mcp_enabled: true,
            security_full_access: true,
            ..AssistantConfig::default()
        })
        .expect("save cfg");
        {
            let mut guard = svc.mcp_cache.lock().await;
            *guard = Some(CachedMcpCatalog {
                fingerprint: compute_mcp_config_fingerprint(&tmp),
                fetched_at: Instant::now(),
                catalog: discovered,
            });
        }

        let res = svc
            .run_text_chat_with_options(
                "def-thread-1",
                "chụp màn hình giúp mình",
                AssistantChatOptions::default(),
            )
            .await
            .expect("deferred loop ok");
        assert!(res.content.contains("Đã chụp và lưu tệp cục bộ xong!"));

        let captured = prompts.lock().unwrap().clone();
        assert_eq!(captured.len(), 3);
        assert!(captured[0].contains("Môi trường làm việc:"));
        assert!(captured[0].contains("mcp__agent-desktop"));
        assert!(captured[0].contains("tool_search"));
        assert!(!captured[1].contains("Môi trường làm việc:"));
        assert!(captured[1].contains("[TOOL DELTA]"));
        assert!(captured[1].contains("mcp__agent-desktop__desktop_screenshot"));
        assert!(captured[2].contains("đã lưu tệp cục bộ tại:"));
        assert!(captured[2].contains(".png"));

        srv.abort();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn runs_learning_tools_and_blocks_repeated_loop_guard() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;

        struct LoopAdapter {
            step: AtomicUsize,
            prompts: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for LoopAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &hub_core::AcquiredSurfaceDescriptor,
                input: hub_core::WebTextTurnInput,
            ) -> Result<hub_core::WebTextTurnOutput, HubError> {
                self.prompts.lock().unwrap().push(input.prompt);
                let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                    0 => "[[RESP]]\n[[CALL]]{\"name\":\"memory_manage\",\"arguments\":{\"action\":\"add\",\"target\":\"notes\",\"tag\":\"work\",\"content\":\"Ưu tiên Rust native và chạy node thay Python\"}}[[/CALL]]\n[[/RESP]]",
                    1 => "[[RESP]]\n[[CALL]]{\"name\":\"skill_manage\",\"arguments\":{\"action\":\"create\",\"name\":\"deploy-checklist\",\"description\":\"Checklist deploy nhanh\",\"content\":\"# Checklist\\n1. Chạy cargo test\"}}[[/CALL]]\n[[/RESP]]",
                    2 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                    3 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                    4 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                    _ => "[[RESP]]\nĐã hoàn tất tự học!\n[[/RESP]]",
                };
                Ok(hub_core::WebTextTurnOutput {
                    raw_response: raw.into(),
                    conversation_id: Some("learn-conv-1".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 2,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-learn-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(LoopAdapter {
            step: AtomicUsize::new(0),
            prompts: Arc::clone(&prompts),
        }));

        let svc = AssistantService::new(&tmp, engine);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let res = svc
            .run_text_chat_with_options(
                "learn-thread",
                "Hãy ghi nhớ mình thích Rust native",
                AssistantChatOptions {
                    source: Some("desktop"),
                    progress_tx: Some(tx),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("learn loop ok");

        assert!(res.content.contains("Đã hoàn tất tự học!"));
        assert!(res.tool_events.len() >= 5);
        assert!(!res.tool_events[4].ok);
        assert!(res.tool_events[4].summary.contains("gọi lặp"));
        assert!(rx.try_recv().is_ok());

        let mem_text = svc.memory().read_memories().expect("mem").notes;
        assert!(mem_text.contains("[#work]"));
        assert!(mem_text.contains("Rust native"));
        let skills = svc.skills().scan_skills().expect("skills").skills;
        assert!(skills.iter().any(|s| s.name == "deploy-checklist"));

        let msgs = svc
            .store()
            .expect("store")
            .list_messages("assistant:learn-thread", None, 10)
            .expect("msgs");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[1].role, "assistant");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn step_note_state_machine_supports_survey_then_checklist_and_advance() {
        let mut steps = Vec::new();
        // 1. Khảo sát ban đầu: Focus không tạo checklist giả.
        let (changed, focus) = apply_parsed_step_note(
            &mut steps,
            ParsedStepNote::Focus {
                text: "Đọc cấu trúc dự án".to_string(),
            },
        );
        assert!(!changed);
        assert!(steps.is_empty());
        assert_eq!(focus.as_deref(), Some("Đọc cấu trúc dự án"));

        // 2. Sau khi khảo sát xong, AI tự lên checklist.
        let (changed, focus) = apply_parsed_step_note(
            &mut steps,
            parse_step_note_content("- [x] Khảo sát dự án\n- [ ] Sửa backend\n- [ ] Hoàn thiện UI")
                .expect("checklist"),
        );
        assert!(changed);
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].status, StepChecklistStatus::Done);
        assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
        assert_eq!(steps[2].status, StepChecklistStatus::Pending);
        assert_eq!(focus.as_deref(), Some("Sửa backend"));

        // 3. Vòng sau chỉ gửi Focus thì KHÔNG được xóa checklist đang mở.
        let (changed, focus) = apply_parsed_step_note(
            &mut steps,
            ParsedStepNote::Focus {
                text: "Đang sửa parser.rs".to_string(),
            },
        );
        assert!(!changed);
        assert_eq!(steps.len(), 3);
        assert_eq!(focus.as_deref(), Some("Đang sửa parser.rs"));

        // 4. Chuyển bước ngắn `step: 3`.
        let (changed, focus) =
            apply_parsed_step_note(&mut steps, ParsedStepNote::AdvanceTo { step_index: 3 });
        assert!(changed);
        assert_eq!(steps[0].status, StepChecklistStatus::Done);
        assert_eq!(steps[1].status, StepChecklistStatus::Done);
        assert_eq!(steps[2].status, StepChecklistStatus::InProgress);
        assert_eq!(focus.as_deref(), Some("Hoàn thiện UI"));
    }

    #[test]
    fn rescues_gfm_checklist_from_commentary_with_advance_step_note() {
        use hub_protocol::{StrictResponseParser, StrictWebResponseResult};

        // Mô phỏng đúng mẫu phản hồi thực tế rp_de9f3563 (checklist nằm ngoài [[STEP]] + [[STEP]]step: 2[[/STEP]]).
        let rp1 = r#"[[RESP]]
- [x] Khảo sát cấu trúc thư mục `X-collections`
- [ ] Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`
- [ ] Kiểm tra mã nguồn `doi-may-parallax` (`index.html`, `styles.css`, `app.js`, scripts)
- [ ] Tổng hợp báo cáo review

[[STEP]]step: 2[[/STEP]]
[[CALL]]{"name":"read_file","arguments":{"path":"/Users/huytv/Downloads/X-collections/nano-banana-parallax/SKILL.md","start_line":1,"end_line":200}}[[/CALL]]
[[/RESP]]"#;
        // Mô phỏng rp_881e3c28 (cập nhật checklist ngoài [[STEP]] + [[STEP]]step: 3[[/STEP]]).
        let rp2 = r#"[[RESP]]
- [x] Khảo sát cấu trúc thư mục `X-collections`
- [x] Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`
- [ ] Kiểm tra mã nguồn `doi-may-parallax` (`styles.css`, phần còn lại của `app.js`, `gemini_web_pipeline.mjs`)
- [ ] Tổng hợp báo cáo review

[[STEP]]step: 3[[/STEP]]
[[CALL]]{"name":"read_file","arguments":{"path":"/Users/huytv/Downloads/X-collections/doi-may-parallax/site/styles.css","start_line":1,"end_line":250}}[[/CALL]]
[[/RESP]]"#;

        let mut steps = Vec::new();
        match StrictResponseParser::parse(rp1) {
            StrictWebResponseResult::ToolCalls {
                commentary,
                step_note,
                ..
            } => {
                let (changed, focus) = apply_step_note_with_commentary_fallback(
                    &mut steps,
                    step_note.as_deref(),
                    commentary.as_deref(),
                );
                assert!(changed);
                assert_eq!(steps.len(), 4);
                assert_eq!(steps[0].status, StepChecklistStatus::Done);
                assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
                assert_eq!(steps[2].status, StepChecklistStatus::Pending);
                assert_eq!(
                    focus.as_deref(),
                    Some("Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`")
                );
            }
            other => panic!("Kỳ vọng ToolCalls ở rp1, nhận: {other:?}"),
        }

        match StrictResponseParser::parse(rp2) {
            StrictWebResponseResult::ToolCalls {
                commentary,
                step_note,
                ..
            } => {
                let (changed, focus) = apply_step_note_with_commentary_fallback(
                    &mut steps,
                    step_note.as_deref(),
                    commentary.as_deref(),
                );
                assert!(changed);
                assert_eq!(steps.len(), 4);
                assert_eq!(steps[0].status, StepChecklistStatus::Done);
                assert_eq!(steps[1].status, StepChecklistStatus::Done);
                assert_eq!(steps[2].status, StepChecklistStatus::InProgress);
                assert!(focus.is_some());
            }
            other => panic!("Kỳ vọng ToolCalls ở rp2, nhận: {other:?}"),
        }

        // Checklist trần trong commentary không có [[STEP]] vẫn nạp đủ checklist.
        let mut bare_steps = Vec::new();
        let (changed, _) = apply_step_note_with_commentary_fallback(
            &mut bare_steps,
            None,
            Some("- [x] Bước A\n- [ ] Bước B"),
        );
        assert!(changed);
        assert_eq!(bare_steps.len(), 2);

        // Lời dẫn bình thường trong commentary KHÔNG được tạo checklist giả.
        let mut prose_steps = Vec::new();
        let (changed, focus) = apply_step_note_with_commentary_fallback(
            &mut prose_steps,
            None,
            Some("Để mình kiểm tra file này."),
        );
        assert!(!changed);
        assert!(prose_steps.is_empty());
        assert!(focus.is_none());

        // Khi [[STEP]] đã có checklist thì KHÔNG bị commentary ghi đè.
        let mut existing_steps = Vec::new();
        let (changed, _) = apply_step_note_with_commentary_fallback(
            &mut existing_steps,
            Some("- [x] Ưu tiên 1\n- [ ] Ưu tiên 2"),
            Some("- [ ] Phụ 1\n- [ ] Phụ 2\n- [ ] Phụ 3"),
        );
        assert!(changed);
        assert_eq!(existing_steps.len(), 2);
        assert_eq!(existing_steps[0].title, "Ưu tiên 1");
    }

    #[test]
    fn parses_bare_resp_assistant_tool_loop_with_step_and_nested_html() {
        use hub_protocol::{StrictResponseParser, StrictWebResponseResult};

        let turn1 = "[[RESP]]\n[[STEP]]\n- [x] Đọc yêu cầu\n- [ ] Kiểm tra cấu trúc\n[[/STEP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"Cargo.toml\"}}[[/CALL]]\n[[/RESP]]";
        match StrictResponseParser::parse(turn1) {
            StrictWebResponseResult::ToolCalls {
                calls, step_note, ..
            } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "read_file");
                let mut steps = Vec::new();
                let parsed = step_note
                    .as_deref()
                    .and_then(parse_step_note_content)
                    .expect("parsed step");
                let (changed, focus) = apply_parsed_step_note(&mut steps, parsed);
                assert!(changed);
                assert_eq!(steps.len(), 2);
                assert_eq!(focus.as_deref(), Some("Kiểm tra cấu trúc"));
            }
            other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
        }

        let turn2 = "[[RESP]]\nVí dụ diff:\n```diff\n-<div>Cũ</div>\n+<div>Mới</div>\n```\nThẻ HTML ngoài codeblock: <div>OK</div>\n[[/RESP]]";
        match StrictResponseParser::parse(turn2) {
            StrictWebResponseResult::FinalAnswer {
                content,
                has_envelope,
                ..
            } => {
                assert!(has_envelope);
                assert!(content.contains("```diff"));
                assert!(content.contains("<div>OK</div>"));
            }
            other => panic!("Kỳ vọng FinalAnswer, nhận: {other:?}"),
        }
    }

    #[test]
    fn parse_exec_command_failed_detects_nonzero_exit_code() {
        assert!(!parse_exec_command_failed("Exit code: 0\nok\n"));
        assert!(parse_exec_command_failed(
            "Exit code: 128\nfatal: not a git repository"
        ));
        assert!(parse_exec_command_failed("exit code: 1\nsome error"));
        assert!(!parse_exec_command_failed("plain text output"));
    }

    #[test]
    fn extract_tool_target_supports_long_cmds_learning_and_mcp_args() {
        let long_cmd = "ls -la && ".repeat(20);
        let t =
            extract_tool_target("exec_command", &json!({ "cmd": long_cmd })).expect("exec target");
        assert!(t.chars().count() <= TOOL_TARGET_MAX_CHARS);
        assert!(t.ends_with('…'));

        let mem = extract_tool_target(
            "memory_manage",
            &json!({ "action": "add", "content": "Ưa thích giao diện Emerald Dark" }),
        )
        .expect("memory target");
        assert!(mem.contains("add"));
        assert!(mem.contains("Emerald Dark"));

        let mcp = extract_tool_target(
            "mcp__agent-desktop__desktop_screenshot",
            &json!({ "app": "Codex Hub" }),
        )
        .expect("mcp target");
        assert_eq!(mcp, "Codex Hub");

        let mcp_fallback = extract_tool_target("mcp__custom__do_work", &json!({ "display_id": 2 }))
            .expect("mcp fallback");
        assert_eq!(mcp_fallback, "display_id=2");

        let patch = extract_tool_target(
            "apply_patch",
            &json!({ "input": "*** Begin Patch\n*** Update File: src/app.js\n@@\n" }),
        )
        .expect("patch target");
        assert_eq!(patch, "src/app.js");
    }

    #[tokio::test]
    async fn realtime_events_emit_turn_started_and_finished_and_clear_active_turns() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-rt-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(MockProvider));
        let svc = AssistantService::new(&tmp, engine);
        let mut rx = svc.subscribe_realtime();

        let _ = svc
            .run_text_chat_with_options(
                "tg:999:0:1",
                "xin chào realtime",
                AssistantChatOptions {
                    source: Some("telegram"),
                    disable_learning_tools: true,
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("chat ok");

        let mut saw_started = false;
        let mut saw_finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                AssistantRealtimeEvent::TurnStarted {
                    thread_id,
                    source,
                    user_message,
                    ..
                } => {
                    assert_eq!(thread_id, "assistant:tg:999:0:1");
                    assert_eq!(source, "telegram");
                    assert_eq!(
                        user_message.as_ref().map(|m| m.source.as_str()),
                        Some("telegram")
                    );
                    saw_started = true;
                }
                AssistantRealtimeEvent::TurnFinished {
                    thread_id,
                    ok,
                    assistant_message,
                    ..
                } => {
                    assert_eq!(thread_id, "assistant:tg:999:0:1");
                    assert!(ok);
                    assert!(assistant_message.is_some());
                    saw_finished = true;
                }
                _ => {}
            }
        }
        assert!(saw_started, "phải phát TurnStarted");
        assert!(saw_finished, "phải phát TurnFinished");
        assert!(svc.list_active_turns().is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn active_turn_guard_cleans_up_on_drop_error() {
        let active_turns = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let (tx, mut rx) = tokio::sync::broadcast::channel(16);
        {
            let _guard = ActiveTurnGuard::start(
                active_turns.clone(),
                tx,
                ActiveAssistantTurnSnapshot {
                    thread_id: "assistant:tg:1:0:0".into(),
                    turn_id: "t-drop-1".into(),
                    source: "telegram".into(),
                    model: "gemini/auto".into(),
                    started_at_ms: 123,
                    phase: None,
                    focus: None,
                    steps: Vec::new(),
                    tools: Vec::new(),
                    running_tool: None,
                    attachments: Vec::new(),
                },
                None,
            );
            assert_eq!(active_turns.lock().expect("lock").len(), 1);
        }
        assert!(active_turns.lock().expect("lock").is_empty());
        let ev1 = rx.try_recv().expect("started");
        assert!(matches!(ev1, AssistantRealtimeEvent::TurnStarted { .. }));
        let ev2 = rx.try_recv().expect("finished");
        assert!(matches!(
            ev2,
            AssistantRealtimeEvent::TurnFinished { ok: false, .. }
        ));
    }

    #[tokio::test]
    async fn cron_replies_to_original_thread_supports_read_file_and_pre_command() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-cron-ext-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let log_file = tmp.join("logs.txt");
        fs::write(&log_file, "DONG_LOG_SO_10\n").expect("write log");

        struct CronSeqProvider {
            step: Arc<std::sync::atomic::AtomicUsize>,
            prompts: Arc<std::sync::Mutex<Vec<String>>>,
            log_path: String,
        }
        #[async_trait::async_trait]
        impl hub_core::WebTextTurnProvider for CronSeqProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com/app"
            }
            async fn run_text_turn(
                &self,
                _s: &hub_core::AcquiredSurfaceDescriptor,
                input: hub_core::WebTextTurnInput,
            ) -> Result<hub_core::WebTextTurnOutput, HubError> {
                if let Ok(mut g) = self.prompts.lock() {
                    g.push(input.prompt);
                }
                let idx = self.step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let raw = match idx {
                    0 => format!(
                        "[[RESP]]\n[[CALL]]\n```json\n{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{}\"}}}}\n```\n[[/CALL]]\n[[/RESP]]",
                        self.log_path.replace('\\', "\\\\")
                    ),
                    _ => "[[RESP]]Đã đọc xong log từ phiên cron![[/RESP]]".to_string(),
                };
                Ok(hub_core::WebTextTurnOutput {
                    raw_response: raw,
                    conversation_id: Some("conv_cron_ext".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(CronSeqProvider {
            step: step.clone(),
            prompts: prompts.clone(),
            log_path: log_file.display().to_string(),
        }));
        let svc = AssistantService::new(&tmp, engine);
        let mut asst_cfg = svc.get_config().expect("cfg");
        asst_cfg.codex_mcp_enabled = false;
        asst_cfg.security_full_access = false;
        asst_cfg.default_model = "gemini/auto".into();
        svc.save_config(&asst_cfg).expect("save cfg");

        let origin_tid = "assistant:desk_cron_origin";
        svc.record_thread_with_source(origin_tid, "Luồng gốc", "desktop", "gemini/auto", None);

        // 1. Tạo cron từ Desktop chat (allow_exec_from_session=false -> preCommand phải bị chặn)
        let blocked = learning_tools::execute_cronjob_manage(
            &svc,
            None,
            &json!({
                "action": "create",
                "title": "Blocked preCommand",
                "cronOrTime": "every 1h",
                "prompt": "Check",
                "deliveryMode": "desktop_only",
                "allowExec": true,
                "preCommand": "echo HI"
            }),
            None,
            None,
            Some(origin_tid),
            false,
        )
        .await;
        assert!(blocked.is_err());

        // 2. Tạo cron safe mode (tự gắn targetThreadId = origin_tid)
        let created_msg = learning_tools::execute_cronjob_manage(
            &svc,
            None,
            &json!({
                "action": "create",
                "title": "Đọc logs",
                "cronOrTime": "every 1h",
                "prompt": "Đọc logs.txt và tóm tắt",
                "deliveryMode": "desktop_only"
            }),
            None,
            None,
            Some(origin_tid),
            false,
        )
        .await
        .expect("create ok");
        assert!(created_msg.contains(origin_tid));
        let job = svc.schedules().list().pop().expect("job exists");
        assert_eq!(job.target_thread_id.as_deref(), Some(origin_tid));
        assert!(!job.allow_exec);

        // 3. Chạy job -> phải dùng read_file thành công và đẩy tin nhắn về đúng thread gốc, không đổi source desktop
        let out = execute_schedule_job(&svc, None, &job)
            .await
            .expect("run ok");
        assert!(out.contains("Đã đọc xong log"));
        let seen_prompts = prompts.lock().expect("lock");
        assert!(seen_prompts[0].contains("có sẵn `read_file` để đọc tệp văn bản trên máy"));
        assert!(seen_prompts[1].contains("DONG_LOG_SO_10"));

        let store = svc.store().expect("store");
        let thread = store.get_thread(origin_tid).expect("get").expect("exists");
        assert_eq!(thread.source, "desktop");
        let msgs = store.list_messages(origin_tid, None, 10).expect("msgs");
        assert!(
            !msgs.iter().any(|m| m.role == "user"),
            "cron xử lý ngầm không được lưu prompt kích hoạt thành bong bóng user"
        );
        assert!(msgs.iter().any(|m| m.role == "assistant"
            && m.source == "cron"
            && m.content.contains("Đã đọc xong log")));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn workspace_git_snapshot_distinguishes_session_changes_from_preexisting_dirty() {
        let repo = std::env::temp_dir().join(format!("codex-hub-gitsnap-{}", Uuid::new_v4()));
        fs::create_dir_all(&repo).expect("mkdir");
        let run_git = |args: &[&str]| {
            let st = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .expect("git");
            assert!(st.success(), "git {args:?} failed");
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "qa@example.com"]);
        run_git(&["config", "user.name", "QA"]);
        fs::write(repo.join("preexisting.txt"), "base1\n").expect("w");
        fs::write(repo.join("preexisting_edited.txt"), "base2\n").expect("w");
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        // Cả 2 file đều dirty sẵn trước khi lượt chat bắt đầu.
        fs::write(repo.join("preexisting.txt"), "user-dirty-1\n").expect("w");
        fs::write(repo.join("preexisting_edited.txt"), "user-dirty-2\n").expect("w");
        let before = capture_workspace_git_snapshot(&repo).expect("snap before");

        // Trong lượt chat: AI tạo `ai_touched.txt` và sửa tiếp `preexisting_edited.txt` (cùng độ dài bytes!).
        fs::write(repo.join("ai_touched.txt"), "ai-created\n").expect("w");
        fs::write(repo.join("preexisting_edited.txt"), "ai-edited-02\n").expect("w");
        let after = capture_workspace_git_snapshot(&repo).expect("snap after");

        let changed = diff_workspace_git_snapshots(&before, &after);
        assert_eq!(
            changed,
            vec![
                "ai_touched.txt".to_string(),
                "preexisting_edited.txt".to_string()
            ]
        );
        let _ = fs::remove_dir_all(&repo);
    }

    #[test]
    fn loads_prior_history_from_sqlite_without_non_chat_roles_or_empty_messages() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-hist-{}", Uuid::new_v4()));
        let store = AssistantStore::open(&tmp).expect("open db");
        store
            .upsert_thread("assistant:h1", "Chat 1", "desktop", "gemini/auto", None)
            .expect("upsert");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:h1",
                role: "user",
                source: "desktop",
                content: "Xin chào",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m1");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:h1",
                role: "assistant",
                source: "desktop",
                content: "Chào bạn!",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m2");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:h1",
                role: "system",
                source: "desktop",
                content: "bỏ qua",
                tool_summary: None,
                attachments: &[],
                model: None,
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m3");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:h1",
                role: "user",
                source: "desktop",
                content: "   ",
                tool_summary: None,
                attachments: &[],
                model: None,
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m4");

        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let svc = AssistantService::new(&tmp, engine);
        let history = svc.load_thread_prior_history("assistant:h1");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, NormalizedTurnRole::User);
        assert_eq!(history[0].content, "Xin chào");
        assert_eq!(history[1].role, NormalizedTurnRole::Assistant);
        assert_eq!(history[1].content, "Chào bạn!");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn persists_manual_stop_notice_even_without_tool_calls() {
        struct CancelProvider;
        #[async_trait::async_trait]
        impl WebTextTurnProvider for CancelProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                _i: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                Err(HubError::Upstream("Turn cancelled by user".to_string()))
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-stop-msg-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(CancelProvider));

        let svc = AssistantService::new(&tmp, engine);
        let res = svc
            .run_text_chat_with_options(
                "stop-test",
                "Viết bài rất dài",
                AssistantChatOptions {
                    model_override: Some("gemini/auto"),
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await;
        assert!(res.is_err());

        let msgs = svc
            .store()
            .expect("store")
            .list_messages("assistant:stop-test", None, 10)
            .expect("list");
        let last = msgs.last().expect("has assistant stop message");
        assert_eq!(last.role, "assistant");
        assert_eq!(last.content, "Bạn đã dừng câu trả lời.");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn interrupted_checkpoint_roundtrip_and_fallback_focus_checklist() {
        let fallback = build_fallback_steps_from_focus_trail(&[
            "Đọc file A".into(),
            "Đọc file A".into(),
            "Sửa file B".into(),
        ]);
        assert_eq!(fallback.len(), 2);
        assert_eq!(fallback[0].status, StepChecklistStatus::Done);
        assert_eq!(fallback[1].status, StepChecklistStatus::InProgress);

        let tools = vec![ToolExecutionRecord {
            step: 1,
            tool_name: "read_file".into(),
            ok: true,
            summary: "ok".into(),
            target: Some("src/main.rs".into()),
            checklist_step_index: Some(0),
            duration_ms: Some(12),
        }];
        let json_str = build_tool_summary_json(
            &fallback,
            &tools,
            Some(&["src/main.rs".into()]),
            Some(CheckpointMeta {
                interrupted: true,
                original_goal: Some("Triển khai SyncPhoto v1.3.0"),
                last_tool_output: Some("EXIT 0 ok"),
            }),
        )
        .expect("checkpoint json");

        let parsed: Value = serde_json::from_str(&json_str).expect("valid json");
        assert_eq!(
            parsed.get("interrupted").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            parsed.get("originalGoal").and_then(Value::as_str),
            Some("Triển khai SyncPhoto v1.3.0")
        );

        let msgs = vec![AssistantMessageRecord {
            id: 10,
            thread_id: "assistant:t".into(),
            role: "assistant".into(),
            source: "desktop".into(),
            content: "Bị gián đoạn".into(),
            tool_summary: Some(json_str),
            attachments: Vec::new(),
            model: None,
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
            created_at_ms: 1,
        }];
        let loaded = extract_latest_interrupted_checkpoint(&msgs).expect("loaded");
        assert_eq!(loaded.steps.len(), 2);
        assert_eq!(
            loaded.original_goal.as_deref(),
            Some("Triển khai SyncPhoto v1.3.0")
        );
        assert_eq!(loaded.last_tool_output.as_deref(), Some("EXIT 0 ok"));
        assert!(is_resume_prompt("Tiếp tục làm tiếp"));
        assert!(is_resume_prompt("check tiếp"));
        assert!(is_verification_command(
            "exec_command",
            &json!({"cmd": "cargo test --workspace"})
        ));
        assert!(is_code_edit_tool("apply_patch"));

        // Tương thích ngược khi không bị gián đoạn.
        let normal = build_tool_summary_json(&[], &tools, None, None).expect("normal");
        assert!(normal.starts_with('['));

        // Ghi metadata liên kết tác vụ nền vào tool_summary JSON v2.
        let waiting_ids = vec!["job_a".to_string(), "job_b".to_string()];
        let waiting_json = build_tool_summary_json_with_async_meta(
            &fallback,
            &tools,
            None,
            None,
            Some(AsyncLinkMeta {
                turn_id: Some("turn_origin_99"),
                waiting_async_jobs: &waiting_ids,
                origin_turn_id: None,
                origin_message_id: None,
                async_job_ids: &[],
            }),
        )
        .expect("waiting json");
        let waiting_val: Value = serde_json::from_str(&waiting_json).expect("valid waiting json");
        assert_eq!(waiting_val["turnId"], "turn_origin_99");
        assert_eq!(waiting_val["waitingAsyncJobs"], json!(["job_a", "job_b"]));
        assert!(waiting_val.get("interrupted").is_none());
    }

    #[tokio::test]
    async fn verification_gate_nudges_once_after_code_edit_without_test() {
        struct EditBuiltinStub;
        #[async_trait::async_trait]
        impl BuiltinToolProvider for EditBuiltinStub {
            fn server_name(&self) -> &str {
                "test_editor"
            }
            fn tool_schemas(&self) -> Vec<Value> {
                vec![json!({
                    "type": "function",
                    "name": "write_file",
                    "description": "Write file",
                    "parameters": {
                        "type": "object",
                        "required": ["path", "content"],
                        "properties": {
                            "path": { "type": "string" },
                            "content": { "type": "string" }
                        }
                    }
                })]
            }
            async fn execute(
                &self,
                wire_name: &str,
                _arguments: Value,
            ) -> Option<Result<String, String>> {
                (wire_name == "write_file").then(|| Ok("Wrote demo.txt".to_string()))
            }
        }

        struct EditThenFinalAdapter {
            calls: std::sync::atomic::AtomicUsize,
            prompts: Arc<std::sync::Mutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for EditThenFinalAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.prompts.lock().unwrap().push(input.prompt);
                let raw = match n {
                    0 => "[[RESP]]\n[[CALL]]{\"name\":\"write_file\",\"arguments\":{\"path\":\"demo.txt\",\"content\":\"hi\"}}[[/CALL]]\n[[/RESP]]",
                    1 => "[[RESP]]\nMình đã sửa xong demo.txt!\n[[/RESP]]",
                    _ => "[[RESP]]\nĐã kiểm chứng xong, mọi thứ ổn.\n[[/RESP]]",
                };
                Ok(WebTextTurnOutput {
                    raw_response: raw.into(),
                    conversation_id: Some("gem_verify_01".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-verify-gate-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(EditThenFinalAdapter {
            calls: std::sync::atomic::AtomicUsize::new(0),
            prompts: Arc::clone(&prompts),
        }));

        let svc = AssistantService::new(&tmp, engine);
        let proj_dir = tmp.join("ws");
        let _ = fs::create_dir_all(&proj_dir);
        let res = svc
            .run_text_chat_with_options(
                "verify-test",
                "Tạo file demo.txt",
                AssistantChatOptions {
                    model_override: Some("gemini/auto"),
                    source: Some("desktop"),
                    allow_exec_override: Some(true),
                    workspace_override: Some(proj_dir),
                    builtin_tools: Some(Arc::new(EditBuiltinStub)),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("turn ok");

        assert!(res.content.contains("Đã kiểm chứng xong"));
        let seen = prompts.lock().unwrap().clone();
        assert_eq!(seen.len(), 3);
        assert!(seen[2].contains("Khoan đã hoàn tất"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn rescues_and_executes_patch_path_attr_and_enforces_unfinished_step_gate() {
        struct PatchAttrAdapter {
            calls: std::sync::atomic::AtomicUsize,
            prompts: Arc<std::sync::Mutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for PatchAttrAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.prompts.lock().unwrap().push(input.prompt);
                let raw = match n {
                    0 => concat!(
                        "[[RESP]]\n",
                        "[[STEP]]\n",
                        "- [x] Khảo sát mã nguồn\n",
                        "- [>] Sửa sample.rs\n",
                        "- [ ] Chạy test xác nhận\n",
                        "[[/STEP]]\n",
                        "[[PATCH path=\"sample.rs\"]]\n",
                        "@@ -1,2 +1,2 @@\n",
                        " fn value() -> i32 {\n",
                        "-    1\n",
                        "+    42\n",
                        "[[/PATCH]]\n",
                        "[[/RESP]]"
                    ),
                    1 => "[[RESP]]\nĐã sửa xong sample.rs!\n[[/RESP]]",
                    _ => "[[RESP]]\nĐã hoàn tất sửa và kiểm tra sample.rs.\n[[/RESP]]",
                };
                Ok(WebTextTurnOutput {
                    raw_response: raw.into(),
                    conversation_id: Some("gem_patch_attr_01".into()),
                    extraction_source: "clipboard-copy".into(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-patch-e2e-{}", Uuid::new_v4()));
        let proj_dir = tmp.join("ws");
        fs::create_dir_all(&proj_dir).expect("mkdir");
        fs::write(
            proj_dir.join("sample.rs"),
            "fn value() -> i32 {\n    1\n}\n",
        )
        .expect("seed");

        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(PatchAttrAdapter {
            calls: std::sync::atomic::AtomicUsize::new(0),
            prompts: Arc::clone(&prompts),
        }));

        let svc = AssistantService::new(&tmp, engine);
        let res = svc
            .run_text_chat_with_options(
                "patch-attr-test",
                "Sửa hàm value trong sample.rs trả về 42 rồi kiểm tra",
                AssistantChatOptions {
                    model_override: Some("gemini/auto"),
                    source: Some("desktop"),
                    allow_exec_override: Some(true),
                    workspace_override: Some(proj_dir.clone()),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("turn ok");

        assert!(fs::read_to_string(proj_dir.join("sample.rs"))
            .expect("read")
            .contains("    42"));
        assert!(res
            .tool_events
            .iter()
            .any(|t| t.tool_name == "apply_patch" && t.ok));
        assert!(res.content.contains("Đã hoàn tất sửa"));
        assert_eq!(prompts.lock().unwrap().len(), 3);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reconcile_and_finalize_step_timings_tracks_wall_clock_duration() {
        let mut phase_start = 1_000u64;
        let prev: Vec<StepChecklistItem> = Vec::new();
        let mut step1 = vec![
            StepChecklistItem {
                title: "Khảo sát".into(),
                status: StepChecklistStatus::InProgress,
                elapsed_ms: None,
                started_at_ms: None,
            },
            StepChecklistItem {
                title: "Sửa code".into(),
                status: StepChecklistStatus::Pending,
                elapsed_ms: None,
                started_at_ms: None,
            },
            StepChecklistItem {
                title: "Kiểm thử".into(),
                status: StepChecklistStatus::Pending,
                elapsed_ms: None,
                started_at_ms: None,
            },
        ];
        reconcile_step_timings(&prev, &mut step1, &mut phase_start, 5_000);
        assert_eq!(step1[0].started_at_ms, Some(1_000));
        assert_eq!(current_checklist_step_index(&step1), Some(0));

        let mut step2 = step1.clone();
        step2[0].status = StepChecklistStatus::Done;
        step2[1].status = StepChecklistStatus::InProgress;
        step2[0].started_at_ms = None;
        reconcile_step_timings(&step1, &mut step2, &mut phase_start, 11_000);
        assert_eq!(step2[0].elapsed_ms, Some(10_000));
        assert_eq!(step2[0].started_at_ms, None);
        assert_eq!(step2[1].started_at_ms, Some(11_000));
        assert_eq!(current_checklist_step_index(&step2), Some(1));

        finalize_step_timings(&mut step2, phase_start, 21_000, true);
        assert_eq!(step2[0].elapsed_ms, Some(10_000));
        assert_eq!(step2[1].elapsed_ms, Some(5_000));
        assert_eq!(step2[2].elapsed_ms, Some(5_000));
        assert!(step2.iter().all(|s| s.status == StepChecklistStatus::Done));
        assert!(step2.iter().all(|s| s.started_at_ms.is_none()));
    }

    #[test]
    fn async_exec_status_helper_and_running_job_step_clamp() {
        assert!(is_async_exec_status_call(
            "async_exec",
            &json!({ "action": "status", "job_id": "job_abc" })
        ));
        assert!(is_async_exec_status_call(
            "ASYNC_EXEC",
            &json!({ "action": "STATUS", "job_id": "job_abc" })
        ));
        assert!(!is_async_exec_status_call(
            "async_exec",
            &json!({ "action": "start", "cmd": "cargo build" })
        ));
        assert!(!is_async_exec_status_call(
            "exec_command",
            &json!({ "action": "status" })
        ));

        let jid = extract_started_async_job_id(
            "Đã khởi chạy tác vụ nền `job_59cc0bee` (pid: 67848, timeout: 900s, cwd: `/tmp`).",
        );
        assert_eq!(jid.as_deref(), Some("job_59cc0bee"));
        assert_eq!(extract_started_async_job_id("Tác vụ `job_59cc0bee`:"), None);

        let mut steps = vec![
            StepChecklistItem {
                title: "Clone".into(),
                status: StepChecklistStatus::Done,
                elapsed_ms: Some(1_000),
                started_at_ms: None,
            },
            StepChecklistItem {
                title: "Build & MCP".into(),
                status: StepChecklistStatus::Done,
                elapsed_ms: Some(2_000),
                started_at_ms: None,
            },
        ];
        let spawned = vec![("job_59cc0bee".to_string(), 1usize)];
        assert!(clamp_steps_with_running_async_jobs(
            &mut steps,
            &spawned,
            &["job_59cc0bee".to_string()],
            9_000
        ));
        assert_eq!(steps[0].status, StepChecklistStatus::Done);
        assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
        assert_eq!(steps[1].started_at_ms, Some(9_000));

        // Khi job đã hoàn tất (không còn trong running_job_ids), bước được phép chốt Done.
        steps[1].status = StepChecklistStatus::Done;
        assert!(!clamp_steps_with_running_async_jobs(
            &mut steps,
            &spawned,
            &[],
            12_000
        ));
        assert_eq!(steps[1].status, StepChecklistStatus::Done);
    }

    #[tokio::test]
    async fn dynamic_tool_loop_exceeds_40_steps_and_trips_stagnation_breaker() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        // 1. Chạy 45 bước tool thành công -> vượt mốc 40 cũ, cuốn chiếu DOM tại mốc 45, xong ở bước 46.
        struct ProgressAdapter {
            step: AtomicUsize,
            existing_cids: Arc<Mutex<Vec<Option<String>>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for ProgressAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.step.fetch_add(1, Ordering::SeqCst);
                self.existing_cids
                    .lock()
                    .unwrap()
                    .push(input.existing_conversation_id);
                let raw = if n < 45 {
                    format!(
                        "[[RESP]]\n[[CALL]]{{\"name\":\"session_search\",\"arguments\":{{\"query\":\"step_{n}\"}}}}[[/CALL]]\n[[/RESP]]"
                    )
                } else {
                    "[[RESP]]Đã hoàn tất tác vụ dài 45 bước![[/RESP]]".to_string()
                };
                Ok(WebTextTurnOutput {
                    raw_response: raw,
                    conversation_id: Some(format!("gem_dyn_{}", n / 45)),
                    extraction_source: "mock".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-dynloop-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let seen_cids = Arc::new(Mutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(ProgressAdapter {
            step: AtomicUsize::new(0),
            existing_cids: Arc::clone(&seen_cids),
        }));
        let svc = AssistantService::new(&tmp, engine);
        let res = svc
            .run_text_chat_with_options(
                "dyn-thread-1",
                "Làm tác vụ dài 45 bước",
                AssistantChatOptions {
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("45 steps should finish cleanly");
        assert!(res.content.contains("45 bước"));
        assert_eq!(res.tool_events.len(), 45);
        // Sau bước 45 (index 44), DOM compaction gọi clear_remote_conversation_id -> bước 46 (index 45) mở chat mới (None).
        let cids = seen_cids.lock().unwrap().clone();
        assert_eq!(cids.len(), 46);
        assert_eq!(cids[45], None);

        // 2. Cầu dao chống lặp ngắt an toàn khi 6 lô lệnh lỗi liên tiếp (dù tham số khác nhau mỗi lần).
        struct FailingLoopAdapter {
            step: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for FailingLoopAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _s: &AcquiredSurfaceDescriptor,
                _input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let n = self.step.fetch_add(1, Ordering::SeqCst);
                Ok(WebTextTurnOutput {
                    raw_response: format!(
                        "[[RESP]]\n[[CALL]]{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"khong_ton_tai_{n}.rs\"}}}}[[/CALL]]\n[[/RESP]]"
                    ),
                    conversation_id: Some("gem_fail_loop".into()),
                    extraction_source: "mock".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp2 = std::env::temp_dir().join(format!("codex-hub-breaker-{}", Uuid::new_v4()));
        let profiles2 = ProfileStore::new(&tmp2);
        profiles2
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile2");
        let limits2 = LimitStore::new(&tmp2);
        let failover2 = ProfileFailoverCoordinator::new(
            profiles2,
            limits2.clone(),
            FailoverSettings::default(),
        );
        let engine2 = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover2,
            limits2,
            ModelCatalogStore::new(&tmp2),
            TelemetryStore::new(&tmp2),
            TurnEngineConfig::default(),
        ));
        engine2.register_text_provider(Arc::new(FailingLoopAdapter {
            step: AtomicUsize::new(0),
        }));
        let svc2 = AssistantService::new(&tmp2, engine2);
        let res2 = svc2
            .run_text_chat_with_options(
                "breaker-thread-1",
                "Đọc các file không tồn tại",
                AssistantChatOptions {
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("breaker returns checkpoint message");
        assert!(res2.content.contains("Cầu dao chống lặp"));
        assert_eq!(res2.tool_events.len(), 6);
        let msgs = svc2
            .store()
            .expect("store")
            .list_messages("assistant:breaker-thread-1", None, 10)
            .expect("msgs");
        let last_asst = msgs
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .expect("asst");
        let summary: Value =
            serde_json::from_str(last_asst.tool_summary.as_deref().expect("summary"))
                .expect("json");
        assert_eq!(
            summary.get("interrupted").and_then(Value::as_bool),
            Some(true)
        );

        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_dir_all(&tmp2);
    }

    #[test]
    fn session_search_reads_tool_summary_artifact_graph_and_before_cursor() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-search-graph-{}", Uuid::new_v4()));
        let store = Arc::new(AssistantStore::open(&tmp).expect("open"));
        store
            .upsert_thread(
                "assistant:sg1",
                "Đồ thị test",
                "desktop",
                "claude/auto",
                None,
            )
            .expect("upsert");
        let m1 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:sg1",
                role: "user",
                source: "desktop",
                content: "Kiểm tra engine.rs",
                tool_summary: None,
                attachments: &[],
                model: Some("claude/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m1");
        let m2 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:sg1",
                role: "assistant",
                source: "desktop",
                content: "Đã cập nhật điều phối xong",
                tool_summary: Some(
                    r#"{"version":2,"tools":[{"step":1,"toolName":"apply_patch","ok":true,"summary":"patched","target":"src/engine.rs"}],"changedFiles":["src/engine.rs"]}"#,
                ),
                attachments: &[],
                model: Some("claude/auto"),
                reasoning_effort: None,
                worked_ms: Some(900),
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m2");
        store
            .record_context_edges(
                "assistant:sg1",
                Some(m2.id),
                &[store::ContextEdgeInput {
                    edge_type: "MODIFIED_FILE",
                    target_key: "src/engine.rs",
                    detail: Some("patched"),
                }],
            )
            .expect("edges");

        let by_file = learning_tools::execute_session_search(
            &store,
            &json!({ "thread_id": "assistant:sg1", "file_path": "engine.rs" }),
        )
        .expect("file_path search");
        assert!(by_file.contains("Đã cập nhật điều phối xong"));
        assert!(by_file.contains("src/engine.rs"));

        let by_before = learning_tools::execute_session_search(
            &store,
            &json!({ "thread_id": "assistant:sg1", "before_message_id": m2.id, "limit": 5 }),
        )
        .expect("before search");
        assert!(by_before.contains(&format!("#{} user", m1.id)));
        assert!(by_before.contains("Kiểm tra engine.rs"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn run_text_chat_with_pre_cancelled_rx_aborts_before_writing_sqlite() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-precancel-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let svc = AssistantService::new(&tmp, engine);
        let (_tx, rx) = tokio::sync::watch::channel(true);

        let res = svc
            .run_text_chat_with_options(
                "precancel-test",
                "Không được ghi vào SQLite",
                AssistantChatOptions {
                    model_override: Some("gemini/auto"),
                    source: Some("telegram"),
                    cancel_rx: Some(rx),
                    ..AssistantChatOptions::default()
                },
            )
            .await;

        let err = res.expect_err("phải trả lỗi hủy sớm").to_string();
        assert!(
            err.to_lowercase().contains("đã bị hủy"),
            "thông báo lỗi không khớp: {err}"
        );
        let msgs = svc
            .store()
            .expect("store")
            .list_messages("assistant:precancel-test", None, 10)
            .expect("list");
        assert!(
            msgs.is_empty(),
            "không được ghi tin nhắn rác vào SQLite khi cancel_rx đã bật"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn view_image_injects_png_only_on_next_step_and_clears_afterward() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex as StdMutex;

        struct VisionRelayMockProvider {
            step: AtomicUsize,
            seen_image_counts: StdMutex<Vec<usize>>,
            img_path: String,
            txt_path: String,
        }

        #[async_trait::async_trait]
        impl WebTextTurnProvider for VisionRelayMockProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                let image_doc_count = input
                    .documents
                    .iter()
                    .filter(|d| d.mime_type.starts_with("image/"))
                    .count();
                if let Ok(mut g) = self.seen_image_counts.lock() {
                    g.push(image_doc_count);
                }
                let s = self.step.fetch_add(1, Ordering::SeqCst);
                let raw_response = match s {
                    0 => format!(
                        "[[RESP]]\n[[CALL]]{{\"name\":\"view_image\",\"arguments\":{{\"path\":\"{}\"}}}}[[/CALL]]\n[[/RESP]]",
                        self.img_path
                    ),
                    1 => format!(
                        "[[RESP]]\n[[CALL]]{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{}\"}}}}[[/CALL]]\n[[/RESP]]",
                        self.txt_path
                    ),
                    _ => "[[RESP]]Đã xem ảnh xong và không còn lặp ảnh ở bước sau.[[/RESP]]"
                        .to_string(),
                };
                Ok(WebTextTurnOutput {
                    raw_response,
                    conversation_id: Some("vision-conv-1".into()),
                    extraction_source: "dom-markdown".into(),
                    elapsed_ms: 1,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-vision-relay-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir tmp");
        let img = tmp.join("preview.png");
        fs::write(&img, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01").expect("write png");
        let txt = tmp.join("notes.txt");
        fs::write(&txt, "hello note\n").expect("write txt");

        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let provider = Arc::new(VisionRelayMockProvider {
            step: AtomicUsize::new(0),
            seen_image_counts: StdMutex::new(Vec::new()),
            img_path: img.display().to_string(),
            txt_path: txt.display().to_string(),
        });
        engine.register_text_provider(provider.clone());

        let svc = AssistantService::new(&tmp, engine);
        let mut cfg = svc.get_config().unwrap_or_default();
        cfg.default_model = "gemini/auto".into();
        cfg.codex_mcp_enabled = false;
        svc.save_config(&cfg).expect("save cfg");

        let res = svc
            .run_text_chat_with_options(
                "vision-relay-test",
                "Hãy xem ảnh preview.png giúp mình",
                AssistantChatOptions {
                    model_override: Some("gemini/auto"),
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("vision relay turn ok");
        assert!(res.content.contains("Đã xem ảnh xong"));
        let counts = provider
            .seen_image_counts
            .lock()
            .expect("lock counts")
            .clone();
        assert_eq!(
            counts,
            vec![0, 1, 0],
            "ảnh chỉ được đính kèm ở đúng bước ngay sau view_image"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn quote_ref_attachment_is_restored_into_prior_history_prefix() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-quote-hist-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let svc = AssistantService::new(&tmp, engine);
        let store = svc.store().expect("store");
        let tid = "assistant:quote-hist-test";
        svc.record_thread_with_source(tid, "Test Quote", "desktop", "gemini/auto", None);
        let quote_att = ChatAttachment {
            relative_path: "msg:1".into(),
            file_name: "Gemini".into(),
            kind: "quote_ref".into(),
            mime_type: "assistant".into(),
            caption: Some("Dùng SQLite WAL để tăng tốc độ ghi đồng thời.".into()),
            size_bytes: 47,
        };
        store
            .append_message(NewAssistantMessage {
                thread_id: tid,
                role: "user",
                source: "desktop",
                content: "Giải thích thêm điểm này giúp mình",
                tool_summary: None,
                attachments: &[quote_att],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append");
        let history = svc.load_thread_prior_history_with_limit(tid, 10);
        assert_eq!(history.len(), 1);
        assert!(history[0]
            .content
            .contains("[Trích dẫn đang phản hồi: \"Dùng SQLite WAL"));
        assert!(history[0]
            .content
            .contains("Giải thích thêm điểm này giúp mình"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn run_side_question_uses_smart_context_slice_ephemeral_and_keeps_main_thread_clean() {
        use std::sync::Mutex as StdMutex;
        struct SideCaptureProvider {
            captured: Arc<StdMutex<Vec<(String, bool)>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for SideCaptureProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.captured
                    .lock()
                    .unwrap()
                    .push((input.prompt, input.use_saved_chats));
                Ok(WebTextTurnOutput {
                    raw_response: "[[RESP]]Đây là giải thích cô đọng.[[/RESP]]".to_string(),
                    conversation_id: Some("ephemeral:gemini:s1:n1".to_string()),
                    extraction_source: "mock".to_string(),
                    elapsed_ms: 8,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-side-q-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                use_saved_chats: true,
                ..TurnEngineConfig::default()
            },
        ));
        let captured = Arc::new(StdMutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(SideCaptureProvider {
            captured: Arc::clone(&captured),
        }));
        let svc = AssistantService::new(&tmp, engine);
        let store = svc.store().expect("store");
        let tid = "assistant:main-thread-1";
        svc.record_thread_with_source(tid, "Kiến trúc Cache", "desktop", "gemini/auto", None);
        let m1 = store
            .append_message(NewAssistantMessage {
                thread_id: tid,
                role: "user",
                source: "desktop",
                content: "Mình đang chọn chiến lược cache cho gateway.",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m1");
        let m2 = store
            .append_message(NewAssistantMessage {
                thread_id: tid,
                role: "assistant",
                source: "desktop",
                content: "Nên dùng write-through kết hợp TTL ngắn để tránh lệch dữ liệu.",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m2");
        assert!(m1.id < m2.id);

        let res1 = svc
            .run_side_question(SideQuestionParams {
                turn_id: Some("side_t1".into()),
                thread_id: Some(tid),
                anchor_message_id: Some(m2.id),
                selected_text: "write-through",
                question: "write-through khác write-back thế nào?",
                model_override: Some("gemini/auto"),
                reasoning_effort: None,
                history: &[],
            })
            .await
            .expect("side q 1");
        assert!(res1.content.contains("giải thích cô đọng"));

        let hist = vec![
            SideQuestionTurn {
                role: "user".into(),
                content: "write-through khác write-back thế nào?".into(),
            },
            SideQuestionTurn {
                role: "assistant".into(),
                content: res1.content.clone(),
            },
        ];
        let res2 = svc
            .run_side_question(SideQuestionParams {
                turn_id: Some("side_t2".into()),
                thread_id: Some(tid),
                anchor_message_id: Some(m2.id),
                selected_text: "write-through",
                question: "Còn latency thì sao?",
                model_override: Some("gemini/auto"),
                reasoning_effort: None,
                history: &hist,
            })
            .await
            .expect("side q 2");
        assert!(res2.content.contains("giải thích cô đọng"));

        // Kiểm tra luồng chính không bị thêm tin nhắn nào.
        let main_msgs = store.list_messages(tid, None, 20).expect("list");
        assert_eq!(main_msgs.len(), 2);

        // Kiểm tra prompt gửi đi có context slice, ép ephemeral (`use_saved_chats == false`) và giữ multi-turn.
        let cap = captured.lock().unwrap().clone();
        assert_eq!(cap.len(), 2);
        assert!(!cap[0].1);
        assert!(cap[0].0.contains("write-through khác write-back thế nào?"));
        assert!(cap[0].0.contains("Đoạn mình đang bôi đen cần hỏi riêng"));
        assert!(cap[0].0.contains("Kiến trúc Cache"));
        assert!(cap[0].0.contains("chiến lược cache cho gateway"));
        assert!(!cap[1].1);
        assert!(cap[1].0.contains("Còn latency thì sao?"));
        assert!(cap[1].0.contains("Đây là giải thích cô đọng."));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn specialist_agents_isolate_two_tier_memory_and_delegate_via_ask_agent() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex as StdMutex;

        struct SpecialistDelegateProvider {
            step: AtomicUsize,
            prompts: Arc<StdMutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for SpecialistDelegateProvider {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.prompts.lock().unwrap().push(input.prompt);
                let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                    // Lượt 0: Tổng quản gọi ask_agent nhờ Kỹ sư
                    0 => "[[RESP]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"@kysu\",\"task\":\"Kiểm tra quy tắc Rust trong playbook riêng\"}}[[/CALL]]\n[[/RESP]]",
                    // Lượt 1: Kỹ sư xử lý subturn với bộ nhớ riêng của Kỹ sư
                    1 => "[[RESP]]Báo cáo Kỹ sư: Đã kiểm tra playbook Rust, cấm unwrap runtime.[[/RESP]]",
                    // Lượt 2: Tổng quản tổng hợp báo cáo cho người dùng
                    _ => "[[RESP]]Tổng quản đã nhận báo cáo từ Kỹ sư và hoàn tất.[[/RESP]]",
                };
                Ok(WebTextTurnOutput {
                    raw_response: raw.to_string(),
                    conversation_id: Some("conv_spec".to_string()),
                    extraction_source: "mock".to_string(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("codex-hub-specialists-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let prompts = Arc::new(StdMutex::new(Vec::new()));
        engine.register_text_provider(Arc::new(SpecialistDelegateProvider {
            step: AtomicUsize::new(0),
            prompts: prompts.clone(),
        }));
        let svc = AssistantService::new(&tmp, engine);
        let store = svc.store().expect("store");
        svc.agents()
            .upsert(UpsertAgentInput {
                id: Some("kysu".into()),
                name: "Kỹ sư".into(),
                icon: Some("terminal".into()),
                handle: Some("@kysu".into()),
                allow_exec: Some(true),
                allow_delegate: Some(true),
                ..Default::default()
            })
            .expect("create kysu");
        svc.agents()
            .upsert(UpsertAgentInput {
                id: Some("studio".into()),
                name: "Studio".into(),
                icon: Some("mic".into()),
                handle: Some("@studio".into()),
                allow_exec: Some(false),
                allow_delegate: Some(false),
                ..Default::default()
            })
            .expect("create studio");

        // Ghi bộ nhớ riêng cho Kỹ sư và Studio -> kiểm tra cô lập tuyệt đối khỏi nhau và khỏi Default.
        let kysu_mem = svc.memory_for_scope(Some("kysu")).expect("kysu mem");
        kysu_mem
            .add_entry(
                MemoryTab::Preferences,
                "Cấm tuyệt đối unwrap trên luồng runtime Rust",
                Some("rust"),
            )
            .expect("add kysu playbook");
        let studio_mem = svc.memory_for_scope(Some("studio")).expect("studio mem");
        studio_mem
            .add_entry(
                MemoryTab::Notes,
                "Kịch bản podcast mở đầu dưới 25 từ",
                Some("podcast"),
            )
            .expect("add studio note");
        store.sync_memory_index(true).expect("sync fts");

        let hits_kysu = store
            .search_memory_fts_scoped("unwrap podcast", Some("kysu"), None, None, 10)
            .expect("fts kysu");
        assert!(hits_kysu.iter().any(|h| h.content.contains("unwrap")));
        assert!(!hits_kysu.iter().any(|h| h.content.contains("podcast")));

        let hits_studio = store
            .search_memory_fts_scoped("unwrap podcast", Some("studio"), None, None, 10)
            .expect("fts studio");
        assert!(hits_studio.iter().any(|h| h.content.contains("podcast")));
        assert!(!hits_studio.iter().any(|h| h.content.contains("unwrap")));

        // Thực thi luồng Tổng quản -> ủy quyền ask_agent sang Kỹ sư.
        let out = svc
            .run_text_chat_with_options(
                "desk_main_delegate",
                "Nhờ kiểm tra quy tắc code Rust giúp mình",
                AssistantChatOptions {
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("delegate chat");
        assert_eq!(out.agent_id, "default");
        assert!(out.content.contains("Tổng quản đã nhận báo cáo"));

        // Đảm bảo subturn tạm thời không tạo thread rác trong SQLite.
        let threads = store.list_threads(None, None, 20);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].thread_id, "assistant:desk_main_delegate");
        assert_eq!(threads[0].agent_id.as_deref(), Some("default"));

        // Kiểm tra prompt lượt 0 (Tổng quản) KHÔNG bị nhiễu bởi playbook riêng của Kỹ sư,
        // nhưng prompt lượt 1 (subturn Kỹ sư) CÓ nạp playbook riêng của Kỹ sư và KHÔNG lộ ask_agent đệ quy.
        let captured = prompts.lock().unwrap().clone();
        assert_eq!(captured.len(), 3);
        assert!(!captured[0].contains("Cấm tuyệt đối unwrap"));
        assert!(captured[1].contains("Cấm tuyệt đối unwrap"));
        assert!(captured[2].contains("Báo cáo từ ⌘ Kỹ sư"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn ask_agent_background_returns_immediately_and_fans_in_report_to_parent_thread() {
        use std::sync::Mutex as StdMutex;

        struct BgDelegateAdapter {
            prompts: Arc<StdMutex<Vec<String>>>,
            callback_tx: tokio::sync::mpsc::UnboundedSender<String>,
        }
        #[async_trait::async_trait]
        impl WebTextTurnProvider for BgDelegateAdapter {
            fn provider_id(&self) -> ProviderId {
                ProviderId::Gemini
            }
            fn origin_url(&self) -> &'static str {
                "https://gemini.google.com"
            }
            async fn run_text_turn(
                &self,
                _surface: &AcquiredSurfaceDescriptor,
                input: WebTextTurnInput,
            ) -> Result<WebTextTurnOutput, HubError> {
                self.prompts.lock().unwrap().push(input.prompt.clone());
                let reply = if input.prompt.contains("ĐÃ HOÀN TẤT 2/2 JOB") {
                    let _ = self.callback_tx.send(input.prompt.clone());
                    "[[RESP]]Tổng kết đủ báo cáo từ cả Studio và Kỹ sư.[[/RESP]]"
                } else if input.prompt.contains("Lập dàn ý podcast")
                    && input.prompt.contains("Yêu cầu phối hợp nội bộ")
                {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    "[[RESP]]Dàn ý podcast 3 ý xong.[[/RESP]]"
                } else if input.prompt.contains("Kiểm tra kiến trúc module")
                    && input.prompt.contains("Yêu cầu phối hợp nội bộ")
                {
                    tokio::time::sleep(std::time::Duration::from_millis(45)).await;
                    "[[RESP]]Kiến trúc module ổn định.[[/RESP]]"
                } else if input.prompt.contains("Đã giao việc chạy nền cho") {
                    "[[RESP]]Đã giao việc chạy nền cho Studio và Kỹ sư, bạn cứ nhắn tiếp bình thường nhé.[[/RESP]]"
                } else {
                    "[[RESP]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"studio\",\"task\":\"Lập dàn ý podcast\",\"background\":true}}[[/CALL]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"kysu\",\"task\":\"Kiểm tra kiến trúc module\",\"background\":true}}[[/CALL]]\n[[/RESP]]"
                };
                Ok(WebTextTurnOutput {
                    raw_response: reply.to_string(),
                    conversation_id: Some("ephemeral:gemini:mock:bg_conv".to_string()),
                    extraction_source: "mock".to_string(),
                    elapsed_ms: 5,
                    timing: Default::default(),
                })
            }
        }

        let tmp = std::env::temp_dir().join(format!("hub_ask_bg_{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "p1", None)
            .expect("p1");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig {
                use_saved_chats: true,
                max_concurrent_turns_per_profile: 4,
                ..TurnEngineConfig::default()
            },
        ));
        let prompts = Arc::new(StdMutex::new(Vec::new()));
        let (cb_tx, mut cb_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        engine.register_text_provider(Arc::new(BgDelegateAdapter {
            prompts: Arc::clone(&prompts),
            callback_tx: cb_tx,
        }));

        let svc = AssistantService::new(&tmp, engine);
        let store = svc.store().expect("store");
        svc.agents()
            .upsert(UpsertAgentInput {
                id: Some("kysu".into()),
                name: "Kỹ sư".into(),
                icon: Some("terminal".into()),
                handle: Some("@kysu".into()),
                allow_exec: Some(true),
                allow_delegate: Some(true),
                ..Default::default()
            })
            .expect("create kysu");
        svc.agents()
            .upsert(UpsertAgentInput {
                id: Some("studio".into()),
                name: "Studio".into(),
                icon: Some("mic".into()),
                handle: Some("@studio".into()),
                allow_exec: Some(false),
                allow_delegate: Some(false),
                ..Default::default()
            })
            .expect("create studio");

        let out = svc
            .run_text_chat_with_options(
                "desk_bg_delegate",
                "Nhờ giao việc nền song song cho Studio và Kỹ sư",
                AssistantChatOptions {
                    source: Some("desktop"),
                    ..AssistantChatOptions::default()
                },
            )
            .await
            .expect("turn 1 ok");
        assert!(out.content.contains("Đã giao việc chạy nền"));

        // Chờ callback fan-in tự động gom đủ 2 báo cáo chuyên gia và đánh thức lại luồng cha đúng 1 lần.
        let cb_prompt = tokio::time::timeout(std::time::Duration::from_secs(5), cb_rx.recv())
            .await
            .unwrap_or_else(|_| {
                let ps = prompts.lock().unwrap().clone();
                let js = svc.async_jobs.list(Some("assistant:desk_bg_delegate"));
                panic!(
                    "callback timeout; jobs={:?}; prompts_len={}; last_prompt={:?}",
                    js.iter()
                        .map(|j| (j.id.clone(), j.status.as_label(), j.output_tail.clone()))
                        .collect::<Vec<_>>(),
                    ps.len(),
                    ps.last().map(|s| s.chars().take(260).collect::<String>())
                );
            })
            .expect("callback prompt");
        assert!(cb_prompt.contains("Dàn ý podcast 3 ý xong."));
        assert!(cb_prompt.contains("Kiến trúc module ổn định."));
        assert!(cb_prompt.contains("### Chuyên gia nền `agent_"));

        let jobs = svc.async_jobs.list(Some("assistant:desk_bg_delegate"));
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|j| j.status == AsyncJobStatus::Completed));

        // Đợi ngắn cho callback lưu message tổng kết vào SQLite.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let msgs = store
            .list_messages("assistant:desk_bg_delegate", None, 20)
            .expect("list msgs");
        assert!(msgs
            .iter()
            .any(|m| m.source == "async_job" && m.content.contains("Tổng kết đủ báo cáo")));

        let _ = fs::remove_dir_all(&tmp);
    }
}
