//! Chuẩn hóa payload OpenAI Responses API từ Codex CLI sang `NormalizedCodexRequest`.

use crate::sanitizer::{
    extract_deferred_tool_namespaces, extract_environment_context, extract_host_skills,
    extract_permission_context, extract_workspace_cwd, extract_workspace_roots,
    is_codex_auxiliary_developer_message, is_host_skills_only_message, is_selected_skill_item,
    parse_selected_skill, sanitize_codex_boilerplate,
};
use hub_core::{
    CollaborationMode, HubError, NormalizedCodexRequest, NormalizedCustomTool,
    NormalizedExecutionPolicy, NormalizedFunctionTool, NormalizedHostSkill,
    NormalizedImageAttachment, NormalizedSelectedSkill, NormalizedTool, NormalizedToolIdentity,
    NormalizedToolResult, NormalizedTurn, NormalizedTurnRole, ToolResultKind,
    DEFAULT_MAX_INPUT_IMAGES,
};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};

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
        let mut raw_host_skill_texts: Vec<String> = Vec::new();
        let mut selected_skills: Vec<NormalizedSelectedSkill> = Vec::new();
        let mut skipped_skill_item_indices: BTreeSet<usize> = BTreeSet::new();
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
            if inst.to_ascii_lowercase().contains("<skills_instructions>") {
                raw_host_skill_texts.push(inst.to_string());
            }
            push_unique_ns(extract_deferred_tool_namespaces(inst));
            let sanitized = sanitize_codex_boilerplate(inst);
            if !sanitized.is_empty() {
                system_instructions.push(sanitized);
            }
        }

        let mut tools = parse_tools(obj.get("tools"));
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
        let structured_json_schema = text_format.and_then(|f| f.get("schema")).cloned();
        let structured_json_strict = text_format
            .and_then(|f| f.get("strict"))
            .and_then(Value::as_bool);
        let structured_json_schema_properties = structured_json_schema
            .as_ref()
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
                for (item_idx, item) in items.iter().enumerate() {
                    input_items.push(item);
                    if let Some(item_obj) = item.as_object() {
                        record_call_metadata(item_obj, &mut call_meta);
                        if item_obj.get("type").and_then(Value::as_str)
                            == Some("tool_search_output")
                        {
                            merge_tools_from_value(item_obj.get("tools"), &mut tools);
                        }
                        if let Some(role) = item_obj.get("role").and_then(Value::as_str) {
                            let text = extract_message_text(item_obj.get("content"));
                            if environment_context.is_none() {
                                environment_context = extract_environment_context(&text);
                            }
                            if text.to_ascii_lowercase().contains("<skills_instructions>") {
                                raw_host_skill_texts.push(text.clone());
                                if is_host_skills_only_message(&text) {
                                    skipped_skill_item_indices.insert(item_idx);
                                }
                            }
                            if !text.is_empty() && is_selected_skill_item(item_obj, &text) {
                                if let Some(parsed) = parse_selected_skill(&text) {
                                    selected_skills.push(parsed);
                                }
                                skipped_skill_item_indices.insert(item_idx);
                                continue;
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
                if consumed_tail_indices.contains(&idx) || skipped_skill_item_indices.contains(&idx)
                {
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
                } else if let Some(
                    kind @ ("function_call" | "custom_tool_call" | "tool_search_call"),
                ) = item_obj.get("type").and_then(Value::as_str)
                {
                    let call_id = item_obj
                        .get("call_id")
                        .or_else(|| item_obj.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tool_name = if kind == "tool_search_call" {
                        "tool_search".to_string()
                    } else {
                        item_obj
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_string()
                    };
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
                } else if item_obj.get("type").and_then(Value::as_str) == Some("tool_search_output")
                {
                    let call_id = item_obj
                        .get("call_id")
                        .or_else(|| item_obj.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let output = format_tool_search_output(item_obj);
                    all_turns.push(NormalizedTurn {
                        id: None,
                        role: NormalizedTurnRole::Tool,
                        content: output,
                        is_user_text: false,
                        call_id: (!call_id.is_empty()).then_some(call_id),
                        tool_name: Some("tool_search".to_string()),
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
        let mut workspace_roots = environment_context
            .as_deref()
            .map(extract_workspace_roots)
            .unwrap_or_default();
        if let Some(ref cwd) = workspace_cwd {
            if !workspace_roots.iter().any(|r| r == cwd) {
                workspace_roots.insert(0, cwd.clone());
            }
        }
        let mut available_skills: Vec<NormalizedHostSkill> = Vec::new();
        let mut seen_available_names = BTreeSet::new();
        for raw_skill_text in &raw_host_skill_texts {
            for entry in extract_host_skills(raw_skill_text, &workspace_roots) {
                let key = entry.name.trim().to_ascii_lowercase();
                if key.is_empty() || !seen_available_names.insert(key) {
                    continue;
                }
                available_skills.push(entry);
            }
        }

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
            structured_json_schema,
            structured_json_strict,
            available_skills,
            selected_skills,
            task_anchor: None,
            handoff_context_summary: None,
        })
    }
}

fn merge_tools_from_value(value: Option<&Value>, out: &mut Vec<NormalizedTool>) {
    let parsed = parse_tools(value);
    for tool in parsed {
        let qualified = tool.identity().qualified_name.clone();
        if !out
            .iter()
            .any(|existing| existing.identity().qualified_name == qualified)
        {
            out.push(tool);
        }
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
        if tool_type == "namespace" {
            let ns_name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
            if let Some(sub_tools) = obj.get("tools").and_then(Value::as_array) {
                for sub in sub_tools {
                    if let Some(mut sub_obj) = sub.as_object().cloned() {
                        if !ns_name.is_empty() {
                            if let Some(raw_sub) = sub_obj.get("name").and_then(Value::as_str) {
                                let sub_trimmed = raw_sub.trim();
                                if !sub_trimmed.is_empty() && !sub_trimmed.contains('.') {
                                    sub_obj.insert(
                                        "name".to_string(),
                                        Value::String(format!("{ns_name}.{sub_trimmed}")),
                                    );
                                }
                            }
                        }
                        if let Some(parsed) = parse_single_tool(&sub_obj) {
                            out.push(parsed);
                        }
                    }
                }
            }
            continue;
        }
        if let Some(parsed) = parse_single_tool(obj) {
            out.push(parsed);
        }
    }
    out
}

fn parse_single_tool(obj: &Map<String, Value>) -> Option<NormalizedTool> {
    let tool_type = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("function");
    let raw_name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
    if tool_type == "tool_search" {
        return Some(NormalizedTool::Function(NormalizedFunctionTool {
            is_tool_search: true,
            identity: NormalizedToolIdentity {
                namespace: None,
                name: "tool_search".to_string(),
                qualified_name: "tool_search".to_string(),
            },
            description: obj
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Tìm kiếm và mở khóa các công cụ ẩn.")
                .to_string(),
            strict: None,
            raw_parameters: obj
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({ "type": "object", "properties": { "query": { "type": "string" } } })),
        }));
    }
    if raw_name.is_empty() {
        return None;
    }
    let identity = split_tool_identity(raw_name);
    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if tool_type == "custom" {
        Some(NormalizedTool::Custom(NormalizedCustomTool {
            identity,
            description,
            format: obj.get("format").cloned(),
        }))
    } else {
        Some(NormalizedTool::Function(NormalizedFunctionTool {
            is_tool_search: identity.name == "tool_search",
            identity,
            description,
            strict: obj.get("strict").and_then(Value::as_bool),
            raw_parameters: obj
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new())),
        }))
    }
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
    if kind != "function_call" && kind != "custom_tool_call" && kind != "tool_search_call" {
        return;
    }
    let Some(call_id) = obj
        .get("call_id")
        .or_else(|| obj.get("id"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let tool_name = if kind == "tool_search_call" {
        "tool_search".to_string()
    } else {
        obj.get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string()
    };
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
            "tool_search_output" => {
                let call_id = obj
                    .get("call_id")
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let meta = call_meta.get(&call_id);
                results.push(NormalizedToolResult {
                    call_id,
                    tool_name: Some("tool_search".to_string()),
                    call_summary: meta.and_then(|m| m.call_summary.clone()),
                    kind: ToolResultKind::Function,
                    output: format_tool_search_output(obj),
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

fn format_tool_search_output(obj: &Map<String, Value>) -> String {
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("completed");
    let unlocked = parse_tools(obj.get("tools"));
    if unlocked.is_empty() {
        if let Some(raw_out) = obj.get("output") {
            return value_to_output_string(Some(raw_out));
        }
        return format!("status: {status}\n(Không tìm thấy tool phù hợp)");
    }

    let mut lines = vec![format!(
        "status: {status}\nĐã mở khóa {} tool:",
        unlocked.len()
    )];
    for tool in unlocked {
        let id = tool.identity();
        let desc = match &tool {
            NormalizedTool::Function(f) => f.description.trim(),
            NormalizedTool::Custom(c) => c.description.trim(),
        };
        let params = match &tool {
            NormalizedTool::Function(f) => {
                serde_json::to_string(&f.raw_parameters).unwrap_or_else(|_| "{}".to_string())
            }
            NormalizedTool::Custom(c) => c
                .format
                .as_ref()
                .and_then(|v| serde_json::to_string(v).ok())
                .unwrap_or_else(|| "{}".to_string()),
        };
        if desc.is_empty() {
            lines.push(format!(
                "- `{}` — parameters: `{params}`",
                id.qualified_name
            ));
        } else {
            lines.push(format!(
                "- `{}`: {desc} — parameters: `{params}`",
                id.qualified_name
            ));
        }
    }
    lines.join("\n")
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

    #[test]
    fn collects_parallel_tool_search_outputs_with_exec_command_and_merges_tools() {
        let payload = serde_json::json!({
            "model": "gemini/auto",
            "tools": [
                { "type": "tool_search" },
                {
                    "type": "function",
                    "name": "exec_command",
                    "description": "Chạy lệnh shell",
                    "parameters": { "type": "object", "properties": { "cmd": { "type": "string" } } }
                }
            ],
            "input": [
                { "role": "user", "content": "Kiểm tra schedule, telegram và CI run" },
                { "type": "tool_search_call", "call_id": "call_s1", "arguments": { "query": "codex_schedule schedule" } },
                { "type": "tool_search_call", "call_id": "call_s2", "arguments": { "query": "codex_telegram telegram" } },
                { "type": "function_call", "call_id": "call_e1", "name": "exec_command", "arguments": "{\"cmd\":\"gh run view 123\"}" },
                {
                    "type": "tool_search_output",
                    "call_id": "call_s1",
                    "status": "completed",
                    "tools": [
                        {
                            "type": "namespace",
                            "name": "mcp__codex_schedule",
                            "tools": [
                                {
                                    "type": "function",
                                    "name": "create",
                                    "description": "Tạo lịch tự động",
                                    "parameters": { "type": "object", "properties": { "cron": { "type": "string" } } }
                                }
                            ]
                        }
                    ]
                },
                {
                    "type": "tool_search_output",
                    "call_id": "call_s2",
                    "status": "completed",
                    "tools": [
                        {
                            "type": "function",
                            "name": "mcp__codex_telegram.send_message",
                            "description": "Gửi tin nhắn Telegram",
                            "parameters": { "type": "object", "properties": { "text": { "type": "string" } } }
                        }
                    ]
                },
                { "type": "function_call_output", "call_id": "call_e1", "output": "status: completed" }
            ]
        });

        let norm = CodexPayloadNormalizer::normalize(&payload).expect("normalize ok");
        assert_eq!(norm.trailing_tool_results.len(), 3);
        assert_eq!(
            norm.trailing_tool_results[0].tool_name.as_deref(),
            Some("tool_search")
        );
        assert_eq!(norm.trailing_tool_results[0].call_id, "call_s1");
        assert!(norm.trailing_tool_results[0]
            .output
            .contains("mcp__codex_schedule.create"));
        assert!(norm.trailing_tool_results[0].output.contains("\"cron\""));

        assert_eq!(
            norm.trailing_tool_results[1].tool_name.as_deref(),
            Some("tool_search")
        );
        assert_eq!(norm.trailing_tool_results[1].call_id, "call_s2");
        assert!(norm.trailing_tool_results[1]
            .output
            .contains("mcp__codex_telegram.send_message"));

        assert_eq!(
            norm.trailing_tool_results[2].tool_name.as_deref(),
            Some("exec_command")
        );
        assert_eq!(norm.trailing_tool_results[2].call_id, "call_e1");

        // Xác nhận các tool mới mở khóa đã được hợp nhất vào `norm.tools`.
        assert!(norm
            .tools
            .iter()
            .any(|t| t.identity().qualified_name == "mcp__codex_schedule.create"));
        assert!(norm
            .tools
            .iter()
            .any(|t| t.identity().qualified_name == "mcp__codex_telegram.send_message"));

        // Xác nhận prompt compiler xuất đầy đủ 3 khối `[[RESULT]]`.
        let compiled =
            crate::WebPromptCompiler::compile(&crate::PromptCompileInput::new(&norm, false));
        assert_eq!(compiled.final_prompt.matches("[[RESULT ").count(), 3);
        assert!(compiled
            .final_prompt
            .contains("id=\"call_s1\" name=\"tool_search\""));
        assert!(compiled
            .final_prompt
            .contains("id=\"call_s2\" name=\"tool_search\""));
        assert!(compiled
            .final_prompt
            .contains("id=\"call_e1\" name=\"exec_command\""));
    }

    #[test]
    fn normalizes_codex_host_skills_and_selected_skill_without_polluting_turns() {
        let payload = serde_json::json!({
            "model": "gemini/auto",
            "input": [
                {
                    "role": "developer",
                    "content": "<environment_context><cwd>/Users/demo/podcast</cwd><workspace_roots><root>/Users/demo/podcast</root></workspace_roots></environment_context>"
                },
                {
                    "role": "user",
                    "content": "<skills_instructions>\n### Skill roots\n- `ws` = `/Users/demo/podcast/.agents/skills`\n- `home` = `/Users/demo/.codex/skills`\n### Available skills\n- daily-podcast-operator: Operate studio (file: ws/daily-podcast-operator/SKILL.md)\n- gemini-image: Gen image (file: home/gemini-image/SKILL.md)\n- openai-docs: System docs (file: home/.system/openai-docs/SKILL.md)\n</skills_instructions>"
                },
                {
                    "role": "user",
                    "content": "<skill>\n<name>daily-podcast-operator</name>\n<path>/Users/demo/podcast/.agents/skills/daily-podcast-operator/SKILL.md</path>\nBody podcast\n</skill>"
                },
                {
                    "role": "user",
                    "content": "bạn có skill nào"
                }
            ]
        });

        let norm = CodexPayloadNormalizer::normalize(&payload).expect("normalize ok");
        assert_eq!(norm.available_skills.len(), 3);
        assert_eq!(norm.available_skills[0].name, "daily-podcast-operator");
        assert_eq!(norm.available_skills[0].source, "workspace");
        assert_eq!(norm.available_skills[1].source, "user");
        assert_eq!(norm.available_skills[2].source, "system");
        assert_eq!(norm.selected_skills.len(), 1);
        assert_eq!(norm.selected_skills[0].name, "daily-podcast-operator");
        assert_eq!(norm.selected_skills[0].body, "Body podcast");
        assert_eq!(
            norm.latest_user_instruction.as_deref(),
            Some("bạn có skill nào")
        );
        assert!(norm.prior_history.is_empty());
    }
}
