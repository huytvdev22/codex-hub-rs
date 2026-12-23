//! Terminal PTY thật qua WebSocket (`portable-pty` + `axum::extract::ws`).
//!
//! - Windows: ưu tiên `pwsh.exe` (PowerShell 7), fallback `powershell.exe` (ConPTY).
//! - macOS / Linux: chạy shell mặc định của hệ thống (`$SHELL` → `/bin/zsh` / `/bin/bash` / `/bin/sh`).
//! - Hỗ trợ đầy đủ Tab completion, phím mũi tên, Ctrl+C/Ctrl+R, màu ANSI, interactive CLI và resize mượt.

use crate::workspace_routes::{err_resp, resolve_safe_project_path, resolve_terminal_root};
use crate::ApiAppState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use tokio::sync::mpsc;

pub const ROUTE_ADMIN_PROJECT_TERMINAL_WS: &str = "/admin/projects/{id}/terminal/ws";

#[derive(Debug, Clone, Deserialize)]
pub struct TerminalWsQuery {
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub cwd: Option<String>,
}

enum PtyControl {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// Xác định shell gốc mượt nhất theo hệ điều hành hiện tại.
pub fn resolve_native_shell() -> (String, Vec<String>, &'static str) {
    #[cfg(target_os = "windows")]
    {
        let has_pwsh = hub_core::silent_command("where.exe")
            .arg("pwsh")
            .output()
            .is_ok_and(|o| o.status.success())
            || std::path::Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe").is_file();
        if has_pwsh {
            (
                "pwsh.exe".to_string(),
                vec![
                    "-NoLogo".to_string(),
                    "-NoExit".to_string(),
                    "-Command".to_string(),
                    "[Console]::InputEncoding=[Console]::OutputEncoding=$OutputEncoding=[System.Text.UTF8Encoding]::new($false)".to_string(),
                ],
                "PowerShell 7",
            )
        } else {
            (
                "powershell.exe".to_string(),
                vec![
                    "-NoLogo".to_string(),
                    "-NoExit".to_string(),
                    "-Command".to_string(),
                    "[Console]::InputEncoding=[Console]::OutputEncoding=$OutputEncoding=[System.Text.UTF8Encoding]::new($false)".to_string(),
                ],
                "PowerShell",
            )
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let shell_env = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty() && std::path::Path::new(s).is_file());
        let program = shell_env.unwrap_or_else(|| {
            if std::path::Path::new("/bin/zsh").is_file() {
                "/bin/zsh".to_string()
            } else if std::path::Path::new("/bin/bash").is_file() {
                "/bin/bash".to_string()
            } else {
                "/bin/sh".to_string()
            }
        });
        let label = if program.ends_with("zsh") {
            "zsh"
        } else if program.ends_with("bash") {
            "bash"
        } else if program.ends_with("fish") {
            "fish"
        } else {
            "sh"
        };
        let args = if label == "sh" {
            vec!["-i".to_string()]
        } else {
            vec!["-l".to_string()]
        };
        (program, args, label)
    }
}

/// Nâng cấp kết nối WebSocket gắn trực tiếp với một phiên PTY shell gốc theo `project_id`.
#[utoipa::path(
    get,
    path = "/admin/projects/{id}/terminal/ws",
    params(
        ("id" = String, Path, description = "ID project hoặc 'default' cho thư mục HOME"),
        ("cols" = Option<u16>, Query, description = "Số cột ban đầu (20..400)"),
        ("rows" = Option<u16>, Query, description = "Số dòng ban đầu (5..160)"),
        ("cwd" = Option<String>, Query, description = "Thư mục con khởi đầu bên trong project")
    ),
    security(("BearerAuth" = [])),
    responses((status = 101, description = "WebSocket PTY interactive stream"))
)]
pub async fn admin_project_terminal_ws(
    ws: WebSocketUpgrade,
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Query(q): Query<TerminalWsQuery>,
) -> Response {
    let canon_root = match resolve_terminal_root(&state, &id) {
        Ok(root) => root,
        Err(err) => return err_resp(&err),
    };
    let effective_cwd = match q.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) if c != "." => match resolve_safe_project_path(&canon_root, c) {
            Ok((p, _)) if p.is_dir() => p,
            _ => canon_root.clone(),
        },
        _ => canon_root.clone(),
    };
    let cols = q.cols.unwrap_or(100).clamp(20, 400);
    let rows = q.rows.unwrap_or(28).clamp(5, 160);

    ws.on_upgrade(move |socket| handle_pty_ws(socket, effective_cwd, cols, rows))
}

async fn handle_pty_ws(socket: WebSocket, cwd: PathBuf, cols: u16, rows: u16) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (program, args, shell_label) = resolve_native_shell();

    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(err) => {
            let _ = ws_tx
                .send(Message::Text(
                    json!({ "type": "error", "message": format!("Không mở được PTY: {err}") })
                        .to_string()
                        .into(),
                ))
                .await;
            return;
        }
    };

    let mut cmd = CommandBuilder::new(&program);
    for a in &args {
        cmd.arg(a);
    }
    cmd.cwd(&cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    ensure_utf8_locale_env(&mut cmd);

    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(err) => {
            let _ = ws_tx
                .send(Message::Text(
                    json!({ "type": "error", "message": format!("Không khởi chạy được shell '{program}': {err}") })
                        .to_string()
                        .into(),
                ))
                .await;
            return;
        }
    };
    // Bắt buộc thả slave ngay sau khi spawn để reader nhận EOF đúng lúc shell thoát.
    drop(pair.slave);

    let mut reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(err) => {
            let _ = child.kill();
            let _ = ws_tx
                .send(Message::Text(
                    json!({ "type": "error", "message": format!("Lỗi đọc PTY: {err}") })
                        .to_string()
                        .into(),
                ))
                .await;
            return;
        }
    };
    let mut writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(err) => {
            let _ = child.kill();
            let _ = ws_tx
                .send(Message::Text(
                    json!({ "type": "error", "message": format!("Lỗi ghi PTY: {err}") })
                        .to_string()
                        .into(),
                ))
                .await;
            return;
        }
    };
    let master = pair.master;

    let _ = ws_tx
        .send(Message::Text(
            json!({
                "type": "meta",
                "shell": shell_label,
                "cwd": cwd.to_string_lossy(),
            })
            .to_string()
            .into(),
        ))
        .await;

    let (pty_out_tx, mut pty_out_rx) = mpsc::channel::<Vec<u8>>(128);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if pty_out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<PtyControl>();
    std::thread::spawn(move || {
        while let Some(msg) = ctrl_rx.blocking_recv() {
            match msg {
                PtyControl::Input(bytes) => {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                    let _ = writer.flush();
                }
                PtyControl::Resize { cols, rows } => {
                    let _ = master.resize(PtySize {
                        rows: rows.clamp(5, 160),
                        cols: cols.clamp(20, 400),
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
            }
        }
    });

    let mut shell_exited = false;
    loop {
        tokio::select! {
            out = pty_out_rx.recv() => {
                match out {
                    Some(bytes) => {
                        if ws_tx.send(Message::Binary(bytes.into())).await.is_err() {
                            break;
                        }
                    }
                    None => {
                        shell_exited = true;
                        break;
                    }
                }
            }
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Binary(data))) => {
                        let _ = ctrl_tx.send(PtyControl::Input(data.to_vec()));
                    }
                    Some(Ok(Message::Text(text))) => {
                        let raw = text.as_str();
                        if raw.starts_with('{') {
                            if let Ok(v) = serde_json::from_str::<Value>(raw) {
                                match v.get("type").and_then(Value::as_str) {
                                    Some("resize") => {
                                        let c = v.get("cols").and_then(Value::as_u64).unwrap_or(cols as u64) as u16;
                                        let r = v.get("rows").and_then(Value::as_u64).unwrap_or(rows as u64) as u16;
                                        let _ = ctrl_tx.send(PtyControl::Resize { cols: c, rows: r });
                                        continue;
                                    }
                                    Some("input") => {
                                        if let Some(d) = v.get("data").and_then(Value::as_str) {
                                            let _ = ctrl_tx.send(PtyControl::Input(d.as_bytes().to_vec()));
                                            continue;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let _ = ctrl_tx.send(PtyControl::Input(raw.as_bytes().to_vec()));
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }

    drop(ctrl_tx);
    if !shell_exited {
        let _ = child.kill();
    }
    let exit_code = if shell_exited {
        child.wait().ok().map(|s| s.exit_code())
    } else {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        None
    };

    if shell_exited {
        let _ = ws_tx
            .send(Message::Text(
                json!({ "type": "exit", "code": exit_code })
                    .to_string()
                    .into(),
            ))
            .await;
    }
    let _ = ws_tx.close().await;
}

fn has_utf8_marker(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.contains("utf-8") || lower.contains("utf8")
}

/// Bảo đảm locale UTF-8 cho PTY để gõ/hiển thị tiếng Việt có dấu mượt mà trên macOS/Linux/Windows.
fn ensure_utf8_locale_env(cmd: &mut CommandBuilder) {
    #[cfg(not(target_os = "windows"))]
    {
        let lang_ok = std::env::var("LANG")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && has_utf8_marker(&v));
        if !lang_ok {
            cmd.env("LANG", "en_US.UTF-8");
        }
        let lc_ctype_ok = std::env::var("LC_CTYPE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && has_utf8_marker(&v));
        if !lc_ctype_ok {
            cmd.env("LC_CTYPE", "en_US.UTF-8");
        }
        if let Ok(lc_all) = std::env::var("LC_ALL") {
            if !lc_all.trim().is_empty() && !has_utf8_marker(&lc_all) {
                cmd.env("LC_ALL", "en_US.UTF-8");
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        cmd.env("PYTHONIOENCODING", "utf-8");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn resolve_native_shell_returns_non_empty_command() {
        let (prog, _args, label) = resolve_native_shell();
        assert!(!prog.trim().is_empty());
        assert!(!label.trim().is_empty());
    }

    #[test]
    fn pty_spawns_native_shell_and_captures_output() {
        let (program, args, _label) = resolve_native_shell();
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");

        let mut cmd = CommandBuilder::new(&program);
        for a in &args {
            cmd.arg(a);
        }
        cmd.cwd(std::env::temp_dir());
        cmd.env("TERM", "xterm-256color");

        let mut child = pair.slave.spawn_command(cmd).expect("spawn");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("reader");
        let mut writer = pair.master.take_writer().expect("writer");

        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let payload = if cfg!(target_os = "windows") {
            "Write-Output PTY_ECHO_OK_123\r\nexit\r\n"
        } else {
            "echo PTY_ECHO_OK_123\nexit\n"
        };
        writer.write_all(payload.as_bytes()).expect("write");
        writer.flush().expect("flush");

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut collected = String::new();
        while Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(200)) {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("PTY_ECHO_OK_123") {
                    break;
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            collected.contains("PTY_ECHO_OK_123"),
            "không nhận được output từ PTY thật: {collected}"
        );
    }

    #[test]
    fn pty_echoes_vietnamese_utf8_text() {
        let (program, args, _label) = resolve_native_shell();
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: 24,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");

        let mut cmd = CommandBuilder::new(&program);
        for a in &args {
            cmd.arg(a);
        }
        cmd.cwd(std::env::temp_dir());
        cmd.env("TERM", "xterm-256color");
        ensure_utf8_locale_env(&mut cmd);

        let mut child = pair.slave.spawn_command(cmd).expect("spawn");
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().expect("reader");
        let mut writer = pair.master.take_writer().expect("writer");

        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let sample = "Tiếng Việt: ă â đ ê ô ơ ư";
        let payload = if cfg!(target_os = "windows") {
            format!("Write-Output '{sample}'\r\nexit\r\n")
        } else {
            format!("printf '%s\\n' '{sample}'\nexit\n")
        };
        writer.write_all(payload.as_bytes()).expect("write");
        writer.flush().expect("flush");

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut raw_bytes = Vec::new();
        while Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(200)) {
                raw_bytes.extend_from_slice(&chunk);
                let txt = String::from_utf8_lossy(&raw_bytes);
                if txt.contains("Tiếng Việt") && txt.contains("ă â đ ê ô ơ ư") {
                    break;
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        let txt = String::from_utf8_lossy(&raw_bytes);
        assert!(
            txt.contains("Tiếng Việt: ă â đ ê ô ơ ư"),
            "PTY làm hỏng ký tự tiếng Việt UTF-8: {txt}"
        );
    }
}
