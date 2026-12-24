//! Hệ thống phân loại lỗi thống nhất (`HubError`) và mã lỗi giao thức `[[RESP]]`.

use crate::provider::ProviderId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 18 mã lỗi giao thức Web AI chuẩn (đồng bộ 1-1 với kiến trúc đã kiểm chứng).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WebProtocolErrorCode {
    CannedRefusal,
    MissingTransportFence,
    MissingResponseEnvelope,
    MultipleResponseEnvelopes,
    EmptyResponse,
    ForbiddenThoughtBlock,
    MixedToolAndTextContent,
    IncompleteToolCall,
    InvalidToolJson,
    InvalidToolShape,
    InvalidToolCall,
    IncompletePatchCall,
    InvalidPatchEnvelope,
    InvalidPatchGrammar,
    InvalidJsonSchemaOutput,
    DisallowedCommand,
    UnknownTool,
    UnexpectedProposedPlan,
}

/// Lỗi domain toàn hệ thống `codex-hub-rs`.
#[derive(Debug, Error)]
pub enum HubError {
    #[error("Chưa đăng nhập {provider} (profile: {profile_id}): {message}")]
    AuthRequired {
        provider: ProviderId,
        profile_id: String,
        message: String,
    },

    #[error("Hết hạn mức {provider} (profile: {profile_id}): {message}")]
    QuotaExhausted {
        provider: ProviderId,
        profile_id: String,
        reset_at: Option<String>,
        message: String,
    },

    #[error("Bị bộ lọc an toàn của {provider} chặn: {message}")]
    SafeguardBlocked {
        provider: ProviderId,
        message: String,
    },

    #[error("Lỗi giao thức {code:?}: {message}")]
    Protocol {
        code: WebProtocolErrorCode,
        message: String,
    },

    #[error("Không tìm thấy trình duyệt Chromium khả dụng: {message}")]
    BrowserNotFound { message: String },

    #[error("Quá thời gian chờ phản hồi từ trình duyệt ({elapsed_ms}ms): {message}")]
    BrowserIdleTimeout { elapsed_ms: u64, message: String },

    #[error("Vượt thời gian tối đa của turn ({elapsed_ms}ms): {message}")]
    BrowserHardTimeout { elapsed_ms: u64, message: String },

    #[error("Yêu cầu không hợp lệ: {0}")]
    InvalidRequest(String),

    #[error("Không thể mở lại cuộc trò chuyện {conversation_id} trên {provider}: {message}")]
    ConversationNotFound {
        provider: ProviderId,
        conversation_id: String,
        message: String,
    },

    #[error("Lỗi upstream từ trình duyệt/web provider: {0}")]
    Upstream(String),

    #[error("Lỗi I/O: {0}")]
    Io(#[from] std::io::Error),

    #[error("Lỗi nội bộ: {0}")]
    Internal(String),
}

impl HubError {
    /// Mã HTTP tương ứng khi trả về qua `hub-api`.
    pub fn http_status(&self) -> u16 {
        match self {
            HubError::AuthRequired { .. } => 401,
            HubError::QuotaExhausted { .. } => 429,
            HubError::SafeguardBlocked { .. } | HubError::InvalidRequest(_) => 400,
            HubError::Protocol { .. }
            | HubError::ConversationNotFound { .. }
            | HubError::Upstream(_) => 502,
            HubError::BrowserIdleTimeout { .. } | HubError::BrowserHardTimeout { .. } => 504,
            HubError::BrowserNotFound { .. } => 503,
            HubError::Io(_) | HubError::Internal(_) => 500,
        }
    }

    /// Kiểu lỗi chuẩn OpenAI Responses API.
    pub fn openai_error_type(&self) -> &'static str {
        match self {
            HubError::AuthRequired { .. } => "authentication_error",
            HubError::QuotaExhausted { .. } => "insufficient_quota",
            HubError::SafeguardBlocked { .. } => "content_policy_violation",
            HubError::InvalidRequest(_) => "invalid_request_error",
            HubError::Protocol { .. } => "protocol_error",
            HubError::BrowserIdleTimeout { .. } | HubError::BrowserHardTimeout { .. } => {
                "upstream_timeout"
            }
            HubError::BrowserNotFound { .. } => "browser_unavailable",
            HubError::Upstream(_) | HubError::ConversationNotFound { .. } => "upstream_error",
            HubError::Io(_) | HubError::Internal(_) => "server_error",
        }
    }

    /// Client có nên retry lại cùng request hay không.
    /// Lưu ý: `AuthRequired`, `QuotaExhausted`, `SafeguardBlocked` và lỗi CAPTCHA/unusual traffic trả `false`.
    pub fn is_retryable(&self) -> bool {
        match self {
            HubError::Protocol { .. }
            | HubError::BrowserIdleTimeout { .. }
            | HubError::ConversationNotFound { .. } => true,
            HubError::Upstream(msg) => {
                let lower = msg.to_ascii_lowercase();
                !(lower.contains("unusual traffic")
                    || lower.contains("google.com/sorry")
                    || lower.contains("/sorry/")
                    || lower.contains("captcha")
                    || lower.contains("not a robot"))
            }
            _ => false,
        }
    }

    /// Có nên kích hoạt chuyển sang profile dự phòng tiếp theo của cùng provider hay không.
    pub fn triggers_profile_failover(&self) -> bool {
        matches!(
            self,
            HubError::AuthRequired { .. } | HubError::QuotaExhausted { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_quota_and_auth_to_failover_without_blind_retry() {
        let quota = HubError::QuotaExhausted {
            provider: ProviderId::Gemini,
            profile_id: "p1".to_string(),
            reset_at: Some("18:30".to_string()),
            message: "Limit reached".to_string(),
        };
        assert_eq!(quota.http_status(), 429);
        assert_eq!(quota.openai_error_type(), "insufficient_quota");
        assert!(quota.triggers_profile_failover());
        assert!(!quota.is_retryable());

        let auth = HubError::AuthRequired {
            provider: ProviderId::Gemini,
            profile_id: "p1".to_string(),
            message: "signed out".to_string(),
        };
        assert_eq!(auth.http_status(), 401);
        assert!(auth.triggers_profile_failover());
        assert!(!auth.is_retryable());
    }
}
