# Chặng 6 — Final v1.0.0 Full Parity (`codex-hub-rs`)

> Trạng thái: **✅ Hoàn tất** (6/6 Chặng trên `ROADMAP.md`)

## 1. Phạm vi đã triển khai

### 1.1 Sao lưu & Khôi phục `.codexprofiles` mã hóa (`crates/hub-browser-host/src/bundle.rs`)
- Định dạng nhị phân `[MAGIC 5B: "CXHP\x01"][SALT 16B][NONCE 12B][CIPHERTEXT+TAG]`.
- Mã hóa **AES-256-GCM** với khóa dẫn xuất từ **PBKDF2-HMAC-SHA256** (`100_000` vòng lặp, salt/nonce ngẫu nhiên).
- Tự bỏ qua cache/lock file rác của Chromium (`Cache`, `Code Cache`, `GPUCache`, `Crashpad`, `SingletonLock`, `LOCK`, ...).
- Chống **Zip-Slip** qua `file.enclosed_name()`, ghi file atomic với quyền `0700`/`0600`.
- Đã nối vào CLI (`codex-hub profiles export|import`), API (`POST /admin/profiles/export|import`), và Desktop UI (`SetupPage.tsx`).

### 1.2 In-Process `hub-assistant` & `hub-telegram`
- **`crates/hub-assistant`**: Cấu hình `~/.codex-hub/assistant.json` (`0600`), tự cô lập hội thoại qua prefix `assistant:` để không đụng thread của Codex CLI, hỗ trợ `persona_prompt`, `default_model`, `run_text_chat`, `generate_image`.
- **`crates/hub-telegram`**: Cấu hình `~/.codex-hub/telegram.json` (`0600`), **không bao giờ** log hoặc trả về `bot_token` plaintext trong status/API (`hasBotToken: true` + `[REDACTED]`). Long-polling in-process với `watch` shutdown sạch sẽ, allowlist `allowed_chat_ids`, các lệnh `/start`, `/help`, `/status`, `/models`, `/model <id>`, `/reset`, cắt tin nhắn UTF-8 Tiếng Việt `<= 4000` ký tự an toàn.
- Đã nối routes `/clients/assistant/v1/{models,responses,responses/compact,images/generations,images/edits}`, `/admin/assistant`, `/admin/telegram{,/start,/stop}` vào `hub-api` kèm `#[utoipa::path]` và test khớp 100% OpenAPI `3.0.3`.
- Đã tích hợp in-process vào cả `codex-hub serve` và `apps/hub-desktop/src-tauri` (tự khởi chạy nếu `enabled && !bot_token.is_empty()` và dừng êm ái khi shutdown).
- Đã thêm card quản trị Assistant & Telegram trong `apps/hub-desktop/src/pages/SettingsPage.tsx`.

### 1.3 Đóng gói Release v1.0.0 & CI/CD Đa nền tảng
- Nâng version đồng bộ lên `1.0.0` (root `Cargo.toml`, `ApiDoc`, `apps/hub-desktop/package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`).
- Bật `[profile.release]` (`lto = "thin"`, `codegen-units = 1`, `strip = true`):
  - `target/release/codex-hub`: **14 MB** *(giảm từ 17 MB ở Chặng 4)*
  - `apps/hub-desktop/src-tauri/target/release/hub-desktop`: **18 MB** *(giảm từ 24 MB ở Chặng 4)*
- Cập nhật `.github/workflows/ci.yml` (bổ sung job `desktop-check`) và `.github/workflows/release.yml` (bổ sung job `build-desktop` với `tauri-apps/tauri-action@v0` cho `.dmg`, NSIS `.exe`/`.msi`, `.AppImage`/`.deb` song song CLI + `SHA256SUMS`).

## 2. Kết quả kiểm định v1.0.0
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test --workspace`: PASS (**72 tests**, gồm 2 live Chrome mock Gemini tests, concurrency test `SpeechSlotPool`, `.codexprofiles` round-trip/wrong-password, `hub-assistant`, `hub-telegram` mock E2E, OpenAPI `3.0.3` parity + media routes)
- `apps/hub-desktop`: `npm run build` PASS (`847ms`, `263.61 kB` / `79.71 kB` gzip)
- `apps/hub-desktop/src-tauri`: `cargo fmt -- --check` + `cargo clippy --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo build --release -p hub-cli`: PASS (`14 MB`)
- `cargo build --release --manifest-path apps/hub-desktop/src-tauri/Cargo.toml`: PASS (`18 MB`)
- Live `./target/release/codex-hub doctor --json`: `healthy: true`
- Live `./target/release/codex-hub cdp-smoke --json`: `ok: true`, `1595ms`, `orphanPidsRemaining: []`
- Live `./target/release/codex-hub gemini-check --profile main --check-limits --json`: `ok: true`, `Gemini Pro`, `23% used`, `exhausted: false`
