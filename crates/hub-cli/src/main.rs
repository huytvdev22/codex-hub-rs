//! CLI `codex-hub`: chẩn đoán môi trường (`doctor`) và thông tin kiến trúc (`info`).

use clap::{Parser, Subcommand};
use hub_browser_host::{detect_available_browsers, DetectedBrowser};
use hub_core::{ensure_private_dir, resolve_hub_home, HubConfig, ProviderId};
use hub_protocol::count_tokens;
use serde::Serialize;
use std::net::TcpListener;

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

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Doctor { json } => run_doctor(json),
        Commands::Info => run_info(),
    }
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
            "Chưa tìm thấy Chrome/Edge/Brave/Chromium trên máy. Ở Chặng 2 app sẽ tự tải Chrome for Testing vào ~/.codex-hub/browser/."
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
