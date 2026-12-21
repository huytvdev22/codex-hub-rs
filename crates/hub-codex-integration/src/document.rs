//! Bộ chỉnh sửa `~/.codex/config.toml` giữ nguyên comment, định dạng dòng, bảng khác của người dùng.

pub const MANAGED_COMMENT: &str =
    "# Managed by codex-hub-rs; `codex-hub uninstall --yes` restores prior values.";
pub const MANAGED_ROUTE_COMMENT: &str =
    "# Managed by codex-hub-rs: Responses use the local bridge; Voice stays on ChatGPT.";
pub const CODEX_REALTIME_WEBRTC_CALL_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
pub const MANAGED_MULTI_AGENT_LINE: &str =
    "multi_agent = true # Managed by codex-hub-rs: enables routed Web subagents.";
pub const MANAGED_MULTI_AGENT_V2_LINE: &str =
    "multi_agent_v2 = false # Managed by codex-hub-rs: keeps routed Web subagent payloads readable.";
pub const MANAGED_INTERRUPT_HOOK_START: &str =
    "# Managed by codex-hub-rs: release active request when Codex turn is interrupted.";
pub const MANAGED_INTERRUPT_HOOK_END: &str = "# End codex-hub-rs interrupt lifecycle hook.";
pub const MIN_COMPATIBILITY_V1_AGENT_DEPTH: u32 = 2;

pub fn managed_agent_max_depth_line(value: u32) -> String {
    format!(
        "max_depth = {value} # Managed by codex-hub-rs: allows nested routed Web subagents in Compatibility V1."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    pub fn from_name(name: &str) -> Self {
        if name == "\r\n" {
            Self::CrLf
        } else {
            Self::Lf
        }
    }
}

#[derive(Debug, Clone)]
pub struct TomlDocument {
    pub lines: Vec<String>,
    pub line_ending: LineEnding,
    pub trailing_newline: bool,
}

impl TomlDocument {
    pub fn parse(text: &str) -> Self {
        let line_ending = if text.contains("\r\n") {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        let trailing_newline = text.ends_with('\n');
        let normalized = text.replace("\r\n", "\n");
        let lines: Vec<String> = if normalized.is_empty() {
            Vec::new()
        } else {
            let trimmed = normalized.strip_suffix('\n').unwrap_or(&normalized);
            trimmed.split('\n').map(ToOwned::to_owned).collect()
        };
        Self {
            lines,
            line_ending,
            trailing_newline,
        }
    }

    pub fn render(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let mut out = self.lines.join(self.line_ending.as_str());
        if self.trailing_newline {
            out.push_str(self.line_ending.as_str());
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundAssignment {
    pub index: usize,
    pub raw_line: String,
    pub value: String,
}

/// Kiểm tra một dòng có phải tiêu đề bảng TOML (`[section]`) hay không.
pub fn parse_table_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.starts_with('[') && !trimmed.starts_with("[[") {
        let end = trimmed.find(']')?;
        let name = trimmed[1..end].trim();
        return (!name.is_empty()).then_some(name);
    }
    None
}

pub fn first_table_index(lines: &[String]) -> usize {
    lines
        .iter()
        .position(|l| {
            let t = l.trim();
            t.starts_with('[') && t.contains(']')
        })
        .unwrap_or(lines.len())
}

/// Tìm phép gán `key = ...` nằm ở cấp top-level (trước bảng đầu tiên).
pub fn find_top_level_assignment(lines: &[String], key: &str) -> Option<FoundAssignment> {
    let limit = first_table_index(lines);
    for (idx, line) in lines[..limit].iter().enumerate() {
        if let Some(val) = parse_assignment_value(line, key) {
            return Some(FoundAssignment {
                index: idx,
                raw_line: line.clone(),
                value: val,
            });
        }
    }
    None
}

/// Tìm phạm vi `(start_header_idx, end_exclusive_idx)` của bảng `[table_name]`.
pub fn find_table_range(lines: &[String], table_name: &str) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|l| parse_table_header(l) == Some(table_name))?;
    let mut end = lines.len();
    for (idx, line) in lines.iter().enumerate().skip(start + 1) {
        let t = line.trim();
        if t.starts_with('[') && t.contains(']') {
            end = idx;
            break;
        }
    }
    Some((start, end))
}

/// Tìm phép gán `key = ...` bên trong bảng `[table_name]`.
pub fn find_table_assignment(
    lines: &[String],
    table_name: &str,
    key: &str,
) -> Option<FoundAssignment> {
    let (start, end) = find_table_range(lines, table_name)?;
    for (idx, line) in lines[start + 1..end].iter().enumerate() {
        if let Some(val) = parse_assignment_value(line, key) {
            return Some(FoundAssignment {
                index: start + 1 + idx,
                raw_line: line.clone(),
                value: val,
            });
        }
    }
    None
}

pub fn set_table_assignment(
    lines: &mut Vec<String>,
    table_name: &str,
    key: &str,
    new_line: String,
) {
    if let Some((start, end)) = find_table_range(lines, table_name) {
        for line in &mut lines[start + 1..end] {
            if parse_assignment_value(line, key).is_some() {
                *line = new_line;
                return;
            }
        }
        lines.insert(end, new_line);
    } else {
        if !lines.is_empty() && !lines.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
            lines.push(String::new());
        }
        lines.push(format!("[{table_name}]"));
        lines.push(new_line);
    }
}

pub fn remove_table_assignment_if_exact(
    lines: &mut Vec<String>,
    table_name: &str,
    exact_line: &str,
) {
    let Some((start, end)) = find_table_range(lines, table_name) else {
        return;
    };
    if let Some(pos_rel) = lines[start + 1..end].iter().position(|l| l == exact_line) {
        lines.remove(start + 1 + pos_rel);
        // Nếu bảng rỗng sau khi xóa thì dọn luôn header để config sạch.
        if let Some((h, e)) = find_table_range(lines, table_name) {
            let only_empty = lines[h + 1..e].iter().all(|l| l.trim().is_empty());
            if only_empty {
                lines.drain(h..e);
                while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
                    lines.pop();
                }
            }
        }
    }
}

pub fn remove_managed_comments(lines: &mut Vec<String>) {
    lines.retain(|l| l != MANAGED_COMMENT && l != MANAGED_ROUTE_COMMENT);
}

pub fn strip_interrupt_hook_block(lines: &mut Vec<String>) {
    while let Some(start) = lines
        .iter()
        .position(|l| l.trim() == MANAGED_INTERRUPT_HOOK_START)
    {
        if let Some(end_rel) = lines[start..]
            .iter()
            .position(|l| l.trim() == MANAGED_INTERRUPT_HOOK_END)
        {
            let mut end = start + end_rel + 1;
            if end < lines.len() && lines[end].trim().is_empty() {
                end += 1;
            }
            let mut rm_start = start;
            if end == lines.len() && rm_start > 0 && lines[rm_start - 1].trim().is_empty() {
                rm_start -= 1;
            }
            lines.drain(rm_start..end);
        } else {
            break;
        }
    }
}

pub fn append_interrupt_hook_block(lines: &mut Vec<String>, command: &str) {
    strip_interrupt_hook_block(lines);
    if !lines.is_empty() && !lines.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
        lines.push(String::new());
    }
    lines.push(MANAGED_INTERRUPT_HOOK_START.to_string());
    lines.push("[[hooks.interrupt]]".to_string());
    lines.push("type = \"command\"".to_string());
    lines.push(format!(
        "command = {}",
        serde_json::to_string(command).unwrap_or_else(|_| "\"\"".to_string())
    ));
    lines.push("timeout = 3".to_string());
    lines.push("async = false".to_string());
    lines.push(MANAGED_INTERRUPT_HOOK_END.to_string());
}

/// Phân tách giá trị đơn giản (bỏ comment ngoài chuỗi quote) từ dòng `key = value`.
pub fn parse_assignment_value(line: &str, key: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (lhs, rhs) = trimmed.split_once('=')?;
    if lhs.trim() != key {
        return None;
    }
    let val_no_comment = strip_inline_comment(rhs.trim());
    let cleaned = val_no_comment.trim();
    if cleaned.len() >= 2 && cleaned.starts_with('"') && cleaned.ends_with('"') {
        let unescaped = serde_json::from_str::<String>(cleaned)
            .unwrap_or_else(|_| cleaned[1..cleaned.len() - 1].to_string());
        Some(unescaped)
    } else if cleaned.len() >= 2 && cleaned.starts_with('\'') && cleaned.ends_with('\'') {
        Some(cleaned[1..cleaned.len() - 1].to_string())
    } else {
        Some(cleaned.to_string())
    }
}

fn strip_inline_comment(raw: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &raw[..idx],
            _ => {}
        }
    }
    raw
}
