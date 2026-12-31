//! `ManagedChromeHost`: quản lý tiến trình Chrome/Edge/Brave/Chromium cô lập theo từng profile,
//! hỗ trợ chuyển đổi nóng `HeadlessNew` ↔ `Headed`, `FreshSurfacePool` và `RamGuard`.

use crate::bundle::PortableWebviewCookie;
use crate::limits::LimitStore;
use crate::locator::select_best_browser;
use crate::pool::{
    FreshSurfaceEntry, FreshSurfaceIdentity, FreshSurfacePool, DEFAULT_FRESH_POOL_TTL_MS,
};
use crate::profile::{unix_now_ms, ProfileAuthStatus, ProfileStore};
use crate::ram_guard::{MemoryProbe, RamGuard};
use async_trait::async_trait;
use hub_cdp::CdpConnection;
use hub_core::{
    AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, HubConfig, HubError,
    ProviderId, SurfaceAcquireRequest,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, Mutex};

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
const CDP_CMD_TIMEOUT: Duration = Duration::from_secs(10);
const GRACEFUL_CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

/// TTL nhàn rỗi mặc định cho tiến trình Chrome `HeadlessNew` không giữ tab hội thoại
/// (trống hoặc chỉ chạy AI Studio TTS).
pub const DEFAULT_CHROME_EPHEMERAL_IDLE_TTL_MS: u64 = 3 * 60 * 1_000;
/// TTL nhàn rỗi khi bật `lowResource` cho tiến trình Chrome `HeadlessNew` tạm / TTS.
pub const LOW_RESOURCE_CHROME_EPHEMERAL_IDLE_TTL_MS: u64 = 60 * 1_000;
/// TTL nhàn rỗi mặc định cho tiến trình Chrome `HeadlessNew` đang giữ tab hội thoại Chat
/// (đồng bộ với `DEFAULT_WEBVIEW_IDLE_TTL = 8 phút` của `TauriWebviewHost`).
pub const DEFAULT_CHROME_CHAT_IDLE_TTL_MS: u64 = 8 * 60 * 1_000;
/// TTL nhàn rỗi khi bật `lowResource` cho tiến trình Chrome `HeadlessNew` đang giữ tab hội thoại Chat.
pub const LOW_RESOURCE_CHROME_CHAT_IDLE_TTL_MS: u64 = 4 * 60 * 1_000;
const EPHEMERAL_SPEECH_CONV_KEY: &str = "ai-studio-speech";

/// Cấu hình khởi tạo `ManagedChromeHost`.
#[derive(Clone)]
pub struct ManagedChromeHostConfig {
    pub hub_home: PathBuf,
    pub hub_config: HubConfig,
    pub browser_override: Option<PathBuf>,
    pub memory_probe: Option<Arc<dyn MemoryProbe>>,
    pub fresh_pool_ttl_ms: u64,
}

impl ManagedChromeHostConfig {
    pub fn new(hub_home: impl Into<PathBuf>, hub_config: HubConfig) -> Self {
        Self {
            hub_home: hub_home.into(),
            hub_config,
            browser_override: None,
            memory_probe: None,
            fresh_pool_ttl_ms: DEFAULT_FRESH_POOL_TTL_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProfileKey {
    provider: ProviderId,
    profile_id: String,
}

impl ProfileKey {
    fn new(provider: ProviderId, profile_id: &str) -> Self {
        Self {
            provider,
            profile_id: profile_id.trim().to_ascii_lowercase(),
        }
    }
}

struct TargetMeta {
    target_id: String,
    conversation_key: Option<String>,
    in_use: bool,
    last_used_at_ms: u64,
}

struct ProfileProcess {
    child: Child,
    pid: Option<u32>,
    mode: BrowserWindowMode,
    debug_port: u16,
    cdp: Arc<CdpConnection>,
    targets: HashMap<String, TargetMeta>,
    retained_by_conv: HashMap<String, String>,
    last_activity_at_ms: u64,
}

fn compute_process_idle_ttl_ms<'a>(
    mode: BrowserWindowMode,
    targets: impl Iterator<Item = &'a TargetMeta>,
    low_resource_enabled: bool,
) -> Option<u64> {
    if mode == BrowserWindowMode::Headed {
        return None;
    }
    let mut has_chat_retained = false;
    for target in targets {
        if target.in_use {
            return None;
        }
        if target.conversation_key.as_deref().is_some_and(|k| {
            let trimmed = k.trim();
            !trimmed.is_empty() && trimmed != EPHEMERAL_SPEECH_CONV_KEY
        }) {
            has_chat_retained = true;
        }
    }
    if has_chat_retained {
        Some(if low_resource_enabled {
            LOW_RESOURCE_CHROME_CHAT_IDLE_TTL_MS
        } else {
            DEFAULT_CHROME_CHAT_IDLE_TTL_MS
        })
    } else {
        Some(if low_resource_enabled {
            LOW_RESOURCE_CHROME_EPHEMERAL_IDLE_TTL_MS
        } else {
            DEFAULT_CHROME_EPHEMERAL_IDLE_TTL_MS
        })
    }
}

impl ProfileProcess {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None)) && !self.cdp.is_closed()
    }

    fn total_target_count(&self) -> usize {
        self.targets.len()
    }

    fn oldest_idle_retained_target(&self) -> Option<String> {
        self.targets
            .values()
            .filter(|t| !t.in_use)
            .min_by_key(|t| t.last_used_at_ms)
            .map(|t| t.target_id.clone())
    }

    fn last_touch_ms(&self) -> u64 {
        let max_target = self
            .targets
            .values()
            .map(|t| t.last_used_at_ms)
            .max()
            .unwrap_or(0);
        self.last_activity_at_ms.max(max_target)
    }

    fn effective_idle_ttl_ms(&self, low_resource_enabled: bool) -> Option<u64> {
        compute_process_idle_ttl_ms(self.mode, self.targets.values(), low_resource_enabled)
    }

    fn is_idle_expired(&self, now_ms: u64, low_resource_enabled: bool) -> bool {
        self.effective_idle_ttl_ms(low_resource_enabled)
            .is_some_and(|ttl| now_ms.saturating_sub(self.last_touch_ms()) >= ttl)
    }
}

struct HostState {
    processes: HashMap<ProfileKey, ProfileProcess>,
    surface_owner: HashMap<String, ProfileKey>,
    pool: FreshSurfacePool,
}

/// Thông tin runtime gọn nhẹ của một profile trình duyệt đang sống (dùng cho Dashboard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileRuntimeInfo {
    pub active_tabs: usize,
    pub in_use_tabs: usize,
    pub pid: Option<u32>,
    pub mode: BrowserWindowMode,
}

/// Giao diện thống nhất để `hub-api` và `hub-desktop` điều khiển cả Chrome CDP lẫn Native WebView.
#[async_trait]
pub trait ManagedBrowserController: BrowserSurfaceHost + Send + Sync {
    async fn start_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<(), HubError>;

    async fn complete_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError>;

    async fn is_login_in_progress(&self, provider: ProviderId, profile_id: &str) -> bool;

    async fn stop_profile(&self, provider: ProviderId, profile_id: &str);

    /// Xóa sạch toàn bộ dữ liệu phiên (cookies, storage, cache WebView) của 1 profile khi xóa tài khoản.
    async fn purge_profile_data(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<(), HubError> {
        self.stop_profile(provider, profile_id).await;
        Ok(())
    }

    async fn profile_runtime_stats(&self) -> HashMap<(ProviderId, String), ProfileRuntimeInfo>;

    async fn all_managed_pids(&self) -> Vec<u32>;

    async fn set_browser_engine(&self, _mode: hub_core::BrowserEngineMode) {}

    async fn active_webview_tabs(&self) -> usize {
        0
    }

    async fn export_profile_webview_cookies(
        &self,
        _provider: ProviderId,
        _profile_id: &str,
    ) -> Result<Vec<PortableWebviewCookie>, HubError> {
        Ok(Vec::new())
    }

    async fn import_profile_webview_cookies(
        &self,
        _provider: ProviderId,
        _profile_id: &str,
        _cookies: &[PortableWebviewCookie],
    ) -> Result<usize, HubError> {
        Ok(0)
    }

    async fn shutdown(&self);
}

/// Quản lý trình duyệt nhân Chromium bên ngoài qua Rust CDP WebSocket.
pub struct ManagedChromeHost {
    config: ManagedChromeHostConfig,
    profiles: ProfileStore,
    limits: LimitStore,
    ram_guard: RamGuard,
    state: Mutex<HostState>,
    /// Các cửa sổ Chrome `Headed` đang mở chờ người dùng đăng nhập thủ công.
    login_processes: Mutex<HashMap<ProfileKey, Child>>,
    /// Khóa theo từng profile để serialize khởi chạy / chuyển mode mà không chặn profile khác.
    profile_locks: Mutex<HashMap<ProfileKey, Arc<Mutex<()>>>>,
}

impl ManagedChromeHost {
    pub fn new(config: ManagedChromeHostConfig) -> Self {
        let profiles = ProfileStore::new(&config.hub_home);
        let limits = LimitStore::new(&config.hub_home);
        let ram_guard = match &config.memory_probe {
            Some(probe) => RamGuard::new(config.hub_config.low_resource.clone(), Arc::clone(probe)),
            None => RamGuard::system_default(config.hub_config.low_resource.clone()),
        };
        let pool = FreshSurfacePool::new(ram_guard.clone(), config.fresh_pool_ttl_ms);

        Self {
            config,
            profiles,
            limits,
            ram_guard,
            state: Mutex::new(HostState {
                processes: HashMap::new(),
                surface_owner: HashMap::new(),
                pool,
            }),
            login_processes: Mutex::new(HashMap::new()),
            profile_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn profiles(&self) -> &ProfileStore {
        &self.profiles
    }

    pub fn ram_guard(&self) -> &RamGuard {
        &self.ram_guard
    }

    /// Trả về danh sách PID Chrome đang do host quản lý (hữu ích cho smoke test/giám sát).
    pub async fn active_process_pids(&self) -> Vec<u32> {
        let guard = self.state.lock().await;
        guard.processes.values().filter_map(|p| p.pid).collect()
    }

    /// Trả về toàn bộ PID do host quản lý (bao gồm cả cửa sổ `Headed` đang chờ đăng nhập).
    pub async fn all_managed_pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = {
            let guard = self.state.lock().await;
            guard.processes.values().filter_map(|p| p.pid).collect()
        };
        let logins = self.login_processes.lock().await;
        for child in logins.values() {
            if let Some(pid) = child.id() {
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        pids
    }

    /// Ảnh chụp nhanh số tab / PID / mode của các profile đang chạy nền.
    pub async fn profile_runtime_stats(&self) -> HashMap<(ProviderId, String), ProfileRuntimeInfo> {
        let mut guard = self.state.lock().await;
        let dead_keys: Vec<ProfileKey> = guard
            .processes
            .iter_mut()
            .filter_map(|(key, proc)| (!proc.is_alive()).then(|| key.clone()))
            .collect();
        for key in dead_keys {
            let evicted = guard.pool.invalidate_profile(key.provider, &key.profile_id);
            for sid in evicted {
                guard.surface_owner.remove(&sid);
            }
            if let Some(proc) = guard.processes.remove(&key) {
                for tid in proc.targets.keys() {
                    guard.surface_owner.remove(tid);
                }
            }
        }
        let mut out = HashMap::with_capacity(guard.processes.len());
        for (key, proc) in &guard.processes {
            let in_use_tabs = proc.targets.values().filter(|t| t.in_use).count();
            out.insert(
                (key.provider, key.profile_id.clone()),
                ProfileRuntimeInfo {
                    active_tabs: proc.targets.len(),
                    in_use_tabs,
                    pid: proc.pid,
                    mode: proc.mode,
                },
            );
        }
        out
    }

    /// Kiểm tra profile có đang chạy tiến trình Chrome managed nào không.
    pub async fn has_active_process(&self, provider: ProviderId, profile_id: &str) -> bool {
        let key = ProfileKey::new(provider, profile_id);
        self.state.lock().await.processes.contains_key(&key)
    }

    /// Dò binary trình duyệt thực thi kèm chuỗi phiên bản (ưu tiên `browser_override`, rồi `select_best_browser`).
    pub fn resolve_browser_info(&self) -> Result<(PathBuf, Option<String>), HubError> {
        if let Some(override_path) = &self.config.browser_override {
            if override_path.is_file() {
                return Ok((override_path.clone(), None));
            }
            return Err(HubError::BrowserNotFound {
                message: format!(
                    "Không tìm thấy binary trình duyệt chỉ định: {}",
                    override_path.display()
                ),
            });
        }
        select_best_browser(&self.config.hub_home)
            .map(|b| (b.executable_path, b.version))
            .ok_or_else(|| HubError::BrowserNotFound {
                message: "Chưa tìm thấy Chrome/Edge/Brave/Chromium. Hãy chạy `codex-hub browser install` để tải Chrome for Testing.".to_string(),
            })
    }

    /// Dò binary trình duyệt thực thi (ưu tiên `browser_override`, rồi `select_best_browser`).
    pub fn resolve_browser_executable(&self) -> Result<PathBuf, HubError> {
        self.resolve_browser_info().map(|(path, _)| path)
    }

    /// Mở cửa sổ Chrome `Headed` trỏ thẳng tới `url` trên `user-data/` cô lập để user đăng nhập.
    /// Trả về handle `Child` để caller chờ user đóng cửa sổ xong và flush session.
    pub async fn launch_headed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<Child, HubError> {
        let key = ProfileKey::new(provider, profile_id);
        let p_lock = self.lock_for_profile(&key).await;
        let _guard = p_lock.lock().await;

        // Đảm bảo không có tiến trình nền đang giữ SingletonLock của cùng profile.
        self.stop_profile_internal(&key).await;

        self.profiles.ensure_profile(provider, profile_id, None)?;
        let user_data_dir = self.profiles.user_data_dir(provider, profile_id)?;
        cleanup_orphan_chrome_for_user_data(&user_data_dir).await;
        let browser_exe = self.resolve_browser_executable()?;

        let mut cmd = Command::new(&browser_exe);
        cmd.arg(format!("--user-data-dir={}", user_data_dir.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--new-window")
            .arg(url)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "linux")]
        cmd.arg("--password-store=basic");

        cmd.spawn()
            .map_err(|e| HubError::Upstream(format!("Không mở được trình duyệt đăng nhập: {e}")))
    }

    /// Mở cửa sổ Chrome đăng nhập được host theo dõi để UI biết trạng thái & đóng an toàn sau khi xong.
    pub async fn start_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<(), HubError> {
        let _ = self.complete_managed_login(provider, profile_id).await;
        let child = self.launch_headed_login(provider, profile_id, url).await?;
        let key = ProfileKey::new(provider, profile_id);
        let mut logins = self.login_processes.lock().await;
        logins.insert(key, child);
        Ok(())
    }

    fn mark_login_completed(&self, provider: ProviderId, profile_id: &str) {
        let _ = self
            .profiles
            .set_auth_status(provider, profile_id, ProfileAuthStatus::SignedIn);
        let _ = self.profiles.touch_last_used(provider, profile_id);
        let _ = self
            .limits
            .clear_auth_signed_out(provider, profile_id, unix_now_ms());
    }

    /// Kiểm tra xem cửa sổ Chrome đăng nhập của profile có còn đang mở hay không.
    /// Nếu user đã tự đóng Chrome (`Cmd+Q`), tự gỡ tiến trình, đánh dấu `SignedIn`, xóa cờ `SignedOut` cũ và trả về `false`.
    pub async fn is_login_in_progress(&self, provider: ProviderId, profile_id: &str) -> bool {
        let key = ProfileKey::new(provider, profile_id);
        let exited = {
            let mut logins = self.login_processes.lock().await;
            let Some(child) = logins.get_mut(&key) else {
                return false;
            };
            match child.try_wait() {
                Ok(None) => false,
                Ok(Some(_)) | Err(_) => {
                    logins.remove(&key);
                    true
                }
            }
        };
        if exited {
            self.mark_login_completed(provider, profile_id);
            return false;
        }
        true
    }

    /// Đóng êm ái cửa sổ Chrome đăng nhập (`SIGTERM` trên Unix để flush cookie/SQLite) và đánh dấu đã đăng nhập.
    pub async fn complete_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError> {
        let key = ProfileKey::new(provider, profile_id);
        let child_opt = {
            let mut logins = self.login_processes.lock().await;
            logins.remove(&key)
        };
        let had_login_process = child_opt.is_some();
        let was_running = if let Some(mut child) = child_opt {
            if matches!(child.try_wait(), Ok(None)) {
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    let _ = Command::new("kill")
                        .arg("-TERM")
                        .arg(pid.to_string())
                        .status()
                        .await;
                }
                let wait_res =
                    tokio::time::timeout(Duration::from_millis(2_500), child.wait()).await;
                if wait_res.is_err() {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
                true
            } else {
                false
            }
        } else {
            false
        };

        if had_login_process && self.profiles.get_profile(provider, profile_id)?.is_some() {
            self.mark_login_completed(provider, profile_id);
        }
        Ok(was_running)
    }

    /// Đóng êm ái toàn bộ tiến trình Chrome do host quản lý.
    pub async fn shutdown(&self) {
        let login_keys: Vec<ProfileKey> = {
            let logins = self.login_processes.lock().await;
            logins.keys().cloned().collect()
        };
        for key in login_keys {
            let _ = self
                .complete_managed_login(key.provider, &key.profile_id)
                .await;
        }
        let keys: Vec<ProfileKey> = {
            let guard = self.state.lock().await;
            guard.processes.keys().cloned().collect()
        };
        for key in keys {
            let p_lock = self.lock_for_profile(&key).await;
            let _guard = p_lock.lock().await;
            self.stop_profile_internal(&key).await;
        }
    }

    /// Đóng êm ái 1 profile cụ thể (dùng khi Pause hoặc trước khi xóa).
    pub async fn stop_profile(&self, provider: ProviderId, profile_id: &str) {
        let _ = self.complete_managed_login(provider, profile_id).await;
        let key = ProfileKey::new(provider, profile_id);
        let p_lock = self.lock_for_profile(&key).await;
        let _guard = p_lock.lock().await;
        self.stop_profile_internal(&key).await;
    }

    /// Đóng các tiến trình Chrome managed và Chrome mồ côi của những provider đang chạy Native WebView.
    pub async fn cleanup_chrome_for_engine(&self, mode: hub_core::BrowserEngineMode) {
        let all_providers = [
            ProviderId::Gemini,
            ProviderId::ChatGpt,
            ProviderId::Claude,
            ProviderId::AiStudio,
            ProviderId::DuckAi,
            ProviderId::M365Copilot,
        ];
        let webview_providers: Vec<ProviderId> = all_providers
            .into_iter()
            .filter(|p| mode.uses_native_webview(*p))
            .collect();
        if webview_providers.is_empty() {
            return;
        }

        let keys_to_stop: Vec<ProfileKey> = {
            let guard = self.state.lock().await;
            guard
                .processes
                .keys()
                .filter(|k| webview_providers.contains(&k.provider))
                .cloned()
                .collect()
        };
        for key in keys_to_stop {
            let p_lock = self.lock_for_profile(&key).await;
            let _guard = p_lock.lock().await;
            self.stop_profile_internal(&key).await;
        }

        // Thu thập mọi thư mục `user-data` dưới `~/.codex-hub/profiles/<provider>/` để dọn cả Chrome mồ côi cũ.
        let mut user_data_dirs = Vec::<PathBuf>::new();
        for provider in &webview_providers {
            if let Ok(profiles) = self.profiles.list_profiles(Some(*provider)) {
                for meta in profiles {
                    if let Ok(dir) = self.profiles.user_data_dir(*provider, &meta.id) {
                        if !user_data_dirs.contains(&dir) {
                            user_data_dirs.push(dir);
                        }
                    }
                }
            }
            let provider_root = self.profiles.profiles_root().join(provider.as_slug());
            if let Ok(entries) = std::fs::read_dir(&provider_root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    let ud = path.join("user-data");
                    if ud.is_dir() && !user_data_dirs.contains(&ud) {
                        user_data_dirs.push(ud);
                    }
                }
            }
        }

        for dir in user_data_dirs {
            cleanup_orphan_chrome_for_user_data(&dir).await;
        }
    }

    async fn lock_for_profile(&self, key: &ProfileKey) -> Arc<Mutex<()>> {
        let mut map = self.profile_locks.lock().await;
        map.entry(key.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn ensure_profile_process(
        &self,
        key: &ProfileKey,
        requested_mode: BrowserWindowMode,
        strict_mode: bool,
    ) -> Result<(), HubError> {
        let meta = self
            .profiles
            .get_profile(key.provider, &key.profile_id)?
            .ok_or_else(|| {
                HubError::InvalidRequest(format!(
                    "Không tìm thấy profile '{}' của {}",
                    key.profile_id, key.provider
                ))
            })?;
        if meta.disabled {
            return Err(HubError::InvalidRequest(format!(
                "Profile '{}' của {} đang tạm dừng (Paused). Hãy Resume trước khi chạy.",
                key.profile_id, key.provider
            )));
        }
        if self
            .is_login_in_progress(key.provider, &key.profile_id)
            .await
        {
            return Err(HubError::InvalidRequest(
                "Cửa sổ Chrome đăng nhập đang mở — hãy hoàn tất đăng nhập rồi bấm 'Hoàn tất & Đóng Chrome' (hoặc đóng Chrome bằng Cmd+Q) trước."
                    .to_string(),
            ));
        }

        let effective_mode =
            resolve_effective_window_mode(requested_mode, meta.prefer_headed, strict_mode);

        let alive_and_reusable = {
            let mut st = self.state.lock().await;
            match st.processes.get_mut(key) {
                Some(proc) => {
                    if proc.is_alive()
                        && can_reuse_process_mode(proc.mode, effective_mode, strict_mode)
                    {
                        Some(Arc::clone(&proc.cdp))
                    } else {
                        None
                    }
                }
                None => None,
            }
        };

        if let Some(cdp) = alive_and_reusable {
            // Bảo vệ khỏi trạng thái Chrome macOS --headless=new rơi về 0 tab (json/list == []).
            if Self::count_page_targets(&cdp).await > 0 {
                return Ok(());
            }
            tracing::warn!(
                provider = %key.provider,
                profile_id = %key.profile_id,
                "Phát hiện Chrome không còn page target nào (0 tab) — khởi động lại để phục hồi."
            );
        }

        self.stop_profile_internal(key).await;

        let user_data_dir = self.profiles.user_data_dir(key.provider, &key.profile_id)?;
        hub_core::ensure_private_dir(&user_data_dir)?;
        let (browser_exe, browser_version) = self.resolve_browser_info()?;

        let initial_url = "about:blank";
        let (child, ws_url, debug_port) = spawn_chrome_with_cdp(
            &browser_exe,
            browser_version.as_deref(),
            &user_data_dir,
            effective_mode,
            self.config.hub_config.mute_browser_audio,
            initial_url,
        )
        .await?;

        let pid = child.id();
        let cdp = match CdpConnection::connect(&ws_url, CDP_CMD_TIMEOUT).await {
            Ok(conn) => Arc::new(conn),
            Err(err) => {
                let mut child = child;
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(err);
            }
        };

        // Chặn tải xuống ngầm ở mức Browser ngay khi khởi tạo (best-effort).
        let _ = cdp
            .send_command(
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": "deny",
                    "eventsEnabled": true,
                }),
                None,
                Duration::from_millis(1_500),
            )
            .await;

        let mut st = self.state.lock().await;
        st.processes.insert(
            key.clone(),
            ProfileProcess {
                child,
                pid,
                mode: effective_mode,
                debug_port,
                cdp,
                targets: HashMap::new(),
                retained_by_conv: HashMap::new(),
                last_activity_at_ms: unix_now_ms(),
            },
        );
        Ok(())
    }

    async fn stop_profile_internal(&self, key: &ProfileKey) {
        let removed = {
            let mut st = self.state.lock().await;
            let evicted = st.pool.invalidate_profile(key.provider, &key.profile_id);
            for sid in evicted {
                st.surface_owner.remove(&sid);
            }
            let proc = st.processes.remove(key);
            if let Some(p) = &proc {
                for tid in p.targets.keys() {
                    st.surface_owner.remove(tid);
                }
            }
            proc
        };

        let Some(mut proc) = removed else {
            return;
        };

        // Yêu cầu Chrome đóng êm ái qua CDP để flush cookie/session xuống đĩa.
        let _ = proc
            .cdp
            .send_command("Browser.close", json!({}), None, Duration::from_secs(2))
            .await;
        proc.cdp.close();

        let exited_gracefully = tokio::time::timeout(GRACEFUL_CLOSE_TIMEOUT, proc.child.wait())
            .await
            .is_ok();
        if !exited_gracefully {
            let _ = proc.child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), proc.child.wait()).await;
        }

        // Chờ ngắn để Chrome nhả SingletonLock trước khi có thể relaunch trên cùng user-data-dir.
        if let Ok(user_data) = self.profiles.user_data_dir(key.provider, &key.profile_id) {
            let lock_file = user_data.join("SingletonLock");
            let wait_deadline = Instant::now() + Duration::from_secs(1);
            while lock_file.exists() && Instant::now() < wait_deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if lock_file.symlink_metadata().is_ok() {
                cleanup_orphan_chrome_for_user_data(&user_data).await;
            }
        }
    }

    async fn list_page_target_ids(cdp: &CdpConnection) -> Vec<String> {
        let Ok(res) = cdp
            .send_command(
                "Target.getTargets",
                json!({}),
                None,
                Duration::from_millis(1_500),
            )
            .await
        else {
            return Vec::new();
        };
        res.get("targetInfos")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter(|item| item.get("type").and_then(Value::as_str) == Some("page"))
                    .filter_map(|item| {
                        item.get("targetId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn count_page_targets(cdp: &CdpConnection) -> usize {
        Self::list_page_target_ids(cdp).await.len()
    }

    async fn close_target_raw(cdp: &CdpConnection, target_id: &str) {
        let _ = cdp
            .send_command(
                "Target.closeTarget",
                json!({ "targetId": target_id }),
                None,
                Duration::from_secs(2),
            )
            .await;
        // Chờ target thực sự biến mất khỏi `Target.getTargets` để tránh race condition
        // giữa `close_untracked_blank_targets` và `close_target_preserving_window` trên Linux/macOS CI.
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline {
            let ids = Self::list_page_target_ids(cdp).await;
            if !ids.iter().any(|id| id == target_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Đóng `target_id` nhưng luôn bảo đảm Chrome còn tối thiểu 1 tab `about:blank`
    /// (tránh Chrome macOS `--headless=new` rơi vào trạng thái 0 tab / zero-window & sinh `<defunct>`).
    async fn close_target_preserving_window(cdp: &CdpConnection, target_id: &str) {
        let page_ids = Self::list_page_target_ids(cdp).await;
        let other_pages = page_ids
            .iter()
            .filter(|id| id.as_str() != target_id)
            .count();
        if other_pages == 0 {
            let _ = cdp
                .send_command(
                    "Target.createTarget",
                    json!({ "url": "about:blank" }),
                    None,
                    CDP_CMD_TIMEOUT,
                )
                .await;
        }
        Self::close_target_raw(cdp, target_id).await;
        if Self::count_page_targets(cdp).await == 0 {
            let _ = cdp
                .send_command(
                    "Target.createTarget",
                    json!({ "url": "about:blank" }),
                    None,
                    CDP_CMD_TIMEOUT,
                )
                .await;
        }
    }

    /// Thu hồi các tab pool hết hạn và đóng êm các tiến trình Chrome `HeadlessNew` đã nhàn rỗi quá TTL 2 tầng.
    pub async fn reap_idle_processes(&self) -> usize {
        self.reap_idle_processes_at(unix_now_ms()).await
    }

    /// Phiên bản tất định nhận `now_ms` để kiểm thử bộ thu hồi Chrome nhàn rỗi.
    pub async fn reap_idle_processes_at(&self, now_ms: u64) -> usize {
        let (tabs_to_close, candidates) = {
            let mut st = self.state.lock().await;
            let low_res = self.ram_guard.is_enabled();
            let mut pool_expired = st.pool.reap_expired(now_ms);
            pool_expired.extend(st.pool.enforce_limits());

            let candidates: Vec<ProfileKey> = st
                .processes
                .iter_mut()
                .filter_map(|(key, proc)| {
                    (!proc.is_alive() || proc.is_idle_expired(now_ms, low_res)).then(|| key.clone())
                })
                .collect();
            let candidate_set: HashSet<ProfileKey> = candidates.iter().cloned().collect();

            let mut tabs_to_close = Vec::new();
            for sid in pool_expired {
                if let Some(owner) = st.surface_owner.remove(&sid) {
                    if let Some(proc) = st.processes.get_mut(&owner) {
                        proc.targets.remove(&sid);
                        if !candidate_set.contains(&owner) {
                            tabs_to_close.push((Arc::clone(&proc.cdp), sid));
                        }
                    }
                }
            }
            (tabs_to_close, candidates)
        };

        for (cdp, sid) in tabs_to_close {
            Self::close_target_preserving_window(&cdp, &sid).await;
        }

        let mut reaped = 0usize;
        for key in candidates {
            let p_lock = self.lock_for_profile(&key).await;
            let Ok(_guard) = p_lock.try_lock() else {
                // Profile đang có luồng acquire / login / đổi mode khác giữ khóa — bỏ qua tức thì.
                continue;
            };
            if self
                .is_login_in_progress(key.provider, &key.profile_id)
                .await
            {
                continue;
            }
            let still_eligible = {
                let mut st = self.state.lock().await;
                let low_res = self.ram_guard.is_enabled();
                st.processes
                    .get_mut(&key)
                    .is_some_and(|proc| !proc.is_alive() || proc.is_idle_expired(now_ms, low_res))
            };
            if !still_eligible {
                continue;
            }
            tracing::info!(
                provider = %key.provider,
                profile_id = %key.profile_id,
                "Thu hồi tiến trình Chrome nhàn rỗi quá hạn TTL."
            );
            self.stop_profile_internal(&key).await;
            reaped += 1;
        }
        reaped
    }

    async fn close_untracked_targets(
        cdp: &CdpConnection,
        tracked_ids: &[String],
        close_all_untracked_pages: bool,
    ) {
        let Ok(res) = cdp
            .send_command(
                "Target.getTargets",
                json!({}),
                None,
                Duration::from_millis(1_500),
            )
            .await
        else {
            return;
        };
        let Some(arr) = res.get("targetInfos").and_then(Value::as_array) else {
            return;
        };
        let mut page_targets: Vec<(String, String)> = Vec::new();
        for item in arr {
            if item.get("type").and_then(Value::as_str) != Some("page") {
                continue;
            }
            if let (Some(tid), Some(url)) = (
                item.get("targetId").and_then(Value::as_str),
                item.get("url").and_then(Value::as_str),
            ) {
                page_targets.push((tid.to_string(), url.to_string()));
            }
        }
        // Luôn bảo đảm còn tối thiểu 1 tab sống.
        let mut remaining = page_targets.len();
        for (tid, url) in page_targets {
            if remaining <= 1 {
                break;
            }
            if tracked_ids.iter().any(|id| id == &tid) {
                continue;
            }
            let is_blank = url == "about:blank"
                || url.starts_with("chrome://newtab")
                || url.starts_with("chrome://new-tab-page");
            if close_all_untracked_pages || is_blank {
                Self::close_target_raw(cdp, &tid).await;
                remaining = remaining.saturating_sub(1);
            }
        }
    }

    async fn target_exists(cdp: &CdpConnection, target_id: &str) -> bool {
        let Ok(res) = cdp
            .send_command(
                "Target.getTargets",
                json!({}),
                None,
                Duration::from_millis(1_500),
            )
            .await
        else {
            return false;
        };
        res.get("targetInfos")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|item| item.get("targetId").and_then(Value::as_str) == Some(target_id))
            })
    }

    /// Đóng toàn bộ tab idle (`!in_use`) trên một profile (trừ `keep_target_id`) để tránh tích lũy 2 renderer nặng khi `activeTurns: 1`.
    async fn close_idle_targets_on_profile(
        &self,
        key: &ProfileKey,
        keep_target_id: Option<&str>,
    ) -> usize {
        let to_close: Vec<(Arc<CdpConnection>, String)> = {
            let mut st = self.state.lock().await;
            let (cdp, idle_ids) = {
                let Some(proc) = st.processes.get_mut(key) else {
                    return 0;
                };
                let idle_ids: Vec<String> = proc
                    .targets
                    .iter()
                    .filter(|(tid, meta)| !meta.in_use && keep_target_id != Some(tid.as_str()))
                    .map(|(tid, _)| tid.clone())
                    .collect();
                for tid in &idle_ids {
                    proc.targets.remove(tid);
                    proc.retained_by_conv.retain(|_, v| v != tid);
                }
                (Arc::clone(&proc.cdp), idle_ids)
            };
            let mut pairs = Vec::with_capacity(idle_ids.len());
            for tid in idle_ids {
                st.surface_owner.remove(&tid);
                st.pool.remove_by_surface_id(&tid);
                pairs.push((Arc::clone(&cdp), tid));
            }
            pairs
        };
        let count = to_close.len();
        for (cdp, tid) in to_close {
            Self::close_target_preserving_window(&cdp, &tid).await;
        }
        count
    }

    fn total_tabs_all(st: &HostState) -> usize {
        st.processes
            .values()
            .map(ProfileProcess::total_target_count)
            .sum()
    }
}

impl Drop for ManagedChromeHost {
    fn drop(&mut self) {
        if let Ok(mut logins) = self.login_processes.try_lock() {
            for (_, mut child) in logins.drain() {
                let _ = child.start_kill();
                let _ = child.try_wait();
            }
        }
        if let Ok(mut st) = self.state.try_lock() {
            for (_, mut proc) in st.processes.drain() {
                proc.cdp.close();
                let _ = proc.child.start_kill();
                let _ = proc.child.try_wait();
            }
        }
    }
}

impl ManagedChromeHost {
    /// Cấp phát tab Chrome, tùy chọn mở thẳng `initial_url` ngay trong `Target.createTarget`
    /// để trang mục tiêu (như `/generate-speech`) khởi nạp trước khi page CDP kết nối.
    pub async fn acquire_surface_with_initial_url(
        &self,
        req: SurfaceAcquireRequest,
        initial_url: Option<&str>,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        let start = Instant::now();
        let key = ProfileKey::new(req.provider, &req.profile_id);
        let p_lock = self.lock_for_profile(&key).await;
        let _guard = p_lock.lock().await;

        self.ensure_profile_process(&key, req.mode, false).await?;
        let now_ms = unix_now_ms();
        let requested_url = initial_url
            .map(str::trim)
            .filter(|u| !u.is_empty() && *u != "about:blank");

        // 1. Thử tái sử dụng retained tab gắn với `conversation_key`.
        let candidate_retained = {
            let st = self.state.lock().await;
            let proc = st.processes.get(&key);
            match (proc, req.conversation_key.as_deref()) {
                (Some(p), Some(conv_key)) => p
                    .retained_by_conv
                    .get(conv_key)
                    .cloned()
                    .map(|tid| (tid, p.debug_port, Arc::clone(&p.cdp))),
                _ => None,
            }
        };

        if let Some((tid, port, cdp)) = candidate_retained {
            if Self::target_exists(&cdp, &tid).await {
                let mut st = self.state.lock().await;
                if let Some(proc) = st.processes.get_mut(&key) {
                    proc.last_activity_at_ms = now_ms;
                    if let Some(meta) = proc.targets.get_mut(&tid) {
                        meta.in_use = true;
                        meta.last_used_at_ms = now_ms;
                        let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);
                        return Ok(AcquiredSurfaceDescriptor {
                            surface_id: tid.clone(),
                            provider: req.provider,
                            profile_id: key.profile_id,
                            cdp_ws_url: format!("ws://127.0.0.1:{port}/devtools/page/{tid}"),
                            target_url: requested_url.unwrap_or("about:blank").to_string(),
                            reused: true,
                            acquire_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                }
            } else {
                let mut st = self.state.lock().await;
                if let Some(proc) = st.processes.get_mut(&key) {
                    proc.targets.remove(&tid);
                    if let Some(conv_key) = &req.conversation_key {
                        proc.retained_by_conv.remove(conv_key);
                    }
                }
                st.surface_owner.remove(&tid);
            }
        }

        // 2. Thử lấy tab rảnh từ `FreshSurfacePool` (bỏ qua khi caller yêu cầu `initial_url` riêng).
        let claimed = if requested_url.is_none() {
            let pool_id =
                FreshSurfaceIdentity::text_chat(req.provider, &key.profile_id, "about:blank");
            let (claimed, to_close) = {
                let mut st = self.state.lock().await;
                let mut close_list = Vec::new();
                let claimed = match st.pool.claim(&pool_id, now_ms) {
                    Some((entry, expired)) => {
                        close_list.extend(expired);
                        Some(entry)
                    }
                    None => {
                        close_list.extend(st.pool.reap_expired(now_ms));
                        None
                    }
                };
                close_list.extend(st.pool.enforce_limits());
                let mut close_pairs = Vec::new();
                for sid in close_list {
                    if let Some(owner) = st.surface_owner.remove(&sid) {
                        if let Some(proc) = st.processes.get_mut(&owner) {
                            proc.targets.remove(&sid);
                            close_pairs.push((Arc::clone(&proc.cdp), sid));
                        }
                    }
                }
                (claimed, close_pairs)
            };
            for (cdp, sid) in to_close {
                Self::close_target_preserving_window(&cdp, &sid).await;
            }
            claimed
        } else {
            None
        };

        if let Some(entry) = claimed {
            let mut st = self.state.lock().await;
            if let Some(proc) = st.processes.get_mut(&key) {
                proc.last_activity_at_ms = now_ms;
                if let Some(meta) = proc.targets.get_mut(&entry.surface_id) {
                    meta.in_use = true;
                    meta.conversation_key = req.conversation_key.clone();
                    meta.last_used_at_ms = now_ms;
                    if let Some(conv) = &req.conversation_key {
                        proc.retained_by_conv
                            .insert(conv.clone(), entry.surface_id.clone());
                    }
                    let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);
                    return Ok(AcquiredSurfaceDescriptor {
                        surface_id: entry.surface_id,
                        provider: req.provider,
                        profile_id: key.profile_id,
                        cdp_ws_url: entry.cdp_ws_url,
                        target_url: entry.target_url,
                        reused: true,
                        acquire_ms: start.elapsed().as_millis() as u64,
                    });
                }
            }
        }

        // 3. Mở tab mới trước (kiểm tra `RamGuard` & evict tab idle nếu chạm trần).
        let (cdp, port) = {
            let mut st = self.state.lock().await;
            let total_tabs = Self::total_tabs_all(&st);
            if !self.ram_guard.can_open_new_tab(total_tabs) {
                // Evict tab idle cũ nhất trong pool trước.
                if let Some(evicted_id) = st.pool.evict_oldest_available() {
                    if let Some(owner) = st.surface_owner.remove(&evicted_id) {
                        if let Some(proc) = st.processes.get_mut(&owner) {
                            proc.targets.remove(&evicted_id);
                            let cdp_clone = Arc::clone(&proc.cdp);
                            drop(st);
                            Self::close_target_raw(&cdp_clone, &evicted_id).await;
                            let st_again = self.state.lock().await;
                            let proc = st_again.processes.get(&key).ok_or_else(|| {
                                HubError::Internal("Tiến trình trình duyệt biến mất bất ngờ".into())
                            })?;
                            (Arc::clone(&proc.cdp), proc.debug_port)
                        } else {
                            return Err(HubError::Upstream(
                                "Đã chạm trần tab của LowResourceConfig".into(),
                            ));
                        }
                    } else {
                        return Err(HubError::Upstream(
                            "Đã chạm trần tab của LowResourceConfig".into(),
                        ));
                    }
                } else {
                    // Tìm tab retained đang idle để evict.
                    let victim = st.processes.iter().find_map(|(k, p)| {
                        p.oldest_idle_retained_target().map(|tid| (k.clone(), tid))
                    });
                    if let Some((vk, tid)) = victim {
                        let cdp_victim = if let Some(vp) = st.processes.get_mut(&vk) {
                            vp.targets.remove(&tid);
                            vp.retained_by_conv.retain(|_, v| v != &tid);
                            Some(Arc::clone(&vp.cdp))
                        } else {
                            None
                        };
                        st.surface_owner.remove(&tid);
                        drop(st);
                        if let Some(cv) = cdp_victim {
                            Self::close_target_raw(&cv, &tid).await;
                        }
                        let st_again = self.state.lock().await;
                        let proc = st_again.processes.get(&key).ok_or_else(|| {
                            HubError::Internal("Tiến trình trình duyệt biến mất bất ngờ".into())
                        })?;
                        (Arc::clone(&proc.cdp), proc.debug_port)
                    } else {
                        return Err(HubError::Upstream(
                            "Đã chạm trần tab hoạt động tối đa theo cấu hình LowResourceConfig"
                                .into(),
                        ));
                    }
                }
            } else {
                let proc = st.processes.get(&key).ok_or_else(|| {
                    HubError::Internal("Tiến trình trình duyệt chưa được khởi tạo".into())
                })?;
                (Arc::clone(&proc.cdp), proc.debug_port)
            }
        };

        let create_url = requested_url.unwrap_or("about:blank");
        let created = cdp
            .send_command(
                "Target.createTarget",
                json!({ "url": create_url }),
                None,
                CDP_CMD_TIMEOUT,
            )
            .await?;
        if create_url.starts_with("http") {
            // Chờ trang mục tiêu & BotGuard khởi nạp trước khi page CDP gắn vào.
            tokio::time::sleep(Duration::from_millis(1_500)).await;
        }
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| HubError::Upstream("Target.createTarget thiếu targetId".into()))?
            .to_string();

        let ws_url = format!("ws://127.0.0.1:{port}/devtools/page/{target_id}");

        let (cdp_opt, tracked_ids, is_headless) = {
            let mut st = self.state.lock().await;
            let info = if let Some(proc) = st.processes.get_mut(&key) {
                proc.last_activity_at_ms = now_ms;
                proc.targets.insert(
                    target_id.clone(),
                    TargetMeta {
                        target_id: target_id.clone(),
                        conversation_key: req.conversation_key.clone(),
                        in_use: true,
                        last_used_at_ms: now_ms,
                    },
                );
                if let Some(conv) = &req.conversation_key {
                    proc.retained_by_conv
                        .insert(conv.clone(), target_id.clone());
                }
                (
                    Some(Arc::clone(&proc.cdp)),
                    proc.targets.keys().cloned().collect::<Vec<_>>(),
                    proc.mode == BrowserWindowMode::HeadlessNew,
                )
            } else {
                (None, Vec::new(), false)
            };
            st.surface_owner.insert(target_id.clone(), key.clone());
            info
        };
        let _ = self.profiles.touch_last_used(key.provider, &key.profile_id);

        // 4. Sau khi tab mới đã được tạo & đăng ký, đóng các tab idle cũ và tab thừa
        // (ở chế độ HeadlessNew đóng mọi tab chưa theo dõi, kể cả tab khôi phục phiên cũ).
        let _ = self
            .close_idle_targets_on_profile(&key, Some(&target_id))
            .await;
        if let Some(cdp) = cdp_opt {
            Self::close_untracked_targets(&cdp, &tracked_ids, is_headless).await;
        }

        Ok(AcquiredSurfaceDescriptor {
            surface_id: target_id,
            provider: req.provider,
            profile_id: key.profile_id,
            cdp_ws_url: ws_url,
            target_url: create_url.to_string(),
            reused: false,
            acquire_ms: start.elapsed().as_millis() as u64,
        })
    }
}

#[async_trait]
impl BrowserSurfaceHost for ManagedChromeHost {
    async fn acquire_surface(
        &self,
        req: SurfaceAcquireRequest,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        self.acquire_surface_with_initial_url(req, None).await
    }

    async fn acquire_chrome_surface(
        &self,
        req: SurfaceAcquireRequest,
        initial_url: Option<&str>,
    ) -> Result<AcquiredSurfaceDescriptor, HubError> {
        self.acquire_surface_with_initial_url(req, initial_url)
            .await
    }

    async fn open_chrome_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<bool, HubError> {
        ManagedChromeHost::start_managed_login(self, provider, profile_id, url).await?;
        Ok(true)
    }

    async fn release_surface(&self, surface_id: &str, retain: bool) -> Result<(), HubError> {
        let now_ms = unix_now_ms();
        let to_close = {
            let mut st = self.state.lock().await;
            let Some(owner) = st.surface_owner.get(surface_id).cloned() else {
                return Ok(());
            };
            let total_tabs = Self::total_tabs_all(&st);

            let (cdp, port, conv_key) = {
                let Some(proc) = st.processes.get_mut(&owner) else {
                    st.surface_owner.remove(surface_id);
                    return Ok(());
                };
                proc.last_activity_at_ms = now_ms;
                let conv = if let Some(meta) = proc.targets.get_mut(surface_id) {
                    meta.in_use = false;
                    meta.last_used_at_ms = now_ms;
                    meta.conversation_key.clone()
                } else {
                    None
                };
                (Arc::clone(&proc.cdp), proc.debug_port, conv)
            };

            if retain {
                if conv_key.is_none() {
                    let other_tabs_on_owner = st
                        .processes
                        .get(&owner)
                        .map(|p| p.total_target_count().saturating_sub(1))
                        .unwrap_or(0);
                    let avoid_pool = self.ram_guard.is_enabled() || other_tabs_on_owner >= 1;
                    let entry = FreshSurfaceEntry {
                        surface_id: surface_id.to_string(),
                        cdp_ws_url: format!("ws://127.0.0.1:{port}/devtools/page/{surface_id}"),
                        target_url: "about:blank".to_string(),
                        identity: FreshSurfaceIdentity::text_chat(
                            owner.provider,
                            &owner.profile_id,
                            "about:blank",
                        ),
                        published_at_ms: now_ms,
                        expires_at_ms: now_ms,
                    };
                    if !avoid_pool
                        && st
                            .pool
                            .offer_ready(entry, total_tabs.saturating_sub(1), now_ms)
                    {
                        None
                    } else {
                        if let Some(proc) = st.processes.get_mut(&owner) {
                            proc.targets.remove(surface_id);
                        }
                        st.surface_owner.remove(surface_id);
                        Some((cdp, surface_id.to_string()))
                    }
                } else {
                    None
                }
            } else {
                if let Some(proc) = st.processes.get_mut(&owner) {
                    proc.targets.remove(surface_id);
                    if let Some(conv) = &conv_key {
                        proc.retained_by_conv.remove(conv);
                    }
                }
                st.surface_owner.remove(surface_id);
                Some((cdp, surface_id.to_string()))
            }
        };

        if let Some((cdp, sid)) = to_close {
            Self::close_target_preserving_window(&cdp, &sid).await;
        }
        Ok(())
    }

    async fn update_low_resource(&self, cfg: hub_core::LowResourceConfig) {
        self.ram_guard.update_config(cfg);
        let _ = self.reap_idle_processes().await;
    }

    async fn set_window_mode(
        &self,
        provider: ProviderId,
        profile_id: &str,
        mode: BrowserWindowMode,
    ) -> Result<(), HubError> {
        let key = ProfileKey::new(provider, profile_id);
        let p_lock = self.lock_for_profile(&key).await;
        let _guard = p_lock.lock().await;
        let _ = self.profiles.set_prefer_headed(
            provider,
            profile_id,
            mode == BrowserWindowMode::Headed,
        )?;
        self.ensure_profile_process(&key, mode, true).await?;

        if mode == BrowserWindowMode::Headed {
            let cdp_opt = {
                let st = self.state.lock().await;
                st.processes.get(&key).map(|p| Arc::clone(&p.cdp))
            };
            if let Some(cdp) = cdp_opt {
                if let Ok(res) = cdp
                    .send_command(
                        "Target.getTargets",
                        json!({}),
                        None,
                        Duration::from_millis(1_500),
                    )
                    .await
                {
                    let pages: Vec<(String, String)> = res
                        .get("targetInfos")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter(|it| it.get("type").and_then(Value::as_str) == Some("page"))
                                .filter_map(|it| {
                                    Some((
                                        it.get("targetId")?.as_str()?.to_string(),
                                        it.get("url")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let all_blank = pages.is_empty()
                        || pages.iter().all(|(_, u)| {
                            u.is_empty() || u == "about:blank" || u.starts_with("chrome://newtab")
                        });
                    if all_blank {
                        let target_url = crate::profile::default_login_url(provider);
                        if cdp
                            .send_command(
                                "Target.createTarget",
                                json!({ "url": target_url }),
                                None,
                                CDP_CMD_TIMEOUT,
                            )
                            .await
                            .is_ok()
                        {
                            for (tid, _) in pages {
                                Self::close_target_raw(&cdp, &tid).await;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ManagedBrowserController for ManagedChromeHost {
    async fn start_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
        url: &str,
    ) -> Result<(), HubError> {
        ManagedChromeHost::start_managed_login(self, provider, profile_id, url).await
    }

    async fn complete_managed_login(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<bool, HubError> {
        ManagedChromeHost::complete_managed_login(self, provider, profile_id).await
    }

    async fn is_login_in_progress(&self, provider: ProviderId, profile_id: &str) -> bool {
        ManagedChromeHost::is_login_in_progress(self, provider, profile_id).await
    }

    async fn stop_profile(&self, provider: ProviderId, profile_id: &str) {
        ManagedChromeHost::stop_profile(self, provider, profile_id).await
    }

    async fn profile_runtime_stats(&self) -> HashMap<(ProviderId, String), ProfileRuntimeInfo> {
        ManagedChromeHost::profile_runtime_stats(self).await
    }

    async fn all_managed_pids(&self) -> Vec<u32> {
        ManagedChromeHost::all_managed_pids(self).await
    }

    async fn shutdown(&self) {
        ManagedChromeHost::shutdown(self).await
    }
}

fn resolve_effective_window_mode(
    requested_mode: BrowserWindowMode,
    prefer_headed: bool,
    strict_mode: bool,
) -> BrowserWindowMode {
    if strict_mode {
        return requested_mode;
    }
    if requested_mode == BrowserWindowMode::Headed || prefer_headed {
        BrowserWindowMode::Headed
    } else {
        BrowserWindowMode::HeadlessNew
    }
}

fn can_reuse_process_mode(
    current_mode: BrowserWindowMode,
    effective_mode: BrowserWindowMode,
    strict_mode: bool,
) -> bool {
    if strict_mode {
        current_mode == effective_mode
    } else {
        current_mode == effective_mode || current_mode == BrowserWindowMode::Headed
    }
}

/// Khởi chạy Chrome với `--remote-debugging-port=0` và đợi lấy `ws://127.0.0.1:<port>/devtools/browser/...`.
fn cmdline_matches_orphan_chrome_root(cmdline: &str, user_data_dir: &Path) -> bool {
    let lower_cmd = cmdline.replace('\\', "/").to_ascii_lowercase();
    if lower_cmd.contains("--type=") {
        return false;
    }
    let norm_dir = user_data_dir
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if norm_dir.is_empty() {
        return false;
    }
    let plain_flag = format!("--user-data-dir={norm_dir}");
    let quoted_flag = format!("--user-data-dir=\"{norm_dir}");
    for candidate in [&plain_flag, &quoted_flag] {
        if let Some(pos) = lower_cmd.find(candidate.as_str()) {
            let after = &lower_cmd[pos + candidate.len()..];
            let next = after.chars().next();
            if matches!(next, None | Some(' ') | Some('\t') | Some('"') | Some('/')) {
                return true;
            }
        }
    }
    false
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_singleton_lock_pid(target: &str) -> Option<u32> {
    let (_, pid_str) = target.trim().rsplit_once('-')?;
    let pid: u32 = pid_str.parse().ok()?;
    (pid > 0).then_some(pid)
}

#[cfg(unix)]
async fn is_unix_pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(unix)]
async fn terminate_unix_pid(pid: u32) {
    let pid_s = pid.to_string();
    let _ = Command::new("kill")
        .args(["-TERM", &pid_s])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if !is_unix_pid_alive(pid).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = Command::new("kill")
        .args(["-KILL", &pid_s])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

/// Dọn tiến trình Chrome mồ côi (`PPID = 1`) đang giữ `SingletonLock` của `user_data_dir`
/// và gỡ symlink lock chết để lần mở `Headed` / `HeadlessNew` kế tiếp không thoát sớm `status: 0`.
#[cfg(unix)]
async fn cleanup_orphan_chrome_for_user_data(user_data_dir: &Path) {
    let flag = format!("--user-data-dir={}", user_data_dir.display());
    let mut terminated_pids = Vec::<u32>::new();

    let lock_file = user_data_dir.join("SingletonLock");
    if let Ok(link_target) = std::fs::read_link(&lock_file) {
        if let Some(pid) = parse_singleton_lock_pid(&link_target.to_string_lossy()) {
            let args_out = Command::new("ps")
                .args(["-p", &pid.to_string(), "-o", "args="])
                .output()
                .await
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            if args_out.contains(&flag) {
                tracing::warn!(pid, dir = %user_data_dir.display(), "Phát hiện Chrome mồ côi giữ SingletonLock — đóng êm trước khi mở lại.");
                terminate_unix_pid(pid).await;
                terminated_pids.push(pid);
            }
        }
    }

    // Fallback: tìm mọi tiến trình Chrome chính (không chứa `--type=`) dùng đúng `--user-data-dir=...`.
    if let Ok(out) = Command::new("ps")
        .args(["-ax", "-o", "pid=,args="])
        .output()
        .await
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            let trimmed = line.trim();
            let Some((pid_str, args)) = trimmed.split_once(char::is_whitespace) else {
                continue;
            };
            let args = args.trim();
            if !cmdline_matches_orphan_chrome_root(args, user_data_dir) {
                continue;
            }
            if let Ok(pid) = pid_str.parse::<u32>() {
                if pid > 0 && pid != std::process::id() && !terminated_pids.contains(&pid) {
                    tracing::warn!(pid, dir = %user_data_dir.display(), "Phát hiện tiến trình Chrome mồ côi theo user-data-dir — đóng êm.");
                    terminate_unix_pid(pid).await;
                    terminated_pids.push(pid);
                }
            }
        }
    }

    // Xóa SingletonLock / SingletonSocket / SingletonCookie chết nếu không còn process sở hữu.
    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let p = user_data_dir.join(name);
        if p.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(windows)]
async fn cleanup_orphan_chrome_for_user_data(user_data_dir: &Path) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let self_pid = Pid::from_u32(std::process::id());
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    let mut killed = Vec::<Pid>::new();
    for (&pid, proc_info) in sys.processes() {
        if pid == self_pid {
            continue;
        }
        let cmdline = proc_info
            .cmd()
            .iter()
            .map(|os| os.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        if cmdline_matches_orphan_chrome_root(&cmdline, user_data_dir) {
            tracing::warn!(pid = pid.as_u32(), dir = %user_data_dir.display(), "Phát hiện Chrome mồ côi trên Windows — kết thúc tiến trình trước khi mở lại.");
            let _ = proc_info.kill();
            killed.push(pid);
        }
    }
    if !killed.is_empty() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&killed),
                true,
                ProcessRefreshKind::nothing(),
            );
            if killed.iter().all(|p| sys.process(*p).is_none()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    for name in ["SingletonLock", "lockfile"] {
        let p = user_data_dir.join(name);
        if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(all(not(unix), not(windows)))]
async fn cleanup_orphan_chrome_for_user_data(_user_data_dir: &Path) {}

/// Trích số phiên bản chính (major >= 90) từ chuỗi version như `"Google Chrome 159.0.8154.113"`.
fn extract_chrome_major_version(version: Option<&str>) -> Option<u32> {
    let raw = version?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut digits = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            if let Ok(n) = digits.parse::<u32>() {
                if n >= 90 {
                    return Some(n);
                }
            }
            digits.clear();
        }
    }
    if !digits.is_empty() {
        if let Ok(n) = digits.parse::<u32>() {
            if n >= 90 {
                return Some(n);
            }
        }
    }
    None
}

/// Dựng User-Agent Chrome sạch (không chứa `HeadlessChrome/`) tương thích từng nền tảng.
fn build_clean_headless_user_agent(version: Option<&str>) -> String {
    let major = extract_chrome_major_version(version).unwrap_or(136);
    #[cfg(target_os = "macos")]
    let platform = "Macintosh; Intel Mac OS X 10_15_7";
    #[cfg(target_os = "windows")]
    let platform = "Windows NT 10.0; Win64; x64";
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let platform = "X11; Linux x86_64";
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    )
}

async fn spawn_chrome_with_cdp(
    browser_exe: &Path,
    browser_version: Option<&str>,
    user_data_dir: &Path,
    mode: BrowserWindowMode,
    mute_audio: bool,
    initial_url: &str,
) -> Result<(Child, String, u16), HubError> {
    // Xóa file DevToolsActivePort cũ nếu còn sót từ lần crash trước.
    let active_port_file = user_data_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&active_port_file);
    cleanup_orphan_chrome_for_user_data(user_data_dir).await;

    let mut cmd = Command::new(browser_exe);
    cmd.arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-default-apps")
        .arg("--disable-sync")
        .arg("--disable-blink-features=AutomationControlled")
        .arg("--disable-background-timer-throttling")
        .arg("--disable-backgrounding-occluded-windows")
        .arg("--disable-renderer-backgrounding")
        .arg("--disable-features=Translate,BackForwardCache,MediaRouter,OptimizationHints,InterestFeedContentSuggestions")
        .arg(initial_url)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    #[cfg(target_os = "linux")]
    cmd.arg("--password-store=basic");

    if mute_audio {
        cmd.arg("--mute-audio");
    }

    if mode == BrowserWindowMode::HeadlessNew {
        let clean_ua = build_clean_headless_user_agent(browser_version);
        cmd.arg("--headless=new")
            .arg("--window-size=1440,900")
            .arg(format!("--user-agent={clean_ua}"));
    }

    let mut child = cmd.spawn().map_err(|e| {
        HubError::Upstream(format!(
            "Không khởi chạy được trình duyệt ({}): {e}",
            browser_exe.display()
        ))
    })?;

    let (ws_tx, mut ws_rx) = mpsc::channel::<String>(1);
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(url) = extract_devtools_ws_from_stderr(&line) {
                    let _ = ws_tx.send(url).await;
                }
            }
        });
    }

    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    let ws_url = loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(HubError::Upstream(format!(
                "Trình duyệt thoát sớm khi khởi chạy (status: {status})"
            )));
        }

        if let Ok(url) = ws_rx.try_recv() {
            break url;
        }

        if let Ok(content) = tokio::fs::read_to_string(&active_port_file).await {
            if let Some(url) = parse_devtools_active_port(&content) {
                break url;
            }
        }

        if Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: LAUNCH_TIMEOUT.as_millis() as u64,
                message: "Quá thời gian chờ Chrome mở cổng CDP remote debugging".to_string(),
            });
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let debug_port = parse_port_from_ws_url(&ws_url).ok_or_else(|| {
        HubError::Upstream(format!("Không trích xuất được port từ CDP URL: {ws_url}"))
    })?;

    Ok((child, ws_url, debug_port))
}

fn extract_devtools_ws_from_stderr(line: &str) -> Option<String> {
    let marker = "DevTools listening on ";
    let idx = line.find(marker)?;
    let url = line[idx + marker.len()..].trim();
    if url.starts_with("ws://") {
        Some(url.to_string())
    } else {
        None
    }
}

fn parse_devtools_active_port(content: &str) -> Option<String> {
    let mut lines = content.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    if path.is_empty() {
        return None;
    }
    let normalized = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    Some(format!("ws://127.0.0.1:{port}{normalized}"))
}

fn parse_port_from_ws_url(ws_url: &str) -> Option<u16> {
    let rest = ws_url.strip_prefix("ws://")?;
    let host_port = rest.split('/').next()?;
    let port_str = host_port.rsplit(':').next()?;
    port_str.parse::<u16>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stderr_and_active_port_urls() {
        let stderr = "DevTools listening on ws://127.0.0.1:54321/devtools/browser/abc-123";
        let url = extract_devtools_ws_from_stderr(stderr).expect("url");
        assert_eq!(url, "ws://127.0.0.1:54321/devtools/browser/abc-123");
        assert_eq!(parse_port_from_ws_url(&url), Some(54321));

        let active = "55555\n/devtools/browser/xyz-999\n";
        assert_eq!(
            parse_devtools_active_port(active).as_deref(),
            Some("ws://127.0.0.1:55555/devtools/browser/xyz-999")
        );
    }

    #[tokio::test]
    async fn managed_login_state_handles_idle_profile() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-login-st-{}", uuid::Uuid::new_v4()));
        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        host.profiles()
            .set_auth_status(ProviderId::Gemini, "main", ProfileAuthStatus::SignedOut)
            .expect("signed out meta");
        host.limits
            .record_auth_signed_out(ProviderId::Gemini, "main", "expired", 1_000)
            .expect("signed out limit");

        assert!(!host.is_login_in_progress(ProviderId::Gemini, "main").await);
        // Không có tiến trình login nào đang mở -> trả false và KHÔNG ghi đè SignedOut.
        let was_running = host
            .complete_managed_login(ProviderId::Gemini, "main")
            .await
            .expect("complete");
        assert!(!was_running);
        assert_eq!(
            host.profiles()
                .get_profile(ProviderId::Gemini, "main")
                .expect("get")
                .expect("some")
                .auth_status,
            ProfileAuthStatus::SignedOut
        );
        assert!(host
            .limits
            .is_signed_out(ProviderId::Gemini, "main")
            .expect("still signed out"));

        // Khi hoàn tất đăng nhập -> meta chuyển SignedIn và limits-state xóa SignedOut về Ok.
        host.mark_login_completed(ProviderId::Gemini, "main");
        assert_eq!(
            host.profiles()
                .get_profile(ProviderId::Gemini, "main")
                .expect("get")
                .expect("some")
                .auth_status,
            ProfileAuthStatus::SignedIn
        );
        let rec = host
            .limits
            .get_record(ProviderId::Gemini, "main")
            .expect("get lim")
            .expect("some lim");
        assert_eq!(rec.status, crate::limits::LimitStatus::Ok);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn preserves_at_least_one_page_target_across_acquire_release_cycles() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-zero-tab-{}", uuid::Uuid::new_v4()));
        if crate::locator::select_best_browser(&tmp).is_none() {
            return;
        }
        let host = ManagedChromeHost::new(ManagedChromeHostConfig::new(&tmp, HubConfig::default()));
        host.profiles()
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");

        let s1 = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                conversation_key: None,
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("acquire 1");
        host.release_surface(&s1.surface_id, false)
            .await
            .expect("release 1");

        let key = ProfileKey::new(ProviderId::Gemini, "main");
        let cdp = {
            let st = host.state.lock().await;
            Arc::clone(&st.processes.get(&key).expect("proc").cdp)
        };
        assert!(
            ManagedChromeHost::count_page_targets(&cdp).await >= 1,
            "Chrome không được rơi về 0 tab sau release(false)"
        );

        let s2 = host
            .acquire_surface(SurfaceAcquireRequest {
                provider: ProviderId::Gemini,
                profile_id: "main".into(),
                conversation_key: Some("conv-a".into()),
                existing_conversation_id: None,
                mode: BrowserWindowMode::HeadlessNew,
            })
            .await
            .expect("acquire 2");
        assert!(ManagedChromeHost::count_page_targets(&cdp).await >= 1);
        host.release_surface(&s2.surface_id, true)
            .await
            .expect("release 2");
        assert!(ManagedChromeHost::count_page_targets(&cdp).await >= 1);

        host.shutdown().await;
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_singleton_lock_symlink_targets() {
        assert_eq!(
            parse_singleton_lock_pid("MacBook-Pro.local-15758"),
            Some(15758)
        );
        assert_eq!(parse_singleton_lock_pid("host-with-dashes-42"), Some(42));
        assert_eq!(parse_singleton_lock_pid("invalid"), None);
        assert_eq!(parse_singleton_lock_pid("host-0"), None);
    }

    #[test]
    fn matches_orphan_chrome_cmdline_cross_platform() {
        let unix_dir = Path::new("/Users/huy/.codex-hub/profiles/gemini/main/user-data");
        assert!(cmdline_matches_orphan_chrome_root(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/Users/huy/.codex-hub/profiles/gemini/main/user-data --headless=new",
            unix_dir
        ));
        assert!(!cmdline_matches_orphan_chrome_root(
            "Google Chrome Helper --type=renderer --user-data-dir=/Users/huy/.codex-hub/profiles/gemini/main/user-data",
            unix_dir
        ));
        assert!(!cmdline_matches_orphan_chrome_root(
            "Google Chrome --user-data-dir=/Users/huy/.codex-hub/profiles/gemini/main/user-data-2",
            unix_dir
        ));

        let win_dir = Path::new(r"C:\Users\huy\.codex-hub\profiles\chatgpt\main\user-data");
        assert!(cmdline_matches_orphan_chrome_root(
            r#""C:\Program Files\Google\Chrome\Application\chrome.exe" "--user-data-dir=C:\Users\huy\.codex-hub\profiles\chatgpt\main\user-data" --headless=new"#,
            win_dir
        ));
        assert!(cmdline_matches_orphan_chrome_root(
            r#"chrome.exe --user-data-dir="c:/users/huy/.codex-hub/profiles/chatgpt/main/user-data" --headless=new"#,
            win_dir
        ));
        assert!(!cmdline_matches_orphan_chrome_root(
            r#"chrome.exe --type=gpu-process --user-data-dir="C:\Users\huy\.codex-hub\profiles\chatgpt\main\user-data""#,
            win_dir
        ));
    }

    #[test]
    fn resolves_and_protects_headed_window_mode() {
        // 1. strict_mode = true cho phép hạ cấp Headed -> HeadlessNew khi user bấm Ẩn Browser.
        assert_eq!(
            resolve_effective_window_mode(BrowserWindowMode::HeadlessNew, true, true),
            BrowserWindowMode::HeadlessNew
        );
        assert!(!can_reuse_process_mode(
            BrowserWindowMode::Headed,
            BrowserWindowMode::HeadlessNew,
            true
        ));

        // 2. strict_mode = false giữ nguyên tiến trình Headed đang sống khi turn xin HeadlessNew.
        assert!(can_reuse_process_mode(
            BrowserWindowMode::Headed,
            BrowserWindowMode::HeadlessNew,
            false
        ));

        // 3. prefer_headed = true tự nâng HeadlessNew -> Headed ở acquire_surface.
        assert_eq!(
            resolve_effective_window_mode(BrowserWindowMode::HeadlessNew, true, false),
            BrowserWindowMode::Headed
        );

        // 4. requested_mode = Headed nâng từ HeadlessNew -> Headed (không tái sử dụng HeadlessNew).
        assert_eq!(
            resolve_effective_window_mode(BrowserWindowMode::Headed, false, false),
            BrowserWindowMode::Headed
        );
        assert!(!can_reuse_process_mode(
            BrowserWindowMode::HeadlessNew,
            BrowserWindowMode::Headed,
            false
        ));
    }

    #[test]
    fn builds_clean_headless_user_agent_without_headless_marker() {
        assert_eq!(
            extract_chrome_major_version(Some("Google Chrome 159.0.8154.113")),
            Some(159)
        );
        assert_eq!(
            extract_chrome_major_version(Some("138.0.7204.50")),
            Some(138)
        );
        assert_eq!(extract_chrome_major_version(Some("build 12")), None);
        assert_eq!(extract_chrome_major_version(None), None);

        let ua = build_clean_headless_user_agent(Some("Google Chrome 159.0.8154.113"));
        assert!(ua.contains("Chrome/159.0.0.0"));
        assert!(!ua.to_ascii_lowercase().contains("headless"));

        let fallback_ua = build_clean_headless_user_agent(None);
        assert!(fallback_ua.contains("Chrome/136.0.0.0"));
        assert!(!fallback_ua.to_ascii_lowercase().contains("headless"));
    }

    #[test]
    fn computes_two_tier_idle_ttl_and_protects_headed_and_busy_processes() {
        let speech_idle = TargetMeta {
            target_id: "t1".into(),
            conversation_key: Some(EPHEMERAL_SPEECH_CONV_KEY.into()),
            in_use: false,
            last_used_at_ms: 1_000,
        };
        let chat_idle = TargetMeta {
            target_id: "t2".into(),
            conversation_key: Some("thread-123".into()),
            in_use: false,
            last_used_at_ms: 1_000,
        };
        let busy = TargetMeta {
            target_id: "t3".into(),
            conversation_key: Some(EPHEMERAL_SPEECH_CONV_KEY.into()),
            in_use: true,
            last_used_at_ms: 1_000,
        };
        let untracked_idle = TargetMeta {
            target_id: "t4".into(),
            conversation_key: None,
            in_use: false,
            last_used_at_ms: 1_000,
        };

        // 1. Tiến trình rỗng -> TTL ephemeral (3p / 1p).
        assert_eq!(
            compute_process_idle_ttl_ms(BrowserWindowMode::HeadlessNew, [].iter(), false),
            Some(DEFAULT_CHROME_EPHEMERAL_IDLE_TTL_MS)
        );
        assert_eq!(
            compute_process_idle_ttl_ms(BrowserWindowMode::HeadlessNew, [].iter(), true),
            Some(LOW_RESOURCE_CHROME_EPHEMERAL_IDLE_TTL_MS)
        );

        // 2. Chỉ giữ tab AI Studio TTS hoặc tab không gắn conversation -> TTL ephemeral (3p / 1p).
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::HeadlessNew,
                [&speech_idle, &untracked_idle].into_iter(),
                false
            ),
            Some(DEFAULT_CHROME_EPHEMERAL_IDLE_TTL_MS)
        );
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::HeadlessNew,
                [&speech_idle].into_iter(),
                true
            ),
            Some(LOW_RESOURCE_CHROME_EPHEMERAL_IDLE_TTL_MS)
        );

        // 3. Có tab hội thoại Chat (kể cả kèm tab TTS) -> TTL chat (8p / 4p).
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::HeadlessNew,
                [&speech_idle, &chat_idle].into_iter(),
                false
            ),
            Some(DEFAULT_CHROME_CHAT_IDLE_TTL_MS)
        );
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::HeadlessNew,
                [&chat_idle].into_iter(),
                true
            ),
            Some(LOW_RESOURCE_CHROME_CHAT_IDLE_TTL_MS)
        );

        // 4. Cửa sổ Headed -> không bao giờ tự đóng.
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::Headed,
                [&speech_idle].into_iter(),
                true
            ),
            None
        );

        // 5. Còn target đang in_use -> không bao giờ tự đóng.
        assert_eq!(
            compute_process_idle_ttl_ms(
                BrowserWindowMode::HeadlessNew,
                [&chat_idle, &busy].into_iter(),
                true
            ),
            None
        );
    }
}
