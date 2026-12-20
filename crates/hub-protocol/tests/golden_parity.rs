//! Integration tests đối chiếu 100% `fixtures/protocol-golden.json`.

use hub_core::CollaborationMode;
use hub_protocol::{
    should_inject_bridge_refresh, CodexPayloadNormalizer, PromptCompileInput, StrictResponseParser,
    StrictWebResponseResult, WebPromptCompiler,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenFixture {
    parser_cases: Vec<ParserCase>,
    normalizer_cases: Vec<NormalizerCase>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParserCase {
    id: String,
    raw: String,
    #[serde(default)]
    structured_json_output: bool,
    expected_kind: String,
    expected_content_contains: Option<String>,
    expected_has_envelope: Option<bool>,
    expected_tool_names: Option<Vec<String>>,
    expected_commentary_contains: Option<String>,
    expected_error_code: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NormalizerCase {
    id: String,
    payload: Value,
    expected_trailing_count: usize,
    expected_call_id: String,
    expected_tool_name: String,
    expected_call_summary: String,
}

#[test]
fn golden_parser_and_normalizer_parity() {
    let fixture_raw = include_str!("../../../fixtures/protocol-golden.json");
    let fixture: GoldenFixture =
        serde_json::from_str(fixture_raw).expect("parse protocol-golden.json");

    for case in &fixture.parser_cases {
        let actual = StrictResponseParser::parse_with_options(
            &case.raw,
            CollaborationMode::Default,
            case.structured_json_output,
        );
        match case.expected_kind.as_str() {
            "final_answer" => match actual {
                StrictWebResponseResult::FinalAnswer {
                    content,
                    has_envelope,
                    ..
                } => {
                    if let Some(needle) = &case.expected_content_contains {
                        assert!(
                            content.contains(needle),
                            "[{}] nội dung không chứa {:?}, thực tế: {:?}",
                            case.id,
                            needle,
                            content
                        );
                    }
                    if let Some(expected_env) = case.expected_has_envelope {
                        assert_eq!(has_envelope, expected_env, "[{}] sai has_envelope", case.id);
                    }
                }
                other => panic!("[{}] kỳ vọng final_answer, nhận: {:?}", case.id, other),
            },
            "tool_calls" => match actual {
                StrictWebResponseResult::ToolCalls {
                    calls, commentary, ..
                } => {
                    if let Some(expected_names) = &case.expected_tool_names {
                        let actual_names: Vec<String> =
                            calls.iter().map(|c| c.name.clone()).collect();
                        assert_eq!(
                            &actual_names, expected_names,
                            "[{}] sai danh sách tool_calls",
                            case.id
                        );
                    }
                    if let Some(needle) = &case.expected_commentary_contains {
                        let text = commentary.unwrap_or_default();
                        assert!(
                            text.contains(needle),
                            "[{}] commentary không chứa {:?}, thực tế: {:?}",
                            case.id,
                            needle,
                            text
                        );
                    }
                }
                other => panic!("[{}] kỳ vọng tool_calls, nhận: {:?}", case.id, other),
            },
            "protocol_error" => match actual {
                StrictWebResponseResult::ProtocolError { code, .. } => {
                    let serialized =
                        serde_json::to_value(code).expect("serialize WebProtocolErrorCode");
                    assert_eq!(
                        serialized.as_str(),
                        case.expected_error_code.as_deref(),
                        "[{}] sai mã lỗi protocol",
                        case.id
                    );
                }
                other => panic!("[{}] kỳ vọng protocol_error, nhận: {:?}", case.id, other),
            },
            unknown => panic!("[{}] expected_kind không hợp lệ: {}", case.id, unknown),
        }
    }

    for case in &fixture.normalizer_cases {
        let normalized = CodexPayloadNormalizer::normalize(&case.payload)
            .unwrap_or_else(|e| panic!("[{}] normalize thất bại: {}", case.id, e));
        assert_eq!(
            normalized.trailing_tool_results.len(),
            case.expected_trailing_count,
            "[{}] sai số lượng trailing_tool_results",
            case.id
        );
        let first = &normalized.trailing_tool_results[0];
        assert_eq!(
            first.call_id, case.expected_call_id,
            "[{}] sai call_id",
            case.id
        );
        assert_eq!(
            first.tool_name.as_deref(),
            Some(case.expected_tool_name.as_str()),
            "[{}] sai tool_name",
            case.id
        );
        assert_eq!(
            first.call_summary.as_deref(),
            Some(case.expected_call_summary.as_str()),
            "[{}] sai call_summary",
            case.id
        );
    }
}

#[test]
fn prompt_compiler_supports_reanchor_and_history_attachment() {
    assert!(!should_inject_bridge_refresh(3, 5_000, false));
    assert!(should_inject_bridge_refresh(8, 1_000, false));
    assert!(should_inject_bridge_refresh(1, 20_000, false));
    assert!(should_inject_bridge_refresh(0, 0, true));

    let long_history = "Lịch sử trao đổi rất dài ".repeat(1_500);
    let payload = serde_json::json!({
        "model": "gemini/auto",
        "input": [
            { "role": "user", "content": long_history },
            { "role": "assistant", "content": "Đã hiểu bối cảnh." },
            { "role": "user", "content": "Hãy tóm tắt bước tiếp theo." }
        ]
    });
    let normalized = CodexPayloadNormalizer::normalize(&payload).expect("normalize");
    let input = PromptCompileInput::new(&normalized, true);
    let compiled = WebPromptCompiler::compile(&input);

    assert!(compiled
        .final_prompt
        .starts_with("Hãy tóm tắt bước tiếp theo."));
    assert_eq!(compiled.document_attachments.len(), 1);
    assert_eq!(
        compiled.document_attachments[0].name,
        "conversation-history.txt"
    );
    assert!(compiled.fallback_prompt_without_documents.is_some());
    assert!(compiled.final_prompt.contains("script cầu nối cục bộ"));
}

#[test]
fn compact_tool_catalog_includes_required_and_optional_arg_names() {
    let payload = serde_json::json!({
        "model": "gemini/auto",
        "input": "Kiểm tra thư mục",
        "tools": [{
            "type": "function",
            "name": "exec_command",
            "description": "Chạy lệnh shell",
            "parameters": {
                "type": "object",
                "properties": {
                    "cmd": { "type": "string" },
                    "workdir": { "type": "string" },
                    "yield_time_ms": { "type": "integer" }
                },
                "required": ["cmd"]
            }
        }]
    });
    let normalized = CodexPayloadNormalizer::normalize(&payload).expect("normalize");
    let compiled = WebPromptCompiler::compile(&PromptCompileInput::new(&normalized, true));
    assert!(
        compiled
            .final_prompt
            .contains("- `exec_command` [function] (args: cmd*, workdir, yield_time_ms)"),
        "prompt thiếu args hint: {}",
        compiled.final_prompt
    );
    assert!(compiled
        .final_prompt
        .contains("tuyệt đối không tự đoán tên khác như `shell_command`"));
}
