# 070 — Lỗi `missing field 'b64_json'` khi Podcast Studio gọi `POST /v1/images/edits`

> **Trạng thái:** `⏳ Chờ User Test & Confirm`  
> **Phạm vi:** `hub-api` (`schema.rs`, `media.rs`, `routes.rs`, `lib.rs`)

## ⚡ TL;DR
- **Triệu chứng:** Daily Podcast Studio gọi `POST /v1/images/edits` (chỉnh sửa ảnh có ảnh tham chiếu) báo lỗi `Yêu cầu không hợp lệ: JSON /v1/images/edits không hợp lệ: missing field 'b64_json'`.
- **Nguyên nhân gốc rễ:** Podcast Studio (theo chuẩn OpenAI Images API & `codex-chatgpt-web` cũ) gửi `images: [{ image_url: "data:image/png;base64,..." }]` kèm `output_format`, trong khi `ImageEditInputItem` trong `hub-api/src/schema.rs` lại bắt buộc phải có `b64_json: String`.
- **Cách sửa:** Mở rộng `ImageEditInputItem` (optional `b64_json` / `image_url` + alias `imageUrl`, `data_url`, `dataUrl`, `url`, `base64`, `mimeType`, và `file_id` để báo lỗi rõ ràng), thêm enum untagged `ImageEditEntry` (nhận cả chuỗi data URL lẫn object) và trường đơn `image` + `output_format`/`conversation_id`/`conversation_url` trong `ImagesEditRequest`; cập nhật parser JSON/base64, đăng ký `ImageEditEntry` vào OpenAPI 3.0.3 và bổ sung test tích hợp.

## Chi tiết thay đổi
1. `crates/hub-api/src/schema.rs` & `routes.rs`:
   - Mở rộng `ImageEditInputItem`, thêm `ImageEditEntry` (`Raw(String)` | `Object(ImageEditInputItem)`) và đăng ký vào `ApiDoc` (`components(schemas(...))`).
   - Hỗ trợ trường đơn `image` và các trường tùy chọn `output_format`, `conversation_id`, `conversation_url` trên `ImagesEditRequest` / `ImagesGenerateRequest`.
2. `crates/hub-api/src/media.rs`:
   - Thêm `resolve_image_edit_entry` và `mime_to_ext`, gom nguồn ảnh từ `image_base64`, `image`, `images`; trả lỗi `400` tiếng Việt rõ ràng khi thiếu ảnh nguồn, thiếu `image_url`/`b64_json`, dùng `file_id` hoặc URL `http(s)://`.
   - `decode_b64_payload` tự bỏ khoảng trắng ASCII (`\r`, `\n`, space, tab) trước khi giải mã và từ chối dữ liệu ảnh rỗng.
3. `crates/hub-api/src/lib.rs`:
   - Bổ sung unit/integration test cho payload `image_url` của Podcast Studio, mảng chuỗi + `image` kèm newline base64, và các trường hợp báo lỗi `400`.
