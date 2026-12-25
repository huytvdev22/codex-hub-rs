# 095 — Quét và chọn model ChatGPT / Claude chỉ trả `auto`, sai role ARIA và đánh dấu giả `SignedIn`

> **Trạng thái:** ✅ Đã Confirm  
> **Crate / Adapter:** `adapter-chatgpt`, `adapter-claude`  
> **Đối chiếu:** `codex-chatgpt-web/src/adapters/{chatgpt,claude}/{model-discovery,capability-picker}.ts`

## ⚡ TL;DR
- **Triệu chứng:** Bấm quét model trên ChatGPT và Claude thường chỉ trả về mỗi `<provider>/auto` (thậm chí khi hết phiên đăng nhập vẫn báo `SignedIn` và ghi đè catalog cũ), hoặc nhặt nhầm `"More models"` / bỏ sót model thật trong submenu `Legacy` / `More models`, và không khớp model khi gửi tin nhắn.
- **Nguyên nhân gốc rễ:** Cả hai adapter chạy `trigger.click()` + `querySelectorAll(...)` đồng bộ trong 1 lần `eval_json` (menu Radix/React chưa kịp mount), không chờ trang hydrate, thiếu kiểm tra `AuthRequired`, Claude quét sai ARIA role (`[role="menuitem"], [role="option"]` thay vì `[role="menuitemradio"]`), chuẩn hóa slug biến dấu `.` phiên bản thành `-`, và nuốt lỗi `eval_json` rồi vẫn trả `Ok([auto])`.
- **Cách sửa:** Tách `model_discovery.rs` riêng cho `adapter-chatgpt` và `adapter-claude` ngang chuẩn `adapter-gemini` & bản TS cũ: chờ ready + check Auth/Cloudflare (fail-fast không nuốt lỗi), mở menu bất đồng bộ bằng `VerifiedCdpClick` + DOM click fallback, đọc đúng `[role="menuitemradio"]` (bỏ menu `effort`), mở submenu `Legacy`/`More models`, lọc mục điều hướng/effort/disabled, giữ dấu `.` trong slug (tương thích ngược `-` khi chọn model), thêm fallback gói Free/trigger label, và đóng menu bằng `Escape` trên mọi nhánh thoát.

## Thay đổi chính
- **`crates/adapters/adapter-chatgpt/src/selectors.rs`**: bổ sung `CHATGPT_THINK_TOGGLE_SELECTOR` và `CHATGPT_MODEL_BADGE_FALLBACK`.
- **`crates/adapters/adapter-chatgpt/src/model_discovery.rs`** (mới):
  - `normalize_chatgpt_model_slug` giữ dấu `.` (`GPT-5.4` → `gpt-5.4`, `GPT-5.6 Sol` → `gpt-5.6-sol`) + ưu tiên `data-model-id` / `data-value`.
  - `build_chatgpt_discovered_models` luôn đặt `chatgpt/auto` ở `priority: 0`, lọc `Legacy models`, `More models`, `Select model`, `Reset to default`, `Power` và item disabled.
  - `discover_chatgpt_models_on_session`: chờ composer/trigger 15s, kiểm tra `AuthRequired` & Cloudflare, phân biệt `PickerReady` / `PickerDisabled` / `ThinkOnly` / `None`, mở menu bằng `VerifiedCdpClick`, click `viewToggle` chờ radio hiển thị, mở thêm submenu `Legacy`/`More models`, fallback tài khoản Free, không nuốt lỗi ghi đè catalog, và đóng menu bằng `Escape`.
  - `select_chatgpt_model_on_session`: chọn model bất đồng bộ có mở `viewToggle` + submenu `Legacy`/`More models`, tương thích cả slug có `.` lẫn slug cũ `-`.
- **`crates/adapters/adapter-claude/src/model_discovery.rs`** (mới):
  - `normalize_claude_model_slug` giữ dấu `.` (`Claude 3.7 Sonnet` → `claude-3.7-sonnet`, `Sonnet 4.5` → `sonnet-4.5`).
  - `build_claude_discovered_models` lọc nhãn effort (`low|medium|high|extra|max`), `"More models"`, `"Effort"`, item disabled; tránh lặp `"Claude Web - Claude ..."`; luôn đặt `claude/auto` ở `priority: 0` với `["low", "medium", "high", "xhigh"]`.
  - `discover_claude_models_on_session`: chờ trigger 12s, kiểm tra `AuthRequired` & Cloudflare, mở menu bằng `VerifiedCdpClick`, quét đúng `[role="menuitemradio"]` (bỏ menu `aria-label` bắt đầu bằng `effort`), mở submenu `More models`, fallback đọc `aria-label`/`innerText` trigger qua `parse_claude_trigger_model_label`, đóng menu bằng `Escape`.
  - `select_claude_model_on_session`: fast-path 0-click nếu trigger đã khớp, mở menu bất đồng bộ, quét `[role="menuitemradio"]` và submenu `More models`.
- **`crates/adapters/adapter-chatgpt/src/lib.rs`** & **`crates/adapters/adapter-claude/src/lib.rs`**: tái sử dụng module `model_discovery`, re-export hàm công khai và cập nhật unit test `normalize_claude_model_slug("Claude 3.7 Sonnet") == "claude-3.7-sonnet"`.
