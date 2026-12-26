# 108 — Vá `dom-markdown` mất xuống dòng trên ChatGPT & tách tầng polling dùng chung (`hub-cdp::response_poll`) cho 5 adapter

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-protocol`, `hub-cdp`, `adapter-chatgpt`, `adapter-claude`, `adapter-m365`, `adapter-ai-studio`, `adapter-duck-ai`

## ⚡ TL;DR
- **Triệu chứng:** Lượt 3 kiểm thử live trên `chatgpt/gpt-6.3-astra` (`turn_20241444`) rơi sang fallback `dom-markdown` bị dính nhãn `Markdown\n\n` và mất xuống dòng (`` ``[[RESP]] ... [[/RESP]]`` ``); đồng thời 4 adapter còn lại (`Claude`, `M365`, `AI Studio`, `Duck.ai`) vẫn copy-paste vòng lặp poll cũ (nuốt `Value::Null`, thiếu kiểm tra `isVis` nút Stop, thiếu snapshot DOM khi timeout).
- **Nguyên nhân gốc rễ:** (1) `markdown.rs` đếm `<code` bằng substring (nhầm `<code-block-header>`), chưa xử lý `<code>` nhiều dòng ngoài `<pre>` và cố định fence `3..=4`; `adapter-chatgpt` chỉ chuẩn hóa `.cm-content` mà chưa chuẩn hóa `code` bọc bởi `.contain-inline-size` và chưa retry bấm Copy khi lần 1 không vào clipboard; (2) thiếu một tầng polling state machine dùng chung cho 5 adapter không có `GenerationNetworkTracker`.
- **Cách sửa:** (1) Thêm `count_exact_code_open_tags`, `compute_safe_code_fence`, `normalize_multiline_code_blocks_for_htmd` (hỗ trợ fence động `>= 3` backtick) trong `markdown.rs`, nâng cấp `serializeHtmlPreservingCodeBlocks` và retry bấm Copy 1 lần trong `adapter-chatgpt`; (2) tạo `crates/hub-cdp/src/response_poll.rs` (Template Method nhẹ theo Composition: `DomTurnBaseline`, `is_new_assistant_response`, `eval_poll_json_object`, `DomPollStateMachine`, `poll_dom_response`) và chuyển đồng bộ 5 adapter sang dùng chung (giữ nguyên `adapter-gemini/src/observer.rs`).

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/markdown.rs`:**
   - Thêm `count_exact_code_open_tags`, `find_next_exact_code_open` để bỏ qua thẻ giả `<code-block>`, `<code-block-header>`.
   - Thêm `compute_safe_code_fence` tính độ dài backtick an toàn động (`>= 3`, tối thiểu `4` khi chứa ```` ``` ```` hoặc `[[RESP]]`).
   - Thêm `normalize_multiline_code_blocks_for_htmd` bảo toàn xuống dòng cho khối `<code>` nhiều dòng không nằm trong `<pre>`.
   - Trong `convert_html_preserving_pre_blocks`: chấp nhận `ticks >= 3` và ưu tiên khớp đóng `\n{fence}</p>`.
   - Bổ sung unit test `preserves_newlines_for_non_pre_multiline_code_and_ignores_code_header_tags`.
2. **`crates/hub-cdp/src/response_poll.rs` & `lib.rs`:**
   - Định nghĩa `DomTurnBaseline`, `DomTurnProgress`, `is_new_assistant_response` (6 tín hiệu), `eval_poll_json_object` (chặn `Value::Null` / không phải object), `DomPollStateMachine`, `poll_dom_response` (timeout kèm full `last_poll_diag`, cảnh báo `is_new=false` sau `15s`, tự chốt `stale_generating_with_copy_timeout`, hỗ trợ `no_start_timeout`, `extra_activity_metric`, `can_finalize`).
   - Kèm 9 unit test xác định cho toàn bộ nhánh state machine.
3. **Di trú 5 adapter sang `hub-cdp::response_poll`:**
   - **`adapter-chatgpt`:** dùng `DomTurnBaseline`/`poll_dom_response`, nâng cấp `serializeHtmlPreservingCodeBlocks` thay thế toàn bộ khung `pre`/`.contain-inline-size` quanh `<code>`, và thử bấm Copy lại 1 lần (`300ms` + `800ms`) trước khi fallback `dom-markdown`.
   - **`adapter-claude`:** đổi `ClaudeDomBaselines = DomTurnBaseline`, lọc node rỗng cuối DOM, kiểm tra `isVis` cho cả `CLAUDE_ASSISTANT_STREAMING` lẫn `CLAUDE_STOP_BUTTON`, dò `hasCopy`, dùng `poll_dom_response` (`stale_generating_with_copy_timeout: 6s`).
   - **`adapter-m365`:** đọc `DomTurnBaseline` (giữ `assistant_count` thô cho `submit_m365_prompt_verified`), lọc node rỗng, kiểm tra `isVis` nút Stop, dùng `poll_dom_response`.
   - **`adapter-ai-studio`:** đọc `DomTurnBaseline` cho non-thought turns, truyền `extra_activity_metric: thought_len`, `can_finalize: !has_unclosed_envelope`, bỏ `.innerText` trên clone detach, dùng `poll_dom_response`.
   - **`adapter-duck-ai`:** dùng `poll_dom_response` với `no_start_timeout: 45s`, `stale_generating_with_copy_timeout: 6s`, giữ kiểm tra `limitText` và `announced_done`.
