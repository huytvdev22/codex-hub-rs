//! Logic thuần (stateless/pure) của khung xử lý tác vụ dài 10 bất biến (`INV-01` -> `INV-10`):
//! checklist & đo thời gian từng bước, checkpoint/resume, task anchor động, kiểm chứng trước khi xong,
//! định dạng `tool_summary` / `ContextEdge`, và rút gọn nhãn công cụ hiển thị UI.

use crate::learning_tools;
use crate::local_tools;
use crate::media_inbox::ChatAttachment;
use crate::store::AssistantMessageRecord;
use crate::tool_output_store::{format_saved_tool_outputs_section, SavedToolOutputRef};
use crate::types::ToolExecutionRecord;
use crate::workspace_env::clip_chars;
use hub_protocol::{
    parse_step_note_content, ParsedStepNote, StepChecklistItem, StepChecklistStatus,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) const MAX_CRON_ASSISTANT_TOOL_STEPS: usize = 35;
pub(crate) const MAX_INTERACTIVE_SAFETY_STEPS: usize = 250;
pub(crate) const MAX_CONSECUTIVE_FAILED_BATCHES: u8 = 6;
pub(crate) const STAGNATION_WARN_CYCLES: u8 = 4;
pub(crate) const MAX_STAGNANT_EDIT_FAIL_CYCLES: u8 = 6;
pub(crate) const DOM_COMPACTION_STEP_INTERVAL: usize = 45;
pub(crate) const ORIGINAL_GOAL_MAX_CHARS: usize = 4_000;
pub(crate) const LAST_TOOL_OUTPUT_MAX_CHARS: usize = 3_200;
pub(crate) const TOOL_TARGET_MAX_CHARS: usize = 140;

#[derive(Debug, Clone, Copy)]
pub(crate) struct CheckpointMeta<'a> {
    pub(crate) interrupted: bool,
    pub(crate) original_goal: Option<&'a str>,
    pub(crate) last_tool_output: Option<&'a str>,
    pub(crate) saved_tool_outputs: &'a [SavedToolOutputRef],
}

#[derive(Default)]
pub(crate) struct AsyncLinkMeta<'a> {
    pub(crate) turn_id: Option<&'a str>,
    pub(crate) waiting_async_jobs: &'a [String],
    pub(crate) origin_turn_id: Option<&'a str>,
    pub(crate) origin_message_id: Option<i64>,
    pub(crate) async_job_ids: &'a [String],
}

impl AsyncLinkMeta<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.waiting_async_jobs.is_empty()
            && self.origin_turn_id.is_none()
            && self.origin_message_id.is_none()
            && self.async_job_ids.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedCheckpoint {
    pub(crate) original_goal: Option<String>,
    pub(crate) steps: Vec<StepChecklistItem>,
    pub(crate) last_tool_output: Option<String>,
    pub(crate) saved_tool_outputs: Vec<SavedToolOutputRef>,
}

pub(crate) fn build_fallback_steps_from_focus_trail(
    focus_trail: &[String],
) -> Vec<StepChecklistItem> {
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

pub(crate) fn current_checklist_step_index(steps: &[StepChecklistItem]) -> Option<usize> {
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

pub(crate) fn reconcile_step_timings(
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

pub(crate) fn is_async_exec_status_call(bare_name: &str, args: &Value) -> bool {
    if !bare_name.eq_ignore_ascii_case("async_exec") {
        return false;
    }
    args.get("action")
        .and_then(Value::as_str)
        .is_some_and(|a| a.trim().eq_ignore_ascii_case("status"))
}

pub(crate) fn extract_started_async_job_id(output: &str) -> Option<String> {
    const PREFIX: &str = "Đã khởi chạy tác vụ nền `";
    let rest = output.split_once(PREFIX)?.1;
    let job_id = rest.split_once('`')?.0.trim();
    if job_id.is_empty() {
        None
    } else {
        Some(job_id.to_string())
    }
}

pub(crate) fn clamp_steps_with_running_async_jobs(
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

pub(crate) fn finalize_step_timings(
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

pub(crate) fn is_resume_prompt(text: &str) -> bool {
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

pub(crate) fn is_complex_task_prompt(text: &str) -> bool {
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

pub(crate) fn is_code_edit_tool(bare_name: &str) -> bool {
    matches!(
        bare_name.to_ascii_lowercase().as_str(),
        "apply_patch" | "edit_file" | "write_file" | "patch_file"
    )
}

pub(crate) fn step_requires_tool_action(title: &str) -> bool {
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

pub(crate) fn is_verification_command(bare_name: &str, args: &Value) -> bool {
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

pub(crate) fn extract_latest_interrupted_checkpoint(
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
    let saved_tool_outputs: Vec<SavedToolOutputRef> = obj
        .get("savedToolOutputs")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Some(LoadedCheckpoint {
        steps,
        original_goal,
        last_tool_output,
        saved_tool_outputs,
    })
}

/// Quét các tin nhắn `assistant` gần nhất (từ mới -> cũ) để lấy các `savedToolOutputs` còn tồn tại thật trên đĩa
/// (tự động bỏ qua file đã bị dọn hết TTL 7 ngày). Trả về theo thứ tự cũ -> mới, khử trùng theo `path`.
pub(crate) fn extract_recent_saved_tool_outputs_from_messages(
    messages: &[AssistantMessageRecord],
    max_items: usize,
) -> Vec<SavedToolOutputRef> {
    if max_items == 0 {
        return Vec::new();
    }
    let mut picked: Vec<SavedToolOutputRef> = Vec::new();
    let mut seen_paths = BTreeSet::new();
    for msg in messages.iter().rev() {
        if msg.role != "assistant" {
            continue;
        }
        let Some(raw) = msg.tool_summary.as_deref() else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let Some(items) = val
            .get("savedToolOutputs")
            .cloned()
            .and_then(|v| serde_json::from_value::<Vec<SavedToolOutputRef>>(v).ok())
        else {
            continue;
        };
        for item in items.into_iter().rev() {
            let p = item.path.trim();
            if p.is_empty() || !seen_paths.insert(p.to_string()) {
                continue;
            }
            if Path::new(p).is_file() {
                picked.push(item);
                if picked.len() >= max_items {
                    picked.reverse();
                    return picked;
                }
            }
        }
    }
    picked.reverse();
    picked
}

pub(crate) struct TaskAnchorInput<'a> {
    pub(crate) original_goal: &'a str,
    pub(crate) active_steps: &'a [StepChecklistItem],
    pub(crate) is_complex_without_checklist: bool,
    pub(crate) consecutive_failed_batches: u8,
    pub(crate) stagnant_edit_fail_cycles: u8,
    pub(crate) last_edit_targets: &'a BTreeSet<String>,
    pub(crate) resume_git_ground_truth: Option<&'a str>,
    pub(crate) resume_last_tool_output: Option<&'a str>,
    pub(crate) resume_saved_tool_outputs: &'a [SavedToolOutputRef],
}

pub(crate) fn build_dynamic_task_anchor(input: TaskAnchorInput<'_>) -> String {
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
    if let Some(saved_sec) =
        format_saved_tool_outputs_section(input.resume_saved_tool_outputs, 12, 1_200)
    {
        lines.push(format!("\n{saved_sec}"));
    }
    lines.join("\n")
}

/// Bổ sung danh sách tệp vừa đọc/sửa trong lượt đang chạy và mục lục output động (Tầng B)
/// vào `handoff_context_summary` để profile dự phòng biết chính xác tiến độ chưa ghi xuống SQLite.
pub(crate) fn merge_in_flight_handoff_summary(
    base_summary: Option<&str>,
    tool_events: &[ToolExecutionRecord],
    saved_outputs: &[SavedToolOutputRef],
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(base) = base_summary.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(base.to_string());
    }

    let mut read_files: Vec<String> = Vec::new();
    let mut modified_files: Vec<String> = Vec::new();
    for ev in tool_events {
        let lower = ev.tool_name.to_ascii_lowercase();
        let Some(target) = ev
            .target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if lower == "read_file" {
            if !read_files.iter().any(|x| x == target) && read_files.len() < 24 {
                read_files.push(target.to_string());
            }
        } else if is_code_edit_tool(&lower)
            && !modified_files.iter().any(|x| x == target)
            && modified_files.len() < 16
        {
            modified_files.push(target.to_string());
        }
    }

    let mut in_flight_lines = Vec::new();
    if !read_files.is_empty() {
        in_flight_lines.push(format!(
            "- File đã đọc trong lượt này ({} file): {}",
            read_files.len(),
            read_files.join(", ")
        ));
    }
    if !modified_files.is_empty() {
        in_flight_lines.push(format!(
            "- File đã sửa trong lượt này: {}",
            modified_files.join(", ")
        ));
    }
    if let Some(saved_sec) = format_saved_tool_outputs_section(saved_outputs, 12, 800) {
        in_flight_lines.push(saved_sec);
    }
    if !in_flight_lines.is_empty() {
        sections.push(format!(
            "[TIẾN ĐỘ TRONG LƯỢT HIỆN TẠI]\n{}",
            in_flight_lines.join("\n")
        ));
    }

    if sections.is_empty() {
        None
    } else {
        Some(clip_chars(&sections.join("\n"), 1_600))
    }
}

pub(crate) fn extract_context_edges_from_tool_events(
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

pub(crate) fn format_tool_batch_summary_for_history(tools: &[ToolExecutionRecord]) -> String {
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

pub(crate) fn build_tool_summary_json(
    steps: &[StepChecklistItem],
    tools: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
    checkpoint: Option<CheckpointMeta<'_>>,
) -> Option<String> {
    build_tool_summary_json_with_async_meta(
        steps,
        tools,
        changed_files,
        checkpoint,
        None,
        checkpoint.map(|c| c.saved_tool_outputs).unwrap_or(&[]),
    )
}

/// Tạo `tool_summary` JSON đánh dấu lượt lỗi ở `step == 0` (không set `interrupted: true`
/// để không hiển thị nhầm thanh checkpoint resume và luôn bị lọc khỏi ngữ cảnh gửi AI).
pub fn build_turn_error_summary_json(error_message: &str) -> String {
    json!({
        "version": 2,
        "turnError": true,
        "errorMessage": clip_chars(error_message.trim(), 800),
    })
    .to_string()
}

/// Kiểm tra một `tool_summary` có phải bản ghi lỗi lượt chạy (`turnError: true`) hay không.
pub fn is_turn_error_summary(tool_summary_raw: Option<&str>) -> bool {
    let Some(raw) = tool_summary_raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("turnError").and_then(Value::as_bool))
        .unwrap_or(false)
}

pub(crate) fn build_tool_summary_json_with_async_meta(
    steps: &[StepChecklistItem],
    tools: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
    checkpoint: Option<CheckpointMeta<'_>>,
    async_meta: Option<AsyncLinkMeta<'_>>,
    saved_tool_outputs: &[SavedToolOutputRef],
) -> Option<String> {
    let is_interrupted = checkpoint.is_some_and(|c| c.interrupted);
    let has_async_meta = async_meta.as_ref().is_some_and(|m| !m.is_empty());
    let has_saved_outputs = !saved_tool_outputs.is_empty();
    if steps.is_empty()
        && tools.is_empty()
        && changed_files.is_none()
        && !is_interrupted
        && !has_async_meta
        && !has_saved_outputs
    {
        return None;
    }
    if is_interrupted || has_async_meta || has_saved_outputs {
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
        if has_saved_outputs {
            obj.insert("savedToolOutputs".to_string(), json!(saved_tool_outputs));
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

/// Xây dựng bản tóm tắt quote đính kèm trong tin nhắn user để giữ ngữ cảnh khi handoff model.
pub(crate) fn format_user_quote_prefix(attachments: &[ChatAttachment]) -> Option<String> {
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

pub(crate) fn parse_exec_command_failed(output: &str) -> bool {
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

pub(crate) fn short_single_line(raw: &str, max_chars: usize) -> String {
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

pub(crate) fn extract_patch_target(raw: &str) -> Option<String> {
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

pub(crate) fn non_empty_arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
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

pub(crate) fn extract_tool_target(bare_name: &str, args: &Value) -> Option<String> {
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

pub(crate) fn describe_tool_focus(bare_name: &str, args: &Value) -> String {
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
