# `023` — Sửa lỗi rơi `<tool_result>` của `tool_search` khi gọi song song với `exec_command`

## ⚡ TL;DR
- **Triệu chứng:** Khi model gửi song song `tool_search` và `exec_command`, lượt sau dòng tóm tắt vẫn ghi `tool_search → tool_search → exec(...)` nhưng chỉ còn 1 `<tool_result>` của `exec_command`, cả 2 kết quả `tool_search` bị mất nên model không thấy tool/schema vừa mở khóa.
- **Nguyên nhân gốc rễ:** Trong `crates/hub-protocol/src/normalizer.rs`, `collect_trailing_tool_results` chỉ khớp `function_call_output | custom_tool_call_output`, nên khi quét ngược gặp `type: "tool_search_output"` nó rơi vào `_ => break;` và dừng ngay lập tức. Ngoài ra `record_call_metadata`, `prior_history` và `parse_tools` chưa xử lý `tool_search_call` / `tool_search_output` / `type: "namespace"`.
- **Cách sửa:** Bổ sung xử lý `tool_search_call` và `tool_search_output` trong `record_call_metadata`, `collect_trailing_tool_results`, và vòng dựng `prior_history`; thêm `format_tool_search_output` xuất đầy đủ tên tool + mô tả + JSON `parameters`; hợp nhất tool mới (bao gồm `type: "namespace"`) từ `tool_search_output.tools` vào `normalized.tools`.

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Phạm vi ảnh hưởng:** `hub-protocol`
