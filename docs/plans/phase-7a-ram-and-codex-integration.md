# Đợt 7A — Tối ưu RAM nền, Bearer Auth `/admin/*` & `hub-codex-integration` (`v1.1a`)

> **Ngày hoàn tất:** 2026-12-20  
> **Trạng thái:** ✅ Hoàn tất (đã qua `fmt`, `clippy -D warnings`, `cargo test --workspace`, build `--release`, live `cdp-smoke` và đo RAM thực tế)  
> **Liên quan:** [ROADMAP.md](./ROADMAP.md) · [FEATURE_PARITY_MATRIX.md](./FEATURE_PARITY_MATRIX.md)

## 1. Các hạng mục đã triển khai

### 1.1. Đính chính kiểm toán & cập nhật Roadmap
- Đã kiểm chứng `crates/hub-protocol/src/parser.rs` (`has_collapsed_diff_newlines` ở dòng `888`, `911`) và fixture `fixtures/protocol-golden.json` (`apply_patch_collapsed_dollar_lines_196` ở dòng `86`) — quy tắc ghép dòng `$...$` trong `apply_patch` đã có từ Chặng 1.
- Đã cập nhật `Strict <webResponse> Parser` thành `✅ Đã có` trong [FEATURE_PARITY_MATRIX.md](./FEATURE_PARITY_MATRIX.md) (độ phủ sau 7A đạt **67.6%**, tăng từ **57.5%**).
- Tách Chặng 7 thành **7A** (RAM + Bearer Auth + Codex Integration) và **7B** (Storage + Monitoring + Failover Persistence) trong [ROADMAP.md](./ROADMAP.md).

### 1.2. Tối ưu RAM nền (`hub-browser-host` + `apps/hub-desktop`)
- **`crates/hub-browser-host/src/host.rs`**:
  - Bổ sung nhóm cờ Chrome gọn sạch cho automation: `--disable-extensions`, `--disable-component-extensions-with-background-pages`, `--disable-default-apps`, `--disable-sync`, `--disable-background-networking`, `--disable-domain-reliability`, `--disable-client-side-phishing-detection`, `--no-pings`, và mở rộng `--disable-features=Translate,BackForwardCache,MediaRouter,OptimizationHints,InterestFeedContentSuggestions`.
  - Bổ sung `close_untracked_blank_targets()` để đóng các tab `about:blank` / `chrome://newtab` thừa sau khi tạo tab làm việc mới (luôn đảm bảo giữ tối thiểu 1 tab sống).
  - Sửa lỗi self-deadlock `tokio::sync::Mutex` trong `acquire_surface` (lấy `cdp_opt` và `tracked_ids` ngay trong block giữ lock rồi drop lock trước khi `.await`).
- **`apps/hub-desktop/src-tauri/src/lib.rs`**:
  - Bỏ `prevent_close()` trên `WindowEvent::CloseRequested` để khi đóng cửa sổ xuống System Tray, `WKWebView` tự destroy giải phóng `WebKit.WebContent`.
  - Thêm `quit_requested: Arc<AtomicBool>` và `api.prevent_exit()` trên `RunEvent::ExitRequested` (giữ Axum Gateway + `ManagedChromeHost` + `TelegramBridge` sống 100%); đồng thời khi `POST /admin/shutdown` kết thúc `serve_api`, tự động bật `quit_requested` và gọi `app_handle.exit(0)` để không để lại icon Tray mồ côi.
  - Bổ sung `open_or_recreate_main_window()` để tạo lại cửa sổ mượt mà khi user chọn **Mở Codex Hub** từ System Tray.
- **`crates/hub-protocol/src/tokenizer.rs`**: Xác nhận `tiktoken-rs` `o200k_base` đã nạp lazy qua `OnceLock`, không tốn RAM lúc startup.

### 1.3. Bảo mật `/admin/*` bằng Control Bearer Token
- **`crates/hub-core/src/config.rs`**: Thêm `load_or_create_control_token` (64 ký tự hex ngẫu nhiên, ghi atomic quyền `0600` tại `~/.codex-hub/control-token`) và `constant_time_eq`.
- **`crates/hub-api/src/lib.rs` & `routes.rs`**:
  - Tách `public_routes` (`/healthz`, `/docs`, `/openapi.json`, `/v1/*`, `/v2/*`, `/v1beta/*`, `/clients/assistant/*`) và `admin_routes` (`/admin/*`) gắn middleware `require_admin_bearer` (trả HTTP `401` theo `OpenAiErrorEnvelope` nếu thiếu/sai token).
  - Bổ sung `BearerAuthAddon` (`securitySchemes.BearerAuth`) vào tài liệu OpenAPI `3.0.3` và kiểm thử parity 100% với Axum router.
- **Tích hợp Desktop & CLI**:
  - `apps/hub-desktop/src-tauri/src/lib.rs` trả `controlToken` qua Tauri IPC nội bộ (`get_gateway_info`); `apps/hub-desktop/src/lib/api.ts` tự gắn header `Authorization: Bearer <token>` cho mọi request `/admin/*`.
  - `codex-hub serve` chỉ in đường dẫn tệp token (`~/.codex-hub/control-token`), không in giá trị token ra log/stdout.

### 1.4. `crates/hub-codex-integration` — Tích hợp Codex CLI 1-click & Rollback Journal
- Crate mới **`crates/hub-codex-integration`** (`document.rs`, `journal.rs`, `lib.rs`):
  - Chỉnh sửa `~/.codex/config.toml` theo hướng giữ nguyên comment, bảng khác và line ending; ghi atomic với quyền riêng tư.
  - Lưu **rollback journal** tại `~/.codex-hub/codex-integration-journal.json` (`0600`), hỗ trợ `connect`, `disconnect`, `inspect`, `set_subagent_protocol` (`compatibility-v1` | `native`), `uninstall`.
  - Đã sửa `strip_interrupt_hook_block` dọn đúng dòng trống phân cách do `append_interrupt_hook_block` chèn vào → khôi phục rollback **khớp từng byte**.
  - Chặn ghi đè khi user đang dùng `model_provider` tùy chỉnh khác `openai` hoặc `openai_base_url` khác mà chưa bật `replace_existing_route`.
- **API & Desktop UI**:
  - Thêm `crates/hub-api/src/codex_routes.rs` (`/admin/codex/{status,connect,disconnect,subagents}` có `#[utoipa::path]` + `BearerAuth`).
  - Thêm card **Codex CLI Integration** trên [SetupPage.tsx](../../apps/hub-desktop/src/pages/SetupPage.tsx) (badge `Connected`/`Disconnected`, chọn `subagents`, checkbox `replace_existing_route`, nút Install / Disconnect).
- **5 lệnh CLI mới trong `crates/hub-cli`**:
  - `codex-hub setup`
  - `codex-hub route <status|connect|disconnect>`
  - `codex-hub subagents <status|compatibility-v1|native>`
  - `codex-hub browser check`
  - `codex-hub uninstall --yes`

---

## 2. Kết quả đo RAM & CPU thực tế (Mac M1 16GB, bản `--release`)

> Đo trên cổng tách biệt `17941` (không đụng tiến trình Electron/bun đang chạy trên `17841` của user). Đã tách riêng các PID WebKit XPC thuộc về `hub-desktop` khỏi WebKit có sẵn của macOS.

| Thành phần | Before (mốc A/B cũ) | After 7A (đo thực tế / quy chiếu) | Ghi chú |
| :--- | :---: | :---: | :--- |
| **`hub-desktop` Rust** | `115.8 MB` | **`82.5 MB`** (mở) / **`82.8 MB`** (Tray) | CPU `0.0%` |
| **WebKit Helpers (khi mở cửa sổ)** | `118.4 MB` | **`107.1 MB`** (`WebContent` `48.8` + `GPU` `40.3` + `Networking` `18.0`) | Tổng app khi mở cửa sổ: **`189.6 MB`** (trước: `234.2 MB`) |
| **WebKit Helpers (khi đóng xuống Tray)** | `118.4 MB` (vẫn giữ do `hide()`) | **`0 MB` `WebContent`** *(giải phóng ngay **`-48.8 MB`**)* | macOS XPC pool giữ `GPU` + `Networking` (`58.5 MB`) thêm ngắn hạn sau khi hủy WebView |
| **`codex-hub serve` (CLI-only)** | — | **`9.7 MB`** | CPU `0.0%` |
| **Chrome `HeadlessNew` (mốc cờ cũ)** | `1,363 MB` (A/B nóng) / `895.7 MB` (cây `75088`, 10 procs) | — | Có `--extension-process` (`80.6 MB`), `--top-chrome-webui` (`76.2 MB`), tab phụ `58.1 MB` |
| **Chrome `HeadlessNew` (cờ mới, rỗi sau `models/refresh`)** | — | **`475.9 MB`** (5 procs, CPU `0.0%`) | `browser` `236.5`, `gpu` `96.3`, `network` `62.2`, `storage` `30.5`, 1 `renderer` `50.4`; **0 extension**, **0 top-chrome-webui** |
| **Tổng chạy ngầm Tray (Chrome rỗi)** | `1,597 MB` | **`558.7 MB`** *(hoặc `617.2 MB` gồm XPC pool)* | **Đạt `< 1,100 MB`** |
| **Tổng chạy ngầm Tray (dự phóng tab Gemini nóng)** | `1,597 MB` (CPU `0.4%`) | **`~771–892 MB`** *(hoặc `~829–950 MB` gồm XPC pool)* | Cộng renderer/subframes Gemini thật (`212–333 MB` từ cây `75088` cũ) — **đạt `< 1,100 MB`** |
| **Tổng khi mở cửa sổ (dự phóng tab Gemini nóng)** | `1,597 MB` | **`~880–1,000 MB`** | **Đạt `< 1,100 MB`** |

> [!NOTE]
> **Ghi chú trung thực về phép đo Chrome nóng:** Trong phiên đo này, `POST /admin/models/refresh` giải phóng tab sau khi quét (`release_surface(..., false)`), nên số đo trực tiếp `475.9 MB` phản ánh trạng thái Chrome `HeadlessNew` rỗi với cờ mới; số dự phóng tab Gemini nóng được cộng từ RSS renderer thực tế (`75481/75485/75795`) đo ngay trước đó trên cùng máy. Không thực hiện lại request tới `https://gemini.google.com/usage` vì gặp trang cảnh báo *unusual traffic* từ Google.

---

## 3. Kết quả kiểm định

- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --workspace --all-targets -- -D warnings`: **PASS** (0 warnings)
- `cargo test --workspace`: **PASS** (100%, gồm `adapter-gemini` live mock Chrome `2.44s`, `hub-api` Bearer Auth + OpenAPI `3.0.3`, `hub-codex-integration` rollback khớp từng byte)
- `apps/hub-desktop` `npm run build`: **PASS**
- `apps/hub-desktop/src-tauri` `fmt`, `clippy -D warnings`, `build --release`: **PASS**
- `codex-hub cdp-smoke --json`: **PASS** (`ok: true`, `acquireMs: 644`, `cdpConnectMs: 14`, `verifiedClickOutcome: "clicked(attempts=1)"`, `orphanPidsRemaining: []`, `totalMs: 1451`)
- `codex-hub` CLI test trên `CODEX_HOME` / `CODEX_HUB_HOME` tạm (`browser check`, `setup`, `route status`, `subagents native`, `uninstall --yes`): **PASS**, không chạm `~/.codex/config.toml` thật.
- Kiểm tra bảo mật Bearer Auth: `POST /admin/shutdown` không kèm token trả HTTP **`401`**; kèm token trả HTTP **`200`** và tắt sạch gateway.
- `codex-hub gemini-check --profile main --check-limits --json`: gặp cảnh báo *unusual traffic* từ Google trên URL `/usage` (không retry/bypass theo nguyên tắc an toàn).
