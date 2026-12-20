//! Tổng hợp tiêu đề hội thoại cục bộ (`thread_title` local synthesis) giúp Codex CLI
//! không phải mở trình duyệt Chrome chỉ để đặt tên một đoạn chat ngắn.

use hub_core::NormalizedCodexRequest;

const TITLE_TRIGGER_PHRASES: &[&str] = &[
    "generate a concise title",
    "generate a short title",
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

const MAX_TITLE_CHARS: usize = 60;
const MAX_TITLE_WORDS: usize = 8;

/// Nhận diện yêu cầu sinh tiêu đề thread tự động của Codex CLI và trả tiêu đề cục bộ
/// (trả JSON `{"title":"..."}` nếu prompt yêu cầu định dạng JSON, ngược lại plain text).
pub fn synthesize_local_thread_title(req: &NormalizedCodexRequest) -> Option<String> {
    if !req.tools.is_empty() || !req.trailing_tool_results.is_empty() {
        return None;
    }

    let user_text = req.latest_user_instruction.as_deref().unwrap_or("").trim();
    let dev_text = req.developer_instructions.join("\n");
    let sys_text = req.system_instructions.join("\n");
    let combined_lower = format!("{sys_text}\n{dev_text}\n{user_text}").to_ascii_lowercase();

    let triggered = TITLE_TRIGGER_PHRASES
        .iter()
        .any(|p| combined_lower.contains(p))
        || (combined_lower.contains("\"title\"") && combined_lower.contains("title"));
    if !triggered {
        return None;
    }

    let source = extract_subject_text(req, user_text);
    let title = build_short_title(&source);
    if title.is_empty() {
        return None;
    }

    let wants_json = combined_lower.contains("{\"title\"")
        || combined_lower.contains("json object")
        || combined_lower.contains("respond in json")
        || combined_lower.contains("return json")
        || combined_lower.contains("valid json");

    if wants_json {
        Some(serde_json::json!({ "title": title }).to_string())
    } else {
        Some(title)
    }
}

fn extract_subject_text(req: &NormalizedCodexRequest, user_text: &str) -> String {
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

    // Tìm dòng nội dung gốc nằm sau dấu `:` hoặc dòng không phải câu lệnh tạo title.
    for marker in [
        "Conversation:",
        "Message:",
        "Prompt:",
        "User:",
        "Nội dung:",
        "Yêu cầu:",
    ] {
        if let Some((_, rest)) = user_text.split_once(marker) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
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

    user_text.to_string()
}

fn looks_like_title_instruction(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    TITLE_TRIGGER_PHRASES.iter().any(|p| lower.contains(p))
        || lower.starts_with("return only")
        || lower.starts_with("output only")
        || lower.starts_with("respond with")
        || lower.starts_with("{\"title\"")
}

fn build_short_title(raw: &str) -> String {
    let cleaned = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim_start_matches(['#', '-', '*', '>', '`', '"', '\''])
        .replace(['`', '*', '"'], "");

    let words: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .take(MAX_TITLE_WORDS)
        .collect();
    let joined = words
        .join(" ")
        .trim_end_matches(['.', ',', ':', ';', '!', '?'])
        .to_string();

    if joined.chars().count() <= MAX_TITLE_CHARS {
        joined
    } else {
        let mut head: String = joined
            .chars()
            .take(MAX_TITLE_CHARS.saturating_sub(3))
            .collect();
        if let Some(pos) = head.rfind(' ') {
            if pos >= 12 {
                head.truncate(pos);
            }
        }
        format!("{head}...")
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
        }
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
