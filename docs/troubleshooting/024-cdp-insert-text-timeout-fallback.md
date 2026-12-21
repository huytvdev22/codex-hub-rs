# `024` — Sửa lỗi timeout CDP `Input.insertText` (`8000ms`) và `Input.dispatchMouseEvent` (`1500ms`) trên Gemini

## ⚡ TL;DR
- **Triệu chứng:** Khi chạy các lượt tool liên tiếp hoặc chèn prompt/tool result dài vào Gemini Web (`helium`), lượt bị đứt `Reconnecting 1/5` với 2 lỗi: `Input.insertText` timeout `8000ms` và `Input.dispatchMouseEvent` timeout `1500ms`.
- **Nguyên nhân gốc rễ:** Đối chiếu `codex-chatgpt-web` cho thấy: (1) `hub-cdp` đặt `read_state_timeout_ms = 1_500` và dùng trực tiếp cho `Input.dispatchMouseEvent` (trong khi bản cũ có budget fallback `3_500ms`); (2) `adapter-gemini` đặt cứng `8s` cho `insert_text` và `human.rs` chưa fallback sang JS khi `Input.insertText` timeout; (3) `assign_value_fallback` dùng `el.textContent = val` dễ bị Lexical/React revert thay vì `document.execCommand('insertText')` như `composer-input.ts` bản cũ.
- **Cách sửa:** Bổ sung fallback tự động `clear_selector_value` + `assign_value_fallback` ưu tiên `document.execCommand('insertText', false, val)` khi `Input.insertText` gặp `BrowserIdleTimeout`, tăng timeout `insert_text` của `adapter-gemini` lên `20s`, và nâng `read_state_timeout_ms`/`dispatch_timeout` lên `3_500ms` kèm retry 1 lần trong `VerifiedCdpClick` khi `Input.dispatchMouseEvent` khựng compositor.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-cdp`, `adapter-gemini`
