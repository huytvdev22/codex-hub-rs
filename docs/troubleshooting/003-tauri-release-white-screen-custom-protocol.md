# 003 — Màn hình trắng trên `hub-desktop` bản release (thiếu `custom-protocol`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Mở `./apps/hub-desktop/src-tauri/target/release/hub-desktop` chỉ thấy cửa sổ trắng trơn.
- **Nguyên nhân gốc rễ:** `tauri` v2 không bật sẵn feature `custom-protocol` trong `default`, nên `tauri-macros` biên dịch ở chế độ dev (`dev: cfg!(not(feature = "custom-protocol"))`) và trỏ `WKWebView` vào `http://localhost:5173/` thay vì nhúng thư mục `../dist`.
- **Cách sửa:** Khai báo `[features] default = ["custom-protocol"]` (`custom-protocol = ["tauri/custom-protocol"]`) trong `apps/hub-desktop/src-tauri/Cargo.toml`, thêm script `tauri:dev` dùng `--no-default-features` trong `package.json`, và rebuild release.

## Chi tiết xác minh
- Trước khi sửa: `strings apps/hub-desktop/src-tauri/target/release/hub-desktop | grep index-` không có asset bundle nào, binary trỏ vào `http://localhost:5173/`.
- Sau khi sửa và rebuild: `strings` xác nhận đã nhúng trực tiếp `/index.html`, `/assets/index-BUGibbxN.js`, `/assets/index-B9-SOiwS.css` (chuỗi `http://localhost:5173/` còn lại chỉ là metadata trường `devUrl` trong `Config`).
- Bổ sung retry nhẹ (3 lần, cách `150ms`) trong `apps/hub-desktop/src/lib/api.ts` để tránh lỗi kết nối lúc gateway in-process vừa boot song song cửa sổ Tauri.
- Cập nhật fallback version hiển thị trên titlebar từ `"0.1.0"` sang `"1.0.0"` trong `apps/hub-desktop/src/App.tsx`.
