# 047 — Tự động cuộn xuống đáy cho mọi provider và bắt trọn clipboard trên Native WebView

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-cdp` (`clipboard.rs`, `lib.rs`), `hub-protocol` (`markdown.rs`) và cả 6 Web Adapters (`gemini`, `chatgpt`, `claude`, `duck-ai`, `ai-studio`, `m365`)

## ⚡ TL;DR
- **Triệu chứng:** Khi dịch file `.srt` dài (~19KB) trên Gemini với `browserEngine: webview` ẩn, lượt chat bị giữ ở pha `Đang sinh` tới khi mở Browser lên mới copy clipboard và chốt lượt (còn rơi sang fallback `dom-markdown` làm mất xuống dòng `.srt`).
- **Nguyên nhân gốc rễ:** Các adapter không tự cuộn xuống đáy phản hồi / `scrollIntoView` nút Copy nên WebKit ẩn trì hoãn layout vùng footer; `install_clipboard_salvage` chưa hook `Clipboard.prototype` bằng `Object.defineProperty` và chưa bắt nhánh fallback `document.execCommand('copy')` + `copy` event mà Angular CDK Clipboard dùng trên `WKWebView`.
- **Cách sửa:** Nâng cấp `install_clipboard_salvage` 3 tầng trong `hub-cdp` kèm helper dùng chung `JS_SCROLL_ELEMENT_TO_BOTTOM` và `poll_salvaged_clipboard`; nhúng tự cuộn xuống đáy (và `scrollIntoView` trước Copy) vào cả 6 Web Adapter; thêm điều kiện chốt an toàn `is_stale_generating_with_copy_settled` (≥6s đứng im, có nút Copy, không còn request mạng đang bay) trên Gemini; kiểm chứng bảo toàn `<br>` xuống dòng `.srt` trong `hub-protocol`.

## Chi tiết thay đổi
1. `crates/hub-cdp/src/clipboard.rs` & `lib.rs`:
   - Thêm `JS_SCROLL_ELEMENT_TO_BOTTOM` (`__codexScrollToBottom`: ép reflow nhẹ, cuộn container cha có thanh cuộn và `scrollIntoView({ block: 'end', behavior: 'instant' })`).
   - Nâng cấp `build_clipboard_salvage_script`: hook `Clipboard.prototype` + `navigator.clipboard` qua `Object.defineProperty`, hook `Document.prototype.execCommand('copy')` (đọc `activeElement.value` hoặc `window.getSelection()`), capture sự kiện `copy` (`clipboardData.setData`).
   - Thêm `poll_salvaged_clipboard` (poll mỗi `40ms`).
2. `crates/adapters/adapter-gemini/src/observer.rs`:
   - Nhúng `__codexScrollToBottom(latestResp)` trong `read_dom_status` & `build_copy_click_js_for_baseline`, `target.scrollIntoView({ block: 'center', behavior: 'instant' })` trước `target.click()`.
   - Thêm `is_stale_generating_with_copy_settled` chống kẹt indicator khi WebKit ẩn.
3. `adapter-chatgpt`, `adapter-claude`, `adapter-duck-ai`, `adapter-ai-studio`, `adapter-m365`:
   - Toàn bộ đều gọi `__codexScrollToBottom` trong vòng poll phản hồi.
   - Ba adapter có nút Copy (`chatgpt`, `claude`, `duck-ai`) gọi thêm `clear_salvaged_clipboard`, `btn.scrollIntoView({ block: 'center', behavior: 'instant' })` trước `click()`, và `poll_salvaged_clipboard`.
4. `crates/hub-protocol/src/markdown.rs`:
   - Bổ sung unit test `preserves_srt_line_breaks_from_br_tags`.
