//! Các cấu trúc dữ liệu chuẩn hóa (Canonical Boundary) giữa HTTP API, Prompt Compiler và Web Adapters.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Số ảnh tối đa mặc định mỗi lượt gửi sang web provider.
pub const DEFAULT_MAX_INPUT_IMAGES: usize = 3;

/// Định danh đầy đủ của công cụ, giữ cả namespace và short name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedToolIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    pub qualified_name: String,
}

/// Công cụ function chuẩn kèm raw JSON Schema để hậu kiểm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedFunctionTool {
    pub identity: NormalizedToolIdentity,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    #[serde(default)]
    pub is_tool_search: bool,
    pub raw_parameters: Value,
}

/// Công cụ tùy chỉnh (ví dụ `apply_patch` dạng freeform).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedCustomTool {
    pub identity: NormalizedToolIdentity,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<Value>,
}

/// Union cho mọi công cụ trong request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NormalizedTool {
    Function(NormalizedFunctionTool),
    Custom(NormalizedCustomTool),
}

impl NormalizedTool {
    pub fn identity(&self) -> &NormalizedToolIdentity {
        match self {
            NormalizedTool::Function(f) => &f.identity,
            NormalizedTool::Custom(c) => &c.identity,
        }
    }

    pub fn description(&self) -> &str {
        match self {
            NormalizedTool::Function(f) => &f.description,
            NormalizedTool::Custom(c) => &c.description,
        }
    }
}

/// Loại tool result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolResultKind {
    #[default]
    Function,
    Custom,
}

/// Kết quả thực thi tool ở cuối turn (`trailing_tool_results`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedToolResult {
    pub call_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Tóm tắt ngắn câu lệnh/đường dẫn mục tiêu từ `tool_call` tương ứng để tránh nhầm khi batch nhiều lệnh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_summary: Option<String>,
    pub kind: ToolResultKind,
    pub output: String,
}

/// Vai trò trong lịch sử hội thoại đã chuẩn hóa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NormalizedTurnRole {
    User,
    Assistant,
    Developer,
    Tool,
}

/// Một lượt trong lịch sử hội thoại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedTurn {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub role: NormalizedTurnRole,
    pub content: String,
    #[serde(default)]
    pub is_user_text: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

/// Chính sách thực thi tool từ client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedExecutionPolicy {
    pub parallel_tool_calls: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
}

impl Default for NormalizedExecutionPolicy {
    fn default() -> Self {
        Self {
            parallel_tool_calls: true,
            tool_choice: None,
        }
    }
}

/// Ảnh đính kèm giữ trong bộ nhớ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedImageAttachment {
    pub name: String,
    pub mime_type: String,
    pub data_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Tệp văn bản đính kèm in-memory (ví dụ `conversation-history.txt` khi Branch chat mới quá dài).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedDocumentAttachment {
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_chars: Option<usize>,
}

/// Chế độ sandbox trích xuất từ `<permissions instructions>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NormalizedSandboxMode {
    DangerFullAccess,
    WorkspaceWrite,
    ReadOnly,
}

/// Cơ chế phê duyệt lệnh thực tế đang có hiệu lực.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalizedApprovalMechanism {
    Never,
    EscalateUser,
    EscalateAutoReview,
    GranularRequestPermissions,
    GranularBlocked,
}

/// Ngữ cảnh quyền hạn & phê duyệt được rút trích từ Codex request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedPermissionContext {
    pub sandbox_mode: NormalizedSandboxMode,
    pub approval_mechanism: NormalizedApprovalMechanism,
    #[serde(default)]
    pub protected_read_only_subpaths: Vec<String>,
    #[serde(default)]
    pub has_request_permissions_tool: bool,
}

/// Chế độ cộng tác của phiên Codex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CollaborationMode {
    #[default]
    Default,
    Plan,
}

/// Metadata skill do Codex CLI / Desktop gửi lên trong `<skills_instructions>...</skills_instructions>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedHostSkill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub short_path: String,
    #[serde(default)]
    pub absolute_path: String,
    /// `"workspace"` | `"user"` | `"system"` | `"unknown"`.
    #[serde(default)]
    pub source: String,
}

/// Skill được người dùng kích hoạt trực tiếp qua `/skill` hoặc `$skill` trong payload Codex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedSelectedSkill {
    pub name: String,
    #[serde(default)]
    pub path: String,
    pub body: String,
}

/// Ranh giới chuẩn hóa duy nhất đưa vào Prompt Compiler và Adapters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedCodexRequest {
    pub model: String,
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub system_instructions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_context: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_context: Option<NormalizedPermissionContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_cwd: Option<String>,
    #[serde(default)]
    pub developer_instructions: Vec<String>,
    #[serde(default)]
    pub prior_history: Vec<NormalizedTurn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_user_instruction: Option<String>,
    #[serde(default)]
    pub trailing_tool_results: Vec<NormalizedToolResult>,
    #[serde(default)]
    pub tools: Vec<NormalizedTool>,
    #[serde(default)]
    pub deferred_namespaces: Vec<String>,
    #[serde(default)]
    pub execution_policy: NormalizedExecutionPolicy,
    #[serde(default)]
    pub collaboration_mode: CollaborationMode,
    #[serde(default)]
    pub images: Vec<NormalizedImageAttachment>,
    #[serde(default)]
    pub structured_json_output: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_json_schema_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structured_json_schema_properties: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_json_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_json_strict: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_skills: Vec<NormalizedHostSkill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_skills: Vec<NormalizedSelectedSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_anchor: Option<String>,
    /// Khối chỉ mục đồ thị & bộ nhớ sâu gọn nhẹ cho Micro-Handoff 2 tầng (luồng Assistant).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_context_summary: Option<String>,
}
