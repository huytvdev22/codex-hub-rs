# 083 — Bảng Markdown scroll ngang/mở rộng, Gemini Model/Thinking đa tài khoản, Load Balancer & Parity Limits

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Thẻ Trello:** `#25`, `#27`, `#28` (`opensource / codex-hub`)

## ⚡ TL;DR
- **Triệu chứng:** Bảng Markdown nhiều cột bị ép bẹp thay vì cuộn ngang/mở rộng (`#25`); Gemini quét model/thinking sai lệch giữa 3 dạng tài khoản (flyout, không Auto/Thinking, inline accordion) và Load Balancer giữa các profile không chia tải (`#27`); chức năng Limits thiếu `buckets`, progress bar, kiểm tra ChatGPT/Claude/multi-profile và lịch sử chu kỳ như bản TS cũ (`#28`).
- **Nguyên nhân gốc rễ:** Thiếu `min-width: 0; max-width: 100%` và `width: max-content` trên bảng Markdown; `model_discovery.rs` không bắt inline accordion `Thinking level ^` và `capability.rs` click trigger làm sập accordion mở sẵn; `engine.rs` chưa gọi `acquire_in_flight` và `failover.rs` thiếu Round-Robin + phá sticky khi rảnh; `LimitStore`/`routes.rs`/`MonitoringPage.tsx` chỉ lưu summary phẳng, hardcode Gemini và không hợp nhất toàn bộ `ProfileStore`.
- **Cách sửa:** Nâng cấp `MarkdownTable` có scroll ngang + modal mở rộng toàn khung; hỗ trợ cả 3 dạng Gemini Mode Picker + `supported_reasoning_levels` + catalog union đa profile; nối `acquire_in_flight` trong `execute_turn`, thêm Round-Robin theo `(provider, profile_id)` và giữ sticky khi rảnh; khôi phục đầy đủ `UsageLimitBucket`, parser `/backend-api/wham/usage` + DOM fallback cho ChatGPT/Gemini/Claude, `refresh_limits_batch`, `list_limits_snapshot` và UI card + `<progress>` trên `MonitoringPage.tsx`.

## Chi tiết thay đổi

### 1. Thẻ `#25` — Bảng Markdown
- `apps/hub-desktop/src/components/MarkdownView.tsx`: thêm component `MarkdownTable` với thanh header `cols × rows`, nút **Mở rộng / Thu gọn** mở modal toàn khung (`min(94vw, 1360px)`, `Escape` để đóng) và class `.is-wide-table` cho bảng ≥ 4 cột.
- `apps/hub-desktop/src/styles/chat.css`: bổ sung `min-width: 0; max-width: 100%` cho `.chat-assistant-row`/`.md-root`, `.md-table-scroll` `overflow-x: auto`, `.md-table.is-wide-table` `width: max-content; min-width: 100%`, `th { white-space: nowrap }`, `td { min-width: 110px; max-width: 340px }`.

### 2. Thẻ `#27` — Gemini Model/Thinking đa tài khoản & Load Balancer
- `crates/hub-core/src/traits.rs`: thêm `supported_reasoning_levels` vào `DiscoveredModel`.
- `crates/adapters/adapter-gemini/src/model_discovery.rs`: lọc menu đang visible, phát hiện cả flyout `Thinking level >` lẫn inline accordion `Thinking level ^`, lọc radio `minimal/low/medium/high/xhigh` (EN/VI) ra khỏi danh sách model, đọc mức thinking thực tế (hover nhẹ nếu là flyout), giữ `gemini/auto` fallback ở `priority: 0` cho tài khoản không có `Auto`.
- `crates/adapters/adapter-gemini/src/capability.rs`: kiểm tra `sub_probe.sub_open` **trước** khi hover/click `Thinking level` để tránh click làm đóng sập accordion đang mở; lọc radio effort inline khỏi danh sách model items.
- `crates/hub-turn-engine/src/catalog.rs`: thêm `supported_profiles`, `profile_reasoning_levels` và `profile_models`, hỗ trợ `replace_provider_models_by_profiles` (hợp nhất union) và `preferred_profiles_for_model`.
- `crates/hub-browser-host/src/failover.rs`: thêm con trỏ Round-Robin `last_load_balanced`, đếm tải theo `(provider, profile_id)`, giữ profile sticky khi rảnh (`in_flight == 0`), chỉ san tải khi sticky bận, và hỗ trợ lọc theo `preferred_profiles`.
- `crates/hub-turn-engine/src/engine.rs`: gắn `let _in_flight_guard = self.failover.acquire_in_flight(...)` trong `execute_turn`, lọc `preferred_profiles`, và nâng cấp `refresh_models(provider, None)` quét toàn bộ profile khả dụng.
- `crates/hub-api/src/schema.rs` & `apps/hub-desktop/src/pages/ModelsPage.tsx`: expose `supported_profiles`/`profile_reasoning_levels` và hiển thị badge số profile hỗ trợ.

### 3. Thẻ `#28` — Khôi phục đầy đủ Limits
- `crates/hub-core/src/traits.rs`: thêm `UsageLimitBucket`, `DEFAULT_LIMIT_WARNING_THRESHOLD_PERCENT` (80%), `compute_limit_bucket_severity`, mở rộng `ProfileUsageSnapshot` (`#[serde(default)]`).
- `crates/hub-browser-host/src/limits.rs`: thêm `parse_quota_reset_at_ms`, `format_reset_remaining_text`, `classify_limit_status_with_buckets`, mở rộng `ProfileLimitRecord` (`#[serde(default)]`).
- `crates/adapters/adapter-gemini/src/usage_limit.rs`: poll chờ `[data-usage-island-root]` hydrate, phát hiện `unusual traffic` (`SafeguardBlocked`), xuất `buckets` + fallback quét dòng `section_text`.
- `crates/adapters/adapter-chatgpt/src/lib.rs`: kiểm tra `https://chatgpt.com/settings/usage?tab=overview`, ưu tiên JSON `/backend-api/wham/usage` (5-hour, Weekly, Code Review, Credits, plan, reset) và fallback DOM `<progress>`.
- `crates/adapters/adapter-claude/src/lib.rs`: xuất bucket `claude_usage` + `reset_text` khi chạm giới hạn.
- `crates/hub-turn-engine/src/engine.rs`: giữ `model_cooldowns` còn hạn khi refresh, thêm `refresh_limits_batch` và `list_limits_snapshot` hợp nhất `ProfileStore` + `LimitStore` + `ProfileQuotaCycleStore`.
- `crates/hub-api/src/schema.rs` & `routes.rs`: mở rộng `LimitItemDto` + `LimitBucketDto` + `QuotaCycleUsageDto` đồng bộ OpenAPI 3.0.3; `/admin/limits/refresh` bỏ hardcode fallback Gemini, hỗ trợ quét tất cả provider hỗ trợ khi `provider == null`.
- `apps/hub-desktop/src/pages/MonitoringPage.tsx`, `lib/api.ts`, `styles/pages.css`, `AssistantChatTab.tsx`: nhóm card theo Provider, nút **Kiểm tra tất cả** / **Quét provider** / **Kiểm tra** từng profile, thanh `<progress>` đổi màu theo `severity`, hiển thị lịch sử chu kỳ chạm quota (`cycleUsage`) và cập nhật slash command `/limits`.

### 4. Bản vá sau khi tự test sống (API + `cua-driver`)
- **#25 Modal Mở rộng bảng bị nhốt trong bong bóng chat:** Do `.chat-msg-row` dùng `content-visibility: auto`, `position: fixed` tạo containing block cục bộ → chuyển modal sang `createPortal(..., document.body)` trong `MarkdownView.tsx`.
- **#27 Gemini `supports_reasoning: false` khi đang đứng ở `Auto` & cold-start skip `main`:** Khi chọn `Auto`, Gemini ẩn hoàn toàn `Thinking level`. Nâng cấp `discover_models_on_session` thêm `ensure_mode_menu_open_for_discovery` (chờ trigger 8s + DOM click fallback) và probe mức thinking riêng từng model cụ thể (rồi khôi phục lựa chọn ban đầu).
- **#28 ChatGPT Limits `401` giả:** `fetch('/backend-api/wham/usage')` thiếu header `Authorization: Bearer <accessToken>` từ `/api/auth/session` → lấy token trước khi gọi, chỉ trả `AuthRequired` khi `/api/auth/session` xác nhận không có `user`/`accessToken`, ngược lại rơi xuống DOM fallback.
- **#28 Gom nhóm `unsupported`:** `build_enriched_limit` trả `status: "unsupported"` khi `!is_supported && active_cooldowns.is_empty() && buckets.is_empty()` bất kể còn bản ghi cũ trống.
