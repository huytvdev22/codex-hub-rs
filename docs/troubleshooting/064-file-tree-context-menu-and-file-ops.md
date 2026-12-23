# 064 — Menu chuột phải thao tác tệp/thư mục trong cây Files

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card #16 (`HjE4JIHI`)
> **Phạm vi:** `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Cây thư mục ở Right Pane chỉ hỗ trợ click trái để mở rộng hoặc xem tệp, chưa có menu chuột phải (mở trong thư mục/IDE, sao chép đường dẫn, tạo mới, đổi tên, xóa).
- **Nguyên nhân gốc rễ:** Chưa có API xóa/đổi tên/tạo tệp an toàn trong `workspace_routes.rs` và `WorkspaceSidePane.tsx` chưa gắn `onContextMenu` cùng inline input (tránh `window.prompt()` không hoạt động trên Tauri WKWebView).
- **Cách sửa:** Bổ sung 3 route OpenAPI 3.0.3 (`file-delete`, `file-rename`, `file-create`) có chặn path traversal / xóa root / xóa `.git` / ghi đè trùng tên, thêm component `FileContextMenu.tsx` dùng chung style với `ThreadContextMenu.tsx` (xác nhận xóa 2 bước) và thanh nhập inline ngay trên cây thư mục.

## Thay đổi chính
1. **`crates/hub-api/src/workspace_routes.rs`, `lib.rs`, `routes.rs`:**
   - Thêm `POST /admin/projects/{id}/file-delete`, `/file-rename`, `/file-create` kèm unit test `file_create_rename_delete_enforce_safety_guards`.
   - Kiểm tra tên đơn (`validate_single_entry_name`), chặn `.git`, `..`, `/`, `\`, symlink trỏ ra ngoài root và cấm xóa thư mục gốc project.
2. **`apps/hub-desktop/src/components/FileContextMenu.tsx`:**
   - Hành động: Mở / Mở rộng, Tạo tệp mới, Tạo thư mục mới, Mở trong Finder/Explorer/File Manager, Mở bằng VS Code / Cursor, Sao chép đường dẫn tương đối / tuyệt đối, Hỏi AI về mục này, Đổi tên, Xóa (bấm 2 lần xác nhận).
3. **`WorkspaceSidePane.tsx`, `api.ts`, `chat.css`:**
   - Gắn `onContextMenu` trên cả hàng tệp/thư mục lẫn tên thư mục gốc; dùng inline form (`Enter` lưu, `Escape` hủy); tự đồng bộ lại tab đang mở, cache và Git diff sau khi đổi tên/xóa/tạo mới.
