//! Kiểm thử đơn vị cho logic thuần của `harness` và `workspace_env`.

use crate::harness::{
    build_fallback_steps_from_focus_trail, build_tool_summary_json,
    build_tool_summary_json_with_async_meta, clamp_steps_with_running_async_jobs,
    current_checklist_step_index, extract_latest_interrupted_checkpoint,
    extract_started_async_job_id, extract_tool_target, finalize_step_timings,
    is_async_exec_status_call, is_code_edit_tool, is_resume_prompt, is_verification_command,
    parse_exec_command_failed, reconcile_step_timings, AsyncLinkMeta, CheckpointMeta,
    TOOL_TARGET_MAX_CHARS,
};
use crate::workspace_env::{capture_workspace_git_snapshot, diff_workspace_git_snapshots};
use crate::*;
use serde_json::{json, Value};
use std::fs;
use uuid::Uuid;

#[test]
fn step_note_state_machine_supports_survey_then_checklist_and_advance() {
    let mut steps = Vec::new();
    // 1. Khảo sát ban đầu: Focus không tạo checklist giả.
    let (changed, focus) = apply_parsed_step_note(
        &mut steps,
        ParsedStepNote::Focus {
            text: "Đọc cấu trúc dự án".to_string(),
        },
    );
    assert!(!changed);
    assert!(steps.is_empty());
    assert_eq!(focus.as_deref(), Some("Đọc cấu trúc dự án"));

    // 2. Sau khi khảo sát xong, AI tự lên checklist.
    let (changed, focus) = apply_parsed_step_note(
        &mut steps,
        parse_step_note_content("- [x] Khảo sát dự án\n- [ ] Sửa backend\n- [ ] Hoàn thiện UI")
            .expect("checklist"),
    );
    assert!(changed);
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0].status, StepChecklistStatus::Done);
    assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
    assert_eq!(steps[2].status, StepChecklistStatus::Pending);
    assert_eq!(focus.as_deref(), Some("Sửa backend"));

    // 3. Vòng sau chỉ gửi Focus thì KHÔNG được xóa checklist đang mở.
    let (changed, focus) = apply_parsed_step_note(
        &mut steps,
        ParsedStepNote::Focus {
            text: "Đang sửa parser.rs".to_string(),
        },
    );
    assert!(!changed);
    assert_eq!(steps.len(), 3);
    assert_eq!(focus.as_deref(), Some("Đang sửa parser.rs"));

    // 4. Chuyển bước ngắn `step: 3`.
    let (changed, focus) =
        apply_parsed_step_note(&mut steps, ParsedStepNote::AdvanceTo { step_index: 3 });
    assert!(changed);
    assert_eq!(steps[0].status, StepChecklistStatus::Done);
    assert_eq!(steps[1].status, StepChecklistStatus::Done);
    assert_eq!(steps[2].status, StepChecklistStatus::InProgress);
    assert_eq!(focus.as_deref(), Some("Hoàn thiện UI"));
}

#[test]
fn rescues_gfm_checklist_from_commentary_with_advance_step_note() {
    use hub_protocol::{StrictResponseParser, StrictWebResponseResult};

    // Mô phỏng đúng mẫu phản hồi thực tế rp_de9f3563 (checklist nằm ngoài [[STEP]] + [[STEP]]step: 2[[/STEP]]).
    let rp1 = r#"[[RESP]]
- [x] Khảo sát cấu trúc thư mục `X-collections`
- [ ] Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`
- [ ] Kiểm tra mã nguồn `doi-may-parallax` (`index.html`, `styles.css`, `app.js`, scripts)
- [ ] Tổng hợp báo cáo review

[[STEP]]step: 2[[/STEP]]
[[CALL]]{"name":"read_file","arguments":{"path":"/Users/huytv/Downloads/X-collections/nano-banana-parallax/SKILL.md","start_line":1,"end_line":200}}[[/CALL]]
[[/RESP]]"#;
    // Mô phỏng rp_881e3c28 (cập nhật checklist ngoài [[STEP]] + [[STEP]]step: 3[[/STEP]]).
    let rp2 = r#"[[RESP]]
- [x] Khảo sát cấu trúc thư mục `X-collections`
- [x] Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`
- [ ] Kiểm tra mã nguồn `doi-may-parallax` (`styles.css`, phần còn lại của `app.js`, `gemini_web_pipeline.mjs`)
- [ ] Tổng hợp báo cáo review

[[STEP]]step: 3[[/STEP]]
[[CALL]]{"name":"read_file","arguments":{"path":"/Users/huytv/Downloads/X-collections/doi-may-parallax/site/styles.css","start_line":1,"end_line":250}}[[/CALL]]
[[/RESP]]"#;

    let mut steps = Vec::new();
    match StrictResponseParser::parse(rp1) {
        StrictWebResponseResult::ToolCalls {
            commentary,
            step_note,
            ..
        } => {
            let (changed, focus) = apply_step_note_with_commentary_fallback(
                &mut steps,
                step_note.as_deref(),
                commentary.as_deref(),
            );
            assert!(changed);
            assert_eq!(steps.len(), 4);
            assert_eq!(steps[0].status, StepChecklistStatus::Done);
            assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
            assert_eq!(steps[2].status, StepChecklistStatus::Pending);
            assert_eq!(
                focus.as_deref(),
                Some("Đọc `nano-banana-parallax/SKILL.md` và `qa_report.json`")
            );
        }
        other => panic!("Kỳ vọng ToolCalls ở rp1, nhận: {other:?}"),
    }

    match StrictResponseParser::parse(rp2) {
        StrictWebResponseResult::ToolCalls {
            commentary,
            step_note,
            ..
        } => {
            let (changed, focus) = apply_step_note_with_commentary_fallback(
                &mut steps,
                step_note.as_deref(),
                commentary.as_deref(),
            );
            assert!(changed);
            assert_eq!(steps.len(), 4);
            assert_eq!(steps[0].status, StepChecklistStatus::Done);
            assert_eq!(steps[1].status, StepChecklistStatus::Done);
            assert_eq!(steps[2].status, StepChecklistStatus::InProgress);
            assert!(focus.is_some());
        }
        other => panic!("Kỳ vọng ToolCalls ở rp2, nhận: {other:?}"),
    }

    // Checklist trần trong commentary không có [[STEP]] vẫn nạp đủ checklist.
    let mut bare_steps = Vec::new();
    let (changed, _) = apply_step_note_with_commentary_fallback(
        &mut bare_steps,
        None,
        Some("- [x] Bước A\n- [ ] Bước B"),
    );
    assert!(changed);
    assert_eq!(bare_steps.len(), 2);

    // Lời dẫn bình thường trong commentary KHÔNG được tạo checklist giả.
    let mut prose_steps = Vec::new();
    let (changed, focus) = apply_step_note_with_commentary_fallback(
        &mut prose_steps,
        None,
        Some("Để mình kiểm tra file này."),
    );
    assert!(!changed);
    assert!(prose_steps.is_empty());
    assert!(focus.is_none());

    // Khi [[STEP]] đã có checklist thì KHÔNG bị commentary ghi đè.
    let mut existing_steps = Vec::new();
    let (changed, _) = apply_step_note_with_commentary_fallback(
        &mut existing_steps,
        Some("- [x] Ưu tiên 1\n- [ ] Ưu tiên 2"),
        Some("- [ ] Phụ 1\n- [ ] Phụ 2\n- [ ] Phụ 3"),
    );
    assert!(changed);
    assert_eq!(existing_steps.len(), 2);
    assert_eq!(existing_steps[0].title, "Ưu tiên 1");
}

#[test]
fn parses_bare_resp_assistant_tool_loop_with_step_and_nested_html() {
    use hub_protocol::{StrictResponseParser, StrictWebResponseResult};

    let turn1 = "[[RESP]]\n[[STEP]]\n- [x] Đọc yêu cầu\n- [ ] Kiểm tra cấu trúc\n[[/STEP]]\n[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"Cargo.toml\"}}[[/CALL]]\n[[/RESP]]";
    match StrictResponseParser::parse(turn1) {
        StrictWebResponseResult::ToolCalls {
            calls, step_note, ..
        } => {
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].name, "read_file");
            let mut steps = Vec::new();
            let parsed = step_note
                .as_deref()
                .and_then(parse_step_note_content)
                .expect("parsed step");
            let (changed, focus) = apply_parsed_step_note(&mut steps, parsed);
            assert!(changed);
            assert_eq!(steps.len(), 2);
            assert_eq!(focus.as_deref(), Some("Kiểm tra cấu trúc"));
        }
        other => panic!("Kỳ vọng ToolCalls, nhận: {other:?}"),
    }

    let turn2 = "[[RESP]]\nVí dụ diff:\n```diff\n-<div>Cũ</div>\n+<div>Mới</div>\n```\nThẻ HTML ngoài codeblock: <div>OK</div>\n[[/RESP]]";
    match StrictResponseParser::parse(turn2) {
        StrictWebResponseResult::FinalAnswer {
            content,
            has_envelope,
            ..
        } => {
            assert!(has_envelope);
            assert!(content.contains("```diff"));
            assert!(content.contains("<div>OK</div>"));
        }
        other => panic!("Kỳ vọng FinalAnswer, nhận: {other:?}"),
    }
}

#[test]
fn parse_exec_command_failed_detects_nonzero_exit_code() {
    assert!(!parse_exec_command_failed("Exit code: 0\nok\n"));
    assert!(parse_exec_command_failed(
        "Exit code: 128\nfatal: not a git repository"
    ));
    assert!(parse_exec_command_failed("exit code: 1\nsome error"));
    assert!(!parse_exec_command_failed("plain text output"));
}

#[test]
fn extract_tool_target_supports_long_cmds_learning_and_mcp_args() {
    let long_cmd = "ls -la && ".repeat(20);
    let t = extract_tool_target("exec_command", &json!({ "cmd": long_cmd })).expect("exec target");
    assert!(t.chars().count() <= TOOL_TARGET_MAX_CHARS);
    assert!(t.ends_with('…'));

    let mem = extract_tool_target(
        "memory_manage",
        &json!({ "action": "add", "content": "Ưa thích giao diện Emerald Dark" }),
    )
    .expect("memory target");
    assert!(mem.contains("add"));
    assert!(mem.contains("Emerald Dark"));

    let mcp = extract_tool_target(
        "mcp__agent-desktop__desktop_screenshot",
        &json!({ "app": "Codex Hub" }),
    )
    .expect("mcp target");
    assert_eq!(mcp, "Codex Hub");

    let mcp_fallback = extract_tool_target("mcp__custom__do_work", &json!({ "display_id": 2 }))
        .expect("mcp fallback");
    assert_eq!(mcp_fallback, "display_id=2");

    let patch = extract_tool_target(
        "apply_patch",
        &json!({ "input": "*** Begin Patch\n*** Update File: src/app.js\n@@\n" }),
    )
    .expect("patch target");
    assert_eq!(patch, "src/app.js");
}

#[test]
fn workspace_git_snapshot_distinguishes_session_changes_from_preexisting_dirty() {
    let repo = std::env::temp_dir().join(format!("codex-hub-gitsnap-{}", Uuid::new_v4()));
    fs::create_dir_all(&repo).expect("mkdir");
    let run_git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git");
        assert!(st.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "qa@example.com"]);
    run_git(&["config", "user.name", "QA"]);
    fs::write(repo.join("preexisting.txt"), "base1\n").expect("w");
    fs::write(repo.join("preexisting_edited.txt"), "base2\n").expect("w");
    run_git(&["add", "-A"]);
    run_git(&["commit", "-m", "init"]);

    // Cả 2 file đều dirty sẵn trước khi lượt chat bắt đầu.
    fs::write(repo.join("preexisting.txt"), "user-dirty-1\n").expect("w");
    fs::write(repo.join("preexisting_edited.txt"), "user-dirty-2\n").expect("w");
    let before = capture_workspace_git_snapshot(&repo).expect("snap before");

    // Trong lượt chat: AI tạo `ai_touched.txt` và sửa tiếp `preexisting_edited.txt` (cùng độ dài bytes!).
    fs::write(repo.join("ai_touched.txt"), "ai-created\n").expect("w");
    fs::write(repo.join("preexisting_edited.txt"), "ai-edited-02\n").expect("w");
    let after = capture_workspace_git_snapshot(&repo).expect("snap after");

    let changed = diff_workspace_git_snapshots(&before, &after);
    assert_eq!(
        changed,
        vec![
            "ai_touched.txt".to_string(),
            "preexisting_edited.txt".to_string()
        ]
    );
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn interrupted_checkpoint_roundtrip_and_fallback_focus_checklist() {
    let fallback = build_fallback_steps_from_focus_trail(&[
        "Đọc file A".into(),
        "Đọc file A".into(),
        "Sửa file B".into(),
    ]);
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].status, StepChecklistStatus::Done);
    assert_eq!(fallback[1].status, StepChecklistStatus::InProgress);

    let tools = vec![ToolExecutionRecord {
        step: 1,
        tool_name: "read_file".into(),
        ok: true,
        summary: "ok".into(),
        target: Some("src/main.rs".into()),
        checklist_step_index: Some(0),
        duration_ms: Some(12),
    }];
    let json_str = build_tool_summary_json(
        &fallback,
        &tools,
        Some(&["src/main.rs".into()]),
        Some(CheckpointMeta {
            interrupted: true,
            original_goal: Some("Triển khai SyncPhoto v1.3.0"),
            last_tool_output: Some("EXIT 0 ok"),
            saved_tool_outputs: &[],
        }),
    )
    .expect("checkpoint json");

    let parsed: Value = serde_json::from_str(&json_str).expect("valid json");
    assert_eq!(
        parsed.get("interrupted").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        parsed.get("originalGoal").and_then(Value::as_str),
        Some("Triển khai SyncPhoto v1.3.0")
    );

    let msgs = vec![AssistantMessageRecord {
        id: 10,
        thread_id: "assistant:t".into(),
        role: "assistant".into(),
        source: "desktop".into(),
        content: "Bị gián đoạn".into(),
        tool_summary: Some(json_str),
        attachments: Vec::new(),
        model: None,
        reasoning_effort: None,
        worked_ms: None,
        input_tokens: None,
        output_tokens: None,
        generation_ms: None,
        created_at_ms: 1,
    }];
    let loaded = extract_latest_interrupted_checkpoint(&msgs).expect("loaded");
    assert_eq!(loaded.steps.len(), 2);
    assert_eq!(
        loaded.original_goal.as_deref(),
        Some("Triển khai SyncPhoto v1.3.0")
    );
    assert_eq!(loaded.last_tool_output.as_deref(), Some("EXIT 0 ok"));
    assert!(is_resume_prompt("Tiếp tục làm tiếp"));
    assert!(is_resume_prompt("check tiếp"));
    assert!(is_verification_command(
        "exec_command",
        &json!({"cmd": "cargo test --workspace"})
    ));
    assert!(is_code_edit_tool("apply_patch"));

    // Tương thích ngược khi không bị gián đoạn.
    let normal = build_tool_summary_json(&[], &tools, None, None).expect("normal");
    assert!(normal.starts_with('['));

    // Ghi metadata liên kết tác vụ nền vào tool_summary JSON v2.
    let waiting_ids = vec!["job_a".to_string(), "job_b".to_string()];
    let waiting_json = build_tool_summary_json_with_async_meta(
        &fallback,
        &tools,
        None,
        None,
        Some(AsyncLinkMeta {
            turn_id: Some("turn_origin_99"),
            waiting_async_jobs: &waiting_ids,
            origin_turn_id: None,
            origin_message_id: None,
            async_job_ids: &[],
        }),
        &[],
    )
    .expect("waiting json");
    let waiting_val: Value = serde_json::from_str(&waiting_json).expect("valid waiting json");
    assert_eq!(waiting_val["turnId"], "turn_origin_99");
    assert_eq!(waiting_val["waitingAsyncJobs"], json!(["job_a", "job_b"]));
    assert!(waiting_val.get("interrupted").is_none());
}

#[test]
fn reconcile_and_finalize_step_timings_tracks_wall_clock_duration() {
    let mut phase_start = 1_000u64;
    let prev: Vec<StepChecklistItem> = Vec::new();
    let mut step1 = vec![
        StepChecklistItem {
            title: "Khảo sát".into(),
            status: StepChecklistStatus::InProgress,
            elapsed_ms: None,
            started_at_ms: None,
        },
        StepChecklistItem {
            title: "Sửa code".into(),
            status: StepChecklistStatus::Pending,
            elapsed_ms: None,
            started_at_ms: None,
        },
        StepChecklistItem {
            title: "Kiểm thử".into(),
            status: StepChecklistStatus::Pending,
            elapsed_ms: None,
            started_at_ms: None,
        },
    ];
    reconcile_step_timings(&prev, &mut step1, &mut phase_start, 5_000);
    assert_eq!(step1[0].started_at_ms, Some(1_000));
    assert_eq!(current_checklist_step_index(&step1), Some(0));

    let mut step2 = step1.clone();
    step2[0].status = StepChecklistStatus::Done;
    step2[1].status = StepChecklistStatus::InProgress;
    step2[0].started_at_ms = None;
    reconcile_step_timings(&step1, &mut step2, &mut phase_start, 11_000);
    assert_eq!(step2[0].elapsed_ms, Some(10_000));
    assert_eq!(step2[0].started_at_ms, None);
    assert_eq!(step2[1].started_at_ms, Some(11_000));
    assert_eq!(current_checklist_step_index(&step2), Some(1));

    finalize_step_timings(&mut step2, phase_start, 21_000, true);
    assert_eq!(step2[0].elapsed_ms, Some(10_000));
    assert_eq!(step2[1].elapsed_ms, Some(5_000));
    assert_eq!(step2[2].elapsed_ms, Some(5_000));
    assert!(step2.iter().all(|s| s.status == StepChecklistStatus::Done));
    assert!(step2.iter().all(|s| s.started_at_ms.is_none()));
}

#[test]
fn async_exec_status_helper_and_running_job_step_clamp() {
    assert!(is_async_exec_status_call(
        "async_exec",
        &json!({ "action": "status", "job_id": "job_abc" })
    ));
    assert!(is_async_exec_status_call(
        "ASYNC_EXEC",
        &json!({ "action": "STATUS", "job_id": "job_abc" })
    ));
    assert!(!is_async_exec_status_call(
        "async_exec",
        &json!({ "action": "start", "cmd": "cargo build" })
    ));
    assert!(!is_async_exec_status_call(
        "exec_command",
        &json!({ "action": "status" })
    ));

    let jid = extract_started_async_job_id(
        "Đã khởi chạy tác vụ nền `job_59cc0bee` (pid: 67848, timeout: 900s, cwd: `/tmp`).",
    );
    assert_eq!(jid.as_deref(), Some("job_59cc0bee"));
    assert_eq!(extract_started_async_job_id("Tác vụ `job_59cc0bee`:"), None);

    let mut steps = vec![
        StepChecklistItem {
            title: "Clone".into(),
            status: StepChecklistStatus::Done,
            elapsed_ms: Some(1_000),
            started_at_ms: None,
        },
        StepChecklistItem {
            title: "Build & MCP".into(),
            status: StepChecklistStatus::Done,
            elapsed_ms: Some(2_000),
            started_at_ms: None,
        },
    ];
    let spawned = vec![("job_59cc0bee".to_string(), 1usize)];
    assert!(clamp_steps_with_running_async_jobs(
        &mut steps,
        &spawned,
        &["job_59cc0bee".to_string()],
        9_000
    ));
    assert_eq!(steps[0].status, StepChecklistStatus::Done);
    assert_eq!(steps[1].status, StepChecklistStatus::InProgress);
    assert_eq!(steps[1].started_at_ms, Some(9_000));

    // Khi job đã hoàn tất (không còn trong running_job_ids), bước được phép chốt Done.
    steps[1].status = StepChecklistStatus::Done;
    assert!(!clamp_steps_with_running_async_jobs(
        &mut steps,
        &spawned,
        &[],
        12_000
    ));
    assert_eq!(steps[1].status, StepChecklistStatus::Done);
}

#[test]
fn session_search_reads_tool_summary_artifact_graph_and_before_cursor() {
    let tmp = std::env::temp_dir().join(format!("codex-hub-search-graph-{}", Uuid::new_v4()));
    let store = Arc::new(AssistantStore::open(&tmp).expect("open"));
    store
        .upsert_thread(
            "assistant:sg1",
            "Đồ thị test",
            "desktop",
            "claude/auto",
            None,
        )
        .expect("upsert");
    let m1 = store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:sg1",
            role: "user",
            source: "desktop",
            content: "Kiểm tra engine.rs",
            tool_summary: None,
            attachments: &[],
            model: Some("claude/auto"),
            reasoning_effort: None,
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m1");
    let m2 = store
        .append_message(NewAssistantMessage {
            thread_id: "assistant:sg1",
            role: "assistant",
            source: "desktop",
            content: "Đã cập nhật điều phối xong",
            tool_summary: Some(
                r#"{"version":2,"tools":[{"step":1,"toolName":"apply_patch","ok":true,"summary":"patched","target":"src/engine.rs"}],"changedFiles":["src/engine.rs"]}"#,
            ),
            attachments: &[],
            model: Some("claude/auto"),
            reasoning_effort: None,
            worked_ms: Some(900),
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("m2");
    store
        .record_context_edges(
            "assistant:sg1",
            Some(m2.id),
            &[store::ContextEdgeInput {
                edge_type: "MODIFIED_FILE",
                target_key: "src/engine.rs",
                detail: Some("patched"),
            }],
        )
        .expect("edges");

    let by_file = learning_tools::execute_session_search(
        &store,
        &json!({ "thread_id": "assistant:sg1", "file_path": "engine.rs" }),
    )
    .expect("file_path search");
    assert!(by_file.contains("Đã cập nhật điều phối xong"));
    assert!(by_file.contains("src/engine.rs"));

    let by_before = learning_tools::execute_session_search(
        &store,
        &json!({ "thread_id": "assistant:sg1", "before_message_id": m2.id, "limit": 5 }),
    )
    .expect("before search");
    assert!(by_before.contains(&format!("#{} user", m1.id)));
    assert!(by_before.contains("Kiểm tra engine.rs"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn checkpoint_saved_tool_outputs_roundtrip_and_in_flight_summary() {
    use crate::harness::{
        build_dynamic_task_anchor, merge_in_flight_handoff_summary, TaskAnchorInput,
    };
    use crate::tool_output_store::SavedToolOutputRef;

    let saved = vec![SavedToolOutputRef {
        step: 2,
        tool_name: "exec_command".into(),
        summary: "cargo test".into(),
        path: "/tmp/tool-outputs/t1/step02_01_exec_command.txt".into(),
        chars: 4_200,
        ok: true,
    }];
    let tools = vec![ToolExecutionRecord {
        step: 1,
        tool_name: "read_file".into(),
        ok: true,
        summary: "ok".into(),
        target: Some("src/SyncStore.h".into()),
        checklist_step_index: Some(0),
        duration_ms: Some(5),
    }];
    let json_str = build_tool_summary_json(
        &[],
        &tools,
        None,
        Some(CheckpointMeta {
            interrupted: true,
            original_goal: Some("Rà soát"),
            last_tool_output: None,
            saved_tool_outputs: &saved,
        }),
    )
    .expect("json");
    let msgs = vec![AssistantMessageRecord {
        id: 1,
        thread_id: "assistant:t".into(),
        role: "assistant".into(),
        source: "desktop".into(),
        content: "err".into(),
        tool_summary: Some(json_str),
        attachments: Vec::new(),
        model: None,
        reasoning_effort: None,
        worked_ms: None,
        input_tokens: None,
        output_tokens: None,
        generation_ms: None,
        created_at_ms: 1,
    }];
    let loaded = extract_latest_interrupted_checkpoint(&msgs).expect("loaded");
    assert_eq!(loaded.saved_tool_outputs, saved);

    let anchor = build_dynamic_task_anchor(TaskAnchorInput {
        original_goal: "Rà soát",
        active_steps: &[],
        is_complex_without_checklist: false,
        consecutive_failed_batches: 0,
        stagnant_edit_fail_cycles: 0,
        last_edit_targets: &Default::default(),
        resume_git_ground_truth: None,
        resume_last_tool_output: None,
        resume_saved_tool_outputs: &loaded.saved_tool_outputs,
    });
    assert!(anchor.contains("step02_01_exec_command.txt"));

    let merged = merge_in_flight_handoff_summary(Some("base"), &tools, &saved).expect("merged");
    assert!(merged.contains("base"));
    assert!(merged.contains("src/SyncStore.h"));
    assert!(merged.contains("step02_01_exec_command.txt"));
}

#[test]
fn completed_turn_persists_saved_tool_outputs_and_filters_deleted_files() {
    use crate::harness::{
        build_tool_summary_json_with_async_meta, extract_recent_saved_tool_outputs_from_messages,
    };
    use crate::tool_output_store::SavedToolOutputRef;

    let tmp = std::env::temp_dir().join(format!("codex-hub-saved-done-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let alive_path = tmp.join("step01_01_exec_command.txt");
    let dead_path = tmp.join("step01_02_expired.txt");
    fs::write(&alive_path, "output alive").expect("write");

    let saved = vec![
        SavedToolOutputRef {
            step: 1,
            tool_name: "exec_command".into(),
            summary: "alive".into(),
            path: alive_path.to_string_lossy().to_string(),
            chars: 12,
            ok: true,
        },
        SavedToolOutputRef {
            step: 1,
            tool_name: "exec_command".into(),
            summary: "expired".into(),
            path: dead_path.to_string_lossy().to_string(),
            chars: 12,
            ok: true,
        },
    ];
    let json_str = build_tool_summary_json_with_async_meta(&[], &[], None, None, None, &saved)
        .expect("must persist savedToolOutputs even on completed turn");
    let parsed: Value = serde_json::from_str(&json_str).expect("valid json");
    assert_eq!(parsed.get("version").and_then(Value::as_u64), Some(2));
    assert!(parsed.get("interrupted").is_none());

    let msgs = vec![AssistantMessageRecord {
        id: 2,
        thread_id: "assistant:t".into(),
        role: "assistant".into(),
        source: "desktop".into(),
        content: "done".into(),
        tool_summary: Some(json_str),
        attachments: Vec::new(),
        model: Some("gemini/helium".into()),
        reasoning_effort: None,
        worked_ms: Some(100),
        input_tokens: None,
        output_tokens: None,
        generation_ms: None,
        created_at_ms: 1,
    }];
    let filtered = extract_recent_saved_tool_outputs_from_messages(&msgs, 10);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].path, alive_path.to_string_lossy());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn handoff_graph_summary_includes_recent_saved_tool_outputs_for_provider_switch() {
    use crate::harness::build_tool_summary_json_with_async_meta;
    use crate::tool_output_store::SavedToolOutputRef;

    let tmp = std::env::temp_dir().join(format!("codex-hub-handoff-sw-{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp).expect("mkdir");
    let saved_path = tmp.join("step01_01_exec_command.txt");
    fs::write(&saved_path, "stdout content").expect("write");

    let saved = vec![SavedToolOutputRef {
        step: 1,
        tool_name: "exec_command".into(),
        summary: "cargo check".into(),
        path: saved_path.to_string_lossy().to_string(),
        chars: 14,
        ok: true,
    }];
    let json_str = build_tool_summary_json_with_async_meta(&[], &[], None, None, None, &saved)
        .expect("summary json");

    let svc = make_test_assistant_for_handoff(&tmp);
    let store = svc.store.as_ref().expect("store");
    let tid = "assistant:switch_gem_claude";
    store
        .upsert_thread(tid, "Switch test", "desktop", "gemini/helium", None)
        .expect("thread");
    store
        .append_message(store::NewAssistantMessage {
            thread_id: tid,
            role: "assistant",
            source: "desktop",
            content: "Xong bước 1 trên Gemini",
            tool_summary: Some(&json_str),
            attachments: &[],
            model: Some("gemini/helium"),
            reasoning_effort: None,
            worked_ms: Some(120),
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        })
        .expect("msg");

    let summary = svc
        .build_thread_handoff_graph_summary(tid)
        .expect("handoff summary");
    assert!(summary.contains("Output lệnh/MCP đã lưu tạm"));
    assert!(summary.contains(&saved_path.to_string_lossy().to_string()));
    let _ = fs::remove_dir_all(&tmp);
}

fn make_test_assistant_for_handoff(tmp: &std::path::Path) -> AssistantService {
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
    let profiles = ProfileStore::new(tmp);
    let limits = LimitStore::new(tmp);
    let failover =
        ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
    let engine = Arc::new(WebTurnEngine::new(
        Arc::new(crate::tests::MockHost),
        failover,
        limits,
        ModelCatalogStore::new(tmp),
        TelemetryStore::new(tmp),
        TurnEngineConfig::default(),
    ));
    AssistantService::new(tmp, engine)
}
