//! Bộ test tổng hợp cho `hub-assistant`, chia theo domain:
//! - `mod.rs`: Mock adapter/host dùng chung và test core/service/history.
//! - `harness_tests.rs`: Test logic thuần của `harness` & `workspace_env`.
//! - `loop_and_mcp_tests.rs`: Test vòng lặp MCP, deferred tool, cron, vision, verification & stagnation breaker.
//! - `agents_and_side_q_tests.rs`: Test Side Question, Specialist Agents và `ask_agent` đồng bộ/nền.

mod agents_and_side_q_tests;
mod harness_tests;
mod loop_and_mcp_tests;

use crate::*;
use hub_browser_host::{FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore};
use hub_core::{
    AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, NormalizedTurnRole,
    SurfaceAcquireRequest, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use uuid::Uuid;

pub(super) struct MockHost;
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

pub(super) struct MockProvider;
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
            raw_response: "[[RESP]]Xin chào từ Assistant in-process![[/RESP]]".into(),
            conversation_id: Some("asst-conv-1".into()),
            extraction_source: "dom-markdown".into(),
            elapsed_ms: 2,
            timing: Default::default(),
        })
    }
}

pub(super) struct BuiltinLoopProvider {
    step: std::sync::atomic::AtomicUsize,
    prompts: Arc<std::sync::Mutex<Vec<String>>>,
}
#[async_trait::async_trait]
impl WebTextTurnProvider for BuiltinLoopProvider {
    fn provider_id(&self) -> ProviderId {
        ProviderId::Gemini
    }
    fn origin_url(&self) -> &'static str {
        "https://gemini.google.com"
    }
    async fn run_text_turn(
        &self,
        _: &AcquiredSurfaceDescriptor,
        input: WebTextTurnInput,
    ) -> Result<WebTextTurnOutput, HubError> {
        self.prompts.lock().unwrap().push(input.prompt);
        let n = self.step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let raw_response = if n == 0 {
            r#"[[RESP]][[CALL]]{"id":"tc_1","name":"mcp__assistant_telegram__telegram_send_photo","arguments":{"filePath":"/tmp/a.png"}}[[/CALL]][[/RESP]]"#.into()
        } else {
            "[[RESP]]Đã gửi ảnh về đúng bot![[/RESP]]".into()
        };
        Ok(WebTextTurnOutput {
            raw_response,
            conversation_id: Some("conv-builtin-1".into()),
            extraction_source: "clipboard-copy".into(),
            elapsed_ms: 2,
            timing: Default::default(),
        })
    }
}

pub(super) struct TestBuiltinTool {
    calls: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
}
#[async_trait::async_trait]
impl BuiltinToolProvider for TestBuiltinTool {
    fn server_name(&self) -> &str {
        "assistant_telegram"
    }
    fn tool_schemas(&self) -> Vec<Value> {
        vec![json!({
            "type": "function",
            "name": "mcp__assistant_telegram__telegram_send_photo",
            "description": "Send photo to current chat",
            "parameters": {
                "type": "object",
                "required": ["filePath"],
                "properties": { "filePath": { "type": "string" } }
            }
        })]
    }
    fn shadowed_mcp_servers(&self) -> Vec<String> {
        vec!["codex_telegram".into()]
    }
    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        if wire_name == "mcp__assistant_telegram__telegram_send_photo" {
            self.calls
                .lock()
                .unwrap()
                .push((wire_name.to_string(), arguments));
            return Some(Ok(r#"{"ok":true,"sent":true}"#.into()));
        }
        None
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
        default_reasoning_effort: Some("high".into()),
        persona_prompt: Some("Bạn là trợ lý ngắn gọn.".into()),
        max_history_turns: 12,
        codex_mcp_enabled: false,
        memory_enabled: true,
        skills_enabled: true,
        security_full_access: false,
        learning_tools_enabled: true,
    };
    svc.save_config(&cfg).expect("save cfg");
    assert_eq!(svc.get_config().expect("load cfg"), cfg);
    svc.skills()
        .sync_bundled_skills(false)
        .expect("sync skills");

    let prepared = svc.prepare_payload(json!({ "input": "hi", "metadata": { "thread_id": "t1" } }));
    assert_eq!(prepared["model"], "gemini/auto");
    assert_eq!(prepared["reasoning"]["effort"], "high");
    assert_eq!(prepared["metadata"]["thread_id"], "assistant:t1");

    // Kiểm tra ghi & xóa thread.
    svc.record_thread("t-del-1", "Thread 1", "gemini/auto");
    svc.record_thread("t-del-2", "Thread 2", "gemini/auto");
    assert_eq!(svc.list_threads().len(), 2);
    assert!(svc.delete_thread("t-del-1").expect("delete existing"));
    assert!(!svc.delete_thread("t-del-1").expect("delete missing"));
    let remain = svc.list_threads();
    assert_eq!(remain.len(), 1);
    assert_eq!(remain[0].thread_id, "t-del-2");
    let instructions = prepared["instructions"].as_str().expect("instructions str");
    assert!(instructions.contains("Môi trường cục bộ: OS:"));
    assert!(instructions.contains("Bạn là trợ lý ngắn gọn."));
    assert!(!instructions.contains("[KỸ NĂNG KHẢ DỤNG"));

    let reply = svc
        .run_text_chat("chat42", "chào bạn", None)
        .await
        .expect("reply");
    assert!(reply.contains("Assistant in-process"));

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn prepare_payload_respects_tools_presence_and_caps_skills() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-cap-{}", Uuid::new_v4()));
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
    let svc = AssistantService::new(&tmp, engine);

    let hub_skills = tmp.join("skills");
    for i in 0..30 {
        let d = hub_skills.join(format!("skill-{i:02}"));
        fs::create_dir_all(&d).expect("mkdir");
        fs::write(
            d.join("SKILL.md"),
            format!("---\nname: skill-{i:02}\ndescription: Mô tả {i}\n---\nBody"),
        )
        .expect("write skill");
    }
    let extra_skills = tmp.join("extra-skills");
    let ext_d = extra_skills.join("codex-only-skill");
    fs::create_dir_all(&ext_d).expect("mkdir ext");
    fs::write(
        ext_d.join("SKILL.md"),
        "---\nname: codex-only-skill\ndescription: Skill riêng Codex\n---\nBody",
    )
    .expect("write ext skill");
    svc.skills()
        .add_dir(&extra_skills.display().to_string())
        .expect("add extra dir");

    let no_tools = svc.prepare_payload(json!({ "input": "hi" }));
    let no_tools_instr = no_tools["instructions"].as_str().expect("instr");
    assert!(no_tools_instr.contains("chỉ trả lời văn bản trực tiếp"));
    assert!(!no_tools_instr.contains("[KỸ NĂNG KHẢ DỤNG"));
    assert!(svc
        .skills()
        .enabled_assistant_catalog_entries()
        .iter()
        .any(|s| s.name == "codex-only-skill"));

    let with_tools = svc.prepare_payload(json!({
        "input": "hi",
        "tools": [{ "type": "function", "name": "mcp__demo__ping", "parameters": {} }]
    }));
    let with_tools_instr = with_tools["instructions"].as_str().expect("instr");
    assert!(!with_tools_instr.contains("chỉ trả lời văn bản trực tiếp"));
    assert!(with_tools_instr.contains("chỉ được gọi đúng các công cụ đã khai báo"));

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn forwards_channel_context_and_images_to_adapter() {
    use std::sync::Mutex;

    struct ImgCaptureProvider {
        inputs: Arc<Mutex<Vec<WebTextTurnInput>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for ImgCaptureProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            if let Ok(mut g) = self.inputs.lock() {
                g.push(input);
            }
            Ok(WebTextTurnOutput {
                raw_response: "[[RESP]]Đã xem ảnh![[/RESP]]".into(),
                conversation_id: Some("conv-img".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-img-{}", Uuid::new_v4()));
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
    let inputs = Arc::new(Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(ImgCaptureProvider {
        inputs: Arc::clone(&inputs),
    }));
    let svc = AssistantService::new(&tmp, engine);

    let res = svc
        .run_text_chat_with_options(
            "img-thread",
            "Ảnh này có lỗi gì?",
            AssistantChatOptions {
                channel_context: Some("[KÊNH TELEGRAM]\n- chat_id: 123456"),
                images: vec![hub_core::NormalizedImageAttachment {
                    name: "err.png".into(),
                    mime_type: "image/png".into(),
                    data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
                    detail: None,
                }],
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("img chat");
    assert!(res.content.contains("Đã xem ảnh"));
    let captured = inputs.lock().unwrap().clone();
    assert_eq!(captured.len(), 1);
    assert!(captured[0].prompt.contains("chat_id: 123456"));
    assert!(captured[0].prompt.contains("Ảnh đính kèm:"));
    assert_eq!(captured[0].documents.len(), 1);
    assert_eq!(captured[0].documents[0].name, "err.png");

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn realtime_events_emit_turn_started_and_finished_and_clear_active_turns() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-rt-{}", Uuid::new_v4()));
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
    let mut rx = svc.subscribe_realtime();

    let _ = svc
        .run_text_chat_with_options(
            "tg:999:0:1",
            "xin chào realtime",
            AssistantChatOptions {
                source: Some("telegram"),
                disable_learning_tools: true,
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("chat ok");

    let mut saw_started = false;
    let mut saw_finished = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            AssistantRealtimeEvent::TurnStarted {
                thread_id,
                source,
                user_message,
                ..
            } => {
                assert_eq!(thread_id, "assistant:tg:999:0:1");
                assert_eq!(source, "telegram");
                assert_eq!(
                    user_message.as_ref().map(|m| m.source.as_str()),
                    Some("telegram")
                );
                saw_started = true;
            }
            AssistantRealtimeEvent::TurnFinished {
                thread_id,
                ok,
                assistant_message,
                ..
            } => {
                assert_eq!(thread_id, "assistant:tg:999:0:1");
                assert!(ok);
                assert!(assistant_message.is_some());
                saw_finished = true;
            }
            _ => {}
        }
    }
    assert!(saw_started, "phải phát TurnStarted");
    assert!(saw_finished, "phải phát TurnFinished");
    assert!(svc.list_active_turns().is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn active_turn_guard_cleans_up_on_drop_error() {
    let active_turns = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let (tx, mut rx) = tokio::sync::broadcast::channel(16);
    {
        let _guard = ActiveTurnGuard::start(
            active_turns.clone(),
            tx,
            ActiveAssistantTurnSnapshot {
                thread_id: "assistant:tg:1:0:0".into(),
                turn_id: "t-drop-1".into(),
                source: "telegram".into(),
                model: "gemini/auto".into(),
                started_at_ms: 123,
                phase: None,
                focus: None,
                steps: Vec::new(),
                tools: Vec::new(),
                running_tool: None,
                attachments: Vec::new(),
            },
            None,
        );
        assert_eq!(active_turns.lock().expect("lock").len(), 1);
    }
    assert!(active_turns.lock().expect("lock").is_empty());
    let ev1 = rx.try_recv().expect("started");
    assert!(matches!(ev1, AssistantRealtimeEvent::TurnStarted { .. }));
    let ev2 = rx.try_recv().expect("finished");
    assert!(matches!(
        ev2,
        AssistantRealtimeEvent::TurnFinished { ok: false, .. }
    ));
}

#[test]
fn loads_prior_history_from_sqlite_without_non_chat_roles_or_empty_messages() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-hist-{}", Uuid::new_v4()));
    let store = AssistantStore::open(&tmp).expect("open db");
    store
        .upsert_thread("assistant:h1", "Chat 1", "desktop", "gemini/auto", None)
        .expect("upsert");
    store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:h1",
            role: "user",
            source: "desktop",
            content: "Xin chào",
            tool_summary: None,
            attachments: &[],
            model: Some("gemini/auto"),
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m1");
    store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:h1",
            role: "assistant",
            source: "desktop",
            content: "Chào bạn!",
            tool_summary: None,
            attachments: &[],
            model: Some("gemini/auto"),
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m2");
    store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:h1",
            role: "system",
            source: "desktop",
            content: "bỏ qua",
            tool_summary: None,
            attachments: &[],
            model: None,
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m3");
    store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:h1",
            role: "user",
            source: "desktop",
            content: "   ",
            tool_summary: None,
            attachments: &[],
            model: None,
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m4");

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
    let svc = AssistantService::new(&tmp, engine);
    let history = svc.load_thread_prior_history("assistant:h1");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].role, NormalizedTurnRole::User);
    assert_eq!(history[0].content, "Xin chào");
    assert_eq!(history[1].role, NormalizedTurnRole::Assistant);
    assert_eq!(history[1].content, "Chào bạn!");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn quote_ref_attachment_is_restored_into_prior_history_prefix() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-quote-hist-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let profiles = ProfileStore::new(&tmp);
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
    let svc = AssistantService::new(&tmp, engine);
    let store = svc.store().expect("store");
    let tid = "assistant:quote-hist-test";
    svc.record_thread_with_source(tid, "Test Quote", "desktop", "gemini/auto", None);
    let quote_att = ChatAttachment {
        relative_path: "msg:1".into(),
        file_name: "Gemini".into(),
        kind: "quote_ref".into(),
        mime_type: "assistant".into(),
        caption: Some("Dùng SQLite WAL để tăng tốc độ ghi đồng thời.".into()),
        size_bytes: 47,
    };
    store
        .append_message(NewAssistantMessage {
            thread_id: tid,
            role: "user",
            source: "desktop",
            content: "Giải thích thêm điểm này giúp mình",
            tool_summary: None,
            attachments: &[quote_att],
            model: Some("gemini/auto"),
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("append");
    let history = svc.load_thread_prior_history_with_limit(tid, 10);
    assert_eq!(history.len(), 1);
    assert!(history[0]
        .content
        .contains("[Trích dẫn đang phản hồi: \"Dùng SQLite WAL"));
    assert!(history[0]
        .content
        .contains("Giải thích thêm điểm này giúp mình"));
    let _ = fs::remove_dir_all(&tmp);
}
