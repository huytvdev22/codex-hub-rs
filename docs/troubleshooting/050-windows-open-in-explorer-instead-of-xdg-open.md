# 050 — Mở file bằng `Finder` trong Right Tab bị lỗi trên Windows (gọi nhầm `xdg-open`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `hub-api` (`workspace_routes.rs`), `apps/hub-desktop` (`WorkspaceSidePane.tsx`)

## ⚡ TL;DR
- **Triệu chứng:** Trên Windows, bấm nút **Finder** trong Side Pane (Right Tab) để mở/định vị tệp hoặc tệp nhị phân bị lỗi không mở được.
- **Nguyên nhân gốc rễ:** Nhánh `"finder"` trong `workspace_routes.rs` chỉ tách `#[cfg(target_os = "macos")]` (dùng `open -R`) và `#[cfg(not(target_os = "macos"))]` (gọi `xdg-open` của Linux), chưa có nhánh riêng cho Windows `explorer.exe` và chưa xử lý tiền tố verbatim `\\?\` từ `fs::canonicalize()`.
- **Cách sửa:** Bổ sung nhánh `#[cfg(target_os = "windows")]` bóc tiền tố `\\?\` (và `\\?\UNC\`), gọi `explorer.exe` qua `hub_core::silent_command` (`raw_arg("/select,\"<path>\"")` với file, `arg(<path>)` với thư mục), đồng thời đổi nhãn hiển thị trên Windows thành `Explorer`.

## Kiểm tra lại trên Windows
- Mở một tệp văn bản/ảnh/binary có hoặc không có khoảng trắng trong đường dẫn ở Right Tab trên `Admin-PC` → bấm **Explorer** / **Mở trong Explorer** → Windows Explorer mở đúng thư mục và chọn sẵn đúng tệp.
