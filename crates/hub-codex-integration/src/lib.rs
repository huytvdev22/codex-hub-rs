//! Quản lý tích hợp `~/.codex/config.toml` cho Codex CLI kèm rollback journal an toàn.

pub mod document;
pub mod journal;
pub mod mcp_oauth;
pub mod mcp_toml;

pub use mcp_oauth::{
    complete_mcp_oauth_flow, get_mcp_oauth_status, logout_mcp_oauth, mcp_oauth_store_path,
    refresh_mcp_oauth_token, resolve_http_mcp_headers, start_mcp_oauth_flow, McpOAuthState,
    McpOAuthStatus, StartMcpOAuthOptions, StartMcpOAuthResult, MCP_OAUTH_FILE,
};
pub use mcp_toml::{
    call_mcp_tool, call_mcp_tool_with_media_dir, call_mcp_tool_with_options, delete_mcp_server,
    detect_external_mcp_sources, import_external_mcp_json, import_from_external_source,
    is_sensitive_mcp_key, list_mcp_servers, list_mcp_tools, list_mcp_tools_with_hub_home,
    list_mcp_tools_with_timeout, load_mcp_inspect_cache, mask_sensitive_map,
    save_mcp_inspect_cache, set_mcp_policy, shutdown_stdio_mcp_session, test_mcp_server,
    test_mcp_server_with_hub_home, toggle_mcp_server, upsert_mcp_server, validate_mcp_name,
    ExternalMcpServerPreview, ExternalMcpSource, McpCachedInspect, McpInspectResult,
    McpServerConfig, McpToolDescriptor, McpToolPolicy, McpToolSummary, McpTransport,
    MCP_SECRET_MASK,
};

use document::{
    append_interrupt_hook_block, find_table_assignment, find_top_level_assignment,
    first_table_index, managed_agent_max_depth_line, remove_managed_comments,
    remove_table_assignment_if_exact, set_table_assignment, strip_interrupt_hook_block,
    TomlDocument, CODEX_REALTIME_WEBRTC_CALL_BASE_URL, MANAGED_COMMENT, MANAGED_MULTI_AGENT_LINE,
    MANAGED_MULTI_AGENT_V2_LINE, MANAGED_ROUTE_COMMENT, MIN_COMPATIBILITY_V1_AGENT_DEPTH,
};
use hub_core::{atomic_write_private_file, HubError};
pub use journal::{
    journal_path, read_journal, remove_journal, write_journal, CodexIntegrationJournal,
    InstalledIntegrationState, PreviousLine, SubagentProtocol,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub const CODEX_CATALOG_FILE_NAME: &str = "catalog.json";

/// Đường dẫn chuẩn của file catalog Codex do `codex-hub-rs` quản lý (`<hub_home>/catalog.json`).
pub fn managed_codex_catalog_path(hub_home: &Path) -> PathBuf {
    hub_home.join(CODEX_CATALOG_FILE_NAME)
}

/// Tùy chọn kết nối route `codex-hub-rs` vào `config.toml` của Codex CLI.
#[derive(Debug, Clone)]
pub struct ConnectCodexOptions {
    pub base_url: String,
    pub replace_existing_route: bool,
    pub subagent_protocol: SubagentProtocol,
    pub runtime_binary_for_hook: Option<PathBuf>,
}

/// Trạng thái tích hợp hiện tại trả cho CLI và Desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexIntegrationStatus {
    pub connected: bool,
    pub journal_active: bool,
    pub config_path: String,
    pub config_exists: bool,
    pub current_base_url: Option<String>,
    pub expected_base_url: String,
    pub model_provider: Option<String>,
    pub subagent_protocol: SubagentProtocol,
    pub interrupt_hook_installed: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallCodexReport {
    pub disconnected: bool,
    pub journal_removed: bool,
    pub config_path: String,
}

/// Xác định đường dẫn `config.toml` của Codex CLI (ưu tiên tham số -> `CODEX_HOME` -> `~/.codex`).
pub fn resolve_codex_config_path(codex_home_override: Option<&Path>) -> PathBuf {
    if let Some(dir) = codex_home_override {
        return dir.join("config.toml");
    }
    if let Ok(raw) = std::env::var("CODEX_HOME") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("config.toml");
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".codex").join("config.toml")
}

/// Kiểm tra hiện trạng kết nối giữa Codex CLI và `codex-hub-rs`.
pub fn inspect_codex_integration(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    expected_base_url: &str,
) -> Result<CodexIntegrationStatus, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    let config_exists = config_path.is_file();
    let content = if config_exists {
        fs::read_to_string(&config_path)?
    } else {
        String::new()
    };
    let doc = TomlDocument::parse(&content);
    let current_base_url =
        find_top_level_assignment(&doc.lines, "openai_base_url").map(|a| a.value);
    let model_provider = find_top_level_assignment(&doc.lines, "model_provider").map(|a| a.value);
    let journal = read_journal(hub_home)?;
    let journal_active = journal.as_ref().is_some_and(|j| j.active);
    let norm_expected = normalize_v1_base_url(expected_base_url);
    let connected = current_base_url
        .as_deref()
        .is_some_and(|u| normalize_v1_base_url(u) == norm_expected);

    let subagent_protocol = journal
        .as_ref()
        .map(|j| j.installed.subagent_protocol)
        .unwrap_or(SubagentProtocol::CompatibilityV1);
    let interrupt_hook_installed = doc
        .lines
        .iter()
        .any(|l| l.trim() == document::MANAGED_INTERRUPT_HOOK_START);

    let warning = if let Some(ref p) = model_provider {
        if p != "openai" {
            Some(format!(
                "model_provider hiện tại là '{p}' (khác 'openai'). Route openai_base_url chỉ áp dụng cho provider tích hợp 'openai'."
            ))
        } else {
            None
        }
    } else if journal_active && !connected {
        Some(
            "Journal đang bật nhưng openai_base_url trong config.toml đã bị sửa bên ngoài."
                .to_string(),
        )
    } else {
        None
    };

    Ok(CodexIntegrationStatus {
        connected,
        journal_active,
        config_path: config_path.display().to_string(),
        config_exists,
        current_base_url,
        expected_base_url: norm_expected,
        model_provider,
        subagent_protocol,
        interrupt_hook_installed,
        warning,
    })
}

/// Gắn route `codex-hub-rs` vào `config.toml` kèm rollback journal.
pub fn connect_codex_route(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    opts: ConnectCodexOptions,
) -> Result<CodexIntegrationStatus, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    let base_url = normalize_v1_base_url(&opts.base_url);
    let config_exists = config_path.is_file();
    let original_text = if config_exists {
        fs::read_to_string(&config_path)?
    } else {
        String::new()
    };

    // Nếu đã có journal active, gỡ lớp cũ trong bộ nhớ để lấy baseline sạch rồi ghi đè lại.
    let existing_journal = read_journal(hub_home)?;
    let baseline_text = if let Some(ref j) = existing_journal {
        if j.active {
            restore_document_text(&original_text, j)
        } else {
            original_text.clone()
        }
    } else {
        original_text.clone()
    };

    let mut doc = TomlDocument::parse(&baseline_text);
    if let Some(prov) = find_top_level_assignment(&doc.lines, "model_provider") {
        if prov.value != "openai" {
            return Err(HubError::InvalidRequest(format!(
                "Codex config.toml đang chọn custom model_provider = \"{}\". Hãy đổi về \"openai\" hoặc gỡ dòng đó trước khi kết nối.",
                prov.value
            )));
        }
    }

    let prev_base = find_top_level_assignment(&doc.lines, "openai_base_url");
    if let Some(ref cur) = prev_base {
        if normalize_v1_base_url(&cur.value) != base_url && !opts.replace_existing_route {
            return Err(HubError::InvalidRequest(format!(
                "config.toml đã có openai_base_url = \"{}\". Bật tùy chọn replace_existing_route để thay thế an toàn (journal sẽ lưu dòng cũ để khôi phục).",
                cur.value
            )));
        }
    }

    let prev_rt =
        find_top_level_assignment(&doc.lines, "experimental_realtime_webrtc_call_base_url");
    let prev_catalog = find_top_level_assignment(&doc.lines, "model_catalog_json");
    let prev_ma = find_table_assignment(&doc.lines, "features", "multi_agent");
    let prev_ma_v2 = find_table_assignment(&doc.lines, "features", "multi_agent_v2");
    let prev_depth = find_table_assignment(&doc.lines, "agents", "max_depth");

    let hook_cmd = opts.runtime_binary_for_hook.as_ref().map(|bin| {
        let mut hasher = Sha256::new();
        hasher.update(hub_home.to_string_lossy().as_bytes());
        let _short_hash = format!("{:x}", hasher.finalize());
        format!(
            "'{}' route status",
            bin.display().to_string().replace('\'', "'\"'\"'")
        )
    });

    // Chèn top-level assignments trước bảng đầu tiên.
    remove_managed_comments(&mut doc.lines);
    let base_line = format!("openai_base_url = \"{base_url}\"");
    if let Some(found) = find_top_level_assignment(&doc.lines, "openai_base_url") {
        doc.lines[found.index] = base_line;
    } else {
        let ins = first_table_index(&doc.lines);
        doc.lines.insert(ins, base_line);
    }

    let rt_line = format!(
        "experimental_realtime_webrtc_call_base_url = \"{CODEX_REALTIME_WEBRTC_CALL_BASE_URL}\""
    );
    if let Some(found) =
        find_top_level_assignment(&doc.lines, "experimental_realtime_webrtc_call_base_url")
    {
        doc.lines[found.index] = rt_line;
    } else {
        let ins = find_top_level_assignment(&doc.lines, "openai_base_url")
            .map(|a| a.index + 1)
            .unwrap_or(0);
        doc.lines.insert(ins, rt_line);
    }

    let catalog_path = managed_codex_catalog_path(hub_home).display().to_string();
    let catalog_json_literal = serde_json::to_string(&catalog_path)
        .map_err(|e| HubError::Internal(format!("Escape catalog_path lỗi: {e}")))?;
    let catalog_line = format!("model_catalog_json = {catalog_json_literal}");
    if let Some(found) = find_top_level_assignment(&doc.lines, "model_catalog_json") {
        doc.lines[found.index] = catalog_line;
    } else {
        let ins = find_top_level_assignment(&doc.lines, "openai_base_url")
            .map(|a| a.index + 1)
            .unwrap_or(0);
        doc.lines.insert(ins, catalog_line);
    }

    // Chèn comment quản lý ngay phía trên `openai_base_url`.
    let comment_pos = find_top_level_assignment(&doc.lines, "openai_base_url")
        .map(|a| a.index)
        .unwrap_or(0);
    doc.lines
        .insert(comment_pos, MANAGED_ROUTE_COMMENT.to_string());
    doc.lines.insert(comment_pos, MANAGED_COMMENT.to_string());

    let mut installed_agent_max_depth = None;
    if opts.subagent_protocol == SubagentProtocol::CompatibilityV1 {
        set_table_assignment(
            &mut doc.lines,
            "features",
            "multi_agent",
            MANAGED_MULTI_AGENT_LINE.to_string(),
        );
        set_table_assignment(
            &mut doc.lines,
            "features",
            "multi_agent_v2",
            MANAGED_MULTI_AGENT_V2_LINE.to_string(),
        );
        let cur_depth = prev_depth
            .as_ref()
            .and_then(|d| d.value.parse::<u32>().ok())
            .unwrap_or(0);
        let target_depth = cur_depth.max(MIN_COMPATIBILITY_V1_AGENT_DEPTH);
        installed_agent_max_depth = Some(target_depth);
        set_table_assignment(
            &mut doc.lines,
            "agents",
            "max_depth",
            managed_agent_max_depth_line(target_depth),
        );
    }

    if let Some(ref cmd) = hook_cmd {
        append_interrupt_hook_block(&mut doc.lines, cmd);
    }

    doc.trailing_newline = true;
    let journal = CodexIntegrationJournal {
        version: 1,
        active: true,
        config_path: config_path.display().to_string(),
        config_existed_before: existing_journal
            .as_ref()
            .map(|j| j.config_existed_before)
            .unwrap_or(config_exists),
        installed: InstalledIntegrationState {
            openai_base_url: base_url.clone(),
            realtime_webrtc_call_base_url: CODEX_REALTIME_WEBRTC_CALL_BASE_URL.to_string(),
            subagent_protocol: opts.subagent_protocol,
            agent_max_depth: installed_agent_max_depth,
            interrupt_hook_command: hook_cmd,
            model_catalog_json: Some(catalog_path),
        },
        previous_openai_base_url: to_prev_line(prev_base),
        previous_realtime_webrtc_call_base_url: to_prev_line(prev_rt),
        previous_multi_agent: to_prev_line(prev_ma),
        previous_multi_agent_v2: to_prev_line(prev_ma_v2),
        previous_agent_max_depth: to_prev_line(prev_depth),
        previous_model_catalog_json: to_prev_line(prev_catalog),
        line_ending: doc.line_ending.as_str().to_string(),
        trailing_newline: if config_exists {
            TomlDocument::parse(&baseline_text).trailing_newline
        } else {
            true
        },
    };

    // Lưu journal trước rồi mới ghi atomic config.toml.
    write_journal(hub_home, &journal)?;
    atomic_write_private_file(&config_path, doc.render().as_bytes())?;

    inspect_codex_integration(hub_home, codex_home_override, &base_url)
}

/// Ngắt kết nối và khôi phục nguyên trạng `config.toml` theo rollback journal.
pub fn disconnect_codex_route(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
) -> Result<bool, HubError> {
    let Some(mut journal) = read_journal(hub_home)? else {
        return Ok(false);
    };
    if !journal.active {
        return Ok(false);
    }

    let config_path = resolve_codex_config_path(codex_home_override);
    if config_path.is_file() {
        let current_text = fs::read_to_string(&config_path)?;
        let restored = restore_document_text(&current_text, &journal);
        if restored.is_empty() && !journal.config_existed_before {
            let _ = fs::remove_file(&config_path);
        } else {
            atomic_write_private_file(&config_path, restored.as_bytes())?;
        }
    }

    journal.active = false;
    write_journal(hub_home, &journal)?;
    Ok(true)
}

/// Đổi chế độ subagent (`compatibility-v1` | `native`) trên cấu hình đang cài.
pub fn set_subagent_protocol(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    protocol: SubagentProtocol,
    default_base_url: &str,
) -> Result<CodexIntegrationStatus, HubError> {
    let existing = read_journal(hub_home)?;
    let (base_url, hook_bin) = match existing {
        Some(ref j) if j.active => (
            j.installed.openai_base_url.clone(),
            j.installed
                .interrupt_hook_command
                .as_ref()
                .map(|_| PathBuf::from("codex-hub")),
        ),
        _ => (default_base_url.to_string(), None),
    };
    connect_codex_route(
        hub_home,
        codex_home_override,
        ConnectCodexOptions {
            base_url,
            replace_existing_route: true,
            subagent_protocol: protocol,
            runtime_binary_for_hook: hook_bin,
        },
    )
}

/// Gỡ hoàn toàn tích hợp: khôi phục `config.toml` và xóa journal.
pub fn uninstall_codex_integration(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
) -> Result<UninstallCodexReport, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    let disconnected = disconnect_codex_route(hub_home, codex_home_override)?;
    let journal_removed = remove_journal(hub_home)?;
    Ok(UninstallCodexReport {
        disconnected,
        journal_removed,
        config_path: config_path.display().to_string(),
    })
}

const AUTO_COMPACT_DISABLED_LINE: &str =
    "model_auto_compact_token_limit = 0 # Managed by codex-hub-rs: disable Codex auto-compact.";

/// Kiểm tra xem `~/.codex/config.toml` có đang tắt auto-compact hay không.
pub fn is_codex_auto_compact_disabled(codex_home_override: Option<&Path>) -> bool {
    let config_path = resolve_codex_config_path(codex_home_override);
    let Ok(text) = fs::read_to_string(config_path) else {
        return false;
    };
    let doc = TomlDocument::parse(&text);
    find_top_level_assignment(&doc.lines, "model_auto_compact_token_limit")
        .is_some_and(|a| a.value.trim() == "0")
}

/// Bật hoặc tắt `model_auto_compact_token_limit = 0` trong `~/.codex/config.toml` (giữ nguyên comment/bảng khác).
pub fn set_codex_auto_compact_disabled(
    codex_home_override: Option<&Path>,
    disabled: bool,
) -> Result<bool, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    let content = if config_path.is_file() {
        fs::read_to_string(&config_path)?
    } else {
        String::new()
    };
    let mut doc = TomlDocument::parse(&content);
    if let Some(existing) = find_top_level_assignment(&doc.lines, "model_auto_compact_token_limit")
    {
        if disabled {
            doc.lines[existing.index] = AUTO_COMPACT_DISABLED_LINE.to_string();
        } else if existing.raw_line.contains("Managed by codex-hub-rs")
            || existing.value.trim() == "0"
        {
            doc.lines.remove(existing.index);
        }
    } else if disabled {
        let insert_pos = first_table_index(&doc.lines);
        doc.lines
            .insert(insert_pos, AUTO_COMPACT_DISABLED_LINE.to_string());
    }
    doc.trailing_newline = true;
    atomic_write_private_file(&config_path, doc.render().as_bytes())?;
    Ok(disabled)
}

fn restore_document_text(current_text: &str, journal: &CodexIntegrationJournal) -> String {
    let mut doc = TomlDocument::parse(current_text);
    doc.line_ending = document::LineEnding::from_name(&journal.line_ending);
    doc.trailing_newline = journal.trailing_newline;

    remove_managed_comments(&mut doc.lines);
    strip_interrupt_hook_block(&mut doc.lines);

    if let Some(depth) = journal.installed.agent_max_depth {
        remove_table_assignment_if_exact(
            &mut doc.lines,
            "agents",
            &managed_agent_max_depth_line(depth),
        );
        if journal.previous_agent_max_depth.present {
            if let Some(ref raw) = journal.previous_agent_max_depth.raw_line {
                set_table_assignment(&mut doc.lines, "agents", "max_depth", raw.clone());
            }
        }
    }

    remove_table_assignment_if_exact(&mut doc.lines, "features", MANAGED_MULTI_AGENT_V2_LINE);
    if journal.previous_multi_agent_v2.present {
        if let Some(ref raw) = journal.previous_multi_agent_v2.raw_line {
            set_table_assignment(&mut doc.lines, "features", "multi_agent_v2", raw.clone());
        }
    }

    remove_table_assignment_if_exact(&mut doc.lines, "features", MANAGED_MULTI_AGENT_LINE);
    if journal.previous_multi_agent.present {
        if let Some(ref raw) = journal.previous_multi_agent.raw_line {
            set_table_assignment(&mut doc.lines, "features", "multi_agent", raw.clone());
        }
    }

    if let Some(ref installed_cat) = journal.installed.model_catalog_json {
        restore_top_level_key(
            &mut doc.lines,
            "model_catalog_json",
            installed_cat,
            &journal.previous_model_catalog_json,
        );
    }
    restore_top_level_key(
        &mut doc.lines,
        "experimental_realtime_webrtc_call_base_url",
        &journal.installed.realtime_webrtc_call_base_url,
        &journal.previous_realtime_webrtc_call_base_url,
    );
    restore_top_level_key(
        &mut doc.lines,
        "openai_base_url",
        &journal.installed.openai_base_url,
        &journal.previous_openai_base_url,
    );

    doc.render()
}

fn restore_top_level_key(
    lines: &mut Vec<String>,
    key: &str,
    installed_val: &str,
    prev: &PreviousLine,
) {
    if let Some(cur) = find_top_level_assignment(lines, key) {
        if cur.value == installed_val
            || normalize_v1_base_url(&cur.value) == normalize_v1_base_url(installed_val)
        {
            if prev.present {
                if let Some(ref raw) = prev.raw_line {
                    lines[cur.index] = raw.clone();
                    return;
                }
            }
            lines.remove(cur.index);
        }
    }
}

fn to_prev_line(found: Option<document::FoundAssignment>) -> PreviousLine {
    match found {
        Some(f) => PreviousLine {
            present: true,
            raw_line: Some(f.raw_line),
            value: Some(f.value),
            index: Some(f.index),
        },
        None => PreviousLine::default(),
    }
}

/// Tự động đồng bộ `model_catalog_json` trong `~/.codex/config.toml` sang `<hub_home>/catalog.json`
/// khi Codex đang trỏ về gateway này (kể cả qua `[model_providers.<name>].base_url` cũ).
/// Tôn trọng file tùy chỉnh không liên quan tới `codex-m365-copilot` hoặc `codex-hub`.
pub fn sync_codex_model_catalog_config(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    expected_base_url: &str,
) -> Result<bool, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    if !config_path.is_file() {
        return Ok(false);
    }
    let text = fs::read_to_string(&config_path)?;
    let mut doc = TomlDocument::parse(&text);
    let norm_expected = normalize_v1_base_url(expected_base_url);

    let journal_active = read_journal(hub_home)?.is_some_and(|j| j.active);
    let top_url_matches = find_top_level_assignment(&doc.lines, "openai_base_url")
        .is_some_and(|a| normalize_v1_base_url(&a.value) == norm_expected);
    let custom_provider_matches = find_top_level_assignment(&doc.lines, "model_provider")
        .and_then(|prov| {
            let table = format!("model_providers.{}", prov.value.trim());
            find_table_assignment(&doc.lines, &table, "base_url")
        })
        .is_some_and(|a| normalize_v1_base_url(&a.value) == norm_expected);

    if !journal_active && !top_url_matches && !custom_provider_matches {
        return Ok(false);
    }

    let managed_path = managed_codex_catalog_path(hub_home).display().to_string();
    let escaped = serde_json::to_string(&managed_path)
        .map_err(|e| HubError::Internal(format!("Escape catalog_path lỗi: {e}")))?;
    let managed_line = format!("model_catalog_json = {escaped}");

    if let Some(existing) = find_top_level_assignment(&doc.lines, "model_catalog_json") {
        let cur = existing.value.trim();
        if cur == managed_path {
            return Ok(false);
        }
        let lower = cur.to_ascii_lowercase();
        let is_legacy_or_hub = lower.contains("codex-m365-copilot") || lower.contains("codex-hub");
        if !is_legacy_or_hub {
            return Ok(false);
        }
        doc.lines[existing.index] = managed_line;
    } else {
        let insert_pos = find_top_level_assignment(&doc.lines, "openai_base_url")
            .map(|a| a.index + 1)
            .unwrap_or_else(|| first_table_index(&doc.lines));
        doc.lines.insert(insert_pos, managed_line);
    }

    atomic_write_private_file(&config_path, doc.render().as_bytes())?;
    Ok(true)
}

pub fn normalize_v1_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_pair() -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("codex-hub-int-{}", Uuid::new_v4()));
        (base.join("hub"), base.join("codex"))
    }

    #[test]
    fn connects_preserves_comments_and_rolls_back_byte_for_byte() {
        let (hub, codex) = temp_pair();
        fs::create_dir_all(&codex).unwrap();
        let cfg_path = codex.join("config.toml");
        let original = "# User header comment\nmodel = \"o3\"\nopenai_base_url = \"https://old.example/v1\"\n\n[mcp_servers.demo]\ncommand = \"node\"\n";
        fs::write(&cfg_path, original).unwrap();

        // Không có cờ replace -> phải báo lỗi.
        let err = connect_codex_route(
            &hub,
            Some(&codex),
            ConnectCodexOptions {
                base_url: "http://127.0.0.1:17841/v1".into(),
                replace_existing_route: false,
                subagent_protocol: SubagentProtocol::CompatibilityV1,
                runtime_binary_for_hook: Some(PathBuf::from("/usr/local/bin/codex-hub")),
            },
        );
        assert!(err.is_err());

        // Có cờ replace -> nối thành công, giữ comment & mcp_servers.
        let status = connect_codex_route(
            &hub,
            Some(&codex),
            ConnectCodexOptions {
                base_url: "http://127.0.0.1:17841/v1".into(),
                replace_existing_route: true,
                subagent_protocol: SubagentProtocol::CompatibilityV1,
                runtime_binary_for_hook: Some(PathBuf::from("/usr/local/bin/codex-hub")),
            },
        )
        .expect("connect");
        assert!(status.connected);
        assert!(status.interrupt_hook_installed);
        let written = fs::read_to_string(&cfg_path).unwrap();
        assert!(written.contains("# User header comment"));
        assert!(written.contains("[mcp_servers.demo]"));
        assert!(written.contains("http://127.0.0.1:17841/v1"));
        assert!(written.contains("multi_agent = true"));

        // Đổi sang native.
        let native_status = set_subagent_protocol(
            &hub,
            Some(&codex),
            SubagentProtocol::Native,
            "http://127.0.0.1:17841/v1",
        )
        .expect("native");
        assert_eq!(native_status.subagent_protocol, SubagentProtocol::Native);
        assert!(native_status.connected);

        // Uninstall -> khôi phục nguyên trạng dòng cũ và xóa journal.
        let report = uninstall_codex_integration(&hub, Some(&codex)).expect("uninstall");
        assert!(report.disconnected);
        assert!(report.journal_removed);
        let restored = fs::read_to_string(&cfg_path).unwrap();
        assert_eq!(restored, original);

        let _ = fs::remove_dir_all(hub.parent().unwrap());
    }

    #[test]
    fn refuses_custom_non_openai_model_provider() {
        let (hub, codex) = temp_pair();
        fs::create_dir_all(&codex).unwrap();
        fs::write(
            codex.join("config.toml"),
            "model_provider = \"my-custom\"\n",
        )
        .unwrap();
        let res = connect_codex_route(
            &hub,
            Some(&codex),
            ConnectCodexOptions {
                base_url: "http://127.0.0.1:17841/v1".into(),
                replace_existing_route: true,
                subagent_protocol: SubagentProtocol::CompatibilityV1,
                runtime_binary_for_hook: None,
            },
        );
        assert!(res.is_err());
        let _ = fs::remove_dir_all(hub.parent().unwrap());
    }

    #[test]
    fn syncs_legacy_model_catalog_json_for_local_provider_and_respects_custom() {
        let (hub, codex) = temp_pair();
        fs::create_dir_all(&codex).unwrap();
        let cfg_path = codex.join("config.toml");

        let legacy_cfg = r#"model_catalog_json = "/Users/x/.codex-m365-copilot/catalog.json"
openai_base_url = "http://127.0.0.1:17841/v1"
model_provider = "local"

[model_providers.local]
name = "local"
base_url = "http://127.0.0.1:17841/v1"
"#;
        fs::write(&cfg_path, legacy_cfg).unwrap();

        let changed =
            sync_codex_model_catalog_config(&hub, Some(&codex), "http://127.0.0.1:17841/v1")
                .expect("sync legacy");
        assert!(changed);
        let updated = fs::read_to_string(&cfg_path).unwrap();
        let expected_path = managed_codex_catalog_path(&hub).display().to_string();
        let actual_path = updated
            .lines()
            .find_map(|line| document::parse_assignment_value(line, "model_catalog_json"));
        assert_eq!(actual_path.as_deref(), Some(expected_path.as_str()));
        assert!(!updated.contains("codex-m365-copilot/catalog.json"));

        // Gọi lại lần 2 -> không ghi thừa.
        let changed_again =
            sync_codex_model_catalog_config(&hub, Some(&codex), "http://127.0.0.1:17841/v1")
                .expect("idempotent");
        assert!(!changed_again);

        // Nếu user trỏ sang file tùy chỉnh riêng -> giữ nguyên không ghi đè.
        let custom_cfg = r#"model_catalog_json = "/Users/x/custom-models.json"
openai_base_url = "http://127.0.0.1:17841/v1"
"#;
        fs::write(&cfg_path, custom_cfg).unwrap();
        let changed_custom =
            sync_codex_model_catalog_config(&hub, Some(&codex), "http://127.0.0.1:17841/v1")
                .expect("respect custom");
        assert!(!changed_custom);
        assert!(fs::read_to_string(&cfg_path)
            .unwrap()
            .contains("/Users/x/custom-models.json"));

        let _ = fs::remove_dir_all(hub.parent().unwrap());
    }

    #[test]
    fn handles_windows_escaped_paths_and_crlf_in_catalog_sync_and_restore() {
        let win_expected = r"C:\Users\huy\.codex-hub\catalog.json";
        let basic_line = r#"model_catalog_json = "C:\\Users\\huy\\.codex-hub\\catalog.json""#;
        let literal_line = r#"model_catalog_json = 'C:\Users\huy\.codex-hub\catalog.json'"#;
        assert_eq!(
            document::parse_assignment_value(basic_line, "model_catalog_json").as_deref(),
            Some(win_expected)
        );
        assert_eq!(
            document::parse_assignment_value(literal_line, "model_catalog_json").as_deref(),
            Some(win_expected)
        );

        let mut lines = vec![basic_line.to_string()];
        restore_top_level_key(
            &mut lines,
            "model_catalog_json",
            win_expected,
            &PreviousLine::default(),
        );
        assert!(lines.is_empty(), "phải gỡ đúng dòng Windows escaped");

        let (hub, codex) = temp_pair();
        fs::create_dir_all(&codex).unwrap();
        let cfg_path = codex.join("config.toml");
        let crlf_cfg = "model_catalog_json = \"C:\\\\Users\\\\huy\\\\.codex-m365-copilot\\\\catalog.json\"\r\nopenai_base_url = \"http://127.0.0.1:17841/v1\"\r\n";
        fs::write(&cfg_path, crlf_cfg).unwrap();

        let changed =
            sync_codex_model_catalog_config(&hub, Some(&codex), "http://127.0.0.1:17841/v1")
                .expect("sync crlf");
        assert!(changed);
        let updated = fs::read_to_string(&cfg_path).unwrap();
        assert!(updated.contains("\r\n"), "phải giữ nguyên CRLF");
        assert!(
            !sync_codex_model_catalog_config(&hub, Some(&codex), "http://127.0.0.1:17841/v1")
                .expect("idempotent crlf")
        );

        let _ = fs::remove_dir_all(hub.parent().unwrap());
    }
}
