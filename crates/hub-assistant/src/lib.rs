//! Dịch vụ trợ lý cục bộ chạy **in-process** trên cùng `WebTurnEngine`.
//! Tách biệt namespace hội thoại (`assistant:...`) với Codex CLI.

use hub_core::{
    atomic_write_private_file, HubError, ImageTurnInput, ImageTurnOutput, ProviderId,
    DEFAULT_MODEL_ID,
};
use hub_protocol::CodexPayloadNormalizer;
use hub_turn_engine::{ModelCatalogEntry, TurnExecutionRequest, TurnOutcome, WebTurnEngine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

pub const ASSISTANT_CONFIG_FILE: &str = "assistant.json";

/// Cấu hình Assistant cục bộ (`~/.codex-hub/assistant.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConfig {
    pub enabled: bool,
    pub default_model: String,
    pub persona_prompt: Option<String>,
    pub max_history_turns: usize,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_model: DEFAULT_MODEL_ID.to_string(),
            persona_prompt: None,
            max_history_turns: 20,
        }
    }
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
        cfg.save(&self.hub_home)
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

            if let Some(persona) = cfg
                .persona_prompt
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                let has_instructions = obj
                    .get("instructions")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false);
                if !has_instructions {
                    obj.insert(
                        "instructions".to_string(),
                        Value::String(persona.trim().to_string()),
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

    /// Thực thi một lượt chat văn bản ngắn (dùng trực tiếp bởi `hub-telegram`).
    pub async fn run_text_chat(
        &self,
        chat_key: &str,
        prompt: &str,
        model_override: Option<&str>,
    ) -> Result<String, HubError> {
        let cfg = self.get_config()?;
        let model = model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.default_model);

        let payload = self.prepare_payload(json!({
            "model": model,
            "stream": false,
            "input": prompt,
            "metadata": { "thread_id": chat_key }
        }));
        let normalized = CodexPayloadNormalizer::normalize(&payload)?;
        let out = self
            .engine
            .execute_turn(
                TurnExecutionRequest {
                    turn_id: format!("asst_{}", Uuid::new_v4()),
                    normalized,
                    explicit_profile_id: None,
                    reasoning_effort: None,
                    retain_surface: true,
                    raw_passthrough: false,
                },
                None,
            )
            .await?;

        match out {
            TurnOutcome::FinalAnswer { content, .. } => Ok(content),
            TurnOutcome::ToolCalls {
                commentary, calls, ..
            } => {
                if let Some(c) = commentary.filter(|s| !s.trim().is_empty()) {
                    Ok(c)
                } else {
                    Ok(format!(
                        "Đã nhận {} yêu cầu công cụ (không hỗ trợ thực thi cục bộ qua Telegram).",
                        calls.len()
                    ))
                }
            }
        }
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
        };
        svc.save_config(&cfg).expect("save cfg");
        assert_eq!(svc.get_config().expect("load cfg"), cfg);

        let prepared =
            svc.prepare_payload(json!({ "input": "hi", "metadata": { "thread_id": "t1" } }));
        assert_eq!(prepared["model"], "gemini/auto");
        assert_eq!(prepared["metadata"]["thread_id"], "assistant:t1");
        assert_eq!(prepared["instructions"], "Bạn là trợ lý ngắn gọn.");

        let reply = svc
            .run_text_chat("chat42", "chào bạn", None)
            .await
            .expect("reply");
        assert!(reply.contains("Assistant in-process"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
