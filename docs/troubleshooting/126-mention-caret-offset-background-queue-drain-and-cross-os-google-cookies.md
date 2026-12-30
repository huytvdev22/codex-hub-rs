# 126 — Lệch con trỏ khi mention `$skill`, kẹt hàng đợi tin nhắn nền & hết hạn cookie Google Mac → Windows

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop`, `crates/hub-browser-host`, `crates/hub-api`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** (1) Gõ mention `$skill` trong ô chat (nhất là khi mở Side Pane hoặc có scrollbar) khiến con trỏ thật tụt lại trước chữ đang gõ (Trello `#44`); (2) Xếp hàng tin nhắn (`Queue`) rồi chuyển sang đoạn chat khác xong quay lại thì tin không tự gửi (Trello `#45`); (3) Import profile Google Gemini từ Mac sang Windows thành công nhưng báo hết hạn/`Signed out` (Trello `#46`).
- **Nguyên nhân gốc rễ:** (1) `workspace.css` chỉ đặt `font-size: 13px` cho `.chat-textarea` mà quên `.chat-textarea-backdrop`, thiếu đồng bộ `box-sizing`/`font-kerning`/`font-variant-ligatures`/`clientWidth` khi resize; (2) `useEffect` xả hàng đợi chỉ theo dõi `activeThreadId` qua `prevActiveRunningRef`, đồng thời `handleSend` ở nền có thể làm bẩn `messages`/xóa `composerText`/dùng nhầm `model`/`projectId` của thread đang mở; (3) `sanitize_portable_cookie` chưa ép luật RFC 6265bis cho cookie `__Host-`/`__Secure-`, luồng import chưa đóng tab cũ và chưa xóa cờ `SignedOut`, đồng thời tài khoản Google dùng `RotateCookies`/Device-Bound Session nên dễ bị thu hồi khi chạy song song 2 thiết bị.
- **Cách sửa:** (1) Đồng bộ `font-size`, metric font (`box-sizing`, `font-kerning: none`, `font-variant-ligatures: none`, `tab-size: 4`), `ResizeObserver` khớp `el.clientWidth` giữa textarea & backdrop và đóng palette sau khi chọn skill; (2) Chụp snapshot `model`/`reasoningEffort`/`projectId`/`agentId` trong `QueuedDraft`, guard `isViewingTarget` trong `handleSend`, xả hàng đợi toàn cục theo từng `threadId` kèm `drainingThreadsRef`/`drainTimersRef` không bị hủy khi đổi chat; (3) Ép chuẩn RFC 6265bis cho `__Host-`/`__Secure-` ở cả `bundle.rs` và `windows_import_cookies`, tăng warm-up Windows `120ms → 250ms`, đóng tab cũ + xóa cờ `SignedOut` khi import cookie thành công và hiển thị lưu ý Google `RotateCookies` trong modal Xuất/Nhập profile.

## Chi tiết thay đổi
- **Thẻ `#44` (Con trỏ mention `$skill`):** `apps/hub-desktop/src/styles/workspace.css`, `apps/hub-desktop/src/styles/chat.css`, `apps/hub-desktop/src/components/AssistantChatTab.tsx`.
- **Thẻ `#45` (Queue đa thread):** `apps/hub-desktop/src/components/AssistantChatTab.tsx`.
- **Thẻ `#46` (Cookie Google Mac → Windows):** `crates/hub-browser-host/src/bundle.rs`, `crates/hub-api/src/parity_routes.rs`, `apps/hub-desktop/src-tauri/src/webview_host.rs`, `apps/hub-desktop/src/pages/ProvidersPage.tsx`, `apps/hub-desktop/src/lib/i18n.ts`.

## Lưu ý cho người dùng (Thẻ `#46`)
- Tài khoản Google (Gemini / AI Studio) sử dụng cơ chế xoay vòng token **`RotateCookies`** (`__Secure-1PSIDTS` / `__Secure-3PSIDTS`) gắn với thiết bị. Nếu dùng song song cả máy Mac và Windows bằng cùng 1 bản sao cookie, Google có thể phát hiện xung đột token và thu hồi phiên trên 1 máy; khuyến nghị đăng nhập trực tiếp trên từng máy khi dùng song song.
