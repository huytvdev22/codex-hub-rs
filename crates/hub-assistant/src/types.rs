//! Các kiểu dữ liệu, cấu hình, sự kiện realtime và `ActiveTurnGuard` cho `hub-assistant`.

use crate::async_jobs::AsyncJobRecord;
use crate::mcp_runtime::{BuiltinToolProvider, McpConfigFingerprint, McpToolCatalog};
use crate::media_inbox::ChatAttachment;
use crate::store::AssistantMessageRecord;
use hub_core::{atomic_write_private_file, HubError, DEFAULT_MODEL_ID};
use hub_protocol::StepChecklistItem;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ASSISTANT_CONFIG_FILE: &str = "assistant.json";
pub const ASSISTANT_THREADS_FILE: &str = "assistant-threads.json";
pub const ASSISTANT_AUDIT_LOG: &str = "logs/assistant-audit.jsonl";
pub(crate) const MCP_CACHE_TTL: Duration = Duration::from_secs(180);

pub(crate) struct CachedMcpCatalog {
    pub(crate) fingerprint: McpConfigFingerprint,
    pub(crate) fetched_at: Instant,
    pub(crate) catalog: McpToolCatalog,
}

fn default_true() -> bool {
    true
}

/// Cấu hình Assistant cục bộ (`~/.codex-hub/assistant.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConfig {
    pub enabled: bool,
    pub default_model: String,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    pub persona_prompt: Option<String>,
    pub max_history_turns: usize,
    #[serde(default)]
    pub codex_mcp_enabled: bool,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
    #[serde(default = "default_true")]
    pub skills_enabled: bool,
    #[serde(default)]
    pub security_full_access: bool,
    #[serde(default = "default_true")]
    pub learning_tools_enabled: bool,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_model: DEFAULT_MODEL_ID.to_string(),
            default_reasoning_effort: None,
            persona_prompt: None,
            max_history_turns: 20,
            codex_mcp_enabled: false,
            memory_enabled: true,
            skills_enabled: true,
            security_full_access: false,
            learning_tools_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantThreadSummary {
    pub thread_id: String,
    pub title: String,
    #[serde(default = "default_thread_source")]
    pub source: String,
    pub last_model: String,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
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
    #[serde(default)]
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

fn default_thread_source() -> String {
    "api".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAuditEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub source: String,
    pub action: String,
    pub detail: String,
    pub ok: bool,
}

impl AssistantConfig {
    pub fn file_path(hub_home: &Path) -> PathBuf {
        hub_home.join(ASSISTANT_CONFIG_FILE)
    }

    pub fn load_or_default(hub_home: &Path) -> Result<Self, HubError> {
        let path = Self::file_path(hub_home);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("assistant.json không hợp lệ: {e}")))
    }

    pub fn save(&self, hub_home: &Path) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| HubError::Internal(format!("Serialize assistant.json lỗi: {e}")))?;
        atomic_write_private_file(&Self::file_path(hub_home), &bytes)
    }
}

/// Sự kiện tiến độ trực tiếp trong lúc Assistant thực thi vòng lặp công cụ.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantTurnEvent {
    ToolStart {
        step: usize,
        tool_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
    },
    ToolDone {
        step: usize,
        tool_name: String,
        ok: bool,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    FocusUpdated {
        text: String,
    },
    StepsUpdated {
        steps: Vec<StepChecklistItem>,
    },
    Attachment(ChatAttachment),
}

/// Tùy chọn chi tiết khi chạy lượt chat trợ lý (dùng cho `hub-telegram`, Desktop Chat & Cron).
#[derive(Default, Clone)]
pub struct AssistantChatOptions<'a> {
    pub turn_id: Option<String>,
    pub model_override: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    /// Mã chuyên gia (`agent_id` hoặc `@handle`) chỉ định trực tiếp cho lượt này.
    pub agent_id_override: Option<&'a str>,
    /// Độ sâu ủy quyền chéo qua `ask_agent` (`0` = luồng chính, `>= 1` = luồng con không gọi đệ quy).
    pub delegation_depth: u8,
    /// Chạy sub-turn tạm thời không ghi vào `assistant.db` và không chiếm `ActiveTurnGuard` của luồng chính.
    pub ephemeral_subturn: bool,
    pub extra_instructions: Option<&'a str>,
    /// Ngữ cảnh tham chiếu trực tiếp từ `@file` / `@conversation` (không lưu vào bong bóng user trong SQLite).
    pub referenced_context: Option<&'a str>,
    /// Ngữ cảnh kênh giao tiếp (ví dụ Telegram `chat_id`, `topic_id`, thư mục `inbox`/`memory`).
    pub channel_context: Option<&'a str>,
    /// Nguồn gọi (`"telegram"` | `"desktop"` | `"cron"` | `"api"`).
    pub source: Option<&'a str>,
    /// Danh sách ảnh đính kèm thật (ví dụ từ Telegram inbox / Desktop upload) để tải lên Web AI.
    pub images: Vec<hub_core::NormalizedImageAttachment>,
    /// Danh sách ảnh/tệp đính kèm của tin user để lưu kèm trong `assistant.db`.
    pub user_attachments: Vec<ChatAttachment>,
    /// Công cụ nội bộ gắn trực tiếp theo phiên (ưu tiên hơn và có thể shadow MCP bên ngoài).
    pub builtin_tools: Option<Arc<dyn BuiltinToolProvider>>,
    /// Kênh phát tiến độ từng bước tool call & attachment trực tiếp.
    pub progress_tx: Option<tokio::sync::mpsc::UnboundedSender<AssistantTurnEvent>>,
    /// Tắt quyền ghi vào bộ nhớ/skill (dùng cho phiên Cron chạy tự động).
    pub disable_memory_write: bool,
    /// Tắt toàn bộ built-in learning/cron tools (dùng cho test text-only thuần).
    pub disable_learning_tools: bool,
    /// Ghi đè quyền `exec_command` riêng cho lượt này (Cron truyền `Some(job.allow_exec)`).
    pub allow_exec_override: Option<bool>,
    /// Chat/Topic mặc định khi `cronjob_manage` tạo lịch mới từ Telegram.
    pub default_delivery_chat_id: Option<i64>,
    pub default_delivery_topic_id: Option<i64>,
    /// Ghi đè thư mục làm việc (`cwd`) cho lượt chat thuộc một Project cục bộ.
    pub workspace_override: Option<PathBuf>,
    /// Khi `true`, không ghi `prompt` vào DB dưới dạng bong bóng `role: "user"` và phát `userMessage: null`
    /// (dùng cho tác vụ nền / lịch tự động xử lý ngầm rồi chỉ gửi phản hồi của Assistant).
    pub silent_user_prompt: bool,
    /// Tiêu đề sạch khi tạo/cập nhật thread mới thay vì lấy nguyên `prompt` kích hoạt ngầm.
    pub thread_title_override: Option<&'a str>,
    /// Nhãn focus ban đầu để UI hiển thị ngay lý do đang xử lý ngầm.
    pub initial_focus: Option<&'a str>,
    /// Mục tiêu gốc được giữ xuyên suốt khi nối tiếp từ tác vụ nền (`async_job`).
    pub continuation_goal: Option<&'a str>,
    /// Checklist các bước của lượt gốc để callback `async_job` tiếp nối đúng tiến độ.
    pub continuation_steps: Option<Vec<StepChecklistItem>>,
    /// `turn_id` của lượt gốc đã sinh ra lô `async_exec`.
    pub origin_turn_id: Option<&'a str>,
    /// ID tin nhắn `assistant` của lượt gốc trong `assistant.db` (phục vụ gom UI).
    pub origin_message_id: Option<i64>,
    /// Danh sách `job_id` được gom trong lượt callback `async_job` này.
    pub async_job_ids: Vec<String>,
    /// Các tham chiếu output động Tầng B được nạp sẵn (vd từ job nền Fan-in).
    pub seed_saved_tool_outputs: Vec<crate::tool_output_store::SavedToolOutputRef>,
    /// Tín hiệu hủy sớm (ví dụ từ Telegram `/new` hoặc `/stop`) để ngắt cả trước khi vào `execute_turn`.
    pub cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
}

impl std::fmt::Debug for AssistantChatOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssistantChatOptions")
            .field("turn_id", &self.turn_id)
            .field("model_override", &self.model_override)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("extra_instructions", &self.extra_instructions)
            .field(
                "referenced_context_len",
                &self.referenced_context.map(str::len),
            )
            .field("channel_context", &self.channel_context)
            .field("source", &self.source)
            .field("images_len", &self.images.len())
            .field("disable_memory_write", &self.disable_memory_write)
            .field("disable_learning_tools", &self.disable_learning_tools)
            .field("allow_exec_override", &self.allow_exec_override)
            .field("silent_user_prompt", &self.silent_user_prompt)
            .field("has_continuation_goal", &self.continuation_goal.is_some())
            .field(
                "continuation_steps_len",
                &self.continuation_steps.as_ref().map(Vec::len),
            )
            .field("origin_turn_id", &self.origin_turn_id)
            .field("origin_message_id", &self.origin_message_id)
            .field("async_job_ids_len", &self.async_job_ids.len())
            .field(
                "seed_saved_tool_outputs_len",
                &self.seed_saved_tool_outputs.len(),
            )
            .field(
                "builtin_server",
                &self.builtin_tools.as_ref().map(|b| b.server_name()),
            )
            .field("has_cancel_rx", &self.cancel_rx.is_some())
            .finish()
    }
}

/// Bản tóm tắt một lời gọi tool để hiển thị trong Desktop Chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolExecutionRecord {
    pub step: usize,
    pub tool_name: String,
    pub ok: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_step_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Snapshot công cụ đang thực thi trong một lượt Assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningToolSnapshot {
    pub step: usize,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_step_index: Option<usize>,
}

/// Ảnh chụp trạng thái hiện tại của một lượt Assistant đang chạy (dùng cho đồng bộ realtime Telegram ↔ Desktop).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveAssistantTurnSnapshot {
    pub thread_id: String,
    pub turn_id: String,
    pub source: String,
    pub model: String,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default)]
    pub steps: Vec<StepChecklistItem>,
    #[serde(default)]
    pub tools: Vec<ToolExecutionRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_tool: Option<RunningToolSnapshot>,
    #[serde(default)]
    pub attachments: Vec<ChatAttachment>,
}

/// Sự kiện realtime phát cho mọi client (Desktop Chat SSE) bất kể lượt chạy xuất phát từ Telegram, Desktop hay Cron.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantRealtimeEvent {
    TurnStarted {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        source: String,
        model: String,
        #[serde(rename = "startedAtMs")]
        started_at_ms: u64,
        #[serde(rename = "userMessage", skip_serializing_if = "Option::is_none")]
        user_message: Option<AssistantMessageRecord>,
        #[serde(skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
    },
    FocusUpdated {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        text: String,
    },
    StepsUpdated {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        steps: Vec<StepChecklistItem>,
    },
    ToolStart {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        step: usize,
        #[serde(rename = "toolName")]
        tool_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(rename = "checklistStepIndex", skip_serializing_if = "Option::is_none")]
        checklist_step_index: Option<usize>,
    },
    ToolDone {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        record: ToolExecutionRecord,
    },
    AttachmentAdded {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        attachment: ChatAttachment,
    },
    TurnFinished {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        source: String,
        ok: bool,
        #[serde(default)]
        cancelled: bool,
        #[serde(rename = "assistantMessage", skip_serializing_if = "Option::is_none")]
        assistant_message: Option<AssistantMessageRecord>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    NotificationsUpdated {
        notifications: hub_core::NotificationConfig,
    },
    AsyncJobUpdated {
        job: AsyncJobRecord,
    },
    UiStateUpdated {
        #[serde(rename = "themeMode")]
        theme_mode: String,
        accent: String,
        surface: String,
        font: String,
        #[serde(rename = "fontScale")]
        font_scale: String,
        language: String,
        #[serde(rename = "sidebarOpen")]
        sidebar_open: bool,
        #[serde(rename = "sidebarWidth")]
        sidebar_width: u16,
    },
    AgentsUpdated {
        action: String,
        #[serde(rename = "agentId")]
        agent_id: String,
    },
}

/// RAII Guard bảo đảm `active_turns` luôn được dọn sạch và phát `TurnFinished` khi lượt kết thúc/lỗi/hủy.
pub(crate) struct ActiveTurnGuard {
    thread_id: String,
    turn_id: String,
    source: String,
    active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
    realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    finished: bool,
}

impl ActiveTurnGuard {
    pub(crate) fn noop(
        active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
        realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
    ) -> Self {
        Self {
            thread_id: String::new(),
            turn_id: String::new(),
            source: String::new(),
            active_turns,
            realtime_tx,
            finished: true,
        }
    }

    pub(crate) fn start(
        active_turns: Arc<std::sync::Mutex<HashMap<String, ActiveAssistantTurnSnapshot>>>,
        realtime_tx: tokio::sync::broadcast::Sender<AssistantRealtimeEvent>,
        snapshot: ActiveAssistantTurnSnapshot,
        user_message: Option<AssistantMessageRecord>,
    ) -> Self {
        let thread_id = snapshot.thread_id.clone();
        let turn_id = snapshot.turn_id.clone();
        let source = snapshot.source.clone();
        let model = snapshot.model.clone();
        let started_at_ms = snapshot.started_at_ms;
        let focus = snapshot.focus.clone();
        if let Ok(mut guard) = active_turns.lock() {
            guard.insert(thread_id.clone(), snapshot);
        }
        let _ = realtime_tx.send(AssistantRealtimeEvent::TurnStarted {
            thread_id: thread_id.clone(),
            turn_id: turn_id.clone(),
            source: source.clone(),
            model,
            started_at_ms,
            user_message,
            focus,
        });
        Self {
            thread_id,
            turn_id,
            source,
            active_turns,
            realtime_tx,
            finished: false,
        }
    }

    pub(crate) fn update_focus(&self, text: &str) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.focus = Some(text.to_string());
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::FocusUpdated {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            text: text.to_string(),
        });
    }

    pub(crate) fn update_steps(&self, steps: Vec<StepChecklistItem>) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.steps = steps.clone();
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::StepsUpdated {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            steps,
        });
    }

    pub(crate) fn tool_start(
        &self,
        step: usize,
        tool_name: &str,
        target: Option<String>,
        checklist_step_index: Option<usize>,
    ) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.running_tool = Some(RunningToolSnapshot {
                        step,
                        tool_name: tool_name.to_string(),
                        target: target.clone(),
                        checklist_step_index,
                    });
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::ToolStart {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            step,
            tool_name: tool_name.to_string(),
            target,
            checklist_step_index,
        });
    }

    pub(crate) fn tool_done(&self, record: ToolExecutionRecord) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    snap.running_tool = None;
                    snap.tools.push(record.clone());
                }
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::ToolDone {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            record,
        });
    }

    pub(crate) fn add_attachment(&self, attachment: ChatAttachment) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if let Some(snap) = guard.get_mut(&self.thread_id) {
                if snap.turn_id == self.turn_id {
                    crate::media_inbox::upsert_chat_attachment(
                        &mut snap.attachments,
                        attachment.clone(),
                    );
                }
            }
        }
        let _ = self
            .realtime_tx
            .send(AssistantRealtimeEvent::AttachmentAdded {
                thread_id: self.thread_id.clone(),
                turn_id: self.turn_id.clone(),
                attachment,
            });
    }

    pub(crate) fn finish_ok(mut self, assistant_message: Option<AssistantMessageRecord>) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: true,
            cancelled: false,
            assistant_message,
            error: None,
        });
    }

    pub(crate) fn finish_err(
        &mut self,
        error: String,
        cancelled: bool,
        assistant_message: Option<AssistantMessageRecord>,
    ) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: false,
            cancelled,
            assistant_message,
            error: Some(error),
        });
    }
}

impl Drop for ActiveTurnGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Ok(mut guard) = self.active_turns.lock() {
            if guard
                .get(&self.thread_id)
                .is_some_and(|s| s.turn_id == self.turn_id)
            {
                guard.remove(&self.thread_id);
            }
        }
        let _ = self.realtime_tx.send(AssistantRealtimeEvent::TurnFinished {
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            source: self.source.clone(),
            ok: false,
            cancelled: false,
            assistant_message: None,
            error: Some("Lượt xử lý đã kết thúc hoặc bị hủy.".to_string()),
        });
    }
}

/// Một lượt hỏi/đáp trong khung Side Question (phục vụ hỏi bồi multi-turn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestionTurn {
    pub role: String,
    pub content: String,
}

/// Tham số chạy câu hỏi bên lề (`Side Question`) — text-only, ephemeral, ưu tiên profile rảnh.
#[derive(Debug, Clone, Default)]
pub struct SideQuestionParams<'a> {
    pub turn_id: Option<String>,
    pub thread_id: Option<&'a str>,
    pub anchor_message_id: Option<i64>,
    pub selected_text: &'a str,
    pub question: &'a str,
    pub model_override: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub history: &'a [SideQuestionTurn],
}

/// Kết quả trả về của câu hỏi bên lề (`Side Question`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideQuestionResult {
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
}

/// Kết quả chi tiết của một lượt chat trợ lý kèm metadata hiệu năng.
#[derive(Debug, Clone)]
pub struct AssistantChatResult {
    pub turn_id: String,
    pub agent_id: String,
    pub content: String,
    pub model: String,
    pub reasoning_effort: String,
    pub worked_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub generation_ms: u64,
    pub extraction_source: String,
    pub user_message_id: Option<i64>,
    pub assistant_message_id: Option<i64>,
    pub tool_events: Vec<ToolExecutionRecord>,
    pub steps: Vec<StepChecklistItem>,
}
