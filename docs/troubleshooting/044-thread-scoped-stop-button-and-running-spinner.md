# 044 — Nút Stop dính sang hội thoại khác & Spinner 4 chấm trên danh sách Chat

## ⚡ TL;DR
- **Triệu chứng**: Khi một cuộc trò chuyện đang chạy mà user chuyển sang cuộc trò chuyện khác, nút Stop màu đỏ vẫn hiển thị ở ô chat; trong danh sách bên trái chỉ có chấm tròn nhỏ khó nhận ra giống trạng thái đang chạy của checklist.
- **Nguyên nhân gốc rễ**: Trạng thái lượt chạy Desktop (`sending`, `activeTurnId`, `livePhase`, `liveSteps`, ...) dùng biến đơn toàn cục thay vì gắn theo `threadId`, và `renderThreadRow` vẫn dùng `.chat-thread-live-dot`.
- **Cách sửa**: Tái cấu trúc thành `localLiveByThread: Record<string, LiveTurnState>` hợp nhất với `remoteLiveByThread` thành `activeLiveTurn` theo đúng `activeThreadId`, tái sử dụng `DotsGridSpinner` cho dòng hội thoại (và Project đang thu gọn có hội thoại con đang chạy), đồng thời xóa `useLayoutEffect` resize textarea bị trùng (`min-height: 28px`).

## Trạng thái
⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
1. **`AssistantChatTab.tsx`**:
   - Dùng chung `LiveTurnState` cho `localLiveByThread` (Desktop) và `remoteLiveByThread` (Telegram/Cron).
   - Thay `sending` toàn cục bằng `isActiveThreadRunning = Boolean(activeLiveTurn)` để nút Stop đỏ, timer đếm giây, khung tiến độ live và nút `Regenerate` chỉ áp dụng cho đúng hội thoại đang mở.
   - Cho phép gửi tin nhắn song song trên các hội thoại khác khi 1 hội thoại đang chạy; `handleStop(targetThreadId)` chỉ dừng đúng lượt của hội thoại được chọn.
   - Gắn `DotsGridSpinner` cạnh tên hội thoại đang chạy trong `renderThreadRow` và cạnh tên Project khi đang thu gọn nhưng có hội thoại con đang chạy.
   - Xóa `useLayoutEffect` resize textarea bị trùng ở cuối file, giữ 1 hook duy nhất `Math.max(28, el.scrollHeight)`.
2. **`workspace.css` / `chat.css`**:
   - Thay `.chat-thread-live-dot` bằng `.chat-thread-live-indicator` + `.chat-thread-live-spinner` (lưới 2×2 chấm Emerald nhấp nháy theo nhịp checklist).
   - Hạ `.chat-textarea` `min-height` từ `36px` xuống `28px` để ô chat rỗng ôm gọn hơn.
