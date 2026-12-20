//! Khung kết nối Chrome DevTools Protocol (CDP) thuần Rust (sẽ hiện thực hóa đầy đủ ở Chặng 2).

use serde::{Deserialize, Serialize};

/// Cấu hình kết nối tới WebSocket CDP của trình duyệt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdpSessionConfig {
    pub ws_url: String,
    pub command_timeout_ms: u64,
    pub read_state_timeout_ms: u64,
}

impl Default for CdpSessionConfig {
    fn default() -> Self {
        Self {
            ws_url: String::new(),
            command_timeout_ms: 15_000,
            // Tránh treo khi menu/dropdown tự detach sau click (AGENTS.md mục 7).
            read_state_timeout_ms: 1_500,
        }
    }
}

/// Kiểm tra nhanh cấu hình click fallback an toàn ở mức document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedClickPolicy {
    pub max_attempts: u8,
    pub post_condition_timeout_ms: u64,
}

impl Default for VerifiedClickPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 2,
            post_condition_timeout_ms: 1_500,
        }
    }
}
