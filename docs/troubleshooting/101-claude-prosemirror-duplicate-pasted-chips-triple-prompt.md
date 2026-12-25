# 101 — Claude Web bị đính kèm 2 thẻ `Pasted · N lines` và gửi lặp 3 lần prompt

> ⚡ **TL;DR**
> - **Triệu chứng:** Khi gửi prompt dài trên Claude (Native WebView), giao diện hiện **2 thẻ `Pasted · 92 lines`** kèm thêm **nguyên văn 92 dòng** ngay trong tin nhắn người dùng (gấp 3 lần prompt, tốn 3x quota/context).
> - **Nguyên nhân gốc rễ:** Fix `#089` ưu tiên `ClipboardEvent('paste')` trước `execCommand('insertText')` cho mọi editor không phải Quill; trên ProseMirror của Claude, sự kiện `paste` dài bị chuyển thành chip `Pasted` làm rỗng ô nhập khiến `verify_value` tưởng lỗi và nhảy vào `assign_value_fallback` (lại bắn `paste` lần 2 rồi mới fallback `exec_command_insert`).
> - **Cách sửa:** Phân loại riêng `prosemirror` (`.ProseMirror` hoặc `data-testid="chat-input"`) trong cả `build_webview_insert_text_js` (`webview_host.rs`) lẫn `__detectEditorKind` / `contenteditable_fallback_strategies` (`hub-cdp/src/human.rs`) để ProseMirror luôn ưu tiên `execCommand('insertText')` trước, giữ nguyên `paste` ưu tiên cho Gemini React Lexical.

**Trạng thái:** ⏳ Chờ User Test & Confirm

## Chi tiết thay đổi
- `apps/hub-desktop/src-tauri/src/webview_host.rs`: thêm `isProseMirror` và đổi `preferPasteFirst = !isQuill && !isProseMirror && ...`; cập nhật unit test `webview_insert_text_js_prefers_paste_for_long_lexical_and_keeps_fix_085_guards`.
- `crates/hub-cdp/src/human.rs`:
  - `__detectEditorKind` trả `'prosemirror'` cho `.ProseMirror` / `data-testid="chat-input"`.
  - `clear_selector_value` hỗ trợ cả `"prosemirror"`.
  - Tách `contenteditable_fallback_strategies`: `"prosemirror"` ưu tiên `exec_command_insert` → `raw_text_content` → `paste_event`; `"contenteditable"` (Gemini Lexical) giữ nguyên `paste_event` → `exec_command_insert` → `raw_text_content`.
  - Thêm unit test `prioritizes_exec_command_for_prosemirror_and_paste_for_lexical`.
