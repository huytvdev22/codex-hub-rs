# `020` — Sửa unescape đường dẫn TOML và dọn Chrome mồ côi trên Windows

## ⚡ TL;DR
- **Triệu chứng:** Trên Windows, `sync_codex_model_catalog_config` ghi lại `config.toml` lặp mỗi lần mở app và `disconnect`/`uninstall` không gỡ được dòng `model_catalog_json`; đồng thời tiến trình Chrome mồ côi giữ lock trên `user-data/` chưa được dọn.
- **Nguyên nhân gốc rễ:** `parse_assignment_value` chưa unescape chuỗi TOML basic string (`C:\\Users\\...` → `C:\Users\...`), khiến so sánh với `managed_codex_catalog_path` sai lệch; và `cleanup_orphan_chrome_for_user_data` trước đó là no-op trên Windows.
- **Cách sửa:** Giải escape `"..."` bằng `serde_json::from_str::<String>` (giữ nguyên `'...'` literal) trong `document.rs`, bổ sung nhánh `#[cfg(windows)]` dùng `sysinfo` + `cmdline_matches_orphan_chrome_root` (so sánh `/` vs `\`, case-insensitive, bỏ `--type=`) trong `host.rs`, và thêm unit test cho cả 2 trường hợp kèm `CRLF`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-codex-integration`, `hub-browser-host`
