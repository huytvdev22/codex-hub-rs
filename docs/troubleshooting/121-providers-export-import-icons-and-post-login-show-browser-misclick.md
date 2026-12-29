# `121` — Icon Xuất/Nhập profile bị ngược trực giác & lỗi click nhầm `Show Browser` sau khi đăng nhập xong

> **⚡ TL;DR**
> - **Triệu chứng:** Trên màn `Settings → Nhà cung cấp AI`, icon `Xuất profile` (`Download`) và `Nhập profile` (`Upload`) giống nhau ở `13px` và ngược chiều ứng dụng Desktop; khi vừa đăng nhập xong đóng cửa sổ hoặc bấm `Hoàn tất`, cú click có thể kích hoạt nhầm `Show Browser`.
> - **Nguyên nhân gốc rễ:** Nút Xuất/Nhập dùng `Download`/`Upload` theo thói quen web thay vì mũi tên tệp Desktop; 5 nút hành động (`Hoàn tất`, `Sign in`, `Sign in again`, `Resume`, `Show Browser`) nằm chung vị trí DOM không có `key`, khiến React tráo `onClick` trên cùng `<button>` khi sự kiện `focus`/poll `2.5s` cập nhật `loginInProgress` → `false`.
> - **Cách sửa:** Đổi đồng bộ icon Xuất/Nhập (toolbar + modal) sang `FileOutput` / `FileInput` cỡ `14px`, gắn `key` riêng cho từng nút trong `.providers-account-actions`, đưa `isProfileSignedIn` lên top-level và thêm guard `900ms` (`browserBtnGuardUntilRef`) chặn click nhầm `Show Browser` ngay sau khi vừa đăng nhập xong.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `apps/hub-desktop/src/pages/ProvidersPage.tsx`
