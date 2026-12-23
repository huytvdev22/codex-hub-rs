# 072 — Gọi `/v2/responses` với Gemini `Helium` + `reasoning: "high"` nhưng WebView vẫn giữ `Thinking level: Low`

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-api` (`schema.rs`, `routes.rs`, `lib.rs`), `adapter-gemini` (`capability.rs`)

## ⚡ TL;DR
- **Triệu chứng:** Gọi `POST /v2/responses` yêu cầu model `gemini/helium` và mức suy luận `high`, nhưng mở cửa sổ WebView lên vẫn thấy `Thinking level` tích ở `Low`.
- **Nguyên nhân gốc rễ:** Có 4 mắt xích bị đứt nối tiếp nhau: (1) `create_v2_response` bỏ rơi hoàn toàn `reasoning`/`conversation_key`/`profile_id` và `execute_responses_flow` chỉ đọc `reasoning.effort` dạng object (không nhận chuỗi `"reasoning": "high"` từ Podcast Studio); (2) sau khi chọn `Helium`, Mode Picker tự đóng lại nhưng `try_select_thinking_level` không mở lại; (3) `mouseMoved` là no-op trên `PageBackend::Webview` nên hover không mở được submenu; (4) post-condition chỉ kiểm tra chữ `high` trên nút header (bị ẩn khi cửa sổ WebView hẹp).
- **Cách sửa:** Bổ sung `extract_reasoning_effort` và chuyển tiếp `reasoning`/`conversation_key`/`profile_id` ở `/v2/responses`; viết lại `try_select_thinking_level` tự mở lại Mode Picker qua `ensure_mode_menu_open`, tìm trigger `Thinking level` bên trong `visible_menu`, fast-path khi đã khớp, mở submenu đa tầng (DOM hover + CDP hover + click/`ArrowRight`), fallback tìm menu thứ 2 & menu mobile tại chỗ, và xác nhận post-condition tương thích cửa sổ hẹp.

## Chi tiết thay đổi
1. `crates/hub-api/src/schema.rs` & `routes.rs`:
   - Mở rộng `V2ResponsesRequest` với `reasoning`, `reasoning_effort`, `conversation_key`.
   - Thêm `extract_reasoning_effort(&raw)` hỗ trợ cả chuỗi `"high"`, object `{"effort": "high"}`, `reasoning_effort` và `reasoningEffort`.
   - `create_v2_response` giữ và chuyển tiếp `reasoning.effort`, `profile_id` và `metadata.thread_id` (ưu tiên `conversation_key` rồi `conversation_id`).
2. `crates/adapters/adapter-gemini/src/capability.rs`:
   - Tách `ensure_mode_menu_open` dùng chung khi mở ban đầu và mở lại sau khi đổi model.
   - Thêm `js_find_thinking_trigger_expr` (bên trong `visible_menu`, song ngữ EN/VI) và `js_find_thinking_submenu_expr` (hỗ trợ `[data-nested]`, menu thứ 2 bất kỳ đang visible chứa `Low/Medium/High`, và menu mobile thay thế tại chỗ).
   - Mở submenu theo thứ tự DOM hover + `driver.hover_selector`, nếu chưa mở thì fallback `VerifiedCdpClick` / `el.click()` + `ArrowRight` (hoạt động trên Native WebView).
   - Post-condition chấp nhận: chữ effort trên nút header, submenu đóng / item `aria-checked="true"`, main menu đóng, hoặc dòng `Thinking level` đã cập nhật.
3. Unit tests:
   - `crates/hub-api/src/routes.rs` (`extracts_reasoning_effort_from_string_object_and_aliases`)
   - `crates/hub-api/src/lib.rs` (`v2_responses_forwards_reasoning_effort_and_conversation_key`)
   - `crates/adapters/adapter-gemini/src/capability.rs` (`thinking_trigger_and_submenu_finders_handle_dual_ui_and_narrow_webview`)
