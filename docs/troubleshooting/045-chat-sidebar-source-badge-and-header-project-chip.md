# 045 — Ẩn badge nguồn ở danh sách hội thoại và sửa lỗi hiển thị chip Project trên thanh tiêu đề

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `apps/hub-desktop` (`AssistantChatTab.tsx`, `chat.css`, `workspace.css`)

## ⚡ TL;DR
- **Triệu chứng:** Danh sách hội thoại bên trái hiển thị lặp lại nhãn nguồn (`DESK` / `TG` / `CRON`) trước mỗi dòng; ở thanh tiêu đề khi mở Side Pane 3 cột, badge nguồn bị ẩn và chip project (`.chat-project-chip`) bị ép mất icon `<Folder />` đồng thời cắt cụt tên project không có dấu `...`.
- **Nguyên nhân gốc rễ:** `renderThreadRow` luôn render badge nguồn; `workspace.css` ẩn `[class*="src-badge"]` ở `.with-side-pane` và bóp `.chat-project-chip` xuống `max-width: 86px`, trong khi `text-overflow: ellipsis` đặt trên flex container không có tác dụng lên `<span>` con và `<Folder />` thiếu `flex-shrink: 0`.
- **Cách sửa:** Gỡ badge nguồn khỏi danh sách bên trái (giữ `title` khi hover) và luôn hiển thị ở `.chat-header-title` cả 2 cột lẫn 3 cột; chuyển `ellipsis` sang `.chat-project-chip > span`, thêm `flex-shrink: 0` cho icon, nâng `max-width` chip lên `190px` (2 cột) / `156px` (3 cột), và cố định `.chat-header-count` không co gãy.

## Chi tiết thay đổi
1. `apps/hub-desktop/src/components/AssistantChatTab.tsx`:
   - Bỏ `<span className={sourceBadgeClass(th.source)}>` trong `renderThreadRow`.
   - Thêm `title={`${sourceLabel(th.source)} · ${th.title}`}` lên `.chat-thread-title`.
   - Thêm `title` cho `<strong>` tiêu đề cuộc trò chuyện và class `chat-header-count` cho bộ đếm tin nhắn.
2. `apps/hub-desktop/src/styles/chat.css`:
   - Thêm `flex: 1 1 auto; overflow: hidden;` cho `.chat-header-title`.
   - Thêm `min-width: 0; flex: 0 1 auto;` cho `.chat-header-title strong`.
   - Thêm `.chat-header-count { flex-shrink: 0; white-space: nowrap; }`.
3. `apps/hub-desktop/src/styles/workspace.css`:
   - Xóa `[class*="src-badge"]` khỏi rule `display: none` của `.chat-layout.with-side-pane`.
   - Nâng `.chat-layout.with-side-pane .chat-project-chip` lên `max-width: 156px; min-width: 72px;`.
   - Đổi `.chat-project-chip` sang `max-width: 190px; flex-shrink: 0;`, thêm `.chat-project-chip svg { flex-shrink: 0; }` và `.chat-project-chip > span` với `overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0;`.
