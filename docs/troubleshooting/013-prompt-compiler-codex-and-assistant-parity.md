# `013` — Đồng bộ logic build message/prompt giữa `codex-hub-rs` và `codex-chatgpt-web`

## ⚡ TL;DR
- **Triệu chứng:** Luồng Codex CLI rơi mất `AGENTS.md` (`developer_instructions`), `environment_context`/`cwd`, `personalization`, `skills` (`$tên-skill`), không có recovery hint cho lỗi `apply_patch`/sandbox/plan kickoff, không có `TaskAnchorBuilder`, nhắc sai `tools.describe`/`skills.describe` khi không có trong inventory; luồng Telegram chưa truyền `chat_id`/`inbox` và ảnh thật từ inbox lên Web AI.
- **Nguyên nhân gốc rễ:** `normalizer.rs` hardcode `environment_context = None` & `workspace_cwd = None`; `prompt.rs` chưa ghép `developer_instructions` và thiếu các kịch bản của `ConversationScenarioBuilder`/`TaskAnchorBuilder`/`PriorHistoryPackager`; `hub-turn-engine` chưa nạp `personalization.json`/`skills`/giải mã ảnh base64; `hub-telegram` chỉ ghi đường dẫn file dạng chữ thay vì đính kèm `NormalizedImageAttachment`.
- **Cách sửa:** Nâng cấp `sanitizer.rs` (`O(n)`), `normalizer.rs`, `templates.rs`, `prompt.rs` (đủ kịch bản, error recovery, `TaskAnchorBuilder`, `PriorHistoryPackager`, safe catalog header, helper `$skill` dùng chung); bổ sung `hub-turn-engine/src/prompt_context.rs` đồng bộ `personalization`, `skills`, `$tên-skill` và ảnh base64; bổ sung `channel_context` (`chat_id`, `inbox`, `memory`, gợi ý MCP gửi ảnh/chụp màn hình) + `load_inbox_images` cho `hub-assistant` và `hub-telegram`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-protocol`, `hub-turn-engine`, `hub-assistant`, `hub-telegram`

## Điểm chính đã đồng bộ
1. **`hub-protocol`:**
   - `sanitizer.rs`: lọc sạch boilerplate nội bộ Codex (16 thẻ XML, heading mặc định Codex, `request_user_input`, `Deferred tool namespaces`), trích `environment_context`, `workspace_cwd`, `deferred_namespaces` và trung hòa thẻ `<webResponse>`/`<tool_call>` cũ trong transcript.
   - `normalizer.rs`: điền đủ `environment_context`, `workspace_cwd`, `deferred_namespaces` và giữ lượt `function_call`/`custom_tool_call` trong `prior_history` cho `TaskAnchorBuilder`.
   - `prompt.rs` + `templates.rs`: 11 kịch bản hội thoại (`STRUCTURED_JSON_OUTPUT`, `PLAN_KICKOFF`, `PLAN_CONTINUATION`, `PLAN_SURVEY_CONTINUATION`, `USER_INPUT_ANSWER`, `TOOL_ERROR_FEEDBACK` kèm `apply_patch` recovery & 5 hint sandbox/approval), `TaskAnchorBuilder`, `PriorHistoryPackager` (nén tool output cũ + giữ mục tiêu đầu & 4 lượt cuối inline), và header catalog an toàn (chỉ nhắc `tools.describe`/`skills.describe` khi tool đó có trong inventory).
2. **`hub-turn-engine`:**
   - `prompt_context.rs`: nạp `personalization.json`, `skills` (Turn 1), `$tên-skill` (mọi lượt) và giải mã `data:image/...;base64,...` sang `NormalizedDocumentAttachment` để adapter upload thật qua CDP.
3. **`hub-assistant` & `hub-telegram`:**
   - Dùng chung `hub_protocol::summarize_skill_body`.
   - Truyền `channel_context` (`chat_id`, `topic_id`, `assistant-inbox`, `assistant-memory`, gợi ý MCP `telegram_send_photo` / `desktop_screenshot`) và đính kèm ảnh thật từ Telegram inbox (`load_inbox_images`) vào `AssistantChatOptions`.
