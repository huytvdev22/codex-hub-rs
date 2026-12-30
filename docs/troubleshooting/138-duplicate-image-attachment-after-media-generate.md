# 138 — Hiển thị nhân đôi 2 ảnh giống nhau sau khi gọi `media_generate_image`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `hub-assistant`, `builtin-skills`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Sau khi tạo ảnh bằng `media_generate_image`, khung chat Desktop hiển thị **2 ảnh giống hệt nhau** cạnh nhau dù chỉ có 1 tệp ảnh duy nhất trong `assistant-inbox` (ví dụ `2026-12-30/1798633191918_generated-image.png`, bản ghi SQLite #1039).
- **Nguyên nhân gốc rễ:** `media_generate_image` (`system_tools.rs`) đã tự lưu và đính kèm tệp vào chat (`attachedTo: "desktop_chat"`), nhưng lượt sau model gọi thêm `assistant_send_photo` trên đúng tệp đó (`caption` + `sendToModel: true`). Cả backend (`desktop_tools.rs`, `types.rs`, `tool_dispatch.rs`) lẫn FE (`AssistantChatTab.tsx`) đều append thẳng không khử trùng theo `relativePath`.
- **Cách sửa:** Thêm `upsert_chat_attachment` ở backend (gộp theo `relative_path` chuẩn hóa, giữ/cập nhật `caption` và `size_bytes`) dùng tại `desktop_tools.rs`, `types.rs`, `tool_dispatch.rs`; bổ sung `"alreadyAttachedToChat": true` + `note` nhắc rõ trong JSON trả về của `hub_media` và `creative-media-studio/SKILL.md`; đồng thời thêm `dedupeChatAttachments` ở `AssistantChatTab.tsx` cho cả live SSE/WS lẫn lịch sử tin nhắn đã lưu trong SQLite.

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/media_inbox.rs`:** Thêm `upsert_chat_attachment(list, incoming)` + unit test `upserts_chat_attachments_without_duplicating_same_relative_path`.
2. **`crates/hub-assistant/src/desktop_tools.rs`:** Dùng `upsert_chat_attachment` trong `attach_file` + mở rộng unit test kiểm tra gọi 2 lần cùng tệp vẫn chỉ giữ `len() == 1` với `caption` mới nhất.
3. **`crates/hub-assistant/src/types.rs` & `tool_dispatch.rs`:** Dùng `upsert_chat_attachment` trong `ActiveTurnGuard::add_attachment` và `dispatch_builtin_or_mcp_tool`.
4. **`crates/hub-assistant/src/system_tools.rs` & `assets/builtin-skills/creative-media-studio/SKILL.md`:** Bổ sung `"alreadyAttachedToChat": true` và hướng dẫn rõ không gọi lại `assistant_send_photo` / `assistant_send_file` chỉ để gửi lại tệp đã đính kèm (dùng `view_image` nếu muốn tự xem ảnh).
5. **`apps/hub-desktop/src/components/AssistantChatTab.tsx`:** Thêm `dedupeChatAttachments` và áp dụng cho `onAttachment` (SSE + WS), `m.attachments` (tin nhắn lịch sử #1039 tự hiển thị đúng 1 ảnh), và `activeLiveTurn.attachments`.
