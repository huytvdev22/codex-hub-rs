# 001 — Chrome 159 `HeadlessNew`: `Input.dispatchMouseEvent` khựng 5s khi mở WS CDP thứ 2 lên cùng tab

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate / Adapter:** `hub-cdp` / `adapter-gemini`

## ⚡ TL;DR
- **Triệu chứng:** `focus_selector` khựng đúng `~5015ms` và `click_selector` timeout `3000ms` tại `Input.dispatchMouseEvent` trong `live_mock_gemini_dual_ui_end_to_end`, dù `discover_models` trước đó chạy chỉ `~200ms`.
- **Nguyên nhân gốc rễ:** Mở liên tiếp kết nối WebSocket CDP thứ 2 vào cùng `/devtools/page/<id>` sau khi kết nối thứ nhất bị abort (không đóng tab sau `discover_models`) khiến Chrome 159 `headless=new` chờ ACK input compositor ~5s trên phiên cũ; ngoài ra mock HTTP server đọc 1 packet chưa đủ `Content-Length` dễ gây TCP RST.
- **Cách sửa:** Tách vòng đời tab sạch giữa `discover_models` và `run_text_turn` (`host.release_surface(..., false)` đúng hợp đồng `WebTurnEngine::refresh_models`), đọc đủ HTTP header + `Content-Length` trong mock server, và bổ sung diagnostic (`response_count`, `is_generating`, `net_in_flight`) vào lỗi timeout của `observer.rs`.

## Ghi chú cho Chặng 4 / tối ưu tiếp
- Khi tối ưu multi-turn trên tab retained thật (`run_text_turn` gọi lặp nhiều lần trên cùng `surface_id`), nên cache/tái sử dụng `CdpPageSession` theo `surface_id` trong `GeminiAdapter` thay vì reconnect WebSocket CDP mới mỗi turn (vừa né hẳn khựng 5s trên Chrome 159 vừa giảm `cdp_connect_ms` về `0ms`).
