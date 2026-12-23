# 051 — Gemini báo không tìm thấy composer / không chọn được model khi cửa sổ hẹp hoặc hội thoại dài

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `crates/adapters/adapter-gemini`
> **Nguồn Trello:** [Eyq5o1BH](https://trello.com/c/Eyq5o1BH) · [zwfOAsuo](https://trello.com/c/zwfOAsuo)

## ⚡ TL;DR
- **Triệu chứng:** (1) Review codebase chạy nhiều tool bị timeout 25s *"Không tìm thấy khung nhập liệu Gemini Web"* dù `readyState=complete`; (2) Thu nhỏ cửa sổ Gemini cho gọn khiến model picker chuyển lên góc trên và báo không tìm thấy model.
- **Nguyên nhân gốc rễ:** Cả `wait_for_composer()` lẫn `read_trigger_snapshot()` / mở menu Mode Picker đều dùng `document.querySelector(...)` — luôn lấy phần tử đầu tiên trong DOM. Khi Gemini render bản sao desktop ẩn (`display: none`, `width: 0`) trước bản đang hiển thị (mobile/narrow header hoặc re-hydrate hội thoại dài), selector trúng phần tử ẩn và bỏ qua phần tử đang hiển thị.
- **Cách sửa:** Mở rộng `GEMINI_MODE_PICKER_TRIGGER` cho header thu gọn (`mobile-mode-menu-button`, `bard-mode-switcher button`, `aria-label` EN/VI); đổi `wait_for_composer()`, `read_trigger_snapshot()` và `click_element_expr` sang quét `querySelectorAll(...)` và ưu tiên phần tử **đang hiển thị** (`width > 0 && height > 0 && display !== 'none' && visibility !== 'hidden'`).

## Kiểm tra lại trên Windows
- **Bug 1 (`Eyq5o1BH`):** Mở hội thoại `Review Codebase` dài và chạy nhiều tool liên tiếp trên `Admin-PC`.
- **Bug 2 (`zwfOAsuo`):** Bấm Show Browser, thu hẹp cửa sổ Gemini sao cho nút model chuyển lên góc trên rồi gửi lượt chọn model (`helium` / `auto`).
