# 107 — ChatGPT treo polling 180s (node rỗng / `is_new` khóa cứng / `WKWebView` trả rỗng) & nuốt `[[CALL]]` sau fence đa khối `[[RESP]]`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-cdp`, `adapter-chatgpt`, `hub-protocol`

## ⚡ TL;DR
- **Triệu chứng:** Lượt tool 3 trên `chatgpt/gpt-6.3-astra` Temporary Chat (`desk_ad248125d2ec4a4f86ecd579b3f53666`) đã sinh xong 14 lệnh `[[CALL]] read_file` (~12s) nhưng app treo `180s` đến `BrowserIdleTimeout`; ở lần retry (`rp_5519c2db`), model bọc 3 khối `[[RESP]]...[[/RESP]]` bằng fence 9/8 backtick khiến bộ parse nuốt mất 4 lệnh `[[CALL]]` ở khối thứ 2.
- **Nguyên nhân gốc rễ:** (1) `parse_webview_eval_callback` âm thầm đổi chuỗi rỗng `""` từ `WKWebView` thành `Ok(Value::Null)` làm vòng poll reset `consecutive_eval_errors = 0`; (2) `adapter-chatgpt` lấy mù `msgs[msgs.length - 1]` (dễ trúng node rỗng/ẩn), khóa `is_chatgpt_new_assistant_message` bởi `user_count`, thiếu `turn_count`/`last_turn_id` và thiếu snapshot DOM khi timeout; (3) `parser.rs` chỉ bóc outer fence `3..=4` backtick và coi dòng `````````markdown` xen giữa các khối `[[RESP]]` ngoài `in_root` là codeblock bình thường.
- **Cách sửa:** (1) Cho `parse_webview_eval_callback` trả `Err` khi nhận chuỗi rỗng `""` (chỉ chấp nhận literal `"null"`); (2) thêm `js_chatgpt_assistant_dom_helpers` lọc node có nội dung thực, gom cùng `turnContainer`, theo dõi `non_empty_assistant_count`/`assistant_turn_count`/`last_turn_id`, nới `is_chatgpt_new_assistant_message` bằng `ChatGptDomProgress`, coi `!v.is_object()` là lỗi eval và đính kèm snapshot DOM khi timeout/kẹt >15s; (3) mở rộng `try_unwrap_outer_fence` & `strip_leading_fence_before_root_open` cho fence `>= 3` backtick và bỏ qua dòng mở fence ngoài `[[RESP]]` nếu dòng không rỗng kế tiếp bắt đầu bằng `[[RESP]]` để báo đúng `MultipleResponseEnvelopes`.

## Chi tiết thay đổi
1. **`crates/hub-cdp/src/webview_bridge.rs`:**
   - Tách kiểm tra `trimmed.is_empty()` trả `HubError::Upstream` thay vì `Ok(WebviewEvalOutcome::Ready(Value::Null))`; giữ literal `"null"` trả `Ok(Ready(Value::Null))`.
   - Thêm unit test `rejects_empty_webview_eval_callback_as_error`.
2. **`crates/adapters/adapter-chatgpt/src/turn_steps.rs`:**
   - Giữ `assistant_count` là raw count (khớp `read_chatgpt_submit_state`), bổ sung `non_empty_assistant_count`, `assistant_turn_count`, `last_turn_id` vào `ChatGptDomBaselines`.
   - Thêm helper JS dùng chung `js_chatgpt_assistant_dom_helpers` (bỏ qua node rỗng/ẩn cuối DOM, gom các sub-node không rỗng cùng `turnContainer`, tính `lastTextSig` sạch đã loại khối thought/reasoning) và dùng thống nhất ở `read_dom_baselines`, `poll_and_extract_step`, và bước bấm Copy.
   - Đổi `is_chatgpt_new_assistant_message` nhận `&ChatGptDomProgress<'_>` và `&ChatGptDomBaselines`, nhận diện tin mới qua 6 tín hiệu (`count`, `non_empty_count`, `turn_count`, `last_msg_id`, `last_turn_id`, hoặc `last_text_sig` sạch đổi khi `user_count` tăng hoặc baseline sig khác rỗng).
   - Xử lý `Ok(v) if !v.is_object()` và `Err(_)` (dưới 3 lần) bằng `sleep(250ms); continue` thay vì rơi qua `Value::Null`; log `warn` nếu `len > 0 && !generating && !len_changed && !is_new` quá `15s` và đính kèm `last_poll_diag` vào lỗi `BrowserIdleTimeout` / `BrowserHardTimeout`.
   - Cập nhật unit test `detects_new_chatgpt_assistant_message_via_multi_signals`.
3. **`crates/hub-protocol/src/parser.rs`:**
   - `try_unwrap_outer_fence`: đổi `!(3..=4).contains(&fence_len)` thành `fence_len < 3`.
   - `strip_leading_fence_before_root_open`: đổi `(1..=4).contains(&ticks)` thành `ticks >= 1`.
   - `extract_top_level_envelopes`: ở nhánh `!in_root`, khi gặp dòng mở fence mà dòng không rỗng kế tiếp bắt đầu bằng `[[RESP]]`, bỏ qua dòng mở đó thay vì bật `active_fence` (giữ nguyên hành vi bên trong `in_root`).
   - Thêm unit test `detects_multiple_resp_envelopes_separated_by_nested_fences_rp_5519c2db` và `unwraps_single_resp_in_long_outer_fence_and_ignores_example_inside_resp`.
