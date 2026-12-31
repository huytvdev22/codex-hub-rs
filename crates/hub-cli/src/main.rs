//! CLI `codex-hub`: chẩn đoán (`doctor`), quản lý đa profile (`profiles`),
//! cài đặt *Chrome for Testing* (`browser install`) và kiểm thử CDP thực tế (`cdp-smoke`).

mod mcp_stdio;

use adapter_ai_studio::AiStudioAdapter;
use adapter_chatgpt::ChatGptAdapter;
use adapter_claude::ClaudeAdapter;
use adapter_duck_ai::DuckAiAdapter;
use adapter_gemini::GeminiAdapter;
use adapter_m365::M365CopilotAdapter;
use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use hub_api::{serve_api, ApiAppState, ApiServerConfig, HttpTurnCounter};
use hub_assistant::AssistantService;
use hub_browser_host::{
    default_login_url, detect_available_browsers, download_chrome_for_testing,
    export_profiles_bundle_to_file, import_profiles_bundle, CftPlatform, DetectedBrowser,
    LimitStore, ManagedChromeHost, ManagedChromeHostConfig, ProfileFailoverCoordinator,
    ProfileMeta, ProfileStore,
};
use hub_cdp::{
    attach_in_memory_files, block_downloads, install_clipboard_salvage, read_salvaged_clipboard,
    CdpPageSession, CdpSessionConfig, FileAttachMode, GenerationNetworkTracker,
    HumanInteractionDriver, HumanInteractionProfileName, InMemoryFile, InsertTextOptions,
    VerifiedClickOutcome, VerifiedClickPolicy, VerifiedClickState,
};
use hub_codex_integration::{
    connect_codex_route, disconnect_codex_route, inspect_codex_integration, set_subagent_protocol,
    uninstall_codex_integration, ConnectCodexOptions, SubagentProtocol,
};
use hub_core::{
    ensure_private_dir, load_or_create_control_token, resolve_hub_home, BrowserSurfaceHost,
    BrowserWindowMode, HubConfig, ProviderId, SpeechTranscriptionProvider, SurfaceAcquireRequest,
    CONTROL_TOKEN_FILE_NAME,
};
use hub_protocol::{count_tokens, CodexPayloadNormalizer};
use hub_telegram::TelegramBridge;
use hub_turn_engine::{
    ModelCatalogStore, TelemetryStore, TurnClientType, TurnEngineConfig, TurnExecutionRequest,
    TurnOutcome, WebTurnEngine,
};
use serde::Serialize;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener as AsyncTcpListener;
use tokio::sync::watch;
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
    /// Khởi chạy HTTP/SSE Gateway (`hub-api`) phục vụ Codex CLI và Swagger UI.
    Serve {
        /// Địa chỉ IP bind (mặc định đọc từ config.json, thường là 127.0.0.1).
        #[arg(long)]
        host: Option<String>,
        /// Cổng HTTP bind (mặc định đọc từ config.json, thường là 17841).
        #[arg(long)]
        port: Option<u16>,
        /// Chạy Chrome ở chế độ Headed (hiện cửa sổ) để dễ gỡ lỗi trực tiếp.
        #[arg(long)]
        headed: bool,
    },
    /// Kiểm tra nhanh phiên Gemini thật (quét model, đọc limit hoặc gửi 1 prompt thử).
    GeminiCheck {
        /// Chỉ định profile_id cụ thể (mặc định chọn profile Gemini đầu tiên đang Active).
        #[arg(long)]
        profile: Option<String>,
        /// Quét danh sách model thực tế trên giao diện Gemini.
        #[arg(long)]
        refresh_models: bool,
        /// Kiểm tra hạn mức sử dụng tại gemini.google.com/usage.
        #[arg(long)]
        check_limits: bool,
        /// Gửi 1 prompt thử nghiệm qua Gemini Web.
        #[arg(long)]
        prompt: Option<String>,
        /// Hiện cửa sổ Chrome thật khi kiểm tra.
        #[arg(long)]
        headed: bool,
        /// Xuất kết quả dạng JSON.
        #[arg(long)]
        json: bool,
    },
    /// Thiết lập nhanh cấu hình & tích hợp Codex CLI 1 lệnh.
    Setup {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        replace_codex_route: bool,
        #[arg(long, default_value = "compatibility-v1")]
        subagent_protocol: String,
        #[arg(long)]
        json: bool,
    },
    /// Quản lý route openai_base_url trong ~/.codex/config.toml (kèm rollback journal).
    Route {
        #[command(subcommand)]
        action: RouteCommands,
    },
    /// Chuyển đổi chế độ subagents trong ~/.codex/config.toml.
    Subagents {
        /// `status`, `compatibility-v1` hoặc `native`.
        mode: String,
        #[arg(long)]
        json: bool,
    },
    /// Gỡ bỏ tích hợp Codex CLI và khôi phục nguyên trạng ~/.codex/config.toml.
    Uninstall {
        /// Xác nhận thực thi gỡ tích hợp.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Quản lý phiên đo hiệu năng benchmark (`start`, `stop`, `status`, `list`, `get`).
    Performance {
        #[command(subcommand)]
        action: PerformanceCommands,
    },
    /// Quản lý và vận hành Assistant & Telegram Bridge (`serve`, `setup`, `doctor`, `status`).
    Assistant {
        #[command(subcommand)]
        action: AssistantCommands,
    },
    /// Quản lý dịch vụ tự khởi động nền (`launchd` / `systemd --user` / Task Scheduler).
    Service {
        #[command(subcommand)]
        action: ServiceCommands,
    },
    /// Chạy MCP stdio server đi kèm (`schedule`, `assistant-telegram`, `telegram`, `media`).
    Mcp {
        /// `schedule`, `assistant-telegram`, `telegram` hoặc `media`.
        server: String,
    },
}

#[derive(Debug, Subcommand)]
enum ServiceCommands {
    Status {
        #[arg(long)]
        json: bool,
    },
    Install {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    Start {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    Restart {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    Stop {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    CancelTurns {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum AssistantCommands {
    Serve {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        headed: bool,
    },
    Setup {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        persona: Option<String>,
        #[arg(long)]
        full_access: bool,
        #[arg(long)]
        enable_codex_mcp: bool,
        #[arg(long)]
        json: bool,
    },
    Doctor {
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PerformanceCommands {
    Start {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Stop {
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
    List {
        #[arg(long)]
        json: bool,
    },
    Get {
        session_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum RouteCommands {
    Status {
        #[arg(long)]
        json: bool,
    },
    Connect {
        #[arg(long)]
        replace_codex_route: bool,
        #[arg(long, default_value = "compatibility-v1")]
        subagent_protocol: String,
        #[arg(long)]
        json: bool,
    },
    Disconnect {
        #[arg(long)]
        json: bool,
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
    /// Xuất các profile ra tệp `.codexprofiles` mã hóa AES-256-GCM.
    Export {
        output: PathBuf,
        /// Mật khẩu mã hóa (tối thiểu 4 ký tự).
        #[arg(long)]
        password: String,
        /// Lọc theo provider (tùy chọn).
        #[arg(long)]
        provider: Option<String>,
        /// Lọc theo profile_id (tùy chọn).
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Nhập các profile từ tệp `.codexprofiles` đã mã hóa.
    Import {
        input: PathBuf,
        /// Mật khẩu giải mã.
        #[arg(long)]
        password: String,
        /// Ghi đè profile trùng ID nếu đã tồn tại.
        #[arg(long)]
        overwrite: bool,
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
    /// Kiểm tra nhanh các trình duyệt Chromium khả dụng trên máy.
    Check {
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
        Commands::Serve { host, port, headed } => run_serve(host, port, headed).await,
        Commands::GeminiCheck {
            profile,
            refresh_models,
            check_limits,
            prompt,
            headed,
            json,
        } => run_gemini_check(profile, refresh_models, check_limits, prompt, headed, json).await,
        Commands::Setup {
            port,
            replace_codex_route,
            subagent_protocol,
            json,
        } => run_setup(port, replace_codex_route, &subagent_protocol, json),
        Commands::Route { action } => run_route(action),
        Commands::Subagents { mode, json } => run_subagents(&mode, json),
        Commands::Uninstall { yes, json } => run_uninstall(yes, json),
        Commands::Performance { action } => run_performance(action),
        Commands::Assistant { action } => run_assistant(action).await,
        Commands::Service { action } => run_service(action).await,
        Commands::Mcp { server } => {
            let hub_home = resolve_hub_home();
            mcp_stdio::run_mcp_stdio(&server, &hub_home).await
        }
    }
}

fn build_gemini_runtime(
    hub_home: &std::path::Path,
    hub_config: HubConfig,
    headed: bool,
) -> (Arc<ManagedChromeHost>, Arc<WebTurnEngine>) {
    let max_per_profile = hub_config.max_concurrent_turns_per_profile.clamp(1, 4);
    let effective_headed = headed || hub_config.show_browser_during_turns;
    let fresh_per_turn = hub_config.experimental_fresh_conversation_per_turn;
    let use_saved_chats = hub_config.use_saved_chats;
    let host = Arc::new(ManagedChromeHost::new(ManagedChromeHostConfig::new(
        hub_home, hub_config,
    )));
    let profiles = ProfileStore::new(hub_home);
    if !effective_headed {
        let _ = profiles.clear_all_prefer_headed();
    }
    let limits = LimitStore::new(hub_home);
    let failover = ProfileFailoverCoordinator::with_hub_home(hub_home, profiles, limits.clone());
    let engine = Arc::new(WebTurnEngine::new(
        host.clone(),
        failover,
        limits,
        ModelCatalogStore::new(hub_home),
        TelemetryStore::new(hub_home),
        TurnEngineConfig {
            window_mode: if effective_headed {
                BrowserWindowMode::Headed
            } else {
                BrowserWindowMode::HeadlessNew
            },
            max_concurrent_turns_per_profile: max_per_profile,
            fresh_conversation_per_turn: fresh_per_turn,
            use_saved_chats,
            ..TurnEngineConfig::default()
        },
    ));
    let gemini = Arc::new(GeminiAdapter::new());
    engine.register_text_provider(gemini.clone());
    engine.register_model_discovery(ProviderId::Gemini, gemini.clone());
    engine.register_usage_limit(ProviderId::Gemini, gemini.clone());
    engine.register_image_provider(ProviderId::Gemini, gemini);

    let chatgpt = Arc::new(ChatGptAdapter::new());
    engine.register_text_provider(chatgpt.clone());
    engine.register_model_discovery(ProviderId::ChatGpt, chatgpt.clone());
    engine.register_usage_limit(ProviderId::ChatGpt, chatgpt);

    let claude = Arc::new(ClaudeAdapter::new());
    engine.register_text_provider(claude.clone());
    engine.register_model_discovery(ProviderId::Claude, claude.clone());
    engine.register_usage_limit(ProviderId::Claude, claude);

    let ai_studio = Arc::new(AiStudioAdapter::new());
    engine.register_text_provider(ai_studio.clone());
    engine.register_model_discovery(ProviderId::AiStudio, ai_studio.clone());
    engine.register_speech_provider(ProviderId::AiStudio, ai_studio);

    let duck_ai = Arc::new(DuckAiAdapter::new());
    engine.register_text_provider(duck_ai.clone());
    engine.register_model_discovery(ProviderId::DuckAi, duck_ai);

    let m365 = Arc::new(M365CopilotAdapter::new());
    engine.register_text_provider(m365.clone());
    engine.register_model_discovery(ProviderId::M365Copilot, m365);
    (host, engine)
}

async fn run_serve(
    host_override: Option<String>,
    port_override: Option<u16>,
    headed: bool,
) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let config = HubConfig::load_or_default(&hub_home)?;
    let api_cfg = ApiServerConfig {
        host: host_override.unwrap_or_else(|| config.host.clone()),
        port: port_override.unwrap_or(config.port),
    };

    let stt_cfg = config.stt.clone();
    let tts_cfg = config.tts.clone();
    let low_resource_enabled = config.low_resource.enabled;
    let (chrome_host, engine) = build_gemini_runtime(&hub_home, config, headed);
    let _ = engine.catalog().sync_codex_catalog_file();
    let _ = hub_codex_integration::sync_codex_model_catalog_config(
        &hub_home,
        None,
        &format!("http://{}:{}/v1", api_cfg.host, api_cfg.port),
    );
    let gemini_profiles = chrome_host
        .profiles()
        .list_profiles(Some(ProviderId::Gemini))?
        .into_iter()
        .filter(|p| !p.disabled)
        .count();

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal_tx = shutdown_tx.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = signal_tx.send(true);
    });

    println!(
        "Codex Hub Gateway v{} đang chạy:",
        env!("CARGO_PKG_VERSION")
    );
    println!(
        "  API Endpoint   : http://{}:{}",
        api_cfg.host, api_cfg.port
    );
    println!(
        "  Swagger UI     : http://{}:{}{}",
        api_cfg.host,
        api_cfg.port,
        hub_api::ROUTE_SWAGGER_UI
    );
    println!(
        "  OpenAPI 3.0.3  : http://{}:{}{}",
        api_cfg.host,
        api_cfg.port,
        hub_api::ROUTE_OPENAPI_JSON
    );
    println!(
        "  Chế độ Chrome  : {}",
        if headed { "Headed" } else { "HeadlessNew" }
    );
    println!("  Profile Gemini : {gemini_profiles} đang hoạt động");
    if gemini_profiles == 0 {
        println!(
            "  Lưu ý: Chưa có profile Gemini nào. Chạy `codex-hub profiles login gemini main` trước khi gửi request."
        );
    }
    println!(
        "  Test Codex CLI : codex exec -c 'model_provider=\"codex-hub\"' -c 'model_providers.codex-hub.name=\"Codex Hub\"' -c 'model_providers.codex-hub.base_url=\"http://{}:{}/v1\"' -c 'model_providers.codex-hub.wire_api=\"responses\"' -m gemini/auto \"Xin chào\"",
        api_cfg.host, api_cfg.port
    );
    println!("Nhấn Ctrl+C hoặc gọi POST /admin/shutdown để tắt an toàn.");

    let assistant = Arc::new(AssistantService::new(&hub_home, engine.clone()));
    if let Err(err) = assistant.skills().sync_builtin_skills(false) {
        eprintln!("Cảnh báo: không thể đồng bộ built-in skills: {err}");
    }
    let stt = Arc::new(hub_stt::TinyAsrProvider::new(&hub_home, stt_cfg));
    stt.update_low_resource(low_resource_enabled);
    assistant.set_stt_provider(Some(stt.clone()));
    let tts: Arc<dyn hub_core::LocalTtsProvider> =
        Arc::new(hub_tts::VieNeuTtsProvider::new(&hub_home, tts_cfg.clone()));
    tts.update_config(tts_cfg, low_resource_enabled);
    assistant.set_tts_provider(Some(tts.clone()));
    let telegram = Arc::new(TelegramBridge::new(&hub_home, assistant.clone()));
    assistant.set_delivery_sink(Some(telegram.clone()));
    assistant.start_scheduler(Some(telegram.clone()));
    if let Ok(tg_cfg) = telegram.get_config() {
        if tg_cfg.enabled && !tg_cfg.bot_token.trim().is_empty() {
            if let Err(e) = telegram.start() {
                eprintln!("Cảnh báo: không thể tự khởi động Telegram Bridge: {e}");
            } else {
                println!("  Telegram Bridge: đang chạy in-process");
            }
        }
    }

    let control_token = load_or_create_control_token(&hub_home)?;
    println!(
        "  Admin Token    : {} (quyền 0600, dùng Bearer Auth cho /admin/*)",
        hub_home.join(CONTROL_TOKEN_FILE_NAME).display()
    );
    let reaper_chrome = chrome_host.clone();
    let reaper_stt = stt.clone();
    let reaper_tts = tts.clone();
    let mut reaper_shutdown = shutdown_rx.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let _ = reaper_chrome.reap_idle_processes().await;
                    let _ = reaper_stt.evict_idle_models().await;
                    let _ = reaper_tts.evict_idle().await;
                }
                res = reaper_shutdown.changed() => {
                    if res.is_err() || *reaper_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });
    let res = serve_api(
        &api_cfg,
        ApiAppState {
            hub_home,
            engine,
            assistant: assistant.clone(),
            telegram: telegram.clone(),
            stt,
            tts: Some(tts.clone()),
            chrome_host: Some(chrome_host.clone()),
            shutdown_tx: Some(shutdown_tx),
            control_token,
            http_turns: Arc::new(HttpTurnCounter::default()),
            started_at: std::time::Instant::now(),
        },
        shutdown_rx,
    )
    .await;
    assistant.stop_scheduler();

    telegram.stop();
    tts.shutdown().await;
    chrome_host.shutdown().await;
    res?;
    Ok(())
}

async fn run_gemini_check(
    profile: Option<String>,
    refresh_models: bool,
    check_limits: bool,
    prompt: Option<String>,
    headed: bool,
    as_json: bool,
) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let config = HubConfig::load_or_default(&hub_home)?;
    let (chrome_host, engine) = build_gemini_runtime(&hub_home, config, headed);

    let do_models = refresh_models || (!refresh_models && !check_limits && prompt.is_none());
    let mut report = serde_json::json!({
        "ok": true,
        "provider": "gemini",
        "profile": profile,
    });

    let run_res: anyhow::Result<()> = async {
        if do_models {
            let models = engine
                .refresh_models(ProviderId::Gemini, profile.as_deref())
                .await?;
            report["models"] = serde_json::to_value(&models)?;
        }
        if check_limits {
            let usage = engine
                .refresh_limits(ProviderId::Gemini, profile.as_deref())
                .await?;
            report["limits"] = serde_json::to_value(&usage)?;
        }
        if let Some(prompt_text) = prompt {
            let normalized = CodexPayloadNormalizer::normalize(&serde_json::json!({
                "model": "gemini/auto",
                "input": prompt_text
            }))?;
            let outcome = engine
                .execute_turn(
                    TurnExecutionRequest {
                        turn_id: format!("check_{}", Uuid::new_v4()),
                        normalized,
                        explicit_profile_id: profile.clone(),
                        reasoning_effort: None,
                        retain_surface: false,
                        raw_passthrough: true,
                        client_type: TurnClientType::Api,
                        project_root: None,
                    },
                    None,
                )
                .await?;
            match outcome {
                TurnOutcome::FinalAnswer {
                    profile_id,
                    content,
                    extraction_source,
                    breakdown,
                    ..
                } => {
                    report["promptResult"] = serde_json::json!({
                        "profileId": profile_id,
                        "extractionSource": extraction_source,
                        "totalTurnMs": breakdown.total_turn_ms,
                        "content": content,
                    });
                }
                TurnOutcome::ToolCalls { calls, .. } => {
                    report["promptResult"] = serde_json::json!({
                        "toolCalls": calls,
                    });
                }
            }
        }
        Ok(())
    }
    .await;

    chrome_host.shutdown().await;
    if let Err(err) = run_res {
        if as_json {
            report["ok"] = serde_json::json!(false);
            report["error"] = serde_json::json!(err.to_string());
            println!("{}", serde_json::to_string_pretty(&report)?);
            std::process::exit(1);
        }
        return Err(err);
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Gemini Check: OK");
        if let Some(models) = report.get("models").and_then(|v| v.as_array()) {
            println!("  Model khám phá ({}):", models.len());
            for m in models {
                println!(
                    "    - gemini/{} | {}",
                    m["slug"].as_str().unwrap_or("?"),
                    m["displayName"].as_str().unwrap_or("?")
                );
            }
        }
        if let Some(lim) = report.get("limits") {
            println!(
                "  Hạn mức: {} | exhausted={} | {}",
                lim["planName"].as_str().unwrap_or("unknown"),
                lim["exhausted"],
                lim["summary"].as_str().unwrap_or("")
            );
        }
        if let Some(pr) = report.get("promptResult") {
            println!(
                "  Phản hồi ({}, {}ms): {}",
                pr["extractionSource"].as_str().unwrap_or("?"),
                pr["totalTurnMs"].as_u64().unwrap_or(0),
                pr["content"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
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
    println!("Adapters (6)  :");
    println!(
        "  - {} ({}) [text, discovery, limits, image]",
        ProviderId::Gemini.display_name(),
        adapter_gemini::GEMINI_DEFAULT_AUTO_MODEL
    );
    println!(
        "  - {} ({}) [text, discovery, limits]",
        ProviderId::ChatGpt.display_name(),
        adapter_chatgpt::CHATGPT_DEFAULT_AUTO_MODEL
    );
    println!(
        "  - {} ({}) [text, discovery, limits]",
        ProviderId::Claude.display_name(),
        adapter_claude::CLAUDE_DEFAULT_AUTO_MODEL
    );
    println!(
        "  - {} ({}) [text, discovery, parallel-tts]",
        ProviderId::AiStudio.display_name(),
        adapter_ai_studio::AI_STUDIO_DEFAULT_AUTO_MODEL
    );
    println!(
        "  - {} ({}) [text, discovery]",
        ProviderId::DuckAi.display_name(),
        adapter_duck_ai::DUCK_AI_DEFAULT_AUTO_MODEL
    );
    println!(
        "  - {} ({}) [text, discovery]",
        ProviderId::M365Copilot.display_name(),
        adapter_m365::M365_DEFAULT_AUTO_MODEL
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
            if removed {
                let _ = LimitStore::new(&hub_home).delete_record(prov, &profile_id);
                let _ = hub_turn_engine::ModelCatalogStore::new(&hub_home)
                    .remove_profile(prov, &profile_id);
            }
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
        ProfileCommands::Export {
            output,
            password,
            provider,
            profile,
            json,
        } => {
            let filter_prov = match provider {
                Some(raw) => Some(parse_provider_arg(&raw)?),
                None => None,
            };
            let (profile_count, file_count, byte_len) = export_profiles_bundle_to_file(
                &hub_home,
                &output,
                filter_prov,
                profile.as_deref(),
                &password,
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "output": output,
                        "profileCount": profile_count,
                        "fileCount": file_count,
                        "bytes": byte_len,
                    }))?
                );
            } else {
                println!(
                    "Đã xuất {profile_count} profile ({file_count} tệp, {byte_len} bytes) ra '{}'.",
                    output.display()
                );
            }
            Ok(())
        }
        ProfileCommands::Import {
            input,
            password,
            overwrite,
            json,
        } => {
            let raw = std::fs::read(&input)?;
            let summary = import_profiles_bundle(&hub_home, &raw, &password, overwrite)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&summary)?);
            } else {
                println!(
                    "Đã nhập {} profile ({} bỏ qua, {} tệp).",
                    summary.imported_profiles.len(),
                    summary.skipped_profiles.len(),
                    summary.files_written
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
        BrowserCommands::Check { json } => {
            let hub_home = resolve_hub_home();
            let browsers = detect_available_browsers(&hub_home);
            if json {
                println!("{}", serde_json::to_string_pretty(&browsers)?);
            } else if browsers.is_empty() {
                println!(
                    "Chưa tìm thấy Chrome/Edge/Brave/Chromium. Chạy `codex-hub browser install`."
                );
            } else {
                for b in &browsers {
                    println!(
                        "  - {} ({}) : {}",
                        b.display_name,
                        b.version.as_deref().unwrap_or("unknown"),
                        b.executable_path.display()
                    );
                }
            }
            Ok(())
        }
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

fn run_setup(
    port: Option<u16>,
    replace_codex_route: bool,
    subagent_protocol_raw: &str,
    as_json: bool,
) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let mut cfg = HubConfig::load_or_default(&hub_home)?;
    if let Some(p) = port {
        cfg.port = p;
        cfg.save(&hub_home)?;
    }
    let _ = load_or_create_control_token(&hub_home)?;
    let protocol = SubagentProtocol::parse(subagent_protocol_raw)
        .with_context(|| format!("subagent-protocol '{subagent_protocol_raw}' không hợp lệ"))?;
    let base_url = format!("http://{}:{}/v1", cfg.host, cfg.port);
    let status = connect_codex_route(
        &hub_home,
        None,
        ConnectCodexOptions {
            base_url,
            replace_existing_route: replace_codex_route,
            subagent_protocol: protocol,
            runtime_binary_for_hook: std::env::current_exe().ok(),
        },
    )?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!("Đã thiết lập Codex Hub và kết nối Codex CLI:");
        println!("  Config Codex : {}", status.config_path);
        println!("  Base URL     : {}", status.expected_base_url);
        println!("  Subagents    : {}", status.subagent_protocol.as_str());
    }
    Ok(())
}

fn run_route(action: RouteCommands) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let cfg = HubConfig::load_or_default(&hub_home)?;
    let base_url = format!("http://{}:{}/v1", cfg.host, cfg.port);

    match action {
        RouteCommands::Status { json } => {
            let status = inspect_codex_integration(&hub_home, None, &base_url)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "Trạng thái   : {}",
                    if status.connected {
                        "Connected"
                    } else {
                        "Disconnected"
                    }
                );
                println!("Config Codex : {}", status.config_path);
                println!(
                    "Current URL  : {}",
                    status.current_base_url.as_deref().unwrap_or("(mặc định)")
                );
                println!("Expected URL : {}", status.expected_base_url);
                println!("Subagents    : {}", status.subagent_protocol.as_str());
            }
            Ok(())
        }
        RouteCommands::Connect {
            replace_codex_route,
            subagent_protocol,
            json,
        } => {
            let protocol = SubagentProtocol::parse(&subagent_protocol)
                .with_context(|| format!("subagent-protocol '{subagent_protocol}' không hợp lệ"))?;
            let status = connect_codex_route(
                &hub_home,
                None,
                ConnectCodexOptions {
                    base_url,
                    replace_existing_route: replace_codex_route,
                    subagent_protocol: protocol,
                    runtime_binary_for_hook: std::env::current_exe().ok(),
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "Đã gắn route {} vào {}.",
                    status.expected_base_url, status.config_path
                );
            }
            Ok(())
        }
        RouteCommands::Disconnect { json } => {
            let disconnected = disconnect_codex_route(&hub_home, None)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "disconnected": disconnected,
                    }))?
                );
            } else if disconnected {
                println!("Đã gỡ route và khôi phục nguyên trạng config.toml.");
            } else {
                println!("Không có route được quản lý nào đang hoạt động.");
            }
            Ok(())
        }
    }
}

fn run_subagents(mode: &str, as_json: bool) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let cfg = HubConfig::load_or_default(&hub_home)?;
    let base_url = format!("http://{}:{}/v1", cfg.host, cfg.port);

    if mode.eq_ignore_ascii_case("status") {
        let status = inspect_codex_integration(&hub_home, None, &base_url)?;
        if as_json {
            println!("{}", serde_json::to_string_pretty(&status)?);
        } else {
            println!("Subagents mode: {}", status.subagent_protocol.as_str());
        }
        return Ok(());
    }

    let protocol = SubagentProtocol::parse(mode).with_context(|| {
        format!("Mode '{mode}' không hợp lệ (dùng status, compatibility-v1 hoặc native)")
    })?;
    let status = set_subagent_protocol(&hub_home, None, protocol, &base_url)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!(
            "Đã chuyển chế độ subagents sang '{}' tại {}.",
            status.subagent_protocol.as_str(),
            status.config_path
        );
    }
    Ok(())
}

fn run_uninstall(yes: bool, as_json: bool) -> anyhow::Result<()> {
    if !yes {
        bail!("Vui lòng truyền cờ `--yes` để xác nhận gỡ bỏ tích hợp Codex CLI.");
    }
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let report = uninstall_codex_integration(&hub_home, None)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Đã gỡ tích hợp Codex CLI tại {} (disconnected={}, journal_removed={}).",
            report.config_path, report.disconnected, report.journal_removed
        );
    }
    Ok(())
}

fn run_performance(action: PerformanceCommands) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;
    let store = TelemetryStore::new(&hub_home);

    match action {
        PerformanceCommands::Start { name, json } => {
            let session = store.start_performance_session(name.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&session)?);
            } else {
                println!(
                    "Đã bắt đầu performance session '{}' (id={}).",
                    session.name, session.id
                );
            }
        }
        PerformanceCommands::Stop { json } => {
            let stopped = store.stop_performance_session()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&stopped)?);
            } else if let Some(s) = stopped {
                println!(
                    "Đã dừng session '{}' (id={}, {} turn, avgTotal={}ms).",
                    s.name, s.id, s.turn_count, s.avg_total_turn_ms
                );
            } else {
                println!("Không có performance session nào đang chạy.");
            }
        }
        PerformanceCommands::Status { json } => {
            let active = store.performance_session_status()?;
            if json {
                let sample = hub_turn_engine::sample_system_resources(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                );
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "activeSession": active,
                        "currentSample": sample,
                    }))?
                );
            } else if let Some(s) = active {
                println!(
                    "Đang ghi session '{}' (id={}, {} turn).",
                    s.name, s.id, s.turn_count
                );
            } else {
                println!("Chưa có performance session nào đang chạy.");
            }
        }
        PerformanceCommands::List { json } => {
            let sessions = store.list_performance_sessions()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&sessions)?);
            } else if sessions.is_empty() {
                println!("Chưa có performance session nào.");
            } else {
                for s in sessions {
                    println!(
                        "{} | {} | active={} | turns={} | avgTotal={}ms",
                        s.id, s.name, s.active, s.turn_count, s.avg_total_turn_ms
                    );
                }
            }
        }
        PerformanceCommands::Get { session_id, json } => {
            let Some(s) = store.get_performance_session(&session_id)? else {
                bail!("Không tìm thấy performance session '{session_id}'.");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                println!(
                    "Session '{}' (id={})\n  Active   : {}\n  Turns    : {}\n  AvgTotal : {}ms\n  AvgAcq   : {}ms\n  AvgCDP   : {}ms\n  AvgPick  : {}ms\n  AvgSubm  : {}ms",
                    s.name,
                    s.id,
                    s.active,
                    s.turn_count,
                    s.avg_total_turn_ms,
                    s.avg_acquire_ms,
                    s.avg_cdp_connect_ms,
                    s.avg_model_select_ms,
                    s.avg_time_to_submit_ms
                );
            }
        }
    }
    Ok(())
}

async fn run_assistant(action: AssistantCommands) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    ensure_private_dir(&hub_home)?;

    match action {
        AssistantCommands::Serve { host, port, headed } => run_serve(host, port, headed).await,
        AssistantCommands::Setup {
            model,
            persona,
            full_access,
            enable_codex_mcp,
            json,
        } => {
            let mut cfg = hub_assistant::AssistantConfig::load_or_default(&hub_home)?;
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                cfg.default_model = m;
            }
            if let Some(p) = persona {
                cfg.persona_prompt = if p.trim().is_empty() { None } else { Some(p) };
            }
            cfg.security_full_access = full_access;
            cfg.codex_mcp_enabled = enable_codex_mcp;
            cfg.enabled = true;
            cfg.save(&hub_home)?;
            let skills_mgr = hub_assistant::SkillsManager::new(&hub_home);
            let synced = skills_mgr.sync_bundled_skills(false)?;
            let payload = serde_json::json!({
                "ok": true,
                "config": cfg,
                "syncedSkills": synced,
            });
            if json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Đã thiết lập Assistant (model={}, fullAccess={}, syncedSkills={}).",
                    cfg.default_model,
                    cfg.security_full_access,
                    synced.len()
                );
            }
            Ok(())
        }
        AssistantCommands::Status { json } => {
            let asst = hub_assistant::AssistantConfig::load_or_default(&hub_home)?;
            let tg = hub_telegram::TelegramConfig::load_or_default(&hub_home)?;
            let pers = hub_assistant::PersonalizationStore::new(&hub_home).load()?;
            let skills = hub_assistant::SkillsManager::new(&hub_home).scan_skills()?;
            let payload = serde_json::json!({
                "assistant": asst,
                "telegram": {
                    "enabled": tg.enabled,
                    "hasBotToken": !tg.bot_token.trim().is_empty(),
                    "allowedChatIds": tg.allowed_chat_ids,
                    "defaultModel": tg.default_model,
                },
                "personalization": {
                    "userName": pers.user_name,
                    "preferredLanguage": pers.preferred_language,
                    "memoryEnabled": pers.memory_enabled,
                },
                "skillsCount": skills.skills.len(),
            });
            if json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Assistant: enabled={} model={} codexMcp={} fullAccess={}\nTelegram : enabled={} hasToken={} allowedChats={:?}\nSkills   : {}",
                    asst.enabled,
                    asst.default_model,
                    asst.codex_mcp_enabled,
                    asst.security_full_access,
                    tg.enabled,
                    !tg.bot_token.trim().is_empty(),
                    tg.allowed_chat_ids,
                    skills.skills.len()
                );
            }
            Ok(())
        }
        AssistantCommands::Doctor { json } => {
            let asst_exists = hub_assistant::AssistantConfig::file_path(&hub_home).is_file();
            let tg = hub_telegram::TelegramConfig::load_or_default(&hub_home)?;
            let pers_exists = hub_assistant::PersonalizationStore::new(&hub_home)
                .path()
                .is_file();
            let skills = hub_assistant::SkillsManager::new(&hub_home).scan_skills()?;
            let profiles = ProfileStore::new(&hub_home).list_profiles(None)?;
            let mut warnings = Vec::new();
            if profiles.is_empty() {
                warnings.push("Chưa có profile trình duyệt nào khả dụng.".to_string());
            }
            if tg.enabled && tg.bot_token.trim().is_empty() {
                warnings.push("Telegram đang bật nhưng chưa cấu hình bot_token.".to_string());
            }
            let payload = serde_json::json!({
                "ok": warnings.is_empty(),
                "assistantConfigPresent": asst_exists,
                "personalizationConfigPresent": pers_exists,
                "telegramHasToken": !tg.bot_token.trim().is_empty(),
                "skillsCount": skills.skills.len(),
                "profileCount": profiles.len(),
                "warnings": warnings,
            });
            if json {
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Assistant Doctor: ok={} profiles={} skills={} warnings={}",
                    warnings.is_empty(),
                    profiles.len(),
                    skills.skills.len(),
                    warnings.len()
                );
                for w in &warnings {
                    println!("  - [Cảnh báo] {w}");
                }
            }
            Ok(())
        }
    }
}

async fn run_service(action: ServiceCommands) -> anyhow::Result<()> {
    let hub_home = resolve_hub_home();
    let cfg = HubConfig::load_or_default(&hub_home).unwrap_or_default();
    match action {
        ServiceCommands::Status { json } => {
            let opts =
                hub_core::ServiceOptions::for_current_os(hub_home, cfg.host, cfg.port, false);
            let st = hub_core::service_status(&opts);
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "Service [{}]: installed={} running={} file={}",
                    st.platform, st.installed, st.running, st.service_file
                );
                println!("  {}", st.detail);
            }
            Ok(())
        }
        ServiceCommands::Install {
            host,
            port,
            dry_run,
            json,
        } => {
            let opts = hub_core::ServiceOptions::for_current_os(
                hub_home,
                host.unwrap_or(cfg.host),
                port.unwrap_or(cfg.port),
                dry_run,
            );
            let res = hub_core::service_install(&opts)?;
            print_service_action(&res, json)
        }
        ServiceCommands::Start { dry_run, json } => {
            let opts =
                hub_core::ServiceOptions::for_current_os(hub_home, cfg.host, cfg.port, dry_run);
            let res = hub_core::service_start(&opts)?;
            print_service_action(&res, json)
        }
        ServiceCommands::Restart { dry_run, json } => {
            let opts =
                hub_core::ServiceOptions::for_current_os(hub_home, cfg.host, cfg.port, dry_run);
            let res = hub_core::service_restart(&opts)?;
            print_service_action(&res, json)
        }
        ServiceCommands::Stop { dry_run, json } => {
            let opts =
                hub_core::ServiceOptions::for_current_os(hub_home, cfg.host, cfg.port, dry_run);
            let res = hub_core::service_stop(&opts)?;
            print_service_action(&res, json)
        }
        ServiceCommands::CancelTurns { json } => {
            let token = load_or_create_control_token(&hub_home)?;
            let url = format!("http://{}:{}/admin/cancel-turns", cfg.host, cfg.port);
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?;
            let resp = client
                .post(&url)
                .bearer_auth(token)
                .send()
                .await
                .with_context(|| format!("Không gọi được {url}"))?;
            let status = resp.status();
            let body = resp.json::<serde_json::Value>().await.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&body)?);
            } else if status.is_success() {
                println!(
                    "Đã gửi yêu cầu hủy toàn bộ lượt đang chạy: {}",
                    body.get("message").and_then(|v| v.as_str()).unwrap_or("ok")
                );
            } else {
                bail!("Gateway trả HTTP {status}: {body}");
            }
            Ok(())
        }
    }
}

fn print_service_action(res: &hub_core::ServiceActionResult, json: bool) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(res)?);
    } else {
        println!("[{}] {} — {}", res.platform, res.action, res.message);
        println!("  file: {}", res.service_file);
        println!("  cmd:  {}", res.command_preview);
    }
    Ok(())
}
