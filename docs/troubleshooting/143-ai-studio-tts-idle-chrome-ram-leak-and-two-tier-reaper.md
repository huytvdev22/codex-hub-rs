# `143` — 6 tiến trình Chrome AI Studio TTS treo ngầm (~3.4–3.6 GB RSS / ~4.4 GB footprint + >250% CPU) và bộ thu hồi Idle Reaper 2 tầng TTL

> **⚡ TL;DR**
> - **Triệu chứng:** Dashboard báo RAM ~5,080 MB (`Chrome 3440 MB`, `WebView 1526 MB`, `Rust 114 MB`) và CPU `202%–348%` dù chỉ chạy 2 luồng Gemini WebView; kiểm tra thực tế có 6 tiến trình Chrome `ai-studio` nhàn rỗi gần 1 giờ vẫn sống ngầm kèm 21 renderer và tab `chrome://settings/help` thừa.
> - **Nguyên nhân gốc rễ:** AI Studio TTS nhả tab với `conversation_key = "ai-studio-speech"` và `retain = true` nhưng `ManagedChromeHost` không có bộ thu hồi idle (reaper 30s chỉ gọi `reap_idle_surfaces()` cho Native WebView và `hub-cli serve` chưa có reaper); `close_untracked_blank_targets` bỏ sót tab session-restore ở `HeadlessNew`; `RamGuard` bất biến chưa hỗ trợ hot-reload `LowResourceConfig` xuyên suốt.
> - **Cách sửa:** Cài đặt `ManagedChromeHost::reap_idle_processes` với 2 tầng TTL (`3p`/`1p` cho TTS & tiến trình rỗng, `8p`/`4p` cho Chat, bảo vệ `Headed` và `in_use` bằng `try_lock` + re-verify 2 pha), đóng mọi tab chưa theo dõi ở `HeadlessNew`, đưa `update_low_resource` lên `BrowserSurfaceHost` với `RamGuard` `Arc<RwLock<...>>` và nối đồng bộ `hub-desktop`, `hub-cli`, `hub_self`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `crates/hub-core/src/traits.rs`
  - `crates/hub-turn-engine/src/engine.rs`
  - `crates/hub-browser-host/src/ram_guard.rs`
  - `crates/hub-browser-host/src/host.rs`
  - `apps/hub-desktop/src-tauri/src/webview_host.rs`
  - `apps/hub-desktop/src-tauri/src/lib.rs`
  - `crates/hub-cli/src/main.rs`
  - `crates/hub-assistant/src/self_tools.rs`
  - `assets/builtin-skills/codex-hub-guide/SKILL.md`
  - `ARCHITECTURE.md`
- **Ghi chú đo thực tế:** `WebView ~1.3–1.5 GB` trên macOS trong sự cố này được xác nhận qua `lsof` là RAM thật 100% của `hub-desktop` + 2 tab Gemini `WKWebView` (`/Users/huytv/Library/WebKit/hub-desktop/...`). Tiến trình chiếm chủ đạo gây vọt lên 5 GB là 6 Chrome `ai-studio` TTS (`~3.6 GB` RSS / `~4.4 GB` `phys_footprint`).
