//! Định danh các nhà cung cấp Web AI trong kiến trúc đa adapter.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Danh sách provider được kiến trúc hỗ trợ từ MVP 1 (`Gemini`) đến v1.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    Gemini,
    ChatGpt,
    Claude,
    AiStudio,
    DuckAi,
    M365Copilot,
}

impl ProviderId {
    /// Toàn bộ provider theo thứ tự ưu tiên mặc định.
    pub const ALL: &'static [ProviderId] = &[
        ProviderId::Gemini,
        ProviderId::ChatGpt,
        ProviderId::Claude,
        ProviderId::AiStudio,
        ProviderId::DuckAi,
        ProviderId::M365Copilot,
    ];

    /// Mã slug chuẩn dùng trong model ID, route và tên thư mục profile.
    pub fn as_slug(self) -> &'static str {
        match self {
            ProviderId::Gemini => "gemini",
            ProviderId::ChatGpt => "chatgpt",
            ProviderId::Claude => "claude",
            ProviderId::AiStudio => "ai-studio",
            ProviderId::DuckAi => "duck-ai",
            ProviderId::M365Copilot => "m365-copilot",
        }
    }

    /// Tên hiển thị trên UI Desktop và CLI.
    pub fn display_name(self) -> &'static str {
        match self {
            ProviderId::Gemini => "Google Gemini",
            ProviderId::ChatGpt => "ChatGPT Web",
            ProviderId::Claude => "Claude Web",
            ProviderId::AiStudio => "Google AI Studio",
            ProviderId::DuckAi => "Duck.ai",
            ProviderId::M365Copilot => "Microsoft 365 Copilot",
        }
    }

    /// Phân tích chuỗi model identifier dạng `<provider>/<slug>` (ví dụ `gemini/auto`).
    /// Trả về `None` nếu không nhận diện được tiền tố provider hợp lệ.
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gemini" => Some(ProviderId::Gemini),
            "chatgpt" | "chatgpt-web" => Some(ProviderId::ChatGpt),
            "claude" | "claude-web" => Some(ProviderId::Claude),
            "ai-studio" | "aistudio" => Some(ProviderId::AiStudio),
            "duck-ai" | "duckai" => Some(ProviderId::DuckAi),
            "m365" | "m365-copilot" => Some(ProviderId::M365Copilot),
            _ => None,
        }
    }

    /// Suy ra provider từ chuỗi model request; mặc định trả về `Gemini` ở MVP 1 khi không có tiền tố.
    pub fn from_model_identifier(model: &str) -> (Self, String) {
        let trimmed = model.trim();
        if let Some((prefix, rest)) = trimmed.split_once('/') {
            if let Some(provider) = Self::parse_slug(prefix) {
                let slug = if rest.trim().is_empty() {
                    "auto".to_string()
                } else {
                    rest.trim().to_string()
                };
                return (provider, slug);
            }
        }
        let fallback_slug = if trimmed.is_empty() {
            "auto".to_string()
        } else {
            trimmed.to_string()
        };
        (ProviderId::Gemini, fallback_slug)
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_slug())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefixed_model_identifiers() {
        assert_eq!(
            ProviderId::from_model_identifier("gemini/auto"),
            (ProviderId::Gemini, "auto".to_string())
        );
        assert_eq!(
            ProviderId::from_model_identifier("ai-studio/gemini-2.5-pro"),
            (ProviderId::AiStudio, "gemini-2.5-pro".to_string())
        );
        assert_eq!(
            ProviderId::from_model_identifier("m365/auto"),
            (ProviderId::M365Copilot, "auto".to_string())
        );
    }

    #[test]
    fn defaults_unprefixed_model_to_gemini() {
        assert_eq!(
            ProviderId::from_model_identifier("auto"),
            (ProviderId::Gemini, "auto".to_string())
        );
        assert_eq!(
            ProviderId::from_model_identifier(""),
            (ProviderId::Gemini, "auto".to_string())
        );
    }
}
