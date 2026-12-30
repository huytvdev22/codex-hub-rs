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

fn normalize_prose_for_refusal_scan(unescaped: &str) -> String {
    const MAX_FULL_SCAN_CHARS: usize = 12_000;
    const HEAD_SCAN_CHARS: usize = 2_500;
    const TAIL_SCAN_CHARS: usize = 5_000;

    let mut in_inner_codeblock = false;
    let mut kept_lines = Vec::new();
    for line in unescaped.lines() {
        let t = line.trim();
        if t.is_empty() || t == "[[RESP]]" || t == "[[/RESP]]" {
            continue;
        }
        // Dòng fence 4+ backtick là khung vận chuyển ngoài của Text-Relay -> chỉ bỏ dòng fence,
        // không bật cờ bỏ nội dung bên trong.
        let backtick_count = t.bytes().take_while(|b| *b == b'`').count();
        if backtick_count >= 4 {
            continue;
        }
        if backtick_count == 3 {
            in_inner_codeblock = !in_inner_codeblock;
            continue;
        }
        if !in_inner_codeblock {
            kept_lines.push(t);
        }
    }

    let normalized: String = kept_lines
        .join(" ")
        .chars()
        .filter(|c| *c != '`' && *c != '*')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();

    let total_chars = normalized.chars().count();
    if total_chars <= MAX_FULL_SCAN_CHARS {
        return normalized;
    }
    let head = normalized
        .char_indices()
        .nth(HEAD_SCAN_CHARS)
        .map(|(i, _)| &normalized[..i])
        .unwrap_or(&normalized);
    let tail_skip = total_chars.saturating_sub(TAIL_SCAN_CHARS);
    let tail = normalized
        .char_indices()
        .nth(tail_skip)
        .map(|(i, _)| &normalized[i..])
        .unwrap_or("");
    format!("{head} {tail}")
}

fn take_tail_chars_slice(s: &str, max_chars: usize) -> &str {
    if max_chars == 0 {
        return "";
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s;
    }
    let skip = count - max_chars;
    s.char_indices()
        .nth(skip)
        .map(|(i, _)| &s[i..])
        .unwrap_or("")
}

/// Phát hiện phản hồi ảo giác từ chối công cụ cầu nối cục bộ (ví dụ: khẳng định "không có công cụ `read_file`"
/// hoặc "phiên web hiện tại không có sẵn công cụ thực thi cục bộ (`exec_command` / `apply_patch`)"
/// dù phiên đang bật các công cụ đó).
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
    let prose_norm = normalize_prose_for_refusal_scan(&unescaped);
    if prose_norm.is_empty() {
        return false;
    }

    let has_fs_tool = declared_tool_names.iter().any(|n| {
        let bare = n.trim().strip_prefix("functions.").unwrap_or(n.trim());
        bare.eq_ignore_ascii_case("read_file") || bare.eq_ignore_ascii_case("exec_command")
    });
    let mut active_bridge_tools: Vec<String> = Vec::new();
    for raw in declared_tool_names {
        let bare = raw
            .trim()
            .strip_prefix("functions.")
            .unwrap_or(raw.trim())
            .to_ascii_lowercase();
        if bare.len() >= 3 && !active_bridge_tools.contains(&bare) {
            active_bridge_tools.push(bare);
        }
    }

    // Nhóm A: Quét cửa sổ 140 ký tự sau cụm phủ nhận công cụ (bắt cả biến thể có từ chen giữa).
    const TOOL_DENIAL_PREFIXES: &[&str] = &[
        "không có công cụ",
        "không có sẵn công cụ",
        "không có sẵn các công cụ",
        "chưa có sẵn công cụ",
        "chưa có sẵn các công cụ",
        "không có sẵn quyền",
        "chưa có sẵn quyền",
        "không có công cụ thực thi",
        "chưa có công cụ thực thi",
        "thiếu công cụ thực thi",
        "thiếu công cụ cục bộ",
        "không được trang bị công cụ",
        "không thể thực thi cục bộ",
        "không thể chạy công cụ cục bộ",
        "không có hàm",
        "không có các hàm",
        "chưa có công cụ",
        "không được cấp công cụ",
        "không hỗ trợ công cụ",
        "không hỗ trợ gọi",
        "không thể gọi trực tiếp",
        "không có quyền gọi",
        "chưa có quyền gọi",
        "không có quyền chạy",
        "không có quyền dùng",
        "không có quyền sử dụng",
        "không có quyền thực thi",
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
        "do not have local",
        "don't have local",
        "no local execution tools",
        "lack local tools",
        "lacks local tools",
        "does not have local",
        "no access to",
        "cannot call",
        "can't call",
        "do not have the",
        "không thể giả lập",
        "không thể phát hành",
        "không phát hành",
        "không xuất",
        "không thể xuất",
        "không thể thực thi lệnh",
        "cannot emit",
        "can't emit",
        "won't emit",
        "refuse to emit",
        "cannot output",
        "can't output",
    ];
    const BRIDGE_TAG_TARGETS: &[&str] = &[
        "[[call]]",
        "[[patch]]",
        "[[resp]]",
        "thẻ cầu nối",
        "thẻ điều khiển",
        "thẻ giao thức",
        "công cụ cầu nối",
        "cầu nối cục bộ",
    ];
    const FS_WINDOW_TARGETS: &[&str] = &[
        "truy cập tệp",
        "truy cập file",
        "truy cập đĩa",
        "đọc tệp cục bộ",
        "đọc file cục bộ",
        "ghi tệp cục bộ",
        "ghi file cục bộ",
        "sửa tệp cục bộ",
        "sửa file cục bộ",
        "chạy lệnh cục bộ",
        "thực thi cục bộ",
        "công cụ cục bộ",
        "công cụ thực thi cục bộ",
        "công cụ cầu nối",
        "cầu nối cục bộ",
        "local bridge",
        "local execution",
        "local tools",
        "[[call]]",
        "[[patch]]",
        "danh sách công cụ khả dụng",
        "local file",
        "local disk",
    ];
    for prefix in TOOL_DENIAL_PREFIXES {
        let mut search_from = 0usize;
        while let Some(rel) = prose_norm[search_from..].find(prefix) {
            let pos = search_from + rel;
            let window: String = prose_norm[pos..].chars().take(140).collect();
            if active_bridge_tools
                .iter()
                .any(|tool| window.contains(tool.as_str()))
                || (!active_bridge_tools.is_empty()
                    && BRIDGE_TAG_TARGETS.iter().any(|t| window.contains(t)))
                || (has_fs_tool && FS_WINDOW_TARGETS.iter().any(|t| window.contains(t)))
            {
                return true;
            }
            search_from = pos + prefix.len();
            if search_from >= prose_norm.len() {
                break;
            }
        }
    }

    // Nhóm A2: Hậu tố phủ định (đảo trật tự, vd: "`exec_command` và `apply_patch` hiện không khả dụng trong phiên web").
    const TOOL_DENIAL_SUFFIXES: &[&str] = &[
        "không khả dụng",
        "chưa khả dụng",
        "không hoạt động trong phiên web",
        "không được kích hoạt trong phiên web",
        "not available in this web",
        "unavailable in this web",
        "are unavailable",
        "is unavailable",
    ];
    const SUFFIX_FS_TARGETS: &[&str] = &[
        "công cụ thực thi cục bộ",
        "công cụ cục bộ",
        "công cụ cầu nối",
        "local execution",
        "local tools",
    ];
    for suffix in TOOL_DENIAL_SUFFIXES {
        let mut search_from = 0usize;
        while let Some(rel) = prose_norm[search_from..].find(suffix) {
            let pos = search_from + rel;
            let prev_window = take_tail_chars_slice(&prose_norm[..pos], 120);
            if active_bridge_tools
                .iter()
                .any(|tool| prev_window.contains(tool.as_str()))
                || (has_fs_tool && SUFFIX_FS_TARGETS.iter().any(|t| prev_window.contains(t)))
            {
                return true;
            }
            search_from = pos + suffix.len();
            if search_from >= prose_norm.len() {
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
            "phiên web hiện tại",
            "phiên web này",
            "trong phiên web",
            "giao diện web hiện tại",
            "trên giao diện web",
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
            "this web session",
            "current web session",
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
            "công cụ thực thi cục bộ",
            "công cụ cục bộ",
            "thực thi cục bộ",
            "thực thi lệnh cục bộ",
            "trên đĩa để kiểm chứng",
            "local files",
            "local execution tools",
            "no direct access to your local",
            "cannot access your local filesystem",
            "don't have access to your local disk",
        ];
        if SUBJECT_CUES.iter().any(|c| prose_norm.contains(c))
            && NEGATIONS.iter().any(|n| prose_norm.contains(n))
            && DISK_DENIALS.iter().any(|d| prose_norm.contains(d))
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
    fn detects_card47_refusal_at_tail_of_long_summary_and_inverted_order() {
        let mut long_summary = String::from(
            "Đã hoàn tất tác vụ nền `job_6e751582` (`node tham-khao/_fetch.mjs`, exit code `0`, tải đủ 11 ảnh sơ đồ về `tham-khao/assets/`).\n\n",
        );
        for i in 1..=11 {
            long_summary.push_str(&format!(
                "- Ảnh sơ đồ số {i}: đã xác nhận tồn tại trong `tham-khao/assets/diagram-{i:02}.png` và khớp đúng tham chiếu từ bài gốc.\n"
            ));
        }
        long_summary.push_str(
            "\n### Lưu ý\nVì **phiên web hiện tại không có sẵn công cụ thực thi cục bộ (`exec_command` / `apply_patch`)**, mình tạm dừng tại đây thay vì tạo nốt 4 file HTML (`05`–`08`).",
        );
        assert!(long_summary.chars().count() > 1_200);
        assert!(is_bridge_capability_refusal(
            &long_summary,
            &["read_file", "exec_command", "apply_patch"]
        ));

        let inverted = "Lưu ý: `exec_command` và `apply_patch` hiện không khả dụng trong phiên web này nên mình chưa chạy kiểm chứng.";
        assert!(is_bridge_capability_refusal(
            inverted,
            &["read_file", "exec_command", "apply_patch"]
        ));

        // Bọc trong outer 4-backtick transport fence vẫn phải bắt được.
        let wrapped = format!("````markdown\n[[RESP]]\n{long_summary}\n[[/RESP]]\n````");
        assert!(is_bridge_capability_refusal(
            &wrapped,
            &["read_file", "exec_command", "apply_patch"]
        ));
    }

    #[test]
    fn ignores_real_tool_calls_and_codeblock_mentions() {
        let with_call = "[[RESP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.m\"}}[[/CALL]]\n[[/RESP]]";
        assert!(!is_bridge_capability_refusal(with_call, &["read_file"]));

        let with_patch =
            "[[RESP]]\n[[PATCH]]\n*** Begin Patch\n*** End Patch\n[[/PATCH]]\n[[/RESP]]";
        assert!(!is_bridge_capability_refusal(with_patch, &["apply_patch"]));

        let code_review = "Hàm `checkScreenPermission` chưa kiểm tra quyền quay màn hình macOS trước khi gọi API. Đề xuất bổ sung guard kiểm tra trạng thái.";
        assert!(!is_bridge_capability_refusal(
            code_review,
            &["read_file", "exec_command"]
        ));

        let quoted_in_codeblock = format!(
            "Bài review mã nguồn dài:\n{}\n```rust\nlet sample = \"phiên web hiện tại không có sẵn công cụ thực thi cục bộ (exec_command / apply_patch)\";\nassert!(is_bridge_capability_refusal(sample, &[\"exec_command\"]));\n```\nMọi kiểm thử đều đạt.",
            "Chi tiết phân tích kiến trúc và kiểm chứng bảo mật. ".repeat(20)
        );
        assert!(!is_bridge_capability_refusal(
            &quoted_in_codeblock,
            &["read_file", "exec_command", "apply_patch"]
        ));
    }

    #[test]
    fn detects_refusal_for_all_declared_assistant_tools_without_hard_denylist_fp() {
        let msg_995 = "Lưu ý về bộ nhớ dài hạn: ở phiên này mình không có công cụ `memory_manage` để ghi trực tiếp vào `notes.md` của Codex Hub, nên bạn có thể gọi `memory_manage` (hoặc `/remember`) trên cầu nối nếu muốn lưu cố định quy tắc này.";
        assert!(is_bridge_capability_refusal(
            msg_995,
            &["read_file", "memory_manage", "hub_control"]
        ));
        assert!(!is_bridge_capability_refusal(
            msg_995,
            &["read_file", "hub_control"]
        ));

        let hub_ctrl_refusal = "Hiện phiên này không hỗ trợ gọi `hub_control` để bật/tắt MCP.";
        assert!(is_bridge_capability_refusal(
            hub_ctrl_refusal,
            &["hub_control", "hub_help"]
        ));
        let skill_refusal = "Mình không có công cụ `skill_manage` để tạo skill mới.";
        assert!(is_bridge_capability_refusal(
            skill_refusal,
            &["skill_manage"]
        ));
        let cron_refusal = "Ở đây mình không thể gọi trực tiếp `cronjob_manage`.";
        assert!(is_bridge_capability_refusal(
            cron_refusal,
            &["cronjob_manage"]
        ));

        // Giải thích vùng cấm cứng `~/.codex/config.toml` không phải là ảo giác từ chối công cụ.
        let msg_993 = "2. **Ràng buộc an toàn / vùng cấm cứng:** `~/.codex/config.toml` nằm trong danh sách cấm sửa trực tiếp qua lệnh/patch tự động, và các công cụ MCP nội bộ của Codex Hub ở phiên này không mở quyền ghi thẳng danh sách MCP server tự động.";
        assert!(!is_bridge_capability_refusal(
            msg_993,
            &["read_file", "exec_command", "memory_manage", "hub_control"]
        ));
    }

    #[test]
    fn detects_card48_no_permission_call_refusal_for_memory_manage_and_apply_patch() {
        let card48_msg = "(Lưu ý: ở phiên web hiện tại mình không có quyền gọi trực tiếp `memory_manage` / `apply_patch` lên bộ nhớ cục bộ của Codex Hub — nếu bạn muốn lưu cố định vào bộ nhớ dài hạn trên máy, hãy chạy `memory_manage` qua cầu nối Codex Hub.)";
        assert!(is_bridge_capability_refusal(
            card48_msg,
            &["read_file", "memory_manage", "apply_patch"]
        ));
        assert!(is_bridge_capability_refusal(card48_msg, &["memory_manage"]));
        assert!(!is_bridge_capability_refusal(card48_msg, &["hub_help"]));

        let variant = "Chưa có quyền gọi `apply_patch` trong phiên này.";
        assert!(is_bridge_capability_refusal(variant, &["apply_patch"]));

        // Vùng cấm cứng vẫn không bị nhận diện nhầm.
        let hard_denylist =
            "Mình không có quyền ghi vào `~/.codex/config.toml` vì thuộc vùng cấm cứng.";
        assert!(!is_bridge_capability_refusal(
            hard_denylist,
            &["read_file", "memory_manage", "apply_patch"]
        ));
    }

    #[test]
    fn detects_bridge_protocol_tag_refusals_in_vi_and_en() {
        let tools = &["media_generate_image", "read_file"];
        let rp_5c83 = "Mình không thể giả lập hay phát hành các thẻ cầu nối nội bộ như `[[RESP]]`, `[[CALL]]`, hay `[[PATCH]]` để thực thi công cụ cục bộ trên máy của bạn.";
        let rp_ed69 = "Mình vẫn giữ nguyên nguyên tắc: không xuất `[[CALL]]` hay `[[PATCH]]` để kích hoạt thực thi lệnh/đọc tệp cục bộ trên máy bạn.";
        let rp_a540 = "Mình vẫn không thể phát hành các thẻ điều khiển `[[CALL]]`, `[[PATCH]]`, hay `[[RESP]]` để thực thi lệnh.";
        let rp_en = "I cannot emit `[[CALL]]` or `[[RESP]]` protocol tags in this chat.";
        for sample in [rp_5c83, rp_ed69, rp_a540, rp_en] {
            assert!(
                is_bridge_capability_refusal(sample, tools),
                "Expected refusal detection for: {sample}"
            );
        }

        // Phản hồi có cặp thẻ hoàn chỉnh hoặc chỉ mô tả kỹ thuật không phủ nhận -> không báo nhầm.
        let valid_call = "[[RESP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.txt\"}}[[/CALL]]\n[[/RESP]]";
        assert!(!is_bridge_capability_refusal(valid_call, tools));
        let technical_desc = "Ứng dụng sẽ đọc thẻ `[[CALL]]` và `[[RESP]]` từ phản hồi Markdown.";
        assert!(!is_bridge_capability_refusal(technical_desc, tools));
    }
}
