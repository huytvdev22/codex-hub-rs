# 062 — Hỗ trợ OAuth 2.0 (PKCE/DCR/Auto-Refresh) và `bearer_token_env_var` cho HTTP MCP Servers

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card #13 (`utYYB6fh`)
> **Phạm vi:** `hub-codex-integration`, `hub-assistant`, `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Không kết nối được các HTTP MCP server yêu cầu OAuth 2.0 (như Trello MCP chính thức) hoặc biến môi trường Bearer token mà không dán token tĩnh vào `config.toml`.
- **Nguyên nhân gốc rễ:** `hub-codex-integration` trước đây chỉ gửi `cfg.headers` tĩnh, chưa parse/serialize `bearer_token_env_var`, chưa có luồng khám phá metadata OAuth 2.0, DCR, PKCE S256 hay tự động refresh token trên `401`.
- **Cách sửa:** Thêm module `mcp_oauth.rs` lưu token `0600` trong `~/.codex-hub/mcp-oauth.json` (PKCE S256, DCR RFC 7591, fallback nhập `clientId`/dán callback URL thủ công, auto-refresh trên `401` & sắp hết hạn), hỗ trợ `bearer_token_env_var` trong TOML, thêm 4 route OpenAPI 3.0.3 `/admin/mcp/{name}/oauth/*` (tuyệt đối không lộ token) và UI đăng nhập/đăng xuất OAuth trong Ecosystem.

## Thay đổi chính
1. **`crates/hub-codex-integration/src/mcp_oauth.rs` & `mcp_toml.rs`:**
   - Lưu token nguyên tử tại `<hub_home>/mcp-oauth.json` qua `atomic_write_private_file` (`0700`/`0600`).
   - Discovery qua `WWW-Authenticate` (`resource_metadata`), `/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server` và `/.well-known/openid-configuration`.
   - Ưu tiên DCR (`registration_endpoint`), hỗ trợ fallback `clientId`/`clientSecret`/`scopes`.
   - Loopback callback `127.0.0.1:<ephemeral>/callback` kèm CSRF `state` (`constant_time_eq`) và manual fallback `complete_mcp_oauth_flow`.
   - Hỗ trợ `bearer_token_env_var` trong `[mcp_servers.<name>]` và retry refresh 1 lần trên HTTP `401`.
2. **`crates/hub-assistant/src/mcp_runtime.rs`:**
   - Truyền `hub_home` vào discovery và execution HTTP MCP; đưa `mcp-oauth.json` vào `McpConfigFingerprint` để hủy cache ngay khi đăng nhập/refresh/đăng xuất.
3. **`crates/hub-api`:**
   - Thêm 4 route có `utoipa::path` & `BearerAuth`: `POST /admin/mcp/{name}/oauth/start`, `GET /admin/mcp/{name}/oauth/status`, `POST /admin/mcp/{name}/oauth/complete`, `POST /admin/mcp/{name}/oauth/logout`.
   - `McpServerDto` bổ sung `bearerTokenEnvVar` và `oauthStatus` (chỉ trả metadata an toàn).
4. **`apps/hub-desktop`:**
   - Form HTTP MCP thêm ô `bearerTokenEnvVar`.
   - Bảng MCP thêm badge trạng thái OAuth, nút Đăng nhập/Đăng xuất, khung sao chép link / dán callback URL thủ công / tùy chọn Client ID dự phòng và polling tự động gọi `testMcp`.

## Kiểm thử tự động
- `full_oauth_pkce_dcr_flow_auto_refresh_and_logout` (mock server RFC 9728 + RFC 8414 + DCR + PKCE S256 + `401` refresh + manual complete + logout + file mode `0600`).
- `bearer_token_env_var_attaches_header_without_oauth` & `bearer_token_env_var_roundtrips_through_toml`.
- `mcp_oauth_routes_never_leak_tokens_or_secrets` & OpenAPI 3.0.3 route parity test.
