# codex-hub-rs (v1.8.29 — Tự động chuyển profile dự phòng, Handoff 2 tầng & chuẩn hóa đính kèm [[RESULT]])

Phiên bản **Rust thế hệ mới** của **Codex Hub** — cổng chuyển tiếp OpenAI Responses API cục bộ điều khiển **6 Web AI adapters**, **Image API**, **AI Studio Parallel TTS**, **Desktop Tauri v2 Control Center**, và **Assistant / Telegram in-process** thông qua **Rust CDP** và **Managed Chrome/Edge Multi-Profile**.

> **Lưu ý:** Dự án này hoàn toàn tách biệt với bản Electron/Bun cũ (`../codex-chatgpt-web`) và sử dụng thư mục dữ liệu riêng **`~/.codex-hub`** (hoặc `CODEX_HUB_HOME`).

## Ưu điểm kiến trúc mới
- **Đa nền tảng đầy đủ:** macOS (`ARM64`/`x64`), Windows (`x64`), Linux (`x64`) — CLI & Desktop Tauri v2 installers (`.dmg`, NSIS `.exe`/`.msi`, `.AppImage`/`.deb`).
- **Không phụ thuộc `playwright-core` hay Bun runtime:** Giao tiếp trực tiếp với Chrome/Edge/Brave/Chromium qua Rust CDP WebSocket thuần Tokio.
- **Đăng nhập bền vững:** Dùng trình duyệt thật với `--user-data-dir` riêng từng profile — hỗ trợ sao lưu/khôi phục gói **`.codexprofiles` mã hóa AES-256-GCM + PBKDF2-HMAC-SHA256**.
- **6 Web AI Adapters độc lập bằng Capability Traits:**
  - `adapter-gemini` — Text + Dual-UI EN/VI + Model Discovery + Usage Limits + **`ImageGenerationProvider`**
  - `adapter-chatgpt` — Text + Discovery + Limits + Cloudflare/Auth guard
  - `adapter-claude` — Text + Discovery + Limits + Cloudflare/Auth guard
  - `adapter-ai-studio` — Text + Fast DOM Insert + **`SpeechSynthesisProvider` song song (`SpeechSlotPool`)**
  - `adapter-duck-ai` — Text + Discovery + Quota guard
  - `adapter-m365` — Text + Discovery + Quota guard EN/VI
- **In-Process Assistant & Telegram Bridge:** Chạy cùng tiến trình gateway (không sinh daemon mồ côi), ẩn tuyệt đối `bot_token`, quyền file `0600`.

## Tiến độ hoàn thành: **10/10 Chặng (v1.0.0 → v1.3, độ phủ 94.6%)**
- [x] **Chặng 1:** Foundation & Protocol Core (`hub-core`, `hub-protocol`, `BrowserLocator`, `codex-hub doctor/info`).
- [x] **Chặng 2:** `hub-cdp` & `hub-browser-host` (`ManagedChromeHost`, `FreshSurfacePool`, `RamGuard`, *Chrome for Testing* downloader, `profiles`/`cdp-smoke`).
- [x] **Chặng 3:** MVP 1 Gemini End-to-End (`adapter-gemini`, `hub-turn-engine`, `hub-api` OpenAPI `3.0.3`, `serve`/`gemini-check`).
- [x] **Chặng 4:** Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19 + Design Tokens `DESIGN.md`).
- [x] **Chặng 5:** Multi-Adapter Expansion (Gemini Image `/v1/images/*`, 5 adapter mới, AI Studio Parallel TTS `/v1beta/models/*`).
- [x] **Chặng 6:** Final v1.0 Full Parity (`.codexprofiles` mã hóa AES-256-GCM, `hub-assistant`, `hub-telegram` in-process, Release CI/CD đa nền tảng).
- [x] **Chặng 7A & 7B (v1.1):** Tối ưu RAM nền, Bearer Auth `/admin/*`, `hub-codex-integration` (`setup`/`route`/`subagents`/`uninstall`), Storage Cleanup, Monitoring đầy đủ, Persistent Failover & State Stores.
- [x] **Chặng 8 (v1.2):** MCP Servers + TOML codec, Personalization & Memory hint, Skills Manager, Assistant/Telegram Control Center, Settings nâng cao, CLI `assistant`/`mcp`.
- [x] **Chặng 9 (v1.3):** Onboarding wizard, i18n EN/VI, Sidebar resize (`240–420px`), OS `autoStart` & CLI `service`, Auto-Updater GitHub Releases, nhắc phiên 48h, hoàn thiện helper 6 adapters & vá 4 lỗi QA thực chiến.

## Tài liệu quan trọng
- [AGENTS.md](./AGENTS.md) — Quy tắc bắt buộc cho AI Agent & cộng tác viên.
- [ARCHITECTURE.md](./ARCHITECTURE.md) — Kiến trúc tổng thể, sơ đồ Mermaid, HTTP API contract.
- [DESIGN.md](./DESIGN.md) — Design Tokens, bố cục Desktop Tauri v2, CLI UX.
- [docs/plans/ROADMAP.md](./docs/plans/ROADMAP.md) — Lộ trình 6 chặng (6/6 hoàn tất).
- [docs/releases/v1.8.29.md](./docs/releases/v1.8.29.md) — Release Notes v1.8.29.
- [docs/releases/v1.8.28.md](./docs/releases/v1.8.28.md) — Release Notes v1.8.28.
- [docs/releases/v1.8.27.md](./docs/releases/v1.8.27.md) — Release Notes v1.8.27.
- [docs/releases/v1.8.26.md](./docs/releases/v1.8.26.md) — Release Notes v1.8.26.
- [docs/releases/v1.8.25.md](./docs/releases/v1.8.25.md) — Release Notes v1.8.25.
- [docs/releases/v1.8.24.md](./docs/releases/v1.8.24.md) — Release Notes v1.8.24.
- [docs/releases/v1.8.23.md](./docs/releases/v1.8.23.md) — Release Notes v1.8.23.
- [docs/releases/v1.8.22.md](./docs/releases/v1.8.22.md) — Release Notes v1.8.22.
- [docs/releases/v1.8.21.md](./docs/releases/v1.8.21.md) — Release Notes v1.8.21.
- [docs/releases/v1.8.20.md](./docs/releases/v1.8.20.md) — Release Notes v1.8.20.
- [docs/releases/v1.8.19.md](./docs/releases/v1.8.19.md) — Release Notes v1.8.19.
- [docs/releases/v1.8.18.md](./docs/releases/v1.8.18.md) — Release Notes v1.8.18.
- [docs/releases/v1.8.17.md](./docs/releases/v1.8.17.md) — Release Notes v1.8.17.
- [docs/releases/v1.8.16.md](./docs/releases/v1.8.16.md) — Release Notes v1.8.16.
- [docs/releases/v1.8.15.md](./docs/releases/v1.8.15.md) — Release Notes v1.8.15.
- [docs/releases/v1.8.14.md](./docs/releases/v1.8.14.md) — Release Notes v1.8.14.
- [docs/releases/v1.8.13.md](./docs/releases/v1.8.13.md) — Release Notes v1.8.13.
- [docs/releases/v1.8.12.md](./docs/releases/v1.8.12.md) — Release Notes v1.8.12.
- [docs/releases/v1.8.11.md](./docs/releases/v1.8.11.md) — Release Notes v1.8.11.
- [docs/releases/v1.8.10.md](./docs/releases/v1.8.10.md) — Release Notes v1.8.10.
- [docs/releases/v1.8.9.md](./docs/releases/v1.8.9.md) — Release Notes v1.8.9.
- [docs/releases/v1.8.8.md](./docs/releases/v1.8.8.md) — Release Notes v1.8.8.
- [docs/releases/v1.8.7.md](./docs/releases/v1.8.7.md) — Release Notes v1.8.7.
- [docs/releases/v1.8.6.md](./docs/releases/v1.8.6.md) — Release Notes v1.8.6.
- [docs/releases/v1.8.5.md](./docs/releases/v1.8.5.md) — Release Notes v1.8.5.
- [docs/releases/v1.8.4.md](./docs/releases/v1.8.4.md) — Release Notes v1.8.4.
- [docs/releases/v1.8.3.md](./docs/releases/v1.8.3.md) — Release Notes v1.8.3.
- [docs/releases/v1.8.2.md](./docs/releases/v1.8.2.md) — Release Notes v1.8.2.
- [docs/releases/v1.8.1.md](./docs/releases/v1.8.1.md) — Release Notes v1.8.1.
- [docs/releases/v1.8.0.md](./docs/releases/v1.8.0.md) — Release Notes v1.8.0.
- [docs/releases/v1.7.9.md](./docs/releases/v1.7.9.md) — Release Notes v1.7.9.
- [docs/releases/v1.7.8.md](./docs/releases/v1.7.8.md) — Release Notes v1.7.8.
- [docs/releases/v1.7.7.md](./docs/releases/v1.7.7.md) — Release Notes v1.7.7.
- [docs/releases/v1.7.6.md](./docs/releases/v1.7.6.md) — Release Notes v1.7.6.
- [docs/releases/v1.7.5.md](./docs/releases/v1.7.5.md) — Release Notes v1.7.5.
- [docs/releases/v1.7.4.md](./docs/releases/v1.7.4.md) — Release Notes v1.7.4.
- [docs/releases/v1.7.3.md](./docs/releases/v1.7.3.md) — Release Notes v1.7.3.
- [docs/releases/v1.7.2.md](./docs/releases/v1.7.2.md) — Release Notes v1.7.2.
- [docs/releases/v1.7.1.md](./docs/releases/v1.7.1.md) — Release Notes v1.7.1.
- [docs/releases/v1.7.0.md](./docs/releases/v1.7.0.md) — Release Notes v1.7.0.
- [docs/releases/v1.6.0.md](./docs/releases/v1.6.0.md) — Release Notes v1.6.0.
- [docs/releases/v1.5.0.md](./docs/releases/v1.5.0.md) — Release Notes v1.5.0.
- [docs/releases/v1.4.7.md](./docs/releases/v1.4.7.md) — Release Notes v1.4.7.
- [docs/releases/v1.4.6.md](./docs/releases/v1.4.6.md) — Release Notes v1.4.6.
- [docs/releases/v1.4.5.md](./docs/releases/v1.4.5.md) — Release Notes v1.4.5.
- [docs/releases/v1.4.4.md](./docs/releases/v1.4.4.md) — Release Notes v1.4.4.
- [docs/releases/v1.4.3.md](./docs/releases/v1.4.3.md) — Release Notes v1.4.3.
- [docs/releases/v1.4.2.md](./docs/releases/v1.4.2.md) — Release Notes v1.4.2.
- [docs/releases/v1.4.1.md](./docs/releases/v1.4.1.md) — Release Notes v1.4.1.
- [docs/releases/v1.4.0.md](./docs/releases/v1.4.0.md) — Release Notes v1.4.0.
- [docs/releases/v1.3.0.md](./docs/releases/v1.3.0.md) — Release Notes v1.3.0.
- [docs/guides/windows-build.md](./docs/guides/windows-build.md) — Hướng dẫn cài đặt, build & phát triển trên Windows (lưu dữ liệu ổ `D:`, không cần quyền Admin).
- [docs/troubleshooting/README.md](./docs/troubleshooting/README.md) — Tra cứu lỗi nhanh.

## Cài đặt Desktop trên macOS (GitHub Releases)
- **Chọn đúng bộ cài theo kiến trúc chip:**
  - Apple Silicon (`M1`/`M2`/`M3`/`M4`): tải `Codex.Hub_<version>_aarch64.dmg`.
  - Mac Intel: tải `Codex.Hub_<version>_x64.dmg`.
- **Lưu ý chữ ký & lần mở đầu tiên:** Bản phát hành mã nguồn mở được ký ad-hoc (`-`, chưa có Apple Developer ID / Notarization), nên lần đầu mở bản tải từ trình duyệt trên macOS (đặc biệt macOS 15 Sequoia), Gatekeeper có thể chặn ứng dụng chưa công chứng.
  1. Kéo `Codex Hub.app` vào `/Applications` và mở thử 1 lần rồi đóng hộp thoại cảnh báo.
  2. Vào **System Settings → Privacy & Security → Security** và bấm **Open Anyway** ở dòng của `Codex Hub`.
  3. Nếu macOS vẫn chặn do thuộc tính quarantine của trình duyệt, chạy lệnh sau trong Terminal:
     ```sh
     xattr -rd com.apple.quarantine "/Applications/Codex Hub.app"
     ```

## Bắt đầu nhanh

```sh
# Kiểm tra format, lint và toàn bộ tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Kiểm tra môi trường máy hiện tại & trình duyệt Chromium khả dụng
codex-hub doctor --json
codex-hub info
codex-hub cdp-smoke --json

# Đăng nhập & kiểm tra Gemini thật
codex-hub profiles login gemini main
codex-hub gemini-check --refresh-models --check-limits

# Sao lưu / khôi phục đa profile mã hóa AES-256-GCM
codex-hub profiles export backup.codexprofiles --password "mat-khau-manh"
codex-hub profiles import backup.codexprofiles --password "mat-khau-manh"

# Khởi chạy HTTP/SSE Gateway (mặc định http://127.0.0.1:17841, Swagger tại /docs)
codex-hub serve

# Build Desktop Control Center (Tauri v2)
cd apps/hub-desktop && npm install && npm run build
CARGO_BUILD_JOBS=4 cargo build --release --manifest-path src-tauri/Cargo.toml
```

## Bản quyền
Phát hành theo giấy phép [MIT](./LICENSE) — Copyright (c) 2026 HUYTV.
