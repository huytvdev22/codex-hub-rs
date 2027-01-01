//! Bộ điều phối thực thi công cụ trong một lượt Agentic của `hub-assistant`:
//! - Chống gọi lặp (`loop-guard`) và cảnh báo polling `async_exec status` lặp.
//! - Định tuyến: `tool_search`, `memory_manage`, `ask_agent` (đồng bộ & chạy nền),
//!   `session_search`, `skill_manage`, `cronjob_manage`, `async_exec`,
//!   local tools (`read_file`, `view_image`, `apply_patch`, `exec_command`),
//!   builtin providers (desktop/media/web/self), và external MCP.

use crate::agents::AgentProfile;
use crate::async_jobs::{AgentDelegationJobSpec, AsyncJobContext};
use crate::harness::{
    current_checklist_step_index, extract_started_async_job_id, extract_tool_target,
    is_async_exec_status_call, is_code_edit_tool, is_verification_command,
    parse_exec_command_failed, LAST_TOOL_OUTPUT_MAX_CHARS,
};
use crate::learning_tools;
use crate::local_tools;
use crate::mcp_runtime::{
    self, execute_mcp_tool_with_media_dir, BuiltinToolProvider, McpToolCatalog,
};
use crate::media_inbox::{self, ChatAttachment};
use crate::memory::MemoryFilesStore;
use crate::system_tools::TOOL_HUB_CONTROL;
use crate::tool_output_store::SavedToolOutputRef;
use crate::types::{
    ActiveTurnGuard, AssistantChatOptions, AssistantConfig, AssistantTurnEvent, ToolExecutionRecord,
};
use crate::workspace_env::clip_chars;
use crate::AssistantService;
use hub_core::{NormalizedImageAttachment, NormalizedToolResult, ToolResultKind};
use hub_protocol::{StepChecklistItem, StrictWebToolCall};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Ngữ cảnh chỉ-đọc dùng xuyên suốt một batch gọi công cụ trong `run_text_chat_with_options`.
pub(crate) struct ToolDispatchContext<'a> {
    pub(crate) chat_key: &'a str,
    pub(crate) scoped_thread_id: &'a str,
    pub(crate) source_label: &'a str,
    pub(crate) turn_id: &'a str,
    pub(crate) step: usize,
    pub(crate) model: &'a str,
    pub(crate) effort_opt: Option<&'a str>,
    pub(crate) original_goal: &'a str,
    pub(crate) workspace: &'a Path,
    pub(crate) media_dir: &'a Path,
    pub(crate) cfg: &'a AssistantConfig,
    pub(crate) active_agent: &'a AgentProfile,
    pub(crate) active_agent_memory: &'a MemoryFilesStore,
    pub(crate) active_builtins: &'a [Arc<dyn BuiltinToolProvider>],
    pub(crate) effective_allow_exec: bool,
    pub(crate) allow_memory_write: bool,
    pub(crate) delegation_depth: u8,
    pub(crate) default_delivery_chat_id: Option<i64>,
    pub(crate) default_delivery_topic_id: Option<i64>,
    pub(crate) progress_tx: Option<&'a tokio::sync::mpsc::UnboundedSender<AssistantTurnEvent>>,
    pub(crate) cancel_rx: Option<&'a tokio::sync::watch::Receiver<bool>>,
}

/// Trạng thái có thể thay đổi giữa các bước công cụ trong một lượt Agentic.
pub(crate) struct ToolLoopState {
    pub(crate) mcp_catalog: McpToolCatalog,
    pub(crate) tool_call_counts: HashMap<String, usize>,
    pub(crate) active_steps: Vec<StepChecklistItem>,
    pub(crate) tool_events: Vec<ToolExecutionRecord>,
    pub(crate) spawned_async_job_steps: Vec<(String, usize)>,
    pub(crate) collected_assistant_atts: Vec<ChatAttachment>,
    pub(crate) last_tool_output_raw: Option<String>,
    pub(crate) has_unverified_code_edits: bool,
    pub(crate) ever_edited_code: bool,
    pub(crate) saved_tool_outputs: Vec<SavedToolOutputRef>,
}

/// Kết quả trả về sau khi chạy xong toàn bộ batch lời gọi công cụ của 1 bước.
pub(crate) struct ToolBatchOutcome {
    pub(crate) results: Vec<NormalizedToolResult>,
    pub(crate) pending_step_images: Vec<NormalizedImageAttachment>,
    pub(crate) did_unlock: bool,
    pub(crate) batch_any_ok: bool,
    pub(crate) batch_any_fail: bool,
}

impl AssistantService {
    /// Thực thi tuần tự một batch lời gọi công cụ, phát sự kiện realtime và ghi nhận kiểm chứng/audit.
    pub(crate) async fn execute_tool_batch(
        &self,
        ctx: &ToolDispatchContext<'_>,
        calls: &[StrictWebToolCall],
        state: &mut ToolLoopState,
        turn_guard: &ActiveTurnGuard,
    ) -> ToolBatchOutcome {
        let mut outcome = ToolBatchOutcome {
            results: Vec::new(),
            pending_step_images: Vec::new(),
            did_unlock: false,
            batch_any_ok: false,
            batch_any_fail: false,
        };

        for (idx, call) in calls.iter().enumerate() {
            let call_id = call
                .id
                .clone()
                .unwrap_or_else(|| format!("mcp_{}_{}", ctx.step, idx));
            let bare_name = call
                .name
                .trim()
                .strip_prefix("functions.")
                .unwrap_or(call.name.trim());
            let target = extract_tool_target(bare_name, &call.arguments);
            let active_step_idx = current_checklist_step_index(&state.active_steps);
            let tool_t0 = Instant::now();
            turn_guard.tool_start(ctx.step + 1, bare_name, target.clone(), active_step_idx);
            if let Some(tx) = ctx.progress_tx {
                let _ = tx.send(AssistantTurnEvent::ToolStart {
                    step: ctx.step + 1,
                    tool_name: bare_name.to_string(),
                    target: target.clone(),
                    checklist_step_index: active_step_idx,
                });
            }

            let (ok, output) = self
                .dispatch_single_tool_call(
                    ctx,
                    bare_name,
                    call,
                    active_step_idx,
                    state,
                    &mut outcome,
                    turn_guard,
                )
                .await;

            let short_summary: String = output
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(140)
                .collect();
            let tool_duration_ms = tool_t0.elapsed().as_millis() as u64;
            let record = ToolExecutionRecord {
                step: ctx.step + 1,
                tool_name: bare_name.to_string(),
                ok,
                summary: short_summary.clone(),
                target: target.clone(),
                checklist_step_index: active_step_idx,
                duration_ms: Some(tool_duration_ms),
            };
            state.tool_events.push(record.clone());
            turn_guard.tool_done(record);
            if let Some(tx) = ctx.progress_tx {
                let _ = tx.send(AssistantTurnEvent::ToolDone {
                    step: ctx.step + 1,
                    tool_name: bare_name.to_string(),
                    ok,
                    summary: short_summary,
                    target,
                    checklist_step_index: active_step_idx,
                    duration_ms: Some(tool_duration_ms),
                });
            }
            self.append_audit(
                ctx.source_label,
                "mcp_tool_call",
                &format!("tool={}, thread={}", call.name, ctx.scoped_thread_id),
                ok,
            );
            if ok {
                outcome.batch_any_ok = true;
                if is_code_edit_tool(bare_name) {
                    state.has_unverified_code_edits = true;
                    state.ever_edited_code = true;
                } else if is_verification_command(bare_name, &call.arguments) {
                    state.has_unverified_code_edits = false;
                }
            } else {
                outcome.batch_any_fail = true;
            }
            if !output.trim().is_empty() {
                state.last_tool_output_raw = Some(clip_chars(&output, LAST_TOOL_OUTPUT_MAX_CHARS));
            }
            let res_kind = if bare_name.eq_ignore_ascii_case("apply_patch") {
                ToolResultKind::Custom
            } else {
                ToolResultKind::Function
            };
            outcome.results.push(NormalizedToolResult {
                call_id,
                tool_name: Some(call.name.clone()),
                call_summary: Some(format!("Tool {}", bare_name)),
                kind: res_kind,
                output,
            });
        }

        outcome
    }

    #[allow(clippy::too_many_arguments)]
    async fn dispatch_single_tool_call(
        &self,
        ctx: &ToolDispatchContext<'_>,
        bare_name: &str,
        call: &StrictWebToolCall,
        active_step_idx: Option<usize>,
        state: &mut ToolLoopState,
        outcome: &mut ToolBatchOutcome,
        turn_guard: &ActiveTurnGuard,
    ) -> (bool, String) {
        let sig = format!(
            "{}::{}",
            bare_name.to_ascii_lowercase(),
            serde_json::to_string(&call.arguments).unwrap_or_default()
        );
        let seen_count = state.tool_call_counts.entry(sig).or_insert(0);
        *seen_count += 1;

        if is_async_exec_status_call(bare_name, &call.arguments) && *seen_count >= 2 {
            return (
                true,
                "Tác vụ nền vẫn đang chạy bình thường ở hậu trường (không phải lỗi). Đã bỏ qua lệnh kiểm tra `status` lặp trong cùng lượt — hãy giữ bước hiện tại ở `[>]` và kết thúc câu trả lời tạm thời ngay để hệ thống tự đánh thức khi job hoàn tất.".to_string(),
            );
        }
        if *seen_count > 2 {
            return (
                false,
                format!(
                    "Error: Bạn vừa gọi lặp `{bare_name}` với cùng tham số quá 2 lần trong lượt này. Hãy đổi cách tiếp cận hoặc kết thúc câu trả lời cho người dùng."
                ),
            );
        }

        if bare_name.eq_ignore_ascii_case("tool_search") {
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
            let (msg, newly_unlocked) = state.mcp_catalog.unlock_tools_by_search(query, limit);
            if !newly_unlocked.is_empty() {
                outcome.did_unlock = true;
                let snapshot = {
                    let mut guard = self.unlocked_tools_by_thread.lock().await;
                    let entry = guard.entry(ctx.chat_key.to_string()).or_default();
                    for name in newly_unlocked {
                        if !entry.iter().any(|existing| existing == &name) {
                            entry.push(name);
                        }
                    }
                    entry.clone()
                };
                if let Some(st) = &self.store {
                    st.save_unlocked_tools(ctx.scoped_thread_id, &snapshot);
                }
            }
            return (true, msg);
        }

        if bare_name.eq_ignore_ascii_case("memory_manage") {
            return if let Some(st) = &self.store {
                match learning_tools::execute_memory_manage_with_thread(
                    ctx.active_agent_memory,
                    st,
                    &call.arguments,
                    ctx.allow_memory_write,
                    Some(ctx.scoped_thread_id),
                ) {
                    Ok(out) => (true, out),
                    Err(err) => (false, format!("Error: {err}")),
                }
            } else {
                (false, "Error: assistant.db chưa sẵn sàng.".to_string())
            };
        }

        if bare_name.eq_ignore_ascii_case(learning_tools::TOOL_ASK_AGENT) {
            return self
                .execute_ask_agent_tool(ctx, &call.arguments, &state.active_steps)
                .await;
        }

        if bare_name.eq_ignore_ascii_case("session_search") {
            return if let Some(st) = &self.store {
                match learning_tools::execute_session_search(st, &call.arguments) {
                    Ok(out) => (true, out),
                    Err(err) => (false, format!("Error: {err}")),
                }
            } else {
                (false, "Error: assistant.db chưa sẵn sàng.".to_string())
            };
        }

        if bare_name.eq_ignore_ascii_case("skill_manage") {
            return if !ctx.allow_memory_write {
                (
                    false,
                    "Error: Phiên tự động không được sửa/tạo skill.".to_string(),
                )
            } else {
                match learning_tools::execute_skill_manage(&self.skills(), &call.arguments) {
                    Ok(out) => (true, out),
                    Err(err) => (false, format!("Error: {err}")),
                }
            };
        }

        if bare_name.eq_ignore_ascii_case("cronjob_manage") {
            return if !ctx.allow_memory_write {
                (
                    false,
                    "Error: Phiên tự động không được tự sửa lịch chạy.".to_string(),
                )
            } else {
                let sink = self.get_delivery_sink();
                match learning_tools::execute_cronjob_manage(
                    self,
                    sink.as_ref(),
                    &call.arguments,
                    ctx.default_delivery_chat_id,
                    ctx.default_delivery_topic_id,
                    Some(ctx.scoped_thread_id),
                    ctx.effective_allow_exec,
                )
                .await
                {
                    Ok(out) => (true, out),
                    Err(err) => (false, format!("Error: {err}")),
                }
            };
        }

        if bare_name.eq_ignore_ascii_case("async_exec") {
            return if ctx.effective_allow_exec {
                let job_ctx = AsyncJobContext {
                    thread_id: ctx.scoped_thread_id.to_string(),
                    workspace: ctx.workspace.to_path_buf(),
                    allow_exec: ctx.effective_allow_exec,
                    model: Some(ctx.model.to_string()),
                    reasoning_effort: ctx.effort_opt.map(str::to_string),
                    origin_turn_id: ctx.turn_id.to_string(),
                    original_goal: ctx.original_goal.to_string(),
                    active_steps: state.active_steps.clone(),
                    default_delivery_chat_id: ctx.default_delivery_chat_id,
                    default_delivery_topic_id: ctx.default_delivery_topic_id,
                };
                match self
                    .async_jobs
                    .execute_tool(self.clone(), job_ctx, &call.arguments)
                    .await
                {
                    Ok(out) => {
                        if let (Some(jid), Some(s_idx)) =
                            (extract_started_async_job_id(&out), active_step_idx)
                        {
                            state.spawned_async_job_steps.push((jid, s_idx));
                        }
                        (true, out)
                    }
                    Err(err) => (false, format!("Error: {err}")),
                }
            } else {
                (
                    false,
                    "Error: Chế độ hiện tại chưa bật Full access nên không thể chạy `async_exec`."
                        .to_string(),
                )
            };
        }

        if bare_name.eq_ignore_ascii_case("read_file") {
            return match local_tools::execute_read_file(&call.arguments, ctx.workspace) {
                Ok(out) => (true, out),
                Err(err) => (false, format!("Error: {err}")),
            };
        }

        if bare_name.eq_ignore_ascii_case(local_tools::TOOL_VIEW_IMAGE) {
            return match local_tools::execute_view_image(
                &call.arguments,
                ctx.workspace,
                Some(ctx.media_dir),
            ) {
                Ok((out, img)) => {
                    if outcome.pending_step_images.len() < hub_core::DEFAULT_MAX_INPUT_IMAGES {
                        outcome.pending_step_images.push(img);
                    }
                    (true, out)
                }
                Err(err) => (false, format!("Error: {err}")),
            };
        }

        if bare_name.eq_ignore_ascii_case("apply_patch") {
            return if ctx.effective_allow_exec {
                match local_tools::execute_apply_patch(&call.arguments, ctx.workspace) {
                    Ok(out) => (true, out),
                    Err(err) => (false, err),
                }
            } else {
                (
                    false,
                    "Error: Chế độ hiện tại chưa bật Full access (hoặc cron job tắt allow_exec) nên không thể chạy `apply_patch`.".to_string(),
                )
            };
        }

        if bare_name.eq_ignore_ascii_case("exec_command") {
            return if ctx.effective_allow_exec {
                match local_tools::execute_exec_command(&call.arguments, ctx.workspace).await {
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
            };
        }

        self.dispatch_builtin_or_mcp_tool(ctx, bare_name, call, state, outcome, turn_guard)
            .await
    }

    async fn dispatch_builtin_or_mcp_tool(
        &self,
        ctx: &ToolDispatchContext<'_>,
        bare_name: &str,
        call: &StrictWebToolCall,
        state: &mut ToolLoopState,
        outcome: &mut ToolBatchOutcome,
        turn_guard: &ActiveTurnGuard,
    ) -> (bool, String) {
        let mut builtin_res: Option<Result<String, String>> = None;
        for builtin in ctx.active_builtins {
            if let Some(res) = builtin.execute(&call.name, call.arguments.clone()).await {
                builtin_res = Some(res);
                break;
            }
        }
        match builtin_res {
            Some(Ok(out)) => {
                // Thu nhận attachment nếu tool Desktop trả về relativePath.
                if let Ok(v) = serde_json::from_str::<Value>(&out) {
                    if v.get("attachedTo").and_then(Value::as_str) == Some("desktop_chat") {
                        if let (Some(rp), Some(fnm), Some(knd)) = (
                            v.get("relativePath").and_then(Value::as_str),
                            v.get("fileName").and_then(Value::as_str),
                            v.get("kind").and_then(Value::as_str),
                        ) {
                            let att = ChatAttachment {
                                relative_path: rp.to_string(),
                                file_name: fnm.to_string(),
                                kind: knd.to_string(),
                                mime_type: media_inbox::guess_mime_from_path(Path::new(fnm))
                                    .to_string(),
                                caption: v
                                    .get("caption")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                size_bytes: v.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0),
                            };
                            turn_guard.add_attachment(att.clone());
                            media_inbox::upsert_chat_attachment(
                                &mut state.collected_assistant_atts,
                                att,
                            );
                            if knd == "image"
                                && v.get("sendToModel").and_then(Value::as_bool) == Some(true)
                                && outcome.pending_step_images.len()
                                    < hub_core::DEFAULT_MAX_INPUT_IMAGES
                            {
                                if let Ok(img) =
                                    local_tools::load_image_file_for_vision(&ctx.media_dir.join(rp))
                                {
                                    outcome.pending_step_images.push(img);
                                }
                            }
                        }
                    }
                    if bare_name.eq_ignore_ascii_case(TOOL_HUB_CONTROL)
                        && v.get("mcpCatalogChanged").and_then(Value::as_bool) == Some(true)
                    {
                        let refreshed_base = if ctx.cfg.codex_mcp_enabled {
                            self.get_or_discover_mcp_tools().await
                        } else {
                            McpToolCatalog::default()
                        };
                        state.mcp_catalog = if ctx.active_builtins.is_empty() {
                            refreshed_base
                        } else {
                            refreshed_base.with_builtin_providers(ctx.active_builtins)
                        };
                        let unlocked = {
                            let guard = self.unlocked_tools_by_thread.lock().await;
                            guard.get(ctx.chat_key).cloned().unwrap_or_default()
                        };
                        if !unlocked.is_empty() {
                            state.mcp_catalog.restore_unlocked_tools(&unlocked);
                        }
                        outcome.did_unlock = true;
                    }
                }
                (true, out)
            }
            Some(Err(err)) => (false, format!("Error: {err}")),
            None => match execute_mcp_tool_with_media_dir(
                &state.mcp_catalog,
                &call.name,
                call.arguments.clone(),
                ctx.effective_allow_exec,
                Some(ctx.media_dir),
            )
            .await
            {
                Ok(out) => (true, out),
                Err(err) => (false, format!("Error: {err}")),
            },
        }
    }

    async fn execute_ask_agent_tool(
        &self,
        ctx: &ToolDispatchContext<'_>,
        args: &Value,
        active_steps: &[StepChecklistItem],
    ) -> (bool, String) {
        if ctx.delegation_depth > 0 || !ctx.active_agent.allow_delegate {
            return (
                false,
                "Error: Không cho phép gọi `ask_agent` lồng nhau hoặc chuyên gia hiện tại chưa bật quyền ủy quyền.".to_string(),
            );
        }
        let target_raw = args
            .get("agent")
            .or_else(|| args.get("agent_id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let task_raw = args
            .get("task")
            .or_else(|| args.get("prompt"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if target_raw.is_empty() || task_raw.is_empty() {
            return (
                false,
                "Error: Cần truyền đầy đủ `agent` và `task` cho `ask_agent`.".to_string(),
            );
        }

        match self.agents().find(target_raw) {
            Ok(Some(peer)) if peer.id != ctx.active_agent.id => {
                let background = args
                    .get("background")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let notify_each = args
                    .get("notify_each")
                    .or_else(|| args.get("notifyEach"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let sub_key = Self::delegate_sub_key(ctx.scoped_thread_id, &peer.id);
                let sub_prompt = format!(
                    "[Yêu cầu phối hợp nội bộ từ {} {}]:\n{task_raw}\n\nHãy xử lý theo đúng chuyên môn và bộ nhớ riêng của bạn, trả về kết quả súc tích, chính xác để mình tổng hợp cho người dùng.",
                    ctx.active_agent.text_glyph(),
                    ctx.active_agent.name
                );
                if background {
                    let job_ctx = AsyncJobContext {
                        thread_id: ctx.scoped_thread_id.to_string(),
                        workspace: ctx.workspace.to_path_buf(),
                        allow_exec: ctx.effective_allow_exec,
                        model: Some(ctx.model.to_string()),
                        reasoning_effort: ctx.effort_opt.map(str::to_string),
                        origin_turn_id: ctx.turn_id.to_string(),
                        original_goal: ctx.original_goal.to_string(),
                        active_steps: active_steps.to_vec(),
                        default_delivery_chat_id: ctx.default_delivery_chat_id,
                        default_delivery_topic_id: ctx.default_delivery_topic_id,
                    };
                    let timeout_secs = args
                        .get("timeout_secs")
                        .or_else(|| args.get("timeoutSecs"))
                        .and_then(Value::as_u64)
                        .unwrap_or(600);
                    match self.async_jobs.start_agent_delegation_job(
                        self.clone(),
                        job_ctx,
                        AgentDelegationJobSpec {
                            peer_id: peer.id.clone(),
                            peer_name: peer.name.clone(),
                            peer_handle: peer.handle.clone(),
                            peer_glyph: peer.text_glyph(),
                            sub_key,
                            sub_prompt,
                            task_preview: task_raw.to_string(),
                            delegation_depth: ctx.delegation_depth.saturating_add(1),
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
                        Err(err) => (false, format!("Error: {err}")),
                    }
                } else {
                    let sub_turn_id = format!("{}_sub_{}_{}", ctx.turn_id, peer.id, ctx.step);
                    let sub_res = Box::pin(self.run_text_chat_with_options(
                        &sub_key,
                        &sub_prompt,
                        AssistantChatOptions {
                            turn_id: Some(sub_turn_id),
                            agent_id_override: Some(&peer.id),
                            delegation_depth: ctx.delegation_depth.saturating_add(1),
                            ephemeral_subturn: true,
                            silent_user_prompt: true,
                            source: Some("delegate"),
                            workspace_override: Some(ctx.workspace.to_path_buf()),
                            cancel_rx: ctx.cancel_rx.cloned(),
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
                            format!("Error từ {} {}: {e}", peer.text_glyph(), peer.name),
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
                format!("Error: Không tìm thấy chuyên gia `{target_raw}`."),
            ),
            Err(e) => (false, format!("Error: {e}")),
        }
    }
}
