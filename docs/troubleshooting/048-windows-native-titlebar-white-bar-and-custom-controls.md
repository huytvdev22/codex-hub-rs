# 048 — Titlebar Windows màu trắng lạc quẻ & lặp 2 thanh tiêu đề (`Codex Hub`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `apps/hub-desktop` (`src-tauri` + React UI)

## ⚡ TL;DR
- **Triệu chứng:** Trên Windows (máy homelab `Admin-PC`), ứng dụng ở chế độ Dark nhưng có 2 thanh tiêu đề chồng nhau: thanh native Windows màu trắng sáng chói bên trên thanh `.window-topbar` (38px) màu tối.
- **Nguyên nhân gốc rễ:** `titleBarStyle: "Overlay"` trong `tauri.conf.json` chỉ có tác dụng trên macOS nên Windows vẫn vẽ viền native mặc định; đồng thời `tauri.conf.json` và `applyThemeMode()` chưa đồng bộ `theme` của cửa sổ native với Dark/Light mode của app.
- **Cách sửa:** Đặt `"theme": "Dark"` mặc định, đồng bộ `getCurrentWindow().setTheme(resolved)` trong `theme.ts`, tắt viền native (`set_decorations(false)` + `set_shadow(true)`) trên non-macOS trong `lib.rs`, cấp quyền `core:window:allow-{minimize,toggle-maximize,is-maximized,close,set-theme}` và thêm component `WindowControls` (`_`, `□/❐`, `×`) vào `.window-topbar`.

## Chi tiết thay đổi
1. `apps/hub-desktop/src-tauri/tauri.conf.json`: Thêm `"theme": "Dark"` cho cửa sổ `main`.
2. `apps/hub-desktop/src-tauri/capabilities/default.json`: Thêm các quyền `core:window:allow-minimize`, `allow-toggle-maximize`, `allow-is-maximized`, `allow-close`, `allow-set-theme`.
3. `apps/hub-desktop/src-tauri/src/lib.rs`: Thêm hàm `configure_main_window_chrome()` để đặt `set_decorations(false)` và `set_shadow(true)` trên non-macOS (cả lúc `setup()` và `open_or_recreate_main_window()`), giữ nguyên macOS Overlay Titlebar.
4. `apps/hub-desktop/src/lib/theme.ts`: Gọi `getCurrentWindow().setTheme(resolved)` không chặn (guarded `__TAURI_INTERNALS__`) mỗi khi `applyThemeMode()` chạy.
5. `apps/hub-desktop/src/components/WindowControls.tsx`, `src/App.tsx`, `src/styles/shell.css`: Thêm cụm nút điều khiển cửa sổ kiểu Windows 11 sát góc phải `.window-topbar` khi không phải macOS, tự cập nhật icon Maximize/Restore qua `onResized`.

## Kiểm tra lại trên Windows
- Build bản mới cho Windows và mở trên `Admin-PC`: chỉ còn **1 thanh tiêu đề duy nhất** màu tối, không còn thanh trắng phía trên.
- Kiểm tra kéo thả cửa sổ, double-click phóng to/thu nhỏ, 3 nút `_`, `□/❐`, `×` (hover nút `×` chuyển đỏ `#e81123`), và đổi Dark ↔ Light vẫn đồng bộ.
