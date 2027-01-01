# 150 — Popover chọn Model bị trong suốt / chữ code block xuyên qua trên macOS WKWebView

> **⚡ TL;DR**
> - **Triệu chứng:** Khi mở popover chọn Model đè lên hội thoại có code block trên macOS `WKWebView`, phần nền và viền danh sách model bị trong suốt làm lộ chữ phía sau xuyên qua (riêng thanh `.picker-thinking-dock` ở đáy vẫn đục).
> - **Nguyên nhân gốc rễ:** Commit `34469dc` đổi `.picker-popover.model-sleek` sang `overflow: hidden` kết hợp `border-radius: 14px` bọc `.picker-sleek-list` (`overflow-y: auto`) đè lên `.chat-messages` (`content-visibility: auto` + code block `-webkit-overflow-scrolling: touch`), kích hoạt lỗi compositing `CALayer` của WebKit làm rơi lớp nền popover.
> - **Cách sửa:** Trả `.picker-popover.model-sleek` về `overflow: visible` kèm `background: var(--bg-popover)`, `isolation: isolate`, `transform: translateZ(0)`; đặt `background: var(--bg-popover)` cho `.picker-sleek-list` và bo góc dưới `border-radius: 0 0 13px 13px` cho `.picker-thinking-dock` (đồng thời dọn viền focus mặc định trên `.picker-slider-label` khi click chuột, giữ `:focus-visible` cho bàn phím).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Thành phần:** `apps/hub-desktop/src/styles/components.css`
- **Liên quan:** Commit `34469dc`, troubleshooting `#117`
