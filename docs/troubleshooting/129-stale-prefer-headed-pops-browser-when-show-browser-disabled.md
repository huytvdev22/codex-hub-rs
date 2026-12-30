# 129 — Cửa sổ trình duyệt vẫn thỉnh thoảng tự bật dù đã tắt `Hiện cửa sổ trình duyệt khi đang chạy lượt`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/hub-browser-host`, `crates/hub-api`, `crates/hub-assistant`, `crates/hub-cli`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Dù đã tắt công tắc **Hiện cửa sổ trình duyệt khi đang chạy lượt** (`showBrowserDuringTurns: false`), khi gửi tin nhắn thỉnh thoảng cửa sổ WebView vẫn tự bật lên (trên máy thật bị dính ở `gemini/huytvbackup1` và `m365-copilot/huytv`).
- **Nguyên nhân gốc rễ:** Một số profile còn dính cờ `preferHeaded: true` trong `meta.json` từ lần bấm **Show Browser** hoặc tự mở xác minh CAPTCHA trước đó. Khi Load Balancer xoay trúng profile đó, `TauriWebviewHost::acquire_surface` (`req.mode == Headed || meta.prefer_headed`) ép mở cửa sổ lên. Cờ này bị dính vĩnh viễn vì lúc tắt `showBrowserDuringTurns = false` và lúc khởi động lại app đều chưa dọn `prefer_headed`.
- **Cách sửa:** Thêm `ProfileStore::clear_all_prefer_headed()` (kèm unit test) và đồng bộ xuyên suốt cả 3 entrypoint: (1) dọn cờ khi khởi động `hub-desktop` và `hub-cli` nếu không bật `showBrowserDuringTurns`/`--headed`; (2) khi gạt tắt `showBrowserDuringTurns = false` qua `PUT /admin/settings`, tự hạ `set_window_mode(..., HeadlessNew)` để ẩn mọi cửa sổ đang `Headed` và xóa sạch cờ trên đĩa; (3) gọi `clear_all_prefer_headed()` trong `hub_control(update_settings)`. Vẫn giữ nguyên hành vi fix `030` trong cùng phiên khi user chủ động bấm **Show Browser**.

## Chi tiết thay đổi
- `crates/hub-browser-host/src/profile.rs`: thêm `ProfileStore::clear_all_prefer_headed` (kèm unit test).
- `apps/hub-desktop/src-tauri/src/lib.rs`, `crates/hub-cli/src/main.rs`: dọn cờ `prefer_headed` cũ khi khởi động với `show_browser_during_turns == false`.
- `crates/hub-api/src/admin_extra.rs`: hạ cửa sổ đang `Headed` về `HeadlessNew` và gọi `clear_all_prefer_headed` khi tắt `showBrowserDuringTurns`.
- `crates/hub-assistant/src/self_tools.rs`: gọi `clear_all_prefer_headed` khi tắt `showBrowserDuringTurns` qua `hub_control`.
