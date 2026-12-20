# 006 — Chrome rơi về 0 tab (`json/list == []`), `<defunct>` và `gemini/auto` `504` không rõ nguyên nhân

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-browser-host`, `hub-cdp`, `adapter-gemini`, `hub-core`, `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** `POST /v1/responses` (`gemini/auto`) báo `HTTP 504` sau `12s` *"Không tìm thấy khung nhập liệu Gemini Web"*, Chrome chỉ còn renderer `50.7 MB`, sinh 1 tiến trình `<defunct>` và `GET /json/list` trả `[]`.
- **Nguyên nhân gốc rễ:** `close_idle_targets_on_profile` và `release_surface` đóng tab duy nhất còn lại của Chrome macOS `--headless=new` trước khi tạo tab mới; `CdpPageSession::navigate` thoát sớm khi còn ở `about:blank`; `wait_for_composer` không phát hiện sớm trang `google.com/sorry` (*unusual traffic/CAPTCHA*).
- **Cách sửa:** Thêm `close_target_preserving_window` (giữ `>= 1` tab `about:blank`), đảo thứ tự tạo tab mới trước khi đóng tab idle, tự restart Chrome nếu `count_page_targets == 0`, sửa `navigate` chờ rời `about:blank`, và thêm `detect_gemini_unusual_traffic` + log `url`/`title`/`readyState` trong `wait_for_composer`.

## Số đo kiểm chứng thực tế trên bản `release` (`hub-desktop`)
- `UPDATER_SETTINGS`: `repo = "huytvdev22/codex-hub-rs"` ✅
- `HOT_SAMPLE` (`activeTurns: 1`): `targets = ["page:https://gemini.google.com/app", "browser_ui:chrome://omnibox-popup.top-chrome/"]`, **`defunct: 0`**, tổng RAM **`726 MB`**.
- Giữa lượt 1 và lượt 2 (`AFTER_T1_TARGETS` / `AFTER_T2_TARGETS`): `["page:about:blank", "browser_ui:chrome://omnibox-popup.top-chrome/"]`, **`defunct: 0`**, tổng RAM **`762–766 MB`**.
- `TURN_1` (`3,331ms`) & `TURN_2` (`2,563ms`): phát hiện sớm và báo rõ `HTTP 502` — *"Google tạm chặn truy cập (unusual traffic/CAPTCHA) tại `https://www.google.com/sorry/index?...`"* (thay vì treo mù `12s`). **Không giải/bypass CAPTCHA** — cần người dùng tự mở chế độ `Headed` (`Show Browser` / `Sign in`) để xác minh hoặc đổi mạng/IP trước khi test lại `HTTP 200`.
- Sau `POST /admin/shutdown`: `FINAL_PS_COUNT: 0` (sạch 100% tiến trình).
