---
name: codex-hub-guide
description: Hướng dẫn sử dụng, kết nối Codex CLI, cấu hình MCP đi kèm và chẩn đoán sự cố cơ bản của Codex Hub.
---

# Codex Hub Guide — Hướng dẫn & Chẩn đoán

Dùng skill này khi người dùng hỏi cách cài đặt, sử dụng, kết nối Codex CLI hoặc gỡ lỗi cơ bản trong Codex Hub.

## Tính năng cốt lõi cần nhớ
- **Chạy đa nền tảng (Windows / macOS / Linux):** dữ liệu lưu tại `~/.codex-hub` (hoặc `CODEX_HUB_HOME`).
- **System Skills (`builtin`):** nằm tại `~/.codex-hub/builtin-skills/`, tự động cập nhật theo phiên bản app. Muốn tùy biến, tạo skill cùng tên trong `~/.codex-hub/skills/` hoặc `.agents/skills/` của dự án.
- **Skill theo dự án:** tự động nhận diện `.agents/skills`, `.agent/skills` và `.claude/skills` khi mở dự án trong Chat (không ghi vào cấu hình toàn cục).
- **System MCP (in-process):** `hub_media` (tạo ảnh Gemini Image & đọc TTS AI Studio) và `hub_web` (đọc trang web chuyển sang Markdown an toàn) chạy trực tiếp bằng Rust, không cần cài Node.js hay Python.

## Lệnh CLI hữu ích
- `codex-hub doctor` — kiểm tra sức khỏe gateway, trình duyệt và cấu hình.
- `codex-hub route status` — kiểm tra kết nối `~/.codex/config.toml` cho Codex CLI.
- `codex-hub mcp schedule` / `codex-hub mcp telegram` / `codex-hub mcp assistant-telegram` — chạy các MCP stdio đi kèm.
