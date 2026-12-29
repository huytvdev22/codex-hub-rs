# 125 — Tác vụ nền `async_exec` Fan-in Continuation, SQLite Persistence & Lỗi ảnh Gemini biến thành `image.png.zip`

## ⚡ TL;DR
- **Triệu chứng:** (1) Khi tác vụ chạy nền (`async_exec`) hoàn tất sau nhiều bước, AI tạo nhiều bubble rời rạc và quên mục tiêu gốc (đồng thời lượt chính đóng giả `[done]` toàn bộ checklist); (2) Đính kèm ảnh PNG trên Gemini Web bị biến thành metadata `image.png.zip` nên Gemini không nhìn thấy ảnh.
- **Nguyên nhân gốc rễ:** (1) `AsyncExecManager` thiếu gom lô Fan-in, thiếu hàng đợi tuần tự per-thread, chỉ lưu RAM, mất `original_goal`/`checklist`/`reasoning_effort`, bị nhận nhầm là Cron (`disable_memory_write: true`) và `finalize_step_timings` đóng `[done]` sớm; (2) `GEMINI_IMAGE_FILE_INPUT` gộp CSV fallback và thiếu loại trừ `:not([webkitdirectory]):not([directory]):not([mozdirectory])`, trong khi `build_data_transfer_attach_js` chọn phần tử cuối cùng trong DOM → trúng folder-picker của Gemini.
- **Cách sửa:** Bổ sung bảng SQLite `async_jobs` (restart chuyển `running → interrupted`), **Fan-in Barrier** + hàng đợi tuần tự per-thread, giữ nguyên mục tiêu gốc/checklist/reasoning effort, tách `is_async_job_turn` khỏi Cron, giữ bước đang chờ chưa `[done]`, cập nhật UI P1 nối liền 1 mạch (`.chat-continuation-divider` + `.chat-inline-async-jobs` + thanh khôi phục), và siết selector/bộ lọc `DataTransfer` loại trừ mọi folder-picker + ưu tiên `accept*="image"`.

## Chi tiết thay đổi
- **Backend P0 + SQLite:** `crates/hub-assistant/src/store.rs`, `async_jobs.rs`, `lib.rs`, `local_tools.rs`, `self_tools.rs`, `crates/hub-protocol/src/assistant_catalog.rs`, `crates/hub-api/src/assistant_chat_routes.rs`, `assets/builtin-skills/codex-hub-guide/SKILL.md`.
- **Gemini Image Upload (`image.png.zip`):** `crates/hub-cdp/src/files.rs`, `crates/adapters/adapter-gemini/src/selectors.rs`, `attachments.rs`, `image.rs`.
- **Desktop P1 UI:** `apps/hub-desktop/src/lib/api.ts`, `i18n.ts`, `components/AssistantChatTab.tsx`, `styles/chat.css`.

## Trạng thái
⏳ Chờ User Test & Confirm
