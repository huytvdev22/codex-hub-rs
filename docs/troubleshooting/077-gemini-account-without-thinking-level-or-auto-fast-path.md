# 077 — Tối ưu fast-path 0-click & bỏ chờ thừa trên tài khoản Gemini không có `Thinking level` hoặc `Auto`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/adapters/adapter-gemini/src/capability.rs`

## ⚡ TL;DR
- **Triệu chứng:** Trên các tài khoản Gemini Pro chỉ có `Helium` / `Neon` (không có mục `Auto` và không có submenu `Thinking level`), khi dùng lẫn với tài khoản có `Thinking level` hoặc gọi `gemini/auto`, mỗi lượt vẫn tốn thêm ~0.5–1.5s do trượt fast-path 0-click, mở lại Mode Picker lần 2 sau khi đổi model, hoặc chờ hết `1500ms` tìm `Auto`.
- **Nguyên nhân gốc rễ:** `wait_for_model_item_state` luôn poll đến hết timeout khi không tìm thấy mục khớp dù menu đã render đủ `>= 2` item; `find_model_item_state` không đọc kèm trạng thái `hasThinkingTrigger` nên `ensure_capability` mở lại menu lần 2 để dò `Thinking level`; và không ghi nhớ theo `(profile_id, model_slug)` những tài khoản/model đã xác nhận không có submenu `Thinking level`.
- **Cách sửa:** Mở rộng `build_model_item_probe_js` trả thêm `itemCount` và `hasThinkingTrigger`; dừng chờ sớm khi `is_auto` mà menu đã ổn định `>= 2` item không có `Auto`; chuyển `try_select_thinking_level` sang enum `ThinkingSelectOutcome` (`Selected` / `TriggerMissing` / `Failed`) để bỏ mở lại menu lần 2 khi rời từ model non-auto và cache `NO_THINKING_LEVEL_CACHE` (TTL 30 phút) theo `(profile_id, clean_slug)` để lượt sau đạt fast-path 0-click.

## Chi tiết kiểm chứng
- An toàn với tài khoản có `Thinking level`: không skip mở lại menu khi rời từ `Auto` (`current_is_auto == true`); không ghi cache khi `ThinkingSelectOutcome::Failed`; tự xóa cache khi UI hiển thị mức effort hoặc chọn `ThinkingSelectOutcome::Selected`.
- Unit tests mới trong `crates/adapters/adapter-gemini/src/capability.rs`:
  - `stops_waiting_early_when_auto_absent_from_populated_menu`
  - `skips_reopen_for_thinking_only_when_current_model_is_non_auto`
  - `caches_missing_thinking_level_per_profile_and_model`
  - `model_item_probe_js_reports_item_count_and_thinking_trigger`
