//! Lưu vết digest phiên Assistant (`AssistantPromptSessionStore`) để chống lặp Turn 2+,
//! tính toán `AssistantToolDelta` và phát hiện gọi lặp công cụ vừa thất bại.

use hub_core::{NormalizedCodexRequest, NormalizedTool};
use hub_protocol::{
    is_hidden_assistant_tool, is_hidden_deferred_namespace, AssistantToolDelta,
    AssistantTurnDirectives, StrictWebToolCall,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// Tính SHA-256 hex đầy đủ (64 ký tự).
pub fn sha256_hex_full(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Tính SHA-256 hex ngắn 16 ký tự (`""` nếu đầu vào rỗng).
pub fn sha256_hex_16(input: &str) -> String {
    if input.trim().is_empty() {
        return String::new();
    }
    let full = sha256_hex_full(input);
    full[..16].to_string()
}

/// Loại bỏ dòng `- Thời gian: ...` trước khi băm `environment_context`
/// để tránh mọi Turn 2+ đều bị đánh dấu là đổi môi trường.
pub fn normalize_environment_for_digest(env: &str) -> String {
    env.lines()
        .filter(|line| {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            let without_bullet = lower
                .strip_prefix("- ")
                .or_else(|| lower.strip_prefix("* "))
                .unwrap_or(&lower)
                .trim();
            !without_bullet.starts_with("thời gian:")
                && !without_bullet.starts_with("thời gian :")
                && !without_bullet.starts_with("current time:")
        })
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Tạo chữ ký chuẩn hóa cho danh sách tool calls để phát hiện lặp y hệt lệnh vừa lỗi.
pub fn canonical_tool_calls_signature(calls: &[StrictWebToolCall]) -> String {
    let compact: Vec<serde_json::Value> = calls
        .iter()
        .map(|c| {
            serde_json::json!({
                "n": c.name,
                "a": c.arguments,
            })
        })
        .collect();
    serde_json::to_string(&compact).unwrap_or_else(|_| "[]".to_string())
}

fn tool_digest(tool: &NormalizedTool) -> String {
    let raw = match tool {
        NormalizedTool::Function(f) => serde_json::json!({
            "kind": "function",
            "q": f.identity.qualified_name,
            "d": f.description,
            "p": f.raw_parameters,
        }),
        NormalizedTool::Custom(c) => serde_json::json!({
            "kind": "custom",
            "q": c.identity.qualified_name,
            "d": c.description,
            "f": c.format,
        }),
    };
    sha256_hex_16(&raw.to_string())
}

fn collect_visible_tool_digests(tools: &[NormalizedTool]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for tool in tools {
        if is_hidden_assistant_tool(tool) {
            continue;
        }
        map.insert(tool.identity().qualified_name.clone(), tool_digest(tool));
    }
    map
}

fn collect_visible_deferred(deferred: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for ns in deferred {
        let trimmed = ns.trim();
        if is_hidden_deferred_namespace(trimmed) {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
struct AssistantSessionSnapshot {
    conv_key: Option<String>,
    env_digest: String,
    user_digest: String,
    available_skills_digest: String,
    selected_skills_digest: String,
    tool_digests: BTreeMap<String, String>,
    deferred_namespaces: Vec<String>,
    last_tool_call_signature: Option<String>,
}

/// Kho snapshot trạng thái prompt Assistant theo `conversation_key` (in-process).
#[derive(Default)]
pub struct AssistantPromptSessionStore {
    entries: Mutex<HashMap<String, AssistantSessionSnapshot>>,
}

impl AssistantPromptSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_snapshot(&self, key: &str) -> bool {
        self.entries
            .lock()
            .ok()
            .is_some_and(|m| m.contains_key(key))
    }

    pub fn reset(&self, key: &str) {
        if let Ok(mut map) = self.entries.lock() {
            map.remove(key);
        }
    }

    /// Xóa toàn bộ snapshot gắn với `conv_key` trên mọi profile (dùng khi xóa `remote_conversation_id`).
    pub fn reset_by_conv_key(&self, conv_key: &str) {
        let trimmed = conv_key.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut map) = self.entries.lock() {
            map.retain(|_, snap| snap.conv_key.as_deref() != Some(trimmed));
        }
    }

    pub fn last_tool_call_signature(&self, key: &str) -> Option<String> {
        self.entries
            .lock()
            .ok()
            .and_then(|m| m.get(key).and_then(|s| s.last_tool_call_signature.clone()))
    }

    pub fn set_last_tool_call_signature(&self, key: &str, sig: String) {
        if let Ok(mut map) = self.entries.lock() {
            let entry = map.entry(key.to_string()).or_default();
            entry.last_tool_call_signature = Some(sig);
        }
    }

    pub fn resolve_turn_directives(
        &self,
        key: &str,
        is_new_conversation: bool,
        req: &NormalizedCodexRequest,
        avail_skills_digest: &str,
        sel_skills_digest: &str,
        pending_schema_error: Option<(String, String, String)>,
    ) -> AssistantTurnDirectives {
        let has_tool_results = !req.trailing_tool_results.is_empty();
        let has_env = req
            .environment_context
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_user = req
            .latest_user_instruction
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_avail_skills = !avail_skills_digest.is_empty();
        let has_sel_skills = !sel_skills_digest.is_empty();

        if is_new_conversation {
            self.reset(key);
            let tool_delta =
                pending_schema_error.map(|(tool_name, code, msg)| AssistantToolDelta {
                    failed_tool_name: Some(tool_name),
                    failed_error_code: Some(code),
                    failed_error_message: Some(msg),
                    ..Default::default()
                });
            return AssistantTurnDirectives {
                include_environment: has_env,
                include_user_instruction: has_user,
                include_available_skills: has_avail_skills,
                include_selected_skills: has_sel_skills,
                tool_delta,
            };
        }

        let snap = self.entries.lock().ok().and_then(|m| m.get(key).cloned());
        let Some(prev) = snap else {
            return AssistantTurnDirectives {
                include_environment: has_env,
                include_user_instruction: has_user,
                include_available_skills: has_avail_skills,
                include_selected_skills: has_sel_skills,
                tool_delta: pending_schema_error.map(|(tool_name, code, msg)| AssistantToolDelta {
                    failed_tool_name: Some(tool_name),
                    failed_error_code: Some(code),
                    failed_error_message: Some(msg),
                    ..Default::default()
                }),
            };
        };

        let cur_env_digest = req
            .environment_context
            .as_deref()
            .map(normalize_environment_for_digest)
            .map(|s| sha256_hex_16(&s))
            .unwrap_or_default();
        let cur_user_digest = req
            .latest_user_instruction
            .as_deref()
            .map(str::trim)
            .map(sha256_hex_16)
            .unwrap_or_default();

        let include_environment = has_env && cur_env_digest != prev.env_digest;
        let include_user_instruction =
            has_user && (!has_tool_results || cur_user_digest != prev.user_digest);
        let include_available_skills = has_avail_skills
            && !has_tool_results
            && avail_skills_digest != prev.available_skills_digest;
        let include_selected_skills = has_sel_skills
            && (!has_tool_results || sel_skills_digest != prev.selected_skills_digest);

        let cur_tool_digests = collect_visible_tool_digests(&req.tools);
        let mut added_tools = Vec::new();
        for tool in &req.tools {
            if is_hidden_assistant_tool(tool) {
                continue;
            }
            let q = &tool.identity().qualified_name;
            if let Some(cur_d) = cur_tool_digests.get(q) {
                if prev.tool_digests.get(q) != Some(cur_d) {
                    added_tools.push(tool.clone());
                }
            }
        }
        let removed_tool_names: Vec<String> = prev
            .tool_digests
            .keys()
            .filter(|q| !cur_tool_digests.contains_key(*q))
            .cloned()
            .collect();

        let cur_deferred = collect_visible_deferred(&req.deferred_namespaces);
        let added_deferred_namespaces: Vec<String> = cur_deferred
            .iter()
            .filter(|ns| !prev.deferred_namespaces.contains(*ns))
            .cloned()
            .collect();
        let removed_deferred_namespaces: Vec<String> = prev
            .deferred_namespaces
            .iter()
            .filter(|ns| !cur_deferred.contains(*ns))
            .cloned()
            .collect();

        let (failed_tool_name, failed_error_code, failed_error_message) = match pending_schema_error
        {
            Some((t, c, m)) => (Some(t), Some(c), Some(m)),
            None => (None, None, None),
        };

        let delta = AssistantToolDelta {
            added_tools,
            removed_tool_names,
            added_deferred_namespaces,
            removed_deferred_namespaces,
            failed_tool_name,
            failed_error_code,
            failed_error_message,
        };

        AssistantTurnDirectives {
            include_environment,
            include_user_instruction,
            include_available_skills,
            include_selected_skills,
            tool_delta: (!delta.is_empty()).then_some(delta),
        }
    }

    pub fn commit_turn_prompt(
        &self,
        key: &str,
        req: &NormalizedCodexRequest,
        avail_skills_digest: &str,
        sel_skills_digest: &str,
    ) {
        self.commit_turn_prompt_with_conv_key(
            key,
            None,
            req,
            avail_skills_digest,
            sel_skills_digest,
        );
    }

    pub fn commit_turn_prompt_with_conv_key(
        &self,
        key: &str,
        conv_key: Option<&str>,
        req: &NormalizedCodexRequest,
        avail_skills_digest: &str,
        sel_skills_digest: &str,
    ) {
        let env_digest = req
            .environment_context
            .as_deref()
            .map(normalize_environment_for_digest)
            .map(|s| sha256_hex_16(&s))
            .unwrap_or_default();
        let user_digest = req
            .latest_user_instruction
            .as_deref()
            .map(str::trim)
            .map(sha256_hex_16)
            .unwrap_or_default();
        let tool_digests = collect_visible_tool_digests(&req.tools);
        let deferred_namespaces = collect_visible_deferred(&req.deferred_namespaces);
        let normalized_conv_key = conv_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        if let Ok(mut map) = self.entries.lock() {
            let entry = map.entry(key.to_string()).or_default();
            if normalized_conv_key.is_some() {
                entry.conv_key = normalized_conv_key;
            }
            entry.env_digest = env_digest;
            entry.user_digest = user_digest;
            if !avail_skills_digest.is_empty() {
                entry.available_skills_digest = avail_skills_digest.to_string();
            }
            if !sel_skills_digest.is_empty() {
                entry.selected_skills_digest = sel_skills_digest.to_string();
            }
            entry.tool_digests = tool_digests;
            entry.deferred_namespaces = deferred_namespaces;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        CollaborationMode, NormalizedFunctionTool, NormalizedToolIdentity, NormalizedToolResult,
        ToolResultKind,
    };
    use serde_json::json;

    fn sample_tool(name: &str, desc: &str) -> NormalizedTool {
        NormalizedTool::Function(NormalizedFunctionTool {
            identity: NormalizedToolIdentity {
                namespace: None,
                name: name.into(),
                qualified_name: name.into(),
            },
            description: desc.into(),
            strict: None,
            is_tool_search: false,
            raw_parameters: json!({"type":"object","properties":{}}),
        })
    }

    fn base_req() -> NormalizedCodexRequest {
        NormalizedCodexRequest {
            model: "gemini/auto".into(),
            stream: false,
            thread_id: Some("assistant:t1".into()),
            turn_id: None,
            system_instructions: Vec::new(),
            environment_context: Some(
                "- Thư mục làm việc (cwd): /demo\n- Thời gian: 2026-12-22 08:00".into(),
            ),
            permission_context: None,
            workspace_cwd: None,
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some("Kiểm tra dự án".into()),
            trailing_tool_results: Vec::new(),
            tools: vec![sample_tool("exec_command", "Run")],
            deferred_namespaces: vec!["mcp__assistant_telegram".into()],
            execution_policy: hub_core::NormalizedExecutionPolicy::default(),
            collaboration_mode: CollaborationMode::Default,
            images: Vec::new(),
            structured_json_output: false,
            structured_json_schema_name: None,
            structured_json_schema_properties: Vec::new(),
            structured_json_schema: None,
            structured_json_strict: None,
            available_skills: Vec::new(),
            selected_skills: Vec::new(),
            task_anchor: None,
            handoff_context_summary: None,
        }
    }

    #[test]
    fn suppresses_repeated_env_user_and_emits_tool_delta() {
        let store = AssistantPromptSessionStore::new();
        let req1 = base_req();
        let d1 = store.resolve_turn_directives("k1", true, &req1, "avail1", "sel1", None);
        assert!(d1.include_environment);
        assert!(d1.include_user_instruction);
        assert!(d1.include_available_skills);
        assert!(d1.include_selected_skills);
        store.commit_turn_prompt("k1", &req1, "avail1", "sel1");

        // Turn 2: chỉ đổi dòng "- Thời gian:" và có trailing tool result -> không lặp env, user, skills!
        let mut req2 = base_req();
        req2.environment_context =
            Some("- Thư mục làm việc (cwd): /demo\n- Thời gian: 2026-12-22 09:59".into());
        req2.trailing_tool_results.push(NormalizedToolResult {
            call_id: "c1".into(),
            tool_name: Some("exec_command".into()),
            call_summary: None,
            kind: ToolResultKind::Function,
            output: "ok".into(),
        });
        req2.tools.push(sample_tool("read_file", "Read"));
        req2.deferred_namespaces.push("mcp__agent_desktop".into());

        let d2 = store.resolve_turn_directives("k1", false, &req2, "avail1", "sel1", None);
        assert!(!d2.include_environment);
        assert!(!d2.include_user_instruction);
        assert!(!d2.include_available_skills);
        assert!(!d2.include_selected_skills);
        let delta = d2.tool_delta.expect("expected delta");
        assert_eq!(delta.added_tools.len(), 1);
        assert_eq!(delta.added_tools[0].identity().qualified_name, "read_file");
        assert_eq!(delta.added_deferred_namespaces, vec!["mcp__agent_desktop"]);

        // Kiểm tra strip dòng thời gian
        assert_eq!(
            normalize_environment_for_digest("- cwd: /a\n- Thời gian: 10:00"),
            normalize_environment_for_digest("- cwd: /a\n- Thời gian: 11:00")
        );
    }

    #[test]
    fn reset_by_conv_key_clears_all_profiles_for_same_thread() {
        let store = AssistantPromptSessionStore::new();
        let req = base_req();
        store.commit_turn_prompt_with_conv_key("k_p1", Some("assistant:t1"), &req, "a", "s");
        store.commit_turn_prompt_with_conv_key("k_p2", Some("assistant:t1"), &req, "a", "s");
        store.commit_turn_prompt_with_conv_key("k_other", Some("assistant:t2"), &req, "a", "s");

        assert!(store.has_snapshot("k_p1"));
        assert!(store.has_snapshot("k_p2"));
        assert!(store.has_snapshot("k_other"));

        store.reset_by_conv_key("assistant:t1");
        assert!(!store.has_snapshot("k_p1"));
        assert!(!store.has_snapshot("k_p2"));
        assert!(store.has_snapshot("k_other"));
    }
}
