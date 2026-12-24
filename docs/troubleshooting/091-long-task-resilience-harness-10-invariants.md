# 091 — Tác vụ dài bị treo stream, mất tiến độ UI, quên checklist và đính kèm `.zip` ngoài ý muốn

⚡ TL;DR
- **Triệu chứng:** Tác vụ dài trên Gemini dễ kẹt stream tới hard timeout `360s`, đứt mạch do nút Stop kẹt ở lượt trước, UI hiện lỗi đỏ làm mất hiển thị tiến độ 30 tool đã lưu trong SQLite, AI không tạo checklist và kết quả `read_file` song song quá lớn bị server Gemini nén thành `.zip`.
- **Nguyên nhân gốc rễ:** `observer.rs` reset `last_activity` vô điều kiện khi cờ `is_generating`/`is_thinking` bật; `engine.rs` không retry lỗi tạm thời; `hub-assistant` giới hạn `12` bước, xóa `latest_user_instruction` không có `task_anchor`, thiếu cổng kiểm chứng/resume ground-truth; `assistant_prompt.rs` không giới hạn ngân sách tổng `[[RESULT]]`; UI không reload checkpoint từ SQLite khi `onError`.
- **Cách sửa:** Triển khai bộ khung Long-Task Resilience Harness gồm 10 bất biến (`INV-01` → `INV-10`), đặc tả tại [LONG_TASK_HARNESS.md](../architecture/LONG_TASK_HARNESS.md); trong đó `INV-07` (Context Rollover sang chat web mới) **chỉ đóng vai trò backup khẩn cấp** sau khi cả 2 lần retry cùng URL đều thất bại.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi:** `adapter-gemini`, `hub-turn-engine`, `hub-core`, `hub-protocol`, `hub-assistant`, `apps/hub-desktop`

## Chi tiết thay đổi chính
- **`INV-01` (`hub-assistant`):** Nâng `MAX_ASSISTANT_TOOL_STEPS` từ `12` lên `40`.
- **`INV-02` (`hub-protocol`):** Cập nhật `assistant_templates.rs` yêu cầu checklist GFM (3–8 mục) trong `[[STEP]]` cho tác vụ nhiều phần hoặc sửa `>= 2` file; nhắc cập nhật `[[STEP]]` ở `ASSISTANT_TOOL_RESULT_HEADER`.
- **`INV-03` (`hub-core`, `hub-protocol`, `hub-assistant`):** Thêm `NormalizedCodexRequest.task_anchor`, bơm vào các phase prompt chính (`FirstHandshake`, `Conversation`, `ToolResultContinuation`, `ToolErrorFeedback`, `UserInputAnswer`) khi `step >= 2`, có `active_steps`, tác vụ phức tạp chưa có checklist hoặc `consecutive_failed_batches >= 3`.
- **`INV-04` (`hub-protocol`):** Thêm thuật toán water-filling `format_budgeted_assistant_tool_results` với `DEFAULT_ASSISTANT_TOOL_RESULTS_BUDGET_CHARS = 23_500`; giữ nguyên 100% kết quả ngắn, cắt giữa (65% đầu / 35% cuối) kết quả dài kèm gợi ý `start_line`/`end_line` cho `read_file`.
- **`INV-05` (`adapter-gemini`, `hub-turn-engine`):** `wait_for_composer_idle` chủ động bấm Stop (`>= 6s`) rồi reload (`>= 10s`); `engine.rs` tự retry 2 lần trên cùng URL (`transient_retry_1`, `transient_retry_2`), không retry khi `cancelled`, `SafeguardBlocked` hoặc CAPTCHA.
- **`INV-06` (`hub-assistant`, `apps/hub-desktop`):** Lưu `interrupted: true`, `originalGoal`, `lastToolOutput` và checklist dự phòng từ `focus_trail` khi bị gián đoạn hoặc chạm trần 40 bước; UI reload SQLite khi `onError` thay vì ghi đè lỗi đỏ lên bong bóng user.
- **`INV-07` (`hub-turn-engine` — Backup Only):** Chỉ rollover sang đoạn chat web mới (kèm ngữ cảnh khôi phục `FirstHandshake`) sau khi cả 2 lần retry cùng URL đều thất bại (tối đa 1 lần/turn, trace outcome `emergency_rollover_backup`).
- **`INV-08` (`hub-assistant`, `apps/hub-desktop`):** Cổng `Verification-Before-Done` nhắc tối đa 1 lần khi sửa code chưa chạy lệnh kiểm chứng pass hoặc còn `>= 2` bước pending; Resume tự khôi phục `active_steps`, `originalGoal`, `git status --short` + `git diff --stat` và `lastToolOutput`; thêm thanh `.chat-checkpoint-bar` (`Tiếp tục làm tiếp`).
- **`INV-09` (`adapter-gemini`):** Dead-stream detector theo tiến triển DOM thật (`thought_signature` / `candidate_text`); stall text `45s` / thinking `150s` → bấm Stop và trả `BrowserIdleTimeout`.
- **`INV-10` (`hub-assistant`):** Theo dõi `consecutive_failed_batches`, bơm cảnh báo đổi chiến lược vào `task_anchor` khi `>= 3` lô lỗi liên tiếp.
