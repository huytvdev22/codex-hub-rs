# Lộ Trình Phát Triển `codex-hub-rs` (6 Chặng)

Mục tiêu: Xây dựng mới từ đầu một **Single-Binary Native Rust** nhẹ, nhanh, dễ mở rộng nhiều adapter — ra sớm **MVP 1 với Gemini Adapter**, tiến tới **Full Parity v1.0**.

| Chặng | Tên | Phạm vi chính | Trạng thái |
| :---: | :--- | :--- | :--- |
| **1** | **Foundation & Protocol Core** | Toolchain, Git, CI/CD, tài liệu gốc (`AGENTS.md`, `ARCHITECTURE.md`, `DESIGN.md`), `hub-core`, `hub-protocol` + golden parity fixtures, `BrowserLocator`, `codex-hub doctor` | ✅ Hoàn tất |
| **2** | **Rust CDP & Browser Host** | `hub-cdp` (`VerifiedCdpClick`, `HumanInteractionDriver`, `GenerationNetworkTracker`, clipboard salvage, upload/download) + `ManagedChromeHost` (multi-profile `--user-data-dir`, chuyển đổi `HeadlessNew` ↔ `Headed`, `FreshSurfacePool` + RAM guard, auto-download *Chrome for Testing*) | ✅ Hoàn tất |
| **3** | **MVP 1 — Gemini End-to-End** | `hub-turn-engine` (retained tab, SSE heartbeat 300s–360s, adaptive re-anchor, branch `history.txt`, turn trace) + `adapter-gemini` (Dual-UI Quill + Base UI/Lexical, EN/VI, 0-click Capability Picker, Thinking hover, Model Discovery, Limit parser) + `hub-api` (Axum + Utoipa OpenAPI 3.0.3) + test E2E thật bằng `codex exec` | ✅ Hoàn tất (sẵn sàng test thật với Gemini & `codex exec`) |
| **4** | **Desktop Control Center (Tauri v2)** | `apps/hub-desktop` (React 19 + Design Tokens từ `DESIGN.md`: Setup multi-profile, Models, Monitoring Usage/Performance/Diagnostics, Settings, System Tray, Auto-Updater) + benchmark đối chiếu bản Electron+Bun cũ | ⏳ Chưa bắt đầu |
| **5** | **Multi-Adapter Expansion** | Gemini Image (`ImageGenerationProvider`) + 5 adapters độc lập: `adapter-chatgpt`, `adapter-claude`, `adapter-ai-studio` (+ parallel `SpeechSynthesisProvider`), `adapter-duck-ai`, `adapter-m365` | ⏳ Chưa bắt đầu |
| **6** | **Final v1.0 Full Parity** | `hub-assistant` & `hub-telegram` chạy in-process, Export/Import `.codexprofiles` mã hóa, bộ cài Release đa nền tảng (`.dmg`, NSIS `.exe`/`.msi`, `.AppImage`/`.deb`) | ⏳ Chưa bắt đầu |

## Ghi chú về khả năng song song hóa (`/swarm`)
- **Chặng 1 → Chặng 3:** Khuyến nghị phát triển **đơn tuyến** để khóa chặt `Trait`, `lifetime` và `Send + Sync` xuyên các tầng mà không lãng phí RAM/SSD trên máy Mac M1 16GB.
- **Chặng 5:** Sau khi `Trait` và `hub-turn-engine` đã ổn định qua Gemini ở Chặng 3–4, có thể tách song song từng crate `adapter-*` độc lập nếu cần đẩy nhanh tốc độ.
