# Kiến Trúc Hệ Thống `codex-hub-rs`

> Tài liệu mô tả kiến trúc chuẩn từ **MVP 1 (Gemini Adapter)** đến **Final v1.0 (Full Parity: 6 Adapters + Desktop Tauri v2 + Image/TTS + Assistant/Telegram)**.

## 1. Triết lý cốt lõi

**`codex-hub-rs`** là phiên bản thiết kế mới từ đầu bằng Rust nhằm thay thế kiến trúc cũ *Electron (~200 MB) + Bun (~100 MB) + `playwright-core`*.

| Thành phần | Công nghệ mới | Lý do lựa chọn |
| :--- | :--- | :--- |
| **Desktop Shell** *(Chặng 4)* | Tauri v2 (`WKWebView` / `WebView2` / `WebKitGTK`) | Bộ cài **~15 MB**, RAM nền thấp, UI React 19 tái sử dụng trực tiếp design system Codex Hub |
| **HTTP/SSE Gateway** *(Chặng 3)* | `axum` + `utoipa` (OpenAPI 3.0.3) | Đa luồng thật trên Tokio, SSE heartbeat ổn định, 1 nguồn chân lý cho schema & Swagger |
| **Browser Engine** *(Chặng 2)* | **Managed External Chrome / Edge / Brave / Chromium** qua Rust CDP (`chromiumoxide` / Tokio WS) | Hỗ trợ đủ macOS/Windows/Linux (kể cả khi `WKWebView` thiếu CDP); loại bỏ giải mã cookie Keychain/DPAPI, lỗi `window.chrome` rỗng, giả mạo `Sec-CH-UA` và rớt phiên DBSC |
| **Fallback thiếu Browser** *(Chặng 2)* | Tự tải *Chrome for Testing* vào `~/.codex-hub/browser/` | Giữ bộ cài mặc định siêu nhẹ (~15 MB) nhưng vẫn chạy 100% trên máy chưa cài sẵn Chrome/Edge |
| **Protocol & Prompt** *(Chặng 1)* | Pure Rust (`hub-protocol`) + `tiktoken-rs` + `htmd` | Loại bỏ nghẽn event loop, kiểm thử bằng bộ golden parity fixtures |
| **Assistant / Telegram** *(Chặng 6)* | Crates `hub-assistant` & `hub-telegram` chạy **in-process** | Không còn tiến trình daemon mồ côi chạy trùng |

### Chế độ chạy trình duyệt kép (Dual Browser Mode)
Cùng **1 thư mục `--user-data-dir` cô lập** cho mỗi `(provider, profile_id)`:
- **`HeadlessNew` (`--headless=new`):** Chạy turn ngầm cho Codex CLI — không bật cửa sổ rác, không chiếm Dock/Taskbar trên cả macOS/Windows/Linux.
- **`Headed`:** Mở cửa sổ trình duyệt thật khi user bấm **Sign in** (đăng nhập trực tiếp an toàn) hoặc **Show Browser** (debug DOM/turn trực tiếp). Trên macOS nếu provider gắt bot-check cần cửa sổ headed nền, fallback sang *Chrome for Testing* gắn `LSUIElement=1`.

---

## 2. Sơ đồ kiến trúc tổng thể

```mermaid
flowchart TB
    Client["Codex CLI / OpenAI-compatible Client"] --> Api["hub-api (Axum + Utoipa :17841)"]
    Desktop["apps/hub-desktop (Tauri v2 UI)"] -. "In-process / Command" .-> Api
    Cli["hub-cli (codex-hub)"] --> Api
    Telegram["hub-telegram & hub-assistant (Chặng 6)"] -. "In-process" .-> Engine

    Api --> Engine["hub-turn-engine (Retained Tabs, Heartbeat, Trace)"]
    Engine --> Protocol["hub-protocol (Normalizer, Prompt 'mình-bạn', Strict Parser)"]
    Engine --> Failover["ProfileFailoverCoordinator & LimitStore"]
    Engine --> AdapterG["adapter-gemini (MVP 1)"]
    Engine -.-> AdapterMore["adapter-chatgpt / claude / ai-studio / duck-ai / m365"]

    AdapterG --> Cdp["hub-cdp (Rust CDP, VerifiedClick, NetworkTracker)"]
    AdapterG --> Host["hub-browser-host (BrowserLocator, ManagedChromeHost, FreshSurfacePool)"]
    Host --> Chrome["Chrome / Edge / Chromium (--user-data-dir riêng từng profile)"]
    Cdp <-->|"WebSocket CDP"| Chrome
```

---

## 3. Luồng thực thi 1 Turn (Sequence)

```mermaid
sequenceDiagram
    participant C as Codex CLI
    participant A as hub-api (Axum)
    participant E as hub-turn-engine
    participant P as hub-protocol
    participant G as adapter-gemini
    participant H as hub-browser-host
    participant B as Chrome (CDP)

    C->>A: POST /v1/responses (SSE stream)
    A->>P: Normalize payload + giữ trailing tool_results + call_summary
    A->>E: Run turn (conversation_key, model)
    E->>H: Acquire surface (retained tab hoặc FreshSurfacePool)
    H-->>E: Surface descriptor (profile_id, cdp_ws_url)
    E->>P: Compile prompt ngôi "mình - bạn" (User-first / Re-Anchor / history.txt)
    E->>G: Execute browser turn
    G->>B: Select model/thinking (0-click fast-path + Dual-UI + VerifiedCdpClick)
    G->>B: Insert prompt & submit (theo dõi StreamGenerate qua NetworkTracker)
    loop Streaming / Deep Thinking (300s-360s)
        E-->>C: SSE heartbeat giữ kết nối
        B-->>G: DOM observer / Clipboard salvage
    end
    G-->>E: Raw response + extraction source + timing breakdown
    E->>P: Strict <webResponse> parser
    E-->>A: FinalAnswer hoặc ToolCalls (hoặc HubError)
    A-->>C: OpenAI Responses SSE events + usage (tiktoken-rs)
```

---

## 4. Tổ chức Cargo Workspace

```text
codex-hub-rs/
├── Cargo.toml                     # Workspace root (shared target/)
├── .cargo/config.toml             # jobs = 4 tối ưu Mac M1 16GB
├── AGENTS.md                      # Quy tắc bất biến cho Antigravity
├── ARCHITECTURE.md                # Tài liệu này
├── DESIGN.md                      # Design system & UX spec
├── fixtures/                      # Synthetic golden test vectors
│   └── protocol-golden.json
├── crates/
│   ├── hub-core/                  # [Chặng 1 ✓] Config, Error, Canonical types, Capability Traits
│   ├── hub-protocol/              # [Chặng 1 ✓] Normalizer, Prompt Compiler, Parser, Tokenizer, Markdown
│   ├── hub-browser-host/          # [Chặng 1: Locator | Chặng 2: ManagedChromeHost & Pool]
│   ├── hub-cdp/                   # [Chặng 2] CDP client, HumanInteractionDriver, VerifiedCdpClick, NetworkTracker
│   ├── hub-turn-engine/           # [Chặng 3] WebTurnEngine, Heartbeat, Re-Anchor, Trace & PerformanceStore
│   ├── adapters/
│   │   ├── adapter-gemini/        # [Chặng 3] MVP 1: Gemini Dual-UI + Model Discovery + Limits (+ Image Chặng 5)
│   │   ├── adapter-chatgpt/       # [Chặng 5] Kế hoạch mở rộng
│   │   ├── adapter-claude/        # [Chặng 5] Kế hoạch mở rộng
│   │   ├── adapter-ai-studio/     # [Chặng 5] Chat + Parallel SpeechSynthesisProvider
│   │   ├── adapter-duck-ai/       # [Chặng 5] Kế hoạch mở rộng
│   │   └── adapter-m365/          # [Chặng 5] Kế hoạch mở rộng
│   ├── hub-api/                   # [Chặng 3] Axum router + Utoipa OpenAPI 3.0.3
│   ├── hub-cli/                   # [Chặng 1: doctor/info | Chặng 3: serve]
│   ├── hub-assistant/             # [Chặng 6] Trợ lý cục bộ in-process
│   └── hub-telegram/              # [Chặng 6] Telegram bridge in-process
└── apps/
    └── hub-desktop/               # [Chặng 4] Tauri v2 Control Center (React 19)
```

---

## 5. Thiết kế Capability Traits (`crates/hub-core/src/traits.rs`)

Thay vì một interface khổng lồ, mỗi khả năng là một trait độc lập:

- `BrowserSurfaceHost`: cấp phát, tái sử dụng, thu hồi tab và chuyển đổi `HeadlessNew` ↔ `Headed`.
- `WebTextTurnProvider`: chạy một turn hội thoại/tool-calling trên giao diện web (bắt buộc cho mọi adapter).
- `ModelDiscoveryProvider`: tự quét danh sách model thực tế theo từng profile (gom nhãn EN/VI).
- `UsageLimitProvider`: đọc hạn mức và mốc giờ reset của profile.
- `ImageGenerationProvider`: tạo/sửa ảnh (Gemini Image, ...).
- `SpeechSynthesisProvider`: tổng hợp giọng nói song song qua slot pool (AI Studio TTS).

---

## 6. Hợp đồng HTTP API (`hub-api`, tương thích ngược 100%)

Mặc định bind tại `http://127.0.0.1:17841`:

### Public / Codex API
- `GET /v1/models` — Danh sách model khả dụng (`<provider>/auto` đứng đầu, `priority: 0`).
- `POST /v1/responses` — Responses API v1 (hỗ trợ SSE streaming & non-streaming).
- `POST /v1/responses/compact` — Remote compaction.
- `POST /v2/responses` — Responses API v2 (raw / structured JSON).
- `POST /v1/images/generations`, `POST /v1/images/edits` — Image API *(Chặng 5)*.
- `GET /v1/limits` — Trạng thái hạn mức công khai.
- `POST /v1beta/models/{model}:{method}` — Gemini TTS compatibility (`generateContent` / `streamGenerateContent`, *Chặng 5*).

### Assistant API *(Chặng 6)*
- `GET /clients/assistant/v1/models`
- `POST /clients/assistant/v1/responses`
- `POST /clients/assistant/v1/responses/compact`
- `POST /clients/assistant/v1/images/generations`
- `POST /clients/assistant/v1/images/edits`

### Admin & OpenAPI Docs
- `GET /healthz`
- `GET /openapi.json` (alias `/swagger.json`), `GET /docs` (alias `/swagger`)
- `POST /admin/drain`, `POST /admin/resume`, `POST /admin/shutdown`
- `POST /admin/cancel-turn`, `POST /admin/interrupt-turn`, `POST /admin/cancel-turns`
- `GET /admin/models`, `PUT /admin/models/override`, `PUT /admin/models/provider-toggle`, `POST /admin/models/reset`, `POST /admin/models/refresh`
- `GET /admin/limits`, `POST /admin/limits/refresh`

---

## 7. Cấu trúc thư mục dữ liệu runtime (`~/.codex-hub/`)

Có thể ghi đè qua biến môi trường `CODEX_HUB_HOME`. Quyền mặc định trên Unix: thư mục `0700`, file nhạy cảm `0600`.

```text
~/.codex-hub/
├── config.json                  # HubConfig (host, port, low_resource, default_model...)
├── models-catalog.json          # Model catalog đã khám phá theo từng profile
├── limits-state.json            # Trạng thái quota / cooldown / reset_at
├── browser/                     # Chrome for Testing portable (nếu máy thiếu Chrome/Edge)
├── profiles/
│   └── <provider>/
│       └── <profile_id>/
│           ├── meta.json        # Tên, disabled, auth_status, updated_at
│           └── user-data/       # Chromium --user-data-dir cô lập
└── logs/
    ├── hub.jsonl                # Log hệ thống có cấu trúc
    ├── performance.jsonl        # Breakdown acquire/cdp/picker/submit
    ├── response-parse.jsonl     # Bản ghi chẩn đoán parse (rp_...)
    └── turn-traces/             # Chi tiết từng turn để chẩn đoán
```

---

## 8. Bảng ánh xạ lỗi (`HubError` → HTTP & Failover)

| Biến thể `HubError` | HTTP | OpenAI `error.type` | `retryable` | Kích hoạt Profile Failover |
| :--- | :---: | :--- | :---: | :---: |
| `AuthRequired` | `401` | `authentication_error` | `false` *(sau khi hết profile)* | ✅ |
| `QuotaExhausted` | `429` | `insufficient_quota` | `false` *(sau khi hết profile)* | ✅ |
| `SafeguardBlocked` | `400` | `content_policy_violation` | `false` | ❌ |
| `InvalidRequest` | `400` | `invalid_request_error` | `false` | ❌ |
| `Protocol` | `502` | `protocol_error` | `true` *(tùy giới hạn lượt)* | ❌ |
| `BrowserIdleTimeout` | `504` | `upstream_timeout` | `true` | ❌ |
| `BrowserHardTimeout` | `504` | `upstream_timeout` | `false` | ❌ |
| `BrowserNotFound` | `503` | `browser_unavailable` | `false` | ❌ |
| `Upstream` | `502` | `upstream_error` | `true` | ❌ |
| `Io` / `Internal` | `500` | `server_error` | `false` | ❌ |

---

## 9. Khung Xử Lý Tác Vụ Dài (Long-Task Harness)

Xem đặc tả đầy đủ 10 bất biến (`INV-01` → `INV-10`), sơ đồ luồng tổng thể và cơ chế tự phục hồi / dự phòng khẩn cấp (`INV-07` chỉ là backup sau 2 lần retry cùng URL) tại [docs/architecture/LONG_TASK_HARNESS.md](./docs/architecture/LONG_TASK_HARNESS.md).
