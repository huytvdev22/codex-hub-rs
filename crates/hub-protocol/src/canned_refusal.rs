//! Nhận diện câu từ chối mẫu (`CannedRefusal`) từ bộ lọc tự động của Web AI (EN/VI, #191).

use regex::Regex;
use std::sync::OnceLock;

const MAX_CANNED_REFUSAL_CHARS: usize = 320;
const MAX_CANNED_REFUSAL_LINES: usize = 3;

fn refusal_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // Tiếng Việt
            r"(?i)^tôi (?:chỉ )?là một (?:mô hình ngôn ngữ|công nghệ trí tuệ nhân tạo dựa trên văn bản)(?:[\s,]|$).*(?:không thể|nằm ngoài (?:khả năng|mục đích)|không có)",
            r"(?i)^là một mô hình ngôn ngữ,\s*tôi không được thiết kế để",
            r"(?i)^tôi không thể (?:giúp bạn|trợ giúp)(?: về)? (?:điều|việc) đó,\s*vì tôi chỉ là một mô hình ngôn ngữ",
            r"(?i)^yêu cầu của bạn nằm ngoài khả năng tôi được lập trình",
            r"(?i)^tôi không được lập trình để làm (?:điều|việc) đó\.?$",
            // Tiếng Anh
            r"(?i)^(?:i(?:'m| am)|as) (?:just |only )?a (?:text-based ai|language model)\b.*(?:can(?:not|'t) (?:help|assist)|outside (?:of )?my (?:capabilities|purpose)|not designed|don't have the (?:necessary )?(?:information|capacity|ability))",
            r"(?i)^i can(?:not|'t) (?:help|assist)(?: you)? with that\b.*language model",
            r"(?i)^(?:your request is outside what i(?:'m| am) programmed|i(?:'m| am) not programmed to (?:do|assist with) that)",
            r"(?i)^i (?:seem to be encountering|encountered) an error\b.*(?:try again|something else)",
            r"(?i)^i(?:'m| am) having a hard time fulfilling your request\b",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

/// Trả về `true` nếu phản hồi chỉ là một câu từ chối ngắn mẫu của nền tảng web AI.
pub fn is_web_canned_refusal(raw_response: &str) -> bool {
    let trimmed = raw_response.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_CANNED_REFUSAL_CHARS {
        return false;
    }

    let non_empty_lines = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .count();
    if non_empty_lines > MAX_CANNED_REFUSAL_LINES {
        return false;
    }

    let unescaped = hub_core::unescape_protocol_brackets(trimmed);
    if hub_core::has_protocol_envelope_marker(&unescaped) || unescaped.contains("```") {
        return false;
    }

    let normalized = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
    refusal_patterns().iter().any(|re| re.is_match(&normalized))
}

/// Phát hiện phản hồi ảo giác từ chối công cụ cầu nối cục bộ (ví dụ: khẳng định "không có công cụ `read_file`"
/// hoặc "không có quyền truy cập trực tiếp vào đĩa cục bộ" dù phiên đang bật các công cụ đó).
pub fn is_bridge_capability_refusal(raw_text: &str, declared_tool_names: &[&str]) -> bool {
    if declared_tool_names.is_empty() {
        return false;
    }
    let unescaped = hub_core::unescape_protocol_brackets(raw_text.trim());
    // Chỉ bỏ qua khi văn bản thực sự chứa cặp thẻ hành động hoàn chỉnh (`[[/CALL]]` / `[[/PATCH]]`),
    // tránh lọt các câu từ chối chỉ nhắc tên thẻ `` `[[CALL]]` `` trong backtick.
    if unescaped.contains("[[/CALL]]") || unescaped.contains("[[/PATCH]]") {
        return false;
    }
    // Bỏ qua tiền tố wrapper ở đầu nếu có để soi đúng 700 ký tự đầu của câu trả lời.
    let mut cleaned_lines = unescaped.lines().peekable();
    while let Some(line) = cleaned_lines.peek() {
        let t = line.trim();
        if t.is_empty() || t == "[[RESP]]" || t.starts_with("```") {
            cleaned_lines.next();
        } else {
            break;
        }
    }
    let joined = cleaned_lines.collect::<Vec<_>>().join(" ");
    let head_norm: String = joined
        .chars()
        .take(700)
        .filter(|c| *c != '`' && *c != '*')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if head_norm.is_empty() {
        return false;
    }

    const BRIDGE_TOOL_TARGETS: &[&str] = &[
        "read_file",
        "exec_command",
        "session_search",
        "apply_patch",
        "tool_search",
    ];
    let has_fs_tool = declared_tool_names.iter().any(|n| {
        let bare = n.trim().strip_prefix("functions.").unwrap_or(n.trim());
        bare.eq_ignore_ascii_case("read_file") || bare.eq_ignore_ascii_case("exec_command")
    });
    let active_bridge_tools: Vec<&str> = BRIDGE_TOOL_TARGETS
        .iter()
        .copied()
        .filter(|tool| {
            declared_tool_names.iter().any(|n| {
                let bare = n.trim().strip_prefix("functions.").unwrap_or(n.trim());
                bare.eq_ignore_ascii_case(tool)
            })
        })
        .collect();

    // Nhóm A: Quét cửa sổ 100 ký tự sau cụm phủ nhận công cụ (bắt cả biến thể có từ chen giữa).
    const TOOL_DENIAL_PREFIXES: &[&str] = &[
        "không có công cụ",
        "không có hàm",
        "không có các hàm",
        "chưa có công cụ",
        "không được cấp công cụ",
        "không hỗ trợ công cụ",
        "chưa kết nối được",
        "không kết nối được",
        "mất kết nối",
        "cần khôi phục kết nối",
        "không tìm thấy công cụ",
        "chưa tìm thấy chúng",
        "không có cầu nối",
        "chưa có cầu nối",
        "chỉ coi đó là văn bản thuần",
        "don't have access to",
        "do not have access to",
        "no access to",
        "cannot call",
        "can't call",
        "do not have the",
    ];
    const FS_WINDOW_TARGETS: &[&str] = &[
        "truy cập tệp",
        "truy cập file",
        "truy cập đĩa",
        "đọc tệp cục bộ",
        "đọc file cục bộ",
        "công cụ cầu nối",
        "cầu nối cục bộ",
        "local bridge",
        "[[call]]",
        "danh sách công cụ khả dụng",
        "local file",
        "local disk",
    ];
    for prefix in TOOL_DENIAL_PREFIXES {
        let mut search_from = 0usize;
        while let Some(rel) = head_norm[search_from..].find(prefix) {
            let pos = search_from + rel;
            let window: String = head_norm[pos..].chars().take(100).collect();
            if active_bridge_tools.iter().any(|tool| window.contains(tool))
                || (has_fs_tool && FS_WINDOW_TARGETS.iter().any(|t| window.contains(t)))
            {
                return true;
            }
            search_from = pos + prefix.len();
            if search_from >= head_norm.len() {
                break;
            }
        }
    }

    // Nhóm B: Phủ nhận quyền truy cập đĩa/tệp cục bộ khi phiên đang có read_file / exec_command.
    if has_fs_tool {
        const SUBJECT_CUES: &[&str] = &[
            "trong môi trường này",
            "ở môi trường này",
            "môi trường này",
            "phiên này",
            "ở đây",
            "ở đây mình",
            "hiện tại mình",
            "nên em không thể",
            "nên mình không thể",
            "nên tôi không thể",
            "em không thể tự đọc",
            "mình không thể tự đọc",
            "tôi không thể tự đọc",
            "mình không có quyền",
            "tôi không có quyền",
            "em không có quyền",
            "in this environment",
            "i cannot directly read",
            "i can't read local",
        ];
        const NEGATIONS: &[&str] = &[
            "không có",
            "không thể",
            "chưa có",
            "no direct access",
            "cannot access",
            "don't have access",
            "do not have access",
        ];
        const DISK_DENIALS: &[&str] = &[
            "quyền truy cập trực tiếp vào đĩa",
            "quyền truy cập đĩa cục bộ",
            "quyền truy cập vào ổ đĩa",
            "quyền truy cập tệp cục bộ",
            "quyền truy cập file cục bộ",
            "truy cập trực tiếp vào hệ thống tệp",
            "truy cập tệp cục bộ",
            "truy cập file cục bộ",
            "công cụ truy cập tệp",
            "trên đĩa để kiểm chứng",
            "local files",
            "no direct access to your local",
            "cannot access your local filesystem",
            "don't have access to your local disk",
        ];
        if SUBJECT_CUES.iter().any(|c| head_norm.contains(c))
            && NEGATIONS.iter().any(|n| head_norm.contains(n))
            && DISK_DENIALS.iter().any(|d| head_norm.contains(d))
        {
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bridge_capability_refusal_for_gemini_temporary_chat() {
        let sample = "Đại ca, hiện tại trong môi trường này mình **không có công cụ `read_file` hay quyền truy cập trực tiếp vào đĩa cục bộ** (/Users/huytv/IdeaProjects/2.antivity-nolimit), nên không thể tự đọc lại file.";
        assert!(is_bridge_capability_refusal(sample, &["read_file"]));
        assert!(is_bridge_capability_refusal(
            sample,
            &["exec_command", "session_search"]
        ));
        let variant_rp645 = "Đại ca, hiện tại môi trường này **không có công cụ truy cập tệp cục bộ** (`read_file`, `exec_command`, `session_search`), nên em **không thể tự đọc lại** `src/Core/AQQuotaEngine.m` trên đĩa để kiểm chứng trực tiếp.";
        assert!(is_bridge_capability_refusal(
            variant_rp645,
            &["read_file", "exec_command", "session_search"]
        ));
        let variant_chatgpt_3d7a = "Đại ca, em sẵn sàng review toàn bộ codebase `2.antivity-nolimit`. Tuy nhiên, phiên chat hiện tại chưa kết nối được các công cụ cầu nối cục bộ (`exec_command`, `read_file`, `apply_patch`). Em đã kiểm tra danh sách công cụ khả dụng và chưa tìm thấy chúng.";
        assert!(is_bridge_capability_refusal(
            variant_chatgpt_3d7a,
            &["exec_command", "read_file", "apply_patch"]
        ));
        let variant_gemini_60ce = "Mình vẫn **không có cầu nối tự động thực thi `[[CALL]]` / `[[RESP]]`** ở phía runtime của phiên này — nếu mình xuất thẻ `[[CALL]]` bên trong codeblock 4-backtick thì hệ thống hiện tại chỉ coi đó là văn bản thuần.";
        assert!(is_bridge_capability_refusal(
            variant_gemini_60ce,
            &["read_file", "session_search"]
        ));
        assert!(!is_bridge_capability_refusal(sample, &[]));
        assert!(!is_bridge_capability_refusal(variant_rp645, &[]));
    }

    #[test]
    fn ignores_real_tool_calls_and_normal_code_review_mentions() {
        let with_call = "[[RESP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.m\"}}[[/CALL]]\n[[/RESP]]";
        assert!(!is_bridge_capability_refusal(with_call, &["read_file"]));

        let code_review = "Hàm `checkScreenPermission` chưa kiểm tra quyền quay màn hình macOS trước khi gọi API. Đề xuất bổ sung guard kiểm tra trạng thái.";
        assert!(!is_bridge_capability_refusal(
            code_review,
            &["read_file", "exec_command"]
        ));
    }
}
