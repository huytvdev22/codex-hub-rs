# 148 — Refresh hạn mức Claude báo giả "Bình thường", đứng treo khi gửi vào tài khoản hết quota & lọc provider tab Profiles

> **Trạng thái:** ✅ Đã Confirm  
> **Ngày xử lý:** 2027-01-01  
> **Phạm vi:** `adapter-claude`, `hub-browser-host`, `hub-turn-engine`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Bấm refresh hạn mức trên Claude Web báo giả `"Bình thường"` dù đang hiện `"You are out of free messages until tomorrow at 3:50 AM"`; gửi lượt mới vẫn điều hướng vào tài khoản hết quota rồi đứng treo; tab Giám sát → Profiles chưa có bộ lọc theo nhà cung cấp.
- **Nguyên nhân gốc rễ:** Bộ dò DOM Claude chỉ gọi `document.querySelector(CLAUDE_NOTICES)` (dễ trúng `role="alert"` rỗng), lấy riêng `innerText` của thẻ `<a>` trong `CLAUDE_USAGE_LIMIT_BANNER`, không tải lại `/new` / chờ hydrate banner async; `LimitStore` chưa khóa wildcard `*` cho hạn mức toàn tài khoản Claude và `refresh_limits_with_options` chưa ghi `model_cooldowns["*"]` khi `status = Exhausted`.
- **Cách sửa:** Viết helper JS 4 tầng `__codexClaudeProbeLimit()` dùng chung cho `wait_for_composer`, `submit`, `poll_and_extract_step` và `check_usage_limit` (kèm làm sạch summary & tách `reset_at`); ép nạp mới `/new` + chờ hydrate `1.8s` khi quét hạn mức; khóa wildcard `*` + fallback `reset_at_ms` trong `LimitStore` & `refresh_limits_with_options`; thêm dropdown lọc theo provider và nút `Quét <Provider>` trong tab Giám sát → Profiles.

## Chi tiết thay đổi
1. **`crates/adapters/adapter-claude/src/lib.rs` & `turn_steps.rs`**:
   - Mở rộng `CLAUDE_LIMIT_MARKERS`, thêm `clean_claude_limit_summary`, `extract_claude_reset_hint`.
   - Thêm helper JS 4 tầng `js_claude_limit_probe_helpers()` (`__codexClaudeProbeLimit()`), loại trừ tuyệt đối `user-message`, `assistant-message`, `chat-input`, `nav`, `aside`, `header`.
   - Nối `check_claude_limit_on_session` vào `wait_for_composer` và `verify_cloudflare_and_wait_composer`; dùng `__codexClaudeProbeLimit()` trong `read_claude_submit_state` và `poll_and_extract_step` để fail-fast trả `HubError::QuotaExhausted` kèm `reset_at`.
   - Cập nhật `ClaudeAdapter::check_usage_limit` nạp mới `/new` (đi qua `about:blank` nếu trùng URL) và chờ tối đa 15s (sau khi thấy composer chờ thêm 6 nhịp × 300ms cho banner async hydrate xong).
2. **`crates/hub-browser-host/src/limits.rs` & `crates/hub-turn-engine/src/engine.rs`**:
   - Thêm `is_account_wide_quota_limit(provider, summary)`; ghi `model_cooldowns["*"]` khi Claude hoặc lỗi hạn mức toàn tài khoản chạm limit.
   - Bổ sung fallback trong `LimitStore::active_cooldown_reset_at`: nếu `status == LimitStatus::Exhausted` và `reset_at_ms > now_ms` thì vẫn chặn routing dù `model_cooldowns` rỗng.
   - Trong `refresh_limits_with_options`: fallback parse `snap.summary` cho `reset_at_ms`, tự điền `model_cooldowns["*"]`, `record.reset_at_ms` và `bucket.reset_at_ms` khi `Exhausted`.
3. **`apps/hub-desktop/src/pages/MonitoringPage.tsx`**:
   - Thêm dropdown lọc theo nhà cung cấp (`profileProviderFilter`) trên toolbar tab Giám sát → Profiles và cập nhật nút `Quét tất cả` → `Quét <Provider>` theo bộ lọc hiện tại.

## Kiểm thử
- Unit tests:
  - `adapter-claude`: `detect_claude_limit_notice`, `clean_claude_limit_summary`, `extract_claude_reset_hint`.
  - `hub-browser-host`: `record_quota_cooldown_falls_back_to_parsing_summary_text` (kiểm tra wildcard `*`), `exhausted_status_with_future_reset_blocks_routing_even_without_model_cooldowns`.
  - `hub-turn-engine`: `claude_exhausted_limit_refresh_records_wildcard_cooldown_and_skips_in_routing`.
- **Phát hiện bổ sung & đã vá khi test live `claude/huytvdev26`:**
  - Lần quét đầu tiên `claude/huytvdev26` trả `status: "exhausted"` nhưng `summary: "\uE001"` (ký tự icon Private Use Area) và fallback cooldown `+30m` do Tầng 2 (`[data-composer-send-blocked]`) `return` sớm khi `!limitRe.test(bestText)`.
  - Đã sửa `clean_claude_limit_summary` lọc ký tự PUA (`\uE000..=\uF8FF`) + ký tự điều khiển; đổi Tầng 2 sang gắn cờ `bannerBlocked` để rơi tiếp xuống Tầng 3/4 khi chưa khớp regex hạn mức; và trong `check_usage_limit` chờ tối đa 4 nhịp (`~1.2s`) nếu thấy `lim_blocked` mà chưa có câu thông báo.
- **Kiểm thử live & trực quan (`hub-desktop` release mới):**
  - `POST /admin/limits/refresh` cho `claude/huytvdev22` (`force: true`): `status: "exhausted"`, `summary: "You are out of free messages until tomorrow at 3:50 AM"`, `resetAtMs: 1798836600000` (`Sat Jan 02 2027 03:50:00 GMT+0700`), `modelCooldowns: { "*": 1798836600000 }`.
  - `POST /admin/limits/refresh` cho `claude/huytvdev26` (`force: true`): `status: "exhausted"`, `summary: "You are out of free messages until tomorrow at 4:00 AM"`, `resetAtMs: 1798837200000` (`Sat Jan 02 2027 04:00:00 GMT+0700`), `modelCooldowns: { "*": 1798837200000 }`.
  - Kiểm tra trực quan bằng `cua-driver` trên cả **Dark Mode** và **Light Mode**: tab `Profiles 2` (`2 hết quota`), 2 dòng đầu `Claude huytvdev22` & `Claude huytvdev26` hiện rõ badge `Hết quota`, thanh đỏ `0% left` và mốc reset `until tomorrow at 3:50 AM` / `4:00 AM`; dropdown lọc `Lọc theo nhà cung cấp` hiển thị gọn đúng bố cục.
  - Đã khôi phục nguyên trạng preset UI gốc của user (`themeMode: "dark"`, `accent: "emerald"`, `surface: "warm"`, `font: "system"`, `fontScale: "compact"`, `language: "vi"`).
  - Cổng kiểm định `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (`adapter-claude`, workspace, `src-tauri`) và `npm run build` đều PASS 100%.
