# `085` — Lỗi typing bị lặp/lệch ký tự đầu-cuối (`hhaha, so fun ... .)h`) trên Native WebView

## ⚡ TL;DR
- **Triệu chứng:** Khi gửi tin nhắn `"haha, so fun"` trên Native WebView, prompt thực tế gửi lên AI Web bị lặp ký tự đầu và đẩy thừa ra cuối thành `"hhaha, so fun\n\n(Nhắc nhẹ: ... .)h"`.
- **Nguyên nhân gốc rễ:** Trong `TauriWebviewPage::insert_text` (`webview_host.rs`), ô `contenteditable` rỗng (`<p><br></p>`) trả `el.innerText = "\n"` (`beforeLen = 1`). Khi chèn ký tự `"h"` thành `<p>h</p>` (`afterLen = 1`), điều kiện `afterLen < beforeLen + expectedGain` (`1 < 2`) sai lệch nên bắn bồi thêm cả `ClipboardEvent('paste')` lẫn `el.textContent += 'h'` (lặp chữ `h` và phá Selection/caret). Đồng thời `HumanInteractionDriver::insert_text` vẫn xé lẻ 1–2 ký tự trên WebView và `composer_text_matches` chưa kiểm tra khớp đầu/cuối.
- **Cách sửa:** Đo ký tự hiển thị đã bỏ `\r\n\u200B\uFEFF` và dừng ngay khi `execCommand` hoặc `paste` (`preventDefault`) đã xử lý + đặt lại Selection về cuối khi fallback `textContent`; dùng `BulkInsert` nguyên khối cho `Auto` trên Native WebView; siết `composer_text_matches` bắt buộc khớp chính xác với chuỗi ngắn (`<= 64`) và khớp đầu/cuối (`edge_len`) với chuỗi dài.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `apps/hub-desktop/src-tauri` / `hub-cdp`
- **Trello:** `#33` (https://trello.com/c/lBAKEXCI)

## Chi tiết thay đổi
1. `apps/hub-desktop/src-tauri/src/webview_host.rs` (`TauriWebviewPage::insert_text`):
   - `<textarea>` / `<input>`: fallback setter chèn đúng `selectionStart..selectionEnd` và đặt lại caret.
   - `contenteditable`: dùng `normVisible` (bỏ `\r`, `\n`, `\u200B`, `\uFEFF`) để `<p><br></p>` có `beforeVis.length === 0`; return `true` ngay khi `execCommand` thành công hoặc `paste` bị `preventDefault()`; đặt Selection về cuối phần tử ở fallback `textContent`.
2. `crates/hub-cdp/src/human.rs`:
   - `PromptInsertMode::Auto` chọn thẳng `BulkInsert` khi `session.is_webview()`.
   - `composer_text_matches`: chuỗi `<= 64` ký tự không tính khoảng trắng bắt buộc khớp chính xác; chuỗi dài kiểm tra thêm `edge_len = 8.min(exp_len / 4)` ký tự đầu/cuối (dung thứ rich editor tự ẩn `#`, `-`, `*`, `>` đầu dòng khi độ dài không tăng).
   - Bổ sung unit test từ chối chuỗi lặp ký tự đầu-cuối kiểu thẻ `#33`.
