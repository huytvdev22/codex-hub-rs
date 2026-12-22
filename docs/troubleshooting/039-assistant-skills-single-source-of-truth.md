# `039` — Đồng bộ một nguồn chân lý duy nhất cho Skills Assistant (`Ecosystem` ↔ `/skills` ↔ Turn 1 ↔ `skills.describe`)

## ⚡ TL;DR
- **Triệu chứng:** Trên Telegram lệnh `/skills` thấy danh sách skill và `assistant.json` đã bật `skillsEnabled: true`, nhưng prompt Turn 1 gửi lên AI (`rp_155097c0`) hoàn toàn không có mục Skills.
- **Nguyên nhân gốc rễ:** Tồn tại 2 hàm quét skill tách rời — `SkillsManager::scan_skills()` (`hub-assistant`) quét `~/.codex-hub/skills`, `~/.codex/skills` (kèm `.system/`) và `extra_dirs`, còn `scan_assistant_skills_only()` (`hub-turn-engine`) chỉ quét `~/.codex-hub/skills` (đang không tồn tại trên máy), bỏ qua `~/CodexAssistant/skills/` và `~/.codex/skills/`; đồng thời `prepare_payload()` còn bơm lặp `[KỸ NĂNG KHẢ DỤNG]` và `local_tools.rs` chặn cả `~/.codex/skills/`.
- **Cách sửa:** Hợp nhất vào `scan_unified_skills()` trong `hub-turn-engine::prompt_context` (ưu tiên `workspace` > `hub` > `custom` > `codex`, luôn loại bỏ `.system/`, tôn trọng `disabled_skills` và `assistant.json.skillsEnabled`); cho `SkillsManager`, `AssistantPromptCompiler`, `skills.describe` và `/skills` dùng chung 1 nguồn; bỏ bơm lặp `[KỸ NĂNG KHẢ DỤNG]` ở `hub-assistant`; phân nhóm `codex` vào `- Cá nhân:`; và mở ngoại lệ an toàn cho `~/.codex/skills/` trong `local_tools.rs` (giữ chặn `auth.json`, `config.toml` và `..`).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-turn-engine`, `hub-protocol`, `hub-assistant`, `hub-telegram`

## Chi tiết thay đổi
1. **Một nguồn quét thống nhất (`crates/hub-turn-engine/src/prompt_context.rs`):**
   - `scan_unified_skills` / `scan_unified_skills_with_home`: quét đệ quy 3 tầng theo thứ tự `workspace` (`~/CodexAssistant/skills`) > `hub` (`<hub_home>/skills`) > `custom` (`extra_dirs`, hỗ trợ `~/`) > `codex` (`~/.codex/skills`), luôn lọc bỏ `.system/` khi `include_system = false`.
   - `is_assistant_skills_enabled`: đọc `skillsEnabled` trong `<hub_home>/assistant.json` (mặc định `true`).
   - `load_assistant_skills_context` & `describe_assistant_skills_payload` đều dùng `scan_unified_skills(hub_home, false)` và trả rỗng khi `skillsEnabled == false`.
2. **Phân nhóm & Engine (`hub-protocol/src/assistant_prompt.rs`, `hub-turn-engine/src/engine.rs`):**
   - `render_assistant_available_skills` đưa `codex`/`hub`/`custom` vào `- Cá nhân:` và `workspace` vào `- Dự án:`.
   - `engine.rs` tắt `allow_skills_describe` khi `skillsEnabled == false`.
3. **Đồng bộ UI/Bot & dọn trùng lặp (`hub-assistant`, `hub-telegram`):**
   - `SkillsManager::scan_skills()` và `enabled_assistant_catalog_entries()` ủy quyền sang `scan_unified_skills`, thêm `~/CodexAssistant/skills` vào whitelist mở thư mục.
   - Bỏ đoạn bơm thô `[KỸ NĂNG KHẢ DỤNG]` trong `AssistantService::prepare_payload()`.
   - `local_tools.rs`: cho phép đọc/chạy script trong `~/.codex/skills/` nhưng vẫn chặn `~/.codex` gốc, `auth.json`, `config.toml`, path traversal `..` và các token nhạy cảm khác.
   - `hub-telegram`: `/skills` và `$skill` tuân thủ `assistant.json.skillsEnabled`.
