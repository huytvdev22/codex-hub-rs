# codex-hub-rs

Phiên bản **Rust thế hệ mới** của **Codex Hub** — cổng chuyển tiếp OpenAI Responses API cục bộ điều khiển các Web AI (mở đầu với **Gemini Web**) thông qua **Rust CDP** và **Managed Chrome/Edge Multi-Profile**, hướng tới **1 binary native duy nhất (~15 MB)** kết hợp **Tauri v2 Control Center**.

> **Lưu ý:** Dự án này hoàn toàn tách biệt với bản Electron/Bun cũ (`../codex-chatgpt-web`) và sử dụng thư mục dữ liệu riêng **`~/.codex-hub`** (hoặc `CODEX_HUB_HOME`).

## Ưu điểm kiến trúc mới
- **Đa nền tảng đầy đủ:** macOS (`x64`/`ARM64`), Windows (`x64`/`ARM64`), Linux (`x64`/`ARM64`).
- **Không phụ thuộc `playwright-core` hay Bun runtime:** Nói chuyện thẳng với Chrome/Edge/Brave/Chromium qua Rust CDP WebSocket.
- **Đăng nhập bền vững:** Dùng trình duyệt thật với `--user-data-dir` riêng từng profile — không cần giải mã cookie Keychain/DPAPI, tránh lỗi `window.chrome` rỗng / `Sec-CH-UA` / DBSC.
- **Mở rộng đa adapter bằng Capability Traits:** Bắt đầu gọn với `adapter-gemini` (MVP 1), sẵn khung mở rộng cho ChatGPT, Claude, AI Studio (kèm TTS song song), Duck.ai, M365 Copilot và Assistant/Telegram in-process.

## Trạng thái hiện tại: **Chặng 2 — Rust CDP & Multi-Profile Browser Host**
- [x] **Chặng 1:** Workspace, CI/CD, tài liệu chuẩn, `hub-core`, `hub-protocol` (Golden Parity Tests), `BrowserLocator`, `codex-hub doctor/info`.
- [x] **Chặng 2:**
  - [x] `hub-cdp`: CDP client thuần Tokio (`CdpConnection`, `CdpPageSession`), `VerifiedCdpClick` an toàn mức `document`, `HumanInteractionDriver` (Bézier/jitter/prompt dài), `GenerationNetworkTracker`, clipboard salvage cô lập OS, đính kèm tệp in-memory & chặn download.
  - [x] `hub-browser-host`: `ManagedChromeHost` (`BrowserSurfaceHost`, `HeadlessNew` ↔ `Headed`), `ProfileStore`, `LimitStore`, `ProfileFailoverCoordinator`, `FreshSurfacePool` + `RamGuard` (`LowResourceConfig`), tự tải *Chrome for Testing* đa nền tảng.
  - [x] `hub-cli`: `codex-hub profiles` (`list`/`add`/`login`/`pause`/`resume`/`remove`), `codex-hub browser install`, và `codex-hub cdp-smoke [--json]`.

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

# Quản lý profile trình duyệt cô lập (chuẩn bị đăng nhập Gemini cho Chặng 3)
cargo run -p hub-cli -- profiles add gemini main --name "Tài khoản chính"
cargo run -p hub-cli -- profiles login gemini main
cargo run -p hub-cli -- profiles list
cargo run -p hub-cli -- profiles pause gemini main
cargo run -p hub-cli -- profiles resume gemini main
cargo run -p hub-cli -- profiles remove gemini main

# Tải Chrome for Testing dự phòng nếu máy chưa cài Chrome/Edge
cargo run -p hub-cli -- browser install
```

## Bản quyền
Phát hành theo giấy phép [MIT](./LICENSE) — Copyright (c) 2026 HUYTV.
