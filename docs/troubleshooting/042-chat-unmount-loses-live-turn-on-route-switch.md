# 042 — Chuyển sang menu khác rồi quay lại Chat bị mất trạng thái đang chạy

⚡ TL;DR
- **Triệu chứng:** Khi đang gửi tin nhắn hoặc chạy tool call ở `Chat`, chuyển sang `Dashboard` (hoặc menu khác) rồi quay lại thì khung chat trống trơn chỉ còn tin user dù backend vẫn chạy ngầm.
- **Nguyên nhân gốc rễ:** `App.tsx` render `{route === "chat" && <ChatPage ... />}` có điều kiện khiến React unmount hoàn toàn `ChatPage`, `AssistantChatTab` và `WorkspaceSidePane`, làm mất toàn bộ state live/SSE (`sending`, `liveSteps`, `liveTools`, `activeTurnId`, tab Side Pane).
- **Cách sửa:** Giữ `ChatPage` luôn mounted (keep-alive với `.chat-route-host` ẩn bằng `display: none`), thêm chấm báo chạy nền trên Icon Rail, tách `sendingThreadId` bảo vệ khi đổi thread, và refresh metadata/cuộn đáy khi quay lại `Chat`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi sửa:**
  - `apps/hub-desktop/src/App.tsx`
  - `apps/hub-desktop/src/styles/shell.css`
  - `apps/hub-desktop/src/pages/ChatPage.tsx`
  - `apps/hub-desktop/src/components/AssistantChatTab.tsx`

## Chi tiết kỹ thuật
1. Trong `App.tsx`: bọc `<ChatPage>` trong `<div className="chat-route-host active|hidden">` luôn mounted; chỉ render có điều kiện các trang còn lại trong `.page-scroll`. Thêm state `chatBusy` để hiển thị chấm `.rail-live-dot` trên nút `Chat` khi đang chạy nền.
2. Trong `ChatPage.tsx`: nhận `isActive` và `onBusyChange`; gọi lại `loadMeta()` mỗi khi `isActive` chuyển từ `false` → `true` (bỏ qua lần mount đầu).
3. Trong `AssistantChatTab.tsx`:
   - Báo trạng thái `sending` lên `onBusyChange` (kèm cleanup `false` khi unmount thật sự).
   - Chỉ lắng nghe phím tắt `⌘B` / `Ctrl+B` khi `isActiveRef.current === true`.
   - Khi quay lại `Chat`, tự refresh `listSkills()` và cuộn về đáy nếu `isNearBottomRef.current`.
   - Lưu thêm `sendingThreadId` để tránh hiển thị nhầm khối live progress hoặc ghi đè tin nhắn khi người dùng đổi sang cuộc trò chuyện khác trong lúc đang chạy.

## Xác minh
- Build frontend `npm run build` và Tauri `cargo build --manifest-path apps/hub-desktop/src-tauri/Cargo.toml` thoát `0`.
- Kiểm thử thủ công: gửi 1 lệnh dài trong `Chat` → chuyển sang `Dashboard` (thấy chấm xanh pulse trên icon `Chat`) → quay lại `Chat` thấy nguyên khối Checklist / `ToolActivityCard` đang chạy live.
