# 093 — Unified Stepper Timeline, định dạng thời gian dễ đọc & chặn gộp nhiều `[[PATCH]]` chứa `${...}` (`rp_2963b3e9`)

⚡ TL;DR
- **Triệu chứng:** Khi Gemini gom 4 file `[[PATCH]]` có `${...}` vào 1 phản hồi (`rp_2963b3e9`), bộ render KaTeX trên web gộp mất xuống dòng gây `InvalidPatchEnvelope` (mất oan `208s`); trên UI, checklist và danh sách tool bị tách 2 khối rời và thời gian hiện số giây thô (`354s`, `Worked 567.8s`).
- **Nguyên nhân gốc rễ:** Prompt `apply_patch_block` cho phép đặt nhiều `[[PATCH]]` trong cùng 1 lượt; backend chưa đo thời gian thực từng bước checklist hay gắn tool vào từng bước; UI chưa có helper format phút/giờ và render `LiveStepsCard` + `ToolActivityCard` tách biệt.
- **Cách sửa:** Siết prompt/retry yêu cầu mỗi lượt 1 khối `[[PATCH]]` cho 1 file (đặc biệt khi có `$` / `${...}`); bổ sung `elapsedMs`/`startedAtMs` cho `StepChecklistItem` và `checklistStepIndex`/`durationMs` cho `ToolExecutionRecord`; hợp nhất thành Unified Stepper Timeline tự thu gọn bước đã xong kèm `formatDurationHuman` (`5p 54s`, `Đã làm trong 9p 28s`).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi:** `hub-protocol`, `hub-assistant`, `hub-api`, `apps/hub-desktop`

## Chi tiết thay đổi
- **`crates/hub-protocol/src/assistant_templates.rs`:** Yêu cầu mỗi lượt chỉ gửi đúng 1 khối `[[PATCH]]` cho 1 file (đặc biệt khi tạo file mới hoặc có `$` / `${...}`); bổ sung nhánh retry riêng cho `InvalidPatchEnvelope` / `InvalidPatchGrammar` hướng dẫn tách từng file một.
- **`crates/hub-protocol/src/parser.rs`, `crates/hub-assistant/src/lib.rs`, `crates/hub-api/src/assistant_chat_routes.rs`:** Mở rộng `StepChecklistItem` (`elapsedMs`, `startedAtMs`), `ToolExecutionRecord` (`checklistStepIndex`, `durationMs`), `RunningToolSnapshot` và SSE `tool_start`/`tool_done`; thêm `current_checklist_step_index`, `reconcile_step_timings`, `finalize_step_timings` tính thời gian wall-clock thực từng bước.
- **`apps/hub-desktop`:** Thêm `lib/formatDuration.ts`; nâng cấp `LiveStepsCard.tsx` thành Unified Stepper Timeline (trục dọc nối các chấm, bấm chấm hoặc dòng tiêu đề thu gọn/mở rộng, mặc định tự mở bước đang chạy & bước lỗi, tương thích ngược tin nhắn cũ); tách `ToolExecutionRows` trong `ToolActivityCard.tsx`; cập nhật `AssistantChatTab.tsx` và `.steps-tl-*` trong `workspace.css`.
