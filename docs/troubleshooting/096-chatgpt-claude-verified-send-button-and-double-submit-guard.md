# 096 — Lỗ hổng nút Send ChatGPT (fire-and-forget) và Claude (xác nhận giả, gửi đúp, popup chặn)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate / Adapter:** `adapter-chatgpt`, `adapter-claude`  
> **Đối chiếu:** `codex-chatgpt-web/src/adapters/{chatgpt/chatgpt-browser-worker.ts,claude/claude-browser-worker.ts}`

## ⚡ TL;DR
- **Triệu chứng:** ChatGPT dễ bỏ lỡ nút Send (hoặc bấm `Enter` vô ích khi đang bận) rồi treo 180s; Claude có nguy cơ báo gửi thành công giả khi prompt dài tạo Pasted Chip (`composer_text_len == 0`) hoặc tab đang stream dở, đồng thời retry quá gấp (`450ms`) dễ gửi đúp tin nhắn.
- **Nguyên nhân gốc rễ:** `adapter-chatgpt` chỉ gọi `click_selector` 1 lần không kiểm chứng post-condition và không chờ nút Send bật; `adapter-claude` gọi `is_claude_submit_confirmed` trước khi click, không kiểm tra `pastedChip`, retry `Enter` mỗi `450ms`, thiếu tự đóng modal chặn nút Send và chỉ đọc `CLAUDE_USAGE_LIMIT_BANNER`.
- **Cách sửa:** Bổ sung `submit_chatgpt_prompt_verified` ngang chuẩn (`CDP click` → quan sát `2.5s` → `DOM .click()` → quan sát `2.5s` → `focus + Enter` đúng 1 lần, bắt sớm `CHATGPT_ERROR_BANNER`, chặn pre-submit busy); vá `submit_claude_prompt_verified` bắt buộc `click_attempted == true`, bổ sung `CLAUDE_PASTED_CHIP` (loại trừ tin nhắn cũ), giãn nhịp quan sát `2.5s`, tự đóng popup `Not now`/`Close`/`Dismiss` và quét thêm `CLAUDE_NOTICES`.

## Thay đổi chính
- **`crates/adapters/adapter-chatgpt/src/selectors.rs`**: bổ sung `CHATGPT_USER_MESSAGE`.
- **`crates/adapters/adapter-chatgpt/src/lib.rs`**:
  - Thêm `is_chatgpt_submit_confirmed` (bắt buộc `click_attempted == true`, xác nhận qua `composer trống` / `stop_visible` / `user_count tăng` / `assistant_count tăng`).
  - Thêm `read_chatgpt_submit_state` và `submit_chatgpt_prompt_verified` thay thế khối fire-and-forget trong `run_text_turn_with_sink` (đọc thêm `baseline_user_count` trước khi chèn prompt).
  - Thêm unit test `confirms_chatgpt_submit_only_after_click_attempt`.
- **`crates/adapters/adapter-claude/src/selectors.rs`**: bổ sung `CLAUDE_PASTED_CHIP`, `CLAUDE_BLOCKING_DIALOG`, `CLAUDE_BLOCKING_DIALOG_DISMISS`.
- **`crates/adapters/adapter-claude/src/lib.rs`**:
  - Cập nhật `is_claude_submit_confirmed` thêm `click_attempted` và `has_pasted_chip`.
  - Cập nhật `read_claude_submit_state`: lọc visibility chặt hơn, đếm `hasPastedChip` loại trừ `[data-testid="user-message"], [data-testid="assistant-message"]`, và quét cả `CLAUDE_USAGE_LIMIT_BANNER` lẫn `CLAUDE_NOTICES`.
  - Thêm `dismiss_claude_blocking_dialogs` (đóng modal `Upgrade to keep chatting` / `Not now` / `Close` / `Dismiss`).
  - Nâng cấp `submit_claude_prompt_verified`: chặn pre-submit busy, giãn nhịp quan sát `2.5s` chống gửi đúp, mỗi bước (`CDP click` → `DOM .click()` → `focus + Enter`) chỉ dispatch đúng 1 lần.
  - Cập nhật unit test `confirms_claude_submit_via_composer_clear_stream_or_message_count`.

## Bổ sung sau kiểm thử sống trên `WKWebView`
- **`CHATGPT_STOP_BUTTON`:** siết `button[aria-label="Stop"]` thành `form button[aria-label="Stop"]` và chỉ chặn pre-submit busy khi `state.stop_visible && !state.send_visible_enabled` (kèm log `stop_debug`), tránh bắt nhầm nút Stop ngoài composer khi retry lượt 2 trên `/c/...`.
- **`adapter-chatgpt/src/model_discovery.rs`:** nâng cấp `click_view_toggle_and_wait_radios` dùng `VerifiedCdpClick` + fallback chuỗi đầy đủ `pointerdown/mousedown/pointerup/mouseup/click`, thêm fallback đọc radio chưa qua `isVis` khi animation 2-track picker chưa xong, và thêm `normalize_chatgpt_short_version_label` chuẩn hóa `"6"` → `"GPT-6"`.
