# 127 — Xóa tài khoản trong "Nhà cung cấp AI" vẫn giữ nguyên phiên đăng nhập cũ khi tạo lại cùng ID

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `crates/hub-browser-host`, `crates/hub-turn-engine`, `crates/hub-api`, `crates/hub-cli`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Xóa một tài khoản trong **Settings → Nhà cung cấp AI**, sau đó tạo lại tài khoản đúng cùng `ID` thì vẫn còn nguyên phiên đăng nhập cũ (không cần đăng nhập lại).
- **Nguyên nhân gốc rễ:** `TauriWebviewHost` ánh xạ `profile_identifier` bằng hàm băm FNV-1a cố định theo `(provider, profile_id)`. Khi xóa, `admin_delete_profile` chỉ gọi `stop_profile` + `ProfileStore::delete_profile` (xóa `~/.codex-hub/profiles/<provider>/<id>/`), bỏ sót hoàn toàn (1) thư mục phiên Native WebView (`~/Library/WebKit/<app_key>/WebsiteDataStore/<uuid>/` trên macOS và cookie store `WebView2` trên Windows), (2) bản ghi trong `limits-state.json`, và (3) metadata model/reasoning trong `models-catalog.json`.
- **Cách sửa:** Bổ sung `purge_profile_data` vào trait `ManagedBrowserController` (`clear_all_browsing_data` + `DeleteAllCookies` barrier trên Windows + xóa hẳn thư mục `WebsiteDataStore/<uuid>` đã xác minh an toàn trên macOS), thêm `LimitStore::delete_record` và `ModelCatalogStore::remove_profile`, và nối dây đồng bộ vào cả `DELETE /admin/profiles/:provider/:profile_id` lẫn CLI `codex-hub profiles remove`.

## Chi tiết thay đổi
- `crates/hub-browser-host/src/host.rs`: thêm `ManagedBrowserController::purge_profile_data`.
- `apps/hub-desktop/src-tauri/src/webview_host.rs`: tách `resolve_macos_webkit_store_dir`, thêm `windows_delete_all_cookies`, triển khai `purge_profile_data` trên `TauriWebviewHost` và `HybridBrowserHost` (kèm unit test).
- `crates/hub-browser-host/src/limits.rs`: thêm `LimitStore::delete_record` (kèm unit test).
- `crates/hub-turn-engine/src/catalog.rs`: thêm `ModelCatalogStore::remove_profile` gỡ `profile_models`, `supported_profiles`, `profile_reasoning_levels` và tính lại `supported_reasoning_levels` (kèm unit test).
- `crates/hub-api/src/admin_extra.rs` & `crates/hub-cli/src/main.rs`: gọi đầy đủ `purge_profile_data`, `delete_record`, `remove_profile` khi xóa tài khoản.
