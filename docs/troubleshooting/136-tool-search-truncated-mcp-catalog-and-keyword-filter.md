# 136 — `tool_search` không expose đầy đủ MCP tools của Trello (thiếu `update_card_details`, Trello `#53`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-assistant`

## ⚡ TL;DR
- **Triệu chứng:** MCP server `trello` có 57 tools nhưng gọi `tool_search("mcp__trello")` chỉ mở 12 tool và không có `mcp__trello__update_card_details` (cũng không gợi ý các tool còn lại chưa mở khóa).
- **Nguyên nhân gốc rễ:** `TOOL_SEARCH_MAX_UNLOCK` bị chặn ở `12`, thông điệp trả về không liệt kê danh sách các tool còn lại chưa được nạp, và khi truy vấn `<server> <keyword>` (vd `trello update`), điểm trùng tên server kéo cả những tool không khớp từ khóa vào chiếm slot.
- **Cách sửa:** Nâng `MAX_TOOLS_PER_DEFERRED_SERVER` (`80 → 120`) và `TOOL_SEARCH_MAX_UNLOCK` (`12 → 24`); tách `non_server_tokens` để truy vấn `<server> <keyword>` chỉ ưu tiên đúng tool khớp từ khóa; bổ sung `Remaining matching tools NOT yet loaded (N)` (tối đa 60 tên ngắn gọn) để model biết chính xác tên tool còn thiếu và gọi lọc lại; cập nhật mô tả `tool_search` trong `local_tools.rs` kèm unit test mô phỏng 57 tools Trello.

## Chi tiết thay đổi
1. **`crates/hub-assistant/src/mcp_runtime.rs`**
   - Nâng hằng số và bổ sung `TOOL_SEARCH_MAX_REMAINING_LIST = 60`.
   - Sửa `unlock_tools_by_search` với `scored_strict` vs `scored_server_fallback`, mở rộng nhóm động từ cốt lõi (`update`, `edit`, `move`, `create`, `list`, `get`, `search`, `comment`) và in danh sách còn lại chưa mở khóa.
   - Thêm test `tool_search_exposes_remaining_index_and_filters_trello_update_precisely`.
2. **`crates/hub-assistant/src/local_tools.rs`**
   - Cập nhật schema description của `tool_search` và giới hạn `limit` `(1..24)`.
