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

    if trimmed.contains("<webResponse")
        || trimmed.contains("<tool_call")
        || trimmed.contains("<custom_tool_call")
        || trimmed.contains("```")
    {
        return false;
    }

    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    refusal_patterns().iter().any(|re| re.is_match(&normalized))
}
