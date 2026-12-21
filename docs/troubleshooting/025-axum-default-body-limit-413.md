# `025` — Sửa lỗi `413 Payload Too Large` khi gửi hội thoại có nhiều ảnh base64 vào `/v1/responses`

## ⚡ TL;DR
- **Triệu chứng:** Khi tiếp tục chat trong thread Codex có đính kèm ảnh chụp màn hình base64, gateway trả lỗi `413 Payload Too Large: Failed to buffer the request body: length limit exceeded` tại `POST /v1/responses`.
- **Nguyên nhân gốc rễ:** `build_router` trong `crates/hub-api/src/lib.rs` không cấu hình `DefaultBodyLimit`, nên Axum áp dụng giới hạn mặc định chỉ **2 MiB** cho toàn bộ JSON request body; khi Codex gửi lại lịch sử kèm ảnh base64, payload dễ dàng vượt quá 2 MiB.
- **Cách sửa:** Khai báo `MAX_REQUEST_BODY_BYTES = 64 * 1024 * 1024` (64 MiB) và gắn `.layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))` trên router trong `build_router`, kèm unit test gửi payload 3 MiB xác nhận không bị trả `413`.

- **Trạng thái:** ✅ Đã Confirm
- **Phạm vi ảnh hưởng:** `hub-api`
