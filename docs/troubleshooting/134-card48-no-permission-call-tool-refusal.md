# 134 — Lọt câu từ chối `"không có quyền gọi trực tiếp"` cho `memory_manage` / `apply_patch` (Trello `#48`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-protocol`

## ⚡ TL;DR
- **Triệu chứng:** Ở lượt xác nhận trước khi gọi tool (Trello `#48`), model web chèn lưu ý sai *"ở phiên web hiện tại mình không có quyền gọi trực tiếp `memory_manage` / `apply_patch` lên bộ nhớ cục bộ của Codex Hub"* nhưng không bị cơ chế phát hiện từ chối ảo giác bắt lại.
- **Nguyên nhân gốc rễ:** Sau bản vá `#133` (`97077b9`), `TOOL_DENIAL_PREFIXES` trong `canned_refusal.rs` đã có `"không có sẵn quyền"` và `"không thể gọi trực tiếp"`, nhưng vẫn thiếu biến thể `"không có quyền gọi"` / `"chưa có quyền gọi"` / `"không có quyền chạy|dùng|sử dụng|thực thi"`.
- **Cách sửa:** Bổ sung 6 cụm phủ định có động từ cụ thể (`"không có quyền gọi"`, `"chưa có quyền gọi"`, `"không có quyền chạy"`, `"không có quyền dùng"`, `"không có quyền sử dụng"`, `"không có quyền thực thi"`) vào `TOOL_DENIAL_PREFIXES` — không dùng `"không có quyền"` rộng để tránh false-positive với vùng cấm cứng (`~/.codex/config.toml`) — và thêm unit test đúng nguyên văn thẻ `#48`.

## Chi tiết thay đổi
1. **`crates/hub-protocol/src/canned_refusal.rs`**
   - Bổ sung 6 prefix có động từ rõ ràng ngay sau `"không thể gọi trực tiếp"` trong `TOOL_DENIAL_PREFIXES`.
   - Thêm unit test `detects_card48_no_permission_call_refusal_for_memory_manage_and_apply_patch` kiểm tra nguyên văn câu chụp trên thẻ `#48`, biến thể `"Chưa có quyền gọi \`apply_patch\`"`, và xác nhận câu từ chối vùng cấm cứng `~/.codex/config.toml` không bị nhận diện nhầm.
