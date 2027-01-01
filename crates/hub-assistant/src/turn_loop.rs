//! Vòng lặp Agentic cốt lõi của `hub-assistant`:
//! chuẩn bị ngữ cảnh/payload, thực thi vòng lặp đa bước (gọi `tool_dispatch`),
//! kiểm chứng trước khi xong (`INV-08`), cầu dao chống lặp (`INV-10`),
//! fallback text-only và lưu checkpoint/SQLite/ContextEdge.

use crate::agents::{default_specialist_agents, AgentProfile};
use crate::harness::{
    build_dynamic_task_anchor, build_fallback_steps_from_focus_trail, build_tool_summary_json,
    build_tool_summary_json_with_async_meta, build_turn_error_summary_json,
    clamp_steps_with_running_async_jobs, describe_tool_focus,
    extract_context_edges_from_tool_events, extract_latest_interrupted_checkpoint,
    extract_recent_saved_tool_outputs_from_messages, finalize_step_timings,
    format_tool_batch_summary_for_history, format_user_quote_prefix, is_code_edit_tool,
    is_complex_task_prompt, is_resume_prompt, is_turn_error_summary, is_verification_command,
    merge_in_flight_handoff_summary, reconcile_step_timings, step_requires_tool_action,
    AsyncLinkMeta, CheckpointMeta, TaskAnchorInput, DOM_COMPACTION_STEP_INTERVAL,
    MAX_CONSECUTIVE_FAILED_BATCHES, MAX_CRON_ASSISTANT_TOOL_STEPS, MAX_INTERACTIVE_SAFETY_STEPS,
    MAX_STAGNANT_EDIT_FAIL_CYCLES, ORIGINAL_GOAL_MAX_CHARS, STAGNATION_WARN_CYCLES,
};
use crate::learning_tools;
use crate::local_tools;
use crate::mcp_runtime::{BuiltinToolProvider, McpToolCatalog};
use crate::memory::MemoryFilesStore;
use crate::self_tools;
use crate::store::{AssistantMessageRecord, AssistantStore, ContextEdgeInput, NewAssistantMessage};
use crate::system_tools;
use crate::tool_dispatch::{ToolDispatchContext, ToolLoopState};
use crate::tool_output_store::{
    format_saved_tool_outputs_section, prune_expired_tool_outputs, save_dynamic_tool_output,
    SavedToolOutputRef,
};
use crate::types::{
    ActiveAssistantTurnSnapshot, ActiveTurnGuard, AssistantChatOptions, AssistantChatResult,
    AssistantRealtimeEvent, AssistantTurnEvent, ToolExecutionRecord,
};
use crate::workspace_env::{
    capture_workspace_git_snapshot, clip_chars, collect_git_context_summary,
    collect_git_ground_truth_for_resume, detect_local_script_runtimes_note,
    diff_workspace_git_snapshots, format_vn_datetime_now, local_os_label, unix_now_ms,
};
use crate::AssistantService;
use hub_core::{
    HubError, NormalizedApprovalMechanism, NormalizedPermissionContext, NormalizedSandboxMode,
    NormalizedTurn, NormalizedTurnRole,
};
use hub_protocol::{
    CodexPayloadNormalizer, StepChecklistItem, StepChecklistStatus, StrictWebToolCall,
};
use hub_turn_engine::{
    TurnClientType, TurnExecutionOptions, TurnExecutionRequest, TurnOutcome, TurnStatusEvent,
};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

struct StagnationTracker {
    consecutive_failed_batches: u8,
    stagnant_edit_fail_cycles: u8,
    last_edit_targets: BTreeSet<String>,
    last_done_step_count: usize,
}

impl StagnationTracker {
    fn new(initial_steps: &[StepChecklistItem]) -> Self {
        let last_done_step_count = initial_steps
            .iter()
            .filter(|s| s.status == StepChecklistStatus::Done)
            .count();
        Self {
            consecutive_failed_batches: 0,
            stagnant_edit_fail_cycles: 0,
            last_edit_targets: BTreeSet::new(),
            last_done_step_count,
        }
    }

    /// Cập nhật bộ đếm chống lặp sau 1 batch tool và trả về lý do tạm dừng nếu chạm cầu dao (`INV-10`).
    fn evaluate(
        &mut self,
        batch_any_ok: bool,
        batch_any_fail: bool,
        active_steps: &[StepChecklistItem],
        batch_records: &[ToolExecutionRecord],
        calls: &[StrictWebToolCall],
    ) -> Option<String> {
        if batch_any_ok {
            self.consecutive_failed_batches = 0;
        } else if batch_any_fail {
            self.consecutive_failed_batches = self.consecutive_failed_batches.saturating_add(1);
        }

        let done_step_count = active_steps
            .iter()
            .filter(|s| s.status == StepChecklistStatus::Done)
            .count();
        let made_checklist_progress = done_step_count > self.last_done_step_count;
        self.last_done_step_count = done_step_count;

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
            self.stagnant_edit_fail_cycles = 0;
            self.last_edit_targets.clear();
        } else if !batch_edit_targets.is_empty() {
            if !self.last_edit_targets.is_empty()
                && batch_edit_targets.is_subset(&self.last_edit_targets)
                && !batch_read_or_search_ok
            {
                self.stagnant_edit_fail_cycles = self.stagnant_edit_fail_cycles.saturating_add(1);
            } else {
                self.stagnant_edit_fail_cycles = 0;
            }
            self.last_edit_targets = batch_edit_targets;
        } else if batch_any_fail && !batch_read_or_search_ok {
            self.stagnant_edit_fail_cycles = self.stagnant_edit_fail_cycles.saturating_add(1);
        }

        if self.consecutive_failed_batches >= MAX_CONSECUTIVE_FAILED_BATCHES {
            return Some(format!(
                "phát hiện {} lô gọi công cụ liên tiếp thất bại",
                self.consecutive_failed_batches
            ));
        }
        if self.stagnant_edit_fail_cycles >= MAX_STAGNANT_EDIT_FAIL_CYCLES {
            let tgt_desc = if self.last_edit_targets.is_empty() {
                "cùng một bước xử lý".to_string()
            } else {
                self.last_edit_targets
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Some(format!(
                "phát hiện vòng lặp dậm chân tại chỗ ({} chu kỳ trên {tgt_desc})",
                self.stagnant_edit_fail_cycles
            ));
        }
        None
    }
}

struct TurnMetrics {
    started: Instant,
    input_tokens: u64,
    output_tokens: u64,
    generation_ms: u64,
}

impl TurnMetrics {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            input_tokens: 0,
            output_tokens: 0,
            generation_ms: 0,
        }
    }

    fn add(&mut self, input: u64, output: u64, gen_ms: u64) {
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.generation_ms = self.generation_ms.saturating_add(gen_ms);
    }
}

struct TurnPersistMeta<'a> {
    scoped_thread_id: &'a str,
    source_label: &'a str,
    turn_id: &'a str,
    model: &'a str,
    effort_opt: Option<&'a str>,
    original_goal: &'a str,
    workspace: &'a Path,
    git_snap_before: Option<&'a HashMap<String, String>>,
    step_phase_started_ms: u64,
    ephemeral_subturn: bool,
    origin_turn_id: Option<&'a str>,
    origin_message_id: Option<i64>,
    async_job_ids: &'a [String],
}

fn record_context_edges_for_message(
    store: &AssistantStore,
    scoped_thread_id: &str,
    message_id: Option<i64>,
    tool_events: &[ToolExecutionRecord],
    changed_files: Option<&[String]>,
) {
    let raw_edges = extract_context_edges_from_tool_events(tool_events, changed_files);
    if raw_edges.is_empty() {
        return;
    }
    let edge_refs: Vec<ContextEdgeInput<'_>> = raw_edges
        .iter()
        .map(|(et, tk, dt)| ContextEdgeInput {
            edge_type: et.as_str(),
            target_key: tk.as_str(),
            detail: dt.as_deref(),
        })
        .collect();
    let _ = store.record_context_edges(scoped_thread_id, message_id, &edge_refs);
}

fn build_verification_nudge_if_needed(
    active_steps: &[StepChecklistItem],
    has_unverified_code_edits: bool,
    ever_edited_code: bool,
) -> Option<String> {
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
        let reason = if has_unverified_code_edits {
            "bạn đã chỉnh sửa mã nguồn nhưng chưa chạy lệnh kiểm chứng (build/test/typecheck) thành công"
        } else {
            "checklist vẫn còn từ 2 bước đang chờ chưa hoàn tất"
        };
        return Some(format!(
            "Khoan đã hoàn tất nhé — {reason}. Bạn giúp mình kiểm tra/chạy lệnh build hoặc test để xác nhận thực tế (hoặc hoàn tất các mục còn lại trong `[[STEP]]`) rồi mới chốt câu trả lời cuối cùng nha. Nhớ bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]`."
        ));
    }
    None
}

fn build_turn_tools_json(
    enable_tools_mode: bool,
    effective_allow_exec: bool,
    has_deferred: bool,
    learning_tool_schemas: &[Value],
    catalog: &McpToolCatalog,
) -> Vec<Value> {
    if !enable_tools_mode {
        return Vec::new();
    }
    let mut list = local_tools::build_local_tool_schemas(effective_allow_exec, has_deferred);
    list.extend(learning_tool_schemas.iter().cloned());
    list.extend(catalog.tools_json.iter().cloned());
    list
}

fn is_cancel_error_text(err_lower: &str) -> bool {
    err_lower.contains("cancel")
        || err_lower.contains("đã hủy")
        || err_lower.contains("bị hủy")
        || err_lower.contains("đã dừng")
}

fn session_changed_files_from_snapshot(
    git_snap_before: Option<&HashMap<String, String>>,
    workspace: &Path,
    has_tool_events: bool,
) -> Option<Vec<String>> {
    if !has_tool_events {
        return None;
    }
    git_snap_before.and_then(|before| {
        capture_workspace_git_snapshot(workspace)
            .map(|after| diff_workspace_git_snapshots(before, &after))
    })
}

struct StepUpdateContext<'a> {
    step_note: Option<&'a str>,
    commentary: Option<&'a str>,
    calls: &'a [StrictWebToolCall],
    running_now: &'a [String],
    progress_tx: Option<&'a tokio::sync::mpsc::UnboundedSender<AssistantTurnEvent>>,
}

fn apply_step_updates_and_emit(
    tool_state: &mut ToolLoopState,
    ctx: StepUpdateContext<'_>,
    step_phase_started_ms: &mut u64,
    focus_trail: &mut Vec<String>,
    turn_guard: &ActiveTurnGuard,
) {
    let mut emitted_focus = false;
    let prev_steps = tool_state.active_steps.clone();
    let (steps_changed, focus_opt) = crate::apply_step_note_with_commentary_fallback(
        &mut tool_state.active_steps,
        ctx.step_note,
        ctx.commentary,
    );
    if steps_changed {
        let step_now_ms = unix_now_ms();
        clamp_steps_with_running_async_jobs(
            &mut tool_state.active_steps,
            &tool_state.spawned_async_job_steps,
            ctx.running_now,
            step_now_ms,
        );
        reconcile_step_timings(
            &prev_steps,
            &mut tool_state.active_steps,
            step_phase_started_ms,
            step_now_ms,
        );
        if prev_steps.is_empty() && !tool_state.active_steps.is_empty() {
            for ev in tool_state.tool_events.iter_mut() {
                if ev.checklist_step_index.is_none() {
                    ev.checklist_step_index = Some(0);
                }
            }
        }
        turn_guard.update_steps(tool_state.active_steps.clone());
    }
    if let Some(text) = focus_opt {
        emitted_focus = true;
        if focus_trail.len() < 20 && !focus_trail.iter().any(|existing| existing == &text) {
            focus_trail.push(text.clone());
        }
        turn_guard.update_focus(&text);
        if let Some(tx) = ctx.progress_tx {
            let _ = tx.send(AssistantTurnEvent::FocusUpdated { text });
        }
    }
    if steps_changed {
        if let Some(tx) = ctx.progress_tx {
            let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                steps: tool_state.active_steps.clone(),
            });
        }
    }
    if !emitted_focus {
        if let Some(first_call) = ctx.calls.first() {
            let bare_first = first_call
                .name
                .trim()
                .strip_prefix("functions.")
                .unwrap_or(first_call.name.trim());
            let fallback_focus = describe_tool_focus(bare_first, &first_call.arguments);
            turn_guard.update_focus(&fallback_focus);
            if let Some(tx) = ctx.progress_tx {
                let _ = tx.send(AssistantTurnEvent::FocusUpdated {
                    text: fallback_focus,
                });
            }
        }
    }
}

impl AssistantService {
    pub(crate) fn delegate_sub_key(parent_thread_id: &str, peer_id: &str) -> String {
        // Băm FNV-1a 64-bit ổn định theo thread cha để giữ mạch tab Temporary giữa nhiều lần gọi `ask_agent` trong cùng 1 phiên.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in parent_thread_id.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("delegate_{hash:016x}_{peer_id}")
    }

    /// Nạp lịch sử hội thoại đã lưu trong SQLite (chạy trước khi ghi tin nhắn user hiện tại).
    /// Giữ luôn tin User #1 nếu vượt cửa sổ phân trang và nối kèm tóm tắt kỹ thuật từ `tool_summary`.
    #[cfg(test)]
    pub(crate) fn load_thread_prior_history(&self, scoped_thread_id: &str) -> Vec<NormalizedTurn> {
        self.load_thread_prior_history_with_limit(scoped_thread_id, 200)
    }

    pub(crate) fn load_thread_prior_history_with_limit(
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
                if rec.role == "assistant" && is_turn_error_summary(rec.tool_summary.as_deref()) {
                    return None;
                }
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

    pub(crate) fn build_thread_handoff_graph_summary(
        &self,
        scoped_thread_id: &str,
    ) -> Option<String> {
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
        let mut recent_saved = store
            .list_messages(scoped_thread_id, None, 12)
            .map(|msgs| extract_recent_saved_tool_outputs_from_messages(&msgs, 10))
            .unwrap_or_default();
        if recent_saved.is_empty() && chain.len() > 1 {
            if let Ok(parent_msgs) = store.list_messages(&chain[1].thread_id, None, 8) {
                recent_saved = extract_recent_saved_tool_outputs_from_messages(&parent_msgs, 10);
            }
        }
        if let Some(saved_sec) = format_saved_tool_outputs_section(&recent_saved, 10, 700) {
            lines.push(saved_sec);
        }
        Some(clip_chars(&lines.join("\n"), 1_500))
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
        // --- Pha 1: Chuẩn bị agent, workspace, MCP/skills catalog, history & ActiveTurnGuard ---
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
        let resolved_project_workspace = self
            .resolve_turn_project_workspace(&scoped_thread_id, opts.workspace_override.as_ref());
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
                let mut stt_hints: Vec<String> = Vec::new();
                if let Some(pname) = active_project_name.as_deref() {
                    if !pname.trim().is_empty() {
                        stt_hints.push(pname.trim().to_string());
                    }
                }
                if let Some(root) = active_project_root.as_deref() {
                    if let Ok(entries) = std::fs::read_dir(root) {
                        for entry in entries.flatten().take(24) {
                            if let Some(name) = entry.file_name().to_str() {
                                if !name.starts_with('.') {
                                    stt_hints.push(name.to_string());
                                }
                            }
                        }
                    }
                }
                stt_hints.push(active_agent.name.clone());
                stt_hints.push(active_agent.handle.trim_start_matches('@').to_string());
                for sk in self
                    .skills()
                    .scan_skills_with_project(active_project_root.as_deref())
                    .map(|snap| snap.skills)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| s.enabled)
                    .take(16)
                {
                    stt_hints.push(sk.name);
                }
                stt_hints.truncate(60);
                active_builtins.push(Arc::new(
                    system_tools::HubMediaBuiltinTools::new(
                        &self.hub_home,
                        self.engine.clone(),
                        opts.progress_tx.clone(),
                    )
                    .with_stt_and_hints(self.stt_provider(), stt_hints),
                ));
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
        self.restore_persisted_unlocked_tools(chat_key, &scoped_thread_id, &mut mcp_catalog)
            .await;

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

        let initial_tools_json = build_turn_tools_json(
            enable_tools_mode,
            effective_allow_exec,
            has_deferred,
            &learning_tool_schemas,
            &mcp_catalog,
        );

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
        let mut initial_saved_tool_outputs: Vec<SavedToolOutputRef> = loaded_checkpoint
            .as_ref()
            .map(|cp| cp.saved_tool_outputs.clone())
            .unwrap_or_default();
        for seeded in &opts.seed_saved_tool_outputs {
            if !initial_saved_tool_outputs
                .iter()
                .any(|x| x.path == seeded.path)
            {
                initial_saved_tool_outputs.push(seeded.clone());
            }
        }
        let base_handoff_context_summary = normalized.handoff_context_summary.clone();
        prune_expired_tool_outputs(&self.hub_home, unix_now_ms());
        let is_complex_task = is_complex_task_prompt(&original_goal);
        let turn_started_wall_ms = unix_now_ms();
        let mut step_phase_started_ms = turn_started_wall_ms;
        let mut initial_steps: Vec<StepChecklistItem> = opts
            .continuation_steps
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| loaded_checkpoint.as_ref().map(|cp| cp.steps.clone()))
            .unwrap_or_default();
        for item in &mut initial_steps {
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
                    steps: initial_steps.clone(),
                    tools: Vec::new(),
                    running_tool: None,
                    attachments: Vec::new(),
                },
                user_message_record,
            )
        };
        if !initial_steps.is_empty() {
            if let Some(tx) = &opts.progress_tx {
                let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                    steps: initial_steps.clone(),
                });
            }
        }

        // --- Pha 2: Vòng lặp Agentic + Verification Gate + Stagnation Breaker ---
        let mut metrics = TurnMetrics::new();
        let mut stagnation = StagnationTracker::new(&initial_steps);
        let mut tool_state = ToolLoopState {
            mcp_catalog,
            tool_call_counts: HashMap::new(),
            active_steps: initial_steps,
            tool_events: Vec::new(),
            spawned_async_job_steps: Vec::new(),
            collected_assistant_atts: Vec::new(),
            last_tool_output_raw: None,
            has_unverified_code_edits: false,
            ever_edited_code: false,
            saved_tool_outputs: initial_saved_tool_outputs,
        };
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
        let mut focus_trail: Vec<String> = Vec::new();
        let mut did_verification_nudge = false;
        let mut hit_step_cap = false;
        let git_snap_before = if is_project_workspace {
            capture_workspace_git_snapshot(&workspace)
        } else {
            None
        };

        for step in 0..max_mcp_steps {
            let should_attach_anchor = !is_text_only
                && (step >= 1
                    || !tool_state.active_steps.is_empty()
                    || (is_complex_task && step >= 1 && tool_state.active_steps.is_empty())
                    || stagnation.consecutive_failed_batches >= 3
                    || stagnation.stagnant_edit_fail_cycles >= STAGNATION_WARN_CYCLES
                    || (step == 0 && loaded_checkpoint.is_some())
                    || (step == 0 && continuation_goal_opt.is_some()));
            current_normalized.task_anchor = if should_attach_anchor {
                Some(build_dynamic_task_anchor(TaskAnchorInput {
                    original_goal: &original_goal,
                    active_steps: &tool_state.active_steps,
                    is_complex_without_checklist: is_complex_task
                        && tool_state.active_steps.is_empty(),
                    consecutive_failed_batches: stagnation.consecutive_failed_batches,
                    stagnant_edit_fail_cycles: stagnation.stagnant_edit_fail_cycles,
                    last_edit_targets: &stagnation.last_edit_targets,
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
                    resume_saved_tool_outputs: if step <= 1 {
                        &tool_state.saved_tool_outputs
                    } else {
                        &[]
                    },
                }))
            } else {
                None
            };

            // Giữ nguyên `turn_id` xuyên suốt vòng lặp để Telegram /stop, nút ⏹ Dừng và live progress hoạt động liền mạch.
            let out = if is_pre_cancelled(&cancel_rx) {
                Err(cancel_err())
            } else {
                let (status_tx, mut status_rx) = tokio::sync::mpsc::channel::<TurnStatusEvent>(16);
                let active_turns_c = self.active_turns.clone();
                let realtime_tx_c = self.realtime_tx.clone();
                let progress_tx_c = opts.progress_tx.clone();
                let thread_id_c = scoped_thread_id.clone();
                let turn_id_status_c = turn_id.clone();
                let is_ephemeral_c = opts.ephemeral_subturn;
                let status_listener = tokio::spawn(async move {
                    while let Some(ev) = status_rx.recv().await {
                        if let TurnStatusEvent::ProfileFailover { from, to, reason } = ev {
                            let reason_label = match reason.as_str() {
                                "canned_refusal" => "lỗi từ chối mẫu (CannedRefusal)",
                                "bridge_refusal" => "lỗi từ chối cầu nối",
                                "protocol_error" => "lỗi giao thức phản hồi",
                                "browser_error" => "lỗi trình duyệt/timeout",
                                "acquire_surface_error" => "lỗi mở phiên trình duyệt",
                                "quota_exhausted" => "hết hạn mức (quota)",
                                "auth_required" => "mất phiên đăng nhập",
                                other => other,
                            };
                            let msg = format!(
                                "Đang tự chuyển sang profile dự phòng ({to}) thay cho ({from}) do {reason_label}..."
                            );
                            if !is_ephemeral_c {
                                if let Ok(mut guard) = active_turns_c.lock() {
                                    if let Some(snap) = guard.get_mut(&thread_id_c) {
                                        if snap.turn_id == turn_id_status_c {
                                            snap.focus = Some(msg.clone());
                                        }
                                    }
                                }
                                let _ = realtime_tx_c.send(AssistantRealtimeEvent::FocusUpdated {
                                    thread_id: thread_id_c.clone(),
                                    turn_id: turn_id_status_c.clone(),
                                    text: msg.clone(),
                                });
                            }
                            if let Some(tx) = &progress_tx_c {
                                let _ = tx.send(AssistantTurnEvent::FocusUpdated { text: msg });
                            }
                        }
                    }
                });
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
                        Some(status_tx),
                    )
                    .await;
                status_listener.abort();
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
                        tool_state.mcp_catalog.tools_json.len(),
                        tool_state.mcp_catalog.deferred_servers.len(),
                    ),
                    out.is_ok(),
                );
            }
            let out = match out {
                Ok(v) => v,
                Err(err) => {
                    let persist_meta = TurnPersistMeta {
                        scoped_thread_id: &scoped_thread_id,
                        source_label,
                        turn_id: &turn_id,
                        model: &model,
                        effort_opt: effort_opt.as_deref(),
                        original_goal: &original_goal,
                        workspace: &workspace,
                        git_snap_before: git_snap_before.as_ref(),
                        step_phase_started_ms,
                        ephemeral_subturn: opts.ephemeral_subturn,
                        origin_turn_id: opts.origin_turn_id,
                        origin_message_id: opts.origin_message_id,
                        async_job_ids: &opts.async_job_ids,
                    };
                    let (is_cancel, saved_partial_msg) = self.persist_interrupted_on_error(
                        &persist_meta,
                        &err,
                        &tool_state,
                        &focus_trail,
                        &metrics,
                    );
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
                    metrics.add(
                        usage.input_tokens as u64,
                        usage.output_tokens as u64,
                        breakdown.effective_generation_ms(),
                    );
                    let has_waiting_async =
                        self.async_jobs.has_running_jobs_for_origin_turn(&turn_id);
                    if !is_text_only
                        && !did_verification_nudge
                        && !has_waiting_async
                        && step + 1 < max_mcp_steps
                    {
                        if let Some(nudge) = build_verification_nudge_if_needed(
                            &tool_state.active_steps,
                            tool_state.has_unverified_code_edits,
                            tool_state.ever_edited_code,
                        ) {
                            did_verification_nudge = true;
                            current_normalized.trailing_tool_results.clear();
                            current_normalized.latest_user_instruction = Some(nudge);
                            continue;
                        }
                    }
                    if !tool_state.active_steps.is_empty() {
                        finalize_step_timings(
                            &mut tool_state.active_steps,
                            step_phase_started_ms,
                            unix_now_ms(),
                            !has_waiting_async,
                        );
                        if let Some(tx) = &opts.progress_tx {
                            let _ = tx.send(AssistantTurnEvent::StepsUpdated {
                                steps: tool_state.active_steps.clone(),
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
                    metrics.add(
                        usage.input_tokens as u64,
                        usage.output_tokens as u64,
                        breakdown.effective_generation_ms(),
                    );
                    last_extraction = extraction_source;
                    let running_now = self.async_jobs.running_job_ids_for_origin_turn(&turn_id);
                    apply_step_updates_and_emit(
                        &mut tool_state,
                        StepUpdateContext {
                            step_note: step_note.as_deref(),
                            commentary: commentary.as_deref(),
                            calls: &calls,
                            running_now: &running_now,
                            progress_tx: opts.progress_tx.as_ref(),
                        },
                        &mut step_phase_started_ms,
                        &mut focus_trail,
                        &turn_guard,
                    );

                    if !is_text_only && step + 1 < max_mcp_steps {
                        let dispatch_ctx = ToolDispatchContext {
                            chat_key,
                            scoped_thread_id: &scoped_thread_id,
                            source_label,
                            turn_id: &turn_id,
                            step,
                            model: &model,
                            effort_opt: effort_opt.as_deref(),
                            original_goal: &original_goal,
                            workspace: &workspace,
                            media_dir: &media_dir,
                            cfg: &cfg,
                            active_agent: &active_agent,
                            active_agent_memory: &active_agent_memory,
                            active_builtins: &active_builtins,
                            effective_allow_exec,
                            allow_memory_write,
                            delegation_depth: opts.delegation_depth,
                            default_delivery_chat_id: opts.default_delivery_chat_id,
                            default_delivery_topic_id: opts.default_delivery_topic_id,
                            progress_tx: opts.progress_tx.as_ref(),
                            cancel_rx: cancel_rx.as_ref(),
                        };
                        let batch = self
                            .execute_tool_batch(&dispatch_ctx, &calls, &mut tool_state, &turn_guard)
                            .await;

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
                        let batch_start_idx = tool_state
                            .tool_events
                            .len()
                            .saturating_sub(batch.results.len());
                        let batch_records = &tool_state.tool_events[batch_start_idx..];

                        // Tầng B: lưu tạm output động (`exec_command`, `mcp__*`, `web_*`, ...) ngoài SQLite/FTS5.
                        for (ev, res) in batch_records.iter().zip(batch.results.iter()) {
                            let seq_in_turn = tool_state.saved_tool_outputs.len();
                            if let Some(saved_ref) = save_dynamic_tool_output(
                                &self.hub_home,
                                &turn_id,
                                step,
                                seq_in_turn,
                                &ev.tool_name,
                                &ev.summary,
                                &res.output,
                                ev.ok,
                            ) {
                                tool_state.saved_tool_outputs.push(saved_ref);
                            }
                        }

                        // Tầng A: giữ lại ghi chú phân tích (`commentary`) ngắn để profile mới kế thừa ngữ cảnh.
                        let assistant_history_content = match commentary
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            Some(note) => format!(
                                "{}\n[Ghi chú bước vừa rồi]: {}",
                                format_tool_batch_summary_for_history(batch_records),
                                clip_chars(note, 600)
                            ),
                            None => format_tool_batch_summary_for_history(batch_records),
                        };
                        current_normalized.prior_history.push(NormalizedTurn {
                            id: None,
                            role: NormalizedTurnRole::Assistant,
                            content: assistant_history_content,
                            tool_name: None,
                            call_id: None,
                            is_user_text: false,
                        });
                        if !opts.ephemeral_subturn {
                            current_normalized.handoff_context_summary =
                                merge_in_flight_handoff_summary(
                                    base_handoff_context_summary.as_deref(),
                                    &tool_state.tool_events,
                                    &tool_state.saved_tool_outputs,
                                );
                        }
                        for r in batch.results.iter().take(4) {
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

                        if let Some(reason) = stagnation.evaluate(
                            batch.batch_any_ok,
                            batch.batch_any_fail,
                            &tool_state.active_steps,
                            batch_records,
                            &calls,
                        ) {
                            hit_step_cap = true;
                            let err_preview = tool_state
                                .last_tool_output_raw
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

                        if batch.did_unlock {
                            let refreshed_tools = build_turn_tools_json(
                                enable_tools_mode,
                                effective_allow_exec,
                                has_deferred,
                                &learning_tool_schemas,
                                &tool_state.mcp_catalog,
                            );
                            let temp_payload = json!({ "tools": refreshed_tools });
                            if let Ok(temp_norm) = CodexPayloadNormalizer::normalize(&temp_payload)
                            {
                                current_normalized.tools = temp_norm.tools;
                            }
                            current_normalized.deferred_namespaces =
                                tool_state.mcp_catalog.deferred_namespaces();
                        }
                        current_normalized.latest_user_instruction = None;
                        current_normalized.trailing_tool_results = batch.results;
                        current_normalized.images = batch.pending_step_images;
                        continue;
                    }

                    // --- Pha 3: Fallback cho luồng Text-Only hoặc chạm trần max_mcp_steps ---
                    let (fallback_text, fallback_source, hit_cap) = self
                        .run_text_only_tool_fallback(
                            chat_key,
                            prompt,
                            &turn_id,
                            &model,
                            effort_opt.as_deref(),
                            active_project_root.as_deref(),
                            is_text_only,
                            max_mcp_steps,
                            calls.len(),
                            commentary,
                            &mut metrics,
                        )
                        .await;
                    if let Some(src) = fallback_source {
                        last_extraction = src;
                    }
                    if hit_cap {
                        hit_step_cap = true;
                    }
                    final_content = Some(fallback_text);
                    break;
                }
            }
        }

        // --- Pha 4: Kết sổ, lưu SQLite/ContextEdge/Async continuation và đóng turn_guard ---
        let persist_meta = TurnPersistMeta {
            scoped_thread_id: &scoped_thread_id,
            source_label,
            turn_id: &turn_id,
            model: &model,
            effort_opt: effort_opt.as_deref(),
            original_goal: &original_goal,
            workspace: &workspace,
            git_snap_before: git_snap_before.as_ref(),
            step_phase_started_ms,
            ephemeral_subturn: opts.ephemeral_subturn,
            origin_turn_id: opts.origin_turn_id,
            origin_message_id: opts.origin_message_id,
            async_job_ids: &opts.async_job_ids,
        };
        Ok(self.finalize_turn_and_persist(
            &persist_meta,
            &active_agent.id,
            final_content,
            last_extraction,
            user_message_id,
            hit_step_cap,
            tool_state,
            &focus_trail,
            metrics,
            turn_guard,
        ))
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

    fn resolve_turn_project_workspace(
        &self,
        scoped_thread_id: &str,
        workspace_override: Option<&PathBuf>,
    ) -> Option<(Option<String>, PathBuf)> {
        if let Some(ws) = workspace_override {
            return ws.is_dir().then(|| (None, ws.clone()));
        }
        let store = self.store.as_ref()?;
        store
            .get_thread(scoped_thread_id)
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
    }

    async fn restore_persisted_unlocked_tools(
        &self,
        chat_key: &str,
        scoped_thread_id: &str,
        mcp_catalog: &mut McpToolCatalog,
    ) {
        let persisted = self
            .store
            .as_ref()
            .map(|s| s.load_unlocked_tools(scoped_thread_id))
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

    fn persist_interrupted_on_error(
        &self,
        meta: &TurnPersistMeta<'_>,
        err: &HubError,
        tool_state: &ToolLoopState,
        focus_trail: &[String],
        metrics: &TurnMetrics,
    ) -> (bool, Option<AssistantMessageRecord>) {
        let err_lower = err.to_string().to_lowercase();
        let is_cancel = is_cancel_error_text(&err_lower);
        let has_partial = !tool_state.tool_events.is_empty()
            || !tool_state.active_steps.is_empty()
            || !tool_state.collected_assistant_atts.is_empty();
        // Lưu lại thông báo dừng chủ động, tiến độ tool/steps dở dang, hoặc lỗi ngay step 0 vào SQLite
        // để UI luôn hiển thị rõ ràng kể cả sau khi chuyển thread hoặc tải lại.
        let mut saved_partial_msg: Option<AssistantMessageRecord> = None;
        if !meta.ephemeral_subturn {
            let partial_changed_files = if has_partial {
                session_changed_files_from_snapshot(
                    meta.git_snap_before,
                    meta.workspace,
                    !tool_state.tool_events.is_empty(),
                )
            } else {
                None
            };
            let mut checkpoint_steps = if has_partial {
                if tool_state.active_steps.is_empty() && !focus_trail.is_empty() {
                    build_fallback_steps_from_focus_trail(focus_trail)
                } else {
                    tool_state.active_steps.clone()
                }
            } else {
                Vec::new()
            };
            if !checkpoint_steps.is_empty() {
                finalize_step_timings(
                    &mut checkpoint_steps,
                    meta.step_phase_started_ms,
                    unix_now_ms(),
                    false,
                );
            }
            let (partial_text, summary_json) = if is_cancel && !has_partial {
                ("Bạn đã dừng câu trả lời.".to_string(), None)
            } else if is_cancel {
                let sj = if has_partial || !checkpoint_steps.is_empty() {
                    build_tool_summary_json(
                        &checkpoint_steps,
                        &tool_state.tool_events,
                        partial_changed_files.as_deref(),
                        Some(CheckpointMeta {
                            interrupted: true,
                            original_goal: Some(meta.original_goal),
                            last_tool_output: tool_state.last_tool_output_raw.as_deref(),
                            saved_tool_outputs: &tool_state.saved_tool_outputs,
                        }),
                    )
                } else {
                    None
                };
                (
                    format!(
                        "Đã dừng giữa chừng (đã chạy {} lệnh/công cụ). Nhắn \"check tiếp\" hoặc \"tiếp tục\" để AI làm tiếp từ tiến độ này.",
                        tool_state.tool_events.len()
                    ),
                    sj,
                )
            } else if has_partial {
                let sj = build_tool_summary_json(
                    &checkpoint_steps,
                    &tool_state.tool_events,
                    partial_changed_files.as_deref(),
                    Some(CheckpointMeta {
                        interrupted: true,
                        original_goal: Some(meta.original_goal),
                        last_tool_output: tool_state.last_tool_output_raw.as_deref(),
                        saved_tool_outputs: &tool_state.saved_tool_outputs,
                    }),
                );
                (
                    format!(
                        "Lượt chạy bị gián đoạn (đã chạy {} lệnh/công cụ): {err}",
                        tool_state.tool_events.len()
                    ),
                    sj,
                )
            } else {
                (
                    format!("Không thể hoàn thành lượt này: {err}"),
                    Some(build_turn_error_summary_json(&err.to_string())),
                )
            };
            let used_effort = meta.effort_opt.unwrap_or("default");
            if let Some(s) = self.store.as_ref() {
                let saved_msg = s
                    .append_message(NewAssistantMessage {
                        thread_id: meta.scoped_thread_id,
                        role: "assistant",
                        source: meta.source_label,
                        content: &partial_text,
                        tool_summary: summary_json.as_deref(),
                        attachments: &tool_state.collected_assistant_atts,
                        model: Some(meta.model),
                        reasoning_effort: Some(used_effort),
                        worked_ms: Some(metrics.started.elapsed().as_millis() as u64),
                        input_tokens: (metrics.input_tokens > 0).then_some(metrics.input_tokens),
                        output_tokens: (metrics.output_tokens > 0).then_some(metrics.output_tokens),
                        generation_ms: (metrics.generation_ms > 0).then_some(metrics.generation_ms),
                    })
                    .ok();
                if has_partial {
                    record_context_edges_for_message(
                        s,
                        meta.scoped_thread_id,
                        saved_msg.as_ref().map(|r| r.id),
                        &tool_state.tool_events,
                        partial_changed_files.as_deref(),
                    );
                }
                saved_partial_msg = saved_msg;
            }
        }
        (is_cancel, saved_partial_msg)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_text_only_tool_fallback(
        &self,
        chat_key: &str,
        prompt: &str,
        turn_id: &str,
        model: &str,
        effort_opt: Option<&str>,
        active_project_root: Option<&Path>,
        is_text_only: bool,
        max_mcp_steps: usize,
        calls_count: usize,
        commentary: Option<String>,
        metrics: &mut TurnMetrics,
    ) -> (String, Option<String>, bool) {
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
            if let Ok(retry_normalized) = CodexPayloadNormalizer::normalize(&retry_payload) {
                self.engine
                    .execute_turn(
                        TurnExecutionRequest {
                            turn_id: turn_id.to_string(),
                            normalized: retry_normalized,
                            explicit_profile_id: None,
                            reasoning_effort: effort_opt.map(str::to_string),
                            retain_surface: true,
                            raw_passthrough: false,
                            client_type: TurnClientType::Assistant,
                            project_root: active_project_root.map(Path::to_path_buf),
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
            metrics.add(
                retry_usage.input_tokens as u64,
                retry_usage.output_tokens as u64,
                retry_breakdown.effective_generation_ms(),
            );
            return (content, Some(retry_source), false);
        }
        if let Some(c) = commentary.filter(|s| !s.trim().is_empty()) {
            return (c, None, false);
        }
        if !is_text_only {
            return (
                format!(
                    "Đã chạm giới hạn {max_mcp_steps} vòng gọi MCP cho lượt này. Bạn hãy bấm \"Tiếp tục làm tiếp\" để AI làm nốt từ checkpoint này nhé."
                ),
                None,
                true,
            );
        }
        (
            format!(
                "Phiên trò chuyện này chỉ hỗ trợ trả lời văn bản nên mình chưa thể thực thi trực tiếp {calls_count} yêu cầu lệnh cục bộ trên {os_label} được. Bạn có thể tự chạy thao tác đó trên máy hoặc tạo cuộc trò chuyện mới (gõ /new trên Telegram) nếu thread cũ đang vướng ngữ cảnh lệnh nhé."
            ),
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_turn_and_persist(
        &self,
        meta: &TurnPersistMeta<'_>,
        agent_id: &str,
        final_content: Option<String>,
        extraction_source: String,
        user_message_id: Option<i64>,
        hit_step_cap: bool,
        tool_state: ToolLoopState,
        focus_trail: &[String],
        metrics: TurnMetrics,
        turn_guard: ActiveTurnGuard,
    ) -> AssistantChatResult {
        let content = final_content.unwrap_or_else(|| {
            "Không nhận được phản hồi cuối cùng từ trợ lý trong lượt này.".to_string()
        });
        let worked_ms = metrics.started.elapsed().as_millis() as u64;
        let used_effort = meta.effort_opt.unwrap_or("default").to_string();
        let session_changed_files = session_changed_files_from_snapshot(
            meta.git_snap_before,
            meta.workspace,
            !tool_state.tool_events.is_empty(),
        );
        let mut final_steps =
            if hit_step_cap && tool_state.active_steps.is_empty() && !focus_trail.is_empty() {
                build_fallback_steps_from_focus_trail(focus_trail)
            } else {
                tool_state.active_steps.clone()
            };
        let pending_async_ids = self
            .async_jobs
            .running_job_ids_for_origin_turn(meta.turn_id);
        let mark_all_steps_done = !hit_step_cap && pending_async_ids.is_empty();
        let final_now_ms = unix_now_ms();
        clamp_steps_with_running_async_jobs(
            &mut final_steps,
            &tool_state.spawned_async_job_steps,
            &pending_async_ids,
            final_now_ms,
        );
        finalize_step_timings(
            &mut final_steps,
            meta.step_phase_started_ms,
            final_now_ms,
            mark_all_steps_done,
        );
        let async_meta = AsyncLinkMeta {
            turn_id: (!pending_async_ids.is_empty() || meta.origin_turn_id.is_some())
                .then_some(meta.turn_id),
            waiting_async_jobs: &pending_async_ids,
            origin_turn_id: meta.origin_turn_id,
            origin_message_id: meta.origin_message_id,
            async_job_ids: meta.async_job_ids,
        };
        let tool_summary_json = build_tool_summary_json_with_async_meta(
            &final_steps,
            &tool_state.tool_events,
            session_changed_files.as_deref(),
            hit_step_cap.then_some(CheckpointMeta {
                interrupted: true,
                original_goal: Some(meta.original_goal),
                last_tool_output: tool_state.last_tool_output_raw.as_deref(),
                saved_tool_outputs: &tool_state.saved_tool_outputs,
            }),
            (!async_meta.is_empty()).then_some(async_meta),
            &tool_state.saved_tool_outputs,
        );
        let assistant_message_record = if meta.ephemeral_subturn {
            None
        } else {
            self.store.as_ref().and_then(|s| {
                let rec = s
                    .append_message(NewAssistantMessage {
                        thread_id: meta.scoped_thread_id,
                        role: "assistant",
                        source: meta.source_label,
                        content: &content,
                        tool_summary: tool_summary_json.as_deref(),
                        attachments: &tool_state.collected_assistant_atts,
                        model: Some(meta.model),
                        reasoning_effort: Some(&used_effort),
                        worked_ms: Some(worked_ms),
                        input_tokens: (metrics.input_tokens > 0).then_some(metrics.input_tokens),
                        output_tokens: (metrics.output_tokens > 0).then_some(metrics.output_tokens),
                        generation_ms: (metrics.generation_ms > 0).then_some(metrics.generation_ms),
                    })
                    .ok()?;
                record_context_edges_for_message(
                    s,
                    meta.scoped_thread_id,
                    Some(rec.id),
                    &tool_state.tool_events,
                    session_changed_files.as_deref(),
                );
                Some(rec)
            })
        };
        let assistant_message_id = assistant_message_record.as_ref().map(|r| r.id);
        if !pending_async_ids.is_empty() || self.async_jobs.has_jobs_for_origin_turn(meta.turn_id) {
            self.async_jobs.update_origin_turn_continuation(
                meta.turn_id,
                meta.original_goal,
                &final_steps,
                assistant_message_id,
            );
        }
        turn_guard.finish_ok(assistant_message_record);

        AssistantChatResult {
            turn_id: meta.turn_id.to_string(),
            agent_id: agent_id.to_string(),
            content,
            model: meta.model.to_string(),
            reasoning_effort: used_effort,
            worked_ms,
            input_tokens: metrics.input_tokens,
            output_tokens: metrics.output_tokens,
            generation_ms: metrics.generation_ms,
            extraction_source,
            user_message_id,
            assistant_message_id,
            tool_events: tool_state.tool_events,
            steps: tool_state.active_steps,
        }
    }
}
