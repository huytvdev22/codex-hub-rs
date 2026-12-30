//! Runtime MCP gọn nhẹ in-process cho `hub-assistant` (JSON-RPC 2.0 `tools/list` & `tools/call`).

use futures_util::future::join_all;
use hub_codex_integration::{
    call_mcp_tool_with_options, list_mcp_servers, list_mcp_tools_with_hub_home,
    resolve_codex_config_path, McpServerConfig, McpToolPolicy, MCP_OAUTH_FILE,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Giới hạn số tool tối đa bơm vào 1 turn Web AI để giữ prompt gọn.
pub const MAX_MCP_TOOLS_PER_TURN: usize = 64;
/// Ngưỡng tool mỗi MCP server để giữ eager; vượt quá sẽ tự động đưa vào `Deferred` (mở khóa qua `tool_search`).
pub const EAGER_MCP_SERVER_MAX_TOOLS: usize = 8;
/// Số tool tối đa lưu cache cho mỗi deferred server.
pub const MAX_TOOLS_PER_DEFERRED_SERVER: usize = 120;
/// Số tool tối đa mở khóa trong 1 lần gọi `tool_search`.
pub const TOOL_SEARCH_MAX_UNLOCK: usize = 24;
/// Số tên tool chưa mở khóa tối đa liệt kê kèm trong thông báo trả về của `tool_search`.
const TOOL_SEARCH_MAX_REMAINING_LIST: usize = 60;
/// Timeout mặc định gọn khi discovery `tools/list` cho Assistant.
pub const MCP_DISCOVERY_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStamp {
    pub exists: bool,
    pub len: u64,
    pub mtime_nanos: u128,
}

/// Dấu vân tay cấu hình MCP (`mcp-meta.json`, `mcp-oauth.json` và `~/.codex/config.toml`) để tự hủy cache khi sửa file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpConfigFingerprint {
    pub mcp_meta: FileStamp,
    pub mcp_oauth: FileStamp,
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
        mcp_oauth: file_stamp(&hub_home.join(MCP_OAUTH_FILE)),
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
    /// Danh sách server quá lớn (> `EAGER_MCP_SERVER_MAX_TOOLS`) được chuyển sang `Deferred`.
    pub deferred_servers: Vec<McpServerConfig>,
    /// Cache toàn bộ `(schema, binding)` của từng server deferred để `tool_search` mở khóa tức thì.
    pub deferred_server_tools: BTreeMap<String, Vec<(Value, McpToolBinding)>>,
    /// Đường dẫn `hub_home` để HTTP MCP đọc/tự refresh token OAuth 2.0 khi gọi tool.
    pub hub_home: Option<PathBuf>,
}

impl McpToolCatalog {
    pub fn is_empty(&self) -> bool {
        self.tools_json.is_empty() && self.deferred_servers.is_empty()
    }

    pub fn has_active_or_deferred(&self) -> bool {
        !self.tools_json.is_empty() || !self.deferred_servers.is_empty()
    }

    /// Cô lập danh mục MCP bên ngoài theo danh sách server được phép của Chuyên gia (`enabled_mcps`).
    pub fn filter_by_allowlist(&self, allowed_servers: &[String]) -> McpToolCatalog {
        let is_allowed = |srv: &str| {
            let trimmed = srv.trim();
            allowed_servers
                .iter()
                .any(|a| a.trim().eq_ignore_ascii_case(trimmed))
        };

        let mut bindings = BTreeMap::new();
        for (wire, bind) in &self.bindings {
            if is_allowed(&bind.server.name) {
                bindings.insert(wire.clone(), bind.clone());
            }
        }
        let tools_json: Vec<Value> = self
            .tools_json
            .iter()
            .filter(|schema| {
                schema
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| bindings.contains_key(n))
            })
            .cloned()
            .collect();
        let active_servers: Vec<String> = self
            .active_servers
            .iter()
            .filter(|s| is_allowed(s))
            .cloned()
            .collect();
        let deferred_servers: Vec<McpServerConfig> = self
            .deferred_servers
            .iter()
            .filter(|s| is_allowed(&s.name))
            .cloned()
            .collect();
        let mut deferred_server_tools = BTreeMap::new();
        for (srv, entries) in &self.deferred_server_tools {
            if is_allowed(srv) {
                deferred_server_tools.insert(srv.clone(), entries.clone());
            }
        }
        McpToolCatalog {
            tools_json,
            bindings,
            active_servers,
            deferred_servers,
            deferred_server_tools,
            hub_home: self.hub_home.clone(),
        }
    }

    /// Trả về danh sách `mcp__<server>` còn công cụ chưa mở khóa để đưa vào `deferred_namespaces`.
    pub fn deferred_namespaces(&self) -> Vec<String> {
        let mut out = Vec::new();
        for srv in &self.deferred_servers {
            let Some(entries) = self.deferred_server_tools.get(&srv.name) else {
                continue;
            };
            let has_locked = entries.iter().any(|(schema, _)| {
                schema
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| !self.bindings.contains_key(n))
            });
            if has_locked {
                out.push(format!("mcp__{}", sanitize_identifier(srv.name.trim())));
            }
        }
        out
    }

    /// Mở khóa lại các tool đã lưu trong phiên theo danh sách tên `wire_name`.
    pub fn restore_unlocked_tools(&mut self, wire_names: &[String]) {
        if wire_names.is_empty() {
            return;
        }
        let wanted: std::collections::BTreeSet<&str> =
            wire_names.iter().map(|s| s.as_str()).collect();
        for entries in self.deferred_server_tools.values() {
            for (schema, binding) in entries {
                let Some(name) = schema.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if wanted.contains(name) && !self.bindings.contains_key(name) {
                    self.tools_json.push(schema.clone());
                    self.bindings.insert(name.to_string(), binding.clone());
                }
            }
        }
    }

    /// Tìm kiếm & mở khóa công cụ `Deferred` theo tên server hoặc từ khóa capability tiếng Anh.
    /// Trả về `(message_cho_model, danh_sach_wire_name_vua_mo_khoa)`.
    pub fn unlock_tools_by_search(&mut self, query: &str, limit: usize) -> (String, Vec<String>) {
        let raw_q = query.trim();
        let max_unlock = limit.clamp(1, TOOL_SEARCH_MAX_UNLOCK);
        if raw_q.is_empty() {
            return (
                "Vui lòng truyền `query` (tên server hoặc từ khóa tiếng Anh mô tả chức năng cần dùng).".to_string(),
                Vec::new(),
            );
        }
        let q_norm = raw_q.to_ascii_lowercase().replace('-', "_");
        let q_tokens: Vec<String> = q_norm
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty() && *t != "mcp")
            .map(ToOwned::to_owned)
            .collect();
        if q_tokens.is_empty() {
            return (
                "Từ khóa `tool_search` không hợp lệ. Hãy truyền tên server (vd `agent-desktop`) hoặc từ khóa chức năng tiếng Anh (vd `desktop screenshot`).".to_string(),
                Vec::new(),
            );
        }

        let mut scored_exact: Vec<(i32, &str, &(Value, McpToolBinding))> = Vec::new();
        let mut scored_strict: Vec<(i32, &str, &(Value, McpToolBinding))> = Vec::new();
        let mut scored_server_fallback: Vec<(i32, &str, &(Value, McpToolBinding))> = Vec::new();
        let mut already_unlocked_server_matched = false;

        for (srv_name, entries) in &self.deferred_server_tools {
            let srv_norm = srv_name.to_ascii_lowercase().replace('-', "_");
            let srv_tokens: Vec<&str> = srv_norm
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            let srv_exact = srv_norm == q_norm
                || format!("mcp__{srv_norm}") == q_norm
                || srv_norm.contains(&q_norm)
                || q_norm.contains(&srv_norm);
            let non_server_tokens: Vec<&str> = q_tokens
                .iter()
                .map(String::as_str)
                .filter(|tok| !srv_tokens.contains(tok) && !srv_norm.contains(tok))
                .collect();
            let has_kw_filter = !non_server_tokens.is_empty();
            let srv_token_hits = q_tokens
                .iter()
                .filter(|tok| srv_norm.contains(tok.as_str()))
                .count() as i32;

            for entry in entries {
                let (schema, binding) = entry;
                let Some(wire_name) = schema.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if self.bindings.contains_key(wire_name) {
                    if srv_exact || srv_token_hits > 0 {
                        already_unlocked_server_matched = true;
                    }
                    continue;
                }
                let t_norm = binding.tool_name.to_ascii_lowercase().replace('-', "_");
                let w_norm = wire_name.to_ascii_lowercase().replace('-', "_");
                let desc_norm = binding.description.to_ascii_lowercase();

                if t_norm == q_norm || w_norm == q_norm {
                    scored_exact.push((1000, srv_name.as_str(), entry));
                    continue;
                }

                let mut kw_score = 0i32;
                let kw_tokens = if has_kw_filter {
                    &non_server_tokens
                } else {
                    &[] as &[&str]
                };
                for tok in kw_tokens {
                    if t_norm == *tok || w_norm == *tok {
                        kw_score += 50;
                    } else if t_norm.contains(tok) {
                        kw_score += 24;
                    } else if desc_norm.contains(tok) {
                        kw_score += 8;
                    }
                }
                if !has_kw_filter && !srv_exact {
                    for tok in &q_tokens {
                        if t_norm == *tok || w_norm == *tok {
                            kw_score += 50;
                        } else if t_norm.contains(tok.as_str()) {
                            kw_score += 20;
                        } else if desc_norm.contains(tok.as_str()) {
                            kw_score += 6;
                        }
                    }
                }

                let mut score = kw_score;
                if srv_exact {
                    score += 40;
                }
                score += srv_token_hits * 12;

                // Khi user truyền `<server> <keyword>` (vd `trello update`), chỉ ưu tiên tool thật sự khớp keyword.
                if has_kw_filter && (srv_exact || srv_token_hits > 0) {
                    if kw_score > 0 {
                        scored_strict.push((score, srv_name.as_str(), entry));
                    } else {
                        scored_server_fallback.push((score, srv_name.as_str(), entry));
                    }
                    continue;
                }

                if score > 0 {
                    // Ưu tiên nhẹ các tool cốt lõi hay dùng khi mở khóa cả server.
                    if srv_exact
                        && !has_kw_filter
                        && [
                            "screenshot",
                            "list_windows",
                            "desktop_state",
                            "window_state",
                            "click",
                            "type",
                            "snapshot",
                            "send",
                            "read",
                            "update",
                            "edit",
                            "move",
                            "create",
                            "list",
                            "get",
                            "search",
                            "comment",
                        ]
                        .iter()
                        .any(|kw| t_norm.contains(kw))
                    {
                        score += 8;
                    }
                    scored_strict.push((score, srv_name.as_str(), entry));
                }
            }
        }

        let mut scored = if !scored_exact.is_empty() {
            scored_exact
        } else if !scored_strict.is_empty() {
            scored_strict
        } else {
            scored_server_fallback
        };

        if scored.is_empty() {
            if already_unlocked_server_matched {
                let mut remaining_same_server = Vec::new();
                for (srv_name, entries) in &self.deferred_server_tools {
                    let srv_norm = srv_name.to_ascii_lowercase().replace('-', "_");
                    if srv_norm == q_norm
                        || format!("mcp__{srv_norm}") == q_norm
                        || srv_norm.contains(&q_norm)
                        || q_norm.contains(&srv_norm)
                    {
                        for (schema, _) in entries {
                            if let Some(wn) = schema.get("name").and_then(Value::as_str) {
                                if !self.bindings.contains_key(wn) {
                                    remaining_same_server.push(wn.to_string());
                                }
                            }
                        }
                    }
                }
                if !remaining_same_server.is_empty() {
                    let preview: Vec<&str> = remaining_same_server
                        .iter()
                        .take(TOOL_SEARCH_MAX_REMAINING_LIST)
                        .map(String::as_str)
                        .collect();
                    let extra = remaining_same_server.len().saturating_sub(preview.len());
                    let suffix = if extra > 0 {
                        format!(", ... (+{extra} more)")
                    } else {
                        String::new()
                    };
                    return (
                        format!(
                            "Các công cụ khớp trực tiếp \"{raw_q}\" đã được mở khóa từ trước.\nRemaining matching tools NOT yet loaded ({}): {}{suffix}. Call tool_search again with a specific keyword (e.g. \"<server> update\" or the exact tool name) to load them.",
                            remaining_same_server.len(),
                            preview.join(", ")
                        ),
                        Vec::new(),
                    );
                }
            }
            let avail: Vec<String> = self
                .deferred_servers
                .iter()
                .map(|s| s.name.clone())
                .collect();
            let hint = if avail.is_empty() {
                String::new()
            } else {
                format!(" Các server Deferred hiện có: {}.", avail.join(", "))
            };
            return (
                format!(
                    "Tool search returned no tools for \"{raw_q}\". Retry with a server name or descriptive English keywords.{hint}"
                ),
                Vec::new(),
            );
        }

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.2 .1.tool_name.cmp(&b.2 .1.tool_name))
        });

        let mut unlocked_names = Vec::new();
        let mut remaining_names = Vec::new();
        let mut primary_server: Option<String> = None;
        for (idx, (_, srv_name, (schema, binding))) in scored.into_iter().enumerate() {
            let Some(wire_name) = schema.get("name").and_then(Value::as_str) else {
                continue;
            };
            if self.bindings.contains_key(wire_name) {
                continue;
            }
            if idx < max_unlock {
                if primary_server.is_none() {
                    primary_server = Some(srv_name.to_string());
                }
                self.tools_json.push(schema.clone());
                self.bindings.insert(wire_name.to_string(), binding.clone());
                if !self
                    .active_servers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(srv_name))
                {
                    self.active_servers.push(srv_name.to_string());
                }
                unlocked_names.push(wire_name.to_string());
            } else {
                remaining_names.push(wire_name.to_string());
            }
        }

        let remaining_hint = if !remaining_names.is_empty() {
            let preview: Vec<&str> = remaining_names
                .iter()
                .take(TOOL_SEARCH_MAX_REMAINING_LIST)
                .map(String::as_str)
                .collect();
            let extra = remaining_names.len().saturating_sub(preview.len());
            let more_suffix = if extra > 0 {
                format!(", ... (+{extra} more)")
            } else {
                String::new()
            };
            let example_srv = primary_server.as_deref().unwrap_or("<server>");
            format!(
                "\nRemaining matching tools NOT yet loaded ({}): {}{more_suffix}. Call tool_search again with a specific keyword (e.g. \"{example_srv} update\" or the exact tool name) to load them.",
                remaining_names.len(),
                preview.join(", ")
            )
        } else {
            String::new()
        };

        let msg = if unlocked_names.is_empty() {
            format!("Các công cụ khớp \"{raw_q}\" đã được mở khóa từ trước.{remaining_hint}")
        } else {
            format!(
                "Tool search loaded these tools — they are now available (full inputSchema is in [TOOL DELTA] above; call directly by EXACT name without calling tools.describe): {}.{remaining_hint}",
                unlocked_names.join(", ")
            )
        };
        (msg, unlocked_names)
    }

    /// Gộp bộ công cụ nội bộ lên đầu catalog và che (shadow) các MCP server bên ngoài trùng vai trò.
    pub fn with_builtin_tools(&self, builtin: &dyn BuiltinToolProvider) -> McpToolCatalog {
        self.merge_builtin_slices(&[builtin])
    }

    /// Gộp nhiều `BuiltinToolProvider` (ví dụ `assistant_desktop` + `hub_media` + `hub_web`).
    pub fn with_builtin_providers(
        &self,
        providers: &[std::sync::Arc<dyn BuiltinToolProvider>],
    ) -> McpToolCatalog {
        let refs: Vec<&dyn BuiltinToolProvider> = providers.iter().map(|p| p.as_ref()).collect();
        self.merge_builtin_slices(&refs)
    }

    fn merge_builtin_slices(&self, providers: &[&dyn BuiltinToolProvider]) -> McpToolCatalog {
        let mut shadowed = std::collections::BTreeSet::new();
        for builtin in providers {
            for s in builtin.shadowed_mcp_servers() {
                let clean = s.trim().to_ascii_lowercase();
                if !clean.is_empty() {
                    shadowed.insert(clean);
                }
            }
        }

        let mut out = McpToolCatalog::default();
        let mut seen_names = std::collections::BTreeSet::new();

        for builtin in providers {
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
                if !srv_name.is_empty()
                    && !out
                        .active_servers
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(srv_name))
                {
                    out.active_servers.push(srv_name.to_string());
                }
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

        for srv in &self.deferred_servers {
            let srv_lower = srv.name.trim().to_ascii_lowercase();
            if shadowed.contains(&srv_lower) {
                continue;
            }
            if let Some(entries) = self.deferred_server_tools.get(&srv.name) {
                out.deferred_servers.push(srv.clone());
                out.deferred_server_tools
                    .insert(srv.name.clone(), entries.clone());
            }
        }

        out
    }

    /// Trả khối tóm tắt siêu gọn theo đúng năng lực thực tế của phiên (không lặp lại danh sách tool).
    pub fn build_instruction_block_for_mode(
        &self,
        allow_exec: bool,
        has_read_file: bool,
    ) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let servers = self.active_servers.join(", ");
        let count = self.tools_json.len();
        let text = if allow_exec {
            format!(
                "[MCP KHẢ DỤNG]\nCodex Hub trên máy mình đang mở sẵn {count} công cụ MCP từ: {servers} (gọi qua thẻ văn bản `[[CALL]]`, không nằm trong native tools của web). Bên cạnh các công cụ cục bộ (`exec_command`, `read_file`, `apply_patch`), bạn chỉ gọi đúng tên công cụ đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]`."
            )
        } else if has_read_file {
            format!(
                "[MCP KHẢ DỤNG]\nCodex Hub trên máy mình đang mở sẵn {count} công cụ MCP từ: {servers} (gọi qua thẻ văn bản `[[CALL]]`, không nằm trong native tools của web). Chỉ gọi đúng tên công cụ đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]` (phiên này hỗ trợ `read_file` và MCP, chưa bật chạy shell hay sửa file cục bộ)."
            )
        } else {
            format!(
                "[MCP KHẢ DỤNG]\nCodex Hub trên máy mình đang mở sẵn {count} công cụ MCP từ: {servers} (gọi qua thẻ văn bản `[[CALL]]`, không nằm trong native tools của web). Chỉ gọi đúng tên công cụ đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]` (phiên này không bật công cụ chạy shell hay sửa file cục bộ)."
            )
        };
        Some(text)
    }

    /// Trả khối tóm tắt siêu gọn (giữ tương thích ngược cho chế độ chỉ có MCP).
    pub fn build_instruction_block(&self) -> Option<String> {
        self.build_instruction_block_for_mode(false, false)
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
        let tools = list_mcp_tools_with_hub_home(&srv, MCP_DISCOVERY_TIMEOUT_SECS, Some(hub_home))
            .await
            .unwrap_or_default();
        (srv, tools)
    });
    let results = join_all(futs).await;

    let mut catalog = McpToolCatalog {
        hub_home: Some(hub_home.to_path_buf()),
        ..Default::default()
    };
    let mut seen_wire_names = std::collections::BTreeSet::new();
    for (srv, tools) in results {
        if tools.is_empty() {
            continue;
        }
        let mut server_entries = Vec::new();
        for t in tools.into_iter().take(MAX_TOOLS_PER_DEFERRED_SERVER) {
            let wire_name = make_wire_tool_name(&srv.name, &t.tool_name);
            if !seen_wire_names.insert(wire_name.clone()) {
                continue;
            }
            let schema = json!({
                "type": "function",
                "name": wire_name,
                "description": t.description,
                "parameters": t.input_schema,
            });
            let binding = McpToolBinding {
                server: srv.clone(),
                tool_name: t.tool_name,
                description: t.description,
            };
            server_entries.push((schema, binding));
        }
        if server_entries.is_empty() {
            continue;
        }
        if server_entries.len() <= EAGER_MCP_SERVER_MAX_TOOLS
            && catalog.tools_json.len() + server_entries.len() <= MAX_MCP_TOOLS_PER_TURN
        {
            for (schema, binding) in server_entries {
                if let Some(name) = schema.get("name").and_then(Value::as_str) {
                    catalog.bindings.insert(name.to_string(), binding);
                }
                catalog.tools_json.push(schema);
            }
            catalog.active_servers.push(srv.name);
        } else {
            catalog
                .deferred_server_tools
                .insert(srv.name.clone(), server_entries);
            catalog.deferred_servers.push(srv);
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
    execute_mcp_tool_with_media_dir(catalog, wire_name, arguments, security_full_access, None).await
}

/// Thực thi 1 tool call MCP kèm `media_dir` để tự lưu ảnh/audio nhị phân (base64) ra tệp cục bộ.
pub async fn execute_mcp_tool_with_media_dir(
    catalog: &McpToolCatalog,
    wire_name: &str,
    arguments: Value,
    security_full_access: bool,
    media_dir: Option<&Path>,
) -> Result<String, String> {
    let trimmed = wire_name.trim();
    let normalized_name = trimmed.strip_prefix("functions.").unwrap_or(trimmed);
    let Some(binding) = catalog.bindings.get(normalized_name) else {
        return Err(format!(
            "Công cụ `{wire_name}` chưa được mở khóa hoặc không tồn tại trong danh sách MCP đang bật. Nếu thuộc nhóm Deferred, hãy gọi `tool_search` trước."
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
    call_mcp_tool_with_options(
        &binding.server,
        &binding.tool_name,
        arguments,
        media_dir,
        catalog.hub_home.as_deref(),
    )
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
            bearer_token_env_var: None,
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
        assert!(block.contains("không bật công cụ chạy shell hay sửa file cục bộ"));
        // Không lặp lại danh sách tool dài trong instruction block.
        assert!(!block.contains("mcp__demo__ping"));

        let full_access_block = ask_catalog
            .build_instruction_block_for_mode(true, true)
            .expect("full access block");
        assert!(full_access_block.contains("exec_command"));
        assert!(full_access_block.contains("apply_patch"));
        assert!(full_access_block.contains("demo"));
        assert!(!full_access_block.contains("không bật công cụ chạy shell"));

        let read_only_block = ask_catalog
            .build_instruction_block_for_mode(false, true)
            .expect("read only block");
        assert!(read_only_block.contains("hỗ trợ `read_file` và MCP"));
        assert!(!read_only_block.contains("không bật công cụ chạy shell"));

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
            bearer_token_env_var: None,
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

    #[test]
    fn unlocks_deferred_server_tools_by_server_name_and_capability_keyword() {
        let mut catalog = McpToolCatalog::default();
        let srv = McpServerConfig {
            name: "agent-desktop".into(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: Some("agent-desktop".into()),
            args: Vec::new(),
            cwd: None,
            url: None,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            timeout_sec: Some(5),
            policy: McpToolPolicy::Allow,
            managed_by_hub: false,
        };
        let mut entries = Vec::new();
        for i in 0..10 {
            let (t_name, desc) = if i == 0 {
                ("desktop_screenshot", "Take a PNG screenshot of a window")
            } else {
                ("desktop_action", "Generic desktop action")
            };
            let tool_name = if i == 0 {
                t_name.to_string()
            } else {
                format!("{t_name}_{i}")
            };
            let wire = make_wire_tool_name("agent-desktop", &tool_name);
            entries.push((
                json!({
                    "type": "function",
                    "name": wire,
                    "description": desc,
                    "parameters": { "type": "object", "properties": {} }
                }),
                McpToolBinding {
                    server: srv.clone(),
                    tool_name,
                    description: desc.into(),
                },
            ));
        }
        catalog.deferred_servers.push(srv);
        catalog
            .deferred_server_tools
            .insert("agent-desktop".into(), entries);

        assert_eq!(catalog.deferred_namespaces(), vec!["mcp__agent-desktop"]);
        let (msg1, unlocked1) = catalog.unlock_tools_by_search("desktop screenshot", 4);
        assert_eq!(
            unlocked1,
            vec!["mcp__agent-desktop__desktop_screenshot".to_string()]
        );
        assert!(msg1.contains("[TOOL DELTA]"));
        assert!(catalog
            .bindings
            .contains_key("mcp__agent-desktop__desktop_screenshot"));

        // Mở khóa nốt 9 tool còn lại bằng tên server
        let (_, unlocked2) = catalog.unlock_tools_by_search("agent_desktop", 12);
        assert_eq!(unlocked2.len(), 9);
        assert!(catalog.deferred_namespaces().is_empty());
    }

    #[test]
    fn tool_search_exposes_remaining_index_and_filters_trello_update_precisely() {
        let mut catalog = McpToolCatalog::default();
        let srv = McpServerConfig {
            name: "trello".into(),
            enabled: true,
            transport: McpTransport::Stdio,
            command: Some("trello-mcp".into()),
            args: Vec::new(),
            cwd: None,
            url: None,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            timeout_sec: Some(5),
            policy: McpToolPolicy::Allow,
            managed_by_hub: false,
        };
        let mut tool_names: Vec<String> = vec![
            "add_card_to_list",
            "add_comment",
            "archive_board",
            "get_card",
            "list_boards",
            "move_card",
            "update_card_details",
            "update_list",
            "update_label",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        while tool_names.len() < 57 {
            tool_names.push(format!("add_item_{:02}", tool_names.len()));
        }
        let entries: Vec<(Value, McpToolBinding)> = tool_names
            .into_iter()
            .map(|tool_name| {
                let wire = make_wire_tool_name("trello", &tool_name);
                let desc = format!("Trello tool {tool_name}");
                (
                    json!({
                        "type": "function",
                        "name": wire,
                        "description": desc,
                        "parameters": { "type": "object", "properties": {} }
                    }),
                    McpToolBinding {
                        server: srv.clone(),
                        tool_name,
                        description: desc,
                    },
                )
            })
            .collect();
        catalog.deferred_servers.push(srv);
        catalog
            .deferred_server_tools
            .insert("trello".into(), entries);

        let (msg1, unlocked1) = catalog.unlock_tools_by_search("mcp__trello", 24);
        assert_eq!(unlocked1.len(), 24);
        assert!(msg1.contains("Remaining matching tools NOT yet loaded (33)"));

        // Kiểm tra lọc chính xác `trello update` chỉ lấy các tool `update_*`.
        let mut catalog2 = catalog.clone();
        catalog2.bindings.clear();
        catalog2.tools_json.clear();
        let (_, unlocked_upd) = catalog2.unlock_tools_by_search("trello update", 24);
        assert!(unlocked_upd.contains(&"mcp__trello__update_card_details".to_string()));
        assert!(unlocked_upd.contains(&"mcp__trello__update_list".to_string()));
        assert!(unlocked_upd.contains(&"mcp__trello__update_label".to_string()));
        assert!(!unlocked_upd.contains(&"mcp__trello__archive_board".to_string()));
        assert!(!unlocked_upd.contains(&"mcp__trello__add_comment".to_string()));

        // Kiểm tra tìm trực tiếp tên tool.
        let mut catalog3 = catalog.clone();
        catalog3.bindings.clear();
        catalog3.tools_json.clear();
        let (_, unlocked_exact) = catalog3.unlock_tools_by_search("update_card_details", 12);
        assert_eq!(
            unlocked_exact,
            vec!["mcp__trello__update_card_details".to_string()]
        );
    }
}
