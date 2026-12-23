# 068 — Thanh chỉ mục tin nhắn (`ChatMessageNavigator`) bị lô nhô, đè nội dung, tràn chữ preview và hiện cả khi mở Right Pane

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `apps/hub-desktop` (`ChatMessageNavigator.tsx`, `AssistantChatTab.tsx`, `styles/chat.css`)

## ⚡ TL;DR
- **Triệu chứng:** Các vạch chỉ mục bên trái dài ngắn lô nhô khi chưa hover, đè lên avatar/chữ khi khung chat hẹp, nội dung thẻ preview tràn ra ngoài khung trắng và vẫn hiển thị khi đang mở Right Pane.
- **Nguyên nhân gốc rễ:** `tickWidth()` dùng mảng độ dài cố định `[10, 14, 18, 13, 16]` và kéo dài vạch active cả khi không hover; `.chat-nav-preview-line` dùng `white-space: nowrap` nhưng thiếu `width: 100%; min-width: 0; overflow: hidden;`; ẩn thanh theo `@media (max-width: 780px)` của cửa sổ thay vì độ rộng thực tế của vùng chat; thiếu điều kiện `!sidePaneOpen`.
- **Cách sửa:** Đồng nhất tất cả vạch về `6px` (`2px` cao) khi nghỉ và tạo hiệu ứng sóng fisheye đối xứng (`26/19/13/9/6px`) chỉ khi hover; thêm `container-type: inline-size` (`chat-stage`) tự ẩn khi vùng chat `< 900px` và ẩn khi `sidePaneOpen === true`; bỏ `nowrap`, dùng `-webkit-line-clamp: 2` + `overflow-wrap: anywhere` và lọc sạch Markdown/bảng trong preview.

## Chi tiết thay đổi
1. `apps/hub-desktop/src/components/ChatMessageNavigator.tsx`:
   - Thay `tickWidth` bằng `computeTickWidth(idx, hoveredIdx)` cho vạch đều `6px` khi chưa hover và sóng fisheye khi hover; thêm class `is-near` cho 2 vạch lân cận tâm hover.
   - Giới hạn thẻ preview tối đa 2 đoạn văn ngắn (`assistantPreviewLines.slice(0, 2)`).
2. `apps/hub-desktop/src/components/AssistantChatTab.tsx`:
   - Chỉ render `<ChatMessageNavigator>` khi `!sidePaneOpen`.
   - Làm sạch Markdown/bảng/backtick/link trong `chatTurnAnchors` (bỏ dòng phân cách `|---|---|`, cắt gọn tối đa `140` ký tự mỗi đoạn, lấy tối đa `2` đoạn).
3. `apps/hub-desktop/src/styles/chat.css`:
   - Thêm `min-width: 0; container-type: inline-size; container-name: chat-stage;` trên `.chat-messages-stage`.
   - Thu gọn khoảng cách vạch (`gap: 2px`, `height: 2px`, `min-width: 22px` vùng bấm), sửa tràn chữ preview bằng `width: 100%; min-width: 0; overflow: hidden;` + `-webkit-line-clamp: 2`, `max-width: min(336px, calc(100cqi - 76px))`.
   - Tự ẩn bằng `@container chat-stage (max-width: 899px)` (kèm fallback `@media (max-width: 780px)`).
