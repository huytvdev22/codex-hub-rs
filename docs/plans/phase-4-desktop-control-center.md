# Kế Hoạch Chặng 4 — Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19)

## Mục tiêu
Xây dựng ứng dụng Desktop native nhẹ, chạy **in-process** cùng `ManagedChromeHost`, `WebTurnEngine` và `hub-api`, tái sử dụng chính xác bộ Design Tokens từ `DESIGN.md`, hỗ trợ quản trị đa profile, models, monitoring (`Usage` · `Performance` · `Diagnostics`), settings (`Low-resource mode`) và System Tray.

## Checklist
- [x] Mở rộng `crates/hub-api` (giữ 100% OpenAPI `3.0.3` parity):
  - [x] `GET/POST /admin/profiles`, `pause`, `resume`, `DELETE`, `login`, `PUT window-mode`.
  - [x] `GET /admin/performance`, `GET /admin/diagnostics` (`?status=`).
  - [x] `GET/PUT /admin/settings`.
  - [x] `GET /admin/browsers`, `POST /admin/browsers/install`.
- [x] Dựng frontend `apps/hub-desktop/` (React 19 + TypeScript + Vite):
  - [x] `src/styles/tokens.css` & `app.css` đúng chuẩn token `DESIGN.md` (dark-first, `#181818`/`#212121`/`#282828`/`#339cff`, `--sidebar-width: 252px`, `--height-titlebar: 46px`, `140ms`/`300ms`).
  - [x] `SetupPage.tsx`: Master–Detail providers, lưới profile (`Ready` / `Signed out` / `Cooldown` / `Paused`), Sign in, Show/Hide Browser, Fetch Models, Pause/Resume, Delete xác nhận 2 bước, banner tải Chrome for Testing.
  - [x] `ModelsPage.tsx`: bảng model (`gemini/auto` ưu tiên `0`), bật/tắt, reasoning override, refresh/reset.
  - [x] `MonitoringPage.tsx`: 3 tab `Usage`, `Performance` (thẻ avg + bảng breakdown), `Diagnostics` (lọc trạng thái + preview `rp_...`).
  - [x] `SettingsPage.tsx`: Low-resource mode (3 tab / 2 idle / min free RAM), Mute audio, Server Port, Default Model, Drain/Resume.
- [x] Dựng shell Tauri v2 `apps/hub-desktop/src-tauri/`:
  - [x] Chạy in-process `ManagedChromeHost` + `GeminiAdapter` + `WebTurnEngine` + `hub-api`.
  - [x] System Tray menu (`Mở Codex Hub`, `Thoát an toàn` gọi `shutdown()` dọn sạch Chrome).
  - [x] Icon squircle PNG sinh bằng Node.js (`32x32`, `128x128`, `128x128@2x`, `icon.png`).
  - [x] Tách `[workspace]` riêng để không làm chậm CI root workspace khi chưa build `dist/`.

## Benchmark đối chiếu với bản Electron + Bun cũ (Mac M1, `unstripped` release)
| Thành phần | Electron + Bun cũ | `codex-hub-rs` (Rust + Tauri v2) | Chênh lệch |
| :--- | :---: | :---: | :---: |
| CLI + Gateway + CDP + Chrome Host (`codex-hub`) | ~100 MB (Bun runtime) | **`17 MB`** | **-83%** |
| Desktop Control Center (`hub-desktop`) | ~200 MB (Electron) + ~100 MB (Bun) | **`24 MB`** *(chưa bật strip/LTO)* | **nhẹ hơn >12×** |
| Frontend bundle (`dist/`) | — | `256 kB` (`77.8 kB` gzip) | Build `896ms` |

## Kết quả kiểm định
- `apps/hub-desktop`: `npm run build` — **PASS (`896ms`)**.
- `apps/hub-desktop/src-tauri`: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo build --release` — **PASS (`0` warnings)**.
- Root workspace: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace` — **PASS (50/50 tests)**.
- Real Gemini Pro benchmark Kịch bản B (tối ưu Phần A): từ **3 turns / 46s / 7,519 tokens** -> **2 turns / 25s / 2,700 tokens** (`-46%` thời gian, `-64%` tokens; Turn 2 `acquireMs: 5ms`, `cdpConnectMs: 0ms`).

## Bước kế tiếp
- **Chặng 5 — Multi-Adapter Expansion:** Gemini Image (`ImageGenerationProvider`) + 5 adapters (`chatgpt`, `claude`, `ai-studio` + TTS song song, `duck-ai`, `m365-copilot`).
- **Chặng 6 — Full Parity v1.0:** `hub-assistant` & `hub-telegram` in-process, Export/Import `.codexprofiles`, đóng gói release đa nền tảng (`.dmg`, NSIS `.exe`/`.msi`, `.AppImage`/`.deb`).
