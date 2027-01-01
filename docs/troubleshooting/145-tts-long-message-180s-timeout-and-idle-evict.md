# 145 — Đọc TTS VieNeu trên tin nhắn dài bị dừng giữa chừng ở mục `3.2` (mốc `180s`)

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-tts`, `apps/hub-desktop` (`ttsPlayer.ts`)

## ⚡ TL;DR
- **Triệu chứng:** Khi bấm đọc kết quả trên tin nhắn dài ~13.900 ký tự (`assistant:desk_f1cac01b0d39`, message `#1317`, ~9–11,5 phút audio), giọng đọc VieNeu chỉ phát đến khoảng mục `3.2` rồi tự dừng về trạng thái rảnh.
- **Nguyên nhân gốc rễ:** `crates/hub-tts/src/engine.rs` đặt hard total timeout `180s` trên `reqwest::Client` dùng chung cho cả stream, đồng thời `evict_idle()` chạy mỗi `30s` không biết có stream đang mở nên giết luôn sidecar `vieneu` sau đúng `idleTtlSecs = 180s`; phía FE (`ttsPlayer.ts`) lại dồn toàn bộ bài vào 1 HTTP stream và xếp chồng PCM trong `AudioContext`.
- **Cách sửa:** Tách `stream_http` không có hard total timeout (dùng `connect_timeout(15s)` + `STREAM_HEADERS_TIMEOUT(60s)` + `STREAM_CHUNK_IDLE_TIMEOUT(60s)`), thêm `ActiveRequestGuard` + `last_activity` chặn `evict_idle()` khi đang stream/synthesize (có double-check dưới lock), và nâng cấp `ttsPlayer.ts` chia đoạn thông minh (`splitTextForTtsSegments`, ~1.200 ký tự) kèm backpressure bộ đệm `AudioContext` (giữ ~25s audio phía trước, tôn trọng `Pause`/`Stop`).

## Chi tiết thay đổi
1. [engine.rs](../../crates/hub-tts/src/engine.rs):
   - Tách `stream_http` (không đặt `.timeout(...)` toàn phần), bọc gửi request trong `STREAM_HEADERS_TIMEOUT` (60s) và bọc `byte_stream.next()` trong `STREAM_CHUNK_IDLE_TIMEOUT` (60s).
   - Thêm `ActiveRequestGuard` đếm `active_requests: Arc<AtomicUsize>` và cập nhật `last_activity` theo từng chunk; kiểm tra lại dưới `sidecar.lock()` trong `evict_idle()`.
   - Bổ sung 2 unit test: `active_request_guard_blocks_evict_idle_and_releases_on_stream_end` và `synthesize_stream_errors_on_chunk_idle_timeout`.
2. [ttsPlayer.ts](../../apps/hub-desktop/src/lib/ttsPlayer.ts):
   - Thêm `splitTextForTtsSegments(raw, maxChars = 1200)` bóc thẻ nội bộ (`[[STEP]]`, `[[CALL]]`, `[[RESP]]`), giữ nguyên code fence, tách theo đoạn/câu và gộp đuôi quá ngắn.
   - `StreamingTtsPlayer::playVieNeu` duyệt tuần tự các segment, giữ khoảng nghỉ ngắn `0.15s` giữa các segment, bỏ qua segment `400` rỗng sau lọc Markdown khi bài có nhiều segment, và giới hạn bộ đệm `AudioContext` ~25s bằng `waitBeforeNextSegment` (đánh thức tức thì khi `resume()` hoặc `stop()`).

## Kiểm chứng
- Unit test `hub-tts` (bao gồm guard chặn `evict_idle` & timeout từng chunk).
- Kiểm thử script Node kiểm tra `splitTextForTtsSegments` trên message `#1317` đầy đủ từ mục `1` tới `8. Kết luận`.
- Build release `hub-desktop`, khởi động lại và test live `POST /v1/audio/speech` trên segment mục `3.2`/`3.3` và mục `8. Kết luận`.
