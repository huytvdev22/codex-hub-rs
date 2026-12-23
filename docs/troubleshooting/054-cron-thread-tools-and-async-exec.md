# 054 — Nâng cấp `cronjob_manage` gửi về thread gốc, sửa `read_file` trong Cron, thêm `preCommand` và `async_exec`

## ⚡ TL;DR
- **Triệu chứng:** Cron job tự tách sang thread `CRON` riêng thay vì trả về luồng Desktop gốc; trong phiên Cron (`allow_exec = false`) AI báo không có `read_file`; `preScript` chỉ nhận `.mjs` và tác vụ nền chạy dài thiếu callback đánh thức ngay khi hoàn tất.
- **Nguyên nhân gốc rễ:** `execute_schedule_job` hardcode `cron:<id>`, `cronjob_manage` khóa cứng `allow_exec = false` và thiếu `targetThreadId`/`preCommand`, `build_assistant_protocol_with_capabilities` rơi nhầm vào nhánh mô tả MCP-only dù có `read_file`, và chưa có công cụ `async_exec`.
- **Cách sửa:** Bổ sung `targetThreadId`/`replyToCurrentThread`/`preCommand`/`allowExec` (an toàn theo phiên) cho `cronjob_manage` & API/UI, tách nhánh mô tả `has_read_file` trong `assistant_templates.rs`, và thêm `crates/hub-assistant/src/async_jobs.rs` (`async_exec`: `start`/`list`/`status`/`cancel` + callback tự đánh thức đúng `thread_id`).

## Trạng thái
⏳ Chờ User Test & Confirm
