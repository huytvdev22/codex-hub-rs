# `030` — Phiên `Headed` bị tự hạ cấp về `HeadlessNew` và thiếu Cloudflare fail-fast trên `adapter-claude`

## ⚡ TL;DR
- **Triệu chứng:** Khi người dùng bật `showBrowserDuringTurns` hoặc bấm **Show Browser** (`Headed`) để tự xác minh Cloudflare bằng tay, đến turn/refresh tiếp theo Chrome vẫn bị kill và mở lại `--headless=new` khiến dính chặn lại ngay; `adapter-claude` chậm fail-fast khi gặp màn hình Cloudflare (`Just a moment...` / `Stuck looping?`) và `check_usage_limit` của ChatGPT/Claude có thể đọc nhầm `about:blank` báo giả `"Bình thường"`.
- **Nguyên nhân gốc rễ:** `apps/hub-desktop/src-tauri/src/lib.rs` hardcode `BrowserWindowMode::HeadlessNew`, `admin_update_settings` không hot-reload mode vào `WebTurnEngine`, `ManagedChromeHost::ensure_profile_process` chỉ tái sử dụng khi `proc.mode == mode` (không có `prefer_headed` bền vững), còn `adapter-claude` mới check selector DOM cũ và trả `AuthRequired` thay vì `SafeguardBlocked`.
- **Cách sửa:** Lưu bền vững `prefer_headed` trong `ProfileMeta` và bảo vệ tiến trình `Headed` đang sống ở `ManagedChromeHost` (chỉ hạ cấp khi `strict_mode = true` lúc user bấm Ẩn Browser); nối động `show_browser_during_turns` qua `AtomicBool` ở `WebTurnEngine` (startup + hot-reload từ `/admin/settings` + CLI); đồng bộ `detect_claude_cloudflare_challenge` / `wait_for_composer` trả `SafeguardBlocked` và điều hướng đúng URL trong `check_usage_limit` cho cả Claude & ChatGPT, đồng thời ghi `LimitStatus::Blocked` khi `refresh_limits_with_options` gặp chặn.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `hub-browser-host`, `hub-turn-engine`, `hub-api`, `hub-cli`, `adapter-claude`, `adapter-chatgpt`, `apps/hub-desktop`

## Ghi chú
- Giải pháp này **không** thực hiện bất kỳ cơ chế vượt/né/giả mạo Cloudflare Turnstile nào; chỉ bảo toàn cửa sổ `Headed` thật mà người dùng chủ động mở để tự xác minh và dừng fail-fast sạch sẽ khi gặp màn hình chặn.
- Đã gỡ 5 cờ cắt mạng nền thừa trong `spawn_chrome_with_cdp` (`--disable-component-extensions-with-background-pages`, `--disable-background-networking`, `--disable-domain-reliability`, `--disable-client-side-phishing-detection`, `--no-pings`) để giữ môi trường Chrome sát với phiên bình thường hơn.
