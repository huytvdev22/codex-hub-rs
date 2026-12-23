//! Hằng số và tiện ích dùng chung cho giao thức thẻ `[[RESP]]` / `[[CALL]]` / `[[PATCH]]` / `[[STEP]]` / `[[RESULT]]`.

/// Thẻ mở khung phản hồi chính từ Web AI.
pub const RESP_OPEN: &str = "[[RESP]]";
/// Thẻ đóng khung phản hồi chính từ Web AI.
pub const RESP_CLOSE: &str = "[[/RESP]]";

/// Thẻ mở lời gọi công cụ JSON.
pub const CALL_OPEN: &str = "[[CALL]]";
/// Thẻ đóng lời gọi công cụ JSON.
pub const CALL_CLOSE: &str = "[[/CALL]]";

/// Thẻ mở lời gọi bản vá tệp (`apply_patch`).
pub const PATCH_OPEN: &str = "[[PATCH]]";
/// Thẻ đóng lời gọi bản vá tệp (`apply_patch`).
pub const PATCH_CLOSE: &str = "[[/PATCH]]";

/// Thẻ mở ghi chú bước hiển thị trong Assistant mode.
pub const STEP_OPEN: &str = "[[STEP]]";
/// Thẻ đóng ghi chú bước hiển thị trong Assistant mode.
pub const STEP_CLOSE: &str = "[[/STEP]]";

/// Thẻ mở khối kết quả thực thi công cụ gửi ngược lại cho Web AI.
pub const RESULT_OPEN: &str = "[[RESULT]]";
/// Tiền tố thẻ mở kết quả công cụ có thuộc tính (`[[RESULT id="..." name="..."]]`).
pub const RESULT_OPEN_PREFIX: &str = "[[RESULT";
/// Thẻ đóng khối kết quả thực thi công cụ.
pub const RESULT_CLOSE: &str = "[[/RESULT]]";

/// Toàn bộ thẻ giao thức hợp lệ cần giữ nguyên khi khử escape Markdown (`htmd`).
pub const ALL_PROTOCOL_TAGS: [&str; 10] = [
    RESP_OPEN,
    RESP_CLOSE,
    CALL_OPEN,
    CALL_CLOSE,
    PATCH_OPEN,
    PATCH_CLOSE,
    STEP_OPEN,
    STEP_CLOSE,
    RESULT_OPEN,
    RESULT_CLOSE,
];

/// Kiểm tra nhanh văn bản có chứa dấu hiệu thẻ giao thức (`[[RESP]]`, `[[CALL]]`, `[[PATCH]]`) hay không.
pub fn has_protocol_envelope_marker(text: &str) -> bool {
    let normalized = unescape_protocol_brackets(text);
    let upper = normalized.to_ascii_uppercase();
    upper.contains(RESP_OPEN)
        || upper.contains(RESP_CLOSE)
        || upper.contains(CALL_OPEN)
        || upper.contains(CALL_CLOSE)
        || upper.contains(PATCH_OPEN)
        || upper.contains(PATCH_CLOSE)
}

/// Kiểm tra văn bản có đủ cả cặp `[[RESP]]` và `[[/RESP]]` hay không (không phân biệt hoa/thường).
pub fn has_complete_resp_envelope(text: &str) -> bool {
    let normalized = unescape_protocol_brackets(text);
    let upper = normalized.to_ascii_uppercase();
    let Some(open_pos) = upper.find(RESP_OPEN) else {
        return false;
    };
    let after_open = open_pos + RESP_OPEN.len();
    upper[after_open..].contains(RESP_CLOSE)
}

/// Khử backslash escape mà bộ chuyển đổi HTML→Markdown (`htmd`) có thể chèn quanh dấu ngoặc vuông của thẻ giao thức.
///
/// Xử lý cả trường hợp escape đầy đủ (`\[\[RESP\]\]`) lẫn escape một phần (`\[\[RESP]]`, `[[RESP\]\]`),
/// và không phân biệt hoa/thường. Không động đến liên kết Markdown thông thường như `[text](url)`.
pub fn unescape_protocol_brackets(input: &str) -> String {
    if !input.contains('\\') || !input.contains('[') {
        return input.to_string();
    }

    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        // Chỉ thử khớp tại đầu chuỗi có khả năng là thẻ: '[' hoặc "\["
        let starts_candidate =
            bytes[i] == b'[' || (bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'[');
        if starts_candidate {
            if let Some((consumed, matched_tag)) = match_escaped_protocol_tag(input, i) {
                out.push_str(matched_tag);
                i += consumed;
                continue;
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

/// Thử khớp 1 thẻ giao thức (cho phép `\` đứng trước mỗi ký tự `[` hoặc `]`) bắt đầu tại vị trí byte `start`.
/// Trả về `(số byte đã tiêu thụ, chuỗi thẻ gốc từ input đã bỏ escape)`.
fn match_escaped_protocol_tag(input: &str, start: usize) -> Option<(usize, &str)> {
    let bytes = input.as_bytes();
    let len = bytes.len();

    for tag in ALL_PROTOCOL_TAGS {
        let tag_bytes = tag.as_bytes();
        let mut cursor = start;
        let mut matched = true;
        let mut had_escape = false;

        for &tb in tag_bytes {
            if cursor >= len {
                matched = false;
                break;
            }
            if (tb == b'[' || tb == b']') && bytes[cursor] == b'\\' {
                if cursor + 1 >= len || bytes[cursor + 1] != tb {
                    matched = false;
                    break;
                }
                had_escape = true;
                cursor += 2;
            } else if bytes[cursor].eq_ignore_ascii_case(&tb) {
                cursor += 1;
            } else {
                matched = false;
                break;
            }
        }

        if matched && had_escape {
            return Some((cursor - start, tag));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes_full_and_partial_escaped_protocol_tags() {
        let raw = r#"\[\[RESP\]\]
\[\[STEP]]Đang kiểm tra[[/STEP\]\]
[[CALL\]\]{"name":"read_file"}\[\[/CALL\]\]
\[[PATCH]]*** Begin Patch
*** End Patch\[\[/PATCH]]
\[\[/RESP\]\]
Xem thêm [tài liệu](https://example.com) và \[ghi chú thường\]."#;

        let cleaned = unescape_protocol_brackets(raw);
        assert!(cleaned.starts_with("[[RESP]]\n"));
        assert!(cleaned.contains("[[STEP]]Đang kiểm tra[[/STEP]]"));
        assert!(cleaned.contains("[[CALL]]"));
        assert!(cleaned.contains("[[/CALL]]"));
        assert!(cleaned.contains("[[PATCH]]"));
        assert!(cleaned.contains("[[/PATCH]]"));
        assert!(cleaned.contains("[[/RESP]]"));
        // Không chạm vào link Markdown hoặc ngoặc vuông escape thường
        assert!(cleaned.contains("[tài liệu](https://example.com)"));
        assert!(cleaned.contains(r"\[ghi chú thường\]"));
    }

    #[test]
    fn detects_envelope_markers_even_when_escaped() {
        assert!(has_protocol_envelope_marker(r"\[\[RESP\]\] xin chào"));
        assert!(has_protocol_envelope_marker("[[call]]{}[[/call]]"));
        assert!(has_complete_resp_envelope(r"\[\[RESP]]hi\[\[/RESP]]"));
        assert!(!has_complete_resp_envelope("[[RESP]] chưa đóng"));
        assert!(!has_protocol_envelope_marker("Nội dung bình thường [a](b)"));
    }
}
