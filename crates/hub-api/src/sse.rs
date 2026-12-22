//! Chuyển đổi `TurnOutcome` / `TurnStatusEvent` sang chuẩn SSE OpenAI Responses API cho Codex CLI.

use crate::schema::{hub_error_to_http, ResponseObject, ResponseUsage};
use axum::response::sse::Event;
use hub_core::{HubError, NormalizedTool};
use hub_turn_engine::TurnOutcome;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub fn unix_now_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn split_qualified_tool_name(raw_name: &str) -> (Option<&str>, &str) {
    if let Some((ns, name)) = raw_name.rsplit_once('.') {
        if !ns.is_empty() && !name.is_empty() {
            return (Some(ns), name);
        }
    }
    (None, raw_name)
}

/// Rút tập tên các công cụ `Custom` (ví dụ `apply_patch`) để phát đúng `custom_tool_call`.
pub fn collect_custom_tool_names(tools: &[NormalizedTool]) -> HashSet<String> {
    tools
        .iter()
        .filter_map(|t| match t {
            NormalizedTool::Custom(c) => Some(c.identity.name.clone()),
            NormalizedTool::Function(_) => None,
        })
        .collect()
}

/// Tạo sự kiện SSE với tên event + `type` + `sequence_number`.
pub fn make_sse_event(name: &str, seq: &mut u64, mut payload: Value) -> Event {
    let cur = *seq;
    *seq += 1;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("type".to_string(), Value::String(name.to_string()));
        obj.insert("sequence_number".to_string(), json!(cur));
    }
    let data = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    Event::default().event(name).data(data)
}

/// Tạo frame `response.heartbeat` giữ kết nối SSE không bị idle timeout.
pub fn make_heartbeat_event() -> Event {
    Event::default()
        .event("response.heartbeat")
        .data(r#"{"type":"response.heartbeat"}"#)
}

/// Tạo frame kết thúc `[DONE]`.
pub fn make_done_event() -> Event {
    Event::default().data("[DONE]")
}

/// Chuyển `TurnOutcome` thành danh sách output items chuẩn OpenAI Responses API.
pub fn build_output_items(
    outcome: &TurnOutcome,
    custom_tools: &HashSet<String>,
    compaction_mode: bool,
) -> Vec<Value> {
    match outcome {
        TurnOutcome::FinalAnswer { content, .. } => {
            if compaction_mode {
                vec![json!({
                    "type": "compaction",
                    "id": format!("cmp_{}", Uuid::new_v4()),
                    "encrypted_content": content,
                })]
            } else {
                vec![json!({
                    "type": "message",
                    "id": format!("msg_{}", Uuid::new_v4()),
                    "role": "assistant",
                    "status": "completed",
                    "content": [{
                        "type": "output_text",
                        "text": content,
                        "annotations": [],
                    }],
                })]
            }
        }
        TurnOutcome::ToolCalls {
            calls, commentary, ..
        } => {
            let mut items = Vec::new();
            if let Some(note) = commentary.as_deref().filter(|s| !s.trim().is_empty()) {
                items.push(json!({
                    "type": "message",
                    "id": format!("msg_{}", Uuid::new_v4()),
                    "role": "assistant",
                    "status": "completed",
                    "phase": "commentary",
                    "content": [{
                        "type": "output_text",
                        "text": note,
                        "annotations": [],
                    }],
                }));
            }
            for call in calls {
                let call_id = call
                    .id
                    .clone()
                    .unwrap_or_else(|| format!("call_{}", Uuid::new_v4()));
                let (namespace, tool_name) = split_qualified_tool_name(&call.name);
                let is_tool_search = tool_name == "tool_search";
                let is_custom = custom_tools.contains(&call.name)
                    || custom_tools.contains(tool_name)
                    || tool_name == "apply_patch";
                if is_tool_search {
                    let args_obj = match &call.arguments {
                        Value::Object(_) => call.arguments.clone(),
                        Value::String(s) => serde_json::from_str::<Value>(s)
                            .ok()
                            .filter(Value::is_object)
                            .unwrap_or_else(|| json!({})),
                        _ => json!({}),
                    };
                    items.push(json!({
                        "type": "tool_search_call",
                        "id": format!("tsc_{}", Uuid::new_v4()),
                        "call_id": call_id,
                        "execution": "client",
                        "arguments": args_obj,
                        "status": "completed",
                    }));
                } else if is_custom {
                    let input_str = call
                        .arguments
                        .get("input")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                        .or_else(|| call.arguments.as_str().map(ToOwned::to_owned))
                        .unwrap_or_else(|| {
                            serde_json::to_string(&call.arguments).unwrap_or_default()
                        });
                    let mut item = json!({
                        "type": "custom_tool_call",
                        "id": format!("ctc_{}", Uuid::new_v4()),
                        "call_id": call_id,
                        "name": tool_name,
                        "input": input_str,
                        "status": "completed",
                    });
                    if let (Some(ns), Some(obj)) = (namespace, item.as_object_mut()) {
                        obj.insert("namespace".to_string(), Value::String(ns.to_string()));
                    }
                    items.push(item);
                } else {
                    let args_str =
                        serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_string());
                    let mut item = json!({
                        "type": "function_call",
                        "id": format!("fc_{}", Uuid::new_v4()),
                        "call_id": call_id,
                        "name": tool_name,
                        "arguments": args_str,
                        "status": "completed",
                    });
                    if let (Some(ns), Some(obj)) = (namespace, item.as_object_mut()) {
                        obj.insert("namespace".to_string(), Value::String(ns.to_string()));
                    }
                    items.push(item);
                }
            }
            items
        }
    }
}

/// Tạo `ResponseObject` non-streaming từ `TurnOutcome`.
pub fn build_response_object(
    response_id: &str,
    created_at: u64,
    outcome: &TurnOutcome,
    custom_tools: &HashSet<String>,
    compaction_mode: bool,
) -> ResponseObject {
    let (model, usage) = match outcome {
        TurnOutcome::FinalAnswer { model, usage, .. } => (model.clone(), *usage),
        TurnOutcome::ToolCalls { model, usage, .. } => (model.clone(), *usage),
    };
    let output = build_output_items(outcome, custom_tools, compaction_mode);
    ResponseObject {
        id: response_id.to_string(),
        object: "response".to_string(),
        created_at,
        status: "completed".to_string(),
        model,
        output,
        usage: ResponseUsage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            total_tokens: usage.total_tokens,
        },
    }
}

/// Sinh toàn bộ chuỗi sự kiện SSE kết thúc từ `TurnOutcome`.
pub fn emit_outcome_sse_events(
    seq: &mut u64,
    response_id: &str,
    created_at: u64,
    outcome: &TurnOutcome,
    custom_tools: &HashSet<String>,
    compaction_mode: bool,
) -> Vec<Event> {
    let mut events = Vec::new();
    let resp = build_response_object(
        response_id,
        created_at,
        outcome,
        custom_tools,
        compaction_mode,
    );

    for (idx, item) in resp.output.iter().enumerate() {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
        match item_type {
            "message" => {
                let text = item
                    .get("content")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|c| c.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut added_item = item.clone();
                if let Some(obj) = added_item.as_object_mut() {
                    obj.insert("status".into(), json!("in_progress"));
                    obj.insert("content".into(), json!([]));
                }
                events.push(make_sse_event(
                    "response.output_item.added",
                    seq,
                    json!({ "output_index": idx, "item": added_item }),
                ));
                events.push(make_sse_event(
                    "response.content_part.added",
                    seq,
                    json!({
                        "item_id": item_id,
                        "output_index": idx,
                        "content_index": 0,
                        "part": { "type": "output_text", "text": "", "annotations": [] },
                    }),
                ));
                if !text.is_empty() {
                    events.push(make_sse_event(
                        "response.output_text.delta",
                        seq,
                        json!({
                            "item_id": item_id,
                            "output_index": idx,
                            "content_index": 0,
                            "delta": text,
                        }),
                    ));
                }
                events.push(make_sse_event(
                    "response.output_text.done",
                    seq,
                    json!({
                        "item_id": item_id,
                        "output_index": idx,
                        "content_index": 0,
                        "text": text,
                    }),
                ));
                events.push(make_sse_event(
                    "response.content_part.done",
                    seq,
                    json!({
                        "item_id": item_id,
                        "output_index": idx,
                        "content_index": 0,
                        "part": { "type": "output_text", "text": text, "annotations": [] },
                    }),
                ));
                events.push(make_sse_event(
                    "response.output_item.done",
                    seq,
                    json!({ "output_index": idx, "item": item }),
                ));
            }
            "function_call" => {
                let args = item
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                let mut added_item = item.clone();
                if let Some(obj) = added_item.as_object_mut() {
                    obj.insert("status".into(), json!("in_progress"));
                    obj.insert("arguments".into(), json!(""));
                }
                events.push(make_sse_event(
                    "response.output_item.added",
                    seq,
                    json!({ "output_index": idx, "item": added_item }),
                ));
                events.push(make_sse_event(
                    "response.function_call_arguments.delta",
                    seq,
                    json!({ "item_id": item_id, "output_index": idx, "delta": args }),
                ));
                events.push(make_sse_event(
                    "response.output_item.done",
                    seq,
                    json!({ "output_index": idx, "item": item }),
                ));
            }
            "tool_search_call" => {
                let mut added_item = item.clone();
                if let Some(obj) = added_item.as_object_mut() {
                    obj.insert("status".into(), json!("in_progress"));
                    obj.insert("arguments".into(), json!({}));
                }
                events.push(make_sse_event(
                    "response.output_item.added",
                    seq,
                    json!({ "output_index": idx, "item": added_item }),
                ));
                events.push(make_sse_event(
                    "response.output_item.done",
                    seq,
                    json!({ "output_index": idx, "item": item }),
                ));
            }
            "custom_tool_call" => {
                let input = item.get("input").and_then(Value::as_str).unwrap_or("");
                let mut added_item = item.clone();
                if let Some(obj) = added_item.as_object_mut() {
                    obj.insert("status".into(), json!("in_progress"));
                    obj.insert("input".into(), json!(""));
                }
                events.push(make_sse_event(
                    "response.output_item.added",
                    seq,
                    json!({ "output_index": idx, "item": added_item }),
                ));
                events.push(make_sse_event(
                    "response.custom_tool_call_input.delta",
                    seq,
                    json!({ "item_id": item_id, "output_index": idx, "delta": input }),
                ));
                events.push(make_sse_event(
                    "response.output_item.done",
                    seq,
                    json!({ "output_index": idx, "item": item }),
                ));
            }
            _ => {
                events.push(make_sse_event(
                    "response.output_item.done",
                    seq,
                    json!({ "output_index": idx, "item": item }),
                ));
            }
        }
    }

    events.push(make_sse_event(
        "response.completed",
        seq,
        json!({ "response": resp }),
    ));
    events.push(make_done_event());
    events
}

/// Sinh sự kiện SSE lỗi (`response.failed` + `[DONE]`).
pub fn emit_error_sse_events(
    seq: &mut u64,
    response_id: &str,
    created_at: u64,
    model: &str,
    err: &HubError,
) -> Vec<Event> {
    let (_, env) = hub_error_to_http(err);
    vec![
        make_sse_event(
            "response.failed",
            seq,
            json!({
                "response": {
                    "id": response_id,
                    "object": "response",
                    "created_at": created_at,
                    "status": "failed",
                    "model": model,
                    "output": [],
                    "error": env.error,
                    "last_error": env.error,
                    "retryable": err.is_retryable(),
                }
            }),
        ),
        make_done_event(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ProviderId;
    use hub_protocol::StrictWebToolCall;
    use hub_turn_engine::{PerformanceMetricsBreakdown, TokenUsageEstimate};

    #[test]
    fn emits_tool_search_call_with_client_execution_and_object_arguments() {
        let outcome = TurnOutcome::ToolCalls {
            turn_id: "turn_1".to_string(),
            model: "gemini-2.5-pro".to_string(),
            provider: ProviderId::Gemini,
            profile_id: "main".to_string(),
            conversation_id: None,
            calls: vec![StrictWebToolCall {
                id: Some("call_ts_1".to_string()),
                name: "tool_search".to_string(),
                arguments: json!({ "query": "mcp__node_repl js" }),
            }],
            commentary: None,
            step_note: None,
            extraction_source: "envelope".to_string(),
            usage: TokenUsageEstimate::default(),
            breakdown: PerformanceMetricsBreakdown::default(),
        };
        let custom = HashSet::new();
        let items = build_output_items(&outcome, &custom, false);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["type"], "tool_search_call");
        assert_eq!(items[0]["call_id"], "call_ts_1");
        assert_eq!(items[0]["execution"], "client");
        assert_eq!(items[0]["status"], "completed");
        assert_eq!(
            items[0]["arguments"],
            json!({ "query": "mcp__node_repl js" })
        );
        assert!(items[0]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("tsc_")));

        let mut seq = 0;
        let events = emit_outcome_sse_events(&mut seq, "resp_1", 1, &outcome, &custom, false);
        assert_eq!(events.len(), 4); // added + done + completed + [DONE]
    }

    #[test]
    fn splits_namespace_and_name_for_namespaced_tool_calls() {
        let outcome = TurnOutcome::ToolCalls {
            turn_id: "turn_2".to_string(),
            model: "gemini-2.5-pro".to_string(),
            provider: ProviderId::Gemini,
            profile_id: "main".to_string(),
            conversation_id: None,
            calls: vec![
                StrictWebToolCall {
                    id: Some("call_ns_1".to_string()),
                    name: "mcp__node_repl.js".to_string(),
                    arguments: json!({ "code": "1 + 1" }),
                },
                StrictWebToolCall {
                    id: Some("call_plain_1".to_string()),
                    name: "exec_command".to_string(),
                    arguments: json!({ "cmd": "echo hi" }),
                },
            ],
            commentary: None,
            step_note: None,
            extraction_source: "envelope".to_string(),
            usage: TokenUsageEstimate::default(),
            breakdown: PerformanceMetricsBreakdown::default(),
        };
        let items = build_output_items(&outcome, &HashSet::new(), false);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["type"], "function_call");
        assert_eq!(items[0]["namespace"], "mcp__node_repl");
        assert_eq!(items[0]["name"], "js");
        assert_eq!(items[1]["type"], "function_call");
        assert!(items[1].get("namespace").is_none());
        assert_eq!(items[1]["name"], "exec_command");
    }
}
