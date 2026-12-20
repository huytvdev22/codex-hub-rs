//! Quản lý MCP Servers + TOML codec tương thích `~/.codex/config.toml` của Codex CLI.
//!
//! Hỗ trợ: CRUD, toggle (tạm tắt vẫn giữ cấu hình trong `mcp-meta.json` `0600`),
//! tool policy (`ask` | `allow` | `deny`), import JSON ngoài (Claude Desktop/Cursor/VS Code),
//! và `test_mcp_server` kiểm tra kết nối thực tế bằng JSON-RPC 2.0 `initialize` + `tools/list`.

use crate::document::{find_table_range, parse_assignment_value, TomlDocument};
use crate::resolve_codex_config_path;
use hub_core::{atomic_write_private_file, HubError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const MCP_META_FILE: &str = "mcp-meta.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum McpToolPolicy {
    #[default]
    Ask,
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub transport: McpTransport,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub policy: McpToolPolicy,
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub managed_by_hub: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInspectResult {
    pub ok: bool,
    pub server_name: String,
    pub transport: McpTransport,
    pub server_info: Option<String>,
    pub tools: Vec<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpMetaStore {
    #[serde(default)]
    policies: BTreeMap<String, McpToolPolicy>,
    #[serde(default)]
    disabled_configs: BTreeMap<String, McpServerConfig>,
}

fn meta_path(hub_home: &Path) -> PathBuf {
    hub_home.join(MCP_META_FILE)
}

fn load_meta(hub_home: &Path) -> McpMetaStore {
    let p = meta_path(hub_home);
    if !p.is_file() {
        return McpMetaStore::default();
    }
    fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_meta(hub_home: &Path, meta: &McpMetaStore) -> Result<(), HubError> {
    let bytes = serde_json::to_vec_pretty(meta)
        .map_err(|e| HubError::Internal(format!("Serialize mcp-meta.json lỗi: {e}")))?;
    atomic_write_private_file(&meta_path(hub_home), &bytes)
}

pub fn validate_mcp_name(raw: &str) -> Result<String, HubError> {
    let name = raw.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(HubError::InvalidRequest(format!(
            "Tên MCP server '{raw}' không hợp lệ (chỉ dùng a-z, A-Z, 0-9, '-', '_')."
        )));
    }
    Ok(name.to_string())
}

/// Liệt kê toàn bộ MCP server từ `~/.codex/config.toml` hợp nhất với `mcp-meta.json` (gồm server đang tạm tắt).
pub fn list_mcp_servers(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
) -> Result<Vec<McpServerConfig>, HubError> {
    let config_path = resolve_codex_config_path(codex_home_override);
    let content = if config_path.is_file() {
        fs::read_to_string(&config_path)?
    } else {
        String::new()
    };
    let meta = load_meta(hub_home);
    let doc = TomlDocument::parse(&content);

    let mut names = BTreeSet::new();
    for line in &doc.lines {
        if let Some(table) = crate::document::parse_table_header(line) {
            if let Some(rest) = table.strip_prefix("mcp_servers.") {
                let server_name = rest.split('.').next().unwrap_or("").trim();
                if !server_name.is_empty() {
                    names.insert(server_name.to_string());
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for name in names {
        let mut cfg = parse_single_server(&doc.lines, &name);
        cfg.enabled = true;
        if let Some(&pol) = meta.policies.get(&name) {
            cfg.policy = pol;
        }
        seen.insert(name);
        out.push(cfg);
    }

    for (name, mut disabled) in meta.disabled_configs {
        if !seen.contains(&name) {
            disabled.enabled = false;
            if let Some(&pol) = meta.policies.get(&name) {
                disabled.policy = pol;
            }
            out.push(disabled);
        }
    }

    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Tạo mới hoặc cập nhật MCP server (khi `enabled == false` sẽ gỡ khỏi `config.toml` nhưng giữ trong `mcp-meta.json`).
pub fn upsert_mcp_server(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    mut cfg: McpServerConfig,
) -> Result<McpServerConfig, HubError> {
    cfg.name = validate_mcp_name(&cfg.name)?;
    let mut meta = load_meta(hub_home);
    meta.policies.insert(cfg.name.clone(), cfg.policy);

    let config_path = resolve_codex_config_path(codex_home_override);
    let content = if config_path.is_file() {
        fs::read_to_string(&config_path)?
    } else {
        String::new()
    };
    let mut doc = TomlDocument::parse(&content);
    strip_mcp_server_tables(&mut doc.lines, &cfg.name);

    if cfg.enabled {
        meta.disabled_configs.remove(&cfg.name);
        append_mcp_server_tables(&mut doc.lines, &cfg);
    } else {
        meta.disabled_configs.insert(cfg.name.clone(), cfg.clone());
    }

    save_meta(hub_home, &meta)?;
    if !doc.lines.is_empty() || config_path.is_file() {
        doc.trailing_newline = true;
        atomic_write_private_file(&config_path, doc.render().as_bytes())?;
    }
    Ok(cfg)
}

/// Xóa hoàn toàn MCP server khỏi cả `config.toml` và `mcp-meta.json`.
pub fn delete_mcp_server(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    raw_name: &str,
) -> Result<bool, HubError> {
    let name = validate_mcp_name(raw_name)?;
    let mut meta = load_meta(hub_home);
    let removed_meta = meta.disabled_configs.remove(&name).is_some();
    meta.policies.remove(&name);
    save_meta(hub_home, &meta)?;

    let config_path = resolve_codex_config_path(codex_home_override);
    let mut removed_toml = false;
    if config_path.is_file() {
        let content = fs::read_to_string(&config_path)?;
        let mut doc = TomlDocument::parse(&content);
        removed_toml = strip_mcp_server_tables(&mut doc.lines, &name);
        if removed_toml {
            doc.trailing_newline = true;
            atomic_write_private_file(&config_path, doc.render().as_bytes())?;
        }
    }
    Ok(removed_meta || removed_toml)
}

/// Bật/tắt MCP server mà vẫn bảo toàn cấu hình cũ.
pub fn toggle_mcp_server(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    raw_name: &str,
    enabled: bool,
) -> Result<McpServerConfig, HubError> {
    let name = validate_mcp_name(raw_name)?;
    let list = list_mcp_servers(hub_home, codex_home_override)?;
    let Some(mut target) = list.into_iter().find(|s| s.name == name) else {
        return Err(HubError::InvalidRequest(format!(
            "Không tìm thấy MCP server '{name}'."
        )));
    };
    target.enabled = enabled;
    upsert_mcp_server(hub_home, codex_home_override, target)
}

/// Cập nhật policy (`ask` | `allow` | `deny`) cho một MCP server.
pub fn set_mcp_policy(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    raw_name: &str,
    policy: McpToolPolicy,
) -> Result<McpServerConfig, HubError> {
    let name = validate_mcp_name(raw_name)?;
    let list = list_mcp_servers(hub_home, codex_home_override)?;
    let Some(mut target) = list.into_iter().find(|s| s.name == name) else {
        return Err(HubError::InvalidRequest(format!(
            "Không tìm thấy MCP server '{name}'."
        )));
    };
    target.policy = policy;
    let mut meta = load_meta(hub_home);
    meta.policies.insert(name.clone(), policy);
    if let Some(d) = meta.disabled_configs.get_mut(&name) {
        d.policy = policy;
    }
    save_meta(hub_home, &meta)?;
    Ok(target)
}

/// Nhập nhiều MCP server từ JSON chuẩn `{"mcpServers": { ... }}` (Claude Desktop / Cursor / VS Code).
pub fn import_external_mcp_json(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    raw_json: &str,
) -> Result<Vec<McpServerConfig>, HubError> {
    let parsed: Value = serde_json::from_str(raw_json)
        .map_err(|e| HubError::InvalidRequest(format!("JSON import MCP không hợp lệ: {e}")))?;
    let map = parsed
        .get("mcpServers")
        .or_else(|| parsed.get("servers"))
        .or_else(|| parsed.as_object().map(|_| &parsed))
        .and_then(Value::as_object)
        .ok_or_else(|| {
            HubError::InvalidRequest("Không tìm thấy object 'mcpServers' trong JSON.".to_string())
        })?;

    let mut imported = Vec::new();
    for (raw_name, val) in map {
        let Ok(name) = validate_mcp_name(raw_name) else {
            continue;
        };
        let command = val
            .get("command")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let url = val
            .get("url")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if command.is_none() && url.is_none() {
            continue;
        }
        let transport = if url.is_some() && command.is_none() {
            McpTransport::Http
        } else {
            McpTransport::Stdio
        };
        let args = val
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let env = extract_string_map(val.get("env"));
        let headers = extract_string_map(val.get("headers"));
        let saved = upsert_mcp_server(
            hub_home,
            codex_home_override,
            McpServerConfig {
                name,
                enabled: true,
                transport,
                command,
                args,
                url,
                env,
                headers,
                policy: McpToolPolicy::Ask,
                timeout_sec: val.get("timeout").and_then(Value::as_u64),
                managed_by_hub: true,
            },
        )?;
        imported.push(saved);
    }
    Ok(imported)
}

/// Kiểm tra kết nối thực tế tới 1 MCP server qua JSON-RPC 2.0 `initialize` + `tools/list` (timeout 5s).
pub async fn test_mcp_server(cfg: &McpServerConfig) -> McpInspectResult {
    let start = std::time::Instant::now();
    let res = match cfg.transport {
        McpTransport::Stdio => inspect_stdio(cfg).await,
        McpTransport::Http => inspect_http(cfg).await,
    };
    let latency_ms = start.elapsed().as_millis() as u64;
    match res {
        Ok((server_info, tools)) => McpInspectResult {
            ok: true,
            server_name: cfg.name.clone(),
            transport: cfg.transport,
            server_info,
            tools,
            error: None,
            latency_ms,
        },
        Err(err) => McpInspectResult {
            ok: false,
            server_name: cfg.name.clone(),
            transport: cfg.transport,
            server_info: None,
            tools: Vec::new(),
            error: Some(err),
            latency_ms,
        },
    }
}

async fn inspect_stdio(cfg: &McpServerConfig) -> Result<(Option<String>, Vec<String>), String> {
    let command = cfg
        .command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường command cho MCP stdio.".to_string())?;
    let mut cmd = Command::new(command);
    cmd.args(&cfg.args)
        .envs(&cfg.env)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Không chạy được '{command}': {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Không mở được stdin MCP".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Không mở được stdout MCP".to_string())?;
    let mut reader = BufReader::new(stdout).lines();

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "codex-hub-rs", "version": "1.0.0" }
        }
    });
    let line = format!("{init_req}\n");
    let outcome = tokio::time::timeout(Duration::from_secs(5), async {
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        let init_line = reader
            .next_line()
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "MCP đóng stdout trước khi phản hồi initialize.".to_string())?;
        let init_json: Value = serde_json::from_str(&init_line)
            .map_err(|e| format!("Phản hồi initialize không phải JSON: {e}"))?;
        let info = init_json
            .pointer("/result/serverInfo/name")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);

        let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
        let list_line = format!("{list_req}\n");
        stdin
            .write_all(list_line.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;

        let mut tools = Vec::new();
        if let Ok(Some(resp_line)) = reader.next_line().await {
            if let Ok(val) = serde_json::from_str::<Value>(&resp_line) {
                if let Some(arr) = val.pointer("/result/tools").and_then(Value::as_array) {
                    for t in arr {
                        if let Some(name) = t.get("name").and_then(Value::as_str) {
                            tools.push(name.to_string());
                        }
                    }
                }
            }
        }
        Ok::<_, String>((info, tools))
    })
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome.map_err(|_| "Timeout 5s chờ MCP stdio phản hồi.".to_string())?
}

async fn inspect_http(cfg: &McpServerConfig) -> Result<(Option<String>, Vec<String>), String> {
    let url = cfg
        .url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường url cho MCP HTTP.".to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(url).json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "codex-hub-rs", "version": "1.0.0" }
        }
    }));
    for (k, v) in &cfg.headers {
        req = req.header(k, v);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let val: Value = resp.json().await.map_err(|e| e.to_string())?;
    let info = val
        .pointer("/result/serverInfo/name")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    Ok((info, Vec::new()))
}

fn parse_single_server(lines: &[String], name: &str) -> McpServerConfig {
    let main_table = format!("mcp_servers.{name}");
    let env_table = format!("mcp_servers.{name}.env");
    let hdr_table = format!("mcp_servers.{name}.http_headers");

    let mut command = None;
    let mut args = Vec::new();
    let mut url = None;
    let mut timeout_sec = None;
    let mut managed_by_hub = false;

    if let Some((start, end)) = find_table_range(lines, &main_table) {
        for line in &lines[start + 1..end] {
            if line.contains("Managed by codex-hub-rs") {
                managed_by_hub = true;
            }
            if let Some(v) = parse_assignment_value(line, "command") {
                command = Some(v);
            } else if let Some(v) = parse_assignment_value(line, "url") {
                url = Some(v);
            } else if let Some(v) = parse_assignment_value(line, "startup_timeout_sec") {
                timeout_sec = v.parse::<u64>().ok();
            } else if let Some(v) = parse_assignment_value(line, "args") {
                args = parse_toml_string_array(&v);
            }
        }
    }

    let env = parse_kv_table(lines, &env_table);
    let headers = parse_kv_table(lines, &hdr_table);
    let transport = if url.is_some() && command.is_none() {
        McpTransport::Http
    } else {
        McpTransport::Stdio
    };

    McpServerConfig {
        name: name.to_string(),
        enabled: true,
        transport,
        command,
        args,
        url,
        env,
        headers,
        policy: McpToolPolicy::Ask,
        timeout_sec,
        managed_by_hub,
    }
}

fn parse_kv_table(lines: &[String], table_name: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some((start, end)) = find_table_range(lines, table_name) else {
        return map;
    };
    for line in &lines[start + 1..end] {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().trim_matches('"').trim_matches('\'').to_string();
            let val = parse_assignment_value(line, k.trim())
                .unwrap_or_else(|| v.trim().trim_matches('"').trim_matches('\'').to_string());
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn parse_toml_string_array(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quote = None::<char>;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_quote == Some('"') && ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
                items.push(std::mem::take(&mut cur));
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        }
    }
    items
}

fn strip_mcp_server_tables(lines: &mut Vec<String>, name: &str) -> bool {
    let prefix = format!("mcp_servers.{name}");
    let mut removed = false;
    loop {
        let pos = lines.iter().position(|l| {
            crate::document::parse_table_header(l)
                .is_some_and(|t| t == prefix || t.starts_with(&format!("{prefix}.")))
        });
        let Some(start) = pos else {
            break;
        };
        let mut end = lines.len();
        for (idx, l) in lines.iter().enumerate().skip(start + 1) {
            let t = l.trim();
            if t.starts_with('[') && t.contains(']') {
                end = idx;
                break;
            }
        }
        let mut rm_start = start;
        if rm_start > 0 && lines[rm_start - 1].trim().is_empty() && end == lines.len() {
            rm_start -= 1;
        }
        lines.drain(rm_start..end);
        removed = true;
    }
    removed
}

fn append_mcp_server_tables(lines: &mut Vec<String>, cfg: &McpServerConfig) {
    if !lines.is_empty() && !lines.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
        lines.push(String::new());
    }
    lines.push(format!("[mcp_servers.{}]", cfg.name));
    if cfg.managed_by_hub {
        lines.push("# Managed by codex-hub-rs".to_string());
    }
    match cfg.transport {
        McpTransport::Stdio => {
            if let Some(ref cmd) = cfg.command {
                lines.push(format!(
                    "command = {}",
                    serde_json::to_string(cmd).unwrap_or_else(|_| "\"\"".into())
                ));
            }
            if !cfg.args.is_empty() {
                let rendered: Vec<String> = cfg
                    .args
                    .iter()
                    .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "\"\"".into()))
                    .collect();
                lines.push(format!("args = [{}]", rendered.join(", ")));
            }
        }
        McpTransport::Http => {
            if let Some(ref url) = cfg.url {
                lines.push(format!(
                    "url = {}",
                    serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into())
                ));
            }
        }
    }
    if let Some(t) = cfg.timeout_sec {
        lines.push(format!("startup_timeout_sec = {t}"));
    }
    if !cfg.env.is_empty() {
        lines.push(String::new());
        lines.push(format!("[mcp_servers.{}.env]", cfg.name));
        for (k, v) in &cfg.env {
            lines.push(format!(
                "{k} = {}",
                serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into())
            ));
        }
    }
    if !cfg.headers.is_empty() {
        lines.push(String::new());
        lines.push(format!("[mcp_servers.{}.http_headers]", cfg.name));
        for (k, v) in &cfg.headers {
            lines.push(format!(
                "{k} = {}",
                serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into())
            ));
        }
    }
}

fn extract_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn mcp_crud_toggle_policy_and_import_preserve_user_config() {
        let base = std::env::temp_dir().join(format!("codex-hub-mcp-{}", Uuid::new_v4()));
        let hub = base.join("hub");
        let codex = base.join("codex");
        fs::create_dir_all(&codex).unwrap();
        let cfg_path = codex.join("config.toml");
        fs::write(&cfg_path, "# Keep user header\nmodel = \"o3\"\n").unwrap();

        let imported = import_external_mcp_json(
            &hub,
            Some(&codex),
            r#"{"mcpServers":{"demo":{"command":"node","args":["index.js"],"env":{"API_KEY":"x"}}}}"#,
        )
        .expect("import");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].name, "demo");

        let toggled_off = toggle_mcp_server(&hub, Some(&codex), "demo", false).expect("disable");
        assert!(!toggled_off.enabled);
        let text_off = fs::read_to_string(&cfg_path).unwrap();
        assert!(!text_off.contains("[mcp_servers.demo]"));
        assert!(text_off.contains("# Keep user header"));

        let listed_off = list_mcp_servers(&hub, Some(&codex)).expect("list off");
        assert_eq!(listed_off.len(), 1);
        assert!(!listed_off[0].enabled);

        let pol = set_mcp_policy(&hub, Some(&codex), "demo", McpToolPolicy::Allow).expect("policy");
        assert_eq!(pol.policy, McpToolPolicy::Allow);

        let toggled_on = toggle_mcp_server(&hub, Some(&codex), "demo", true).expect("enable");
        assert!(toggled_on.enabled);
        assert_eq!(toggled_on.policy, McpToolPolicy::Allow);
        let text_on = fs::read_to_string(&cfg_path).unwrap();
        assert!(text_on.contains("[mcp_servers.demo]"));
        assert!(text_on.contains("args = [\"index.js\"]"));
        assert!(text_on.contains("# Keep user header"));

        assert!(delete_mcp_server(&hub, Some(&codex), "demo").expect("delete"));
        assert!(list_mcp_servers(&hub, Some(&codex)).unwrap().is_empty());

        let _ = fs::remove_dir_all(&base);
    }
}
