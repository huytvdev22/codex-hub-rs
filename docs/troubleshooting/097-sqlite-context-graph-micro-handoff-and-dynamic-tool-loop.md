# 097 — SQLite Context Graph nhẹ, Micro-Handoff 2 tầng, vá lỗi chuyển đổi khứ hồi Provider & vòng lặp Tool động

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `hub-core`, `hub-protocol`, `hub-turn-engine`, `hub-assistant`, `hub-api`, `hub-cli`, `adapter-m365`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Chuyển đổi khứ hồi `ChatGPT → Claude → ChatGPT` trên cùng thread làm mất `FirstHandshake` & lịch sử; Fork/đổi provider mất dấu `tool_summary` và tệp đã sửa; đính kèm `conversation-history.txt` chậm/dễ cắt đầu trên Assistant; `M365CopilotAdapter` gõ nối vào đoạn chat cũ; vòng lặp `40` bước cắt non các tác vụ dài có tiến triển thật.
- **Nguyên nhân gốc rễ:** (1) `forced_new_chat` trong `engine.rs` không xét `switched_from_provider.is_some()` và `assistant_sessions` giữ snapshot cũ trong RAM; (2) `assistant.db` lưu phẳng, chưa có bảng cạnh đồ thị `context_edges` hay phả hệ Fork; (3) `load_thread_prior_history` bỏ qua `tool_summary`/`attachments` và `hub-assistant` không nối lịch sử bước trong lượt; (4) `M365CopilotAdapter` luôn trả `conversation_id: None` và không reload `/chat`; (5) `MAX_ASSISTANT_TOOL_STEPS = 40` là giới hạn cứng không dựa trên tiến triển.
- **Cách sửa:** Nâng cấp `assistant.db` với cột phả hệ Fork + bảng đồ thị `context_edges` và mở rộng `session_search` (`file_path`, `before_message_id`, `tool_summary`, xuyên nhánh cha); chuyển handoff Assistant sang mô hình **Micro-Handoff Hot Tail + On-Demand `session_search`** (bỏ `.txt` khi có `session_search`, giữ nguyên `.txt` cho Codex CLI); vá cả 4 lỗi nền (`forced_new_chat`, bind provider khi Fork, `m365_surface_<id>`, cờ `experimental_fresh_conversation_per_turn`); bỏ trần cứng 40 bước thay bằng vòng lặp động (`250` bảo hiểm cho tương tác / `35` cho cron), cầu dao chống lặp (`consecutive_failed_batches >= 6` hoặc `stagnant_edit_fail_cycles >= 6`) và cuốn chiếu DOM mỗi 45 bước.

## Chi tiết thay đổi chính
1. **`hub-assistant` (`store.rs`, `learning_tools.rs`, `lib.rs`):**
   - Migration bảng `threads` thêm `parent_thread_id`, `forked_from_message_id`, `forked_from_model` và tạo bảng `context_edges` (`FORKED_FROM`, `REFERENCED_THREAD`, `READ_FILE`, `MODIFIED_FILE`, `RAN_CMD`, `TOOL_ERROR`, `SUPERSEDES`).
   - `fork_thread` sao chép `context_edges` thuộc phạm vi tin nhắn đã copy và ghi cạnh `FORKED_FROM`.
   - `session_search` hỗ trợ truy vết đồ thị qua `file_path`, đọc lùi qua `before_message_id`, kèm tóm tắt `tool_summary`/`attachments` và tự động tra cứu xuyên lên nhánh cha (`include_lineage: true`).
   - Vòng lặp tool động: `MAX_CRON_ASSISTANT_TOOL_STEPS = 35`, `MAX_INTERACTIVE_SAFETY_STEPS = 250`, cầu dao chống lặp `6` lô lỗi/chu kỳ dậm chân tại chỗ (cảnh báo từ vòng 4), cuốn chiếu DOM mỗi `45` bước và nối `prior_history` từng bước trong lượt.
2. **`hub-core` & `hub-protocol` (`canonical.rs`, `assistant_prompt.rs`, `assistant_catalog.rs`):**
   - Thêm `handoff_context_summary` trên `NormalizedCodexRequest`.
   - Khi có tool `session_search`, `AssistantPromptCompiler` dùng `build_assistant_micro_handoff` (không tạo `conversation-history.txt`), giữ mục tiêu mở đầu + 6 lượt Hot Tail + chỉ mục đồ thị & hướng dẫn gọi `session_search`.
3. **`hub-turn-engine`, `hub-api`, `hub-cli`, `adapter-m365`, `apps/hub-desktop`:**
   - Sửa `forced_new_chat = hop > 0 || switched_from_provider.is_some() || fresh_per_turn`, reset `assistant_sessions` khi mở chat mới, thêm `clear_remote_conversation_id`.
   - Nối cờ `experimental_fresh_conversation_per_turn` từ `HubConfig` và `/admin/settings` vào `WebTurnEngine`.
   - Route `/admin/assistant/threads/{thread_id}/fork` đăng ký `src_provider` vào `thread_providers`, hỗ trợ `model` đích tùy chọn và trả 3 trường phả hệ trong `DesktopThreadSummaryDto` (`api.ts`).
   - `M365CopilotAdapter` theo dõi `m365_surface_<surface_id>`, báo `ConversationNotFound` khi surface đổi/rỗng và tự reload `/chat` nếu `existing_conversation_id.is_none()` mà DOM còn tin nhắn cũ.
