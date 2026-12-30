# 131 — Lệch con trỏ mention `$skill` trên Windows do `v1.8.21` chưa có bản vá `#44` và shorthand `font: inherit` reset kerning

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop`

⚡ **TL;DR**
- **Triệu chứng:** Trên Windows `v1.8.21`, khi gõ mention `$skill` trong ô chat, con trỏ thật tụt lại giữa từ thay vì nằm ở cuối chữ đang gõ (trên macOS ở `fontScale: "compact"` thì không thấy lệch).
- **Nguyên nhân gốc rễ:** (1) Tag `v1.8.21` (`edff6f4`) được cắt **trước** commit fix `#44` (`aa3326e`), nên Windows `v1.8.21` vẫn thiếu `font-size: 13px` trên `.chat-textarea-backdrop` khi mở Side Pane (macOS tình cờ không lộ lỗi vì đang dùng `compact` = `13px`); (2) Trong chính `aa3326e`, `.chat-inline-mention` dùng shorthand `font: inherit;` nên theo CSS Fonts spec tự reset `font-kerning: none` → `auto`, `font-variant-ligatures: none` → `normal`, `font-feature-settings` → `normal` và `font-optical-sizing` → `auto` bên trong `<mark>`, gây lệch metric DirectWrite (`Segoe UI`) trên Windows WebView2.
- **Cách sửa:** Bỏ shorthand `font: inherit;` trên `.chat-inline-mention` và kế thừa tường minh từng thuộc tính font/kerning/ligature/optical-sizing; khóa `border: 0`, `font-feature-settings: "kern" 0, "liga" 0, "calt" 0`, `font-optical-sizing: none`, `word-spacing: normal`, `text-indent: 0`, `text-align: left` trên cả `.chat-textarea` và `.chat-textarea-backdrop`; đổi `inset: 0` của backdrop thành `top: 0; left: 0; bottom: 0` và đồng bộ cả `bd.style.height = "${el.clientHeight}px"` lẫn `width`/`scrollTop` trong `useLayoutEffect` & `ResizeObserver`.

## Chi tiết thay đổi
- `apps/hub-desktop/src/styles/chat.css`
- `apps/hub-desktop/src/components/AssistantChatTab.tsx`

## Ghi chú phát hành
- Bản `v1.8.21` trên Windows chưa chứa commit `aa3326e` (`#44`) và các commit sau đó (`852e60c` → `72c3c81`). Cần phát hành tag mới (ví dụ `v1.8.22`) để đưa cả fix `#44` lẫn bản vá `font: inherit` này lên Windows.
