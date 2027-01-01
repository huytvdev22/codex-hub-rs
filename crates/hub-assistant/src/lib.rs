//! Dịch vụ trợ lý cục bộ chạy **in-process** trên cùng `WebTurnEngine`.
//! Tách biệt namespace hội thoại (`assistant:...`) với Codex CLI.

pub mod agents;
pub mod async_jobs;
pub mod desktop_tools;
mod harness;
pub mod learning_tools;
pub mod local_tools;
pub mod mcp_runtime;
pub mod media_inbox;
pub mod memory;
pub mod personalization;
pub mod scheduler;
pub mod self_tools;
mod side_question;
pub mod skills;
pub mod store;
pub mod system_tools;
mod tool_dispatch;
mod tool_output_store;
mod turn_loop;
mod types;
mod workspace_env;

pub use agents::{
    default_specialist_agents, normalize_agent_handle, sanitize_agent_id, AgentProfile,
    AgentsStore, UpsertAgentInput, AGENTS_CONFIG_FILE, AGENTS_DIR_NAME,
};
pub use async_jobs::{
    AgentDelegationJobSpec, AsyncExecManager, AsyncJobContext, AsyncJobRecord, AsyncJobStatus,
};
pub use desktop_tools::DesktopBuiltinTools;
pub use harness::{
    apply_parsed_step_note, apply_step_note_with_commentary_fallback, is_turn_error_summary,
};
pub use hub_protocol::{
    parse_step_note_content, ParsedStepNote, StepChecklistItem, StepChecklistStatus,
};
pub use mcp_runtime::BuiltinToolProvider;
pub use media_inbox::{
    resolve_safe_inbox_file, save_desktop_image_to_inbox, stage_local_file_in_inbox,
    ChatAttachment, IncomingDesktopImage,
};
pub use memory::{MemoryFiles, MemoryFilesStore, MemoryTab, MEMORY_ARCHIVE_FILE, MEMORY_DIR_NAME};
pub use personalization::{PersonalizationConfig, PersonalizationStore, PERSONALIZATION_FILE};
pub use scheduler::{
    compute_next_run_ms, execute_schedule_job, run_pre_command, run_pre_script, CronFileLock,
    NewScheduleInput, ScheduleDeliverySink, ScheduleEntry, ScheduleStore, DEFAULT_TIMEZONE,
    SCHEDULES_FILE,
};
pub use self_tools::HubSelfBuiltinTools;
pub use skills::{
    SkillItem, SkillsConfig, SkillsManager, SkillsSnapshot, SuggestedSkillDir, SKILLS_CONFIG_FILE,
};
pub use store::{
    fold_vietnamese_search, AssistantMessageRecord, AssistantProjectRecord, AssistantStore,
    MemorySearchBackend, MemorySearchHit, NewAssistantMessage, SessionSearchHit, SqliteFts5Backend,
    ASSISTANT_DB_FILE,
};
pub use system_tools::{
    list_system_mcp_servers, load_system_mcp_config, save_system_mcp_config, HubMediaBuiltinTools,
    HubWebBuiltinTools, SystemMcpConfig, SystemMcpServerInfo, SystemMcpToolInfo,
    SYSTEM_MCP_CONFIG_FILE, SYSTEM_MCP_MEDIA_ID, SYSTEM_MCP_SELF_ID, SYSTEM_MCP_WEB_ID,
    TOOL_HUB_CONTROL, TOOL_HUB_HELP, TOOL_MEDIA_TRANSCRIBE_AUDIO,
};
pub use types::*;
use workspace_env::unix_now_ms;
pub use workspace_env::{
    capture_workspace_git_snapshot, collect_git_context_summary, diff_workspace_git_snapshots,
};

use hub_core::{
    atomic_write_private_file, ensure_private_dir, HubError, ImageTurnInput, ImageTurnOutput,
    LocalTtsProvider, ProviderId, SpeechTranscriptionProvider,
};
use hub_turn_engine::{ModelCatalogEntry, WebTurnEngine};
use mcp_runtime::{compute_mcp_config_fingerprint, discover_enabled_mcp_tools, McpToolCatalog};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Dịch vụ Assistant dùng chung cho `/clients/assistant/v1/*`, Desktop Chat, `hub-telegram` và Cron.
#[derive(Clone)]
pub struct AssistantService {
    pub(crate) hub_home: PathBuf,
    pub(crate) engine: Arc<WebTurnEngine>,
    pub(crate) store: Option<Arc<AssistantStore>>,
    pub(crate) mcp_cache: Arc<tokio::sync::Mutex<Option<CachedMcpCatalog>>>,
    pub(crate) unlocked_tools_by_thread: Arc<tokio::sync::Mutex<HashMap<String, Vec<String>>>>,
    pub(crate) delivery_sink: Arc<std::sync::Mutex<Option<Arc<dyn ScheduleDeliverySink>>>>,
    pub(crate) scheduler_stop_tx: Arc<std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>>,
    pub(crate) scheduler_run_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    pub(crate) active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
    pub(crate) async_jobs: Arc<AsyncExecManager>,
    pub(crate) stt_provider: Arc<std::sync::RwLock<Option<Arc<dyn SpeechTranscriptionProvider>>>>,
    pub(crate) tts_provider: Arc<std::sync::RwLock<Option<Arc<dyn LocalTtsProvider>>>>,
}

impl AssistantService {
    pub fn new(hub_home: impl Into<PathBuf>, engine: Arc<WebTurnEngine>) -> Self {
        let home: PathBuf = hub_home.into();
        let store = match AssistantStore::open(&home) {
            Ok(s) => Some(Arc::new(s)),
            Err(err) => {
                eprintln!("[hub-assistant] Cảnh báo: không mở được assistant.db: {err}");
                None
            }
        };
        let (realtime_tx, _) = tokio::sync::broadcast::channel(256);
        let async_jobs = Arc::new(AsyncExecManager::with_realtime_and_store(
            realtime_tx.clone(),
            store.clone(),
        ));
        Self {
            hub_home: home,
            engine,
            store,
            mcp_cache: Arc::new(tokio::sync::Mutex::new(None)),
            unlocked_tools_by_thread: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            delivery_sink: Arc::new(std::sync::Mutex::new(None)),
            scheduler_stop_tx: Arc::new(std::sync::Mutex::new(None)),
            scheduler_run_lock: Arc::new(tokio::sync::Mutex::new(())),
            realtime_tx,
            active_turns: Arc::new(std::sync::Mutex::new(HashMap::new())),
            async_jobs,
            stt_provider: Arc::new(std::sync::RwLock::new(None)),
            tts_provider: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// Gắn engine STT cục bộ (`tinyasr` hoặc engine mở rộng khác) dùng chung cho `hub_media` & `hub-telegram`.
    pub fn set_stt_provider(&self, provider: Option<Arc<dyn SpeechTranscriptionProvider>>) {
        if let Ok(mut g) = self.stt_provider.write() {
            *g = provider;
        }
    }

    /// Lấy engine STT cục bộ đang gắn (nếu có).
    pub fn stt_provider(&self) -> Option<Arc<dyn SpeechTranscriptionProvider>> {
        self.stt_provider.read().ok().and_then(|g| g.clone())
    }

    /// Gắn engine TTS cục bộ on-demand (`VieNeu-TTS-Rust` hoặc engine mở rộng khác).
    pub fn set_tts_provider(&self, provider: Option<Arc<dyn LocalTtsProvider>>) {
        if let Ok(mut g) = self.tts_provider.write() {
            *g = provider;
        }
    }

    /// Lấy engine TTS cục bộ đang gắn (nếu có).
    pub fn tts_provider(&self) -> Option<Arc<dyn LocalTtsProvider>> {
        self.tts_provider.read().ok().and_then(|g| g.clone())
    }

    /// Trình quản lý tác vụ chạy nền (`async_exec`) kèm callback tự đánh thức thread gốc.
    pub fn async_jobs(&self) -> Arc<AsyncExecManager> {
        self.async_jobs.clone()
    }

    /// Trả về danh sách tác vụ nền `async_exec` đang ở trạng thái `Running`.
    pub fn list_active_async_jobs(&self) -> Vec<AsyncJobRecord> {
        self.async_jobs.list_running(None)
    }

    /// Kiểm tra xem một thread có lượt Assistant đang chạy dở dang hay không.
    pub fn is_thread_turn_active(&self, thread_id: &str) -> bool {
        let target = if thread_id.starts_with("assistant:") {
            thread_id.to_string()
        } else {
            format!("assistant:{thread_id}")
        };
        self.active_turns
            .lock()
            .map(|g| g.contains_key(&target))
            .unwrap_or(false)
    }

    /// Tìm thư mục gốc dự án được gắn với `thread_id` (nếu có và không nằm trong Hard Denylist).
    pub fn resolve_thread_project_workspace(&self, thread_id: &str) -> Option<PathBuf> {
        let scoped = if thread_id.starts_with("assistant:") {
            thread_id.to_string()
        } else {
            format!("assistant:{thread_id}")
        };
        self.store
            .as_ref()?
            .get_thread(&scoped)
            .ok()
            .flatten()
            .and_then(|t| t.project_id)
            .and_then(|pid| {
                self.store
                    .as_ref()?
                    .get_project(&pid)
                    .ok()
                    .flatten()
                    .and_then(|p| {
                        let path = PathBuf::from(&p.root_path);
                        (path.is_dir() && !local_tools::is_path_denied(&path)).then_some(path)
                    })
            })
    }

    /// Đăng ký nhận luồng sự kiện realtime cho mọi lượt Assistant (Telegram, Desktop, Cron).
    pub fn subscribe_realtime(&self) -> tokio::sync::broadcast::Receiver<AssistantRealtimeEvent> {
        self.realtime_tx.subscribe()
    }

    /// Phát một sự kiện realtime tùy ý (ví dụ đồng bộ giao diện Desktop tức thì qua SSE).
    pub fn emit_realtime_event(&self, ev: AssistantRealtimeEvent) {
        let _ = self.realtime_tx.send(ev);
    }

    /// Phát sự kiện cập nhật cấu hình thông báo Desktop realtime (cho cả Tauri Rust & UI).
    pub fn broadcast_notifications_updated(&self, cfg: &hub_core::NotificationConfig) {
        let _ = self
            .realtime_tx
            .send(AssistantRealtimeEvent::NotificationsUpdated {
                notifications: cfg.clone(),
            });
    }

    /// Lấy tiêu đề hiển thị của một thread để dựng tiêu đề thông báo Desktop.
    pub fn get_thread_title(&self, thread_id: &str) -> Option<String> {
        self.store
            .as_ref()?
            .get_thread(thread_id)
            .ok()
            .flatten()
            .map(|t| t.title.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Trả về snapshot các lượt Assistant đang chạy để client vừa mở app đồng bộ ngay lập tức.
    pub fn list_active_turns(&self) -> Vec<ActiveAssistantTurnSnapshot> {
        self.active_turns
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Tìm `thread_id` tương ứng với một `turn_id` đang chạy.
    pub fn active_thread_id_for_turn(&self, turn_id: &str) -> Option<String> {
        self.active_turns.lock().ok().and_then(|g| {
            g.values()
                .find(|s| s.turn_id == turn_id)
                .map(|s| s.thread_id.clone())
        })
    }

    /// Cập nhật nhãn phase hiện tại của một lượt đang chạy.
    pub fn update_active_turn_phase(&self, turn_id: &str, phase_label: &str) {
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.values_mut().find(|s| s.turn_id == turn_id) {
                snap.phase = Some(phase_label.to_string());
            }
        }
    }

    pub fn store(&self) -> Option<&Arc<AssistantStore>> {
        self.store.as_ref()
    }

    pub fn schedules(&self) -> ScheduleStore {
        ScheduleStore::new(&self.hub_home)
    }

    pub fn set_delivery_sink(&self, sink: Option<Arc<dyn ScheduleDeliverySink>>) {
        if let Ok(mut g) = self.delivery_sink.lock() {
            *g = sink;
        }
    }

    pub fn get_delivery_sink(&self) -> Option<Arc<dyn ScheduleDeliverySink>> {
        self.delivery_sink.lock().ok().and_then(|g| g.clone())
    }

    /// Khởi chạy `SchedulerRunner` in-process (ticker 30s, file lock `.cron.lock`, chạy tuần tự).
    pub fn start_scheduler(&self, sink: Option<Arc<dyn ScheduleDeliverySink>>) {
        if let Some(s) = sink {
            self.set_delivery_sink(Some(s));
        }
        let Ok(mut guard) = self.scheduler_stop_tx.lock() else {
            return;
        };
        if guard.is_some() {
            return;
        }
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        *guard = Some(tx);
        drop(guard);

        let svc = self.clone();
        tokio::spawn(async move {
            let _lock = match CronFileLock::try_acquire(&svc.hub_home) {
                Some(l) => l,
                None => return,
            };
            let mut ticker = tokio::time::interval(Duration::from_secs(30));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        let now_ms = unix_now_ms();
                        let Ok((due, skipped)) = svc.schedules().claim_due_jobs(now_ms) else {
                            continue;
                        };
                        for sk in skipped {
                            svc.append_audit(
                                "cron",
                                "schedule_skipped",
                                &format!("id={}, title={}", sk.id, sk.title),
                                true,
                            );
                        }
                        if due.is_empty() {
                            continue;
                        }
                        let _run_guard = svc.scheduler_run_lock.lock().await;
                        for job in due {
                            // Ưu tiên lượt chat người dùng / Codex: chờ tối đa 30s nếu engine đang bận.
                            for _ in 0..10 {
                                if svc.engine.active_turn_ids().is_empty() {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                            let sink_now = svc.get_delivery_sink();
                            let _ = execute_schedule_job(&svc, sink_now.as_ref(), &job).await;
                        }
                    }
                    res = rx.changed() => {
                        if res.is_err() || *rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }

    pub fn stop_scheduler(&self) {
        if let Ok(mut guard) = self.scheduler_stop_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(true);
            }
        }
    }

    /// Chạy ngay 1 lịch cron (bỏ qua due time, vẫn giữ lock tuần tự).
    pub async fn run_schedule_now(&self, job_id: &str) -> Result<String, HubError> {
        let job = self
            .schedules()
            .get(job_id)
            .ok_or_else(|| HubError::InvalidRequest(format!("Không tìm thấy lịch `{job_id}`.")))?;
        let _run_guard = self.scheduler_run_lock.lock().await;
        let sink = self.get_delivery_sink();
        execute_schedule_job(self, sink.as_ref(), &job)
            .await
            .map_err(HubError::Upstream)
    }

    /// Lấy danh mục MCP tool từ cache (TTL 180s + tự vô hiệu khi fingerprint file đổi) hoặc discovery song song.
    pub async fn get_or_discover_mcp_tools(&self) -> McpToolCatalog {
        let fingerprint = compute_mcp_config_fingerprint(&self.hub_home);
        {
            let guard = self.mcp_cache.lock().await;
            if let Some(cached) = guard.as_ref() {
                if cached.fingerprint == fingerprint && cached.fetched_at.elapsed() < MCP_CACHE_TTL
                {
                    return cached.catalog.clone();
                }
            }
        }
        let catalog = discover_enabled_mcp_tools(&self.hub_home).await;
        let mut guard = self.mcp_cache.lock().await;
        *guard = Some(CachedMcpCatalog {
            fingerprint,
            fetched_at: Instant::now(),
            catalog: catalog.clone(),
        });
        catalog
    }

    /// Xóa cache danh mục MCP (gọi sau khi thêm/sửa/bật/tắt/đổi policy MCP).
    pub async fn invalidate_mcp_cache(&self) {
        let mut guard = self.mcp_cache.lock().await;
        *guard = None;
    }

    pub fn get_config(&self) -> Result<AssistantConfig, HubError> {
        AssistantConfig::load_or_default(&self.hub_home)
    }

    pub fn save_config(&self, cfg: &AssistantConfig) -> Result<(), HubError> {
        cfg.save(&self.hub_home)?;
        self.append_audit("admin", "save_config", "Cập nhật cấu hình Assistant", true);
        Ok(())
    }

    pub fn hub_home(&self) -> &Path {
        &self.hub_home
    }

    pub fn engine(&self) -> &Arc<WebTurnEngine> {
        &self.engine
    }

    pub fn memory(&self) -> MemoryFilesStore {
        MemoryFilesStore::new(&self.hub_home)
    }

    pub fn agents(&self) -> AgentsStore {
        AgentsStore::new(&self.hub_home)
    }

    /// Lấy kho bộ nhớ 2 tầng theo phạm vi (`None` / `"shared"` = toàn cục; `Some(agent_id)` = `profile.md` chung + bộ nhớ riêng của chuyên gia).
    pub fn memory_for_scope(&self, scope: Option<&str>) -> Result<MemoryFilesStore, HubError> {
        let Some(raw) = scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("shared"))
        else {
            return Ok(self.memory());
        };
        if let Some(agent) = self.agents().find(raw)? {
            MemoryFilesStore::for_agent(
                &self.hub_home,
                &agent.id,
                &agent.name,
                agent.use_root_memory,
            )
        } else {
            let clean = sanitize_agent_id(raw)?;
            MemoryFilesStore::for_agent(&self.hub_home, &clean, &clean, false)
        }
    }

    pub fn delete_agent(&self, agent_id: &str) -> Result<bool, HubError> {
        let clean = sanitize_agent_id(agent_id)?;
        let deleted = self.agents().delete(&clean)?;
        if deleted {
            if let Some(st) = &self.store {
                let _ = st.clear_deleted_agent_references(&clean);
            }
            let _ = self.schedules().clear_deleted_agent_references(&clean);
            self.append_audit(
                "admin",
                "delete_agent",
                &format!("Xóa chuyên gia {clean}"),
                true,
            );
            self.emit_realtime_event(AssistantRealtimeEvent::AgentsUpdated {
                action: "deleted".to_string(),
                agent_id: clean.clone(),
            });
        }
        Ok(deleted)
    }

    pub fn personalization(&self) -> PersonalizationStore {
        PersonalizationStore::new(&self.hub_home)
    }

    pub fn skills(&self) -> SkillsManager {
        SkillsManager::new(&self.hub_home)
    }

    pub fn system_mcp_config(&self) -> SystemMcpConfig {
        system_tools::load_system_mcp_config(&self.hub_home)
    }

    pub fn save_system_mcp_config(&self, cfg: &SystemMcpConfig) -> Result<(), HubError> {
        system_tools::save_system_mcp_config(&self.hub_home, cfg)
    }

    pub fn list_system_mcp_servers(&self) -> Vec<SystemMcpServerInfo> {
        system_tools::list_system_mcp_servers(&self.hub_home)
    }

    pub fn list_threads(&self) -> Vec<AssistantThreadSummary> {
        if let Some(store) = &self.store {
            return store.list_threads(None, None, 2000);
        }
        let p = self.hub_home.join(ASSISTANT_THREADS_FILE);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        let mut list: Vec<AssistantThreadSummary> = serde_json::from_str(&raw).unwrap_or_default();
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list
    }

    pub fn record_thread(&self, thread_id: &str, title: &str, model: &str) {
        self.record_thread_with_source(thread_id, title, "api", model, None);
    }

    pub fn record_thread_with_source(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
    ) {
        self.record_thread_with_source_and_agent(
            thread_id,
            title,
            source,
            model,
            reasoning_effort,
            None,
        );
    }

    pub fn record_thread_with_source_and_agent(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
        agent_id: Option<&str>,
    ) {
        if let Some(store) = &self.store {
            let _ = store.upsert_thread_with_agent(
                thread_id,
                title,
                source,
                model,
                reasoning_effort,
                agent_id,
            );
            return;
        }
        let mut list = self.list_threads();
        let now_ms = unix_now_ms();
        if let Some(existing) = list.iter_mut().find(|t| t.thread_id == thread_id) {
            existing.message_count = existing.message_count.saturating_add(1);
            existing.last_model = model.to_string();
            if existing.agent_id.is_none() {
                existing.agent_id = agent_id.map(str::to_string);
            }
            existing.updated_at_ms = now_ms;
        } else {
            list.push(AssistantThreadSummary {
                thread_id: thread_id.to_string(),
                title: title.chars().take(60).collect(),
                source: source.to_string(),
                last_model: model.to_string(),
                reasoning_effort: reasoning_effort.map(str::to_string),
                pinned: false,
                message_count: 1,
                project_id: None,
                parent_thread_id: None,
                forked_from_message_id: None,
                forked_from_model: None,
                agent_id: agent_id.map(str::to_string),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            });
        }
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list.truncate(100);
        if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let _ = atomic_write_private_file(&self.hub_home.join(ASSISTANT_THREADS_FILE), &bytes);
        }
    }

    pub fn delete_thread(&self, thread_id: &str) -> Result<bool, HubError> {
        let target = thread_id.trim();
        if target.is_empty() {
            return Err(HubError::InvalidRequest(
                "thread_id không được rỗng.".into(),
            ));
        }
        let deleted = if let Some(store) = &self.store {
            store.delete_thread(target)?
        } else {
            let mut list = self.list_threads();
            let before = list.len();
            list.retain(|t| t.thread_id != target);
            if list.len() == before {
                false
            } else {
                let bytes = serde_json::to_vec_pretty(&list).map_err(|e| {
                    HubError::Internal(format!("Serialize assistant-threads.json lỗi: {e}"))
                })?;
                atomic_write_private_file(&self.hub_home.join(ASSISTANT_THREADS_FILE), &bytes)?;
                true
            }
        };
        if !deleted {
            return Ok(false);
        }
        self.engine.clear_conversation(target);
        if let Some(stripped) = target.strip_prefix("assistant:") {
            self.engine.clear_conversation(stripped);
        } else {
            self.engine
                .clear_conversation(&format!("assistant:{target}"));
        }
        // Dọn sạch các phiên Temporary ủy quyền con gắn với thread cha này.
        let canonical_parent = if target.starts_with("assistant:") {
            target.to_string()
        } else {
            format!("assistant:{target}")
        };
        for ag in self.agents().list().unwrap_or_default() {
            let sub_key = Self::delegate_sub_key(&canonical_parent, &ag.id);
            self.engine
                .clear_conversation(&format!("assistant:{sub_key}"));
        }
        self.append_audit(
            "admin",
            "delete_thread",
            &format!("Xóa thread {target}"),
            true,
        );
        Ok(true)
    }

    pub fn list_audit(&self, limit: usize) -> Vec<AssistantAuditEntry> {
        let p = self.hub_home.join(ASSISTANT_AUDIT_LOG);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for line in raw.lines().rev() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<AssistantAuditEntry>(line) {
                items.push(entry);
                if items.len() >= limit {
                    break;
                }
            }
        }
        items
    }

    pub fn append_audit(&self, source: &str, action: &str, detail: &str, ok: bool) {
        let p = self.hub_home.join(ASSISTANT_AUDIT_LOG);
        if let Some(parent) = p.parent() {
            let _ = ensure_private_dir(parent);
        }
        let entry = AssistantAuditEntry {
            id: format!("aud_{}", Uuid::new_v4().simple()),
            timestamp_ms: unix_now_ms(),
            source: source.to_string(),
            action: action.to_string(),
            detail: detail.chars().take(400).collect(),
            ok,
        };
        let Ok(line) = serde_json::to_string(&entry) else {
            return;
        };
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&p) {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }

    pub fn list_models(&self) -> Result<Vec<ModelCatalogEntry>, HubError> {
        self.engine.catalog().list_enabled_models()
    }

    pub async fn generate_image(
        &self,
        provider: ProviderId,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError> {
        self.engine.generate_image(provider, input).await
    }
}

#[cfg(test)]
mod tests;
