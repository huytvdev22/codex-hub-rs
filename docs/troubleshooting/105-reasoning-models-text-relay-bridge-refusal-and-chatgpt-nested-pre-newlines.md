# #105 — Model suy luận (`GPT-6.2 Sol`, `Gemini Helium`) tưởng nhầm "chưa kết nối cầu nối" & lỗi `<pre>` lồng mất xuống dòng trên ChatGPT

⚡ **TL;DR**
- **Triệu chứng:** Khi gửi `"review codebase cho tôi"` trên `chatgpt/gpt-6.2-sol` (Medium) ở dự án `antivity-nolimi` (`desk_3d7ab69d`), model trả lời *"phiên chat hiện tại chưa kết nối được các công cụ cầu nối cục bộ... đã kiểm tra danh sách công cụ khả dụng và chưa tìm thấy chúng"*, đồng thời checklist bị dính hết trên 1 dòng ngang (`` ``[[RESP]] ... [[/RESP]]`` ``); lỗi tương tự cũng xảy ra trên `gemini/helium` Temporary Chat (`rp_60ceddbf`).
- **Nguyên nhân gốc rễ:** Prompt nhắc `"Đã kết nối trực tiếp ... trong mục [CÔNG CỤ KHẢ DỤNG]"` nhưng catalog lại đặt tiêu đề `"Các lệnh cầu nối hỗ trợ:"` và chưa giải thích rõ cơ chế **Text-Relay** (gọi bằng văn bản thuần `[[CALL]]`, không đăng ký trong native tools/Connectors trên server web); `canned_refusal.rs` chưa bắt cụm `"chưa kết nối được"` / `"không có cầu nối"`; và `serializeHtmlPreservingCodeMirror` thay `.cm-editor` bên trong `<pre>` ngoài của ChatGPT tạo `<pre>` lồng làm `markdown.rs` bỏ qua và `htmd` gộp mất `\n`.
- **Cách sửa:** Đồng bộ tiêu đề `[CÔNG CỤ KHẢ DỤNG]` trong `assistant_catalog.rs`; viết rõ cơ chế **Text-Relay** trong `assistant_templates.rs`, `mcp_runtime.rs` và `build_assistant_bridge_refusal_retry_prompt`; bổ sung cụm `"chưa kết nối được"` / `"không có cầu nối"` / `"chỉ coi đó là văn bản thuần"` vào `canned_refusal.rs`; thay `cm.closest('pre') || cm.closest('.cm-editor') || cm` trong `adapter-chatgpt/src/turn_steps.rs` và hỗ trợ khớp mức lồng `<pre>` đơn-`<code>` trong `markdown.rs`.

## Trạng thái
`⏳ Chờ User Test & Confirm`

## Phạm vi thay đổi
- [assistant_catalog.rs](../../crates/hub-protocol/src/assistant_catalog.rs): đổi tiêu đề sang `[CÔNG CỤ KHẢ DỤNG] (gọi qua thẻ văn bản [[CALL]] / [[PATCH]] — KHÔNG nằm trong native tools/Connectors trên server web của bạn):`.
- [assistant_templates.rs](../../crates/hub-protocol/src/assistant_templates.rs): làm rõ cơ chế Text-Relay trong `build_assistant_protocol_for_tools` và xác nhận đúng quan sát của model trong `build_assistant_bridge_refusal_retry_prompt`.
- [mcp_runtime.rs](../../crates/hub-assistant/src/mcp_runtime.rs): cập nhật `build_instruction_block_for_mode` nói rõ gọi MCP qua thẻ văn bản `[[CALL]]` của Codex Hub (không nằm trong native tools của web).
- [canned_refusal.rs](../../crates/hub-protocol/src/canned_refusal.rs): mở rộng `TOOL_DENIAL_PREFIXES` và `FS_WINDOW_TARGETS` kèm 2 test case thật `desk_3d7ab69d` và `rp_60ceddbf`.
- [engine.rs](../../crates/hub-turn-engine/src/engine.rs): cập nhật assertion test khớp `"Text-Relay của Codex Hub"`.
- [turn_steps.rs](../../crates/adapters/adapter-chatgpt/src/turn_steps.rs) & [markdown.rs](../../crates/hub-protocol/src/markdown.rs): chống sinh `<pre>` lồng từ CodeMirror và thêm `find_matching_pre_close` bảo toàn `\n` khi ChatGPT fallback `dom-markdown`.
