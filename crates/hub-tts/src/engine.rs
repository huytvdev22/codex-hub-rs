//! `VieNeuTtsProvider` — quản lý vòng đời tiến trình phụ `vieneu serve` on-demand và proxy streaming.

use crate::installer::{
    compute_tts_disk_bytes, install_binary_and_model, is_binary_installed, is_model_installed,
    load_voices_catalog, normalize_tts_model, read_installed_version, tts_root_dir,
    vieneu_binary_path, VIENEU_RELEASE_TAG,
};
use crate::markdown_speech::markdown_to_speech;
use async_trait::async_trait;
use futures_util::StreamExt;
use hub_core::{
    HubError, LocalTtsProvider, TtsAudioStream, TtsConfig, TtsInstallSummary, TtsStatusSnapshot,
    TtsSynthesizeInput, TtsSynthesizeOutput,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::process::Child;
use tokio::sync::{mpsc, Mutex};
use tracing::{info, warn};

const LOW_RESOURCE_MAX_TTL_SECS: u64 = 90;
const SIDECAR_READY_TIMEOUT: Duration = Duration::from_secs(25);
const SIDECAR_POLL_INTERVAL: Duration = Duration::from_millis(150);
const STREAM_HEADERS_TIMEOUT: Duration = Duration::from_secs(60);
const STREAM_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_SAMPLE_RATE_TURBO: u32 = 48_000;
const DEFAULT_SAMPLE_RATE_NANO: u32 = 24_000;

struct SidecarRuntime {
    child: Child,
    port: u16,
    model: String,
    device: String,
    last_used_at: Instant,
}

#[derive(Clone)]
struct InstallState {
    phase: String,
    progress_pct: u8,
    message: Option<String>,
    last_error: Option<String>,
}

impl Default for InstallState {
    fn default() -> Self {
        Self {
            phase: "idle".to_string(),
            progress_pct: 0,
            message: None,
            last_error: None,
        }
    }
}

#[derive(Clone)]
struct RuntimeConfig {
    cfg: TtsConfig,
    low_resource: bool,
}

/// Guard RAII giữ đếm số request TTS đang hoạt động và cập nhật mốc hoạt động gần nhất
/// mà không cần giữ lock `sidecar` trong suốt vòng đời stream.
struct ActiveRequestGuard {
    active_requests: Arc<AtomicUsize>,
    last_activity: Arc<std::sync::Mutex<Instant>>,
}

impl ActiveRequestGuard {
    fn acquire(
        active_requests: &Arc<AtomicUsize>,
        last_activity: &Arc<std::sync::Mutex<Instant>>,
    ) -> Self {
        active_requests.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = last_activity.lock() {
            *g = Instant::now();
        }
        Self {
            active_requests: Arc::clone(active_requests),
            last_activity: Arc::clone(last_activity),
        }
    }

    fn touch(&self) {
        if let Ok(mut g) = self.last_activity.lock() {
            *g = Instant::now();
        }
    }
}

impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        self.touch();
        self.active_requests.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Implementation chính của `LocalTtsProvider` dùng sidecar `VieNeu-TTS-Rust`.
pub struct VieNeuTtsProvider {
    hub_home: PathBuf,
    tts_dir: PathBuf,
    config: Arc<RwLock<RuntimeConfig>>,
    install_state: Arc<RwLock<InstallState>>,
    install_lock: Mutex<()>,
    sidecar: Mutex<Option<SidecarRuntime>>,
    http: reqwest::Client,
    stream_http: reqwest::Client,
    stream_chunk_idle_timeout: Duration,
    active_requests: Arc<AtomicUsize>,
    last_activity: Arc<std::sync::Mutex<Instant>>,
    override_base_url: Option<String>,
}

impl VieNeuTtsProvider {
    pub fn new(hub_home: impl AsRef<Path>, cfg: TtsConfig) -> Self {
        let hub_home = hub_home.as_ref().to_path_buf();
        let tts_dir = tts_root_dir(&hub_home);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(180))
            .build()
            .unwrap_or_default();
        // Client riêng cho streaming: không đặt hard total timeout toàn phần,
        // thay bằng timeout kết nối + headers + per-chunk idle timeout.
        let stream_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            hub_home,
            tts_dir,
            config: Arc::new(RwLock::new(RuntimeConfig {
                cfg,
                low_resource: false,
            })),
            install_state: Arc::new(RwLock::new(InstallState::default())),
            install_lock: Mutex::new(()),
            sidecar: Mutex::new(None),
            http,
            stream_http,
            stream_chunk_idle_timeout: STREAM_CHUNK_IDLE_TIMEOUT,
            active_requests: Arc::new(AtomicUsize::new(0)),
            last_activity: Arc::new(std::sync::Mutex::new(Instant::now())),
            override_base_url: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_mock_server(
        hub_home: impl AsRef<Path>,
        cfg: TtsConfig,
        base_url: String,
    ) -> Self {
        let mut p = Self::new(hub_home, cfg);
        p.override_base_url = Some(base_url);
        p
    }

    #[cfg(test)]
    fn with_stream_chunk_idle_timeout(mut self, timeout: Duration) -> Self {
        self.stream_chunk_idle_timeout = timeout;
        self
    }

    fn touch_activity(&self) {
        if let Ok(mut g) = self.last_activity.lock() {
            *g = Instant::now();
        }
    }

    fn current_config(&self) -> RuntimeConfig {
        self.config
            .read()
            .map(|g| g.clone())
            .unwrap_or(RuntimeConfig {
                cfg: TtsConfig::default(),
                low_resource: false,
            })
    }

    fn effective_ttl_secs(&self) -> u64 {
        let rc = self.current_config();
        let raw = rc.cfg.idle_ttl_secs.max(30);
        if rc.low_resource {
            raw.min(LOW_RESOURCE_MAX_TTL_SECS)
        } else {
            raw
        }
    }

    fn should_use_gpu(device: &str) -> bool {
        match device.trim().to_ascii_lowercase().as_str() {
            "gpu" | "metal" | "cuda" => true,
            "cpu" => false,
            _ => cfg!(all(target_os = "macos", target_arch = "aarch64")),
        }
    }

    fn resolve_sample_rate(model: &str) -> u32 {
        if normalize_tts_model(model) == "nano" {
            DEFAULT_SAMPLE_RATE_NANO
        } else {
            DEFAULT_SAMPLE_RATE_TURBO
        }
    }

    fn set_install_progress(&self, phase: &str, pct: u8, msg: Option<String>, err: Option<String>) {
        if let Ok(mut g) = self.install_state.write() {
            g.phase = phase.to_string();
            g.progress_pct = pct;
            g.message = msg;
            g.last_error = err;
        }
    }

    async fn kill_sidecar(slot: &mut Option<SidecarRuntime>) {
        if let Some(mut rt) = slot.take() {
            let _ = rt.child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), rt.child.wait()).await;
            info!(port = rt.port, model = %rt.model, "Đã tắt sidecar VieNeu-TTS để giải phóng RAM");
        }
    }

    fn pick_free_loopback_port() -> Result<u16, HubError> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| HubError::Internal(format!("Không tìm được cổng loopback trống: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| HubError::Internal(format!("Không đọc được địa chỉ loopback: {e}")))?
            .port();
        Ok(port)
    }

    async fn spawn_and_wait(&self, model: &str, use_gpu: bool) -> Result<SidecarRuntime, HubError> {
        let bin = vieneu_binary_path(&self.tts_dir);
        let port = Self::pick_free_loopback_port()?;
        let inner_idle = self.effective_ttl_secs().min(60);

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.arg("serve")
            .arg("--home")
            .arg(&self.tts_dir)
            .arg("--model")
            .arg(model)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("--idle-timeout")
            .arg(inner_idle.to_string())
            .arg(if use_gpu { "--gpu" } else { "--cpu" })
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| HubError::Upstream(format!("Không khởi chạy được VieNeu sidecar: {e}")))?;

        let health_url = format!("http://127.0.0.1:{port}/health");
        let start = Instant::now();
        loop {
            if let Ok(Some(exit_status)) = child.try_wait() {
                let stderr_msg = read_child_stderr(&mut child).await;
                return Err(HubError::Upstream(format!(
                    "VieNeu sidecar thoát sớm ({exit_status}): {}",
                    stderr_msg.trim()
                )));
            }
            if let Ok(resp) = self
                .http
                .get(&health_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
            {
                if resp.status().is_success() {
                    info!(port, model, use_gpu, "Sidecar VieNeu-TTS đã sẵn sàng");
                    return Ok(SidecarRuntime {
                        child,
                        port,
                        model: model.to_string(),
                        device: if use_gpu { "gpu" } else { "cpu" }.to_string(),
                        last_used_at: Instant::now(),
                    });
                }
            }
            if start.elapsed() >= SIDECAR_READY_TIMEOUT {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                return Err(HubError::Upstream(
                    "Quá thời gian chờ VieNeu sidecar khởi động.".to_string(),
                ));
            }
            tokio::time::sleep(SIDECAR_POLL_INTERVAL).await;
        }
    }

    async fn ensure_base_url(&self) -> Result<(String, String, String, f32), HubError> {
        let rc = self.current_config();
        let model = normalize_tts_model(&rc.cfg.model);
        let voice = if rc.cfg.voice.trim().is_empty() {
            "Hải Đăng".to_string()
        } else {
            rc.cfg.voice.clone()
        };
        let speed = rc.cfg.speed.clamp(0.5, 2.0);

        if let Some(mock_url) = &self.override_base_url {
            return Ok((mock_url.clone(), model, voice, speed));
        }

        if !is_binary_installed(&self.tts_dir) || !is_model_installed(&self.tts_dir, &model) {
            return Err(HubError::InvalidRequest(
                "Chưa cài đặt VieNeu-TTS cục bộ. Hãy mở Settings → Giọng nói để tải gói TTS."
                    .to_string(),
            ));
        }

        let want_gpu = Self::should_use_gpu(&rc.cfg.device);
        let desired_device = if want_gpu { "gpu" } else { "cpu" };

        let mut guard = self.sidecar.lock().await;
        if let Some(rt) = guard.as_mut() {
            let alive = rt.child.try_wait().ok().flatten().is_none();
            if alive && rt.model == model && rt.device == desired_device {
                rt.last_used_at = Instant::now();
                self.touch_activity();
                return Ok((format!("http://127.0.0.1:{}", rt.port), model, voice, speed));
            }
            Self::kill_sidecar(&mut guard).await;
        }

        let rt = match self.spawn_and_wait(&model, want_gpu).await {
            Ok(rt) => rt,
            Err(err) if want_gpu => {
                warn!(error = %err, "Khởi chạy VieNeu với GPU thất bại, tự lùi về CPU");
                self.spawn_and_wait(&model, false).await?
            }
            Err(err) => return Err(err),
        };
        let base_url = format!("http://127.0.0.1:{}", rt.port);
        self.touch_activity();
        *guard = Some(rt);
        Ok((base_url, model, voice, speed))
    }

    fn prepare_input(
        input: &TtsSynthesizeInput,
        default_voice: &str,
        default_speed: f32,
    ) -> Result<(String, String, f32, String, &'static str), HubError> {
        let cleaned = if input.preprocess_markdown {
            markdown_to_speech(&input.text)
        } else {
            input.text.trim().to_string()
        };
        if cleaned.is_empty() {
            return Err(HubError::InvalidRequest(
                "Nội dung cần đọc bị rỗng sau khi lọc Markdown.".to_string(),
            ));
        }
        let voice = input
            .voice
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_voice)
            .to_string();
        let speed = input.speed.unwrap_or(default_speed).clamp(0.5, 2.0);
        let format = match input.format.trim().to_ascii_lowercase().as_str() {
            "pcm" => ("pcm".to_string(), "audio/pcm"),
            _ => ("wav".to_string(), "audio/wav"),
        };
        Ok((cleaned, voice, speed, format.0, format.1))
    }
}

async fn read_child_stderr(child: &mut Child) -> String {
    use tokio::io::AsyncReadExt;
    let Some(mut stderr) = child.stderr.take() else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), stderr.read_to_end(&mut buf)).await;
    let s = String::from_utf8_lossy(&buf);
    s.lines()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ")
}

#[async_trait]
impl LocalTtsProvider for VieNeuTtsProvider {
    fn engine_id(&self) -> &'static str {
        "vieneu"
    }

    fn status(&self) -> TtsStatusSnapshot {
        let rc = self.current_config();
        let model = normalize_tts_model(&rc.cfg.model);
        let binary_installed = is_binary_installed(&self.tts_dir);
        let model_installed = is_model_installed(&self.tts_dir, &model);
        let (sidecar_running, sidecar_port) = self
            .sidecar
            .try_lock()
            .ok()
            .and_then(|g| g.as_ref().map(|rt| (true, Some(rt.port))))
            .unwrap_or((false, None));
        let install = self
            .install_state
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let voices = load_voices_catalog(&self.tts_dir);

        TtsStatusSnapshot {
            engine: "vieneu".to_string(),
            enabled: rc.cfg.enabled,
            ready: binary_installed && model_installed,
            binary_installed,
            binary_version: read_installed_version(&self.tts_dir),
            model_installed,
            sidecar_running,
            sidecar_port,
            tts_dir: self.tts_dir.display().to_string(),
            total_disk_bytes: compute_tts_disk_bytes(&self.hub_home),
            model,
            voice: rc.cfg.voice,
            speed: rc.cfg.speed,
            device: rc.cfg.device,
            idle_ttl_secs: self.effective_ttl_secs(),
            install_phase: install.phase,
            install_progress_pct: install.progress_pct,
            install_message: install.message,
            last_error: install.last_error,
            voices,
        }
    }

    fn update_config(&self, config: TtsConfig, low_resource: bool) {
        if let Ok(mut g) = self.config.write() {
            g.cfg = config;
            g.low_resource = low_resource;
        }
    }

    async fn install(&self, model: Option<String>) -> Result<TtsInstallSummary, HubError> {
        let _lock = self.install_lock.lock().await;
        let current_model = self.current_config().cfg.model;
        let target_model = normalize_tts_model(model.as_deref().unwrap_or(&current_model));
        // Tránh khóa file binary trên Windows nếu sidecar đang chạy.
        {
            let mut guard = self.sidecar.lock().await;
            Self::kill_sidecar(&mut guard).await;
        }

        let res = install_binary_and_model(
            &self.tts_dir,
            &target_model,
            &self.http,
            |phase, pct, msg| {
                self.set_install_progress(phase, pct, Some(msg), None);
            },
        )
        .await;

        match res {
            Ok((binary_downloaded, model_downloaded, total_bytes_written)) => {
                self.set_install_progress("ready", 100, Some("Sẵn sàng.".to_string()), None);
                Ok(TtsInstallSummary {
                    binary_downloaded,
                    model_downloaded,
                    binary_version: VIENEU_RELEASE_TAG.to_string(),
                    model: target_model,
                    total_bytes_written,
                    status: self.status(),
                })
            }
            Err(err) => {
                self.set_install_progress("error", 0, None, Some(err.to_string()));
                Err(err)
            }
        }
    }

    async fn uninstall(&self) -> Result<u64, HubError> {
        let _lock = self.install_lock.lock().await;
        {
            let mut guard = self.sidecar.lock().await;
            Self::kill_sidecar(&mut guard).await;
        }
        let freed = compute_tts_disk_bytes(&self.hub_home);
        if self.tts_dir.exists() {
            std::fs::remove_dir_all(&self.tts_dir)?;
        }
        self.set_install_progress("idle", 0, None, None);
        Ok(freed)
    }

    async fn synthesize(&self, input: TtsSynthesizeInput) -> Result<TtsSynthesizeOutput, HubError> {
        let start = Instant::now();
        let _req_guard = ActiveRequestGuard::acquire(&self.active_requests, &self.last_activity);
        let (base_url, model, def_voice, def_speed) = self.ensure_base_url().await?;
        let (cleaned_text, voice, speed, format, content_type) =
            Self::prepare_input(&input, &def_voice, def_speed)?;

        let url = format!("{base_url}/v1/audio/speech");
        let resp = self
            .http
            .post(&url)
            .json(&serde_json::json!({
                "input": cleaned_text,
                "voice": voice,
                "response_format": format,
                "speed": speed,
                "stream": false,
            }))
            .send()
            .await
            .map_err(|e| HubError::Upstream(format!("Lỗi gọi VieNeu /v1/audio/speech: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(HubError::Upstream(format!(
                "VieNeu /v1/audio/speech trả lỗi {status}: {body}"
            )));
        }

        let audio_bytes = resp
            .bytes()
            .await
            .map_err(|e| HubError::Upstream(format!("Lỗi đọc audio từ VieNeu: {e}")))?
            .to_vec();

        if let Some(rt) = self.sidecar.lock().await.as_mut() {
            rt.last_used_at = Instant::now();
        }
        self.touch_activity();

        Ok(TtsSynthesizeOutput {
            audio_bytes,
            content_type: content_type.to_string(),
            format,
            sample_rate: Self::resolve_sample_rate(&model),
            voice,
            cleaned_text,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn synthesize_stream(
        &self,
        input: TtsSynthesizeInput,
    ) -> Result<TtsAudioStream, HubError> {
        let req_guard = ActiveRequestGuard::acquire(&self.active_requests, &self.last_activity);
        let (base_url, model, def_voice, def_speed) = self.ensure_base_url().await?;
        let (cleaned_text, voice, speed, format, content_type) =
            Self::prepare_input(&input, &def_voice, def_speed)?;

        let url = format!("{base_url}/v1/audio/speech");
        let send_fut = self
            .stream_http
            .post(&url)
            .json(&serde_json::json!({
                "input": cleaned_text,
                "voice": voice,
                "response_format": format,
                "speed": speed,
                "stream": true,
            }))
            .send();
        let resp = tokio::time::timeout(STREAM_HEADERS_TIMEOUT, send_fut)
            .await
            .map_err(|_| {
                HubError::Upstream("Quá thời gian chờ phản hồi đầu tiên từ VieNeu TTS.".to_string())
            })?
            .map_err(|e| HubError::Upstream(format!("Lỗi stream VieNeu /v1/audio/speech: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(HubError::Upstream(format!(
                "VieNeu /v1/audio/speech (stream) trả lỗi {status}: {body}"
            )));
        }

        let (tx, rx) = mpsc::channel::<Result<Vec<u8>, HubError>>(16);
        let mut byte_stream = resp.bytes_stream();
        let chunk_idle_timeout = self.stream_chunk_idle_timeout;
        req_guard.touch();
        tokio::spawn(async move {
            let _guard = req_guard;
            loop {
                // Thức dậy ngay khi client ngắt/Stop thay vì chờ chunk tiếp theo hoặc timeout.
                let next_item = tokio::select! {
                    _ = tx.closed() => break,
                    item = tokio::time::timeout(chunk_idle_timeout, byte_stream.next()) => item,
                };
                match next_item {
                    Ok(Some(Ok(chunk))) => {
                        _guard.touch();
                        if !chunk.is_empty() && tx.send(Ok(chunk.to_vec())).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(Err(e))) => {
                        let _ = tx
                            .send(Err(HubError::Upstream(format!(
                                "Lỗi luồng audio VieNeu: {e}"
                            ))))
                            .await;
                        break;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        let _ = tx
                            .send(Err(HubError::Upstream(
                                "Quá thời gian chờ dữ liệu âm thanh tiếp theo từ VieNeu."
                                    .to_string(),
                            )))
                            .await;
                        break;
                    }
                }
            }
        });

        Ok(TtsAudioStream {
            content_type: content_type.to_string(),
            format,
            sample_rate: Self::resolve_sample_rate(&model),
            voice,
            cleaned_text,
            chunks: rx,
        })
    }

    async fn evict_idle(&self) -> bool {
        if self.active_requests.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let ttl = Duration::from_secs(self.effective_ttl_secs());
        let mut guard = self.sidecar.lock().await;
        // Kiểm tra lại sau khi giữ lock để tránh TOCTOU race với request vừa vào.
        if self.active_requests.load(Ordering::SeqCst) > 0 {
            return false;
        }
        if let Some(rt) = guard.as_ref() {
            let last_activity = self
                .last_activity
                .lock()
                .map(|g| *g)
                .unwrap_or(rt.last_used_at);
            let last_used = rt.last_used_at.max(last_activity);
            if last_used.elapsed() >= ttl {
                Self::kill_sidecar(&mut guard).await;
                return true;
            }
        }
        false
    }

    async fn shutdown(&self) {
        let mut guard = self.sidecar.lock().await;
        Self::kill_sidecar(&mut guard).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn spawn_mock_vieneu() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let body = b"RIFFmockwavdata";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(body).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn synthesize_and_stream_against_mock_sidecar() {
        let (url, handle) = spawn_mock_vieneu().await;
        let tmp = std::env::temp_dir().join(format!("codex-hub-tts-test-{}", std::process::id()));
        let provider = VieNeuTtsProvider::with_mock_server(&tmp, TtsConfig::default(), url);

        let out = provider
            .synthesize(TtsSynthesizeInput {
                text: "## Xin chào\nMình đã sửa `ToggleSwitch`.".into(),
                voice: None,
                speed: Some(1.25),
                format: "wav".into(),
                preprocess_markdown: true,
                stream: false,
            })
            .await
            .unwrap();
        assert_eq!(out.audio_bytes, b"RIFFmockwavdata");
        assert!(out.cleaned_text.contains("Xin chào."));
        assert!(out.cleaned_text.contains("ToggleSwitch"));
        assert_eq!(out.sample_rate, 48_000);

        let mut stream = provider
            .synthesize_stream(TtsSynthesizeInput {
                text: "Đọc luồng thử nghiệm".into(),
                voice: Some("Adam bựa".into()),
                speed: None,
                format: "pcm".into(),
                preprocess_markdown: true,
                stream: true,
            })
            .await
            .unwrap();
        assert_eq!(stream.voice, "Adam bựa");
        assert_eq!(stream.content_type, "audio/pcm");
        let mut collected = Vec::new();
        while let Some(chunk) = stream.chunks.recv().await {
            collected.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(collected, b"RIFFmockwavdata");

        handle.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    async fn spawn_stall_mock_vieneu() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.flush().await;
            // Giữ kết nối mở nhưng không gửi thêm chunk để kiểm thử timeout & active guard.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn active_request_guard_blocks_evict_idle_and_releases_on_stream_end() {
        let (url, handle) = spawn_stall_mock_vieneu().await;
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-tts-guard-test-{}", std::process::id()));
        let provider = VieNeuTtsProvider::with_mock_server(&tmp, TtsConfig::default(), url)
            .with_stream_chunk_idle_timeout(Duration::from_secs(2));

        // Giả lập sidecar đã quá hạn idle TTL.
        let mut dummy_cmd = if cfg!(target_os = "windows") {
            let mut c = tokio::process::Command::new("cmd");
            c.args(["/C", "timeout /t 10 /nobreak >nul"]);
            c
        } else {
            let mut c = tokio::process::Command::new("sleep");
            c.arg("10");
            c
        };
        let child = dummy_cmd.kill_on_drop(true).spawn().unwrap();
        {
            let mut guard = provider.sidecar.lock().await;
            *guard = Some(SidecarRuntime {
                child,
                port: 0,
                model: "q8".to_string(),
                device: "cpu".to_string(),
                last_used_at: Instant::now() - Duration::from_secs(3600),
            });
        }

        // Bắt đầu stream: active_requests > 0, evict_idle không được giết sidecar.
        let mut stream = provider
            .synthesize_stream(TtsSynthesizeInput {
                text: "Giữ sidecar khi đang stream".into(),
                voice: None,
                speed: None,
                format: "pcm".into(),
                preprocess_markdown: false,
                stream: true,
            })
            .await
            .unwrap();
        assert_eq!(provider.active_requests.load(Ordering::SeqCst), 1);
        let first_chunk = stream.chunks.recv().await.unwrap().unwrap();
        assert_eq!(first_chunk, b"abcd");

        // Cố tình đẩy mốc last_activity lùi xa quá TTL để chắc chắn guard mới là thứ chặn evict.
        if let Ok(mut g) = provider.last_activity.lock() {
            *g = Instant::now() - Duration::from_secs(3600);
        }
        assert!(!provider.evict_idle().await);
        assert!(provider.sidecar.lock().await.is_some());

        // Drop receiver sớm → task stream phải tự thoát và trả active_requests về 0.
        drop(stream);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(provider.active_requests.load(Ordering::SeqCst), 0);

        handle.abort();
        provider.shutdown().await;
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn synthesize_stream_errors_on_chunk_idle_timeout() {
        let (url, handle) = spawn_stall_mock_vieneu().await;
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-tts-timeout-test-{}", std::process::id()));
        let provider = VieNeuTtsProvider::with_mock_server(&tmp, TtsConfig::default(), url)
            .with_stream_chunk_idle_timeout(Duration::from_millis(120));

        let mut stream = provider
            .synthesize_stream(TtsSynthesizeInput {
                text: "Kiểm thử timeout từng chunk".into(),
                voice: None,
                speed: None,
                format: "pcm".into(),
                preprocess_markdown: false,
                stream: true,
            })
            .await
            .unwrap();
        let first = stream.chunks.recv().await.unwrap().unwrap();
        assert_eq!(first, b"abcd");
        let second = stream.chunks.recv().await.unwrap();
        assert!(second.is_err(), "phải báo lỗi idle timeout thay vì treo");
        assert!(stream.chunks.recv().await.is_none());

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(provider.active_requests.load(Ordering::SeqCst), 0);

        handle.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
