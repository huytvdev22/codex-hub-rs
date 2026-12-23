//! Bộ phân tích phản hồi `<webResponse>` nghiêm ngặt (`O(n)`, không dùng backreference regex).
//!
//! Xử lý đầy đủ các tình huống thực chiến trên Gemini Web và các web AI khác:
//! - Bọc ```` ````markdown ````, ```` ```webResponse ```` (#167), ```` ```xml ```` (#145), inline backtick (#148).
//! - Lồng codeblock 3-backtick con chứa ví dụ `</webResponse>` hoặc `<tool_call>` (#132, #228).
//! - Đuôi nhiễu ngắn dính sau fence đóng trên Gemini (`</webResponse>\n```` Grok`) (#190).
//! - Câu từ chối mẫu (`CannedRefusal`, #191).
//! - Lời dẫn `commentary` trước tool call (#131/#136), chặn văn bản báo cáo sau tool call (#140).
//! - Hậu kiểm grammar `apply_patch` và phát hiện dòng gộp do `$...$` (#196).
//! - Bóc fence JSON và kiểm tra hợp lệ ở chế độ `StructuredJsonOutput` (#134).

use crate::canned_refusal::is_web_canned_refusal;
use hub_core::{CollaborationMode, WebProtocolErrorCode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

const ROOT_OPEN: &str = "<webResponse>";
const ROOT_CLOSE: &str = "</webResponse>";
const TOOL_OPEN: &str = "<tool_call>";
const TOOL_CLOSE: &str = "</tool_call>";
const PATCH_CLOSE: &str = "</custom_tool_call>";

/// Trạng thái từng mục trong checklist tiến độ `<step_note>`.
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
}

/// Kết quả phân tích nội dung bên trong thẻ `<step_note>...</step_note>`.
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

/// Một lời gọi công cụ hợp lệ đã bóc ra từ `<webResponse>`.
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

/// Bộ phân tích phản hồi `<webResponse>`.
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

        // 2. Bóc transport fence ngoài cùng (hỗ trợ ````markdown, ```webResponse, ```xml, inline, trailing noise).
        let has_transport_fence = has_complete_transport_fence(trimmed);
        let unwrapped = unwrap_transport_fence(trimmed);

        // 3. Chế độ Structured JSON Output (#134).
        if structured_json_output {
            return parse_structured_json(raw_response, &unwrapped, expected_schema, strict);
        }

        // 4. Tìm các khối `<webResponse>...</webResponse>` ở ngoài cùng (bỏ qua codeblock con & apply_patch).
        let envelopes = match extract_top_level_envelopes(&unwrapped) {
            Ok(list) => list,
            Err((code, msg)) => {
                // Cứu hộ an toàn cho trường hợp final answer chứa nested codeblock bị nuốt `</webResponse>`.
                if code == WebProtocolErrorCode::MissingResponseEnvelope {
                    let markers = detect_reserved_control_markers(&unwrapped);
                    if markers.len() == 1 && markers[0] == "<webResponse>" {
                        if let Some(salvaged) =
                            salvage_swallowed_closing_envelope_for_final_answer(trimmed, &unwrapped)
                        {
                            let mut final_content = salvaged;
                            if collaboration_mode == CollaborationMode::Default {
                                final_content = strip_standalone_proposed_plan_tags(&final_content);
                            }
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
                    "Phát hiện {} khối <webResponse> độc lập; chỉ được phép đúng 1 khối.",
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
            // - Final answer được phép bỏ `<webResponse>`, nhưng BẮT BUỘC phải có 4-backtick transport fence.
            let markers = detect_reserved_control_markers(&unwrapped);
            if !markers.is_empty() {
                if markers.len() == 1 && markers[0] == "<webResponse>" {
                    if let Some(salvaged) =
                        salvage_swallowed_closing_envelope_for_final_answer(trimmed, &unwrapped)
                    {
                        let mut final_content = salvaged;
                        if collaboration_mode == CollaborationMode::Default {
                            final_content = strip_standalone_proposed_plan_tags(&final_content);
                        }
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
                        "Phản hồi chứa reserved control marker ({}) nhưng thiếu cặp <webResponse>...</webResponse> hoàn chỉnh.",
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
                    "Final answer không được bọc trọn trong đúng một khối ````markdown ... ````. Hãy bọc toàn bộ phản hồi trong transport wrapper 4-backtick.",
                );
            }
            return StrictWebResponseResult::FinalAnswer {
                content: unwrapped,
                raw_response: raw_response.to_string(),
                has_envelope: false,
            };
        };

        if body.is_empty() {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::EmptyResponse,
                "Khối <webResponse> rỗng.",
            );
        }

        // 5. Loại bỏ `<step_note>...</step_note>` khỏi nội dung trả lời nhưng giữ nguyên raw note cho luồng Assistant.
        let (body_without_notes, raw_step_note) = strip_step_notes_raw(&body);

        // 6. Chặn thẻ `<thought>` / `<thinking>` nằm ngoài codeblock.
        let body_outside_code = strip_markdown_code_blocks(&body_without_notes);
        if contains_thought_tag(&body_outside_code) {
            return protocol_error(
                raw_response,
                WebProtocolErrorCode::ForbiddenThoughtBlock,
                "Không được xuất thẻ <thought>/<thinking> bên trong <webResponse>.",
            );
        }

        // 7. Quét tool calls thực thi (bỏ qua mọi thẻ chỉ là ví dụ nằm trong codeblock Markdown #132).
        let extraction = match extract_tool_calls_outside_code(&body_without_notes) {
            Ok(res) => res,
            Err((code, msg)) => return protocol_error(raw_response, code, msg),
        };

        if !extraction.calls.is_empty() {
            // Cho phép preamble ngắn trước tool call đầu tiên đưa vào `commentary`,
            // nhưng chặn văn bản báo cáo sau tool call cuối cùng (#131/#136/#140).
            if !extraction.trailing_prose.trim().is_empty() {
                return protocol_error(
                    raw_response,
                    WebProtocolErrorCode::MixedToolAndTextContent,
                    "Không được viết nội dung báo cáo sau khối <tool_call> trong cùng lượt gọi lệnh.",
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

        // 8. Final Answer: xử lý thẻ `<proposed_plan>` lẻ khi không ở Plan Mode.
        let mut final_content = body_without_notes.trim().to_string();
        if collaboration_mode == CollaborationMode::Default {
            final_content = strip_standalone_proposed_plan_tags(&final_content);
        }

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
        ("<tool_call", "<tool_call>"),
        ("</tool_call>", "</tool_call>"),
        ("<custom_tool_call", "<custom_tool_call>"),
        ("</custom_tool_call>", "</custom_tool_call>"),
        ("<thought", "<thought>"),
        ("</thought>", "</thought>"),
        ("<thinking", "<thinking>"),
        ("</thinking>", "</thinking>"),
        ("*** begin patch", "*** Begin Patch"),
        ("*** end patch", "*** End Patch"),
        ("*** add file:", "*** Add File:"),
        ("*** update file:", "*** Update File:"),
        ("*** delete file:", "*** Delete File:"),
        ("<webresponse>", "<webResponse>"),
        ("</webresponse>", "</webResponse>"),
    ];
    let mut found = Vec::new();
    for (needle, label) in checks {
        if lower.contains(needle) {
            found.push(*label);
        }
    }
    found
}

/// Cứu hộ an toàn cho final answer mở fence 3-4 backticks + `<webResponse>` có chứa nested codeblock
/// khiến Gemini Web đóng sớm fence ngoài và nuốt thẻ `</webResponse>`.
fn salvage_swallowed_closing_envelope_for_final_answer(
    raw_response: &str,
    framed: &str,
) -> Option<String> {
    let raw_trimmed = raw_response.trim();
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
    if !rest_raw.starts_with(ROOT_OPEN) {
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

    if !framed.starts_with(ROOT_OPEN) || framed.contains(ROOT_CLOSE) {
        return None;
    }
    let body = framed[ROOT_OPEN.len()..].trim();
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
    let mut trimmed = raw.trim().to_string();

    // 1. Dạng inline 1 dòng: `<webResponse>...</webResponse>` (#148)
    if let Some(inner) = strip_matching_inline_backticks(&trimmed) {
        if inner.contains(ROOT_OPEN) && inner.contains(ROOT_CLOSE) {
            return inner.trim().to_string();
        }
    }

    // 2. Bóc outer code fence (3 hoặc 4 backticks) nếu khớp đầu và cuối (tính cả trailing noise Gemini #190).
    if let Some(unwrapped) = try_unwrap_outer_fence(&trimmed) {
        trimmed = unwrapped;
    }

    // 3. Làm sạch trailing backtick/noise còn sót lại ngay sau `</webResponse>` (#190).
    if let Some(clean_tail) = strip_trailing_fence_noise_after_root_close(&trimmed) {
        trimmed = clean_tail;
    }

    // 4. Làm sạch câu dẫn/fence mở dính trước `<webResponse>` (#145, #160).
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
    if !(3..=4).contains(&fence_len) {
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
        let is_web_response_lang = lang_lower == "webresponse";
        let has_nested_close = has_unbalanced_three_tick_close(inner_lines);
        if has_nested_close && !is_web_response_lang {
            return None;
        }
        if is_web_response_lang
            && !inner_trimmed.starts_with(ROOT_OPEN)
            && !inner_trimmed.contains(ROOT_OPEN)
            && !inner_trimmed.contains(ROOT_CLOSE)
        {
            return Some(format!("{ROOT_OPEN}\n{inner_trimmed}\n{ROOT_CLOSE}"));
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
    let close_pos = s.rfind(ROOT_CLOSE)?;
    let end = close_pos + ROOT_CLOSE.len();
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
    let open_pos = s.find(ROOT_OPEN)?;
    if open_pos == 0 {
        return None;
    }
    let prefix = s[..open_pos].trim();
    if prefix.is_empty() {
        return Some(s[open_pos..].to_string());
    }
    // Bỏ fence mở ```` ```xml ```` hoặc inline backtick dính liền trước `<webResponse>` (#145, #148, #160).
    let last_line = prefix.lines().last().unwrap_or(prefix).trim();
    if last_line.starts_with('`') {
        let ticks = last_line.bytes().take_while(|&b| b == b'`').count();
        if (1..=4).contains(&ticks) {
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

/// Quét cặp `<webResponse>...</webResponse>` ở ngoài cùng, bỏ qua thẻ nằm trong codeblock con hoặc `apply_patch` (#228).
fn extract_top_level_envelopes(s: &str) -> Result<Vec<String>, (WebProtocolErrorCode, String)> {
    let mut envelopes = Vec::new();
    let lines = s.lines();
    let mut active_fence: Option<(char, usize)> = None;
    let mut in_patch = false;
    let mut in_root = false;
    let mut current_root: Vec<String> = Vec::new();

    for line in lines {
        let trimmed = line.trim();

        // Đang trong `<webResponse>`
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
                if trimmed == ROOT_CLOSE {
                    envelopes.push(current_root.join("\n"));
                    current_root.clear();
                    in_root = false;
                    continue;
                }
                // Hỗ trợ trường hợp `<webResponse>...nội dung...</webResponse>` trên cùng 1 dòng.
                if let Some(before_close) = line.strip_suffix(ROOT_CLOSE) {
                    if !before_close.contains(ROOT_OPEN) {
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

        // Ngoài `<webResponse>`: bỏ qua codeblock Markdown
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

        // Kiểm tra `<webResponse>...</webResponse>` gọn trên cùng 1 dòng
        if let Some(after_open) = trimmed.strip_prefix(ROOT_OPEN) {
            if let Some(inner) = after_open.strip_suffix(ROOT_CLOSE) {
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
            "Tìm thấy thẻ mở <webResponse> nhưng thiếu thẻ đóng </webResponse>.".to_string(),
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

fn patch_open_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)^<custom_tool_call\s+name=(?:"apply_patch"|'apply_patch')\s*>"#).ok()
    })
    .as_ref()
}

fn is_apply_patch_open(trimmed_line: &str) -> bool {
    patch_open_regex().is_some_and(|re| re.is_match(trimmed_line))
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

/// Phân tích nội dung thô của `<step_note>` thành Checklist GFM, chỉ lệnh `step: N`, hoặc dòng Focus.
pub fn parse_step_note_content(raw: &str) -> Option<ParsedStepNote> {
    let trimmed = raw.trim();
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

fn strip_step_notes_raw(body: &str) -> (String, Option<String>) {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = RE
        .get_or_init(|| Regex::new(r"(?is)<step_note>(.*?)</step_note>").ok())
        .as_ref()
    else {
        return (body.to_string(), None);
    };

    let mut raw_notes = Vec::new();
    for cap in re.captures_iter(body) {
        if let Some(m) = cap.get(1) {
            let trimmed = m.as_str().trim();
            if !trimmed.is_empty() {
                raw_notes.push(trimmed.to_string());
            }
        }
    }
    let cleaned = re.replace_all(body, "").into_owned();
    let joined = (!raw_notes.is_empty()).then(|| raw_notes.join("\n"));
    (cleaned, joined)
}

fn strip_step_notes(body: &str) -> (String, Option<String>) {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = RE
        .get_or_init(|| Regex::new(r"(?is)<step_note>(.*?)</step_note>").ok())
        .as_ref()
    else {
        return (body.to_string(), None);
    };

    let mut notes = Vec::new();
    for cap in re.captures_iter(body) {
        if let Some(m) = cap.get(1) {
            if let Some(step) = extract_current_step_line(m.as_str()) {
                notes.push(step);
            }
        }
    }
    let cleaned = re.replace_all(body, "").into_owned();
    let joined = (!notes.is_empty()).then(|| notes.join("\n"));
    (cleaned, joined)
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

        // 1. Khối `<tool_call>...</tool_call>`
        if let Some(first_rest) = trimmed.strip_prefix(TOOL_OPEN) {
            let mut buf = String::new();
            let mut closed = false;
            if let Some(pos) = first_rest.find(TOOL_CLOSE) {
                buf.push_str(&first_rest[..pos]);
                closed = true;
            } else {
                buf.push_str(first_rest);
                i += 1;
                while i < lines.len() {
                    let cur = lines[i];
                    if let Some(pos) = cur.find(TOOL_CLOSE) {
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
                    "Tìm thấy <tool_call> nhưng thiếu thẻ đóng </tool_call>.".to_string(),
                ));
            }
            calls.push(parse_tool_call_json(buf.trim())?);
            i += 1;
            continue;
        }

        // 2. Khối `<custom_tool_call name="apply_patch">...</custom_tool_call>`
        if is_apply_patch_open(trimmed) {
            let open_end = trimmed.find('>').map(|p| p + 1).unwrap_or(trimmed.len());
            let first_rest = &trimmed[open_end..];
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
                    "Tìm thấy <custom_tool_call name=\"apply_patch\"> nhưng thiếu thẻ đóng </custom_tool_call>.".to_string(),
                ));
            }
            let patch = buf.trim();
            validate_patch_envelope_and_grammar(patch)?;
            calls.push(StrictWebToolCall {
                id: None,
                name: "apply_patch".to_string(),
                arguments: Value::String(patch.to_string()),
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
    let val: Value = serde_json::from_str(raw_json).map_err(|e| {
        (
            WebProtocolErrorCode::InvalidToolJson,
            format!("JSON trong <tool_call> không hợp lệ: {e}"),
        )
    })?;
    let obj = val.as_object().ok_or_else(|| {
        (
            WebProtocolErrorCode::InvalidToolShape,
            "Nội dung <tool_call> phải là JSON object.".to_string(),
        )
    })?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            (
                WebProtocolErrorCode::InvalidToolShape,
                "<tool_call> thiếu trường `name` hợp lệ.".to_string(),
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

    let body = &line[1..];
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
    // Nếu còn bọc `<webResponse>...</webResponse>` thì bóc ra trước.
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
                has_envelope: raw_response.contains(ROOT_OPEN),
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
        let body = r#"<step_note>
- Mục tiêu: Kiểm tra lại các điều kiện cần để build app iOS.
- Tiến độ: Đang kiểm tra trạng thái Xcode.
- Bước trước: Đã kiểm tra phần cứng.
- Bước này: Chạy lệnh kiểm tra Xcode và iOS runtime.
</step_note>
<tool_call>{"name":"exec_command","arguments":{"cmd":"xcode-select -p"}}</tool_call>"#;
        let (cleaned, note) = strip_step_notes(body);
        assert!(!cleaned.contains("<step_note>"));
        assert_eq!(
            note.as_deref(),
            Some("Chạy lệnh kiểm tra Xcode và iOS runtime.")
        );

        let bold_en = "<step_note>\n* **This step:** Inspect Cargo.toml\n</step_note>";
        let (_, note_en) = strip_step_notes(bold_en);
        assert_eq!(note_en.as_deref(), Some("Inspect Cargo.toml"));

        let no_current = "<step_note>\n- Mục tiêu: Demo\n- Bước trước: Xong\n</step_note>";
        let (_, note_none) = strip_step_notes(no_current);
        assert_eq!(note_none, None);

        let wrapped = format!("<webResponse>\n{body}\n</webResponse>");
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
        let single_outer = "```markdown\n<webResponse>\nĐã hoàn tất thử nghiệm **Giai đoạn 1 — Hotfix Apache Tomcat `10.1.59`** trên repo `backend/gpp-uiux-shortenlink` (chưa commit/push)[cite: 1].\n\n### 3. Kết quả kiểm chứng `tomcat-embed-core`\n- **Sau khi sửa** (`:UIUX-ShortenLink:dependencies --configuration runtimeClasspath --no-daemon`):\n  ```text\n  |    |    +--- org.apache.tomcat.embed:tomcat-embed-core:10.1.42 -> 10.1.59\n  |    |         \\--- org.apache.tomcat.embed:tomcat-embed-core:10.1.59\n  ```\n [cite: 1]\n\n### 5. `git --no-pager diff`\n```diff\ndiff --git a/build.gradle b/build.gradle\n+    ext['tomcat.version'] = '10.1.59'\n```\n[cite: 1]\n\nBạn review xong muốn mình commit/push nhánh `fix/attt-tomcat-10.1.59` luôn?\n</webResponse>\n```";
        let res1 = StrictResponseParser::parse(single_outer);
        assert!(
            matches!(
                res1,
                StrictWebResponseResult::FinalAnswer {
                    has_envelope: true,
                    ..
                }
            ),
            "single outer 3-tick fence failed: {res1:?}"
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
}
