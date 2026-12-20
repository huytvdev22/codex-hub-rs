# codex-hub-rs

Phiên bản **Rust thế hệ mới** của **Codex Hub** — cổng chuyển tiếp OpenAI Responses API cục bộ điều khiển các Web AI (mở đầu với **Gemini Web**) thông qua **Rust CDP** và **Managed Chrome/Edge Multi-Profile**, hướng tới **1 binary native duy nhất (~15 MB)** kết hợp **Tauri v2 Control Center**.

> **Lưu ý:** Dự án này hoàn toàn tách biệt với bản Electron/Bun cũ (`../codex-chatgpt-web`) và sử dụng thư mục dữ liệu riêng **`~/.codex-hub`** (hoặc `CODEX_HUB_HOME`).

## Ưu điểm kiến trúc mới
- **Đa nền tảng đầy đủ:** macOS (`x64`/`ARM64`), Windows (`x64`/`ARM64`), Linux (`x64`/`ARM64`).
- **Không phụ thuộc `playwright-core` hay Bun runtime:** Nói chuyện thẳng với Chrome/Edge/Brave/Chromium qua Rust CDP WebSocket.
- **Đăng nhập bền vững:** Dùng trình duyệt thật với `--user-data-dir` riêng từng profile — không cần giải mã cookie Keychain/DPAPI, tránh lỗi `window.chrome` rỗng / `Sec-CH-UA` / DBSC.
- **Mở rộng đa adapter bằng Capability Traits:** Bắt đầu gọn với `adapter-gemini` (MVP 1), sẵn khung mở rộng cho ChatGPT, Claude, AI Studio (kèm TTS song song), Duck.ai, M365 Copilot và Assistant/Telegram in-process.

## Trạng thái hiện tại: **Chặng 4 — Desktop Control Center (Tauri v2 + React 19)**
- [x] **Chặng 1:** Workspace, CI/CD, tài liệu chuẩn, `hub-core`, `hub-protocol` (Golden Parity Tests), `BrowserLocator`, `codex-hub doctor/info`.
- [x] **Chặng 2:** `hub-cdp` (Tokio CDP, `VerifiedCdpClick`, `HumanInteractionDriver`, `GenerationNetworkTracker`, clipboard salvage, in-memory upload/download), `hub-browser-host` (`ManagedChromeHost`, `ProfileStore`, `LimitStore`, `ProfileFailoverCoordinator`, `FreshSurfacePool`, `RamGuard`, *Chrome for Testing* downloader), `codex-hub profiles/browser/cdp-smoke`.
- [x] **Chặng 3:** `adapter-gemini` (Dual-UI EN/VI, 0-click Capability Picker, Model Discovery `auto`/`helium`/`neon`, Usage Limit, cached CDP session), `hub-turn-engine`, `hub-api` (Axum + Utoipa OpenAPI `3.0.3`), `codex-hub serve/gemini-check` — **đã test E2E thật với Gemini Pro & `codex exec` v0.171.0 (2 turns / 25s)**.
- [x] **Chặng 4:** `apps/hub-desktop` (Tauri v2 + React 19 + Design Tokens `DESIGN.md`: Setup multi-profile, Models, Monitoring Usage/Performance/Diagnostics, Settings, System Tray) — binary release **`24 MB`** (`codex-hub` CLI **`17 MB`**).

## Tài liệu quan trọng
- [AGENTS.md](./AGENTS.md) — Quy tắc bắt buộc cho AI Agent & cộng tác viên.
- [ARCHITECTURE.md](./ARCHITECTURE.md) — Kiến trúc tổng thể, sơ đồ Mermaid, HTTP API contract.
- [DESIGN.md](./DESIGN.md) — Design Tokens, bố cục Desktop Tauri v2, CLI UX.
- [docs/plans/ROADMAP.md](./docs/plans/ROADMAP.md) — Lộ trình 6 chặng từ MVP 1 tới v1.0.
- [docs/troubleshooting/README.md](./docs/troubleshooting/README.md) — Tra cứu lỗi nhanh.

## Bắt đầu nhanh

```sh
# Kiểm tra format, lint và toàn bộ tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Kiểm tra môi trường máy hiện tại & trình duyệt Chromium khả dụng
cargo run -p hub-cli -- doctor
cargo run -p hub-cli -- doctor --json

# Xem thông tin kiến trúc & lộ trình
cargo run -p hub-cli -- info

# Chạy smoke test CDP thực tế (HeadlessNew, tự dọn sạch Chrome)
cargo run -p hub-cli -- cdp-smoke
cargo run -p hub-cli -- cdp-smoke --json

# 1. Đăng nhập tài khoản Gemini thật (tự mở Chrome thật tại gemini.google.com/app)
cargo run -p hub-cli -- profiles login gemini main

# 2. Kiểm tra nhanh model discovery, hạn mức và gửi 1 prompt thử
cargo run -p hub-cli -- gemini-check --refresh-models --check-limits
cargo run -p hub-cli -- gemini-check --prompt "Xin chào, trả lời ngắn gọn 1 câu."

# 3. Khởi chạy HTTP/SSE Gateway (mặc định http://127.0.0.1:17841, Swagger tại /docs)
cargo run -p hub-cli -- serve

# 4. (Ở terminal khác) Test trực tiếp với Codex CLI
codex exec \
  -c 'model_provider="codex-hub"' \
  -c 'model_providers.codex-hub.name="Codex Hub"' \
  -c 'model_providers.codex-hub.base_url="http://127.0.0.1:17841/v1"' \
  -c 'model_providers.codex-hub.wire_api="responses"' \
  -m gemini/auto "Xin chào, bạn kiểm tra giúp mình xem đang ở thư mục nào nhé."

# Quản lý thêm profile / tạm dừng / xóa
cargo run -p hub-cli -- profiles add gemini work --name "Tài khoản công việc"
cargo run -p hub-cli -- profiles list
cargo run -p hub-cli -- profiles pause gemini work
cargo run -p hub-cli -- profiles resume gemini work
cargo run -p hub-cli -- profiles remove gemini work

# Chạy Desktop Control Center (Tauri v2)
cd apps/hub-desktop && npm install && npm run build
# Mở app đã build release:
./src-tauri/target/release/hub-desktop

# Tải Chrome for Testing dự phòng nếu máy chưa cài Chrome/Edge
cargo run -p hub-cli -- browser install
```

## Bản quyền
Phát hành theo giấy phép [MIT](./LICENSE) — Copyright (c) 2026 HUYTV.
