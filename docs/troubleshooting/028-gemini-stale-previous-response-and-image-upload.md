# `028` — Sửa lỗi `adapter-gemini` trả lặp câu trả lời lượt trước và lỗi đính kèm ảnh trong text turn

> **Trạng thái:** ✅ Đã Confirm  
> **Crate / Adapter:** `adapter-gemini`

## ⚡ TL;DR
- **Triệu chứng:** Khi gửi tin nhắn tiếp theo (cả dạng queue kèm ảnh lẫn `<tool_result>` ngay sau lượt trước), `adapter-gemini` hoàn tất chỉ sau `209ms–462ms` tính từ lúc bấm Send và trả lại y hệt nội dung câu trả lời của lượt trước (kèm dính rác header `Markdown arrow_circle_down content_copy` khi rơi về `dom-markdown`).
- **Nguyên nhân gốc rễ:** (1) `cur_url != target_url` ép reload tab retained khi URL thật có `/u/0/` hoặc `?hl=vi`; (2) `capture_response_baseline` chạy trước `insert_text`, không lưu `responseIds`, còn `observe_gemini_response` + `try_copy_latest_response` chốt sớm ở `stable_cycles == 0` mà không kiểm chứng đã có `StreamGenerate` / phản hồi mới; (3) `submit_prompt` không xác nhận post-condition sau khi gửi; (4) `input.documents` chứa ảnh nhưng adapter dùng nhầm `GEMINI_DOCUMENT_FILE_INPUT` (loại trừ `accept*="image"`) và không chờ upload settle.
- **Cách sửa:** Đối chiếu trực tiếp bản cũ (`codex-chatgpt-web`): thêm `should_navigate_to_gemini_target` so theo conversation ID (`url.rs`); tạo `attachments.rs` tách `GEMINI_IMAGE_FILE_INPUT` / `GEMINI_DOCUMENT_FILE_INPUT`, mở menu `Upload & tools` nếu cần và chờ `wait_for_upload_settlement`; nâng cấp `observer.rs` theo dõi `responseIds` + `cleanResponseClone` (lọc header `<code-block>` / `div[data-testid="code-block"]`) + nhịp chờ mở đầu + yêu cầu `stable_cycles >= 1` (có Copy) / `3`–`6` (không Copy) + chỉ bấm Copy trên node mới; dời `capture_response_baseline` xuống ngay trước `submit_text_prompt` (có `wait_for_composer_idle`, hydrate lịch sử khi reload, chống gửi đúp và xác nhận post-condition).

## Chi tiết thay đổi
- `crates/adapters/adapter-gemini/src/url.rs`: thêm `should_navigate_to_gemini_target()` và unit test.
- `crates/adapters/adapter-gemini/src/attachments.rs`: module mới `attach_turn_documents()` và `wait_for_upload_settlement()` tách riêng ảnh (tối đa 3) và tài liệu (tối đa 2).
- `crates/adapters/adapter-gemini/src/observer.rs`:
  - `GeminiResponseBaseline` bổ sung `response_ids: Vec<String>`.
  - Helper JS dùng chung `__getResponseId`, `__getAnswerPanel`, `__cleanResponseClone`, `__findNewResponse`.
  - Tách hàm thuần `is_valid_new_response()` và `is_response_completed()` kèm unit test.
  - `try_copy_new_response(session, baseline)` chỉ click Copy trên phản hồi mới khớp baseline (giữ wrapper `#[cfg(test)] try_copy_latest_response`).
- `crates/adapters/adapter-gemini/src/lib.rs`:
  - Khai báo `pub mod attachments;`, dùng `should_navigate_to_gemini_target`, `wait_for_composer_idle`, `wait_for_existing_conversation_hydrated`, `attach_turn_documents`.
  - Chụp `baseline` và gắn `GenerationNetworkTracker` ngay trước `submit_text_prompt()`.
  - Thêm 2 live-Chrome mock test: `live_mock_gemini_retained_tab_with_query_url_never_returns_previous_response` và `live_mock_gemini_attaches_image_via_image_input_and_waits_for_loading`.
