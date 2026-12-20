# codex-hub-rs

Phiên bản **Rust thế hệ mới** của **Codex Hub** — cổng chuyển tiếp OpenAI Responses API cục bộ điều khiển các Web AI (mở đầu với **Gemini Web**) thông qua **Rust CDP** và **Managed Chrome/Edge Multi-Profile**, hướng tới **1 binary native duy nhất (~15 MB)** kết hợp **Tauri v2 Control Center**.

> **Lưu ý:** Dự án này hoàn toàn tách biệt với bản Electron/Bun cũ (`../codex-chatgpt-web`) và sử dụng thư mục dữ liệu riêng **`~/.codex-hub`** (hoặc `CODEX_HUB_HOME`).

## Ưu điểm kiến trúc mới
- **Đa nền tảng đầy đủ:** macOS (`x64`/`ARM64`), Windows (`x64`/`ARM64`), Linux (`x64`/`ARM64`).
- **Không phụ thuộc `playwright-core` hay Bun runtime:** Nói chuyện thẳng với Chrome/Edge/Brave/Chromium qua Rust CDP WebSocket.
- **Đăng nhập bền vững:** Dùng trình duyệt thật với `--user-data-dir` riêng từng profile — không cần giải mã cookie Keychain/DPAPI, tránh lỗi `window.chrome` rỗng / `Sec-CH-UA` / DBSC.
- **Mở rộng đa adapter bằng Capability Traits:** Bắt đầu gọn với `adapter-gemini` (MVP 1), sẵn khung mở rộng cho ChatGPT, Claude, AI Studio (kèm TTS song song), Duck.ai, M365 Copilot và Assistant/Telegram in-process.

## Trạng thái hiện tại: **Chặng 1 — Dựng móng & Lõi giao thức**
- [x] Khởi tạo Cargo Workspace, Git, GitHub Actions CI/CD đa nền tảng.
- [x] Tài liệu chuẩn: [AGENTS.md](./AGENTS.md), [ARCHITECTURE.md](./ARCHITECTURE.md), [DESIGN.md](./DESIGN.md), [ROADMAP](./docs/plans/ROADMAP.md).
- [x] `hub-core`: Config, `HubError` taxonomy, Canonical models, Capability Traits.
- [x] `hub-protocol`: Codex Normalizer (bảo toàn trailing tool results & `call_summary`), Prompt Compiler (*"mình – bạn"*), Strict `<webResponse>` Parser, `tiktoken-rs`, `htmd` & Golden Parity Tests.
- [x] `hub-browser-host`: `BrowserLocator` đa nền tảng (macOS/Windows/Linux).
- [x] `hub-cli`: `codex-hub doctor [--json]` và `codex-hub info`.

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
```

## Bản quyền
Phát hành theo giấy phép [MIT](./LICENSE) — Copyright (c) 2026 HUYTV.
