# 053 — Bị chặn thao tác dù đã bật `Full access` (Hard Denylist bắt nhầm file dự án)

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `crates/hub-assistant/src/local_tools.rs`
> **Nguồn Trello:** [LWDteyaF](https://trello.com/c/LWDteyaF)

## ⚡ TL;DR
- **Triệu chứng:** Dù đã bật `Full access`, một số lệnh/đọc tệp bình thường trong dự án (`.cargo/config.toml`, `.env.example`, `SecretService.java`, ...) vẫn bị báo chạm vùng cấm.
- **Nguyên nhân gốc rễ:** `is_command_denied()` chặn cứng `auth.json`/`config.toml` ở **mọi** thư mục thay vì chỉ bên trong `~/.codex/`; đồng thời `is_path_denied()` và `is_command_denied()` chặn nhầm `.env.example`/`.env.sample`/`.env.template` và các file mã nguồn có tên chứa `secret`/`credential`.
- **Cách sửa:** Chỉ chặn `auth.json`/`config.toml` bên trong `~/.codex/` (qua `is_denied_codex_path`), cho phép file mẫu `.env.example`/`.env.sample`/`.env.template`/`.env.dist` và các file mã nguồn/tài liệu (`.rs`, `.ts`, `.js`, `.java`, `.py`, `.go`, `.cs`, `.md`, ...); giữ nguyên chặn cứng cho `.ssh`, `.gnupg`, `.aws`, `.kube`, `id_rsa`, `id_ed25519`, `.env`/`.env.production`, `.pem`/`.key`/`.p12`/`.pfx` và các lệnh phá hoại.

## Kiểm tra lại
- Unit test trong `crates/hub-assistant/src/local_tools.rs` xác nhận: `.cargo/config.toml`, `.env.example`, `SecretService.java` được phép; `~/.codex/config.toml`, `~/.codex/auth.json`, `.env.production` vẫn bị chặn.
- *Lưu ý:* Ảnh `image.webp` đính kèm trên Trello board private không tải trực tiếp được (`HTTP 401`); nếu lỗi trên máy Windows thuộc một lệnh khác ngoài phạm vi trên, vui lòng dán text lỗi để vá tiếp.
