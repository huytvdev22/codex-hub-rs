# 124 — Công cụ `view_image`, chống gửi lặp ảnh & tinh chỉnh hội thoại dài Assistant

**Trạng thái:** ⏳ Chờ User Test & Confirm  
**Ngày:** 2026-12-29  
**Phạm vi:** `hub-assistant`, `hub-protocol`, `assets/builtin-skills/codex-hub-guide`

## ⚡ TL;DR
- **Triệu chứng:** Assistant không tự mở xem được ảnh chụp màn hình/PNG cục bộ; ở hội thoại dài dễ quên khung 4-backtick (`MISSING_TRANSPORT_FENCE`, ví dụ `rp_0078e3d6`), lọt tên thẻ nội bộ, gợi ý Python trên máy không có Python và kẹt tiêu đề `"xin chào"`.
- **Nguyên nhân gốc rễ:** Thiếu tool cục bộ nạp ảnh bitmap vào `current_normalized.images`, không dọn `current_normalized.images` sau mỗi step tool loop, chưa quét runtime script trong `PATH`, thiếu khung nhắc fence ở `Conversation` dài và `store.rs` chỉ nâng cấp placeholder mặc định.
- **Cách sửa:** Bổ sung tool `view_image` (kiểm tra denylist kép + magic bytes PNG/JPEG/WebP/GIF + fallback `assistant-inbox`) và cờ `sendToModel` trên `assistant_send_photo`; reset `current_normalized.images = pending_step_images` mỗi step; quét `node`/`python` qua `OnceLock` (0 subprocess); nhắc 4-backtick định kỳ từ depth 6 và nâng cấp tiêu đề lời chào Turn 1.

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/local_tools.rs`**: thêm `TOOL_VIEW_IMAGE`, `load_image_file_for_vision` (denylist trước & sau `canonicalize`, giới hạn 8 MiB, sniff magic bytes, chặn SVG kèm gợi ý `read_file`) và `execute_view_image` (fallback đường dẫn tương đối an toàn sang `assistant-inbox`).
2. **`crates/hub-assistant/src/desktop_tools.rs` & `lib.rs`**: thêm `sendToModel` trên `assistant_send_photo`; nối dây `view_image` trong tool loop, gán `current_normalized.images = pending_step_images` ở cuối mỗi step (chống gửi lặp ảnh cũ); đưa `view_image` vào `batch_read_or_search_ok`, `extract_tool_target` và `describe_tool_focus`.
3. **Runtime & prompt hygiene**: thêm `detect_local_script_runtimes_note()` (`OnceLock`, bỏ stub `WindowsApps` 0-byte trên Windows) gắn vào `Môi trường cục bộ:`; nhắc quy tắc `view_image` và ranh giới Hard Denylist (`~/.codex/config.toml` → thêm MCP mới qua `Settings → MCP Servers`); cấm lộ thẻ nội bộ trong câu trả lời thường; thêm `ASSISTANT_LONG_CONVERSATION_FENCE_REMINDER` trong `Conversation` khi `depth >= 6 && (depth - 6) % 4 == 0`.
4. **Tiêu đề luồng (`store.rs`)**: thêm `is_placeholder_or_greeting_thread_title` để tự nâng cấp tiêu đề lời chào ngắn Turn 1 (`"xin chào"`, `"hi"`, `"hello"`, `"alo"`…) ở lượt kế tiếp mà không ảnh hưởng `backfill_default_thread_titles`.
5. **Đồng bộ `hub_self` & `codex-hub-guide/SKILL.md`**: cập nhật `hub_help("protocol")`, `hub_help("mcp")` và skill hướng dẫn theo quy tắc `AGENTS.md` §15.
