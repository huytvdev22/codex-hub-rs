//! Giao thức Web AI: chuẩn hóa request Codex, biên dịch prompt "mình – bạn",
//! parse `<webResponse>` nghiêm ngặt, đếm token (`tiktoken-rs`) và chuyển HTML sang Markdown (`htmd`).

pub mod canned_refusal;
pub mod markdown;
pub mod normalizer;
pub mod parser;
pub mod prompt;
pub mod sanitizer;
pub mod templates;
pub mod tokenizer;

pub use canned_refusal::is_web_canned_refusal;
pub use markdown::html_to_clean_markdown;
pub use normalizer::CodexPayloadNormalizer;
pub use parser::{StrictResponseParser, StrictWebResponseResult, StrictWebToolCall};
pub use prompt::{
    should_inject_bridge_refresh, PromptCompileInput, PromptCompileResult, PromptSectionMetrics,
    WebPromptCompiler, DEFAULT_HISTORY_ATTACH_THRESHOLD_CHARS, DEFAULT_MAX_WEB_PROMPT_CHARS,
};
pub use sanitizer::{
    extract_permission_context, is_codex_auxiliary_developer_message, sanitize_codex_boilerplate,
};
pub use templates::{
    build_bridge_refresh_card, build_unified_tool_protocol,
    build_unified_tool_protocol_with_catalog, IMPLEMENT_PLAN_PROMPT, PLAN_MODE_PROMPT,
    SHORT_OUTPUT_FORMAT_ANCHOR, TOOL_REMINDER_PROMPT,
};
pub use tokenizer::count_tokens;
