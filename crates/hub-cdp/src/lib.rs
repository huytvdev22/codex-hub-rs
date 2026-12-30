//! Lớp Chrome DevTools Protocol (CDP) thuần Rust trên Tokio.

pub mod clipboard;
pub mod connection;
pub mod downloads;
pub mod files;
pub mod human;
pub mod network;
pub mod response_poll;
pub mod session;
pub mod verified_click;
pub mod webview_bridge;

use serde::{Deserialize, Serialize};

pub use clipboard::{
    build_clipboard_salvage_script, clear_salvaged_clipboard, install_clipboard_salvage,
    poll_salvaged_clipboard, read_salvaged_clipboard, JS_SCROLL_ELEMENT_TO_BOTTOM,
};
pub use connection::{CdpConnection, CdpEvent};
pub use downloads::{
    allow_downloads_to, block_downloads, has_webview_download_started,
    take_webview_completed_download,
};
pub use files::{attach_in_memory_files, FileAttachMode, InMemoryFile};
pub use human::{
    compute_jittered_target_offset, compute_quadratic_bezier_points, sample_triangular_delay,
    HumanInteractionDriver, HumanInteractionProfileConfig, HumanInteractionProfileName,
    InsertTextOptions, PromptInsertMode, SplitMix64,
};
pub use network::{GenerationNetworkTracker, NetworkTrackerSnapshot};
pub use response_poll::{
    eval_poll_json_object, is_new_assistant_response, poll_dom_response, DomPollConfig,
    DomPollDecision, DomPollLoopHints, DomPollProbeOutcome, DomPollStateMachine, DomPollStep,
    DomTurnBaseline, DomTurnProgress, EvalPollError,
};
pub use session::{
    build_nav_ready_expr, build_nav_sentinel_script, generate_nav_sentinel_token,
    is_same_document_hash_navigation, urls_match_for_reload, CdpPageSession, MouseEventInput,
    NAV_SENTINEL_JS_VAR,
};
pub use verified_click::{
    build_click_point_probe_js, ClickPoint, VerifiedCdpClick, VerifiedClickOutcome,
    VerifiedClickState,
};
pub use webview_bridge::{
    build_promise_poll_script, get_webview_page, parse_webview_eval_callback,
    register_webview_page, unregister_webview_page, wrap_eval_script_for_envelope,
    NativeWebviewPage, WebviewEvalOutcome, WEBVIEW_URL_PREFIX,
};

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
            read_state_timeout_ms: 3_500,
        }
    }
}

/// Chính sách kiểm tra post-condition an toàn ở mức `document`.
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
