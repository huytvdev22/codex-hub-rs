# 071 — Bấm nút `+` tạo nhiều hội thoại trống & luôn dính dự án cũ thay vì cho chọn `Không thuộc dự án nào`

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `apps/hub-desktop` (`AssistantChatTab.tsx`, `styles/chat.css`)

## ⚡ TL;DR
- **Triệu chứng:** Bấm nút `+` màu đen nhiều lần sinh ra hàng loạt dòng `"Cuộc trò chuyện mới"` trống trong DB/sidebar, và cuộc trò chuyện mới luôn bị gắn vào dự án đang mở trước đó mà không thể chọn `"Không thuộc dự án nào"`.
- **Nguyên nhân gốc rễ:** Nút `+` trên sidebar, nút `+` trên dòng project và lệnh `/new` đều gọi thẳng `POST /admin/assistant/threads` trước khi người dùng gửi tin nhắn; `createNewThread()` fallback sang `activeProject?.id` và `onClick` vào thread Chung không reset `selectedProjectId` về `null`.
- **Cách sửa:** Chuyển sang mô hình **Draft Chat** (`startDraftChat`): bấm `+` đen mở 1 màn nháp mới mặc định `"Không thuộc dự án nào"` (bấm nhiều lần không tạo bản ghi rác), chỉ gọi `createNewThread` khi thực sự gửi Turn 1; bổ sung thanh `Máy tính này · Chọn dự án` phía trên ô nhập với popover tìm kiếm, `+ Dự án mới` và `× Không thuộc dự án nào` (kiểu Codex Desktop).

## Chi tiết thay đổi
1. `apps/hub-desktop/src/components/AssistantChatTab.tsx`:
   - Thêm `startDraftChat(projectId)`, `handleSelectComposerProject(pid)` và `skipNextInitialLoadThreadRef` (chặn `useEffect` tải đè tin nhắn optimistic ngay lúc Turn 1 vừa tạo thread).
   - Nút `+` đen gọi `startDraftChat(null)`, nút `+` cạnh từng project gọi `startDraftChat(p.id)`, lệnh `/new` gọi `startDraftChat(activeProject?.id ?? null)`.
   - Sửa `activeProject` chỉ lấy `activeThread.projectId` khi đang xem thread đã tồn tại; reset `selectedProjectId` về `null` khi chuyển sang thread Chung/Telegram/Cron.
   - Bổ sung thanh `.chat-project-context-bar` và popover `.chat-project-picker-popover` phía trên `.chat-composer-card` khi đang ở Draft hoặc thread rỗng chưa gửi tin.
2. `apps/hub-desktop/src/styles/chat.css`:
   - Bổ sung style Light/Dark cho `.chat-composer-card.has-top-bar`, `.chat-project-context-bar` và `.chat-project-picker-popover`.
