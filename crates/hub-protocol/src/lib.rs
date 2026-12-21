//! Giao thức Web AI: chuẩn hóa request Codex, biên dịch prompt "mình – bạn",
//! parse `<webResponse>` nghiêm ngặt, đếm token (`tiktoken-rs`) và chuyển HTML sang Markdown (`htmd`).

pub mod canned_refusal;
pub mod markdown;
pub mod normalizer;
pub mod parser;
pub mod prompt;
pub mod sanitizer;
pub mod templates;
pub mod thread_title;
pub mod tokenizer;

pub use canned_refusal::is_web_canned_refusal;
pub use markdown::html_to_clean_markdown;
pub use normalizer::CodexPayloadNormalizer;
pub use parser::{StrictResponseParser, StrictWebResponseResult, StrictWebToolCall};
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
