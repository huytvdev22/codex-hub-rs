---
name: codebase-reviewer
description: Quy trình khảo sát mã nguồn, rà soát thay đổi/diff và đưa ra nhận xét kỹ thuật có trích dẫn tệp & dòng chính xác.
---

# Codebase Reviewer — Khảo sát & Rà soát Mã nguồn

Dùng skill này khi người dùng yêu cầu review codebase, kiểm tra bug, đánh giá kiến trúc hoặc rà soát thay đổi trước khi commit/release.

## Quy trình
1. **Khảo sát phạm vi trước:** ưu tiên đọc cấu trúc thư mục, tài liệu kiến trúc (`README.md`, `AGENTS.md`, `ARCHITECTURE.md` nếu có) hoặc `git status` / `git diff` trước khi đọc sâu từng tệp.
2. **Kiểm chứng bằng bằng chứng:** mọi nhận xét về lỗi hoặc rủi ro phải chỉ rõ tệp và dòng cụ thể dạng `[ten-tep](duong-dan-tuong-doi#L10-L20)` để người dùng bấm mở thẳng ở Side Pane.
3. **Sắp xếp theo mức độ nghiêm trọng:**
   - **Cao (Bug/Bảo mật/Mất dữ liệu):** lỗi logic, race condition, lộ bí mật, path traversal/SSRF.
   - **Trung bình (Ổn định/Hiệu năng):** xử lý lỗi thiếu, rò rỉ tài nguyên, N+1 query, chặn UI thread.
   - **Nhẹ (Gọn gàng/Maintainability):** code lặp, tên biến khó hiểu, thiếu test biên.
4. **Đề xuất ngắn gọn, hành động được ngay:** mỗi điểm lỗi đi kèm hướng sửa cụ thể và tiêu chí kiểm chứng.
