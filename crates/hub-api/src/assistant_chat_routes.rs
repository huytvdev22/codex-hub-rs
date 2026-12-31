//! Các route Desktop Chat, Media Preview, Memory Search/Remember và Cron Schedules
//! cho phân hệ Assistant (toàn bộ nằm dưới Bearer Auth + OpenAPI 3.0.3).

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorBody, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream::{self, Stream};
use hub_assistant::media_inbox::{
    guess_mime_from_path, resolve_safe_inbox_file, save_desktop_image_to_inbox, ChatAttachment,
    IncomingDesktopImage,
};
use hub_assistant::scheduler::{NewScheduleInput, ScheduleEntry};
use hub_assistant::{
    AssistantChatOptions, AssistantRealtimeEvent, AssistantTurnEvent, AsyncJobRecord,
    DesktopBuiltinTools, MemoryTab, ToolExecutionRecord,
};
use hub_core::HubError;
use hub_turn_engine::{LiveTurnEvent, LiveTurnPhase};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::convert::Infallible;
use std::fs;
use std::path::Path as FsPath;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use utoipa::ToSchema;
use uuid::Uuid;

pub const ROUTE_ADMIN_ASST_THREAD_CREATE: &str = "/admin/assistant/threads";
pub const ROUTE_ADMIN_ASST_THREAD_PATCH: &str = "/admin/assistant/threads/{thread_id}";
pub const ROUTE_ADMIN_ASST_THREAD_FORK: &str = "/admin/assistant/threads/{thread_id}/fork";
pub const ROUTE_ADMIN_ASST_THREAD_MESSAGES: &str = "/admin/assistant/threads/{thread_id}/messages";
pub const ROUTE_ADMIN_ASST_EVENTS: &str = "/admin/assistant/events";
pub const ROUTE_ADMIN_ASST_CHAT_SEND: &str = "/admin/assistant/chat/send";
pub const ROUTE_ADMIN_ASST_CHAT_STOP: &str = "/admin/assistant/chat/stop";
pub const ROUTE_ADMIN_ASST_SIDE_QUESTION: &str = "/admin/assistant/side-question";
pub const ROUTE_ADMIN_ASST_SIDE_QUESTION_PROMOTE: &str = "/admin/assistant/side-question/promote";
pub const ROUTE_ADMIN_ASST_MEDIA: &str = "/admin/assistant/media";
pub const ROUTE_ADMIN_ASST_MEMORY_REMEMBER: &str = "/admin/assistant/memory/remember";
pub const ROUTE_ADMIN_ASST_MEMORY_SEARCH: &str = "/admin/assistant/memory/search";

pub const ROUTE_ADMIN_ASST_SCHEDULES: &str = "/admin/assistant/schedules";
pub const ROUTE_ADMIN_ASST_SCHEDULE_ITEM: &str = "/admin/assistant/schedules/{id}";
pub const ROUTE_ADMIN_ASST_SCHEDULE_TOGGLE: &str = "/admin/assistant/schedules/{id}/toggle";
pub const ROUTE_ADMIN_ASST_SCHEDULE_RUN: &str = "/admin/assistant/schedules/{id}/run";
pub const ROUTE_ADMIN_ASST_ASYNC_JOBS: &str = "/admin/assistant/async-jobs";
pub const ROUTE_ADMIN_ASST_ASYNC_JOB_CANCEL: &str = "/admin/assistant/async-jobs/{job_id}/cancel";

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachmentDto {
    pub relative_path: String,
    pub file_name: String,
    pub kind: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub size_bytes: u64,
}

impl From<ChatAttachment> for ChatAttachmentDto {
    fn from(a: ChatAttachment) -> Self {
        Self {
            relative_path: a.relative_path,
            file_name: a.file_name,
            kind: a.kind,
            mime_type: a.mime_type,
            caption: a.caption,
            size_bytes: a.size_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopThreadSummaryDto {
    pub thread_id: String,
    pub title: String,
    pub source: String,
    pub last_model: String,
    pub reasoning_effort: Option<String>,
    pub pinned: bool,
    pub message_count: u64,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_message_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAssistantThreadRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssistantThreadRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForkAssistantThreadRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub up_to_message_id: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessageDto {
    pub id: i64,
    pub thread_id: String,
    pub role: String,
    pub source: String,
    pub content: String,
    pub tool_summary: Option<String>,
    pub attachments: Vec<ChatAttachmentDto>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub worked_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens_per_sec: Option<f64>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssistantMessagesResponse {
    pub object: String,
    pub data: Vec<AssistantMessageDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessagesQuery {
    pub before_id: Option<i64>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadsFilterQuery {
    pub source: Option<String>,
    pub agent_id: Option<String>,
    pub q: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopImageInputDto {
    pub name: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopChatQuoteInputDto {
    #[serde(default)]
    pub message_id: Option<i64>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub author_label: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopChatSendRequest {
    pub thread_id: String,
    pub message: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub images: Vec<DesktopImageInputDto>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub referenced_files: Vec<String>,
    #[serde(default)]
    pub referenced_threads: Vec<String>,
    #[serde(default)]
    pub quotes: Vec<DesktopChatQuoteInputDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestionHistoryTurnDto {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSideQuestionRequest {
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub anchor_message_id: Option<i64>,
    #[serde(default)]
    pub selected_text: String,
    pub question: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub history: Vec<SideQuestionHistoryTurnDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSideQuestionFinalDto {
    pub turn_id: String,
    pub content: String,
    pub model: String,
    pub reasoning_effort: String,
    pub worked_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromoteSideQuestionRequest {
    #[serde(default)]
    pub parent_thread_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub anchor_message_id: Option<i64>,
    #[serde(default)]
    pub anchor_author_label: Option<String>,
    #[serde(default)]
    pub anchor_role: Option<String>,
    #[serde(default)]
    pub selected_text: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    pub turns: Vec<SideQuestionHistoryTurnDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DesktopChatStopRequest {
    #[serde(default)]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MediaQuery {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RememberRequest {
    pub note: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchQuery {
    pub q: Option<String>,
    pub tab: Option<String>,
    pub tag: Option<String>,
    pub agent_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchHitDto {
    pub entry_id: i64,
    pub tab: String,
    pub tag: String,
    pub status: String,
    pub content: String,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchResponse {
    pub object: String,
    pub data: Vec<MemorySearchHitDto>,
    pub archive: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleEntryDto {
    pub id: String,
    pub title: String,
    pub cron_or_time: String,
    pub timezone: String,
    pub prompt: String,
    pub enabled: bool,
    pub model: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub pre_script: Option<String>,
    pub pre_command: Option<String>,
    pub target_thread_id: Option<String>,
    pub delivery_mode: String,
    pub delivery_chat_id: Option<i64>,
    pub delivery_topic_id: Option<i64>,
    pub grace_minutes: u32,
    pub allow_exec: bool,
    pub next_run_at_ms: Option<u64>,
    pub last_run_at_ms: Option<u64>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub failure_streak: u32,
    pub run_count: u64,
}

impl From<ScheduleEntry> for ScheduleEntryDto {
    fn from(s: ScheduleEntry) -> Self {
        Self {
            id: s.id,
            title: s.title,
            cron_or_time: s.cron_or_time,
            timezone: s.timezone,
            prompt: s.prompt,
            enabled: s.enabled,
            model: s.model,
            agent_id: s.agent_id,
            pre_script: s.pre_script,
            pre_command: s.pre_command,
            target_thread_id: s.target_thread_id,
            delivery_mode: s.delivery_mode,
            delivery_chat_id: s.delivery_chat_id,
            delivery_topic_id: s.delivery_topic_id,
            grace_minutes: s.grace_minutes,
            allow_exec: s.allow_exec,
            next_run_at_ms: s.next_run_at_ms,
            last_run_at_ms: s.last_run_at_ms,
            last_status: s.last_status,
            last_error: s.last_error,
            failure_streak: s.failure_streak,
            run_count: s.run_count,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SchedulesListResponse {
    pub object: String,
    pub data: Vec<ScheduleEntryDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertScheduleRequest {
    pub title: String,
    pub cron_or_time: String,
    #[serde(default)]
    pub timezone: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub pre_script: Option<String>,
    #[serde(default)]
    pub pre_command: Option<String>,
    #[serde(default)]
    pub target_thread_id: Option<String>,
    #[serde(default)]
    pub delivery_mode: Option<String>,
    #[serde(default)]
    pub delivery_chat_id: Option<i64>,
    #[serde(default)]
    pub delivery_topic_id: Option<i64>,
    #[serde(default)]
    pub grace_minutes: Option<u32>,
    #[serde(default)]
    pub allow_exec: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ScheduleToggleRequest {
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

fn phase_label_vi(phase: LiveTurnPhase) -> &'static str {
    match phase {
        LiveTurnPhase::Queued => "Đang xếp hàng chờ slot...",
        LiveTurnPhase::Acquiring => "Đang mở phiên trình duyệt...",
        LiveTurnPhase::Navigating => "Đang tải trang AI Web...",
        LiveTurnPhase::SelectingModel => "Đang chọn model & thinking...",
        LiveTurnPhase::Submitting => "Đang gửi yêu cầu...",
        LiveTurnPhase::Generating => "Đang suy nghĩ & sinh câu trả lời...",
        LiveTurnPhase::Extracting => "Đang trích xuất phản hồi...",
    }
}

fn collect_skill_instructions(
    assistant: &hub_assistant::AssistantService,
    explicit_names: &[String],
    message: &str,
    project_root: Option<&FsPath>,
) -> Option<String> {
    let mut wanted = std::collections::BTreeSet::new();
    for n in explicit_names {
        let t = n.trim();
        if !t.is_empty() {
            wanted.insert(t.to_ascii_lowercase());
        }
    }
    for mention in hub_protocol::extract_explicit_skill_mentions_assistant(message) {
        let clean = mention.trim().to_ascii_lowercase();
        if !clean.is_empty() {
            wanted.insert(clean);
        }
    }
    if wanted.is_empty() {
        return None;
    }
    let snap = assistant
        .skills()
        .scan_skills_with_project(project_root)
        .ok()?;
    let mut blocks = Vec::new();
    for sk in snap.skills {
        if !sk.enabled {
            continue;
        }
        if !wanted.contains(&sk.name.to_ascii_lowercase()) {
            continue;
        }
        if let Ok(body) = fs::read_to_string(&sk.path) {
            let trimmed = body.trim();
            if !trimmed.is_empty() {
                let dir = FsPath::new(&sk.path)
                    .parent()
                    .map(|p| p.display().to_string())
                    .filter(|s| !s.is_empty());
                let effective =
                    hub_protocol::summarize_skill_body(trimmed, 4_000, &sk.path, dir.as_deref());
                blocks.push(format!(
                    "- Tên skill: {}\n- Đường dẫn: {}\n\n{effective}",
                    sk.name, sk.path
                ));
            }
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n---\n\n"))
}

const MAX_REF_FILES: usize = 8;
const MAX_REF_THREADS: usize = 5;
const MAX_REF_THREAD_MESSAGES: usize = 40;
const MAX_REF_THREAD_MSG_CHARS: usize = 1_500;
const MAX_REF_THREADS_TOTAL_CHARS: usize = 24_000;
const MAX_QUOTES: usize = 5;
const MAX_QUOTE_CHARS: usize = 2_400;

fn format_compact_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{:.1} KB", bytes as f64 / 1024.0);
    }
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn is_image_ref_path(path: &FsPath) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico")
    )
}

fn truncate_chars_with_marker(s: &str, max_chars: usize) -> (String, bool) {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        (head, true)
    } else {
        (head, false)
    }
}

fn parse_positive_line(raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = trimmed.parse::<usize>().ok()?;
    (1..=999_999).contains(&val).then_some(val)
}

fn parse_line_range_suffix(suffix: &str) -> Option<(usize, usize)> {
    let s = suffix.trim();
    if s.is_empty() {
        return None;
    }
    // Hỗ trợ L12, L12-L28, L12-28, L12–L28, 12, 12-28, 12–28.
    let s = s.strip_prefix(['L', 'l']).unwrap_or(s);
    if let Some((a, b)) = s.split_once('-').or_else(|| s.split_once('–')) {
        let start = parse_positive_line(a)?;
        let b_clean = b.trim().strip_prefix(['L', 'l']).unwrap_or(b.trim());
        let end = parse_positive_line(b_clean)?;
        Some(if start <= end {
            (start, end)
        } else {
            (end, start)
        })
    } else {
        let line = parse_positive_line(s)?;
        Some((line, line))
    }
}

/// Tách hậu tố dải dòng (`#L12-L28`, `:12-28`, `:12`, `#L12`, ...) khỏi đường dẫn tệp.
/// Bảo toàn dấu `:` của ổ đĩa Windows (`C:\...`).
fn parse_file_ref_with_line_range(raw: &str) -> (&str, Option<(usize, usize)>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (trimmed, None);
    }
    if let Some((base, frag)) = trimmed.rsplit_once('#') {
        if !base.is_empty() {
            if let Some(range) = parse_line_range_suffix(frag) {
                return (base, Some(range));
            }
        }
    }
    if let Some((base, tail)) = trimmed.rsplit_once(':') {
        // Không cắt `:` ở ký tự ổ đĩa Windows (vd `C:\path` hoặc `C:/path`).
        if base.len() > 1 || !base.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            if let Some(range) = parse_line_range_suffix(tail) {
                return (base, Some(range));
            }
        }
    }
    (trimmed, None)
}

fn resolve_safe_referenced_file(
    canon_root: &FsPath,
    raw_path: &str,
) -> Option<(std::path::PathBuf, String)> {
    use std::path::Component;
    let trimmed = raw_path.trim().replace('\\', "/");
    let trimmed = trimmed.trim_start_matches("./");
    if trimmed.is_empty() {
        return None;
    }
    let p = FsPath::new(trimmed);
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        let mut rel_clean = std::path::PathBuf::new();
        for comp in p.components() {
            match comp {
                Component::Normal(s) => {
                    if s == ".git" {
                        return None;
                    }
                    rel_clean.push(s);
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
        if rel_clean.as_os_str().is_empty() {
            return None;
        }
        canon_root.join(rel_clean)
    };
    let canon_target = fs::canonicalize(&candidate).ok()?;
    if !canon_target.starts_with(canon_root) || !canon_target.is_file() {
        return None;
    }
    if hub_assistant::local_tools::is_path_denied(&canon_target) {
        return None;
    }
    let rel = canon_target
        .strip_prefix(canon_root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    if rel.is_empty() || rel.split('/').any(|seg| seg == ".git") {
        return None;
    }
    Some((canon_target, rel))
}

fn extract_inline_file_mentions(raw_message: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = raw_message.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            if end > start {
                let tok = raw_message[start..end].trim_end_matches([',', ';', ')', ']', ':']);
                if !tok.is_empty() {
                    out.push(tok.to_string());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn collect_referenced_context(
    workspace_root: Option<&FsPath>,
    store: Option<&hub_assistant::store::AssistantStore>,
    current_thread_id: &str,
    raw_message: &str,
    explicit_files: &[String],
    explicit_threads: &[String],
    quotes: &[DesktopChatQuoteInputDto],
) -> (Option<String>, Vec<ChatAttachment>) {
    let mut context_sections = Vec::new();
    let mut ref_attachments = Vec::new();

    // 0. Đoạn trích dẫn trực tiếp từ tin nhắn trước (Quote ⌘L).
    if !quotes.is_empty() {
        let mut quote_blocks = Vec::new();
        let mut seen_quotes = std::collections::BTreeSet::new();
        for q in quotes {
            if quote_blocks.len() >= MAX_QUOTES {
                break;
            }
            let raw_text = q.text.trim();
            if raw_text.is_empty() {
                continue;
            }
            let (clipped, truncated) = truncate_chars_with_marker(raw_text, MAX_QUOTE_CHARS);
            let final_text = if truncated {
                format!("{clipped}...")
            } else {
                clipped
            };
            let dedup_key = format!(
                "{}|{}",
                q.message_id.map(|id| id.to_string()).unwrap_or_default(),
                final_text
            );
            if !seen_quotes.insert(dedup_key) {
                continue;
            }
            let role = q
                .role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("assistant");
            let author = q
                .author_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(if role.eq_ignore_ascii_case("user") {
                    "Bạn"
                } else {
                    "Assistant"
                });
            let quoted_md = final_text.replace('\n', "\n> ");
            quote_blocks.push(format!("- Từ **{author}**:\n> {quoted_md}"));
            ref_attachments.push(ChatAttachment {
                relative_path: q
                    .message_id
                    .filter(|id| *id > 0)
                    .map(|id| format!("msg:{id}"))
                    .unwrap_or_default(),
                file_name: author.to_string(),
                kind: "quote_ref".to_string(),
                mime_type: role.to_string(),
                caption: Some(final_text.clone()),
                size_bytes: final_text.chars().count() as u64,
            });
        }
        if !quote_blocks.is_empty() {
            context_sections.push(format!(
                "[ĐOẠN TRÍCH DẪN TỪ HỘI THOẠI TRƯỚC MÀ NGƯỜI DÙNG ĐANG ĐỀ CẬP]\n{}",
                quote_blocks.join("\n\n")
            ));
        }
    }

    // 1. Tệp dự án được mention (@file).
    if let Some(root) = workspace_root {
        if let Ok(canon_root) = fs::canonicalize(root) {
            let mut candidates: Vec<String> = Vec::new();
            let mut seen_raw = std::collections::BTreeSet::new();
            for p in explicit_files
                .iter()
                .cloned()
                .chain(extract_inline_file_mentions(raw_message))
            {
                let key = p.trim().replace('\\', "/");
                if !key.is_empty() && seen_raw.insert(key.clone()) {
                    candidates.push(key);
                }
            }

            let mut seen_refs = std::collections::BTreeSet::new();
            let mut file_lines = Vec::new();
            for cand in candidates {
                if file_lines.len() >= MAX_REF_FILES {
                    break;
                }
                let (path_part, line_range) = parse_file_ref_with_line_range(&cand);
                let Some((canon_path, rel)) = resolve_safe_referenced_file(&canon_root, path_part)
                else {
                    continue;
                };
                let canonical_ref = match line_range {
                    Some((s, e)) if s == e => format!("{rel}:{s}"),
                    Some((s, e)) => format!("{rel}:{s}-{e}"),
                    None => rel.clone(),
                };
                if !seen_refs.insert(canonical_ref.clone()) {
                    continue;
                }
                let size_bytes = fs::metadata(&canon_path).map(|m| m.len()).unwrap_or(0);
                let file_name = canon_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel.clone());
                let size_label = format_compact_bytes(size_bytes);
                let is_img = is_image_ref_path(&canon_path);
                let tool_hint = if is_img { "view_image" } else { "read_file" };
                let line_desc = match (is_img, line_range) {
                    (false, Some((s, e))) if s == e => format!(
                        "- `{rel}` dòng {s} ({size_label}) — hãy dùng công cụ `read_file` (`start_line={s}`, `end_line={s}`) khi cần đọc đoạn code này."
                    ),
                    (false, Some((s, e))) => format!(
                        "- `{rel}` dòng {s}–{e} ({size_label}) — hãy dùng công cụ `read_file` (`start_line={s}`, `end_line={e}`) khi cần đọc đoạn code này."
                    ),
                    _ => format!(
                        "- `{rel}` ({size_label}) — hãy dùng công cụ `{tool_hint}` khi cần đọc nội dung tệp này."
                    ),
                };
                file_lines.push(line_desc);
                ref_attachments.push(ChatAttachment {
                    relative_path: canonical_ref.clone(),
                    file_name,
                    kind: "file_ref".to_string(),
                    mime_type: "text/plain".to_string(),
                    caption: Some(canonical_ref),
                    size_bytes,
                });
            }
            if !file_lines.is_empty() {
                context_sections.push(format!(
                    "[TỆP ĐƯỢC NGƯỜI DÙNG THAM CHIẾU (@file) — CHỈ GỬI THAM CHIẾU, KHÔNG NHÚNG NỘI DUNG]\n{}",
                    file_lines.join("\n")
                ));
            }
        }
    }

    // 2. Cuộc trò chuyện được mention hoặc kéo thả (@conversation).
    if let Some(st) = store {
        let mut seen_tids = std::collections::BTreeSet::new();
        let mut thread_blocks = Vec::new();
        let mut total_thread_chars = 0usize;
        for raw_tid in explicit_threads {
            if thread_blocks.len() >= MAX_REF_THREADS
                || total_thread_chars >= MAX_REF_THREADS_TOTAL_CHARS
            {
                break;
            }
            let tid = raw_tid.trim();
            if tid.is_empty() || tid == current_thread_id || !seen_tids.insert(tid.to_string()) {
                continue;
            }
            let Some(thread) = st.get_thread(tid).ok().flatten() else {
                continue;
            };
            let msgs = st
                .list_messages(tid, None, MAX_REF_THREAD_MESSAGES)
                .unwrap_or_default();
            let mut lines = Vec::new();
            lines.push(format!(
                "### Hội thoại: \"{}\" (id: `{}`, {} tin nhắn)",
                thread.title, thread.thread_id, thread.message_count
            ));
            let mut used_here = 0usize;
            for m in msgs {
                if m.role == "assistant"
                    && hub_assistant::is_turn_error_summary(m.tool_summary.as_deref())
                {
                    continue;
                }
                let role_label = if m.role == "user" {
                    "User"
                } else {
                    "Assistant"
                };
                let (snippet, truncated) =
                    truncate_chars_with_marker(m.content.trim(), MAX_REF_THREAD_MSG_CHARS);
                if snippet.is_empty() {
                    continue;
                }
                let entry = if truncated {
                    format!("**{role_label}:** {snippet}...")
                } else {
                    format!("**{role_label}:** {snippet}")
                };
                let len = entry.chars().count();
                if total_thread_chars + used_here + len > MAX_REF_THREADS_TOTAL_CHARS {
                    lines.push("[...đã cắt bớt do vượt giới hạn ngữ cảnh — dùng `session_search` nếu cần tra thêm]".to_string());
                    break;
                }
                used_here += len;
                lines.push(entry);
            }
            total_thread_chars += used_here;
            thread_blocks.push(lines.join("\n"));
            ref_attachments.push(ChatAttachment {
                relative_path: thread.thread_id.clone(),
                file_name: thread.title.clone(),
                kind: "thread_ref".to_string(),
                mime_type: "application/x-codex-hub-thread".to_string(),
                caption: Some(format!("{} tin nhắn", thread.message_count)),
                size_bytes: thread.message_count,
            });
        }
        if !thread_blocks.is_empty() {
            context_sections.push(format!(
                "[CUỘC TRÒ CHUYỆN ĐƯỢC NGƯỜI DÙNG ĐÍNH KÈM LÀM NGỮ CẢNH]\n{}",
                thread_blocks.join("\n\n---\n\n")
            ));
        }
    }

    let merged = (!context_sections.is_empty()).then(|| context_sections.join("\n\n"));
    (merged, ref_attachments)
}

#[utoipa::path(
    post,
    path = "/admin/assistant/threads",
    security(("BearerAuth" = [])),
    request_body = CreateAssistantThreadRequest,
    responses((status = 200, body = DesktopThreadSummaryDto), (status = 500, body = OpenAiErrorEnvelope))
)]
pub async fn admin_create_assistant_thread(
    State(state): State<ApiAppState>,
    Json(req): Json<CreateAssistantThreadRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let default_model = state
        .assistant
        .get_config()
        .map(|c| c.default_model)
        .unwrap_or_else(|_| "gemini/auto".to_string());
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_model);
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Cuộc trò chuyện mới");
    let thread_id = format!(
        "assistant:desk_{}",
        &Uuid::new_v4().simple().to_string()[..12]
    );
    let resolved_agent_id = req
        .agent_id
        .as_deref()
        .and_then(|raw| {
            state
                .assistant
                .agents()
                .find(raw)
                .ok()
                .flatten()
                .map(|a| a.id)
        })
        .or_else(|| {
            req.project_id
                .as_deref()
                .and_then(|pid| store.get_project(pid).ok().flatten())
                .and_then(|p| p.default_agent_id)
        });
    match store.upsert_thread_with_agent(
        &thread_id,
        title,
        "desktop",
        model,
        req.reasoning_effort.as_deref(),
        resolved_agent_id.as_deref(),
    ) {
        Ok(mut t) => {
            if let Some(pid) = req
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Ok(Some(proj)) = store.get_project(pid) {
                    if let Ok(Some(updated)) = store.set_thread_project(&thread_id, Some(&proj.id))
                    {
                        t = updated;
                    }
                }
            }
            Json(DesktopThreadSummaryDto {
                thread_id: t.thread_id,
                title: t.title,
                source: t.source,
                last_model: t.last_model,
                reasoning_effort: t.reasoning_effort,
                pinned: t.pinned,
                message_count: t.message_count,
                project_id: t.project_id,
                parent_thread_id: t.parent_thread_id,
                forked_from_message_id: t.forked_from_message_id,
                forked_from_model: t.forked_from_model,
                agent_id: t.agent_id,
                created_at_ms: t.created_at_ms,
                updated_at_ms: t.updated_at_ms,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    patch,
    path = "/admin/assistant/threads/{thread_id}",
    params(("thread_id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = UpdateAssistantThreadRequest,
    responses((status = 200, body = DesktopThreadSummaryDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_assistant_thread(
    State(state): State<ApiAppState>,
    Path(thread_id): Path<String>,
    Json(req): Json<UpdateAssistantThreadRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let eff_patch = req.reasoning_effort.as_deref().map(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            None
        } else {
            Some(trimmed)
        }
    });
    match store.update_thread_meta(
        &thread_id,
        req.title.as_deref(),
        req.model.as_deref(),
        eff_patch,
        req.pinned,
    ) {
        Ok(Some(mut t)) => {
            if let Some(raw_pid) = req.project_id.as_deref() {
                let clean = raw_pid.trim();
                if clean.is_empty() {
                    if let Ok(Some(updated)) = store.set_thread_project(&thread_id, None) {
                        t = updated;
                    }
                } else if let Ok(Some(proj)) = store.get_project(clean) {
                    if let Ok(Some(updated)) = store.set_thread_project(&thread_id, Some(&proj.id))
                    {
                        t = updated;
                    }
                }
            }
            if let Some(raw_aid) = req.agent_id.as_deref() {
                let clean = raw_aid.trim();
                if clean.is_empty() {
                    if let Ok(Some(updated)) = store.set_thread_agent(&thread_id, None) {
                        t = updated;
                    }
                } else if let Ok(Some(ag)) = state.assistant.agents().find(clean) {
                    if let Ok(Some(updated)) = store.set_thread_agent(&thread_id, Some(&ag.id)) {
                        t = updated;
                    }
                }
            }
            Json(DesktopThreadSummaryDto {
                thread_id: t.thread_id,
                title: t.title,
                source: t.source,
                last_model: t.last_model,
                reasoning_effort: t.reasoning_effort,
                pinned: t.pinned,
                message_count: t.message_count,
                project_id: t.project_id,
                parent_thread_id: t.parent_thread_id,
                forked_from_message_id: t.forked_from_message_id,
                forked_from_model: t.forked_from_model,
                agent_id: t.agent_id,
                created_at_ms: t.created_at_ms,
                updated_at_ms: t.updated_at_ms,
            })
            .into_response()
        }
        Ok(None) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy thread '{thread_id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/threads/{thread_id}/fork",
    params(("thread_id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = ForkAssistantThreadRequest,
    responses((status = 200, body = DesktopThreadSummaryDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_fork_assistant_thread(
    State(state): State<ApiAppState>,
    Path(thread_id): Path<String>,
    Json(req): Json<ForkAssistantThreadRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let src_last_model = store
        .get_thread(&thread_id)
        .ok()
        .flatten()
        .map(|t| t.last_model)
        .unwrap_or_default();
    match store.fork_thread(&thread_id, req.up_to_message_id, req.title.as_deref()) {
        Ok(mut t) => {
            // Đăng ký provider nguồn vào thread mới để khi người dùng đổi model ở nhánh fork,
            // Engine nhận diện chính xác `switched_from_provider` thay vì coi là crash recovery.
            let effective_src_model = t
                .forked_from_model
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| src_last_model.clone());
            let src_provider = if req.up_to_message_id.is_some() {
                hub_core::ProviderId::from_model_identifier(&effective_src_model).0
            } else {
                state
                    .engine
                    .thread_providers()
                    .get(&thread_id)
                    .unwrap_or_else(|| {
                        hub_core::ProviderId::from_model_identifier(&effective_src_model).0
                    })
            };
            let _ = state.engine.thread_providers().bind_with_model(
                &t.thread_id,
                src_provider,
                &effective_src_model,
            );
            if let Some(target_model) = req
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Ok(Some(updated)) =
                    store.update_thread_meta(&t.thread_id, None, Some(target_model), None, None)
                {
                    t = updated;
                }
            }
            Json(DesktopThreadSummaryDto {
                thread_id: t.thread_id,
                title: t.title,
                source: t.source,
                last_model: t.last_model,
                reasoning_effort: t.reasoning_effort,
                pinned: t.pinned,
                message_count: t.message_count,
                project_id: t.project_id,
                parent_thread_id: t.parent_thread_id,
                forked_from_message_id: t.forked_from_message_id,
                forked_from_model: t.forked_from_model,
                agent_id: t.agent_id,
                created_at_ms: t.created_at_ms,
                updated_at_ms: t.updated_at_ms,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/assistant/threads/{thread_id}/messages",
    params(("thread_id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AssistantMessagesResponse), (status = 500, body = OpenAiErrorEnvelope))
)]
pub async fn admin_get_assistant_messages(
    State(state): State<ApiAppState>,
    Path(thread_id): Path<String>,
    Query(q): Query<MessagesQuery>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return Json(AssistantMessagesResponse {
            object: "list".to_string(),
            data: Vec::new(),
        })
        .into_response();
    };
    match store.list_messages(&thread_id, q.before_id, q.limit.unwrap_or(60)) {
        Ok(items) => {
            let data = items.into_iter().map(msg_record_to_dto).collect();
            Json(AssistantMessagesResponse {
                object: "list".to_string(),
                data,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/chat/send",
    security(("BearerAuth" = [])),
    request_body = DesktopChatSendRequest,
    responses((status = 200, description = "Luồng SSE tiến độ và kết quả chat Desktop"))
)]
pub async fn admin_assistant_chat_send(
    State(state): State<ApiAppState>,
    Json(req): Json<DesktopChatSendRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Event>();
    let thread_id = {
        let trimmed = req.thread_id.trim();
        if trimmed.is_empty() {
            format!(
                "assistant:desk_{}",
                &Uuid::new_v4().simple().to_string()[..12]
            )
        } else if trimmed.starts_with("assistant:") {
            trimmed.to_string()
        } else {
            format!("assistant:{trimmed}")
        }
    };
    let chat_key = thread_id
        .strip_prefix("assistant:")
        .unwrap_or(&thread_id)
        .to_string();
    let turn_id = format!("desk_{}", Uuid::new_v4().simple());

    let _ = sse_tx.send(
        Event::default()
            .event("meta")
            .data(json!({ "turnId": turn_id, "threadId": thread_id }).to_string()),
    );

    tokio::spawn(async move {
        let msg = req.message.trim().to_string();
        let has_refs = !req.referenced_files.is_empty()
            || !req.referenced_threads.is_empty()
            || !req.quotes.is_empty();
        if msg.is_empty() && req.images.is_empty() && !has_refs {
            let _ = sse_tx.send(
                Event::default()
                    .event("error")
                    .data(json!({ "message": "Nội dung tin nhắn trống." }).to_string()),
            );
            return;
        }

        let mut user_atts = Vec::new();
        let mut norm_images = Vec::new();
        for raw_img in req.images.into_iter().take(4) {
            match save_desktop_image_to_inbox(
                &state.hub_home,
                &IncomingDesktopImage {
                    name: raw_img.name,
                    mime_type: raw_img.mime_type,
                    data_url: raw_img.data_url,
                },
            ) {
                Ok((att, norm)) => {
                    user_atts.push(att);
                    norm_images.push(norm);
                }
                Err(e) => {
                    let _ = sse_tx.send(
                        Event::default()
                            .event("error")
                            .data(json!({ "message": e }).to_string()),
                    );
                    return;
                }
            }
        }

        if !user_atts.is_empty() {
            let dto_atts: Vec<ChatAttachmentDto> =
                user_atts.iter().cloned().map(Into::into).collect();
            let _ = sse_tx.send(
                Event::default()
                    .event("user_attachments")
                    .data(json!({ "attachments": dto_atts }).to_string()),
            );
        }

        let (tool_tx, mut tool_rx) = mpsc::unbounded_channel::<AssistantTurnEvent>();
        let desk_attachments = Arc::new(Mutex::new(Vec::<ChatAttachment>::new()));
        let builtin_tools = Arc::new(DesktopBuiltinTools::new(
            &state.hub_home,
            desk_attachments.clone(),
            Some(tool_tx.clone()),
        ));

        let mut live_rx = state.engine.subscribe_live_turns();
        let forward_tx = sse_tx.clone();
        let forward_turn_id = turn_id.clone();
        let (done_tx, mut done_rx) = tokio::sync::watch::channel(false);
        let forward_atts = desk_attachments.clone();
        let forwarder = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = done_rx.changed() => break,
                    evt = tool_rx.recv() => {
                        match evt {
                            Some(AssistantTurnEvent::ToolStart {
                                step,
                                tool_name,
                                target,
                                checklist_step_index,
                            }) => {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("tool_start")
                                        .data(
                                            json!({
                                                "step": step,
                                                "toolName": tool_name,
                                                "target": target,
                                                "checklistStepIndex": checklist_step_index,
                                            })
                                            .to_string(),
                                        ),
                                );
                            }
                            Some(AssistantTurnEvent::ToolDone {
                                step,
                                tool_name,
                                ok,
                                summary,
                                target,
                                checklist_step_index,
                                duration_ms,
                            }) => {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("tool_done")
                                        .data(
                                            json!({
                                                "step": step,
                                                "toolName": tool_name,
                                                "ok": ok,
                                                "summary": summary,
                                                "target": target,
                                                "checklistStepIndex": checklist_step_index,
                                                "durationMs": duration_ms,
                                            })
                                            .to_string(),
                                        ),
                                );
                            }
                            Some(AssistantTurnEvent::FocusUpdated { text }) => {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("focus")
                                        .data(json!({ "text": text }).to_string()),
                                );
                            }
                            Some(AssistantTurnEvent::StepsUpdated { steps }) => {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("steps")
                                        .data(json!({ "steps": steps }).to_string()),
                                );
                            }
                            Some(AssistantTurnEvent::Attachment(att)) => {
                                if let Ok(mut guard) = forward_atts.lock() {
                                    if !guard
                                        .iter()
                                        .any(|existing| existing.relative_path == att.relative_path)
                                    {
                                        guard.push(att.clone());
                                    }
                                }
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("attachment")
                                        .data(serde_json::to_string(&ChatAttachmentDto::from(att)).unwrap_or_default()),
                                );
                            }
                            None => {}
                        }
                    }
                    r = live_rx.recv() => {
                        if let Ok(LiveTurnEvent::Updated { turn_id: id, state: ph }) = r {
                            if id == forward_turn_id {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("phase")
                                        .data(json!({ "phase": format!("{ph:?}"), "label": phase_label_vi(ph) }).to_string()),
                                );
                            }
                        }
                    }
                }
            }
        });

        let eff_opt = req
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
        let model_opt = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let workspace_override = if let Some(store) = state.assistant.store() {
            let requested_pid = req
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let effective_pid = requested_pid.clone().or_else(|| {
                store
                    .get_thread(&thread_id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id)
            });
            effective_pid.and_then(|pid| {
                store.get_project(&pid).ok().flatten().and_then(|proj| {
                    if requested_pid.is_some() {
                        let _ = store.set_thread_project(&thread_id, Some(&proj.id));
                    }
                    let path = std::path::PathBuf::from(&proj.root_path);
                    path.is_dir().then_some(path)
                })
            })
        } else {
            None
        };

        let skill_instructions = collect_skill_instructions(
            &state.assistant,
            &req.skill_names,
            &msg,
            workspace_override.as_deref(),
        );

        let (ref_context, ref_atts) = collect_referenced_context(
            workspace_override.as_deref(),
            state.assistant.store().map(Arc::as_ref),
            &thread_id,
            &msg,
            &req.referenced_files,
            &req.referenced_threads,
            &req.quotes,
        );
        if let Some(store) = state.assistant.store() {
            let mut ref_edges = Vec::new();
            for tid in &req.referenced_threads {
                let clean = tid.trim();
                if !clean.is_empty() && clean != thread_id {
                    ref_edges.push(("REFERENCED_THREAD", clean));
                }
            }
            for fp in &req.referenced_files {
                let clean = fp.trim();
                if !clean.is_empty() {
                    ref_edges.push(("READ_FILE", clean));
                }
            }
            if !ref_edges.is_empty() {
                let edge_inputs: Vec<hub_assistant::store::ContextEdgeInput<'_>> = ref_edges
                    .iter()
                    .map(|(et, tk)| hub_assistant::store::ContextEdgeInput {
                        edge_type: et,
                        target_key: tk,
                        detail: None,
                    })
                    .collect();
                let _ = store.record_context_edges(&thread_id, None, &edge_inputs);
            }
        }
        if !ref_atts.is_empty() {
            user_atts.extend(ref_atts);
            let dto_atts: Vec<ChatAttachmentDto> =
                user_atts.iter().cloned().map(Into::into).collect();
            let _ = sse_tx.send(
                Event::default()
                    .event("user_attachments")
                    .data(json!({ "attachments": dto_atts }).to_string()),
            );
        }

        let channel_ctx = "[KÊNH DESKTOP CHAT]\n- Bạn đang trò chuyện trực tiếp trong cửa sổ Desktop Chat của Codex Hub (không phải Telegram).\n- Để gửi ảnh hoặc tệp cho người dùng xem ngay trong khung chat, gọi `assistant_send_photo` hoặc `assistant_send_file` (không gọi `codex_telegram`).";

        let fallback_prompt = if !norm_images.is_empty() {
            "Hãy xem ảnh đính kèm."
        } else {
            "Hãy xem các ngữ cảnh đính kèm."
        };
        let outcome = state
            .assistant
            .run_text_chat_with_options(
                &chat_key,
                if msg.is_empty() {
                    fallback_prompt
                } else {
                    &msg
                },
                AssistantChatOptions {
                    turn_id: Some(turn_id.clone()),
                    model_override: model_opt,
                    reasoning_effort: eff_opt,
                    agent_id_override: req.agent_id.as_deref(),
                    extra_instructions: skill_instructions.as_deref(),
                    referenced_context: ref_context.as_deref(),
                    channel_context: Some(channel_ctx),
                    source: Some("desktop"),
                    images: norm_images,
                    user_attachments: user_atts,
                    builtin_tools: Some(builtin_tools),
                    progress_tx: Some(tool_tx),
                    workspace_override,
                    ..AssistantChatOptions::default()
                },
            )
            .await;

        let _ = done_tx.send(true);
        let _ = forwarder.await;

        match outcome {
            Ok(res) => {
                let atts: Vec<ChatAttachmentDto> = desk_attachments
                    .lock()
                    .map(|g| g.iter().cloned().map(Into::into).collect())
                    .unwrap_or_default();
                let tools: Vec<ToolExecutionRecord> = res.tool_events;
                let output_tokens_per_sec =
                    hub_turn_engine::compute_tokens_per_sec(res.output_tokens, res.generation_ms);
                let _ = sse_tx.send(
                    Event::default().event("final").data(
                        json!({
                            "turnId": res.turn_id,
                            "threadId": thread_id,
                            "agentId": res.agent_id,
                            "userMessageId": res.user_message_id,
                            "messageId": res.assistant_message_id,
                            "content": res.content,
                            "model": res.model,
                            "reasoningEffort": res.reasoning_effort,
                            "workedMs": res.worked_ms,
                            "inputTokens": (res.input_tokens > 0).then_some(res.input_tokens),
                            "outputTokens": (res.output_tokens > 0).then_some(res.output_tokens),
                            "generationMs": (res.generation_ms > 0).then_some(res.generation_ms),
                            "outputTokensPerSec": output_tokens_per_sec,
                            "attachments": atts,
                            "toolEvents": tools,
                            "steps": res.steps,
                        })
                        .to_string(),
                    ),
                );
            }
            Err(err) => {
                let _ = sse_tx.send(
                    Event::default()
                        .event("error")
                        .data(json!({ "message": err.to_string() }).to_string()),
                );
            }
        }
    });

    let stream = stream::unfold(sse_rx, |mut rx| async move {
        rx.recv().await.map(|ev| (Ok(ev), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[utoipa::path(
    post,
    path = "/admin/assistant/chat/stop",
    security(("BearerAuth" = [])),
    request_body = DesktopChatStopRequest,
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_assistant_chat_stop(
    State(state): State<ApiAppState>,
    Json(req): Json<DesktopChatStopRequest>,
) -> Json<AdminActionResponse> {
    let canceled = req
        .turn_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|id| state.engine.cancel_turn(id));
    Json(AdminActionResponse {
        ok: canceled,
        message: if canceled {
            "Đã gửi yêu cầu dừng lượt xử lý.".to_string()
        } else {
            "Không tìm thấy lượt đang chạy tương ứng.".to_string()
        },
        count: Some(usize::from(canceled)),
    })
}

#[utoipa::path(
    get,
    path = "/admin/assistant/media",
    security(("BearerAuth" = [])),
    responses((status = 200, description = "Nội dung tệp media trong assistant-inbox"), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_assistant_media(
    State(state): State<ApiAppState>,
    Query(q): Query<MediaQuery>,
) -> Response {
    let resolved = match resolve_safe_inbox_file(&state.hub_home, &q.path) {
        Ok(p) => p,
        Err(msg) => return err_resp(&HubError::InvalidRequest(msg)),
    };
    let bytes = match fs::read(&resolved) {
        Ok(b) => b,
        Err(err) => return err_resp(&HubError::Io(err)),
    };
    let mime = guess_mime_from_path(&resolved);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "private, max-age=300"),
        ],
        bytes,
    )
        .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/assistant/memory/remember",
    security(("BearerAuth" = [])),
    request_body = RememberRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_assistant_memory_remember(
    State(state): State<ApiAppState>,
    Json(req): Json<RememberRequest>,
) -> Response {
    let mem_store = match state.assistant.memory_for_scope(req.agent_id.as_deref()) {
        Ok(s) => s,
        Err(err) => return err_resp(&err),
    };
    match mem_store.add_entry(MemoryTab::Notes, &req.note, req.tag.as_deref()) {
        Ok(msg) => {
            if let Some(st) = state.assistant.store() {
                let _ = st.sync_memory_index(true);
            }
            state
                .assistant
                .append_audit("desktop", "remember_note", &msg, true);
            Json(AdminActionResponse {
                ok: true,
                message: msg,
                count: Some(1),
            })
            .into_response()
        }
        Err(msg) => err_resp(&HubError::InvalidRequest(msg)),
    }
}

#[utoipa::path(
    get,
    path = "/admin/assistant/memory/search",
    security(("BearerAuth" = [])),
    responses((status = 200, body = MemorySearchResponse))
)]
pub async fn admin_assistant_memory_search(
    State(state): State<ApiAppState>,
    Query(q): Query<MemorySearchQuery>,
) -> Json<MemorySearchResponse> {
    let tab_filter = q.tab.as_deref().and_then(MemoryTab::parse);
    let data = state
        .assistant
        .store()
        .map(|st| {
            st.search_memory_fts_scoped(
                q.q.as_deref().unwrap_or(""),
                q.agent_id.as_deref(),
                tab_filter,
                q.tag.as_deref(),
                q.limit.unwrap_or(25),
            )
            .unwrap_or_default()
            .into_iter()
            .map(|h| MemorySearchHitDto {
                entry_id: h.entry_id,
                tab: h.tab,
                tag: h.tag,
                status: h.status,
                content: h.content,
                updated_at_ms: h.updated_at_ms,
            })
            .collect()
        })
        .unwrap_or_default();
    let archive = state
        .assistant
        .memory_for_scope(q.agent_id.as_deref())
        .map(|m| m.read_archive())
        .unwrap_or_else(|_| state.assistant.memory().read_archive());
    Json(MemorySearchResponse {
        object: "list".to_string(),
        data,
        archive,
    })
}

#[utoipa::path(
    get,
    path = "/admin/assistant/schedules",
    security(("BearerAuth" = [])),
    responses((status = 200, body = SchedulesListResponse))
)]
pub async fn admin_list_schedules(State(state): State<ApiAppState>) -> Json<SchedulesListResponse> {
    let data = state
        .assistant
        .schedules()
        .list()
        .into_iter()
        .map(Into::into)
        .collect();
    Json(SchedulesListResponse {
        object: "list".to_string(),
        data,
    })
}

#[utoipa::path(
    post,
    path = "/admin/assistant/schedules",
    security(("BearerAuth" = [])),
    request_body = UpsertScheduleRequest,
    responses((status = 200, body = ScheduleEntryDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_create_schedule(
    State(state): State<ApiAppState>,
    Json(req): Json<UpsertScheduleRequest>,
) -> Response {
    match state.assistant.schedules().create(NewScheduleInput {
        title: req.title,
        cron_or_time: req.cron_or_time,
        timezone: req.timezone,
        prompt: req.prompt,
        model: req.model,
        agent_id: req.agent_id,
        pre_script: req.pre_script,
        pre_command: req.pre_command,
        target_thread_id: req.target_thread_id,
        delivery_mode: req.delivery_mode,
        delivery_chat_id: req.delivery_chat_id,
        delivery_topic_id: req.delivery_topic_id,
        grace_minutes: req.grace_minutes,
        allow_exec: req.allow_exec,
        enabled: req.enabled,
    }) {
        Ok(entry) => {
            state.assistant.append_audit(
                "admin",
                "schedule_create",
                &format!("id={}, title={}", entry.id, entry.title),
                true,
            );
            Json(ScheduleEntryDto::from(entry)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    put,
    path = "/admin/assistant/schedules/{id}",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = UpsertScheduleRequest,
    responses((status = 200, body = ScheduleEntryDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_schedule(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<UpsertScheduleRequest>,
) -> Response {
    let store = state.assistant.schedules();
    let Some(mut existing) = store.get(&id) else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy lịch chạy '{id}'."
        )));
    };
    existing.title = req.title;
    existing.cron_or_time = req.cron_or_time;
    if let Some(tz) = req.timezone.filter(|s| !s.trim().is_empty()) {
        existing.timezone = tz;
    }
    existing.prompt = req.prompt;
    existing.model = req.model.filter(|s| !s.trim().is_empty());
    existing.agent_id = req
        .agent_id
        .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    existing.pre_script = req.pre_script.filter(|s| !s.trim().is_empty());
    existing.pre_command = req.pre_command.filter(|s| !s.trim().is_empty());
    existing.target_thread_id = req.target_thread_id.filter(|s| !s.trim().is_empty());
    if let Some(dm) = req.delivery_mode {
        existing.delivery_mode = if dm.eq_ignore_ascii_case("desktop_only") {
            "desktop_only".to_string()
        } else {
            "telegram".to_string()
        };
    }
    existing.delivery_chat_id = req.delivery_chat_id;
    existing.delivery_topic_id = req.delivery_topic_id;
    if let Some(gm) = req.grace_minutes {
        existing.grace_minutes = gm;
    }
    existing.allow_exec = req.allow_exec;
    existing.enabled = req.enabled;
    match store.update(existing) {
        Ok(saved) => Json(ScheduleEntryDto::from(saved)).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/assistant/schedules/{id}",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_delete_schedule(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
) -> Response {
    match state.assistant.schedules().delete(&id) {
        Ok(true) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã xóa lịch chạy '{id}'."),
            count: Some(1),
        })
        .into_response(),
        Ok(false) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy lịch chạy '{id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/schedules/{id}/toggle",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = ScheduleToggleRequest,
    responses((status = 200, body = ScheduleEntryDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_toggle_schedule(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<ScheduleToggleRequest>,
) -> Response {
    match state.assistant.schedules().set_enabled(&id, req.enabled) {
        Ok(Some(entry)) => Json(ScheduleEntryDto::from(entry)).into_response(),
        Ok(None) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy lịch chạy '{id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/schedules/{id}/run",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 502, body = OpenAiErrorEnvelope))
)]
pub async fn admin_run_schedule_now(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
) -> Response {
    match state.assistant.run_schedule_now(&id).await {
        Ok(output) => Json(AdminActionResponse {
            ok: true,
            message: output.chars().take(400).collect(),
            count: Some(1),
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/assistant/side-question",
    security(("BearerAuth" = [])),
    request_body = DesktopSideQuestionRequest,
    responses((status = 200, description = "Luồng SSE tiến độ và kết quả câu hỏi bên lề (ephemeral, text-only)"))
)]
pub async fn admin_assistant_side_question(
    State(state): State<ApiAppState>,
    Json(req): Json<DesktopSideQuestionRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Event>();
    let turn_id = format!("side_{}", Uuid::new_v4().simple());
    let _ = sse_tx.send(
        Event::default()
            .event("meta")
            .data(json!({ "turnId": turn_id }).to_string()),
    );

    tokio::spawn(async move {
        let question = req.question.trim().to_string();
        if question.is_empty() {
            let _ = sse_tx.send(
                Event::default()
                    .event("error")
                    .data(json!({ "message": "Nội dung câu hỏi bên lề trống." }).to_string()),
            );
            return;
        }

        let model_opt = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let effort_opt = req
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));

        let check_model = model_opt
            .map(str::to_string)
            .or_else(|| state.assistant.get_config().ok().map(|c| c.default_model))
            .unwrap_or_else(|| "gemini/auto".to_string());
        if state.engine.is_model_profile_busy(&check_model) {
            let _ = sse_tx.send(
                Event::default().event("phase").data(
                    json!({
                        "phase": "Queued",
                        "label": "Profile đang bận, đang chờ lượt rảnh..."
                    })
                    .to_string(),
                ),
            );
        }

        let mut live_rx = state.engine.subscribe_live_turns();
        let forward_tx = sse_tx.clone();
        let forward_turn_id = turn_id.clone();
        let (done_tx, mut done_rx) = tokio::sync::watch::channel(false);
        let forwarder = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = done_rx.changed() => break,
                    r = live_rx.recv() => {
                        if let Ok(LiveTurnEvent::Updated { turn_id: id, state: ph }) = r {
                            if id == forward_turn_id {
                                let _ = forward_tx.send(
                                    Event::default()
                                        .event("phase")
                                        .data(json!({ "phase": format!("{ph:?}"), "label": phase_label_vi(ph) }).to_string()),
                                );
                            }
                        }
                    }
                }
            }
        });

        let history: Vec<hub_assistant::SideQuestionTurn> = req
            .history
            .into_iter()
            .map(|h| hub_assistant::SideQuestionTurn {
                role: h.role,
                content: h.content,
            })
            .collect();

        let outcome = state
            .assistant
            .run_side_question(hub_assistant::SideQuestionParams {
                turn_id: Some(turn_id.clone()),
                thread_id: req.thread_id.as_deref(),
                anchor_message_id: req.anchor_message_id,
                selected_text: &req.selected_text,
                question: &question,
                model_override: model_opt,
                reasoning_effort: effort_opt,
                history: &history,
            })
            .await;

        let _ = done_tx.send(true);
        let _ = forwarder.await;

        match outcome {
            Ok(res) => {
                let output_tokens_per_sec = match (res.output_tokens, res.generation_ms) {
                    (Some(out), Some(gen_ms)) => {
                        hub_turn_engine::compute_tokens_per_sec(out, gen_ms)
                    }
                    _ => None,
                };
                let dto = DesktopSideQuestionFinalDto {
                    turn_id: res.turn_id,
                    content: res.content,
                    model: res.model,
                    reasoning_effort: res.reasoning_effort,
                    worked_ms: res.worked_ms,
                    input_tokens: res.input_tokens,
                    output_tokens: res.output_tokens,
                    generation_ms: res.generation_ms,
                    output_tokens_per_sec,
                };
                let _ = sse_tx.send(
                    Event::default()
                        .event("final")
                        .data(serde_json::to_string(&dto).unwrap_or_default()),
                );
            }
            Err(err) => {
                let _ = sse_tx.send(
                    Event::default()
                        .event("error")
                        .data(json!({ "message": err.to_string() }).to_string()),
                );
            }
        }
    });

    let stream = stream::unfold(sse_rx, |mut rx| async move {
        rx.recv().await.map(|ev| (Ok(ev), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[utoipa::path(
    post,
    path = "/admin/assistant/side-question/promote",
    security(("BearerAuth" = [])),
    request_body = PromoteSideQuestionRequest,
    responses(
        (status = 200, body = DesktopThreadSummaryDto),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 500, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_promote_side_question(
    State(state): State<ApiAppState>,
    Json(req): Json<PromoteSideQuestionRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let clean_turns: Vec<SideQuestionHistoryTurnDto> = req
        .turns
        .into_iter()
        .filter(|t| !t.content.trim().is_empty())
        .collect();
    if clean_turns.is_empty() {
        return err_resp(&HubError::InvalidRequest(
            "Không có nội dung hỏi đáp để mở thành hội thoại mới.".into(),
        ));
    }

    let default_model = state
        .assistant
        .get_config()
        .map(|c| c.default_model)
        .unwrap_or_else(|_| "gemini/auto".to_string());
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_model);
    let first_user = clean_turns
        .iter()
        .find(|t| t.role.eq_ignore_ascii_case("user"))
        .map(|t| t.content.trim())
        .unwrap_or("Hỏi bên lề");
    let raw_title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(first_user);
    let (title_head, truncated) = truncate_chars_with_marker(raw_title, 60);
    let title = if truncated {
        format!("{}…", title_head.trim_end())
    } else {
        title_head
    };

    let new_thread_id = format!(
        "assistant:desk_{}",
        &Uuid::new_v4().simple().to_string()[..12]
    );
    let created = match store.upsert_thread(
        &new_thread_id,
        &title,
        "desktop",
        model,
        req.reasoning_effort.as_deref(),
    ) {
        Ok(t) => t,
        Err(err) => return err_resp(&err),
    };

    if let Some(pid) = req
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if store.get_project(pid).ok().flatten().is_some() {
            let _ = store.set_thread_project(&created.thread_id, Some(pid));
        }
    }
    if let Some(parent_tid) = req
        .parent_thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != created.thread_id)
    {
        let edge = hub_assistant::store::ContextEdgeInput {
            edge_type: "REFERENCED_THREAD",
            target_key: parent_tid,
            detail: Some("promoted_from_side_question"),
        };
        let _ = store.record_context_edges(&created.thread_id, None, &[edge]);
    }

    let selected_trimmed = req.selected_text.trim();
    let quote_att = (!selected_trimmed.is_empty()).then(|| {
        let (clipped, trunc) = truncate_chars_with_marker(selected_trimmed, MAX_QUOTE_CHARS);
        let text = if trunc {
            format!("{clipped}...")
        } else {
            clipped
        };
        let role = req
            .anchor_role
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("assistant");
        let author = req
            .anchor_author_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Assistant");
        ChatAttachment {
            relative_path: req
                .anchor_message_id
                .filter(|id| *id > 0)
                .map(|id| format!("msg:{id}"))
                .unwrap_or_default(),
            file_name: author.to_string(),
            kind: "quote_ref".to_string(),
            mime_type: role.to_string(),
            caption: Some(text.clone()),
            size_bytes: text.chars().count() as u64,
        }
    });

    let mut attached_quote = false;
    for t in &clean_turns {
        let is_user = t.role.eq_ignore_ascii_case("user");
        let role_str = if is_user { "user" } else { "assistant" };
        let atts_owned: Vec<ChatAttachment> = if is_user && !attached_quote {
            attached_quote = true;
            quote_att.iter().cloned().collect()
        } else {
            Vec::new()
        };
        if let Err(err) = store.append_message(hub_assistant::store::NewAssistantMessage {
            thread_id: &created.thread_id,
            role: role_str,
            source: "desktop",
            content: t.content.trim(),
            tool_summary: None,
            attachments: &atts_owned,
            model: Some(model),
            reasoning_effort: req.reasoning_effort.as_deref(),
            worked_ms: None,
            input_tokens: None,
            output_tokens: None,
            generation_ms: None,
        }) {
            return err_resp(&err);
        }
    }

    let final_thread = store
        .get_thread(&created.thread_id)
        .ok()
        .flatten()
        .unwrap_or(created);
    Json(DesktopThreadSummaryDto {
        thread_id: final_thread.thread_id,
        title: final_thread.title,
        source: final_thread.source,
        last_model: final_thread.last_model,
        reasoning_effort: final_thread.reasoning_effort,
        pinned: final_thread.pinned,
        message_count: final_thread.message_count,
        project_id: final_thread.project_id,
        parent_thread_id: final_thread.parent_thread_id,
        forked_from_message_id: final_thread.forked_from_message_id,
        forked_from_model: final_thread.forked_from_model,
        agent_id: final_thread.agent_id,
        created_at_ms: final_thread.created_at_ms,
        updated_at_ms: final_thread.updated_at_ms,
    })
    .into_response()
}

fn msg_record_to_dto(rec: hub_assistant::AssistantMessageRecord) -> AssistantMessageDto {
    let output_tokens_per_sec = match (rec.output_tokens, rec.generation_ms) {
        (Some(out), Some(gen_ms)) => hub_turn_engine::compute_tokens_per_sec(out, gen_ms),
        _ => None,
    };
    AssistantMessageDto {
        id: rec.id,
        thread_id: rec.thread_id,
        role: rec.role,
        source: rec.source,
        content: rec.content,
        tool_summary: rec.tool_summary,
        attachments: rec
            .attachments
            .into_iter()
            .map(ChatAttachmentDto::from)
            .collect(),
        model: rec.model,
        reasoning_effort: rec.reasoning_effort,
        worked_ms: rec.worked_ms,
        input_tokens: rec.input_tokens,
        output_tokens: rec.output_tokens,
        generation_ms: rec.generation_ms,
        output_tokens_per_sec,
        created_at_ms: rec.created_at_ms,
    }
}

/// Luồng SSE đồng bộ realtime mọi hội thoại & tiến độ Assistant (Telegram ↔ Desktop ↔ Cron).
#[utoipa::path(
    get,
    path = "/admin/assistant/events",
    security(("BearerAuth" = [])),
    responses(
        (status = 200, description = "Luồng SSE đồng bộ realtime hội thoại & tiến độ Assistant", content_type = "text/event-stream")
    )
)]
pub async fn admin_assistant_events(
    State(state): State<ApiAppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let assistant = state.assistant.clone();
    let mut realtime_rx = assistant.subscribe_realtime();
    let mut live_rx = state.engine.subscribe_live_turns();

    // Gửi ảnh chụp trạng thái các lượt đang chạy ngay khi client vừa kết nối.
    let initial_snapshot = assistant.list_active_turns();
    let initial_async_jobs: Vec<AsyncJobDto> = assistant
        .list_active_async_jobs()
        .into_iter()
        .map(AsyncJobDto::from)
        .collect();
    let _ = tx.send(Event::default().event("snapshot").data(
        json!({ "activeTurns": initial_snapshot, "asyncJobs": initial_async_jobs }).to_string(),
    ));

    tokio::spawn(async move {
        loop {
            tokio::select! {
                ev = realtime_rx.recv() => {
                    match ev {
                        Ok(AssistantRealtimeEvent::TurnStarted {
                            thread_id,
                            turn_id,
                            source,
                            model,
                            started_at_ms,
                            user_message,
                            focus,
                        }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "source": source,
                                "model": model,
                                "startedAtMs": started_at_ms,
                                "userMessage": user_message.map(msg_record_to_dto),
                                "focus": focus,
                            });
                            if tx.send(Event::default().event("turn_started").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::FocusUpdated { thread_id, turn_id, text }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "text": text,
                            });
                            if tx.send(Event::default().event("focus").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::StepsUpdated { thread_id, turn_id, steps }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "steps": steps,
                            });
                            if tx.send(Event::default().event("steps").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::ToolStart {
                            thread_id,
                            turn_id,
                            step,
                            tool_name,
                            target,
                            checklist_step_index,
                        }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "step": step,
                                "toolName": tool_name,
                                "target": target,
                                "checklistStepIndex": checklist_step_index,
                            });
                            if tx.send(Event::default().event("tool_start").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::ToolDone {
                            thread_id,
                            turn_id,
                            record,
                        }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "step": record.step,
                                "toolName": record.tool_name,
                                "ok": record.ok,
                                "summary": record.summary,
                                "target": record.target,
                                "checklistStepIndex": record.checklist_step_index,
                                "durationMs": record.duration_ms,
                            });
                            if tx.send(Event::default().event("tool_done").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::AttachmentAdded {
                            thread_id,
                            turn_id,
                            attachment,
                        }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "attachment": ChatAttachmentDto::from(attachment),
                            });
                            if tx.send(Event::default().event("attachment").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::TurnFinished {
                            thread_id,
                            turn_id,
                            source,
                            ok,
                            cancelled,
                            assistant_message,
                            error,
                        }) => {
                            let payload = json!({
                                "threadId": thread_id,
                                "turnId": turn_id,
                                "source": source,
                                "ok": ok,
                                "cancelled": cancelled,
                                "assistantMessage": assistant_message.map(msg_record_to_dto),
                                "error": error,
                            });
                            if tx.send(Event::default().event("turn_finished").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::NotificationsUpdated { notifications }) => {
                            let payload = json!({
                                "completionMode": notifications.completion_mode.as_slug(),
                                "onErrorOrAlert": notifications.on_error_or_alert,
                                "onCronComplete": notifications.on_cron_complete,
                                "unreadBadge": notifications.unread_badge,
                                "sound": notifications.sound.as_slug(),
                            });
                            if tx
                                .send(
                                    Event::default()
                                        .event("notifications_updated")
                                        .data(payload.to_string()),
                                )
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::AsyncJobUpdated { job }) => {
                            let payload = json!({
                                "job": AsyncJobDto::from(job),
                            });
                            if tx.send(Event::default().event("async_job_updated").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::UiStateUpdated {
                            theme_mode,
                            accent,
                            surface,
                            font,
                            font_scale,
                            language,
                            sidebar_open,
                            sidebar_width,
                        }) => {
                            let payload = json!({
                                "themeMode": theme_mode,
                                "accent": accent,
                                "surface": surface,
                                "font": font,
                                "fontScale": font_scale,
                                "language": language,
                                "sidebarOpen": sidebar_open,
                                "sidebarWidth": sidebar_width,
                            });
                            if tx.send(Event::default().event("ui_state_updated").data(payload.to_string())).is_err() {
                                break;
                            }
                        }
                        Ok(AssistantRealtimeEvent::AgentsUpdated { action, agent_id }) => {
                            let payload = json!({
                                "action": action,
                                "agentId": agent_id,
                            });
                            if tx
                                .send(Event::default().event("agents_updated").data(payload.to_string()))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let snap = assistant.list_active_turns();
                            let jobs: Vec<AsyncJobDto> = assistant
                                .list_active_async_jobs()
                                .into_iter()
                                .map(AsyncJobDto::from)
                                .collect();
                            if tx.send(
                                Event::default()
                                    .event("snapshot")
                                    .data(json!({ "activeTurns": snap, "asyncJobs": jobs }).to_string()),
                            ).is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                live = live_rx.recv() => {
                    match live {
                        Ok(LiveTurnEvent::Updated { turn_id, state: ph }) => {
                            if let Some(thread_id) = assistant.active_thread_id_for_turn(&turn_id) {
                                let label = phase_label_vi(ph);
                                assistant.update_active_turn_phase(&turn_id, label);
                                let payload = json!({
                                    "threadId": thread_id,
                                    "turnId": turn_id,
                                    "phase": format!("{ph:?}"),
                                    "label": label,
                                });
                                if tx.send(Event::default().event("phase").data(payload.to_string())).is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = tx.closed() => break,
            }
        }
    });

    let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(rx);
    Sse::new(stream::StreamExt::map(stream, Ok)).keep_alive(
        KeepAlive::new()
            .interval(std::time::Duration::from_secs(15))
            .text("ping"),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AsyncJobDto {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub origin_turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub cmd: String,
    pub workdir: String,
    #[serde(default)]
    pub pid: Option<u32>,
    pub status: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output_tail: String,
    #[serde(default)]
    pub notify_each: bool,
    pub started_at_ms: u64,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    pub timeout_secs: u64,
}

impl From<AsyncJobRecord> for AsyncJobDto {
    fn from(r: AsyncJobRecord) -> Self {
        Self {
            id: r.id,
            thread_id: r.thread_id,
            origin_turn_id: r.origin_turn_id,
            purpose: r.purpose,
            cmd: r.cmd,
            workdir: r.workdir,
            pid: r.pid,
            status: r.status.as_label().to_string(),
            exit_code: r.exit_code,
            output_tail: r.output_tail,
            notify_each: r.notify_each,
            started_at_ms: r.started_at_ms,
            finished_at_ms: r.finished_at_ms,
            elapsed_ms: r.elapsed_ms,
            timeout_secs: r.timeout_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AsyncJobsListResponse {
    pub object: String,
    pub data: Vec<AsyncJobDto>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsyncJobsQuery {
    pub thread_id: Option<String>,
    pub running_only: Option<bool>,
}

/// Liệt kê các tác vụ chạy nền (`async_exec`) của Assistant.
#[utoipa::path(
    get,
    path = "/admin/assistant/async-jobs",
    security(("BearerAuth" = [])),
    params(
        ("threadId" = Option<String>, Query, description = "Lọc theo thread_id"),
        ("runningOnly" = Option<bool>, Query, description = "Chỉ trả về tác vụ đang chạy")
    ),
    responses(
        (status = 200, description = "Danh sách tác vụ nền", body = AsyncJobsListResponse)
    )
)]
pub async fn admin_list_async_jobs(
    State(state): State<ApiAppState>,
    Query(q): Query<AsyncJobsQuery>,
) -> Response {
    let mgr = state.assistant.async_jobs();
    let filter = q.thread_id.as_deref();
    let jobs = if q.running_only.unwrap_or(false) {
        mgr.list_running(filter)
    } else {
        mgr.list(filter)
    };
    let data: Vec<AsyncJobDto> = jobs.into_iter().map(AsyncJobDto::from).collect();
    Json(AsyncJobsListResponse {
        object: "list".to_string(),
        data,
    })
    .into_response()
}

/// Gửi yêu cầu hủy một tác vụ nền (`async_exec`).
#[utoipa::path(
    post,
    path = "/admin/assistant/async-jobs/{job_id}/cancel",
    security(("BearerAuth" = [])),
    params(("job_id" = String, Path, description = "ID tác vụ nền")),
    responses(
        (status = 200, description = "Đã gửi yêu cầu hủy tác vụ nền", body = AsyncJobDto),
        (status = 404, description = "Không tìm thấy tác vụ nền", body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_cancel_async_job(
    State(state): State<ApiAppState>,
    Path(job_id): Path<String>,
) -> Response {
    match state.assistant.async_jobs().cancel(&job_id) {
        Ok(rec) => Json(AsyncJobDto::from(rec)).into_response(),
        Err(msg) => (
            StatusCode::NOT_FOUND,
            Json(OpenAiErrorEnvelope {
                error: OpenAiErrorBody {
                    message: msg,
                    error_type: "invalid_request_error".to_string(),
                    code: "async_job_not_found".to_string(),
                    retryable: false,
                },
            }),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_assistant::store::{AssistantStore, NewAssistantMessage};

    #[test]
    fn collects_safe_referenced_files_blocks_traversal_and_includes_threads() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-refs-{}", Uuid::new_v4()));
        let ws = tmp.join("ws");
        fs::create_dir_all(ws.join("src")).expect("mkdir src");
        fs::write(
            ws.join("src/main.rs"),
            "fn main() { println!(\"hello\"); }\n",
        )
        .expect("write");
        let outside = tmp.join("secret.txt");
        fs::write(&outside, "TOP_SECRET").expect("write outside");

        let hub_home = tmp.join("hub");
        fs::create_dir_all(&hub_home).expect("mkdir hub");
        let store = AssistantStore::open(&hub_home).expect("open store");
        store
            .upsert_thread(
                "assistant:other_1",
                "Thiết kế kiến trúc",
                "desktop",
                "gemini/auto",
                None,
            )
            .expect("upsert other");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:other_1",
                role: "user",
                source: "desktop",
                content: "Dùng SQLite WAL cho chat",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append user");
        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:other_1",
                role: "assistant",
                source: "desktop",
                content: "Đồng ý, WAL tối ưu đọc/ghi song song.",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: Some(500),
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append assistant");

        let (ctx_opt, atts) = collect_referenced_context(
            Some(&ws),
            Some(&store),
            "assistant:current",
            "Xem giúp @src/main.rs#L10-L25 và @../secret.txt:1-10",
            &[
                "../secret.txt:1-10".to_string(),
                "src/main.rs:5-12".to_string(),
                "src/main.rs:42".to_string(),
                "src/main.rs:42".to_string(),
            ],
            &[
                "assistant:current".to_string(),
                "assistant:other_1".to_string(),
                "assistant:other_1".to_string(),
            ],
            &[DesktopChatQuoteInputDto {
                message_id: Some(7),
                role: Some("assistant".to_string()),
                author_label: Some("Gemini".to_string()),
                text: "Đoạn trích kiểm thử".to_string(),
            }],
        );

        let ctx = ctx_opt.expect("context should be present");
        assert!(ctx.contains("src/main.rs"));
        assert!(ctx.contains("start_line=5"));
        assert!(ctx.contains("end_line=12"));
        assert!(ctx.contains("start_line=10"));
        assert!(ctx.contains("end_line=25"));
        assert!(ctx.contains("start_line=42"));
        assert!(ctx.contains("read_file"));
        assert!(
            !ctx.contains("fn main()"),
            "không được nhúng nội dung file khi mention @file"
        );
        assert!(!ctx.contains("TOP_SECRET"));
        assert!(ctx.contains("Thiết kế kiến trúc"));
        assert!(ctx.contains("Dùng SQLite WAL cho chat"));
        assert!(ctx.contains("WAL tối ưu đọc/ghi song song."));
        assert_eq!(atts.len(), 5);
        assert_eq!(atts[0].kind, "quote_ref");
        assert_eq!(atts[0].relative_path, "msg:7");
        assert_eq!(atts[0].caption.as_deref(), Some("Đoạn trích kiểm thử"));
        assert_eq!(atts[1].kind, "file_ref");
        assert_eq!(atts[1].relative_path, "src/main.rs:5-12");
        assert_eq!(atts[1].file_name, "main.rs");
        assert_eq!(atts[2].relative_path, "src/main.rs:42");
        assert_eq!(atts[3].relative_path, "src/main.rs:10-25");
        assert_eq!(atts[4].kind, "thread_ref");
        assert_eq!(atts[4].relative_path, "assistant:other_1");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_file_ref_line_range_suffixes_safely() {
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs#L12-L28"),
            ("src/main.rs", Some((12, 28)))
        );
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs#L28-12"),
            ("src/main.rs", Some((12, 28)))
        );
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs:12–28"),
            ("src/main.rs", Some((12, 28)))
        );
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs:L7"),
            ("src/main.rs", Some((7, 7)))
        );
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs#L9"),
            ("src/main.rs", Some((9, 9)))
        );
        assert_eq!(
            parse_file_ref_with_line_range(r"C:\repo\main.rs"),
            (r"C:\repo\main.rs", None)
        );
        assert_eq!(
            parse_file_ref_with_line_range(r"C:\repo\main.rs:10-20"),
            (r"C:\repo\main.rs", Some((10, 20)))
        );
        assert_eq!(
            parse_file_ref_with_line_range("src/main.rs:0"),
            ("src/main.rs:0", None)
        );
    }
}
