# `123` — System MCP `hub_self` (`hub_help` & `hub_control`), micro-anchor chống quên cú pháp và đồng bộ giao diện realtime qua SSE

> **⚡ TL;DR**
> - **Triệu chứng:** Trợ lý chưa có công cụ tự hiểu về chính Codex Hub, không thể tự đổi Dark/Light mode, màu nhấn, kiểm tra/bật/tắt MCP (do `~/.codex/config.toml` bị Hard Denylist khóa) hay skills/profiles; vòng lặp tool dài cũng thiếu nhắc mẫu `[[CALL]]`/`[[PATCH]]`.
> - **Nguyên nhân gốc rễ:** `system_tools.rs` mới có `hub_media` & `hub_web`, `codex-hub-guide` chỉ 19 dòng (marker `.builtin-version` chỉ theo version crate), `HubConfig` và `/admin/ui-state` chưa lưu/đồng bộ `themeMode`/appearance qua SSE.
> - **Cách sửa:** Bổ sung System MCP `hub_self` (`hub_help` + `hub_control`), micro-anchor trong `AssistantPromptCompiler` (lỗi tool hoặc depth ≥ 8 mỗi 6 bước), sync built-in skills theo hash `<version>:<fnv1a64>`, mở rộng `HubConfig` + `UiStateDto` + SSE `ui_state_updated` đồng bộ realtime 2 chiều lên `hub-desktop`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `crates/hub-core/src/config.rs`
  - `crates/hub-protocol/src/assistant_templates.rs`
  - `crates/hub-protocol/src/assistant_prompt.rs`
  - `crates/hub-assistant/Cargo.toml`
  - `crates/hub-assistant/src/skills.rs`
  - `crates/hub-assistant/src/system_tools.rs`
  - `crates/hub-assistant/src/self_tools.rs` (mới)
  - `crates/hub-assistant/src/lib.rs`
  - `assets/builtin-skills/codex-hub-guide/SKILL.md`
  - `crates/hub-api/src/ecosystem_routes.rs`
  - `crates/hub-api/src/polish_routes.rs`
  - `crates/hub-api/src/assistant_chat_routes.rs`
  - `crates/hub-api/src/lib.rs`
  - `apps/hub-desktop/src/lib/api.ts`
  - `apps/hub-desktop/src/lib/theme.ts`
  - `apps/hub-desktop/src/App.tsx`
- **Lưu ý kỹ thuật:** `set_mcp_policy` dùng đúng enum `McpToolPolicy` hiện có trong `hub-codex-integration` (`allow` | `ask` | `deny`).
