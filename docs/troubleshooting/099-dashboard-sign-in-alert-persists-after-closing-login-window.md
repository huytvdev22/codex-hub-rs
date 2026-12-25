# 099 — Cảnh báo `Sign in` trên màn Thống kê không mất sau khi đóng cửa sổ đăng nhập

> **Trạng thái:** `✅ Đã Confirm`  
> **Phạm vi:** `hub-browser-host` / `hub-turn-engine` / `hub-api` / `adapter-gemini` / `apps/hub-desktop` / `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Bấm `Sign in` từ dải cảnh báo trên màn Thống kê (`Dashboard`), đăng nhập thành công và đóng cửa sổ đăng nhập (`Đóng cửa sổ khi hoàn tất`), nhưng cảnh báo `Sign in` vẫn hiện lại và Failover tiếp tục bỏ qua profile đó.
- **Nguyên nhân gốc rễ:** Trạng thái `signed_out` được lưu song song ở `meta.json` (`authStatus`) và `limits-state.json` (`status`), nhưng khi đóng cửa sổ đăng nhập trên `TauriWebviewHost` / `ManagedChromeHost` code chỉ cập nhật `meta.json` sang `SignedIn` mà không xóa `LimitStatus::SignedOut` cũ; `resolve_effective_profile_status` và `ProfileFailoverCoordinator` lại dùng phép `OR` không xét timestamp nên bản ghi `SignedOut` cũ (stale) tiếp tục đè trạng thái mới.
- **Cách sửa:** Đồng bộ `mark_login_completed` gọi `LimitStore::clear_auth_signed_out` ở mọi nhánh đóng cửa sổ đăng nhập (`WindowEvent::Destroyed`, `complete_managed_login`, `is_login_in_progress`), bổ sung `is_active_signed_out_record` bỏ qua bản ghi `SignedOut` cũ hơn `meta.updated_at_ms` ở cả `admin_extra.rs` và `failover.rs`, đồng bộ `set_auth_status(SignedOut)` trong `engine.rs`, sửa toast theo engine, bỏ hardcode `main` ở `adapter-gemini`, và refresh snapshot tức thì khi cửa sổ Dashboard lấy lại focus.

## Nguyên nhân chi tiết
1. `TauriWebviewHost` (`WindowEvent::Destroyed`, `complete_managed_login`, `is_login_in_progress`) và `ManagedChromeHost` (`complete_managed_login`, `is_login_in_progress`) chỉ cập nhật `ProfileStore::set_auth_status(..., SignedIn)` mà quên gọi `LimitStore::clear_auth_signed_out`.
2. Chỉ endpoint `POST /admin/profiles/{provider}/{profile_id}/login-complete` mới gọi `clear_auth_signed_out`, trong khi màn Thống kê chỉ có nút `Sign in` (không có nút `Hoàn tất`).
3. `ManagedChromeHost::complete_managed_login` cũ còn đánh `SignedIn` ngay cả khi chưa có tiến trình login nào đang mở (khi bị gọi từ đầu `start_managed_login`).
4. `engine.rs` ghi `record_auth_signed_out` vào `limits-state.json` khi gặp `AuthRequired` nhưng chưa cập nhật đồng thời `meta.json` sang `SignedOut`.

## Thay đổi chính
- `crates/hub-browser-host/src/limits.rs` & `lib.rs`: thêm và re-export `is_active_signed_out_record(rec, meta)` (coi `LimitStatus::SignedOut` là stale nếu `meta.auth_status == SignedIn && meta.updated_at_ms > rec.checked_at_ms`).
- `crates/hub-browser-host/src/failover.rs`: dùng `is_active_signed_out_record` trong `eligible_profiles`.
- `crates/hub-browser-host/src/host.rs`: thêm `limits: LimitStore` + `mark_login_completed`; chỉ đánh `SignedIn` trong `complete_managed_login` khi thực sự có tiến trình login (`had_login_process`).
- `apps/hub-desktop/src-tauri/src/webview_host.rs`: thêm `limits_store: LimitStore` + `mark_login_completed` và gọi ở đủ 3 nhánh (`WindowEvent::Destroyed`, `complete_managed_login`, `is_login_in_progress`).
- `crates/hub-api/src/admin_extra.rs`: dùng `is_active_signed_out_record` trong `resolve_effective_profile_status`; toast `admin_login_profile` khớp theo Native WebView vs Chrome CDP; `admin_complete_login_profile` luôn đồng bộ `meta.json` + `limits-state.json`.
- `crates/hub-turn-engine/src/engine.rs`: đồng bộ `set_auth_status(SignedOut)` ở cả 3 điểm gọi `record_auth_signed_out`.
- `crates/adapters/adapter-gemini/src/lib.rs`: sửa lỗi hardcode `main` thành `surface.profile_id`.
- `apps/hub-desktop/src/pages/DashboardPage.tsx`: refresh `getDashboardSnapshot()` ngay khi cửa sổ lấy lại focus (throttle 400ms).

## Kiểm chứng
- Unit tests cho `is_active_signed_out_record`, `failover.rs`, `host.rs`, và `admin_extra.rs`.
- Tự kiểm thử trực tiếp trên dữ liệu thật `~/.codex-hub` (không sửa tay `limits-state.json`): `gemini/huytvdev23` và `gemini/huytv8895` tự hết cảnh báo `Sign in`, chỉ còn `gemini/huytvbackup1`.
