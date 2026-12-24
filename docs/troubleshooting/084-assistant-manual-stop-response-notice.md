# 084 — Hiển thị & lưu thông báo khi người dùng bấm dừng câu trả lời chủ động

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Thẻ Trello:** `#29` (`opensource / codex-hub`)

## ⚡ TL;DR
- **Triệu chứng:** Khi người dùng chủ động bấm nút Dừng (`⏹`) giữa chừng trước khi AI chạy tool nào, giao diện xóa trắng phản hồi đang sinh hoặc gắn khung lỗi đỏ `"Đã hủy gửi."` lên tin nhắn user.
- **Nguyên nhân gốc rễ:** `hub-assistant` chỉ ghi bản ghi dừng vào SQLite khi `has_partial` (`tool_events` / `active_steps` / `attachments` không rỗng); `AssistantChatTab.tsx` không chèn thông báo dừng khi `!hasPartial` và `catch (AbortError)` luôn gọi `markOptimisticError`.
- **Cách sửa:** `hub-assistant` tính `is_cancel` trước để luôn lưu `"Bạn đã dừng câu trả lời."` vào SQLite; `AssistantChatTab.tsx` chèn ngay tin nhắn `"Bạn đã dừng câu trả lời."`, bỏ báo lỗi đỏ khi `manualStopThreadsRef` đang bật, và đồng bộ lại từ SQLite sau 500ms.

## Chi tiết thay đổi
- `crates/hub-assistant/src/lib.rs`: khi `is_cancel && !has_partial`, lưu bản ghi `role = "assistant"`, `content = "Bạn đã dừng câu trả lời."` vào SQLite kèm `worked_ms` và `model`; thêm unit test `persists_manual_stop_notice_even_without_tool_calls`.
- `apps/hub-desktop/src/components/AssistantChatTab.tsx`: trong `handleStop`, chèn ngay thông báo dừng chủ động (EN/VI), clear `sendStatus: "sending"` trên tin nhắn user và sync lại `listAssistantMessages` sau 500ms (kể cả khi dừng `remoteTurn`); trong `onError` / `catch (AbortError)`, không đánh dấu lỗi đỏ nếu `manualStopThreadsRef` chứa thread hiện tại.
