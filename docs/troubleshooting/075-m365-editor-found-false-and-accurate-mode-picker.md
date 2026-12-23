# 075 — M365 Copilot lỗi nhập prompt `found=false` & hiển thị thừa model / mức Thinking

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `adapter-m365` (`lib.rs`), `hub-turn-engine` (`catalog.rs`), `apps/hub-desktop` (`ModelThinkingPicker.tsx`, `ModelsPage.tsx`)

## ⚡ TL;DR
- **Triệu chứng:** Gửi tin nhắn qua M365 Copilot báo lỗi `Nội dung sau khi nhập vào #m365-chat-editor-target-element ... không khớp (found=false, editorKind=none)`; danh sách model hiển thị tách 2 dòng (`Auto` + `Think Deeper`) và 3 mức Thinking (`Low/Medium/High`) không khớp giao diện thật (`Tự động`, `Phản hồi nhanh`, `Tư duy sâu`).
- **Nguyên nhân gốc rễ:** `M365_EDITOR` thiếu selector `[role="textbox"][contenteditable="true"]` (M365 Fluent UI dùng `span`), chỉ điều hướng khi sai origin chứ không kiểm tra `/chat`, `attach_files_via_plus_menu` click `button` ngoài menu dễ làm detach editor, và `discover_models` tách cứng `think-deeper` mà chưa hề gọi chuyển chế độ thật trên `#gptModeSwitcher`.
- **Cách sửa:** Chuẩn hóa `discover_models` còn 1 model `m365-copilot/auto` kèm `supported_reasoning_levels = ["low", "high"]` (Mặc định = Tự động, Low = Phản hồi nhanh, High = Tư duy sâu) và hiển thị mô tả rõ trên `ModelThinkingPicker`; mở rộng `M365_EDITOR`/`M365_SEND_BUTTON` (EN/VI), sửa `wait_for_selector` & `attach_files_via_plus_menu` an toàn, thêm `select_m365_mode` (1 cấp & submenu 2 cấp EN/VI) và retry 1 lần khi editor bị detach lúc `insert_text`.

## Chi tiết thay đổi
1. `crates/hub-turn-engine/src/catalog.rs`:
   - `default_reasoning_levels_for(ProviderId::M365Copilot, true)` trả `["low", "high"]`.
   - Cập nhật unit test `exposes_accurate_reasoning_levels_per_provider`.
2. `apps/hub-desktop/src/components/ModelThinkingPicker.tsx` & `ModelsPage.tsx`:
   - Fallback cho `m365` là `["low", "high"]`, gắn mô tả tooltip rõ `Tự động` / `Phản hồi nhanh` / `Tư duy sâu`.
3. `crates/adapters/adapter-m365/src/lib.rs`:
   - `discover_models` chỉ trả về 1 model chuẩn `m365-copilot/auto` (`supports_reasoning: true`).
   - Mở rộng `M365_EDITOR`, `M365_SEND_BUTTON` (EN/VI), `M365_MODE_SWITCHER`.
   - Kiểm tra `/chat` + `is_m365_login_url` sau khi điều hướng, kiểm tra visibility chặt hơn trong `wait_for_selector`.
   - Giới hạn `attach_files_via_plus_menu` bên trong popover đang visible kèm chờ `220ms`.
   - Thêm `M365CapabilityMode`, `resolve_m365_mode`, `select_m365_mode` và retry 1 lần khi `insert_text` báo `found=false`.
   - Bổ sung unit test `resolves_m365_mode_and_discovers_single_auto_model`.
