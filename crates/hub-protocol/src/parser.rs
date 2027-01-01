//! Bộ phân tích phản hồi `[[RESP]]` nghiêm ngặt (`O(n)`, không dùng backreference regex).
//!
//! Xử lý đầy đủ các tình huống thực chiến trên Gemini Web và các web AI khác:
//! - Thẻ `[[RESP]]...[[/RESP]]` trực tiếp (không cần outer fence) hoặc bọc ```` ````markdown ```` / ```` ```resp ```` (#167).
//! - Khử backslash escape do `htmd` chèn (`\[\[RESP\]\]`, `\[\[CALL]]`).
//! - Lồng codeblock 3-backtick con chứa ví dụ `[[/RESP]]` hoặc `[[CALL]]` (#132, #228).
//! - Đuôi nhiễu ngắn dính sau fence đóng trên Gemini (`[[/RESP]]\n```` Grok`) (#190).
//! - Câu từ chối mẫu (`CannedRefusal`, #191).
//! - Lời dẫn `commentary` trước tool call (#131/#136), chặn văn bản báo cáo sau tool call (#140).
//! - Hậu kiểm grammar `apply_patch` và phát hiện dòng gộp do `$...$` (#196).
//! - Bóc fence JSON và kiểm tra hợp lệ ở chế độ `StructuredJsonOutput` (#134).

use crate::canned_refusal::is_web_canned_refusal;
use hub_core::{
    unescape_protocol_brackets, CollaborationMode, WebProtocolErrorCode, CALL_CLOSE, CALL_OPEN,
    PATCH_CLOSE, PATCH_OPEN, RESP_CLOSE, RESP_OPEN, STEP_CLOSE, STEP_OPEN,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

/// Trạng thái từng mục trong checklist tiến độ `[[STEP]]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepChecklistStatus {
    Pending,
    InProgress,
    Done,
    Failed,
}

/// Một mục trong danh sách checklist tiến độ của trợ lý.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepChecklistItem {
    pub title: String,
    pub status: StepChecklistStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
}

/// Kết quả phân tích nội dung bên trong thẻ `[[STEP]]...[[/STEP]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParsedStepNote {
    /// Danh sách kế hoạch GFM checklist (`- [x]`, `- [ ]`, `- [~]`, `- [!]`).
    Checklist { items: Vec<StepChecklistItem> },
    /// Chỉ lệnh chuyển bước ngắn (`step: N`, `bước: N`, chỉ số 1-based).
    AdvanceTo { step_index: usize },
    /// Một dòng ghi chú trạng thái ngắn (Focus).
    Focus { text: String },
}

/// Một lời gọi công cụ hợp lệ đã bóc ra từ `[[RESP]]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrictWebToolCall {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub arguments: Value,
}

/// Kết quả parse phản hồi thô từ Web AI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StrictWebResponseResult {
    FinalAnswer {
        content: String,
        raw_response: String,
        has_envelope: bool,
    },
    ToolCalls {
        calls: Vec<StrictWebToolCall>,
        #[serde(skip_serializing_if = "Option::is_none")]
        commentary: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        step_note: Option<String>,
        raw_response: String,
    },
    ProtocolError {
        code: WebProtocolErrorCode,
        message: String,
        raw_response: String,
    },
}

/// Bộ phân tích phản hồi `[[RESP]]`.
pub struct StrictResponseParser;

impl StrictResponseParser {
    /// Phân tích phản hồi thô với chế độ mặc định (`CollaborationMode::Default`, không ép JSON schema).
    pub fn parse(raw_response: &str) -> StrictWebResponseResult {
        Self::parse_with_options(raw_response, CollaborationMode::Default, false)
    }

    /// Phân tích phản hồi thô với tùy chọn `CollaborationMode` và `structured_json_output`.
    pub fn parse_with_options(
        raw_response: &str,
        collaboration_mode: CollaborationMode,
        structured_json_output: bool,
    ) -> StrictWebResponseResult {
        Self::parse_with_schema(
            raw_response,
            collaboration_mode,
            structured_json_output,
            None,
            false,
        )
    }

    /// Phân tích phản hồi thô kèm kiểm tra JSON Schema khi `structured_json_output = true`.
    pub fn parse_with_schema(
        raw_response: &str,
        collaboration_mode: CollaborationMode,
        structured_json_output: bool,
        expected_schema: Option<&Value>,
        strict: bool,
    ) -> StrictWebResponseResult {
        let trimmed = raw_response.trim();
        if trimmed.is_empty() {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::EmptyResponse,
                "Phản hồi rỗng từ Web AI.",
            );
        }

        // 1. Bắt sớm câu từ chối mẫu (EN/VI, #191).
        if is_web_canned_refusal(trimmed) {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::CannedRefusal,
                "Mô hình trả về câu từ chối mẫu của nền tảng web.",
            );
        }

        // 2. Bóc transport fence ngoài cùng (đồng thời khử escape `\[\[RESP\]\]` từ `htmd`).
        let has_transport_fence = has_complete_transport_fence(trimmed);
        let unwrapped = unwrap_transport_fence(trimmed);

        // 3. Chế độ Structured JSON Output (#134).
        if structured_json_output {
            return parse_structured_json(raw_response, &unwrapped, expected_schema, strict);
        }

        // 4. Tìm các khối `[[RESP]]...[[/RESP]]` ở ngoài cùng (bỏ qua codeblock con & apply_patch).
        let envelopes = match extract_top_level_envelopes(&unwrapped) {
            Ok(list) => list,
            Err((code, msg)) => {
                // Cứu hộ an toàn cho trường hợp final answer chứa nested codeblock bị nuốt `[[/RESP]]`.
                if code == WebProtocolErrorCode::MissingResponseEnvelope {
                    let markers = detect_reserved_control_markers(&unwrapped);
                    if markers.len() == 1 && markers[0] == RESP_OPEN {
                        if let Some(salvaged) =
                            salvage_swallowed_closing_envelope_for_final_answer(trimmed, &unwrapped)
                        {
                            let final_content =
                                finalize_answer_content(&salvaged, collaboration_mode);
                            return StrictWebResponseResult::FinalAnswer {
                                content: final_content,
                                raw_response: raw_response.to_string(),
                                has_envelope: true,
                            };
                        }
                    }
                }
                return protocol_error(raw_response, code, msg);
            }
        };

        if envelopes.len() > 1 {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::MultipleResponseEnvelopes,
                format!(
                    "Phát hiện {} khối {RESP_OPEN} độc lập; chỉ được phép đúng 1 khối.",
                    envelopes.len()
                ),
            );
        }

        let (body, has_envelope) = if let Some(inner) = envelopes.into_iter().next() {
            (inner.trim().to_string(), true)
        } else {
            // Strict Actions, Tolerant Answers (theo chuẩn `strict-response-parser.ts`):
            // - Không cho phép reserved control marker trần lọt xuống final answer.
            // - Chặn câu từ chối mẫu (`CannedRefusal`) sau khi bóc fence.
            // - Final answer được phép bỏ `[[RESP]]`, nhưng BẮT BUỘC phải có 4-backtick transport fence.
            let markers = detect_reserved_control_markers(&unwrapped);
            if !markers.is_empty() {
                if markers.len() == 1 && markers[0] == RESP_OPEN {
                    if let Some(salvaged) =
                        salvage_swallowed_closing_envelope_for_final_answer(trimmed, &unwrapped)
                    {
                        let final_content = finalize_answer_content(&salvaged, collaboration_mode);
                        return StrictWebResponseResult::FinalAnswer {
                            content: final_content,
                            raw_response: raw_response.to_string(),
                            has_envelope: true,
                        };
                    }
                }
                if markers
                    .iter()
                    .any(|m| m.contains("thought") || m.contains("thinking"))
                {
                    return protocol_error(
                        raw_response,
                        WebProtocolErrorCode::ForbiddenThoughtBlock,
                        "Không được xuất thẻ <thought>/<thinking> trong phản hồi.",
                    );
                }
                return protocol_error(
                    raw_response,
                    WebProtocolErrorCode::MissingResponseEnvelope,
                    format!(
                        "Phản hồi chứa reserved control marker ({}) nhưng thiếu cặp {RESP_OPEN}...{RESP_CLOSE} hoàn chỉnh.",
                        markers.join(", ")
                    ),
                );
            }
            if is_web_canned_refusal(&unwrapped) {
                return protocol_error(
                    raw_response,
                    WebProtocolErrorCode::CannedRefusal,
                    "Mô hình trả về câu từ chối mẫu của nền tảng web.",
                );
            }
            if !has_transport_fence {
                return protocol_error(
                    raw_response,
                    WebProtocolErrorCode::MissingTransportFence,
                    format!("Final answer thiếu cặp {RESP_OPEN}...{RESP_CLOSE} (hoặc transport wrapper 4-backtick). Hãy đặt toàn bộ phản hồi giữa {RESP_OPEN} và {RESP_CLOSE} trên dòng riêng."),
                );
            }
            return StrictWebResponseResult::FinalAnswer {
                content: finalize_answer_content(&unwrapped, collaboration_mode),
                raw_response: raw_response.to_string(),
                has_envelope: false,
            };
        };

        if body.is_empty() {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::EmptyResponse,
                format!("Khối {RESP_OPEN} rỗng."),
            );
        }

        // 5. Loại bỏ `[[STEP]]...[[/STEP]]` khỏi nội dung trả lời nhưng giữ nguyên raw note cho luồng Assistant.
        let (body_without_notes, raw_step_note) = strip_step_notes_raw(&body);

        // 6. Chặn thẻ `<thought>` / `<thinking>` nằm ngoài codeblock.
        let body_outside_code = strip_markdown_code_blocks(&body_without_notes);
        if contains_thought_tag(&body_outside_code) {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::ForbiddenThoughtBlock,
                format!("Không được xuất thẻ <thought>/<thinking> bên trong {RESP_OPEN}."),
            );
        }

        // 7. Quét tool calls thực thi (bỏ qua mọi thẻ chỉ là ví dụ nằm trong codeblock Markdown #132).
        let mut extraction = match extract_tool_calls_outside_code(&body_without_notes) {
            Ok(res) => res,
            Err((code, msg)) => return protocol_error(raw_response, code, msg),
        };

        // Cứu hộ khi model bọc DUY NHẤT 1 khối `[[CALL]]`/`[[PATCH]]` trong 1 code fence trần bên trong `[[RESP]]`
        // (không có văn bản dẫn trước/sau — tránh lọt `[[CALL]]` thành FinalAnswer).
        if extraction.calls.is_empty() {
            let body_trimmed = body_without_notes.trim();
            if let Some(inner) = try_unwrap_outer_fence(body_trimmed) {
                let inner_trimmed = inner.trim();
                if inner_trimmed.starts_with(CALL_OPEN) || is_apply_patch_open(inner_trimmed) {
                    match extract_tool_calls_outside_code(inner_trimmed) {
                        Ok(rescued) if !rescued.calls.is_empty() => {
                            extraction = rescued;
                        }
                        Err((code, msg)) => return protocol_error(raw_response, code, msg),
                        _ => {}
                    }
                }
            }
        }

        if !extraction.calls.is_empty() {
            // Fail-closed: chặn reserved control marker hỏng lọt vào commentary trước tool call đầu tiên.
            let leading_outside_code = strip_markdown_code_blocks(&extraction.leading_prose);
            let leading_markers = detect_reserved_control_markers(&leading_outside_code);
            if !leading_markers.is_empty() {
                let err_code = classify_leaked_marker_error(&leading_markers);
                return protocol_error(
                    raw_response,
                    err_code,
                    format!(
                        "Phát hiện thẻ điều khiển chưa hợp lệ ({}) trước khối lệnh trong {RESP_OPEN}.",
                        leading_markers.join(", ")
                    ),
                );
            }

            // Cho phép preamble ngắn trước tool call đầu tiên đưa vào `commentary`,
            // nhưng chặn văn bản báo cáo sau tool call cuối cùng (#131/#136/#140).
            if !extraction.trailing_prose.trim().is_empty() {
                return protocol_error(
                    raw_response,
                    WebProtocolErrorCode::MixedToolAndTextContent,
                    format!("Không được viết nội dung báo cáo sau khối {CALL_OPEN}/{PATCH_OPEN} trong cùng lượt gọi lệnh."),
                );
            }

            let commentary = (!extraction.leading_prose.trim().is_empty())
                .then(|| extraction.leading_prose.trim().to_string());

            return StrictWebResponseResult::ToolCalls {
                calls: extraction.calls,
                commentary,
                step_note: raw_step_note,
                raw_response: raw_response.to_string(),
            };
        }

        // Chốt chặn Fail-Closed bên trong `[[RESP]]`: tuyệt đối không để thẻ lệnh thô/hỏng lọt ra UI như FinalAnswer.
        let leaked_markers = detect_reserved_control_markers(&body_outside_code);
        if !leaked_markers.is_empty() {
            let err_code = classify_leaked_marker_error(&leaked_markers);
            return protocol_error(
                raw_response,
                err_code,
                format!(
                    "Phản hồi chứa thẻ điều khiển chưa hợp lệ ({}) bên trong {RESP_OPEN}.",
                    leaked_markers.join(", ")
                ),
            );
        }

        // 8. Final Answer: xử lý thẻ `<proposed_plan>` lẻ và rác `[cite: ...]` của Gemini Web.
        let final_content = finalize_answer_content(&body_without_notes, collaboration_mode);

        StrictWebResponseResult::FinalAnswer {
            content: final_content,
            raw_response: raw_response.to_string(),
            has_envelope,
        }
    }
}

fn protocol_error(
    raw_response: &str,
    code: WebProtocolErrorCode,
    message: impl Into<String>,
) -> StrictWebResponseResult {
    StrictWebResponseResult::ProtocolError {
        code,
        message: message.into(),
        raw_response: raw_response.to_string(),
    }
}

/// Kiểm tra transport wrapper 4-backtick ````markdown ... ```` hợp lệ bao trọn phản hồi.
fn has_complete_transport_fence(raw_response: &str) -> bool {
    let trimmed = raw_response.trim();
    let Some(first_nl) = trimmed.find('\n') else {
        return false;
    };
    let first_line = trimmed[..first_nl].trim_end();
    if !first_line.starts_with("````markdown") {
        return false;
    }
    if first_line["````markdown".len()..]
        .bytes()
        .any(|b| b != b' ' && b != b'\t')
    {
        return false;
    }
    let rest = &trimmed[first_nl + 1..];
    let lines: Vec<&str> = rest.lines().collect();
    for line in lines.iter().rev() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let ticks = t.bytes().take_while(|&b| b == b'`').count();
        if ticks >= 4 {
            let after = t[ticks..].trim();
            return after.is_empty() || is_short_gemini_fence_noise(after);
        }
        // Cho phép tối đa 1 dòng backtick mồ côi ngắn sau ```` Grok (#190).
        if (1..=3).contains(&ticks) && t[ticks..].trim().is_empty() {
            continue;
        }
        return false;
    }
    false
}

/// Quét các reserved control markers trong phản hồi (fail-closed không cho lọt thành final text).
fn detect_reserved_control_markers(content: &str) -> Vec<&'static str> {
    let lower = content.to_ascii_lowercase();
    let checks: &[(&str, &str)] = &[
        ("[[call]]", CALL_OPEN),
        ("[[call ", CALL_OPEN),
        ("[[call\t", CALL_OPEN),
        ("[[/call]]", CALL_CLOSE),
        ("[[patch]]", PATCH_OPEN),
        ("[[patch ", PATCH_OPEN),
        ("[[patch\t", PATCH_OPEN),
        ("[[/patch]]", PATCH_CLOSE),
        ("<thought", "<thought>"),
        ("</thought>", "</thought>"),
        ("<thinking", "<thinking>"),
        ("</thinking>", "</thinking>"),
        ("*** begin patch", "*** Begin Patch"),
        ("*** end patch", "*** End Patch"),
        ("*** add file:", "*** Add File:"),
        ("*** update file:", "*** Update File:"),
        ("*** delete file:", "*** Delete File:"),
        ("[[resp]]", RESP_OPEN),
        ("[[/resp]]", RESP_CLOSE),
    ];
    let mut found = Vec::new();
    for (needle, label) in checks {
        if lower.contains(needle) && !found.contains(label) {
            found.push(*label);
        }
    }
    found
}

fn classify_leaked_marker_error(markers: &[&str]) -> WebProtocolErrorCode {
    if markers.iter().any(|m| {
        matches!(
            *m,
            PATCH_OPEN
                | PATCH_CLOSE
                | "*** Begin Patch"
                | "*** End Patch"
                | "*** Add File:"
                | "*** Update File:"
                | "*** Delete File:"
        )
    }) {
        WebProtocolErrorCode::InvalidPatchEnvelope
    } else if markers.iter().any(|m| matches!(*m, CALL_OPEN | CALL_CLOSE)) {
        WebProtocolErrorCode::InvalidToolShape
    } else {
        WebProtocolErrorCode::MultipleResponseEnvelopes
    }
}

/// Cứu hộ an toàn cho final answer mở fence 3-4 backticks + `[[RESP]]` có chứa nested codeblock
/// khiến Gemini Web đóng sớm fence ngoài và nuốt thẻ `[[/RESP]]`.
fn salvage_swallowed_closing_envelope_for_final_answer(
    raw_response: &str,
    framed: &str,
) -> Option<String> {
    let raw_unescaped = unescape_protocol_brackets(raw_response.trim());
    let raw_trimmed = raw_unescaped.trim();
    let first_nl = raw_trimmed.find('\n')?;
    let first_line = raw_trimmed[..first_nl].trim();
    let open_ticks = first_line.bytes().take_while(|&b| b == b'`').count();
    if !(3..=4).contains(&open_ticks) {
        return None;
    }
    let after_ticks = first_line[open_ticks..].trim();
    if !after_ticks
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'_')
    {
        return None;
    }
    let rest_raw = raw_trimmed[first_nl + 1..].trim_start_matches([' ', '\t']);
    if !rest_raw.starts_with(RESP_OPEN) {
        return None;
    }
    let last_non_empty = raw_trimmed.lines().rev().find(|l| !l.trim().is_empty())?;
    let close_ticks = last_non_empty
        .trim()
        .bytes()
        .take_while(|&b| b == b'`')
        .count();
    if !(3..=4).contains(&close_ticks) || !last_non_empty.trim()[close_ticks..].trim().is_empty() {
        return None;
    }

    if !framed.starts_with(RESP_OPEN) || framed.contains(RESP_CLOSE) {
        return None;
    }
    let body = framed[RESP_OPEN.len()..].trim();
    if body.is_empty() {
        return None;
    }

    let lines: Vec<&str> = body.lines().collect();
    let mut open_fence: Option<(char, usize)> = None;
    let mut saw_nested_code_block = false;
    let mut cut_index = lines.len();

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(fence) = open_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                open_fence = None;
            }
            continue;
        }
        let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
        if (3..=4).contains(&ticks) && trimmed[ticks..].trim().is_empty() {
            let rest_only_fences = lines[i..].iter().all(|rl| {
                let rt = rl.trim();
                if rt.is_empty() {
                    return true;
                }
                let t = rt.bytes().take_while(|&b| b == b'`').count();
                (3..=4).contains(&t) && rt[t..].trim().is_empty()
            });
            if rest_only_fences {
                cut_index = i;
                break;
            }
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            open_fence = Some(opened);
            saw_nested_code_block = true;
        }
    }

    if !saw_nested_code_block || open_fence.is_some() {
        return None;
    }
    let cleaned_body = lines[..cut_index].join("\n").trim().to_string();
    if cleaned_body.is_empty() {
        return None;
    }
    let plain = strip_markdown_code_blocks(&cleaned_body);
    if !detect_reserved_control_markers(&plain).is_empty() {
        return None;
    }
    let (without_notes, _) = strip_step_notes(&cleaned_body);
    Some(without_notes.trim().to_string())
}

/// Bóc transport fence ngoài cùng bằng string scanner (không dùng backreference regex).
fn unwrap_transport_fence(raw: &str) -> String {
    let mut trimmed = unescape_protocol_brackets(raw.trim());

    // 1. Dạng inline 1 dòng: `[[RESP]]...[[/RESP]]` (#148)
    if let Some(inner) = strip_matching_inline_backticks(&trimmed) {
        if inner.contains(RESP_OPEN) && inner.contains(RESP_CLOSE) {
            return inner.trim().to_string();
        }
    }

    // 2. Bóc outer code fence (3 hoặc 4 backticks) nếu khớp đầu và cuối (tính cả trailing noise Gemini #190).
    if let Some(unwrapped) = try_unwrap_outer_fence(&trimmed) {
        trimmed = unwrapped;
    }

    // 3. Làm sạch trailing backtick/noise còn sót lại ngay sau `[[/RESP]]` (#190).
    if let Some(clean_tail) = strip_trailing_fence_noise_after_root_close(&trimmed) {
        trimmed = clean_tail;
    }

    // 4. Làm sạch câu dẫn/fence mở dính trước `[[RESP]]` (#145, #160).
    if let Some(clean_head) = strip_leading_fence_before_root_open(&trimmed) {
        trimmed = clean_head;
    }

    trimmed.trim().to_string()
}

fn strip_matching_inline_backticks(s: &str) -> Option<&str> {
    let open_ticks = s.bytes().take_while(|&b| b == b'`').count();
    if open_ticks == 0 || open_ticks > 4 {
        return None;
    }
    let close_ticks = s.bytes().rev().take_while(|&b| b == b'`').count();
    if close_ticks != open_ticks || s.len() <= open_ticks * 2 {
        return None;
    }
    let inner = &s[open_ticks..s.len() - close_ticks];
    if inner.contains('\n') {
        return None;
    }
    Some(inner)
}

fn try_unwrap_outer_fence(s: &str) -> Option<String> {
    let first_nl = s.find('\n')?;
    let first_line = s[..first_nl].trim();
    let fence_len = first_line.bytes().take_while(|&b| b == b'`').count();
    if fence_len < 3 {
        return None;
    }
    let lang = first_line[fence_len..].trim();
    if lang.contains('`') {
        return None;
    }

    let rest = &s[first_nl + 1..];
    let lines: Vec<&str> = rest.lines().collect();
    if lines.is_empty() {
        return None;
    }

    // Tìm dòng đóng fence cuối cùng (bỏ qua dòng trống cuối hoặc dòng nhiễu ngắn kiểu `Grok` / ```` ``` ````).
    let mut end_idx = lines.len();
    let mut found_close = false;
    for (idx, line) in lines.iter().enumerate().rev() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let ticks = t.bytes().take_while(|&b| b == b'`').count();
        if ticks >= fence_len {
            let after_ticks = t[ticks..].trim();
            if after_ticks.is_empty() || is_short_gemini_fence_noise(after_ticks) {
                end_idx = idx;
                found_close = true;
                break;
            }
        }
        // Cho phép đúng 1 dòng trailing noise ngắn ngay sau fence đóng (vd ```` ```` Grok\n\n``` ```` #190)
        if (1..=4).contains(&ticks) && t[ticks..].trim().is_empty() {
            continue;
        }
        break;
    }

    if !found_close {
        return None;
    }

    let inner_lines = &lines[..end_idx];
    let inner = inner_lines.join("\n");
    let inner_trimmed = inner.trim();

    // Nếu là fence 3-backtick, kiểm tra xem bên trong có dòng đóng 3-backtick con mồ côi hay không (#167/#228).
    if fence_len == 3 {
        let lang_lower = lang.to_ascii_lowercase();
        let is_resp_lang = lang_lower == "resp";
        let has_nested_close = has_unbalanced_three_tick_close(inner_lines);
        if has_nested_close && !is_resp_lang {
            return None;
        }
        if is_resp_lang
            && !inner_trimmed.starts_with(RESP_OPEN)
            && !inner_trimmed.contains(RESP_OPEN)
            && !inner_trimmed.contains(RESP_CLOSE)
        {
            return Some(format!("{RESP_OPEN}\n{inner_trimmed}\n{RESP_CLOSE}"));
        }
        return Some(inner_trimmed.to_string());
    }

    Some(inner_trimmed.to_string())
}

fn has_unbalanced_three_tick_close(lines: &[&str]) -> bool {
    let mut in_nested = false;
    for line in lines {
        let t = line.trim();
        let ticks = t.bytes().take_while(|&b| b == b'`').count();
        if ticks >= 3 {
            let after = t[ticks..].trim();
            if !in_nested && !after.is_empty() {
                in_nested = true;
            } else if in_nested && after.is_empty() {
                in_nested = false;
            } else if !in_nested && after.is_empty() {
                return true;
            }
        }
    }
    false
}

fn is_short_gemini_fence_noise(s: &str) -> bool {
    if s.is_empty() || s.len() > 24 {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn strip_trailing_fence_noise_after_root_close(s: &str) -> Option<String> {
    let close_pos = s.rfind(RESP_CLOSE)?;
    let end = close_pos + RESP_CLOSE.len();
    let tail = s[end..].trim();
    if tail.is_empty() {
        return None;
    }
    let ticks = tail.bytes().take_while(|&b| b == b'`').count();
    if (1..=4).contains(&ticks) {
        let after = tail[ticks..].trim();
        if after.is_empty() {
            return Some(s[..end].trim().to_string());
        }
        // Dạng ```` Grok\n\n```
        let parts: Vec<&str> = after.split_whitespace().collect();
        if parts.len() == 1 && is_short_gemini_fence_noise(parts[0]) {
            return Some(s[..end].trim().to_string());
        }
        if parts.len() == 2
            && is_short_gemini_fence_noise(parts[0])
            && parts[1].bytes().all(|b| b == b'`')
        {
            return Some(s[..end].trim().to_string());
        }
    }
    None
}

fn strip_leading_fence_before_root_open(s: &str) -> Option<String> {
    let open_pos = s.find(RESP_OPEN)?;
    if open_pos == 0 {
        return None;
    }
    let prefix = s[..open_pos].trim();
    if prefix.is_empty() {
        return Some(s[open_pos..].to_string());
    }
    // Bỏ fence mở hoặc inline backtick dính liền trước `[[RESP]]` (#145, #148, #160).
    let last_line = prefix.lines().last().unwrap_or(prefix).trim();
    if last_line.starts_with('`') {
        let ticks = last_line.bytes().take_while(|&b| b == b'`').count();
        if ticks >= 1 {
            let lang = last_line[ticks..].trim();
            if lang.is_empty()
                || lang
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'_')
            {
                return Some(s[open_pos..].to_string());
            }
        }
    }
    // Trường hợp câu dẫn dính ngay trước ```` ``` ```` trên cùng dòng (#160)
    if let Some(tick_idx) = prefix.rfind("```") {
        let after = prefix[tick_idx..].trim_start_matches('`').trim();
        if after.is_empty() || is_short_gemini_fence_noise(after) {
            return Some(s[open_pos..].to_string());
        }
    }
    None
}

/// Quét cặp `[[RESP]]...[[/RESP]]` ở ngoài cùng, bỏ qua thẻ nằm trong codeblock con hoặc `apply_patch` (#228).
fn extract_top_level_envelopes(s: &str) -> Result<Vec<String>, (WebProtocolErrorCode, String)> {
    let mut envelopes = Vec::new();
    let lines: Vec<&str> = s.lines().collect();
    let mut active_fence: Option<(char, usize)> = None;
    let mut in_patch = false;
    let mut in_root = false;
    let mut current_root: Vec<String> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let line = *line;
        let trimmed = line.trim();

        // Đang trong `[[RESP]]`
        if in_root {
            if let Some(fence) = active_fence {
                if is_closing_fence(trimmed, fence.0, fence.1) {
                    active_fence = None;
                }
                current_root.push(line.to_string());
                continue;
            }
            if !in_patch {
                if let Some(opened) = detect_opening_fence(trimmed) {
                    active_fence = Some(opened);
                    current_root.push(line.to_string());
                    continue;
                }
                if is_apply_patch_open(trimmed) {
                    in_patch = true;
                    current_root.push(line.to_string());
                    if trimmed.contains(PATCH_CLOSE) {
                        in_patch = false;
                    }
                    continue;
                }
                if trimmed == RESP_CLOSE {
                    envelopes.push(current_root.join("\n"));
                    current_root.clear();
                    in_root = false;
                    continue;
                }
                // Hỗ trợ trường hợp `[[RESP]]...nội dung...[[/RESP]]` trên cùng 1 dòng.
                if let Some(before_close) = line.strip_suffix(RESP_CLOSE) {
                    if !before_close.contains(RESP_OPEN) {
                        current_root.push(before_close.to_string());
                        envelopes.push(current_root.join("\n"));
                        current_root.clear();
                        in_root = false;
                        continue;
                    }
                }
            } else if trimmed.contains(PATCH_CLOSE) {
                in_patch = false;
            }
            current_root.push(line.to_string());
            continue;
        }

        // Ngoài `[[RESP]]`: bỏ qua codeblock Markdown
        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            let next_non_empty = lines[idx + 1..]
                .iter()
                .map(|l| l.trim())
                .find(|l| !l.is_empty());
            // Nếu dòng không rỗng kế tiếp bắt đầu bằng `[[RESP]]`, đây là transport fence
            // bọc một khối `[[RESP]]` độc lập (như trường hợp `rp_5519c2db`), không phải
            // codeblock ví dụ thông thường — bỏ qua dòng mở để tiếp tục bắt đủ envelope.
            if next_non_empty.is_some_and(|l| l.starts_with(RESP_OPEN)) {
                continue;
            }
            active_fence = Some(opened);
            continue;
        }

        // Kiểm tra `[[RESP]]...[[/RESP]]` gọn trên cùng 1 dòng
        if let Some(after_open) = trimmed.strip_prefix(RESP_OPEN) {
            if let Some(inner) = after_open.strip_suffix(RESP_CLOSE) {
                envelopes.push(inner.trim().to_string());
                continue;
            }
            in_root = true;
            if !after_open.trim().is_empty() {
                current_root.push(after_open.to_string());
            }
        }
    }

    if in_root {
        return Err((
            WebProtocolErrorCode::MissingResponseEnvelope,
            format!("Tìm thấy thẻ mở {RESP_OPEN} nhưng thiếu thẻ đóng {RESP_CLOSE}."),
        ));
    }

    Ok(envelopes)
}

fn detect_opening_fence(trimmed_line: &str) -> Option<(char, usize)> {
    let first = trimmed_line.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed_line.chars().take_while(|&c| c == first).count();
    if len < 3 {
        return None;
    }
    let info = &trimmed_line[len..];
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_closing_fence(trimmed_line: &str, ch: char, min_len: usize) -> bool {
    let len = trimmed_line.chars().take_while(|&c| c == ch).count();
    len >= min_len && trimmed_line[len..].trim().is_empty()
}

/// Phân tích thẻ mở `[[PATCH]]` hoặc `[[PATCH path="..."]]` / `[[PATCH file="..."]]` / `[[PATCH target="..."]]`.
fn parse_patch_open_tag(trimmed_line: &str) -> Option<(Option<String>, &str)> {
    let bytes = trimmed_line.as_bytes();
    if bytes.len() >= PATCH_OPEN.len()
        && bytes[..PATCH_OPEN.len()].eq_ignore_ascii_case(PATCH_OPEN.as_bytes())
    {
        return Some((None, &trimmed_line[PATCH_OPEN.len()..]));
    }
    const PATCH_ATTR_PREFIX: &str = "[[PATCH";
    if bytes.len() <= PATCH_ATTR_PREFIX.len()
        || !bytes[..PATCH_ATTR_PREFIX.len()].eq_ignore_ascii_case(PATCH_ATTR_PREFIX.as_bytes())
    {
        return None;
    }
    let next_ch = trimmed_line[PATCH_ATTR_PREFIX.len()..].chars().next()?;
    if next_ch != ' ' && next_ch != '\t' {
        return None;
    }
    let close_rel = trimmed_line[PATCH_ATTR_PREFIX.len()..].find("]]")?;
    let attrs_raw =
        trimmed_line[PATCH_ATTR_PREFIX.len()..PATCH_ATTR_PREFIX.len() + close_rel].trim();
    let rest = &trimmed_line[PATCH_ATTR_PREFIX.len() + close_rel + 2..];
    let opt_path = extract_patch_tag_path(attrs_raw);
    Some((opt_path, rest))
}

fn extract_patch_tag_path(attrs_raw: &str) -> Option<String> {
    let trimmed = attrs_raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    for key in ["path=", "file=", "target="] {
        let mut search_from = 0usize;
        while let Some(rel) = lower[search_from..].find(key) {
            let pos = search_from + rel;
            let boundary_ok = pos == 0
                || trimmed[..pos]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_whitespace());
            if boundary_ok {
                let val_part = trimmed[pos + key.len()..].trim_start();
                let extracted = if let Some(after_q) = val_part.strip_prefix('"') {
                    after_q.split('"').next()
                } else if let Some(after_q) = val_part.strip_prefix('\'') {
                    after_q.split('\'').next()
                } else {
                    val_part.split_whitespace().next()
                };
                if let Some(p) = extracted.map(str::trim).filter(|s| !s.is_empty()) {
                    return Some(p.to_string());
                }
            }
            search_from = pos + key.len();
        }
    }
    // Chuỗi đường dẫn đơn không chứa dấu `=` và khoảng trắng: `[[PATCH src/main.rs]]`.
    if !trimmed.contains('=') && !trimmed.chars().any(char::is_whitespace) {
        let cleaned = trimmed.trim_matches('"').trim_matches('\'').trim();
        if !cleaned.is_empty() {
            return Some(cleaned.to_string());
        }
    }
    None
}

fn is_apply_patch_open(trimmed_line: &str) -> bool {
    parse_patch_open_tag(trimmed_line).is_some()
}

/// Chuẩn hóa nội dung `[[PATCH]]` về định dạng chuẩn `*** Begin Patch` ... `*** End Patch`
/// (cứu hộ trường hợp model xuất `[[PATCH path="..."]]` kèm unified diff `@@ -a,b +c,d @@`).
fn normalize_patch_payload(raw_patch: &str, tag_path: Option<&str>) -> String {
    let trimmed = raw_patch.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("*** Begin Patch") {
        return trimmed.to_string();
    }
    if trimmed.starts_with("*** Add File: ")
        || trimmed.starts_with("*** Update File: ")
        || trimmed.starts_with("*** Delete File: ")
    {
        if trimmed.ends_with("*** End Patch") {
            return format!("*** Begin Patch\n{trimmed}");
        }
        return format!("*** Begin Patch\n{trimmed}\n*** End Patch");
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    let mut is_new_file = false;
    let mut header_path: Option<String> = None;
    let mut body_lines: Vec<&str> = Vec::with_capacity(lines.len());
    let mut saw_unified_marker = false;
    let mut saw_hunk_or_minus = false;
    let mut saw_diff_line = false;

    for line in &lines {
        if line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
        {
            saw_unified_marker = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            saw_unified_marker = true;
            if rest.trim() == "/dev/null" {
                is_new_file = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            saw_unified_marker = true;
            let p = rest.trim();
            if p != "/dev/null" && !p.is_empty() {
                let clean = p.strip_prefix("b/").unwrap_or(p).trim();
                if !clean.is_empty() {
                    header_path = Some(clean.to_string());
                }
            }
            continue;
        }
        if line.starts_with("@@") {
            saw_unified_marker = true;
            saw_hunk_or_minus = true;
        } else if line.starts_with('-') {
            saw_hunk_or_minus = true;
            saw_diff_line = true;
        } else if line.starts_with('+') || line.starts_with(' ') {
            saw_diff_line = true;
        }
        body_lines.push(line);
    }

    let resolved_path = tag_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(header_path);

    let has_non_empty_body = body_lines.iter().any(|l| !l.trim().is_empty());
    let all_non_empty_added = has_non_empty_body
        && body_lines
            .iter()
            .all(|l| l.is_empty() || l.starts_with('+'));

    if let Some(path) = resolved_path {
        if has_non_empty_body && (saw_unified_marker || saw_diff_line) {
            let body = body_lines.join("\n");
            if is_new_file || (!saw_hunk_or_minus && all_non_empty_added) {
                let add_body = body_lines
                    .iter()
                    .map(|l| if l.is_empty() { "+" } else { *l })
                    .collect::<Vec<_>>()
                    .join("\n");
                return format!("*** Begin Patch\n*** Add File: {path}\n{add_body}\n*** End Patch");
            }
            return format!("*** Begin Patch\n*** Update File: {path}\n{body}\n*** End Patch");
        }
    }

    trimmed.to_string()
}

fn strip_markdown_code_blocks(content: &str) -> String {
    let mut out = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            active_fence = Some(opened);
            continue;
        }
        out.push(remove_inline_code(line));
    }

    out.join("\n")
}

fn remove_inline_code(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut len = 1;
            while i + len < bytes.len() && bytes[i + len] == b'`' {
                len += 1;
            }
            let close_pat = "`".repeat(len);
            if let Some(rel) = line[i + len..].find(&close_pat) {
                i = i + len + rel + len;
                continue;
            }
        }
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn contains_thought_tag(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("<thought>")
        || lower.contains("</thought>")
        || lower.contains("<thinking>")
        || lower.contains("</thinking>")
}

fn extract_current_step_line(note: &str) -> Option<String> {
    const LABELS: &[&str] = &["bước này:", "buoc nay:", "this step:", "next step:"];
    for raw_line in note.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "))
        {
            line = rest.trim();
        }
        let cleaned = line.replace("**", "").replace('`', "");
        let lower = cleaned.to_lowercase();
        for label in LABELS {
            if lower.starts_with(label) {
                let value = cleaned[label.len()..].trim();
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn truncate_note_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

fn clean_note_line(raw: &str) -> String {
    let mut line = raw.trim();
    if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
    {
        line = rest.trim();
    }
    line.replace("**", "").replace('`', "").trim().to_string()
}

fn parse_checklist_line(raw: &str) -> Option<StepChecklistItem> {
    let mut s = raw.trim();
    // Bỏ bullet `- `, `* `, `• ` hoặc số thứ tự `1. ` / `1) `
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("• "))
    {
        s = rest.trim();
    } else {
        let digits_len = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 && digits_len <= 2 {
            let after_digits = &s[digits_len..];
            if let Some(rest) = after_digits
                .strip_prefix(". ")
                .or_else(|| after_digits.strip_prefix(") "))
            {
                s = rest.trim();
            }
        }
    }
    if !s.starts_with('[') || s.len() < 4 {
        return None;
    }
    let close_idx = s.find(']')?;
    if close_idx != 2 {
        return None;
    }
    let marker = s.as_bytes()[1] as char;
    let status = match marker {
        'x' | 'X' => StepChecklistStatus::Done,
        '~' | '>' | '-' => StepChecklistStatus::InProgress,
        '!' => StepChecklistStatus::Failed,
        ' ' => StepChecklistStatus::Pending,
        _ => return None,
    };
    let title = s[close_idx + 1..].trim().replace("**", "");
    if title.is_empty() {
        return None;
    }
    Some(StepChecklistItem {
        title: truncate_note_chars(&title, 140),
        status,
        elapsed_ms: None,
        started_at_ms: None,
    })
}

fn parse_advance_step_command(raw: &str) -> Option<usize> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() != 1 {
        return None;
    }
    let lowered = clean_note_line(lines[0]).to_lowercase();
    let rest = lowered
        .strip_prefix("step:")
        .or_else(|| lowered.strip_prefix("step "))
        .or_else(|| lowered.strip_prefix("buoc:"))
        .or_else(|| lowered.strip_prefix("buoc "))
        .or_else(|| lowered.strip_prefix("bước:"))
        .or_else(|| lowered.strip_prefix("bước "))?;
    let token = rest.split_whitespace().next()?;
    let n = token.trim_end_matches('/').parse::<usize>().ok()?;
    (1..=12).contains(&n).then_some(n)
}

/// Khử escape Markdown (`\[`, `\]`, `\_`) do `htmd` chèn bên trong `[[STEP]]`.
fn unescape_markdown_in_step_note(raw: &str) -> String {
    if !raw.contains('\\') {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'\\' {
                out.push_str("\\\\");
                i += 2;
                continue;
            }
            if matches!(bytes[i + 1], b'[' | b']' | b'_') {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
        }
        let Some(ch) = raw[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Phân tích nội dung thô của `[[STEP]]` thành Checklist GFM, chỉ lệnh `step: N`, hoặc dòng Focus.
pub fn parse_step_note_content(raw: &str) -> Option<ParsedStepNote> {
    let unescaped = unescape_markdown_in_step_note(raw);
    let trimmed = unescaped.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 1. Ưu tiên GFM Checklist nếu có >= 2 dòng checkbox.
    let mut items: Vec<StepChecklistItem> = Vec::new();
    for line in trimmed.lines() {
        if let Some(item) = parse_checklist_line(line) {
            items.push(item);
            if items.len() >= 12 {
                break;
            }
        }
    }
    if items.len() >= 2 {
        let has_in_progress = items
            .iter()
            .any(|it| it.status == StepChecklistStatus::InProgress);
        if !has_in_progress {
            if let Some(first_pending) = items
                .iter_mut()
                .find(|it| it.status == StepChecklistStatus::Pending)
            {
                first_pending.status = StepChecklistStatus::InProgress;
            }
        }
        return Some(ParsedStepNote::Checklist { items });
    }
    // 2. Chỉ lệnh chuyển bước ngắn (`step: 2`, `bước: 2`).
    if let Some(step_index) = parse_advance_step_command(trimmed) {
        return Some(ParsedStepNote::AdvanceTo { step_index });
    }
    // 3. Nhãn `Bước này:` / `This step:` truyền thống.
    if let Some(step) = extract_current_step_line(trimmed) {
        return Some(ParsedStepNote::Focus {
            text: truncate_note_chars(&step, 140),
        });
    }
    // 4. Dòng trần ngắn không nhãn (mẫu thực tế Assistant).
    let non_empty: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if !non_empty.is_empty() && non_empty.len() <= 2 {
        let candidate = clean_note_line(non_empty[0]);
        let lower = candidate.to_lowercase();
        let is_meta_label = lower.starts_with("mục tiêu:")
            || lower.starts_with("muc tieu:")
            || lower.starts_with("tiến độ:")
            || lower.starts_with("tien do:")
            || lower.starts_with("bước trước:")
            || lower.starts_with("buoc truoc:");
        if !candidate.is_empty() && !is_meta_label {
            return Some(ParsedStepNote::Focus {
                text: truncate_note_chars(&candidate, 140),
            });
        }
    }
    None
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return Some(0);
    }
    if nb.len() > hb.len() {
        return None;
    }
    (0..=hb.len() - nb.len()).find(|&idx| hb[idx..idx + nb.len()].eq_ignore_ascii_case(nb))
}

fn is_call_or_patch_open_line(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    let is_call = bytes.len() >= CALL_OPEN.len()
        && bytes[..CALL_OPEN.len()].eq_ignore_ascii_case(CALL_OPEN.as_bytes());
    is_call || is_apply_patch_open(trimmed)
}

fn strip_step_notes_raw(body: &str) -> (String, Option<String>) {
    let lines: Vec<&str> = body.lines().collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut raw_notes: Vec<String> = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            out_lines.push(line.to_string());
            i += 1;
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            active_fence = Some(opened);
            out_lines.push(line.to_string());
            i += 1;
            continue;
        }

        let Some(open_pos) = find_ascii_ci(line, STEP_OPEN) else {
            out_lines.push(line.to_string());
            i += 1;
            continue;
        };

        let before = &line[..open_pos];
        let after_open = &line[open_pos + STEP_OPEN.len()..];

        // Case 1a: `[[STEP]]...[[/STEP]]` trên cùng dòng (hỗ trợ nhiều cặp trên 1 dòng).
        if find_ascii_ci(after_open, STEP_CLOSE).is_some() {
            let mut remainder = String::from(before);
            let mut cursor = after_open;
            let mut matched_closed = false;
            loop {
                let Some(close_pos) = find_ascii_ci(cursor, STEP_CLOSE) else {
                    if matched_closed {
                        remainder.push_str(cursor);
                    }
                    break;
                };
                matched_closed = true;
                let inner = cursor[..close_pos].trim();
                if !inner.is_empty() {
                    raw_notes.push(inner.to_string());
                }
                let tail = &cursor[close_pos + STEP_CLOSE.len()..];
                if let Some(next_open) = find_ascii_ci(tail, STEP_OPEN) {
                    remainder.push_str(&tail[..next_open]);
                    cursor = &tail[next_open + STEP_OPEN.len()..];
                } else {
                    remainder.push_str(tail);
                    break;
                }
            }
            if !remainder.trim().is_empty() {
                out_lines.push(remainder);
            }
            i += 1;
            continue;
        }

        // Case 1b & Case 2: `[[STEP]]` mở nhiều dòng — tìm `[[/STEP]]` hoặc tự đóng ngay trước `[[CALL]]`/`[[PATCH]]`.
        let mut buf: Vec<&str> = Vec::new();
        if !after_open.is_empty() {
            buf.push(after_open);
        }
        let mut j = i + 1;
        let mut closed_explicitly = false;
        let mut auto_closed_at_tool = false;
        let mut close_tail: Option<&str> = None;

        while j < lines.len() {
            let cur = lines[j];
            let cur_trimmed = cur.trim();
            if let Some(close_pos) = find_ascii_ci(cur, STEP_CLOSE) {
                let part = &cur[..close_pos];
                if !part.is_empty() {
                    buf.push(part);
                }
                let tail = &cur[close_pos + STEP_CLOSE.len()..];
                if !tail.trim().is_empty() {
                    close_tail = Some(tail);
                }
                closed_explicitly = true;
                break;
            }
            if is_call_or_patch_open_line(cur_trimmed) {
                auto_closed_at_tool = true;
                break;
            }
            buf.push(cur);
            j += 1;
        }

        if closed_explicitly || auto_closed_at_tool {
            let inner = buf.join("\n").trim().to_string();
            if !inner.is_empty() {
                raw_notes.push(inner);
            }
            if !before.trim().is_empty() {
                out_lines.push(before.to_string());
            }
            if let Some(tail) = close_tail {
                out_lines.push(tail.to_string());
            }
            i = if closed_explicitly { j + 1 } else { j };
        } else {
            // Case 3: thiếu `[[/STEP]]` và không có `[[CALL]]`/`[[PATCH]]` phía sau -> giữ nguyên để không nuốt final answer.
            out_lines.push(line.to_string());
            i += 1;
        }
    }

    let cleaned = out_lines.join("\n");
    let joined = (!raw_notes.is_empty()).then(|| raw_notes.join("\n"));
    (cleaned, joined)
}

fn strip_step_notes(body: &str) -> (String, Option<String>) {
    let (cleaned, raw_note) = strip_step_notes_raw(body);
    let note = raw_note.and_then(|raw| extract_current_step_line(&raw));
    (cleaned, note)
}

fn strip_gemini_cite_markers_in_line(line: &str) -> String {
    if !line.contains('[') {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut inline_ticks: usize = 0;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - start;
            if inline_ticks == 0 {
                inline_ticks = tick_len;
            } else if inline_ticks == tick_len {
                inline_ticks = 0;
            }
            out.push_str(&line[start..i]);
            continue;
        }

        if inline_ticks == 0 && bytes[i] == b'[' {
            let rest = &line[i..];
            if rest.len() >= 8
                && rest
                    .as_bytes()
                    .get(..6)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"[cite:"))
            {
                if let Some(rel_close) = rest[6..].find(']') {
                    let inner = &rest[6..6 + rel_close];
                    let has_digit = inner.bytes().any(|b| b.is_ascii_digit());
                    let valid_chars = inner.chars().all(|c| {
                        c.is_ascii_digit()
                            || c.is_ascii_whitespace()
                            || matches!(c, ',' | '-' | '–')
                    });
                    if has_digit && valid_chars {
                        let after_idx = i + 6 + rel_close + 1;
                        let next_ch = line[after_idx..].chars().next();
                        let trim_prev_space = next_ch.is_none()
                            || matches!(next_ch, Some('.' | ',' | ';' | ':' | '!' | '?'));
                        if trim_prev_space && out.ends_with(' ') {
                            out.pop();
                        }
                        i = after_idx;
                        continue;
                    }
                }
            }
        }

        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_gemini_cite_markers(content: &str) -> String {
    let mut out = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            out.push(line.to_string());
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            active_fence = Some(opened);
            out.push(line.to_string());
            continue;
        }
        let cleaned = strip_gemini_cite_markers_in_line(line);
        if cleaned != line && cleaned.trim().is_empty() {
            continue;
        }
        out.push(cleaned);
    }
    out.join("\n")
}

fn finalize_answer_content(content: &str, collaboration_mode: CollaborationMode) -> String {
    let mut out = if collaboration_mode == CollaborationMode::Default {
        strip_standalone_proposed_plan_tags(content)
    } else {
        content.to_string()
    };
    out = strip_gemini_cite_markers(&out);
    out.trim().to_string()
}

fn strip_standalone_proposed_plan_tags(content: &str) -> String {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = RE
        .get_or_init(|| Regex::new(r"(?i)</?\s*proposed[\\_]*plan\s*>").ok())
        .as_ref()
    else {
        return content.to_string();
    };
    let mut out = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            out.push(line.to_string());
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            active_fence = Some(opened);
            out.push(line.to_string());
            continue;
        }
        let cleaned = re.replace_all(line, "").into_owned();
        if cleaned != line && cleaned.trim().is_empty() {
            continue;
        }
        out.push(cleaned);
    }
    out.join("\n")
}

struct ToolExtraction {
    calls: Vec<StrictWebToolCall>,
    leading_prose: String,
    trailing_prose: String,
}

/// Bóc đúng 1 cặp code fence bọc trọn payload bên trong `[[CALL]]` hoặc `[[PATCH]]`.
/// Giữ nguyên thụt lề từng dòng bên trong để không làm lệch context line của `apply_patch`.
fn strip_single_inner_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    let Some(first_nl) = trimmed.find('\n') else {
        return trimmed;
    };
    let Some(last_nl) = trimmed.rfind('\n') else {
        return trimmed;
    };
    if first_nl >= last_nl {
        return trimmed;
    }
    let first_line = trimmed[..first_nl].trim();
    let last_line = trimmed[last_nl + 1..].trim();
    let Some((fence_ch, fence_len)) = detect_opening_fence(first_line) else {
        return trimmed;
    };
    if !is_closing_fence(last_line, fence_ch, fence_len) {
        return trimmed;
    }
    let middle = &trimmed[first_nl + 1..last_nl];
    if middle
        .lines()
        .any(|line| is_closing_fence(line.trim(), fence_ch, fence_len))
    {
        return trimmed;
    }
    middle.trim_matches(|c| c == '\r' || c == '\n')
}

/// Sửa an toàn các lỗi JSON hay gặp khi Web AI chèn mã dài vào `[[CALL]]`:
/// - Control character trần (`\n`, `\r`, `\t`, `0x00..=0x1F`) bên trong string JSON.
/// - Backslash escape thừa do `htmd`/Markdown/Gemini (`\_`, `\*`, `\[`, `\]`, `\~`, `\%`).
/// - Escape không hợp lệ khác trong string JSON (vd regex `\s`, `\d`, `\.`, `\'`) -> double-escape.
fn repair_tool_call_json(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + 16);
    let mut in_string = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if !in_string {
            if b == b'"' {
                in_string = true;
                out.push('"');
                i += 1;
                continue;
            }
            let Some(ch) = raw[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        match b {
            b'"' => {
                in_string = false;
                out.push('"');
                i += 1;
            }
            b'\\' => {
                if i + 1 >= bytes.len() {
                    out.push_str(r"\\");
                    i += 1;
                    continue;
                }
                let next = bytes[i + 1];
                if matches!(next, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') {
                    out.push('\\');
                    out.push(next as char);
                    i += 2;
                } else if next == b'u'
                    && i + 6 <= bytes.len()
                    && bytes[i + 2..i + 6].iter().all(|c| c.is_ascii_hexdigit())
                {
                    out.push_str(&raw[i..i + 6]);
                    i += 6;
                } else if matches!(next, b'_' | b'*' | b'[' | b']' | b'~' | b'%') {
                    out.push(next as char);
                    i += 2;
                } else if let Some(ch) = raw[i + 1..].chars().next() {
                    out.push_str(r"\\");
                    out.push(ch);
                    i += 1 + ch.len_utf8();
                } else {
                    out.push_str(r"\\");
                    i += 1;
                }
            }
            b'\n' => {
                out.push_str(r"\n");
                i += 1;
            }
            b'\r' => {
                out.push_str(r"\r");
                i += 1;
            }
            b'\t' => {
                out.push_str(r"\t");
                i += 1;
            }
            0x00..=0x1F => {
                out.push_str(&format!("\\u{b:04x}"));
                i += 1;
            }
            _ => {
                let Some(ch) = raw[i..].chars().next() else {
                    break;
                };
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn extract_tool_calls_outside_code(
    body: &str,
) -> Result<ToolExtraction, (WebProtocolErrorCode, String)> {
    let mut calls = Vec::new();
    let mut leading_prose = Vec::new();
    let mut trailing_prose = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if let Some(fence) = active_fence {
            if is_closing_fence(trimmed, fence.0, fence.1) {
                active_fence = None;
            }
            i += 1;
            continue;
        }
        if let Some(opened) = detect_opening_fence(trimmed) {
            active_fence = Some(opened);
            i += 1;
            continue;
        }

        // 1. Khối `[[CALL]]...[[/CALL]]`
        if let Some(first_rest) = trimmed.strip_prefix(CALL_OPEN) {
            let mut buf = String::new();
            let mut closed = false;
            if let Some(pos) = first_rest.find(CALL_CLOSE) {
                buf.push_str(&first_rest[..pos]);
                closed = true;
            } else {
                buf.push_str(first_rest);
                i += 1;
                while i < lines.len() {
                    let cur = lines[i];
                    if let Some(pos) = cur.find(CALL_CLOSE) {
                        buf.push('\n');
                        buf.push_str(&cur[..pos]);
                        closed = true;
                        break;
                    }
                    buf.push('\n');
                    buf.push_str(cur);
                    i += 1;
                }
            }
            if !closed {
                return Err((
                    WebProtocolErrorCode::IncompleteToolCall,
                    format!("Tìm thấy {CALL_OPEN} nhưng thiếu thẻ đóng {CALL_CLOSE}."),
                ));
            }
            let payload = strip_single_inner_fence(buf.trim()).trim();
            calls.push(parse_tool_call_json(payload)?);
            i += 1;
            continue;
        }

        // 2. Khối `[[PATCH]]...[[/PATCH]]` (hỗ trợ cứu hộ `[[PATCH path="..."]]` kèm unified diff).
        if let Some((tag_path, first_rest)) = parse_patch_open_tag(trimmed) {
            let mut buf = String::new();
            let mut closed = false;
            if let Some(pos) = first_rest.find(PATCH_CLOSE) {
                buf.push_str(&first_rest[..pos]);
                closed = true;
            } else {
                buf.push_str(first_rest);
                i += 1;
                while i < lines.len() {
                    let cur = lines[i];
                    if let Some(pos) = cur.find(PATCH_CLOSE) {
                        buf.push('\n');
                        buf.push_str(&cur[..pos]);
                        closed = true;
                        break;
                    }
                    buf.push('\n');
                    buf.push_str(cur);
                    i += 1;
                }
            }
            if !closed {
                return Err((
                    WebProtocolErrorCode::IncompletePatchCall,
                    format!("Tìm thấy {PATCH_OPEN} nhưng thiếu thẻ đóng {PATCH_CLOSE}."),
                ));
            }
            let raw_patch = strip_single_inner_fence(buf.trim());
            let patch = normalize_patch_payload(raw_patch, tag_path.as_deref());
            validate_patch_envelope_and_grammar(&patch)?;
            calls.push(StrictWebToolCall {
                id: None,
                name: "apply_patch".to_string(),
                arguments: Value::String(patch),
            });
            i += 1;
            continue;
        }

        if !trimmed.is_empty() {
            if calls.is_empty() {
                leading_prose.push(trimmed.to_string());
            } else {
                trailing_prose.push(trimmed.to_string());
            }
        }
        i += 1;
    }

    Ok(ToolExtraction {
        calls,
        leading_prose: leading_prose.join("\n"),
        trailing_prose: trailing_prose.join("\n"),
    })
}

fn parse_tool_call_json(
    raw_json: &str,
) -> Result<StrictWebToolCall, (WebProtocolErrorCode, String)> {
    let val: Value = match serde_json::from_str(raw_json) {
        Ok(v) => v,
        Err(first_err) => {
            let recovered = repair_tool_call_json(raw_json);
            if recovered != raw_json {
                serde_json::from_str(&recovered).map_err(|_| {
                    (
                        WebProtocolErrorCode::InvalidToolJson,
                        format!("JSON trong {CALL_OPEN} không hợp lệ: {first_err}"),
                    )
                })?
            } else {
                return Err((
                    WebProtocolErrorCode::InvalidToolJson,
                    format!("JSON trong {CALL_OPEN} không hợp lệ: {first_err}"),
                ));
            }
        }
    };
    let obj = val.as_object().ok_or_else(|| {
        (
            WebProtocolErrorCode::InvalidToolShape,
            format!("Nội dung {CALL_OPEN} phải là JSON object."),
        )
    })?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            (
                WebProtocolErrorCode::InvalidToolShape,
                format!("{CALL_OPEN} thiếu trường `name` hợp lệ."),
            )
        })?
        .trim()
        .to_string();

    let arguments = obj
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let id = obj.get("id").and_then(Value::as_str).map(ToOwned::to_owned);

    Ok(StrictWebToolCall {
        id,
        name,
        arguments,
    })
}

fn validate_patch_envelope_and_grammar(patch: &str) -> Result<(), (WebProtocolErrorCode, String)> {
    let lines: Vec<&str> = patch.trim().lines().collect();
    if lines.first().copied() != Some("*** Begin Patch")
        || lines.last().copied() != Some("*** End Patch")
    {
        return Err((
            WebProtocolErrorCode::InvalidPatchEnvelope,
            "Patch phải bắt đầu bằng `*** Begin Patch` và kết thúc bằng `*** End Patch`."
                .to_string(),
        ));
    }

    let mut mode: Option<&str> = None;
    for (idx, line) in lines
        .iter()
        .enumerate()
        .skip(1)
        .take(lines.len().saturating_sub(2))
    {
        if *line == "*** Begin Patch" || *line == "*** End Patch" {
            return Err((
                WebProtocolErrorCode::InvalidPatchEnvelope,
                "Patch không được lồng thêm cặp Begin/End Patch ở giữa.".to_string(),
            ));
        }
        if line.starts_with("*** Add File: ") {
            mode = Some("add");
            continue;
        }
        if line.starts_with("*** Update File: ") {
            mode = Some("update");
            continue;
        }
        if line.starts_with("*** Delete File: ") {
            mode = Some("delete");
            continue;
        }
        if line.starts_with("*** ") {
            return Err((
                WebProtocolErrorCode::InvalidPatchGrammar,
                format!("Directive patch không hợp lệ tại dòng {}: {line}", idx + 1),
            ));
        }
        match mode {
            Some("add") if !line.starts_with('+') => {
                return Err((
                    WebProtocolErrorCode::InvalidPatchGrammar,
                    format!(
                        "Dòng {} trong phần Add File phải bắt đầu bằng dấu `+`.",
                        idx + 1
                    ),
                ));
            }
            Some("update") if has_collapsed_diff_newlines(line) => {
                return Err((
                    WebProtocolErrorCode::InvalidPatchGrammar,
                    format!(
                        "Dòng {} bị gộp nhiều dòng diff thành 1 dòng (thường do cặp `$...$` trên Gemini Web).",
                        idx + 1
                    ),
                ));
            }
            Some("delete") if !line.trim().is_empty() => {
                return Err((
                    WebProtocolErrorCode::InvalidPatchGrammar,
                    format!("Delete File không được chứa nội dung tại dòng {}.", idx + 1),
                ));
            }
            _ => {}
        }
    }

    Ok(())
}

/// Phát hiện dấu hiệu gộp dòng diff do `$...$` / `${...}` trên Gemini Web (#196).
fn has_collapsed_diff_newlines(line: &str) -> bool {
    if line.starts_with("@@") || line.starts_with("*** ") || line.len() < 2 {
        return false;
    }
    static COLLAPSED_RE: OnceLock<Option<Regex>> = OnceLock::new();
    static STMT_END_RE: OnceLock<Option<Regex>> = OnceLock::new();

    let Some(body) = line.get(1..) else {
        return false;
    };
    if let Some(re) = COLLAPSED_RE
        .get_or_init(|| Regex::new(r"\s[+-]\s{2,}\S").ok())
        .as_ref()
    {
        if re.find_iter(body).count() >= 2 {
            return true;
        }
    }
    let dollar_count = body.bytes().filter(|&b| b == b'$').count();
    if line.len() >= 100 && dollar_count >= 2 {
        if let Some(re) = STMT_END_RE
            .get_or_init(|| Regex::new(r"[;)}\]]\s+[+-]\s{2,}\S").ok())
            .as_ref()
        {
            return re.is_match(body);
        }
    }
    false
}

fn parse_structured_json(
    raw_response: &str,
    unwrapped: &str,
    expected_schema: Option<&Value>,
    strict: bool,
) -> StrictWebResponseResult {
    let mut candidate = unwrapped.trim().to_string();
    // Nếu còn bọc `[[RESP]]...[[/RESP]]` thì bóc ra trước.
    if let Ok(envelopes) = extract_top_level_envelopes(&candidate) {
        if let Some(inner) = envelopes.into_iter().next() {
            candidate = inner.trim().to_string();
        }
    }
    if let Some(inner) = try_unwrap_outer_fence(&candidate) {
        candidate = inner.trim().to_string();
    }
    // Bỏ `\` cuối dòng và `&#x20;` do HTML scraper / Markdown hardbreak (#134).
    let cleaned = candidate
        .replace("&#x20;", " ")
        .lines()
        .map(|l| l.strip_suffix('\\').unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");

    match serde_json::from_str::<Value>(&cleaned) {
        Ok(val) => {
            if let Some(schema) = expected_schema {
                if let Err(reason) = validate_json_against_schema(&val, schema, strict, "$") {
                    return protocol_error(
                        raw_response,
                        WebProtocolErrorCode::InvalidJsonSchemaOutput,
                        format!("JSON chưa khớp schema: {reason}"),
                    );
                }
            }
            StrictWebResponseResult::FinalAnswer {
                content: serde_json::to_string(&val).unwrap_or(cleaned),
                raw_response: raw_response.to_string(),
                has_envelope: unescape_protocol_brackets(raw_response).contains(RESP_OPEN),
            }
        }
        Err(e) => protocol_error(
            raw_response,
            WebProtocolErrorCode::InvalidJsonSchemaOutput,
            format!("Output không phải JSON hợp lệ: {e}"),
        ),
    }
}

/// Kiểm tra giá trị JSON so với JSON Schema cơ bản (type, enum, object required/properties/additionalProperties, array items).
pub fn validate_json_against_schema(
    value: &Value,
    schema: &Value,
    strict: bool,
    path: &str,
) -> Result<(), String> {
    let Some(schema_obj) = schema.as_object() else {
        return Ok(());
    };

    if let Some(enum_vals) = schema_obj.get("enum").and_then(Value::as_array) {
        if !enum_vals.iter().any(|allowed| allowed == value) {
            return Err(format!("{path} không thuộc tập enum cho phép"));
        }
    }

    if let Some(type_val) = schema_obj.get("type") {
        let matches = match type_val {
            Value::String(t) => json_matches_type(value, t),
            Value::Array(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .any(|t| json_matches_type(value, t)),
            _ => true,
        };
        if !matches {
            return Err(format!("{path} sai kiểu dữ liệu (kỳ vọng {type_val})"));
        }
    }

    if let Some(obj) = value.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            for key_val in required {
                if let Some(key) = key_val.as_str() {
                    if !obj.contains_key(key) {
                        return Err(format!("{path}.{key} bị thiếu (required)"));
                    }
                }
            }
        }
        let props = schema_obj.get("properties").and_then(Value::as_object);
        if let Some(props_map) = props {
            for (k, v) in obj {
                if let Some(prop_schema) = props_map.get(k) {
                    validate_json_against_schema(v, prop_schema, strict, &format!("{path}.{k}"))?;
                } else {
                    let additional = schema_obj.get("additionalProperties");
                    let reject_extra = match additional {
                        Some(Value::Bool(false)) => true,
                        Some(Value::Bool(true)) => false,
                        Some(other) if other.is_object() => {
                            validate_json_against_schema(v, other, strict, &format!("{path}.{k}"))?;
                            false
                        }
                        _ => strict,
                    };
                    if reject_extra {
                        return Err(format!("{path}.{k} là trường không được phép theo schema"));
                    }
                }
            }
        }
    } else if let Some(arr) = value.as_array() {
        if let Some(item_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                validate_json_against_schema(item, item_schema, strict, &format!("{path}[{idx}]"))?;
            }
        }
    }

    Ok(())
}

fn json_matches_type(value: &Value, expected: &str) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_step_notes_keeps_only_current_step_content_without_label() {
        let body = r#"[[STEP]]
- Mục tiêu: Kiểm tra lại các điều kiện cần để build app iOS.
- Tiến độ: Đang kiểm tra trạng thái Xcode.
- Bước trước: Đã kiểm tra phần cứng.
- Bước này: Chạy lệnh kiểm tra Xcode và iOS runtime.
[[/STEP]]
[[CALL]]{"name":"exec_command","arguments":{"cmd":"xcode-select -p"}}[[/CALL]]"#;
        let (cleaned, note) = strip_step_notes(body);
        assert!(!cleaned.contains("[[STEP]]"));
        assert_eq!(
            note.as_deref(),
            Some("Chạy lệnh kiểm tra Xcode và iOS runtime.")
        );

        let bold_en = "[[STEP]]\n* **This step:** Inspect Cargo.toml\n[[/STEP]]";
        let (_, note_en) = strip_step_notes(bold_en);
        assert_eq!(note_en.as_deref(), Some("Inspect Cargo.toml"));

        let no_current = "[[STEP]]\n- Mục tiêu: Demo\n- Bước trước: Xong\n[[/STEP]]";
        let (_, note_none) = strip_step_notes(no_current);
        assert_eq!(note_none, None);

        let wrapped = format!("[[RESP]]\n{body}\n[[/RESP]]");
        match StrictResponseParser::parse(&wrapped) {
            StrictWebResponseResult::ToolCalls {
                commentary,
                step_note,
                ..
            } => {
                assert!(commentary.is_none());
                assert!(step_note
                    .as_deref()
                    .is_some_and(|s| s.contains("Chạy lệnh kiểm tra Xcode")));
            }
            other => panic!("Kỳ vọng ToolCalls, nhận được: {other:?}"),
        }
    }

    #[test]
    fn parses_step_note_checklist_advance_and_plain_focus() {
        let gfm = "- [x] Khảo sát mã nguồn\n- [ ] Sửa parser\n- [ ] Viết UI card";
        match parse_step_note_content(gfm) {
            Some(ParsedStepNote::Checklist { items }) => {
                assert_eq!(items.len(), 3);
                assert_eq!(items[0].status, StepChecklistStatus::Done);
                assert_eq!(items[1].status, StepChecklistStatus::InProgress);
                assert_eq!(items[2].status, StepChecklistStatus::Pending);
            }
            other => panic!("Kỳ vọng Checklist, nhận: {other:?}"),
        }

        let explicit = "- [x] Bước A\n- [~] Bước B\n- [!] Bước C";
        match parse_step_note_content(explicit) {
            Some(ParsedStepNote::Checklist { items }) => {
                assert_eq!(items[0].status, StepChecklistStatus::Done);
                assert_eq!(items[1].status, StepChecklistStatus::InProgress);
                assert_eq!(items[2].status, StepChecklistStatus::Failed);
            }
            other => panic!("Kỳ vọng Checklist explicit, nhận: {other:?}"),
        }

        assert_eq!(
            parse_step_note_content("step: 2"),
            Some(ParsedStepNote::AdvanceTo { step_index: 2 })
        );
        assert_eq!(
            parse_step_note_content("Bước: 3"),
            Some(ParsedStepNote::AdvanceTo { step_index: 3 })
        );
        assert_eq!(
            parse_step_note_content("Chụp màn hình macOS lưu vào thư mục inbox"),
            Some(ParsedStepNote::Focus {
                text: "Chụp màn hình macOS lưu vào thư mục inbox".to_string()
            })
        );
        assert_eq!(
            parse_step_note_content("- Mục tiêu: Demo\n- Bước trước: Xong"),
            None
        );
    }

    #[test]
    fn validates_structured_json_against_schema() {
        let schema = serde_json::json!({
            "type": "object",
            "required": ["status", "count"],
            "additionalProperties": false,
            "properties": {
                "status": { "type": "string", "enum": ["ok", "err"] },
                "count": { "type": "integer" },
                "tags": { "type": "array", "items": { "type": "string" } }
            }
        });

        let ok = StrictResponseParser::parse_with_schema(
            "```json\n{\"status\":\"ok\",\"count\":2,\"tags\":[\"a\"]}\n```",
            CollaborationMode::Default,
            true,
            Some(&schema),
            true,
        );
        assert!(matches!(ok, StrictWebResponseResult::FinalAnswer { .. }));

        let missing_req = StrictResponseParser::parse_with_schema(
            "```json\n{\"status\":\"ok\"}\n```",
            CollaborationMode::Default,
            true,
            Some(&schema),
            true,
        );
        assert!(matches!(
            missing_req,
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidJsonSchemaOutput,
                ..
            }
        ));

        let bad_enum = StrictResponseParser::parse_with_schema(
            "```json\n{\"status\":\"pending\",\"count\":1}\n```",
            CollaborationMode::Default,
            true,
            Some(&schema),
            true,
        );
        assert!(matches!(
            bad_enum,
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidJsonSchemaOutput,
                ..
            }
        ));

        let extra_field = StrictResponseParser::parse_with_schema(
            "```json\n{\"status\":\"ok\",\"count\":1,\"extra\":true}\n```",
            CollaborationMode::Default,
            true,
            Some(&schema),
            true,
        );
        assert!(matches!(
            extra_field,
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidJsonSchemaOutput,
                ..
            }
        ));
    }

    #[test]
    fn trello_sq_uv_onxz_gemini_markdown_fence_with_nested_blocks() {
        let single_outer = "```markdown\n[[RESP]]\nĐã hoàn tất thử nghiệm **Giai đoạn 1 — Hotfix Apache Tomcat `10.1.59`** trên repo `backend/gpp-uiux-shortenlink` (chưa commit/push)[cite: 1].\n\n### 3. Kết quả kiểm chứng `tomcat-embed-core`\n- **Sau khi sửa** (`:UIUX-ShortenLink:dependencies --configuration runtimeClasspath --no-daemon`):\n  ```text\n  |    |    +--- org.apache.tomcat.embed:tomcat-embed-core:10.1.42 -> 10.1.59\n  |    |         \\--- org.apache.tomcat.embed:tomcat-embed-core:10.1.59\n  ```\n [cite: 1]\n\n### 5. `git --no-pager diff`\n```diff\ndiff --git a/build.gradle b/build.gradle\n+    ext['tomcat.version'] = '10.1.59'\n```\n[cite: 1]\n\nBạn review xong muốn mình commit/push nhánh `fix/attt-tomcat-10.1.59` luôn?\n[[/RESP]]\n```";
        let res1 = StrictResponseParser::parse(single_outer);
        assert!(
            matches!(
                res1,
                StrictWebResponseResult::FinalAnswer {
                    ref content,
                    has_envelope: true,
                    ..
                } if !content.contains("[cite:")
            ),
            "single outer 3-tick fence failed or leaked [cite:]: {res1:?}"
        );

        let double_outer = format!("{single_outer}\n```");
        let res2 = StrictResponseParser::parse(&double_outer);
        assert!(
            matches!(
                res2,
                StrictWebResponseResult::FinalAnswer {
                    has_envelope: true,
                    ..
                }
            ),
            "double trailing 3-tick fence failed: {res2:?}"
        );

        let nested_outer = format!("```\n{single_outer}\n```");
        let res3 = StrictResponseParser::parse(&nested_outer);
        assert!(
            matches!(
                res3,
                StrictWebResponseResult::FinalAnswer {
                    has_envelope: true,
                    ..
                }
            ),
            "nested outer 3-tick fence failed: {res3:?}"
        );
    }

    #[test]
    fn parses_bare_resp_with_nested_diff_and_html_div() {
        let raw = "[[RESP]]\nKết quả kiểm tra:\n```diff\n-old()\n+new()\n```\n<div>Giữ nguyên HTML bên trong</div>\n[[/RESP]]";
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::FinalAnswer {
                content,
                has_envelope,
                ..
            } => {
                assert!(has_envelope);
                assert!(content.contains("```diff"));
                assert!(content.contains("<div>Giữ nguyên HTML bên trong</div>"));
            }
            other => panic!("Kỳ vọng FinalAnswer, nhận: {other:?}"),
        }
    }

    #[test]
    fn parses_htmd_escaped_resp_and_call_tags() {
        let raw = r#"\[\[RESP\]\]
\[\[CALL]]{"name":"read_file","arguments":{"path":"Cargo.toml"}}[[/CALL\]\]
\[\[/RESP\]\]"#;
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "read_file");
            }
            other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
        }
    }

    #[test]
    fn parses_call_with_inner_json_code_fence() {
        let raw = "[[RESP]]\n[[CALL]]\n```json\n{\"name\":\"mcp__agent_desktop__desktop_screenshot\",\"arguments\":{}}\n```\n[[/CALL]]\n[[/RESP]]";
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "mcp__agent_desktop__desktop_screenshot");
            }
            other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
        }
    }

    #[test]
    fn parses_patch_with_inner_patch_code_fence_preserving_indentation() {
        let raw = "[[RESP]]\n[[PATCH]]\n```patch\n*** Begin Patch\n*** Update File: a.rs\n@@ fn main @@\n     let x = 1;\n-    old_fn();\n+    new_fn();\n*** End Patch\n```\n[[/PATCH]]\n[[/RESP]]";
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "apply_patch");
                let patch = calls[0].arguments.as_str().expect("patch string");
                assert!(patch.contains("\n     let x = 1;\n"));
                assert!(!patch.contains("```"));
            }
            other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
        }
    }

    #[test]
    fn recovers_htmd_escaped_underscores_in_bare_call_json() {
        let raw = r#"[[RESP]] [[CALL]]{"name":"exec\_command","arguments":{"cmd":"head -n 1 Cargo.toml"}}[[/CALL]] [[/RESP]]"#;
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "exec_command");
                assert_eq!(calls[0].arguments["cmd"], "head -n 1 Cargo.toml");
            }
            other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
        }
    }

    #[test]
    fn extracts_sole_fenced_call_block_inside_resp_without_leaking() {
        let sole = "[[RESP]]\n\n```\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"head -n 1 Cargo.toml\"}}[[/CALL]]\n```\n\n[[/RESP]]";
        match StrictResponseParser::parse(sole) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "exec_command");
            }
            other => panic!("Kỳ vọng ToolCalls từ sole fenced call, nhận: {other:?}"),
        }

        let example = "[[RESP]]\nĐây là tài liệu ví dụ:\n```text\n[[CALL]]\n{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"ls\"}}\n[[/CALL]]\n```\n[[/RESP]]";
        assert!(matches!(
            StrictResponseParser::parse(example),
            StrictWebResponseResult::FinalAnswer { .. }
        ));
    }

    #[test]
    fn parses_htmd_escaped_checklist_inside_step_note() {
        let raw = r"- \[x\] Bước 1\n- \[ \] Bước 2".replace(r"\n", "\n");
        match parse_step_note_content(&raw) {
            Some(ParsedStepNote::Checklist { items }) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].status, StepChecklistStatus::Done);
                assert_eq!(items[1].status, StepChecklistStatus::InProgress);
                assert_eq!(items[0].title, "Bước 1");
                assert_eq!(items[1].title, "Bước 2");
            }
            other => panic!("Kỳ vọng Checklist từ step_note escaped, nhận: {other:?}"),
        }
    }

    #[test]
    fn strips_unclosed_step_note_before_call_and_patch_without_leaking_commentary() {
        let with_call = "[[RESP]]\n[[STEP]]\n- Mục tiêu: Tạo trang HTML demo\n- Tiến độ: Khảo sát thư mục\n- Bước trước: Không có\n- Bước này: Liệt kê tệp\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"ls -la\"}}[[/CALL]]\n[[/RESP]]";
        match StrictResponseParser::parse(with_call) {
            StrictWebResponseResult::ToolCalls {
                calls,
                commentary,
                step_note,
                ..
            } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "exec_command");
                assert!(commentary.is_none());
                assert!(step_note
                    .as_deref()
                    .is_some_and(|n| n.contains("Mục tiêu: Tạo trang HTML demo")));
            }
            other => panic!("Kỳ vọng ToolCalls không rò commentary, nhận: {other:?}"),
        }

        let with_patch = "[[RESP]]\n[[STEP]]\n- Mục tiêu: Tạo file mới\n- Bước này: Ghi demo-page.html\n[[PATCH]]\n*** Begin Patch\n*** Add File: demo-page.html\n+<!DOCTYPE html>\n*** End Patch\n[[/PATCH]]\n[[/RESP]]";
        match StrictResponseParser::parse(with_patch) {
            StrictWebResponseResult::ToolCalls {
                calls,
                commentary,
                step_note,
                ..
            } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "apply_patch");
                assert!(commentary.is_none());
                assert!(step_note
                    .as_deref()
                    .is_some_and(|n| n.contains("Ghi demo-page.html")));
            }
            other => panic!("Kỳ vọng ToolCalls apply_patch không rò commentary, nhận: {other:?}"),
        }

        let unclosed_final =
            "[[RESP]]\n[[STEP]]\nDòng này không có thẻ đóng hay tool call.\n[[/RESP]]";
        match StrictResponseParser::parse(unclosed_final) {
            StrictWebResponseResult::FinalAnswer { content, .. } => {
                assert!(content.contains("Dòng này không có thẻ đóng hay tool call."));
            }
            other => panic!("Kỳ vọng giữ nguyên FinalAnswer, nhận: {other:?}"),
        }
    }

    #[test]
    fn repairs_raw_newline_and_percent_and_regex_escapes_in_call_json() {
        let with_newline = "[[RESP]]\n[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"echo <h3>\n<button>Hi</button>\"}}[[/CALL]]\n[[/RESP]]";
        match StrictResponseParser::parse(with_newline) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].arguments["cmd"], "echo <h3>\n<button>Hi</button>");
            }
            other => panic!("Kỳ vọng sửa thành công newline trần trong JSON, nhận: {other:?}"),
        }

        let with_percent = r#"[[RESP]]
[[CALL]]{"name":"exec_command","arguments":{"cmd":"tabs[(i + 1) \% tabs.length]"}}[[/CALL]]
[[/RESP]]"#;
        match StrictResponseParser::parse(with_percent) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].arguments["cmd"], "tabs[(i + 1) % tabs.length]");
            }
            other => panic!("Kỳ vọng sửa thành công \\% trong JSON, nhận: {other:?}"),
        }

        let with_regex = r#"[[RESP]]
[[CALL]]{"name":"exec_command","arguments":{"cmd":"const re = /^\s+\d+\.js$/;"}}[[/CALL]]
[[/RESP]]"#;
        match StrictResponseParser::parse(with_regex) {
            StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].arguments["cmd"], r"const re = /^\s+\d+\.js$/;");
            }
            other => panic!("Kỳ vọng sửa thành công regex escape trong JSON, nhận: {other:?}"),
        }

        let structurally_broken = r#"[[RESP]]
[[CALL]]{"name":"exec_command","arguments":{"cmd":"ls"[[/CALL]]
[[/RESP]]"#;
        assert!(matches!(
            StrictResponseParser::parse(structurally_broken),
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidToolJson,
                ..
            }
        ));
    }

    #[test]
    fn rescues_patch_tag_with_path_attribute_and_unified_diff() {
        let sample = r#"[[RESP]]
[[STEP]]
- [x] Khảo sát mã nguồn
- [>] Sửa 2 tệp
- [ ] Chạy test
[[/STEP]]
[[PATCH path="crates/hub-browser-host/src/failover.rs"]]
@@ -264,3 +264,4 @@
 let a = 1;
-let b = 2;
+let b = 3;
+let c = 4;
[[/PATCH]]
[[PATCH path="crates/hub-api/src/admin_extra.rs"]]
@@ -10,2 +10,3 @@
 fn foo() {}
+fn bar() {}
[[/PATCH]]
[[/RESP]]"#;
        match StrictResponseParser::parse(sample) {
            StrictWebResponseResult::ToolCalls {
                calls, step_note, ..
            } => {
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[0].name, "apply_patch");
                let p0 = calls[0].arguments.as_str().expect("patch str 0");
                assert!(p0.starts_with("*** Begin Patch\n*** Update File: crates/hub-browser-host/src/failover.rs\n@@ -264,3 +264,4 @@"));
                assert!(p0.ends_with("\n*** End Patch"));

                assert_eq!(calls[1].name, "apply_patch");
                let p1 = calls[1].arguments.as_str().expect("patch str 1");
                assert!(p1.starts_with(
                    "*** Begin Patch\n*** Update File: crates/hub-api/src/admin_extra.rs\n"
                ));
                assert!(p1.ends_with("\n*** End Patch"));
                assert!(step_note.is_some());
            }
            other => panic!("Kỳ vọng cứu hộ thành 2 ToolCalls apply_patch, nhận: {other:?}"),
        }
    }

    #[test]
    fn fail_closed_blocks_malformed_control_markers_inside_resp() {
        let bad_patch = "[[RESP]]\n[[PATCH]]\n@@ -1,1 +1,1 @@\n-old\n+new\n[[/PATCH]]\n[[/RESP]]";
        assert!(matches!(
            StrictResponseParser::parse(bad_patch),
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidPatchEnvelope,
                ..
            }
        ));

        let bad_call_attr =
            "[[RESP]]\n[[CALL name=\"read_file\"]]{\"path\":\"a.rs\"}[[/CALL]]\n[[/RESP]]";
        assert!(matches!(
            StrictResponseParser::parse(bad_call_attr),
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::InvalidToolShape,
                ..
            }
        ));

        let doc_example = "[[RESP]]\nVí dụ cú pháp patch:\n```text\n[[PATCH]]\n*** Begin Patch\n*** End Patch\n[[/PATCH]]\n```\n[[/RESP]]";
        assert!(matches!(
            StrictResponseParser::parse(doc_example),
            StrictWebResponseResult::FinalAnswer { .. }
        ));
    }

    #[test]
    fn detects_multiple_resp_envelopes_separated_by_nested_fences_rp_5519c2db() {
        let payload = concat!(
            "`````````markdown\n",
            "[[RESP]]\n",
            "Đã xác định cấu trúc dự án.\n",
            "[[/RESP]]\n",
            "````````markdown\n",
            "[[RESP]]\n",
            "[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"git diff\"}}[[/CALL]]\n",
            "[[/RESP]]\n",
            "````````markdown\n",
            "[[RESP]]\n",
            "Sau khi nhận kết quả, mình sẽ review tiếp.\n",
            "[[/RESP]]\n",
            "`````````"
        );
        assert!(matches!(
            StrictResponseParser::parse(payload),
            StrictWebResponseResult::ProtocolError {
                code: WebProtocolErrorCode::MultipleResponseEnvelopes,
                ..
            }
        ));
    }

    #[test]
    fn unwraps_single_resp_in_long_outer_fence_and_ignores_example_inside_resp() {
        let long_fence_ok =
            "`````````markdown\n[[RESP]]\nXin chào từ GPT-6.3 Astra!\n[[/RESP]]\n`````````";
        match StrictResponseParser::parse(long_fence_ok) {
            StrictWebResponseResult::FinalAnswer {
                content,
                has_envelope,
                ..
            } => {
                assert!(has_envelope);
                assert_eq!(content.trim(), "Xin chào từ GPT-6.3 Astra!");
            }
            other => panic!("Kỳ vọng FinalAnswer cho fence 9 backticks, nhận: {other:?}"),
        }

        let example_inside = concat!(
            "````markdown\n",
            "[[RESP]]\n",
            "Ví dụ định dạng:\n",
            "```markdown\n",
            "[[RESP]]\n",
            "Nội dung minh họa\n",
            "[[/RESP]]\n",
            "```\n",
            "[[/RESP]]\n",
            "````"
        );
        assert!(matches!(
            StrictResponseParser::parse(example_inside),
            StrictWebResponseResult::FinalAnswer {
                has_envelope: true,
                ..
            }
        ));
    }

    #[test]
    fn strips_gemini_cite_markers_outside_codeblocks_and_inline_code() {
        let raw = concat!(
            "````markdown\n",
            "[[RESP]]\n",
            "Đã xong bước 1 [cite: 1]. Xem tiếp mục dưới[cite: 1, 2]:\n",
            "  [cite: 1]\n",
            "- Inline code giữ nguyên: `[cite: 1]` nhưng ngoài thì xóa [cite: 3-4].\n",
            "```text\n",
            "raw output [cite: 9]\n",
            "```\n",
            "[[/RESP]]\n",
            "````"
        );
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::FinalAnswer { content, .. } => {
                assert!(content.contains("Đã xong bước 1."));
                assert!(content.contains("Xem tiếp mục dưới:"));
                assert!(content.contains("`[cite: 1]`"));
                assert!(content.contains("nhưng ngoài thì xóa."));
                assert!(content.contains("raw output [cite: 9]"));
                assert!(!content.contains("[cite: 1]."));
                assert!(!content.contains("[cite: 1, 2]"));
                assert!(!content.contains("[cite: 3-4]"));
                assert!(!content.contains("  [cite: 1]"));
            }
            other => panic!("Kỳ vọng FinalAnswer, nhận: {other:?}"),
        }
    }

    #[test]
    fn strip_gemini_cite_markers_never_panics_on_multibyte_brackets() {
        let raw = concat!(
            "````markdown\n",
            "[[RESP]]\n",
            "Dòng kiểm tra [10 – 20] và [1 – 10] cùng [Chú ý: thử nghiệm] [cite: 1, 2].\n",
            "[[/RESP]]\n",
            "````"
        );
        match StrictResponseParser::parse(raw) {
            StrictWebResponseResult::FinalAnswer { content, .. } => {
                assert!(content.contains("[10 – 20]"));
                assert!(content.contains("[1 – 10]"));
                assert!(content.contains("[Chú ý: thử nghiệm]"));
                assert!(!content.contains("[cite: 1, 2]"));
            }
            other => panic!("Kỳ vọng FinalAnswer, nhận: {other:?}"),
        }
    }
}
