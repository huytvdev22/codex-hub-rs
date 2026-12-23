# 076 — Gemini WebView lỗi `BrowserIdleTimeout (3500ms)` khi poll DOM nặng lúc đang sinh song song

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/adapters/adapter-gemini/src/observer.rs`

## ⚡ TL;DR
- **Triệu chứng:** Khi chạy nhiều lượt Gemini Web `helium` song song có phản hồi dài (`12KB–16KB+`) trên Native WebView (`WKWebView`), một số turn đột ngột lỗi giữa chừng (`18s`–`50.7s`) với thông báo `Quá thời gian chờ phản hồi từ trình duyệt (3500ms): Quá thời gian chờ phản hồi JS từ Native WebView 'wv-gemini-...'`.
- **Nguyên nhân gốc rễ:** Vòng lặp `observe_gemini_response` gọi `read_dom_status(session, baseline).await?` không có vùng đệm chịu lỗi nên chỉ 1 nhịp poll bị `WKWebView` khựng > `3500ms` là hủy cả turn; đồng thời `read_dom_status` chạy dày mỗi `160ms` và luôn `cloneNode(true)` (tối đa 2 lần) + đọc `innerHTML` / `innerText` toàn khối response ngay cả khi đang sinh.
- **Cách sửa:** Bổ sung cơ chế chịu lỗi tạm thời (`consecutive_eval_errors`, retry tối đa `< 4` lần với delay `350ms`, fail-fast khi `session.is_closed()` hoặc gặp lỗi đóng/mất cửa sổ/quota/auth), nâng timeout eval DOM riêng của Gemini lên tối thiểu `8000ms` (`capture_response_baseline`, `read_dom_status`, `try_copy_new_response`), tách nhánh `lightweightStreaming` (`isGenerating && !hasCopyControl`) bỏ `innerHTML`/`innerText`/`outsideClone`, và giãn nhịp poll thích ứng (`220ms` ngắn / `320ms` dài >= `4000` bytes / `160ms` khi dừng sinh).

## Chi tiết thay đổi
- `crates/adapters/adapter-gemini/src/observer.rs`:
  - Hằng số `GEMINI_DOM_POLL_TIMEOUT_MS = 8_000`, `MAX_CONSECUTIVE_EVAL_ERRORS = 4`, `POLL_ERROR_RETRY_DELAY = 350ms`.
  - Helper thuần: `gemini_dom_eval_timeout`, `should_retry_poll_error`, `compute_poll_interval`, `build_dom_status_js`.
  - Khi `isGenerating && !hasCopyControl` và `!answerPanel`, giữ `rawText = ''` để không dính nhãn `Thinking...` làm sai `isThinking`.
  - Khi `!isGenerating || hasCopyControl`, giữ nguyên nhánh trích xuất đầy đủ (`__cleanResponseClone`, `singleCodeBlockText`, `rawHtml`, `rawText`) để đảm bảo độ chính xác cho `is_stale_generating_with_copy_settled` và `is_swallowed_close_ready_to_copy`.
- Unit tests:
  - `poll_error_retry_respects_closed_session_and_consecutive_limit`
  - `adaptive_poll_interval_slows_down_for_long_streaming_responses`
  - `dom_status_js_uses_lightweight_streaming_branch_before_full_extraction`
