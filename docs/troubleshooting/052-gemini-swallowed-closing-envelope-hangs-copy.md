# 052 — Gemini treo không bấm Copy khi nested 3-backtick làm DOM nuốt `</webResponse>`

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `crates/adapters/adapter-gemini/src/observer.rs`, `crates/hub-protocol/src/parser.rs`
> **Nguồn Trello:** [SqUvONXZ](https://trello.com/c/SqUvONXZ)

## ⚡ TL;DR
- **Triệu chứng:** Gemini trả xong câu trả lời chứa ` ```markdown\n<webResponse>...```text...```...```diff...```...</webResponse>\n``` ` (đã hiện nút Copy), nhưng bản Rust bị treo chờ mãi không bấm Copy.
- **Nguyên nhân gốc rễ:** Khi các khối 3-backtick lồng nhau khiến trình duyệt đóng sớm khối ngoài và nuốt thẻ `</webResponse>` ở DOM, `candidate_text` chứa `<webResponse>` mà thiếu `</webResponse>`. Cả `is_response_completed()` lẫn `is_stale_generating_with_copy_settled()` đều chặn `has_unclosed_envelope` vĩnh viễn nên không bao giờ chạy `try_copy_new_response()`.
- **Cách sửa:** Bổ sung `is_swallowed_close_ready_to_copy()` — khi `!effective_generating`, `!net_in_flight`, đã có nút Copy và nội dung đứng im `>= 3s`, cho phép bấm Copy để lấy trọn bản Markdown gốc từ clipboard (giữ nguyên toàn bộ guard chống chốt sớm khi đang stream).

## Kiểm tra lại
- Unit test `swallowed_close_triggers_copy_only_when_idle_with_copy_and_not_generating` trong `observer.rs`.
- Unit test `trello_sq_uv_onxz_gemini_markdown_fence_with_nested_blocks` trong `hub-protocol/src/parser.rs`.
