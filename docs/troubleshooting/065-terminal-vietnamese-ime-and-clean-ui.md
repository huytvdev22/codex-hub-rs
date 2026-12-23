# 065 — Sửa lỗi gõ tiếng Việt trong Terminal (UTF-8/IME) và làm mới giao diện tối giản

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card #17 (`lAvNSykV`)
> **Phạm vi:** `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Không gõ được tiếng Việt có dấu ổn định trong Terminal PTY (`xterm.js`), và thanh toolbar cố định phía trên terminal rối mắt so với giao diện mẫu Light/Dark.
- **Nguyên nhân gốc rễ:** Backend chưa đảm bảo `LANG`/`LC_CTYPE`/`LC_ALL` UTF-8 đầy đủ trên Unix (và UTF-8 code page trên PowerShell Windows); `xterm.js` chưa bỏ qua sự kiện `isComposing`/`keyCode === 229`, chưa tắt autocorrect trên helper textarea, chưa chuẩn hóa Unicode NFC khi gửi qua WebSocket và đang gắn toolbar cố định chiếm không gian.
- **Cách sửa:** Bổ sung `ensure_utf8_locale_env` + cấu hình UTF-8 cho PowerShell, xử lý IME tiếng Việt đầy đủ + chuẩn hóa NFC + style `.xterm-composition-view`, thay toolbar cố định bằng nút nổi hover góc trên phải, chuyển nền Terminal chuẩn `#ffffff` (Light) / `#141414` (Dark), đặt tên tab theo tên project và hỗ trợ nút `+` mở nhiều tab Terminal song song.

## Kiểm thử tự động
- `pty_echoes_vietnamese_utf8_text` trong `crates/hub-api/src/terminal_pty.rs` (gửi `"Tiếng Việt: ă â đ ê ô ơ ư"` qua PTY thật và nhận lại nguyên vẹn).
