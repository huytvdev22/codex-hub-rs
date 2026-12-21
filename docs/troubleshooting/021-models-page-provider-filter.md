# `021` — Sửa màn `ModelsPage` không lọc danh sách model theo provider đã chọn

## ⚡ TL;DR
- **Triệu chứng:** Trên màn `Models` (`hub-desktop`), khi đổi dropdown chọn nhà cung cấp (ví dụ chọn `Google AI Studio`), bảng bên dưới vẫn hiển thị toàn bộ model của các provider khác (`gemini/*`, `chatgpt/*`, `duck-ai/*`).
- **Nguyên nhân gốc rễ:** `selectedProvider` trong `apps/hub-desktop/src/pages/ModelsPage.tsx` chỉ được truyền vào nút bật/tắt provider và `Fetch {p}`, còn `<tbody>` duyệt trực tiếp toàn bộ mảng `models` mà không lọc theo `owned_by`.
- **Cách sửa:** Bổ sung tùy chọn `Tất cả provider` (`all`) kèm bộ đếm số model từng provider trong dropdown, lọc `filteredModels` theo `getModelProvider(m) === selectedProvider`, ẩn nút thao tác riêng từng provider khi đang xem `all`, và bổ sung empty state song ngữ EN/VI khi provider chưa có model nào.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `apps/hub-desktop`

## Chi tiết thay đổi
- `apps/hub-desktop/src/pages/ModelsPage.tsx`:
  - Thêm `ALL_PROVIDERS = "all"` làm chế độ mặc định hiển thị tổng quan toàn bộ danh mục, kèm đếm số model hiện có bên cạnh từng provider trong `<select>`.
  - Thêm `getModelProvider(m)` (ưu tiên `m.owned_by`, fallback tiền tố trước dấu `/` của `m.id`) và `filteredModels` để lọc chính xác khi chọn 1 provider cụ thể.
  - Ẩn badge trạng thái provider, nút `Tắt/Bật provider` và `Fetch {p}` khi đang ở chế độ `all`; hiển thị thông báo rỗng kèm gợi ý `Fetch {p}` / `Reset` khi provider đã chọn chưa có model.
- `apps/hub-desktop/src/lib/i18n.ts`: thêm các khóa EN/VI `models.allProviders`, `models.emptyAll`, `models.emptyProvider`.
