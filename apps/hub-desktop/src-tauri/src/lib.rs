//! Tauri v2 Control Center cho `codex-hub-rs` — chạy gateway, `TauriWebviewHost` & `ManagedChromeHost` in-process.
//! Khi đóng cửa sổ chính xuống System Tray, hủy cửa sổ WebView chính để giải phóng RAM WebKit helper
//! trong khi giữ nguyên Axum Gateway, `HybridDesktopHost` và `TelegramBridge` hoạt động 100%.

mod webview_host;

use adapter_ai_studio::AiStudioAdapter;
use adapter_chatgpt::ChatGptAdapter;
use adapter_claude::ClaudeAdapter;
use adapter_duck_ai::DuckAiAdapter;
use adapter_gemini::GeminiAdapter;
use adapter_m365::M365CopilotAdapter;
use hub_api::{serve_api_with_listener, ApiAppState, ApiServerConfig, HttpTurnCounter};
use hub_assistant::AssistantService;
use hub_browser_host::{
    LimitStore, ManagedBrowserController, ManagedChromeHost, ManagedChromeHostConfig,
    ProfileFailoverCoordinator, ProfileStore,
};
use hub_core::{
    ensure_private_dir, load_or_create_control_token, resolve_hub_home, BrowserWindowMode,
    HubConfig, ProviderId,
};
use hub_telegram::TelegramBridge;
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::watch;
use webview_host::{HybridDesktopHost, TauriWebviewHost};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayInfo {
    pub base_url: String,
    pub port: u16,
    pub hub_home: String,
    pub control_token: String,
    pub startup_error: Option<String>,
}

struct DesktopRuntimeState {
    info: GatewayInfo,
    startup_error: Arc<std::sync::Mutex<Option<String>>>,
    browser_host: Arc<dyn ManagedBrowserController>,
    telegram: Arc<TelegramBridge>,
    shutdown_tx: watch::Sender<bool>,
    quit_requested: Arc<AtomicBool>,
}

#[tauri::command]
fn get_gateway_info(state: State<'_, DesktopRuntimeState>) -> GatewayInfo {
    let mut info = state.info.clone();
    info.startup_error = state.startup_error.lock().ok().and_then(|g| g.clone());
    info
}

#[tauri::command]
async fn pick_project_folder() -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("osascript")
                .args([
                    "-e",
                    r#"POSIX path of (choose folder with prompt "Chọn thư mục Project")"#,
                ])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại Finder: {e}"))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let normalized = if raw.len() > 1 {
                    raw.trim_end_matches('/').to_string()
                } else {
                    raw
                };
                if normalized.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(normalized));
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("canceled") {
                return Ok(None);
            }
            Err(format!("Không thể chọn thư mục: {}", stderr.trim()))
        }
        #[cfg(target_os = "windows")]
        {
            let script = concat!(
                "Add-Type -AssemblyName System.Windows.Forms; ",
                "$d = New-Object System.Windows.Forms.FolderBrowserDialog; ",
                "$d.Description = 'Chọn thư mục Project'; ",
                "if ($d.ShowDialog() -eq 'OK') { Write-Output $d.SelectedPath }"
            );
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", script])
                .output()
                .map_err(|e| format!("Không thể mở hộp thoại chọn thư mục: {e}"))?;
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return Ok((!path.is_empty()).then_some(path));
            }
            Ok(None)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let try_zenity = std::process::Command::new("zenity")
                .args([
                    "--file-selection",
                    "--directory",
                    "--title=Chọn thư mục Project",
                ])
                .output();
            if let Ok(output) = try_zenity {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then_some(path));
                }
                if output.status.code() == Some(1) {
                    return Ok(None);
                }
            }
            let try_kdialog = std::process::Command::new("kdialog")
                .args([
                    "--getexistingdirectory",
                    ".",
                    "--title",
                    "Chọn thư mục Project",
                ])
                .output();
            if let Ok(output) = try_kdialog {
                if output.status.success() {
                    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    return Ok((!path.is_empty()).then_some(path));
                }
                return Ok(None);
            }
            Err("Không tìm thấy hộp thoại chọn thư mục hệ thống (zenity/kdialog).".to_string())
        }
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ chọn thư mục: {e}"))?
}

fn configure_main_window_chrome(win: &tauri::WebviewWindow) {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win.set_decorations(false);
        let _ = win.set_shadow(true);
    }
    #[cfg(target_os = "macos")]
    let _ = win;
}

fn open_or_recreate_main_window(app_handle: &tauri::AppHandle) {
    if let Some(win) = app_handle.get_webview_window("main") {
        configure_main_window_chrome(&win);
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }
    let built = match app_handle.config().app.windows.first() {
        Some(cfg) => WebviewWindowBuilder::from_config(app_handle, cfg).and_then(|b| b.build()),
        None => {
            let builder =
                WebviewWindowBuilder::new(app_handle, "main", WebviewUrl::App("index.html".into()))
                    .title("Codex Hub")
                    .inner_size(1240.0, 820.0)
                    .min_inner_size(960.0, 640.0);
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true);
            #[cfg(not(target_os = "macos"))]
            let builder = builder.decorations(false).shadow(true);
            builder.build()
        }
    };
    if let Ok(win) = built {
        configure_main_window_chrome(&win);
        let _ = win.show();
        let _ = win.set_focus();
    }
}

pub fn run() {
    let hub_home = resolve_hub_home();
    let _ = ensure_private_dir(&hub_home);
    let config = HubConfig::load_or_default(&hub_home).unwrap_or_default();
    let control_token = load_or_create_control_token(&hub_home).unwrap_or_default();
    let api_cfg = ApiServerConfig {
        host: config.host.clone(),
        port: config.port,
    };

    let webview_host = Arc::new(TauriWebviewHost::new(
        &hub_home,
        config.low_resource.clone(),
    ));
    let chrome_host = Arc::new(ManagedChromeHost::new(ManagedChromeHostConfig::new(
        &hub_home,
        config.clone(),
    )));
    let hybrid_host = Arc::new(HybridDesktopHost::new(
        webview_host.clone(),
        chrome_host.clone(),
        config.browser_engine,
    ));
    let controller: Arc<dyn ManagedBrowserController> = hybrid_host.clone();
    let initial_engine_mode = config.browser_engine;

    let profiles = ProfileStore::new(&hub_home);
    let limits = LimitStore::new(&hub_home);
    let failover = ProfileFailoverCoordinator::with_hub_home(&hub_home, profiles, limits.clone());
    let engine = Arc::new(WebTurnEngine::new(
        hybrid_host.clone(),
        failover,
        limits,
        ModelCatalogStore::new(&hub_home),
        TelemetryStore::new(&hub_home),
        TurnEngineConfig {
            window_mode: if config.show_browser_during_turns {
                BrowserWindowMode::Headed
            } else {
                BrowserWindowMode::HeadlessNew
            },
            max_concurrent_turns_per_profile: config.max_concurrent_turns_per_profile.clamp(1, 4),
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

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let info = GatewayInfo {
        base_url: format!("http://{}:{}", api_cfg.host, api_cfg.port),
        port: api_cfg.port,
        hub_home: hub_home.display().to_string(),
        control_token: control_token.clone(),
        startup_error: None,
    };
    let startup_error = Arc::new(std::sync::Mutex::new(None::<String>));

    let assistant = Arc::new(AssistantService::new(&hub_home, engine.clone()));
    let telegram = Arc::new(TelegramBridge::new(&hub_home, assistant.clone()));

    let app_state = ApiAppState {
        hub_home: hub_home.clone(),
        engine,
        assistant,
        telegram: telegram.clone(),
        chrome_host: Some(controller.clone()),
        shutdown_tx: Some(shutdown_tx.clone()),
        control_token,
        http_turns: Arc::new(HttpTurnCounter::default()),
        started_at: std::time::Instant::now(),
    };

    let quit_requested = Arc::new(AtomicBool::new(false));
    let server_shutdown_tx = shutdown_tx.clone();
    let runtime_state = DesktopRuntimeState {
        info,
        startup_error: startup_error.clone(),
        browser_host: controller.clone(),
        telegram: telegram.clone(),
        shutdown_tx,
        quit_requested: quit_requested.clone(),
    };

    let server_host = controller;
    let server_wv = webview_host;
    let server_chrome = chrome_host;
    let server_tg = telegram;
    let server_quit = quit_requested;
    let server_err = startup_error;
    let mut server_slot = Some((
        api_cfg,
        app_state,
        server_shutdown_tx,
        shutdown_rx,
        server_host,
        server_wv,
        server_chrome,
        server_tg,
        initial_engine_mode,
    ));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(runtime_state)
        .invoke_handler(tauri::generate_handler![get_gateway_info, pick_project_folder])
        .setup(move |app| {
            if let Some((
                api_cfg,
                app_state,
                server_shutdown_tx,
                shutdown_rx,
                server_host,
                server_wv,
                server_chrome,
                server_tg,
                initial_engine_mode,
            )) = server_slot.take()
            {
                // Gắn AppHandle vào TauriWebviewHost trước khi mở HTTP listener để mọi request dùng được ngay.
                server_wv.attach_app_handle(app.handle().clone());
                if let Some(main_win) = app.get_webview_window("main") {
                    configure_main_window_chrome(&main_win);
                }

                let handle_for_exit = app.handle().clone();
                let quit_for_exit = server_quit.clone();
                let err_store = server_err.clone();
                std::thread::spawn(move || {
                    let Ok(rt) = tokio::runtime::Runtime::new() else {
                        return;
                    };
                    let handle_for_emit = handle_for_exit.clone();
                    let rx_check = shutdown_rx.clone();
                    let mut reaper_shutdown = shutdown_rx.clone();
                    let host = api_cfg.host.clone();
                    let port = api_cfg.port;
                    rt.block_on(async move {
                        let ctrl_c_tx = server_shutdown_tx;
                        tokio::spawn(async move {
                            if tokio::signal::ctrl_c().await.is_ok() {
                                let _ = ctrl_c_tx.send(true);
                            }
                        });
                        let bind_addr = format!("{host}:{port}");
                        let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
                            Ok(l) => l,
                            Err(err) => {
                                let lower = err.to_string().to_ascii_lowercase();
                                let msg = if lower.contains("address already in use")
                                    || lower.contains("in use")
                                    || lower.contains("eaddrinuse")
                                {
                                    format!(
                                        "Cổng {port} đang bị tiến trình khác chiếm (ví dụ bản Electron cũ hoặc một phiên Codex Hub khác). Hãy tắt tiến trình đang dùng cổng {port} hoặc đổi cổng trong ~/.codex-hub/config.json."
                                    )
                                } else {
                                    format!("Không khởi chạy được Gateway cục bộ trên {bind_addr}: {err}")
                                };
                                eprintln!("[codex-hub-desktop] {msg}");
                                if let Ok(mut guard) = err_store.lock() {
                                    *guard = Some(msg.clone());
                                }
                                let _ = handle_for_emit.emit("gateway-startup-error", msg);
                                server_host.shutdown().await;
                                return;
                            }
                        };

                        let _ = app_state.engine.catalog().sync_codex_catalog_file();
                        let _ = hub_codex_integration::sync_codex_model_catalog_config(
                            &app_state.hub_home,
                            None,
                            &format!("http://{host}:{port}/v1"),
                        );

                        // Dọn nền các tiến trình Chrome mồ côi của những provider đang chạy Native WebView.
                        let startup_chrome = server_chrome.clone();
                        tokio::spawn(async move {
                            startup_chrome
                                .cleanup_chrome_for_engine(initial_engine_mode)
                                .await;
                        });

                        // Thu hồi định kỳ các tab Native WebView ẩn đã idle quá TTL.
                        let reaper_wv = server_wv.clone();
                        tokio::spawn(async move {
                            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
                            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            ticker.tick().await;
                            loop {
                                tokio::select! {
                                    _ = ticker.tick() => {
                                        let _ = reaper_wv.reap_idle_surfaces().await;
                                    }
                                    res = reaper_shutdown.changed() => {
                                        if res.is_err() || *reaper_shutdown.borrow() {
                                            break;
                                        }
                                    }
                                }
                            }
                        });

                        let scheduler_asst = app_state.assistant.clone();
                        scheduler_asst.set_delivery_sink(Some(server_tg.clone()));
                        scheduler_asst.start_scheduler(Some(server_tg.clone()));
                        if let Ok(tg_cfg) = server_tg.get_config() {
                            if tg_cfg.enabled && !tg_cfg.bot_token.trim().is_empty() {
                                if let Err(err) = server_tg.start() {
                                    eprintln!("[codex-hub-desktop] Không khởi chạy được TelegramBridge: {err}");
                                }
                            }
                        }
                        if let Err(err) =
                            serve_api_with_listener(listener, app_state, shutdown_rx).await
                        {
                            let msg = format!(
                                "Gateway cục bộ trên {bind_addr} gặp lỗi runtime: {err}"
                            );
                            eprintln!("[codex-hub-desktop] {msg}");
                            if let Ok(mut guard) = err_store.lock() {
                                *guard = Some(msg.clone());
                            }
                            let _ = handle_for_emit.emit("gateway-startup-error", msg);
                        }
                        scheduler_asst.stop_scheduler();
                        server_tg.stop();
                        server_host.shutdown().await;
                    });
                    if *rx_check.borrow() {
                        quit_for_exit.store(true, Ordering::Release);
                        handle_for_exit.exit(0);
                    }
                });
            }

            let open_item = MenuItem::with_id(app, "open", "Mở Codex Hub", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Thoát an toàn", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("Codex Hub — Running")
                .on_menu_event(|app_handle, event| match event.id().as_ref() {
                    "open" => open_or_recreate_main_window(app_handle),
                    "quit" => {
                        if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                            st.quit_requested.store(true, Ordering::Release);
                            st.telegram.stop();
                            let _ = st.shutdown_tx.send(true);
                            let bh = st.browser_host.clone();
                            let _ =
                                tokio::runtime::Runtime::new().map(|rt| rt.block_on(bh.shutdown()));
                        }
                        app_handle.exit(0);
                    }
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            let _ = tray.build(app)?;
            Ok(())
        })
        // Không prevent_close ở WindowEvent để WKWebView cửa sổ chính tự destroy, giải phóng RAM WebKit helpers.
        .build(tauri::generate_context!());

    if let Ok(built) = app {
        built.run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let should_quit = app_handle
                    .try_state::<DesktopRuntimeState>()
                    .map(|st| st.quit_requested.load(Ordering::Acquire))
                    .unwrap_or(true);
                if !should_quit {
                    api.prevent_exit();
                } else if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                    st.telegram.stop();
                    let _ = st.shutdown_tx.send(true);
                    let bh = st.browser_host.clone();
                    let _ = tokio::runtime::Runtime::new().map(|rt| rt.block_on(bh.shutdown()));
                }
            }
        });
    }
}
