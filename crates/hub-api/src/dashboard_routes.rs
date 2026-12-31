//! Các route `/admin/dashboard/*`: ảnh chụp toàn cảnh và luồng SSE realtime siêu nhẹ.
//! Bộ lấy mẫu CPU/RAM/cache chỉ chạy khi có client Dashboard thực sự mở (0% overhead khi chạy nền).

use crate::ApiAppState;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use hub_browser_host::{
    detect_available_browsers, measure_total_cache_bytes, ProfileRuntimeInfo, ProfileStore,
};
use hub_codex_integration::inspect_codex_integration;
use hub_core::{HubConfig, ProviderId};
use hub_turn_engine::LiveTurnPhase;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use utoipa::ToSchema;

pub const ROUTE_ADMIN_DASHBOARD_SNAPSHOT: &str = "/admin/dashboard/snapshot";
pub const ROUTE_ADMIN_DASHBOARD_EVENTS: &str = "/admin/dashboard/events";

/// Ngưỡng cache kích hoạt cảnh báo `high_cache` (500 MB).
pub const HIGH_CACHE_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;
/// Ngưỡng RAM renderer được coi là `heavyRenderer` (150 MB).
const HEAVY_RENDERER_THRESHOLD_MB: f64 = 150.0;
/// Thời gian tối thiểu giữa 2 lần refresh `sysinfo` toàn máy.
const RESOURCE_SAMPLE_MIN_INTERVAL: Duration = Duration::from_millis(1_200);
/// TTL cache cho `measure_total_cache_bytes` tránh quét thư mục liên tục mỗi 2s.
const CACHE_BYTES_TTL: Duration = Duration::from_secs(30);
/// Chu kỳ đẩy snapshot SSE khi không có sự kiện đổi trạng thái turn.
const DASHBOARD_SSE_INTERVAL: Duration = Duration::from_millis(1_800);
/// Khoảng debounce ngắn gom nhiều sự kiện pha turn liên tiếp.
const DASHBOARD_SSE_DEBOUNCE: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardGatewayDto {
    pub status: String,
    pub port: u16,
    pub uptime_sec: u64,
    pub draining: bool,
    pub startup_error: Option<String>,
    pub codex_connected: bool,
    pub codex_base_url: Option<String>,
    pub max_concurrent_turns_per_profile: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DashboardAlertDto {
    /// `port_conflict` | `chrome_missing` | `profile_blocked_captcha` | `profile_signed_out` |
    /// `profile_quota_exhausted` | `zombie_detected` | `high_cache` | `codex_disconnected`.
    pub code: String,
    /// `error` | `warning`.
    pub severity: String,
    pub message: String,
    pub provider: Option<String>,
    pub profile_id: Option<String>,
    /// `open_setup` | `install_browser` | `show_browser` | `sign_in` | `refresh_limits` |
    /// `clear_cache` | `connect_codex`.
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardLiveTurnDto {
    pub turn_id: String,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    /// `queued` | `acquiring` | `navigating` | `selecting_model` | `submitting` | `generating` | `extracting`.
    pub state: String,
    pub queue_position: Option<usize>,
    pub elapsed_ms: u64,
    pub acquire_ms: Option<u64>,
    pub model_select_ms: Option<u64>,
    pub started_at_ms: u64,
    /// `codex` | `assistant` | `api`.
    pub client_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardProfileHealthDto {
    pub provider: String,
    pub id: String,
    pub status: String,
    pub reset_at_ms: Option<u64>,
    pub active_tabs: usize,
    pub last_used_at_ms: Option<u64>,
    pub session_refresh_due: bool,
    /// Chế độ cửa sổ Chrome đang sống (`headed` | `headless-new` | `null` nếu chưa chạy).
    #[serde(default)]
    pub window_mode: Option<String>,
    /// Profile đang ghim ưu tiên chạy ở chế độ cửa sổ thật (`Headed`).
    #[serde(default)]
    pub prefer_headed: bool,
    /// Đã tắt tạo ảnh cho riêng profile này.
    #[serde(default)]
    pub disable_image_generation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct DashboardResourcesDto {
    pub rust_rss_mb: f64,
    pub rust_cpu_pct: f32,
    pub chrome_rss_mb: f64,
    pub chrome_cpu_pct: f32,
    pub chrome_procs: usize,
    pub renderers: usize,
    pub heavy_renderers: usize,
    pub extension_procs: usize,
    pub defunct_count: usize,
    pub cache_bytes: u64,
    #[serde(default)]
    pub webview_rss_mb: f64,
    #[serde(default)]
    pub webview_cpu_pct: f32,
    #[serde(default)]
    pub webview_procs: usize,
    #[serde(default)]
    pub webview_tabs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTodayStatsDto {
    pub total_turns: u64,
    pub ok_count: u64,
    pub error_count: u64,
    pub blocked_count: u64,
    pub success_rate_pct: f64,
    pub avg_total_turn_ms: u64,
    pub total_tokens: u64,
    pub chat_requests: u64,
    pub image_requests: u64,
    pub tts_requests: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRecentEventDto {
    pub timestamp_ms: u64,
    pub rp_id: String,
    pub status: String,
    pub category: String,
    pub provider: String,
    pub profile_id: String,
    pub model_slug: String,
    pub total_ms: Option<u64>,
    pub extraction_source: Option<String>,
    pub has_envelope: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardAssistantDto {
    pub enabled: bool,
    pub telegram_running: bool,
    pub threads_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSnapshotDto {
    pub generated_at_ms: u64,
    pub gateway: DashboardGatewayDto,
    pub alerts: Vec<DashboardAlertDto>,
    pub live_turns: Vec<DashboardLiveTurnDto>,
    pub profiles: Vec<DashboardProfileHealthDto>,
    pub resources: DashboardResourcesDto,
    pub today_stats: DashboardTodayStatsDto,
    pub recent_events: Vec<DashboardRecentEventDto>,
    pub assistant: DashboardAssistantDto,
}

struct ResourceSamplerState {
    system: System,
    last_sampled_at: Option<Instant>,
    last_sample: DashboardResourcesDto,
    last_cache_at: Option<Instant>,
    last_cache_hub_home: String,
    last_cache_bytes: u64,
}

fn resource_sampler() -> &'static Mutex<ResourceSamplerState> {
    static SAMPLER: OnceLock<Mutex<ResourceSamplerState>> = OnceLock::new();
    SAMPLER.get_or_init(|| {
        Mutex::new(ResourceSamplerState {
            system: System::new(),
            last_sampled_at: None,
            last_sample: DashboardResourcesDto::default(),
            last_cache_at: None,
            last_cache_hub_home: String::new(),
            last_cache_bytes: 0,
        })
    })
}

/// Xóa cache dung lượng thư mục cache Chromium để snapshot kế tiếp đo lại ngay.
pub fn invalidate_dashboard_cache_bytes() {
    if let Ok(mut guard) = resource_sampler().lock() {
        guard.last_cache_at = None;
    }
}

fn round1_f64(val: f64) -> f64 {
    (val * 10.0).round() / 10.0
}

fn round1_f32(val: f32) -> f32 {
    (val * 10.0).round() / 10.0
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn live_phase_slug(phase: LiveTurnPhase) -> &'static str {
    match phase {
        LiveTurnPhase::Queued => "queued",
        LiveTurnPhase::Acquiring => "acquiring",
        LiveTurnPhase::Navigating => "navigating",
        LiveTurnPhase::SelectingModel => "selecting_model",
        LiveTurnPhase::Submitting => "submitting",
        LiveTurnPhase::Generating => "generating",
        LiveTurnPhase::Extracting => "extracting",
    }
}

fn sample_resources_blocking(
    hub_home: &std::path::Path,
    managed_pids: &[u32],
    webview_tabs: usize,
) -> DashboardResourcesDto {
    let Ok(mut st) = resource_sampler().lock() else {
        return DashboardResourcesDto::default();
    };
    let now = Instant::now();
    let home_key = hub_home.display().to_string();

    let need_cache = st
        .last_cache_at
        .is_none_or(|t| now.duration_since(t) >= CACHE_BYTES_TTL)
        || st.last_cache_hub_home != home_key;
    if need_cache {
        st.last_cache_bytes = measure_total_cache_bytes(hub_home);
        st.last_cache_hub_home = home_key;
        st.last_cache_at = Some(now);
    }

    if let Some(prev_at) = st.last_sampled_at {
        if now.duration_since(prev_at) < RESOURCE_SAMPLE_MIN_INTERVAL {
            let mut cached = st.last_sample.clone();
            cached.cache_bytes = st.last_cache_bytes;
            cached.webview_tabs = webview_tabs;
            return cached;
        }
    }

    st.system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet),
    );
    let self_pid = Pid::from_u32(std::process::id());
    let managed_set: HashSet<Pid> = managed_pids.iter().copied().map(Pid::from_u32).collect();
    let profiles_marker = hub_home.join("profiles").display().to_string();
    let procs = st.system.processes();

    let (rust_rss_mb, rust_cpu_pct, self_start_time) = procs
        .get(&self_pid)
        .map(|p| {
            (
                p.memory() as f64 / (1024.0 * 1024.0),
                p.cpu_usage(),
                p.start_time(),
            )
        })
        .unwrap_or((0.0, 0.0, 0));

    let is_descendant_of_self = |mut pid: Pid| -> bool {
        for _ in 0..8 {
            let Some(proc_info) = procs.get(&pid) else {
                return false;
            };
            let Some(parent) = proc_info.parent() else {
                return false;
            };
            if parent == self_pid {
                return true;
            }
            if parent == pid {
                return false;
            }
            pid = parent;
        }
        false
    };

    let is_descendant_of_managed = |mut pid: Pid| -> bool {
        if managed_set.contains(&pid) {
            return true;
        }
        for _ in 0..8 {
            let Some(proc_info) = procs.get(&pid) else {
                return false;
            };
            let Some(parent) = proc_info.parent() else {
                return false;
            };
            if managed_set.contains(&parent) {
                return true;
            }
            if parent == pid {
                return false;
            }
            pid = parent;
        }
        false
    };

    let mut chrome_rss_mb = 0.0f64;
    let mut chrome_cpu_pct = 0.0f32;
    let mut chrome_procs = 0usize;
    let mut webview_rss_mb = 0.0f64;
    let mut webview_cpu_pct = 0.0f32;
    let mut webview_procs = 0usize;
    let mut renderers = 0usize;
    let mut heavy_renderers = 0usize;
    let mut extension_procs = 0usize;
    let mut defunct_count = 0usize;

    for (&pid, proc_info) in procs {
        if pid == self_pid {
            continue;
        }
        let cmdline = proc_info
            .cmd()
            .iter()
            .map(|os| os.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        let proc_name_lower = proc_info.name().to_string_lossy().to_ascii_lowercase();
        let exe_lower = proc_info
            .exe()
            .map(|p| p.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let is_chrome_owned = is_descendant_of_managed(pid)
            || (!profiles_marker.is_empty() && cmdline.contains(&profiles_marker));
        let is_direct_child_zombie =
            proc_info.parent() == Some(self_pid) && proc_info.status() == ProcessStatus::Zombie;

        if is_direct_child_zombie
            || (is_chrome_owned && proc_info.status() == ProcessStatus::Zombie)
        {
            defunct_count = defunct_count.saturating_add(1);
            continue;
        }
        if !is_chrome_owned {
            let cmdline_lower = cmdline.to_ascii_lowercase();
            let is_webview_owned = if cfg!(target_os = "macos") {
                webview_tabs > 0
                    && (cmdline_lower.contains("com.apple.webkit.")
                        || exe_lower.contains("com.apple.webkit."))
                    && proc_info.start_time() >= self_start_time.saturating_sub(1)
            } else if cfg!(target_os = "windows") {
                is_descendant_of_self(pid)
                    && (proc_name_lower.contains("msedgewebview2")
                        || exe_lower.contains("msedgewebview2"))
            } else {
                false
            };
            if is_webview_owned {
                webview_rss_mb += proc_info.memory() as f64 / (1024.0 * 1024.0);
                webview_cpu_pct += proc_info.cpu_usage();
                webview_procs = webview_procs.saturating_add(1);
            }
            continue;
        }

        let rss_mb = proc_info.memory() as f64 / (1024.0 * 1024.0);
        chrome_rss_mb += rss_mb;
        chrome_cpu_pct += proc_info.cpu_usage();
        chrome_procs = chrome_procs.saturating_add(1);

        let is_renderer = cmdline.contains("--type=renderer")
            || proc_name_lower.contains("renderer")
            || exe_lower.contains("renderer");
        if is_renderer {
            renderers = renderers.saturating_add(1);
            if rss_mb >= HEAVY_RENDERER_THRESHOLD_MB {
                heavy_renderers = heavy_renderers.saturating_add(1);
            }
        }
        if cmdline.contains("--extension-process") || proc_name_lower.contains("extension") {
            extension_procs = extension_procs.saturating_add(1);
        }
    }

    let sample = DashboardResourcesDto {
        rust_rss_mb: round1_f64(rust_rss_mb),
        rust_cpu_pct: round1_f32(rust_cpu_pct),
        chrome_rss_mb: round1_f64(chrome_rss_mb),
        chrome_cpu_pct: round1_f32(chrome_cpu_pct),
        chrome_procs,
        renderers,
        heavy_renderers,
        extension_procs,
        defunct_count,
        cache_bytes: st.last_cache_bytes,
        webview_rss_mb: round1_f64(webview_rss_mb),
        webview_cpu_pct: round1_f32(webview_cpu_pct),
        webview_procs,
        webview_tabs,
    };
    st.last_sampled_at = Some(now);
    st.last_sample = sample.clone();
    sample
}

/// Thông tin đầu vào thuần (pure data) để tạo mảng cảnh báo cần hành động trên Dashboard.
pub struct DashboardAlertInput<'a> {
    pub startup_error: Option<&'a str>,
    pub chrome_missing: bool,
    pub codex_connected: bool,
    pub profiles: &'a [DashboardProfileHealthDto],
    pub blocked_profiles: &'a [(String, String, String)],
    pub exhausted_profiles: &'a [(String, String)],
    pub defunct_count: usize,
    pub cache_bytes: u64,
}

pub fn build_dashboard_alerts(input: &DashboardAlertInput<'_>) -> Vec<DashboardAlertDto> {
    let mut alerts = Vec::new();
    if let Some(err) = input.startup_error.filter(|s| !s.trim().is_empty()) {
        alerts.push(DashboardAlertDto {
            code: "port_conflict".to_string(),
            severity: "error".to_string(),
            message: err.to_string(),
            provider: None,
            profile_id: None,
            action: "open_setup".to_string(),
        });
    }
    if input.chrome_missing {
        alerts.push(DashboardAlertDto {
            code: "chrome_missing".to_string(),
            severity: "error".to_string(),
            message: "Chưa tìm thấy Chrome/Edge/Brave/Chromium trên máy.".to_string(),
            provider: None,
            profile_id: None,
            action: "install_browser".to_string(),
        });
    }
    for (provider, profile_id, summary) in input.blocked_profiles {
        alerts.push(DashboardAlertDto {
            code: "profile_blocked_captcha".to_string(),
            severity: "error".to_string(),
            message: format!(
                "{provider}/{profile_id} đang bị chặn CAPTCHA / unusual traffic ({summary})."
            ),
            provider: Some(provider.clone()),
            profile_id: Some(profile_id.clone()),
            action: "show_browser".to_string(),
        });
    }
    for p in input.profiles {
        if p.status == "signed_out" || p.status == "needs_sign_in" {
            alerts.push(DashboardAlertDto {
                code: "profile_signed_out".to_string(),
                severity: "warning".to_string(),
                message: format!("{}/{} cần đăng nhập để sẵn sàng chạy.", p.provider, p.id),
                provider: Some(p.provider.clone()),
                profile_id: Some(p.id.clone()),
                action: "sign_in".to_string(),
            });
        }
    }
    for (provider, profile_id) in input.exhausted_profiles {
        alerts.push(DashboardAlertDto {
            code: "profile_quota_exhausted".to_string(),
            severity: "warning".to_string(),
            message: format!("{provider}/{profile_id} đã chạm giới hạn quota / cooldown."),
            provider: Some(provider.clone()),
            profile_id: Some(profile_id.clone()),
            action: "refresh_limits".to_string(),
        });
    }
    if input.defunct_count > 0 {
        alerts.push(DashboardAlertDto {
            code: "zombie_detected".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Phát hiện {} tiến trình zombie (<defunct>) cần kiểm tra.",
                input.defunct_count
            ),
            provider: None,
            profile_id: None,
            action: "open_setup".to_string(),
        });
    }
    if input.cache_bytes >= HIGH_CACHE_THRESHOLD_BYTES {
        let mb = input.cache_bytes / (1024 * 1024);
        alerts.push(DashboardAlertDto {
            code: "high_cache".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "Cache Chromium đang chiếm {mb} MB — có thể dọn mà giữ nguyên cookie."
            ),
            provider: None,
            profile_id: None,
            action: "clear_cache".to_string(),
        });
    }
    if !input.codex_connected {
        alerts.push(DashboardAlertDto {
            code: "codex_disconnected".to_string(),
            severity: "warning".to_string(),
            message: "Codex CLI (~/.codex/config.toml) chưa kết nối tới Codex Hub Gateway."
                .to_string(),
            provider: None,
            profile_id: None,
            action: "connect_codex".to_string(),
        });
    }
    alerts
}

pub async fn build_dashboard_snapshot(state: &ApiAppState) -> DashboardSnapshotDto {
    let now_ms = unix_now_ms();
    let cfg = HubConfig::load_or_default(&state.hub_home).unwrap_or_default();
    let expected_url = format!("http://{}:{}/v1", cfg.host, cfg.port);
    let codex_status = inspect_codex_integration(&state.hub_home, None, &expected_url).ok();
    let codex_connected = codex_status.as_ref().is_some_and(|s| s.connected);
    let codex_base_url = codex_status.and_then(|s| s.current_base_url);

    let draining = state.engine.is_draining();
    let gateway = DashboardGatewayDto {
        status: if draining { "draining" } else { "running" }.to_string(),
        port: cfg.port,
        uptime_sec: state.started_at.elapsed().as_secs(),
        draining,
        startup_error: None,
        codex_connected,
        codex_base_url,
        max_concurrent_turns_per_profile: state.engine.max_concurrent_turns_per_profile(),
    };

    let (runtime_stats, managed_pids, webview_tabs): (
        HashMap<(ProviderId, String), ProfileRuntimeInfo>,
        Vec<u32>,
        usize,
    ) = match &state.chrome_host {
        Some(host) => (
            host.profile_runtime_stats().await,
            host.all_managed_pids().await,
            host.active_webview_tabs().await,
        ),
        None => (HashMap::new(), Vec::new(), 0),
    };

    let hub_home_for_sample = state.hub_home.clone();
    let resources = tokio::task::spawn_blocking(move || {
        sample_resources_blocking(&hub_home_for_sample, &managed_pids, webview_tabs)
    })
    .await
    .unwrap_or_default();

    let profile_store = ProfileStore::new(&state.hub_home);
    let raw_profiles = profile_store.list_profiles(None).unwrap_or_default();
    let needs_chrome = if cfg.browser_engine == hub_core::BrowserEngineMode::Webview {
        raw_profiles
            .iter()
            .any(|p| p.provider == ProviderId::AiStudio)
    } else {
        [
            ProviderId::Gemini,
            ProviderId::ChatGpt,
            ProviderId::Claude,
            ProviderId::AiStudio,
            ProviderId::DuckAi,
            ProviderId::M365Copilot,
        ]
        .into_iter()
        .any(|p| !cfg.browser_engine.uses_native_webview(p))
    };
    let chrome_missing = needs_chrome && detect_available_browsers(&state.hub_home).is_empty();

    let mut profiles = Vec::with_capacity(raw_profiles.len());
    let mut blocked_profiles = Vec::new();
    let mut exhausted_profiles = Vec::new();

    for p in raw_profiles {
        let lim = state
            .engine
            .limits()
            .get_record(p.provider, &p.id)
            .ok()
            .flatten();
        let login_in_progress = match &state.chrome_host {
            Some(host) => host.is_login_in_progress(p.provider, &p.id).await,
            None => false,
        };
        let (status, reset_at_ms, is_blocked, is_exhausted) =
            crate::admin_extra::resolve_effective_profile_status(
                &p,
                lim.as_ref(),
                login_in_progress,
                now_ms,
            );

        let rt_key = (p.provider, p.id.trim().to_ascii_lowercase());
        let rt_info = runtime_stats.get(&rt_key);
        let active_tabs = rt_info.map_or(0, |r| r.active_tabs);
        let window_mode = rt_info.map(|r| window_mode_slug(r.mode).to_string());

        if is_blocked && !p.disabled {
            let summary = lim
                .as_ref()
                .map(|r| r.summary.chars().take(120).collect::<String>())
                .unwrap_or_default();
            blocked_profiles.push((p.provider.as_slug().to_string(), p.id.clone(), summary));
        } else if is_exhausted {
            exhausted_profiles.push((p.provider.as_slug().to_string(), p.id.clone()));
        }

        profiles.push(DashboardProfileHealthDto {
            provider: p.provider.as_slug().to_string(),
            id: p.id.clone(),
            status: status.to_string(),
            reset_at_ms,
            active_tabs,
            last_used_at_ms: p.last_used_at_ms,
            session_refresh_due: p.is_session_refresh_due(now_ms),
            window_mode,
            prefer_headed: p.prefer_headed,
            disable_image_generation: p.disable_image_generation,
        });
    }

    let alerts = build_dashboard_alerts(&DashboardAlertInput {
        startup_error: gateway.startup_error.as_deref(),
        chrome_missing,
        codex_connected,
        profiles: &profiles,
        blocked_profiles: &blocked_profiles,
        exhausted_profiles: &exhausted_profiles,
        defunct_count: resources.defunct_count,
        cache_bytes: resources.cache_bytes,
    });

    let live_turns = state
        .engine
        .snapshot_live_turns()
        .into_iter()
        .map(|t| DashboardLiveTurnDto {
            turn_id: t.turn_id,
            provider: t.provider.as_slug().to_string(),
            profile_id: t.profile_id,
            model_slug: t.model_slug,
            state: live_phase_slug(t.state).to_string(),
            queue_position: t.queue_position,
            elapsed_ms: t.elapsed_ms,
            acquire_ms: t.acquire_ms,
            model_select_ms: t.model_select_ms,
            started_at_ms: t.started_at_ms,
            client_type: match t.client_type {
                hub_turn_engine::TurnClientType::Codex => "codex",
                hub_turn_engine::TurnClientType::Assistant => "assistant",
                hub_turn_engine::TurnClientType::Api => "api",
            }
            .to_string(),
        })
        .collect();

    let (stats, recent) = state
        .engine
        .telemetry()
        .dashboard_today_and_recent(now_ms, 8);
    let today_stats = DashboardTodayStatsDto {
        total_turns: stats.total_turns,
        ok_count: stats.ok_count,
        error_count: stats.error_count,
        blocked_count: stats.blocked_count,
        success_rate_pct: stats.success_rate_pct,
        avg_total_turn_ms: stats.avg_total_turn_ms,
        total_tokens: stats.total_tokens,
        chat_requests: stats.chat_requests,
        image_requests: stats.image_requests,
        tts_requests: stats.tts_requests,
    };
    let recent_events = recent
        .into_iter()
        .map(|ev| DashboardRecentEventDto {
            timestamp_ms: ev.timestamp_ms,
            rp_id: ev.rp_id,
            status: ev.status,
            category: ev.category,
            provider: ev.provider,
            profile_id: ev.profile_id,
            model_slug: ev.model_slug,
            total_ms: ev.total_ms,
            extraction_source: ev.extraction_source,
            has_envelope: ev.has_envelope,
        })
        .collect();

    let assistant_enabled = state
        .assistant
        .get_config()
        .map(|c| c.enabled)
        .unwrap_or(false);
    let telegram_running = state.telegram.status().running;
    let threads_count = state.assistant.list_threads().len();

    DashboardSnapshotDto {
        generated_at_ms: now_ms,
        gateway,
        alerts,
        live_turns,
        profiles,
        resources,
        today_stats,
        recent_events,
        assistant: DashboardAssistantDto {
            enabled: assistant_enabled,
            telegram_running,
            threads_count,
        },
    }
}

fn window_mode_slug(mode: hub_core::BrowserWindowMode) -> &'static str {
    match mode {
        hub_core::BrowserWindowMode::Headed => "headed",
        hub_core::BrowserWindowMode::HeadlessNew => "headless-new",
    }
}

fn make_snapshot_sse_event(snap: &DashboardSnapshotDto) -> Event {
    let data = serde_json::to_string(snap).unwrap_or_else(|_| "{}".to_string());
    Event::default().event("snapshot").data(data)
}

#[utoipa::path(
    get,
    path = "/admin/dashboard/snapshot",
    security(("BearerAuth" = [])),
    responses((status = 200, description = "Ảnh chụp trạng thái toàn hệ thống cho Dashboard", body = DashboardSnapshotDto))
)]
pub async fn admin_dashboard_snapshot(
    State(state): State<ApiAppState>,
) -> Json<DashboardSnapshotDto> {
    Json(build_dashboard_snapshot(&state).await)
}

#[utoipa::path(
    get,
    path = "/admin/dashboard/events",
    security(("BearerAuth" = [])),
    responses((status = 200, description = "Luồng SSE Dashboard realtime", content_type = "text/event-stream", body = String))
)]
pub async fn admin_dashboard_events(
    State(state): State<ApiAppState>,
) -> impl axum::response::IntoResponse {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(16);
    let mut turn_rx = state.engine.subscribe_live_turns();

    tokio::spawn(async move {
        let initial = build_dashboard_snapshot(&state).await;
        if tx
            .send(Ok(make_snapshot_sse_event(&initial)))
            .await
            .is_err()
        {
            return;
        }
        let mut ticker = tokio::time::interval(DASHBOARD_SSE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await;

        loop {
            tokio::select! {
                _ = tx.closed() => break,
                recv = turn_rx.recv() => {
                    if matches!(recv, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        break;
                    }
                    // Debounce ngắn gom các sự kiện đổi pha liên tiếp.
                    tokio::select! {
                        _ = tx.closed() => break,
                        _ = tokio::time::sleep(DASHBOARD_SSE_DEBOUNCE) => {}
                    }
                    let snap = build_dashboard_snapshot(&state).await;
                    if tx.send(Ok(make_snapshot_sse_event(&snap))).await.is_err() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let snap = build_dashboard_snapshot(&state).await;
                    if tx.send(Ok(make_snapshot_sse_event(&snap))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
