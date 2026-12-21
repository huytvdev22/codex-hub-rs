# `014` — Nâng cấp Parity cho MCP Servers & Skills trên Launcher Desktop

## ⚡ TL;DR
- **Triệu chứng:** Trang MCP Servers trên Launcher mới thiếu nút Edit, thiếu `cwd`/`env`/`headers`/args theo dòng, không tự phát hiện để 1-click import từ ứng dụng ngoài, bấm Test không xem được danh sách tools, không lưu cache inspect và không mask secret; trang Skills không quét sâu thư mục con, thiếu thư mục gợi ý, bộ lọc, nút mở thư mục và preview prompt.
- **Nguyên nhân gốc rễ:** Bản `v1.2` chỉ dựng CRUD tối giản cho MCP/Skills và chưa mở rộng backend `mcp_toml.rs`, `skills.rs`, `ecosystem_routes.rs` tương đương bản gốc `codex-chatgpt-web`.
- **Cách sửa:** Nâng cấp `mcp_toml.rs` (`cwd`, mask secret `"••••••"` + giữ secret khi sửa, `last_inspects` + `tool_details`, auto-detect/import read-only từ Antigravity/Claude Desktop/Claude Code/Cursor), `skills.rs` (quét đệ quy 3 tầng, `suggested_dirs`, `build_prompt_preview`, whitelist `resolve_allowed_open_dir`), bổ sung 4 Admin API chuẩn OpenAPI `3.0.3`, và nâng cấp toàn diện `EcosystemPage.tsx`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-codex-integration`, `hub-assistant`, `hub-api`, `apps/hub-desktop`

## API mới thêm (đều nằm dưới `BearerAuth` + OpenAPI `3.0.3`)
- `GET /admin/mcp/external-sources`
- `POST /admin/mcp/import-source`
- `POST /admin/mcp/open-config`
- `POST /admin/skills/open-dir`
