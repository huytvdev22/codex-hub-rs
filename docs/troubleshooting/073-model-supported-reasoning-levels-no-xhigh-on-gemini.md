# 073 — Model Gemini Web hiển thị thừa mức `XHigh` trong menu chọn Thinking

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-turn-engine` (`catalog.rs`), `hub-api` (`schema.rs`), `apps/hub-desktop` (`lib/api.ts`, `ModelThinkingPicker.tsx`, `ModelsPage.tsx`)

## ⚡ TL;DR
- **Triệu chứng:** `Gemini Web - Helium` thực tế trên web chỉ có 3 mức `Low`, `Medium`, `High`, nhưng menu chọn Thinking trong app lại hiển thị cả `XHigh`.
- **Nguyên nhân gốc rễ:** Backend mới chỉ trả về boolean `supports_reasoning` (chưa trả `supported_reasoning_levels`), còn `ModelThinkingPicker.tsx` lại hardcode cả 5 mức (`Mặc định / Low / Medium / High / XHigh`) cho mọi model có `supports_reasoning === true`.
- **Cách sửa:** Bổ sung `supported_reasoning_levels` làm nguồn chân lý từ `ModelCatalogEntry` / `ModelObject` (chỉ Claude có `xhigh`, Gemini và các provider khác là `low`/`medium`/`high`, fallback tương thích ngược cho `models-catalog.json` cũ); lọc submenu Thinking và `<select>` ở `ModelsPage` theo đúng `supported_reasoning_levels`, đồng thời tự hạ `xhigh` → `high` khi đổi sang model không hỗ trợ `xhigh`.

## Chi tiết thay đổi
1. `crates/hub-turn-engine/src/catalog.rs`:
   - Thêm `supported_reasoning_levels: Vec<String>`, `default_reasoning_levels_for(provider, supports_reasoning)` và `effective_reasoning_levels(&self)`.
   - Cập nhật `build_codex_model_entry` dùng `effective_reasoning_levels()` khi xuất `catalog.json`.
   - Thêm unit test `exposes_accurate_reasoning_levels_per_provider`.
2. `crates/hub-api/src/schema.rs`:
   - Bổ sung `supported_reasoning_levels` vào `ModelObject` (tự động cập nhật OpenAPI 3.0.3).
3. `apps/hub-desktop/src/lib/api.ts`, `ModelThinkingPicker.tsx`, `ModelsPage.tsx`:
   - Thêm `supported_reasoning_levels?: string[]` vào `ModelItem`.
   - Thêm `thinkingOptionsForModel(m)` lọc cả `.picker-thinking-submenu`, `.picker-thinking-inline` và tự hạ `xhigh` → `high` khi chuyển sang model không có `xhigh`.
   - Đồng bộ danh sách `<option>` ở trang `ModelsPage`.
