---
name: creative-media-studio
description: Hướng dẫn tạo/chỉnh sửa ảnh (Gemini Image) và tổng hợp giọng nói TTS (AI Studio) bằng bộ công cụ hệ thống hub_media.
---

# Creative Media Studio — Ảnh & Giọng nói cục bộ

Dùng skill này khi người dùng yêu cầu tạo ảnh minh họa, poster, chỉnh sửa ảnh có sẵn hoặc chuyển văn bản thành giọng nói (audio TTS).

## Công cụ hệ thống (`hub_media`)
- **`media_generate_image`**: sinh hoặc chỉnh sửa ảnh qua Gemini Image cục bộ và tự đính kèm trực tiếp vào khung chat.
  - `prompt`: mô tả rõ chủ thể, bố cục, ánh sáng, phong cách và chữ cần hiển thị (nếu có).
  - `aspect_ratio`: tùy chọn như `"1:1"`, `"16:9"`, `"9:16"`, `"4:3"`, `"3:4"`.
  - `reference_images`: danh sách đường dẫn tệp ảnh cục bộ để chỉnh sửa hoặc giữ nhất quán nhân vật/sản phẩm.
  - `caption`: chú thích ngắn gọn đi kèm ảnh.
- **`media_synthesize_speech`**: đọc văn bản thành audio qua AI Studio TTS và tự đính kèm vào khung chat.
  - `text`: nội dung cần đọc (có thể chia đoạn rõ ràng để ngắt nhịp tự nhiên).
  - `voice`: tên giọng đọc mong muốn (tùy chọn).
  - `speakers`: danh sách `[{"speaker": "A", "voice": "..."}]` nếu là kịch bản hội thoại nhiều người.
  - `style_instructions`: chỉ dẫn sắc thái/tốc độ đọc (nếu có).

## Mẹo cho kết quả đẹp
- Luôn giữ prompt ảnh cụ thể, tránh nhồi quá nhiều yêu cầu mâu thuẫn; khi sửa ảnh từ `reference_images`, nêu rõ phần cần giữ nguyên và phần cần đổi.
- Kết quả của `media_generate_image` và `media_synthesize_speech` đã được tự động đính kèm vào khung chat — **không** gọi thêm `assistant_send_photo` / `assistant_send_file` chỉ để gửi lại tệp đó (nếu cần tự xem ảnh vừa tạo, dùng `view_image`).
- Nếu provider báo chưa đăng nhập hoặc hết hạn mức, thông báo rõ cho người dùng mở mục **Nhà cung cấp AI** để đăng nhập lại Gemini / AI Studio.
