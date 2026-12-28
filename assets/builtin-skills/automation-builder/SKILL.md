---
name: automation-builder
description: Hướng dẫn tạo, kiểm thử và quản lý tác vụ định kỳ / nhắc việc tự động bằng cronjob_manage và tác vụ nền async_exec.
---

# Automation Builder — Tự động hóa & Lịch chạy

Dùng skill này khi người dùng muốn hẹn giờ nhắc việc, chạy báo cáo định kỳ (hằng ngày/hằng tuần) hoặc theo dõi tác vụ nền kéo dài.

## Chọn đúng công cụ
- **Lệnh chạy một lần mất > 20s** (build, test, quét dữ liệu dài): dùng `async_exec` (nếu đã bật Full access) — hệ thống tự trả `job_id` và báo lại đúng luồng chat khi hoàn tất.
- **Lịch chạy lặp lại hoặc nhắc việc theo giờ cụ thể**: dùng `cronjob_manage`.

## Quy trình tạo lịch an toàn
1. Kiểm tra lịch hiện có bằng `cronjob_manage` (`action: "list"`) để tránh tạo trùng.
2. Xác nhận rõ **múi giờ / thời điểm chạy** (mặc định giờ Việt Nam UTC+7), **nội dung prompt thực thi** và **đích trả kết quả** (Desktop thread hiện tại hoặc Telegram nếu đã ghép nối).
3. Giữ `allow_exec: false` trừ khi tác vụ thực sự cần chạy lệnh shell.
4. Sau khi tạo lịch, tóm tắt lại: tên lịch, biểu thức lịch, đích gửi và cách tạm dừng/xóa khi không dùng nữa.
