# `016` — Fail-fast trạng thái `blocked` khi ChatGPT gặp màn hình Cloudflare

## ⚡ TL;DR
- **Triệu chứng:** Khi `chatgpt.com` hiển thị màn hình xác minh Cloudflare (`Just a moment...`, `Verify you are human`, hoặc `Stuck looping?`), `adapter-chatgpt` chờ hết timeout 15s rồi báo lỗi auth/retryable thay vì dừng sớm, và `check_usage_limit` có thể báo giả `"Bình thường"`.
- **Nguyên nhân gốc rễ:** `check_cloudflare` trước đây chỉ kiểm tra selector DOM cũ mà bỏ sót title/URL/text marker (`Just a moment...`, `Stuck looping?`, `__cf_chl_`), đồng thời trả `HubError::AuthRequired` thay vì `HubError::SafeguardBlocked` và không chạy bên trong vòng chờ composer lẫn `check_usage_limit`.
- **Cách sửa:** Bổ sung `detect_chatgpt_cloudflare_challenge` + `read_chatgpt_page_diag`, chuyển sang trả `HubError::SafeguardBlocked` (`retryable: false`, tự ghi nhận `blocked` trên Dashboard/Setup), kiểm tra fail-fast mỗi 1s trong `wait_for_composer` và đầu `check_usage_limit`, đồng thời mở rộng `is_unusual_traffic_summary` ở `hub-browser-host`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `adapter-chatgpt`, `hub-browser-host`

## Ghi chú
- Giải pháp này **không** thực hiện bất kỳ cơ chế né/giả mạo/vượt qua Cloudflare Turnstile nào; chỉ dừng ngay sạch sẽ để người dùng nắm đúng trạng thái profile và tránh treo/retry lặp.
