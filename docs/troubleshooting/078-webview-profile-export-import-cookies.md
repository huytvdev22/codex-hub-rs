# 078 — Hỗ trợ Export / Import cookie Native WebView trong gói `.codexprofiles`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/hub-browser-host`, `crates/hub-api`, `apps/hub-desktop/src-tauri`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Export/Import `.codexprofiles` trước đây chỉ nén thư mục `~/.codex-hub/profiles/<provider>/<id>/` nên với Native WebView (`WKWebView` macOS / `WebView2` Windows) chỉ mang theo `meta.json`, không mang theo phiên đăng nhập (cookie).
- **Nguyên nhân gốc rễ:** Native WebView lưu cookie ở vùng hệ thống riêng (`WKWebsiteDataStore` trên macOS / `%LOCALAPPDATA%` mã hóa DPAPI trên Windows) theo `profile_identifier`, không nằm trong `user-data/` của Chrome CDP; hơn nữa định dạng đĩa của `WKWebView` và `WebView2` không tương thích chéo OS.
- **Cách sửa:** Bổ sung `PortableWebviewCookie` nhúng dưới dạng `webview-cookies/<provider>/<id>.json` bên trong gói ZIP đã mã hóa AES-256-GCM (tương thích ngược bản cũ, không ghi file plaintext ra đĩa khi import), triển khai `export_profile_webview_cookies` / `import_profile_webview_cookies` qua Tauri `WebviewWindow::{cookies, set_cookie}` trong `tokio::task::spawn_blocking` (tránh deadlock WebView2 Windows) kèm `sanitize_portable_cookie` (tránh panic `NSHTTPCookie` macOS khi thiếu `domain`/`path`), và cập nhật API + thông báo trên `SetupPage`.

## Chi tiết thay đổi
- `crates/hub-browser-host/src/bundle.rs`: thêm `PortableWebviewCookie`, `sanitize_portable_cookie`, `export_profiles_bundle_with_cookies`, `import_profiles_bundle_with_cookies`; loại bỏ domain cục bộ (`localhost`, `127.0.0.1`, `::1`, `tauri.localhost`).
- `crates/hub-browser-host/src/host.rs`: thêm 2 default method `export_profile_webview_cookies` / `import_profile_webview_cookies` trên `ManagedBrowserController`.
- `apps/hub-desktop/src-tauri/src/webview_host.rs`: mở cửa sổ WebView ẩn tạm trên `about:blank` gắn đúng `profile_identifier` nếu profile chưa mở tab, đọc/nạp cookie qua `spawn_blocking`, đợi ngắn để flush rồi `destroy()`; chuyển tiếp qua `HybridDesktopHost`.
- `crates/hub-api/src/parity_routes.rs`: mở rộng `ExportProfilesResponse` (`webviewCookieCount`) và `ImportProfilesResponse` (`webviewCookiesImported`), giữ đồng bộ OpenAPI 3.0.3.
- `apps/hub-desktop/src/lib/api.ts` & `SetupPage.tsx`: hiển thị số cookie WebView đã xuất / nhập trong toast.
