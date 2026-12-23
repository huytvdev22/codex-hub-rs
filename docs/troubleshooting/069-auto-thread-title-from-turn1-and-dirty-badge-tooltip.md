# 069 — Tiêu đề cuộc trò chuyện kẹt ở `"Cuộc trò chuyện mới"` & thiếu tooltip badge đỏ cạnh project

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-assistant` (`store.rs`, `lib.rs`), `apps/hub-desktop` (`AssistantChatTab.tsx`)

## ⚡ TL;DR
- **Triệu chứng:** Các đoạn chat mới tạo trên Desktop luôn giữ nguyên tiêu đề `"Cuộc trò chuyện mới"` dù đã gửi tin nhắn Turn 1; con số màu đỏ cạnh tên project (`dailypodcast 19`, `codex-hub-rs 2`…) không có chú thích khi rê chuột.
- **Nguyên nhân gốc rễ:** `POST /admin/assistant/threads` tạo sẵn bản ghi `threads` với tiêu đề `"Cuộc trò chuyện mới"`; sau đó `upsert_thread` (`ON CONFLICT DO UPDATE`) và `append_message` (`ON CONFLICT DO NOTHING`) đều không thay cột `title` khi nó vẫn là placeholder mặc định.
- **Cách sửa:** Thêm `is_default_thread_title`, `derive_thread_title_from_text` và `backfill_default_thread_titles` trong `store.rs` để tự đặt tiêu đề 1 dòng (`<= 60` ký tự + `…`) từ Turn 1 (kể cả backfill các thread cũ khi mở `assistant.db`, bỏ qua prompt nền `silent_user_prompt`); cập nhật tức thì trên UI trong `sendMessage` và bổ sung tooltip `title` giải thích `dirtyCount` (số tệp Git chưa commit).

## Chi tiết thay đổi
1. `crates/hub-assistant/src/store.rs`:
   - Thêm `is_default_thread_title` (kiểm tra bằng `to_lowercase()` Unicode của Rust cho `"cuộc trò chuyện mới"`, `"new conversation"`, `"new chat"` hoặc rỗng) và `derive_thread_title_from_text`.
   - `upsert_thread` và `append_message` tự thay `title` chỉ khi tiêu đề hiện tại đang là placeholder mặc định (không ghi đè Turn 1 ở Turn 2+ hoặc tiêu đề đặt riêng).
   - `backfill_default_thread_titles` chạy idempotent khi mở `assistant.db` để điền lại tiêu đề cho các thread cũ đã có tin nhắn user đầu tiên.
   - Bổ sung unit test `auto_titles_threads_from_turn1_and_backfills_legacy_placeholders`.
2. `crates/hub-assistant/src/lib.rs`:
   - Khi `opts.silent_user_prompt` bật và không có `thread_title_override`, truyền `""` thay vì `prompt` vào `record_thread_with_source` để prompt nền không ghi đè tiêu đề hội thoại.
3. `apps/hub-desktop/src/components/AssistantChatTab.tsx`:
   - Cập nhật tức thì `threads` ở `sendMessage` khi gửi Turn 1 vào thread còn tiêu đề placeholder.
   - Thêm thuộc tính `title` giải thích cho badge `.chat-project-dirty` (`{n} tệp thay đổi Git chưa commit`).
