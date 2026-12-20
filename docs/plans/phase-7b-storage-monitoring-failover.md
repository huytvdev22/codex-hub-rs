# Đợt 7B — Storage, Monitoring, Failover Persistence & Protocol/API Polish (`v1.1b`)

> **Ngày hoàn tất:** 2026-12-20  
> **Trạng thái:** ✅ Hoàn tất (đã qua `fmt`, `clippy -D warnings`, `cargo test --workspace`, `npm run build`, build `--release` CLI + Desktop và smoke test live trên cổng tách biệt `17943`)  
> **Liên quan:** [ROADMAP.md](./ROADMAP.md) · [FEATURE_PARITY_MATRIX.md](./FEATURE_PARITY_MATRIX.md)

## 1. Các hạng mục đã triển khai

### 1.1. Storage Cleanup & Persistent Failover (`crates/hub-browser-host`)
- **`crates/hub-browser-host/src/storage.rs`**:
  - `inspect_storage`: báo cáo dung lượng `profiles/`, `logs/`, `browser/`, cache có thể dọn và các thư mục mồ côi (`meta.json` bị thiếu hoặc tên provider không hợp lệ).
  - `clear_profile_caches`: chỉ xóa các thư mục cache thuần của Chromium (`Cache`, `Code Cache`, `GPUCache`, `ShaderCache`, `Dawn*`, `Crashpad`, `Service Worker/CacheStorage`, `blob_storage`...), **tuyệt đối giữ nguyên** `Cookies`, `Network/Cookies`, `Local Storage`, `Session Storage`, `IndexedDB`, `Login Data`, `Preferences` và `meta.json`.
  - `remove_orphan_storage`: xóa an toàn thư mục mồ côi sau khi kiểm tra canonical path nằm bên trong `<hub_home>/profiles`.
- **`crates/hub-browser-host/src/failover_stores.rs` & `failover.rs`**:
  - Mở rộng `FailoverSettings` với `auto_switch_providers` và `load_balance_providers` (rỗng = áp dụng mọi provider).
  - Thêm 3 store bền vững (`0600`): `ProfileFailoverSettingsStore` (`failover-settings.json`), `ProfileQuotaCycleStore` (`quota-cycles.json`) và `ThreadProfileBindingStore` (`thread-profile-bindings.json`, LRU 500).
  - Thêm `ProfileFailoverCoordinator::with_hub_home(...)` và `update_settings(...)` (cập nhật RwLock + lưu atomic ra đĩa).

### 1.2. Protocol Polish (`crates/hub-protocol`)
- **`trim_head_tail(text, max_chars, head_ratio)`** trong `prompt.rs`: cắt giữ đầu/đuôi theo tỷ lệ từng mục (`tool_results`, `history`, `final_prompt`).
- **`skills.describe` catalog helper** trong `prompt.rs`: thêm `SkillCatalogEntry` & `PromptCompileInput::skills`, sinh khối `[KỸ NĂNG KHẢ DỤNG]` rút gọn ở Turn 1.
- **Silent `exit 1` no-match guard** (`is_silent_search_no_match`): tự chèn ghi chú khi lệnh `rg`/`grep`/`findstr`/`Select-String` trả `exit code 1` với stdout rỗng.
- **Local `thread_title` synthesis** (`crates/hub-protocol/src/thread_title.rs`): xử lý cục bộ yêu cầu đặt tên thread của Codex CLI (JSON hoặc plain text) ngay trong `WebTurnEngine` ở `0ms`, **không mở trình duyệt Chrome**.

### 1.3. State Stores & Monitoring Telemetry (`crates/hub-turn-engine`)
- **`crates/hub-turn-engine/src/state_stores.rs`**:
  - `ThreadProviderBindingStore` (`thread-provider-bindings.json`, LRU 500)
  - `V2ConversationStore` (`v2-conversations.json`, LRU 500)
  - `ResponsesStateStore` (`responses-state.json`, LRU 500)
- **`crates/hub-turn-engine/src/telemetry.rs`**:
  - **Usage**: tách `chat` / `image` / `tts` + `by_provider` (`usage-stats.json`) và footer settings (`usage-settings.json`), hỗ trợ `clear_usage_stats`.
  - **Performance Sessions**: `start_performance_session`, `stop_performance_session`, `status`, `list`, `get`, tự ghi trace khi turn chạy và lấy mẫu CPU/RAM qua `sysinfo`.
  - **Diagnostics nâng cao**: mở rộng `ResponseParseLogRecord` (`category`, `trace_id`, `raw_response`, `extracted_preview`), lọc theo `status`/`category`, xem chi tiết kèm đường dẫn `turn-traces/...`, cấu hình retention (`diagnostics-settings.json`) và `clear_diagnostics`.
- Tích hợp toàn bộ vào `WebTurnEngine::execute_turn`, `generate_image` và `synthesize_speech`.

### 1.4. HTTP API, `HttpTurnCounter` & OpenAPI `3.0.3` (`crates/hub-api`)
- Thêm **`HttpTurnCounter`** (RAII `HttpTurnGuard`) trên `ApiAppState` và xuất `httpActiveTurns` qua `GET /healthz`.
- Thêm **`GET /clients/assistant/v1/responses`** trả HTTP **`426 Upgrade Required`**.
- Tách rõ 2 path `/v1beta/models/{model}:generateContent` và `/v1beta/models/{model}:streamGenerateContent` trong OpenAPI `3.0.3` (tổng cộng **65 paths**); `:streamGenerateContent` trả SSE `text/event-stream`.
- Nối `ResponsesStateStore` (`previous_response_id`) và `V2ConversationStore` vào luồng `/v1/responses` & `/v2/responses`.
- Thêm `crates/hub-api/src/monitoring_routes.rs` (toàn bộ bảo vệ bởi `BearerAuth`):
  - `/admin/storage`, `/admin/storage/clear-caches`, `/admin/storage/remove-orphans`
  - `/admin/failover` (`GET`/`PUT`)
  - `/admin/usage`, `/admin/usage/settings`, `/admin/usage/clear`
  - `/admin/performance/{status,sessions,sessions/{session_id},sessions/start,sessions/stop}`
  - `/admin/diagnostics/{settings,clear,{entry_id}}` + query param `category` cho `GET /admin/diagnostics`

### 1.5. CLI `codex-hub performance` & Desktop UI (`apps/hub-desktop`)
- Thêm lệnh **`codex-hub performance <start|stop|status|list|get> [--name] [--json]`** trong `crates/hub-cli/src/main.rs`.
- Đồng bộ `ProfileFailoverCoordinator::with_hub_home` và `HttpTurnCounter` trên cả `hub-cli` và `apps/hub-desktop/src-tauri`.
- Nâng cấp **[SetupPage.tsx](../../apps/hub-desktop/src/pages/SetupPage.tsx)**: card **Auto-Switch & Load Balance (Persistent)** và card **Storage & Cache Cleanup**.
- Nâng cấp **[MonitoringPage.tsx](../../apps/hub-desktop/src/pages/MonitoringPage.tsx)**:
  - Tab **Usage**: thẻ Chat/Image/TTS, footer settings, nút xóa thống kê.
  - Tab **Performance**: thanh Start/Stop session kèm RAM/CPU thực tế & bảng lịch sử sessions.
  - Tab **Diagnostics**: bộ lọc `category`, cấu hình `retention`, nút clear, bấm 1 dòng mở panel **Raw vs Extracted** + đường dẫn trace.

---

## 2. Kết quả kiểm định

- `cargo fmt --all -- --check` & `src-tauri fmt`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings` & `src-tauri clippy`: **PASS** (0 warnings)
- `cargo test --workspace`: **PASS 100%** (gồm unit test storage/cookie safety, failover stores, `trim_head_tail`, `skills.describe`, `exit 1` guard, `thread_title`, telemetry/sessions/diagnostics, `local_thread_title_synthesis` `0ms`, `hub-api` OpenAPI `3.0.3` 65 paths + SSE TTS + 426 + Bearer Auth)
- `cd apps/hub-desktop && npm run build`: **PASS** (`1.28s`)
- `cargo build --release -p hub-cli` & `apps/hub-desktop/src-tauri` release build: **PASS**
- Smoke test live trên `CODEX_HUB_HOME` tạm (cổng `17943`, không chạm `17841` của user):
  - `codex-hub performance start --name bench-7b --json` → `status` (`active: true, ramMB: 5.3`) → `stop` → `list` (`1`) → `get <id>`: **PASS**
  - `GET /healthz` (`httpActiveTurns: 0`), `GET /clients/assistant/v1/responses` (`426`), `GET /admin/storage` không token (`401`) / có token (`200`), `GET /admin/failover` (`200`), `GET /admin/usage` (`200`), `/openapi.json` (`3.0.3`, `65` paths, đủ 2 path `/v1beta` & `GET /clients/assistant/v1/responses`): **PASS**
