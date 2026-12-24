# 088 — Trượt cả cửa sổ lộ khung đen khi cuộn 2 ngón trên macOS (`WKWebView` elastic overscroll)

> ⚡ TL;DR
> - **Triệu chứng**: Vuốt 2 ngón tay (lên/xuống/trái/phải) trên trackpad macOS khiến cả cửa sổ ứng dụng (gồm titlebar, sidebar, nội dung) bị kéo trượt trong một khung viền màu đen.
> - **Nguyên nhân gốc rễ**: `html, body, #root` thiếu `overflow: hidden` / `overscroll-behavior: none`, các container cuộn nội bộ thiếu `overscroll-behavior: contain` nên xảy ra scroll chaining kích hoạt rubber-banding của `WKWebView`; đồng thời `tauri.conf.json` đặt cứng `backgroundColor: "#141614"` và `theme.ts` chưa đồng bộ màu nền cửa sổ/webview theo Light/Dark + Surface preset.
> - **Cách sửa**: Khóa khung gốc (`overflow: hidden; overscroll-behavior: none;` trên `html, body, #root`, `body { position: fixed; inset: 0; }`, `overscroll-behavior: none` trên `.app-shell`), thêm `overscroll-behavior: contain` cho toàn bộ container cuộn nội bộ, cấp quyền `core:window:allow-set-background-color` + `core:webview:allow-set-webview-background-color` và đồng bộ `setBackgroundColor` theo `--bg-app` trong `theme.ts`.

## Trạng thái
- `✅ Đã Confirm`

## Chi tiết kỹ thuật
1. **Khóa viewport gốc & chặn scroll chaining (CSS)**:
   - `apps/hub-desktop/src/styles/base.css`: thêm `overflow: hidden; overscroll-behavior: none;` vào `html, body, #root` và `body { position: fixed; inset: 0; }` (không dùng `transform` để không ảnh hưởng `createPortal(..., document.body)`).
   - `apps/hub-desktop/src/styles/shell.css`: thêm `overscroll-behavior: none;` cho `.app-shell`, `overscroll-behavior: contain;` cho `.page-scroll` và `.modal-card`.
   - Thêm `overscroll-behavior: contain;` cho toàn bộ container cuộn (`overflow-y: auto` / `overflow-x: auto` / `overflow: auto`) trong `chat.css`, `assistant.css`, `settings.css`, `monitor.css`, `workspace.css`, `components.css` (bao gồm `.chat-thread-list`, `.chat-messages`, `.ws-code-scroll`, `.ws-diff-body`, `.ws-pty-stage .xterm-viewport`, `.settings-sidebar`, `.settings-main`, `.mon-diag-modal-grid`, ...).
2. **Đồng bộ màu nền native của `NSWindow` & `WKWebView`**:
   - `apps/hub-desktop/src-tauri/capabilities/default.json`: bổ sung quyền `core:window:allow-set-background-color` và `core:webview:allow-set-webview-background-color`.
   - `apps/hub-desktop/src/lib/theme.ts`: thêm `resolveSurfaceBgHex(resolved, surface)` (khớp 100% `--bg-app` của `tokens.css` cho `default`/`slate`/`warm` ở cả Light & Dark) và `syncNativeWindowAppearance`, gọi trong cả `applyThemeMode` và `applyAppearance` (gọi `getCurrentWindow().setTheme`, `getCurrentWebviewWindow().setBackgroundColor`, `getCurrentWebview().setBackgroundColor`).

## Kiểm chứng
- Đã kiểm tra cổng kiểm định Rust/TS/Vite và build release (`hub-desktop`).
- Kiểm thử thực tế trên `hub-desktop` bằng `cua-driver`: cuộn mạnh 4 hướng (`up`, `down`, `left`, `right`) ở vùng titlebar, sidebar và khung chat ở cả **Light Mode** và **Dark Mode**, kiểm tra modal/menu portal, đảm bảo cuộn nội bộ vẫn hoạt động mượt và không trượt cửa sổ lộ khung đen.
