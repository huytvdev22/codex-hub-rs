# 146 — Chuẩn hóa đính kèm tệp `[[RESULT]]` dùng chung mọi adapter (`tool-results-<id8>.txt`)

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-protocol`, `adapter-chatgpt`, `adapter-gemini`, `adapter-claude`, `adapter-m365`

## ⚡ TL;DR
- **Triệu chứng:** Khi vòng lặp công cụ dài vượt `24.000` ký tự (ví dụ 15 lệnh `exec_command` song song trên ChatGPT), tệp đính kèm bị đặt cứng `prompt-content.txt` (dẫn tới `prompt-content(5).txt`), lời dẫn lại ghi *"yêu cầu dài"* giống prompt người dùng, còn `[MỤC TIÊU ĐANG LÀM]`, `CẤU TRÚC BÁO CÁO BẮT BUỘC`, `Tiến độ checklist` và `(Nhắc định dạng:)` bị nhốt lẫn vào cuối tệp `.txt`.
- **Nguyên nhân gốc rễ:** `build_long_prompt_attachment` bị copy-paste riêng ở `adapter-chatgpt` và `adapter-gemini`, đóng gói nguyên chuỗi `prompt_to_send` thay vì tách thuần các khối `[[RESULT ...]]...[[/RESULT]]`, và chưa áp dụng dùng chung cho `adapter-claude` / `adapter-m365`.
- **Cách sửa:** Tạo module dùng chung `crates/hub-protocol/src/long_prompt.rs` với **1 format tên tệp duy nhất** (`tool-results-<id8>.txt` cho lượt `[[RESULT]]`, `prompt-<id8>.txt` cho yêu cầu dài thường); trong tệp `tool-results-<id8>.txt` chỉ chứa thuần các khối `[[RESULT]]...[[/RESULT]]`, bên ngoài text chat mô tả rõ tệp gồm những tool result nào và giữ nguyên toàn bộ ngữ cảnh/chỉ dẫn (`[MỤC TIÊU ĐANG LÀM]`, checklist, nhắc định dạng), nối chung vào cả 4 adapter (`chatgpt`, `gemini`, `claude`, `m365`).

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/long_prompt.rs`** (export tại `lib.rs`):
   - `build_long_prompt_attachment(prompt)` trả `LongPromptAttachmentPackage { kind, document, short_prompt }`.
   - `count_non_image_documents(docs)` dùng chung thay cho các bản trùng lặp ở từng adapter.
   - Hash `fnv1a_hex8` tất định (8 ký tự hex) đảm bảo không trùng tên file kể cả khi `call_id` lặp lại giữa 2 câu hỏi trong cùng 1 phiên web (`mcp_0_0`).
   - Khi có khối `[[RESULT ...]]...[[/RESULT]]`: chỉ đưa thuần các khối `[[RESULT]]` vào `tool-results-<id8>.txt`, đổi mượt cụm ``ở `[[RESULT]]` bên dưới`` thành ``ở tệp đính kèm `tool-results-<id8>.txt` ``, liệt kê danh sách `id`/`name`/`summary` ngắn ở ngoài khung chat (tối đa 20 dòng, nếu vượt liệt kê 16 dòng đầu + phần còn lại), giữ chốt an toàn `MAX_INLINE_COMPANION_CHARS = 12_000` (vượt mới fallback sang `prompt-<id8>.txt`).
   - Khi là yêu cầu dài thông thường: `prompt-<id8>.txt`, nhắc đúng tên tệp, cắt `Tiêu đề/mở đầu` theo ranh giới từ (`<= 140` ký tự), giữ nhắc 4-backtick `[[RESP]]...[[/RESP]]` nếu có.
   - Bổ sung 5 unit test kiểm chứng đủ các kịch bản (1 vs 15 tool result, trùng `call_id` khác nội dung, yêu cầu dài thường, fallback `> 12k` text ngoài, đếm tệp không phải ảnh).
2. **Nối vào 4 Web Adapter:**
   - `adapter-chatgpt`, `adapter-gemini`: xóa bản trùng lặp trong `lib.rs`, chuyển `turn_steps.rs` và unit test sang `hub_protocol::build_long_prompt_attachment`.
   - `adapter-claude/src/turn_steps.rs`: bổ sung chủ động đóng gói khi `> 24.000` ký tự (`CLAUDE_MAX_DOCUMENT_ATTACHMENTS = 2`), fallback an toàn về chèn trực tiếp nếu upload lỗi.
   - `adapter-m365/src/lib.rs`: bổ sung chủ động đóng gói qua `attach_files_via_plus_menu` khi `> 24.000` ký tự (`M365_MAX_DOCUMENT_ATTACHMENTS = 2`), fallback an toàn về chèn trực tiếp nếu upload lỗi.

## Kiểm chứng
- Cổng kiểm định `cargo fmt`, `cargo clippy -D warnings`, `cargo test` toàn workspace + `apps/hub-desktop/src-tauri`.
- Build release `hub-desktop` và khởi động lại trên cổng `17841`.
