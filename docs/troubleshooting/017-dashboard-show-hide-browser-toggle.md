# `017` — Đồng bộ nút `Show Browser` ↔ `Ẩn Browser` trên Dashboard & Setup

## ⚡ TL;DR
- **Triệu chứng:** Trên khối **Sức khỏe Profiles** ở Dashboard, sau khi bấm `Show Browser` mở cửa sổ Chrome `Headed`, nút vẫn giữ nguyên nhãn `Show Browser` và không chuyển sang `Ẩn Browser`; khi mở lại tab Setup cũng mất đồng bộ trạng thái `headedMap`.
- **Nguyên nhân gốc rễ:** Backend chưa trả `windowMode` thực tế của từng profile từ `ManagedChromeHost` trong `/admin/dashboard/snapshot` và `/admin/profiles`; `DashboardPage.tsx` hardcode gọi `setWindowMode(..., "headed")` còn `SetupPage.tsx` chỉ giữ `headedMap` trong React state cục bộ.
- **Cách sửa:** Trả thêm `windowMode` (`headed` | `headless-new` | `null`) sau khi dọn tiến trình chết trong `profile_runtime_stats`, cập nhật `DashboardProfileHealthDto`/`ProfileItemDto`, và chuyển nút ở Dashboard + Setup sang toggle thật `Show Browser` ↔ `Ẩn Browser` / `Hide Browser` (gọi `manualRefresh()` ngay sau khi chuyển).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-browser-host`, `hub-api`, `apps/hub-desktop`
