# Kế Hoạch Chặng 2 — Rust CDP (`hub-cdp`) & Multi-Profile Browser Host (`hub-browser-host`)

## Mục tiêu
Hiện thực lớp điều khiển Chrome DevTools Protocol (CDP) thuần Rust trên Tokio (gọn nhẹ, không phụ thuộc `chromiumoxide` hay `playwright-core`), trình quản lý đa profile trình duyệt cô lập `ManagedChromeHost` (hỗ trợ `HeadlessNew` ↔ `Headed`, `FreshSurfacePool`, `RamGuard`, `ProfileFailoverCoordinator`, `LimitStore`, tải tự động *Chrome for Testing*) và mở rộng CLI `codex-hub` để sử dụng thực tế ngay cuối chặng.

## Quyết định kiến trúc chính
1. **Tự viết CDP client thuần Tokio (`tokio-tungstenite`)** thay vì kéo `chromiumoxide`: giảm nặng compile time trên M1 16GB, kiểm soát tường minh timeout và dọn `pending` map bằng Drop Guard chống rò rỉ.
2. **Dùng `--remote-debugging-port=0` + đọc `DevToolsActivePort` / stderr**: không đoán port khi chạy song song nhiều profile.
3. **Trả về Page WebSocket URL** (`ws://127.0.0.1:<port>/devtools/page/<target_id>`) trong `AcquiredSurfaceDescriptor.cdp_ws_url`, giữ nguyên 100% trait `BrowserSurfaceHost` trong `hub-core`.
4. **Hỗ trợ prompt dài (10KB–100KB)** trong `HumanInteractionDriver` qua chunked `Input.insertText`, không đụng clipboard hệ thống.
5. **Đính kèm tệp in-memory 2 lớp**: ưu tiên `DataTransfer` JS thuần bộ nhớ, fallback `DOM.setFileInputFiles` kèm file tạm quyền `0600` có RAII guard tự xóa.
6. **Giải nén *Chrome for Testing* an toàn trên Unix**: bảo toàn quyền thực thi `+x`, tái tạo symlink hợp lệ và chặn zip-slip (`..`).

## Checklist
- [x] Bổ sung workspace dependencies (`tokio`, `tokio-tungstenite`, `futures-util`, `base64`, `reqwest`, `sysinfo`, `zip`, `tracing`) và `hub-cdp`.
- [x] `crates/hub-cdp`:
  - [x] `CdpConnection` (multiplexing `sessionId`, `PendingGuard`, broadcast event channel).
  - [x] `CdpPageSession` (direct Page WS & flattened target attach, `eval_read_state` timeout ngắn 1500ms).
  - [x] `VerifiedCdpClick` (probe tọa độ ở mức `document`, `elementFromPoint`, luôn phát `mouseReleased`, không treo khi menu tự detach).
  - [x] `HumanInteractionDriver` (`Strict`/`Balanced`/`Instant`, Bézier, jitter, focus/hover/click, chèn prompt ngắn/vừa/dài).
  - [x] `GenerationNetworkTracker` (lọc `url_patterns` & `session_id`, `wait_for_first_request`, `wait_for_idle`).
  - [x] Clipboard salvage (`install_clipboard_salvage`, `read_salvaged_clipboard`, `clear_salvaged_clipboard`) cô lập khỏi OS clipboard.
  - [x] Đính kèm tệp in-memory (`DataTransfer` & `CdpFileInput`) và chặn/điều hướng download (`block_downloads`, `allow_downloads_to`).
- [x] `crates/hub-browser-host`:
  - [x] `ProfileStore` (`meta.json` `0600` + `user-data/` `0700`, validate ID chống path traversal, pause/resume, delete).
  - [x] `LimitStore` (`limits-state.json` atomic `0600`, cooldown từng model, trạng thái `signed_out`).
  - [x] `ProfileFailoverCoordinator` (`InFlightGuard` RAII, bỏ qua profile paused/cooldown/signed-out, load balance).
  - [x] `RamGuard` (`sysinfo` probe thật + `MockProbe` unit test, trần 3 tab / 2 idle khi bật `low_resource`).
  - [x] `FreshSurfacePool` (`reserve`/`publish`/`claim`/`reap_expired`/`invalidate_profile`/`enforce_limits`).
  - [x] `downloader` (*Chrome for Testing* đa nền tảng `mac-arm64`, `mac-x64`, `win64`, `linux64`, giải nén an toàn).
  - [x] `ManagedChromeHost` cài đặt `BrowserSurfaceHost` (chuyển đổi `HeadlessNew` ↔ `Headed`, `mute_browser_audio`, `launch_headed_login`, `shutdown` & `Drop` dọn sạch Chrome).
- [x] `crates/hub-cli` (`codex-hub`):
  - [x] `profiles` (`list`, `add`, `login`, `pause`, `resume`, `remove`).
  - [x] `browser install [--platform ...] [--json]`.
  - [x] `cdp-smoke [--json]` với mini loopback HTTP server kiểm thử thật toàn bộ luồng CDP.
- [x] Nghiệm thu:
  - [x] `cargo fmt --all -- --check` — pass.
  - [x] `cargo clippy --workspace --all-targets -- -D warnings` — 0 warnings.
  - [x] `cargo test --workspace` — 32 unit/integration tests pass.
  - [x] `codex-hub cdp-smoke` & `cdp-smoke --json` trên Google Chrome 159 (Mac M1) — **PASS**, tổng ~1.3s–1.5s, `acquire_ms` 452–609ms, `cdp_connect_ms` 6–8ms, `VerifiedCdpClick` = `clicked(attempts=1)`, `0` Chrome mồ côi.
  - [x] Kiểm tra vòng đời `codex-hub profiles` trên `CODEX_HUB_HOME=/tmp/codex-hub-cli-test` và dọn sạch.

## Kết quả đo thực tế (`codex-hub cdp-smoke --json`, Mac M1, Google Chrome 159.0.8154.110)
- `acquireMs`: `452`
- `cdpConnectMs`: `6`
- `domTitle`: `"Codex Hub CDP Smoke"`
- `humanInputOk`: `true`
- `verifiedClickOutcome`: `"clicked(attempts=1)"`
- `fileAttachCount`: `1`
- `clipboardSalvaged`: `"SALVAGED_OK_123"`
- `networkCompleted`: `1`, `networkInFlight`: `0`
- `orphanPidsRemaining`: `[]`
- `totalMs`: `1306`

## Bước kế tiếp
- **Chặng 3 — MVP 1 (Gemini End-to-End):** `hub-turn-engine`, `adapter-gemini` (Dual-UI Quill + Base UI/Lexical, EN/VI, Model Discovery, Limit parser), `hub-api` (Axum + Utoipa OpenAPI 3.0.3) và test E2E thật bằng `codex exec`.
