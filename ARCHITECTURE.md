# Kiến Trúc Hệ Thống `codex-hub-rs`

> Tài liệu mô tả kiến trúc chuẩn hiện hành của **`codex-hub-rs`** (`v1.8.29` — 6 Adapters + Desktop Tauri v2 + Image/TTS + Assistant/Telegram + `hub_self`).

## 1. Triết lý cốt lõi

**`codex-hub-rs`** là phiên bản thiết kế mới từ đầu bằng Rust nhằm thay thế kiến trúc cũ *Electron (~200 MB) + Bun (~100 MB) + `playwright-core`*.

| Thành phần | Công nghệ hiện hành | Lý do lựa chọn |
| :--- | :--- | :--- |
| **Desktop Shell** | Tauri v2 (`WKWebView` / `WebView2` / `WebKitGTK`) + `tauri-plugin-single-instance` + `tauri-plugin-notification` + `RunEvent::Reopen` | Bộ cài **~15 MB**, chặn mở trùng tiến trình/cổng `17841`, hủy cửa sổ chính khi đóng xuống Tray để giải phóng RAM WebKit nhưng giữ nguyên Gateway/Telegram/Notification Dispatcher chạy nền |
| **HTTP/SSE/WS Gateway** | `axum` + `utoipa` (OpenAPI 3.0.3) | Đa luồng thật trên Tokio, SSE heartbeat & đồng bộ UI realtime (`ui_state_updated`), WebSocket PTY Terminal (`portable-pty`), 1 nguồn chân lý cho schema & Swagger |
| **Browser Engine** | **`HybridDesktopHost`**: mặc định **`TauriWebviewHost`** (Native WebView `WKWebView`/`WebView2`) cho 5 provider + **`ManagedChromeHost`** (Chrome/Edge/Brave/Chromium qua Rust CDP) ở chế độ `auto`/`chrome` và **luôn thống nhất cho toàn bộ AI Studio** (Chat, TTS, Model Discovery, Sign in, Show Browser) | Chạy đa nền tảng macOS/Windows/Linux, giữ RAM nhẹ cho 5 provider trên WebView; riêng AI Studio dùng chung 1 phiên Chrome `user-data/` duy nhất ở mọi `BrowserEngineMode` (tôn trọng `showBrowserDuringTurns`: `--headless=new` sạch UA khi tắt, `Headed` khi bật, tự mở Chrome sạch qua `open_chrome_login` khi `AuthRequired`) để tránh tách đôi cookie và vượt giới hạn 60s `NSURLSession` của `WKWebView` |
| **Protocol & Prompt** | Pure Rust (`hub-protocol`) + `tiktoken-rs` + `htmd` | Giao thức 4-backtick ````markdown bọc `[[RESP]]` (`[[CALL]]`, `[[PATCH]]`, `[[STEP]]`), micro-anchor chống quên cú pháp ở vòng lặp sâu/lỗi tool |
| **Assistant & Telegram** | Crates `hub-assistant` & `hub-telegram` chạy **in-process** | **Đội ngũ Chuyên gia (`Specialist Agents` + `ask_agent` hỗ trợ đồng bộ & chạy nền `background: true` kèm Fan-in)**, **Bộ nhớ 2 tầng** (`memory/profile.md` chung + `agents/<id>/memory/` cô lập), SQLite FTS5 + Context Graph (`assistant.db`), Micro-Handoff 2 tầng, Cron theo Agent, `async_exec`, và **3 System MCP Rust thuần** (`hub_media`, `hub_web`, `hub_self`) |

### Chế độ trình duyệt & phiên trò chuyện
Cùng **1 không gian cô lập** cho mỗi `(provider, profile_id)`:
- **`HeadlessNew` / hidden WebView:** Chạy turn ngầm — không bật cửa sổ rác, không chiếm Dock/Taskbar. Bộ thu hồi định kỳ (30s) chạy song hành cho cả Native WebView và `ManagedChromeHost` theo **2 tầng TTL**: `3 phút` (`1 phút` khi bật `lowResource`) cho tiến trình Chrome rỗng hoặc chỉ giữ TTS (`ai-studio-speech`), `8 phút` (`4 phút` khi bật `lowResource`) cho tab hội thoại Chat (không tự đóng cửa sổ `Headed` hoặc tab đang `in_use`). Ở chế độ `HeadlessNew`, `ManagedChromeHost` đóng mọi tab không theo dõi (kể cả tab khôi phục phiên cũ như `chrome://settings/help`) sau khi tab chính sẵn sàng.
- **`Headed`:** Mở cửa sổ trình duyệt thật khi user bấm **Sign in** hoặc **Show Browser** (nút đóng `X` trên worker WebView chỉ ẩn cửa sổ để giữ phiên).
- **Saved / Temporary Chat Mode:** Điều khiển qua `use_saved_chats` trên ChatGPT, Claude và Gemini (kèm hậu kiểm DOM sạch và Micro-Handoff khi đổi provider/model).

---

## 2. Sơ đồ kiến trúc tổng thể

```mermaid
flowchart TB
    Client["Codex CLI / OpenAI-compatible Client"] --> Api["hub-api (Axum + Utoipa :17841)"]
    Desktop["apps/hub-desktop (Tauri v2 + React 19)"] -. "In-process / HTTP / SSE / WS" .-> Api
    Cli["hub-cli (codex-hub)"] --> Api
    Telegram["hub-telegram & hub-assistant (in-process)"] -. "In-process" .-> Engine

    Api --> Engine["hub-turn-engine (Retained Tabs, Heartbeat, Trace)"]
    Engine --> Protocol["hub-protocol (Normalizer, Prompt 'mình-bạn', [[RESP]] Parser)"]
    Engine --> Failover["ProfileFailoverCoordinator & LimitStore"]
    Engine --> Adapters["6 Adapters: gemini / chatgpt / claude / ai-studio / duck-ai / m365"]

    Adapters --> Cdp["hub-cdp (Rust CDP, VerifiedClick, response_poll)"]
    Adapters --> Hybrid["HybridDesktopHost"]
    Hybrid --> Webview["TauriWebviewHost (WKWebView / WebView2)"]
    Hybrid --> ChromeHost["ManagedChromeHost (Chrome / Edge / Chromium CDP)"]
    Telegram --> SysMcp["System MCP: hub_media · hub_web · hub_self"]
```

---

## 3. Luồng thực thi 1 Turn (Sequence)

```mermaid
sequenceDiagram
    participant C as Codex CLI / Desktop / Telegram
    participant A as hub-api (Axum)
    participant E as hub-turn-engine
    participant P as hub-protocol
    participant Ad as Web Adapter (6 providers)
    participant H as HybridDesktopHost
    participant B as Native WebView / Chrome (CDP)

    C->>A: POST /v1/responses hoặc Assistant Turn
    A->>P: Normalize payload + giữ trailing tool_results + micro-anchor (depth >= 8 / error)
    A->>E: Run turn (conversation_key, model, reasoning_effort)
    E->>H: Acquire surface (TauriWebviewHost hoặc ManagedChromeHost)
    H-->>E: Surface descriptor (profile_id, page/cdp handle)
    E->>P: Compile prompt ngôi "mình - bạn" (User-first / Micro-Handoff / .txt attachment)
    E->>Ad: Execute browser turn
    Ad->>B: Select model & thinking đa gói (0-click fast-path + Dual-UI EN/VI)
    Ad->>B: Insert prompt & Verified Submit (click_attempted == true)
    loop Streaming / Deep Thinking
        E-->>C: SSE heartbeat giữ kết nối
        B-->>Ad: hub-cdp::response_poll / Clipboard salvage 3 tầng
    end
    Ad-->>E: Raw response + extraction source + timing breakdown
    E->>P: Strict 4-backtick [[RESP]] / [[CALL]] / [[PATCH]] / [[STEP]] parser
    E-->>A: FinalAnswer hoặc ToolCalls (hoặc HubError)
    A-->>C: SSE events / kết quả tool & [[RESULT]]
```

---

## 4. Tổ chức Cargo Workspace

Hai workspace giữ `target/` độc lập để khớp `.github/workflows/release.yml` (cấm ép `target-dir` toàn cục trong `.cargo/config.toml`).

```text
codex-hub-rs/
├── Cargo.toml                     # Workspace root (shared target/)
├── .cargo/config.toml             # jobs = 4 tối ưu Mac M1 16GB
├── AGENTS.md                      # Quy tắc bất biến cho AI coding agents
├── ARCHITECTURE.md                # Tài liệu này
├── DESIGN.md                      # Design system & UX spec
├── assets/
│   └── builtin-skills/            # System skills nhúng vào binary (vd: codex-hub-guide)
├── fixtures/                      # Synthetic golden test vectors
├── crates/
│   ├── hub-core/                  # Config (kèm normalize appearance), Error, Canonical types, Capability Traits
│   ├── hub-protocol/              # Normalizer, Prompt Compiler, [[RESP]] Parser, Micro-Anchor, Tokenizer, Markdown
│   ├── hub-browser-host/          # BrowserLocator, ManagedChromeHost, ProfileStore, LimitStore, Failover, .codexprofiles
│   ├── hub-cdp/                   # CDP client, response_poll dùng chung, Clipboard salvage, NetworkTracker
│   ├── hub-codex-integration/     # Quản lý ~/.codex/config.toml (rollback journal, MCP TOML, OAuth2 PKCE)
│   ├── hub-turn-engine/           # WebTurnEngine, ModelCatalogStore, TelemetryStore, Heartbeat, Trace
│   ├── adapters/
│   │   ├── adapter-gemini/        # Dual-UI + Model/Thinking Discovery + Limits + ImageGenerationProvider + Temporary Mode
│   │   ├── adapter-chatgpt/       # Model Discovery + Slider/Think đa gói + Usage Limits + Temporary Mode + Cloudflare guard
│   │   ├── adapter-claude/        # Model Discovery + Effort submenu + Usage Limits + Incognito Mode + Cloudflare guard
│   │   ├── adapter-ai-studio/     # Chat + Model Discovery + Parallel SpeechSynthesisProvider (TTS)
│   │   ├── adapter-duck-ai/       # Chat + Model Discovery
│   │   └── adapter-m365/          # Chat + Model Discovery + Fluent UI Mode Switcher
│   ├── hub-api/                   # Axum router + Utoipa OpenAPI 3.0.3 + SSE + Binary stream + PTY WS
│   ├── hub-cli/                   # CLI codex-hub (doctor, route, serve, mcp stdio)
│   ├── hub-assistant/             # Assistant in-process, SQLite FTS5/Graph, Cron, async_exec, Skills, 3 System MCP
│   ├── hub-telegram/              # Telegram bridge in-process (pairing, epoch guard, media/voice STT tools)
│   ├── vendor-tinyasr/            # Vendored Apache-2.0 tinyasr pure-Rust ASR engine (main branch, 0 dep)
│   ├── hub-stt/                   # Local STT provider (on-demand models, Smart VAD chunker, alignment, SRT/VTT, live WS)
│   ├── hub-tts/                   # Local TTS sidecar manager (VieNeu-TTS-Rust on-demand, SHA-256, Markdown->speech, stream)
│   └── hub-cli/                   # CLI codex-hub (doctor, route, serve, mcp stdio)
└── apps/
    └── hub-desktop/               # Tauri v2 Control Center (React 19, HybridDesktopHost, workspace riêng tại src-tauri/)
```

---

## 5. Thiết kế Capability Traits (`crates/hub-core/src/traits.rs`)

- `BrowserSurfaceHost`: cấp phát, tái sử dụng, thu hồi tab, chuyển đổi `HeadlessNew` ↔ `Headed`, `acquire_chrome_surface` (mở trực tiếp `initial_url` cho AI Studio TTS trên `ManagedChromeHost`, tôn trọng `showBrowserDuringTurns`: `--headless=new` sạch UA khi tắt, `Headed` khi bật) và `open_chrome_login` (mở Chrome sạch không CDP khi `AuthRequired`). Toàn bộ provider **AI Studio** luôn thống nhất chạy `ManagedChromeHost` ở mọi `BrowserEngineMode` để dùng chung 1 phiên đăng nhập cho Chat, TTS, Model Discovery, Sign in và Show Browser.
- `WebTextTurnProvider`: chạy một turn hội thoại/tool-calling trên giao diện web (bắt buộc cho mọi adapter).
- `ModelDiscoveryProvider`: tự quét danh sách model và mức thinking thực tế theo từng profile (gom nhãn EN/VI).
- `UsageLimitProvider`: đọc hạn mức và mốc giờ reset của profile.
- `ImageGenerationProvider`: tạo/sửa ảnh (Gemini Image, ...).
- `SpeechSynthesisProvider`: tổng hợp giọng nói song song qua slot pool (AI Studio TTS).
- `SpeechTranscriptionProvider`: nhận dạng giọng nói cục bộ (`tinyasr` mặc định, chừa sẵn mở rộng qua `SttConfig.engine`), hỗ trợ Smart VAD Pre-Chunker, `ContextGraph` (`DEFAULT_CONTEXT_SCORE`), gióng `reference_script`, xuất `text`/`srt`/`vtt`/`json`/`verbose_json`, lazy-load và Idle TTL eviction.
- `LocalTtsProvider`: tổng hợp giọng nói cục bộ on-demand (`VieNeu-TTS-Rust` sidecar `v3-Turbo Q8`/`base`/`nano`), xác thực SHA-256 khi tải binary, bộ lọc Markdown-to-speech thuần Rust `O(n)`, streaming PCM/WAV qua loopback và tự tắt sidecar giải phóng RAM về `0 MB` khi rảnh.

---

## 6. Hợp đồng HTTP / SSE / WS API (`hub-api`)

Mặc định bind tại `http://127.0.0.1:17841` (các endpoint `/admin/*` bảo vệ bằng Bearer `control-token`):

### Public / Codex & Assistant API
- `GET /v1/models`, `POST /v1/responses`, `POST /v1/responses/compact`, `POST /v2/responses`
- `POST /v1/images/generations`, `POST /v1/images/edits`, `GET /v1/limits`
- `POST /v1/audio/transcriptions` *(OpenAI-compatible multipart, hỗ trợ `text`/`srt`/`vtt`/`json`/`verbose_json` + `reference_script`, giới hạn 100 MiB)*
- `POST /v1/audio/speech` *(OpenAI-compatible JSON, hỗ trợ `wav`/`pcm` streaming, lọc Markdown tự động, header `x-codex-hub-tts-*`)*
- `POST /v1beta/models/{model}:{method}` (Gemini TTS compatibility)
- `GET /clients/assistant/v1/models`, `POST /clients/assistant/v1/responses`, `/responses/compact`, `/images/*`

### Admin, Ecosystem, Realtime & OpenAPI Docs
- `GET /healthz`, `GET /openapi.json` (`/swagger.json`), `GET /docs` (`/swagger`)
- `POST /admin/drain`, `/admin/resume`, `/admin/shutdown`, `/admin/cancel-turn*`, `/admin/interrupt-turn`
- `GET/PUT /admin/settings`, `GET/PUT /admin/ui-state` *(lưu & phát SSE `ui_state_updated` / `notifications_updated` đồng bộ `0ms`)*
- `GET /admin/assistant/events` *(SSE realtime: snapshot, turn, focus, steps, tool, attachment, `async_job_updated`, `ui_state_updated`, `notifications_updated`)*
- `GET /admin/models`, `/admin/limits`, `/admin/browsers`, `/admin/profiles/*` *(kể cả export/import `.codexprofiles` dạng `application/octet-stream`)*
- `POST /admin/assistant/chat/send` *(SSE, hỗ trợ `quotes` `quote_ref`, `agentId` & `@handle`)*, `POST /admin/assistant/side-question` *(SSE ephemeral, text-only, ưu tiên profile rảnh)*, `POST /admin/assistant/side-question/promote` *(lưu thành thread mới trong `assistant.db`)*
- `GET/POST /admin/assistant/agents`, `PUT/DELETE /admin/assistant/agents/{agent_id}` *(CRUD Đội ngũ Chuyên gia)*, `GET/PUT /admin/assistant/memory?scope=<shared|agent_id>` *(Bộ nhớ 2 tầng)*
- `GET/PUT /admin/mcp/system` (`hub_media`, `hub_web`, `hub_self`), `/admin/mcp/*` (kể cả OAuth2 PKCE), `/admin/skills/*`
- `GET /admin/stt/status`, `POST /admin/stt/models/download`, `DELETE /admin/stt/models/{pack_id}` *(quản lý model STT on-demand `core` / `vi` / `en`)*, `WS /admin/stt/stream` *(live dictation PCM 16 kHz mono)*
- `GET /admin/tts/status`, `POST/DELETE /admin/tts/install`, `POST /admin/tts/unload` *(cài/gỡ on-demand & tắt sidecar `VieNeu-TTS-Rust` giải phóng RAM)*
- `WebSocket` PTY Terminal cho dự án trên Desktop Side Pane

---

## 7. Cấu trúc thư mục dữ liệu runtime (`~/.codex-hub/`)

Có thể ghi đè qua biến môi trường `CODEX_HUB_HOME`. Quyền mặc định trên Unix: thư mục `0700`, file nhạy cảm `0600`.

```text
~/.codex-hub/
├── control-token                # Bearer token bảo vệ /admin/* (64 hex, 0600)
├── config.json                  # HubConfig (host, port, browser_engine, appearance, notifications, low_resource...)
├── assistant.json               # Cấu hình Assistant (model, full access, memory, skills)
├── agents.json                  # Đội ngũ Chuyên gia (icon Lucide/monogram, cờ useRootMemory bảo toàn memory/ gốc, allowlist Skills/MCP, xóa tự do miễn còn ≥ 1)
├── assistant.db                 # SQLite: threads (gắn agent_id), projects (default_agent_id), messages, FTS5, Context Graph
├── system-mcp.json              # Bật/tắt hub_media, hub_web, hub_self
├── skills-config.json           # extra_dirs & disabled_skills
├── schedules.json               # Danh sách lịch chạy Cron tự động (gắn agent_id phụ trách)
├── catalog.json                 # Model catalog đồng bộ sang Codex Desktop
├── models-catalog.json          # Model catalog khám phá theo từng profile
├── limits-state.json            # Trạng thái quota / cooldown / reset_at
├── memory/                      # Tầng chung profile.md (+ preferences.md, notes.md, archive.md của Tổng quản)
├── agents/<agent_id>/memory/    # Tầng riêng từng chuyên gia: playbook.md, notes.md, archive.md cô lập
├── skills/                      # Skill tùy chỉnh của người dùng (ưu tiên cao hơn builtin)
├── builtin-skills/              # System skills đồng bộ theo marker <version>:<fnv1a64>
├── assistant-inbox/             # Tệp/ảnh đính kèm & media sinh từ hub_media (gồm voice/audio & .srt/.vtt)
├── models/asr/                  # Model STT tải on-demand (silero_vad.onnx, tinylid.bin, tinypar.tpar, vi.tzf, en-es-it-pt.tzf)
├── tts/vieneu/                  # Sidecar VieNeu-TTS-Rust tải on-demand (binary, assets/, runtime/, models/)
├── browser/                     # Chrome for Testing portable (khi máy thiếu Chrome/Edge)
├── profiles/<provider>/<id>/    # meta.json + user-data/ cô lập
└── logs/                        # hub.jsonl, performance.jsonl, response-parse.jsonl, turn-traces/, tool-outputs/ (TTL 7 ngày)
```

---

## 8. Bảng ánh xạ lỗi (`HubError` → HTTP & Failover)

| Biến thể `HubError` | HTTP | OpenAI `error.type` | `retryable` | Kích hoạt Profile Failover |
| :--- | :---: | :--- | :---: | :---: |
| `AuthRequired` | `401` | `authentication_error` | `false` *(sau khi hết profile)* | ✅ |
| `QuotaExhausted` | `429` | `insufficient_quota` | `false` *(sau khi hết profile)* | ✅ |
| `SafeguardBlocked` | `400` | `content_policy_violation` | `false` | ❌ *(chặn bảo vệ IP)* |
| `InvalidRequest` | `400` | `invalid_request_error` | `false` | ❌ |
| `Protocol` | `502` | `protocol_error` | `true` *(tùy giới hạn lượt)* | ✅ *(theo `autoSwitchProviders`, gồm `CannedRefusal`)* |
| `BrowserIdleTimeout` | `504` | `upstream_timeout` | `true` | ✅ *(sau retry, theo `autoSwitchProviders`)* |
| `BrowserHardTimeout` | `504` | `upstream_timeout` | `false` | ✅ *(theo `autoSwitchProviders`)* |
| `BrowserNotFound` | `503` | `browser_unavailable` | `false` | ❌ |
| `Upstream` | `502` | `upstream_error` | `true` | ✅ *(sau retry / lỗi `acquire_surface`, theo `autoSwitchProviders`)* |
| `Io` / `Internal` | `500` | `server_error` | `false` | ❌ |

---

## 9. Khung Xử Lý Tác Vụ Dài (Long-Task Harness)

Xem đặc tả đầy đủ 10 bất biến (`INV-01` → `INV-10`), sơ đồ luồng tổng thể và cơ chế tự phục hồi / dự phòng khẩn cấp (`INV-07` chỉ là backup sau 2 lần retry cùng URL) tại [docs/architecture/LONG_TASK_HARNESS.md](./docs/architecture/LONG_TASK_HARNESS.md).
