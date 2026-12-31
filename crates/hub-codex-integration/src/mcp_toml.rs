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
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const MCP_META_FILE: &str = "mcp-meta.json";
const MAX_MCP_TOOL_RESULT_CHARS: usize = 24_000;
const MCP_HTTP_ACCEPT: &str = "application/json, text/event-stream";
/// Thời gian giữ ấm phiên MCP stdio để hỗ trợ server stateful (như `obscura mcp`).
const STDIO_SESSION_IDLE_TTL: Duration = Duration::from_secs(180);
pub const MCP_SECRET_MASK: &str = "••••••";

#[derive(Debug, Clone, PartialEq, Eq)]
struct StdioSessionSignature {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: BTreeMap<String, String>,
}

impl StdioSessionSignature {
    fn from_cfg(cfg: &McpServerConfig, command: &str) -> Self {
        Self {
            command: command.to_string(),
            args: cfg.args.clone(),
            cwd: cfg.cwd.clone(),
            env: cfg.env.clone(),
        }
    }
}

struct PersistentStdioSession {
    signature: StdioSessionSignature,
    child: Child,
    stdin: ChildStdin,
    reader: tokio::io::Lines<BufReader<ChildStdout>>,
    next_id: i64,
    last_used: Instant,
}

struct StdioSessionSlot {
    last_touched: std::sync::Mutex<Instant>,
    inner: tokio::sync::Mutex<Option<PersistentStdioSession>>,
}

impl StdioSessionSlot {
    fn new() -> Self {
        Self {
            last_touched: std::sync::Mutex::new(Instant::now()),
            inner: tokio::sync::Mutex::new(None),
        }
    }

    fn touch(&self) {
        if let Ok(mut ts) = self.last_touched.lock() {
            *ts = Instant::now();
        }
    }

    fn is_idle_expired(&self, ttl: Duration) -> bool {
        self.last_touched
            .lock()
            .map(|ts| ts.elapsed() >= ttl)
            .unwrap_or(false)
    }
}

fn stdio_session_pool() -> &'static std::sync::Mutex<HashMap<String, Arc<StdioSessionSlot>>> {
    static POOL: OnceLock<std::sync::Mutex<HashMap<String, Arc<StdioSessionSlot>>>> =
        OnceLock::new();
    POOL.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn sweep_idle_stdio_sessions() -> Vec<Arc<StdioSessionSlot>> {
    let mut expired = Vec::new();
    if let Ok(mut map) = stdio_session_pool().lock() {
        let keys: Vec<String> = map
            .iter()
            .filter(|(_, slot)| {
                slot.is_idle_expired(STDIO_SESSION_IDLE_TTL) && slot.inner.try_lock().is_ok()
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            if let Some(slot) = map.remove(&key) {
                expired.push(slot);
            }
        }
    }
    expired
}

fn evict_stdio_session_slot(server_name: &str) -> Option<Arc<StdioSessionSlot>> {
    let key = server_name.trim();
    if key.is_empty() {
        return None;
    }
    stdio_session_pool()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(key))
}

/// Đóng và thu hồi phiên MCP stdio đang giữ ấm của `server_name` (nếu có).
pub async fn shutdown_stdio_mcp_session(server_name: &str) {
    if let Some(slot) = evict_stdio_session_slot(server_name) {
        let mut guard = slot.inner.lock().await;
        if let Some(mut sess) = guard.take() {
            let _ = sess.child.kill().await;
            let _ = sess.child.wait().await;
        }
    }
}

/// Kiểm tra key môi trường/header có nhạy cảm (cần mask khi trả ra UI).
pub fn is_sensitive_mcp_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "auth",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// Mask các giá trị nhạy cảm trong map `env` / `headers` bằng `MCP_SECRET_MASK`.
pub fn mask_sensitive_map(map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    map.iter()
        .map(|(k, v)| {
            if is_sensitive_mcp_key(k) && !v.is_empty() {
                (k.clone(), MCP_SECRET_MASK.to_string())
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect()
}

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
    #[serde(default)]
    pub cwd: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub bearer_token_env_var: Option<String>,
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
pub struct McpToolSummary {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCachedInspect {
    pub ok: bool,
    pub server_info: Option<String>,
    #[serde(default)]
    pub tools: Vec<McpToolSummary>,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub checked_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInspectResult {
    pub ok: bool,
    pub server_name: String,
    pub transport: McpTransport,
    pub server_info: Option<String>,
    pub tools: Vec<String>,
    #[serde(default)]
    pub tool_details: Vec<McpToolSummary>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerPreview {
    pub name: String,
    pub transport: McpTransport,
    pub summary: String,
    pub already_installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpSource {
    pub source_id: String,
    pub label: String,
    pub path: String,
    pub servers: Vec<ExternalMcpServerPreview>,
}

/// Mô tả đầy đủ 1 tool khám phá từ MCP server qua `tools/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDescriptor {
    pub server_name: String,
    pub tool_name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpMetaStore {
    #[serde(default)]
    policies: BTreeMap<String, McpToolPolicy>,
    #[serde(default)]
    disabled_configs: BTreeMap<String, McpServerConfig>,
    #[serde(default)]
    last_inspects: BTreeMap<String, McpCachedInspect>,
}

fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Đọc cache kết quả inspect MCP đã lưu tại `mcp-meta.json`.
pub fn load_mcp_inspect_cache(hub_home: &Path) -> BTreeMap<String, McpCachedInspect> {
    load_meta(hub_home).last_inspects
}

/// Lưu kết quả inspect MCP vào `mcp-meta.json` để reload trang không bị mất danh sách tools.
pub fn save_mcp_inspect_cache(hub_home: &Path, result: &McpInspectResult) -> Result<(), HubError> {
    let mut meta = load_meta(hub_home);
    meta.last_inspects.insert(
        result.server_name.clone(),
        McpCachedInspect {
            ok: result.ok,
            server_info: result.server_info.clone(),
            tools: result.tool_details.clone(),
            error: result.error.clone(),
            latency_ms: result.latency_ms,
            checked_at_ms: unix_now_ms(),
        },
    );
    save_meta(hub_home, &meta)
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

    // Giữ nguyên giá trị secret cũ nếu UI gửi lại placeholder `MCP_SECRET_MASK`.
    if let Ok(existing_list) = list_mcp_servers(hub_home, codex_home_override) {
        if let Some(prev) = existing_list.into_iter().find(|s| s.name == cfg.name) {
            for (k, v) in cfg.env.iter_mut() {
                if v == MCP_SECRET_MASK {
                    if let Some(orig) = prev.env.get(k) {
                        *v = orig.clone();
                    }
                }
            }
            for (k, v) in cfg.headers.iter_mut() {
                if v == MCP_SECRET_MASK {
                    if let Some(orig) = prev.headers.get(k) {
                        *v = orig.clone();
                    }
                }
            }
        }
    }

    cfg.cwd = cfg
        .cwd
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    cfg.bearer_token_env_var = cfg
        .bearer_token_env_var
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
    // Loại bỏ phiên stdio cũ để lượt gọi kế tiếp dùng cấu hình mới (hoặc giải phóng RAM khi tắt).
    drop(evict_stdio_session_slot(&cfg.name));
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
    let _ = crate::mcp_oauth::logout_mcp_oauth(hub_home, &name);
    drop(evict_stdio_session_slot(&name));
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
        let bearer_token_env_var = val
            .get("bearer_token_env_var")
            .or_else(|| val.get("bearerTokenEnvVar"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let saved = upsert_mcp_server(
            hub_home,
            codex_home_override,
            McpServerConfig {
                name,
                enabled: true,
                transport,
                command,
                args,
                cwd: val
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                url,
                env,
                headers,
                bearer_token_env_var,
                policy: McpToolPolicy::Ask,
                timeout_sec: val.get("timeout").and_then(Value::as_u64),
                managed_by_hub: true,
            },
        )?;
        imported.push(saved);
    }
    Ok(imported)
}

fn external_source_defs(home_dir: &Path) -> Vec<(&'static str, &'static str, Vec<PathBuf>)> {
    let app_data = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir.join("AppData").join("Roaming"));
    let claude_desktop = if cfg!(target_os = "macos") {
        vec![home_dir
            .join("Library")
            .join("Application Support")
            .join("Claude")
            .join("claude_desktop_config.json")]
    } else if cfg!(target_os = "windows") {
        vec![app_data.join("Claude").join("claude_desktop_config.json")]
    } else {
        vec![home_dir
            .join(".config")
            .join("Claude")
            .join("claude_desktop_config.json")]
    };
    vec![
        (
            "antigravity",
            "Antigravity",
            vec![
                home_dir
                    .join(".gemini")
                    .join("config")
                    .join("mcp_config.json"),
                home_dir
                    .join(".gemini")
                    .join("antigravity")
                    .join("mcp_config.json"),
            ],
        ),
        ("claude-desktop", "Claude Desktop", claude_desktop),
        (
            "claude-code",
            "Claude Code",
            vec![home_dir.join(".claude.json")],
        ),
        (
            "cursor",
            "Cursor",
            vec![home_dir.join(".cursor").join("mcp.json")],
        ),
    ]
}

fn resolve_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn extract_external_servers_map(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("mcpServers")
        .or_else(|| val.get("servers"))
        .and_then(Value::as_object)
        .cloned()
}

/// Quét read-only các ứng dụng ngoài (Antigravity, Claude Desktop, Claude Code, Cursor) để gợi ý 1-click import.
pub fn detect_external_mcp_sources(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
) -> Vec<ExternalMcpSource> {
    let Some(home) = resolve_home_dir() else {
        return Vec::new();
    };
    detect_external_mcp_sources_in_home(hub_home, codex_home_override, &home)
}

fn detect_external_mcp_sources_in_home(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    home_dir: &Path,
) -> Vec<ExternalMcpSource> {
    let installed: BTreeSet<String> = list_mcp_servers(hub_home, codex_home_override)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.name)
        .collect();
    let mut out = Vec::new();

    for (source_id, label, paths) in external_source_defs(home_dir) {
        let Some(found_path) = paths.into_iter().find(|p| p.is_file()) else {
            continue;
        };
        let Some(map) = extract_external_servers_map(&found_path) else {
            continue;
        };
        let mut servers = Vec::new();
        for (raw_name, val) in map {
            let Ok(name) = validate_mcp_name(&raw_name) else {
                continue;
            };
            let command = val
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let url = val
                .get("url")
                .or_else(|| val.get("serverUrl"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if command.is_none() && url.is_none() {
                continue;
            }
            let (transport, summary) = if let (None, Some(u)) = (command, url) {
                (McpTransport::Http, u.to_string())
            } else {
                let args: Vec<&str> = val
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let mut parts = vec![command.unwrap_or("")];
                parts.extend(args);
                (McpTransport::Stdio, parts.join(" ").trim().to_string())
            };
            servers.push(ExternalMcpServerPreview {
                already_installed: installed.contains(&name),
                name,
                transport,
                summary,
            });
        }
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        if !servers.is_empty() {
            out.push(ExternalMcpSource {
                source_id: source_id.to_string(),
                label: label.to_string(),
                path: found_path.display().to_string(),
                servers,
            });
        }
    }
    out
}

/// Import trực tiếp MCP server từ file nguồn ngoài (giữ nguyên env/headers gốc mà không trả secret qua HTTP).
pub fn import_from_external_source(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    source_id: &str,
    selected_names: Option<&[String]>,
) -> Result<Vec<McpServerConfig>, HubError> {
    let home = resolve_home_dir().ok_or_else(|| {
        HubError::Internal("Không xác định được thư mục HOME của người dùng.".to_string())
    })?;
    import_from_external_source_in_home(
        hub_home,
        codex_home_override,
        &home,
        source_id,
        selected_names,
    )
}

fn import_from_external_source_in_home(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
    home_dir: &Path,
    source_id: &str,
    selected_names: Option<&[String]>,
) -> Result<Vec<McpServerConfig>, HubError> {
    let target_id = source_id.trim().to_ascii_lowercase();
    let (_, _, paths) = external_source_defs(home_dir)
        .into_iter()
        .find(|(id, _, _)| *id == target_id)
        .ok_or_else(|| {
            HubError::InvalidRequest(format!("Nguồn MCP '{source_id}' không hợp lệ."))
        })?;
    let found_path = paths.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        HubError::InvalidRequest(format!("Không tìm thấy file cấu hình của '{source_id}'."))
    })?;
    let map = extract_external_servers_map(&found_path).ok_or_else(|| {
        HubError::InvalidRequest(format!(
            "File cấu hình '{source_id}' không chứa object 'mcpServers'."
        ))
    })?;

    let filter_set: Option<BTreeSet<String>> = selected_names.map(|list| {
        list.iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    });
    let mut imported = Vec::new();
    for (raw_name, val) in map {
        let Ok(name) = validate_mcp_name(&raw_name) else {
            continue;
        };
        if let Some(ref set) = filter_set {
            if !set.contains(&name) {
                continue;
            }
        }
        let command = val
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let url = val
            .get("url")
            .or_else(|| val.get("serverUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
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
        let saved = upsert_mcp_server(
            hub_home,
            codex_home_override,
            McpServerConfig {
                name,
                enabled: val.get("enabled").and_then(Value::as_bool).unwrap_or(true)
                    && !val
                        .get("disabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                transport,
                command,
                args,
                cwd: val
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                url,
                env: extract_string_map(val.get("env")),
                headers: extract_string_map(val.get("headers")),
                bearer_token_env_var: val
                    .get("bearer_token_env_var")
                    .or_else(|| val.get("bearerTokenEnvVar"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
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
    test_mcp_server_with_hub_home(cfg, None).await
}

/// Kiểm tra kết nối thực tế tới 1 MCP server kèm `hub_home` để dùng/làm mới OAuth token nếu có.
pub async fn test_mcp_server_with_hub_home(
    cfg: &McpServerConfig,
    hub_home: Option<&Path>,
) -> McpInspectResult {
    let start = std::time::Instant::now();
    let res = match cfg.transport {
        McpTransport::Stdio => inspect_stdio_detailed(cfg).await,
        McpTransport::Http => inspect_http_detailed(cfg, hub_home).await,
    };
    let latency_ms = start.elapsed().as_millis() as u64;
    match res {
        Ok((server_info, tool_details)) => McpInspectResult {
            ok: true,
            server_name: cfg.name.clone(),
            transport: cfg.transport,
            server_info,
            tools: tool_details.iter().map(|t| t.name.clone()).collect(),
            tool_details,
            error: None,
            latency_ms,
        },
        Err(err) => McpInspectResult {
            ok: false,
            server_name: cfg.name.clone(),
            transport: cfg.transport,
            server_info: None,
            tools: Vec::new(),
            tool_details: Vec::new(),
            error: Some(err),
            latency_ms,
        },
    }
}

async fn inspect_stdio_detailed(
    cfg: &McpServerConfig,
) -> Result<(Option<String>, Vec<McpToolSummary>), String> {
    let descriptors = list_tools_stdio(cfg, cfg.timeout_sec.unwrap_or(5).clamp(2, 30)).await?;
    let details = descriptors
        .into_iter()
        .map(|d| McpToolSummary {
            name: d.tool_name,
            description: d.description,
        })
        .collect();
    Ok((None, details))
}

async fn inspect_http_detailed(
    cfg: &McpServerConfig,
    hub_home: Option<&Path>,
) -> Result<(Option<String>, Vec<McpToolSummary>), String> {
    let (info, descriptors) =
        list_tools_http_with_info(cfg, cfg.timeout_sec.unwrap_or(5).clamp(2, 30), hub_home).await?;
    let details = descriptors
        .into_iter()
        .map(|d| McpToolSummary {
            name: d.tool_name,
            description: d.description,
        })
        .collect();
    Ok((info, details))
}

/// Liệt kê đầy đủ schema tool (`name`, `description`, `inputSchema`) từ 1 MCP server.
pub async fn list_mcp_tools(cfg: &McpServerConfig) -> Result<Vec<McpToolDescriptor>, String> {
    list_mcp_tools_with_hub_home(cfg, 8, None).await
}

/// Liệt kê schema tool với timeout mặc định tùy chọn (khi `cfg.timeout_sec` chưa cấu hình).
pub async fn list_mcp_tools_with_timeout(
    cfg: &McpServerConfig,
    default_timeout_secs: u64,
) -> Result<Vec<McpToolDescriptor>, String> {
    list_mcp_tools_with_hub_home(cfg, default_timeout_secs, None).await
}

/// Liệt kê schema tool kèm `hub_home` để tự gắn/làm mới OAuth token cho HTTP MCP.
pub async fn list_mcp_tools_with_hub_home(
    cfg: &McpServerConfig,
    default_timeout_secs: u64,
    hub_home: Option<&Path>,
) -> Result<Vec<McpToolDescriptor>, String> {
    let effective_timeout = cfg.timeout_sec.unwrap_or(default_timeout_secs).clamp(2, 60);
    match cfg.transport {
        McpTransport::Stdio => list_tools_stdio(cfg, effective_timeout).await,
        McpTransport::Http => list_tools_http(cfg, effective_timeout, hub_home).await,
    }
}

/// Gọi 1 tool cụ thể trên MCP server qua JSON-RPC 2.0 `tools/call`.
pub async fn call_mcp_tool(
    cfg: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
) -> Result<String, String> {
    call_mcp_tool_with_options(cfg, tool_name, arguments, None, None).await
}

/// Gọi 1 tool MCP kèm tùy chọn lưu tự động dữ liệu nhị phân `image`/`audio` (base64)
/// ra `media_dir` để model nhận ngay đường dẫn tệp cục bộ (ví dụ gọi `telegram_send_photo`).
pub async fn call_mcp_tool_with_media_dir(
    cfg: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
    media_dir: Option<&Path>,
) -> Result<String, String> {
    call_mcp_tool_with_options(cfg, tool_name, arguments, media_dir, None).await
}

/// Gọi 1 tool MCP kèm `media_dir` và `hub_home` (để hỗ trợ OAuth token + auto-refresh trên 401).
pub async fn call_mcp_tool_with_options(
    cfg: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
    media_dir: Option<&Path>,
    hub_home: Option<&Path>,
) -> Result<String, String> {
    match cfg.transport {
        McpTransport::Stdio => call_tool_stdio(cfg, tool_name, arguments, media_dir).await,
        McpTransport::Http => call_tool_http(cfg, tool_name, arguments, media_dir, hub_home).await,
    }
}

fn parse_tool_descriptors(server_name: &str, val: &Value) -> Vec<McpToolDescriptor> {
    let mut out = Vec::new();
    if let Some(arr) = val.pointer("/result/tools").and_then(Value::as_array) {
        for t in arr {
            let Some(name) = t
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let description = t
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let input_schema = t
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            out.push(McpToolDescriptor {
                server_name: server_name.to_string(),
                tool_name: name.to_string(),
                description,
                input_schema,
            });
        }
    }
    out
}

fn approx_base64_bytes(b64: &str) -> usize {
    let compact_len = b64.chars().filter(|c| !c.is_ascii_whitespace()).count();
    let pad = b64
        .trim_end()
        .chars()
        .rev()
        .take(2)
        .filter(|&c| c == '=')
        .count();
    (compact_len * 3) / 4 - pad.min((compact_len * 3) / 4)
}

fn redact_large_binary_fields(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut next = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                if matches!(k.as_str(), "data" | "blob") {
                    if let Some(s) = v.as_str() {
                        if s.len() > 512 {
                            next.insert(
                                k.clone(),
                                Value::String(format!(
                                    "[đã lược ~{} bytes dữ liệu nhị phân]",
                                    approx_base64_bytes(s)
                                )),
                            );
                            continue;
                        }
                    }
                }
                next.insert(k.clone(), redact_large_binary_fields(v));
            }
            Value::Object(next)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_large_binary_fields).collect()),
        other => other.clone(),
    }
}

fn truncate_mcp_output(text: String, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars || max_chars < 240 {
        return text;
    }
    let budget = max_chars.saturating_sub(120);
    let head_len = ((budget as f32) * 0.35).round() as usize;
    let tail_len = budget.saturating_sub(head_len);
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(total.saturating_sub(tail_len)).collect();
    let omitted = total.saturating_sub(head.chars().count() + tail.chars().count());
    format!("{head}\n\n[... Đã lược bớt {omitted} ký tự kết quả MCP ở giữa ...]\n\n{tail}")
}

const MAX_MCP_MEDIA_BYTES: usize = 20 * 1024 * 1024;

fn ext_from_mime(mime: &str) -> &'static str {
    let clean = mime
        .split(';')
        .next()
        .unwrap_or(mime)
        .trim()
        .to_ascii_lowercase();
    match clean.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/mp4" | "audio/m4a" => "m4a",
        _ => "bin",
    }
}

fn try_save_mcp_media(
    media_dir: &Path,
    item_type: &str,
    mime: &str,
    b64: &str,
) -> Option<(PathBuf, usize)> {
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use base64::Engine;

    let compact: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    let est = approx_base64_bytes(&compact);
    if est == 0 || est > MAX_MCP_MEDIA_BYTES {
        return None;
    }
    let bytes = BASE64_STANDARD.decode(compact.as_bytes()).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_MCP_MEDIA_BYTES {
        return None;
    }
    hub_core::ensure_private_dir(media_dir).ok()?;
    let short_id = &uuid::Uuid::new_v4().simple().to_string()[..12];
    let ext = ext_from_mime(mime);
    let path = media_dir.join(format!("mcp-{item_type}-{short_id}.{ext}"));
    hub_core::atomic_write_private_file(&path, &bytes).ok()?;
    Some((path, bytes.len()))
}

#[cfg(test)]
fn format_tool_call_result(val: &Value) -> Result<String, String> {
    format_tool_call_result_with_media_dir(val, None)
}

fn format_tool_call_result_with_media_dir(
    val: &Value,
    media_dir: Option<&Path>,
) -> Result<String, String> {
    if let Some(err) = val.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| err.to_string());
        return Err(format!("MCP error: {msg}"));
    }
    let result = val.get("result").unwrap_or(val);
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = if let Some(content) = result.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in content {
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(item_type, "image" | "audio") {
                let mime = item
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                let b64 = item.get("data").and_then(Value::as_str).unwrap_or("");
                if let Some(dir) = media_dir {
                    if let Some((saved_path, size)) = try_save_mcp_media(dir, item_type, mime, b64)
                    {
                        parts.push(format!(
                            "[MCP {item_type}: mime={mime}, {size} bytes — đã lưu tệp cục bộ tại: {}]",
                            saved_path.display()
                        ));
                        continue;
                    }
                }
                let bytes = approx_base64_bytes(b64);
                parts.push(format!(
                    "[MCP {item_type}: mime={mime}, ~{bytes} bytes — đã lược dữ liệu nhị phân]"
                ));
            } else if item_type == "resource" {
                if let Some(res_text) = item.pointer("/resource/text").and_then(Value::as_str) {
                    parts.push(res_text.to_string());
                } else {
                    let uri = item
                        .pointer("/resource/uri")
                        .and_then(Value::as_str)
                        .unwrap_or("(không rõ)");
                    let mime = item
                        .pointer("/resource/mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("application/octet-stream");
                    let blob = item
                        .pointer("/resource/blob")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let bytes = approx_base64_bytes(blob);
                    parts.push(format!(
                        "[MCP resource: uri={uri}, mime={mime}, ~{bytes} bytes]"
                    ));
                }
            } else if let Some(t) = item.get("text").and_then(Value::as_str) {
                parts.push(t.to_string());
            } else {
                let redacted = redact_large_binary_fields(item);
                parts.push(
                    serde_json::to_string(&redacted).unwrap_or_else(|_| redacted.to_string()),
                );
            }
        }
        parts.join("\n")
    } else {
        let redacted = redact_large_binary_fields(result);
        serde_json::to_string_pretty(&redacted).unwrap_or_else(|_| redacted.to_string())
    };
    let text = truncate_mcp_output(text, MAX_MCP_TOOL_RESULT_CHARS);
    if is_error {
        Err(text)
    } else {
        Ok(text)
    }
}

fn parse_jsonrpc_http_body(
    content_type: &str,
    body: &str,
    expected_id: i64,
) -> Result<Value, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("Phản hồi MCP HTTP trống.".to_string());
    }
    let is_sse = content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
        || trimmed.starts_with("event:")
        || trimmed.starts_with("data:");
    if !is_sse {
        return serde_json::from_str::<Value>(trimmed)
            .map_err(|e| format!("Phản hồi MCP HTTP không phải JSON hợp lệ: {e}"));
    }

    let mut data_lines: Vec<&str> = Vec::new();
    let mut fallback: Option<Value> = None;

    let mut flush_event = |lines: &mut Vec<&str>| -> Option<Value> {
        if lines.is_empty() {
            return None;
        }
        let joined = lines.join("\n");
        lines.clear();
        let payload = joined.trim();
        if payload.is_empty() || payload == "[DONE]" {
            return None;
        }
        let val = serde_json::from_str::<Value>(payload).ok()?;
        if val.get("id").and_then(Value::as_i64) == Some(expected_id) {
            return Some(val);
        }
        if val.get("result").is_some() || val.get("error").is_some() {
            fallback = Some(val);
        }
        None
    };

    for line in body.lines() {
        let l = line.trim_end_matches('\r');
        if l.is_empty() {
            if let Some(matched) = flush_event(&mut data_lines) {
                return Ok(matched);
            }
            continue;
        }
        if let Some(rest) = l.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if let Some(matched) = flush_event(&mut data_lines) {
        return Ok(matched);
    }
    fallback.ok_or_else(|| {
        format!("Không tìm thấy JSON-RPC response id={expected_id} trong luồng SSE MCP HTTP.")
    })
}

async fn read_jsonrpc_by_id(
    reader: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: i64,
) -> Result<Value, String> {
    while let Some(line) = reader.next_line().await.map_err(|e| e.to_string())? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if val.get("id").and_then(Value::as_i64) == Some(expected_id) {
                return Ok(val);
            }
        }
    }
    Err(format!(
        "MCP stdio đóng luồng trước khi trả lời id={expected_id}."
    ))
}

async fn list_tools_stdio(
    cfg: &McpServerConfig,
    timeout_secs: u64,
) -> Result<Vec<McpToolDescriptor>, String> {
    let command = cfg
        .command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường command cho MCP stdio.".to_string())?;
    let mut cmd = Command::new(command);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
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

    let outcome = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "codex-hub-rs", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        stdin
            .write_all(format!("{init_req}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        let _ = read_jsonrpc_by_id(&mut reader, 1).await?;

        let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let _ = stdin.write_all(format!("{notif}\n").as_bytes()).await;
        let _ = stdin.flush().await;

        let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
        stdin
            .write_all(format!("{list_req}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        let list_val = read_jsonrpc_by_id(&mut reader, 2).await?;
        Ok::<_, String>(parse_tool_descriptors(&cfg.name, &list_val))
    })
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome.map_err(|_| format!("Timeout {timeout_secs}s chờ MCP stdio tools/list."))?
}

async fn spawn_stdio_session(
    cfg: &McpServerConfig,
    command: &str,
    timeout_secs: u64,
) -> Result<PersistentStdioSession, String> {
    let mut cmd = Command::new(command);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
    cmd.args(&cfg.args)
        .envs(&cfg.env)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(ref cwd) = cfg.cwd {
        let trimmed = cwd.trim();
        if !trimmed.is_empty() {
            cmd.current_dir(trimmed);
        }
    }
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

    let init_res = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "codex-hub-rs", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        stdin
            .write_all(format!("{init_req}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        let _ = read_jsonrpc_by_id(&mut reader, 1).await?;

        let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let _ = stdin.write_all(format!("{notif}\n").as_bytes()).await;
        let _ = stdin.flush().await;
        Ok::<_, String>(())
    })
    .await;

    match init_res {
        Ok(Ok(())) => Ok(PersistentStdioSession {
            signature: StdioSessionSignature::from_cfg(cfg, command),
            child,
            stdin,
            reader,
            next_id: 2,
            last_used: Instant::now(),
        }),
        Ok(Err(err)) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(err)
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(format!("Timeout {timeout_secs}s chờ MCP stdio initialize."))
        }
    }
}

async fn kill_and_reap_session(mut sess: PersistentStdioSession) {
    let _ = sess.child.kill().await;
    let _ = sess.child.wait().await;
}

async fn call_tool_stdio(
    cfg: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
    media_dir: Option<&Path>,
) -> Result<String, String> {
    let command = cfg
        .command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường command cho MCP stdio.".to_string())?;
    let timeout_secs = cfg.timeout_sec.unwrap_or(30).clamp(5, 120);

    // Dọn các phiên nhàn rỗi quá TTL để tránh giữ RAM dư thừa.
    for expired in sweep_idle_stdio_sessions() {
        if let Ok(mut guard) = expired.inner.try_lock() {
            if let Some(sess) = guard.take() {
                kill_and_reap_session(sess).await;
            }
        }
    }

    let slot = stdio_session_pool()
        .lock()
        .map_err(|_| "Khóa pool MCP stdio bị hỏng.".to_string())?
        .entry(cfg.name.clone())
        .or_insert_with(|| Arc::new(StdioSessionSlot::new()))
        .clone();
    slot.touch();

    let desired_sig = StdioSessionSignature::from_cfg(cfg, command);
    let mut guard = slot.inner.lock().await;

    // Kiểm tra session hiện có: nếu đổi cấu hình, quá TTL hoặc tiến trình đã thoát thì tạo mới.
    let needs_respawn = match guard.as_mut() {
        None => true,
        Some(sess) => {
            sess.signature != desired_sig
                || sess.last_used.elapsed() >= STDIO_SESSION_IDLE_TTL
                || !matches!(sess.child.try_wait(), Ok(None))
        }
    };
    if needs_respawn {
        if let Some(old) = guard.take() {
            kill_and_reap_session(old).await;
        }
        let fresh = spawn_stdio_session(cfg, command, timeout_secs.min(30)).await?;
        *guard = Some(fresh);
    }

    let Some(sess) = guard.as_mut() else {
        return Err("Không khởi tạo được phiên MCP stdio.".to_string());
    };
    let req_id = sess.next_id;
    sess.next_id += 1;
    let call_req = json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments
        }
    });

    let call_outcome = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        sess.stdin
            .write_all(format!("{call_req}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        sess.stdin.flush().await.map_err(|e| e.to_string())?;
        read_jsonrpc_by_id(&mut sess.reader, req_id).await
    })
    .await;

    match call_outcome {
        Ok(Ok(resp_val)) => {
            sess.last_used = Instant::now();
            slot.touch();
            format_tool_call_result_with_media_dir(&resp_val, media_dir)
        }
        Ok(Err(err)) => {
            if let Some(broken) = guard.take() {
                kill_and_reap_session(broken).await;
            }
            Err(err)
        }
        Err(_) => {
            if let Some(broken) = guard.take() {
                kill_and_reap_session(broken).await;
            }
            Err(format!("Timeout {timeout_secs}s chờ MCP stdio tools/call."))
        }
    }
}

enum HttpMcpError {
    Unauthorized,
    Other(String),
}

impl HttpMcpError {
    fn into_message(self) -> String {
        match self {
            Self::Unauthorized => {
                "HTTP 401 Unauthorized — vui lòng đăng nhập OAuth 2.0 hoặc kiểm tra bearer_token_env_var / header Authorization."
                    .to_string()
            }
            Self::Other(s) => s,
        }
    }
}

async fn init_http_mcp_session(
    client: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Result<(Option<String>, Option<String>), HttpMcpError> {
    let mut init_req = client
        .post(url)
        .header("Accept", MCP_HTTP_ACCEPT)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "codex-hub-rs", "version": env!("CARGO_PKG_VERSION") }
            }
        }));
    for (k, v) in headers {
        init_req = init_req.header(k, v);
    }
    let init_resp = init_req
        .send()
        .await
        .map_err(|e| HttpMcpError::Other(e.to_string()))?;
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let content_type = init_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if init_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(HttpMcpError::Unauthorized);
    }
    if !init_resp.status().is_success() {
        return Err(HttpMcpError::Other(format!("HTTP {}", init_resp.status())));
    }
    let init_body = init_resp.text().await.unwrap_or_default();
    let server_info = parse_jsonrpc_http_body(&content_type, &init_body, 1)
        .ok()
        .and_then(|v| {
            v.pointer("/result/serverInfo/name")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        });

    // Best-effort theo chuẩn Streamable HTTP MCP.
    let mut notif_req = client
        .post(url)
        .header("Accept", MCP_HTTP_ACCEPT)
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    for (k, v) in headers {
        notif_req = notif_req.header(k, v);
    }
    if let Some(sid) = &session_id {
        notif_req = notif_req.header("mcp-session-id", sid);
    }
    let _ = notif_req.send().await;

    Ok((session_id, server_info))
}

async fn list_tools_http(
    cfg: &McpServerConfig,
    timeout_secs: u64,
    hub_home: Option<&Path>,
) -> Result<Vec<McpToolDescriptor>, String> {
    let (_, tools) = list_tools_http_with_info(cfg, timeout_secs, hub_home).await?;
    Ok(tools)
}

async fn list_tools_http_once(
    client: &reqwest::Client,
    url: &str,
    server_name: &str,
    headers: &BTreeMap<String, String>,
) -> Result<(Option<String>, Vec<McpToolDescriptor>), HttpMcpError> {
    let (session_id, server_info) = init_http_mcp_session(client, url, headers).await?;

    let mut list_req = client
        .post(url)
        .header("Accept", MCP_HTTP_ACCEPT)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }));
    for (k, v) in headers {
        list_req = list_req.header(k, v);
    }
    if let Some(sid) = &session_id {
        list_req = list_req.header("mcp-session-id", sid);
    }
    let resp = list_req
        .send()
        .await
        .map_err(|e| HttpMcpError::Other(e.to_string()))?;
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(HttpMcpError::Unauthorized);
    }
    if !resp.status().is_success() {
        return Err(HttpMcpError::Other(format!("HTTP {}", resp.status())));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| HttpMcpError::Other(e.to_string()))?;
    let val = parse_jsonrpc_http_body(&content_type, &body, 2).map_err(HttpMcpError::Other)?;
    Ok((server_info, parse_tool_descriptors(server_name, &val)))
}

async fn list_tools_http_with_info(
    cfg: &McpServerConfig,
    timeout_secs: u64,
    hub_home: Option<&Path>,
) -> Result<(Option<String>, Vec<McpToolDescriptor>), String> {
    let url = cfg
        .url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường url cho MCP HTTP.".to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| e.to_string())?;

    let effective_hub_home = hub_home
        .map(PathBuf::from)
        .unwrap_or_else(hub_core::resolve_hub_home);
    let (mut headers, used_oauth) =
        crate::mcp_oauth::resolve_http_mcp_headers(&effective_hub_home, cfg).await;

    match list_tools_http_once(&client, url, &cfg.name, &headers).await {
        Ok(res) => Ok(res),
        Err(HttpMcpError::Unauthorized) if used_oauth => {
            let new_token =
                crate::mcp_oauth::refresh_mcp_oauth_token(&effective_hub_home, &cfg.name).await?;
            headers.insert("Authorization".to_string(), format!("Bearer {new_token}"));
            list_tools_http_once(&client, url, &cfg.name, &headers)
                .await
                .map_err(HttpMcpError::into_message)
        }
        Err(err) => Err(err.into_message()),
    }
}

async fn call_tool_http_once(
    client: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    tool_name: &str,
    arguments: Value,
    media_dir: Option<&Path>,
) -> Result<String, HttpMcpError> {
    let (session_id, _) = init_http_mcp_session(client, url, headers).await?;

    let mut call_req = client
        .post(url)
        .header("Accept", MCP_HTTP_ACCEPT)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments
            }
        }));
    for (k, v) in headers {
        call_req = call_req.header(k, v);
    }
    if let Some(sid) = &session_id {
        call_req = call_req.header("mcp-session-id", sid);
    }
    let resp = call_req
        .send()
        .await
        .map_err(|e| HttpMcpError::Other(e.to_string()))?;
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(HttpMcpError::Unauthorized);
    }
    if !resp.status().is_success() {
        return Err(HttpMcpError::Other(format!("HTTP {}", resp.status())));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| HttpMcpError::Other(e.to_string()))?;
    let val = parse_jsonrpc_http_body(&content_type, &body, 2).map_err(HttpMcpError::Other)?;
    format_tool_call_result_with_media_dir(&val, media_dir).map_err(HttpMcpError::Other)
}

async fn call_tool_http(
    cfg: &McpServerConfig,
    tool_name: &str,
    arguments: Value,
    media_dir: Option<&Path>,
    hub_home: Option<&Path>,
) -> Result<String, String> {
    let url = cfg
        .url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Thiếu trường url cho MCP HTTP.".to_string())?;
    let timeout_secs = cfg.timeout_sec.unwrap_or(30).clamp(5, 120);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| e.to_string())?;

    let effective_hub_home = hub_home
        .map(PathBuf::from)
        .unwrap_or_else(hub_core::resolve_hub_home);
    let (mut headers, used_oauth) =
        crate::mcp_oauth::resolve_http_mcp_headers(&effective_hub_home, cfg).await;

    match call_tool_http_once(
        &client,
        url,
        &headers,
        tool_name,
        arguments.clone(),
        media_dir,
    )
    .await
    {
        Ok(res) => Ok(res),
        Err(HttpMcpError::Unauthorized) if used_oauth => {
            let new_token =
                crate::mcp_oauth::refresh_mcp_oauth_token(&effective_hub_home, &cfg.name).await?;
            headers.insert("Authorization".to_string(), format!("Bearer {new_token}"));
            call_tool_http_once(&client, url, &headers, tool_name, arguments, media_dir)
                .await
                .map_err(HttpMcpError::into_message)
        }
        Err(err) => Err(err.into_message()),
    }
}

fn parse_single_server(lines: &[String], name: &str) -> McpServerConfig {
    let main_table = format!("mcp_servers.{name}");
    let env_table = format!("mcp_servers.{name}.env");
    let hdr_table = format!("mcp_servers.{name}.http_headers");

    let mut command = None;
    let mut args = Vec::new();
    let mut cwd = None;
    let mut url = None;
    let mut bearer_token_env_var = None;
    let mut timeout_sec = None;
    let mut managed_by_hub = false;

    if let Some((start, end)) = find_table_range(lines, &main_table) {
        for line in &lines[start + 1..end] {
            if line.contains("Managed by codex-hub-rs") {
                managed_by_hub = true;
            }
            if let Some(v) = parse_assignment_value(line, "command") {
                command = Some(v);
            } else if let Some(v) = parse_assignment_value(line, "cwd") {
                cwd = Some(v);
            } else if let Some(v) = parse_assignment_value(line, "url") {
                url = Some(v);
            } else if let Some(v) = parse_assignment_value(line, "bearer_token_env_var") {
                let trimmed = v.trim().to_string();
                if !trimmed.is_empty() {
                    bearer_token_env_var = Some(trimmed);
                }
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
        cwd,
        url,
        env,
        headers,
        bearer_token_env_var,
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
            if let Some(cwd) = cfg.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(format!(
                    "cwd = {}",
                    serde_json::to_string(cwd).unwrap_or_else(|_| "\"\"".into())
                ));
            }
        }
        McpTransport::Http => {
            if let Some(ref url) = cfg.url {
                lines.push(format!(
                    "url = {}",
                    serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into())
                ));
            }
            if let Some(env_var) = cfg
                .bearer_token_env_var
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                lines.push(format!(
                    "bearer_token_env_var = {}",
                    serde_json::to_string(env_var).unwrap_or_else(|_| "\"\"".into())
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

    #[test]
    fn formats_redacts_images_and_truncates_tool_results() {
        let big_b64 = "A".repeat(4_000);
        let img_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "content": [
                    { "type": "text", "text": "Ảnh đã chụp" },
                    { "type": "image", "mimeType": "image/png", "data": big_b64 },
                    { "type": "resource", "resource": { "uri": "file:///a.bin", "mimeType": "application/octet-stream", "blob": "BBBBBBBB" } }
                ]
            }
        });
        let formatted = format_tool_call_result(&img_resp).expect("ok");
        assert!(formatted.contains("Ảnh đã chụp"));
        assert!(formatted.contains("[MCP image: mime=image/png"));
        assert!(formatted.contains("[MCP resource: uri=file:///a.bin"));
        assert!(!formatted.contains(&"A".repeat(200)));

        // Khi có media_dir -> tự giải mã base64 và ghi tệp PNG thật ra đĩa.
        let media_tmp =
            std::env::temp_dir().join(format!("codex-hub-mcp-media-{}", Uuid::new_v4()));
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let save_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "content": [
                    { "type": "image", "mimeType": "image/png", "data": png_b64 }
                ]
            }
        });
        let saved_out =
            format_tool_call_result_with_media_dir(&save_resp, Some(&media_tmp)).expect("save ok");
        assert!(saved_out.contains("đã lưu tệp cục bộ tại:"));
        let saved_path = saved_out
            .split("đã lưu tệp cục bộ tại: ")
            .nth(1)
            .and_then(|s| s.strip_suffix(']'))
            .expect("path extracted");
        let saved_bytes = fs::read(saved_path).expect("saved file readable");
        assert!(saved_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(saved_path.ends_with(".png"));
        let _ = fs::remove_dir_all(&media_tmp);

        let err_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": { "isError": true, "content": [{ "type": "text", "text": "boom" }] }
        });
        assert_eq!(format_tool_call_result(&err_resp), Err("boom".to_string()));

        let rpc_err = json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": -32602, "message": "bad args" } });
        assert!(format_tool_call_result(&rpc_err)
            .unwrap_err()
            .contains("bad args"));

        let huge = format!(
            "{}{}{}",
            "H".repeat(5_000),
            "M".repeat(25_000),
            "T".repeat(5_000)
        );
        let huge_resp = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": { "content": [{ "type": "text", "text": huge }] }
        });
        let trunc = format_tool_call_result(&huge_resp).expect("trunc ok");
        assert!(trunc.chars().count() <= MAX_MCP_TOOL_RESULT_CHARS + 200);
        assert!(trunc.starts_with("HHH"));
        assert!(trunc.ends_with("TTT"));
        assert!(trunc.contains("Đã lược bớt"));
    }

    #[test]
    fn parses_json_and_sse_http_bodies() {
        let json_body = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ping"}]}}"#;
        let parsed = parse_jsonrpc_http_body("application/json", json_body, 2).expect("json");
        assert_eq!(parsed["result"]["tools"][0]["name"], "ping");

        let sse_body = concat!(
            "event: message\r\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"p\":1}}\r\n",
            "\r\n",
            "event: message\r\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"sse-ok\"}]}}\r\n",
            "\r\n"
        );
        let parsed_sse = parse_jsonrpc_http_body("text/event-stream", sse_body, 2).expect("sse");
        assert_eq!(parsed_sse["result"]["content"][0]["text"], "sse-ok");
    }

    #[tokio::test]
    async fn http_mcp_supports_sse_session_and_initialized_notification() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let seen = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
        let seen_srv = Arc::clone(&seen);

        let srv = tokio::spawn(async move {
            for _ in 0..6 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    break;
                };
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let accept = head
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("accept:"))
                    .unwrap_or("")
                    .to_string();
                let sid = head
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("mcp-session-id:"))
                    .unwrap_or("")
                    .to_string();
                let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let method = val
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Ok(mut g) = seen_srv.lock() {
                    g.push((method.clone(), accept, sid));
                }

                let (ct, resp_body) = match method.as_str() {
                    "initialize" => (
                        "application/json",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"mock-http"}}}"#.to_string(),
                    ),
                    "notifications/initialized" => ("text/plain", String::new()),
                    "tools/list" => (
                        "text/event-stream",
                        "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"echo\",\"description\":\"Echo text\",\"inputSchema\":{\"type\":\"object\",\"properties\":{\"msg\":{\"type\":\"string\"}}}}]}}\n\n".to_string(),
                    ),
                    "tools/call" => {
                        let msg = val
                            .pointer("/params/arguments/msg")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        (
                            "text/event-stream",
                            format!("event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"echo:{msg}\"}}]}}}}\n\n"),
                        )
                    }
                    _ => ("application/json", "{}".to_string()),
                };
                let status = if method == "notifications/initialized" {
                    "202 Accepted"
                } else {
                    "200 OK"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nMcp-Session-Id: sess-42\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });

        let cfg = McpServerConfig {
            name: "mockhttp".into(),
            enabled: true,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            cwd: None,
            url: Some(format!("http://{addr}/mcp")),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            policy: McpToolPolicy::Allow,
            timeout_sec: Some(5),
            managed_by_hub: true,
        };

        let tools = list_mcp_tools(&cfg).await.expect("list http tools");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].tool_name, "echo");

        let out = call_mcp_tool(&cfg, "echo", json!({ "msg": "xin-chao" }))
            .await
            .expect("call http tool");
        assert_eq!(out, "echo:xin-chao");

        srv.abort();
        let records = seen.lock().unwrap().clone();
        assert!(records
            .iter()
            .any(|(m, a, _)| m == "initialize" && a.contains("text/event-stream")));
        assert!(records
            .iter()
            .any(|(m, _, sid)| m == "notifications/initialized" && sid.contains("sess-42")));
        assert!(records
            .iter()
            .any(|(m, _, sid)| m == "tools/call" && sid.contains("sess-42")));
    }

    #[tokio::test]
    async fn stdio_mcp_roundtrip_with_node_mock_server() {
        let script = r#"
const readline = require('readline');
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', serverInfo: { name: 'node-mock' } } }) + '\n');
  } else if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'add', description: 'Add two numbers', inputSchema: { type: 'object', properties: { a: { type: 'number' }, b: { type: 'number' } } } }] } }) + '\n');
  } else if (msg.method === 'tools/call') {
    const sum = (msg.params.arguments.a || 0) + (msg.params.arguments.b || 0);
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: String(sum) }] } }) + '\n');
  }
});
"#;
        let cfg = McpServerConfig {
            name: "nodemock".into(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: Some("node".into()),
            args: vec!["-e".into(), script.into()],
            cwd: None,
            url: None,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            policy: McpToolPolicy::Allow,
            timeout_sec: Some(5),
            managed_by_hub: true,
        };

        let tools = list_mcp_tools(&cfg).await.expect("list stdio tools");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].tool_name, "add");
        let sum = call_mcp_tool(&cfg, "add", json!({ "a": 19, "b": 23 }))
            .await
            .expect("call stdio tool");
        assert_eq!(sum, "42");
    }

    #[test]
    fn preserves_masked_secrets_cwd_and_imports_from_external_sources() {
        let base = std::env::temp_dir().join(format!("codex-hub-mcp-ext-{}", Uuid::new_v4()));
        let hub = base.join("hub");
        let codex = base.join("codex");
        let fake_home = base.join("home");
        fs::create_dir_all(&codex).unwrap();
        fs::create_dir_all(fake_home.join(".cursor")).unwrap();
        fs::write(
            fake_home.join(".cursor").join("mcp.json"),
            r#"{"mcpServers":{"cursor-docs":{"command":"node","args":["s.js"],"cwd":"/tmp","env":{"API_KEY":"super-secret","MODE":"dev"}}}}"#,
        )
        .unwrap();

        let detected = detect_external_mcp_sources_in_home(&hub, Some(&codex), &fake_home);
        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].source_id, "cursor");
        assert_eq!(detected[0].servers[0].name, "cursor-docs");
        assert!(!detected[0].servers[0].already_installed);

        let imported = import_from_external_source_in_home(
            &hub,
            Some(&codex),
            &fake_home,
            "cursor",
            Some(&["cursor-docs".to_string()]),
        )
        .expect("import from cursor");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].cwd.as_deref(), Some("/tmp"));

        let masked_env = mask_sensitive_map(&imported[0].env);
        assert_eq!(
            masked_env.get("API_KEY").map(String::as_str),
            Some(MCP_SECRET_MASK)
        );
        assert_eq!(masked_env.get("MODE").map(String::as_str), Some("dev"));

        let mut updated = imported[0].clone();
        updated.env = masked_env;
        updated.env.insert("MODE".into(), "prod".into());
        let saved = upsert_mcp_server(&hub, Some(&codex), updated).expect("upsert masked");
        assert_eq!(
            saved.env.get("API_KEY").map(String::as_str),
            Some("super-secret")
        );
        assert_eq!(saved.env.get("MODE").map(String::as_str), Some("prod"));

        let detected2 = detect_external_mcp_sources_in_home(&hub, Some(&codex), &fake_home);
        assert!(detected2[0].servers[0].already_installed);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn bearer_token_env_var_roundtrips_through_toml() {
        let base =
            std::env::temp_dir().join(format!("codex-hub-mcp-bearer-toml-{}", Uuid::new_v4()));
        let hub = base.join("hub");
        let codex = base.join("codex");
        fs::create_dir_all(&codex).unwrap();

        let cfg = McpServerConfig {
            name: "trello".into(),
            enabled: true,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            cwd: None,
            url: Some("https://mcp.trello.com/v1".into()),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: Some("TRELLO_MCP_TOKEN".into()),
            policy: McpToolPolicy::Ask,
            timeout_sec: Some(15),
            managed_by_hub: true,
        };
        upsert_mcp_server(&hub, Some(&codex), cfg).expect("upsert trello");

        let raw_toml = fs::read_to_string(codex.join("config.toml")).unwrap();
        assert!(raw_toml.contains("bearer_token_env_var = \"TRELLO_MCP_TOKEN\""));

        let listed = list_mcp_servers(&hub, Some(&codex)).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].bearer_token_env_var.as_deref(),
            Some("TRELLO_MCP_TOKEN")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn stdio_session_pool_persists_state_and_respawns_on_config_change() {
        let script = r#"
const rl = require('readline').createInterface({ input: process.stdin });
let state = { value: null, pid: process.pid };
const mode = process.argv[1] || 'v1';
rl.on('line', (line) => {
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', serverInfo: { name: 'mock-stateful', version: mode } } }) + '\n');
  } else if (msg.method === 'tools/call') {
    const name = msg.params.name;
    const args = msg.params.arguments || {};
    if (name === 'set_state') {
      state.value = args.value;
      process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: JSON.stringify({ pid: state.pid, mode, value: state.value }) }] } }) + '\n');
    } else if (name === 'get_state') {
      process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: JSON.stringify({ pid: state.pid, mode, value: state.value }) }] } }) + '\n');
    }
  }
});
"#;
        let server_name = format!("mock_stateful_{}", Uuid::new_v4().simple());
        let cfg_v1 = McpServerConfig {
            name: server_name.clone(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: Some("node".into()),
            args: vec!["-e".into(), script.into(), "v1".into()],
            cwd: None,
            url: None,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            policy: McpToolPolicy::Allow,
            timeout_sec: Some(10),
            managed_by_hub: true,
        };

        let r1 = call_mcp_tool(&cfg_v1, "set_state", json!({ "value": "xin-chao" }))
            .await
            .expect("set_state");
        let v1: Value = serde_json::from_str(&r1).unwrap();
        assert_eq!(v1["value"], "xin-chao");
        assert_eq!(v1["mode"], "v1");

        let r2 = call_mcp_tool(&cfg_v1, "get_state", json!({}))
            .await
            .expect("get_state");
        let v2: Value = serde_json::from_str(&r2).unwrap();
        assert_eq!(
            v2["pid"], v1["pid"],
            "phải tái sử dụng cùng tiến trình stdio"
        );
        assert_eq!(v2["value"], "xin-chao", "phải giữ nguyên state giữa 2 call");

        // Đổi args -> signature khác -> phải tự respawn tiến trình mới sạch sẽ.
        let mut cfg_v2 = cfg_v1.clone();
        cfg_v2.args = vec!["-e".into(), script.into(), "v2".into()];
        let r3 = call_mcp_tool(&cfg_v2, "get_state", json!({}))
            .await
            .expect("get_state after change");
        let v3: Value = serde_json::from_str(&r3).unwrap();
        assert_ne!(
            v3["pid"], v1["pid"],
            "đổi cấu hình phải respawn tiến trình mới"
        );
        assert_eq!(v3["mode"], "v2");
        assert!(v3["value"].is_null());

        shutdown_stdio_mcp_session(&server_name).await;
    }
}
