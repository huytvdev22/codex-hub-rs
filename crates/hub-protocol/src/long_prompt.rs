//! Đóng gói prompt dài thành tệp `.txt` dùng chung cho mọi Web Adapter hỗ trợ đính kèm
//! (`chatgpt`, `gemini`, `claude`, `m365`).
//!
//! Quy ước thống nhất (tập trung luồng Codex Hub Assistant):
//! - Chỉ 1 format tên tệp duy nhất theo hash nội dung (`id8` hex):
//!   - Lượt trả kết quả công cụ (`[[RESULT ...]]...[[/RESULT]]`): `tool-results-<id8>.txt`
//!     — bên trong tệp **CHỈ** chứa thuần các khối `[[RESULT ...]]...[[/RESULT]]`, còn bên ngoài
//!     khung text mô tả rõ tệp gồm những tool result nào (`id`, `name`, `summary`) và giữ nguyên
//!     toàn bộ ngữ cảnh/chỉ dẫn (`[MỤC TIÊU ĐANG LÀM]`, checklist, nhắc định dạng...).
//!   - Yêu cầu dài thông thường (không chứa `[[RESULT]]`, hoặc fallback khi phần text ngoài > 12k):
//!     `prompt-<id8>.txt`.

use hub_core::NormalizedDocumentAttachment;

/// Ngưỡng an toàn tối đa cho phần text giữ lại bên ngoài khung chat khi tách tệp `tool-results-<id8>.txt`.
pub const MAX_INLINE_COMPANION_CHARS: usize = 12_000;
const MAX_LISTED_TOOL_RESULTS: usize = 20;
const TRUNCATED_LIST_HEAD_COUNT: usize = 16;
const MAX_SUMMARY_CHARS: usize = 80;
const MAX_PREVIEW_CHARS: usize = 140;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongPromptAttachmentKind {
    ToolResults,
    Prompt,
}

#[derive(Debug, Clone)]
pub struct LongPromptAttachmentPackage {
    pub kind: LongPromptAttachmentKind,
    pub document: NormalizedDocumentAttachment,
    pub short_prompt: String,
}

#[derive(Debug, Clone)]
struct ParsedResultBlock<'a> {
    start_byte: usize,
    end_byte: usize,
    raw: &'a str,
    call_id: String,
    tool_name: String,
    summary: Option<String>,
}

/// Đếm số tệp tài liệu không phải ảnh trong danh sách đính kèm.
pub fn count_non_image_documents(docs: &[NormalizedDocumentAttachment]) -> usize {
    docs.iter()
        .filter(|d| {
            d.kind.as_deref() != Some("input_image")
                && !d
                    .mime_type
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("image/")
        })
        .count()
}

/// Tính hash FNV-1a 64-bit, gấp về 32-bit hex 8 ký tự ổn định, tất định.
fn fnv1a_hex8(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let folded = ((h ^ (h >> 32)) & 0xffff_ffff) as u32;
    format!("{folded:08x}")
}

/// Trích giá trị thuộc tính dạng `key="value"` trong phần header của thẻ mở `[[RESULT ...]]`.
fn extract_attr(header_attrs: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let mut offset = 0usize;
    while let Some(pos) = header_attrs[offset..].find(&needle) {
        let abs = offset + pos;
        let preceded_ok = abs == 0
            || header_attrs[..abs]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if !preceded_ok {
            offset = abs + needle.len();
            continue;
        }
        let val_start = abs + needle.len();
        let rest = &header_attrs[val_start..];
        let val_end = rest.find('"')?;
        let val = rest[..val_end].trim();
        return (!val.is_empty()).then(|| val.to_string());
    }
    None
}

fn is_at_line_start(text: &str, byte_pos: usize) -> bool {
    let prefix = &text[..byte_pos];
    match prefix.rfind('\n') {
        Some(nl) => prefix[nl + 1..].chars().all(|c| c == ' ' || c == '\t'),
        None => prefix.chars().all(|c| c == ' ' || c == '\t'),
    }
}

fn find_close_tag_at_line_start(text: &str, from_byte: usize, close_tag: &str) -> Option<usize> {
    let mut cursor = from_byte;
    while let Some(rel) = text[cursor..].find(close_tag) {
        let abs = cursor + rel;
        let after = &text[abs + close_tag.len()..];
        let end_of_line_ok = after.is_empty()
            || after.starts_with('\n')
            || after.starts_with('\r')
            || after.lines().next().is_some_and(|l| l.trim().is_empty());
        if is_at_line_start(text, abs) && end_of_line_ok {
            return Some(abs);
        }
        cursor = abs + close_tag.len();
    }
    None
}

/// Quét `O(n)` thuần chuỗi tìm tất cả các khối `[[RESULT ...]]...[[/RESULT]]` nằm ở đầu dòng,
/// tránh khớp nhầm chuỗi tham chiếu `` `[[RESULT]]` `` xuất hiện giữa câu prose/header.
fn scan_result_blocks(prompt: &str) -> Vec<ParsedResultBlock<'_>> {
    const OPEN_PREFIX: &str = "[[RESULT";
    const CLOSE_TAG: &str = "[[/RESULT]]";

    let mut blocks = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_open) = prompt[cursor..].find(OPEN_PREFIX) {
        let start_byte = cursor + rel_open;
        if !is_at_line_start(prompt, start_byte) {
            cursor = start_byte + OPEN_PREFIX.len();
            continue;
        }
        let after_prefix = &prompt[start_byte + OPEN_PREFIX.len()..];
        // Đảm bảo ngay sau `[[RESULT` là khoảng trắng hoặc `]]` (tránh khớp nhãn khác).
        let valid_open = after_prefix.starts_with("]]")
            || after_prefix.chars().next().is_some_and(char::is_whitespace);
        if !valid_open {
            cursor = start_byte + OPEN_PREFIX.len();
            continue;
        }
        let Some(rel_head_end) = after_prefix.find("]]") else {
            break;
        };
        let attrs = &after_prefix[..rel_head_end];
        let body_start = start_byte + OPEN_PREFIX.len() + rel_head_end + 2;
        let Some(close_abs) = find_close_tag_at_line_start(prompt, body_start, CLOSE_TAG) else {
            cursor = body_start;
            continue;
        };
        let end_byte = close_abs + CLOSE_TAG.len();
        let call_id = extract_attr(attrs, "id").unwrap_or_else(|| format!("res_{}", blocks.len()));
        let tool_name = extract_attr(attrs, "name").unwrap_or_else(|| "tool".to_string());
        let summary = extract_attr(attrs, "summary");
        blocks.push(ParsedResultBlock {
            start_byte,
            end_byte,
            raw: &prompt[start_byte..end_byte],
            call_id,
            tool_name,
            summary,
        });
        cursor = end_byte;
    }
    blocks
}

fn compact_chars_word_boundary(raw: &str, max_chars: usize) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= max_chars {
        return single_line;
    }
    let limit = max_chars.saturating_sub(1);
    let head: String = single_line.chars().take(limit).collect();
    let trimmed = if let Some(last_space) = head.rfind(char::is_whitespace) {
        if last_space >= head.len() / 2 {
            head[..last_space].trim_end()
        } else {
            head.trim_end()
        }
    } else {
        head.trim_end()
    };
    format!("{trimmed}…")
}

fn rewrite_result_pointer(text: &str, file_name: &str) -> String {
    let replacement = format!("ở tệp đính kèm `{file_name}`");
    text.replace("ở `[[RESULT]]` bên dưới", &replacement)
        .replace("ở [[RESULT]] bên dưới", &replacement)
}

fn format_tool_result_list_item(block: &ParsedResultBlock<'_>) -> String {
    let base = format!("- `{}` (`{}`)", block.call_id, block.tool_name);
    if let Some(summary) = block.summary.as_deref() {
        let s = summary.trim();
        let is_redundant = s.is_empty()
            || s.eq_ignore_ascii_case(&block.tool_name)
            || s.eq_ignore_ascii_case(&format!("Tool {}", block.tool_name));
        if !is_redundant {
            let short = compact_chars_word_boundary(s, MAX_SUMMARY_CHARS);
            return format!("{base} — {short}");
        }
    }
    base
}

fn build_tool_results_descriptor(file_name: &str, blocks: &[ParsedResultBlock<'_>]) -> String {
    let count = blocks.len();
    let mut lines = Vec::with_capacity(count.min(MAX_LISTED_TOOL_RESULTS) + 4);
    lines.push(format!("[TỆP KẾT QUẢ CÔNG CỤ ĐÍNH KÈM: `{file_name}`]"));
    lines.push(format!(
        "Tệp đính kèm `{file_name}` chứa toàn bộ {count} kết quả `[[RESULT]]...[[/RESULT]]` của lượt này:"
    ));
    if count <= MAX_LISTED_TOOL_RESULTS {
        for b in blocks {
            lines.push(format_tool_result_list_item(b));
        }
    } else {
        for b in blocks.iter().take(TRUNCATED_LIST_HEAD_COUNT) {
            lines.push(format_tool_result_list_item(b));
        }
        lines.push(format!(
            "- … và {} kết quả khác trong tệp.",
            count - TRUNCATED_LIST_HEAD_COUNT
        ));
    }
    lines.push(format!(
        "Hãy đọc trọn tệp `{file_name}` để lấy toàn bộ kết quả trên rồi thực hiện bước tiếp theo."
    ));
    lines.join("\n")
}

fn build_full_prompt_package(prompt: &str) -> LongPromptAttachmentPackage {
    let file_id = fnv1a_hex8(prompt.as_bytes());
    let file_name = format!("prompt-{file_id}.txt");
    let char_count = prompt.chars().count();
    let document = NormalizedDocumentAttachment {
        name: file_name.clone(),
        mime_type: "text/plain".to_string(),
        bytes: prompt.as_bytes().to_vec(),
        kind: Some("input_file".to_string()),
        original_chars: Some(char_count),
    };
    let first_line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let preview = compact_chars_word_boundary(first_line, MAX_PREVIEW_CHARS);
    let has_resp_envelope = prompt.contains("[[RESP]]") || prompt.contains("[[/RESP]]");
    let mut short_prompt = format!(
        "Mình gửi toàn bộ nội dung yêu cầu dài trong tệp đính kèm `{file_name}`. Bạn đọc trọn tệp đó rồi thực hiện đầy đủ theo đúng hướng dẫn bên trong giúp mình nhé."
    );
    if !preview.is_empty() {
        short_prompt.push_str(&format!("\nTiêu đề/mở đầu: {preview}"));
    }
    if has_resp_envelope {
        short_prompt.push_str(
            "\n\n(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng; nếu cần gọi công cụ hoặc sửa file thì xuất `[[CALL]]` hoặc `[[PATCH]]` để app mình chạy hộ rồi gửi lại `[[RESULT]]`, xong hết thì viết Markdown trong `[[RESP]]`.)",
        );
    }
    LongPromptAttachmentPackage {
        kind: LongPromptAttachmentKind::Prompt,
        document,
        short_prompt,
    }
}

/// Đóng gói prompt dài thành tệp `.txt` theo chuẩn dùng chung toàn hệ thống.
/// - Nếu chứa `[[RESULT ...]]...[[/RESULT]]`: chỉ đưa thuần các khối `[[RESULT]]` vào
///   `tool-results-<id8>.txt`, giữ nguyên toàn bộ ngữ cảnh/chỉ dẫn và mô tả danh sách tool result ở ngoài.
/// - Nếu không có `[[RESULT]]` (hoặc phần text giữ lại bên ngoài vượt `12.000` ký tự):
///   đóng gói toàn bộ vào `prompt-<id8>.txt`.
pub fn build_long_prompt_attachment(prompt: &str) -> LongPromptAttachmentPackage {
    let blocks = scan_result_blocks(prompt);
    if !blocks.is_empty() {
        let results_body = blocks
            .iter()
            .map(|b| b.raw)
            .collect::<Vec<_>>()
            .join("\n\n");
        let file_id = fnv1a_hex8(results_body.as_bytes());
        let file_name = format!("tool-results-{file_id}.txt");

        let first_start = blocks[0].start_byte;
        let last_end = blocks[blocks.len() - 1].end_byte;
        let prefix_raw = prompt[..first_start].trim();
        let suffix_raw = prompt[last_end..].trim();

        // Giữ lại mọi đoạn text xen kẽ giữa các khối `[[RESULT]]` (nếu có) ở ngoài tệp đính kèm.
        let mut inter_texts = Vec::new();
        for pair in blocks.windows(2) {
            let between = prompt[pair[0].end_byte..pair[1].start_byte].trim();
            if !between.is_empty() {
                inter_texts.push(between);
            }
        }

        let mut parts = Vec::new();
        if !prefix_raw.is_empty() {
            parts.push(rewrite_result_pointer(prefix_raw, &file_name));
        }
        parts.push(build_tool_results_descriptor(&file_name, &blocks));
        if !inter_texts.is_empty() {
            parts.push(inter_texts.join("\n\n"));
        }
        if !suffix_raw.is_empty() {
            parts.push(suffix_raw.to_string());
        }

        let inline_text = parts.join("\n\n");
        if inline_text.chars().count() <= MAX_INLINE_COMPANION_CHARS {
            let orig_chars = results_body.chars().count();
            return LongPromptAttachmentPackage {
                kind: LongPromptAttachmentKind::ToolResults,
                document: NormalizedDocumentAttachment {
                    name: file_name,
                    mime_type: "text/plain".to_string(),
                    bytes: results_body.into_bytes(),
                    kind: Some("input_file".to_string()),
                    original_chars: Some(orig_chars),
                },
                short_prompt: inline_text,
            };
        }
    }

    build_full_prompt_package(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant_templates::ASSISTANT_TOOL_RESULT_HEADER;

    fn is_valid_hex8(s: &str) -> bool {
        s.len() == 8
            && s.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }

    #[test]
    fn splits_single_and_multiple_tool_results_with_unified_filename_format() {
        let one_prompt = format!(
            "{ASSISTANT_TOOL_RESULT_HEADER}\n\n[[RESULT id=\"mcp_0_0\" name=\"exec_command\" summary=\"ls -la src/\"]]\n{}\n[[/RESULT]]\n\n[MỤC TIÊU ĐANG LÀM]\nCẤU TRÚC BÁO CÁO BẮT BUỘC (giữ đúng đánh số 8 mục)\n\nTiến độ checklist hiện tại:\n1. [>] Khảo sát\n\n(Nhắc định dạng: [[RESP]]...[[/RESP]])",
            "stdout line\n".repeat(1_200)
        );
        let pkg1 = build_long_prompt_attachment(&one_prompt);
        assert_eq!(pkg1.kind, LongPromptAttachmentKind::ToolResults);
        let id1 = pkg1
            .document
            .name
            .strip_prefix("tool-results-")
            .and_then(|s| s.strip_suffix(".txt"))
            .expect("must match tool-results-<id8>.txt");
        assert!(is_valid_hex8(id1));
        let body1 = String::from_utf8(pkg1.document.bytes).unwrap();
        assert!(body1.starts_with("[[RESULT "));
        assert!(body1.ends_with("[[/RESULT]]"));
        assert!(!body1.contains("[MỤC TIÊU ĐANG LÀM]"));
        assert!(!body1.contains("CẤU TRÚC BÁO CÁO BẮT BUỘC"));
        assert!(!body1.contains("Tiến độ checklist hiện tại"));
        assert!(!body1.contains("(Nhắc định dạng:"));
        assert!(pkg1
            .short_prompt
            .contains(&format!("ở tệp đính kèm `{}`", pkg1.document.name)));
        assert!(pkg1
            .short_prompt
            .contains("`mcp_0_0` (`exec_command`) — ls -la src/"));
        assert!(pkg1.short_prompt.contains("[MỤC TIÊU ĐANG LÀM]"));
        assert!(pkg1.short_prompt.contains("CẤU TRÚC BÁO CÁO BẮT BUỘC"));
        assert!(pkg1.short_prompt.contains("Tiến độ checklist hiện tại"));
        assert!(pkg1.short_prompt.contains("(Nhắc định dạng:"));

        let mut batch = Vec::new();
        for i in 0..15 {
            batch.push(format!(
                "[[RESULT id=\"mcp_3_{i}\" name=\"exec_command\" summary=\"Tool exec_command\"]]\n{}\n[[/RESULT]]",
                format!("dong ket qua {i} ").repeat(120)
            ));
        }
        let many_prompt = format!(
            "{ASSISTANT_TOOL_RESULT_HEADER}\n\n{}\n\n[MỤC TIÊU ĐANG LÀM]\nGiữ nguyên",
            batch.join("\n\n")
        );
        let pkg_many = build_long_prompt_attachment(&many_prompt);
        assert_eq!(pkg_many.kind, LongPromptAttachmentKind::ToolResults);
        let id_many = pkg_many
            .document
            .name
            .strip_prefix("tool-results-")
            .and_then(|s| s.strip_suffix(".txt"))
            .expect("must match tool-results-<id8>.txt");
        assert!(is_valid_hex8(id_many));
        let body_many = String::from_utf8(pkg_many.document.bytes).unwrap();
        assert!(!body_many.contains("[MỤC TIÊU ĐANG LÀM]"));
        assert!(pkg_many.short_prompt.contains("15 kết quả"));
        assert!(pkg_many.short_prompt.contains("`mcp_3_0` (`exec_command`)"));
        assert!(pkg_many
            .short_prompt
            .contains("`mcp_3_14` (`exec_command`)"));
    }

    #[test]
    fn generates_distinct_hashes_for_same_call_id_with_different_content() {
        let p1 = "Header\n\n[[RESULT id=\"mcp_0_0\" name=\"read_file\"]]\nnoi dung A\n[[/RESULT]]";
        let p2 = "Header\n\n[[RESULT id=\"mcp_0_0\" name=\"read_file\"]]\nnoi dung B\n[[/RESULT]]";
        let pkg1 = build_long_prompt_attachment(p1);
        let pkg2 = build_long_prompt_attachment(p2);
        assert_ne!(pkg1.document.name, pkg2.document.name);
    }

    #[test]
    fn builds_full_prompt_package_with_word_boundary_preview_and_resp_reminder() {
        let first_line = "Tiêu đề mở đầu rất dài ".repeat(12);
        let prompt = format!(
            "\n{first_line}\n\n{}\n[[RESP]]\n[[/RESP]]",
            "Chi tiết dài ".repeat(400)
        );
        let pkg = build_long_prompt_attachment(&prompt);
        assert_eq!(pkg.kind, LongPromptAttachmentKind::Prompt);
        let id = pkg
            .document
            .name
            .strip_prefix("prompt-")
            .and_then(|s| s.strip_suffix(".txt"))
            .expect("must match prompt-<id8>.txt");
        assert!(is_valid_hex8(id));
        assert!(pkg.short_prompt.contains(&pkg.document.name));
        assert!(pkg.short_prompt.contains("[[RESP]]"));
        let preview = pkg
            .short_prompt
            .lines()
            .find_map(|l| l.strip_prefix("Tiêu đề/mở đầu: "))
            .expect("preview line");
        assert!(preview.chars().count() <= MAX_PREVIEW_CHARS);
        assert!(preview.ends_with('…'));

        let plain = "Chỉ là văn bản dài không dùng envelope.".repeat(300);
        let plain_pkg = build_long_prompt_attachment(&plain);
        assert_eq!(plain_pkg.kind, LongPromptAttachmentKind::Prompt);
        assert!(!plain_pkg.short_prompt.contains("[[RESP]]"));
    }

    #[test]
    fn falls_back_to_full_prompt_when_outer_companion_text_exceeds_limit() {
        let huge_outer = "Ngữ cảnh bên ngoài rất dài. ".repeat(600);
        let prompt = format!(
            "{huge_outer}\n\n[[RESULT id=\"mcp_0_0\" name=\"read_file\"]]\nok\n[[/RESULT]]\n\n[[RESP]]\n[[/RESP]]"
        );
        let pkg = build_long_prompt_attachment(&prompt);
        assert_eq!(pkg.kind, LongPromptAttachmentKind::Prompt);
        assert!(pkg.document.name.starts_with("prompt-"));
        assert!(pkg.short_prompt.contains(&pkg.document.name));
        assert_eq!(pkg.document.bytes, prompt.as_bytes());
    }

    #[test]
    fn counts_only_non_image_documents() {
        let docs = vec![
            NormalizedDocumentAttachment {
                name: "tool-results-deadbeef.txt".to_string(),
                mime_type: "text/plain".to_string(),
                bytes: vec![1],
                kind: Some("input_file".to_string()),
                original_chars: Some(1),
            },
            NormalizedDocumentAttachment {
                name: "img.png".to_string(),
                mime_type: "image/png".to_string(),
                bytes: vec![1, 2],
                kind: Some("input_image".to_string()),
                original_chars: None,
            },
        ];
        assert_eq!(count_non_image_documents(&docs), 1);
    }
}
