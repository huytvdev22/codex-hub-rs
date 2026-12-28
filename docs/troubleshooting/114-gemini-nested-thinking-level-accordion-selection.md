# 114 — Gemini inline accordion `Thinking level` không chọn được do `aria-haspopup="false"`, trigger bọc item con và `|| document`

> **Trạng thái:** `✅ Đã Confirm`  
> **Phạm vi:** `adapter-gemini` (`capability.rs`, `model_discovery.rs`), `apps/hub-desktop/src-tauri` (`webview_host.rs`)

## ⚡ TL;DR
- **Triệu chứng:** Trên các tài khoản Gemini Angular dạng inline accordion như `gemini/huytvdev27`, quét model nhận đủ `Low / Medium / High`, nhưng khi gửi tin nhắn kèm `reasoning` (`medium`/`high`) vẫn kẹt ở `Low` và `modelSelectMs` kéo dài ~`2.2s`.
- **Nguyên nhân gốc rễ:** Mọi mục `<gem-menu-item role="menuitemradio">` (`Low`, `Medium`, `High`) trên Gemini đều gắn thuộc tính `aria-haspopup="false"`, khiến `el.hasAttribute('aria-haspopup')` ở 4 vị trí trong `capability.rs` lọc bỏ toàn bộ mục effort (dù cú click mở accordion đã đặt `aria-expanded="true"`); cộng hưởng với việc `js_find_thinking_submenu_expr` trượt trường hợp trigger bọc trực tiếp các item con, `parse_effort_from_ui_text` đọc nhầm chuỗi gộp đa mức, fallback `el.click()` có nguy cơ double-toggle đóng accordion, và `item_expr` dùng `({submenu_expr}) || document` dễ bấm nhầm `Auto`.
- **Cách sửa:** Thay `hasAttribute('aria-haspopup')` bằng `isSubmenuTriggerAttr(el)` (chỉ coi `menu`/`true`/`listbox` hoặc `aria-expanded` là trigger); hỗ trợ 4 tầng tìm submenu (gồm trực tiếp `.submenu-container`/`[data-nested]` và chính `trig` bọc item effort); lọc trùng đa mức trong `parse_effort_from_ui_text` và strip node con ở `probe_trig_js`; bỏ `|| document` kèm hậu kiểm `isValidEffortItem(el)` trong `item_expr`; chống double-toggle `aria-expanded === 'true'`; đồng bộ `cleanFirstLine`/`isEffortLabel`; xóa `NO_THINKING_LEVEL_CACHE` sau khi quét model; bổ sung `[role="radio"], gem-menu-item` vào `click_at` của `webview_host.rs`.

## Chi tiết thay đổi
1. **`crates/adapters/adapter-gemini/src/capability.rs`:**
   - Thêm `isSubmenuTriggerAttr(el)`, `stripIcons`, `ownFirstLine`, `effortWithDescRe`, `isEffortLabel`, `effortBucket` trong `JS_INLINE_EFFORT_HELPER`.
   - Thay toàn bộ 4 chỗ `el.hasAttribute('aria-haspopup')` bằng `isSubmenuTriggerAttr(el)` (fix lỗi chí mạng với `aria-haspopup="false"` trên DOM thật `huytvdev27`).
   - Mở rộng `js_find_thinking_submenu_expr` 4 tầng (kể cả `.submenu-container`/`[data-nested]` không bọc `[role="menu"]`, và chính `trig` khi `trig` bọc trực tiếp `Low/Medium/High`).
   - Chặn `parse_effort_from_ui_text` trả `None` khi chuỗi chứa từ 2 mức effort khác nhau; sửa `probe_trig_js` clone & loại node con trước khi đọc header; chỉ dùng fast-path text header khi submenu chưa mở.
   - Bỏ hoàn toàn fallback `|| document` trong `item_expr` và xác minh `isValidEffortItem(el)` trước khi trả phần tử.
   - Ở `dom_click_open_js`, kiểm tra `el.getAttribute('aria-expanded') === 'true'` trước khi gọi `el.click()` để tránh double-toggle đóng sập accordion.
   - Đổi `clear_known_without_thinking_level` sang `pub(crate)`.
2. **`crates/adapters/adapter-gemini/src/model_discovery.rs`:**
   - Trong `discover_models_on_session`, xóa `NO_THINKING_LEVEL_CACHE` cho mọi model quét thấy có Thinking.
3. **`apps/hub-desktop/src-tauri/src/webview_host.rs`:**
   - Thêm `[role="radio"], gem-menu-item` vào `rawEl.closest(...)` của `TauriWebviewPage::click_at`.

## Unit tests & kiểm chứng thực tế
- Unit tests mới trong `capability.rs`: `parse_effort_from_ui_text_rejects_multi_effort_container_text`, `inline_effort_radios_expr_allows_nested_submenu_container`, `ignores_aria_haspopup_false_on_gemini_effort_items`.
- Cổng kiểm định (`fmt`, `clippy -D warnings`, `test`) và `cargo build --release` cho cả workspace gốc lẫn `apps/hub-desktop/src-tauri`: exit code `0`.
- Kiểm thử sống trên bản release (`PID 60411`):
  - `huytvdev27` (`gemini/helium`, `reasoning: "medium"`): `200 OK`, `modelSelectMs: 787ms` (giảm từ `2266ms`), xác nhận `cua-driver` hiển thị **`Open mode picker, currently Helium Medium`**.
  - `huytvdev27` (`gemini/helium`, `reasoning: "high"`): `200 OK`, `modelSelectMs: 477ms`, xác nhận `cua-driver` hiển thị **`Open mode picker, currently Helium High`**.
  - `huytvdev26` (`gemini/helium`, `reasoning: "high"`): `200 OK`, `modelSelectMs: 1320ms` (không hồi quy).
