//! Chuyển HTML sang Markdown sạch bằng `htmd`, khử `&#x20;` và `\` hardbreak cuối dòng (#134).

use htmd::convert;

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

        // Nếu bên trong có nhiều hơn 1 khối `<code` (ví dụ `<pre>` phức tạp chứa nhiều snippet), giữ nguyên cho `htmd`.
        if pre_inner_lower.matches("<code").count() != 1 {
            out.push_str(&html[pre_start..pre_end]);
            continue;
        }
        let Some(code_rel) = pre_inner_lower.find("<code") else {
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
        let fence = if code_text.contains("```") || code_text.contains("[[RESP]]") {
            "````"
        } else {
            "```"
        };
        // Đặt marker tạm để giữ nguyên 100% newline và tránh `htmd` escape dấu backtick.
        out.push_str("<p>");
        out.push_str(fence);
        out.push_str(&lang);
        out.push('\n');
        out.push_str(&escape_html_for_htmd_literal(&code_text));
        if !code_text.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(fence);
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
    let normalized = normalize_pre_code_blocks_for_htmd(html);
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
        if !(3..=4).contains(&ticks) {
            out.push_str(&normalized[cursor..open_end]);
            cursor = open_end;
            continue;
        }
        let close_needle = format!("{}</p>", "`".repeat(ticks));
        let Some(close_rel) = normalized[open_end..].find(&close_needle) else {
            break;
        };
        let end = open_end + close_rel + close_needle.len();
        let raw_block_escaped = &normalized[open_end..open_end + close_rel + ticks];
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
}
