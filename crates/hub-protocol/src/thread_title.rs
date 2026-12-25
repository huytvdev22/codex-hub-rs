//! Tổng hợp tiêu đề hội thoại cục bộ (`thread_title` local synthesis) giúp Codex CLI
//! không phải mở trình duyệt Chrome chỉ để đặt tên một đoạn chat ngắn.

use hub_core::NormalizedCodexRequest;

const TITLE_TRIGGER_PHRASES: &[&str] = &[
    "provide a short title for a task",
    "short title for a task",
    "concise title for a task",
    "title and description",
    "title and a short description",
    "generate a concise title",
    "generate a short title",
    "generate a title",
    "short title for this conversation",
    "concise title for this conversation",
    "title for this conversation",
    "title for this thread",
    "thread title",
    "summarize this conversation into a title",
    "create a concise title",
    "đặt tiêu đề ngắn",
    "tạo tiêu đề ngắn",
];

const MAX_TITLE_CHARS: usize = 36;
const MAX_DESCRIPTION_CHARS: usize = 100;

/// Nhận diện yêu cầu sinh tiêu đề thread tự động của Codex CLI / Desktop và trả kết quả cục bộ `0ms`
/// (trả `{"title":"...","description":"..."}` cho `codex_output_schema`, `{"title":"..."}` cho JSON thường, hoặc plain text).
pub fn synthesize_local_thread_title(req: &NormalizedCodexRequest) -> Option<String> {
    if !req.tools.is_empty() || !req.trailing_tool_results.is_empty() {
        return None;
    }

    let user_text = req.latest_user_instruction.as_deref().unwrap_or("").trim();
    let dev_text = req.developer_instructions.join("\n");
    let sys_text = req.system_instructions.join("\n");
    let combined_lower = format!("{sys_text}\n{dev_text}\n{user_text}").to_ascii_lowercase();

    let schema_has_title = req
        .structured_json_schema_properties
        .iter()
        .any(|p| p.eq_ignore_ascii_case("title"));
    let schema_has_description = req
        .structured_json_schema_properties
        .iter()
        .any(|p| p.eq_ignore_ascii_case("description"));
    let is_codex_title_schema = req.structured_json_output
        && schema_has_title
        && schema_has_description
        && (req.structured_json_schema_name.as_deref() == Some("codex_output_schema")
            || combined_lower.contains("title"));

    let triggered = is_codex_title_schema
        || TITLE_TRIGGER_PHRASES
            .iter()
            .any(|p| combined_lower.contains(p))
        || (combined_lower.contains("\"title\"") && combined_lower.contains("title"));
    if !triggered {
        return None;
    }

    let source = extract_subject_text(req, user_text);
    let cleaned_source = strip_context_wrappers(&source);
    let title = {
        let built = build_short_title(&cleaned_source, MAX_TITLE_CHARS);
        if built.is_empty() {
            "New chat".to_string()
        } else {
            built
        }
    };

    let wants_description = schema_has_description
        || combined_lower.contains("title and description")
        || combined_lower.contains("title and a short description")
        || combined_lower.contains("\"description\"");
    let wants_json = req.structured_json_output
        || wants_description
        || combined_lower.contains("{\"title\"")
        || combined_lower.contains("json object")
        || combined_lower.contains("respond in json")
        || combined_lower.contains("return json")
        || combined_lower.contains("valid json");

    if wants_description {
        let desc = build_short_title(&cleaned_source, MAX_DESCRIPTION_CHARS);
        let description = if desc.is_empty() {
            "New Codex conversation".to_string()
        } else {
            desc
        };
        Some(serde_json::json!({ "title": title, "description": description }).to_string())
    } else if wants_json {
        Some(serde_json::json!({ "title": title }).to_string())
    } else {
        Some(title)
    }
}

fn strip_context_wrappers(raw_text: &str) -> String {
    let mut text = raw_text.to_string();
    for tag in [
        "environment_context",
        "skills_instructions",
        "permissions instructions",
        "tools",
    ] {
        let open_pat = format!("<{tag}");
        let close_pat = format!("</{tag}>");
        loop {
            let lower = text.to_ascii_lowercase();
            let Some(start) = lower.find(&open_pat) else {
                break;
            };
            let after_start = &lower[start..];
            let Some(rel_end) = after_start.find(&close_pat) else {
                break;
            };
            let end = start + rel_end + close_pat.len();
            text.replace_range(start..end, " ");
        }
    }
    text.replace(['`', '*', '~', '>', '#'], " ")
        .trim()
        .to_string()
}

fn extract_subject_text(req: &NormalizedCodexRequest, user_text: &str) -> String {
    let user_lower = user_text.to_ascii_lowercase();
    for marker in [
        "user prompt:",
        "conversation:",
        "message:",
        "prompt:",
        "task:",
        "input:",
        "user:",
        "nội dung:",
        "yêu cầu:",
    ] {
        if let Some(pos) = user_lower.find(marker) {
            let rest = user_text[pos + marker.len()..].trim();
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }

    if let Some(last_prior) = req
        .prior_history
        .iter()
        .rev()
        .find(|t| matches!(t.role, hub_core::NormalizedTurnRole::User))
    {
        let content = last_prior.content.trim();
        if !content.is_empty() && !looks_like_title_instruction(content) {
            return content.to_string();
        }
    }

    for line in user_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !looks_like_title_instruction(trimmed) {
            return trimmed.to_string();
        }
    }

    String::new()
}

fn looks_like_title_instruction(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    TITLE_TRIGGER_PHRASES.iter().any(|p| lower.contains(p))
        || lower.starts_with("return only")
        || lower.starts_with("output only")
        || lower.starts_with("respond with")
        || lower.starts_with("{\"title\"")
}

fn build_short_title(raw: &str, max_chars: usize) -> String {
    let cleaned = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim_start_matches(['#', '-', '*', '>', '`', '"', '\''])
        .replace(['`', '*', '"'], "");

    let single_line = cleaned
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', ',', ':', ';', '!', '?'])
        .to_string();

    if single_line.chars().count() <= max_chars {
        single_line
    } else {
        let mut head: String = single_line
            .chars()
            .take(max_chars.saturating_sub(3))
            .collect();
        if let Some(pos) = head.rfind(' ') {
            if pos >= (max_chars / 3).max(8) {
                head.truncate(pos);
            }
        }
        format!("{}...", head.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{NormalizedTurn, NormalizedTurnRole};

    fn base_req(user: &str) -> NormalizedCodexRequest {
        NormalizedCodexRequest {
            model: "gemini/auto".to_string(),
            stream: false,
            thread_id: Some("t1".to_string()),
            turn_id: None,
            system_instructions: Vec::new(),
            environment_context: None,
            permission_context: None,
            workspace_cwd: None,
            developer_instructions: Vec::new(),
            prior_history: Vec::new(),
            latest_user_instruction: Some(user.to_string()),
            trailing_tool_results: Vec::new(),
            tools: Vec::new(),
            deferred_namespaces: Vec::new(),
            execution_policy: hub_core::NormalizedExecutionPolicy::default(),
            collaboration_mode: hub_core::CollaborationMode::Default,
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
    fn synthesizes_codex_desktop_schema_title_and_description_locally() {
        let mut req = base_req(
            "Provide a short title for a task and a short description.\n<environment_context>cwd=/tmp</environment_context>\nUser prompt: Tạo file HTML mẫu trong dự án 5.test-todo bằng apply_patch qua cầu nối cục bộ",
        );
        req.structured_json_output = true;
        req.structured_json_schema_name = Some("codex_output_schema".into());
        req.structured_json_schema_properties = vec!["title".into(), "description".into()];

        let out = synthesize_local_thread_title(&req).expect("codex_output_schema title");
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid json");
        let title = parsed["title"].as_str().expect("title str");
        let desc = parsed["description"].as_str().expect("description str");
        assert!(title.starts_with("Tạo file HTML"));
        assert!(title.chars().count() <= 36);
        assert!(desc.contains("5.test-todo"));
        assert!(desc.chars().count() <= 100);

        // Structured JSON khác (không phải title) -> None.
        let mut other = base_req("Trả về danh sách sản phẩm theo JSON schema");
        other.structured_json_output = true;
        other.structured_json_schema_name = Some("products_schema".into());
        other.structured_json_schema_properties = vec!["items".into(), "total".into()];
        assert!(synthesize_local_thread_title(&other).is_none());
    }

    #[test]
    fn synthesizes_plain_and_json_thread_titles_without_false_positives() {
        // Prompt JSON yêu cầu title từ prior history.
        let mut req_json = base_req(
            "Generate a concise title for this conversation in JSON: {\"title\": \"...\"}",
        );
        req_json.prior_history.push(NormalizedTurn {
            id: None,
            role: NormalizedTurnRole::User,
            content: "Tối ưu RAM cho ứng dụng Tauri v2 trên máy Mac M1 16GB".to_string(),
            is_user_text: true,
            call_id: None,
            tool_name: None,
        });
        let out_json = synthesize_local_thread_title(&req_json).expect("json title");
        let parsed: serde_json::Value = serde_json::from_str(&out_json).expect("valid json");
        let title = parsed["title"].as_str().expect("title str");
        assert!(title.contains("Tối ưu RAM"));

        // Prompt plain text có nhãn Prompt:.
        let req_plain = base_req(
            "Generate a short title for this thread.\nPrompt: Sửa lỗi self-deadlock Mutex trong ManagedChromeHost",
        );
        let out_plain = synthesize_local_thread_title(&req_plain).expect("plain title");
        assert!(out_plain.starts_with("Sửa lỗi self-deadlock"));
        assert!(out_plain.chars().count() <= 60);

        // Prompt coding bình thường -> None (không đánh chặn nhầm).
        let req_normal =
            base_req("Hãy viết hàm Rust tính tổng số nguyên tố và giải thích độ phức tạp.");
        assert!(synthesize_local_thread_title(&req_normal).is_none());
    }
}
