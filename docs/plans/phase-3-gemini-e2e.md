# Kế Hoạch Chặng 3 — MVP 1: Gemini End-to-End (`adapter-gemini` + `hub-turn-engine` + `hub-api`)

## Mục tiêu
Hoàn thiện toàn bộ đường ống xử lý để có thể đăng nhập và kiểm thử trực tiếp với **Google Gemini Web** lẫn **`codex exec`**: Dual-UI EN/VI `adapter-gemini`, động cơ điều phối `WebTurnEngine` (failover, protocol retry, adaptive re-anchor, telemetry), HTTP/SSE Gateway `hub-api` (Axum + Utoipa **OpenAPI 3.0.3**) và các lệnh CLI `codex-hub serve` / `codex-hub gemini-check`.

## Checklist
- [x] Bổ sung workspace dependencies: `axum`, `tokio-stream`, `tower`, `tower-http`, `utoipa`, `hub-turn-engine`.
- [x] `crates/adapters/adapter-gemini`:
  - [x] `selectors.rs`: selector Dual-UI (Angular/Quill + React Base UI/Lexical), EN/VI, `strip_gemini_ui_icon_tokens`.
  - [x] `url.rs`: parse/build conversation URL, phát hiện auth redirect & Guest DOM, đóng `discovery-card-dialog`.
  - [x] `capability.rs`: 0-click fast-path, `VerifiedCdpClick` mở/chọn Mode Picker, hover submenu Thinking (`Low`/`Medium`/`High` EN/VI), Temporary Chat best-effort.
  - [x] `model_discovery.rs`: cài đặt `ModelDiscoveryProvider` (lọc `upsell_*`, ưu tiên `gemini/auto` priority `0`, hỗ trợ giao diện cổ điển `Fast`/`Thinking`/`Pro`).
  - [x] `usage_limit.rs`: cài đặt `UsageLimitProvider` (`/usage` DOM snapshot + nhận diện limit EN/VI + tách gợi ý `reset_at`).
  - [x] `observer.rs`: lọc `thinking-overlay`/`model-thoughts`/`.code-block-decoration`, reset idle khi đang think/stream, ưu tiên `clipboard-copy` cô lập OS -> fallback `dom-markdown` (`htmd`) -> `dom-text`, bổ sung diagnostic khi timeout.
  - [x] Live Chrome integration test (`live_mock_gemini_dual_ui_end_to_end`) PASS trên Google Chrome 159 (~2.13s).
- [x] `crates/hub-turn-engine`:
  - [x] `telemetry.rs`: ghi `logs/performance.jsonl`, `logs/response-parse.jsonl`, `logs/turn-traces/<trace_id>.json` (quyền `0600`).
  - [x] `catalog.rs`: `models-catalog.json` (luôn xếp `auto` ở `priority: 0`, override/toggle/reset).
  - [x] `conversation.rs`: `ConversationRegistry` & Adaptive Re-Anchor (#223).
  - [x] `engine.rs`: `WebTurnEngine` (profile failover, protocol retry 1 lượt, heartbeat SSE, cancel/drain, `refresh_models`, `refresh_limits`).
- [x] `crates/hub-api`:
  - [x] `schema.rs`: toàn bộ DTO `utoipa::ToSchema` & `hub_error_to_http`.
  - [x] `sse.rs`: OpenAI Responses SSE chuẩn cho Codex CLI (`response.created`, `response.heartbeat`, `output_text.delta`, `function_call`, `custom_tool_call` cho `apply_patch`, `compaction`, `response.completed`, `response.failed`).
  - [x] `routes.rs`: 20 thao tác trên 19 paths + `/openapi.json` (`/swagger.json`) chuẩn `3.0.3` + `/docs` (`/swagger`) HTML Swagger UI.
  - [x] Test tự động `openapi_3_0_3_matches_every_registered_axum_route` & E2E HTTP/SSE/tool/compact/drain PASS.
- [x] `crates/hub-cli` (`codex-hub`):
  - [x] `codex-hub serve [--host] [--port] [--headed]` (graceful shutdown Ctrl+C / `POST /admin/shutdown`).
  - [x] `codex-hub gemini-check [--profile] [--refresh-models] [--check-limits] [--prompt] [--headed] [--json]`.
- [x] Ghi nhận troubleshooting thực chiến: [001-cdp-reconnect-input-stall.md](../troubleshooting/001-cdp-reconnect-input-stall.md).

## Kết quả kiểm định thực tế (Mac M1, Google Chrome 159.0.8154.110)
- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS (0 warnings)**
- `cargo test --workspace`: **PASS (48/48 tests)** (`adapter-gemini`: 12, `hub-api`: 2, `hub-browser-host`: 12, `hub-cdp`: 12, `hub-core`: 4, `hub-protocol`: 4, `hub-turn-engine`: 2)
- `codex-hub cdp-smoke --json`: **PASS** (`totalMs: 1381`, `orphanPidsRemaining: []`)
- `codex-hub gemini-check --json` (chưa có profile): trả JSON lỗi + hướng dẫn `codex-hub profiles login gemini main`
- `codex-hub serve --port 17849`:
  - `GET /healthz`: `{"ok":true,"status":"running","draining":false,"activeTurns":0,"version":"0.1.0"}`
  - `GET /openapi.json`: `openapi: "3.0.3"`, `pathCount: 19`
  - `GET /v1/models`: `gemini/auto` ở đầu (`priority: 0`)
  - `GET /v1/limits`: `200 OK`
  - `GET /docs`: `HTTP 200`
  - `POST /admin/shutdown`: thoát êm ái `exit code 0`, `0` tiến trình mồ côi.

## Bước kế tiếp
- Bạn đăng nhập tài khoản Gemini thật bằng `cargo run -p hub-cli -- profiles login gemini main` rồi chạy `gemini-check` / `serve` + `codex exec` để nghiệm thu thực chiến với Google Gemini Web.
- Sau đó tiến sang **Chặng 4 — Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19)**.
