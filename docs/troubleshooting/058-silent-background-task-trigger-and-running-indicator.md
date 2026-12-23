# 058 — Tác vụ nền / lịch tự động lộ prompt thành tin nhắn user & thiếu chỉ báo đang chạy nền

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Card Trello:** `#10` (`Wbn8xV8C`)  
> **Crate / Module:** `hub-assistant` / `hub-api` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Khi `async_exec` hoàn tất hoặc lịch `Cron` chạy tự động, giao diện hiện nguyên prompt kích hoạt (`[KẾT QUẢ TÁC VỤ NỀN ...]`, `[Cron · ...]`) và hàng nghìn ký tự log thô như một bong bóng tin nhắn `user`; đồng thời khi `async_exec` đang chạy ngầm thì UI tắt trạng thái chạy và không hiển thị tác vụ nào đang hoạt động.
- **Nguyên nhân gốc rễ:** `run_text_chat_with_options` luôn ghi `prompt` vào `assistant.db` với `role: "user"` và phát qua SSE `turn_started` (`userMessage`); `AsyncExecManager` chưa phát sự kiện realtime qua `AssistantRealtimeEvent` cũng như chưa có REST API liệt kê/hủy job đang chạy.
- **Cách sửa:** Bổ sung `silent_user_prompt`, `thread_title_override`, `initial_focus` cho `AssistantChatOptions` (áp dụng trong `async_jobs.rs` và `scheduler.rs`, đồng thời chờ tối đa 30s tránh tranh chấp `active_turns` và kế thừa `workspace_override` cho Cron); phát `AsyncJobUpdated` + REST API `GET /admin/assistant/async-jobs` & `POST /admin/assistant/async-jobs/{job_id}/cancel` kèm `asyncJobs` trong SSE `snapshot`; hiển thị panel tác vụ nền đang chạy có icon xoay xoay (`Loader2` + nút **Dừng**), spinner ở sidebar/project thu gọn, pill nhảy nhanh ở header và badge nguồn `Tác vụ nền`/`Lịch tự động` trên phản hồi.

## Chi tiết thay đổi
- `crates/hub-assistant/src/lib.rs`: Thêm `silent_user_prompt`, `thread_title_override`, `initial_focus` vào `AssistantChatOptions`; thêm `focus` vào `AssistantRealtimeEvent::TurnStarted` và biến thể `AssistantRealtimeEvent::AsyncJobUpdated`; thêm `list_active_async_jobs()` & `is_thread_turn_active()`.
- `crates/hub-assistant/src/async_jobs.rs`: Thêm `with_realtime()`, `list_running()`, `emit_update()` khi `start_job`/`cancel`/kết thúc; callback chờ thread rảnh (tối đa 30s) rồi gọi với `silent_user_prompt: true` và `initial_focus`.
- `crates/hub-assistant/src/scheduler.rs`: `execute_schedule_job` truyền `silent_user_prompt: true`, `thread_title_override: Some(&job.title)`, `initial_focus`, và kế thừa `workspace_override` khi trả về thread gốc.
- `crates/hub-api/src/assistant_chat_routes.rs`, `lib.rs`, `routes.rs`: Thêm `GET /admin/assistant/async-jobs`, `POST /admin/assistant/async-jobs/{job_id}/cancel` (OpenAPI 3.0.3 đầy đủ), bổ sung `asyncJobs` vào SSE `snapshot`, `focus` vào `turn_started`, và event `async_job_updated`.
- `apps/hub-desktop/src/lib/api.ts`, `i18n.ts`, `components/AssistantChatTab.tsx`, `styles/chat.css`: Hiển thị tường minh danh sách tác vụ đang chạy nền trên khung composer kèm icon xoay xoay, đồng hồ sống, nút **Dừng**; spinner trên dòng thread và project thu gọn; pill ở header cho job chạy ở thread khác; badge nguồn `Tác vụ nền` / `Lịch tự động`.
