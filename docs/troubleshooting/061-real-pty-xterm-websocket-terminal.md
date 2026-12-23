# 061 — Nâng cấp Terminal sang PTY thật (`portable-pty` + WebSocket + `xterm.js`)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Card Trello:** `#12` (`Ypn9i2u4`)  
> **Crate / Module:** `hub-api` / `apps/hub-desktop`

## ⚡ TL;DR
- **Triệu chứng:** Terminal trong Right Pane lag, mỗi lệnh phải spawn tiến trình shell mới (mất `cd` trên Windows), không hỗ trợ Tab completion, phím mũi tên/Ctrl+R, màu ANSI hay CLI interactive.
- **Nguyên nhân gốc rễ:** Frontend dùng `<input>` thường gọi SSE `POST /admin/projects/{id}/terminal/run` theo từng lệnh rời thay vì kết nối tới một phiên pseudo-terminal (PTY) liên tục.
- **Cách sửa:** Bổ sung WebSocket endpoint `GET /admin/projects/{id}/terminal/ws` dùng `portable-pty` (Windows ưu tiên `pwsh.exe` → `powershell.exe` qua ConPTY; macOS/Linux dùng `$SHELL` → `zsh`/`bash`/`sh`), cho phép `?token=` CHỈ khi có `Upgrade: websocket`; thay giao diện terminal trong `WorkspaceSidePane.tsx` bằng `PtyTerminalView` (`@xterm/xterm` + `FitAddon` + `WebLinksAddon`), giữ sống session khi đổi tab và đồng bộ theme Dark/Light tự động.

## Chi tiết thay đổi
- `Cargo.toml`, `crates/hub-api/Cargo.toml`: Bật feature `ws` của `axum` và thêm `portable-pty = "0.9"`.
- `crates/hub-api/src/terminal_pty.rs`: WebSocket PTY handler hai chiều (`Binary` output, `Text`/`resize`/`input` control, meta `shell`/`cwd`, `exit`, drop `slave` ngay sau spawn, cleanup non-blocking khi đóng tab) + unit test PTY thật (`pty_spawns_native_shell_and_captures_output`).
- `crates/hub-api/src/lib.rs`, `routes.rs`, `workspace_routes.rs`: Đăng ký route OpenAPI 3.0.3 `/admin/projects/{id}/terminal/ws` và hỗ trợ fallback `?token=` chỉ riêng cho WebSocket upgrade (có test bảo mật).
- `apps/hub-desktop`: Cài `@xterm/xterm`, `@xterm/addon-fit`, `@xterm/addon-web-links`; thêm `buildProjectTerminalWsUrl`, `PtyTerminalView.tsx` (Tab completion, copy/paste, clear, restart shell, Hỏi AI), tích hợp giữ sống session trong `WorkspaceSidePane.tsx`.
