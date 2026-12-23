# 059 — Cây thư mục hiển thị thiếu/sai cấu trúc so với ổ đĩa thật

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Card Trello:** `#11` (`3b5nTY9m`)  
> **Crate / Module:** `hub-api` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Khi mở tab `Files` ở Right Pane, cây thư mục bị cắt mất các thư mục/tệp đứng sau theo bảng chữ cái, ẩn mất `node_modules`/`dist`/`target`/dotfiles và tìm kiếm dễ bị 1 thư mục lớn nuốt trần kết quả.
- **Nguyên nhân gốc rễ:** `GET /admin/projects/{id}/tree` duyệt đệ quy DFS sâu 8 tầng với trần cứng `500` mục, ẩn cứng danh sách thư mục nặng/dotfile và bỏ qua mọi symlink hợp lệ trong project.
- **Cách sửa:** Bổ sung chế độ `dir` lazy-load đúng 1 cấp thực tế trên ổ đĩa (trần `2000` mục/cấp, chỉ ẩn tệp rác OS & thư mục bảo mật `.git`/`.ssh`/`.gnupg`/`.aws`, hiển thị `node_modules`/`dist`/`target`/dotfiles kèm cờ `muted: true`, hỗ trợ symlink hợp lệ nằm trong root project và trả `hasChildren`), chuyển tìm kiếm `?q=` sang BFS theo từng tầng, giữ tương thích ngược khi bỏ trống cả `q` lẫn `dir`; cập nhật `WorkspaceSidePane.tsx` nạp lười từng thư mục khi click mở rộng và debounce search gọi backend.

## Chi tiết thay đổi
- `crates/hub-api/src/workspace_routes.rs`: Thêm `dir` vào `ProjectTreeQuery`, `has_children` & `muted` vào `ProjectTreeEntryDto`, triển khai `list_single_dir_entries` (1 cấp thật) và `search_tree_bfs` (BFS theo tầng), bổ sung unit test `lazy_single_dir_and_bfs_search_reflect_real_hierarchy`.
- `apps/hub-desktop/src/lib/api.ts`: Mở rộng `ProjectTreeEntry` và `getProjectTree` hỗ trợ `{ q, dir, maxEntries }`.
- `apps/hub-desktop/src/components/WorkspaceSidePane.tsx`, `src/styles/workspace.css`, `src/lib/i18n.ts`: Đổi sang `dirChildren` lazy-load khi mở thư mục, spinner trên chevron đang nạp, hiển thị `(trống)` cho thư mục rỗng, style `.muted` cho thư mục nặng/dotfiles, debounce 220ms tìm kiếm BFS.
