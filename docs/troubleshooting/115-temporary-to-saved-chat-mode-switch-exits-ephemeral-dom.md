# 115 — Chuyển chế độ Temporary ON → OFF vẫn gửi tiếp vào phiên tạm cũ trên ChatGPT, Claude và Gemini

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-turn-engine` (`engine.rs`), `adapter-chatgpt` (`lib.rs`, `temporary_mode.rs`, `saved_mode.rs`), `adapter-claude` (`lib.rs`, `temporary_mode.rs`, `saved_mode.rs`), `adapter-gemini` (`temporary_mode.rs`, `saved_mode.rs`)

## ⚡ TL;DR
- **Triệu chứng:** Khi gạt tắt chế độ Temporary Chat (`use_saved_chats: false → true`), `TurnEngine` đã xóa ID phiên tạm (`ephemeral:...`), nhưng lượt gửi tiếp theo trên cả 3 adapter (`ChatGPT`, `Claude`, `Gemini`) vẫn tái sử dụng chính tab tạm thời cũ thay vì thoát ra mở hội thoại lưu lịch sử mới.
- **Nguyên nhân gốc rễ:** `TurnEngine` để `force_reload_next = false` khi `mode_switched_new_chat == true`; đồng thời hàm `should_navigate_*` của 3 adapter chỉ kiểm tra `!cur_url.starts_with(base) || cur_id.is_some()` nên coi `/?temporary-chat=true`, `/new?incognito=true`, và `/app` (đang bật Temporary Chat trên DOM) là không cần điều hướng.
- **Cách sửa:** Đặt `force_reload_next = mode_switched_new_chat` trong `TurnEngine`; mở rộng `should_navigate_chatgpt_url` / `should_navigate_claude_url` bắt buộc điều hướng khi còn query `temporary-chat=true` / `incognito=true`; và trong `saved_mode.rs` nhánh tạo phiên mới (`existing_conversation_id == None`) của cả 3 adapter, chủ động probe DOM tạm/bẩn (`probe_temp_dom`, `probe_and_mark_temp_toggle`), đi qua `about:blank` để tránh same-URL no-op trên `WKWebView`/SPA, kèm hậu kiểm và hard clean reset (hoặc click `Exit incognito` / `GEMINI_TEMP_CHAT_OFF`) nếu vẫn còn trạng thái tạm.

## Chi tiết thay đổi
1. **`crates/hub-turn-engine/src/engine.rs`:**
   - Đổi `let mut force_reload_next = false;` thành `let mut force_reload_next = mode_switched_new_chat;` (chỉ áp dụng lượt đầu của vòng lặp vì được reset về `false` ngay sau khi dựng `turn_input`).
   - Mở rộng unit test `toggling_use_saved_chats_switches_between_saved_and_ephemeral_with_handoff` kiểm chứng cờ `force_reload_conversation`.
2. **`crates/adapters/adapter-chatgpt`:**
   - `should_navigate_chatgpt_url`: trả `true` khi nhánh tạo mới còn `temporary-chat=true` trên URL.
   - `temporary_mode.rs`: mở rộng `ChatGptTempDomProbe` (`pub(crate) temporary_active`) và đổi `probe_temp_dom` sang `pub(crate)`.
   - `saved_mode.rs`: ở nhánh tạo hội thoại lưu mới, kiểm tra `pre_probe.is_dirty() || pre_probe.temporary_active`, đi qua `about:blank` khi same-URL, hậu kiểm và hard clean reset 1 lần nếu vẫn còn trạng thái Temporary/bẩn.
3. **`crates/adapters/adapter-claude`:**
   - `should_navigate_claude_url`: trả `true` khi nhánh tạo mới còn `incognito=true` trên URL.
   - `temporary_mode.rs`: `probe_temp_dom` nhận diện thêm `incognito=true` và banner Incognito, đổi sang `pub(crate)`.
   - `saved_mode.rs`: tương tự ChatGPT, đi qua `about:blank` khi same-URL, hậu kiểm hard clean reset 1 lần và fallback click nút `Exit incognito` nếu vẫn bật.
4. **`crates/adapters/adapter-gemini`:**
   - `temporary_mode.rs`: đổi `GeminiTempDomProbe`, `GeminiTempToggleProbe`, `probe_temp_dom` và `probe_and_mark_temp_toggle` sang `pub(crate)`.
   - `saved_mode.rs`: ở nhánh tạo hội thoại lưu mới, kiểm tra `pre_dom.is_dirty() || pre_toggle.temp_active`; khi URL đã là `/app`, đi qua `about:blank` → `/app` tránh same-URL no-op; hậu kiểm nếu vẫn bật `temp_active` thì click `GEMINI_TEMP_CHAT_OFF` hoặc hard reset qua `about:blank`.

## Kiểm định & kiểm thử thực tế
- Cổng kiểm định (`fmt`, `clippy -D warnings`, `test`) và `cargo build --release` cho cả workspace gốc lẫn `apps/hub-desktop/src-tauri`: exit code `0`.
- Kiểm thử sống trên bản release `hub-desktop` (`PID 66110`, `gemini/huytvdev27`, cùng `conversation_key: "test-mode-switch-115"`):
  - Turn 1 (`useSavedChats = false`): `200 OK`, `conversationId = "ephemeral:gemini:wv-gemini-huytvdev27-1:2ec450826911464b9cfbba27137a1cf4"`, `sessionResetReason = "first_turn"`.
  - Gạt nóng `useSavedChats = true` → Turn 2: `200 OK`, `sessionAction = "new"`, `sessionResetReason = "mode_switched"`, **`conversationId = "e9f7722711958e38"`** (ID hội thoại lưu thật, thoát hoàn toàn khỏi `ephemeral:`).
  - Đã khôi phục `useSavedChats` về `false` như cấu hình ban đầu của user.
