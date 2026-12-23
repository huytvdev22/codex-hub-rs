# 063 — Mở liên kết ngoài bằng trình duyệt mặc định khi click trong Tauri WebView

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Trello:** Card #15 (`PP0BKYjf`)
> **Phạm vi:** `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Click vào link (`http://`, `https://`, `mailto:`) trong câu trả lời AI hoặc các màn hình khác của Desktop app không mở trình duyệt ngoài và không có phản hồi.
- **Nguyên nhân gốc rễ:** Tauri v2 WebView (WKWebView macOS / WebView2 Windows) chặn `<a target="_blank">` theo mặc định và chưa có endpoint mở URL ngoài qua hệ điều hành.
- **Cách sửa:** Thêm endpoint bảo mật `POST /admin/open-url` (chỉ cho phép `http://`, `https://`, `mailto:`, chặn ký tự điều khiển) mở bằng launcher gốc của OS (`open` / `rundll32` ẩn console / `xdg-open`), export helper `openExternalUrl()` và gắn vào `MarkdownView.tsx`, `PtyTerminalView.tsx` (`WebLinksAddon`) cùng global click interceptor ở `App.tsx`.

## Thay đổi chính
1. **`crates/hub-api/src/polish_routes.rs`, `lib.rs`, `routes.rs`:**
   - Thêm `POST /admin/open-url` (`OpenExternalUrlRequest`, `utoipa::path`, `BearerAuth`).
   - `validate_external_url` chỉ cho phép `http://`, `https://`, `mailto:`, tối đa `4096` ký tự, chặn ký tự điều khiển.
   - Windows dùng `hub_core::silent_command("rundll32")` với `url.dll,FileProtocolHandler` (không chớp console, an toàn với ký tự `&`).
2. **`apps/hub-desktop/src/lib/api.ts`:** Thêm `hubApi.openExternalUrl` và helper `openExternalUrl(url)` có fallback `window.open`.
3. **`MarkdownView.tsx`, `PtyTerminalView.tsx`, `App.tsx`:** Intercept click vào link ngoài và gọi `openExternalUrl`.
