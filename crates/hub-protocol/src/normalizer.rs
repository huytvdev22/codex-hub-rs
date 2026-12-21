//! Chuẩn hóa payload OpenAI Responses API từ Codex CLI sang `NormalizedCodexRequest`.

use crate::sanitizer::{
    extract_deferred_tool_namespaces, extract_environment_context, extract_permission_context,
    extract_workspace_cwd, is_codex_auxiliary_developer_message, sanitize_codex_boilerplate,
};
use hub_core::{
    CollaborationMode, HubError, NormalizedCodexRequest, NormalizedCustomTool,
    NormalizedExecutionPolicy, NormalizedFunctionTool, NormalizedImageAttachment, NormalizedTool,
    NormalizedToolIdentity, NormalizedToolResult, NormalizedTurn, NormalizedTurnRole,
    ToolResultKind, DEFAULT_MAX_INPUT_IMAGES,
};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Bộ chuẩn hóa thuần CPU không phụ thuộc mạng hay trình duyệt.
pub struct CodexPayloadNormalizer;

#[derive(Debug, Clone)]
struct RecordedCallMeta {
    tool_name: String,
    call_summary: Option<String>,
}

impl CodexPayloadNormalizer {
    /// Chuẩn hóa một JSON request OpenAI Responses API thành `NormalizedCodexRequest`.
    pub fn normalize(raw: &Value) -> Result<NormalizedCodexRequest, HubError> {
        let obj = raw.as_object().ok_or_else(|| {
            HubError::InvalidRequest("Payload request phải là JSON object".to_string())
        })?;

        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("gemini/auto")
            .to_string();
        let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

        let client_metadata = obj.get("client_metadata").and_then(Value::as_object);
        let metadata = obj.get("metadata").and_then(Value::as_object);
        let primary_meta = client_metadata.or(metadata);
        let fallback_meta = if client_metadata.is_some() {
            metadata
        } else {
            None
        };
        let thread_id = extract_identity_field(
            primary_meta,
            fallback_meta,
            obj,
            &["thread_id", "threadId", "session_id", "sessionId"],
            true,
        );
        let turn_id = extract_identity_field(
            primary_meta,
            fallback_meta,
            obj,
            &["turn_id", "turnId"],
            false,
        );

        let mut system_instructions = Vec::new();
        let mut environment_context: Option<String> = None;
        let mut deferred_namespaces: Vec<String> = Vec::new();
        let mut push_unique_ns = |items: Vec<String>| {
            for ns in items {
                if !deferred_namespaces.iter().any(|existing| existing == &ns) {
                    deferred_namespaces.push(ns);
                }
            }
        };
        if let Some(inst) = obj.get("instructions").and_then(Value::as_str) {
            if environment_context.is_none() {
                environment_context = extract_environment_context(inst);
            }
            push_unique_ns(extract_deferred_tool_namespaces(inst));
            let sanitized = sanitize_codex_boilerplate(inst);
            if !sanitized.is_empty() {
                system_instructions.push(sanitized);
            }
        }

        let tools = parse_tools(obj.get("tools"));
        let has_request_permissions_tool = tools
            .iter()
            .any(|t| t.identity().name == "request_permissions");

        let execution_policy = NormalizedExecutionPolicy {
            parallel_tool_calls: obj
                .get("parallel_tool_calls")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            tool_choice: obj.get("tool_choice").cloned(),
        };

        let text_format = obj.get("text").and_then(|t| t.get("format"));
        let structured_json_output = text_format
            .and_then(|f| f.get("type"))
            .and_then(Value::as_str)
            .is_some_and(|t| t == "json_schema" || t == "json_object");
        let structured_json_schema_name = text_format
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let structured_json_schema_properties = text_format
            .and_then(|f| f.get("schema"))
            .and_then(|s| s.get("properties"))
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();

        let mut developer_instructions = Vec::new();
        let mut permission_candidates = Vec::new();
        if let Some(inst) = obj.get("instructions").and_then(Value::as_str) {
            permission_candidates.push(inst.to_string());
        }

        let mut images = Vec::new();
        let mut all_turns = Vec::new();
        let mut call_meta: HashMap<String, RecordedCallMeta> = HashMap::new();
        let mut input_items: Vec<&Value> = Vec::new();

        match obj.get("input") {
            Some(Value::String(s)) => {
                let text = s.trim().to_string();
                if !text.is_empty() {
                    all_turns.push(NormalizedTurn {
                        id: None,
                        role: NormalizedTurnRole::User,
                        content: text,
                        is_user_text: true,
                        call_id: None,
                        tool_name: None,
                    });
                }
            }
            Some(Value::Array(items)) => {
                for item in items {
                    input_items.push(item);
                    if let Some(item_obj) = item.as_object() {
                        record_call_metadata(item_obj, &mut call_meta);
                        if let Some(role) = item_obj.get("role").and_then(Value::as_str) {
                            let text = extract_message_text(item_obj.get("content"));
                            if environment_context.is_none() {
                                environment_context = extract_environment_context(&text);
                            }
                            if role == "developer" || role == "system" {
                                push_unique_ns(extract_deferred_tool_namespaces(&text));
                                permission_candidates.push(text.clone());
                                if !is_codex_auxiliary_developer_message(&text) {
                                    let cleaned = sanitize_codex_boilerplate(&text);
                                    if !cleaned.is_empty() {
                                        developer_instructions.push(cleaned);
                                    }
                                }
                            }
                            if role == "user" {
                                collect_images(item_obj.get("content"), &mut images);
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        // Quét ngược từ cuối `input` để gom trailing tool results, bỏ qua message developer phụ (#185).
        let (trailing_tool_results, consumed_tail_indices) =
            collect_trailing_tool_results(&input_items, &call_meta);

        let mut latest_user_instruction = None;
        if !input_items.is_empty() {
            for (idx, item) in input_items.iter().enumerate() {
                if consumed_tail_indices.contains(&idx) {
                    continue;
                }
                let Some(item_obj) = item.as_object() else {
                    continue;
                };
                if let Some(role) = item_obj.get("role").and_then(Value::as_str) {
                    let content = extract_message_text(item_obj.get("content"));
                    let trimmed = content.trim().to_string();
                    match role {
                        "user" if !trimmed.is_empty() => {
                            all_turns.push(NormalizedTurn {
                                id: item_obj
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned),
                                role: NormalizedTurnRole::User,
                                content: trimmed,
                                is_user_text: true,
                                call_id: None,
                                tool_name: None,
                            });
                        }
                        "assistant" if !trimmed.is_empty() => {
                            all_turns.push(NormalizedTurn {
                                id: item_obj
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned),
                                role: NormalizedTurnRole::Assistant,
                                content: trimmed,
                                is_user_text: false,
                                call_id: None,
                                tool_name: None,
                            });
                        }
                        _ => {}
                    }
                } else if let Some(kind @ ("function_call" | "custom_tool_call")) =
                    item_obj.get("type").and_then(Value::as_str)
                {
                    let call_id = item_obj
                        .get("call_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tool_name = item_obj
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string();
                    let body_raw = if kind == "custom_tool_call" {
                        item_obj
                            .get("input")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string()
                    } else {
                        match item_obj.get("arguments") {
                            Some(Value::String(s)) => s.clone(),
                            Some(v) => v.to_string(),
                            None => String::new(),
                        }
                    };
                    all_turns.push(NormalizedTurn {
                        id: None,
                        role: NormalizedTurnRole::Assistant,
                        content: truncate_chars(&body_raw, 500),
                        is_user_text: false,
                        call_id: (!call_id.is_empty()).then_some(call_id),
                        tool_name: Some(tool_name),
                    });
                } else if let Some("function_call_output" | "custom_tool_call_output") =
                    item_obj.get("type").and_then(Value::as_str)
                {
                    let call_id = item_obj
                        .get("call_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let output = value_to_output_string(item_obj.get("output"));
                    all_turns.push(NormalizedTurn {
                        id: None,
                        role: NormalizedTurnRole::Tool,
                        content: output,
                        is_user_text: false,
                        call_id: (!call_id.is_empty()).then_some(call_id.clone()),
                        tool_name: call_meta.get(&call_id).map(|m| m.tool_name.clone()),
                    });
                }
            }
        }

        // Nếu không có trailing tool result, tách lượt user cuối làm `latest_user_instruction`.
        if trailing_tool_results.is_empty() {
            if let Some(last) = all_turns.last() {
                if last.role == NormalizedTurnRole::User {
                    latest_user_instruction = all_turns.pop().map(|t| t.content);
                }
            }
        } else {
            // Vẫn lưu lại mục tiêu user gần nhất để prompt compiler nhắc mạch nếu cần.
            latest_user_instruction = all_turns
                .iter()
                .rev()
                .find(|t| t.role == NormalizedTurnRole::User)
                .map(|t| t.content.clone());
        }

        let collaboration_mode = if developer_instructions
            .iter()
            .chain(system_instructions.iter())
            .any(|s| s.to_ascii_lowercase().contains("plan mode"))
        {
            CollaborationMode::Plan
        } else {
            CollaborationMode::Default
        };

        let permission_context =
            extract_permission_context(&permission_candidates, has_request_permissions_tool);
        let workspace_cwd = environment_context
            .as_deref()
            .and_then(extract_workspace_cwd);

        Ok(NormalizedCodexRequest {
            model,
            stream,
            thread_id,
            turn_id,
            system_instructions,
            environment_context,
            permission_context,
            workspace_cwd,
            developer_instructions,
            prior_history: all_turns,
            latest_user_instruction,
            trailing_tool_results,
            tools,
            deferred_namespaces,
            execution_policy,
            collaboration_mode,
            images,
            structured_json_output,
            structured_json_schema_name,
            structured_json_schema_properties,
        })
    }
}

fn parse_tools(value: Option<&Value>) -> Vec<NormalizedTool> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let tool_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("function");
        let raw_name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
        if raw_name.is_empty() {
            continue;
        }
        let identity = split_tool_identity(raw_name);
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if tool_type == "custom" {
            out.push(NormalizedTool::Custom(NormalizedCustomTool {
                identity,
                description,
                format: obj.get("format").cloned(),
            }));
        } else {
            out.push(NormalizedTool::Function(NormalizedFunctionTool {
                is_tool_search: identity.name == "tool_search",
                identity,
                description,
                strict: obj.get("strict").and_then(Value::as_bool),
                raw_parameters: obj
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Map::new())),
            }));
        }
    }
    out
}

fn extract_non_empty_str(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = map.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed != "default" {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_from_turn_metadata_header(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    let raw = map.get("x-codex-turn-metadata")?;
    let parsed_owned: Value;
    let obj = if let Some(s) = raw.as_str() {
        parsed_owned = serde_json::from_str(s).ok()?;
        parsed_owned.as_object()?
    } else {
        raw.as_object()?
    };
    extract_non_empty_str(obj, keys)
}

fn extract_identity_field(
    primary_meta: Option<&Map<String, Value>>,
    fallback_meta: Option<&Map<String, Value>>,
    root: &Map<String, Value>,
    keys: &[&str],
    allow_prompt_cache_key: bool,
) -> Option<String> {
    if let Some(m) = primary_meta {
        if let Some(v) = extract_non_empty_str(m, keys) {
            return Some(v);
        }
    }
    if let Some(m) = fallback_meta {
        if let Some(v) = extract_non_empty_str(m, keys) {
            return Some(v);
        }
    }
    if allow_prompt_cache_key {
        if let Some(v) = extract_non_empty_str(root, &["prompt_cache_key"]) {
            return Some(v);
        }
    }
    if let Some(m) = primary_meta {
        if let Some(v) = extract_from_turn_metadata_header(m, keys) {
            return Some(v);
        }
    }
    if let Some(m) = fallback_meta {
        if let Some(v) = extract_from_turn_metadata_header(m, keys) {
            return Some(v);
        }
    }
    None
}

fn split_tool_identity(raw_name: &str) -> NormalizedToolIdentity {
    if let Some((ns, short)) = raw_name.split_once('.') {
        NormalizedToolIdentity {
            namespace: Some(ns.to_string()),
            name: short.to_string(),
            qualified_name: raw_name.to_string(),
        }
    } else {
        NormalizedToolIdentity {
            namespace: None,
            name: raw_name.to_string(),
            qualified_name: raw_name.to_string(),
        }
    }
}

fn record_call_metadata(
    obj: &Map<String, Value>,
    call_meta: &mut HashMap<String, RecordedCallMeta>,
) {
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if kind != "function_call" && kind != "custom_tool_call" {
        return;
    }
    let Some(call_id) = obj.get("call_id").and_then(Value::as_str) else {
        return;
    };
    let tool_name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let call_summary = build_call_summary(kind, &tool_name, obj);
    call_meta.insert(
        call_id.to_string(),
        RecordedCallMeta {
            tool_name,
            call_summary,
        },
    );
}

/// Rút trích tóm tắt ngắn từ lệnh/tham số gọi tool để tránh nhầm khi batch nhiều kết quả (#208).
fn build_call_summary(kind: &str, tool_name: &str, obj: &Map<String, Value>) -> Option<String> {
    if kind == "custom_tool_call" && tool_name.ends_with("apply_patch") {
        let input = obj.get("input").and_then(Value::as_str)?;
        let target_line = input.lines().find(|line| {
            line.starts_with("*** Update File: ")
                || line.starts_with("*** Add File: ")
                || line.starts_with("*** Delete File: ")
        })?;
        return Some(truncate_chars(target_line.trim(), 90));
    }

    let args_val = match obj.get("arguments") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v) => Some(v.clone()),
        None => None,
    }?;
    let args = args_val.as_object()?;

    for key in ["cmd", "command", "path", "file", "query", "pattern"] {
        if let Some(val) = args.get(key).and_then(Value::as_str) {
            let single_line = val.split_whitespace().collect::<Vec<_>>().join(" ");
            if !single_line.is_empty() {
                return Some(truncate_chars(&single_line, 90));
            }
        }
    }
    None
}

fn collect_trailing_tool_results(
    input_items: &[&Value],
    call_meta: &HashMap<String, RecordedCallMeta>,
) -> (Vec<NormalizedToolResult>, Vec<usize>) {
    let mut results = Vec::new();
    let mut consumed = Vec::new();

    for idx in (0..input_items.len()).rev() {
        let Some(obj) = input_items[idx].as_object() else {
            break;
        };
        let item_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match item_type {
            "function_call_output" | "custom_tool_call_output" => {
                let call_id = obj
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let meta = call_meta.get(&call_id);
                let kind = if item_type == "custom_tool_call_output" {
                    ToolResultKind::Custom
                } else {
                    ToolResultKind::Function
                };
                results.push(NormalizedToolResult {
                    call_id,
                    tool_name: meta.map(|m| m.tool_name.clone()),
                    call_summary: meta.and_then(|m| m.call_summary.clone()),
                    kind,
                    output: value_to_output_string(obj.get("output")),
                });
                consumed.push(idx);
            }
            _ => {
                let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "developer" {
                    let text = extract_message_text(obj.get("content"));
                    if is_codex_auxiliary_developer_message(&text) {
                        // Bỏ qua thông điệp trạng thái phụ `<command_sessions>` chèn sau tool output (#185).
                        consumed.push(idx);
                        continue;
                    }
                }
                break;
            }
        }
    }

    results.reverse();
    (results, consumed)
}

fn extract_message_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut texts = Vec::new();
            for part in parts {
                if let Some(obj) = part.as_object() {
                    if let Some(t) = obj.get("text").and_then(Value::as_str) {
                        texts.push(t.to_string());
                    }
                } else if let Some(s) = part.as_str() {
                    texts.push(s.to_string());
                }
            }
            texts.join("\n")
        }
        _ => String::new(),
    }
}

fn collect_images(content: Option<&Value>, out: &mut Vec<NormalizedImageAttachment>) {
    let Some(parts) = content.and_then(Value::as_array) else {
        return;
    };
    for part in parts {
        if out.len() >= DEFAULT_MAX_INPUT_IMAGES {
            break;
        }
        let Some(obj) = part.as_object() else {
            continue;
        };
        let ptype = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if ptype != "input_image" && ptype != "image_url" {
            continue;
        }
        let url = obj
            .get("image_url")
            .and_then(|v| v.as_str().or_else(|| v.get("url").and_then(Value::as_str)))
            .unwrap_or("");
        if url.is_empty() {
            continue;
        }
        let mime_type = if url.starts_with("data:image/jpeg") {
            "image/jpeg"
        } else if url.starts_with("data:image/webp") {
            "image/webp"
        } else {
            "image/png"
        };
        out.push(NormalizedImageAttachment {
            name: format!("image-{}.png", out.len() + 1),
            mime_type: mime_type.to_string(),
            data_url: url.to_string(),
            detail: obj
                .get("detail")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        });
    }
}

fn value_to_output_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
        None => String::new(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_thread_id_from_client_metadata_and_turn_metadata() {
        let from_client_meta = serde_json::json!({
            "model": "gemini/auto",
            "client_metadata": {
                "thread_id": "thr_client_123",
                "turn_id": "turn_client_456"
            },
            "input": [{ "role": "user", "content": "hi" }]
        });
        let norm = CodexPayloadNormalizer::normalize(&from_client_meta).expect("normalize ok");
        assert_eq!(norm.thread_id.as_deref(), Some("thr_client_123"));
        assert_eq!(norm.turn_id.as_deref(), Some("turn_client_456"));

        let from_turn_meta = serde_json::json!({
            "model": "duck-ai/auto",
            "client_metadata": {
                "x-codex-turn-metadata": "{\"session_id\":\"sess_nested_789\",\"turn_id\":\"turn_nested_1\"}"
            },
            "input": [{ "role": "user", "content": "hi" }]
        });
        let norm2 = CodexPayloadNormalizer::normalize(&from_turn_meta).expect("normalize ok");
        assert_eq!(norm2.thread_id.as_deref(), Some("sess_nested_789"));
        assert_eq!(norm2.turn_id.as_deref(), Some("turn_nested_1"));
    }
}
