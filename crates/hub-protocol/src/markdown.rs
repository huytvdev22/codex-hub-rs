//! Chuyển HTML sang Markdown sạch bằng `htmd`, khử `&#x20;` và `\` hardbreak cuối dòng (#134).

use htmd::convert;

/// Chuyển đổi chuỗi HTML lấy từ DOM web provider sang Markdown sạch.
pub fn html_to_clean_markdown(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let raw_md = convert(html).unwrap_or_else(|_| html.to_string());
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
}
