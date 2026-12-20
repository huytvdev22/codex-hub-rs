//! Khử boilerplate nội bộ của Codex CLI và trích xuất ngữ cảnh quyền hạn.

use hub_core::{NormalizedApprovalMechanism, NormalizedPermissionContext, NormalizedSandboxMode};
use regex::Regex;
use std::sync::OnceLock;

fn permissions_block_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)<permissions instructions>.*?</permissions instructions>").ok()
    })
    .as_ref()
}

fn environment_block_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<environment_context>.*?</environment_context>").ok())
        .as_ref()
}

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

/// Loại bỏ các khối boilerplate kỹ thuật không cần gửi nguyên văn sang Web AI.
pub fn sanitize_codex_boilerplate(text: &str) -> String {
    let mut cleaned = text.to_string();
    if let Some(re) = permissions_block_regex() {
        cleaned = re.replace_all(&cleaned, "").into_owned();
    }
    if let Some(re) = environment_block_regex() {
        cleaned = re.replace_all(&cleaned, "").into_owned();
    }
    cleaned.trim().to_string()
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
