# 041 — Lỗi ẩn/hiện Side Menu để lại dải thừa ở mép trái & race condition `ui-state`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop/src/App.tsx`, `apps/hub-desktop/src/styles/app.css`

## ⚡ TL;DR
- **Triệu chứng:** Khi bấm nút ẩn Side Menu (`.sidebar-collapsed`), mép trái vẫn còn dải xám thừa ~24px kèm đường viền/resizer và vẫn nhận focus bàn phím; thỉnh thoảng mở app bấm ẩn nhanh bị bật ngược lại.
- **Nguyên nhân gốc rễ:** `.app-shell.sidebar-collapsed` chỉ đặt `grid-template-columns: 0px 1fr` trong khi `.sidebar` giữ nguyên `padding: 14px 12px`, `border-right` và không ẩn `visibility`/`pointer-events`; đồng thời `.main-area` thiếu `min-width: 0`, nút toggle dùng closure `uiState` cũ và `getUiState()` bất đồng bộ ghi đè trạng thái user vừa thao tác.
- **Cách sửa:** Đặt `minmax(0, 1fr)` cho grid và `min-width: 0` cho `.sidebar`/`.main-area`, ẩn sạch `padding`/`border-right`/`opacity`/`visibility`/`pointer-events` khi `.sidebar-collapsed`, thêm transition mượt (tắt khi kéo resizer), dùng functional updater `updateUiState` kèm cờ `userMutatedUiRef`, `aria-hidden` và phím tắt `Cmd/Ctrl + B`.

## Kiểm chứng dự kiến
- Bấm nút **Ẩn/hiện thanh bên** hoặc `Cmd/Ctrl + B`: mép trái sạch `0px`, nội dung chính mở rộng toàn khung; bấm lại khôi phục đúng độ rộng cũ.
- Kéo `.sidebar-resizer` 240–420px phản hồi 1:1 không trễ.
- Tải lại trang vẫn nhớ đúng trạng thái ẩn/hiện cuối cùng.
