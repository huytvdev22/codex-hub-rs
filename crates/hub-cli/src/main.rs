//! CLI `codex-hub`: chẩn đoán (`doctor`), quản lý đa profile (`profiles`),
//! cài đặt *Chrome for Testing* (`browser install`) và kiểm thử CDP thực tế (`cdp-smoke`).

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use hub_browser_host::{
    default_login_url, detect_available_browsers, download_chrome_for_testing, CftPlatform,
    DetectedBrowser, ManagedChromeHost, ManagedChromeHostConfig, ProfileMeta, ProfileStore,
};
use hub_cdp::{
    attach_in_memory_files, block_downloads, install_clipboard_salvage, read_salvaged_clipboard,
    CdpPageSession, CdpSessionConfig, FileAttachMode, GenerationNetworkTracker,
    HumanInteractionDriver, HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
    VerifiedClickOutcome, VerifiedClickPolicy, VerifiedClickState,
};
use hub_core::{
    ensure_private_dir, resolve_hub_home, BrowserSurfaceHost, BrowserWindowMode, HubConfig,
    ProviderId, SurfaceAcquireRequest,
};
use hub_protocol::count_tokens;
use serde::Serialize;
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener as AsyncTcpListener;
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(
    name = "codex-hub",
    version,
    about = "Codex Hub (Rust) — Cổng chuyển tiếp Web AI đa adapter"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Kiểm tra môi trường, thư mục ~/.codex-hub, trình duyệt Chromium, cổng loopback và tokenizer.
    Doctor {
        /// Xuất kết quả dạng JSON phục vụ script và CI.
        #[arg(long)]
        json: bool,
    },
    /// Hiển thị thông tin kiến trúc, adapters và cổng API mặc định.
    Info,
    /// Quản lý các profile trình duyệt cô lập theo từng provider.
    Profiles {
        #[command(subcommand)]
        action: ProfileCommands,
    },
    /// Quản lý trình duyệt fallback Chrome for Testing.
    Browser {
        #[command(subcommand)]
        action: BrowserCommands,
    },
    /// Chạy smoke test CDP thực tế ở chế độ HeadlessNew trên trình duyệt của máy.
    CdpSmoke {
        /// Xuất kết quả dạng JSON phục vụ script và CI.
        #[arg(long)]
        json: bool,
        /// Giới hạn thời gian tổng của smoke test (giây).
        #[arg(long, default_value_t = 30)]
        timeout_sec: u64,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileCommands {
    /// Liệt kê toàn bộ profile hiện có.
    List {
        /// Lọc theo provider (ví dụ: gemini, chatgpt, claude).
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Tạo mới một profile cô lập.
    Add {
        provider: String,
        profile_id: String,
        /// Tên hiển thị thân thiện.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Mở cửa sổ Chrome thật (Headed) để đăng nhập trực tiếp vào profile.
    Login {
        provider: String,
        profile_id: String,
        /// URL ghi đè thay cho trang đăng nhập mặc định của provider.
        #[arg(long)]
        url: Option<String>,
    },
    /// Tạm dừng (ngủ đông) profile mà không xóa session.
    Pause {
        provider: String,
        profile_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Kích hoạt lại profile đã tạm dừng.
    Resume {
        provider: String,
        profile_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Xóa sạch thư mục profile (bao gồm toàn bộ user-data/).
    Remove {
        provider: String,
        profile_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum BrowserCommands {
    /// Tải Chrome for Testing bản Stable vào ~/.codex-hub/browser/.
    Install {
        /// Nền tảng (mac-arm64, mac-x64, win64, linux64). Mặc định tự nhận diện máy hiện tại.
        #[arg(long)]
        platform: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DoctorReport {
    healthy: bool,
    os: &'static str,
    arch: &'static str,
    hub_home: String,
    config_port: u16,
    default_model: String,
    loopback_bind_ok: bool,
    tokenizer_ok: bool,
    browsers: Vec<DetectedBrowser>,
    warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CdpSmokeReport {
    ok: bool,
    browser_exe: String,
    acquire_ms: u64,
    cdp_connect_ms: u64,
    dom_title: String,
    human_input_ok: bool,
    verified_click_outcome: String,
    file_attach_count: usize,
    clipboard_salvaged: Option<String>,
    network_completed: u64,
    network_in_flight: usize,
    orphan_pids_remaining: Vec<u32>,
    total_ms: u64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Doctor { json } => run_doctor(json),
        Commands::Info => run_info(),
        Commands::Profiles { action } => run_profiles(action).await,
        Commands::Browser { action } => run_browser(action).await,
        Commands::CdpSmoke { json, timeout_sec } => run_cdp_smoke(json, timeout_sec).await,
    }
}

fn parse_provider_arg(raw: &str) -> anyhow::Result<ProviderId> {
    ProviderId::parse_slug(raw).with_context(|| {
        format!(
            "Provider '{raw}' không hợp lệ. Các giá trị hợp lệ: gemini, chatgpt, claude, ai-studio, duck-ai, m365-copilot"
        )
    })
}

fn run_doctor(as_json: bool) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let config = HubConfig::load_or_default(&hub_home)?;

    let browsers = detect_available_browsers(&hub_home);
    let loopback_bind_ok = TcpListener::bind((config.host.as_str(), 0)).is_ok();
    let tokenizer_ok = count_tokens("Xin chào Codex Hub Rust!") > 0;

    let mut warnings = Vec::new();
    if browsers.is_empty() {
        warnings.push(
            "Chưa tìm thấy Chrome/Edge/Brave/Chromium trên máy. Chạy `codex-hub browser install` để tải Chrome for Testing vào ~/.codex-hub/browser/."
                .to_string(),
        );
    }

    let healthy = loopback_bind_ok && tokenizer_ok;
    let report = DoctorReport {
        healthy,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        hub_home: hub_home.display().to_string(),
        config_port: config.port,
        default_model: config.default_model,
        loopback_bind_ok,
        tokenizer_ok,
        browsers,
        warnings,
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Codex Hub Doctor ({} / {})", report.os, report.arch);
        println!("  Thư mục dữ liệu : {}", report.hub_home);
        println!(
            "  Cấu hình mặc định: {} (127.0.0.1:{})",
            report.default_model, report.config_port
        );
        println!(
            "  Loopback socket  : {}",
            if report.loopback_bind_ok {
                "OK"
            } else {
                "LỖI"
            }
        );
        println!(
            "  Tokenizer o200k  : {}",
            if report.tokenizer_ok { "OK" } else { "LỖI" }
        );
        println!("  Trình duyệt Chromium ({}):", report.browsers.len());
        for b in &report.browsers {
            println!(
                "    - {} | {} | {}",
                b.display_name,
                b.version.as_deref().unwrap_or("unknown"),
                b.executable_path.display()
            );
        }
        for w in &report.warnings {
            println!("  Cảnh báo: {w}");
        }
        println!(
            "Trạng thái tổng thể: {}",
            if report.healthy {
                "HEALTHY"
            } else {
                "UNHEALTHY"
            }
        );
    }

    if !healthy {
        std::process::exit(1);
    }
    Ok(())
}

fn run_info() -> anyhow::Result<()> {
    let api_cfg = hub_api::ApiServerConfig::default();
    println!("codex-hub-rs v{}", env!("CARGO_PKG_VERSION"));
    println!(
        "MVP 1 Adapter : {} ({})",
        ProviderId::Gemini.display_name(),
        adapter_gemini::GEMINI_DEFAULT_AUTO_MODEL
    );
    println!("API mặc định  : http://{}:{}", api_cfg.host, api_cfg.port);
    println!(
        "OpenAPI docs  : http://{}:{}{}",
        api_cfg.host,
        api_cfg.port,
        hub_api::ROUTE_SWAGGER_UI
    );
    println!("Roadmap       : docs/plans/ROADMAP.md");
    Ok(())
}

async fn run_profiles(action: ProfileCommands) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let store = ProfileStore::new(&hub_home);

    match action {
        ProfileCommands::List { provider, json } => {
            let filter = match provider {
                Some(raw) => Some(parse_provider_arg(&raw)?),
                None => None,
            };
            let list = store.list_profiles(filter)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.is_empty() {
                println!(
                    "Chưa có profile nào trong {}",
                    store.profiles_root().display()
                );
            } else {
                println!("Danh sách profile ({}):", list.len());
                for p in list {
                    print_profile_line(&p);
                }
            }
            Ok(())
        }
        ProfileCommands::Add {
            provider,
            profile_id,
            name,
            json,
        } => {
            let prov = parse_provider_arg(&provider)?;
            let meta = store.create_profile(prov, &profile_id, name.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!("Đã tạo profile:");
                print_profile_line(&meta);
                println!(
                    "  Thư mục user-data: {}",
                    store.user_data_dir(prov, &meta.id)?.display()
                );
            }
            Ok(())
        }
        ProfileCommands::Login {
            provider,
            profile_id,
            url,
        } => {
            let prov = parse_provider_arg(&provider)?;
            let config = HubConfig::load_or_default(&hub_home)?;
            let meta = store.ensure_profile(prov, &profile_id, None)?;
            let target_url = url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| default_login_url(prov));

            let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&hub_home, config));
            let mut child = host.launch_headed_login(prov, &meta.id, target_url).await?;

            println!(
                "Đã mở cửa sổ Chrome thật cho profile '{}/{}'.",
                prov.as_slug(),
                meta.id
            );
            println!("  URL đăng nhập : {target_url}");
            println!(
                "  Thư mục dữ liệu: {}",
                store.user_data_dir(prov, &meta.id)?.display()
            );
            println!("Hãy đăng nhập trong cửa sổ Chrome vừa mở, sau đó ĐÓNG cửa sổ đó (hoặc nhấn Ctrl+C) để lưu session.");

            tokio::select! {
                res = child.wait() => {
                    let status = res?;
                    let _ = store.touch_last_used(prov, &meta.id);
                    println!("Cửa sổ đăng nhập đã đóng (status: {status}). Session đã được lưu tại user-data/.");
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\nNhận Ctrl+C, đang đóng cửa sổ Chrome đăng nhập...");
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
            Ok(())
        }
        ProfileCommands::Pause {
            provider,
            profile_id,
            json,
        } => {
            let prov = parse_provider_arg(&provider)?;
            let meta = store.set_paused(prov, &profile_id, true)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!(
                    "Đã tạm dừng (Paused) profile '{}/{}'.",
                    prov.as_slug(),
                    meta.id
                );
            }
            Ok(())
        }
        ProfileCommands::Resume {
            provider,
            profile_id,
            json,
        } => {
            let prov = parse_provider_arg(&provider)?;
            let meta = store.set_paused(prov, &profile_id, false)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                println!("Đã kích hoạt lại profile '{}/{}'.", prov.as_slug(), meta.id);
            }
            Ok(())
        }
        ProfileCommands::Remove {
            provider,
            profile_id,
            json,
        } => {
            let prov = parse_provider_arg(&provider)?;
            let removed = store.delete_profile(prov, &profile_id)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "provider": prov,
                        "profileId": profile_id,
                        "removed": removed,
                    }))?
                );
            } else if removed {
                println!("Đã xóa sạch profile '{}/{}'.", prov.as_slug(), profile_id);
            } else {
                println!(
                    "Không tìm thấy profile '{}/{}'.",
                    prov.as_slug(),
                    profile_id
                );
            }
            Ok(())
        }
    }
}

fn print_profile_line(p: &ProfileMeta) {
    let status = if p.disabled { "Paused" } else { "Active" };
    println!(
        "  - {}/{} | {} | {} | auth={:?}",
        p.provider.as_slug(),
        p.id,
        p.display_name,
        status,
        p.auth_status
    );
}

async fn run_browser(action: BrowserCommands) -> anyhow::Result<()> {
    match action {
        BrowserCommands::Install { platform, json } => {
            let target_platform = match platform {
                Some(raw) => CftPlatform::parse(&raw).with_context(|| {
                    format!(
                        "Nền tảng '{raw}' không hợp lệ. Hợp lệ: mac-arm64, mac-x64, win64, linux64"
                    )
                })?,
                None => CftPlatform::current()
                    .context("Không tự nhận diện được nền tảng hiện tại cho Chrome for Testing")?,
            };
            let hub_home = resolve_hub_home();
            ensure_private_dir(&hub_home)?;

            let mut last_pct = 0u64;
            let browser =
                download_chrome_for_testing(&hub_home, target_platform, |downloaded, total| {
                    if !json {
                        if let Some(t) = total.filter(|&x| x > 0) {
                            let pct = downloaded.saturating_mul(100) / t;
                            if pct >= last_pct + 10 || pct == 100 {
                                last_pct = pct;
                                eprintln!("  Đang tải Chrome for Testing: {pct}% ({downloaded}/{t} bytes)");
                            }
                        }
                    }
                })
                .await?;

            if json {
                println!("{}", serde_json::to_string_pretty(&browser)?);
            } else {
                println!("Đã cài đặt thành công: {}", browser.display_name);
                println!(
                    "  Phiên bản : {}",
                    browser.version.as_deref().unwrap_or("unknown")
                );
                println!("  Đường dẫn : {}", browser.executable_path.display());
            }
            Ok(())
        }
    }
}

async fn run_cdp_smoke(as_json: bool, timeout_sec: u64) -> anyhow::Result<()> {
    let total_start = Instant::now();
    let total_timeout = Duration::from_secs(timeout_sec.max(5));
    let temp_home = std::env::temp_dir().join(format!("codex-hub-smoke-{}", Uuid::new_v4()));
    let _temp_guard = TempSmokeDir(temp_home.clone());

    let hub_config = HubConfig {
        mute_browser_audio: true,
        ..HubConfig::default()
    };
    let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&temp_home, hub_config));
    let browser_exe = host.resolve_browser_executable()?;
    host.profiles()
        .create_profile(ProviderId::Gemini, "smoke", Some("CDP Smoke"))?;

    let (server_port, server_task) = spawn_smoke_http_server().await?;
    let test_url = format!("http://127.0.0.1:{server_port}/");

    let run_result = tokio::time::timeout(total_timeout, async {
        let surface = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "smoke".to_string(),
                conversation_key: Some("smoke-conv".to_string()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await?;

        let connect_start = Instant::now();
        let session =
            CdpPageSession::connect(&surface.cdp_ws_url, CdpSessionConfig::default()).await?;
        let cdp_connect_ms = connect_start.elapsed().as_millis() as u64;

        session.enable_domains(true, true, true, true).await?;
        block_downloads(&session, Duration::from_secs(3)).await?;
        session.navigate(&test_url, Duration::from_secs(10)).await?;
        install_clipboard_salvage(
            &session,
            Some(&format!("http://127.0.0.1:{server_port}")),
            true,
            Duration::from_secs(3),
        )
        .await?;

        // 1. Đọc DOM.
        let dom_title: String = session
            .eval_read_state("document.title")
            .await
            .context("Không đọc được document.title")?;
        if dom_title != "Codex Hub CDP Smoke" {
            bail!("document.title không khớp: {dom_title}");
        }

        // 2. HumanInteractionDriver: focus + nhập text nhiều dòng.
        let driver = HumanInteractionDriver::new(HumanInteractionProfileName::Instant);
        let sample_prompt = "Xin chào Codex Hub!\nDòng thứ 2 kiểm tra chèn văn bản.";
        driver
            .insert_text(
                &session,
                "#prompt",
                sample_prompt,
                InsertTextOptions::default(),
                Duration::from_secs(5),
            )
            .await?;
        let prompt_val: String = session
            .eval_read_state("document.querySelector('#prompt').value")
            .await?;
        let human_input_ok = prompt_val == sample_prompt;
        if !human_input_ok {
            bail!("Giá trị #prompt sau khi nhập không khớp: {prompt_val:?}");
        }

        // 3. VerifiedCdpClick với dropdown item TỰ DETACH ngay sau click!
        driver
            .click_selector(&session, "#menu-btn", Duration::from_secs(3))
            .await?;
        let click_policy = VerifiedClickPolicy {
            max_attempts: 2,
            post_condition_timeout_ms: 1_500,
        };
        let click_outcome = driver
            .click_selector_verified(&session, "#menu-item-pro", &click_policy, || async {
                let selected: String = session
                    .eval_read_state("document.querySelector('#selected-model')?.textContent || ''")
                    .await?;
                if selected == "Pro" {
                    return Ok(VerifiedClickState::Satisfied);
                }
                let has_item: bool = session
                    .eval_read_state("Boolean(document.querySelector('#menu-item-pro'))")
                    .await?;
                Ok(if has_item {
                    VerifiedClickState::Ready
                } else {
                    VerifiedClickState::Unsafe
                })
            })
            .await?;
        let verified_click_outcome = match click_outcome {
            VerifiedClickOutcome::AlreadySatisfied => "already-satisfied".to_string(),
            VerifiedClickOutcome::Clicked { attempts } => format!("clicked(attempts={attempts})"),
        };

        // 4. Đính kèm tệp in-memory qua DataTransfer.
        let attach_count = attach_in_memory_files(
            &session,
            "#file-input",
            &[InMemoryFile {
                name: "smoke-history.txt".to_string(),
                mime_type: "text/plain".to_string(),
                bytes: b"Noi dung tep dinh kem in-memory".to_vec(),
            }],
            FileAttachMode::DataTransfer,
            Duration::from_secs(3),
        )
        .await?;
        let attached_name: String = session
            .eval_read_state("document.querySelector('#file-input')?.files?.[0]?.name || ''")
            .await?;
        if attach_count != 1 || attached_name != "smoke-history.txt" {
            bail!("Đính kèm file in-memory thất bại: count={attach_count}, name={attached_name}");
        }

        // 5. Clipboard salvage (cô lập khỏi clipboard OS).
        driver
            .click_selector(&session, "#copy-btn", Duration::from_secs(3))
            .await?;
        let clipboard_salvaged = read_salvaged_clipboard(&session, Duration::from_secs(2)).await?;
        if clipboard_salvaged.as_deref() != Some("SALVAGED_OK_123") {
            bail!("Clipboard salvage sai: {clipboard_salvaged:?}");
        }

        // 6. GenerationNetworkTracker bắt request POST /api/generate.
        let tracker = GenerationNetworkTracker::start(
            session.subscribe_events(),
            session.session_id().map(ToOwned::to_owned),
            vec!["/api/generate".to_string()],
        );
        driver
            .click_selector(&session, "#submit-btn", Duration::from_secs(3))
            .await?;
        tracker
            .wait_for_first_request(Duration::from_secs(5))
            .await?;
        let net_snap = tracker
            .wait_for_idle(Duration::from_millis(100), Duration::from_secs(5))
            .await?;
        if net_snap.completed_count < 1 || net_snap.in_flight_count != 0 {
            bail!("NetworkTracker không xác nhận request hoàn tất: {net_snap:?}");
        }

        Ok::<_, anyhow::Error>((
            surface.acquire_ms,
            cdp_connect_ms,
            dom_title,
            human_input_ok,
            verified_click_outcome,
            attach_count,
            clipboard_salvaged,
            net_snap.completed_count,
            net_snap.in_flight_count,
        ))
    })
    .await;

    // Luôn dọn sạch Chrome + HTTP server trong mọi nhánh (thành công hoặc lỗi).
    let spawned_pids = host.active_process_pids().await;
    host.shutdown().await;
    server_task.abort();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let orphan_pids_remaining: Vec<u32> = spawned_pids
        .into_iter()
        .filter(|&pid| is_pid_alive(pid))
        .collect();

    let (
        acquire_ms,
        cdp_connect_ms,
        dom_title,
        human_input_ok,
        verified_click_outcome,
        file_attach_count,
        clipboard_salvaged,
        network_completed,
        network_in_flight,
    ) = run_result.context("Smoke test CDP vượt quá thời gian cho phép")??;

    let ok = orphan_pids_remaining.is_empty();
    let report = CdpSmokeReport {
        ok,
        browser_exe: browser_exe.display().to_string(),
        acquire_ms,
        cdp_connect_ms,
        dom_title,
        human_input_ok,
        verified_click_outcome,
        file_attach_count,
        clipboard_salvaged,
        network_completed,
        network_in_flight,
        orphan_pids_remaining,
        total_ms: total_start.elapsed().as_millis() as u64,
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Codex Hub CDP Smoke Test:");
        println!("  Trình duyệt       : {}", report.browser_exe);
        println!("  Acquire surface   : {}ms", report.acquire_ms);
        println!("  CDP connect       : {}ms", report.cdp_connect_ms);
        println!("  DOM title         : {}", report.dom_title);
        println!(
            "  Human input       : {}",
            if report.human_input_ok { "OK" } else { "LỖI" }
        );
        println!("  VerifiedCdpClick  : {}", report.verified_click_outcome);
        println!("  File in-memory    : {} file", report.file_attach_count);
        println!(
            "  Clipboard salvage : {}",
            report.clipboard_salvaged.as_deref().unwrap_or("none")
        );
        println!(
            "  NetworkTracker    : completed={}, in_flight={}",
            report.network_completed, report.network_in_flight
        );
        println!(
            "  Chrome mồ côi     : {}",
            report.orphan_pids_remaining.len()
        );
        println!("  Tổng thời gian    : {}ms", report.total_ms);
        println!("Kết quả: {}", if report.ok { "PASS" } else { "FAIL" });
    }

    if !ok {
        std::process::exit(1);
    }
    Ok(())
}

struct TempSmokeDir(PathBuf);
impl Drop for TempSmokeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

async fn spawn_smoke_http_server() -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = AsyncTcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();

    let html = r#"<!doctype html>
<html lang="vi">
<head><meta charset="utf-8"><title>Codex Hub CDP Smoke</title></head>
<body>
  <h1>Codex Hub Smoke</h1>
  <textarea id="prompt" style="width:320px;height:80px;"></textarea>
  <div>
    <button id="menu-btn" type="button">Chọn model</button>
    <span id="selected-model">Flash</span>
    <div id="menu-container"></div>
  </div>
  <div>
    <input id="file-input" type="file" />
  </div>
  <div>
    <button id="copy-btn" type="button">Copy</button>
    <button id="submit-btn" type="button">Submit</button>
  </div>
  <script>
    document.getElementById('menu-btn').addEventListener('click', () => {
      const box = document.getElementById('menu-container');
      box.innerHTML = '<div id="dropdown"><button id="menu-item-pro" type="button">Pro</button></div>';
      document.getElementById('menu-item-pro').addEventListener('click', () => {
        document.getElementById('selected-model').textContent = 'Pro';
        // Mô phỏng dropdown tự detach khỏi DOM ngay sau khi click.
        const dd = document.getElementById('dropdown');
        if (dd) dd.remove();
      });
    });
    document.getElementById('copy-btn').addEventListener('click', () => {
      navigator.clipboard.writeText('SALVAGED_OK_123');
    });
    document.getElementById('submit-btn').addEventListener('click', () => {
      fetch('/api/generate', { method: 'POST', body: JSON.stringify({ prompt: 'hi' }) });
    });
  </script>
</body>
</html>"#;

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let page = html.to_string();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                if first_line.starts_with("POST /api/generate") {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    let body = r#"{"ok":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                }
                let _ = socket.shutdown().await;
            });
        }
    });

    Ok((port, handle))
}
