# Chặng 8 — Vá 3 lỗi thực chiến & Hệ sinh thái Ecosystem (`v1.2`)

> **Ngày hoàn tất:** 2026-12-20  
> **Trạng thái:** ✅ Hoàn tất (đã qua `fmt`, `clippy -D warnings`, `cargo test --workspace`, `npm run build`, build `--release` CLI + Desktop, test trùng cổng `17945` và test CLI `assistant` + `mcp` stdio)  
> **Liên quan:** [ROADMAP.md](./ROADMAP.md) · [FEATURE_PARITY_MATRIX.md](./FEATURE_PARITY_MATRIX.md) · [004-desktop-port-conflict-and-chrome-idle-tabs.md](../troubleshooting/004-desktop-port-conflict-and-chrome-idle-tabs.md)

## 1. Phần A — Vá dứt điểm 3 điểm nóng thực chiến từ 7A/7B
1. **Không nuốt lỗi bind cổng trong `apps/hub-desktop`:**
   - `apps/hub-desktop/src-tauri/src/lib.rs`: thay `let _ = serve_api(...)` bằng bắt lỗi chi tiết, lưu `startup_error` vào `DesktopRuntimeState` (trả qua `get_gateway_info`) và emit event `gateway-startup-error`.
   - `apps/hub-desktop/src/App.tsx` & `SetupPage.tsx`: hiện banner đỏ + badge **`Port Conflict`** khi trùng cổng, đồng thời ẩn banner báo giả *"Chưa tìm thấy Chrome"*.
2. **Giảm RAM Chrome khi `activeTurns: 1` & triệt tiêu `<defunct>` zombie:**
   - `crates/hub-browser-host/src/host.rs` & `pool.rs`: thêm `close_idle_targets_on_profile` đóng các tab idle cũ trên cùng profile trước khi tạo tab mới; không đưa tab Gemini nặng vào `FreshSurfacePool` khi `lowResource` bật hoặc profile đã có ≥ 1 tab; thêm `kill_on_drop(true)` cho `Command` và `try_wait()` trong `Drop`.
3. **Cooldown/cache 15 phút cho `Limits` (`/usage`):**
   - `crates/hub-turn-engine/src/engine.rs`: cache mặc định `15` phút (tự động backoff `30` phút nếu lần trước gặp *unusual traffic* / *not a robot*).
   - `crates/hub-api/src/schema.rs` & `routes.rs`: thêm `force: bool` trên `RefreshTargetRequest`; nút **"Kiểm tra lại Gemini (Force)"** trên `MonitoringPage.tsx` gửi `force: true` khi user chủ động ép quét.

## 2. Phần B — Triển khai Chặng 8 (`v1.2`)
1. **MCP Servers Manager + TOML Codec (`crates/hub-codex-integration/src/mcp_toml.rs`):**
   - Đọc/ghi an toàn bảng `[mcp_servers.<name>]`, `.env`, `.http_headers` trong `~/.codex/config.toml` (giữ nguyên comment/bảng khác).
   - Lưu metadata `policy` (`ask`/`allow`/`deny`) và cấu hình server tạm tắt tại `~/.codex-hub/mcp-meta.json` (`0600`).
   - Hỗ trợ CRUD, toggle bật/tắt không mất cấu hình, import JSON ngoài (Claude Desktop / Cursor / VS Code) và `test_mcp_server` qua JSON-RPC 2.0 `initialize` + `tools/list` (timeout 5s).
   - Bổ sung `set_codex_auto_compact_disabled` (`model_auto_compact_token_limit = 0`).
2. **Personalization, Skills Manager, Assistant Threads/Audit & Telegram Pairing:**
   - `crates/hub-assistant/src/personalization.rs` (`personalization.json`, `0600`) — chỉ ghép prefix vào Assistant khi user đã tùy chỉnh lưu file.
   - `crates/hub-assistant/src/skills.rs` (`skills-config.json`, `0600`) — quét `SKILL.md` đa thư mục (`~/.codex-hub/skills`, `~/.codex/skills`, `extra_dirs`), toggle, thêm/bớt thư mục, đồng bộ bundled skills (`codex-hub-bridge`, `codex-hub-mcp`).
   - `crates/hub-assistant/src/lib.rs`: mở rộng `AssistantConfig` (`codexMcpEnabled`, `memoryEnabled`, `skillsEnabled`, `securityFullAccess`), lưu `assistant-threads.json` & `logs/assistant-audit.jsonl`.
   - `crates/hub-telegram/src/lib.rs`: thêm luồng ghép đôi nhanh `/pair <CODE>` (TTL 10 phút), tự thêm `chat_id` vào `allowed_chat_ids`.
3. **HTTP API (`crates/hub-api/src/ecosystem_routes.rs`):**
   - Thêm 20 endpoint quản trị mới dưới `BearerAuth`: `/admin/mcp*`, `/admin/personalization`, `/admin/skills*`, `/admin/assistant/{threads,audit}`, `/admin/telegram/pair/{start,status,cancel}`, `/admin/doctor`, `/admin/codex/auto-compact`.
   - Mở rộng `HubSettingsDto` thêm 7 cờ nâng cao & `AssistantConfigDto` thêm 4 trường mới (tất cả `#[serde(default)]`).
4. **CLI mới (`crates/hub-cli/src/main.rs` & `mcp_stdio.rs`):**
   - `codex-hub assistant <serve|setup|doctor|status> [--json]`
   - `codex-hub mcp <schedule|assistant-telegram|telegram>` (JSON-RPC 2.0 stdio server).
5. **Desktop UI (`apps/hub-desktop`):**
   - Trang mới **[EcosystemPage.tsx](../../apps/hub-desktop/src/pages/EcosystemPage.tsx)** (MCP Servers · Personalization · Skills).
   - Trang mới **[AssistantPage.tsx](../../apps/hub-desktop/src/pages/AssistantPage.tsx)** (Overview & Security `Full access`, Telegram Pairing, Threads & Activity Audit).
   - Nâng cấp **[SettingsPage.tsx](../../apps/hub-desktop/src/pages/SettingsPage.tsx)** (7 cờ nâng cao, `stallTimeoutSec`, Disable Codex auto-compact, `Cancel all active turns`, `Uninstall Codex Integration`, `Doctor`).

## 3. Kết quả kiểm định & test thực tế
- `cargo fmt --all -- --check` & `src-tauri fmt`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings` & `src-tauri clippy`: **PASS** (0 warnings)
- `cargo test --workspace`: **PASS 100%** (gồm test parity OpenAPI `3.0.3`, cache `/usage` 15 phút, `mcp_toml`, `personalization`, `skills`, `hub-assistant`, `hub-api`)
- `cd apps/hub-desktop && npm run build`: **PASS** (`1.12s`)
- Build `--release` `codex-hub` (`56.42s`) & `hub-desktop` (`1m 09s`): **PASS**
- **Test trùng cổng `17945` (`hub-desktop` `--release`):** in đúng thông báo `"[codex-hub-desktop] Cổng 17945 đang bị tiến trình khác chiếm..."`, app không crash âm thầm.
- **Test CLI Chặng 8 (trên `CODEX_HUB_HOME` tạm):**
  - `assistant setup --model gemini/auto --json` → đồng bộ 2 bundled skills (`codex-hub-bridge`, `codex-hub-mcp`)
  - `assistant status --json` → quét đúng `5` skills (2 bundled + 3 trong `~/.codex/skills`)
  - `assistant doctor --json` → báo đúng cấu hình & cảnh báo chưa có profile
  - `mcp schedule` & `mcp telegram` (stdio JSON-RPC `initialize` + `tools/list`) → **PASS**
