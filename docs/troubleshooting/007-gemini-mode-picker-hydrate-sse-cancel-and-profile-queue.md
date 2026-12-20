# 007 — `gemini/helium` lỗi Mode Picker chưa hydrate, SSE disconnect không tự hủy turn & 3 tab song song gây `google.com/sorry`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `adapter-gemini`, `hub-api`, `hub-turn-engine`, `hub-core`, `hub-cli`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Benchmark `codex-cli 0.171.0` gặp `Không tìm thấy nút Mode Picker` trên tab mới (`gemini/helium`/`neon`); `activeTurns`/`httpActiveTurns` bị treo mãi sau khi kill `codex exec`; chạy 3 tab song song trên 1 profile kích hoạt `google.com/sorry` (CAPTCHA).
- **Nguyên nhân gốc rễ:** `ensure_capability` đọc `read_trigger_snapshot` đúng 1 lần không chờ hydrate; SSE task bên Axum không lắng nghe `sse_tx.closed()` / lỗi gửi heartbeat và `execute_turn` thiếu RAII release guard khi future bị drop; thiếu hàng đợi/giới hạn turn đồng thời theo từng profile.
- **Cách sửa:** Poll `bard-mode-menu-button` tối đa `7s` (mỗi `150ms`, `1.5s` cho `auto`) và chờ item trong menu (`1.5s`); hủy turn + nhả surface tức thì qua `sse_tx.closed()`, `SurfaceReleaseGuard` và `426` + `Connection: close`; thêm `max_concurrent_turns_per_profile` mặc định `1` (Semaphore hàng đợi hỗ trợ `cancel_turn` ngay lúc chờ, còn khác profile chạy song song bình thường).

## Ghi chú kiểm chứng
- **Đã pass unit/integration/mock tests (0 warnings):**
  - `adapter-gemini`: `live_mock_gemini_waits_for_delayed_mode_picker_helium_and_neon` (nút Mode Picker xuất hiện trễ `450ms`, chọn thành công cả `gemini/helium` lẫn `gemini/neon` trên tab mới).
  - `hub-api`: `cancels_backend_turn_immediately_when_sse_client_disconnects` (drop response stream ngay sau `response.created` → `activeTurns == 0 && httpActiveTurns == 0`).
  - `hub-turn-engine`: `serializes_concurrent_turns_on_same_profile_but_allows_parallel_across_profiles` và `cancels_queued_turn_while_waiting_for_profile_slot`.
- **Ghi chú về `codex-cli 0.171.0` WebSocket retry:** `codex features list` báo `responses_websockets` và `responses_websockets_v2` đều ở trạng thái `removed`, nên không ghi khóa lỗi thời vào `~/.codex/config.toml`; gateway xử lý bằng `HTTP 426` + `Connection: close` + JSON `websocket_not_supported`.
