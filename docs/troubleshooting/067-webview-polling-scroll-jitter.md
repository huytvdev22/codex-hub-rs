# 067 — WebView Gemini giật nhảy lên/xuống liên tục khi đang `Thinking...`

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-cdp` (`clipboard.rs`) và `adapter-gemini` (`observer.rs`) — áp dụng tự động cho cả 6 Web Adapter (`gemini`, `chatgpt`, `claude`, `duck-ai`, `ai-studio`, `m365`)

## ⚡ TL;DR
- **Triệu chứng:** Cửa sổ WebView Gemini (`Codex Hub — gemini/...`) đang ở trạng thái `Thinking...` tự giật nhảy lên/xuống liên tục (~2–3 lần/giây) dù không cuộn chuột.
- **Nguyên nhân gốc rễ:** Helper dùng chung `JS_SCROLL_ELEMENT_TO_BOTTOM` (`__codexScrollToBottom`) chạy vô điều kiện mỗi nhịp poll (`160ms`) và thực hiện 2 lệnh cuộn đối nghịch nhau: `cur.scrollTop = cur.scrollHeight` (đẩy xuống tận đáy qua khoảng đệm trống dưới `Thinking...`) rồi lập tức gọi `el.scrollIntoView({ block: 'end', behavior: 'instant' })` (kéo ngược trang lên để đáy `latestResp` khớp đáy viewport).
- **Cách sửa:** Viết lại `__codexScrollToBottom(el, force = false)` theo nguyên tắc chỉ cuộn xuống đơn điệu khi chữ ký chiều cao thay đổi (`__codexLastScrollSig`) hoặc `force = true`, và chỉ cộng đúng phần `overflow` (đệm `72px`) khi `elRect.bottom` thực sự tràn khỏi vùng nhìn thấy; bỏ hoàn toàn `scrollIntoView` và gán cứng `scrollTop = scrollHeight`; bật `force = true` ngay trước khi bấm Copy trong `adapter-gemini/src/observer.rs`.

## Chi tiết thay đổi
1. `crates/hub-cdp/src/clipboard.rs`:
   - Thay logic `__codexScrollToBottom(el)` thành `__codexScrollToBottom(el, force = false)`.
   - Giữ đọc `el.offsetHeight` để kích reflow nhẹ trên `WKWebView` ẩn nhưng chỉ xử lý scroller gần nhất của `el` (hoặc `document.scrollingElement || document.documentElement`).
   - Lưu chữ ký `elHeight + ':' + targetScroller.scrollHeight` vào `el.__codexLastScrollSig` để bỏ qua các nhịp poll không đổi chiều cao (không giật lại khi người dùng cuộn lên).
   - Tính `overflow = (elRect.bottom + 72) - viewBottom` và chỉ tăng `targetScroller.scrollTop` khi `overflow > 8` và `nextTop > targetScroller.scrollTop + 2`.
   - Loại bỏ `el.scrollIntoView({ block: 'end', behavior: 'instant' })` và cập nhật unit test `scroll_helper_scrolls_monotonically_without_scroll_into_view`.
2. `crates/adapters/adapter-gemini/src/observer.rs`:
   - Trong `build_copy_click_js_for_baseline`, gọi `__codexScrollToBottom(latestResp, true);` để bảo đảm lộ footer/nút Copy ngay trước khi click.
   - Giữ nguyên `__codexScrollToBottom(latestResp);` (`force = false`) trong `read_dom_status` và các adapter khác.

## Kiểm chứng
- Script Node.js mô phỏng DOM kiểm tra đủ 4 kịch bản: `Thinking...` có bottom spacer 300px, phản hồi dài tăng dần chiều cao, người dùng cuộn lên khi nội dung đứng yên, và `force = true` trước khi Copy.
- Cổng kiểm định Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
