# 106 — Gemini Tiếng Việt `Cấp độ tư duy` không chọn đúng Thinking level & Panel Kết quả quét model đa provider

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `adapter-gemini` (`selectors.rs`, `capability.rs`, `model_discovery.rs`, `turn_steps.rs`), `hub-turn-engine` (`engine.rs`, `lib.rs`), `hub-api` (`schema.rs`, `routes.rs`), `apps/hub-desktop` (`api.ts`, `ProvidersPage.tsx`, `settings.css`), `AGENTS.md`

## ⚡ TL;DR
- **Triệu chứng:** Trên Gemini Web Tiếng Việt cửa sổ hẹp (inline accordion `Cấp độ tư duy ^` như `huytv8895`), hệ thống không chọn được mức Thinking yêu cầu và kẹt ở `Thấp`; màn hình **Nhà cung cấp AI** khi bấm *Quét model* cũng không hiển thị chi tiết từng tài khoản nào đủ/thiếu Thinking hoặc bị lỗi.
- **Nguyên nhân gốc rễ:** Regex tìm trigger Thinking thiếu cụm `"Cấp độ tư duy"`, `try_select_thinking_level` thoát sớm `TriggerMissing` trước khi kiểm tra các radio effort đang mở sẵn trong `mainMenu` và còn ghi `NO_THINKING_LEVEL_CACHE` 30 phút (làm lượt sau skip 0-click luôn); đồng thời `probe_item_js` có nguy cơ khớp nhầm `"Thinking level"` vào pattern `medium` trên inline accordion, và `POST /admin/models/refresh` chỉ trả danh sách union phẳng không kèm báo cáo từng profile.
- **Cách sửa:** Bổ sung `GEMINI_THINKING_LABEL_JS_REGEX` hỗ trợ `Cấp độ tư duy` / `Mức độ tư duy` / `Mức độ suy luận`, strip icon token `check_small`/`done`, dùng strict regex chống đụng độ trên inline accordion, probe cả trigger lẫn inline effort radios kèm chờ hydrate ngắn sau khi đổi model, log cảnh báo khi `thinking_selected == false`; đồng thời thêm `ModelsRefreshReport` / `ModelsScanReportDto` (đồng bộ OpenAPI 3.0.3) với cảnh báo đơn profile + so sánh chéo đa tài khoản và hiển thị panel `.providers-scan-report` trên `ProvidersPage` cho cả 6 provider.

## Chi tiết thay đổi
1. **`crates/adapters/adapter-gemini`:**
   - `selectors.rs`: thêm hằng số dùng chung `GEMINI_THINKING_LABEL_JS_REGEX`.
   - `capability.rs`: cập nhật `js_find_thinking_trigger_expr`, `js_find_thinking_submenu_expr`, `js_filter_model_items_expr`, `read_menu_item_labels`, `build_model_item_probe_js` và `try_select_thinking_level` (phát hiện `hasInlineEffortRadios`, strict pattern khi `sub === mainMenu`, không thoát sớm `TriggerMissing` nếu inline accordion đang mở sẵn, hỗ trợ `aria-selected`/`data-selected`, chờ hydrate tối đa 500ms sau khi vừa đổi model).
   - `model_discovery.rs`: dùng `GEMINI_THINKING_LABEL_JS_REGEX`, phát hiện `hasInlineEffortItems` và strip icon token khi tách model khỏi radio effort; bổ sung fallback click mở accordion trong `probe_thinking_flyout_levels` nếu hover không mở.
   - `turn_steps.rs`: ghi `tracing::warn!` rõ ràng nếu yêu cầu Thinking nhưng `!cap_res.thinking_selected`.
2. **`crates/hub-turn-engine` & `crates/hub-api`:**
   - Thêm `ProfileModelScanReport`, `ModelsRefreshReport`, `evaluate_profile_scan_warnings`, `annotate_cross_profile_scan_warnings`, và `refresh_models_detailed`.
   - Mở rộng `ModelsListResponse` với `scanReport?: ModelsScanReportDto` (chỉ trả ở `POST /admin/models/refresh`) và đăng ký schema vào OpenAPI 3.0.3.
3. **`apps/hub-desktop` & `AGENTS.md`:**
   - `api.ts`, `ProvidersPage.tsx`, `settings.css`: thêm panel `.providers-scan-report` phẳng dùng token thật trong `tokens.css` (Light & Dark Mode), có summary badge (`ready`/`warning`/`error`), lọc *Chỉ hiện cảnh báo/lỗi*, *Thu gọn/Mở rộng*, *Đóng*, nút *Quét lại* từng tài khoản và chip hiển thị mức Thinking từng model.
   - `AGENTS.md`: bổ sung quy tắc dựng mockup UI để user chốt trước khi sửa giao diện FE.

## Unit tests đã bổ sung
- `adapter-gemini`: test regex `Cấp độ tư duy`, inline effort radios có `check_small` và chống đánh dấu sai `hasThinkingTrigger = false`.
- `hub-turn-engine`: `evaluate_and_annotate_model_scan_warnings_cover_all_cases`.
