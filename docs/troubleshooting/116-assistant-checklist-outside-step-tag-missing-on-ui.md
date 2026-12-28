# 116 — Checklist GFM đặt ngoài `[[STEP]]...[[/STEP]]` bị bỏ rơi, không hiển thị Unified Stepper Timeline trên UI (`rp_de9f3563`)

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-assistant` (`lib.rs`), `hub-protocol` (`assistant_templates.rs`)

## ⚡ TL;DR
- **Triệu chứng:** Trong thread `review` (`assistant:desk_1966c5e75e8b`), Gemini trả về checklist 4 bước kèm `[[STEP]]step: 2[[/STEP]]` và các lệnh `[[CALL]]`, nhưng UI Codex Hub Chat chỉ hiện nhóm tool phẳng (`Đã đọc 7 tệp, liệt kê 2 lần`) mà không hiển thị các bước/checklist.
- **Nguyên nhân gốc rễ:** Model đặt 4 dòng checklist GFM trần ở **bên ngoài** thẻ `[[STEP]]...[[/STEP]]` (`rp_de9f3563`, `rp_881e3c28`), còn bên trong `[[STEP]]` chỉ ghi `step: 2` / `step: 3`; `StrictResponseParser` đưa checklist vào `commentary`, trong khi `hub-assistant` chỉ parse `step_note` (trả `AdvanceTo` lên `active_steps` rỗng nên bị bỏ qua) và prompt chưa minh họa rõ phải bọc checklist bên trong `[[STEP]]...[[/STEP]]`.
- **Cách sửa:** Thêm `apply_step_note_with_commentary_fallback` trong `hub-assistant/src/lib.rs` (tự cứu hộ checklist GFM hợp lệ `>= 2` dòng checkbox từ `commentary` khi `step_note` không phải `Checklist`, rồi áp tiếp `AdvanceTo`/`Focus`), và cập nhật `assistant_templates.rs` nêu rõ ví dụ bọc trọn checklist bên trong `[[STEP]]...[[/STEP]]`.

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/lib.rs`:**
   - Thêm hàm `pub fn apply_step_note_with_commentary_fallback(...)`: chỉ lấy `commentary` khi `parse_step_note_content` trả `ParsedStepNote::Checklist` (`>= 2` dòng checkbox GFM) và `step_note` không phải là `Checklist`; nạp checklist vào `active_steps` trước rồi áp tiếp `AdvanceTo` / `Focus` từ `step_note`.
   - Thay thế logic xử lý `step_note` trong nhánh `TurnOutcome::ToolCalls` để dùng helper mới; giữ nguyên `reconcile_step_timings`, gán `ev.checklist_step_index = Some(0)` cho tool trước đó và phát `StepsUpdated` / `FocusUpdated`.
2. **`crates/hub-protocol/src/assistant_templates.rs`:**
   - Cập nhật `ASSISTANT_TOOL_RESULT_HEADER` và `build_assistant_text_relay_protocol`: hướng dẫn rõ phải đặt checklist GFM trọn bên trong cặp thẻ `[[STEP]]...[[/STEP]]` kèm ví dụ mẫu, và chỉ dùng `[[STEP]]step: N[[/STEP]]` sau khi đã gửi checklist trong `[[STEP]]` ở lượt trước.

## Unit tests & kiểm định
- Unit test mới trong `crates/hub-assistant/src/lib.rs`: `rescues_gfm_checklist_from_commentary_with_advance_step_note` (mô phỏng đúng `rp_de9f3563` và `rp_881e3c28`, kiểm tra checklist trần không có `[[STEP]]`, lời dẫn bình thường không tạo checklist giả, và không ghi đè khi `step_note` đã có checklist).
- Cổng kiểm định (`fmt`, `clippy -D warnings`, `test`) và `cargo build --release` cho cả workspace gốc lẫn `apps/hub-desktop/src-tauri`: exit code `0`.
