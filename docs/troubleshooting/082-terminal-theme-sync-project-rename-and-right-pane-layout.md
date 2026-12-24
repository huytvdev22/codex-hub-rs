# 082 — Đồng bộ màu Terminal theo hệ thống, đổi tên dự án & mặc định ẩn/giới hạn Right Tab

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate / App:** `apps/hub-desktop` (`PtyTerminalView`, `AssistantChatTab`, `workspace.css`, `i18n.ts`)

## ⚡ TL;DR
- **Triệu chứng:** Màu nền/footer Terminal hơi lệch so với Surface Preset của app (`#22`), chưa có nút đổi tên dự án trên sidebar (`#23`), và Right Tab tự mở lại từ `localStorage` hoặc có thể kéo rộng hơn phần Main ở giữa (`#24`).
- **Nguyên nhân gốc rễ:** (1) `workspace.css` và `readTerminalTheme()` hardcode màu `#fafafa`/`#181818`/`#141414`/`#ffffff` và chỉ theo dõi `data-theme`; (2) UI sidebar chưa nối tới endpoint `PATCH /admin/projects/{id}` đã có sẵn; (3) `sidePaneOpen` đọc từ `localStorage` và `sidePaneWidth` chỉ clamp cứng `[360, 680]` mà không phụ thuộc độ rộng vùng main+right.
- **Cách sửa:** Đọc CSS tokens (`--bg-app`, `--text-primary`, `--text-tertiary`, `--border`) trong `PtyTerminalView` và theo dõi `data-theme`, `data-surface`, `data-accent`; thêm inline rename dự án (nút `Pencil` + double-click); mặc định ẩn Right Tab khi mở app và kẹp chiều rộng tối đa `46%` vùng `main + right` bằng `ResizeObserver`.

## Chi tiết thay đổi
1. **`#22` — Đồng bộ màu Terminal (`workspace.css`, `PtyTerminalView.tsx`):**
   - Chuyển `.ws-terminal-clean`, `.ws-term-footer`, `.ws-pty-stage .composition-view` sang biến `--bg-app`, `--bg-sidebar`, `--text-primary`.
   - `readTerminalTheme()` đọc `getComputedStyle(document.documentElement)` trực tiếp từ CSS variables hiện hành; mở rộng `MutationObserver` sang `["data-theme", "data-surface", "data-accent"]`.
2. **`#23` — Đổi tên dự án (`AssistantChatTab.tsx`, `i18n.ts`):**
   - Thêm các khóa i18n EN/VI: `ws.renameProject`, `ws.projectRenamed`, `ws.projectNameEmpty`.
   - Thêm nút `Pencil` trên `.chat-project-actions` và double-click trên `.chat-project-name` để sửa tên inline (`Enter` lưu, `Escape` hủy, tối đa 80 ký tự), gọi `hubApi.updateProject(projectId, { name })` (`PATCH /admin/projects/{id}`).
3. **`#24` — Right Tab mặc định ẩn & luôn nhỏ hơn Main (`AssistantChatTab.tsx`):**
   - Khởi tạo `sidePaneOpen = false` mỗi lần mở app (bỏ đọc/ghi `codex_hub_ws_pane_open_v1`).
   - Thêm `ResizeObserver` đo độ rộng vùng `main + right` (`chatLayoutRef - sidebar`), kẹp `effectiveSidePaneWidth` trong `[min(280, maxW), max(240, min(680, floor((avail - 6) * 0.46)))]` để phần Main ở giữa luôn `>= 54%` (trừ khi user chủ động bật Full View).
   - Đặt chiều rộng mặc định ban đầu `sidePaneWidth = 400`.
