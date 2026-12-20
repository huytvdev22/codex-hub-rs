# 010 — Lỗi CI/Release đa nền tảng (`windows-latest` clippy, thiếu `icon.ico`, race condition 0-tab Chrome)

> **Trạng thái:** ⏳ Chờ User Test & Confirm

## ⚡ TL;DR
- **Triệu chứng:** CI `v1.3.0`/`v1.4.0` fail trên `windows-latest` (`unused variable: err`), `macos-15` & `ubuntu-latest` (`preserves_at_least_one_page_target_across_acquire_release_cycles`), và Release `windows-latest` fail (`icon.ico not found`), khiến `Publish GitHub Release` bị skip.
- **Nguyên nhân gốc rễ:** (1) `Err(err)` thừa và `Command`/`normalize_lexical` chưa gắn `#[cfg(unix)]`; (2) `src-tauri/icons/` thiếu `icon.ico`/`icon.icns`; (3) `Target.closeTarget` bất đồng bộ khiến `count_page_targets` đọc sai số tab còn lại giữa `close_untracked_blank_targets` và `close_target_preserving_window`.
- **Cách sửa:** Đổi `Err(_)` trong `config.rs`, gắn `#[cfg(unix)]` cho `locator.rs`/`downloader.rs`, sinh `icon.ico`/`icon.icns` bằng `npx tauri icon` và khai báo vào `tauri.conf.json`, đồng thời đợi `target_id` rời khỏi `Target.getTargets` trong `close_target_raw` và đảm bảo hậu điều kiện `>= 1` tab trong `close_target_preserving_window`.

## Chi tiết thay đổi
- `crates/hub-core/src/config.rs`: đổi `Err(err) if attempt < delays_ms.len()` → `Err(_) if attempt < delays_ms.len()`.
- `crates/hub-browser-host/src/locator.rs`: gắn `#[cfg(unix)]` lên `use std::process::Command;`.
- `crates/hub-browser-host/src/downloader.rs`: gắn `#[cfg(unix)]` lên `fn normalize_lexical(...)`.
- `crates/hub-browser-host/src/host.rs`: thêm `list_page_target_ids`, poll tối đa `300ms` sau `Target.closeTarget`, đếm `other_pages` loại trừ `target_id` trước khi đóng, và tạo bù `about:blank` nếu `count_page_targets == 0`.
- `apps/hub-desktop/src-tauri/icons/{icon.ico,icon.icns,64x64.png}` & `tauri.conf.json`: bổ sung icon Windows/macOS đầy đủ.
- `.github/workflows/release.yml`: bước `Publish GitHub Release` gom phẳng các thư mục con `dmg/`, `msi/`, `nsis/`, `appimage/`, `deb/` sang `release-flat/` trước khi chạy `sha256sum * > SHA256SUMS` và upload qua `softprops/action-gh-release@v2`.
