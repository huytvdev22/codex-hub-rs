//! Chuyển HTML sang Markdown sạch bằng `htmd`, khử `&#x20;` và `\` hardbreak cuối dòng (#134).

use htmd::convert;

fn is_valid_code_open_after(lower: &str, after_tag: usize) -> bool {
    lower
        .as_bytes()
        .get(after_tag)
        .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'))
}

fn count_exact_code_open_tags(lower: &str) -> usize {
    let mut count = 0usize;
    let mut idx = 0usize;
    while let Some(rel) = lower[idx..].find("<code") {
        let pos = idx + rel;
        let after = pos + 5;
        if is_valid_code_open_after(lower, after) {
            count += 1;
        }
        idx = after;
    }
    count
}

fn find_next_exact_code_open(lower: &str, start: usize) -> Option<usize> {
    let mut idx = start;
    while let Some(rel) = lower[idx..].find("<code") {
        let pos = idx + rel;
        let after = pos + 5;
        if is_valid_code_open_after(lower, after) {
            return Some(pos);
        }
        idx = after;
    }
    None
}

fn compute_safe_code_fence(code_text: &str) -> String {
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for b in code_text.bytes() {
        if b == b'`' {
            cur_run += 1;
            if cur_run > max_run {
                max_run = cur_run;
            }
        } else {
            cur_run = 0;
        }
    }
    let mut fence_len = 3usize.max(max_run + 1);
    if code_text.contains("```")
        || code_text.contains("[[RESP]]")
        || code_text.contains("[[/RESP]]")
    {
        fence_len = fence_len.max(4);
    }
    "`".repeat(fence_len)
}

/// Tiền xử lý các khối `<pre>...</pre>` có bọc header/div quanh `<code>` (mẫu ChatGPT Web `</> Markdown`)
/// để `htmd` không đánh rơi dấu xuống dòng `\n` hoặc biến codeblock thành 1 dòng inline code.
fn normalize_pre_code_blocks_for_htmd(html: &str) -> String {
    if !html.contains("<pre") && !html.contains("<PRE") {
        return html.to_string();
    }
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while let Some(rel_start) = lower[cursor..].find("<pre") {
        let pre_start = cursor + rel_start;
        let after_tag = pre_start + 4;
        let is_valid_pre = lower
            .as_bytes()
            .get(after_tag)
            .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'));
        if !is_valid_pre {
            out.push_str(&html[cursor..after_tag]);
            cursor = after_tag;
            continue;
        }
        let Some(rel_open_end) = lower[after_tag..].find('>') else {
            break;
        };
        let content_start = after_tag + rel_open_end + 1;
        let Some((pre_inner_end, pre_end)) = find_matching_pre_close(&lower, content_start) else {
            break;
        };
        let pre_inner = &html[content_start..pre_inner_end];
        let pre_inner_lower = &lower[content_start..pre_inner_end];

        out.push_str(&html[cursor..pre_start]);
        cursor = pre_end;

        // Chỉ đếm đúng thẻ `<code>` (loại trừ `<code-block>`, `<code-block-header>`...).
        if count_exact_code_open_tags(pre_inner_lower) != 1 {
            out.push_str(&html[pre_start..pre_end]);
            continue;
        }
        let Some(code_rel) = find_next_exact_code_open(pre_inner_lower, 0) else {
            out.push_str(&html[pre_start..pre_end]);
            continue;
        };
        let code_after = code_rel + 5;
        let Some(code_gt_rel) = pre_inner_lower[code_after..].find('>') else {
            out.push_str(&html[pre_start..pre_end]);
            continue;
        };
        let code_open_tag = &pre_inner[code_rel..code_after + code_gt_rel + 1];
        let code_body_start = code_after + code_gt_rel + 1;
        let Some(code_close_rel) = pre_inner_lower[code_body_start..].rfind("</code>") else {
            out.push_str(&html[pre_start..pre_end]);
            continue;
        };
        let code_raw_html = &pre_inner[code_body_start..code_body_start + code_close_rel];
        let code_text = strip_html_tags_and_decode_entities(code_raw_html);
        let lang = extract_code_lang_from_open_tag(code_open_tag).unwrap_or_else(|| {
            if code_text.contains("[[RESP]]") || code_text.contains("[[/RESP]]") {
                "markdown".to_string()
            } else {
                String::new()
            }
        });
        let fence = compute_safe_code_fence(&code_text);
        // Đặt marker tạm để giữ nguyên 100% newline và tránh `htmd` escape dấu backtick.
        out.push_str("<p>");
        out.push_str(&fence);
        out.push_str(&lang);
        out.push('\n');
        out.push_str(&escape_html_for_htmd_literal(&code_text));
        if !code_text.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fence);
        out.push_str("</p>");
    }

    out.push_str(&html[cursor..]);
    out
}

/// Chuẩn hóa các khối `<code>...</code>` nhiều dòng không nằm trong `<pre>` (ví dụ khung
/// `div.contain-inline-size > ... > code.whitespace-pre!.language-markdown` của ChatGPT Web).
fn normalize_multiline_code_blocks_for_htmd(html: &str) -> String {
    if !html.contains("<code") && !html.contains("<CODE") {
        return html.to_string();
    }
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while let Some(code_start) = find_next_exact_code_open(&lower, cursor) {
        let code_after = code_start + 5;
        let Some(gt_rel) = lower[code_after..].find('>') else {
            break;
        };
        let open_end = code_after + gt_rel + 1;
        let Some(close_rel) = lower[open_end..].find("</code>") else {
            break;
        };
        let code_end = open_end + close_rel + 7;
        let open_tag = &html[code_start..open_end];
        let open_tag_lower = &lower[code_start..open_end];
        let code_raw_html = &html[open_end..open_end + close_rel];
        let code_text = strip_html_tags_and_decode_entities(code_raw_html);
        let has_code_hint =
            open_tag_lower.contains("language-") || open_tag_lower.contains("whitespace-pre");
        let has_resp = code_text.contains("[[RESP]]") || code_text.contains("[[/RESP]]");
        let should_promote = code_text.contains('\n') || (has_code_hint && has_resp);

        out.push_str(&html[cursor..code_start]);
        cursor = code_end;

        if !should_promote {
            out.push_str(&html[code_start..code_end]);
            continue;
        }
        let lang = extract_code_lang_from_open_tag(open_tag).unwrap_or_else(|| {
            if has_resp {
                "markdown".to_string()
            } else {
                String::new()
            }
        });
        let fence = compute_safe_code_fence(&code_text);
        out.push_str("<p>");
        out.push_str(&fence);
        out.push_str(&lang);
        out.push('\n');
        out.push_str(&escape_html_for_htmd_literal(&code_text));
        if !code_text.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fence);
        out.push_str("</p>");
    }

    out.push_str(&html[cursor..]);
    out
}

fn find_matching_pre_close(lower: &str, start: usize) -> Option<(usize, usize)> {
    let mut depth = 1usize;
    let mut idx = start;
    while idx < lower.len() {
        let next_open = lower[idx..].find("<pre").and_then(|rel| {
            let pos = idx + rel;
            let after = pos + 4;
            lower
                .as_bytes()
                .get(after)
                .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r'))
                .then_some(pos)
        });
        let next_close = lower[idx..].find("</pre>").map(|rel| idx + rel);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                idx = o + 4;
            }
            (_, Some(c)) => {
                depth -= 1;
                if depth == 0 {
                    return Some((c, c + 6));
                }
                idx = c + 6;
            }
            (Some(o), None) => {
                // Nếu thiếu thẻ đóng thì dừng an toàn.
                idx = o + 4;
                if idx >= lower.len() {
                    return None;
                }
            }
            (None, None) => return None,
        }
    }
    None
}

fn extract_code_lang_from_open_tag(open_tag: &str) -> Option<String> {
    let lower = open_tag.to_ascii_lowercase();
    let idx = lower.find("language-")?;
    let rest = &lower[idx + "language-".len()..];
    let lang: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
        .collect();
    (!lang.is_empty()).then_some(lang)
}

fn strip_html_tags_and_decode_entities(raw: &str) -> String {
    let with_breaks = raw
        .replace("<br />", "\n")
        .replace("<br/>", "\n")
        .replace("<br>", "\n")
        .replace("<BR>", "\n");
    let mut no_tags = String::with_capacity(with_breaks.len());
    let mut in_tag = false;
    for ch in with_breaks.chars() {
        if ch == '<' {
            in_tag = true;
            continue;
        }
        if ch == '>' && in_tag {
            in_tag = false;
            continue;
        }
        if !in_tag {
            no_tags.push(ch);
        }
    }
    no_tags
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x20;", " ")
        .replace("&amp;", "&")
}

fn escape_html_for_htmd_literal(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Bọc trực tiếp các khối codeblock `<pre>...</pre>` bằng placeholder để `htmd` không escape ký tự đặc biệt.
fn convert_html_preserving_pre_blocks(html: &str) -> String {
    let pre_normalized = normalize_pre_code_blocks_for_htmd(html);
    let normalized = normalize_multiline_code_blocks_for_htmd(&pre_normalized);
    let mut placeholders: Vec<(String, String)> = Vec::new();
    let mut out = String::with_capacity(normalized.len());
    let mut cursor = 0usize;

    while let Some(rel) = normalized[cursor..].find("<p>```") {
        let start = cursor + rel;
        let open_end = start + 3;
        let ticks = normalized[open_end..]
            .bytes()
            .take_while(|&b| b == b'`')
            .count();
        if ticks < 3 {
            out.push_str(&normalized[cursor..open_end]);
            cursor = open_end;
            continue;
        }
        let fence_close = format!("{}</p>", "`".repeat(ticks));
        let close_nl = format!("\n{fence_close}");
        let (close_rel, has_leading_nl) = if let Some(pos) = normalized[open_end..].find(&close_nl)
        {
            (pos, true)
        } else if let Some(pos) = normalized[open_end..].find(&fence_close) {
            (pos, false)
        } else {
            break;
        };
        let end = open_end
            + close_rel
            + if has_leading_nl {
                close_nl.len()
            } else {
                fence_close.len()
            };
        let raw_end = open_end + close_rel + if has_leading_nl { 1 } else { 0 } + ticks;
        let raw_block_escaped = &normalized[open_end..raw_end];
        let raw_block = strip_html_tags_and_decode_entities(raw_block_escaped);
        let token = format!("CODEXHUBPREBLOCKTOKEN{}END", placeholders.len());
        placeholders.push((token.clone(), raw_block));
        out.push_str(&normalized[cursor..start]);
        out.push_str(&format!("<p>{token}</p>"));
        cursor = end;
    }
    out.push_str(&normalized[cursor..]);

    let mut md = convert(&out).unwrap_or_else(|_| html.to_string());
    for (token, block) in placeholders {
        md = md.replace(&token, &block);
    }
    md
}

/// Chuyển đổi chuỗi HTML lấy từ DOM web provider sang Markdown sạch.
pub fn html_to_clean_markdown(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let raw_md = convert_html_preserving_pre_blocks(html);
    let cleaned = raw_md
        .replace("&#x20;", " ")
        .lines()
        .map(|line| line.strip_suffix('\\').unwrap_or(line).trim_end())
        .collect::<Vec<_>>()
        .join("\n");

    // Gom tối đa 2 dòng trống liên tiếp
    let mut out = Vec::new();
    let mut empty_streak = 0usize;
    for line in cleaned.lines() {
        if line.is_empty() {
            empty_streak += 1;
            if empty_streak <= 1 {
                out.push("");
            }
        } else {
            empty_streak = 0;
            out.push(line);
        }
    }
    hub_core::unescape_protocol_brackets(out.join("\n").trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_html_to_clean_markdown() {
        let md = html_to_clean_markdown("<h2>Tiêu đề</h2><p>Xin chào <strong>Rust</strong></p>");
        assert!(md.contains("Tiêu đề"));
        assert!(md.contains("**Rust**"));
    }

    #[test]
    fn preserves_srt_line_breaks_from_br_tags() {
        let md = html_to_clean_markdown("<p>1<br>00:00:06,433 --&gt; 00:00:10,057<br>Hello</p>");
        assert_eq!(md, "1\n00:00:06,433 --> 00:00:10,057\nHello");
    }

    #[test]
    fn unescapes_protocol_brackets_from_htmd_output() {
        let md = html_to_clean_markdown("<p>[[RESP]]</p><p>Nội dung</p><p>[[/RESP]]</p>");
        assert_eq!(md, "[[RESP]]\n\nNội dung\n\n[[/RESP]]");
    }

    #[test]
    fn preserves_chatgpt_wrapped_markdown_codeblock_newlines_and_nested_fence() {
        let html = r#"<pre><div class="contain-inline-size"><div>Markdown</div><div><button>Copy</button></div><div><code class="whitespace-pre! language-markdown">[[RESP]]
Bạn vừa gửi (`mcp_1_0`).
```json
{"a": 1}
```
[[CALL]]{"name":"exec_command","arguments":{"cmd":"pwd"}}[[/CALL]]
[[/RESP]]</code></div></div></pre>"#;
        let md = html_to_clean_markdown(html);
        assert!(md.starts_with("````markdown\n[[RESP]]\n"), "md={md}");
        assert!(
            md.contains(
                "[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"pwd\"}}[[/CALL]]"
            ),
            "md={md}"
        );
        assert!(md.ends_with("[[/RESP]]\n````"), "md={md}");
        let parsed = crate::StrictResponseParser::parse(&md);
        match parsed {
            crate::StrictWebResponseResult::ToolCalls { calls, .. } => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "exec_command");
            }
            other => panic!("Expected ToolCalls, got: {other:?}"),
        }
    }

    #[test]
    fn preserves_newlines_even_when_chatgpt_codemirror_creates_nested_pre_tags() {
        let html = "<pre><div>Markdown</div><pre><code class=\"language-markdown\">[[RESP]]\n- [ ] 1. A\n- [ ] 2. B\n[[/RESP]]</code></pre></pre>";
        let md = html_to_clean_markdown(html);
        assert!(md.starts_with("````markdown\n[[RESP]]\n"), "md={md}");
        assert!(md.contains("\n- [ ] 1. A\n- [ ] 2. B\n"), "md={md}");
        assert!(md.ends_with("[[/RESP]]\n````"), "md={md}");
    }

    #[test]
    fn preserves_newlines_for_non_pre_multiline_code_and_ignores_code_header_tags() {
        let div_wrapped = concat!(
            "<div class=\"contain-inline-size\"><div>Markdown</div>",
            "<code class=\"whitespace-pre! language-markdown\">",
            "[[RESP]]\n- `AGENTS.md`: A\n```js\nconsole.log(1);\n```\n[[/RESP]]",
            "</code></div>"
        );
        let md = html_to_clean_markdown(div_wrapped);
        assert!(md.contains("````markdown\n[[RESP]]\n"), "md={md}");
        assert!(md.contains("\n- `AGENTS.md`: A\n"), "md={md}");
        assert!(md.contains("\n```js\nconsole.log(1);\n```\n"), "md={md}");
        assert!(md.ends_with("[[/RESP]]\n````"), "md={md}");

        let header_tag = "<pre><code-block-header>Markdown</code-block-header><code class=\"language-markdown\">[[RESP]]\nDòng 1\nDòng 2\n[[/RESP]]</code></pre>";
        let md2 = html_to_clean_markdown(header_tag);
        assert!(md2.starts_with("````markdown\n[[RESP]]\n"), "md2={md2}");
        assert!(md2.contains("\nDòng 1\nDòng 2\n"), "md2={md2}");
        assert!(md2.ends_with("[[/RESP]]\n````"), "md2={md2}");
    }
}
