//! Dịch vụ trợ lý cục bộ chạy **in-process** trên cùng `WebTurnEngine`.
//! Tách biệt namespace hội thoại (`assistant:...`) với Codex CLI.

pub mod memory;
pub mod personalization;
pub mod skills;

pub use memory::{MemoryFiles, MemoryFilesStore, MemoryTab, MEMORY_DIR_NAME};
pub use personalization::{PersonalizationConfig, PersonalizationStore, PERSONALIZATION_FILE};
pub use skills::{SkillItem, SkillsConfig, SkillsManager, SkillsSnapshot, SKILLS_CONFIG_FILE};

use hub_core::{
    atomic_write_private_file, ensure_private_dir, HubError, ImageTurnInput, ImageTurnOutput,
    ProviderId, DEFAULT_MODEL_ID,
};
use hub_protocol::CodexPayloadNormalizer;
use hub_turn_engine::{
    ModelCatalogEntry, TurnClientType, TurnExecutionRequest, TurnOutcome, WebTurnEngine,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const ASSISTANT_CONFIG_FILE: &str = "assistant.json";
pub const ASSISTANT_THREADS_FILE: &str = "assistant-threads.json";
pub const ASSISTANT_AUDIT_LOG: &str = "logs/assistant-audit.jsonl";

fn default_true() -> bool {
    true
}

/// Cấu hình Assistant cục bộ (`~/.codex-hub/assistant.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConfig {
    pub enabled: bool,
    pub default_model: String,
    pub persona_prompt: Option<String>,
    pub max_history_turns: usize,
    #[serde(default)]
    pub codex_mcp_enabled: bool,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
    #[serde(default = "default_true")]
    pub skills_enabled: bool,
    #[serde(default)]
    pub security_full_access: bool,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_model: DEFAULT_MODEL_ID.to_string(),
            persona_prompt: None,
            max_history_turns: 20,
            codex_mcp_enabled: false,
            memory_enabled: true,
            skills_enabled: true,
            security_full_access: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantThreadSummary {
    pub thread_id: String,
    pub title: String,
    pub last_model: String,
    pub message_count: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAuditEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub source: String,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

impl AssistantConfig {
    pub fn file_path(hub_home: &Path) -> PathBuf {
        hub_home.join(ASSISTANT_CONFIG_FILE)
    }

    pub fn load_or_default(hub_home: &Path) -> Result<Self, HubError> {
        let path = Self::file_path(hub_home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("assistant.json không hợp lệ: {e}")))
    }

    pub fn save(&self, hub_home: &Path) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| HubError::Internal(format!("Serialize assistant.json lỗi: {e}")))?;
        atomic_write_private_file(&Self::file_path(hub_home), &bytes)
    }
}

/// Tùy chọn chi tiết khi chạy lượt chat trợ lý (dùng cho `hub-telegram`).
#[derive(Debug, Default, Clone)]
pub struct AssistantChatOptions<'a> {
    pub turn_id: Option<String>,
    pub model_override: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub extra_instructions: Option<&'a str>,
}

/// Kết quả chi tiết của một lượt chat trợ lý kèm metadata hiệu năng.
#[derive(Debug, Clone)]
pub struct AssistantChatResult {
    pub turn_id: String,
    pub content: String,
    pub model: String,
    pub reasoning_effort: String,
    pub worked_ms: u64,
    pub extraction_source: String,
}

/// Dịch vụ Assistant dùng chung cho `/clients/assistant/v1/*` và `hub-telegram`.
#[derive(Clone)]
pub struct AssistantService {
    hub_home: PathBuf,
    engine: Arc<WebTurnEngine>,
}

impl AssistantService {
    pub fn new(hub_home: impl Into<PathBuf>, engine: Arc<WebTurnEngine>) -> Self {
        Self {
            hub_home: hub_home.into(),
            engine,
        }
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

    pub fn personalization(&self) -> PersonalizationStore {
        PersonalizationStore::new(&self.hub_home)
    }

    pub fn skills(&self) -> SkillsManager {
        SkillsManager::new(&self.hub_home)
    }

    pub fn list_threads(&self) -> Vec<AssistantThreadSummary> {
        let p = self.hub_home.join(ASSISTANT_THREADS_FILE);
        let Ok(raw) = fs::read_to_string(&p) else {
            return Vec::new();
        };
        let mut list: Vec<AssistantThreadSummary> = serde_json::from_str(&raw).unwrap_or_default();
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list
    }

    pub fn record_thread(&self, thread_id: &str, title: &str, model: &str) {
        let mut list = self.list_threads();
        let now_ms = unix_now_ms();
        if let Some(existing) = list.iter_mut().find(|t| t.thread_id == thread_id) {
            existing.message_count = existing.message_count.saturating_add(1);
            existing.last_model = model.to_string();
            existing.updated_at_ms = now_ms;
        } else {
            list.push(AssistantThreadSummary {
                thread_id: thread_id.to_string(),
                title: title.chars().take(60).collect(),
                last_model: model.to_string(),
                message_count: 1,
                updated_at_ms: now_ms,
            });
        }
        list.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        list.truncate(100);
        if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let _ = atomic_write_private_file(&self.hub_home.join(ASSISTANT_THREADS_FILE), &bytes);
        }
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

    /// Chuẩn hóa payload request theo cấu hình Assistant và cô lập `thread_id` với prefix `assistant:`.
    pub fn prepare_payload(&self, mut raw: Value) -> Value {
        let cfg = self.get_config().unwrap_or_default();
        if let Some(obj) = raw.as_object_mut() {
            let needs_model = obj
                .get("model")
                .and_then(Value::as_str)
                .map(|s| s.trim().is_empty())
                .unwrap_or(true);
            if needs_model {
                obj.insert(
                    "model".to_string(),
                    Value::String(cfg.default_model.clone()),
                );
            }

            let mut instruction_parts = Vec::new();
            let os_label = match std::env::consts::OS {
                "macos" => "macOS",
                "windows" => "Windows",
                "linux" => "Linux",
                other => other,
            };
            instruction_parts.push(format!(
                "Môi trường cục bộ: OS: {os_label} ({}). Phiên chat này chỉ trả lời văn bản trực tiếp, không có công cụ chạy lệnh trên máy.",
                std::env::consts::ARCH
            ));
            if let Some(persona) = cfg
                .persona_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                instruction_parts.push(persona.trim().to_string());
            }
            if cfg.memory_enabled {
                if let Some(prefix) = self.personalization().build_prompt_prefix() {
                    instruction_parts.push(prefix);
                }
                if let Some(mem_section) = self.memory().build_memory_section() {
                    instruction_parts.push(mem_section);
                }
            }
            if !instruction_parts.is_empty() {
                let has_instructions = obj
                    .get("instructions")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if !has_instructions {
                    obj.insert(
                        "instructions".to_string(),
                        Value::String(instruction_parts.join("\n\n")),
                    );
                }
            }

            let raw_tid = obj
                .get("metadata")
                .and_then(|m| m.get("thread_id"))
                .and_then(Value::as_str)
                .or_else(|| obj.get("prompt_cache_key").and_then(Value::as_str))
                .unwrap_or("default")
                .to_string();
            let scoped_tid = if raw_tid.starts_with("assistant:") {
                raw_tid
            } else {
                format!("assistant:{raw_tid}")
            };

            let meta = obj
                .entry("metadata".to_string())
                .or_insert_with(|| json!({}));
            if let Some(meta_obj) = meta.as_object_mut() {
                meta_obj.insert("thread_id".to_string(), Value::String(scoped_tid));
            }
        }
        raw
    }

    /// Thực thi lượt chat văn bản với đầy đủ tùy chọn (`turn_id`, `reasoning_effort`, `extra_instructions`).
    pub async fn run_text_chat_with_options(
        &self,
        chat_key: &str,
        prompt: &str,
        opts: AssistantChatOptions<'_>,
    ) -> Result<AssistantChatResult, HubError> {
        let cfg = self.get_config()?;
        let model = opts
            .model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.default_model)
            .to_string();
        let effort_opt = opts
            .reasoning_effort
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let turn_id = opts
            .turn_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("asst_{}", Uuid::new_v4()));

        let mut payload = self.prepare_payload(json!({
            "model": model,
            "stream": false,
            "input": prompt,
            "metadata": { "thread_id": chat_key }
        }));

        if let Some(extra) = opts
            .extra_instructions
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(obj) = payload.as_object_mut() {
                let merged = match obj.get("instructions").and_then(Value::as_str) {
                    Some(prev) if !prev.trim().is_empty() => format!("{prev}\n\n{extra}"),
                    _ => extra.to_string(),
                };
                obj.insert("instructions".to_string(), Value::String(merged));
            }
        }

        let normalized = CodexPayloadNormalizer::normalize(&payload)?;
        let is_text_only = normalized.tools.is_empty();
        self.record_thread(&format!("assistant:{chat_key}"), prompt, &model);
        let started = Instant::now();
        let out = self
            .engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: turn_id.clone(),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: effort_opt.clone(),
                    retain_surface: true,
                    raw_passthrough: false,
                    client_type: TurnClientType::Assistant,
                },
                None,
            )
            .await;
        self.append_audit(
            "assistant",
            "chat_turn",
            &format!("model={model}, thread=assistant:{chat_key}"),
            out.is_ok(),
        );
        let out = out?;

        let (content, extraction_source) = match out {
            TurnOutcome::FinalAnswer {
                content,
                extraction_source,
                ..
            } => (content, extraction_source),
            TurnOutcome::ToolCalls {
                commentary,
                calls,
                extraction_source,
                ..
            } => {
                let os_label = match std::env::consts::OS {
                    "macos" => "macOS",
                    "windows" => "Windows",
                    "linux" => "Linux",
                    other => other,
                };
                let retry_outcome = if is_text_only {
                    let retry_prompt = format!(
                        "Lưu ý: Phiên chat này chỉ hỗ trợ trả lời văn bản trực tiếp (không có công cụ thực thi lệnh cục bộ trên máy, OS: {os_label}). Bạn vui lòng trả lời lại yêu cầu trước bằng tiếng Việt tự nhiên, không xuất thẻ lệnh nhé. Nếu việc đó cần thao tác trực tiếp trên máy (như chụp màn hình, chạy lệnh, đọc file), cứ nói rõ mình chưa chạy hộ được và gợi ý cách tự làm ngắn gọn trên {os_label}."
                    );
                    let retry_payload = self.prepare_payload(json!({
                        "model": model,
                        "stream": false,
                        "input": retry_prompt,
                        "metadata": { "thread_id": chat_key }
                    }));
                    if let Ok(retry_normalized) = CodexPayloadNormalizer::normalize(&retry_payload)
                    {
                        self.engine
                            .execute_turn(
                                TurnExecutionRequest {
                                    turn_id: format!("{turn_id}_text_retry"),
                                    normalized: retry_normalized,
                                    explicit_profile_id: None,
                                    reasoning_effort: effort_opt.clone(),
                                    retain_surface: true,
                                    raw_passthrough: false,
                                    client_type: TurnClientType::Assistant,
                                },
                                None,
                            )
                            .await
                            .ok()
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(TurnOutcome::FinalAnswer {
                    content,
                    extraction_source: retry_source,
                    ..
                }) = retry_outcome
                {
                    (content, retry_source)
                } else if let Some(c) = commentary.filter(|s| !s.trim().is_empty()) {
                    (c, extraction_source)
                } else {
                    let fallback = format!(
                        "Phiên trò chuyện này chỉ hỗ trợ trả lời văn bản nên mình chưa thể thực thi trực tiếp {} yêu cầu lệnh cục bộ trên {os_label} được. Bạn có thể tự chạy thao tác đó trên máy hoặc tạo cuộc trò chuyện mới (gõ /new trên Telegram) nếu thread cũ đang vướng ngữ cảnh lệnh nhé.",
                        calls.len()
                    )
                    ;
                    (fallback, extraction_source)
                }
            }
        };
        let worked_ms = started.elapsed().as_millis() as u64;

        Ok(AssistantChatResult {
            turn_id,
            content,
            model,
            reasoning_effort: effort_opt.unwrap_or_else(|| "default".to_string()),
            worked_ms,
            extraction_source,
        })
    }

    /// Thực thi một lượt chat văn bản ngắn (dùng trực tiếp bởi `hub-telegram`).
    pub async fn run_text_chat(
        &self,
        chat_key: &str,
        prompt: &str,
        model_override: Option<&str>,
    ) -> Result<String, HubError> {
        let res = self
            .run_text_chat_with_options(
                chat_key,
                prompt,
                AssistantChatOptions {
                    model_override,
                    ..AssistantChatOptions::default()
                },
            )
            .await?;
        Ok(res.content)
    }

    pub async fn generate_image(
        &self,
        provider: ProviderId,
        input: ImageTurnInput,
    ) -> Result<ImageTurnOutput, HubError> {
        self.engine.generate_image(provider, input).await
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, SurfaceAcquireRequest,
        WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};

    struct MockHost;
    #[async_trait::async_trait]
    impl BrowserSurfaceHost for MockHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _: &str, _: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _: ProviderId,
            _: &str,
            _: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    struct MockProvider;
    #[async_trait::async_trait]
    impl WebTextTurnProvider for MockProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _: &AcquiredSurfaceDescriptor,
            _: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            Ok(WebTextTurnOutput {
                raw_response: "<webResponse>Xin chào từ Assistant in-process!</webResponse>".into(),
                conversation_id: Some("asst-conv-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 2,
                timing: Default::default(),
            })
        }
    }

    #[tokio::test]
    async fn saves_config_isolates_namespace_and_runs_text_chat() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-asst-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("profile");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(MockHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        engine.register_text_provider(Arc::new(MockProvider));

        let svc = AssistantService::new(&tmp, engine);
        let cfg = AssistantConfig {
            enabled: true,
            default_model: "gemini/auto".into(),
            persona_prompt: Some("Bạn là trợ lý ngắn gọn.".into()),
            max_history_turns: 12,
            codex_mcp_enabled: false,
            memory_enabled: true,
            skills_enabled: true,
            security_full_access: false,
        };
        svc.save_config(&cfg).expect("save cfg");
        assert_eq!(svc.get_config().expect("load cfg"), cfg);

        let prepared =
            svc.prepare_payload(json!({ "input": "hi", "metadata": { "thread_id": "t1" } }));
        assert_eq!(prepared["model"], "gemini/auto");
        assert_eq!(prepared["metadata"]["thread_id"], "assistant:t1");
        let instructions = prepared["instructions"].as_str().expect("instructions str");
        assert!(instructions.contains("Môi trường cục bộ: OS:"));
        assert!(instructions.contains("Bạn là trợ lý ngắn gọn."));

        let reply = svc
            .run_text_chat("chat42", "chào bạn", None)
            .await
            .expect("reply");
        assert!(reply.contains("Assistant in-process"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
