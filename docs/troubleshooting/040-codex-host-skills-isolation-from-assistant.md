# `040` — Hợp nhất 2 nguồn Skills cho Codex/ChatGPT (Codex Host + Cấu hình UI) và giữ 1 nguồn UI cho Telegram Assistant

## ⚡ TL;DR
- **Triệu chứng:** Khi gửi tin nhắn từ ChatGPT Desktop / Codex Desktop (ví dụ dự án `1.dailypodcast-studio`), prompt Turn 1 bỏ sót các skill dự án do Codex Host gửi lên trong `<skills_instructions>` vì `normalizer.rs` / `sanitizer.rs` đã xóa thẻ này trước khi tới `load_codex_skills_context`.
- **Nguyên nhân gốc rễ:** Thiếu parser trích xuất `<skills_instructions>` (`### Skill roots`, `### Available skills`), `<workspace_roots>` và `<skill>...</skill>` trong `hub-protocol`, nên `NormalizedCodexRequest` không mang theo host skills và `load_codex_skills_context` chỉ thấy các skill quét cục bộ.
- **Cách sửa:** Bổ sung `available_skills`/`selected_skills` vào `NormalizedCodexRequest` (`hub-core`); port `CodexSkillParser` tường minh `O(n)` vào `sanitizer.rs` + `normalizer.rs` (`hub-protocol`, giữ nguyên dấu `.` của `.system/`); cập nhật `load_codex_skills_context` (`hub-turn-engine`) hợp nhất **2 nguồn** khử trùng tên — **(1)** skills do Codex Host gửi lên (`workspace` trước `user`, bỏ `system` & `disabled_skills`) + **(2)** skills đang bật trên giao diện `Ecosystem → Skills` (`scan_unified_skills`); giữ nguyên Telegram Assistant chỉ dùng nguồn giao diện cấu hình `Ecosystem → Skills`; và bổ sung tab lọc `workspace` ở `EcosystemPage.tsx`.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `hub-core`, `hub-protocol`, `hub-turn-engine`, `apps/hub-desktop`

## Phân tách rõ theo luồng
| Luồng | Nguồn Skills |
| :--- | :--- |
| **ChatGPT Desktop / Codex CLI** | **(1)** `req.available_skills` từ `<skills_instructions>` (ưu tiên `workspace` trước `user`, bỏ `system` & `disabled_skills`) **+** **(2)** skills đang bật trên **Ecosystem → Skills** (`scan_unified_skills`), khử trùng theo tên (ưu tiên Nguồn 1). Khi kích hoạt tường minh: `req.selected_skills` → `$skill` ở Nguồn 1 → `$skill` ở Nguồn 2. |
| **Telegram Assistant** | Chỉ skills đang bật trên **Ecosystem → Skills** (`scan_unified_skills`), tôn trọng checkbox `Assistant → Skills` (`assistant.json.skillsEnabled`). |

## Chi tiết thay đổi
1. **`crates/hub-core/src/canonical.rs`:** thêm `NormalizedHostSkill`, `NormalizedSelectedSkill`, `available_skills`, `selected_skills`.
2. **`crates/hub-protocol/src/sanitizer.rs` & `normalizer.rs`:** thêm `extract_workspace_roots`, `extract_host_skills`, `is_host_skills_only_message`, `is_selected_skill_item`, `parse_selected_skill`; sửa `join_root_and_relative` không cắt mất dấu `.` của `.system/`.
3. **`crates/hub-turn-engine/src/prompt_context.rs` & `engine.rs`:** hợp nhất 2 nguồn cho `load_codex_skills_context` và khử trùng tên (ưu tiên Nguồn 1), tối đa 25 mục.
4. **`apps/hub-desktop/src/pages/EcosystemPage.tsx`:** thêm tab lọc `workspace` cho khớp với badge nguồn trên bảng Skills.
