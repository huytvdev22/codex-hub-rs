//! Hỗ trợ OAuth 2.0 (Protected Resource Metadata, Authorization Server Metadata,
//! Dynamic Client Registration RFC 7591, Authorization Code + PKCE S256,
//! tự động làm mới token trên 401/hết hạn) và `bearer_token_env_var` cho HTTP MCP Servers.
//!
//! Toàn bộ token nhạy cảm được lưu nguyên tử trong `<hub_home>/mcp-oauth.json` (`0600` trên Unix)
//! và tuyệt đối không được log hay trả ra API/UI.

use crate::mcp_toml::McpServerConfig;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hub_core::{atomic_write_private_file, constant_time_eq, HubError};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub const MCP_OAUTH_FILE: &str = "mcp-oauth.json";
const OAUTH_STORE_VERSION: u32 = 1;
const EXPIRY_SKEW_MS: u64 = 60_000;
const CALLBACK_TIMEOUT_SECS: u64 = 600;
const DISCOVERY_TIMEOUT_SECS: u64 = 8;

/// Đường dẫn tệp lưu trữ token OAuth MCP (`<hub_home>/mcp-oauth.json`).
pub fn mcp_oauth_store_path(hub_home: &Path) -> PathBuf {
    hub_home.join(MCP_OAUTH_FILE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthState {
    #[default]
    None,
    NotLoggedIn,
    Pending,
    Connected,
    Expired,
}

/// Trạng thái OAuth an toàn để trả cho API/UI (tuyệt đối không chứa token hay secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthStatus {
    pub state: McpOAuthState,
    pub expires_at_ms: Option<u64>,
    pub has_refresh_token: bool,
    pub scope: Option<String>,
    pub authorization_server: Option<String>,
    pub pending_auth_url: Option<String>,
    pub pending_redirect_uri: Option<String>,
    pub last_error: Option<String>,
}

/// Tùy chọn khởi tạo phiên đăng nhập OAuth 2.0.
#[derive(Debug, Clone, Default)]
pub struct StartMcpOAuthOptions {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub open_browser: bool,
}

/// Kết quả trả về khi bắt đầu phiên OAuth 2.0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartMcpOAuthResult {
    pub server_name: String,
    pub status: McpOAuthStatus,
    pub auth_url: String,
    pub redirect_uri: String,
    pub browser_opened: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpOAuthRecord {
    server_name: String,
    server_url: String,
    authorization_server: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    registration_endpoint: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_token_type")]
    token_type: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    expires_at_ms: Option<u64>,
    updated_at_ms: u64,
}

fn default_token_type() -> String {
    "Bearer".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct McpOAuthStoreFile {
    version: u32,
    #[serde(default)]
    servers: BTreeMap<String, McpOAuthRecord>,
}

impl Default for McpOAuthStoreFile {
    fn default() -> Self {
        Self {
            version: OAUTH_STORE_VERSION,
            servers: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct DiscoveredOAuthMetadata {
    authorization_server: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    resource: Option<String>,
    scopes_supported: Vec<String>,
}

#[derive(Debug, Clone)]
struct PendingOAuthSession {
    server_name: String,
    server_url: String,
    authorization_server: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    resource: Option<String>,
    client_id: String,
    client_secret: Option<String>,
    token_endpoint_auth_method: Option<String>,
    redirect_uri: String,
    code_verifier: String,
    state: String,
    auth_url: String,
    requested_scope: Option<String>,
}

struct ActivePendingEntry {
    session: PendingOAuthSession,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

static STORE_IO_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static PENDING_SESSIONS: OnceLock<Mutex<HashMap<String, ActivePendingEntry>>> = OnceLock::new();
static LAST_ERRORS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn store_lock() -> &'static tokio::sync::Mutex<()> {
    STORE_IO_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn pending_sessions() -> &'static Mutex<HashMap<String, ActivePendingEntry>> {
    PENDING_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_errors() -> &'static Mutex<HashMap<String, String>> {
    LAST_ERRORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_last_error(hub_home: &Path, server_name: &str, err: Option<String>) {
    let key = session_key(hub_home, server_name);
    if let Ok(mut guard) = last_errors().lock() {
        match err {
            Some(msg) => {
                guard.insert(key, msg);
            }
            None => {
                guard.remove(&key);
            }
        }
    }
}

fn get_last_error(hub_home: &Path, server_name: &str) -> Option<String> {
    let key = session_key(hub_home, server_name);
    last_errors().lock().ok().and_then(|g| g.get(&key).cloned())
}

fn session_key(hub_home: &Path, server_name: &str) -> String {
    format!("{}::{}", hub_home.to_string_lossy(), server_name)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn load_store(hub_home: &Path) -> McpOAuthStoreFile {
    let path = mcp_oauth_store_path(hub_home);
    let Ok(bytes) = fs::read(&path) else {
        return McpOAuthStoreFile::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_store(hub_home: &Path, store: &McpOAuthStoreFile) -> Result<(), HubError> {
    let path = mcp_oauth_store_path(hub_home);
    let bytes = serde_json::to_vec_pretty(store)
        .map_err(|e| HubError::Internal(format!("Không serialize được mcp-oauth.json: {e}")))?;
    atomic_write_private_file(&path, &bytes)
}

fn random_base64url(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(&buf)
}

fn pkce_challenge_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            let hex = format!("{b:02X}");
            out.push_str(&hex);
        }
    }
    out
}

fn from_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (from_hex_digit(bytes[i + 1]), from_hex_digit(bytes[i + 2]))
            {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_form_urlencoded(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn parse_query_params(query: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let q = query.split('#').next().unwrap_or(query);
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(k);
        let val = percent_decode(v);
        if !key.is_empty() {
            out.insert(key, val);
        }
    }
    out
}

/// Tách `scheme://host[:port]` và `path` (không bao gồm query/fragment).
fn extract_origin_and_path(raw_url: &str) -> Result<(String, String), HubError> {
    let trimmed = raw_url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(HubError::InvalidRequest(format!(
            "URL MCP không hợp lệ (thiếu scheme http/https): {trimmed}"
        )));
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "http" && scheme_lower != "https" {
        return Err(HubError::InvalidRequest(format!(
            "URL MCP chỉ hỗ trợ http/https: {trimmed}"
        )));
    }
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let (authority, path) = match no_query.find('/') {
        Some(idx) => (&no_query[..idx], &no_query[idx..]),
        None => (no_query, ""),
    };
    if authority.trim().is_empty() {
        return Err(HubError::InvalidRequest(format!(
            "URL MCP thiếu host: {trimmed}"
        )));
    }
    let origin = format!("{scheme_lower}://{authority}");
    let clean_path = if path == "/" {
        ""
    } else {
        path.trim_end_matches('/')
    };
    Ok((origin, clean_path.to_string()))
}

#[derive(Debug, Default)]
struct WwwAuthBearerParams {
    resource_metadata: Option<String>,
    scope: Option<String>,
}

/// Phân tích header `WWW-Authenticate: Bearer resource_metadata="...", scope="..."`.
fn parse_www_authenticate_bearer(header_value: &str) -> WwwAuthBearerParams {
    let mut out = WwwAuthBearerParams::default();
    let lower = header_value.to_ascii_lowercase();
    let Some(bearer_idx) = lower.find("bearer") else {
        return out;
    };
    let rest = header_value[bearer_idx + 6..].trim();
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b',') {
            i += 1;
        }
        let k_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' && bytes[i] != b' ' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            continue;
        }
        let key = rest[k_start..i].trim().to_ascii_lowercase();
        i += 1;
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                s.push(bytes[i] as char);
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            s
        } else {
            let v_start = i;
            while i < bytes.len() && bytes[i] != b',' && bytes[i] != b' ' {
                i += 1;
            }
            rest[v_start..i].trim().to_string()
        };
        match key.as_str() {
            "resource_metadata" if !val.is_empty() => out.resource_metadata = Some(val),
            "scope" if !val.is_empty() => out.scope = Some(val),
            _ => {}
        }
    }
    out
}

async fn try_get_json(client: &reqwest::Client, url: &str) -> Option<Value> {
    let resp = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

fn string_vec_from_json(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn discover_oauth_metadata(
    client: &reqwest::Client,
    server_url: &str,
) -> Result<(DiscoveredOAuthMetadata, Option<String>), HubError> {
    let (origin, path) = extract_origin_and_path(server_url)?;

    // 1. Thử probe server để lấy header `WWW-Authenticate` (nếu trả 401).
    let mut challenge_params = WwwAuthBearerParams::default();
    let probe_post = client
        .post(server_url)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "codex-hub-rs", "version": env!("CARGO_PKG_VERSION") }
            }
        }))
        .send()
        .await;
    if let Ok(resp) = probe_post {
        if let Some(hdr) = resp
            .headers()
            .get(reqwest::header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
        {
            challenge_params = parse_www_authenticate_bearer(hdr);
        }
    }
    if challenge_params.resource_metadata.is_none() {
        if let Ok(resp) = client.get(server_url).send().await {
            if let Some(hdr) = resp
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
            {
                challenge_params = parse_www_authenticate_bearer(hdr);
            }
        }
    }

    // 2. Lấy Protected Resource Metadata (RFC 9728).
    let mut prm_candidates = Vec::new();
    if let Some(ref rm_url) = challenge_params.resource_metadata {
        prm_candidates.push(rm_url.clone());
    }
    if !path.is_empty() {
        prm_candidates.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    prm_candidates.push(format!("{origin}/.well-known/oauth-protected-resource"));

    let mut prm_json: Option<Value> = None;
    for candidate in &prm_candidates {
        if let Some(val) = try_get_json(client, candidate).await {
            prm_json = Some(val);
            break;
        }
    }

    let resource = prm_json
        .as_ref()
        .and_then(|v| v.get("resource"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut scopes_supported = prm_json
        .as_ref()
        .map(|v| string_vec_from_json(v.get("scopes_supported")))
        .unwrap_or_default();
    let auth_server = prm_json
        .as_ref()
        .and_then(|v| v.get("authorization_servers"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find_map(Value::as_str))
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| origin.clone());

    // 3. Lấy Authorization Server Metadata (RFC 8414 / OIDC).
    let (as_origin, as_path) = extract_origin_and_path(&auth_server)?;
    let mut as_candidates = Vec::new();
    if !as_path.is_empty() {
        as_candidates.push(format!(
            "{as_origin}/.well-known/oauth-authorization-server{as_path}"
        ));
        as_candidates.push(format!(
            "{as_origin}/.well-known/openid-configuration{as_path}"
        ));
        as_candidates.push(format!("{auth_server}/.well-known/openid-configuration"));
    } else {
        as_candidates.push(format!(
            "{as_origin}/.well-known/oauth-authorization-server"
        ));
        as_candidates.push(format!("{as_origin}/.well-known/openid-configuration"));
    }

    let mut as_json: Option<Value> = None;
    for candidate in &as_candidates {
        if let Some(val) = try_get_json(client, candidate).await {
            if val.get("authorization_endpoint").is_some() && val.get("token_endpoint").is_some() {
                as_json = Some(val);
                break;
            }
        }
    }

    let Some(meta) = as_json else {
        return Err(HubError::InvalidRequest(format!(
            "Không tìm thấy OAuth 2.0 metadata tại '{auth_server}' (.well-known/oauth-authorization-server hoặc openid-configuration)."
        )));
    };
    let authorization_endpoint = meta
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            HubError::InvalidRequest("OAuth metadata thiếu authorization_endpoint.".into())
        })?;
    let token_endpoint = meta
        .get("token_endpoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| HubError::InvalidRequest("OAuth metadata thiếu token_endpoint.".into()))?;
    let registration_endpoint = meta
        .get("registration_endpoint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    if scopes_supported.is_empty() {
        scopes_supported = string_vec_from_json(meta.get("scopes_supported"));
    }

    Ok((
        DiscoveredOAuthMetadata {
            authorization_server: auth_server,
            authorization_endpoint,
            token_endpoint,
            registration_endpoint,
            resource,
            scopes_supported,
        },
        challenge_params.scope,
    ))
}

async fn register_dynamic_client(
    client: &reqwest::Client,
    registration_endpoint: &str,
    redirect_uri: &str,
) -> Result<(String, Option<String>, Option<String>), HubError> {
    let payload = json!({
        "client_name": "Codex Hub",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    let resp = client
        .post(registration_endpoint)
        .header("Accept", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| HubError::Internal(format!("Lỗi gọi DCR '{registration_endpoint}': {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(HubError::InvalidRequest(format!(
            "Dynamic Client Registration thất bại (HTTP {status}): {}",
            truncate_msg(&body, 240)
        )));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| HubError::Internal(format!("Phản hồi DCR không hợp lệ: {e}")))?;
    let client_id = val
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| HubError::InvalidRequest("Phản hồi DCR thiếu client_id.".into()))?;
    let client_secret = val
        .get("client_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let auth_method = val
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Ok((client_id, client_secret, auth_method))
}

fn truncate_msg(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn build_auth_url(
    authorization_endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    scope: Option<&str>,
    resource: Option<&str>,
) -> String {
    let mut pairs: Vec<(&str, &str)> = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("state", state),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
    ];
    if let Some(sc) = scope.filter(|s| !s.trim().is_empty()) {
        pairs.push(("scope", sc));
    }
    if let Some(res) = resource.filter(|s| !s.trim().is_empty()) {
        pairs.push(("resource", res));
    }
    let sep = if authorization_endpoint.contains('?') {
        "&"
    } else {
        "?"
    };
    format!(
        "{authorization_endpoint}{sep}{}",
        encode_form_urlencoded(&pairs)
    )
}

#[derive(Debug, Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

async fn post_token_request(
    client: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    client_secret: Option<&str>,
    auth_method: Option<&str>,
    mut form_pairs: Vec<(String, String)>,
) -> Result<TokenEndpointResponse, String> {
    let use_basic = client_secret.is_some()
        && matches!(
            auth_method.map(|m| m.to_ascii_lowercase()).as_deref(),
            Some("client_secret_basic")
        );
    if !use_basic {
        form_pairs.push(("client_id".to_string(), client_id.to_string()));
        if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
            form_pairs.push(("client_secret".to_string(), secret.to_string()));
        }
    }
    let pair_refs: Vec<(&str, &str)> = form_pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let body = encode_form_urlencoded(&pair_refs);

    let mut req = client
        .post(token_endpoint)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body);
    if use_basic {
        if let Some(secret) = client_secret {
            let creds = format!("{}:{}", percent_encode(client_id), percent_encode(secret));
            let encoded = base64::engine::general_purpose::STANDARD.encode(creds.as_bytes());
            req = req.header(reqwest::header::AUTHORIZATION, format!("Basic {encoded}"));
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Lỗi gọi token endpoint: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let err_desc = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                let err = v.get("error").and_then(Value::as_str).unwrap_or("");
                let desc = v
                    .get("error_description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let combined = format!("{err}: {desc}")
                    .trim_matches([':', ' '])
                    .to_string();
                (!combined.is_empty()).then_some(combined)
            })
            .unwrap_or_else(|| truncate_msg(&text, 200));
        return Err(format!("Đổi token thất bại (HTTP {status}): {err_desc}"));
    }
    serde_json::from_str::<TokenEndpointResponse>(&text)
        .map_err(|e| format!("Phản hồi token không hợp lệ: {e}"))
}

async fn exchange_code_and_persist(
    hub_home: &Path,
    session: &PendingOAuthSession,
    code: &str,
) -> Result<McpOAuthStatus, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let mut form = vec![
        ("grant_type".to_string(), "authorization_code".to_string()),
        ("code".to_string(), code.to_string()),
        ("redirect_uri".to_string(), session.redirect_uri.clone()),
        ("code_verifier".to_string(), session.code_verifier.clone()),
    ];
    if let Some(ref res) = session.resource {
        form.push(("resource".to_string(), res.clone()));
    }
    let tok = post_token_request(
        &client,
        &session.token_endpoint,
        &session.client_id,
        session.client_secret.as_deref(),
        session.token_endpoint_auth_method.as_deref(),
        form,
    )
    .await?;

    let now = now_ms();
    let expires_at_ms = tok.expires_in.map(|sec| now.saturating_add(sec * 1000));
    let record = McpOAuthRecord {
        server_name: session.server_name.clone(),
        server_url: session.server_url.clone(),
        authorization_server: session.authorization_server.clone(),
        authorization_endpoint: session.authorization_endpoint.clone(),
        token_endpoint: session.token_endpoint.clone(),
        registration_endpoint: session.registration_endpoint.clone(),
        resource: session.resource.clone(),
        client_id: session.client_id.clone(),
        client_secret: session.client_secret.clone(),
        token_endpoint_auth_method: session.token_endpoint_auth_method.clone(),
        access_token: tok.access_token,
        refresh_token: tok.refresh_token,
        token_type: tok.token_type.unwrap_or_else(default_token_type),
        scope: tok.scope.or_else(|| session.requested_scope.clone()),
        expires_at_ms,
        updated_at_ms: now,
    };

    let _guard = store_lock().lock().await;
    let mut store = load_store(hub_home);
    store.servers.insert(session.server_name.clone(), record);
    save_store(hub_home, &store).map_err(|e| e.to_string())?;
    set_last_error(hub_home, &session.server_name, None);
    Ok(get_mcp_oauth_status_inner(hub_home, &session.server_name))
}

fn open_system_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn().is_ok()
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(hub_core::CREATE_NO_WINDOW)
            .spawn()
            .is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .is_ok()
    }
}

fn html_response(status: &str, title: &str, body_msg: &str) -> String {
    let body = format!(
        "<!doctype html><html lang=\"vi\"><head><meta charset=\"utf-8\"><title>{title}</title>\
        <style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;background:#f8f6f2;color:#1f1d1a;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;}}\
        .card{{background:#fff;border:1px solid #e5e0d8;border-radius:12px;padding:28px 32px;max-width:460px;box-shadow:0 6px 24px rgba(0,0,0,.06);}}\
        h1{{margin:0 0 10px;font-size:18px;}}p{{margin:0;color:#57534e;line-height:1.5;font-size:14px;}}</style>\
        </head><body><div class=\"card\"><h1>{title}</h1><p>{body_msg}</p></div></body></html>"
    );
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn cancel_pending_session(hub_home: &Path, server_name: &str) {
    let key = session_key(hub_home, server_name);
    if let Ok(mut guard) = pending_sessions().lock() {
        if let Some(mut entry) = guard.remove(&key) {
            if let Some(tx) = entry.shutdown_tx.take() {
                let _ = tx.send(());
            }
        }
    }
}

/// Bắt đầu luồng OAuth 2.0 Authorization Code + PKCE (S256) và ưu tiên DCR.
pub async fn start_mcp_oauth_flow(
    hub_home: &Path,
    server_name: &str,
    server_url: &str,
    opts: StartMcpOAuthOptions,
) -> Result<StartMcpOAuthResult, HubError> {
    let url = server_url.trim();
    if url.is_empty() {
        return Err(HubError::InvalidRequest(
            "HTTP MCP server thiếu URL để đăng nhập OAuth.".into(),
        ));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(DISCOVERY_TIMEOUT_SECS))
        .build()
        .map_err(|e| HubError::Internal(format!("Không tạo được HTTP client: {e}")))?;

    let (meta, challenge_scope) = discover_oauth_metadata(&client, url).await?;

    // Mở listener loopback trước để có `redirect_uri` chính xác gửi cho DCR.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| HubError::Internal(format!("Không bind được cổng callback 127.0.0.1: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| HubError::Internal(format!("Không đọc được địa chỉ callback: {e}")))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let custom_client_id = opts
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let custom_client_secret = opts
        .client_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (client_id, client_secret, auth_method) = if let Some(cid) = custom_client_id {
        let method = if custom_client_secret.is_some() {
            Some("client_secret_post".to_string())
        } else {
            Some("none".to_string())
        };
        (cid, custom_client_secret, method)
    } else if let Some(ref reg_ep) = meta.registration_endpoint {
        register_dynamic_client(&client, reg_ep, &redirect_uri).await?
    } else {
        return Err(HubError::InvalidRequest(
            "Server OAuth không hỗ trợ Dynamic Client Registration (registration_endpoint). Vui lòng mở tùy chọn nâng cao và nhập Client ID."
                .into(),
        ));
    };

    let requested_scope = opts
        .scopes
        .and_then(|arr| {
            let joined = arr
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            (!joined.is_empty()).then_some(joined)
        })
        .or(challenge_scope)
        .or_else(|| {
            if !meta.scopes_supported.is_empty() {
                Some(meta.scopes_supported.join(" "))
            } else {
                None
            }
        });

    let code_verifier = random_base64url(32);
    let code_challenge = pkce_challenge_s256(&code_verifier);
    let state = random_base64url(24);
    let auth_url = build_auth_url(
        &meta.authorization_endpoint,
        &client_id,
        &redirect_uri,
        &state,
        &code_challenge,
        requested_scope.as_deref(),
        meta.resource.as_deref(),
    );

    cancel_pending_session(hub_home, server_name);
    set_last_error(hub_home, server_name, None);

    let session = PendingOAuthSession {
        server_name: server_name.to_string(),
        server_url: url.to_string(),
        authorization_server: meta.authorization_server,
        authorization_endpoint: meta.authorization_endpoint,
        token_endpoint: meta.token_endpoint,
        registration_endpoint: meta.registration_endpoint,
        resource: meta.resource,
        client_id,
        client_secret,
        token_endpoint_auth_method: auth_method,
        redirect_uri: redirect_uri.clone(),
        code_verifier,
        state: state.clone(),
        auth_url: auth_url.clone(),
        requested_scope,
    };

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let key = session_key(hub_home, server_name);
    if let Ok(mut guard) = pending_sessions().lock() {
        guard.insert(
            key.clone(),
            ActivePendingEntry {
                session: session.clone(),
                shutdown_tx: Some(shutdown_tx),
            },
        );
    }

    let hub_home_bg = hub_home.to_path_buf();
    let server_name_bg = server_name.to_string();
    tokio::spawn(async move {
        let deadline = tokio::time::sleep(Duration::from_secs(CALLBACK_TIMEOUT_SECS));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    break;
                }
                _ = &mut deadline => {
                    set_last_error(&hub_home_bg, &server_name_bg, Some("Hết thời gian chờ OAuth callback (10 phút).".into()));
                    if let Ok(mut guard) = pending_sessions().lock() {
                        if guard.get(&key).is_some_and(|e| e.session.state == state) {
                            guard.remove(&key);
                        }
                    }
                    break;
                }
                accepted = listener.accept() => {
                    let Ok((mut socket, _)) = accepted else {
                        break;
                    };
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = socket.read(&mut buf).await else {
                        continue;
                    };
                    if n == 0 {
                        continue;
                    }
                    let req_text = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req_text.lines().next().unwrap_or("");
                    let target = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let (path_part, query_part) = target.split_once('?').unwrap_or((target, ""));
                    if path_part == "/favicon.ico" {
                        let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        continue;
                    }
                    if path_part != "/callback" && path_part != "/" {
                        let resp = html_response("404 Not Found", "Đường dẫn không hợp lệ", "Không tìm thấy callback endpoint.");
                        let _ = socket.write_all(resp.as_bytes()).await;
                        continue;
                    }
                    let params = parse_query_params(query_part);
                    if let Some(err) = params.get("error") {
                        let desc = params.get("error_description").map(String::as_str).unwrap_or("");
                        let msg = format!("OAuth bị từ chối ({err}) {desc}").trim().to_string();
                        set_last_error(&hub_home_bg, &server_name_bg, Some(msg.clone()));
                        if let Ok(mut guard) = pending_sessions().lock() {
                            guard.remove(&key);
                        }
                        let resp = html_response("400 Bad Request", "Đăng nhập OAuth thất bại", &escape_html(&msg));
                        let _ = socket.write_all(resp.as_bytes()).await;
                        break;
                    }
                    let recv_state = params.get("state").map(String::as_str).unwrap_or("");
                    if !constant_time_eq(recv_state.as_bytes(), session.state.as_bytes()) {
                        let msg = "Tham số state OAuth không khớp (CSRF protection).";
                        set_last_error(&hub_home_bg, &server_name_bg, Some(msg.to_string()));
                        let resp = html_response("400 Bad Request", "Phiên OAuth không hợp lệ", msg);
                        let _ = socket.write_all(resp.as_bytes()).await;
                        continue;
                    }
                    let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()) else {
                        let resp = html_response("400 Bad Request", "Thiếu mã code", "Callback URL không chứa tham số code.");
                        let _ = socket.write_all(resp.as_bytes()).await;
                        continue;
                    };

                    match exchange_code_and_persist(&hub_home_bg, &session, code).await {
                        Ok(_) => {
                            if let Ok(mut guard) = pending_sessions().lock() {
                                if guard.get(&key).is_some_and(|e| e.session.state == state) {
                                    guard.remove(&key);
                                }
                            }
                            let msg = format!("Đã kết nối OAuth thành công cho MCP server <b>{}</b>. Bạn có thể đóng tab này và quay lại Codex Hub.", escape_html(&server_name_bg));
                            let resp = html_response("200 OK", "Đăng nhập thành công", &msg);
                            let _ = socket.write_all(resp.as_bytes()).await;
                        }
                        Err(err) => {
                            set_last_error(&hub_home_bg, &server_name_bg, Some(err.clone()));
                            if let Ok(mut guard) = pending_sessions().lock() {
                                if guard.get(&key).is_some_and(|e| e.session.state == state) {
                                    guard.remove(&key);
                                }
                            }
                            let resp = html_response("500 Internal Server Error", "Đổi token thất bại", &escape_html(&err));
                            let _ = socket.write_all(resp.as_bytes()).await;
                        }
                    }
                    break;
                }
            }
        }
    });

    let browser_opened = if opts.open_browser {
        open_system_browser(&auth_url)
    } else {
        false
    };

    let status = get_mcp_oauth_status(hub_home, server_name);
    Ok(StartMcpOAuthResult {
        server_name: server_name.to_string(),
        status,
        auth_url,
        redirect_uri,
        browser_opened,
    })
}

/// Hoàn tất thủ công phiên OAuth bằng callback URL hoặc mã `code` (+ `state` tùy chọn).
pub async fn complete_mcp_oauth_flow(
    hub_home: &Path,
    server_name: &str,
    callback_url: Option<&str>,
    code: Option<&str>,
    state: Option<&str>,
) -> Result<McpOAuthStatus, HubError> {
    let key = session_key(hub_home, server_name);
    let session = {
        let guard = pending_sessions()
            .lock()
            .map_err(|_| HubError::Internal("Khóa phiên OAuth bị hỏng.".into()))?;
        guard.get(&key).map(|e| e.session.clone()).ok_or_else(|| {
            HubError::InvalidRequest(
                "Không có phiên OAuth nào đang chờ. Vui lòng bấm Đăng nhập OAuth trước.".into(),
            )
        })?
    };

    let (parsed_code, parsed_state) =
        if let Some(cb) = callback_url.map(str::trim).filter(|s| !s.is_empty()) {
            let query = if let Some((_, q)) = cb.split_once('?') {
                q
            } else {
                cb
            };
            let params = parse_query_params(query);
            if let Some(err) = params.get("error") {
                let desc = params
                    .get("error_description")
                    .map(String::as_str)
                    .unwrap_or("");
                let msg = format!("OAuth trả lỗi ({err}) {desc}").trim().to_string();
                set_last_error(hub_home, server_name, Some(msg.clone()));
                return Err(HubError::InvalidRequest(msg));
            }
            let c = params
                .get("code")
                .cloned()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    HubError::InvalidRequest("Callback URL không chứa tham số `code`.".into())
                })?;
            (c, params.get("state").cloned())
        } else if let Some(c) = code.map(str::trim).filter(|s| !s.is_empty()) {
            (
                c.to_string(),
                state
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            )
        } else {
            return Err(HubError::InvalidRequest(
                "Vui lòng dán callback URL hoặc mã code.".into(),
            ));
        };

    if let Some(ref st) = parsed_state {
        if !constant_time_eq(st.as_bytes(), session.state.as_bytes()) {
            return Err(HubError::InvalidRequest(
                "Tham số `state` không khớp với phiên OAuth đang chờ.".into(),
            ));
        }
    }

    exchange_code_and_persist(hub_home, &session, &parsed_code)
        .await
        .map_err(|e| {
            set_last_error(hub_home, server_name, Some(e.clone()));
            HubError::InvalidRequest(e)
        })?;
    cancel_pending_session(hub_home, server_name);
    Ok(get_mcp_oauth_status(hub_home, server_name))
}

fn get_mcp_oauth_status_inner(hub_home: &Path, server_name: &str) -> McpOAuthStatus {
    let key = session_key(hub_home, server_name);
    let pending_info = pending_sessions().lock().ok().and_then(|guard| {
        guard.get(&key).map(|e| {
            (
                e.session.auth_url.clone(),
                e.session.redirect_uri.clone(),
                e.session.authorization_server.clone(),
            )
        })
    });
    let last_error = get_last_error(hub_home, server_name);
    if let Some((auth_url, redirect_uri, auth_srv)) = pending_info {
        return McpOAuthStatus {
            state: McpOAuthState::Pending,
            expires_at_ms: None,
            has_refresh_token: false,
            scope: None,
            authorization_server: Some(auth_srv),
            pending_auth_url: Some(auth_url),
            pending_redirect_uri: Some(redirect_uri),
            last_error,
        };
    }

    let store = load_store(hub_home);
    if let Some(rec) = store.servers.get(server_name) {
        let now = now_ms();
        let is_expired = rec.expires_at_ms.is_some_and(|exp| exp <= now);
        let state = if is_expired && rec.refresh_token.is_none() {
            McpOAuthState::Expired
        } else {
            McpOAuthState::Connected
        };
        return McpOAuthStatus {
            state,
            expires_at_ms: rec.expires_at_ms,
            has_refresh_token: rec.refresh_token.as_ref().is_some_and(|s| !s.is_empty()),
            scope: rec.scope.clone(),
            authorization_server: Some(rec.authorization_server.clone()),
            pending_auth_url: None,
            pending_redirect_uri: None,
            last_error,
        };
    }

    McpOAuthStatus {
        state: McpOAuthState::NotLoggedIn,
        last_error,
        ..Default::default()
    }
}

/// Lấy trạng thái OAuth an toàn cho 1 HTTP MCP server (không bao giờ trả token/secret).
pub fn get_mcp_oauth_status(hub_home: &Path, server_name: &str) -> McpOAuthStatus {
    get_mcp_oauth_status_inner(hub_home, server_name)
}

/// Xóa token OAuth đã lưu và hủy phiên chờ (nếu có) của 1 MCP server.
pub fn logout_mcp_oauth(hub_home: &Path, server_name: &str) -> Result<bool, HubError> {
    cancel_pending_session(hub_home, server_name);
    set_last_error(hub_home, server_name, None);
    let path = mcp_oauth_store_path(hub_home);
    if !path.exists() {
        return Ok(false);
    }
    let mut store = load_store(hub_home);
    let removed = store.servers.remove(server_name).is_some();
    if removed {
        save_store(hub_home, &store)?;
    }
    Ok(removed)
}

/// Làm mới `access_token` bằng `refresh_token` đã lưu trong `<hub_home>/mcp-oauth.json`.
pub async fn refresh_mcp_oauth_token(hub_home: &Path, server_name: &str) -> Result<String, String> {
    let _guard = store_lock().lock().await;
    let mut store = load_store(hub_home);
    let Some(rec) = store.servers.get(server_name).cloned() else {
        return Err("Chưa có phiên OAuth nào được lưu cho MCP server này.".to_string());
    };
    let Some(refresh_token) = rec.refresh_token.clone().filter(|s| !s.trim().is_empty()) else {
        return Err(
            "Token OAuth đã hết hạn và server không cấp refresh_token. Vui lòng đăng nhập lại."
                .to_string(),
        );
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let mut form = vec![
        ("grant_type".to_string(), "refresh_token".to_string()),
        ("refresh_token".to_string(), refresh_token.clone()),
    ];
    if let Some(ref res) = rec.resource {
        form.push(("resource".to_string(), res.clone()));
    }
    let tok = post_token_request(
        &client,
        &rec.token_endpoint,
        &rec.client_id,
        rec.client_secret.as_deref(),
        rec.token_endpoint_auth_method.as_deref(),
        form,
    )
    .await
    .inspect_err(|e| {
        set_last_error(hub_home, server_name, Some(e.clone()));
    })?;

    let now = now_ms();
    let new_access = tok.access_token.clone();
    let updated = McpOAuthRecord {
        access_token: tok.access_token,
        refresh_token: tok.refresh_token.or(Some(refresh_token)),
        token_type: tok.token_type.unwrap_or(rec.token_type),
        scope: tok.scope.or(rec.scope),
        expires_at_ms: tok.expires_in.map(|sec| now.saturating_add(sec * 1000)),
        updated_at_ms: now,
        ..rec
    };
    store.servers.insert(server_name.to_string(), updated);
    save_store(hub_home, &store).map_err(|e| e.to_string())?;
    set_last_error(hub_home, server_name, None);
    Ok(new_access)
}

fn has_authorization_header(headers: &BTreeMap<String, String>) -> bool {
    headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && !v.trim().is_empty())
}

/// Tạo map headers hiệu lực cho request HTTP MCP.
/// Thứ tự ưu tiên:
/// 1. Header `Authorization` cấu hình tường minh trong `cfg.headers`.
/// 2. Biến môi trường `cfg.bearer_token_env_var`.
/// 3. Token OAuth 2.0 đã lưu trong `<hub_home>/mcp-oauth.json` (tự refresh nếu sắp hết hạn).
///
/// Trả về `(headers, used_oauth)` để caller biết có nên retry refresh 1 lần khi nhận `401`.
pub async fn resolve_http_mcp_headers(
    hub_home: &Path,
    cfg: &McpServerConfig,
) -> (BTreeMap<String, String>, bool) {
    let mut headers = cfg.headers.clone();
    if has_authorization_header(&headers) {
        return (headers, false);
    }

    if let Some(env_var) = cfg
        .bearer_token_env_var
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(token) = std::env::var(env_var) {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                headers.insert("Authorization".to_string(), format!("Bearer {trimmed}"));
                return (headers, false);
            }
        }
    }

    let rec = load_store(hub_home).servers.get(&cfg.name).cloned();
    let Some(rec) = rec else {
        return (headers, false);
    };

    let needs_refresh = rec
        .expires_at_ms
        .is_some_and(|exp| exp <= now_ms().saturating_add(EXPIRY_SKEW_MS))
        && rec.refresh_token.as_ref().is_some_and(|s| !s.is_empty());

    let access_token = if needs_refresh {
        refresh_mcp_oauth_token(hub_home, &cfg.name)
            .await
            .unwrap_or(rec.access_token)
    } else {
        rec.access_token
    };

    if !access_token.trim().is_empty() {
        headers.insert(
            "Authorization".to_string(),
            format!("Bearer {access_token}"),
        );
        return (headers, true);
    }

    (headers, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_toml::{
        call_mcp_tool_with_options, list_mcp_tools_with_hub_home, test_mcp_server_with_hub_home,
        McpToolPolicy, McpTransport,
    };
    use std::sync::Arc;
    use tokio::sync::Mutex as TokioMutex;
    use uuid::Uuid;

    #[test]
    fn parses_www_authenticate_bearer_header() {
        let parsed = parse_www_authenticate_bearer(
            r#"Bearer error="invalid_token", resource_metadata="https://mcp.trello.com/.well-known/oauth-protected-resource", scope="read write""#,
        );
        assert_eq!(
            parsed.resource_metadata.as_deref(),
            Some("https://mcp.trello.com/.well-known/oauth-protected-resource")
        );
        assert_eq!(parsed.scope.as_deref(), Some("read write"));
    }

    #[tokio::test]
    async fn full_oauth_pkce_dcr_flow_auto_refresh_and_logout() {
        let base = std::env::temp_dir().join(format!("codex-hub-mcp-oauth-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        fs::create_dir_all(&hub_home).unwrap();

        let active_token = Arc::new(TokioMutex::new("access_tok_1".to_string()));
        let expected_challenge = Arc::new(TokioMutex::new(String::new()));
        let refresh_count = Arc::new(TokioMutex::new(0usize));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://{addr}");

        let active_token_srv = Arc::clone(&active_token);
        let expected_challenge_srv = Arc::clone(&expected_challenge);
        let refresh_count_srv = Arc::clone(&refresh_count);
        let origin_srv = origin.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 16384];
                let Ok(n) = sock.read(&mut buf).await else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let first_line = head.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let auth_header = head
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                    .map(|l| l.split_once(':').map(|(_, v)| v.trim()).unwrap_or(""))
                    .unwrap_or("")
                    .to_string();

                let (status, extra_hdr, resp_body) = match (method, path) {
                    ("GET", "/.well-known/oauth-protected-resource") => (
                        "200 OK",
                        "".to_string(),
                        json!({
                            "resource": format!("{origin_srv}/mcp"),
                            "authorization_servers": [origin_srv],
                            "scopes_supported": ["boards:read"]
                        })
                        .to_string(),
                    ),
                    ("GET", "/.well-known/oauth-authorization-server") => (
                        "200 OK",
                        "".to_string(),
                        json!({
                            "issuer": origin_srv,
                            "authorization_endpoint": format!("{origin_srv}/authorize"),
                            "token_endpoint": format!("{origin_srv}/token"),
                            "registration_endpoint": format!("{origin_srv}/register"),
                            "scopes_supported": ["boards:read"]
                        })
                        .to_string(),
                    ),
                    ("POST", "/register") => (
                        "201 Created",
                        "".to_string(),
                        json!({
                            "client_id": "dcr-client-123",
                            "token_endpoint_auth_method": "none"
                        })
                        .to_string(),
                    ),
                    ("POST", "/token") => {
                        let params = parse_query_params(body);
                        let grant = params.get("grant_type").map(String::as_str).unwrap_or("");
                        if grant == "authorization_code" {
                            let verifier = params.get("code_verifier").cloned().unwrap_or_default();
                            let got_challenge = pkce_challenge_s256(&verifier);
                            let want_challenge = expected_challenge_srv.lock().await.clone();
                            assert_eq!(got_challenge, want_challenge, "PKCE S256 mismatch");
                            assert_eq!(
                                params.get("code").map(String::as_str),
                                Some("auth-code-99")
                            );
                            (
                                "200 OK",
                                "".to_string(),
                                json!({
                                    "access_token": "access_tok_1",
                                    "refresh_token": "refresh_tok_1",
                                    "token_type": "Bearer",
                                    "expires_in": 3600,
                                    "scope": "boards:read"
                                })
                                .to_string(),
                            )
                        } else if grant == "refresh_token" {
                            assert_eq!(
                                params.get("refresh_token").map(String::as_str),
                                Some("refresh_tok_1")
                            );
                            *refresh_count_srv.lock().await += 1;
                            (
                                "200 OK",
                                "".to_string(),
                                json!({
                                    "access_token": "access_tok_2",
                                    "refresh_token": "refresh_tok_2",
                                    "token_type": "Bearer",
                                    "expires_in": 3600
                                })
                                .to_string(),
                            )
                        } else {
                            (
                                "400 Bad Request",
                                "".to_string(),
                                json!({"error": "unsupported_grant_type"}).to_string(),
                            )
                        }
                    }
                    ("POST", "/mcp") => {
                        let valid_tok = active_token_srv.lock().await.clone();
                        if auth_header != format!("Bearer {valid_tok}") {
                            (
                                "401 Unauthorized",
                                format!(
                                    "WWW-Authenticate: Bearer resource_metadata=\"{origin_srv}/.well-known/oauth-protected-resource\", scope=\"boards:read\"\r\n"
                                ),
                                json!({"error": "unauthorized"}).to_string(),
                            )
                        } else {
                            let req_json: Value = serde_json::from_str(body).unwrap_or_default();
                            let rpc_method =
                                req_json.get("method").and_then(Value::as_str).unwrap_or("");
                            match rpc_method {
                                "initialize" => (
                                    "200 OK",
                                    "Mcp-Session-Id: sess-oauth\r\n".to_string(),
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": 1,
                                        "result": { "protocolVersion": "2024-11-05", "serverInfo": { "name": "mock-trello" } }
                                    })
                                    .to_string(),
                                ),
                                "notifications/initialized" => ("202 Accepted", "".to_string(), "{}".to_string()),
                                "tools/list" => (
                                    "200 OK",
                                    "".to_string(),
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": 2,
                                        "result": { "tools": [{ "name": "list_boards", "description": "List boards", "inputSchema": { "type": "object" } }] }
                                    })
                                    .to_string(),
                                ),
                                "tools/call" => (
                                    "200 OK",
                                    "".to_string(),
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": 2,
                                        "result": { "content": [{ "type": "text", "text": "boards:opensource" }] }
                                    })
                                    .to_string(),
                                ),
                                _ => ("200 OK", "".to_string(), "{}".to_string()),
                            }
                        }
                    }
                    _ => ("404 Not Found", "".to_string(), "{}".to_string()),
                };

                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });

        let server_url = format!("{origin}/mcp");
        let start = start_mcp_oauth_flow(
            &hub_home,
            "trello-mock",
            &server_url,
            StartMcpOAuthOptions {
                open_browser: false,
                ..Default::default()
            },
        )
        .await
        .expect("start oauth");
        assert_eq!(start.status.state, McpOAuthState::Pending);
        assert!(!start.browser_opened);

        let auth_query = start.auth_url.split_once('?').unwrap().1;
        let auth_params = parse_query_params(auth_query);
        let state_val = auth_params.get("state").cloned().unwrap();
        let challenge = auth_params.get("code_challenge").cloned().unwrap();
        *expected_challenge.lock().await = challenge;

        // Giả lập trình duyệt redirect về loopback callback.
        let cb_url = format!("{}?code=auth-code-99&state={state_val}", start.redirect_uri);
        let cb_resp = reqwest::get(&cb_url).await.expect("callback get");
        assert!(cb_resp.status().is_success());

        // Chờ task nền hoàn tất ghi tệp token.
        tokio::time::sleep(Duration::from_millis(80)).await;
        let status = get_mcp_oauth_status(&hub_home, "trello-mock");
        assert_eq!(status.state, McpOAuthState::Connected);
        assert!(status.has_refresh_token);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(mcp_oauth_store_path(&hub_home))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let cfg = McpServerConfig {
            name: "trello-mock".into(),
            enabled: true,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            cwd: None,
            url: Some(server_url.clone()),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: None,
            policy: McpToolPolicy::Allow,
            timeout_sec: Some(5),
            managed_by_hub: true,
        };

        let inspect = test_mcp_server_with_hub_home(&cfg, Some(&hub_home)).await;
        assert!(inspect.ok, "inspect error: {:?}", inspect.error);
        assert_eq!(inspect.tools, vec!["list_boards".to_string()]);

        // Xoay token phía server để ép auto-refresh trên 401.
        *active_token.lock().await = "access_tok_2".to_string();
        let tools = list_mcp_tools_with_hub_home(&cfg, 5, Some(&hub_home))
            .await
            .expect("list after 401 refresh");
        assert_eq!(tools.len(), 1);
        assert_eq!(*refresh_count.lock().await, 1);

        let call_out =
            call_mcp_tool_with_options(&cfg, "list_boards", json!({}), None, Some(&hub_home))
                .await
                .expect("call tool after refresh");
        assert_eq!(call_out, "boards:opensource");

        // Kiểm tra manual complete flow.
        let start2 = start_mcp_oauth_flow(
            &hub_home,
            "trello-mock",
            &server_url,
            StartMcpOAuthOptions {
                open_browser: false,
                ..Default::default()
            },
        )
        .await
        .expect("start oauth 2");
        let auth_params2 = parse_query_params(start2.auth_url.split_once('?').unwrap().1);
        *expected_challenge.lock().await = auth_params2.get("code_challenge").cloned().unwrap();
        let state2 = auth_params2.get("state").cloned().unwrap();
        let manual_cb = format!("{}?code=auth-code-99&state={state2}", start2.redirect_uri);
        let manual_status =
            complete_mcp_oauth_flow(&hub_home, "trello-mock", Some(&manual_cb), None, None)
                .await
                .expect("manual complete");
        assert_eq!(manual_status.state, McpOAuthState::Connected);

        // Kiểm tra logout.
        assert!(logout_mcp_oauth(&hub_home, "trello-mock").expect("logout"));
        assert_eq!(
            get_mcp_oauth_status(&hub_home, "trello-mock").state,
            McpOAuthState::NotLoggedIn
        );

        srv.abort();
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn bearer_token_env_var_attaches_header_without_oauth() {
        let base = std::env::temp_dir().join(format!("codex-hub-mcp-env-{}", Uuid::new_v4()));
        let hub_home = base.join("hub");
        fs::create_dir_all(&hub_home).unwrap();
        let var_name = format!("CODEX_HUB_TEST_BEARER_{}", Uuid::new_v4().simple());
        std::env::set_var(&var_name, "env-secret-token");

        let cfg = McpServerConfig {
            name: "env-srv".into(),
            enabled: true,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            cwd: None,
            url: Some("https://example.com/mcp".into()),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            bearer_token_env_var: Some(var_name.clone()),
            policy: McpToolPolicy::Allow,
            timeout_sec: Some(5),
            managed_by_hub: true,
        };

        let (hdrs, used_oauth) = resolve_http_mcp_headers(&hub_home, &cfg).await;
        assert!(!used_oauth);
        assert_eq!(
            hdrs.get("Authorization").map(String::as_str),
            Some("Bearer env-secret-token")
        );

        std::env::remove_var(&var_name);
        let _ = fs::remove_dir_all(&base);
    }
}
