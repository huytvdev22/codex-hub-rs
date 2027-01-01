//! Giao thức Web AI: chuẩn hóa request Codex, biên dịch prompt "mình – bạn",
//! parse `[[RESP]]` nghiêm ngặt, đếm token (`tiktoken-rs`) và chuyển HTML sang Markdown (`htmd`).

pub mod assistant_catalog;
pub mod assistant_prompt;
pub mod assistant_templates;
pub mod canned_refusal;
pub mod long_prompt;
pub mod markdown;
pub mod normalizer;
pub mod parser;
pub mod prompt;
pub mod sanitizer;
pub mod templates;
pub mod thread_title;
pub mod tokenizer;

pub use assistant_catalog::{
    compact_short_description, describe_tools_payload, format_compact_param_signature,
    format_deferred_namespace_entry, is_assistant_core_tool, is_hidden_assistant_tool,
    is_hidden_deferred_namespace, render_assistant_initial_catalog, render_assistant_tool_delta,
    should_expose_exec_escalation, AssistantToolDelta,
};
pub use assistant_prompt::{
    extract_explicit_skill_mentions_assistant, render_assistant_available_skills,
    AssistantPromptCompileInput, AssistantPromptCompileResult, AssistantPromptCompiler,
    AssistantPromptScenario, AssistantSkillEntry, AssistantTurnDirectives,
    DEFAULT_ASSISTANT_MAX_PROMPT_CHARS, DEFAULT_ASSISTANT_MAX_TOOL_TURN_PROMPT_CHARS,
    MAX_ASSISTANT_HISTORY_TOOL_OUTPUT_CHARS, MAX_ASSISTANT_PRIOR_HISTORY_CHARS,
};
pub use assistant_templates::{
    build_assistant_bridge_refusal_retry_prompt,
    build_assistant_bridge_refusal_retry_prompt_with_context, build_assistant_format_retry_prompt,
    build_assistant_protocol, build_assistant_protocol_for_tools,
    build_assistant_protocol_with_capabilities, build_assistant_repeated_failed_tool_prompt,
    build_assistant_structured_json_protocol, format_internal_bridge_followup_prompt,
    ASSISTANT_CONVERSATION_HINT, ASSISTANT_CONVERSATION_NO_PATCH_HINT,
    ASSISTANT_CONVERSATION_TEXT_ONLY_HINT, ASSISTANT_IMAGE_ATTACHMENT_HINT,
    ASSISTANT_MCP_TOOL_RESULT_HEADER, ASSISTANT_MCP_TOOL_TURN_ANCHOR, ASSISTANT_TOOL_ERROR_HEADER,
    ASSISTANT_TOOL_RESULT_HEADER, ASSISTANT_TOOL_TURN_ANCHOR, ASSISTANT_USER_INPUT_HEADER,
};
pub use canned_refusal::{is_bridge_capability_refusal, is_web_canned_refusal};
pub use long_prompt::{
    build_long_prompt_attachment, count_non_image_documents, LongPromptAttachmentKind,
    LongPromptAttachmentPackage,
};
pub use markdown::html_to_clean_markdown;
pub use normalizer::CodexPayloadNormalizer;
pub use parser::{
    parse_step_note_content, validate_json_against_schema, ParsedStepNote, StepChecklistItem,
    StepChecklistStatus, StrictResponseParser, StrictWebResponseResult, StrictWebToolCall,
};
pub use prompt::{
    extract_explicit_skill_mentions, is_silent_search_no_match, should_inject_bridge_refresh,
    summarize_skill_body, trim_head_tail, PromptCompileInput, PromptCompileResult,
    PromptSectionMetrics, SkillCatalogEntry, WebPromptCompiler,
    DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS, DEFAULT_MAX_WEB_PROMPT_CHARS,
};
pub use sanitizer::{
    extract_deferred_tool_namespaces, extract_environment_context, extract_permission_context,
    extract_workspace_cwd, is_codex_auxiliary_developer_message, sanitize_codex_boilerplate,
    sanitize_transcript_protocol_tags,
};
pub use templates::{
    build_apply_patch_error_recovery_hint, build_bridge_refresh_card, build_format_retry_prompt,
    build_format_retry_prompt_with_mode, build_history_attachment_pointer,
    build_mcp_bridge_refresh_card, build_mcp_only_tool_protocol,
    build_structured_json_output_protocol, build_text_only_bridge_refresh_card,
    build_text_only_chat_protocol, build_unified_tool_protocol,
    build_unified_tool_protocol_with_catalog, APPROVAL_REJECTED_HINT,
    IMPLEMENT_PLAN_CONTINUATION_PROMPT, IMPLEMENT_PLAN_PROMPT, MCP_TOOL_REMINDER_PROMPT,
    PLAN_MODE_PROMPT, PLAN_SURVEY_CONTINUATION_PROMPT, PLAN_USER_INPUT_ANSWER_PROMPT,
    SANDBOX_AUTO_REVIEW_ESCALATION_HINT, SANDBOX_BLOCKED_NO_ESCALATION_HINT,
    SANDBOX_ESCALATION_HINT, SANDBOX_REQUEST_PERMISSIONS_HINT, SHORT_OUTPUT_FORMAT_ANCHOR,
    SHORT_OUTPUT_FORMAT_PLAN_ANCHOR, STRUCTURED_JSON_OUTPUT_ANCHOR, TEXT_ONLY_OUTPUT_FORMAT_ANCHOR,
    TOOL_ERROR_FEEDBACK_PROMPT, TOOL_REMINDER_PROMPT, USER_INPUT_ANSWER_PROMPT,
    WEB_IMAGE_ATTACHMENT_HINT,
};
pub use thread_title::synthesize_local_thread_title;
pub use tokenizer::count_tokens;
