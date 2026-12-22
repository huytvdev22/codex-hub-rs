# `037` — Đồng bộ parity toàn diện luồng Assistant (`AssistantPromptCompiler`, `ToolCatalog`, `SessionStore`, Internal Bridge & Runtime)

## ⚡ TL;DR
- **Triệu chứng:** Luồng Assistant dùng chung `WebPromptCompiler` với Codex IDE nên bị lọt Plan Mode khi user nhắn `"duyệt plan"`/`"triển khai kế hoạch"`, `build_memory_section()` bỏ rơi `profile.md`/`preferences.md` khi `notes.md` rỗng, sai đường dẫn `assistant-memory` thay vì `memory`, trộn Global Personalization và `~/.codex/skills`, thiếu `AssistantPromptSessionStore` chống lặp Turn 2+ / `ToolDelta` / `[TOOL SCHEMA FIX]`, thiếu validate JSON Schema đầy đủ, thiếu internal bridge `tools.describe`/`skills.describe`, thiếu reload `Gemini + CANNED_REFUSAL` và chống lặp tool vừa lỗi.
- **Nguyên nhân gốc rễ:** Khi port sang Rust, chưa tách bộ biên dịch prompt/catalog/session riêng cho `TurnClientType::Assistant`, chưa truyền full JSON schema vào `NormalizedCodexRequest`/`StrictResponseParser`, chưa nối `DUCK_AI_ASSISTANT_CUSTOM_INSTRUCTIONS` và `force_reload_conversation`, đồng thời `memory.rs` và `hub-telegram/src/lib.rs` có sai lệch logic/đường dẫn cục bộ.
- **Cách sửa:** Bổ sung `structured_json_schema`/`structured_json_strict` & `validate_json_against_schema` (`hub-core`, `hub-protocol::normalizer`, `hub-protocol::parser`); tạo `assistant_templates.rs`, `assistant_catalog.rs`, `assistant_prompt.rs` cách ly khỏi Plan Mode/Codex; thêm `AssistantPromptSessionStore`, internal bridge `tools.describe`/`skills.describe`, validate tool schema, chống lặp tool vừa lỗi và reload `Gemini + CANNED_REFUSAL` trong `hub-turn-engine`; nối `force_reload_conversation` (`adapter-gemini`) & `DUCK_AI_ASSISTANT_CUSTOM_INSTRUCTIONS` (`adapter-duck-ai`); sửa `build_memory_section()`, cách ly skills/personalization trong `hub-assistant`, sửa đường dẫn `memory` trong `hub-telegram`, và bỏ in trùng `USER_INPUT_ANSWER`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-core`, `hub-protocol`, `hub-turn-engine`, `hub-assistant`, `hub-telegram`, `adapter-gemini`, `adapter-duck-ai`

## Các thay đổi chính
1. **Cách ly & chuẩn hóa Prompt/Catalog Assistant (`hub-protocol`):**
   - `assistant_templates.rs`: bộ template ngôi `"mình – bạn"` gọn cho điện thoại (đủ `FIRST_HANDSHAKE` coding/MCP-only/text-only, `CONVERSATION`, `TOOL_RESULT`, `TOOL_ERROR`, `USER_INPUT`, `STRUCTURED_JSON_OUTPUT`, `build_assistant_format_retry_prompt`, `build_assistant_repeated_failed_tool_prompt`, `format_internal_bridge_followup_prompt`).
   - `assistant_catalog.rs`: ẩn `get_goal`/`create_goal`/`update_goal`/`multi_agent_v1*`, phân nhóm Core vs Extended, cắt tham số `exec_command` theo `approvalMechanism`, `render_assistant_tool_delta` kèm `[TOOL SCHEMA FIX]`, `describe_tools_payload`.
   - `assistant_prompt.rs`: đủ 6 scenario, tắt hoàn toàn Plan Mode / `BridgeRefreshCard` / `TaskAnchor`, cắt ngưỡng 2 bước UTF-8 an toàn (hy sinh `priorHistoryText` trước rồi head+tail), không cắt `STRUCTURED_JSON_OUTPUT`, lọc bỏ bản ghi `request_user_input` trùng lặp.
   - `parser.rs`: `StrictResponseParser::parse_with_schema` + `validate_json_against_schema`.
   - `prompt.rs`: vá in trùng `USER_INPUT_ANSWER`, bổ sung `is_silent_exit_code_one_output`.
2. **Session Digest, Internal Bridge & Retry (`hub-turn-engine` + Adapters):**
   - `assistant_session.rs`: strip dòng `- Thời gian:` trước khi băm SHA-256, chống lặp `environmentContext`/`latestUserInstruction`/`skills` ở Turn 2+, xuất `AssistantToolDelta`, lưu chữ ký tool call phát hiện lặp lỗi.
   - `engine.rs`: tích hợp `AssistantPromptCompiler`, `MAX_FORMAT_RETRIES >= 2`, `Gemini + CANNED_REFUSAL` reload + resend nguyên `round_prompt` kèm backoff ngẫu nhiên, internal bridge `tools.describe`/`skills.describe` (tối đa 2/4 vòng), validate schema tool call kèm `[TOOL SCHEMA FIX]`.
   - `adapter-gemini`: hỗ trợ `force_reload_conversation`.
   - `adapter-duck-ai`: bổ sung và áp dụng `DUCK_AI_ASSISTANT_CUSTOM_INSTRUCTIONS` khi `assistant_mode`.
3. **Vá lỗi & cách ly cục bộ (`hub-assistant`, `hub-telegram`):**
   - `memory.rs`: nạp độc lập `profile.md`, `preferences.md`, `notes.md`.
   - `skills.rs` + `hub-assistant/src/lib.rs`: loại bỏ Global Personalization và skills ngoài (`codex`, `custom`) khỏi `prepare_payload`.
   - `hub-telegram/src/lib.rs`: đổi `assistant-memory` → `memory` (`hub_assistant::MEMORY_DIR_NAME`).
