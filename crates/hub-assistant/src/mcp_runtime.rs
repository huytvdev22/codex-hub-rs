//! Runtime MCP gọn nhẹ in-process cho `hub-assistant` (JSON-RPC 2.0 `tools/list` & `tools/call`).

use futures_util::future::join_all;
use hub_codex_integration::{
    call_mcp_tool, list_mcp_servers, list_mcp_tools_with_timeout, resolve_codex_config_path,
    McpServerConfig, McpToolPolicy,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Giới hạn số tool tối đa bơm vào 1 turn Web AI để giữ prompt gọn.
pub const MAX_MCP_TOOLS_PER_TURN: usize = 64;
/// Timeout mặc định gọn khi discovery `tools/list` cho Assistant.
pub const MCP_DISCOVERY_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStamp {
    pub exists: bool,
    pub len: u64,
    pub mtime_nanos: u128,
}

/// Dấu vân tay cấu hình MCP (`mcp-meta.json` và `~/.codex/config.toml`) để tự hủy cache khi sửa file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConfigFingerprint {
    pub mcp_meta: FileStamp,
    pub codex_config: FileStamp,
}

fn file_stamp(path: &Path) -> FileStamp {
    match fs::metadata(path) {
        Ok(meta) => {
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            FileStamp {
                exists: true,
                len: meta.len(),
                mtime_nanos,
            }
        }
        Err(_) => FileStamp {
            exists: false,
            len: 0,
            mtime_nanos: 0,
        },
    }
}

pub fn compute_mcp_config_fingerprint(hub_home: &Path) -> McpConfigFingerprint {
    let codex_cfg = resolve_codex_config_path(None);
    McpConfigFingerprint {
        mcp_meta: file_stamp(&hub_home.join("mcp-meta.json")),
        codex_config: file_stamp(&codex_cfg),
    }
}

/// Nhà cung cấp công cụ nội bộ (in-process) gắn trực tiếp vào từng phiên chat của `hub-assistant`
/// (ví dụ `assistant_telegram` của `hub-telegram` gắn chặt với `bot_token`, `chat_id`, `topic_id`).
#[async_trait::async_trait]
pub trait BuiltinToolProvider: Send + Sync {
    /// Tên server đại diện hiển thị trong `[MCP KHẢ DỤNG]`.
    fn server_name(&self) -> &str;
    /// Danh sách schema tool (định dạng OpenAI function tool JSON).
    fn tool_schemas(&self) -> Vec<Value>;
    /// Danh sách tên MCP server bên ngoài sẽ bị che (shadow) khi provider này hoạt động.
    fn shadowed_mcp_servers(&self) -> Vec<String> {
        Vec::new()
    }
    /// Thực thi tool nếu `wire_name` thuộc provider này. Trả `None` để rơi về MCP bên ngoài.
    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>>;
}

#[derive(Debug, Clone)]
pub struct McpToolBinding {
    pub server: McpServerConfig,
    pub tool_name: String,
    pub description: String,
}

#[derive(Debug, Clone, Default)]
pub struct McpToolCatalog {
    pub tools_json: Vec<Value>,
    pub bindings: BTreeMap<String, McpToolBinding>,
    pub active_servers: Vec<String>,
}

impl McpToolCatalog {
    pub fn is_empty(&self) -> bool {
        self.tools_json.is_empty()
    }

    /// Gộp bộ công cụ nội bộ lên đầu catalog và che (shadow) các MCP server bên ngoài trùng vai trò.
    pub fn with_builtin_tools(&self, builtin: &dyn BuiltinToolProvider) -> McpToolCatalog {
        let shadowed: std::collections::BTreeSet<String> = builtin
            .shadowed_mcp_servers()
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let mut out = McpToolCatalog::default();
        let mut seen_names = std::collections::BTreeSet::new();

        let builtin_schemas = builtin.tool_schemas();
        let mut added_builtin = false;
        for schema in builtin_schemas {
            if out.tools_json.len() >= MAX_MCP_TOOLS_PER_TURN {
                break;
            }
            let Some(name) = schema
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if seen_names.insert(name.to_string()) {
                out.tools_json.push(schema);
                added_builtin = true;
            }
        }
        if added_builtin {
            let srv_name = builtin.server_name().trim();
            if !srv_name.is_empty() {
                out.active_servers.push(srv_name.to_string());
            }
        }

        let mut kept_servers = std::collections::BTreeSet::new();
        for tool in &self.tools_json {
            if out.tools_json.len() >= MAX_MCP_TOOLS_PER_TURN {
                break;
            }
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(binding) = self.bindings.get(name) else {
                continue;
            };
            let srv_lower = binding.server.name.trim().to_ascii_lowercase();
            if shadowed.contains(&srv_lower) {
                continue;
            }
            if seen_names.insert(name.to_string()) {
                kept_servers.insert(srv_lower);
                out.tools_json.push(tool.clone());
                out.bindings.insert(name.to_string(), binding.clone());
            }
        }

        for srv in &self.active_servers {
            let srv_lower = srv.trim().to_ascii_lowercase();
            if shadowed.contains(&srv_lower) {
                continue;
            }
            if kept_servers.contains(&srv_lower)
                && !out
                    .active_servers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(srv))
            {
                out.active_servers.push(srv.clone());
            }
        }

        out
    }

    /// Trả khối tóm tắt siêu gọn (không lặp lại toàn bộ 64 tool vì `WebPromptCompiler` đã xuất `[CÔNG CỤ KHẢ DỤNG]`).
    pub fn build_instruction_block(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        Some(format!(
            "[MCP KHẢ DỤNG]\nĐã kết nối trực tiếp {} công cụ MCP từ: {}. Chỉ gọi đúng tên công cụ đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]` (phiên này không bật công cụ chạy shell hay sửa file cục bộ).",
            self.tools_json.len(),
            self.active_servers.join(", ")
        ))
    }
}

fn sanitize_identifier(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn make_wire_tool_name(server_name: &str, tool_name: &str) -> String {
    format!(
        "mcp__{}__{}",
        sanitize_identifier(server_name.trim()),
        sanitize_identifier(tool_name.trim())
    )
}

/// Khám phá song song `tools/list` từ các MCP server đang bật trong `~/.codex/config.toml`
/// và giữ nguyên thứ tự xác định để prompt ổn định (tối ưu cache).
pub async fn discover_enabled_mcp_tools(hub_home: &Path) -> McpToolCatalog {
    discover_enabled_mcp_tools_with_codex_home(hub_home, None).await
}

pub async fn discover_enabled_mcp_tools_with_codex_home(
    hub_home: &Path,
    codex_home_override: Option<&Path>,
) -> McpToolCatalog {
    let Ok(servers) = list_mcp_servers(hub_home, codex_home_override) else {
        return McpToolCatalog::default();
    };
    let candidates: Vec<McpServerConfig> = servers
        .into_iter()
        .filter(|srv| srv.enabled && srv.policy != McpToolPolicy::Deny)
        .collect();
    if candidates.is_empty() {
        return McpToolCatalog::default();
    }

    let futs = candidates.into_iter().map(|srv| async move {
        let tools = list_mcp_tools_with_timeout(&srv, MCP_DISCOVERY_TIMEOUT_SECS)
            .await
            .unwrap_or_default();
        (srv, tools)
    });
    let results = join_all(futs).await;

    let mut catalog = McpToolCatalog::default();
    for (srv, tools) in results {
        if catalog.tools_json.len() >= MAX_MCP_TOOLS_PER_TURN {
            break;
        }
        if tools.is_empty() {
            continue;
        }
        let mut added_for_server = false;
        for t in tools {
            if catalog.tools_json.len() >= MAX_MCP_TOOLS_PER_TURN {
                break;
            }
            let wire_name = make_wire_tool_name(&srv.name, &t.tool_name);
            if catalog.bindings.contains_key(&wire_name) {
                continue;
            }
            catalog.tools_json.push(json!({
                "type": "function",
                "name": wire_name,
                "description": t.description,
                "parameters": t.input_schema,
            }));
            catalog.bindings.insert(
                wire_name,
                McpToolBinding {
                    server: srv.clone(),
                    tool_name: t.tool_name,
                    description: t.description,
                },
            );
            added_for_server = true;
        }
        if added_for_server {
            catalog.active_servers.push(srv.name);
        }
    }

    catalog
}

/// Thực thi 1 tool call từ Web AI qua đúng MCP server tương ứng, có kiểm tra policy tường minh.
pub async fn execute_mcp_tool(
    catalog: &McpToolCatalog,
    wire_name: &str,
    arguments: Value,
    security_full_access: bool,
) -> Result<String, String> {
    let trimmed = wire_name.trim();
    let normalized_name = trimmed.strip_prefix("functions.").unwrap_or(trimmed);
    let Some(binding) = catalog.bindings.get(normalized_name) else {
        return Err(format!(
            "Công cụ `{wire_name}` không tồn tại trong danh sách MCP đang bật (phiên trợ lý không hỗ trợ shell cục bộ)."
        ));
    };
    match binding.server.policy {
        McpToolPolicy::Deny => {
            return Err(format!(
                "MCP server `{}` đang ở policy `deny`, không được phép gọi `{}`.",
                binding.server.name, binding.tool_name
            ));
        }
        McpToolPolicy::Ask if !security_full_access => {
            return Err(format!(
                "MCP server `{}` yêu cầu duyệt quyền (policy `ask`). Hãy bật Full access qua `/approval` trên Telegram hoặc đổi policy server sang `allow`.",
                binding.server.name
            ));
        }
        _ => {}
    }
    call_mcp_tool(&binding.server, &binding.tool_name, arguments)
        .await
        .map_err(|err| {
            format!(
                "Lỗi gọi MCP `{}`.{}: {err}",
                binding.server.name, binding.tool_name
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_codex_integration::McpTransport;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_mcp_http() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let url = format!("http://{addr}/mcp");
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = sock.read(&mut buf).await else {
                    continue;
                };
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let method = val.get("method").and_then(Value::as_str).unwrap_or("");
                let (status, resp_body) = match method {
                    "initialize" => (
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"mock"}}}"#.to_string(),
                    ),
                    "notifications/initialized" => ("202 Accepted", String::new()),
                    "tools/call" => {
                        let who = val
                            .pointer("/params/arguments/who")
                            .and_then(Value::as_str)
                            .unwrap_or("world");
                        (
                            "200 OK",
                            format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":"pong:{who}"}}]}}}}"#),
                        )
                    }
                    _ => ("200 OK", "{}".to_string()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        (url, handle)
    }

    fn build_catalog(policy: McpToolPolicy, url: String) -> McpToolCatalog {
        let mut catalog = McpToolCatalog::default();
        let srv = McpServerConfig {
            name: "demo".into(),
            enabled: true,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            cwd: None,
            url: Some(url),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            timeout_sec: Some(5),
            policy,
            managed_by_hub: false,
        };
        catalog.active_servers.push("demo".into());
        catalog.tools_json.push(json!({
            "type": "function",
            "name": "mcp__demo__ping",
            "description": "Ping test",
            "parameters": { "type": "object", "properties": {} }
        }));
        catalog.bindings.insert(
            "mcp__demo__ping".into(),
            McpToolBinding {
                server: srv,
                tool_name: "ping".into(),
                description: "Ping test".into(),
            },
        );
        catalog
    }

    #[tokio::test]
    async fn sanitizes_wire_name_builds_compact_block_and_enforces_policy() {
        assert_eq!(
            make_wire_tool_name("my-server", "search.docs"),
            "mcp__my-server__search_docs"
        );
        let (url, srv) = spawn_mock_mcp_http().await;

        let ask_catalog = build_catalog(McpToolPolicy::Ask, url.clone());
        let block = ask_catalog.build_instruction_block().expect("block");
        assert!(block.contains("demo"));
        assert!(block.contains("1 công cụ MCP"));
        // Không lặp lại danh sách tool dài trong instruction block.
        assert!(!block.contains("mcp__demo__ping"));

        // Thiếu tool -> Err
        let missing = execute_mcp_tool(&ask_catalog, "mcp__demo__nope", json!({}), true).await;
        assert!(missing.unwrap_err().contains("không tồn tại"));

        // Policy Ask + full_access=false -> Err
        let ask_denied = execute_mcp_tool(&ask_catalog, "mcp__demo__ping", json!({}), false).await;
        assert!(ask_denied.unwrap_err().contains("policy `ask`"));

        // Policy Ask + full_access=true + strip prefix `functions.` -> Ok
        let ask_ok = execute_mcp_tool(
            &ask_catalog,
            "functions.mcp__demo__ping",
            json!({ "who": "hub" }),
            true,
        )
        .await
        .expect("ask allowed with full access");
        assert_eq!(ask_ok, "pong:hub");

        // Policy Deny -> Err kể cả khi full_access=true
        let deny_catalog = build_catalog(McpToolPolicy::Deny, url.clone());
        let deny_err = execute_mcp_tool(&deny_catalog, "mcp__demo__ping", json!({}), true).await;
        assert!(deny_err.unwrap_err().contains("policy `deny`"));

        // Policy Allow -> Ok kể cả khi full_access=false
        let allow_catalog = build_catalog(McpToolPolicy::Allow, url);
        let allow_ok = execute_mcp_tool(
            &allow_catalog,
            "mcp__demo__ping",
            json!({ "who": "ok" }),
            false,
        )
        .await
        .expect("allow ok");
        assert_eq!(allow_ok, "pong:ok");

        srv.abort();
    }

    struct MockBuiltin;
    #[async_trait::async_trait]
    impl BuiltinToolProvider for MockBuiltin {
        fn server_name(&self) -> &str {
            "assistant_telegram"
        }
        fn tool_schemas(&self) -> Vec<Value> {
            vec![json!({
                "type": "function",
                "name": "mcp__assistant_telegram__telegram_send_photo",
                "description": "Send photo",
                "parameters": { "type": "object", "properties": {} }
            })]
        }
        fn shadowed_mcp_servers(&self) -> Vec<String> {
            vec!["codex_telegram".into(), "assistant_telegram".into()]
        }
        async fn execute(
            &self,
            wire_name: &str,
            _arguments: Value,
        ) -> Option<Result<String, String>> {
            (wire_name == "mcp__assistant_telegram__telegram_send_photo").then(|| Ok("sent".into()))
        }
    }

    fn insert_fake_tool(catalog: &mut McpToolCatalog, server: &str, tool: &str) {
        let wire = make_wire_tool_name(server, tool);
        let srv = McpServerConfig {
            name: server.into(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: Some("echo".into()),
            args: Vec::new(),
            cwd: None,
            url: None,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            timeout_sec: Some(5),
            policy: McpToolPolicy::Allow,
            managed_by_hub: false,
        };
        if !catalog.active_servers.iter().any(|s| s == server) {
            catalog.active_servers.push(server.into());
        }
        catalog.tools_json.push(json!({
            "type": "function",
            "name": wire,
            "description": "fake",
            "parameters": { "type": "object", "properties": {} }
        }));
        catalog.bindings.insert(
            wire,
            McpToolBinding {
                server: srv,
                tool_name: tool.into(),
                description: "fake".into(),
            },
        );
    }

    #[test]
    fn with_builtin_tools_shadows_codex_telegram_and_keeps_other_servers() {
        let mut base = McpToolCatalog::default();
        insert_fake_tool(&mut base, "codex_telegram", "telegram_send_photo");
        insert_fake_tool(&mut base, "CODEX_TELEGRAM", "telegram_send_message");
        insert_fake_tool(&mut base, "agent-desktop", "desktop_screenshot");

        let merged = base.with_builtin_tools(&MockBuiltin);
        assert_eq!(
            merged.active_servers,
            vec!["assistant_telegram", "agent-desktop"]
        );
        let names: Vec<&str> = merged
            .tools_json
            .iter()
            .filter_map(|v| v.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(
            names,
            vec![
                "mcp__assistant_telegram__telegram_send_photo",
                "mcp__agent-desktop__desktop_screenshot",
            ]
        );
        assert!(!merged
            .bindings
            .keys()
            .any(|k| k.to_ascii_lowercase().contains("codex_telegram")));
        assert!(merged
            .bindings
            .contains_key("mcp__agent-desktop__desktop_screenshot"));
    }
}
