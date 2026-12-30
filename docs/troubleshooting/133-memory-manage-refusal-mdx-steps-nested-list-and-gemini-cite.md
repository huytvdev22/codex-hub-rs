# 133 — Từ chối ảo giác `memory_manage`, thẻ MDX `<Steps>`, lỗi nested list `1..9` & rác `[cite: 1]`

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-protocol` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** (1) AI tự chối *"không có công cụ `memory_manage`"* dù công cụ đang bật (`msg #995`); (2) Gemini Web xuất thẻ JSX/MDX thô `<Steps>`/`<Step title="...">` không render được (`msg #993`); (3) Danh sách lồng nhau `1.` + `-` con bị đánh số liền thành `1..9`; (4) Rác grounding `[cite: 1]` lọt thẳng ra câu trả lời.
- **Nguyên nhân gốc rễ:** (1) `is_bridge_capability_refusal` lọc cứng qua mảng 7 tên `BRIDGE_TOOL_TARGETS` bỏ sót `memory_manage`, `skill_manage`, `cronjob_manage`, `hub_control`, `hub_help`, `view_image`, `ask_agent`; (2) Prompt giao thức chưa cấm thẻ MDX tùy biến và `MarkdownView` chưa chuyển `<Steps>/<Step>` ngoài codeblock; (3) `parseMarkdownBlocks` gom mọi dòng list vào chung 1 `<ol>` phẳng thay vì dựng cây `<ol>`/`<ul>` theo `(indent, ordered)`; (4) `StrictResponseParser` và `MarkdownView` chưa lọc marker `[cite: ...]` ngoài codeblock/inline code.
- **Cách sửa:** Mở rộng `is_bridge_capability_refusal` đối chiếu toàn bộ `declared_tool_names` (`len >= 3`) + bổ sung cụm `"không hỗ trợ gọi"`/`"không thể gọi trực tiếp"` & mẫu `[[CALL]]` trong `assistant_templates.rs`; thêm câu cấm JSX/MDX `<Steps>/<Step>/<Callout>/<Tabs>` trong prompt giao thức; bổ sung `strip_gemini_cite_markers` tại `parser.rs` (4 nhánh `FinalAnswer`); nâng cấp `MarkdownView.tsx` + `chat.css` với `preprocessMarkdownContent` (chuyển `<Steps>/<Step>` + lọc `[cite: ...]`) và `renderListTree` dựng cây lồng nhau thật.

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/canned_refusal.rs`**
   - Mở rộng `active_bridge_tools` động từ toàn bộ `declared_tool_names` (khử trùng lặp, bỏ tiền tố `functions.`, lọc `len >= 3`).
   - Thêm test `detects_refusal_for_all_declared_assistant_tools_without_hard_denylist_fp` dùng case `msg #995` và xác nhận `msg #993` (giải thích vùng cấm cứng `~/.codex/config.toml`) không bị false-positive.
2. **`crates/hub-protocol/src/assistant_templates.rs` & `crates/hub-protocol/src/templates.rs`**
   - Bổ sung `memory_manage`, `skill_manage`, `cronjob_manage`, `hub_control`, `hub_help`, `view_image`, `ask_agent` vào `preferred` và `sample_block` trong `build_assistant_bridge_refusal_retry_prompt_with_context`.
   - Thêm ràng buộc chỉ dùng Markdown GFM chuẩn, không dùng thẻ JSX/MDX tùy biến (`<Steps>`, `<Step>`, `<Callout>`, `<Tabs>`).
3. **`crates/hub-protocol/src/parser.rs`**
   - Thêm `strip_gemini_cite_markers` và `finalize_answer_content` giữ nguyên 100% nội dung bên trong fenced codeblock và inline backtick `` `...` ``.
   - Gọi tại cả 4 nhánh trả `FinalAnswer` trong `StrictResponseParser::parse_with_mode` và thêm unit test tương ứng.
4. **`apps/hub-desktop/src/components/MarkdownView.tsx` & `apps/hub-desktop/src/styles/chat.css`**
   - Thêm `preprocessMarkdownContent` chuyển `<Steps>/<Step title="..." subtitle="...">` sang danh sách Markdown chuẩn và lọc `[cite: ...]` ngoài codeblock/inline code (an toàn thuần React, không dùng `dangerouslySetInnerHTML`).
   - Thêm `renderListTree` dựng đúng cây `<ol>`/`<ul>` lồng nhau theo `(indent, ordered)` kèm style `list-style-type` trong `chat.css`.
