# 135 — Mở file ở Right Tab bằng VS Code báo `"Không tìm thấy ứng dụng 'vscode'"` trên Windows (Trello `#52`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-api`

## ⚡ TL;DR
- **Triệu chứng:** Trên Windows, bấm `Open → VS Code` ở Right Tab báo `Không tìm thấy ứng dụng 'vscode' trên máy.` dù đã cài VS Code và có `code` trong `PATH`.
- **Nguyên nhân gốc rễ:** `admin_project_open_ide` gọi trực tiếp `hub_core::silent_command("code")` mà không tách `.cmd`/`.bat` qua `cmd /C`, không dò `Code.exe` ở đường dẫn cài đặt chuẩn, không bỏ tiền tố verbatim `\\?\` từ `canonicalize()`, và thiếu fallback `vscode://file/...`.
- **Cách sửa:** Tách hàm `open_in_editor`, `strip_windows_verbatim_prefix`, `build_editor_uri`, `find_editor_executable_in_paths`: trên Windows ưu tiên `Code.exe`/`Cursor.exe` cài đặt chuẩn → quét `PATH`+`bin` (gọi `.cmd`/`.bat` qua `cmd /C`) → fallback `vscode://`/`cursor://` URI; trên macOS bổ sung dò CLI trong bundle `.app` trước khi fallback `open -a`; thêm 3 unit test đa nền tảng.

## Chi tiết thay đổi
1. **`crates/hub-api/src/workspace_routes.rs`**
   - Tái sử dụng `strip_windows_verbatim_prefix` cho cả `vscode`, `cursor` và `finder`.
   - Bổ sung `build_editor_uri` (percent-encode khoảng trắng/UTF-8, giữ nguyên ổ đĩa `C:` và `:line`) và `find_editor_executable_in_paths` (ưu tiên `.exe` trước `.cmd`/`.bat`).
   - Thêm 3 unit test: `strip_windows_verbatim_prefix_handles_drive_and_unc`, `build_editor_uri_encodes_spaces_unicode_and_line`, `find_editor_executable_prefers_exe_over_cmd_in_search_dirs`.
