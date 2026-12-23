# 074 — Font Terminal bị thưa, nút nổi che mất dòng đầu & không gõ được bộ gõ Tiếng Việt (macOS Telex)

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `apps/hub-desktop` (`PtyTerminalView.tsx`, `styles/workspace.css`)

## ⚡ TL;DR
- **Triệu chứng:** Chữ trong Terminal bị giãn thưa rời rạc, thanh nút nổi `Hỏi AI lỗi này | 🗑 | ↻` che đè lên dòng prompt đầu tiên, và khi bật bộ gõ Tiếng Việt (`VI Telex`) trên macOS thì không gõ được.
- **Nguyên nhân gốc rễ:** `fontFamily` chứa `var(--font-mono, monospace)` khiến Canvas 2D của `xterm.js` trên `WKWebView` đo sai `charWidth`; `.ws-term-floating-actions` dùng `position: absolute; top: 8px; right: 10px;` nên đè lên dòng 1 khi focus; `CompositionHelper` của `xterm.js` v5 xung đột với `keyCode === 229` & `insertText` của Apple `VI Telex` (và CSS viết nhầm `.xterm-composition-view` thay vì `.composition-view`).
- **Cách sửa:** Đổi font Terminal sang stack literal gọn (`Menlo, Monaco, "SFMono-Regular", Consolas, ...`, `fontSize: 12`, `lineHeight: 1.24`, `letterSpacing: 0`) kèm refit khi `document.fonts.ready`; dời cụm hành động + trạng thái xuống thanh footer mảnh cố định `.ws-term-footer` (`28px`) ở đáy; thêm cầu nối IME capture-phase trên `host` xử lý `keydown(229)`, `composition*` và `input(insertText/insertFromComposition/insertLineBreak)`, sửa class `.composition-view`.

## Chi tiết thay đổi
1. `apps/hub-desktop/src/components/PtyTerminalView.tsx`:
   - Đặt `fontFamily` literal không dùng `var(...)`, `fontSize: 12`, `lineHeight: 1.24`, `letterSpacing: 0`, gọi `document.fonts?.ready.then(...)` để đo lại metrics.
   - Bổ sung 5 listener capture-phase trên `host` (`keydown`, `compositionstart`, `compositionupdate`, `compositionend`, `input`) chạy trước `CompositionHelper` của `xterm.js` để hỗ trợ mượt Apple `VI Telex` / VNI (chuẩn hóa NFC, map phím điều khiển khi `keyCode === 229`, chống gửi trùng `insertFromComposition` / `insertText`, vẽ preview tại `.composition-view`).
   - Dời cụm nút `Hỏi AI`, `Xóa`, `Khởi động lại` và trạng thái shell xuống `.ws-term-footer` ở dưới `.ws-pty-stage`.
2. `apps/hub-desktop/src/styles/workspace.css`:
   - Thay `.ws-term-floating-actions` bằng `.ws-term-footer` mảnh gọn Light/Dark (`height: 28px`).
   - Thu gọn padding `.ws-pty-stage` (`10px 14px`).
   - Đổi `.xterm-composition-view` → `.composition-view`.
