# `036` — Chuẩn hóa bố cục toolbar & cố định cột bảng trên màn `ModelsPage`

## ⚡ TL;DR
- **Triệu chứng:** Trên màn `Models` (`hub-desktop`), chuyển giữa `Tất cả provider`, `Google Gemini` và `ChatGPT Web` làm thanh công cụ rớt dòng, dropdown `<select>` nhảy qua 3 vị trí khác nhau và các cột bảng lệch theo độ dài dữ liệu.
- **Nguyên nhân gốc rễ:** Tiêu đề trang và toàn bộ toolbar được đặt chung trong một hàng `flex` có `flexWrap: "wrap"`, nút `Fetch {p}` nối raw provider ID có độ dài thay đổi, và bảng `.table` dùng `table-layout: auto` không khóa độ rộng cột.
- **Cách sửa:** Tách header (`Models` + nút `Reset`) khỏi hàng toolbar cố định (`.models-toolbar` với `<select>` + badge bên trái, cụm nút hành động neo phải), đổi nhãn `models.fetch` sang cố định (`Quét model` / `Fetch models`), khóa cột bằng `table-layout: fixed` + `<colgroup>` và thêm `tabIndex={0}` / `role="region"` / `aria-labelledby` cho vùng cuộn bảng.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `apps/hub-desktop`

## Chi tiết thay đổi
- `apps/hub-desktop/src/styles/app.css`: thêm các class scoped `.models-toolbar`, `.models-toolbar-left`, `.models-toolbar-actions`, `.models-provider-select`, `.models-table`, `.models-effort-select`, `.models-status-btn`.
- `apps/hub-desktop/src/pages/ModelsPage.tsx`: tách hàng tiêu đề và hàng toolbar lọc/thao tác; gắn `<colgroup>` khóa độ rộng các cột và bổ sung khả năng cuộn bàn phím / nhãn truy cập cho `.table-wrap`.
- `apps/hub-desktop/src/lib/i18n.ts`: cập nhật `models.fetch` (`Quét model` / `Fetch models`) và `models.emptyProvider` đồng bộ ở cả tiếng Việt và tiếng Anh.
