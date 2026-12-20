# 002 — Model Discovery trên Gemini Pro chỉ trả về `gemini/auto`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate / Adapter:** `adapter-gemini` / `hub-turn-engine`

## ⚡ TL;DR
- **Triệu chứng:** `codex-hub gemini-check --profile main --refresh-models` trên tài khoản Gemini Pro chỉ trả về 1 mục `gemini/auto`, bỏ sót các model thật (`Helium`, `Neon`).
- **Nguyên nhân gốc rễ:** `wait_for_ready_control` thoát ngay khi thấy ô composer (`GEMINI_COMPOSER`), trong khi nút Mode Picker (`button[data-test-id="bard-mode-menu-button"]`) của Gemini Pro SPA hydrate chậm hơn 1–3s -> kiểm tra `document.querySelector` tức thì trả `false` và fallback về `auto`. Ngoài ra khi menu chỉ có `Helium`/`Neon` (không có mục `Auto`), cần giữ lại `gemini/auto` làm mặc định `priority: 0`.
- **Cách sửa:** Bổ sung `wait_for_selector(session, GEMINI_MODE_PICKER_TRIGGER, 5s)` kiểm tra cả kích thước hiển thị (`getBoundingClientRect`), đồng thời luôn giữ `gemini/auto` ở `priority: 0` trong `build_gemini_discovered_models` và `ModelCatalogStore::replace_provider_models`.
