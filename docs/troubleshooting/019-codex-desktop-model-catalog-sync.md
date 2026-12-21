# `019` — Đồng bộ `catalog.json`, `model_catalog_json` và `GET /v1/models` cho Codex Desktop

## ⚡ TL;DR
- **Triệu chứng:** Codex Desktop vẫn hiển thị danh sách model cũ (như `M365 - GPT 5.6`, `Duck.ai - GPT-6 Luna`...) và test inference báo lỗi `Chưa đăng nhập m365-copilot` dù `GET /v1/models` chỉ trả 5 model đang bật.
- **Nguyên nhân gốc rễ:** `~/.codex/config.toml` vẫn còn `model_catalog_json` trỏ sang `~/.codex-m365-copilot/catalog.json` của bản Electron cũ; `codex-hub-rs` chưa xuất `~/.codex-hub/catalog.json`, chưa đồng bộ `model_catalog_json` (kèm rollback journal) và `GET /v1/models` chưa kèm mảng `models` + `ETag` chuẩn Codex.
- **Cách sửa:** Bổ sung `sync_codex_catalog_file()` trong `hub-turn-engine`, đồng bộ `model_catalog_json` (hỗ trợ cả `model_provider = "local"` + giữ rollback journal và tôn trọng file tùy chỉnh) trong `hub-codex-integration`, trả thêm `"models"` + `ETag` ở `GET /v1/models`, và tự đồng bộ khi Gateway (`hub-desktop` / `codex-hub serve`) khởi chạy.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-turn-engine`, `hub-codex-integration`, `hub-api`, `hub-cli`, `apps/hub-desktop/src-tauri`
