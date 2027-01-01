# 149 — Mất ngữ cảnh/schema `[[CALL]]` sau `CannedRefusal` (`rp_f99d192c`) & mở rộng tự động chuyển profile dự phòng

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate liên quan:** `hub-browser-host`, `hub-turn-engine`, `hub-protocol`, `hub-assistant`

## ⚡ TL;DR
- **Triệu chứng:** Sau khi lượt chạy Gemini dính `CannedRefusal` hết retry, bấm *Tiếp tục làm tiếp* mở đoạn chat web mới (`4aaaa6e0`) nhưng mất sạch lịch sử cũ và schema `[[CALL]]` (`rp_f99d192c`), đồng thời hệ thống không tự chuyển sang profile Gemini dự phòng dù đã bật `autoSwitchProviders` + `loadBalance`.
- **Nguyên nhân gốc rễ:** Nhánh `is_poisoned_refusal` xóa `remote_conversation_id` mà quên reset `AssistantPromptSessionStore` nên `eff_is_new_assistant` tính nhầm thành `false` (rơi vào `Conversation` thay vì `FirstHandshake`); mặt khác vòng lặp `hop` trong `engine.rs` chưa failover cho `CannedRefusal`, `ProtocolError`, `BrowserIdleTimeout`/`BrowserHardTimeout`/`Upstream` và lỗi `acquire_surface`, cũng chưa lọc `preferred_profiles` khi failover.
- **Cách sửa:** Đồng bộ `reset_by_conv_key` trong `clear_remote_conversation_id`/`clear_conversation` và reset tại mọi nhánh refusal; mở rộng failover tự động có `preferred_profiles` + soft-cooldown 90s trong RAM (giữ fail-fast với `SafeguardBlocked`/Cancel/`InvalidRequest`); bổ sung handoff giữa vòng lặp tool (Tầng A `commentary` + danh sách file đã đọc + nhắc đọc lại `file:line`, Tầng B lưu tạm output động `logs/tool-outputs/` TTL 7 ngày ngoài FTS5) và nối `status_tx` phát focus live khi tự chuyển profile.

## Chi tiết thay đổi
1. **`crates/hub-browser-host/src/failover.rs`**: thêm `soft_cooldowns` (RAM 90s, không phạt `limits-state.json`), `narrow_failover_candidates` lọc theo `preferred_profiles` + né soft-cooldown, và các hàm `pick_alternate_profile_for_model`, `handle_quota_failure_with_preferred`, `handle_auth_failure_with_preferred`.
2. **`crates/hub-turn-engine/src/assistant_session.rs`**: gắn `conv_key` vào snapshot và thêm `commit_turn_prompt_with_conv_key` + `reset_by_conv_key`.
3. **`crates/hub-turn-engine/src/engine.rs`**: đồng bộ reset qua `clear_conv_and_assistant_session`; mở rộng failover cho `acquire_surface`, `BrowserIdleTimeout`/`BrowserHardTimeout`/`Upstream` (ưu tiên trước `INV-07`), `CannedRefusal` (reload tối đa 1 lần trên Gemini Assistant nếu còn profile dự phòng) và `ProtocolError` khác.
4. **`crates/hub-protocol/src/assistant_prompt.rs`**: ở `FirstHandshake` giữa vòng lặp tool (`tool_results_text.is_some()` && `user_instruction_text.is_none()`), chèn `tool_result_header` và lưu ý đọc lại file nếu cần `file:line`.
5. **`crates/hub-assistant/src/tool_output_store.rs` [NEW], `harness.rs`, `turn_loop.rs`, `async_jobs.rs`**: lưu tạm output động (`exec_command`, `async_exec`, `ask_agent_bg`, `mcp__*`, `web_*`, ...) vào `~/.codex-hub/logs/tool-outputs/` (quyền `0700`/`0600`, trần `64_000` ký tự/file, tối đa `60` file/turn, TTL 7 ngày), **luôn lưu `savedToolOutputs` cả ở lượt hoàn thành bình thường** để chuyển provider thủ công (vd Gemini → Claude) hay Fork thread vẫn đọc lại được mà không phải chạy lại lệnh, lưu bản đầy đủ cho tác vụ nền `async_jobs` (`output_file_path` + `seed_saved_tool_outputs` trong Fan-in), ghép `commentary` vào `prior_history`, đồng bộ `handoff_context_summary` giữa các bước và nối `status_tx` phát focus live khi `ProfileFailover`.

## Kiểm thử
- Unit tests mới cho `failover.rs`, `assistant_session.rs`, `engine.rs` (5 kịch bản), `assistant_prompt.rs`, `tool_output_store.rs`, `harness_tests.rs`.
- Đã kiểm tra qua cổng kiểm định `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, và `cargo clippy` của `apps/hub-desktop/src-tauri`.
