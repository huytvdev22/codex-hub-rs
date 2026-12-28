# 118 — Gemini Image Studio ("Hình ảnh") không xác nhận gửi làm treo 180s & lỗi `SecurityError` trích xuất ảnh cross-origin trên WebView

> **Trạng thái:** ✅ Đã Confirm  
> **Crate:** `adapter-gemini`, `hub-cdp`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Khi gọi `media_generate_image` (qua `hub_media` trên `WKWebView`), `gemini/huytvbackup1` mở giao diện **Image Studio ("Hình ảnh")** mới, đã điền đủ prompt và nút tròn xanh `↑` đã bật nhưng vẫn treo đúng `183.4s` (`hard_timeout = 180s`); sau khi sửa submit xong, `huytvbackup1` sinh xong ảnh trong `26.04s` nhưng fail `HTTP 502` với `SecurityError: The operation is insecure.`.
- **Nguyên nhân gốc rễ:** (1) `image.rs` gọi `submit_prompt` kiểu fire-and-forget không xác nhận post-condition (`click_selector` dùng `document.querySelector` dễ trúng nút gửi ẩn; `press_enter_once` bị `WKWebView`/Lexical bỏ qua) và `GEMINI_SEND_BUTTON` thiếu selector React Base UI (`data-testid="send-button"`) + nhãn EN/VI mới; (2) ảnh trả về trên `huytvbackup1` nằm ở origin cross-origin (`*.googleusercontent.com`), `WKWebView` chặn CORS `fetch(src, { credentials: 'include' })` và taint canvas khiến `canvas.toDataURL()` ném `SecurityError`.
- **Cách sửa:** Thay `submit_prompt` bằng `submit_image_prompt` có xác nhận post-condition (lọc nút đang hiển thị + scoped composer fallback cho nút `↑`, fallback DOM `.click()` → `Enter`, fail-fast 15s kèm `nearbyButtons`), đồng thời thêm `cookie_header_for_url` trên `NativeWebviewPage`/`CdpPageSession` và fallback `download_remote_image_with_session_cookies` ở tầng Rust kèm allowlist host Google (tối đa 5 redirect hop).

## Chi tiết thay đổi
1. **`crates/adapters/adapter-gemini/src/selectors.rs`:**
   - Mở rộng `GEMINI_SEND_BUTTON`: bổ sung `button[data-testid="send-button"]` và các nhãn EN/VI (`Send`, `Gửi`, `Submit`, `Generate`, `Generate image`, `Create image`, `Tạo hình ảnh`, `Tạo`), loại trừ tường minh `feedback` / `phản hồi` / `regenerate` / `Stop` / `Ngừng`.
   - Thêm `GEMINI_GENERATION_PENDING` nhận diện trạng thái đang sinh ảnh/phản hồi.
2. **`crates/adapters/adapter-gemini/src/image.rs` & `Cargo.toml`:**
   - Thêm `submit_image_prompt` (timeout 15s): ưu tiên `GEMINI_SEND_BUTTON` đang hiển thị, fallback scoped trong container của composer để tìm nút tròn `↑`, chuỗi click an toàn (`dispatch_mouse_event` → DOM `.click()` → `Enter`), xác nhận post-condition chống gửi đúp và fail-fast kèm `nearbyButtons`.
   - Lọc ảnh HTTP(S) placeholder quá nhỏ (`< 64px`, giữ tương thích `data:` nhỏ của mock test) và bắt sớm phản hồi từ chối bằng chữ (`response_text`).
   - Thêm `reqwest.workspace = true`; trong `poll_js` thử `fetch(credentials: 'include')` → `fetch(credentials: 'omit')` → `canvas.toDataURL` → trả `{ state: 'remote_url', src, width, height }` nếu `http(s)://`.
   - Thêm `is_allowed_gemini_image_url` (chỉ allowlist `*.googleusercontent.com`, `*.google.com`, `*.gstatic.com`, `*.ggpht.com`, và `127.0.0.1`/`localhost` cho test) + `download_remote_image_with_session_cookies` (tối đa 5 redirect hop, kiểm tra allowlist mọi hop, header `Cookie` cô lập theo URL, chặn HTML login page / empty payload, nhận diện MIME).
3. **`crates/hub-cdp/src/webview_bridge.rs`, `crates/hub-cdp/src/session.rs`, `apps/hub-desktop/src-tauri/src/webview_host.rs`:**
   - Thêm phương thức `cookie_header_for_url` (WebView qua `win.cookies()` lọc RFC 6265 domain/path/secure; CDP qua `Network.getCookies`).
   - Không ghi log giá trị cookie.
4. **`crates/adapters/adapter-gemini/src/lib.rs`:**
   - Xóa hàm chết `submit_prompt`.
   - Thêm 3 live-mock test: `live_mock_gemini_image_studio_vi_ui_and_hidden_send_button`, `live_mock_gemini_image_submit_fails_fast_when_unconfirmed`, `live_mock_gemini_image_cross_origin_remote_url_fallback`.

## Kết quả kiểm thử thực tế (`hub-desktop` release)
- `POST /v1/images/generations` trên `huytv8895` (prompt thủy mặc nhiều dòng): **`HTTP 200`** sau **`17.54s`**, PNG **`1,790,846` bytes** (`89504e470d0a1a0a...`).
- `POST /v1/images/generations` đích danh `profile_id: "huytvbackup1"` (prompt thủy mặc nhiều dòng, `aspect_ratio: "16:9"`): **`HTTP 200`** sau **`37.48s`**, WebP **`1,142,386` bytes** (`524946466a6e110057454250`).
