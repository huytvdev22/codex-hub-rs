# Ma Trận Đối Chiếu Độ Phủ Tính Năng (`codex-hub-rs` vs `codex-chatgpt-web`)

> **Ngày kiểm toán:** 2026-12-20  
> **Phiên bản đối chiếu:** `codex-hub-rs` `v1.0.0` (commit `c59af5d`) ↔ `../codex-chatgpt-web`  
> **Phương pháp:** Chỉ đọc và kiểm tra thực tế mã nguồn (không sửa code runtime).  
> **Quy ước tính %:** `✅ Đã có = 1.0`, `🟡 Khung / Một phần = 0.5`, `❌ Chưa có = 0.0` (loại trừ `⏭️ Không cần / Thay thế` khỏi mẫu số).

## 1. Tổng Quan Độ Phủ Hiện Tại

| Nhóm | `✅` Đã có | `🟡` Một phần | `❌` Chưa có | `⏭️` Thay thế | Mẫu số tính % | Độ phủ (%) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **1. Launcher Desktop UI & OS (Tauri v2)** | 26 | 2 | 0 | 2 | 28 | **96.4%** |
| **2. Backend HTTP API (OpenAPI & Middleware)** | 12 | 0 | 0 | 0 | 12 | **100.0%** |
| **3. Core Engine, Protocol, Browser Host & Codex Integration** | 11 | 0 | 0 | 0 | 11 | **100.0%** |
| **4. 6 Web Adapters & Capabilities** | 1 | 6 | 0 | 0 | 7 | **57.1%** |
| **5. CLI (`codex-hub`)** | 16 | 0 | 0 | 0 | 16 | **100.0%** |
| **TỔNG CỘNG** | **66** | **8** | **0** | **2** | **74** | **94.6%** |

> **Cập nhật sau Chặng 9 (v1.3):** Độ phủ tăng từ **85.8%** → **94.6%** (+8.8%) nhờ hoàn tất **Onboarding wizard**, **i18n EN/VI**, **Sidebar đóng/mở & kéo giãn (`240px–420px`)**, **OS `autoStart` & CLI `service`**, **nhắc làm mới phiên 48h**, **Auto-Updater GitHub Releases** *(giữ `🟡` minh bạch do chưa gắn Tauri signing key)*, **bổ sung helper + unit test cho cả 6 adapters** *(giữ `🟡` cho 5 adapters + Gemini Image chờ test tài khoản thật)*, và vá 4 lỗi QA thực chiến (`LimitStatus::Blocked`/`Unavailable`, toast auto-clear, Diagnostics `category` + mở file trace, tách `Process CPU` / `System CPU`).
> **Cập nhật sau Chặng 8 (v1.2):** Độ phủ tăng từ **76.4%** → **85.8%** (+9.4%).
> **Cập nhật sau Đợt 7B (v1.1b):** Độ phủ tăng từ **67.6%** → **76.4%** (+8.8%).
> **Cập nhật sau Đợt 7A (v1.1a):** Độ phủ tăng từ **57.5%** → **67.6%** (+10.1%) nhờ hoàn tất `hub-codex-integration`, Bearer Auth `/admin/*`, 5 lệnh CLI, tối ưu RAM nền Chrome & Tauri Tray.

---

## 2. Bảng Đối Chiếu Chi Tiết

### Nhóm 1 — Launcher Desktop UI (thuần Admin Tauri v2) & OS

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| Desktop/OS | Embedded `WebContentsView` (`browser-bounds`, `zoom`, `tabs`, `devtools`) | ⏭️ Không cần / Thay thế | `crates/hub-browser-host/src/host.rs` | Thay bằng Managed External Chrome/Edge/Brave/Chromium qua Rust CDP (`HeadlessNew` / `Headed`). |
| Desktop/OS | Giải mã cookie Electron / Keychain / DPAPI (`chrome-session-extractor.ts`) | ⏭️ Không cần / Thay thế | `crates/hub-browser-host/src/profile.rs` | Mỗi profile dùng `--user-data-dir` cô lập của trình duyệt thật, không cần giải mã cookie hay gặp lỗi `window.chrome` / DBSC. |
| Desktop/OS | Design System Codex Hub tokens | ✅ Đã có | `apps/hub-desktop/src/styles/tokens.css`, `app.css` | Dark palette, spacing, badge, card, layout theo `DESIGN.md`. |
| Desktop/OS | System Tray & `keepRunningOnClose` | ✅ Đã có | `apps/hub-desktop/src-tauri/src/lib.rs` | Tray menu (`Mở Codex Hub`, `Thoát an toàn`), bấm đóng cửa sổ chỉ ẩn xuống tray. |
| Desktop/OS | Onboarding wizard lần đầu | ✅ Đã có | `apps/hub-desktop/src/components/OnboardingModal.tsx`, `polish_routes.rs` | Chọn EN/VI, kiểm tra trình duyệt (+ tải CfT), `autoStart`, `lowResource`, kết nối Codex CLI 1-click. |
| Desktop/OS | i18n EN/VI toàn Desktop UI | ✅ Đã có | `apps/hub-desktop/src/lib/i18n.ts`, `App.tsx`, `SettingsPage.tsx` | Đổi nhanh `VI/EN` trên titlebar & Settings, lưu bền vững qua `PUT /admin/ui-state`. |
| Desktop/OS | Sidebar resize (`240px–420px`) & lưu trạng thái | ✅ Đã có | `apps/hub-desktop/src/App.tsx`, `app.css`, `polish_routes.rs` | Đóng/mở sidebar + kéo giãn `240–420px`, nhớ qua `config.json` & `localStorage`. |
| Desktop/OS | OS `autoStart` khi mở máy | ✅ Đã có | `crates/hub-core/src/service.rs`, `SettingsPage.tsx`, `polish_routes.rs` | Tích hợp `launchd` / `systemd --user` / Task Scheduler (test trên thư mục tạm). |
| Desktop/OS | Auto-Updater (check/download/cancel/ignore/install/settings) | 🟡 Khung / Một phần | `crates/hub-core/src/updater.rs`, `polish_routes.rs`, `SettingsPage.tsx` | Đã có kiểm tra GitHub Releases (`stable`/`beta`), `autoCheck`, `ignoredVersion`, link tải thủ công; **chưa** gắn signing key Tauri updater để tự tải/cài đặt có chữ ký. |
| Desktop/OS | Sign in (Headed Chrome) + Hoàn tất & Đóng Chrome | ✅ Đã có | `host.rs`, `admin_extra.rs`, `SetupPage.tsx` | Có theo dõi tiến trình `login_processes`, nút `Hoàn tất & Đóng Chrome`, tự `SIGTERM` flush cookie và tự poll `2.5s`. |
| Desktop/OS | Show/Hide browser (`Headed` ↔ `HeadlessNew`) | ✅ Đã có | `host.rs`, `admin_extra.rs`, `SetupPage.tsx` | Chuyển nóng qua `PUT /admin/profiles/{provider}/{id}/window-mode`. |
| Desktop/OS | Fetch models per profile | ✅ Đã có | `SetupPage.tsx`, `routes.rs` | Nút `Fetch Models` trên từng thẻ profile. |
| Desktop/OS | Export/Import `.codexprofiles` mã hóa AES-256-GCM | ✅ Đã có | `crates/hub-browser-host/src/bundle.rs`, `SetupPage.tsx` | PBKDF2-HMAC-SHA256 `100k` vòng, bỏ qua `Cache`/`LOCK`, chống Zip-Slip, quyền `0700`/`0600`. |
| Desktop/OS | Banner tải *Chrome for Testing* | ✅ Đã có | `downloader.rs`, `admin_extra.rs`, `SetupPage.tsx` | Tự hiện khi máy chưa có Chrome/Edge/Brave/Chromium. |
| Desktop/OS | Nút **Install / Disconnect Codex CLI** ngay màn `Setup` | ✅ Đã có | `SetupPage.tsx`, `codex_routes.rs`, `crates/hub-codex-integration` | Hiển thị trạng thái `Connected`/`Disconnected`, đường dẫn `config.toml`, chọn `subagents`, toggle `replace_existing_route`. |
| Desktop/OS | Setup: Multi-Profile Grid (create/rename/delete/switch/pause-resume/toggle provider/smoke test) | 🟡 Khung / Một phần | `SetupPage.tsx`, `admin_extra.rs`, `profile.rs` | Đã có create/delete/pause-resume/sign-in/fetch; **thiếu** rename profile, switch active profile, toggle provider ngay ở Setup, và smoke test từng provider. |
| Desktop/OS | Auto-Switch (quota + auth + provider list) & Load Balance (toggle + provider list) | ✅ Đã có | `crates/hub-browser-host/src/failover_stores.rs`, `monitoring_routes.rs`, `SetupPage.tsx` | Lưu bền vững tại `~/.codex-hub/failover-settings.json`, lọc theo danh sách provider và cấu hình trực tiếp trên màn Setup. |
| Desktop/OS | Storage report / clear caches giữ cookie / remove orphans | ✅ Đã có | `crates/hub-browser-host/src/storage.rs`, `monitoring_routes.rs`, `SetupPage.tsx` | Quét dung lượng, dọn cache thuần Chromium (giữ nguyên Cookies/Session/meta.json), xóa an toàn thư mục mồ côi. |
| Desktop/OS | Session refresh reminder 48h | ✅ Đã có | `crates/hub-browser-host/src/profile.rs`, `polish_routes.rs`, `SetupPage.tsx` | Tự đặt mốc `+48h` sau khi đăng nhập, hiện banner nhắc nhở & nút `Nhắc sau 48h`. |
| Desktop/OS | Models: auto-discovered per profile, `<provider>/auto` priority 0, toggle provider, override, refresh/reset | ✅ Đã có | `catalog.rs`, `ModelsPage.tsx`, `routes.rs` | Đã hỗ trợ chọn provider để fetch & toggle, luôn giữ `gemini/auto` ở index 0. |
| Desktop/OS | Disable Codex auto-compact toggle | ✅ Đã có | `crates/hub-codex-integration/src/lib.rs`, `ecosystem_routes.rs`, `SettingsPage.tsx` | Đồng bộ `model_auto_compact_token_limit = 0` trong `~/.codex/config.toml` & `config.json`. |
| Desktop/OS | Monitoring: Limits (get/refresh, `reset_at`) | ✅ Đã có | `MonitoringPage.tsx`, `limits.rs`, `routes.rs` | Quét và hiển thị `planName`, `exhausted`, `resetAt`, `summary`. |
| Desktop/OS | Monitoring: Usage (chat/image/tts, footer settings, clear) | ✅ Đã có | `telemetry.rs`, `monitoring_routes.rs`, `MonitoringPage.tsx` | Thống kê tách Chat/Image/TTS + `by_provider`, footer settings và nút xóa thống kê. |
| Desktop/OS | Monitoring: Performance (start/stop session, timing breakdown, CPU/RAM) | ✅ Đã có | `telemetry.rs`, `monitoring_routes.rs`, `MonitoringPage.tsx` | Start/Stop session có tên, lấy mẫu CPU/RAM qua `sysinfo`, tự ghi trace vào session đang chạy. |
| Desktop/OS | Monitoring: Diagnostics (`rp_...`, filter category, raw vs extracted, open trace, retention, clear) | ✅ Đã có | `telemetry.rs`, `monitoring_routes.rs`, `MonitoringPage.tsx` | Lọc theo status & category, panel xem Raw vs Extracted kèm đường dẫn trace, cấu hình retention và clear. |
| Desktop/OS | MCP Servers (CRUD, toggle, policy, test/inspect, import external, TOML codec) | ✅ Đã có | `crates/hub-codex-integration/src/mcp_toml.rs`, `ecosystem_routes.rs`, `EcosystemPage.tsx` | Đầy đủ CRUD, toggle giữ cấu hình trong `mcp-meta.json`, policy `ask/allow/deny`, test JSON-RPC 2.0, import JSON ngoài. |
| Desktop/OS | Personalization & Memory hint | ✅ Đã có | `crates/hub-assistant/src/personalization.rs`, `ecosystem_routes.rs`, `EcosystemPage.tsx` | Lưu atomic `0600` tại `~/.codex-hub/personalization.json`, tự ghép vào Assistant khi user đã tùy chỉnh. |
| Desktop/OS | Skills (scan, toggle, bundled skill sync, pick/open dir) | ✅ Đã có | `crates/hub-assistant/src/skills.rs`, `ecosystem_routes.rs`, `EcosystemPage.tsx` | Quét `SKILL.md` đa thư mục, toggle, thêm/bớt thư mục ngoài và đồng bộ bundled skills. |
| Desktop/OS | Assistant & Telegram UI (Overview, Pairing, Codex MCP toggle, Memory/Skills, Security, Audit) | ✅ Đã có | `AssistantPage.tsx`, `hub-assistant`, `hub-telegram`, `ecosystem_routes.rs` | Trang riêng với Overview, Pairing `/pair <CODE>`, Codex MCP, Memory/Skills, Security `Full access`, Threads & Audit. |
| Desktop/OS | Settings cơ bản (`lowResourceMode`, `muteAllAudio`, port, defaultModel, drain/resume) | ✅ Đã có | `SettingsPage.tsx`, `crates/hub-core/src/config.rs` | Lưu atomic quyền `0600` tại `~/.codex-hub/config.json`. |
| Desktop/OS | Settings nâng cao (`showBrowserDuringTurns`, `experimentalBiggerContext`, `experimentalSkillAttachments`, `experimentalFreshConversationPerTurn`, `useSavedChats`, `connectorName`, `stallTimeoutSec` UI, cancel all turns, uninstall integration, doctor) | ✅ Đã có | `config.rs`, `SettingsPage.tsx`, `ecosystem_routes.rs` | Đầy đủ 7 cờ nâng cao, `stallTimeoutSec`, `Cancel all active turns`, `Uninstall Codex Integration`, và `Doctor`. |

---

### Nhóm 2 — Backend HTTP API (28 OpenAPI paths + SSE + CORS + HttpTurnCounter)

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| HTTP API | `GET /healthz`, `GET /openapi.json` (`/swagger.json`), `GET /docs` (`/swagger`) | ✅ Đã có | `crates/hub-api/src/routes.rs`, `lib.rs` | Có Swagger UI và chuẩn OpenAPI `3.0.3`. |
| HTTP API | `GET /v1/models`, `GET /v1/limits` | ✅ Đã có | `crates/hub-api/src/routes.rs` | Trả `<provider>/auto` priority 0 và hạn mức công khai. |
| HTTP API | `GET/POST /v1/responses`, `POST /v1/responses/compact`, `POST /v2/responses` | ✅ Đã có | `crates/hub-api/src/routes.rs`, `sse.rs` | Hỗ trợ `426` trên `GET`, SSE streaming/heartbeat và non-stream. |
| HTTP API | `POST /v1/images/generations`, `POST /v1/images/edits` | ✅ Đã có | `crates/hub-api/src/media.rs` | Hỗ trợ cả JSON base64 lẫn `multipart/form-data`. |
| HTTP API | `POST /v1beta/models/{model}:generateContent` & `:streamGenerateContent` | ✅ Đã có | `crates/hub-api/src/media.rs`, `routes.rs` | Đã tách rõ 2 path trong OpenAPI `3.0.3`; `:streamGenerateContent` trả SSE `text/event-stream`. |
| HTTP API | Assistant Client API (`GET /models`, `POST /responses`, `/compact`, `/images/*`) | ✅ Đã có | `crates/hub-api/src/parity_routes.rs` | Đã đăng ký đủ 5 routes dưới `/clients/assistant/v1/*`, cô lập namespace `assistant:`. |
| HTTP API | `GET /clients/assistant/v1/responses` (426 Upgrade Required) | ✅ Đã có | `crates/hub-api/src/parity_routes.rs`, `lib.rs` | Trả `426 Upgrade Required` đồng nhất với `GET /v1/responses`. |
| HTTP API | Admin lifecycle (`drain`, `resume`, `shutdown`, `cancel-turn`, `interrupt-turn`, `cancel-turns`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 6 endpoint điều khiển turn & shutdown êm ái. |
| HTTP API | Admin models (`GET`, `override`, `provider-toggle`, `reset`, `refresh`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 5 endpoint quản trị catalog. |
| HTTP API | Admin limits (`GET`, `refresh`) | ✅ Đã có | `crates/hub-api/src/routes.rs` | Đầy đủ 2 endpoint hạn mức. |
| HTTP API | `utoipa` OpenAPI `3.0.3` validation test khớp 100% Axum router | ✅ Đã có | `crates/hub-api/src/lib.rs` | Test `openapi_3_0_3_matches_every_registered_axum_route` pass 100%. |
| HTTP API | Bearer Auth cho `/admin/*` & `HttpTurnCounter` riêng | ✅ Đã có | `crates/hub-api/src/lib.rs`, `routes.rs`, `crates/hub-core/src/config.rs` | Middleware `require_admin_bearer` dùng `constant_time_eq` với `~/.codex-hub/control-token` (`0600`), khai báo `BearerAuth` trong OpenAPI `3.0.3`, Tauri Desktop tự truyền qua IPC; `HttpTurnCounter` RAII xuất `httpActiveTurns` qua `/healthz`. |

---

### Nhóm 3 — Core Engine, Protocol, Browser Host & Codex Integration

| Nhóm | Tính năng | Trạng thái | File hiện có / Chặng dự kiến | Ghi chú thiết kế |
| :--- | :--- | :---: | :--- | :--- |
| Core | Normalizer (trailing tool results sau `<command_sessions>`, `call_summary`, `permissionContext` 2 lớp) | ✅ Đã có | `crates/hub-protocol/src/normalizer.rs`, `sanitizer.rs` | Có Golden Parity test (`tests/golden_parity.rs`). |
| Core | Prompt Compiler (User-first Turn 1, mình-bạn, `tools.describe`, `skills.describe`, Adaptive Re-Anchor, `conversation-history.txt`, `trim_head_tail`, `thread_title`, `exit 1` guard) | ✅ Đã có | `crates/hub-protocol/src/{prompt,templates,thread_title}.rs` | Đầy đủ `skills.describe`, `trim_head_tail`, `is_silent_search_no_match`, và `synthesize_local_thread_title` (`0ms` không mở Chrome). |
| Core | Strict `<webResponse>` Parser (18 error codes, nested fence, `webResponse`/`xml`, trailing noise, inline backtick, glued preamble, fenced `<tool_call>` example guard, `apply_patch` `$...$` merge, `CannedRefusal`, `StructuredJsonOutput`) | ✅ Đã có | `crates/hub-protocol/src/parser.rs`, `canned_refusal.rs`, `fixtures/protocol-golden.json` | Đính chính kiểm toán: đã có `has_collapsed_diff_newlines` và golden fixture `apply_patch_collapsed_dollar_lines_196` từ Chặng 1. |
| Core | `tiktoken-rs` tokenizer & `htmd` HTML-to-Markdown | ✅ Đã có | `crates/hub-protocol/src/tokenizer.rs`, `markdown.rs` | Chạy pure Rust, không nghẽn event loop. |
| Core | Turn Engine (retained tab, scoped release, SSE heartbeat, `TurnTrace`, `ResponseParseStore`, `PerformanceStore`, persistent state stores) | ✅ Đã có | `crates/hub-turn-engine/src/{engine,conversation,state_stores,telemetry}.rs` | Đủ `ThreadProviderBindingStore`, `V2ConversationStore`, `ResponsesStateStore` (`0600`, LRU 500) và usage/performance sessions/diagnostics nâng cao. |
| Core | Limits & Failover (`LimitStore`, `ProfileFailoverCoordinator`, persistent stores) | ✅ Đã có | `crates/hub-browser-host/src/{limits,failover,failover_stores}.rs` | Đủ `ProfileFailoverSettingsStore`, `ProfileQuotaCycleStore`, `ThreadProfileBindingStore` bền vững trên đĩa + lọc provider. |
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
| Adapters | `adapter-gemini` Image (`ImageGenerationProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-gemini/src/image.rs` | Đã bổ sung ưu tiên nút **Download full-size** (`allow_downloads_to` + magic bytes MIME) trước `<canvas>`/`fetch`; giữ `🟡` chờ test tài khoản thật. |
| Adapters | `adapter-chatgpt` (`WebTextTurnProvider`, `ModelDiscoveryProvider`, `UsageLimitProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-chatgpt/src/*.rs` | Đã bổ sung `ChatGptDocumentCache` dedup tài liệu theo `conversation_id`; giữ `🟡` chờ test tài khoản thật. |
| Adapters | `adapter-claude` (`WebTextTurnProvider`, `ModelDiscoveryProvider`, `UsageLimitProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-claude/src/*.rs` | Đã bổ sung `ClaudeEffortLevel` (`word-boundary` + CDP fallback); giữ `🟡` chờ test tài khoản thật. |
| Adapters | `adapter-ai-studio` (Text + parallel `SpeechSynthesisProvider` qua `SpeechSlotPool`) | 🟡 Khung / Một phần | `crates/adapters/adapter-ai-studio/src/{lib,slot_pool,speech}.rs` | Đã bổ sung `resolve_speaker_voice_bindings` & `select_voice_in_picker_drawer`; giữ `🟡` chờ test tài khoản thật. |
| Adapters | `adapter-duck-ai` (`WebTextTurnProvider`, `ModelDiscoveryProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-duck-ai/src/*.rs` | Đã bổ sung `DuckCustomizeResponsesConfig` & `handle_duck_compaction_if_needed`; giữ `🟡` chờ test tài khoản thật. |
| Adapters | `adapter-m365` (`WebTextTurnProvider`, `ModelDiscoveryProvider`) | 🟡 Khung / Một phần | `crates/adapters/adapter-m365/src/*.rs` | Đã bổ sung `attach_files_via_plus_menu` (EN/VI); giữ `🟡` chờ test tài khoản thật. |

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
| CLI | `performance <start\|stop\|status\|list\|get> [--json]` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Quản lý session benchmark kèm mẫu CPU/RAM từ terminal (`TelemetryStore`). |
| CLI | `service <status\|install\|start\|restart\|stop\|cancel-turns>` | ✅ Đã có | `crates/hub-core/src/service.rs`, `crates/hub-cli/src/main.rs` | Hỗ trợ `launchd` / `systemd --user` / Task Scheduler kèm `--dry-run` và `--json`. |
| CLI | `assistant <serve\|setup\|doctor\|status>` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Quản lý, chẩn đoán và khởi chạy Assistant & Telegram Bridge từ CLI. |
| CLI | `mcp <schedule\|assistant-telegram\|telegram>` | ✅ Đã có | `crates/hub-cli/src/mcp_stdio.rs` | 3 MCP stdio server chuẩn JSON-RPC 2.0 đi kèm cho Codex CLI. |
| CLI | `uninstall --yes` | ✅ Đã có | `crates/hub-cli/src/main.rs` | Gỡ sạch route Codex CLI, khôi phục config cũ và xóa journal. |
