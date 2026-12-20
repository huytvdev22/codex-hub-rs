//! Adapter đầu tiên (MVP 1): Google Gemini Web (`gemini.google.com`).
//! Hỗ trợ Dual-UI (Angular/Quill cũ & React Base UI/Lexical mới) và nhãn song ngữ EN/VI.
//! Luồng điều khiển CDP đầy đủ sẽ được hiện thực hóa ở Chặng 3.

use async_trait::async_trait;
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, WebTextTurnInput, WebTextTurnOutput,
    WebTextTurnProvider,
};

pub const GEMINI_ORIGIN: &str = "https://gemini.google.com";
pub const GEMINI_HOME_URL: &str = "https://gemini.google.com/app";
pub const GEMINI_DEFAULT_AUTO_MODEL: &str = "gemini/auto";

/// Selector kép cho ô nhập liệu Gemini Web (Quill cũ + Lexical/Base UI mới).
pub const GEMINI_COMPOSER_SELECTORS: &[&str] = &[
    "rich-textarea .ql-editor[contenteditable='true']",
    "div[contenteditable='true'][data-lexical-editor='true']",
    "div[role='textbox'][contenteditable='true']",
];

/// Kiểm tra request mạng có phải luồng sinh câu trả lời `StreamGenerate` của Gemini hay không.
pub fn is_gemini_generation_request(url: &str, method: &str) -> bool {
    if !method.eq_ignore_ascii_case("POST") {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    lower.contains("bardfrontendservice/streamgenerate") || lower.contains("/streamgenerate")
}

/// Struct chính của Gemini Web Adapter.
#[derive(Debug, Default)]
pub struct GeminiAdapter;

impl GeminiAdapter {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl WebTextTurnProvider for GeminiAdapter {
    fn provider_id(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn origin_url(&self) -> &'static str {
        GEMINI_ORIGIN
    }

    async fn run_text_turn(
        &self,
        _surface: &AcquiredSurfaceDescriptor,
        _input: WebTextTurnInput,
    ) -> Result<WebTextTurnOutput, HubError> {
        Err(HubError::Upstream(
            "adapter-gemini sẽ được kết nối CDP đầy đủ ở Chặng 3 (xem docs/plans/ROADMAP.md)."
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_gemini_stream_generate_requests() {
        assert!(is_gemini_generation_request(
            "https://gemini.google.com/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate?bl=boq",
            "POST"
        ));
        assert!(!is_gemini_generation_request(
            "https://gemini.google.com/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate",
            "GET"
        ));
    }
}
