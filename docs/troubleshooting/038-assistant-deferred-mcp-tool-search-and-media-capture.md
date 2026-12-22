# `038` — Nâng cấp Assistant in-process: Deferred MCP + `tool_search`, tự lưu ảnh MCP ra đĩa, `tools.describe`/`skills.describe` & Local Tools an toàn

## ⚡ TL;DR
- **Triệu chứng:** Khi test chụp ảnh màn hình qua Telegram (`rp_62a5fdd3` / trace `tg_9ad2f9db`), bản Rust gọi `mcp__cua-driver__get_desktop_state` nhưng không có `filePath` để gửi qua `telegram_send_photo`, prompt Turn 1 bị `cua-driver` chiếm gần hết 64 slot làm rớt `agent-desktop`, không gợi ý `tools.describe`/`skills.describe`, thiếu `Môi trường làm việc:`, và trần vòng lặp chỉ 4 bước.
- **Nguyên nhân gốc rễ:** `AssistantPromptCompileInput::new` gán `allow_tools_describe`/`allow_skills_describe` theo `req.tools` (luôn `false` dù `WebTurnEngine` đã chạy internal bridge); `call_mcp_tool` lược bỏ thẳng dữ liệu nhị phân `image`/`audio` base64 thay vì lưu tệp tạm; `mcp_runtime.rs` nhồi phẳng tối đa 64 tool không có `Deferred` + `tool_search`; `hub-assistant` hardcode `max_mcp_steps = 4`, thiếu `read_file`/`exec_command` cục bộ và không điền `environment_context`/`permission_context`.
- **Cách sửa:** Bật mặc định `allow_tools_describe`/`allow_skills_describe` khi có `has_tool_executor` và lọc `apply_patch` theo capability thật (`hub-protocol`); thêm `call_mcp_tool_with_media_dir` tự giải mã và lưu `image`/`audio` base64 atomic kèm đường dẫn (`hub-codex-integration`); chuyển `mcp_runtime.rs` sang Smart Deferred MCP (server > 8 tools → `Deferred`, mở khóa qua `tool_search` bắn `[TOOL DELTA]` tự động); bổ sung `local_tools.rs` (`read_file`, `exec_command` khi Full access, chặn Hard Denylist), nâng `MAX_ASSISTANT_TOOL_STEPS = 12`, điền `environment_context`/`permission_context`, và cập nhật gợi ý kênh Telegram.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `hub-protocol`, `hub-codex-integration`, `hub-assistant`, `hub-telegram`

## Điểm đối chiếu với Electron (`rp_9a68ffc5` / `01a29b85-...`)
1. **Prompt Turn 1 gọn & rõ (`hub-protocol`):**
   - `allow_tools_describe` = `!normalized.tools.is_empty()` và `allow_skills_describe` = `true` (chỉ có hiệu lực khi `has_tool_executor == true`).
   - `build_assistant_protocol_with_capabilities`: lược bỏ ví dụ `apply_patch` khi phiên in-process không có `apply_patch`; nhắc `tool_search` khi có `deferred_namespaces`.
   - `format_deferred_namespace_entry`: nhận diện cả `mcp__agent_desktop` / `mcp__agent-desktop`, `mcp__cua_driver` / `mcp__cua-driver`, `mcp__assistant_telegram`.
2. **Tự lưu ảnh/audio MCP (`hub-codex-integration`):**
   - `call_mcp_tool_with_media_dir` + `format_tool_call_result_with_media_dir`: lưu base64 (≤ 20 MiB) vào `<hub_home>/assistant-inbox/mcp-{type}-{id}.{ext}` quyền `0600` và trả đường dẫn để gọi tiếp `telegram_send_photo`.
3. **Smart Deferred MCP + `tool_search` + Local Tools (`hub-assistant`):**
   - Server ≤ 8 tools giữ eager; server > 8 tools tự chuyển sang `Deferred` (không còn cắt cứng 64 slot làm rớt server khác).
   - Lưu danh sách tool đã unlock theo `chat_key` để Turn 2+ giữ nguyên tool đã mở khóa.
   - `local_tools.rs`: `read_file`, `exec_command` (chỉ bật khi `security_full_access = true`), `tool_search`; chặn Hard Denylist (`.ssh`, `.gnupg`, `.aws`, `.kube`, `.codex`, `telegram.json`, `Keychains`, `.env*`, `*.pem`, `*.key`, `id_rsa*`).
   - Điền chuẩn `environment_context` (`cwd`, `Shell`, `Thời gian`, `Quyền chạy lệnh`) và `permission_context`; nâng `MAX_ASSISTANT_TOOL_STEPS = 12`.
