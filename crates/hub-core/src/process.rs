//! Tiện ích chạy tiến trình con không nháy cửa sổ console trên Windows (`CREATE_NO_WINDOW`).

use std::ffi::OsStr;
use std::process::Command;

/// Cờ Win32 `CREATE_NO_WINDOW` giúp ẩn hoàn toàn cửa sổ `conhost.exe` / `cmd.exe` /
/// `powershell.exe` khi tiến trình GUI (`windows_subsystem = "windows"`) gọi lệnh con.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Gắn `CREATE_NO_WINDOW` cho `std::process::Command` trên Windows (no-op trên Unix).
pub fn hide_console_window(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Tạo `std::process::Command` đã ẩn cửa sổ console trên Windows.
pub fn silent_command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    hide_console_window(&mut cmd);
    cmd
}
