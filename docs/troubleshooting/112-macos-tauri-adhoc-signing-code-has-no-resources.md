# 112 — Lỗi `"Codex Hub.app" is damaged` (`-67056`) do thiếu ad-hoc signing toàn bộ bundle macOS

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `apps/hub-desktop/src-tauri/tauri.conf.json` / `.github/workflows/release.yml` / `README.md`

## ⚡ TL;DR
- **Triệu chứng:** Tải `Codex.Hub_1.8.12_aarch64.dmg` (hoặc `x64.dmg`) từ GitHub Releases về macOS 15 (Sequoia), kéo vào `/Applications` và mở thì bị Gatekeeper chặn; riêng bản `aarch64` báo `"Codex Hub.app" is damaged and can't be opened. You should move it to the Trash.` (`MacOS error: -67056`).
- **Nguyên nhân gốc rễ:** Trên Apple Silicon (`aarch64`), linker tự gắn chữ ký tạm `linker-signed` chỉ cho binary `hub-desktop` (`Info.plist=not bound`, `Sealed Resources=none`). Vì `tauri.conf.json` chưa cấu hình `bundle.macOS.signingIdentity` và CI chưa có Apple Developer ID, `tauri-bundler` không ký lại toàn bộ `.app` để sinh `Contents/_CodeSignature/CodeResources` — dẫn tới Gatekeeper báo lỗi `-67056` (*`code has no resources but signature indicates they must be present`*). Trên `x86_64`, bundle không có chữ ký nào.
- **Cách sửa:** Khai báo `"macOS": { "signingIdentity": "-" }` trong `bundle` của `apps/hub-desktop/src-tauri/tauri.conf.json` để Tauri ký ad-hoc toàn bộ `.app` (sinh `_CodeSignature/CodeResources`, `Info.plist=bound`, `Sealed Resources=version 2`), thêm bước `codesign --verify --deep --strict` vào `.github/workflows/release.yml`, và bổ sung hướng dẫn mở lần đầu trên macOS trong `README.md`.

## Chi tiết kỹ thuật
- **Log chẩn đoán (`syspolicyd`):** `MacOS error: -67056`, `Returning match error because authority 0 with error: Error Domain=NSOSStatusErrorDomain Code=-67056`.
- **Kiểm tra `codesign` trước khi sửa:**
  - `aarch64`: `flags=0x20002(adhoc,linker-signed)`, `Info.plist=not bound`, `Sealed Resources=none`, không tồn tại `Contents/_CodeSignature/`.
  - `x86_64`: `code object is not signed at all`.
- **Thay đổi chính:**
  - [tauri.conf.json](../../apps/hub-desktop/src-tauri/tauri.conf.json): thêm `"macOS": { "signingIdentity": "-" }` vào `bundle`. Biến môi trường `APPLE_SIGNING_IDENTITY` (nếu cấu hình sau này) vẫn tự ghi đè giá trị này.
  - [release.yml](../../.github/workflows/release.yml): thêm bước `Verify macOS app bundle signature` chạy `codesign --verify --deep --strict --verbose=2` và `codesign -dvvv` ngay sau bước build Tauri trên macOS (không truyền `APPLE_SIGNING_IDENTITY` rỗng vào `env` để tránh ghi đè `"-"`).
  - [README.md](../../README.md): thêm mục `Cài đặt Desktop trên macOS (GitHub Releases)` phân biệt rõ `aarch64.dmg` vs `x64.dmg` và hướng dẫn xử lý Gatekeeper lần đầu.

## Lưu ý & giới hạn
- Ad-hoc signing (`"-"`) khắc phục triệt để lỗi đóng gói `-67056` và đảm bảo toàn vẹn bundle nội bộ, nhưng **không thay thế** Apple Developer ID + Notarization.
- Khi người dùng tải bản release từ trình duyệt (bị gắn cờ `com.apple.quarantine`), macOS Sequoia vẫn có thể chặn ứng dụng chưa công chứng; cần duyệt qua **System Settings → Privacy & Security → Open Anyway** hoặc gỡ quarantine bằng `xattr -rd com.apple.quarantine "/Applications/Codex Hub.app"`.

## Cách xác minh
- Build local: `cd apps/hub-desktop && CARGO_BUILD_JOBS=4 npx tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'`
- Kiểm tra `Contents/_CodeSignature/CodeResources` tồn tại.
- Kiểm tra `codesign --verify --deep --strict --verbose=2 "apps/hub-desktop/src-tauri/target/release/bundle/macos/Codex Hub.app"` thoát `0` (`valid on disk`, `satisfies its Designated Requirement`).
- Kiểm tra `codesign -dvvv` báo `Signature=adhoc`, `Info.plist=bound`, `Sealed Resources=version 2`.
