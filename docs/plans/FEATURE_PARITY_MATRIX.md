# Ma Trận Đối Chiếu Độ Phủ Tính Năng (`codex-hub-rs` vs `codex-chatgpt-web`)

> **Ngày kiểm toán:** 2026-12-20  
> **Phiên bản đối chiếu:** `codex-hub-rs` `v1.0.0` (commit `c59af5d`) ↔ `../codex-chatgpt-web`  
> **Phương pháp:** Chỉ đọc và kiểm tra thực tế mã nguồn (không sửa code runtime).  
> **Quy ước tính %:** `✅ Đã có = 1.0`, `🟡 Khung / Một phần = 0.5`, `❌ Chưa có = 0.0` (loại trừ `⏭️ Không cần / Thay thế` khỏi mẫu số).

## 1. Tổng Quan Độ Phủ Hiện Tại

| Nhóm | `✅` Đã có | `🟡` Một phần | `❌` Chưa có | `⏭️` Thay thế | Mẫu số tính % | Độ phủ (%) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **1. Launcher Desktop UI & OS (Tauri v2)** | 10 | 7 | 11 | 2 | 28 | **48.2%** |
| **2. Backend HTTP API (OpenAPI & Middleware)** | 10 | 2 | 0 | 0 | 12 | **91.7%** |
| **3. Core Engine, Protocol, Browser Host & Codex Integration** | 8 | 3 | 0 | 0 | 11 | **86.4%** |
| **4. 6 Web Adapters & Capabilities** | 1 | 6 | 0 | 0 | 7 | **57.1%** |
| **5. CLI (`codex-hub`)** | 12 | 0 | 4 | 0 | 16 | **75.0%** |
| **TỔNG CỘNG** | **41** | **18** | **15** | **2** | **74** | **67.6%** |

> **Cập nhật sau Đợt 7A (v1.1-alpha):** Độ phủ tăng từ **57.5%** → **67.6%** (+10.1%) nhờ hoàn tất `hub-codex-integration` (`connect`/`disconnect`/`status`/rollback journal/subagents/interrupt hook), bảo mật Bearer Auth cho `/admin/*`, 5 lệnh CLI (`setup`, `route`, `subagents`, `browser check`, `uninstall --yes`), tối ưu RAM nền Chrome & Tauri Tray, và đính chính mục `Strict <webResponse> Parser` (đã có `has_collapsed_diff_newlines` / fixture `apply_patch_collapsed_dollar_lines_196` từ Chặng 1).

---

## 2. Bảng Đối Chiếu Chi Tiết

### Nhóm 1 — Launcher Desktop UI (thuần Admin Tauri v2) & OS

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| Desktop/OS | Embedded `WebContentsView` (`browser-bounds`, `zoom`, `tabs`, `devtools`) | ⏭️ Không cần / Thay thế | `crates/hub-browser-host/src/host.rs` | Thay bằng Managed External Chrome/Edge/Brave/Chromium qua Rust CDP (`HeadlessNew` / `Headed`). |
| Desktop/OS | Giải mã cookie Electron / Keychain / DPAPI (`chrome-session-extractor.ts`) | ⏭️ Không cần / Thay thế | `crates/hub-browser-host/src/profile.rs` | Mỗi profile dùng `--user-data-dir` cô lập của trình duyệt thật, không cần giải mã cookie hay gặp lỗi `window.chrome` / DBSC. |
| Desktop/OS | Design System Codex Hub tokens | ✅ Đã có | `apps/hub-desktop/src/styles/tokens.css`, `app.css` | Dark palette, spacing, badge, card, layout theo `DESIGN.md`. |
| Desktop/OS | System Tray & `keepRunningOnClose` | ✅ Đã có | `apps/hub-desktop/src-tauri/src/lib.rs` | Tray menu (`Mở Codex Hub`, `Thoát an toàn`), bấm đóng cửa sổ chỉ ẩn xuống tray. |
| Desktop/OS | Onboarding wizard lần đầu | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Bản gốc có `launcher:complete-onboarding` chọn ngôn ngữ & bật `autoStart`. |
| Desktop/OS | i18n EN/VI toàn Desktop UI | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | UI Desktop hiện hardcode Tiếng Việt (pha một số nhãn EN như `Setup`, `Models`, `Pause`). |
| Desktop/OS | Sidebar resize (`240px–420px`) & lưu trạng thái | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Chưa có kéo giãn và lưu `sidebarOpen`/`sidebarWidth`. |
| Desktop/OS | OS `autoStart` khi mở máy | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Chưa tích hợp `tauri-plugin-autostart`. |
| Desktop/OS | Auto-Updater (check/download/cancel/ignore/install/settings) | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Chưa tích hợp `tauri-plugin-updater` và UI cài đặt cập nhật. |
| Desktop/OS | Sign in (Headed Chrome) + Hoàn tất & Đóng Chrome | ✅ Đã có | `host.rs`, `admin_extra.rs`, `SetupPage.tsx` | Có theo dõi tiến trình `login_processes`, nút `Hoàn tất & Đóng Chrome`, tự `SIGTERM` flush cookie và tự poll `2.5s`. |
| Desktop/OS | Show/Hide browser (`Headed` ↔ `HeadlessNew`) | ✅ Đã có | `host.rs`, `admin_extra.rs`, `SetupPage.tsx` | Chuyển nóng qua `PUT /admin/profiles/{provider}/{id}/window-mode`. |
| Desktop/OS | Fetch models per profile | ✅ Đã có | `SetupPage.tsx`, `routes.rs` | Nút `Fetch Models` trên từng thẻ profile. |
| Desktop/OS | Export/Import `.codexprofiles` mã hóa AES-256-GCM | ✅ Đã có | `crates/hub-browser-host/src/bundle.rs`, `SetupPage.tsx` | PBKDF2-HMAC-SHA256 `100k` vòng, bỏ qua `Cache`/`LOCK`, chống Zip-Slip, quyền `0700`/`0600`. |
| Desktop/OS | Banner tải *Chrome for Testing* | ✅ Đã có | `downloader.rs`, `admin_extra.rs`, `SetupPage.tsx` | Tự hiện khi máy chưa có Chrome/Edge/Brave/Chromium. |
| Desktop/OS | Nút **Install / Disconnect Codex CLI** ngay màn `Setup` | ✅ Đã có | `SetupPage.tsx`, `codex_routes.rs`, `crates/hub-codex-integration` | Hiển thị trạng thái `Connected`/`Disconnected`, đường dẫn `config.toml`, chọn `subagents`, toggle `replace_existing_route`. |
| Desktop/OS | Setup: Multi-Profile Grid (create/rename/delete/switch/pause-resume/toggle provider/smoke test) | 🟡 Khung / Một phần | `SetupPage.tsx`, `admin_extra.rs`, `profile.rs` | Đã có create/delete/pause-resume/sign-in/fetch; **thiếu** rename profile, switch active profile, toggle provider ngay ở Setup, và smoke test từng provider. |
| Desktop/OS | Auto-Switch (quota + auth + provider list) & Load Balance (toggle + provider list) | 🟡 Khung / Một phần | `crates/hub-browser-host/src/failover.rs` | Đã có `ProfileFailoverCoordinator` in-memory; **thiếu** lưu `FailoverSettings` ra đĩa & UI bật/tắt/chọn danh sách provider. |
| Desktop/OS | Storage report / clear caches giữ cookie / remove orphans | ❌ Chưa có | *Dự kiến Chặng 7 (v1.1)* | Bản gốc có `launcher:storage-report`, `storage-clear-caches`, `storage-remove-orphans`. |
| Desktop/OS | Session refresh reminder 48h | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Bản gốc có `sessionRefreshReminderAt` chu kỳ 48h. |
| Desktop/OS | Models: auto-discovered per profile, `<provider>/auto` priority 0, toggle provider, override, refresh/reset | ✅ Đã có | `catalog.rs`, `ModelsPage.tsx`, `routes.rs` | Đã hỗ trợ chọn provider để fetch & toggle, luôn giữ `gemini/auto` ở index 0. |
| Desktop/OS | Disable Codex auto-compact toggle | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Chưa có công tắc cấu hình auto-compact trong Codex config. |
| Desktop/OS | Monitoring: Limits (get/refresh, `reset_at`) | ✅ Đã có | `MonitoringPage.tsx`, `limits.rs`, `routes.rs` | Quét và hiển thị `planName`, `exhausted`, `resetAt`, `summary`. |
| Desktop/OS | Monitoring: Usage (chat/image/tts, footer settings, clear) | 🟡 Khung / Một phần | `MonitoringPage.tsx` | Tab `Usage` hiện mới hiển thị bảng Limits; **thiếu** thống kê token/request tách theo chat/image/tts, footer settings và nút clear. |
| Desktop/OS | Monitoring: Performance (start/stop session, timing breakdown, CPU/RAM) | 🟡 Khung / Một phần | `MonitoringPage.tsx`, `telemetry.rs` | Mới đọc bảng `performance.jsonl` và trung bình timing; **thiếu** Start/Stop session theo tên và đo CPU/RAM. |
| Desktop/OS | Monitoring: Diagnostics (`rp_...`, filter category, raw vs extracted, open trace, retention, clear) | 🟡 Khung / Một phần | `MonitoringPage.tsx`, `admin_extra.rs` | Mới liệt kê preview & lọc theo status; **thiếu** panel xem raw vs extracted đầy đủ, mở file trace, cấu hình retention và nút clear. |
| Desktop/OS | MCP Servers (CRUD, toggle, policy, test/inspect, import external, TOML codec) | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Bản gốc có 8 IPC handlers `launcher:mcp-*` và TOML codec riêng. |
| Desktop/OS | Personalization & Memory hint | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Bản gốc có `launcher:personalization-get/save`. |
| Desktop/OS | Skills (scan, toggle, bundled skill sync, pick/open dir) | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Bản gốc có `launcher:skills-*` và `src/skills/bundled-skill-sync.ts`. |
| Desktop/OS | Assistant & Telegram UI (Overview, Pairing, Codex MCP toggle, Memory/Skills, Security, Audit) | 🟡 Khung / Một phần | `SettingsPage.tsx`, `parity_routes.rs` | Mới có 1 card gọn trong `SettingsPage.tsx` (default model, persona, bot token, chat IDs, start/stop); **thiếu** trang riêng với pairing flow, Codex MCP toggle, memory/skills, threads và activity audit. |
| Desktop/OS | Settings cơ bản (`lowResourceMode`, `muteAllAudio`, port, defaultModel, drain/resume) | ✅ Đã có | `SettingsPage.tsx`, `crates/hub-core/src/config.rs` | Lưu atomic quyền `0600` tại `~/.codex-hub/config.json`. |
| Desktop/OS | Settings nâng cao (`showBrowserDuringTurns`, `experimentalBiggerContext`, `experimentalSkillAttachments`, `experimentalFreshConversationPerTurn`, `useSavedChats`, `connectorName`, `stallTimeoutSec` UI, cancel all turns, uninstall integration, doctor) | 🟡 Khung / Một phần | `config.rs`, `SettingsPage.tsx` | Mới có `stallTimeoutSec` trong `HubConfig` (chưa lên UI) và `drain/resume`; **thiếu** các cờ `experimental*`, `useSavedChats`, `connectorName`, nút `cancel all turns`, `uninstall integration`, và `doctor`. |

---

### Nhóm 2 — Backend HTTP API (28 OpenAPI paths + SSE + CORS + HttpTurnCounter)

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| HTTP API | `GET /healthz`, `GET /openapi.json` (`/swagger.json`), `GET /docs` (`/swagger`) | ✅ Đã có | `crates/hub-api/src/routes.rs`, `lib.rs` | Có Swagger UI và chuẩn OpenAPI `3.0.3`. |
| HTTP API | `GET /v1/models`, `GET /v1/limits` | ✅ Đã có | `crates/hub-api/src/routes.rs` | Trả `<provider>/auto` priority 0 và hạn mức công khai. |
| HTTP API | `GET/POST /v1/responses`, `POST /v1/responses/compact`, `POST /v2/responses` | ✅ Đã có | `crates/hub-api/src/routes.rs`, `sse.rs` | Hỗ trợ `426` trên `GET`, SSE streaming/heartbeat và non-stream. |
| HTTP API | `POST /v1/images/generations`, `POST /v1/images/edits` | ✅ Đã có | `crates/hub-api/src/media.rs` | Hỗ trợ cả JSON base64 lẫn `multipart/form-data`. |
| HTTP API | `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` | 🟡 Khung / Một phần | `crates/hub-api/src/media.rs` | Đã xử lý cả 2 method trên wildcard `/{model_and_method}`, nhưng OpenAPI spec chưa tách 2 path riêng và `:streamGenerateContent` chưa stream chunk thật. |
| HTTP API | Assistant Client API (`GET /models`, `POST /responses`, `/compact`, `/images/*`) | ✅ Đã có | `crates/hub-api/src/parity_routes.rs` | Đã đăng ký đủ 5 routes dưới `/clients/assistant/v1/*`, cô lập namespace `assistant:`. |
| HTTP API | `GET /clients/assistant/v1/responses` (426 Upgrade Required) | 🟡 Khung / Một phần | `crates/hub-api/src/parity_routes.rs` | Hiện chỉ đăng ký `POST`, chưa có `GET` trả `426` đồng nhất với `/v1/responses`. |
| HTTP API | Admin lifecycle (`drain`, `resume`, `shutdown`, `cancel-turn`, `interrupt-turn`, `cancel-turns`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 6 endpoint điều khiển turn & shutdown êm ái. |
| HTTP API | Admin models (`GET`, `override`, `provider-toggle`, `reset`, `refresh`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 5 endpoint quản trị catalog. |
| HTTP API | Admin limits (`GET`, `refresh`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 2 endpoint hạn mức. |
| HTTP API | `utoipa` OpenAPI `3.0.3` validation test khớp 100% Axum router | ✅ Đã có | `crates/hub-api/src/lib.rs` | Test `openapi_3_0_3_matches_every_registered_axum_route` pass 100%. |
| HTTP API | Bearer Auth cho `/admin/*` & `HttpTurnCounter` riêng | ✅ Đã có | `crates/hub-api/src/lib.rs`, `routes.rs`, `crates/hub-core/src/config.rs` | Middleware `require_admin_bearer` dùng `constant_time_eq` với `~/.codex-hub/control-token` (`0600`), khai báo `BearerAuth` trong OpenAPI `3.0.3`, Tauri Desktop tự truyền qua IPC. *(Chưa tách `HttpTurnCounter` riêng ngoài `active_turns`.)* |

---

### Nhóm 3 — Core Engine, Protocol, Browser Host & Codex Integration

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| Core | Normalizer (trailing tool results sau `<command_sessions>`, `call_summary`, `permissionContext` 2 lớp) | ✅ Đã có | `crates/hub-protocol/src/normalizer.rs`, `sanitizer.rs` | Có Golden Parity test (`tests/golden_parity.rs`). |
| Core | Prompt Compiler (User-first Turn 1, mình-bạn, `tools.describe`, Adaptive Re-Anchor, `conversation-history.txt`) | 🟡 Khung / Một phần | `crates/hub-protocol/src/prompt.rs`, `templates.rs` | Đã có các thành phần cốt lõi; **thiếu** `skills.describe`, `trim_head_tail` theo ngân sách từng mục, **local `thread_title` synthesis**, và **silent `exit 1` no-match guard**. |
| Core | Strict `<webResponse>` Parser (18 error codes, nested fence, `webResponse`/`xml`, trailing noise, inline backtick, glued preamble, fenced `<tool_call>` example guard, `apply_patch` `$...$` merge, `CannedRefusal`, `StructuredJsonOutput`) | ✅ Đã có | `crates/hub-protocol/src/parser.rs`, `canned_refusal.rs`, `fixtures/protocol-golden.json` | Đính chính kiểm toán: đã có `has_collapsed_diff_newlines` và golden fixture `apply_patch_collapsed_dollar_lines_196` từ Chặng 1. |
| Core | `tiktoken-rs` tokenizer & `htmd` HTML-to-Markdown | ✅ Đã có | `crates/hub-protocol/src/tokenizer.rs`, `markdown.rs` | Chạy pure Rust, không nghẽn event loop. |
| Core | Turn Engine (retained tab, scoped release, SSE heartbeat, `TurnTrace`, `ResponseParseStore`, `PerformanceStore`) | 🟡 Khung / Một phần | `crates/hub-turn-engine/src/engine.rs`, `conversation.rs`, `telemetry.rs` | Đã có retained tab, heartbeat, `TurnTrace`, `performance.jsonl`, `response-parse.jsonl`; **thiếu** `ThreadProviderBindingStore` lưu đĩa, `V2ConversationStore` riêng, và `ResponsesState` cho `previous_response_id`. |
| Core | Limits & Failover (`LimitStore`, `ProfileFailoverCoordinator` cho chat + image/TTS) | 🟡 Khung / Một phần | `crates/hub-browser-host/src/limits.rs`, `failover.rs` | Đã có failover cho chat, image & TTS và cooldown theo model trong `LimitStore`; **thiếu** persistent `ProfileQuotaCycleStore`, `ThreadProfileBindingStore`, và `ProfileFailoverSettingsStore` trên đĩa. |
| Core | `ManagedChromeHost`, `BrowserLocator`, *Chrome for Testing* downloader | ✅ Đã có | `host.rs`, `locator.rs`, `downloader.rs` | Tự dò Chrome/Edge/Brave/Chromium + fallback CfT đa nền tảng + chống Zip-Slip. |
| Core | `FreshSurfacePool` + `RamGuard` (`LowResourceConfig`) | ✅ Đã có | `pool.rs`, `ram_guard.rs` | Trần 3 tab / 2 tab idle, TTL, evict theo RAM trống. *(Lưu ý: `FreshPrewarmPolicy` backoff chủ động chưa tách thành scheduler riêng.)* |
| Core | Rust CDP (`HumanInteractionDriver`, `VerifiedCdpClick` document-level, `GenerationNetworkTracker`, clipboard salvage, in-memory file upload, download intercept) | ✅ Đã có | `crates/hub-cdp/src/*.rs` | Kiểm chứng thực tế qua `codex-hub cdp-smoke` (`1.59s`, 0 orphan PID). |
| Core | **Codex Integration** (`~/.codex/config.toml` route `connect`/`disconnect`/`status` + rollback journal, `subagents`, interrupt hook) | ✅ Đã có | `crates/hub-codex-integration/src/{lib,document,journal}.rs` | Giữ nguyên comments/bảng khác, ghi atomic `0600`, khôi phục byte-for-byte khi disconnect/uninstall, chặn custom `model_provider` khác `openai`. *(Bundled skill sync làm ở Chặng 8.)* |
| Core | Runtime isolation (`~/.codex-hub`, `0700`/`0600` atomic write) | ✅ Đã có | `crates/hub-core/src/config.rs` | Tách biệt 100% khỏi `~/.codex-m365-copilot`. |

---

### Nhóm 4 — 6 Web Adapters & Capabilities

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| Adapters | `adapter-gemini` Text (Dual-UI Quill/Lexical, EN/VI, 0-click picker, thinking hover, `gemini/auto` UI click, dismiss discovery dialog, model discovery, limit parser, `StreamGenerate` tracker, clipboard salvage) | ✅ Đã có | `crates/adapters/adapter-gemini/src/{lib,capability,model_discovery,observer,selectors,url,usage_limit}.rs` | **Đã xác minh thật** trên tài khoản Gemini Pro (`gemini/main`) và live Chrome mock test. |
| Adapters | `adapter-gemini` Image (`ImageGenerationProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-gemini/src/image.rs` | Đã hỗ trợ `Create image`, aspect ratio, reference image edit, extraction `data:`/`fetch`/`<canvas>` + live Chrome mock test; **thiếu** bước ưu tiên bấm nút Download full-size trước fallback và chưa test tài khoản thật. |
| Adapters | `adapter-chatgpt` (`WebTextTurnProvider`, `ModelDiscoveryProvider`, `UsageLimitProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-chatgpt/src/*.rs` | Đã port selectors, Radix picker, Cloudflare/auth/quota guard + unit tests; **chưa** test tài khoản thật và thiếu attachments/document cache chuyên sâu. |
| Adapters | `adapter-claude` (`WebTextTurnProvider`, `ModelDiscoveryProvider`, `UsageLimitProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-claude/src/*.rs` | Đã port selectors, streaming observer, Cloudflare/usage-limit guard + unit tests; **chưa** test tài khoản thật và thiếu effort picker chi tiết. |
| Adapters | `adapter-ai-studio` (Text + parallel `SpeechSynthesisProvider` qua `SpeechSlotPool`) | 🟡 Khung / Một phần | `crates/adapters/adapter-ai-studio/src/{lib,slot_pool,speech}.rs` | Đã có fast DOM insert, tách `thought-panel`, `SpeechSlotPool` (concurrency test PASS), `parse_speech_script`; **thiếu** voice picker drawer/multi-speaker alias UI wiring và chưa test tài khoản thật. |
| Adapters | `adapter-duck-ai` (`WebTextTurnProvider`, `ModelDiscoveryProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-duck-ai/src/*.rs` | Đã port selectors, dismiss location card, quota check + unit tests; **thiếu** `duck-ai-compaction-handler`, `customize-responses-helper` và chưa test tài khoản thật. |
| Adapters | `adapter-m365` (`WebTextTurnProvider`, `ModelDiscoveryProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-m365/src/*.rs` | Đã port Fluent editor selector, quota guard EN/VI chống false-positive, strip prefix + unit tests; **thiếu** attachments plus-menu, model picker nâng cao và chưa test tài khoản thật. |

---

### Nhóm 5 — CLI (`codex-hub`)

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| CLI | `doctor [--json]` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Kiểm tra OS, `~/.codex-hub`, loopback bind, tokenizer, browsers. |
| CLI | `info` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Liệt kê 6 adapters, capabilities, cổng API mặc định. |
| CLI | `serve [--host --port --headed]` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Chạy `hub-api` + 6 adapters + tự khởi chạy `TelegramBridge` in-process nếu bật. |
| CLI | `cdp-smoke [--json] [--timeout-sec]` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Smoke test Chrome `HeadlessNew` thực tế, tự dọn 0 orphan PID. |
| CLI | `gemini-check` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Test thật model discovery, limits và prompt Gemini. |
| CLI | `profiles <list\|add\|login\|pause\|resume\|remove\|export\|import>` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Đầy đủ CRUD + `.codexprofiles` mã hóa AES-256-GCM. |
| CLI | `browser install` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Tải *Chrome for Testing* đa nền tảng vào `~/.codex-hub/browser/`. |
| CLI | `setup [options]` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Thiết lập nhanh cấu hình, sinh control token `0600` & kết nối Codex CLI 1 lệnh. |
| CLI | `route <status\|connect\|disconnect>` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Gắn/gỡ `openai_base_url` trong `~/.codex/config.toml` kèm rollback journal. |
| CLI | `subagents <status\|compatibility-v1\|native>` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Chuyển đổi giao thức subagent trong Codex config. |
| CLI | `browser check` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Kiểm tra nhanh các trình duyệt Chromium khả dụng (`--json`). |
| CLI | `performance <start\|stop\|status\|list\|get> [--json]` | ❌ Chưa có | *Dự kiến Chặng 7B (v1.1)* | Quản lý session benchmark từ terminal. |
| CLI | `service <status\|install\|start\|restart\|stop\|cancel-turns>` | ❌ Chưa có | *Dự kiến Chặng 9 (v1.3)* | Cài `launchd` / Task Scheduler / `systemd --user` chạy nền OS. |
| CLI | `assistant <serve\|setup\|doctor\|status>` | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Quản lý/chẩn đoán Assistant & Telegram từ CLI. |
| CLI | `mcp <schedule\|assistant-telegram\|telegram>` | ❌ Chưa có | *Dự kiến Chặng 8 (v1.2)* | Các MCP stdio server đi kèm cho Codex CLI. |
| CLI | `uninstall --yes` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Gỡ sạch route Codex CLI, khôi phục config cũ và xóa journal. |
