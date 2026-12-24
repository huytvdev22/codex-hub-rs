# 086 — Sửa bộ gõ Tiếng Việt trên Terminal (`WKWebView`) và bổ sung mention đoạn code (`@file:L1-L2`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Không gõ được tiếng Việt bằng bộ gõ macOS (`VI Telex` / `VNI` / `OpenKey` / `EVKey`) trong Terminal PTY, và nút **Hỏi AI** khi bôi đen code đang dán nguyên khối code thô ghi đè lên ô chat.
- **Nguyên nhân gốc rễ:** `xterm.js` v6 gọi `preventDefault()` trong `_keyDown` cho phím in được và đặt `.xterm-helper-textarea` tại `left: -9999em; width: 0; height: 0;` nên chặn AppKit `interpretKeyEvents:` / IMK; cầu nối IME cũ còn thiếu `stopPropagation()` cho phím ký tự, xóa đồng bộ `helperTextarea.value` ngay trong `compositionend`, fallback gửi ngược `imeText` cũ sau `Backspace` và thiếu `keypress` chặn gửi trùng. Backend `collect_referenced_context` chưa tách hậu tố dải dòng (`#L12-L28`, `:12-28`).
- **Cách sửa:** Viết lại cầu nối capture-phase 6 sự kiện (`keydown`, `keypress`, `composition*`, `input`) trong `PtyTerminalView.tsx` (không gọi `preventDefault()` cho phím in được, map `Ctrl+key` khi `keyCode === 229`, hẹn `Enter`/`Tab` sau `compositionend` 16ms tránh gửi đúp, dọn textarea qua `queueMicrotask`, định vị `helperTextarea` theo con trỏ với CSS `1px × 14px`); bổ sung tách dải dòng chỉ-gửi-tham-chiếu (`read_file` với `start_line`/`end_line`) ở `assistant_chat_routes.rs` và gắn chip `FileTypeIcon` màu + dải dòng (hỗ trợ File Viewer, Git Diff, cây tệp, phím `⌘L`/`Ctrl+L`, không ghi đè ô chat).
