# 066 — Hàng đợi tin nhắn (`Queue`/`Steer`) và thanh chỉ mục xem nhanh tin nhắn

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card #19 (`Q3TaptH2`)
> **Phạm vi:** `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Khi AI đang chạy chưa xong, người dùng không gửi trước tin nhắn tiếp theo vào hàng đợi (Queue/Steer) như ChatGPT được; đồng thời với đoạn chat dài khó xem nhanh và nhảy tới tin nhắn ở phía trên.
- **Nguyên nhân gốc rễ:** `handleSend` trong `AssistantChatTab.tsx` trước đây bỏ qua yêu cầu khi thread đang bận, và chưa có thanh chỉ mục minimap tin nhắn bên mép trái.
- **Cách sửa:** Tạo `ChatQueueBar.tsx` (hàng đợi FIFO gắn liền phía trên composer kèm `↳ Steer`, xóa, sửa, đưa lên đầu, xóa tất cả) và `ChatMessageNavigator.tsx` (vạch chỉ mục mép trái, hover hiện preview card gồm tiêu đề + nút Bookmark lưu `localStorage` + 3 dòng preview AI, click cuộn mượt kèm highlight).
