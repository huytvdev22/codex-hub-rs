//! Khử boilerplate nội bộ của Codex CLI và trích xuất ngữ cảnh môi trường/quyền hạn/namespace.
//! Dùng bộ quét chuỗi tường minh `O(n)` (không dùng lookaround/backreference vì crate `regex` không hỗ trợ).

use hub_core::{NormalizedApprovalMechanism, NormalizedPermissionContext, NormalizedSandboxMode};

const STRIP_XML_BLOCK_TAGS: &[&str] = &[
    "environment_context",
    "app-context",
    "codex_apps_client_time_context",
    "external_codex_apps_open_page",
    "codex_apps_open_page_instructions",
    "image_resize_notice",
    "command_sessions",
    "recommended_plugins",
    "permissions",
    "sandbox_mode",
    "sandbox",
    "skills_instructions",
    "collaboration_mode",
    "apps_instructions",
    "plugins_instructions",
    "tools",
];

const STRIP_STRAY_TAGS: &[&str] = &[
    "app-context",
    "collaboration_mode",
    "apps_instructions",
    "plugins_instructions",
    "tools",
    "skills_instructions",
    "instructions",
    "command_sessions",
];

const TRANSCRIPT_PROTOCOL_TAGS: &[&str] = &[
    "webResponse",
    "tool_call",
    "custom_tool_call",
    "tool_result",
    "step_note",
];

const CODEX_BOILERPLATE_HEADINGS: &[&str] = &[
    "# Apps (Connectors)",
    "# Plugins",
    "## request_user_input availability",
];

const CODEX_BUILTIN_HEADINGS: &[&str] = &[
    "# Personality",
    "# When to ask the user for permission",
    "# Autonomy and persistence",
    "# Working with the user",
    "# Rules for getting work done",
    "# Using skills",
];

/// Kiểm tra một message `developer` chỉ chứa thẻ trạng thái phụ của Codex (ví dụ `<command_sessions>`),
/// không phải chỉ dẫn mới của user để tránh cắt đứt `trailing_tool_results` (#185).
pub fn is_codex_auxiliary_developer_message(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let known_pairs = [
        ("<command_sessions>", "</command_sessions>"),
        ("<system-reminder>", "</system-reminder>"),
        ("<environment_context>", "</environment_context>"),
    ];
    known_pairs
        .iter()
        .any(|(open, close)| lower.starts_with(open) && lower.ends_with(close))
}

/// Trích nội dung bên trong thẻ `<environment_context>...</environment_context>` đầu tiên tìm thấy.
pub fn extract_environment_context(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let open = "<environment_context>";
    let close = "</environment_context>";
    let start = lower.find(open)?;
    let body_start = start + open.len();
    let rel_end = lower[body_start..].find(close)?;
    let body = text[body_start..body_start + rel_end].trim();
    (!body.is_empty()).then(|| body.to_string())
}

/// Trích đường dẫn workspace (`cwd`) từ nội dung `environment_context`.
pub fn extract_workspace_cwd(env_text: &str) -> Option<String> {
    let lower = env_text.to_ascii_lowercase();
    if let Some(start) = lower.find("<cwd>") {
        let body_start = start + "<cwd>".len();
        if let Some(rel_end) = lower[body_start..].find("</cwd>") {
            let val = env_text[body_start..body_start + rel_end].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    for line in env_text.lines() {
        let trimmed = line.trim();
        let tl = trimmed.to_ascii_lowercase();
        for prefix in ["cwd:", "working directory:", "current working directory:"] {
            if tl.starts_with(prefix) {
                let val = trimmed[prefix.len()..].trim().trim_matches('`');
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

/// Trích danh sách `Deferred tool namespaces:` từ instructions/developer messages.
pub fn extract_deferred_tool_namespaces(text: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !in_block {
            if lower.starts_with("deferred tool namespaces:") {
                in_block = true;
                let rest = trimmed["Deferred tool namespaces:".len()..].trim();
                if !rest.is_empty() && !results.iter().any(|x| x == rest) {
                    results.push(rest.to_string());
                }
            }
            continue;
        }
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || lower.starts_with("</tools>")
            || lower.starts_with("<")
        {
            in_block = false;
            continue;
        }
        let cleaned = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed)
            .trim();
        if !cleaned.is_empty() && !results.iter().any(|x| x == cleaned) {
            results.push(cleaned.to_string());
        }
    }
    results
}

/// Trung hòa các thẻ XML giao thức cũ trong lịch sử hội thoại (`<tool_call>` -> `[tool_call]`)
/// để Web AI không nhầm đó là envelope/lệnh đang chờ thực thi ở cuộc trò chuyện mới.
pub fn sanitize_transcript_protocol_tags(text: &str) -> String {
    if !text.contains('<') {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some((consumed, replaced)) = try_match_protocol_tag(&text[i..]) {
                out.push_str(&replaced);
                i += consumed;
                continue;
            }
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn try_match_protocol_tag(slice: &str) -> Option<(usize, String)> {
    let rest = slice.strip_prefix('<')?;
    let (is_close, after_slash) = match rest.strip_prefix('/') {
        Some(s) => (true, s),
        None => (false, rest),
    };
    let end_rel = after_slash.find('>')?;
    let tag_name = &after_slash[..end_rel];
    let matched = TRANSCRIPT_PROTOCOL_TAGS
        .iter()
        .any(|known| tag_name.eq_ignore_ascii_case(known));
    if !matched {
        return None;
    }
    let total = 1 + usize::from(is_close) + end_rel + 1;
    let slash = if is_close { "/" } else { "" };
    Some((total, format!("[{slash}{tag_name}]")))
}

/// Loại bỏ các khối boilerplate kỹ thuật nội bộ của Codex CLI, giữ nguyên rule dự án (`AGENTS.md`).
pub fn sanitize_codex_boilerplate(text: &str) -> String {
    let mut cleaned = text.to_string();
    for tag in STRIP_XML_BLOCK_TAGS {
        cleaned = strip_xml_blocks(&cleaned, tag);
    }
    cleaned = strip_stray_tags(&cleaned);

    // Xóa các mục markdown boilerplate của Codex (như # Apps (Connectors), # Plugins).
    for heading in CODEX_BOILERPLATE_HEADINGS {
        cleaned = strip_markdown_section(&cleaned, heading);
    }
    cleaned = strip_labeled_block(&cleaned, "Deferred tool namespaces:");

    // Lọc các đoạn hướng dẫn nội bộ request_user_input / update_up_next / Known mode names.
    let mut filtered_lines = Vec::new();
    let mut skip_request_input_para = false;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() {
            skip_request_input_para = false;
            filtered_lines.push(line.to_string());
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with('[') {
            skip_request_input_para = false;
        }
        if lower.starts_with("in default mode, strongly prefer making reasonable assumptions")
            || lower.starts_with("in persistent mode, when the requested result is ready")
            || lower.starts_with("- in persistent mode, when the requested result is ready")
            || lower.starts_with("use the `request_user_input` tool")
            || lower.starts_with("use the request_user_input tool")
            || lower.starts_with("if `request_user_input` returns no answers")
            || lower.starts_with("if request_user_input returns no answers")
            || lower.starts_with("never use the `request_user_input` tool")
            || lower.starts_with("never use the request_user_input tool")
            || lower.starts_with("if explicit user input is required for another reason")
        {
            skip_request_input_para = true;
            continue;
        }
        if skip_request_input_para {
            continue;
        }
        if lower.contains("update_up_next")
            || lower.contains("request_user_input")
            || lower == "known mode names are default and plan."
            || lower == "known mode names are default and plan"
            || lower == "never write a multiple choice question as a textual assistant message."
        {
            continue;
        }
        filtered_lines.push(line.to_string());
    }
    cleaned = filtered_lines.join("\n");

    let is_builtin = cleaned.contains("You are Codex")
        || cleaned.contains("# Rules for getting work done")
        || cleaned.contains("# Personality\nAs Codex")
        || cleaned.contains("Exercise caution when escaping text for execcommand calls");
    if is_builtin {
        cleaned = strip_labeled_block(&cleaned, "You are Codex");
        for heading in CODEX_BUILTIN_HEADINGS {
            cleaned = strip_markdown_section(&cleaned, heading);
        }
    }

    collapse_blank_lines(&cleaned)
}

fn strip_xml_blocks(input: &str, tag: &str) -> String {
    let tag_lower = tag.to_ascii_lowercase();
    let close_pat = format!("</{tag_lower}");
    let open_pat = format!("<{tag_lower}");
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < input.len() {
        let lower = input[pos..].to_ascii_lowercase();
        let Some(rel_start) = find_xml_open_tag(&lower, &open_pat) else {
            out.push_str(&input[pos..]);
            break;
        };
        let abs_start = pos + rel_start;
        out.push_str(&input[pos..abs_start]);

        let after_open = &lower[rel_start..];
        let Some(open_gt) = after_open.find('>') else {
            // Thẻ mở chưa đóng -> bỏ phần mở đầu này tránh nuốt mất toàn bộ nội dung sau.
            pos = abs_start + open_pat.len();
            continue;
        };
        let search_from = rel_start + open_gt + 1;
        if let Some(rel_close) = find_xml_close_tag(&lower[search_from..], &close_pat) {
            let close_start = search_from + rel_close;
            if let Some(close_gt) = lower[close_start..].find('>') {
                pos = pos + close_start + close_gt + 1;
                continue;
            }
        }
        // Không tìm thấy thẻ đóng khớp: chỉ bỏ thẻ mở này để an toàn dữ liệu.
        pos = abs_start + open_gt + 1;
    }
    out
}

fn find_xml_open_tag(lower: &str, open_pat: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(open_pat) {
        let idx = offset + rel;
        let next_b = lower.as_bytes().get(idx + open_pat.len()).copied();
        if matches!(
            next_b,
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(b'/')
        ) {
            return Some(idx);
        }
        offset = idx + open_pat.len();
    }
    None
}

fn find_xml_close_tag(lower: &str, close_pat: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(close_pat) {
        let idx = offset + rel;
        let next_b = lower.as_bytes().get(idx + close_pat.len()).copied();
        if matches!(
            next_b,
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')
        ) {
            return Some(idx);
        }
        offset = idx + close_pat.len();
    }
    None
}

fn strip_stray_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &input[i + 1..];
            let (is_close, after_slash) = match rest.strip_prefix('/') {
                Some(s) => (true, s),
                None => (false, rest),
            };
            if let Some(gt) = after_slash.find('>') {
                let name = after_slash[..gt].trim();
                if STRIP_STRAY_TAGS
                    .iter()
                    .any(|t| name.eq_ignore_ascii_case(t))
                {
                    i += 1 + usize::from(is_close) + gt + 1;
                    continue;
                }
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_markdown_section(input: &str, heading_prefix: &str) -> String {
    let heading_lower = heading_prefix.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut skipping = false;
    for line in input.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if skipping {
            if trimmed.starts_with("# ")
                || (trimmed.starts_with("## ") && !heading_prefix.starts_with("# "))
                || trimmed.starts_with('[')
            {
                skipping = false;
            } else {
                continue;
            }
        }
        if lower.starts_with(&heading_lower) {
            skipping = true;
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

fn strip_labeled_block(input: &str, label_prefix: &str) -> String {
    let label_lower = label_prefix.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut skipping = false;
    for line in input.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if skipping {
            if trimmed.starts_with('#') || trimmed.starts_with('[') {
                skipping = false;
            } else {
                continue;
            }
        }
        if lower.starts_with(&label_lower) {
            skipping = true;
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

fn collapse_blank_lines(input: &str) -> String {
    let mut out = Vec::new();
    let mut blank_run = 0usize;
    for line in input.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out.push("");
            }
        } else {
            blank_run = 0;
            out.push(line.trim_end());
        }
    }
    out.join("\n").trim().to_string()
}

/// Trích xuất chế độ sandbox và cơ chế xin duyệt lệnh từ các đoạn instruction/developer.
pub fn extract_permission_context(
    texts: &[String],
    has_request_permissions_tool: bool,
) -> Option<NormalizedPermissionContext> {
    let mut combined = String::new();
    for item in texts {
        let lower = item.to_ascii_lowercase();
        if lower.contains("permissions instructions")
            || lower.contains("sandbox")
            || lower.contains("approval")
        {
            combined.push_str(&lower);
            combined.push('\n');
        }
    }
    if combined.is_empty() {
        return None;
    }

    let sandbox_mode = if combined.contains("danger-full-access") {
        NormalizedSandboxMode::DangerFullAccess
    } else if combined.contains("read-only") {
        NormalizedSandboxMode::ReadOnly
    } else {
        NormalizedSandboxMode::WorkspaceWrite
    };

    let approval_mechanism = if combined.contains("approval policy is never")
        || combined.contains("approval_policy: never")
        || combined.contains("\"never\"")
    {
        NormalizedApprovalMechanism::Never
    } else if combined.contains("granular") {
        if combined.contains("sandbox_approval: true") && has_request_permissions_tool {
            NormalizedApprovalMechanism::GranularRequestPermissions
        } else {
            NormalizedApprovalMechanism::GranularBlocked
        }
    } else if combined.contains("auto_review") || combined.contains("approve for me") {
        NormalizedApprovalMechanism::EscalateAutoReview
    } else {
        NormalizedApprovalMechanism::EscalateUser
    };

    Some(NormalizedPermissionContext {
        sandbox_mode,
        approval_mechanism,
        protected_read_only_subpaths: Vec::new(),
        has_request_permissions_tool,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_env_cwd_deferred_namespaces_and_sanitizes_codex_boilerplate() {
        let raw = r#"
You are Codex, a coding assistant.
# Rules for getting work done
- Internal rule
# Quy ước dự án (AGENTS.md)
- Luôn phản hồi bằng Tiếng Việt.
<environment_context>
  <cwd>/Users/demo/project</cwd>
  <shell>zsh</shell>
</environment_context>
<permissions instructions>
Sandbox mode: workspace-write
</permissions instructions>
<tools>
Deferred tool namespaces:
- gmail
- calendar
</tools>
<collaboration_mode>Default</collaboration_mode>
<command_sessions>none</command_sessions>
Known mode names are Default and Plan.
"#;
        let env = extract_environment_context(raw).expect("env");
        assert!(env.contains("<shell>zsh</shell>"));
        assert_eq!(
            extract_workspace_cwd(&env).as_deref(),
            Some("/Users/demo/project")
        );
        assert_eq!(
            extract_deferred_tool_namespaces(raw),
            vec!["gmail".to_string(), "calendar".to_string()]
        );

        let cleaned = sanitize_codex_boilerplate(raw);
        assert!(cleaned.contains("Luôn phản hồi bằng Tiếng Việt."));
        assert!(!cleaned.contains("You are Codex"));
        assert!(!cleaned.contains("<environment_context>"));
        assert!(!cleaned.contains("<permissions instructions>"));
        assert!(!cleaned.contains("<collaboration_mode>"));
        assert!(!cleaned.contains("Known mode names"));
        assert!(!cleaned.contains("gmail"));
    }

    #[test]
    fn neutralizes_protocol_tags_in_transcript_history() {
        let raw = "<webResponse><tool_call>{\"name\":\"exec_command\"}</tool_call></webResponse>";
        let out = sanitize_transcript_protocol_tags(raw);
        assert_eq!(
            out,
            "[webResponse][tool_call]{\"name\":\"exec_command\"}[/tool_call][/webResponse]"
        );
    }
}
