# 092 — `[[PATCH path="..."]]` không chạy tool mà lọt thẳng ra UI (`rp_9ffd0f99`)

⚡ TL;DR
- **Triệu chứng:** Trên Desktop Chat (`gemini/helium`), vòng 4 (`rp_9ffd0f99-fe34-40e0-9673-fe828e772432`) xuất `[[PATCH path="..."]]` kèm unified diff nhưng không chạy tool, đồng thời cả 3 mục checklist bị đánh dấu hoàn tất và in nguyên khối patch thô lên màn hình.
- **Nguyên nhân gốc rễ:** `hub-assistant` chưa đăng ký/cài đặt `apply_patch` trong `local_tools.rs` nhưng `ASSISTANT_CONVERSATION_HINT` ở Turn 2+ vẫn nhắc `[[PATCH]]`; `parser.rs` chỉ khớp cứng `"[[PATCH]]"` và thiếu chốt chặn Fail-Closed bên trong `[[RESP]]...[[/RESP]]`; cổng `INV-08` chỉ đếm mục `Pending` mà bỏ sót `InProgress`.
- **Cách sửa:** Đăng ký và cài `execute_apply_patch` thuần Rust (Add/Update/Move/Delete, Hard Denylist, all-or-nothing) khi bật Full access; nâng cấp `parser.rs` cứu hộ `[[PATCH path="..."]]` + unified diff và Fail-Closed mọi reserved control marker bên trong `[[RESP]]`; tách `ASSISTANT_CONVERSATION_NO_PATCH_HINT` và đếm cả `InProgress + Pending` ở cổng `INV-08`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi:** `hub-protocol`, `hub-turn-engine`, `hub-assistant`

## Chi tiết thay đổi
- **`crates/hub-protocol/src/parser.rs`:** Thêm `parse_patch_open_tag`, `extract_patch_tag_path`, `normalize_patch_payload` để cứu hộ thẻ `[[PATCH path="..."]]` kèm unified diff `@@ ... @@` về định dạng chuẩn `*** Begin Patch`...`*** End Patch`; mở rộng `detect_reserved_control_markers` bắt cả `[[call ` / `[[patch ` và thêm chốt chặn Fail-Closed ngay trước `FinalAnswer` lẫn `commentary` bên trong `[[RESP]]`.
- **`crates/hub-protocol/src/assistant_templates.rs`, `assistant_prompt.rs`, `lib.rs`, `crates/hub-turn-engine/src/engine.rs`:** Thêm `ASSISTANT_CONVERSATION_NO_PATCH_HINT` cho chế độ không có `apply_patch`; làm rõ quy tắc dùng thẻ mở `[[PATCH]]` thuần không gắn thuộc tính; bơm `build_apply_patch_error_recovery_hint` khi `has_apply_patch_err`; chỉ dùng `ASSISTANT_TOOL_TURN_ANCHOR` khi inventory thực sự có `apply_patch`.
- **`crates/hub-assistant/src/local_tools.rs`, `lib.rs`:** Đăng ký `apply_patch` (`type: "custom"`) khi `allow_exec_command = true` và cài `execute_apply_patch` an toàn (canonicalize + `is_path_denied`, đối chiếu hunk 3 mức, all-or-nothing trong RAM trước khi ghi đĩa); cập nhật `extract_tool_target`, `describe_tool_focus`, `tool_scope_note`, `ToolResultKind::Custom`; siết cổng `INV-08` đếm cả `InProgress | Pending`.
