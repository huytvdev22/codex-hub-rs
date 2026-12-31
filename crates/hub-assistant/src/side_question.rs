//! Luồng Hỏi bên lề (`Side Question`) — text-only, ephemeral, ưu tiên profile rảnh.

use crate::types::{SideQuestionParams, SideQuestionResult, SideQuestionTurn};
use crate::workspace_env::clip_chars;
use crate::AssistantService;
use hub_core::{HubError, NormalizedTurn, NormalizedTurnRole};
use hub_protocol::CodexPayloadNormalizer;
use hub_turn_engine::{TurnClientType, TurnExecutionRequest, TurnOutcome};
use serde_json::json;
use std::time::Instant;
use uuid::Uuid;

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

impl AssistantService {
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
                if m.role == "assistant"
                    && crate::harness::is_turn_error_summary(m.tool_summary.as_deref())
                {
                    continue;
                }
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
}
