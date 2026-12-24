# 089 — Lỗi cắt cụt prompt dài trên React Lexical của Gemini WebView & tự đính kèm `.txt`

> ⚡ **TL;DR**
> - **Triệu chứng**: Gửi prompt Markdown dài (~17,943 ký tự) vào Gemini (`helium`) trên Native WebView báo lỗi `Nội dung sau khi nhập vào ... không khớp (độ dài thực 13930 / kỳ vọng 17943, editorKind=contenteditable, dataTestId=prompt-input)`.
> - **Nguyên nhân gốc rễ**: React Lexical trên `WKWebView`/`WebView2` dễ rơi ký tự khi nhận văn bản dài bị chia nhiều chunk (`BulkInsert` 8,192 ký tự) và ưu tiên `execCommand('insertText')` kèm thời gian chờ ngắn trước `ClipboardEvent('paste')`.
> - **Cách sửa**: (1) `adapter-gemini` chủ động đính kèm prompt `> 10,000` ký tự thành tệp `prompt-content.txt` (kèm reactive fallback khi gặp lỗi `"không khớp"` với prompt `> 2,000` ký tự), giữ nguyên nhắc `[[RESP]]...[[/RESP]]`; (2) `hub-cdp` & `webview_host.rs` gửi 1 chunk duy nhất tới `24,000` ký tự, ưu tiên `paste_event` trước `execCommand` trên Lexical dài/nhiều dòng và tăng thời gian chờ settle theo độ dài mà vẫn giữ nguyên bản vá `085`.

- **Trạng thái**: ✅ Đã Confirm
- **Phạm vi**: `crates/adapters/adapter-gemini/src/lib.rs`, `crates/hub-cdp/src/human.rs`, `apps/hub-desktop/src-tauri/src/webview_host.rs`

## Chi tiết kỹ thuật
1. **Tầng `adapter-gemini` (`crates/adapters/adapter-gemini/src/lib.rs`)**:
   - Thêm `count_non_image_documents` và `build_long_prompt_attachment` (tạo tệp `prompt-content.txt`, `text/plain`, `kind = input_file`, rút trích dòng mở đầu tối đa 140 ký tự và giữ nguyên nhắc `[[RESP]]...[[/RESP]]` nếu prompt gốc có dùng).
   - Chủ động đính kèm khi `prompt_to_send > 10,000` ký tự và chưa chạm trần `GEMINI_MAX_DOCUMENT_ATTACHMENTS = 2`.
   - Reactive fallback khi `driver.insert_text(...)` báo lỗi `"không khớp"` với prompt `> 2,000` ký tự chưa đính kèm file dài.
2. **Tầng `hub-cdp` (`crates/hub-cdp/src/human.rs`)**:
   - Trên Native WebView, `BulkInsert` / `Auto` gửi nguyên khối 1 lần lên tới `24,000` ký tự thay vì cắt theo `8,192`.
   - `assign_value_fallback` cho `contenteditable` (non-Quill) ưu tiên `paste_event` (100ms) → `exec_command_insert` (80ms) → `raw_text_content` (40ms).
   - Thêm `contenteditable_settle_wait_ms` cộng thêm `120ms` (`> 2,000` chars) hoặc `260ms` (`> 10,000` chars).
3. **Tầng `webview_host.rs` (`apps/hub-desktop/src-tauri/src/webview_host.rs`)**:
   - Tách `build_webview_insert_text_js` và thêm `preferPasteFirst = !isQuill && (expectedVisGain >= 500 || (text.includes('\n') && expectedVisGain >= 120))`.
   - Nếu `paste` đã làm thay đổi nội dung một phần thì không chạy chồng `execCommand`/`textContent +=` (nhường cho lớp `verify_value` xóa sạch rồi fallback).
   - Chuỗi ngắn và Quill giữ nguyên 100% logic chống lặp ký tự của bản vá `085`.

## Kiểm chứng
- Unit test `scales_contenteditable_settle_wait_with_prompt_length` (`hub-cdp`).
- Unit test `webview_insert_text_js_prefers_paste_for_long_lexical_and_keeps_fix_085_guards` (`hub-desktop/src-tauri`).
- Unit test `builds_long_prompt_txt_attachment_and_preserves_resp_reminder` (`adapter-gemini`).
- Vượt qua `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, và `cargo test` ở cả workspace gốc và `apps/hub-desktop/src-tauri`.

## Kết quả kiểm thử thực tế (`gemini/helium`, Native WebView)
- **Case 1 (Prompt dài `18,173` ký tự / `550` dòng → tự đính kèm `prompt-content.txt`)**: HTTP `200`, `timeToSubmitMs = 5,250ms`, `totalTurnMs = 11,080ms`, phản hồi đúng `END_MARKER_089_7741` (`turn_f2fae029-...`).
- **Case 2 (Prompt vừa `3,619` ký tự / `110` dòng → ưu tiên `paste_event` trên Lexical)**: HTTP `200`, `timeToSubmitMs = 1,875ms`, `totalTurnMs = 9,251ms`, phản hồi đúng `MID_MARKER_089_3392` (`turn_a1668727-...`).
- **Case 3 (Chuỗi ngắn `42` ký tự → chống hồi quy Fix `085`)**: HTTP `200`, `timeToSubmitMs = 1,603ms`, `totalTurnMs = 7,283ms`, phản hồi đúng `OK_085` (`turn_4bf2f0f8-...`).
