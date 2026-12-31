# 144 — ChatGPT prompt dài timeout trên Native WebView (`step == 0`), lỗi bị nuốt ngầm & thiếu `trace_attempts`

## ⚡ TL;DR
- **Triệu chứng:** Thread `assistant:desk_f1cac01b0d39` gửi prompt 46.599 ký tự sang `chatgpt/gpt-6.2-sol` thì sau `180,5s` (`rp_8b774a7e-8430-477d-a254-2cf8049472ed`) không có kết quả và cũng không hiển thị lỗi gì trên UI; file trace chỉ hiện 1 attempt.
- **Nguyên nhân gốc rễ:** (1) `adapter-chatgpt` nhồi thẳng 46.599 ký tự vào ProseMirror trên `WKWebView` (6 chunk `execCommand('insertText')`, timeout `10s`) thay vì đóng gói `prompt-content.txt`; (2) `persist_interrupted_on_error` không lưu lỗi vào SQLite khi chết ở `step == 0` (`!is_cancel && !has_partial`), còn `markOptimisticError` ở FE thoát sớm khi user đang mở thread khác; (3) `record_failure` hardcode `attempts: vec![Attempt 1]` thay vì lưu mảng `trace_attempts`.
- **Cách sửa:** (1) Tự đóng gói `prompt-content.txt` trên `adapter-chatgpt` khi `> 24.000` ký tự (có fallback reactive `>= 8.000` ký tự khi timeout/`không khớp`, selector dự phòng `CHATGPT_ANY_FILE_INPUT`, timeout `25s` cho `> 12.000` ký tự); (2) Lưu bản ghi lỗi `step == 0` vào SQLite kèm `tool_summary: { "version": 2, "turnError": true, "errorMessage": ... }` (không set `interrupted: true`), lọc sạch khỏi lịch sử gửi AI (`load_thread_prior_history_with_limit`, `side_question.rs`, `collect_referenced_context`) và hiển thị bằng `.chat-msg-error-bar` + nút **Thử lại** trên `AssistantChatTab.tsx`; (3) Truyền `&trace_attempts` vào `record_failure`.

**Trạng thái:** ⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
1. **`crates/adapters/adapter-chatgpt/`**
   - `selectors.rs`: thêm `CHATGPT_ANY_FILE_INPUT`.
   - `lib.rs`: thêm `CHATGPT_LONG_PROMPT_ATTACH_THRESHOLD_CHARS` (`24_000`), `CHATGPT_REACTIVE_ATTACH_MIN_CHARS` (`8_000`), `CHATGPT_MAX_DOCUMENT_ATTACHMENTS` (`2`), `count_non_image_documents`, `build_long_prompt_attachment` (kèm nhắc 4-backtick `[[RESP]]` khi cần) + unit test.
   - `turn_steps.rs`, `saved_mode.rs`, `temporary_mode.rs`: đính kèm chủ động qua `attach_chatgpt_files` (fallback `CHATGPT_ANY_FILE_INPUT`), tăng timeout `insert_text` lên `25s` cho prompt `> 12.000` ký tự, fallback reactive xóa composer & đính kèm `.txt` khi `BrowserIdleTimeout` hoặc `"không khớp"`.
2. **`crates/hub-assistant/` & `crates/hub-api/`**
   - `harness.rs` & `lib.rs`: thêm `build_turn_error_summary_json`, `is_turn_error_summary` (re-export ra ngoài crate).
   - `turn_loop.rs`: `persist_interrupted_on_error` lưu mọi lỗi không phải ephemeral (giữ nguyên nhánh dừng chủ động `"Bạn đã dừng câu trả lời."` với `tool_summary = None` và nhánh checkpoint `interrupted: true` khi `has_partial`); `load_thread_prior_history_with_limit` lọc bỏ bản ghi `turnError: true`.
   - `side_question.rs` & `assistant_chat_routes.rs`: bỏ qua bản ghi `turnError: true` khi gom ngữ cảnh hội thoại cũ.
   - `tests/loop_and_mcp_tests.rs`: thêm test `step0_turn_error_persists_with_flag_and_is_excluded_from_prior_history`.
3. **`apps/hub-desktop/src/components/AssistantChatTab.tsx`**
   - `parseToolSummary` đọc thêm `turnError` và `errorMessage`.
   - `MessageRow` render `.chat-msg-error-bar` + nút **Thử lại** khi `turnError == true` (tái sử dụng style có sẵn trong `chat.css`), ẩn TTS dư thừa và không nhận nhầm là checkpoint resume.
   - `syncCheckpointOrMarkError` bắn toast lỗi ngay cả khi server đã lưu bản ghi `turnError` mới; `onTurnFinished` dự phòng toast lỗi nếu `!ev.ok && !ev.cancelled && ev.error && !ev.assistantMessage`.
4. **`crates/hub-turn-engine/src/engine.rs`**
   - `record_failure` nhận `prior_attempts: &[TurnTraceAttempt]` và ghi đầy đủ lịch sử retry/rollover + attempt lỗi cuối.
   - Thêm unit test `record_failure_preserves_all_prior_retry_and_rollover_attempts`.

## Ghi chú kiểm định
- Không đụng `preferPasteFirst` của ProseMirror trong `webview_host.rs` để giữ nguyên fix `#101` cho Claude.
- Đã kiểm tra giữ nguyên hành vi `manual_stop_persists_assistant_notice_message` và `precancel`.
