# `012` — Assistant mất ngữ cảnh hệ thống khi bật MCP, HTTP SSE lỗi, tuần tự discovery & đứt `turn_id`

## ⚡ TL;DR
- **Triệu chứng:** Khi bật MCP cho Assistant/Telegram, `system_instructions` (OS, persona, memory, skills) biến mất khỏi Turn 1; prompt dính hướng dẫn `apply_patch`/shell; mỗi tin nhắn treo 10–40s do spawn MCP tuần tự; server HTTP SSE trả lỗi parse JSON; output ảnh base64 nổ prompt; nút `⏹ Dừng` không hủy được vòng lặp MCP/retry; mở trùng `hub-desktop` gây Telegram `409 Conflict`.
- **Nguyên nhân gốc rễ:** `WebPromptCompiler` bỏ qua `req.system_instructions` khi `!req.tools.is_empty()` và luôn bơm `build_unified_tool_protocol_with_catalog`; `mcp_toml.rs` thiếu `Accept: text/event-stream`, thiếu `notifications/initialized`, thiếu cắt gọn/redact base64; `mcp_runtime.rs` chạy tuần tự không cache; `hub-assistant` đổi `turn_id` sang `_mcp_N`/`_text_retry`; `hub-desktop` gọi `server_tg.start()` trước khi bind cổng `17841`.
- **Cách sửa:** Đối chiếu chuẩn `codex-chatgpt-web`: thêm `include_system_instructions` & giao thức `MCP-only` trong `hub-protocol`, nâng cấp Streamable HTTP/SSE + redact binary + head/tail truncate trong `hub-codex-integration`, chạy discovery song song + cache theo TTL/fingerprint trong `hub-assistant`, giữ nguyên `turn_id` & User-first cho skills + mục lục skill dài trong `hub-telegram`, và bind TCP trước khi chạy Telegram trong `hub-desktop`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-protocol`, `hub-turn-engine`, `hub-codex-integration`, `hub-assistant`, `hub-telegram`, `hub-api`, `apps/hub-desktop/src-tauri`

## Chi tiết đối chiếu repo gốc (`codex-chatgpt-web`)
1. **`ConversationScenarioBuilder` (`src/adapters/web/prompt/conversation-scenario-builder.ts`):**
   - `systemPromptText`, `personalizationText`, `workspaceMemoryHintText`, `availableSkillsText`, `selectedSkillsText` luôn được giữ độc lập ở Turn 1 (không bị tắt khi có tools).
   - Yêu cầu người dùng thật nằm trước `selectedSkillsText` (User-first).
2. **`SkillPromptBuilder` (`src/skills/skill-prompt-builder.ts`):**
   - Skill dài được rút gọn kèm mục lục heading Markdown (`#`–`####`) và metadata đường dẫn `SKILL.md` / thư mục gốc.
3. **`McpSettingsStore` (`src/mcp/mcp-settings-store.ts`):**
   - Cache hot-reload dựa trên `mtime` + kích thước file; xử lý strip prefix `functions.` khi Web AI gắn tiền tố.

## Danh sách kiểm thử đã bổ sung
- `hub-protocol`: `preserves_system_instructions_and_uses_mcp_only_protocol_for_assistant_tools`.
- `hub-codex-integration`: `formats_redacts_images_and_truncates_tool_results`, `parses_json_and_sse_http_bodies`, `http_mcp_supports_sse_session_and_initialized_notification`, `stdio_mcp_roundtrip_with_node_mock_server`.
- `hub-assistant`: `sanitizes_wire_name_builds_compact_block_and_enforces_policy`, `prepare_payload_respects_tools_presence_and_caps_skills`, `runs_two_step_mcp_loop_preserves_turn_id_context_and_retries_text_only`.
- `hub-telegram`: `summarizes_long_skill_body_with_heading_toc`.
