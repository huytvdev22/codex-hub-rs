# 111 — Đưa chuột vào bảng (`table`) / code block / diff không cuộn dọc được

> **Trạng thái:** ✅ Đã Confirm  
> **Phạm vi:** `apps/hub-desktop/src/styles/` (`chat.css`, `components.css`, `workspace.css`)

## ⚡ TL;DR
- **Triệu chứng:** Trên macOS `WKWebView`, khi đưa con trỏ chuột vào vùng bảng (`.md-table-scroll`, `.md-table-wrap`, `.table-wrap`) hoặc code/diff/tabbar thì không thể cuộn dọc khung chat hay trang chứa bảng.
- **Nguyên nhân gốc rễ:** Khi vá lỗi #088, `overscroll-behavior: contain` (shorthand khóa cả trục X lẫn **trục Y**) bị áp lên 6 container chỉ cuộn ngang (`overflow-x: auto`). Theo CSS Overflow spec, `overflow-x: auto` tự tính `overflow-y` thành `auto`, khiến `WKWebView` coi các phần tử này là vùng cuộn dọc độc lập và `overscroll-behavior-y: contain` chặn đứng scroll chaining lên khung cuộn cha.
- **Cách sửa:** Tách rõ `overflow-y: hidden; overscroll-behavior-x: contain; overscroll-behavior-y: auto;` trên cả 6 container cuộn ngang (`.md-code-pre`, `.md-table-wrap`, `.md-table-scroll`, `.table-wrap`, `.ws-tabbar-scroll`, `.ws-diff-body`) — vẫn giữ chặn rubber-band ngang của #088 nhưng mở lại scroll chaining theo chiều dọc.

## Thay đổi chính
- [chat.css](../../apps/hub-desktop/src/styles/chat.css): cập nhật `.md-code-pre`, `.md-table-wrap`, `.md-table-scroll` (giữ nguyên `.md-table-modal-body` vì modal cuộn 2 chiều trong `max-height: 85vh`).
- [components.css](../../apps/hub-desktop/src/styles/components.css): cập nhật `.table-wrap` (dùng trên Monitoring, Assistant, Models...).
- [workspace.css](../../apps/hub-desktop/src/styles/workspace.css): cập nhật `.ws-tabbar-scroll` và `.ws-diff-body`.

## Cách xác minh
- Build FE (`npm run build` trong `apps/hub-desktop`) và build release Tauri (`cargo build --manifest-path apps/hub-desktop/src-tauri/Cargo.toml --release`).
- Test thực tế bằng `cua-driver` ở cả Light Mode & Dark Mode: đặt con trỏ trực tiếp lên giữa Markdown table trong Chat và bảng trên Monitoring rồi cuộn dọc (lên/xuống) và cuộn ngang (không trượt khung đen của #088).
