# `018` — Tự dọn Chrome mồ côi giữ `SingletonLock` & sửa toast bị che trong titlebar

## ⚡ TL;DR
- **Triệu chứng:** Bấm `Show Browser` ở **Sức khỏe Profiles** (hoặc Setup) báo lỗi `Trình duyệt thoát sớm khi khởi chạy (status: 0)`, và nội dung toast thông báo lỗi bị che/cắt trong `.titlebar` không đọc được.
- **Nguyên nhân gốc rễ:** Khi tắt `hub-desktop` bằng `Ctrl+C`, tiến trình Chrome con trở thành mồ côi (`PPID = 1`) và tiếp tục giữ `SingletonLock` của `user-data/`; lần mở lại Chrome sau đó tự thoát ngay `status: 0`. Đồng thời `.toast` đang được nhét bên trong `<header className="titlebar">` cố định chiều cao.
- **Cách sửa:** Bổ sung `cleanup_orphan_chrome_for_user_data` (parse PID từ symlink `SingletonLock`, xác minh đúng `--user-data-dir`, fallback `ps -ax`, đóng êm `SIGTERM`/`SIGKILL` và xóa lock chết), bắt `tokio::signal::ctrl_c()` trong `hub-desktop` để gọi `shutdown()`, và tách `.toast-floating` xuống góc dưới phải kèm nút đóng & style lỗi rõ ràng.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-browser-host`, `apps/hub-desktop/src-tauri`, `apps/hub-desktop`
