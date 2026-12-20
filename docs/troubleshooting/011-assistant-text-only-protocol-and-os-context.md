# 011 — Assistant / Telegram bơm nhầm giao thức `<tool_call>` / `exec_command` khi không có tool executor

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate / Adapter:** `hub-protocol`, `hub-turn-engine`, `hub-assistant`

## ⚡ TL;DR
- **Triệu chứng:** Khi gửi `"chụp ảnh màn hình gửi tôi"` qua Telegram (`rp_ebd2866f-35ec-4bbb-a538-276c38dd3d3e`), Gemini sinh `<tool_call>exec_command</tool_call>` và đoán mò lệnh Linux/WSL (`DISPLAY`, `grim`, `powershell.exe`, `/mnt/c/`), còn Telegram trả `"Đã nhận 1 yêu cầu công cụ (không hỗ trợ thực thi cục bộ qua Telegram)."`
- **Nguyên nhân gốc rễ:** `PromptCompileInput` luôn bơm `build_unified_tool_protocol_with_catalog` kể cả khi `req.tools` rỗng và client là `TurnClientType::Assistant` không có tool executor; đồng thời `hub-assistant` chưa tiêm thông tin OS thật (`macOS` / `Windows` / `Linux`) và chưa có cơ chế retry khi thread cũ lỡ xuất `ToolCalls`.
- **Cách sửa:** Bổ sung `has_tool_executor` (mặc định `true` để giữ nguyên Codex CLI) và bộ prompt/retry text-only trong `hub-protocol`, nối `has_tool_executor = !matches!(req.client_type, TurnClientType::Assistant) || !req.normalized.tools.is_empty()` ở `hub-turn-engine`, đồng thời tiêm OS thật + retry 1 lần khi gặp `TurnOutcome::ToolCalls` trong `hub-assistant`.

## Chi tiết thay đổi
1. `crates/hub-protocol/src/templates.rs` & `lib.rs`: Thêm `build_text_only_chat_protocol`, `build_text_only_bridge_refresh_card`, `TEXT_ONLY_OUTPUT_FORMAT_ANCHOR` và `build_format_retry_prompt_with_mode` không nhắc `<tool_call>`, `exec_command` hay `apply_patch`.
2. `crates/hub-protocol/src/prompt.rs`: Thêm `PromptCompileInput::has_tool_executor` (mặc định `true`), tách nhánh `!use_tool_protocol` để bơm `[NGỮ CẢNH TRỢ LÝ]` + prompt văn bản thuần ở Turn 1 và thẻ nhắc text-only ở các lượt sau; bổ sung unit test `text_only_mode_excludes_tool_protocol_and_exec_command`.
3. `crates/hub-turn-engine/src/engine.rs`: Tính `has_tool_executor` tường minh từ `req.client_type` và `req.normalized.tools`, truyền vào cả `PromptCompileInput` lẫn `build_format_retry_prompt_with_mode`.
4. `crates/hub-assistant/src/lib.rs`: Tiêm thông tin `OS: macOS / Windows / Linux (arch)` vào `instruction_parts` trong `prepare_payload()`; khi `is_text_only` mà model vẫn trả `TurnOutcome::ToolCalls` (ví dụ thread cũ đã dính bootstrap lệnh), tự retry 1 lần với lời nhắc text-only và fallback lịch sự bằng tiếng Việt hướng dẫn gõ `/new` nếu vẫn vướng ngữ cảnh cũ.

## Lưu ý sau khi cập nhật
- Khởi tạo thread mới trên Telegram (`/new`) vì thread cũ (`430a969f307f5405`) đã dính bootstrap `exec_command` trong lịch sử hội thoại trên web AI.
