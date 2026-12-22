# `029` — Sửa lỗi Telegram Assistant gửi nhầm ảnh/tệp sang bot thông báo `codex_telegram` cũ

> **Trạng thái:** ✅ Đã Confirm  
> **Crate / Module:** `hub-assistant` / `hub-telegram`

## ⚡ TL;DR
- **Triệu chứng:** Khi nhắn bot Telegram Assistant của `codex-hub-rs` yêu cầu chụp màn hình hoặc gửi tệp, bot chụp được ảnh nhưng lại gửi sang bot thông báo cũ (`@codex_assistant_huytv_2026_bot` từ `~/.codex-assistant/config.json`) thay vì trả về đúng cuộc trò chuyện đang nhắn.
- **Nguyên nhân gốc rễ:** `hub-assistant` chỉ nạp MCP từ `~/.codex/config.toml` (nơi `codex_telegram` trỏ sang repo cũ), trong khi `hub-telegram` chưa gắn bộ công cụ nội bộ `assistant_telegram` ràng buộc trực tiếp với `(bot_token, chat_id, topic_id)` của phiên hiện tại.
- **Cách sửa:** Bổ sung trait `BuiltinToolProvider` và `McpToolCatalog::with_builtin_tools()` trong `hub-assistant` để đưa công cụ nội bộ lên đầu và shadow `codex_telegram`; thêm `send_photo_bytes`, `send_document_bytes_plain`, `send_plain_message` và `TelegramBuiltinTools` (`assistant_telegram`) trong `hub-telegram`, đồng thời giữ nguyên cấu hình bot thông báo `codex_telegram` cũ.

## Chi tiết thay đổi
- `crates/hub-assistant/Cargo.toml`: chuyển `async-trait.workspace = true` từ `[dev-dependencies]` lên `[dependencies]`.
- `crates/hub-assistant/src/mcp_runtime.rs`:
  - Thêm trait `BuiltinToolProvider` (`server_name`, `tool_schemas`, `shadowed_mcp_servers`, `execute`).
  - Thêm `McpToolCatalog::with_builtin_tools()` đặt builtin tools lên đầu `tools_json`, loại bỏ hoàn toàn các server bị shadow (`tools_json`, `bindings`, `active_servers`), tôn trọng trần `MAX_MCP_TOOLS_PER_TURN`.
  - Thêm unit test `with_builtin_tools_shadows_codex_telegram_and_keeps_other_servers`.
- `crates/hub-assistant/src/lib.rs`:
  - Re-export `BuiltinToolProvider`, thêm `builtin_tools: Option<Arc<dyn BuiltinToolProvider>>` vào `AssistantChatOptions` (cài `Debug` thủ công).
  - Gộp builtin tools ngay cả khi `codex_mcp_enabled == false`, và ưu tiên thực thi builtin tools không bị chặn bởi `McpToolPolicy::Ask` khi `security_full_access == false`.
  - Thêm unit test `executes_builtin_tools_without_full_access_or_codex_mcp`.
- `crates/hub-telegram/Cargo.toml`: thêm `dirs.workspace = true` để mở rộng `~/`.
- `crates/hub-telegram/src/api_client.rs`:
  - Tách helper `send_multipart_media` dùng chung cho `send_document_bytes` (HTML), `send_document_bytes_plain` (plain) và `send_photo_bytes` (`sendPhoto`, plain), giữ nguyên `bytes` nếu MIME không hợp lệ và luôn sanitize `bot_token`.
  - Thêm `send_plain_message` hỗ trợ `disable_web_page_preview`.
- `crates/hub-telegram/src/builtin_tools.rs`:
  - Thêm `TelegramBuiltinTools` shadow `codex_telegram` và `assistant_telegram`, cung cấp 3 tool: `mcp__assistant_telegram__telegram_send_photo` (≤ 10 MiB qua `sendPhoto`, 10–50 MiB tự fallback `sendDocument`), `mcp__assistant_telegram__telegram_send_file` (≤ 50 MiB), `mcp__assistant_telegram__telegram_send_message`.
  - Khóa cứng theo `self.chat_id` và `self.topic_id` (từ chối `chatId` khác).
  - Thêm unit test với mock `TcpListener` Telegram API.
- `crates/hub-telegram/src/lib.rs`: gắn `TelegramBuiltinTools` vào `AssistantChatOptions` và cập nhật `build_telegram_channel_context` chỉ dẫn gọi `mcp__assistant_telegram__*` thay vì `codex_telegram`.
