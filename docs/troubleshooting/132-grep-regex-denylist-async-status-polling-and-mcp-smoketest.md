# 132 — Chặn oan regex `grep`/`rg`, spam `async_exec status`, tích xanh giả & cắt cụt thanh tác vụ nền

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-assistant` / `builtin-skills` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** (1) Lệnh kiểm toán `grep` chứa `process\.env` bị `is_command_denied` chặn oan; (2) AI gọi lặp `async_exec(action: "status")` 3 lần làm hiện badge đỏ `Lỗi` giả trên job đang chạy và tự tích `[x]` bước đang chờ build; (3) Thanh `Đang chạy nền` / `InlineAsyncJobsList` cắt cụt kép `purpose` + `cmd` trên cùng 1 hàng, đồng thời AI bỏ qua smoke-test `initialize`/`tools/list` khi kiểm tra MCP mới.
- **Nguyên nhân gốc rễ:** (1) `is_command_denied` gọi `replace('\\', "/")` toàn chuỗi khiến `process\.env` biến thành `process/.env` → `.env` và không tách phần **search pattern** của `grep`/`rg`; (2) `async_exec` thiếu chỉ dẫn dừng lượt sau `start`/`status`, bộ chặn lặp trả `Error` đỏ cho `status` lặp và checklist không kẹp trạng thái khi job nền thuộc bước đó còn `running`; (3) `hub_self`/`SKILL.md` thiếu hướng dẫn smoke-test MCP stdio và UI render đồng thời `purpose` (`max-width: 200px/220px`) lẫn `cmd`.
- **Cách sửa:** Bổ sung bộ quét chuỗi `O(n)` Fail-Closed `strip_safe_search_patterns` (chỉ miễn trừ search pattern của `grep`/`egrep`/`fgrep`/`rg`, giữ chặn tuyệt đối target path, `-f`/`--file`/`--pre`, `$()`/backtick, redirection và đường dẫn `\.env`/Windows) + chuẩn hóa `process\.env`/`meta\.env` trong `local_tools.rs`; thêm cảnh báo chống poll lặp & chống ghi `memory_manage` sớm trong `async_jobs.rs`, chuyển `async_exec status` lặp từ lần 2 sang phản hồi `ok = true` và kẹp bước `Done` về `InProgress` khi job nền còn chạy trong `lib.rs`; đồng bộ `hub_self` + `codex-hub-guide/SKILL.md`; mở rộng hiển thị `purpose` (`.is-expanded`, đưa `cmd` vào `title`) trong `AssistantChatTab.tsx` và `chat.css`.

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/local_tools.rs`**
   - Thêm `strip_safe_search_patterns` và `sanitize_search_segment` quét chuỗi `O(n)` Fail-Closed.
   - Chuẩn hóa riêng `process\.env` / `meta\.env` trước khi chuyển `\` → `/` khi tách token đường dẫn; vẫn giữ chặn 100% `cat \.env`, `cat .\.env`, `type C:\app\.env`, `type subdir\.env`, `grep -f .env`, `rg --pre=sh` và `$(cat .env)`.
   - Thêm test `search_patterns_allow_audit_regex_but_fail_closed_on_targets_and_escapes`.
2. **`crates/hub-assistant/src/async_jobs.rs` & `crates/hub-assistant/src/lib.rs`**
   - Cập nhật thông báo `start` và `status` (khi job còn `running` trong cùng `origin_turn_id`) nhắc dứt khoát không poll lặp `status` mà kết thúc phản hồi tạm thời chờ Fan-in.
   - Bổ sung lời nhắc trong `build_async_callback_prompt` không gọi `memory_manage` lưu quy tắc ưu tiên dài hạn quá sớm khi chưa kiểm chứng đủ yêu cầu.
   - Thêm `is_async_exec_status_call`, `extract_started_async_job_id`, `clamp_steps_with_running_async_jobs` và các unit test tương ứng.
3. **`crates/hub-assistant/src/self_tools.rs` & `assets/builtin-skills/codex-hub-guide/SKILL.md`**
   - Hướng dẫn AI chủ động smoke-test JSON-RPC `initialize` + `tools/list` khi kiểm tra MCP mới trong phiên `Full access` (không mở `upsert_mcp` tự động để giữ an toàn chống Prompt Injection → Persistent RCE).
   - Đồng bộ lưu ý không poll lặp `async_exec(action: "status")` sau khi `start`.
4. **`apps/hub-desktop/src/components/AssistantChatTab.tsx` & `apps/hub-desktop/src/styles/chat.css`**
   - Khi job có `purpose`, ưu tiên hiển thị trọn vẹn `purpose` (`flex: 1; min-width: 0; max-width: none`) kèm mã `jobId`, chuyển toàn bộ `cmd` + metadata vào `title` tooltip.
