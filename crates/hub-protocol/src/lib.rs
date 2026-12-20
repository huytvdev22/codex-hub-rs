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
    is_silent_search_no_match, should_inject_bridge_refresh, trim_head_tail, PromptCompileInput,
    PromptCompileResult, PromptSectionMetrics, SkillCatalogEntry, WebPromptCompiler,
    DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS, DEFAULT_MAX_WEB_PROMPT_CHARS,
};
pub use sanitizer::{
    extract_permission_context, is_codex_auxiliary_developer_message, sanitize_codex_boilerplate,
};
pub use templates::{
    build_bridge_refresh_card, build_format_retry_prompt, build_format_retry_prompt_with_mode,
    build_text_only_bridge_refresh_card, build_text_only_chat_protocol,
    build_unified_tool_protocol, build_unified_tool_protocol_with_catalog, IMPLEMENT_PLAN_PROMPT,
    PLAN_MODE_PROMPT, SHORT_OUTPUT_FORMAT_ANCHOR, TEXT_ONLY_OUTPUT_FORMAT_ANCHOR,
    TOOL_REMINDER_PROMPT,
};
pub use thread_title::synthesize_local_thread_title;
pub use tokenizer::count_tokens;
