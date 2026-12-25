# 094 — Export Profile gây tràn RAM/Swap (WebKit 2.3 GB, +5 GB swap) & `target/` phình 149 GB

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `Cargo.toml`, `apps/hub-desktop/src-tauri/Cargo.toml`, `crates/hub-browser-host`, `crates/hub-api`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Bấm Export `.codexprofiles` làm renderer WebKit treo 81% CPU / 2.3 GB RAM, đẻ 5 file swap mới (5 GB) và chạm đáy ổ đĩa (trống 2.4 GB); 2 thư mục `target/` tích lũy tới 149 GB (103 GB + 46 GB).
- **Nguyên nhân gốc rễ:** `bundle.rs` chỉ loại vài thư mục `Cache` cơ bản nên gom cả component/model/extension/service-worker Chrome (~204 MB nén); frontend gọi `Uint8Array.from(atob(b64Bundle), ...)` tạo hàng trăm triệu chuỗi tạm trong JS (và import nối chuỗi từng byte); Cargo dev mặc định `debug = 2` cho toàn bộ dependency.
- **Cách sửa:** Áp dụng allowlist phiên đăng nhập cho `user-data/` Chrome (kèm trần 16 MiB/tệp, tùy chọn bỏ `user-data/`), stream ZIP + mã hóa AES-256-GCM in-place, thêm endpoint nhị phân `/admin/profiles/{export,import}-binary` (UTF-8 password qua Base64 header), đổi frontend sang `res.blob()` / raw `File` body, và đặt `[profile.dev]` `debug = "line-tables-only"` + `debug = false` cho dependencies.

## Chi tiết thay đổi
- `Cargo.toml` & `apps/hub-desktop/src-tauri/Cargo.toml`: thêm `[profile.dev] debug = "line-tables-only"` và `[profile.dev.package."*"] debug = false` (không dùng `split-debuginfo = "unpacked"` để an toàn trên Windows MSVC, không ép `target-dir` toàn cục để không vỡ đường dẫn release CI).
- `crates/hub-browser-host/src/bundle.rs` & `lib.rs`:
  - Thêm `BundleExportOptions { include_chrome_user_data }` và `export_profiles_bundle_with_options`.
  - Allowlist `Local State`, `First Run` và trong `Default/` / `Profile */` chỉ lấy tệp/thư mục session (`Cookies*`, `Preferences`, `Secure Preferences`, `Login Data*`, `Web Data*`, `Network Persistent State`, `TransportSecurity`, `Account Web Data*`, `Trust Tokens*`, `Network`, `Local Storage`, `Session Storage`, `Accounts`, `Sessions`, `Sessions_Encrypted`), bỏ qua symlink, `SKIPPED_NAMES` mở rộng và file > 16 MiB.
  - Stream copy từng file vào ZIP (`std::io::copy`) và mã hóa AES-256-GCM in-place (`encrypt_in_place_detached`) để tránh nhân 3 bộ nhớ.
- `crates/hub-api/src/{parity_routes,lib,routes}.rs`:
  - Thêm `POST /admin/profiles/export-binary` và `POST /admin/profiles/import-binary` chạy nén/giải nén trong `tokio::task::spawn_blocking`, giữ đồng bộ OpenAPI 3.0.3 và expose metadata headers qua CORS.
  - Hỗ trợ mật khẩu UTF-8 Tiếng Việt qua header `x-codex-bundle-password-b64`.
- `apps/hub-desktop/src/{lib/api.ts,pages/ProvidersPage.tsx,lib/i18n.ts}`:
  - Đổi Export sang `exportProfilesBinary` (tải qua `res.blob()`, trì hoãn `revokeObjectURL` 10s, hiển thị dung lượng) và Import sang `importProfilesBinary` (gửi trực tiếp `File` body).
  - Thêm công tắc `.ui-switch` **"Kèm dữ liệu phiên Chrome CDP (đã lọc rác)"**.
