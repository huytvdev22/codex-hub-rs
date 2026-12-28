# 110 — Phiên Temporary/Incognito bị reset mở cuộc trò chuyện mới giữa chừng khi gặp lỗi tạm thời

> **Trạng thái:** ✅ Đã Confirm  
> **Phạm vi:** `adapter-claude`, `adapter-chatgpt`, `adapter-gemini`, `hub-turn-engine`, `.agents/skills/diagnostics-analyzer`

## ⚡ TL;DR
- **Triệu chứng:** Ở chế độ Temporary/Incognito (`ephemeral:...`), đang chat hoặc chạy vòng lặp tool thì thỉnh thoảng tự mở phiên tạm mới (mất mạch, tốn thêm ~19.5s và 6,000–7,500 input tokens cho recovery handoff); xảy ra trên cả Claude (5 lần/43 follow-up) lẫn ChatGPT (6 lần/8 follow-up), còn Gemini không bị trong tool loop.
- **Nguyên nhân gốc rễ:** (1) `WebTurnEngine` luôn bật `force_reload_next = true` ngay ở `transient_retry_1`, trong khi `can_reuse_*_ephemeral_dom` của cả 3 adapter trả `false` → `ConversationNotFound` → mở phiên tạm mới; (2) riêng Claude bị kích ngòi nổ do `submit_claude_prompt_verified` ưu tiên DOM `.click()` (0/3 ca cứu) thay vì `Enter` (3/3 ca cứu) và ngủ kẹt đến hết 15s khi nút Send ở trạng thái `disabled`; (3) `write_turn_trace` ghi đè `<trace_id>.json` sau mỗi bước tool loop làm mất lịch sử `attempts` giữa chừng.
- **Cách sửa:** (1) Đảo thứ tự leo thang submit trên Claude (CDP click → `Enter` → DOM `.click()` → `input` event + `Enter`), rút `OBSERVE_WINDOW` từ `2.5s` → `1.4s`, thêm fallback an toàn khi nút Send disabled ≥ 2.5s và log đầy đủ trạng thái DOM; (2) tách chính sách `should_force_reload_on_transient_retry` để `transient_retry_1` trên `ephemeral:...` giữ nguyên DOM (trừ stall sinh dài / đóng tab) và chỉ reset ở `transient_retry_2`; (3) bổ sung `threadId`, `sessionAction`, `sessionResetReason`, mảng `steps[]` chống ghi đè trong `turn-traces/` và flag `--ephemeral` / `--thread` cho `inspect-diagnostics.mjs`.

## Dữ liệu thực tế trước khi sửa
- `performance.jsonl` (`175` bước ephemeral, 2026-12-25 → 2026-12-27):
  - **Claude:** `desk_0b579f99...` (`gap=16,739ms`, lỗi `Không gửi được tin nhắn trên Claude Web` ở `15,210ms`), `desk_03c3f613...` (reset 2 lần ở bước #2 & #3, `gap=16,849ms` & `16,829ms`, `inTok` vọt lên `7,469`), `desk_10f06f16...` (reset ở bước #3, `gap=16,910ms`, `inTok=6,955`).
  - **ChatGPT:** 4 trace (`desk_9bdee227`, `desk_ad248125`, `desk_b36ad816`, `desk_b2d820d2`) gặp JS eval timeout 10s / idle timeout 180s → `force_reload_next = true` → reset phiên tạm.
  - **Gemini:** 0 lần reset mid-turn vì lỗi format chỉ chạy protocol retry trên cùng DOM (không bật `force_reload_next`).

## Thay đổi chính
1. [selectors.rs](../../crates/adapters/adapter-claude/src/selectors.rs) & [lib.rs](../../crates/adapters/adapter-claude/src/lib.rs): mở rộng selector dự phòng nút Send, ưu tiên `focus + Enter` ở Stage 1, thêm Stage 3 (`input` event + `Enter`), gỡ bẫy kẹt khi nút Send disabled ≥ 2.5s (chặn gửi đúp bằng `stop/streaming/user_count/assistant_count`), và bổ sung chi tiết DOM vào message lỗi.
2. [temporary_mode.rs (Claude)](../../crates/adapters/adapter-claude/src/temporary_mode.rs), [temporary_mode.rs (Gemini)](../../crates/adapters/adapter-gemini/src/temporary_mode.rs), [temporary_mode.rs (ChatGPT)](../../crates/adapters/adapter-chatgpt/src/temporary_mode.rs): đồng bộ chuỗi chẩn đoán `diag` (`sid_match`, `nonce_present`, `nonce_match`, counts, `force_reload`) trong `HubError::ConversationNotFound`.
3. [engine.rs](../../crates/hub-turn-engine/src/engine.rs): thêm `should_force_reload_on_transient_retry`, `classify_conversation_not_found_reason`, `resolve_session_action_and_reason` và nối dây telemetry vào `record_success`, `record_failure`, `protocol_error`, `canned_refusal`.
4. [telemetry.rs](../../crates/hub-turn-engine/src/telemetry.rs) & [lib.rs](../../crates/hub-turn-engine/src/lib.rs): thêm `TurnTraceStepRecord`, `threadId`, `sessionAction`, `sessionResetReason`, `steps[]` (tối đa 64 bước, tương thích ngược JSON cũ).
5. [.agents/skills/diagnostics-analyzer/](../../.agents/skills/diagnostics-analyzer/SKILL.md): bổ sung `--ephemeral`, `--thread`, tag `[NEW]`/`[REUSED]`/`[RESET]` và hiển thị bảng `Steps` trong `inspect-turn-trace.mjs`.

## Cách xác minh
- `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- `node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --ephemeral`
- `node .agents/skills/diagnostics-analyzer/scripts/inspect-turn-trace.mjs --latest`
- Test thực tế Claude Incognito nhiều lượt + vòng lặp tool dài trên bản release `hub-desktop`, đối chiếu `sessionAction` và `gap` trong `performance.jsonl`.
