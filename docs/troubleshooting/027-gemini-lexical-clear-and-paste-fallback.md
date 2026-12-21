# `027` — Sửa lỗi cộng dồn `+10` ký tự và fallback `ClipboardEvent('paste')` trên React Lexical Gemini

> **Trạng thái:** ✅ Đã Confirm  
> **Crate / Adapter:** `hub-cdp` / `adapter-gemini`

## ⚡ TL;DR
- **Triệu chứng:** Trên `v1.4.4`, gọi Gemini `helium` prompt `606` ký tự nhiều dòng vẫn lỗi `không khớp (độ dài thực 25 → 35 → 45 → 55 → 65 → 75 / kỳ vọng 606)` — tăng đúng **`+10` ký tự** (`head 6 + tail 4` của `PasteHybrid`) qua mỗi lượt retry.
- **Nguyên nhân gốc rễ:** Trên UI React Lexical (`[data-test-id="prompt-input"]`) của Gemini Windows Chrome 159: (1) `Input.insertText` và `document.execCommand('insertText')` chuỗi nhiều dòng đều bị bỏ qua; (2) `clear_selector_value` dùng `el.textContent = ''` không xóa được `EditorState` nội bộ nên chữ cộng dồn qua từng lượt; (3) `composer_text_matches` của `026` chỉ chặn dưới (`>= 90%`) mà không chặn trên nên dễ lọt nhân đôi `2x` (`10351 / 5177`).
- **Cách sửa:** Thêm `CdpPageSession::select_all_and_delete()` (trusted `rawKeyDown` `commands: ["selectAll"]` + chờ `30ms` + `Backspace`), chọn phần tử hiển thị đầu tiên (`__resolveEl`), xóa sạch trước mỗi lớp fallback trong `assign_value_fallback` (thêm lớp `ClipboardEvent('paste')` với `DataTransfer` in-memory không đụng clipboard OS), thêm chặn trên `<= 125%` + `strip_whitespace_and_zero_width` trong `composer_text_matches`, và gắn metadata DOM an toàn vào thông báo lỗi.

## Chi tiết thay đổi
- `crates/hub-cdp/src/session.rs`: thêm `select_all_and_delete()` (`modifiers: 4` macOS / `2` Win & Linux).
- `crates/hub-cdp/src/human.rs`:
  - Helper `__resolveEl` & `__detectEditorKind` cho `scroll_and_read_box`, `focus_selector`, `clear_selector_value`, `read_selector_state`, `assign_value_fallback`.
  - `clear_selector_value` bỏ qua nhanh nếu ô đã trống; với `contenteditable` (non-Quill) gọi `select_all_and_delete()` trước rồi mới fallback Range `selectAll` + `execCommand('delete')` / `replaceChildren()`.
  - `assign_value_fallback` thử lần lượt (`quill_fragment` nếu Quill → `exec_command_insert` → `paste_event` in-memory → `raw_text_content`) và **luôn gọi `clear_selector_value` trước mỗi lớp**.
  - `composer_text_matches` bổ sung `strip_whitespace_and_zero_width` và chặn trên `act_len <= exp_len * 1.25`.
  - Lỗi mismatch kèm metadata DOM an toàn (`editorKind`, `tag`, `dataTestId`, `found`, `innerTextLen`, `textContentLen`).
- `crates/adapters/adapter-gemini/src/lib.rs`: thêm live-Chrome test `live_mock_gemini_inserts_into_strict_lexical_via_paste_event_and_clears_between_turns` kiểm chứng cả `606` (`PasteHybrid`) và `> 5000` (`BulkInsert`) liên tiếp trên cùng tab.
