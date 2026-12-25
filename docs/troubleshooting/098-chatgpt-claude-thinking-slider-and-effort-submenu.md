# 098 — Sửa nhận diện & chọn mức Thinking cho ChatGPT (thanh trượt ngang / nút `Think` Free) và Claude (submenu `Effort`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `adapter-chatgpt`, `adapter-claude`, `apps/hub-desktop/src-tauri`, `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Picker trên `Codex Hub` không hiện mức Thinking cho `ChatGPT Web - Auto`, hardcode 3 mức `Low/Medium/High` thay vì 4 nấc thực tế trên ChatGPT Plus/Pro, và không đổi được mức suy luận thật trên cả ChatGPT (`Think` Free / thanh trượt ngang Plus) lẫn Claude (submenu `Effort`).
- **Nguyên nhân gốc rễ:** (1) `adapter-chatgpt` không truyền `input.reasoning_effort` vào hàm chọn capability, chưa quét nút `Think` (`aria-pressed`) của tài khoản Free hay thanh trượt `[role="slider"]` 4 nấc (`min=0..max=3`) của tài khoản Plus/Pro; (2) `adapter-claude` bấm nhầm selector `CLAUDE_EFFORT_PICKER_TRIGGER` cũ tách rời thay vì mở `model-selector-dropdown` → submenu `Effort` (`[role="menuitem"][aria-haspopup="menu"]`) và chưa khớp nhãn `"Extra"` cho `xhigh`; (3) `TauriWebviewPage::press_key` trả `keyCode = 0` cho `ArrowLeft`/`ArrowRight`/`Home`/`End`.
- **Cách sửa:** Bổ sung `probe_chatgpt_slider_state`, `ensure_chatgpt_free_think_toggle` (`["low","high"]`) và `ensure_chatgpt_slider_effort` (click tọa độ theo nấc + fallback `ArrowLeft`/`ArrowRight`) trong `adapter-chatgpt`; chuyển `adapter-claude` sang quét/chọn mức thật qua submenu `Effort` (hỗ trợ cả `"Extra"` và `"Max"` cho `xhigh`); bổ sung `keyCodeMap` đầy đủ trong `webview_host.rs`; tùy chỉnh mô tả Thinking của ChatGPT trong `ModelThinkingPicker.tsx`.

## Chi tiết thay đổi
1. **`apps/hub-desktop/src-tauri/src/webview_host.rs`:** Bổ sung `keyCodeMap` cho `Enter` (13), `Escape` (27), `ArrowLeft` (37), `ArrowUp` (38), `ArrowRight` (39), `ArrowDown` (40), `Home` (36), `End` (35).
2. **`crates/adapters/adapter-chatgpt/src/{selectors.rs,model_discovery.rs,lib.rs}`:**
   - Thêm selector `CHATGPT_REASONING_SLIDER_THUMB` và `CHATGPT_POWER_MENU_ITEM`.
   - Thêm `chatgpt_free_think_levels`, `chatgpt_levels_for_slider_steps`, `map_chatgpt_effort_to_slider_step`, `map_chatgpt_effort_to_free_think_pressed`, `build_chatgpt_discovered_models_with_levels`.
   - Truyền `input.reasoning_effort` từ `run_text_turn_with_sink` qua `select_capability_if_needed` → `select_chatgpt_capability_on_session`.
   - Xóa hàm chết `default_auto_model()`.
3. **`crates/adapters/adapter-claude/src/{model_discovery.rs,lib.rs}`:**
   - Quét submenu `Effort` thật trong `model-selector-dropdown` (xử lý cả nhãn dính `"EffortMedium"`).
   - Cho phép `ClaudeEffortLevel::Max` (`xhigh`) khớp cả `"max"` và `"extra"` theo ranh giới từ.
   - Chuyển `select_claude_effort_level` sang ủy quyền `model_discovery::select_claude_effort_on_session`.
4. **`apps/hub-desktop/src/components/ModelThinkingPicker.tsx`:**
   - Tùy chỉnh mô tả tiếng Việt/Anh cho ChatGPT Free (bật/tắt `Think`) và ChatGPT Plus/Pro (thanh trượt 3–4 nấc từ `Instant` tới `XHigh`).
