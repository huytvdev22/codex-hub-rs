//! Bộ tiền xử lý Markdown → văn bản sạch cho TTS (`O(n)`, không dùng lookaround/backreference).
//! Loại bỏ thẻ nội bộ (`[[STEP]]`, `[[CALL]]`, `[[RESP]]`), URL trần, HTML tag đơn giản,
//! rút gọn code block & bảng Markdown dài, giữ tự nhiên thuật ngữ tiếng Anh trong inline code.

/// Chuyển nội dung phản hồi AI (Markdown) thành văn bản mạch lạc, dễ nghe khi đọc bằng TTS.
pub fn markdown_to_speech(raw: &str) -> String {
    let without_tags = strip_internal_protocol_tags(raw);
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_marker: char = '`';
    let mut fence_len: usize = 0;
    let mut fence_lang = String::new();
    let mut fence_body = String::new();

    let mut table_rows: Vec<String> = Vec::new();

    let flush_table = |rows: &mut Vec<String>, dest: &mut Vec<String>| {
        if rows.is_empty() {
            return;
        }
        const MAX_SPOKEN_ROWS: usize = 8;
        let total = rows.len();
        for row in rows.iter().take(MAX_SPOKEN_ROWS) {
            dest.push(row.clone());
        }
        if total > MAX_SPOKEN_ROWS {
            dest.push(format!(
                "Và {} dòng khác trong bảng.",
                total - MAX_SPOKEN_ROWS
            ));
        }
        rows.clear();
    };

    for line in without_tags.lines() {
        let trimmed = line.trim();

        if in_fence {
            if is_closing_fence(trimmed, fence_marker, fence_len) {
                let phrase = describe_code_block(&fence_lang, &fence_body);
                if let Some(p) = phrase {
                    out_lines.push(p);
                }
                in_fence = false;
                fence_lang.clear();
                fence_body.clear();
            } else {
                if !fence_body.is_empty() {
                    fence_body.push('\n');
                }
                fence_body.push_str(trimmed);
            }
            continue;
        }

        if let Some((marker, len, lang)) = parse_opening_fence(trimmed) {
            flush_table(&mut table_rows, &mut out_lines);
            in_fence = true;
            fence_marker = marker;
            fence_len = len;
            fence_lang = lang;
            fence_body.clear();
            continue;
        }

        // Bảng Markdown dạng `| col1 | col2 |`
        if trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.len() >= 2 {
            if is_table_separator_row(trimmed) {
                continue;
            }
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|c| clean_inline_markdown(c.trim()))
                .filter(|c| !c.is_empty())
                .collect();
            if !cells.is_empty() {
                table_rows.push(ensure_sentence_end(&cells.join(", ")));
            }
            continue;
        } else {
            flush_table(&mut table_rows, &mut out_lines);
        }

        if trimmed.is_empty() || is_horizontal_rule(trimmed) {
            continue;
        }

        // Loại bỏ tiêu đề `#`, trích dẫn `>`, dấu đầu dòng `-`, `*`, `1.`
        let mut s = trimmed;
        let is_heading = s.starts_with('#');
        if is_heading {
            s = s.trim_start_matches('#').trim_start();
        }
        while let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
        }
        let is_list_item = strip_list_prefix(s).map(|rest| {
            s = rest;
        });

        let cleaned = clean_inline_markdown(s);
        if cleaned.is_empty() {
            continue;
        }

        let finalized = if is_heading || is_list_item.is_some() {
            ensure_sentence_end(&cleaned)
        } else {
            cleaned
        };
        out_lines.push(finalized);
    }

    // Nếu AI còn đang mở code fence chưa đóng
    if in_fence {
        if let Some(p) = describe_code_block(&fence_lang, &fence_body) {
            out_lines.push(p);
        }
    }
    flush_table(&mut table_rows, &mut out_lines);

    normalize_whitespace(&out_lines.join(" "))
}

fn strip_internal_protocol_tags(raw: &str) -> String {
    let mut s = remove_paired_tag(raw, "[[STEP]]", "[[/STEP]]");
    s = remove_paired_tag(&s, "[[CALL]]", "[[/CALL]]");
    s = s.replace("[[RESP]]", "").replace("[[/RESP]]", "");
    s
}

fn remove_paired_tag(input: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        if let Some(end) = after_open.find(close) {
            rest = &after_open[end + close.len()..];
        } else {
            // Không thấy thẻ đóng → cắt bỏ phần mở chưa hoàn tất.
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, String)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count * first.len_utf8()..].trim();
    let lang = info
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some((first, count, lang))
}

fn is_closing_fence(trimmed: &str, marker: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == marker).count();
    count >= min_len && trimmed[count * marker.len_utf8()..].trim().is_empty()
}

fn describe_code_block(lang: &str, body: &str) -> Option<String> {
    let body_trimmed = body.trim();
    // Bỏ qua khối code chỉ gồm dấu phân cách.
    if body_trimmed.is_empty()
        || body_trimmed
            .chars()
            .all(|c| matches!(c, '-' | '_' | '=' | '*' | ' ' | '\n'))
    {
        return None;
    }
    let friendly = match lang {
        "rs" | "rust" => Some("Rust"),
        "ts" | "tsx" | "typescript" => Some("TypeScript"),
        "js" | "jsx" | "javascript" | "mjs" | "cjs" => Some("JavaScript"),
        "sh" | "bash" | "zsh" | "shell" | "console" => Some("lệnh shell"),
        "ps1" | "powershell" => Some("PowerShell"),
        "json" | "jsonc" => Some("JSON"),
        "toml" => Some("TOML"),
        "yaml" | "yml" => Some("YAML"),
        "html" | "xml" => Some("HTML"),
        "css" | "scss" => Some("CSS"),
        "sql" => Some("SQL"),
        "py" | "python" => Some("Python"),
        "diff" | "patch" => Some("bản vá mã nguồn"),
        "md" | "markdown" => Some("Markdown"),
        _ => None,
    };
    Some(match friendly {
        Some("lệnh shell") => "Đoạn lệnh shell.".to_string(),
        Some("bản vá mã nguồn") => "Đoạn bản vá mã nguồn.".to_string(),
        Some(name) => format!("Đoạn mã nguồn {name}."),
        None => "Đoạn mã nguồn.".to_string(),
    })
}

fn is_table_separator_row(trimmed: &str) -> bool {
    let inner = trimmed.trim_matches('|');
    if inner.trim().is_empty() {
        return false;
    }
    inner.split('|').all(|cell| {
        let c = cell.trim();
        !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')) && c.contains('-')
    })
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let non_space: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if non_space.len() < 3 {
        return false;
    }
    let first = non_space[0];
    matches!(first, '-' | '*' | '_') && non_space.iter().all(|&c| c == first)
}

fn strip_list_prefix(s: &str) -> Option<&str> {
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return Some(rest.trim_start());
        }
    }
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 4 {
        let after = &s[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            return Some(rest.trim_start());
        }
    }
    None
}

fn clean_inline_markdown(input: &str) -> String {
    let no_html = strip_simple_html_tags(input);
    let chars: Vec<char> = no_html.chars().collect();
    let mut out = String::with_capacity(no_html.len());
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        // Ảnh Markdown `![alt](url)`
        if ch == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some((label, next_i)) = parse_md_link(&chars, i + 1) {
                let l = label.trim();
                if !l.is_empty() {
                    out.push_str(l);
                }
                i = next_i;
                continue;
            }
        }

        // Link Markdown `[label](url)` -> giữ `label`
        if ch == '[' {
            if let Some((label, next_i)) = parse_md_link(&chars, i) {
                out.push_str(&clean_inline_markdown(&label));
                i = next_i;
                continue;
            }
        }

        // Inline code `` `text` `` -> bỏ backtick, giữ nội dung
        if ch == '`' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '`' {
                j += 1;
            }
            if j < chars.len() {
                for &c in &chars[i + 1..j] {
                    out.push(c);
                }
                i = j + 1;
                continue;
            }
            i += 1;
            continue;
        }

        // URL trần `https://...`, `http://...`, `file:///...`
        if matches_scheme_prefix(&chars[i..]) {
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            continue;
        }

        // Bỏ ký tự định dạng nhấn mạnh (`*`, `~`, `__`)
        if ch == '*' || ch == '~' {
            i += 1;
            continue;
        }
        if ch == '_' && i + 1 < chars.len() && chars[i + 1] == '_' {
            i += 2;
            continue;
        }

        out.push(ch);
        i += 1;
    }

    // Dọn khoảng trắng dư trước dấu câu và dấu gạch đứng thừa
    normalize_whitespace(&out)
}

fn parse_md_link(chars: &[char], start_bracket: usize) -> Option<(String, usize)> {
    let mut j = start_bracket + 1;
    while j < chars.len() && chars[j] != ']' {
        j += 1;
    }
    if j + 1 >= chars.len() || chars[j + 1] != '(' {
        return None;
    }
    let label: String = chars[start_bracket + 1..j].iter().collect();
    let mut k = j + 2;
    let mut depth = 1usize;
    while k < chars.len() && depth > 0 {
        if chars[k] == '(' {
            depth += 1;
        } else if chars[k] == ')' {
            depth -= 1;
        }
        k += 1;
    }
    if depth != 0 {
        return None;
    }
    Some((label, k))
}

fn matches_scheme_prefix(slice: &[char]) -> bool {
    for scheme in ["https://", "http://", "file:///"] {
        let sc: Vec<char> = scheme.chars().collect();
        if slice.len() >= sc.len()
            && slice[..sc.len()]
                .iter()
                .zip(&sc)
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return true;
        }
    }
    false
}

fn strip_simple_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '>' {
                    closed = true;
                    break;
                }
                if tag.len() < 48 {
                    tag.push(next);
                } else {
                    out.push('<');
                    out.push_str(&tag);
                    out.push(next);
                    closed = false;
                    break;
                }
            }
            if closed && is_html_tag_name(&tag) {
                if tag.eq_ignore_ascii_case("br") || tag.eq_ignore_ascii_case("br/") {
                    out.push(' ');
                }
                continue;
            }
            if closed {
                out.push('<');
                out.push_str(&tag);
                out.push('>');
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_html_tag_name(raw: &str) -> bool {
    let trimmed = raw.trim().trim_start_matches('/').trim_end_matches('/');
    let name = trimmed.split_whitespace().next().unwrap_or("");
    matches!(
        name.to_ascii_lowercase().as_str(),
        "br" | "p"
            | "div"
            | "span"
            | "strong"
            | "em"
            | "b"
            | "i"
            | "code"
            | "pre"
            | "details"
            | "summary"
            | "a"
            | "li"
            | "ul"
            | "ol"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
    )
}

fn ensure_sentence_end(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.ends_with(['.', '!', '?', ':', '…', ';']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

fn normalize_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            if matches!(ch, '.' | ',' | '!' | '?' | ';' | ':') && out.ends_with(' ') {
                out.pop();
            }
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_mixed_vietnamese_english_markdown_and_code_blocks() {
        let md = r#"[[STEP]]- [x] Đọc code[[/STEP]]
[[RESP]]
## Đã sửa xong

Mình đã cập nhật **`ToggleSwitch`** tại [SettingsPage.tsx](file:///tmp/SettingsPage.tsx#L10-L20) và kiểm tra https://example.com/docs.

```rust
fn main() {
    println!("hello");
}
```

- Pass `cargo clippy`
- Pass `npm run build`
[[/RESP]]"#;
        let spoken = markdown_to_speech(md);
        assert!(!spoken.contains("[[STEP]]"));
        assert!(!spoken.contains("[[RESP]]"));
        assert!(!spoken.contains("file:///"));
        assert!(!spoken.contains("https://"));
        assert!(!spoken.contains("println!"));
        assert!(spoken.contains("Đã sửa xong."));
        assert!(spoken.contains("ToggleSwitch"));
        assert!(spoken.contains("SettingsPage.tsx"));
        assert!(spoken.contains("Đoạn mã nguồn Rust."));
        assert!(spoken.contains("Pass cargo clippy."));
        assert!(spoken.contains("Pass npm run build."));
    }

    #[test]
    fn converts_markdown_tables_and_truncates_long_ones() {
        let mut md = String::from("| Cột A | Cột B |\n| --- | --- |\n");
        for i in 1..=10 {
            md.push_str(&format!("| Hàng {i} | Giá trị {i} |\n"));
        }
        let spoken = markdown_to_speech(&md);
        assert!(spoken.contains("Cột A, Cột B."));
        assert!(spoken.contains("Hàng 1, Giá trị 1."));
        assert!(spoken.contains("Và 3 dòng khác trong bảng."));
    }
}
