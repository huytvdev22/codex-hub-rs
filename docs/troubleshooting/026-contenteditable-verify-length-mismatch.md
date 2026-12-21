# `026` — Sửa lỗi báo sai không khớp độ dài sau khi nhập vào `contenteditable` (Quill/Lexical)

## ⚡ TL;DR
- **Triệu chứng:** Khi nhập prompt nhiều dòng vào Gemini Web (`contenteditable`), bridge báo lỗi `Nội dung sau khi nhập vào ... không khớp (độ dài thực 7510 / kỳ vọng 7402)` (hoặc `6801 / 6710`) và kích hoạt `Reconnecting` dù nội dung đã vào đủ trong ô nhập.
- **Nguyên nhân gốc rễ:** `HumanInteractionDriver::insert_text` trong `crates/hub-cdp/src/human.rs` so sánh tuyệt đối `normalize_line_endings(&current) != normalize_line_endings(text)`. Trên Quill/Lexical, mỗi ký tự `\n` được biến thành thẻ `<p>`, khiến `el.innerText` trả `\n\n` (dài hơn kỳ vọng đúng bằng số dòng đoạn văn) hoặc `\u{00a0}` thay cho dấu cách thường. Trong khi bản cũ (`codex-chatgpt-web/src/adapters/gemini/composer-input.ts:349-355`) chỉ bỏ `\r?\n`, `.trim()` và chấp nhận khi độ dài đạt `>= 90%`.
- **Cách sửa:** Bổ sung helper `composer_text_matches(actual, expected)` bỏ `\r`/`\n`, chuẩn hóa NBSP (`\u{00a0}` → `' '`), `.trim()`, và chấp nhận khi nội dung rút gọn bằng nhau hoặc `act_len >= exp_len * 0.9` — khớp đúng chuẩn `composer-input.ts` bản cũ.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `hub-cdp`
