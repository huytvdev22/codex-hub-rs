# 147 — Panic UTF-8 ở `parser.rs`, sai cooldown Claude `tomorrow at HH:MM AM`, lọc Trace sót row Gemini & timeout Gemini Helium

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-protocol`, `hub-assistant`, `hub-browser-host`, `hub-turn-engine`, `hub-api`, `adapter-gemini`, `adapter-chatgpt`, `adapter-claude`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** (1) Luồng Claude (`assistant:desk_df98c34483ef`) dừng trắng màn hình sau ~30 step mà không lưu lỗi hay tiến độ; (2) Claude `huytvdev22`/`huytvdev26` báo `"until tomorrow at 3:50 AM"`/`"4 AM"` nhưng UI hiện `Cooldown · 23:31`/`23:34` (+30p); (3) Tab Hiệu năng lọc `claude-sonnet-5-6` vẫn còn sót row `gemini/helium` và thiếu cột giờ bắt đầu; (4) Gemini Helium bị cắt đúng `360065ms` (6p) khi đang tổng hợp báo cáo dài.
- **Nguyên nhân gốc rễ:** (1) `strip_gemini_cite_markers_in_line` cắt `&rest[..6]` theo byte không kiểm tra biên ký tự UTF-8 gây panic `tokio-rt-worker` khi gặp `[10 – 20]` (dấu `–` nằm ở byte 4..7); `ORIGINAL_GOAL_MAX_CHARS = 1_200` quá ngắn khiến failover mất yêu cầu 8 mục; (2) `handle_quota_failure` luôn truyền `reset_at_ms: None`, còn `parse_quota_reset_at_ms_with_tz_offset` chưa xử lý `tomorrow` + giờ nguyên `4 AM` và bị nhánh `ends_with('m')` gây nhiễu; (3) Bảng trace dùng `key={item.traceId}` bị trùng khi 1 trace có nhiều step nên React reconcile giữ lại DOM node Gemini cũ; (4) `hard_timeout_ms` mặc định chỉ `360_000` (6p).
- **Cách sửa:** Kiểm tra `.as_bytes().get(..6)` an toàn UTF-8 + `line.get(1..)` trong `parser.rs`, nâng `ORIGINAL_GOAL_MAX_CHARS = 4_000`; sửa `parse_quota_reset_at_ms_with_tz_offset`, fallback trong `record_quota_cooldown`, truyền `parsed_reset_at_ms` ở `hub-turn-engine`, hiển thị `(DD/MM)` khi cooldown sang ngày khác ở `ProvidersPage.tsx`; thêm `timestampMs`/`startedAtMs` ở `hub-api`, đổi React key duy nhất & thêm cột **Bắt đầu** (`HH:MM:SS`) ở `MonitoringPage.tsx`; nâng `hard_timeout_ms` mặc định lên `600_000` (10p) cho Gemini/ChatGPT/Claude (giữ `idle_timeout_ms = 180_000`).

## Chi tiết thay đổi
- `crates/hub-protocol/src/parser.rs`: sửa `rest.as_bytes().get(..6)`, `line.get(1..)`, thêm test `strip_gemini_cite_markers_never_panics_on_multibyte_brackets`.
- `crates/hub-assistant/src/harness.rs`: nâng `ORIGINAL_GOAL_MAX_CHARS` từ `1_200` lên `4_000`.
- `crates/hub-browser-host/src/limits.rs`: sửa `parse_quota_reset_at_ms_with_tz_offset` (không hiểu nhầm `am`/`pm` là `m`, xử lý `tomorrow`/`ngày mai`, thêm fallback giờ nguyên `AM/PM`), fallback parse trong `record_quota_cooldown`, thêm 2 unit test.
- `crates/hub-turn-engine/src/engine.rs`: truyền `parsed_reset_at_ms` vào `handle_quota_failure` ở cả 2 call site.
- `crates/hub-api/src/schema.rs` & `crates/hub-api/src/admin_extra.rs`: thêm `timestamp_ms` và `started_at_ms` vào `PerformanceEntryDto`.
- `apps/hub-desktop/src/lib/api.ts`, `MonitoringPage.tsx`, `ProvidersPage.tsx`: sửa React key bảng trace, thêm cột **Bắt đầu**, hiển thị `(DD/MM)` cho badge Cooldown khác ngày.
- `crates/adapters/adapter-{gemini,chatgpt,claude}/src/lib.rs`: nâng `hard_timeout_ms` mặc định lên `600_000`.
