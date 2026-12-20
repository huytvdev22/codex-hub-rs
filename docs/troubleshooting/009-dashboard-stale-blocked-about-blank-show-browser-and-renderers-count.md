# 009 — Dashboard báo giả `blocked` lệch với Setup, `Show Browser` mở `about:blank` và `Renderers` hiển thị `0 / 0 / 0`

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / UI:** `hub-browser-host`, `hub-turn-engine`, `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Dashboard báo `gemini/main blocked` (dù đang chạy turn thật bình thường) còn màn Setup báo `Ready`; bấm `Show Browser` bật ra cửa sổ Chrome đen `about:blank`; chỉ số `Renderers / Heavy / Ext` trên macOS hiển thị `0 / 0 / 0`.
- **Nguyên nhân gốc rễ:** `limits-state.json` giữ bản ghi `unusual traffic` cũ từ `/usage` không có TTL và không tự xóa khi turn thành công, trong khi `admin_list_profiles` không kiểm tra `is_unusual_traffic_summary` như Dashboard; `set_window_mode(Headed)` và `spawn_chrome_with_cdp` khởi chạy cứng `"about:blank"`; bộ đếm `sysinfo` chỉ khớp `--type=renderer` trong `cmdline` (macOS đổi tên helper thành `Google Chrome Helper (Aperitif Renderer)` / không nạp đủ `cmd`).
- **Cách sửa:** Thêm TTL `30m` + kiểm tra `last_used_at_ms > checked_at_ms` qua `is_active_blocked_record`, tự gọi `clear_blocked_if_present` & `touch_last_used` khi turn thành công (và `record_blocked` khi bị chặn thật); hợp nhất logic trạng thái vào `resolve_effective_profile_status` dùng chung cho cả Setup & Dashboard (+ hiển thị badge đỏ `Blocked / CAPTCHA` trên `SetupPage`); cho `Show Browser` (`Headed`) mở thẳng URL mặc định của provider thay vì `about:blank`; làm mới `sysinfo` với `ProcessRefreshKind` đầy đủ và khớp `renderer`/`extension` theo cả `cmdline`, `name` lẫn `exe`.

## Kiểm định
- Unit test `expires_stale_blocked_records_and_clears_on_success` (`hub-browser-host`).
- Integration test `setup_and_dashboard_share_effective_blocked_status_with_ttl` (`hub-api`).
- Build & kiểm định `fmt`, `clippy -D warnings`, `cargo test --workspace`, `npm run build`, và `hub-desktop` release build.
