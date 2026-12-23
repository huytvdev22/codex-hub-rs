# 057 — Mở đoạn chat dài không tự cuộn xuống dưới cùng

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `apps/hub-desktop` (`AssistantChatTab.tsx`, `chat.css`)

## ⚡ TL;DR
- **Triệu chứng:** Khi mở một đoạn chat dài (nhiều tin nhắn hoặc có codeblock/ảnh/`View changes`), khung chat không dừng ở tin nhắn cuối cùng mà đứng ở đầu/giữa hội thoại.
- **Nguyên nhân gốc rễ:** `useLayoutEffect` tắt cờ `scrollToBottomOnNextRenderRef` ngay ở render `"Đang tải..."` (hoặc render đầu chưa nở xong layout); sau đó ảnh, codeblock hoặc thanh `View changes` làm tăng `scrollHeight`, còn sự kiện `onScroll` trễ trên WKWebView lật `isNearBottomRef = false` và kích hoạt nhầm `loadOlderMessages()`. Ngoài ra `.chat-messages` thiếu `min-height: 0`, `overflow-anchor: none` và chưa có `ResizeObserver`.
- **Cách sửa:** Tách wrapper `.chat-messages-inner` (`min-height: 100%`) và thêm `min-height: 0; overflow-anchor: none` cho `.chat-messages`; chỉ tiêu thụ `scrollToBottomOnNextRenderRef` khi `!loadingMessages`; bổ sung khóa cuộn đầu `initialScrollLockRef` (tự nhả sau settle timer tối đa `2.2s` hoặc ngay khi người dùng cuộn lên/kéo scrollbar) kết hợp `ResizeObserver` bám đáy; chặn `handleMessagesScroll` lật trạng thái hay lazy-load nhầm khi đang khóa cuộn đầu.

## Kiểm tra lại trên ứng dụng
- Mở đoạn chat dài nhất trong `codex-hub-demo` (có nhiều codeblock `diff`/ảnh/thanh `View changes`): khung chat phải tự cuộn sát xuống tin nhắn cuối cùng và không hiện nút cuộn xuống đáy.
- Vừa mở chat xong thử lăn chuột ngược lên trên: vẫn cuộn lên bình thường ngay lập tức (nhả khóa cuộn đầu) và tải lịch sử cũ khi lên sát đỉnh.
