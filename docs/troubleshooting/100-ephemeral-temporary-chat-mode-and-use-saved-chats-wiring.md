# 100 — Nối dây `use_saved_chats` & tách chế độ Cuộc trò chuyện tạm thời (`temporary_mode.rs`)

> ⚡ **TL;DR**
> - **Triệu chứng:** Công tắc *"Lưu lịch sử hội thoại trên nền tảng web"* (`use_saved_chats`) trong Settings chỉ lưu JSON mà chưa có tác dụng; nếu chỉ đổi URL sang `?temporary-chat=true` / `?incognito=true` sẽ mất ngữ cảnh ngay ở lượt 2 hoặc bước Tool tiếp theo.
> - **Nguyên nhân gốc rễ:** Chế độ Temporary / Incognito trên ChatGPT, Claude, Gemini không sinh permalink (`/c/<id>`, `/chat/<id>`, `/app/<id>`), trong khi `use_saved_chats` chưa được nối vào `TurnEngine` và 3 adapter chưa tách riêng đường điều hướng tạm thời.
> - **Cách sửa:** Giữ nguyên 100% `saved_mode.rs`, thêm module độc lập `temporary_mode.rs` dùng chung `turn_steps.rs` (gắn `window.__codexHubEphemeralNonce` + prefix `ephemeral:<provider>:<surface_id>:<nonce>`), hỗ trợ Dual-UI nút tạm thời trên Gemini, và nối nóng `use_saved_chats` xuyên suốt `hub-core` → `TurnEngine` → 3 entrypoint kèm guard tự handoff khi gạt công tắc giữa chừng.

**Trạng thái:** ⏳ Chờ User Test & Confirm

## Chi tiết kỹ thuật
- **Cô lập 2 nhánh (`saved_mode.rs` vs `temporary_mode.rs`):**
  - Mốc refactor trước đó (`1be811b`) tách sẵn `turn_steps.rs` và `saved_mode.rs` cho `adapter-chatgpt`, `adapter-claude`, `adapter-gemini`.
  - Pha 2 chỉ thêm `temporary_mode.rs` độc lập và rẽ nhánh `if input.use_saved_chats` trong `lib.rs` (0 dòng sửa trong `saved_mode.rs`).
- **Định danh & Guard chống trộn phiên:**
  - `hub-core/src/traits.rs`: thêm `use_saved_chats` (mặc định `true`) vào `WebTextTurnInput`, kèm `provider_supports_ephemeral_web_chat` (ChatGPT, Claude, Gemini), `format_ephemeral_conversation_id`, `parse_ephemeral_conversation_id`, `is_ephemeral_conversation_id`.
  - `TurnEngine`: ép `effective_use_saved_chats = true` với provider không hỗ trợ ephemeral (`M365`, `AI Studio`, `Duck.ai`); khi phát hiện lệch giữa `use_saved_chats` hiện tại và tiền tố `ephemeral:` của `remote_conversation_id`, tự xóa ID cũ và bơm Micro-Handoff vào phiên mới.
- **Khởi tạo & tái sử dụng DOM phiên tạm:**
  - ChatGPT: `/?temporary-chat=true`
  - Claude: `/new?incognito=true`
  - Gemini: giữ `/app`, dò và click bật Temporary Chat Dual-UI EN/VI (nhận diện cả nút `Turn off` lẫn màn hình mới *"Bạn chỉ ghé qua chút thôi à?"* / *"Just visiting?"*) trước khi chọn Model.
  - Khi `force_reload_conversation == true` hoặc tab tạm không còn khớp `(surface_id, __codexHubEphemeralNonce)` → trả `HubError::ConversationNotFound` để `TurnEngine` hồi sinh bằng Micro-Handoff thay vì F5 làm trắng phiên.
- **Đồng bộ đủ 3 entrypoint & UI:** `hub-cli`, `apps/hub-desktop/src-tauri`, `hub-api/src/admin_extra.rs` (hot-reload), bổ sung `settings.useSavedChatsDesc` và từ khóa tìm kiếm trong `SettingsPage.tsx`.
