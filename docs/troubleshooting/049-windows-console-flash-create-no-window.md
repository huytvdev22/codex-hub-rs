# 049 — Cửa sổ `cmd` / `powershell` nháy bật rồi tắt mỗi lần chạy lệnh trên Windows

> **Trạng thái:** ⏳ Chờ User Test & Confirm
> **Phạm vi:** `hub-core`, `hub-api`, `hub-assistant`, `hub-codex-integration`, `apps/hub-desktop/src-tauri`

## ⚡ TL;DR
- **Triệu chứng:** Khi chạy `codex-hub` (GUI `windows_subsystem = "windows"`) trên Windows, mỗi lần app thực thi lệnh nền (`git`, `powershell`, `cmd`, `schtasks`, `node`, `code`, `cursor`, MCP stdio) đều nháy một cửa sổ console đen (`conhost.exe`) bật lên rồi tắt ngay.
- **Nguyên nhân gốc rễ:** Toàn bộ repo gọi `std::process::Command::new` / `tokio::process::Command::new` nhưng chưa gắn cờ Win32 `CREATE_NO_WINDOW` (`0x0800_0000`).
- **Cách sửa:** Tạo helper `hub_core::process` (`CREATE_NO_WINDOW`, `hide_console_window`, `silent_command`) và áp dụng cho mọi lệnh con trên Windows (`std::process::Command` dùng `silent_command`, `tokio::process::Command` gắn `creation_flags(hub_core::CREATE_NO_WINDOW)`).

## Chi tiết phạm vi đã vá
- `crates/hub-core/src/process.rs` (+ export tại `crates/hub-core/src/lib.rs`)
- `crates/hub-core/src/service.rs`: tất cả lệnh `schtasks` (7 điểm)
- `crates/hub-api/src/polish_routes.rs`: `cmd /C start`
- `crates/hub-api/src/workspace_routes.rs`: tất cả lệnh `git` (13 điểm), `code`, `cursor`, và `powershell` (`TokioCommand`)
- `crates/hub-assistant/src/lib.rs`: `git` context summary (2 điểm)
- `crates/hub-assistant/src/local_tools.rs`: `powershell` (`tokio::process::Command`)
- `crates/hub-assistant/src/scheduler.rs`: `node` (`tokio::process::Command`)
- `crates/hub-codex-integration/src/mcp_toml.rs`: MCP stdio probes & tool calls (2 điểm)
- `apps/hub-desktop/src-tauri/src/lib.rs`: hộp thoại chọn thư mục `powershell`

## Kiểm tra lại trên Windows
- Mở app trên Windows `Admin-PC`, thao tác mở Project, xem `Changes` (gọi `git`), chạy lệnh trong Terminal tích hợp, kiểm tra Scheduler và mở MCP: không còn cửa sổ `cmd`/`powershell` nháy lên nữa.
