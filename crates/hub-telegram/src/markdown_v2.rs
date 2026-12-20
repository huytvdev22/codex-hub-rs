//! Bộ chuyển đổi Markdown -> Telegram MarkdownV2 viết thuần bằng bộ quét chuỗi `O(n)`.

pub fn escape_markdown_v2_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if matches!(
            ch,
            '_' | '*'
                | '['
                | ']'
                | '('
                | ')'
                | '~'
                | '`'
                | '>'
                | '#'
                | '+'
                | '-'
                | '='
                | '|'
                | '{'
                | '}'
                | '.'
                | '!'
                | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn escape_markdown_v2_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for ch in text.chars() {
        if matches!(ch, '`' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn escape_markdown_v2_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len() + 4);
    for ch in url.chars() {
        if matches!(ch, ')' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Chuyển Markdown sang Telegram MarkdownV2 (không dùng regex lookaround/backreference).
pub fn convert_markdown_to_telegram_v2(markdown: &str) -> Option<String> {
    let source = markdown.trim();
    if source.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(source.len() + 32);
    let mut rest = source;
    while !rest.is_empty() {
        if let Some(fence_pos) = rest.find("```") {
            if fence_pos > 0 {
                out.push_str(&format_prose_block(&rest[..fence_pos]));
            }
            let after_open = &rest[fence_pos + 3..];
            if let Some(nl_pos) = after_open.find('\n') {
                let raw_lang = after_open[..nl_pos].trim_end_matches('\r');
                let lang: String = raw_lang
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
                    .collect();
                let body_and_rest = &after_open[nl_pos + 1..];
                if let Some(close_pos) = body_and_rest.find("```") {
                    let raw_body = body_and_rest[..close_pos]
                        .trim_end_matches('\n')
                        .trim_end_matches('\r');
                    out.push_str("```");
                    out.push_str(&lang);
                    out.push('\n');
                    out.push_str(&escape_markdown_v2_code(raw_body));
                    out.push_str("\n```");
                    rest = &body_and_rest[close_pos + 3..];
                    continue;
                }
            }
            // Không tìm thấy fence đóng hợp lệ -> xử lý như text thường.
            out.push_str(&format_prose_block(rest));
            break;
        } else {
            out.push_str(&format_prose_block(rest));
            break;
        }
    }

    let result = out.trim().to_string();
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn format_prose_block(block: &str) -> String {
    let mut lines_out = Vec::new();
    for raw_line in block.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if let Some(heading) = strip_heading(line) {
            lines_out.push(format!("*{}*", escape_markdown_v2_text(heading)));
            continue;
        }
        if let Some(quoted) = line.strip_prefix('>') {
            let inner = quoted.strip_prefix(' ').unwrap_or(quoted);
            lines_out.push(format!(">{}", format_inline_markdown_v2(inner)));
            continue;
        }
        if let Some((indent, item)) = strip_bullet(line) {
            lines_out.push(format!("{indent}• {}", format_inline_markdown_v2(item)));
            continue;
        }
        lines_out.push(format_inline_markdown_v2(line));
    }
    lines_out.join("\n")
}

fn strip_heading(line: &str) -> Option<&str> {
    let leading_spaces = line.bytes().take_while(|b| *b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let after = &line[leading_spaces..];
    let hashes = after.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after_hashes = &after[hashes..];
    let rest = after_hashes.strip_prefix(' ')?;
    let trimmed = rest.trim().trim_end_matches('#').trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn strip_bullet(line: &str) -> Option<(&str, &str)> {
    let leading = line
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let after = &line[leading..];
    let item = after
        .strip_prefix("- ")
        .or_else(|| after.strip_prefix("* "))?;
    Some((&line[..leading], item))
}

fn format_inline_markdown_v2(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut i = 0usize;
    let bytes = line.as_bytes();

    while i < bytes.len() {
        let slice = &line[i..];
        // Inline code: `...`
        if let Some(after_tick) = slice.strip_prefix('`') {
            if let Some(end) = after_tick.find('`') {
                if end > 0 {
                    out.push('`');
                    out.push_str(&escape_markdown_v2_code(&after_tick[..end]));
                    out.push('`');
                    i += end + 2;
                    continue;
                }
            }
        }
        // Markdown link: [label](url)
        if slice.starts_with('[') {
            if let Some((label, url, consumed)) = parse_md_link(slice) {
                out.push('[');
                out.push_str(&escape_markdown_v2_text(label));
                out.push_str("](");
                out.push_str(&escape_markdown_v2_url(url));
                out.push(')');
                i += consumed;
                continue;
            }
        }
        // Bold: **...** hoặc __...__
        if let Some((marker, wrap)) = if slice.starts_with("**") {
            Some(("**", '*'))
        } else if slice.starts_with("__") {
            Some(("__", '*'))
        } else if slice.starts_with("~~") {
            Some(("~~", '~'))
        } else {
            None
        } {
            if let Some(end) = slice[2..].find(marker) {
                if end > 0 {
                    out.push(wrap);
                    out.push_str(&escape_markdown_v2_text(&slice[2..2 + end]));
                    out.push(wrap);
                    i += end + 4;
                    continue;
                }
            }
        }
        // Italic: *...* hoặc _..._
        if slice.starts_with('*') || slice.starts_with('_') {
            let marker = &slice[..1];
            let next_ok = slice
                .as_bytes()
                .get(1)
                .is_some_and(|b| !b.is_ascii_whitespace());
            if next_ok {
                if let Some(end) = slice[1..].find(marker) {
                    if end > 0 {
                        out.push('_');
                        out.push_str(&escape_markdown_v2_text(&slice[1..1 + end]));
                        out.push('_');
                        i += end + 2;
                        continue;
                    }
                }
            }
        }

        // Ký tự thường UTF-8
        let Some(ch) = slice.chars().next() else {
            break;
        };
        if matches!(
            ch,
            '_' | '*'
                | '['
                | ']'
                | '('
                | ')'
                | '~'
                | '`'
                | '>'
                | '#'
                | '+'
                | '-'
                | '='
                | '|'
                | '{'
                | '}'
                | '.'
                | '!'
                | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn parse_md_link(slice: &str) -> Option<(&str, &str, usize)> {
    let close_bracket = slice[1..].find(']')?;
    if close_bracket == 0 {
        return None;
    }
    let label = &slice[1..1 + close_bracket];
    let after_bracket = &slice[1 + close_bracket + 1..];
    if !after_bracket.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut end_idx = None;
    for (idx, ch) in after_bracket.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end_idx = Some(idx);
                    break;
                }
            }
            c if c.is_whitespace() => return None,
            _ => {}
        }
    }
    let close_paren = end_idx?;
    if close_paren <= 1 {
        return None;
    }
    let url = &after_bracket[1..close_paren];
    let consumed = 1 + close_bracket + 1 + close_paren + 1;
    Some((label, url, consumed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_markdown_blocks_and_inline_tokens() {
        let md = "# Tiêu đề (v1.0)\n\nXin chào **Huy**! Xem [docs](https://example.com/a_(b)).\n- Mục `code_1`\n> Ghi chú _nghiêng_ ~~cũ~~\n\n```rust\nlet x = 1;\n```";
        let out = convert_markdown_to_telegram_v2(md).expect("converted");
        assert!(out.contains("*Tiêu đề \\(v1\\.0\\)*"));
        assert!(out.contains("*Huy*\\!"));
        assert!(out.contains("[docs](https://example.com/a_(b\\))"));
        assert!(out.contains("• Mục `code_1`"));
        assert!(out.contains(">Ghi chú _nghiêng_ ~cũ~"));
        assert!(out.contains("```rust\nlet x = 1;\n```"));
    }

    #[test]
    fn handles_empty_and_unclosed_fence() {
        assert!(convert_markdown_to_telegram_v2("   ").is_none());
        let unclosed = convert_markdown_to_telegram_v2("```txt\nhello").expect("ok");
        assert!(unclosed.contains("\\`\\`\\`txt"));
    }
}
