# 055 — Rò `[[STEP]]` trên `/v1/responses`, lỗi JSON `[[CALL]]`, khóa copy Diagnostics & cửa sổ worker WebView to

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `crates/hub-protocol` / `apps/hub-desktop` / `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** (1) ChatGPT Desktop gọi `/v1/responses` bị hiện nguyên khối `[[STEP]]` trong phần commentary; (2) Gemini nhồi file HTML/JS dài vào `exec_command` (`cat <<'EOF'`) gây `INVALID_TOOL_JSON` (control char `\n` trần ở `rp_89242b12` và `\%` trong `desk_86593a7a`); (3) Trang Diagnostics không bôi đen/copy được text; (4) Cửa sổ worker WebView mở ra kích thước lớn `1200×820` làm tải sẵn sidebar hội thoại cũ.
- **Nguyên nhân gốc rễ:** `strip_step_notes_raw` chỉ khớp cặp có thẻ đóng `[[/STEP]]` nên khi model quên `[[/STEP]]` khối ghi chú bị đẩy sang `leading_prose`/`commentary`; `unescape_markdown_in_json` chỉ khử 5 ký tự Markdown mà không sửa newline trần, `\%` hay regex escape; `base.css` dùng selector chết `.page-content` thay vì `.page-container`/`.monitor-embedded-body`/`.diag-detail`; `webview_host.rs` hardcode `.inner_size(1200.0, 820.0)` cho cả worker lẫn cửa sổ đăng nhập.
- **Cách sửa:** Viết lại `strip_step_notes_raw` bằng bộ quét dòng `O(n)` nhận biết code fence và tự đóng `[[STEP]]` ngay trước `[[CALL]]`/`[[PATCH]]`; siết prompt `templates.rs` & `assistant_templates.rs` (ưu tiên `[[PATCH]]`); nâng cấp `repair_tool_call_json` tự escape newline/control char, khử `\%` và double-escape regex escape ngoài chuẩn JSON; mở `user-select: text` + thêm nút **Copy ID** / **Copy Raw** ở `MonitoringPage.tsx`; tách kích thước worker (`860×740`, min `480×520`, giữ `768 < 860 < 960` để ẩn sidebar hội thoại cũ mà vẫn giữ Desktop Composer Layout) và login (`960×760`, min `640×520`) trong `webview_host.rs`; đồng thời nâng cấp `js_find_preferred_mode_trigger()` kiểm tra `[inert]`/`elementFromPoint`, dùng menu hiển thị + fallback DOM click và bỏ qua mềm khi `gemini/auto` không bắt buộc đổi model trong `adapter-gemini/src/capability.rs`.

## Kiểm tra lại sau khi cập nhật
- Gọi ChatGPT Desktop qua `/v1/responses` tạo file demo: không còn hiện khối `[[STEP]]` trong phần `Worked for ...`.
- Tạo landing page HTML/JS dài: không còn nổ `INVALID_TOOL_JSON` do newline trần hoặc `\%`.
- Mở tab `Giám sát → Diagnostics`: bôi đen copy được `rp_...`, đường dẫn Trace, `Raw Response`, `Extracted`; bấm nhanh nút **Copy ID** và **Copy Raw**.
- Bấm Show Browser trên macOS: cửa sổ worker mở nhỏ gọn `860×740` (ẩn sidebar hội thoại cũ, giữ Desktop Composer Layout ổn định và không báo lỗi Mode Picker với `gemini/auto`); cửa sổ đăng nhập vẫn rộng `960×760`.
