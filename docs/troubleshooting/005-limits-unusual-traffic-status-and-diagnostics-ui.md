# 005 — Limits báo giả `ok` khi dính *unusual traffic*, Toast dính tab, Diagnostics `category: null` & nhãn CPU

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-browser-host`, `hub-turn-engine`, `hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Trang `/usage` Google trả *unusual traffic* nhưng UI hiện badge `ok`; toast giữ nguyên khi chuyển tab; Diagnostics `category` có giá trị `null` và thiếu nút mở trace; Performance hiện `32.8%` CPU toàn máy không rõ nguồn.
- **Nguyên nhân gốc rễ:** `refresh_limits_with_options` chỉ kiểm tra `snap.exhausted`; `App.tsx` không clear timer/state toast khi đổi `route`; bản ghi `rp_...` cũ thiếu `category` và chưa có route mở trace an toàn; `ResourceSample` chỉ ghi `sys.global_cpu_usage()`.
- **Cách sửa:** Thêm `LimitStatus::Blocked`/`Unavailable` + `classify_limit_status` (kèm chuẩn hóa cache cũ ở `/v1/limits`); clear toast khi đổi `route`; thêm `normalize_diagnostic_category` + `POST /admin/diagnostics/{entry_id}/open-trace` kiểm tra canonical path; tách `processCpuPercent` và `systemCpuPercent` bằng `OnceLock<Mutex<System>>`.

## Chi tiết kiểm chứng
- Unit test `classifies_unusual_traffic_as_blocked_never_ok` trong `crates/hub-browser-host/src/limits.rs`.
- UI `MonitoringPage.tsx` hiển thị badge đỏ cho `blocked`/`exhausted`/`error`, cam cho `unavailable`/`warning`/`signed_out`, và xanh chỉ cho `ok`.
- UI `MonitoringPage.tsx` hiển thị tách biệt `Process CPU` và `System CPU`.
- Nút **Mở file trace** gọi `POST /admin/diagnostics/{entry_id}/open-trace` chỉ cho phép file nằm bên trong `<hub_home>/logs/turn-traces/`.
