---
name: skill-creator
description: Hướng dẫn tạo mới, chỉnh sửa và tổ chức skill (SKILL.md) đúng chuẩn vào ~/.codex-hub/skills/ bằng công cụ skill_manage.
---

# Skill Creator — Tạo & Quản lý Kỹ năng

Dùng skill này khi người dùng muốn đóng gói một quy trình lặp lại thành skill mới hoặc cập nhật skill sẵn có.

## Nguyên tắc
- Luôn lưu skill do người dùng tạo/chỉnh sửa vào `~/.codex-hub/skills/<slug>/SKILL.md` thông qua công cụ `skill_manage` — **không** sửa `~/.codex-hub/builtin-skills/` (sẽ bị ghi đè khi nâng cấp ứng dụng).
- Nếu muốn thay đổi hành vi của một skill hệ thống (`builtin`), hãy tạo skill người dùng cùng `name` trong `~/.codex-hub/skills/` — hệ thống luôn ưu tiên skill người dùng/dự án cao hơn `builtin`.
- Slug chỉ dùng chữ thường ASCII, số và dấu gạch ngang (`-`).

## Cấu trúc SKILL.md chuẩn
```markdown
---
name: ten-skill-ngan-gon
description: Một câu mô tả rõ khi nào nên kích hoạt skill này.
---

# Tiêu đề

Mô tả ngắn quy trình, đầu vào cần có, các bước thực hiện và cách kiểm chứng kết quả.
```

## Quy trình
1. Gọi `skill_manage` với `action: "list"` (hoặc `skills.describe`) để kiểm tra tránh trùng tên.
2. Viết nội dung ngắn gọn, súc tích, tập trung vào các bước thực tế (tránh lý thuyết dài dòng để tiết kiệm ngữ cảnh Web AI).
3. Gọi `skill_manage` với `action: "create"` (hoặc `"patch"` nếu đã tồn tại).
4. Báo lại tên skill, đường dẫn đã lưu và cách kích hoạt bằng `$ten-skill`.
