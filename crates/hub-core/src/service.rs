//! Quản lý dịch vụ nền & tự khởi động cùng hệ điều hành (`launchd` / `systemd --user` / Task Scheduler).
//! Luôn hỗ trợ `service_dir_override` và `dry_run` để unit test không chạm cấu hình OS thật.

use crate::error::HubError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub const MACOS_LAUNCHD_LABEL: &str = "com.codexhub.gateway";
pub const LINUX_SYSTEMD_UNIT: &str = "codex-hub.service";
pub const WINDOWS_TASK_NAME: &str = "CodexHubGateway";

/// Nền tảng quản lý dịch vụ nền.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServicePlatform {
    MacosLaunchd,
    LinuxSystemd,
    WindowsSchtasks,
}

impl ServicePlatform {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::MacosLaunchd => "macos_launchd",
            Self::LinuxSystemd => "linux_systemd",
            Self::WindowsSchtasks => "windows_schtasks",
        }
    }
}

pub fn detect_service_platform() -> ServicePlatform {
    #[cfg(target_os = "macos")]
    {
        ServicePlatform::MacosLaunchd
    }
    #[cfg(target_os = "windows")]
    {
        ServicePlatform::WindowsSchtasks
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        ServicePlatform::LinuxSystemd
    }
}

/// Tùy chọn thực thi thao tác dịch vụ OS.
#[derive(Debug, Clone)]
pub struct ServiceOptions {
    pub platform: ServicePlatform,
    pub binary_path: PathBuf,
    pub hub_home: PathBuf,
    pub host: String,
    pub port: u16,
    pub dry_run: bool,
    /// Dùng cho unit test: ghi file service vào thư mục tạm thay vì thư mục OS thật.
    pub service_dir_override: Option<PathBuf>,
}

impl ServiceOptions {
    pub fn for_current_os(hub_home: PathBuf, host: String, port: u16, dry_run: bool) -> Self {
        let binary_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("codex-hub"));
        Self {
            platform: detect_service_platform(),
            binary_path,
            hub_home,
            host,
            port,
            dry_run,
            service_dir_override: None,
        }
    }

    pub fn service_file_path(&self) -> PathBuf {
        let base = if let Some(ref custom) = self.service_dir_override {
            custom.clone()
        } else {
            match self.platform {
                ServicePlatform::MacosLaunchd => dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("Library")
                    .join("LaunchAgents"),
                ServicePlatform::LinuxSystemd => dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
                    .join("systemd")
                    .join("user"),
                ServicePlatform::WindowsSchtasks => self.hub_home.join("service"),
            }
        };
        match self.platform {
            ServicePlatform::MacosLaunchd => base.join(format!("{MACOS_LAUNCHD_LABEL}.plist")),
            ServicePlatform::LinuxSystemd => base.join(LINUX_SYSTEMD_UNIT),
            ServicePlatform::WindowsSchtasks => base.join(format!("{WINDOWS_TASK_NAME}.json")),
        }
    }

    fn should_skip_os_exec(&self) -> bool {
        self.dry_run || self.service_dir_override.is_some()
    }
}

/// Trạng thái dịch vụ nền hiện tại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusReport {
    pub platform: String,
    pub installed: bool,
    pub running: bool,
    pub service_file: String,
    pub dry_run: bool,
    pub detail: String,
}

/// Kết quả thao tác `install` / `uninstall` / `start` / `stop` / `restart`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceActionResult {
    pub ok: bool,
    pub platform: String,
    pub action: String,
    pub service_file: String,
    pub dry_run: bool,
    pub command_preview: String,
    pub message: String,
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Sinh nội dung tệp macOS `launchd` `.plist`.
pub fn render_launchd_plist(opts: &ServiceOptions) -> String {
    let bin = xml_escape(&opts.binary_path.display().to_string());
    let home = xml_escape(&opts.hub_home.display().to_string());
    let log_dir = xml_escape(&opts.hub_home.join("logs").display().to_string());
    let host = xml_escape(&opts.host);
    let port = opts.port;
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{MACOS_LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{bin}</string>
    <string>serve</string>
    <string>--host</string>
    <string>{host}</string>
    <string>--port</string>
    <string>{port}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>CODEX_HUB_HOME</key>
    <string>{home}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>StandardOutPath</key>
  <string>{log_dir}/service-stdout.log</string>
  <key>StandardErrorPath</key>
  <string>{log_dir}/service-stderr.log</string>
</dict>
</plist>
"#
    )
}

/// Sinh nội dung unit Linux `systemd --user`.
pub fn render_systemd_unit(opts: &ServiceOptions) -> String {
    let bin = opts.binary_path.display();
    let home = opts.hub_home.display();
    format!(
        r#"[Unit]
Description=Codex Hub Gateway (Rust)
After=network.target

[Service]
Type=simple
Environment="CODEX_HUB_HOME={home}"
ExecStart="{bin}" serve --host {host} --port {port}
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
"#,
        host = opts.host,
        port = opts.port
    )
}

/// Sinh danh sách tham số an toàn cho `schtasks` trên Windows.
pub fn render_windows_schtasks_args(opts: &ServiceOptions) -> Vec<String> {
    let cmd = format!(
        "\"{}\" serve --host {} --port {}",
        opts.binary_path.display(),
        opts.host,
        opts.port
    );
    vec![
        "/Create".to_string(),
        "/F".to_string(),
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/TN".to_string(),
        WINDOWS_TASK_NAME.to_string(),
        "/TR".to_string(),
        cmd,
    ]
}

fn render_service_content(opts: &ServiceOptions) -> String {
    match opts.platform {
        ServicePlatform::MacosLaunchd => render_launchd_plist(opts),
        ServicePlatform::LinuxSystemd => render_systemd_unit(opts),
        ServicePlatform::WindowsSchtasks => serde_json::json!({
            "taskName": WINDOWS_TASK_NAME,
            "args": render_windows_schtasks_args(opts),
            "hubHome": opts.hub_home.display().to_string(),
        })
        .to_string(),
    }
}

pub fn service_status(opts: &ServiceOptions) -> ServiceStatusReport {
    let file_path = opts.service_file_path();
    let installed = file_path.is_file();
    let mut running = false;
    let mut detail = if installed {
        "Tệp cấu hình dịch vụ đã tồn tại".to_string()
    } else {
        "Chưa cài dịch vụ tự khởi động".to_string()
    };

    if installed && !opts.should_skip_os_exec() {
        match opts.platform {
            ServicePlatform::MacosLaunchd => {
                if let Ok(out) = Command::new("launchctl")
                    .args(["list", MACOS_LAUNCHD_LABEL])
                    .output()
                {
                    running = out.status.success();
                    detail = if running {
                        "LaunchAgent đang được nạp trong launchd".to_string()
                    } else {
                        "LaunchAgent đã tạo tệp nhưng chưa nạp".to_string()
                    };
                }
            }
            ServicePlatform::LinuxSystemd => {
                if let Ok(out) = Command::new("systemctl")
                    .args(["--user", "is-active", LINUX_SYSTEMD_UNIT])
                    .output()
                {
                    running = out.status.success();
                    detail = String::from_utf8_lossy(&out.stdout).trim().to_string();
                }
            }
            ServicePlatform::WindowsSchtasks => {
                if let Ok(out) = crate::silent_command("schtasks")
                    .args(["/Query", "/TN", WINDOWS_TASK_NAME])
                    .output()
                {
                    running = out.status.success();
                    detail = if running {
                        "Task Scheduler đã đăng ký".to_string()
                    } else {
                        "Task Scheduler chưa có tác vụ".to_string()
                    };
                }
            }
        }
    }

    ServiceStatusReport {
        platform: opts.platform.as_slug().to_string(),
        installed,
        running,
        service_file: file_path.display().to_string(),
        dry_run: opts.dry_run,
        detail,
    }
}

pub fn service_install(opts: &ServiceOptions) -> Result<ServiceActionResult, HubError> {
    let file_path = opts.service_file_path();
    let preview = match opts.platform {
        ServicePlatform::MacosLaunchd => format!("launchctl load -w {}", file_path.display()),
        ServicePlatform::LinuxSystemd => {
            format!("systemctl --user daemon-reload && systemctl --user enable --now {LINUX_SYSTEMD_UNIT}")
        }
        ServicePlatform::WindowsSchtasks => {
            format!("schtasks {}", render_windows_schtasks_args(opts).join(" "))
        }
    };

    if opts.dry_run {
        return Ok(ServiceActionResult {
            ok: true,
            platform: opts.platform.as_slug().to_string(),
            action: "install".to_string(),
            service_file: file_path.display().to_string(),
            dry_run: true,
            command_preview: preview,
            message: "Dry-run: đã tạo kế hoạch cài dịch vụ (không ghi file hay gọi OS)."
                .to_string(),
        });
    }

    if let Some(parent) = file_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = render_service_content(opts);
    fs::write(&file_path, content.as_bytes())?;

    if !opts.should_skip_os_exec() {
        match opts.platform {
            ServicePlatform::MacosLaunchd => {
                let _ = Command::new("launchctl")
                    .args(["load", "-w"])
                    .arg(&file_path)
                    .output();
            }
            ServicePlatform::LinuxSystemd => {
                let _ = Command::new("systemctl")
                    .args(["--user", "daemon-reload"])
                    .output();
                let _ = Command::new("systemctl")
                    .args(["--user", "enable", LINUX_SYSTEMD_UNIT])
                    .output();
            }
            ServicePlatform::WindowsSchtasks => {
                let args = render_windows_schtasks_args(opts);
                let _ = crate::silent_command("schtasks").args(&args).output();
            }
        }
    }

    Ok(ServiceActionResult {
        ok: true,
        platform: opts.platform.as_slug().to_string(),
        action: "install".to_string(),
        service_file: file_path.display().to_string(),
        dry_run: false,
        command_preview: preview,
        message: "Đã cài đặt dịch vụ tự khởi động.".to_string(),
    })
}

pub fn service_uninstall(opts: &ServiceOptions) -> Result<ServiceActionResult, HubError> {
    let file_path = opts.service_file_path();
    let preview = match opts.platform {
        ServicePlatform::MacosLaunchd => format!("launchctl unload -w {}", file_path.display()),
        ServicePlatform::LinuxSystemd => {
            format!("systemctl --user disable --now {LINUX_SYSTEMD_UNIT}")
        }
        ServicePlatform::WindowsSchtasks => format!("schtasks /Delete /F /TN {WINDOWS_TASK_NAME}"),
    };

    if opts.dry_run {
        return Ok(ServiceActionResult {
            ok: true,
            platform: opts.platform.as_slug().to_string(),
            action: "uninstall".to_string(),
            service_file: file_path.display().to_string(),
            dry_run: true,
            command_preview: preview,
            message: "Dry-run: đã tạo kế hoạch gỡ dịch vụ.".to_string(),
        });
    }

    if !opts.should_skip_os_exec() {
        match opts.platform {
            ServicePlatform::MacosLaunchd => {
                let _ = Command::new("launchctl")
                    .args(["unload", "-w"])
                    .arg(&file_path)
                    .output();
            }
            ServicePlatform::LinuxSystemd => {
                let _ = Command::new("systemctl")
                    .args(["--user", "disable", "--now", LINUX_SYSTEMD_UNIT])
                    .output();
            }
            ServicePlatform::WindowsSchtasks => {
                let _ = crate::silent_command("schtasks")
                    .args(["/Delete", "/F", "/TN", WINDOWS_TASK_NAME])
                    .output();
            }
        }
    }

    if file_path.is_file() {
        fs::remove_file(&file_path)?;
    }

    Ok(ServiceActionResult {
        ok: true,
        platform: opts.platform.as_slug().to_string(),
        action: "uninstall".to_string(),
        service_file: file_path.display().to_string(),
        dry_run: false,
        command_preview: preview,
        message: "Đã gỡ dịch vụ tự khởi động.".to_string(),
    })
}

pub fn service_start(opts: &ServiceOptions) -> Result<ServiceActionResult, HubError> {
    control_service(opts, "start")
}

pub fn service_stop(opts: &ServiceOptions) -> Result<ServiceActionResult, HubError> {
    control_service(opts, "stop")
}

pub fn service_restart(opts: &ServiceOptions) -> Result<ServiceActionResult, HubError> {
    control_service(opts, "restart")
}

fn control_service(opts: &ServiceOptions, action: &str) -> Result<ServiceActionResult, HubError> {
    let file_path = opts.service_file_path();
    let preview = match opts.platform {
        ServicePlatform::MacosLaunchd => match action {
            "start" => format!("launchctl start {MACOS_LAUNCHD_LABEL}"),
            "stop" => format!("launchctl stop {MACOS_LAUNCHD_LABEL}"),
            _ => format!("launchctl kickstart -k gui/$UID/{MACOS_LAUNCHD_LABEL}"),
        },
        ServicePlatform::LinuxSystemd => {
            format!("systemctl --user {action} {LINUX_SYSTEMD_UNIT}")
        }
        ServicePlatform::WindowsSchtasks => match action {
            "start" => format!("schtasks /Run /TN {WINDOWS_TASK_NAME}"),
            "stop" => format!("schtasks /End /TN {WINDOWS_TASK_NAME}"),
            _ => format!(
                "schtasks /End /TN {WINDOWS_TASK_NAME} && schtasks /Run /TN {WINDOWS_TASK_NAME}"
            ),
        },
    };

    if opts.dry_run || opts.should_skip_os_exec() {
        return Ok(ServiceActionResult {
            ok: true,
            platform: opts.platform.as_slug().to_string(),
            action: action.to_string(),
            service_file: file_path.display().to_string(),
            dry_run: opts.dry_run,
            command_preview: preview,
            message: format!("Dry-run: đã tạo lệnh {action} cho dịch vụ nền."),
        });
    }

    let ok = match opts.platform {
        ServicePlatform::MacosLaunchd => match action {
            "start" => Command::new("launchctl")
                .args(["start", MACOS_LAUNCHD_LABEL])
                .output()
                .is_ok_and(|o| o.status.success()),
            "stop" => Command::new("launchctl")
                .args(["stop", MACOS_LAUNCHD_LABEL])
                .output()
                .is_ok_and(|o| o.status.success()),
            _ => {
                let _ = Command::new("launchctl")
                    .args(["stop", MACOS_LAUNCHD_LABEL])
                    .output();
                Command::new("launchctl")
                    .args(["start", MACOS_LAUNCHD_LABEL])
                    .output()
                    .is_ok_and(|o| o.status.success())
            }
        },
        ServicePlatform::LinuxSystemd => Command::new("systemctl")
            .args(["--user", action, LINUX_SYSTEMD_UNIT])
            .output()
            .is_ok_and(|o| o.status.success()),
        ServicePlatform::WindowsSchtasks => match action {
            "start" => crate::silent_command("schtasks")
                .args(["/Run", "/TN", WINDOWS_TASK_NAME])
                .output()
                .is_ok_and(|o| o.status.success()),
            "stop" => crate::silent_command("schtasks")
                .args(["/End", "/TN", WINDOWS_TASK_NAME])
                .output()
                .is_ok_and(|o| o.status.success()),
            _ => {
                let _ = crate::silent_command("schtasks")
                    .args(["/End", "/TN", WINDOWS_TASK_NAME])
                    .output();
                crate::silent_command("schtasks")
                    .args(["/Run", "/TN", WINDOWS_TASK_NAME])
                    .output()
                    .is_ok_and(|o| o.status.success())
            }
        },
    };

    Ok(ServiceActionResult {
        ok,
        platform: opts.platform.as_slug().to_string(),
        action: action.to_string(),
        service_file: file_path.display().to_string(),
        dry_run: false,
        command_preview: preview,
        message: if ok {
            format!("Đã thực thi lệnh '{action}' cho dịch vụ nền.")
        } else {
            format!("Không thực thi được lệnh '{action}' (hãy kiểm tra dịch vụ đã cài chưa).")
        },
    })
}

pub fn apply_autostart(
    enabled: bool,
    opts: &ServiceOptions,
) -> Result<ServiceActionResult, HubError> {
    if enabled {
        service_install(opts)
    } else {
        service_uninstall(opts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn renders_all_platforms_and_installs_in_temp_dir() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-svc-{}", Uuid::new_v4()));
        let opts_mac = ServiceOptions {
            platform: ServicePlatform::MacosLaunchd,
            binary_path: PathBuf::from("/usr/local/bin/codex-hub"),
            hub_home: tmp.join("home"),
            host: "127.0.0.1".to_string(),
            port: 17841,
            dry_run: false,
            service_dir_override: Some(tmp.join("LaunchAgents")),
        };

        let plist = render_launchd_plist(&opts_mac);
        assert!(plist.contains(MACOS_LAUNCHD_LABEL));
        assert!(plist.contains("CODEX_HUB_HOME"));
        assert!(plist.contains("<string>17841</string>"));

        let res = service_install(&opts_mac).expect("install temp plist");
        assert!(res.ok);
        assert!(opts_mac.service_file_path().is_file());
        let st = service_status(&opts_mac);
        assert!(st.installed);

        let rm = service_uninstall(&opts_mac).expect("uninstall temp plist");
        assert!(rm.ok);
        assert!(!opts_mac.service_file_path().exists());

        let opts_linux = ServiceOptions {
            platform: ServicePlatform::LinuxSystemd,
            ..opts_mac.clone()
        };
        let unit = render_systemd_unit(&opts_linux);
        assert!(unit.contains("[Service]"));
        assert!(unit.contains("Restart=on-failure"));

        let opts_win = ServiceOptions {
            platform: ServicePlatform::WindowsSchtasks,
            ..opts_mac
        };
        let args = render_windows_schtasks_args(&opts_win);
        assert!(args.contains(&WINDOWS_TASK_NAME.to_string()));
        assert!(args.contains(&"ONLOGON".to_string()));

        let dry = service_install(&ServiceOptions {
            dry_run: true,
            ..opts_linux
        })
        .expect("dry run");
        assert!(dry.dry_run);

        let _ = fs::remove_dir_all(&tmp);
    }
}
