# 130 — Lượt tổng kết Fan-in tự báo thiếu công cụ cục bộ thay vì tiếp tục Text-Relay (Trello `#47`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-protocol` / `hub-assistant`

⚡ **TL;DR**
- **Triệu chứng:** Trên luồng fork `assistant:desk_77da2fc35ad2` (`gemini/auto`), sau khi tác vụ nền `job_6e751582` hoàn tất, lượt tổng kết Fan-in tự ghi lưu ý *"phiên web hiện tại không có sẵn công cụ thực thi cục bộ (`exec_command` / `apply_patch`)"* và dừng sớm khi chưa tạo xong 4 file HTML cuối.
- **Nguyên nhân gốc rễ:** (1) `is_bridge_capability_refusal` chỉ quét 700 ký tự đầu nên bỏ lọt mục Lưu ý ở cuối phản hồi dài và không bắt cụm *"không có sẵn công cụ thực thi cục bộ"* hay dạng đảo trật tự *"không khả dụng"*; (2) `build_async_callback_prompt` không nhắc lại cầu nối Text-Relay vẫn đang mở và gộp chung nhánh tiếp nối với tổng kết; (3) `bridge_reminder` ở `FirstHandshake` khi fork/handoff chỉ nhắc `read_file`/`session_search` thay vì `exec_command`/`apply_patch`; (4) prompt nắn `build_assistant_bridge_refusal_retry_prompt_with_context` chưa có nhánh ví dụ `[[PATCH]]` cho `apply_patch`.
- **Cách sửa:** Quét toàn bộ prose (bỏ codeblock ``` nội bộ, hỗ trợ cửa sổ đầu/cuối nếu >12.000 ký tự) + mở rộng mẫu tiền tố/hậu tố phủ định UTF-8 safe trong `canned_refusal.rs`; truyền `allow_exec` vào `build_async_callback_prompt` để nhắc rõ cầu nối Text-Relay và tách 2 nhánh (còn việc → gọi ngay `[[CALL]]`/`[[PATCH]]`, xong hết → tổng kết); đồng bộ `bridge_reminder` theo năng lực thật khi fork/handoff; bổ sung nhánh `[[PATCH]]` và lời nắn tiếp nối trong `assistant_templates.rs`.

---

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/canned_refusal.rs`**
   - Thêm `normalize_prose_for_refusal_scan` (bỏ dòng `[[RESP]]`/`[[/RESP]]` và fence 4+ backtick, bỏ nội dung trong codeblock 3-backtick để chống false-positive khi trích dẫn code/log; quét trọn nếu `<= 12_000` ký tự, ngược lại ghép `2_500` đầu + `5_000` cuối).
   - Bổ sung `async_exec`, `skills.describe` vào `BRIDGE_TOOL_TARGETS`; mở rộng `TOOL_DENIAL_PREFIXES` (cửa sổ 140 ký tự), `FS_WINDOW_TARGETS`, `SUBJECT_CUES`, `DISK_DENIALS` và thêm nhóm A2 `TOOL_DENIAL_SUFFIXES` (cửa sổ ngược 120 ký tự an toàn UTF-8) để bắt cả câu đảo trật tự (`exec_command và apply_patch hiện không khả dụng`).
2. **`crates/hub-assistant/src/async_jobs.rs`**
   - Truyền `ctx.allow_exec` vào `build_async_callback_prompt`, thêm `relay_note` khẳng định cầu nối Text-Relay vẫn đang hoạt động trực tiếp trên máy người dùng (kèm cảnh báo không tự kết luận thiếu công cụ cục bộ).
   - Tách hướng dẫn khi `still_running_jobs.is_empty()` và `has_goal == true` thành 2 nhánh rõ ràng: còn bước dang dở → xuất ngay `[[CALL]]` / `[[PATCH]]`, chỉ tổng kết khi toàn bộ mục tiêu và kiểm chứng đã xong.
3. **`crates/hub-protocol/src/assistant_prompt.rs`**
   - Cập nhật `bridge_reminder` trong nhánh `FirstHandshake` có `has_handoff_history` để nhắc đúng bộ công cụ thật (`exec_command`, `apply_patch` qua `[[PATCH]]`, `read_file`, `session_search`) thay vì chỉ nhắc `read_file`/`session_search`.
4. **`crates/hub-protocol/src/assistant_templates.rs`**
   - Bổ sung ví dụ khối `[[PATCH]]` khi từ chối nhầm `apply_patch` và nhấn mạnh không tự dừng báo thiếu công cụ cục bộ khi cả `exec_command` và `apply_patch` đều đang bật.

## Kiểm chứng
- Unit test mới cho cả 4 tệp:
  - `detects_card47_refusal_at_tail_of_long_summary_and_inverted_order` & `ignores_real_tool_calls_and_codeblock_mentions` (`hub-protocol`).
  - `handoff_with_full_coding_tools_reminds_exec_and_apply_patch_relay` (`hub-protocol`).
  - `bridge_refusal_retry_handles_exec_command_and_apply_patch` (`hub-protocol`).
  - `build_async_callback_prompt_preserves_text_relay_context_for_both_exec_modes` (`hub-assistant`).
- Chạy đầy đủ cổng kiểm định workspace + `src-tauri` + build release `hub-desktop`.
