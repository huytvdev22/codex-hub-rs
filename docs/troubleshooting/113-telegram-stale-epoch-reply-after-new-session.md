# 113 — Telegram lệch phiên (`epoch`): phản hồi phiên cũ lọt xuống dưới thông báo tạo phiên mới (`/new`)

**Trạng thái:** ✅ Đã Confirm  
**Phạm vi:** `hub-assistant`, `hub-telegram`

## ⚡ TL;DR
- **Triệu chứng:** Sau khi tạo phiên hội thoại mới trên Telegram (`🆕 Đã tạo phiên hội thoại mới`), câu trả lời của tin nhắn gửi sát trước đó vẫn rơi xuống ngay bên dưới, khiến người dùng trả lời nối tiếp (`"có"`, `"gửi đi"`) nhưng lại đi vào phiên trống mới và AI báo chưa có nội dung.
- **Nguyên nhân gốc rễ:** `/new`, callback `cmd:new` và `apply_model_override` khi đổi provider chỉ tăng `epoch` mà không hủy lượt đang chạy/xếp hàng của `epoch` cũ; `run_assistant_turn` không hậu kiểm `epoch` trước khi chạy hay trước khi gửi phản hồi; và `WebTurnEngine::cancel_turn` bỏ lọt tín hiệu hủy nếu task chưa kịp vào `execute_turn` (đang gửi placeholder `⏳` hoặc chạy `get_or_discover_mcp_tools()`).
- **Cách sửa:** Bổ sung `cancel_rx` trong `AssistantChatOptions` để ngắt sớm trước khi ghi SQLite / vào `execute_turn`, hợp nhất `reset_session_and_cancel_active` tại cả 3 điểm reset phiên (kèm nhả lock đúng thứ tự), và gắn 3 chốt chặn `epoch fence` (Gate 1/2/3 + chặn `progress_task`) trong `run_assistant_turn`.

## Bằng chứng chẩn đoán (`diagnostics-analyzer`)
- Turn trace 1 (`hi`): gắn `threadId` thuộc `epoch` cũ (`sessionAction: "new"`, `profile` cũ) dù `telegram-state.json` đã tăng sang `epoch + 1` khoảng 2 giây trước thời điểm `append_message` ghi tin user vào SQLite.
- Turn trace 2 & 3 (`có`, `gửi đi`): đi vào `epoch + 1` (`FirstHandshake` trên một profile khác, hoàn toàn không có ngữ cảnh của câu hỏi *"có thử chụp màn hình lại không?"*).

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/lib.rs`**
   - Thêm `cancel_rx: Option<tokio::sync::watch::Receiver<bool>>` vào `AssistantChatOptions` (và cập nhật `Debug`).
   - Kiểm tra hủy sớm trước `get_or_discover_mcp_tools()`, bọc `get_or_discover_mcp_tools()` bằng `tokio::select!` khi có `cancel_rx`, kiểm tra lại trước `record_thread_with_source` / `append_message` (không ghi tin rác vào SQLite) và đầu mỗi bước lặp.
   - Khi gọi `self.engine.execute_turn(...)`, chạy kèm watcher nhỏ gọi `engine.cancel_turn(&turn_id)` nếu `cancel_rx` chuyển `true` (không drop ngang future để `WebTurnEngine` dọn surface sạch sẽ).
2. **`crates/hub-telegram/src/state.rs`**
   - Thêm `TelegramStateStore::get_thread(&self, thread_key: &str) -> Option<TelegramThreadRecord>` tra cứu O(1).
3. **`crates/hub-telegram/src/lib.rs`**
   - Mở rộng `ActiveTelegramTurn` thêm `epoch` và `cancel_tx`.
   - Thêm `is_thread_epoch_stale`, `clear_active_turn_if_match`, `stop_active_turn_for_thread` (gửi cả `cancel_tx` lẫn `engine.cancel_turn`), `reset_session_and_cancel_active` (nhả lock `state_store` trước khi lấy `active_turns_by_thread`), `dismiss_stale_placeholder`.
   - Áp dụng `reset_session_and_cancel_active` cho `/new` | `/reset` và `cmd:new`; bổ sung hủy lượt cũ trong `apply_model_override` khi đổi provider và ghi chú cho `/model <id>`.
   - Lắp 3 chốt chặn `epoch` trong `run_assistant_turn`:
     - **Gate 1:** sau `thread_lock.lock().await`, trước khi gửi placeholder `⏳`. Đăng ký `active_turns_by_thread` ngay trước khi gửi `⏳`.
     - **Gate 2:** sau khi gửi `⏳`, trước khi spawn task tiến độ và gọi `run_text_chat_with_options` (giữ thông báo `"Bạn đã dừng câu trả lời."` khi `/stop` trong cùng phiên).
     - **Gate 3:** sau khi `run_text_chat_with_options` trả về, trước khi gửi phản hồi cuối (xóa/chỉnh placeholder cũ, không tăng `processed_messages`). Đồng thời kiểm tra `is_thread_epoch_stale` trong `progress_task`.

## Kiểm thử
- `hub-assistant`: `run_text_chat_with_pre_cancelled_rx_aborts_before_writing_sqlite`.
- `hub-telegram`: `stale_epoch_turn_aborts_before_running_and_delivers_nothing`, `reset_session_cancels_active_turn_and_suppresses_stale_reply`, `provider_switch_reset_cancels_active_turn`.
- Cổng kiểm định `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
