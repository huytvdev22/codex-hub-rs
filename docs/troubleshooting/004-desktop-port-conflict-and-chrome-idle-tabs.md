# `004` — Desktop báo giả Offline/Thiếu Chrome khi trùng cổng & Chrome tích lũy 2 renderer nặng

> **⚡ TL;DR**
> - **Triệu chứng:** `hub-desktop` báo *"Gateway Offline / Chưa tìm thấy Chrome"* khi cổng `17841` đã bị chiếm (vd bản Electron cũ), và cây Chrome `HeadlessNew` giữ 2 renderer Gemini nặng (`~1.63 GB`) khi `activeTurns: 1`.
> - **Nguyên nhân gốc rễ:** `apps/hub-desktop/src-tauri/src/lib.rs` dùng `let _ = serve_api(...)` nên nuốt lỗi bind cổng; `ManagedChromeHost::acquire_surface` chưa dọn các tab idle cũ trên cùng profile trước khi tạo tab mới và `Child` chưa bật `kill_on_drop(true)`.
> - **Cách sửa:** Trả `startupError` qua `GatewayInfo` + emit `gateway-startup-error` (banner đỏ rõ ràng, ẩn cảnh báo giả thiếu Chrome); thêm `close_idle_targets_on_profile` + chặn pool tab nặng khi `lowResource` bật hoặc profile đã có ≥ 1 tab + bật `kill_on_drop(true)` & `try_wait()` trong `Drop`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `apps/hub-desktop/src-tauri/src/lib.rs`
  - `apps/hub-desktop/src/App.tsx`
  - `apps/hub-desktop/src/pages/SetupPage.tsx`
  - `crates/hub-browser-host/src/host.rs`
  - `crates/hub-browser-host/src/pool.rs`
- **Cải thiện liên quan:** Bổ sung cooldown/cache 15 phút (backoff 30 phút khi gặp *unusual traffic*) cho lượt quét hạn mức `/usage` trong `crates/hub-turn-engine/src/engine.rs`.
