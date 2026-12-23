# 080 — ChatGPT / Claude tự tạo cuộc trò chuyện mới giữa chừng & đọc lặp câu trả lời cũ từ OS clipboard

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/hub-cdp/src/clipboard.rs`, `crates/adapters/adapter-chatgpt/src/lib.rs`, `crates/adapters/adapter-claude/src/lib.rs`

## ⚡ TL;DR
- **Triệu chứng:** Trên cùng 1 hội thoại Codex Hub, ChatGPT Web bỗng mở ra một cuộc trò chuyện mới (`6b2c06f9-...` thay vì nối tiếp `6b2c06ae-...`), đồng thời Codex Hub hiển thị lặp lại câu trả lời lượt 2 (`À hiểu rồi Đại ca...`) thay vì câu trả lời lượt 3 (`[[CALL]]...`) đã hiện trên WebView.
- **Nguyên nhân gốc rễ:** `adapter-chatgpt` và `adapter-claude` chỉ kiểm tra `if !cur_url.starts_with(self.base_url())` nên khi tab đang ở trang chủ `https://chatgpt.com/` (hoặc tái sử dụng tab `/c/cũ`) đều bỏ qua `session.navigate(&target_url)`; đồng thời `read_salvaged_clipboard` vẫn fallback sang `navigator.clipboard.readText()` khi `window.__codexHubClipboard` đã cài ở chế độ `isolate = true` và vừa bị xóa (`lastText = null`), dẫn tới đọc nhầm OS clipboard cũ.
- **Cách sửa:** Chặn fallback OS clipboard khi `st.installed && st.isolate` trong `hub-cdp`; bổ sung `should_navigate_chatgpt_url` / `should_navigate_claude_url` (kèm chờ hydrate lịch sử sau navigate); cài lại hook salvage trước bước Copy, siết selector nút Copy ngoài user turn / code block, và đối chiếu chống stale clipboard bằng `select_preferred_chatgpt_response`.

## Chi tiết kiểm chứng
- Unit tests mới:
  - `hub-cdp`: `read_salvaged_clipboard_blocks_os_fallback_when_isolated`
  - `adapter-chatgpt`: `decides_chatgpt_navigation_for_new_and_existing_conversations`, `rejects_stale_clipboard_when_dom_has_different_turn_or_tool_call`
  - `adapter-claude`: `decides_claude_navigation_for_new_and_existing_conversations`
