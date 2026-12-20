# Tra Cứu Nhanh Lỗi Đã Xử Lý (`codex-hub-rs`)

> Trước khi điều tra hoặc sửa lỗi, tra cứu nhanh bảng này.  
> Khi sửa xong mỗi lỗi, tạo file `docs/troubleshooting/XXX-<ten-loi>.md` có mục **`⚡ TL;DR`** (3 dòng: Triệu chứng, Nguyên nhân gốc rễ, Cách sửa) và đặt trạng thái `⏳ Chờ User Test & Confirm`.

| ID | Vấn đề / Lỗi | Crate / Adapter | Trạng thái | File chi tiết |
| :--- | :--- | :--- | :--- | :--- |
| `001` | Chrome 159 `HeadlessNew`: `Input.dispatchMouseEvent` khựng 5s khi mở WS CDP thứ 2 lên cùng tab | `hub-cdp` / `adapter-gemini` | ⏳ Chờ User Test & Confirm | [001-cdp-reconnect-input-stall.md](./001-cdp-reconnect-input-stall.md) |
| `002` | Model Discovery trên Gemini Pro chỉ trả về `gemini/auto` (bỏ sót `Helium`, `Neon`) | `adapter-gemini` / `hub-turn-engine` | ⏳ Chờ User Test & Confirm | [002-gemini-pro-model-discovery.md](./002-gemini-pro-model-discovery.md) |
| `003` | Màn hình trắng trên `hub-desktop` bản release (trỏ nhầm `http://localhost:5173/`) | `apps/hub-desktop/src-tauri` | ✅ Đã Confirm | [003-tauri-release-white-screen-custom-protocol.md](./003-tauri-release-white-screen-custom-protocol.md) |
| `004` | Desktop báo giả Offline/Thiếu Chrome khi trùng cổng & Chrome tích lũy 2 renderer nặng | `apps/hub-desktop` / `hub-browser-host` | ⏳ Chờ User Test & Confirm | [004-desktop-port-conflict-and-chrome-idle-tabs.md](./004-desktop-port-conflict-and-chrome-idle-tabs.md) |
| `005` | Limits báo giả `ok` khi dính *unusual traffic*, toast dính tab, Diagnostics `category: null` & CPU % | `hub-browser-host` / `hub-turn-engine` / `apps/hub-desktop` | ⏳ Chờ User Test & Confirm | [005-limits-unusual-traffic-status-and-diagnostics-ui.md](./005-limits-unusual-traffic-status-and-diagnostics-ui.md) |
| `006` | Chrome rơi về 0 tab (`json/list == []`), `<defunct>` và `gemini/auto` `504` không phát hiện `google.com/sorry` | `hub-browser-host` / `hub-cdp` / `adapter-gemini` | ⏳ Chờ User Test & Confirm | [006-chrome-zero-tab-window-and-gemini-504.md](./006-chrome-zero-tab-window-and-gemini-504.md) |
| `007` | `gemini/helium` lỗi Mode Picker chưa hydrate, SSE disconnect không tự hủy turn & 3 tab song song gây `google.com/sorry` | `adapter-gemini` / `hub-api` / `hub-turn-engine` | ⏳ Chờ User Test & Confirm | [007-gemini-mode-picker-hydrate-sse-cancel-and-profile-queue.md](./007-gemini-mode-picker-hydrate-sse-cancel-and-profile-queue.md) |
| `008` | Lỗi trích xuất mảnh SVG Gemini, lọt phản hồi thiếu 4-backtick fence, miss `thread_title` & `google.com/sorry` retry 5/5 | `adapter-gemini` / `hub-protocol` / `hub-core` / `hub-turn-engine` | ⏳ Chờ User Test & Confirm | [008-gemini-copy-selector-strict-fence-and-local-thread-title.md](./008-gemini-copy-selector-strict-fence-and-local-thread-title.md) |
| `009` | Dashboard báo giả `blocked` lệch Setup, `Show Browser` mở `about:blank` & `Renderers` hiện `0 / 0 / 0` trên macOS | `hub-browser-host` / `hub-turn-engine` / `hub-api` / `apps/hub-desktop` | ⏳ Chờ User Test & Confirm | [009-dashboard-stale-blocked-about-blank-show-browser-and-renderers-count.md](./009-dashboard-stale-blocked-about-blank-show-browser-and-renderers-count.md) |
