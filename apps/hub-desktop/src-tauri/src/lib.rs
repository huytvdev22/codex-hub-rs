//! Tauri v2 Control Center cho `codex-hub-rs` — chạy gateway & `ManagedChromeHost` in-process.

use adapter_ai_studio::AiStudioAdapter;
use adapter_chatgpt::ChatGptAdapter;
use adapter_claude::ClaudeAdapter;
use adapter_duck_ai::DuckAiAdapter;
use adapter_gemini::GeminiAdapter;
use adapter_m365::M365CopilotAdapter;
use hub_api::{serve_api, ApiAppState, ApiServerConfig};
use hub_assistant::AssistantService;
use hub_browser_host::{
    FailoverSettings, LimitStore, ManagedChromeHost, ManagedChromeHostConfig,
    ProfileFailoverCoordinator, ProfileStore,
};
use hub_core::{ensure_private_dir, resolve_hub_home, BrowserWindowMode, HubConfig, ProviderId};
use hub_telegram::TelegramBridge;
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
use serde::Serialize;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, State, WindowEvent};
use tokio::sync::watch;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayInfo {
    pub base_url: String,
    pub port: u16,
    pub hub_home: String,
}

struct DesktopRuntimeState {
    info: GatewayInfo,
    chrome_host: Arc<ManagedChromeHost>,
    telegram: Arc<TelegramBridge>,
    shutdown_tx: watch::Sender<bool>,
}

#[tauri::command]
fn get_gateway_info(state: State<'_, DesktopRuntimeState>) -> GatewayInfo {
    state.info.clone()
}

pub fn run() {
    let hub_home = resolve_hub_home();
    let _ = ensure_private_dir(&hub_home);
    let config = HubConfig::load_or_default(&hub_home).unwrap_or_default();
    let api_cfg = ApiServerConfig {
        host: config.host.clone(),
        port: config.port,
    };

    let chrome_host = Arc::new(ManagedChromeHost::new(ManagedChromeHostConfig::new(
        &hub_home,
        config.clone(),
    )));
    let profiles = ProfileStore::new(&hub_home);
    let limits = LimitStore::new(&hub_home);
    let failover =
        ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
    let engine = Arc::new(WebTurnEngine::new(
        chrome_host.clone(),
        failover,
        limits,
        ModelCatalogStore::new(&hub_home),
        TelemetryStore::new(&hub_home),
        TurnEngineConfig {
            window_mode: BrowserWindowMode::HeadlessNew,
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
    };

    let assistant = Arc::new(AssistantService::new(&hub_home, engine.clone()));
    let telegram = Arc::new(TelegramBridge::new(&hub_home, assistant.clone()));
    if let Ok(tg_cfg) = telegram.get_config() {
        if tg_cfg.enabled && !tg_cfg.bot_token.trim().is_empty() {
            let _ = telegram.start();
        }
    }

    let app_state = ApiAppState {
        hub_home: hub_home.clone(),
        engine,
        assistant,
        telegram: telegram.clone(),
        chrome_host: Some(chrome_host.clone()),
        shutdown_tx: Some(shutdown_tx.clone()),
    };

    let server_host = chrome_host.clone();
    let server_tg = telegram.clone();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Runtime::new() else {
            return;
        };
        rt.block_on(async move {
            let _ = serve_api(&api_cfg, app_state, shutdown_rx).await;
            server_tg.stop();
            server_host.shutdown().await;
        });
    });

    let runtime_state = DesktopRuntimeState {
        info,
        chrome_host,
        telegram,
        shutdown_tx,
    };

    let app = tauri::Builder::default()
        .manage(runtime_state)
        .invoke_handler(tauri::generate_handler![get_gateway_info])
        .setup(|app| {
            let open_item = MenuItem::with_id(app, "open", "Mở Codex Hub", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Thoát an toàn", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("Codex Hub — Running")
                .on_menu_event(|app_handle, event| match event.id().as_ref() {
                    "open" => {
                        if let Some(win) = app_handle.get_webview_window("main") {
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    }
                    "quit" => {
                        if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                            st.telegram.stop();
                            let _ = st.shutdown_tx.send(true);
                            let ch = st.chrome_host.clone();
                            let _ =
                                tokio::runtime::Runtime::new().map(|rt| rt.block_on(ch.shutdown()));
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
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .build(tauri::generate_context!());

    if let Ok(built) = app {
        built.run(|app_handle, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                if let Some(st) = app_handle.try_state::<DesktopRuntimeState>() {
                    st.telegram.stop();
                    let _ = st.shutdown_tx.send(true);
                    let ch = st.chrome_host.clone();
                    let _ = tokio::runtime::Runtime::new().map(|rt| rt.block_on(ch.shutdown()));
                }
            }
        });
    }
}
