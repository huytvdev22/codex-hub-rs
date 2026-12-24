# 081 — Sửa lỗi gửi trượt Gemini (`rp_819846e2`), lưu bền đoạn chat qua restart & khôi phục ngữ cảnh (inline / `.txt`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `hub-core`, `hub-api`, `hub-protocol`, `hub-turn-engine`, `hub-assistant`, `adapter-gemini`, `adapter-chatgpt`, `adapter-claude`, `adapter-duck-ai`, `adapter-ai-studio`

## ⚡ TL;DR
- **Triệu chứng:** Gemini Web báo `Không thể xác nhận prompt đã gửi` dù nút Send bật (`clickAttempted=true, enterFallback=false, composerLen=8833`); tắt hẳn app rồi bật lại khiến mọi provider mở đoạn chat mới và mất toàn bộ ngữ cảnh cũ.
- **Nguyên nhân gốc rễ:** (1) `submit_text_prompt` chỉ chạy fallback `Enter`/DOM click khi `click_selector` ném `Err`; (2) `ConversationRegistry` chỉ lưu in-memory nên mất `remote_conversation_id` khi restart (và mất ID khi `ProtocolError` hết retry); (3) `hub-assistant` không nạp `prior_history` từ SQLite và `AssistantPromptCompiler` chưa đóng gói lịch sử dài thành `conversation-history.txt`.
- **Cách sửa:** Tách fallback DOM visible `.click()` → focus + `Enter` chạy khi chưa thấy xác nhận gửi; lưu bền `conversations.json` (`0600`, LRU 500), thêm `HubError::ConversationNotFound` để phát hiện redirect mất chat trên Gemini/ChatGPT/Claude/AI Studio và tự phục hồi kèm ngữ cảnh inline hoặc tệp `conversation-history.txt`.

## Chi tiết thay đổi
1. **`adapter-gemini/src/lib.rs` & `attachments.rs`:**
   - Thêm helper `click_visible_send_button_dom` lọc nút Send đang hiển thị (`isVisible`).
   - Trong `submit_text_prompt`, nếu sau click vẫn `!stop_visible && composer_len > 0 && net_seen == 0 && !send_disabled`, tự fallback tối đa 1 lần sang DOM `.click()` rồi `focus_selector` + `press_enter_once` (mỗi bước cách 900ms, hoặc chạy ngay khi `click_selector` lỗi).
   - Cập nhật `read_upload_settlement_snapshot` ưu tiên nút Send đang hiển thị.
   - Bổ sung kiểm tra URL sau khi khôi phục hội thoại; nếu bị redirect về trang mới thì trả `HubError::ConversationNotFound`.
2. **Đồng bộ adapter khác:**
   - `adapter-chatgpt` & `adapter-claude`: phát hiện redirect mất chat cũ sau `wait_for_existing_conversation_hydrated` và trả `HubError::ConversationNotFound`.
   - `adapter-duck-ai`: bắt buộc điều hướng về trang chủ khi `existing_conversation_id` là `None` mà URL hiện tại còn `chatID`.
   - `adapter-ai-studio`: bổ sung `parse_ai_studio_conversation_id` / `build_ai_studio_conversation_url` để lưu và mở lại đúng `/prompts/<id>` (trừ `new_chat`), đồng thời báo `ConversationNotFound` nếu bị redirect.
3. **`hub-protocol` (`prompt.rs`, `assistant_prompt.rs`):**
   - Tái sử dụng `package_prior_history` (mở rộng `handoff_banner`) cho `AssistantPromptCompiler`.
   - Khi mở chat mới/khôi phục có `prior_history`: ngắn (`<= 16_000` ký tự) nhúng inline, dài hơn và provider hỗ trợ `.txt` thì đính kèm `conversation-history.txt` kèm pointer + fallback; provider không hỗ trợ `.txt` thì rút gọn inline.
4. **`hub-turn-engine` (`conversation.rs`, `engine.rs`):**
   - Lưu bền `ConversationRegistry` ra `~/.codex-hub/conversations.json` (atomic `0600`, LRU 500 mục) và nạp lại khi khởi động.
   - Lưu `remote_conversation_id` kể cả khi `ProtocolError` hết retry.
   - Thêm `profile_id` vào `assistant_session_key`.
   - Tự bắt `HubError::ConversationNotFound` 1 lần để xóa ID cũ, reset snapshot và biên dịch lại prompt với ngữ cảnh cũ.
5. **`hub-assistant/src/lib.rs`:**
   - Nạp `prior_history` từ SQLite (`list_messages`, tối đa 200 tin `user`/`assistant` khác rỗng) **trước** khi lưu tin nhắn user hiện tại.
   - Dọn `clear_conversation` khi xóa thread.
