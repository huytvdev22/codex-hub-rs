# 079 — M365 Copilot không gửi được tin nhắn & không chuyển đúng chế độ (`Auto` / `Quick` / `Think`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/adapters/adapter-m365/src/lib.rs`

## ⚡ TL;DR
- **Triệu chứng:** Trên Native WebView M365 Copilot, prompt đã điền vào ô chat nhưng nút mũi tên `↑` không được bấm gửi khiến giao diện treo `Đang suy nghĩ & sinh câu trả lời...` (`115s+`); đồng thời chế độ trên giao diện không khớp mode đang chọn (kẹt ở `Auto` dù chọn `Think deeper`, hoặc không chuyển về lại `Auto`).
- **Nguyên nhân gốc rễ:** `M365_SEND_BUTTON` quá hẹp (`aria-label="Send"` khớp chính xác) và submit kiểu fire-and-forget không kiểm chứng; nhánh chọn mode bỏ qua `M365CapabilityMode::Auto`, và `select_m365_mode` thiếu chuỗi sự kiện Fluent UI v9 (`pointerdown`/`mousedown`/`pointerup`/`mouseup`/`click`) cũng như poll chờ popover/submenu cấp 2 & hậu kiểm trước khi đóng menu.
- **Cách sửa:** Mở rộng `M365_SEND_BUTTON` / `M365_MODE_SWITCHER` / `M365_COPILOT_CONTENT` (EN/VI + UI mới), thay submit bằng `submit_m365_prompt_verified` (kiểm chứng `editor_len == 0 || stop_visible || msg_count > baseline_count`, có heuristic tìm nút tròn `↑` loại trừ mic/`+`/`Stop`, fallback `Enter` và báo lỗi rõ kèm danh sách nút sau 10s), luôn gọi `select_m365_mode` (kể cả `Auto` với fast-path 0-click) và nâng cấp `select_m365_mode` chuẩn Fluent UI v9 tìm theo 3 tầng (`data-testid`, `svg[data-testid="checkmark-*"]`, text EN/VI).

## Chi tiết kiểm chứng
- Unit tests mới trong `crates/adapters/adapter-m365/src/lib.rs`:
  - `confirms_m365_submit_only_after_attempt_and_signal`
  - `m365_send_and_mode_selectors_cover_en_vi_and_new_ui`
- Lưu ý: hội thoại cũ từng lưu slug `m365-copilot/think-deeper` vẫn được `resolve_m365_mode` ánh xạ sang `ThinkDeeper`; người dùng có thể chọn lại `M365 Copilot - Auto` kèm mức `Default` / `Low` / `High` trên bản mới.
