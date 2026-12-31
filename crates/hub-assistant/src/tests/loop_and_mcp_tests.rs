//! Kiểm thử vòng lặp Agentic, MCP, deferred `tool_search`, cron, vision, verification gate & cầu dao chống lặp.

use super::{BuiltinLoopProvider, MockHost, TestBuiltinTool};
use crate::*;
use hub_browser_host::{FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore};
use hub_core::{
    AcquiredSurfaceDescriptor, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};
use serde_json::{json, Value};
use std::fs;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn runs_two_step_mcp_loop_preserves_turn_id_context_and_retries_text_only() {
    use hub_core::NormalizedTool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let list_calls = Arc::new(AtomicUsize::new(0));
    let list_calls_srv = Arc::clone(&list_calls);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let Ok(n) = sock.read(&mut buf).await else {
                continue;
            };
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
            let method = val.get("method").and_then(Value::as_str).unwrap_or("");
            let (status, resp_body) = match method {
                "initialize" => (
                    "200 OK",
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"loop-mock"}}}"#.to_string(),
                ),
                "notifications/initialized" => ("202 Accepted", String::new()),
                "tools/list" => {
                    list_calls_srv.fetch_add(1, Ordering::SeqCst);
                    (
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"Echo tool","inputSchema":{"type":"object","properties":{"msg":{"type":"string"}}}}]}}"#.to_string(),
                    )
                }
                "tools/call" => {
                    let msg = val
                        .pointer("/params/arguments/msg")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    (
                        "200 OK",
                        format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":"TOOL_RESULT:{msg}"}}]}}}}"#),
                    )
                }
                _ => ("200 OK", "{}".to_string()),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = sock.write_all(reply.as_bytes()).await;
        }
    });

    struct CaptureProvider {
        prompts: Arc<Mutex<Vec<String>>>,
        step: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for CaptureProvider {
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
            if let Ok(mut p) = self.prompts.lock() {
                p.push(input.prompt);
            }
            let n = self.step.fetch_add(1, Ordering::SeqCst);
            let raw = match n {
                0 => {
                    r#"[[RESP]][[CALL]]{"name":"mcp__demo__echo","arguments":{"msg":"hello"}}[[/CALL]][[/RESP]]"#
                }
                1 => "[[RESP]]Đã nhận kết quả TOOL_RESULT:hello![[/RESP]]",
                2 => {
                    r#"[[RESP]][[CALL]]{"name":"exec_command","arguments":{"cmd":"ls"}}[[/CALL]][[/RESP]]"#
                }
                _ => "[[RESP]]Mình chỉ chat văn bản thôi nhé.[[/RESP]]",
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.to_string(),
                conversation_id: Some("conv-loop".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-loop-{}", Uuid::new_v4()));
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
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(CaptureProvider {
        prompts: Arc::clone(&prompts),
        step: AtomicUsize::new(0),
    }));

    let svc = AssistantService::new(&tmp, engine);
    svc.save_config(&AssistantConfig {
        enabled: true,
        default_model: "gemini/auto".into(),
        default_reasoning_effort: None,
        persona_prompt: Some("Bạn là trợ lý test.".into()),
        max_history_turns: 10,
        codex_mcp_enabled: true,
        memory_enabled: true,
        skills_enabled: false,
        security_full_access: true,
        learning_tools_enabled: true,
    })
    .expect("save cfg");

    // Nạp sẵn cache MCP để không động vào ~/.codex/config.toml thật của máy.
    let mut catalog = McpToolCatalog::default();
    catalog.active_servers.push("demo".into());
    catalog.tools_json.push(json!({
        "type": "function",
        "name": "mcp__demo__echo",
        "description": "Echo tool",
        "parameters": { "type": "object", "properties": { "msg": { "type": "string" } } }
    }));
    catalog.bindings.insert(
        "mcp__demo__echo".into(),
        mcp_runtime::McpToolBinding {
            server: hub_codex_integration::McpServerConfig {
                name: "demo".into(),
                enabled: true,
                transport: hub_codex_integration::McpTransport::Http,
                command: None,
                args: Vec::new(),
                cwd: None,
                url: Some(format!("http://{addr}/mcp")),
                env: std::collections::BTreeMap::new(),
                headers: std::collections::BTreeMap::new(),
                bearer_token_env_var: None,
                policy: hub_codex_integration::McpToolPolicy::Allow,
                timeout_sec: Some(5),
                managed_by_hub: true,
            },
            tool_name: "echo".into(),
            description: "Echo tool".into(),
        },
    );
    let _ = NormalizedTool::Function;
    {
        let mut g = svc.mcp_cache.lock().await;
        *g = Some(CachedMcpCatalog {
            fingerprint: compute_mcp_config_fingerprint(&tmp),
            fetched_at: Instant::now(),
            catalog,
        });
    }

    // 1. Test 2-step MCP tool loop kèm extra_instructions (User-first) và giữ nguyên turn_id.
    let res = svc
        .run_text_chat_with_options(
            "mcp-thread",
            "gọi echo giúp mình",
            AssistantChatOptions {
                turn_id: Some("tg_keep_id".into()),
                extra_instructions: Some("Hướng dẫn skill demo"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("mcp loop");
    assert_eq!(res.turn_id, "tg_keep_id");
    assert!(res.content.contains("TOOL_RESULT:hello"));

    let captured = prompts.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    // User-first: câu hỏi gốc xuất hiện trước skill block.
    let pos_q = captured[0].find("gọi echo giúp mình").expect("prompt q");
    let pos_sk = captured[0]
        .find("Hướng dẫn skill demo")
        .expect("skill block");
    assert!(pos_q < pos_sk);
    assert!(captured[0].contains("Hướng dẫn & Ghi nhớ Trợ lý:"));
    assert!(captured[0].contains("Bạn là trợ lý test."));
    assert!(captured[0].contains("mcp__demo__echo"));
    assert!(captured[0].contains("apply_patch"));
    assert!(captured[1].contains("TOOL_RESULT:hello"));
    assert_eq!(list_calls.load(Ordering::SeqCst), 0); // hit cache

    let audit = svc.list_audit(10);
    let mcp_audit = audit
        .iter()
        .find(|a| a.action == "mcp_tool_call")
        .expect("mcp audit");
    assert!(mcp_audit.ok);

    // 2. Test text-only retry: tắt MCP, Full access và learning tools -> retry có trích đoạn yêu cầu gốc.
    let mut cfg2 = svc.get_config().expect("cfg");
    cfg2.codex_mcp_enabled = false;
    cfg2.security_full_access = false;
    cfg2.learning_tools_enabled = false;
    svc.save_config(&cfg2).expect("save cfg2");
    let retry_res = svc
        .run_text_chat_with_options(
            "text-retry-thread",
            "chụp màn hình macOS giúp mình",
            AssistantChatOptions {
                turn_id: Some("tg_retry_id".into()),
                disable_learning_tools: true,
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("retry ok");
    assert_eq!(retry_res.turn_id, "tg_retry_id");
    assert!(retry_res.content.contains("chỉ chat văn bản"));
    let captured2 = prompts.lock().unwrap().clone();
    assert!(captured2.len() >= 4);
    assert!(captured2[3].contains("[Yêu cầu gốc]: chụp màn hình macOS giúp mình"));

    srv.abort();
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn executes_builtin_tools_without_full_access_or_codex_mcp() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-builtin-{}", Uuid::new_v4()));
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
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(BuiltinLoopProvider {
        step: std::sync::atomic::AtomicUsize::new(0),
        prompts: Arc::clone(&prompts),
    }));

    let svc = AssistantService::new(&tmp, engine);
    svc.save_config(&AssistantConfig {
        codex_mcp_enabled: false,
        security_full_access: false,
        ..AssistantConfig::default()
    })
    .expect("save cfg");

    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let builtin = Arc::new(TestBuiltinTool {
        calls: Arc::clone(&calls),
    });
    let res = svc
        .run_text_chat_with_options(
            "tg-builtin",
            "chụp màn hình gửi tôi",
            AssistantChatOptions {
                builtin_tools: Some(builtin),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("builtin chat");

    assert!(res.content.contains("Đã gửi ảnh về đúng bot!"));
    let recorded = calls.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].0,
        "mcp__assistant_telegram__telegram_send_photo"
    );
    let captured_prompts = prompts.lock().unwrap().clone();
    assert_eq!(captured_prompts.len(), 2);
    assert!(captured_prompts[0].contains("mcp__assistant_telegram__telegram_send_photo"));
    assert!(captured_prompts[1].contains(r#"{"ok":true,"sent":true}"#));
    assert!(captured_prompts[0].contains("Môi trường làm việc:"));
    assert!(!captured_prompts[1].contains("Môi trường làm việc:"));

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn runs_deferred_mcp_tool_search_emits_delta_and_saves_media() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/mcp");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let Ok(n) = sock.read(&mut buf).await else {
                continue;
            };
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let (_, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let val: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
            let method = val.get("method").and_then(Value::as_str).unwrap_or("");
            let (status, resp_body) = match method {
                "initialize" => (
                    "200 OK",
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"desktop"}}}"#.to_string(),
                ),
                "notifications/initialized" => ("202 Accepted", String::new()),
                "tools/list" => {
                    let mut tools = vec![json!({
                        "name": "desktop_screenshot",
                        "description": "Take a PNG screenshot of the screen",
                        "inputSchema": {
                            "type": "object",
                            "properties": { "screen": { "type": "integer" } }
                        }
                    })];
                    for i in 1..10 {
                        tools.push(json!({
                            "name": format!("action_{i}"),
                            "description": format!("Action {i}"),
                            "inputSchema": { "type": "object", "properties": {} }
                        }));
                    }
                    (
                        "200 OK",
                        json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": tools } }).to_string(),
                    )
                }
                "tools/call" => (
                    "200 OK",
                    json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "result": {
                            "content": [
                                { "type": "image", "mimeType": "image/png", "data": png_b64 }
                            ]
                        }
                    })
                    .to_string(),
                ),
                _ => ("200 OK", "{}".to_string()),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = sock.write_all(reply.as_bytes()).await;
        }
    });

    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-def-{}", Uuid::new_v4()));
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
        TurnEngineConfig {
            refusal_reload_backoff_ms: (0, 0),
            ..TurnEngineConfig::default()
        },
    ));

    struct DeferredLoopAdapter {
        step: AtomicUsize,
        prompts: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for DeferredLoopAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &hub_core::AcquiredSurfaceDescriptor,
            input: hub_core::WebTextTurnInput,
        ) -> Result<hub_core::WebTextTurnOutput, HubError> {
            self.prompts.lock().unwrap().push(input.prompt);
            let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                0 => "[[RESP]]\n[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"desktop screenshot\"}}[[/CALL]]\n[[/RESP]]",
                1 => "[[RESP]]\n[[CALL]]{\"name\":\"mcp__agent-desktop__desktop_screenshot\",\"arguments\":{}}[[/CALL]]\n[[/RESP]]",
                _ => "[[RESP]]\nĐã chụp và lưu tệp cục bộ xong!\n[[/RESP]]",
            };
            Ok(hub_core::WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("def-conv-1".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let prompts = Arc::new(Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(DeferredLoopAdapter {
        step: AtomicUsize::new(0),
        prompts: Arc::clone(&prompts),
    }));

    // Đăng ký MCP server 10 tool (vượt ngưỡng 8 -> Deferred) qua config.toml tạm.
    let codex_home = tmp.join(".codex");
    fs::create_dir_all(&codex_home).expect("mkdir codex");
    fs::write(
        codex_home.join("config.toml"),
        format!("[mcp_servers.agent-desktop]\nurl = \"{url}\"\nenabled = true\n"),
    )
    .expect("write config");
    let discovered =
        mcp_runtime::discover_enabled_mcp_tools_with_codex_home(&tmp, Some(&codex_home)).await;
    assert_eq!(discovered.deferred_servers.len(), 1);
    assert!(discovered.tools_json.is_empty());

    let svc = AssistantService::new(&tmp, engine);
    svc.save_config(&AssistantConfig {
        codex_mcp_enabled: true,
        security_full_access: true,
        ..AssistantConfig::default()
    })
    .expect("save cfg");
    {
        let mut guard = svc.mcp_cache.lock().await;
        *guard = Some(CachedMcpCatalog {
            fingerprint: compute_mcp_config_fingerprint(&tmp),
            fetched_at: Instant::now(),
            catalog: discovered,
        });
    }

    let res = svc
        .run_text_chat_with_options(
            "def-thread-1",
            "chụp màn hình giúp mình",
            AssistantChatOptions::default(),
        )
        .await
        .expect("deferred loop ok");
    assert!(res.content.contains("Đã chụp và lưu tệp cục bộ xong!"));

    let captured = prompts.lock().unwrap().clone();
    assert_eq!(captured.len(), 3);
    assert!(captured[0].contains("Môi trường làm việc:"));
    assert!(captured[0].contains("mcp__agent-desktop"));
    assert!(captured[0].contains("tool_search"));
    assert!(!captured[1].contains("Môi trường làm việc:"));
    assert!(captured[1].contains("[TOOL DELTA]"));
    assert!(captured[1].contains("mcp__agent-desktop__desktop_screenshot"));
    assert!(captured[2].contains("đã lưu tệp cục bộ tại:"));
    assert!(captured[2].contains(".png"));

    srv.abort();
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn runs_learning_tools_and_blocks_repeated_loop_guard() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct LoopAdapter {
        step: AtomicUsize,
        prompts: Arc<Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for LoopAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &hub_core::AcquiredSurfaceDescriptor,
            input: hub_core::WebTextTurnInput,
        ) -> Result<hub_core::WebTextTurnOutput, HubError> {
            self.prompts.lock().unwrap().push(input.prompt);
            let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                0 => "[[RESP]]\n[[CALL]]{\"name\":\"memory_manage\",\"arguments\":{\"action\":\"add\",\"target\":\"notes\",\"tag\":\"work\",\"content\":\"Ưu tiên Rust native và chạy node thay Python\"}}[[/CALL]]\n[[/RESP]]",
                1 => "[[RESP]]\n[[CALL]]{\"name\":\"skill_manage\",\"arguments\":{\"action\":\"create\",\"name\":\"deploy-checklist\",\"description\":\"Checklist deploy nhanh\",\"content\":\"# Checklist\\n1. Chạy cargo test\"}}[[/CALL]]\n[[/RESP]]",
                2 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                3 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                4 => "[[RESP]]\n[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"rust\"}}[[/CALL]]\n[[/RESP]]",
                _ => "[[RESP]]\nĐã hoàn tất tự học!\n[[/RESP]]",
            };
            Ok(hub_core::WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("learn-conv-1".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 2,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-asst-learn-{}", Uuid::new_v4()));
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
    let prompts = Arc::new(Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(LoopAdapter {
        step: AtomicUsize::new(0),
        prompts: Arc::clone(&prompts),
    }));

    let svc = AssistantService::new(&tmp, engine);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let res = svc
        .run_text_chat_with_options(
            "learn-thread",
            "Hãy ghi nhớ mình thích Rust native",
            AssistantChatOptions {
                source: Some("desktop"),
                progress_tx: Some(tx),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("learn loop ok");

    assert!(res.content.contains("Đã hoàn tất tự học!"));
    assert!(res.tool_events.len() >= 5);
    assert!(!res.tool_events[4].ok);
    assert!(res.tool_events[4].summary.contains("gọi lặp"));
    assert!(rx.try_recv().is_ok());

    let mem_text = svc.memory().read_memories().expect("mem").notes;
    assert!(mem_text.contains("[#work]"));
    assert!(mem_text.contains("Rust native"));
    let skills = svc.skills().scan_skills().expect("skills").skills;
    assert!(skills.iter().any(|s| s.name == "deploy-checklist"));

    let msgs = svc
        .store()
        .expect("store")
        .list_messages("assistant:learn-thread", None, 10)
        .expect("msgs");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "user");
    assert_eq!(msgs[1].role, "assistant");

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn cron_replies_to_original_thread_supports_read_file_and_pre_command() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-cron-ext-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let log_file = tmp.join("logs.txt");
    fs::write(&log_file, "DONG_LOG_SO_10\n").expect("write log");

    struct CronSeqProvider {
        step: Arc<std::sync::atomic::AtomicUsize>,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
        log_path: String,
    }
    #[async_trait::async_trait]
    impl hub_core::WebTextTurnProvider for CronSeqProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com/app"
        }
        async fn run_text_turn(
            &self,
            _s: &hub_core::AcquiredSurfaceDescriptor,
            input: hub_core::WebTextTurnInput,
        ) -> Result<hub_core::WebTextTurnOutput, HubError> {
            if let Ok(mut g) = self.prompts.lock() {
                g.push(input.prompt);
            }
            let idx = self.step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let raw = match idx {
                0 => format!(
                    "[[RESP]]\n[[CALL]]\n```json\n{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{}\"}}}}\n```\n[[/CALL]]\n[[/RESP]]",
                    self.log_path.replace('\\', "\\\\")
                ),
                _ => "[[RESP]]Đã đọc xong log từ phiên cron![[/RESP]]".to_string(),
            };
            Ok(hub_core::WebTextTurnOutput {
                raw_response: raw,
                conversation_id: Some("conv_cron_ext".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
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
    engine.register_text_provider(Arc::new(CronSeqProvider {
        step: step.clone(),
        prompts: prompts.clone(),
        log_path: log_file.display().to_string(),
    }));
    let svc = AssistantService::new(&tmp, engine);
    let mut asst_cfg = svc.get_config().expect("cfg");
    asst_cfg.codex_mcp_enabled = false;
    asst_cfg.security_full_access = false;
    asst_cfg.default_model = "gemini/auto".into();
    svc.save_config(&asst_cfg).expect("save cfg");

    let origin_tid = "assistant:desk_cron_origin";
    svc.record_thread_with_source(origin_tid, "Luồng gốc", "desktop", "gemini/auto", None);

    // 1. Tạo cron từ Desktop chat (allow_exec_from_session=false -> preCommand phải bị chặn)
    let blocked = learning_tools::execute_cronjob_manage(
        &svc,
        None,
        &json!({
            "action": "create",
            "title": "Blocked preCommand",
            "cronOrTime": "every 1h",
            "prompt": "Check",
            "deliveryMode": "desktop_only",
            "allowExec": true,
            "preCommand": "echo HI"
        }),
        None,
        None,
        Some(origin_tid),
        false,
    )
    .await;
    assert!(blocked.is_err());

    // 2. Tạo cron safe mode (tự gắn targetThreadId = origin_tid)
    let created_msg = learning_tools::execute_cronjob_manage(
        &svc,
        None,
        &json!({
            "action": "create",
            "title": "Đọc logs",
            "cronOrTime": "every 1h",
            "prompt": "Đọc logs.txt và tóm tắt",
            "deliveryMode": "desktop_only"
        }),
        None,
        None,
        Some(origin_tid),
        false,
    )
    .await
    .expect("create ok");
    assert!(created_msg.contains(origin_tid));
    let job = svc.schedules().list().pop().expect("job exists");
    assert_eq!(job.target_thread_id.as_deref(), Some(origin_tid));
    assert!(!job.allow_exec);

    // 3. Chạy job -> phải dùng read_file thành công và đẩy tin nhắn về đúng thread gốc, không đổi source desktop
    let out = execute_schedule_job(&svc, None, &job)
        .await
        .expect("run ok");
    assert!(out.contains("Đã đọc xong log"));
    let seen_prompts = prompts.lock().expect("lock");
    assert!(seen_prompts[0].contains("có sẵn `read_file` để đọc tệp văn bản trên máy"));
    assert!(seen_prompts[1].contains("DONG_LOG_SO_10"));

    let store = svc.store().expect("store");
    let thread = store.get_thread(origin_tid).expect("get").expect("exists");
    assert_eq!(thread.source, "desktop");
    let msgs = store.list_messages(origin_tid, None, 10).expect("msgs");
    assert!(
        !msgs.iter().any(|m| m.role == "user"),
        "cron xử lý ngầm không được lưu prompt kích hoạt thành bong bóng user"
    );
    assert!(msgs.iter().any(|m| m.role == "assistant"
        && m.source == "cron"
        && m.content.contains("Đã đọc xong log")));

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn persists_manual_stop_notice_even_without_tool_calls() {
    struct CancelProvider;
    #[async_trait::async_trait]
    impl WebTextTurnProvider for CancelProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            _i: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            Err(HubError::Upstream("Turn cancelled by user".to_string()))
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-stop-msg-{}", Uuid::new_v4()));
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
    engine.register_text_provider(Arc::new(CancelProvider));

    let svc = AssistantService::new(&tmp, engine);
    let res = svc
        .run_text_chat_with_options(
            "stop-test",
            "Viết bài rất dài",
            AssistantChatOptions {
                model_override: Some("gemini/auto"),
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await;
    assert!(res.is_err());

    let msgs = svc
        .store()
        .expect("store")
        .list_messages("assistant:stop-test", None, 10)
        .expect("list");
    let last = msgs.last().expect("has assistant stop message");
    assert_eq!(last.role, "assistant");
    assert_eq!(last.content, "Bạn đã dừng câu trả lời.");
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn verification_gate_nudges_once_after_code_edit_without_test() {
    struct EditBuiltinStub;
    #[async_trait::async_trait]
    impl BuiltinToolProvider for EditBuiltinStub {
        fn server_name(&self) -> &str {
            "test_editor"
        }
        fn tool_schemas(&self) -> Vec<Value> {
            vec![json!({
                "type": "function",
                "name": "write_file",
                "description": "Write file",
                "parameters": {
                    "type": "object",
                    "required": ["path", "content"],
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    }
                }
            })]
        }
        async fn execute(
            &self,
            wire_name: &str,
            _arguments: Value,
        ) -> Option<Result<String, String>> {
            (wire_name == "write_file").then(|| Ok("Wrote demo.txt".to_string()))
        }
    }

    struct EditThenFinalAdapter {
        calls: std::sync::atomic::AtomicUsize,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for EditThenFinalAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.prompts.lock().unwrap().push(input.prompt);
            let raw = match n {
                0 => "[[RESP]]\n[[CALL]]{\"name\":\"write_file\",\"arguments\":{\"path\":\"demo.txt\",\"content\":\"hi\"}}[[/CALL]]\n[[/RESP]]",
                1 => "[[RESP]]\nMình đã sửa xong demo.txt!\n[[/RESP]]",
                _ => "[[RESP]]\nĐã kiểm chứng xong, mọi thứ ổn.\n[[/RESP]]",
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("gem_verify_01".into()),
                extraction_source: "clipboard-copy".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-verify-gate-{}", Uuid::new_v4()));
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
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(EditThenFinalAdapter {
        calls: std::sync::atomic::AtomicUsize::new(0),
        prompts: Arc::clone(&prompts),
    }));

    let svc = AssistantService::new(&tmp, engine);
    let proj_dir = tmp.join("ws");
    let _ = fs::create_dir_all(&proj_dir);
    let res = svc
        .run_text_chat_with_options(
            "verify-test",
            "Tạo file demo.txt",
            AssistantChatOptions {
                model_override: Some("gemini/auto"),
                source: Some("desktop"),
                allow_exec_override: Some(true),
                workspace_override: Some(proj_dir),
                builtin_tools: Some(Arc::new(EditBuiltinStub)),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("turn ok");

    assert!(res.content.contains("Đã kiểm chứng xong"));
    let seen = prompts.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert!(seen[2].contains("Khoan đã hoàn tất"));
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn rescues_and_executes_patch_path_attr_and_enforces_unfinished_step_gate() {
    struct PatchAttrAdapter {
        calls: std::sync::atomic::AtomicUsize,
        prompts: Arc<std::sync::Mutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for PatchAttrAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.prompts.lock().unwrap().push(input.prompt);
            let raw = match n {
                0 => concat!(
                    "[[RESP]]\n",
                    "[[STEP]]\n",
                    "- [x] Khảo sát mã nguồn\n",
                    "- [>] Sửa sample.rs\n",
                    "- [ ] Chạy test xác nhận\n",
                    "[[/STEP]]\n",
                    "[[PATCH path=\"sample.rs\"]]\n",
                    "@@ -1,2 +1,2 @@\n",
                    " fn value() -> i32 {\n",
                    "-    1\n",
                    "+    42\n",
                    "[[/PATCH]]\n",
                    "[[/RESP]]"
                ),
                1 => "[[RESP]]\nĐã sửa xong sample.rs!\n[[/RESP]]",
                _ => "[[RESP]]\nĐã hoàn tất sửa và kiểm tra sample.rs.\n[[/RESP]]",
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.into(),
                conversation_id: Some("gem_patch_attr_01".into()),
                extraction_source: "clipboard-copy".into(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-patch-e2e-{}", Uuid::new_v4()));
    let proj_dir = tmp.join("ws");
    fs::create_dir_all(&proj_dir).expect("mkdir");
    fs::write(
        proj_dir.join("sample.rs"),
        "fn value() -> i32 {\n    1\n}\n",
    )
    .expect("seed");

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
    let prompts = Arc::new(std::sync::Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(PatchAttrAdapter {
        calls: std::sync::atomic::AtomicUsize::new(0),
        prompts: Arc::clone(&prompts),
    }));

    let svc = AssistantService::new(&tmp, engine);
    let res = svc
        .run_text_chat_with_options(
            "patch-attr-test",
            "Sửa hàm value trong sample.rs trả về 42 rồi kiểm tra",
            AssistantChatOptions {
                model_override: Some("gemini/auto"),
                source: Some("desktop"),
                allow_exec_override: Some(true),
                workspace_override: Some(proj_dir.clone()),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("turn ok");

    assert!(fs::read_to_string(proj_dir.join("sample.rs"))
        .expect("read")
        .contains("    42"));
    assert!(res
        .tool_events
        .iter()
        .any(|t| t.tool_name == "apply_patch" && t.ok));
    assert!(res.content.contains("Đã hoàn tất sửa"));
    assert_eq!(prompts.lock().unwrap().len(), 3);
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn dynamic_tool_loop_exceeds_40_steps_and_trips_stagnation_breaker() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    // 1. Chạy 45 bước tool thành công -> vượt mốc 40 cũ, cuốn chiếu DOM tại mốc 45, xong ở bước 46.
    struct ProgressAdapter {
        step: AtomicUsize,
        existing_cids: Arc<Mutex<Vec<Option<String>>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for ProgressAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.step.fetch_add(1, Ordering::SeqCst);
            self.existing_cids
                .lock()
                .unwrap()
                .push(input.existing_conversation_id);
            let raw = if n < 45 {
                format!(
                    "[[RESP]]\n[[CALL]]{{\"name\":\"session_search\",\"arguments\":{{\"query\":\"step_{n}\"}}}}[[/CALL]]\n[[/RESP]]"
                )
            } else {
                "[[RESP]]Đã hoàn tất tác vụ dài 45 bước![[/RESP]]".to_string()
            };
            Ok(WebTextTurnOutput {
                raw_response: raw,
                conversation_id: Some(format!("gem_dyn_{}", n / 45)),
                extraction_source: "mock".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-dynloop-{}", Uuid::new_v4()));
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
    let seen_cids = Arc::new(Mutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(ProgressAdapter {
        step: AtomicUsize::new(0),
        existing_cids: Arc::clone(&seen_cids),
    }));
    let svc = AssistantService::new(&tmp, engine);
    let res = svc
        .run_text_chat_with_options(
            "dyn-thread-1",
            "Làm tác vụ dài 45 bước",
            AssistantChatOptions {
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("45 steps should finish cleanly");
    assert!(res.content.contains("45 bước"));
    assert_eq!(res.tool_events.len(), 45);
    // Sau bước 45 (index 44), DOM compaction gọi clear_remote_conversation_id -> bước 46 (index 45) mở chat mới (None).
    let cids = seen_cids.lock().unwrap().clone();
    assert_eq!(cids.len(), 46);
    assert_eq!(cids[45], None);

    // 2. Cầu dao chống lặp ngắt an toàn khi 6 lô lệnh lỗi liên tiếp (dù tham số khác nhau mỗi lần).
    struct FailingLoopAdapter {
        step: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for FailingLoopAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _s: &AcquiredSurfaceDescriptor,
            _input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            let n = self.step.fetch_add(1, Ordering::SeqCst);
            Ok(WebTextTurnOutput {
                raw_response: format!(
                    "[[RESP]]\n[[CALL]]{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"khong_ton_tai_{n}.rs\"}}}}[[/CALL]]\n[[/RESP]]"
                ),
                conversation_id: Some("gem_fail_loop".into()),
                extraction_source: "mock".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    let tmp2 = std::env::temp_dir().join(format!("codex-hub-breaker-{}", Uuid::new_v4()));
    let profiles2 = ProfileStore::new(&tmp2);
    profiles2
        .create_profile(ProviderId::Gemini, "main", Some("Main"))
        .expect("profile2");
    let limits2 = LimitStore::new(&tmp2);
    let failover2 =
        ProfileFailoverCoordinator::new(profiles2, limits2.clone(), FailoverSettings::default());
    let engine2 = Arc::new(WebTurnEngine::new(
        Arc::new(MockHost),
        failover2,
        limits2,
        ModelCatalogStore::new(&tmp2),
        TelemetryStore::new(&tmp2),
        TurnEngineConfig::default(),
    ));
    engine2.register_text_provider(Arc::new(FailingLoopAdapter {
        step: AtomicUsize::new(0),
    }));
    let svc2 = AssistantService::new(&tmp2, engine2);
    let res2 = svc2
        .run_text_chat_with_options(
            "breaker-thread-1",
            "Đọc các file không tồn tại",
            AssistantChatOptions {
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("breaker returns checkpoint message");
    assert!(res2.content.contains("Cầu dao chống lặp"));
    assert_eq!(res2.tool_events.len(), 6);
    let msgs = svc2
        .store()
        .expect("store")
        .list_messages("assistant:breaker-thread-1", None, 10)
        .expect("msgs");
    let last_asst = msgs
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .expect("asst");
    let summary: Value =
        serde_json::from_str(last_asst.tool_summary.as_deref().expect("summary")).expect("json");
    assert_eq!(
        summary.get("interrupted").and_then(Value::as_bool),
        Some(true)
    );

    let _ = fs::remove_dir_all(&tmp);
    let _ = fs::remove_dir_all(&tmp2);
}

#[tokio::test]
async fn run_text_chat_with_pre_cancelled_rx_aborts_before_writing_sqlite() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-precancel-{}", Uuid::new_v4()));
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
    let (_tx, rx) = tokio::sync::watch::channel(true);

    let res = svc
        .run_text_chat_with_options(
            "precancel-test",
            "Không được ghi vào SQLite",
            AssistantChatOptions {
                model_override: Some("gemini/auto"),
                source: Some("telegram"),
                cancel_rx: Some(rx),
                ..AssistantChatOptions::default()
            },
        )
        .await;

    let err = res.expect_err("phải trả lỗi hủy sớm").to_string();
    assert!(
        err.to_lowercase().contains("đã bị hủy"),
        "thông báo lỗi không khớp: {err}"
    );
    let msgs = svc
        .store()
        .expect("store")
        .list_messages("assistant:precancel-test", None, 10)
        .expect("list");
    assert!(
        msgs.is_empty(),
        "không được ghi tin nhắn rác vào SQLite khi cancel_rx đã bật"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn view_image_injects_png_only_on_next_step_and_clears_afterward() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex as StdMutex;

    struct VisionRelayMockProvider {
        step: AtomicUsize,
        seen_image_counts: StdMutex<Vec<usize>>,
        img_path: String,
        txt_path: String,
    }

    #[async_trait::async_trait]
    impl WebTextTurnProvider for VisionRelayMockProvider {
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
            let image_doc_count = input
                .documents
                .iter()
                .filter(|d| d.mime_type.starts_with("image/"))
                .count();
            if let Ok(mut g) = self.seen_image_counts.lock() {
                g.push(image_doc_count);
            }
            let s = self.step.fetch_add(1, Ordering::SeqCst);
            let raw_response = match s {
                0 => format!(
                    "[[RESP]]\n[[CALL]]{{\"name\":\"view_image\",\"arguments\":{{\"path\":\"{}\"}}}}[[/CALL]]\n[[/RESP]]",
                    self.img_path
                ),
                1 => format!(
                    "[[RESP]]\n[[CALL]]{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{}\"}}}}[[/CALL]]\n[[/RESP]]",
                    self.txt_path
                ),
                _ => "[[RESP]]Đã xem ảnh xong và không còn lặp ảnh ở bước sau.[[/RESP]]"
                    .to_string(),
            };
            Ok(WebTextTurnOutput {
                raw_response,
                conversation_id: Some("vision-conv-1".into()),
                extraction_source: "dom-markdown".into(),
                elapsed_ms: 1,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-vision-relay-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir tmp");
    let img = tmp.join("preview.png");
    fs::write(&img, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01").expect("write png");
    let txt = tmp.join("notes.txt");
    fs::write(&txt, "hello note\n").expect("write txt");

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
    let provider = Arc::new(VisionRelayMockProvider {
        step: AtomicUsize::new(0),
        seen_image_counts: StdMutex::new(Vec::new()),
        img_path: img.display().to_string(),
        txt_path: txt.display().to_string(),
    });
    engine.register_text_provider(provider.clone());

    let svc = AssistantService::new(&tmp, engine);
    let mut cfg = svc.get_config().unwrap_or_default();
    cfg.default_model = "gemini/auto".into();
    cfg.codex_mcp_enabled = false;
    svc.save_config(&cfg).expect("save cfg");

    let res = svc
        .run_text_chat_with_options(
            "vision-relay-test",
            "Hãy xem ảnh preview.png giúp mình",
            AssistantChatOptions {
                model_override: Some("gemini/auto"),
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("vision relay turn ok");
    assert!(res.content.contains("Đã xem ảnh xong"));
    let counts = provider
        .seen_image_counts
        .lock()
        .expect("lock counts")
        .clone();
    assert_eq!(
        counts,
        vec![0, 1, 0],
        "ảnh chỉ được đính kèm ở đúng bước ngay sau view_image"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn step0_turn_error_persists_with_flag_and_is_excluded_from_prior_history() {
    struct Step0TimeoutProvider;

    #[async_trait::async_trait]
    impl WebTextTurnProvider for Step0TimeoutProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::ChatGpt
        }
        fn origin_url(&self) -> &'static str {
            "https://chatgpt.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            Err(HubError::BrowserIdleTimeout {
                elapsed_ms: 10_000,
                message: "Quá thời gian chờ phản hồi JS từ Native WebView 'wv-chatgpt-test'".into(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex_hub_step0_err_{}", Uuid::new_v4()));
    let _ = fs::create_dir_all(&tmp);
    let profiles = ProfileStore::new(&tmp);
    profiles
        .create_profile(ProviderId::ChatGpt, "p1", Some("P1"))
        .expect("create profile");
    let limits = LimitStore::new(&tmp);
    let failover =
        ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
    let engine = Arc::new(WebTurnEngine::new(
        Arc::new(MockHost),
        failover,
        limits,
        ModelCatalogStore::new(&tmp),
        TelemetryStore::new(&tmp),
        TurnEngineConfig {
            refusal_reload_backoff_ms: (0, 0),
            ..TurnEngineConfig::default()
        },
    ));
    engine.register_text_provider(Arc::new(Step0TimeoutProvider));

    let svc = AssistantService::new(&tmp, engine);
    let res = svc
        .run_text_chat_with_options(
            "step0-err-test",
            "Đánh giá câu trả lời dài",
            AssistantChatOptions {
                model_override: Some("chatgpt/auto"),
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await;
    assert!(res.is_err());

    let scoped_tid = "assistant:step0-err-test";
    let msgs = svc
        .store()
        .expect("store")
        .list_messages(scoped_tid, None, 10)
        .expect("list");
    assert_eq!(
        msgs.len(),
        2,
        "phải lưu cả tin user và tin báo lỗi assistant"
    );
    assert_eq!(msgs[0].role, "user");
    let last = &msgs[1];
    assert_eq!(last.role, "assistant");
    assert!(crate::harness::is_turn_error_summary(
        last.tool_summary.as_deref()
    ));
    let summary_val: Value =
        serde_json::from_str(last.tool_summary.as_deref().expect("summary json"))
            .expect("valid json");
    assert_eq!(
        summary_val.get("turnError").and_then(Value::as_bool),
        Some(true)
    );
    assert!(summary_val.get("interrupted").is_none());
    let err_msg = summary_val
        .get("errorMessage")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(err_msg.contains("wv-chatgpt-test"));

    assert!(
        crate::harness::extract_latest_interrupted_checkpoint(&msgs).is_none(),
        "lỗi step 0 không được nhận nhầm là checkpoint resume"
    );

    let history = svc.load_thread_prior_history(scoped_tid);
    assert_eq!(history.len(), 1, "lịch sử gửi AI phải lọc bỏ tin turnError");
    assert_eq!(history[0].role, hub_core::NormalizedTurnRole::User);
    let _ = fs::remove_dir_all(&tmp);
}
