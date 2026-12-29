# `120` — Chặn mở nhiều cửa sổ trùng cổng (`single-instance`) & khôi phục cửa sổ khi bấm icon macOS (`RunEvent::Reopen`)

> **⚡ TL;DR**
> - **Triệu chứng:** Click đúp mở `hub-desktop` khi app đang chạy nền tạo thêm tiến trình thứ 2 báo trùng cổng `17841`; trên macOS bấm icon Dock/Applications sau khi đóng cửa sổ chính `(X)` không mở lại cửa sổ.
> - **Nguyên nhân gốc rễ:** Chưa tích hợp `tauri-plugin-single-instance` (và toàn bộ khởi tạo runtime chạy trước `tauri::Builder::default()`); vòng lặp sự kiện `built.run(...)` chưa xử lý `tauri::RunEvent::Reopen` trên macOS và chưa gắn click trái Tray icon trên Windows/Linux.
> - **Cách sửa:** Đăng ký `tauri-plugin-single-instance` đầu tiên ở `tauri::Builder::default()` kèm `run_on_main_thread` gọi `open_or_recreate_main_window` (+ `unminimize()`), dời khởi tạo runtime nặng vào `.setup(...)`, bắt `RunEvent::Reopen` trên macOS và click trái Tray icon trên Windows/Linux.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `apps/hub-desktop/src-tauri/Cargo.toml`
  - `apps/hub-desktop/src-tauri/Cargo.lock`
  - `apps/hub-desktop/src-tauri/src/lib.rs`
- **Chi tiết bổ sung:**
  - Không lọc theo `!has_visible_windows` trong `RunEvent::Reopen` để khi cửa sổ worker WebView (`Show Browser`) còn mở nhưng cửa sổ `main` đã đóng, bấm Dock icon vẫn tái tạo lại cửa sổ `main`.
  - Trên macOS giữ nguyên hành vi menu bar mặc định của Tray icon (không đặt `show_menu_on_left_click(false)`).
