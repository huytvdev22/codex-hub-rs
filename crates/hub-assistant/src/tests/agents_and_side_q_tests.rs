//! Kiểm thử Side Question, Đội ngũ Chuyên gia (`Specialist Agents`) và `ask_agent` đồng bộ/chạy nền.

use super::MockHost;
use crate::*;
use hub_browser_host::{FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore};
use hub_core::{
    AcquiredSurfaceDescriptor, WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
};
use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};
use std::fs;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn run_side_question_uses_smart_context_slice_ephemeral_and_keeps_main_thread_clean() {
    use std::sync::Mutex as StdMutex;
    struct SideCaptureProvider {
        captured: Arc<StdMutex<Vec<(String, bool)>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for SideCaptureProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            self.captured
                .lock()
                .unwrap()
                .push((input.prompt, input.use_saved_chats));
            Ok(WebTextTurnOutput {
                raw_response: "[[RESP]]Đây là giải thích cô đọng.[[/RESP]]".to_string(),
                conversation_id: Some("ephemeral:gemini:s1:n1".to_string()),
                extraction_source: "mock".to_string(),
                elapsed_ms: 8,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-side-q-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let profiles = ProfileStore::new(&tmp);
    profiles
        .create_profile(ProviderId::Gemini, "p1", None)
        .expect("p1");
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
            use_saved_chats: true,
            ..TurnEngineConfig::default()
        },
    ));
    let captured = Arc::new(StdMutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(SideCaptureProvider {
        captured: Arc::clone(&captured),
    }));
    let svc = AssistantService::new(&tmp, engine);
    let store = svc.store().expect("store");
    let tid = "assistant:main-thread-1";
    svc.record_thread_with_source(tid, "Kiến trúc Cache", "desktop", "gemini/auto", None);
    let m1 = store
        .append_message(NewAssistantMessage {
            thread_id: tid,
            role: "user",
            source: "desktop",
            content: "Mình đang chọn chiến lược cache cho gateway.",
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
    let m2 = store
        .append_message(NewAssistantMessage {
            thread_id: tid,
            role: "assistant",
            source: "desktop",
            content: "Nên dùng write-through kết hợp TTL ngắn để tránh lệch dữ liệu.",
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
    assert!(m1.id < m2.id);

    let res1 = svc
        .run_side_question(SideQuestionParams {
            turn_id: Some("side_t1".into()),
            thread_id: Some(tid),
            anchor_message_id: Some(m2.id),
            selected_text: "write-through",
            question: "write-through khác write-back thế nào?",
            model_override: Some("gemini/auto"),
            reasoning_effort: None,
            history: &[],
        })
        .await
        .expect("side q 1");
    assert!(res1.content.contains("giải thích cô đọng"));

    let hist = vec![
        SideQuestionTurn {
            role: "user".into(),
            content: "write-through khác write-back thế nào?".into(),
        },
        SideQuestionTurn {
            role: "assistant".into(),
            content: res1.content.clone(),
        },
    ];
    let res2 = svc
        .run_side_question(SideQuestionParams {
            turn_id: Some("side_t2".into()),
            thread_id: Some(tid),
            anchor_message_id: Some(m2.id),
            selected_text: "write-through",
            question: "Còn latency thì sao?",
            model_override: Some("gemini/auto"),
            reasoning_effort: None,
            history: &hist,
        })
        .await
        .expect("side q 2");
    assert!(res2.content.contains("giải thích cô đọng"));

    // Kiểm tra luồng chính không bị thêm tin nhắn nào.
    let main_msgs = store.list_messages(tid, None, 20).expect("list");
    assert_eq!(main_msgs.len(), 2);

    // Kiểm tra prompt gửi đi có context slice, ép ephemeral (`use_saved_chats == false`) và giữ multi-turn.
    let cap = captured.lock().unwrap().clone();
    assert_eq!(cap.len(), 2);
    assert!(!cap[0].1);
    assert!(cap[0].0.contains("write-through khác write-back thế nào?"));
    assert!(cap[0].0.contains("Đoạn mình đang bôi đen cần hỏi riêng"));
    assert!(cap[0].0.contains("Kiến trúc Cache"));
    assert!(cap[0].0.contains("chiến lược cache cho gateway"));
    assert!(!cap[1].1);
    assert!(cap[1].0.contains("Còn latency thì sao?"));
    assert!(cap[1].0.contains("Đây là giải thích cô đọng."));
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn specialist_agents_isolate_two_tier_memory_and_delegate_via_ask_agent() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex as StdMutex;

    struct SpecialistDelegateProvider {
        step: AtomicUsize,
        prompts: Arc<StdMutex<Vec<String>>>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for SpecialistDelegateProvider {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            self.prompts.lock().unwrap().push(input.prompt);
            let raw = match self.step.fetch_add(1, Ordering::SeqCst) {
                // Lượt 0: Tổng quản gọi ask_agent nhờ Kỹ sư
                0 => "[[RESP]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"@kysu\",\"task\":\"Kiểm tra quy tắc Rust trong playbook riêng\"}}[[/CALL]]\n[[/RESP]]",
                // Lượt 1: Kỹ sư xử lý subturn với bộ nhớ riêng của Kỹ sư
                1 => "[[RESP]]Báo cáo Kỹ sư: Đã kiểm tra playbook Rust, cấm unwrap runtime.[[/RESP]]",
                // Lượt 2: Tổng quản tổng hợp báo cáo cho người dùng
                _ => "[[RESP]]Tổng quản đã nhận báo cáo từ Kỹ sư và hoàn tất.[[/RESP]]",
            };
            Ok(WebTextTurnOutput {
                raw_response: raw.to_string(),
                conversation_id: Some("conv_spec".to_string()),
                extraction_source: "mock".to_string(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("codex-hub-specialists-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let profiles = ProfileStore::new(&tmp);
    profiles
        .create_profile(ProviderId::Gemini, "p1", None)
        .expect("p1");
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
    let prompts = Arc::new(StdMutex::new(Vec::new()));
    engine.register_text_provider(Arc::new(SpecialistDelegateProvider {
        step: AtomicUsize::new(0),
        prompts: prompts.clone(),
    }));
    let svc = AssistantService::new(&tmp, engine);
    let store = svc.store().expect("store");
    svc.agents()
        .upsert(UpsertAgentInput {
            id: Some("kysu".into()),
            name: "Kỹ sư".into(),
            icon: Some("terminal".into()),
            handle: Some("@kysu".into()),
            allow_exec: Some(true),
            allow_delegate: Some(true),
            ..Default::default()
        })
        .expect("create kysu");
    svc.agents()
        .upsert(UpsertAgentInput {
            id: Some("studio".into()),
            name: "Studio".into(),
            icon: Some("mic".into()),
            handle: Some("@studio".into()),
            allow_exec: Some(false),
            allow_delegate: Some(false),
            ..Default::default()
        })
        .expect("create studio");

    // Ghi bộ nhớ riêng cho Kỹ sư và Studio -> kiểm tra cô lập tuyệt đối khỏi nhau và khỏi Default.
    let kysu_mem = svc.memory_for_scope(Some("kysu")).expect("kysu mem");
    kysu_mem
        .add_entry(
            MemoryTab::Preferences,
            "Cấm tuyệt đối unwrap trên luồng runtime Rust",
            Some("rust"),
        )
        .expect("add kysu playbook");
    let studio_mem = svc.memory_for_scope(Some("studio")).expect("studio mem");
    studio_mem
        .add_entry(
            MemoryTab::Notes,
            "Kịch bản podcast mở đầu dưới 25 từ",
            Some("podcast"),
        )
        .expect("add studio note");
    store.sync_memory_index(true).expect("sync fts");

    let hits_kysu = store
        .search_memory_fts_scoped("unwrap podcast", Some("kysu"), None, None, 10)
        .expect("fts kysu");
    assert!(hits_kysu.iter().any(|h| h.content.contains("unwrap")));
    assert!(!hits_kysu.iter().any(|h| h.content.contains("podcast")));

    let hits_studio = store
        .search_memory_fts_scoped("unwrap podcast", Some("studio"), None, None, 10)
        .expect("fts studio");
    assert!(hits_studio.iter().any(|h| h.content.contains("podcast")));
    assert!(!hits_studio.iter().any(|h| h.content.contains("unwrap")));

    // Thực thi luồng Tổng quản -> ủy quyền ask_agent sang Kỹ sư.
    let out = svc
        .run_text_chat_with_options(
            "desk_main_delegate",
            "Nhờ kiểm tra quy tắc code Rust giúp mình",
            AssistantChatOptions {
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("delegate chat");
    assert_eq!(out.agent_id, "default");
    assert!(out.content.contains("Tổng quản đã nhận báo cáo"));

    // Đảm bảo subturn tạm thời không tạo thread rác trong SQLite.
    let threads = store.list_threads(None, None, 20);
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].thread_id, "assistant:desk_main_delegate");
    assert_eq!(threads[0].agent_id.as_deref(), Some("default"));

    // Kiểm tra prompt lượt 0 (Tổng quản) KHÔNG bị nhiễu bởi playbook riêng của Kỹ sư,
    // nhưng prompt lượt 1 (subturn Kỹ sư) CÓ nạp playbook riêng của Kỹ sư và KHÔNG lộ ask_agent đệ quy.
    let captured = prompts.lock().unwrap().clone();
    assert_eq!(captured.len(), 3);
    assert!(!captured[0].contains("Cấm tuyệt đối unwrap"));
    assert!(captured[1].contains("Cấm tuyệt đối unwrap"));
    assert!(captured[2].contains("Báo cáo từ ⌘ Kỹ sư"));

    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn ask_agent_background_returns_immediately_and_fans_in_report_to_parent_thread() {
    use std::sync::Mutex as StdMutex;

    struct BgDelegateAdapter {
        prompts: Arc<StdMutex<Vec<String>>>,
        callback_tx: tokio::sync::mpsc::UnboundedSender<String>,
    }
    #[async_trait::async_trait]
    impl WebTextTurnProvider for BgDelegateAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            self.prompts.lock().unwrap().push(input.prompt.clone());
            let reply = if input.prompt.contains("ĐÃ HOÀN TẤT 2/2 JOB") {
                let _ = self.callback_tx.send(input.prompt.clone());
                "[[RESP]]Tổng kết đủ báo cáo từ cả Studio và Kỹ sư.[[/RESP]]"
            } else if input.prompt.contains("Lập dàn ý podcast")
                && input.prompt.contains("Yêu cầu phối hợp nội bộ")
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                "[[RESP]]Dàn ý podcast 3 ý xong.[[/RESP]]"
            } else if input.prompt.contains("Kiểm tra kiến trúc module")
                && input.prompt.contains("Yêu cầu phối hợp nội bộ")
            {
                tokio::time::sleep(std::time::Duration::from_millis(45)).await;
                "[[RESP]]Kiến trúc module ổn định.[[/RESP]]"
            } else if input.prompt.contains("Đã giao việc chạy nền cho") {
                "[[RESP]]Đã giao việc chạy nền cho Studio và Kỹ sư, bạn cứ nhắn tiếp bình thường nhé.[[/RESP]]"
            } else {
                "[[RESP]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"studio\",\"task\":\"Lập dàn ý podcast\",\"background\":true}}[[/CALL]]\n[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"kysu\",\"task\":\"Kiểm tra kiến trúc module\",\"background\":true}}[[/CALL]]\n[[/RESP]]"
            };
            Ok(WebTextTurnOutput {
                raw_response: reply.to_string(),
                conversation_id: Some("ephemeral:gemini:mock:bg_conv".to_string()),
                extraction_source: "mock".to_string(),
                elapsed_ms: 5,
                timing: Default::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("hub_ask_bg_{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let profiles = ProfileStore::new(&tmp);
    profiles
        .create_profile(ProviderId::Gemini, "p1", None)
        .expect("p1");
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
            use_saved_chats: true,
            max_concurrent_turns_per_profile: 4,
            ..TurnEngineConfig::default()
        },
    ));
    let prompts = Arc::new(StdMutex::new(Vec::new()));
    let (cb_tx, mut cb_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    engine.register_text_provider(Arc::new(BgDelegateAdapter {
        prompts: Arc::clone(&prompts),
        callback_tx: cb_tx,
    }));

    let svc = AssistantService::new(&tmp, engine);
    let store = svc.store().expect("store");
    svc.agents()
        .upsert(UpsertAgentInput {
            id: Some("kysu".into()),
            name: "Kỹ sư".into(),
            icon: Some("terminal".into()),
            handle: Some("@kysu".into()),
            allow_exec: Some(true),
            allow_delegate: Some(true),
            ..Default::default()
        })
        .expect("create kysu");
    svc.agents()
        .upsert(UpsertAgentInput {
            id: Some("studio".into()),
            name: "Studio".into(),
            icon: Some("mic".into()),
            handle: Some("@studio".into()),
            allow_exec: Some(false),
            allow_delegate: Some(false),
            ..Default::default()
        })
        .expect("create studio");

    let out = svc
        .run_text_chat_with_options(
            "desk_bg_delegate",
            "Nhờ giao việc nền song song cho Studio và Kỹ sư",
            AssistantChatOptions {
                source: Some("desktop"),
                ..AssistantChatOptions::default()
            },
        )
        .await
        .expect("turn 1 ok");
    assert!(out.content.contains("Đã giao việc chạy nền"));

    // Chờ callback fan-in tự động gom đủ 2 báo cáo chuyên gia và đánh thức lại luồng cha đúng 1 lần.
    let cb_prompt = tokio::time::timeout(std::time::Duration::from_secs(5), cb_rx.recv())
        .await
        .unwrap_or_else(|_| {
            let ps = prompts.lock().unwrap().clone();
            let js = svc.async_jobs.list(Some("assistant:desk_bg_delegate"));
            panic!(
                "callback timeout; jobs={:?}; prompts_len={}; last_prompt={:?}",
                js.iter()
                    .map(|j| (j.id.clone(), j.status.as_label(), j.output_tail.clone()))
                    .collect::<Vec<_>>(),
                ps.len(),
                ps.last().map(|s| s.chars().take(260).collect::<String>())
            );
        })
        .expect("callback prompt");
    assert!(cb_prompt.contains("Dàn ý podcast 3 ý xong."));
    assert!(cb_prompt.contains("Kiến trúc module ổn định."));
    assert!(cb_prompt.contains("### Chuyên gia nền `agent_"));

    let jobs = svc.async_jobs.list(Some("assistant:desk_bg_delegate"));
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j.status == AsyncJobStatus::Completed));

    // Đợi ngắn cho callback lưu message tổng kết vào SQLite.
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let msgs = store
        .list_messages("assistant:desk_bg_delegate", None, 20)
        .expect("list msgs");
    assert!(msgs
        .iter()
        .any(|m| m.source == "async_job" && m.content.contains("Tổng kết đủ báo cáo")));

    let _ = fs::remove_dir_all(&tmp);
}
