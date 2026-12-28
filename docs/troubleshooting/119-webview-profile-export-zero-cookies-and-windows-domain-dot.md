# 119 — Export/Import profile `.codexprofiles` mất phiên đăng nhập khi chuyển macOS → Windows

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/hub-browser-host`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Export `.codexprofiles` trên macOS rồi import sang máy Windows thành công (ra đủ profile ID) nhưng bấm `Show Browser` phải đăng nhập lại toàn bộ.
- **Nguyên nhân gốc rễ:** (1) `WKWebsiteDataStore` trên macOS trả `0 cookie` khi chỉ mở cửa sổ `about:blank` ẩn lúc export; (2) crate `cookie-0.18` tự `strip_prefix(".")` làm mất dấu `.` đầu domain (`.google.com` → `google.com`, `.chatgpt.com` → `chatgpt.com`, `.claude.ai` → `claude.ai`); (3) bug `wry` macOS gán `SameSite=None` cho cả cookie không `Secure` khiến Chromium/WebView2 từ chối; (4) `win.set_cookie()` của `tauri-runtime-wry` chạy fire-and-forget không barrier đồng bộ và đóng `temp_win.destroy()` quá sớm trước khi SQLite `Network/Cookies` kịp flush.
- **Cách sửa:** Thêm parser thuần Rust `binary_cookies.rs` đọc trực tiếp `Cookies.binarycookies` trên macOS (kèm gộp cookie mới từ tab đang mở mà vẫn giữ `.domain` và `SameSite`), thêm chốt `sanitize_portable_cookie` chặn `SameSite=None` không `Secure`, bù tiền tố `.` trong `portable_cookie_to_tauri`, và chuyển Windows sang gọi trực tiếp `ICoreWebView2CookieManager` (giữ nguyên `.domain`, đặt fallback `Expires` cho session cookie, barrier `GetCookies` trên Mojo pipe, tăng thời gian chờ flush trước `destroy()`).

## Chi tiết thay đổi
- `crates/hub-browser-host/src/binary_cookies.rs` (mới) & `lib.rs`: parser thuần Rust cho Apple `Cookies.binarycookies` (kiểm tra bounds an toàn, không dùng `.unwrap()`), giữ nguyên dấu `.` đầu domain, giải mã `secure`/`http_only`/`same_site` và lọc cookie hết hạn hoặc domain cục bộ; kèm unit test đa trang.
- `crates/hub-browser-host/src/bundle.rs`: cập nhật `sanitize_portable_cookie` tự hạ `SameSite=None` khi `secure == false` về `None` để Chromium/WebView2 không từ chối cookie; kèm unit test.
- `apps/hub-desktop/src-tauri/Cargo.toml`: thêm phụ thuộc Windows-only `webview2-com = "0.39"` và `windows-core = "0.62"` (khớp đúng version khóa sẵn của `tauri 2.13.1` & `wry 0.58.2`).
- `apps/hub-desktop/src-tauri/src/webview_host.rs`:
  - Thêm `webview_profile_uuid_string`, `extract_plist_string_value`, `resolve_macos_webkit_cookie_file` và `merge_disk_and_live_cookies`.
  - macOS export đọc trực tiếp `Cookies.binarycookies` trên đĩa (không mở cửa sổ `about:blank` mới khi đã có dữ liệu đĩa) và gộp với cookie live nếu tab đang mở.
  - Sửa `portable_cookie_to_tauri` bù dấu `.` kép (`..example.com`) để `cookie::Cookie::domain()` giữ nguyên `.example.com`; `tauri_cookie_to_portable` không phát `SameSite=None` nếu `!secure`.
  - Windows export/import gọi trực tiếp `ICoreWebView2CookieManager` qua `win.with_webview` + `mpsc::channel` (giữ dấu `.` đầu domain, fallback `Expires` +30 ngày cho session cookie khi import, barrier `GetCookies` đồng bộ Mojo pipe).
  - Tăng thời gian flush sau import trước khi `temp_win.destroy()` (`800ms` Windows, `450ms` macOS) và thêm barrier `win.cookies()` cho nhánh non-Windows.
