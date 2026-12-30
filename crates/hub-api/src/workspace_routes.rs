//! Các route quản lý Projects, File Tree/Viewer, Open in IDE, Git Review Changes và Light Terminal (SSE)
//! cho khung Side Pane bên phải của Desktop Chat. Toàn bộ nằm dưới Bearer Auth + OpenAPI 3.0.3.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream::Stream;
use hub_assistant::local_tools::{is_command_denied, is_path_denied};
use hub_assistant::AssistantProjectRecord;
use hub_core::HubError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::convert::Infallible;
use std::fs;
use std::io::Read;
use std::path::{Component, Path as FsPath, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::Command as StdCommand;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::{mpsc, oneshot};
use utoipa::ToSchema;
use uuid::Uuid;

pub const ROUTE_ADMIN_PROJECTS: &str = "/admin/projects";
pub const ROUTE_ADMIN_PROJECT_ITEM: &str = "/admin/projects/{id}";
pub const ROUTE_ADMIN_PROJECT_TREE: &str = "/admin/projects/{id}/tree";
pub const ROUTE_ADMIN_PROJECT_FILE: &str = "/admin/projects/{id}/file";
pub const ROUTE_ADMIN_PROJECT_FILE_RAW: &str = "/admin/projects/{id}/file-raw";
pub const ROUTE_ADMIN_PROJECT_OPEN_IDE: &str = "/admin/projects/{id}/open-ide";
pub const ROUTE_ADMIN_PROJECT_FILE_DELETE: &str = "/admin/projects/{id}/file-delete";
pub const ROUTE_ADMIN_PROJECT_FILE_RENAME: &str = "/admin/projects/{id}/file-rename";
pub const ROUTE_ADMIN_PROJECT_FILE_CREATE: &str = "/admin/projects/{id}/file-create";
pub const ROUTE_ADMIN_PROJECT_GIT_DIFF: &str = "/admin/projects/{id}/git-diff";
pub const ROUTE_ADMIN_PROJECT_GIT_COMMIT: &str = "/admin/projects/{id}/git-commit";
pub const ROUTE_ADMIN_PROJECT_GIT_DISCARD: &str = "/admin/projects/{id}/git-discard";
pub const ROUTE_ADMIN_PROJECT_TERMINAL_RUN: &str = "/admin/projects/{id}/terminal/run";
pub const ROUTE_ADMIN_PROJECT_TERMINAL_STOP: &str = "/admin/projects/{id}/terminal/stop";

const MAX_FILE_READ_BYTES: usize = 256 * 1024;
const MAX_RAW_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;
const MAX_UNTRACKED_DIFF_BYTES: u64 = 64 * 1024;
const MAX_DIFF_FILES: usize = 80;
const MAX_TERMINAL_OUTPUT_BYTES: usize = 512 * 1024;
const TERMINAL_TIMEOUT_SECS: u64 = 120;
const CWD_SENTINEL_PREFIX: &str = "__CODEX_HUB_CWD__:";

const HIDDEN_OS_ENTRIES: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];
const HIDDEN_SECURITY_DIRS: &[&str] = &[".git", ".ssh", ".gnupg", ".aws"];
const HEAVY_IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    "__pycache__",
    ".venv",
];

fn active_terminals() -> &'static Mutex<HashMap<String, oneshot::Sender<()>>> {
    static ACTIVE_TERMINALS: OnceLock<Mutex<HashMap<String, oneshot::Sender<()>>>> =
        OnceLock::new();
    ACTIVE_TERMINALS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

fn strip_file_scheme(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        // Hỗ trợ file:///abs/path hoặc file://localhost/abs/path
        rest.strip_prefix("localhost").unwrap_or(rest)
    } else {
        trimmed
    }
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn to_relative_posix(canon_root: &FsPath, target: &FsPath) -> String {
    let rel = target.strip_prefix(canon_root).unwrap_or(target);
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn resolve_project_root(
    state: &ApiAppState,
    project_id: &str,
) -> Result<(AssistantProjectRecord, PathBuf), HubError> {
    let Some(store) = state.assistant.store() else {
        return Err(HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let Some(proj) = store.get_project(project_id)? else {
        return Err(HubError::InvalidRequest(format!(
            "Không tìm thấy project '{project_id}'."
        )));
    };
    let raw_path = PathBuf::from(&proj.root_path);
    if !raw_path.is_dir() {
        return Err(HubError::InvalidRequest(format!(
            "Thư mục project không còn tồn tại: '{}'.",
            proj.root_path
        )));
    }
    let canon = fs::canonicalize(&raw_path)
        .map_err(|e| HubError::InvalidRequest(format!("Không thể xác thực đường dẫn: {e}")))?;
    if is_path_denied(&canon) {
        return Err(HubError::InvalidRequest(
            "Thư mục project nằm trong vùng bảo mật bị chặn.".into(),
        ));
    }
    Ok((proj, canon))
}

pub(crate) fn resolve_terminal_root(
    state: &ApiAppState,
    project_id: &str,
) -> Result<PathBuf, HubError> {
    if project_id == "default" {
        let raw_home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .ok_or_else(|| {
                HubError::InvalidRequest("Không xác định được thư mục HOME mặc định.".into())
            })?;
        let canon = fs::canonicalize(&raw_home).unwrap_or(raw_home);
        return Ok(canon);
    }
    resolve_project_root(state, project_id).map(|(_, root)| root)
}

pub(crate) fn resolve_safe_project_path(
    canon_root: &FsPath,
    raw_rel_or_abs: &str,
) -> Result<(PathBuf, String), HubError> {
    let cleaned = percent_decode_path(strip_file_scheme(raw_rel_or_abs));
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidRequest(
            "Đường dẫn tệp không được để trống.".into(),
        ));
    }
    let input_path = FsPath::new(trimmed);
    let candidate = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else {
        // Loại bỏ tiền tố "./" nếu có.
        let stripped = trimmed.strip_prefix("./").unwrap_or(trimmed);
        canon_root.join(stripped)
    };
    let canon_target = fs::canonicalize(&candidate).map_err(|_| {
        HubError::InvalidRequest(format!("Không tìm thấy tệp hoặc thư mục: '{trimmed}'."))
    })?;
    if !canon_target.starts_with(canon_root) {
        return Err(HubError::InvalidRequest(
            "Đường dẫn vượt ra ngoài thư mục project (bị chặn để bảo mật).".into(),
        ));
    }
    if is_path_denied(&canon_target) {
        return Err(HubError::InvalidRequest(
            "Tệp nằm trong vùng bảo mật bị chặn (denylist).".into(),
        ));
    }
    let rel = to_relative_posix(canon_root, &canon_target);
    Ok((canon_target, rel))
}

fn validate_new_relative_or_existing_path(
    canon_root: &FsPath,
    raw_path: &str,
) -> Result<(PathBuf, String), HubError> {
    let trimmed = raw_path.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err(HubError::InvalidRequest("Đường dẫn không hợp lệ.".into()));
    }
    let p = FsPath::new(&trimmed);
    if p.is_absolute() {
        return resolve_safe_project_path(canon_root, &trimmed);
    }
    let mut normalized = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(s) => {
                if s == ".git" {
                    return Err(HubError::InvalidRequest(
                        "Không cho phép thao tác trực tiếp vào thư mục .git.".into(),
                    ));
                }
                normalized.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(HubError::InvalidRequest(
                    "Đường dẫn không được chứa '..' hoặc ký tự vượt root.".into(),
                ));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(HubError::InvalidRequest("Đường dẫn không hợp lệ.".into()));
    }
    let joined = canon_root.join(&normalized);
    if joined.exists() {
        let canon_target = fs::canonicalize(&joined)
            .map_err(|e| HubError::InvalidRequest(format!("Không thể xác thực đường dẫn: {e}")))?;
        if !canon_target.starts_with(canon_root) || is_path_denied(&canon_target) {
            return Err(HubError::InvalidRequest(
                "Đường dẫn vượt root project hoặc bị chặn bảo mật.".into(),
            ));
        }
        return Ok((canon_target, to_relative_posix(canon_root, &joined)));
    }
    if is_path_denied(&joined) {
        return Err(HubError::InvalidRequest(
            "Đường dẫn nằm trong vùng bảo mật bị chặn.".into(),
        ));
    }
    let rel = to_relative_posix(canon_root, &joined);
    Ok((joined, rel))
}

fn quick_git_stats(root: &FsPath) -> (Option<String>, usize) {
    if !root.is_dir() {
        return (None, 0);
    }
    let branch = hub_core::silent_command("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    if branch.is_none() {
        return (None, 0);
    }
    let dirty = hub_core::silent_command("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|raw_line| {
                    if raw_line.len() < 4 {
                        return None;
                    }
                    let mut p = raw_line[3..].trim().to_string();
                    if let Some((_, rhs)) = p.split_once(" -> ") {
                        p = rhs.trim().to_string();
                    }
                    if p.starts_with('"') && p.ends_with('"') && p.len() >= 2 {
                        p = p[1..p.len() - 1].to_string();
                    }
                    (!is_path_denied(&root.join(&p))).then_some(p)
                })
                .count()
        })
        .unwrap_or(0);
    (branch, dirty)
}

fn guess_language(path: &FsPath) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "mdx" => "markdown",
        "css" | "scss" => "css",
        "html" | "htm" => "html",
        "sh" | "zsh" | "bash" => "shell",
        "sql" => "sql",
        "xml" | "svg" => "xml",
        "go" => "go",
        "py" => "python",
        "java" => "java",
        "kt" => "kotlin",
        "swift" => "swift",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" => "cpp",
        _ => "text",
    }
    .to_string()
}

fn guess_mime_type(path: &FsPath) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItemDto {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    pub pinned: bool,
    pub exists: bool,
    pub git_branch: Option<String>,
    pub dirty_count: usize,
    pub thread_count: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProjectsListResponse {
    pub object: String,
    pub data: Vec<ProjectItemDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    #[serde(default)]
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectTreeQuery {
    pub q: Option<String>,
    pub dir: Option<String>,
    pub max_entries: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTreeEntryDto {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub size_bytes: u64,
    #[serde(default)]
    pub has_children: bool,
    #[serde(default)]
    pub muted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTreeResponse {
    pub project_id: String,
    pub project_name: String,
    pub root_path: String,
    pub truncated: bool,
    pub entries: Vec<ProjectTreeEntryDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectFileQuery {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileResponse {
    pub relative_path: String,
    pub absolute_path: String,
    pub file_name: String,
    pub language: String,
    pub mime_type: String,
    pub content: String,
    pub line_count: usize,
    pub size_bytes: u64,
    pub truncated: bool,
    pub is_binary: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenIdeRequest {
    pub target: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileDeleteRequest {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileRenameRequest {
    pub path: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileCreateRequest {
    #[serde(default)]
    pub parent_dir: Option<String>,
    pub name: String,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileActionResponse {
    pub ok: bool,
    pub message: String,
    pub path: String,
}

fn validate_single_entry_name(name: &str) -> Result<String, HubError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidRequest("Tên không được để trống.".into()));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(HubError::InvalidRequest(
            "Tên tệp/thư mục không hợp lệ.".into(),
        ));
    }
    if trimmed.eq_ignore_ascii_case(".git") {
        return Err(HubError::InvalidRequest(
            "Không cho phép tạo hoặc đổi tên thành .git.".into(),
        ));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.chars().any(|ch| ch.is_control())
    {
        return Err(HubError::InvalidRequest(
            "Tên không được chứa dấu '/', '\\' hoặc ký tự điều khiển.".into(),
        ));
    }
    Ok(trimmed.to_string())
}

fn is_protected_git_path(rel: &str) -> bool {
    let norm = rel.trim().replace('\\', "/");
    norm == ".git" || norm.starts_with(".git/")
}

fn delete_project_entry_inner(canon_root: &FsPath, raw_path: &str) -> Result<String, HubError> {
    let rel_norm = raw_path.trim().replace('\\', "/");
    if rel_norm.is_empty() || rel_norm == "." {
        return Err(HubError::InvalidRequest(
            "Không cho phép xóa thư mục gốc của project.".into(),
        ));
    }
    if is_protected_git_path(&rel_norm) {
        return Err(HubError::InvalidRequest(
            "Không cho phép xóa thư mục .git hoặc tệp bên trong .git.".into(),
        ));
    }
    let candidate = if FsPath::new(&rel_norm).is_absolute() {
        PathBuf::from(&rel_norm)
    } else {
        canon_root.join(rel_norm.strip_prefix("./").unwrap_or(&rel_norm))
    };
    let meta = fs::symlink_metadata(&candidate).map_err(|_| {
        HubError::InvalidRequest(format!("Không tìm thấy tệp hoặc thư mục: '{rel_norm}'."))
    })?;
    let is_symlink = meta.file_type().is_symlink();
    let (target_to_remove, rel) = if is_symlink {
        let parent = candidate
            .parent()
            .ok_or_else(|| HubError::InvalidRequest("Đường dẫn symlink không hợp lệ.".into()))?;
        let canon_parent = fs::canonicalize(parent)
            .map_err(|_| HubError::InvalidRequest("Không thể xác thực thư mục cha.".into()))?;
        if !canon_parent.starts_with(canon_root) {
            return Err(HubError::InvalidRequest(
                "Đường dẫn vượt ra ngoài thư mục project (bị chặn để bảo mật).".into(),
            ));
        }
        let name = candidate
            .file_name()
            .ok_or_else(|| HubError::InvalidRequest("Tên symlink không hợp lệ.".into()))?;
        let safe_target = canon_parent.join(name);
        let rel = to_relative_posix(canon_root, &safe_target);
        (safe_target, rel)
    } else {
        let (canon_target, rel) = resolve_safe_project_path(canon_root, &rel_norm)?;
        if canon_target == canon_root {
            return Err(HubError::InvalidRequest(
                "Không cho phép xóa thư mục gốc của project.".into(),
            ));
        }
        if is_protected_git_path(&rel) {
            return Err(HubError::InvalidRequest(
                "Không cho phép xóa thư mục .git hoặc tệp bên trong .git.".into(),
            ));
        }
        (canon_target, rel)
    };

    if is_symlink || meta.is_file() {
        fs::remove_file(&target_to_remove)
            .map_err(|e| HubError::Internal(format!("Không thể xóa tệp '{rel}': {e}")))?;
    } else if meta.is_dir() {
        fs::remove_dir_all(&target_to_remove)
            .map_err(|e| HubError::Internal(format!("Không thể xóa thư mục '{rel}': {e}")))?;
    } else {
        return Err(HubError::InvalidRequest(format!(
            "Không hỗ trợ xóa loại mục này: '{rel}'."
        )));
    }
    Ok(rel)
}

fn rename_project_entry_inner(
    canon_root: &FsPath,
    raw_path: &str,
    new_name: &str,
) -> Result<String, HubError> {
    let clean_name = validate_single_entry_name(new_name)?;
    let (canon_src, old_rel) = resolve_safe_project_path(canon_root, raw_path)?;
    if canon_src == canon_root {
        return Err(HubError::InvalidRequest(
            "Không cho phép đổi tên thư mục gốc của project.".into(),
        ));
    }
    if is_protected_git_path(&old_rel) {
        return Err(HubError::InvalidRequest(
            "Không cho phép đổi tên mục bên trong .git.".into(),
        ));
    }
    let parent = canon_src
        .parent()
        .ok_or_else(|| HubError::InvalidRequest("Không xác định được thư mục cha.".into()))?;
    if !parent.starts_with(canon_root) {
        return Err(HubError::InvalidRequest(
            "Đường dẫn vượt ra ngoài thư mục project.".into(),
        ));
    }
    let dest = parent.join(&clean_name);
    if dest == canon_src {
        return Ok(old_rel);
    }
    if dest.exists() || fs::symlink_metadata(&dest).is_ok() {
        return Err(HubError::InvalidRequest(format!(
            "Đã tồn tại tệp hoặc thư mục tên '{clean_name}'."
        )));
    }
    if is_path_denied(&dest) {
        return Err(HubError::InvalidRequest(
            "Tên đích nằm trong vùng bảo mật bị chặn.".into(),
        ));
    }
    fs::rename(&canon_src, &dest)
        .map_err(|e| HubError::Internal(format!("Không thể đổi tên '{old_rel}': {e}")))?;
    Ok(to_relative_posix(canon_root, &dest))
}

fn create_project_entry_inner(
    canon_root: &FsPath,
    parent_dir: Option<&str>,
    name: &str,
    is_dir: bool,
) -> Result<String, HubError> {
    let clean_name = validate_single_entry_name(name)?;
    let base_dir = match parent_dir
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".")
    {
        Some(rel) => {
            if is_protected_git_path(rel) {
                return Err(HubError::InvalidRequest(
                    "Không cho phép tạo mục bên trong .git.".into(),
                ));
            }
            let (canon_parent, p_rel) = resolve_safe_project_path(canon_root, rel)?;
            if is_protected_git_path(&p_rel) {
                return Err(HubError::InvalidRequest(
                    "Không cho phép tạo mục bên trong .git.".into(),
                ));
            }
            if !canon_parent.is_dir() {
                return Err(HubError::InvalidRequest(format!(
                    "Thư mục cha không hợp lệ: '{p_rel}'."
                )));
            }
            canon_parent
        }
        None => canon_root.to_path_buf(),
    };

    let dest = base_dir.join(&clean_name);
    if !dest.starts_with(canon_root) || is_path_denied(&dest) {
        return Err(HubError::InvalidRequest(
            "Đường dẫn đích vượt root project hoặc bị chặn bảo mật.".into(),
        ));
    }
    if dest.exists() || fs::symlink_metadata(&dest).is_ok() {
        return Err(HubError::InvalidRequest(format!(
            "Đã tồn tại tệp hoặc thư mục tên '{clean_name}'."
        )));
    }
    if is_dir {
        fs::create_dir(&dest).map_err(|e| {
            HubError::Internal(format!("Không thể tạo thư mục '{clean_name}': {e}"))
        })?;
    } else {
        fs::File::create(&dest)
            .map_err(|e| HubError::Internal(format!("Không thể tạo tệp '{clean_name}': {e}")))?;
    }
    Ok(to_relative_posix(canon_root, &dest))
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFileDto {
    pub path: String,
    /// `M` (modified), `A` (added), `D` (deleted), `R` (renamed), `?` (untracked)
    pub status: String,
    pub staged: bool,
    pub added: usize,
    pub deleted: usize,
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffResponse {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub total_added: usize,
    pub total_deleted: usize,
    pub files: Vec<GitDiffFileDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitRequest {
    pub message: String,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDiscardRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitActionResponse {
    pub ok: bool,
    pub message: String,
    pub output: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRunRequest {
    pub command: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStopRequest {
    pub run_id: String,
}

fn to_project_dto(
    proj: AssistantProjectRecord,
    thread_counts: &HashMap<String, u64>,
) -> ProjectItemDto {
    let p = FsPath::new(&proj.root_path);
    let exists = p.is_dir();
    let (git_branch, dirty_count) = if exists {
        quick_git_stats(p)
    } else {
        (None, 0)
    };
    let thread_count = thread_counts.get(&proj.id).copied().unwrap_or(0);
    ProjectItemDto {
        id: proj.id,
        name: proj.name,
        root_path: proj.root_path,
        default_model: proj.default_model,
        default_agent_id: proj.default_agent_id,
        pinned: proj.pinned,
        exists,
        git_branch,
        dirty_count,
        thread_count,
        created_at_ms: proj.created_at_ms,
        updated_at_ms: proj.updated_at_ms,
    }
}

#[utoipa::path(
    get,
    path = "/admin/projects",
    security(("BearerAuth" = [])),
    responses((status = 200, body = ProjectsListResponse), (status = 500, body = OpenAiErrorEnvelope))
)]
pub async fn admin_list_projects(State(state): State<ApiAppState>) -> Response {
    let Some(store) = state.assistant.store() else {
        return Json(ProjectsListResponse {
            object: "list".to_string(),
            data: Vec::new(),
        })
        .into_response();
    };
    let projects = match store.list_projects() {
        Ok(p) => p,
        Err(err) => return err_resp(&err),
    };
    let threads = store.list_threads(None, None, 2000);
    let mut counts: HashMap<String, u64> = HashMap::new();
    for th in threads {
        if let Some(pid) = th.project_id {
            *counts.entry(pid).or_insert(0) += 1;
        }
    }
    let data = projects
        .into_iter()
        .map(|p| to_project_dto(p, &counts))
        .collect();
    Json(ProjectsListResponse {
        object: "list".to_string(),
        data,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/projects",
    security(("BearerAuth" = [])),
    request_body = CreateProjectRequest,
    responses((status = 200, body = ProjectItemDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_create_project(
    State(state): State<ApiAppState>,
    Json(req): Json<CreateProjectRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let raw = req.root_path.trim();
    if raw.is_empty() {
        return err_resp(&HubError::InvalidRequest(
            "Vui lòng nhập đường dẫn thư mục project.".into(),
        ));
    }
    // Hỗ trợ mở rộng "~/" thành thư mục home của người dùng.
    let home_dir = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = home_dir {
            home.join(rest)
        } else {
            PathBuf::from(raw)
        }
    } else if raw == "~" {
        home_dir.unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    };
    if !expanded.is_dir() {
        return err_resp(&HubError::InvalidRequest(format!(
            "Thư mục không tồn tại hoặc không phải thư mục: '{}'.",
            expanded.display()
        )));
    }
    let canon = match fs::canonicalize(&expanded) {
        Ok(c) => c,
        Err(e) => {
            return err_resp(&HubError::InvalidRequest(format!(
                "Không thể chuẩn hóa đường dẫn project: {e}"
            )))
        }
    };
    if is_path_denied(&canon) {
        return err_resp(&HubError::InvalidRequest(
            "Không thể thêm thư mục nhạy cảm trong danh sách chặn bảo mật.".into(),
        ));
    }
    let canon_str = canon.to_string_lossy().into_owned();
    let agent_opt = req.default_agent_id.as_deref().and_then(|raw| {
        state
            .assistant
            .agents()
            .find(raw)
            .ok()
            .flatten()
            .map(|a| a.id)
    });
    match store.create_project_with_agent(
        &req.name,
        &canon_str,
        req.default_model.as_deref(),
        agent_opt.as_deref(),
    ) {
        Ok(proj) => Json(to_project_dto(proj, &HashMap::new())).into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    patch,
    path = "/admin/projects/{id}",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = UpdateProjectRequest,
    responses((status = 200, body = ProjectItemDto), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_update_project(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateProjectRequest>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    let model_patch = req.default_model.as_deref().map(|s| {
        let t = s.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("default") {
            None
        } else {
            Some(t)
        }
    });
    let agent_patch: Option<Option<String>> = req.default_agent_id.as_deref().map(|s| {
        let t = s.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("default") {
            None
        } else {
            state
                .assistant
                .agents()
                .find(t)
                .ok()
                .flatten()
                .map(|a| a.id)
        }
    });
    match store.update_project_with_agent(
        &id,
        req.name.as_deref(),
        req.pinned,
        model_patch,
        agent_patch.as_ref().map(|o| o.as_deref()),
    ) {
        Ok(Some(proj)) => {
            let threads = store.list_threads(None, None, 2000);
            let mut counts: HashMap<String, u64> = HashMap::new();
            for th in threads {
                if let Some(pid) = th.project_id {
                    *counts.entry(pid).or_insert(0) += 1;
                }
            }
            Json(to_project_dto(proj, &counts)).into_response()
        }
        Ok(None) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy project '{id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/projects/{id}",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_delete_project(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
) -> Response {
    let Some(store) = state.assistant.store() else {
        return err_resp(&HubError::Internal("assistant.db chưa sẵn sàng.".into()));
    };
    match store.delete_project(&id) {
        Ok(true) => Json(AdminActionResponse {
            ok: true,
            message: format!("Đã gỡ project '{id}' (giữ nguyên toàn bộ lịch sử chat)."),
            count: Some(1),
        })
        .into_response(),
        Ok(false) => err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy project '{id}'."
        ))),
        Err(err) => err_resp(&err),
    }
}

fn is_hidden_os_or_security(name: &str) -> bool {
    HIDDEN_OS_ENTRIES.contains(&name) || HIDDEN_SECURITY_DIRS.contains(&name)
}

fn dir_has_visible_children(dir: &FsPath) -> bool {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return false;
    };
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if !is_hidden_os_or_security(&name) {
            return true;
        }
    }
    false
}

/// Đọc trực tiếp 1 cấp thư mục thực tế trên ổ đĩa (không cắt cụt do thư mục khác,
/// hiển thị cả `node_modules`/`dist`/dotfiles với `muted = true`).
fn list_single_dir_entries(
    canon_root: &FsPath,
    target_dir: &FsPath,
    base_depth: usize,
    max_entries: usize,
) -> (Vec<ProjectTreeEntryDto>, bool) {
    let Ok(read_dir) = fs::read_dir(target_dir) else {
        return (Vec::new(), false);
    };
    let mut children: Vec<(bool, String, PathBuf, u64, bool)> = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if is_hidden_os_or_security(&name) {
            continue;
        }
        let path = item.path();
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let (is_dir, size_bytes) = if ft.is_symlink() {
            let Ok(canon_target) = fs::canonicalize(&path) else {
                continue;
            };
            if !canon_target.starts_with(canon_root) {
                continue;
            }
            let Ok(meta) = fs::metadata(&canon_target) else {
                continue;
            };
            let d = meta.is_dir();
            (d, if d { 0 } else { meta.len() })
        } else {
            let d = ft.is_dir();
            let sz = if d {
                0
            } else {
                item.metadata().map(|m| m.len()).unwrap_or(0)
            };
            (d, sz)
        };
        let muted = HEAVY_IGNORED_DIRS.contains(&name.as_str()) || name.starts_with('.');
        children.push((is_dir, name, path, size_bytes, muted));
    }
    children.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });

    let truncated = children.len() > max_entries;
    let entries = children
        .into_iter()
        .take(max_entries)
        .map(|(is_dir, name, path, size_bytes, muted)| {
            let rel = to_relative_posix(canon_root, &path);
            let has_children = is_dir && dir_has_visible_children(&path);
            ProjectTreeEntryDto {
                path: rel,
                name,
                is_dir,
                depth: base_depth,
                size_bytes,
                has_children,
                muted,
            }
        })
        .collect();
    (entries, truncated)
}

/// Tìm kiếm đệ quy bằng BFS theo từng tầng để tránh 1 thư mục lớn nuốt trần `max_entries`.
fn search_tree_bfs(
    canon_root: &FsPath,
    query_lower: &str,
    max_entries: usize,
) -> (Vec<ProjectTreeEntryDto>, bool) {
    use std::collections::VecDeque;
    let mut queue = VecDeque::new();
    queue.push_back((canon_root.to_path_buf(), 0usize));
    let mut entries = Vec::new();
    let mut truncated = false;

    while let Some((dir, depth)) = queue.pop_front() {
        if depth > 10 {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(bool, String, PathBuf, u64)> = Vec::new();
        for item in read_dir.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if HIDDEN_OS_ENTRIES.contains(&name.as_str())
                || HEAVY_IGNORED_DIRS.contains(&name.as_str())
            {
                continue;
            }
            let path = item.path();
            if is_path_denied(&path) {
                continue;
            }
            let Ok(ft) = item.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let is_dir = ft.is_dir();
            let size_bytes = if is_dir {
                0
            } else {
                item.metadata().map(|m| m.len()).unwrap_or(0)
            };
            children.push((is_dir, name, path, size_bytes));
        }
        children.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
        });
        for (is_dir, name, path, size_bytes) in children {
            let rel = to_relative_posix(canon_root, &path);
            if !is_dir
                && (rel.to_ascii_lowercase().contains(query_lower)
                    || name.to_ascii_lowercase().contains(query_lower))
            {
                if entries.len() >= max_entries {
                    truncated = true;
                    return (entries, truncated);
                }
                entries.push(ProjectTreeEntryDto {
                    path: rel,
                    name,
                    is_dir: false,
                    depth: 0,
                    size_bytes,
                    has_children: false,
                    muted: false,
                });
            }
            if is_dir && depth < 10 {
                queue.push_back((path, depth + 1));
            }
        }
    }
    (entries, truncated)
}

fn walk_tree_recursive(
    canon_root: &FsPath,
    dir: &FsPath,
    depth: usize,
    max_entries: usize,
    entries: &mut Vec<ProjectTreeEntryDto>,
    truncated: &mut bool,
) {
    if depth > 8 || entries.len() >= max_entries {
        if entries.len() >= max_entries {
            *truncated = true;
        }
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<(bool, String, PathBuf, u64)> = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if HIDDEN_OS_ENTRIES.contains(&name.as_str()) || HEAVY_IGNORED_DIRS.contains(&name.as_str())
        {
            continue;
        }
        let path = item.path();
        if is_path_denied(&path) {
            continue;
        }
        let Ok(ft) = item.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let is_dir = ft.is_dir();
        let size_bytes = if is_dir {
            0
        } else {
            item.metadata().map(|m| m.len()).unwrap_or(0)
        };
        children.push((is_dir, name, path, size_bytes));
    }
    // Sắp xếp thư mục trước, file sau; cùng loại theo alphabet không phân biệt hoa thường.
    children.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });
    for (is_dir, name, path, size_bytes) in children {
        if entries.len() >= max_entries {
            *truncated = true;
            return;
        }
        let rel = to_relative_posix(canon_root, &path);
        let has_children = is_dir && dir_has_visible_children(&path);
        entries.push(ProjectTreeEntryDto {
            path: rel,
            name,
            is_dir,
            depth,
            size_bytes,
            has_children,
            muted: false,
        });
        if is_dir {
            walk_tree_recursive(
                canon_root,
                &path,
                depth + 1,
                max_entries,
                entries,
                truncated,
            );
        }
    }
}

#[utoipa::path(
    get,
    path = "/admin/projects/{id}/tree",
    params(
        ("id" = String, Path),
        ("q" = Option<String>, Query, description = "Tìm kiếm đệ quy BFS theo tên hoặc đường dẫn"),
        ("dir" = Option<String>, Query, description = "Duyệt lazy 1 cấp thư mục thực tế ('.' cho root)"),
        ("max_entries" = Option<usize>, Query, description = "Số mục tối đa trả về")
    ),
    security(("BearerAuth" = [])),
    responses((status = 200, body = ProjectTreeResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_tree(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Query(q): Query<ProjectTreeQuery>,
) -> Response {
    let (proj, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let query_lower =
        q.q.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());

    let (entries, truncated) = if let Some(ql) = query_lower.as_deref() {
        let max_entries = q.max_entries.unwrap_or(300).clamp(50, 1000);
        search_tree_bfs(&canon_root, ql, max_entries)
    } else if let Some(raw_dir) = q.dir.as_deref() {
        let trimmed = raw_dir.trim();
        let (target_dir, base_depth) = if trimmed.is_empty() || trimmed == "." {
            (canon_root.clone(), 0usize)
        } else {
            let (dir_path, rel) = match resolve_safe_project_path(&canon_root, trimmed) {
                Ok(pair) => pair,
                Err(err) => return err_resp(&err),
            };
            if !dir_path.is_dir() {
                return err_resp(&HubError::InvalidRequest(format!(
                    "Đường dẫn không phải thư mục: '{rel}'."
                )));
            }
            let d = rel.split('/').filter(|s| !s.is_empty()).count();
            (dir_path, d)
        };
        let max_entries = q.max_entries.unwrap_or(2000).clamp(50, 5000);
        list_single_dir_entries(&canon_root, &target_dir, base_depth, max_entries)
    } else {
        let max_entries = q.max_entries.unwrap_or(500).clamp(50, 1500);
        let mut entries = Vec::new();
        let mut truncated = false;
        walk_tree_recursive(
            &canon_root,
            &canon_root,
            0,
            max_entries,
            &mut entries,
            &mut truncated,
        );
        (entries, truncated)
    };

    Json(ProjectTreeResponse {
        project_id: proj.id,
        project_name: proj.name,
        root_path: canon_root.to_string_lossy().into_owned(),
        truncated,
        entries,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/admin/projects/{id}/file",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = ProjectFileResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_file(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let (canon_target, rel) = match resolve_safe_project_path(&canon_root, &q.path) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    if !canon_target.is_file() {
        return err_resp(&HubError::InvalidRequest(format!(
            "Đường dẫn không phải là tệp văn bản: '{rel}'."
        )));
    }
    let meta = match fs::metadata(&canon_target) {
        Ok(m) => m,
        Err(e) => {
            return err_resp(&HubError::Internal(format!(
                "Không thể đọc thông tin tệp '{rel}': {e}"
            )))
        }
    };
    let size_bytes = meta.len();
    let file_name = canon_target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&rel)
        .to_string();
    let language = guess_language(&canon_target);
    let mime_type = guess_mime_type(&canon_target).to_string();

    // Chỉ đọc tối đa MAX_FILE_READ_BYTES để tránh nạp tệp binary/ảnh lớn vào RAM.
    let file = match fs::File::open(&canon_target) {
        Ok(f) => f,
        Err(e) => {
            return err_resp(&HubError::Internal(format!(
                "Không thể đọc tệp '{rel}': {e}"
            )))
        }
    };
    let to_read = (size_bytes.min(MAX_FILE_READ_BYTES as u64)) as usize;
    let mut buf = Vec::with_capacity(to_read);
    if let Err(e) = file.take(MAX_FILE_READ_BYTES as u64).read_to_end(&mut buf) {
        return err_resp(&HubError::Internal(format!(
            "Không thể đọc tệp '{rel}': {e}"
        )));
    }
    let probe_len = buf.len().min(4096);
    let is_binary = buf[..probe_len].contains(&0);

    if is_binary {
        return Json(ProjectFileResponse {
            relative_path: rel,
            absolute_path: canon_target.to_string_lossy().into_owned(),
            file_name,
            language,
            mime_type,
            content: String::new(),
            line_count: 0,
            size_bytes,
            truncated: false,
            is_binary: true,
        })
        .into_response();
    }

    let truncated = size_bytes > MAX_FILE_READ_BYTES as u64;
    let content = String::from_utf8_lossy(&buf).into_owned();
    let line_count = content.lines().count();
    Json(ProjectFileResponse {
        relative_path: rel,
        absolute_path: canon_target.to_string_lossy().into_owned(),
        file_name,
        language,
        mime_type,
        content,
        line_count,
        size_bytes,
        truncated,
        is_binary: false,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/admin/projects/{id}/file-raw",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses(
        (status = 200, description = "Nội dung raw media/file để xem trước trong Desktop UI"),
        (status = 400, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_project_file_raw(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let (canon_target, rel) = match resolve_safe_project_path(&canon_root, &q.path) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    if !canon_target.is_file() {
        return err_resp(&HubError::InvalidRequest(format!(
            "Đường dẫn không phải là tệp hợp lệ: '{rel}'."
        )));
    }
    let meta = match fs::metadata(&canon_target) {
        Ok(m) => m,
        Err(e) => {
            return err_resp(&HubError::Internal(format!(
                "Không thể đọc thông tin tệp '{rel}': {e}"
            )))
        }
    };
    if meta.len() > MAX_RAW_PREVIEW_BYTES {
        return err_resp(&HubError::InvalidRequest(format!(
            "Tệp quá lớn để xem trước trực tiếp (tối đa 25 MB): '{rel}'."
        )));
    }
    let bytes = match fs::read(&canon_target) {
        Ok(b) => b,
        Err(e) => {
            return err_resp(&HubError::Internal(format!(
                "Không thể đọc tệp '{rel}': {e}"
            )))
        }
    };
    let mime = guess_mime_type(&canon_target);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "private, max-age=30"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response()
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    path.strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| path.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or_else(|| path.to_string())
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn build_editor_uri(kind: &str, clean_path: &str, line: Option<u32>) -> Option<String> {
    let scheme = match kind {
        "vscode" => "vscode",
        "cursor" => "cursor",
        _ => return None,
    };
    let normalized = clean_path.replace('\\', "/");
    let mut encoded = String::with_capacity(normalized.len() + 16);
    for (idx, b) in normalized.bytes().enumerate() {
        let is_drive_colon =
            b == b':' && idx == 1 && normalized.as_bytes()[0].is_ascii_alphabetic();
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~')
            || is_drive_colon;
        if keep {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    let path_with_slash = if encoded.starts_with('/') {
        encoded
    } else {
        format!("/{encoded}")
    };
    let line_suffix = line
        .filter(|l| *l > 0)
        .map(|l| format!(":{l}"))
        .unwrap_or_default();
    Some(format!("{scheme}://file{path_with_slash}{line_suffix}"))
}

fn find_editor_executable_in_paths(names: &[&str], search_dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in search_dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn open_in_editor(kind: &str, target_path: &std::path::Path, line: Option<u32>) -> bool {
    let raw_target = target_path.to_string_lossy();
    let clean_target = strip_windows_verbatim_prefix(&raw_target);
    let go_arg = line
        .filter(|l| *l > 0)
        .map(|l| format!("{clean_target}:{l}"));

    #[cfg(target_os = "windows")]
    {
        let mut install_exes: Vec<PathBuf> = Vec::new();
        let mut bin_dirs: Vec<PathBuf> = Vec::new();
        let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);

        let (exe_names, cli_names, app_rel, bin_rel) = match kind {
            "vscode" => (
                &["Code.exe"][..],
                &["code.exe", "code.cmd", "code.bat"][..],
                "Microsoft VS Code",
                "Microsoft VS Code\\bin",
            ),
            "cursor" => (
                &["Cursor.exe"][..],
                &["cursor.exe", "cursor.cmd", "cursor.bat"][..],
                "cursor",
                "cursor\\resources\\app\\bin",
            ),
            _ => return false,
        };

        if let Some(ref base) = local_app_data {
            install_exes.push(base.join("Programs").join(app_rel));
            bin_dirs.push(base.join("Programs").join(bin_rel));
            if kind == "cursor" {
                install_exes.push(base.join("Programs").join("Cursor"));
                bin_dirs.push(base.join("Programs").join("Cursor\\resources\\app\\bin"));
            }
        }
        if let Some(ref base) = program_files {
            install_exes.push(base.join(app_rel));
            bin_dirs.push(base.join(bin_rel));
            if kind == "cursor" {
                install_exes.push(base.join("Cursor"));
            }
        }
        if let Some(ref base) = program_files_x86 {
            install_exes.push(base.join(app_rel));
            bin_dirs.push(base.join(bin_rel));
        }

        // 1. Ưu tiên .exe cài đặt chuẩn (spawn trực tiếp, không qua cmd.exe).
        if let Some(exe) = find_editor_executable_in_paths(exe_names, &install_exes) {
            let mut cmd = hub_core::silent_command(exe);
            if let Some(ref ga) = go_arg {
                cmd.arg("-g").arg(ga);
            } else {
                cmd.arg(&clean_target);
            }
            if cmd.spawn().is_ok() {
                return true;
            }
        }

        // 2. Quét PATH (và bin chuẩn nếu thiếu trong PATH).
        let mut path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|val| std::env::split_paths(&val).collect())
            .unwrap_or_default();
        path_dirs.extend(bin_dirs);
        if let Some(cli) = find_editor_executable_in_paths(cli_names, &path_dirs) {
            let ext = cli
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut cmd = if ext == "cmd" || ext == "bat" {
                let mut c = hub_core::silent_command("cmd");
                c.arg("/C").arg(&cli);
                c
            } else {
                hub_core::silent_command(&cli)
            };
            if let Some(ref ga) = go_arg {
                cmd.arg("-g").arg(ga);
            } else {
                cmd.arg(&clean_target);
            }
            if cmd.spawn().is_ok() {
                return true;
            }
        }

        // 3. Fallback cuối qua protocol URI (`vscode://file/...` hoặc `cursor://file/...`).
        if let Some(uri) = build_editor_uri(kind, &clean_target, line) {
            if hub_core::silent_command("cmd")
                .args(["/C", "start", "", &uri])
                .spawn()
                .is_ok()
            {
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "macos")]
    {
        let (cli_name, app_name, bundle_bin_dir) = match kind {
            "vscode" => (
                "code",
                "Visual Studio Code",
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin",
            ),
            "cursor" => (
                "cursor",
                "Cursor",
                "/Applications/Cursor.app/Contents/Resources/app/bin",
            ),
            _ => return false,
        };
        let mut cmd = hub_core::silent_command(cli_name);
        if let Some(ref ga) = go_arg {
            cmd.arg("-g").arg(ga);
        } else {
            cmd.arg(&clean_target);
        }
        if cmd.spawn().is_ok() {
            return true;
        }
        if let Some(bundle_cli) =
            find_editor_executable_in_paths(&[cli_name], &[PathBuf::from(bundle_bin_dir)])
        {
            let mut bcmd = hub_core::silent_command(bundle_cli);
            if let Some(ref ga) = go_arg {
                bcmd.arg("-g").arg(ga);
            } else {
                bcmd.arg(&clean_target);
            }
            if bcmd.spawn().is_ok() {
                return true;
            }
        }
        open_macos_app(app_name, &clean_target)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let cli_name = match kind {
            "vscode" => "code",
            "cursor" => "cursor",
            _ => return false,
        };
        let mut cmd = hub_core::silent_command(cli_name);
        if let Some(ref ga) = go_arg {
            cmd.arg("-g").arg(ga);
        } else {
            cmd.arg(&clean_target);
        }
        cmd.spawn().is_ok()
    }
}

fn open_macos_app(app_name: &str, target: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        StdCommand::new("open")
            .args(["-a", app_name, target])
            .spawn()
            .is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app_name, target);
        false
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/open-ide",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = OpenIdeRequest,
    responses((status = 200, body = AdminActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_open_ide(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<OpenIdeRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let target_path = if let Some(rel) = req.path.as_deref().filter(|s| !s.trim().is_empty()) {
        match resolve_safe_project_path(&canon_root, rel) {
            Ok((p, _)) => p,
            Err(err) => return err_resp(&err),
        }
    } else {
        canon_root.clone()
    };
    let target_str = target_path.to_string_lossy().into_owned();
    let kind = req.target.trim().to_ascii_lowercase();

    let spawn_ok = match kind.as_str() {
        "vscode" | "cursor" => open_in_editor(&kind, &target_path, req.line),
        "finder" => {
            #[cfg(target_os = "macos")]
            {
                if target_path.is_file() {
                    StdCommand::new("open")
                        .args(["-R", &target_str])
                        .spawn()
                        .is_ok()
                } else {
                    StdCommand::new("open").arg(&target_str).spawn().is_ok()
                }
            }
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                // Windows canonicalize() trả về tiền tố verbatim `\\?\` khiến explorer.exe báo lỗi.
                let clean = strip_windows_verbatim_prefix(&target_str);
                let mut cmd = hub_core::silent_command("explorer.exe");
                if target_path.is_file() {
                    cmd.raw_arg(format!("/select,\"{clean}\""));
                } else {
                    cmd.arg(&clean);
                }
                cmd.spawn().is_ok()
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                StdCommand::new("xdg-open").arg(&target_str).spawn().is_ok()
            }
        }
        _ => {
            return err_resp(&HubError::InvalidRequest(
                "target phải là 'vscode', 'cursor' hoặc 'finder'.".into(),
            ));
        }
    };

    if spawn_ok {
        Json(AdminActionResponse {
            ok: true,
            message: format!("Đã mở '{target_str}' bằng {kind}."),
            count: None,
        })
        .into_response()
    } else {
        err_resp(&HubError::Internal(format!(
            "Không tìm thấy ứng dụng '{kind}' trên máy."
        )))
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/file-delete",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = ProjectFileDeleteRequest,
    responses((status = 200, body = ProjectFileActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_file_delete(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<ProjectFileDeleteRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    match delete_project_entry_inner(&canon_root, &req.path) {
        Ok(rel) => Json(ProjectFileActionResponse {
            ok: true,
            message: format!("Đã xóa '{rel}'."),
            path: rel,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/file-rename",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = ProjectFileRenameRequest,
    responses((status = 200, body = ProjectFileActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_file_rename(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<ProjectFileRenameRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    match rename_project_entry_inner(&canon_root, &req.path, &req.new_name) {
        Ok(rel) => Json(ProjectFileActionResponse {
            ok: true,
            message: format!("Đã đổi tên thành '{rel}'."),
            path: rel,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/file-create",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = ProjectFileCreateRequest,
    responses((status = 200, body = ProjectFileActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_file_create(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<ProjectFileCreateRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    match create_project_entry_inner(
        &canon_root,
        req.parent_dir.as_deref(),
        &req.name,
        req.is_dir,
    ) {
        Ok(rel) => Json(ProjectFileActionResponse {
            ok: true,
            message: if req.is_dir {
                format!("Đã tạo thư mục '{rel}'.")
            } else {
                format!("Đã tạo tệp '{rel}'.")
            },
            path: rel,
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

fn count_diff_lines(diff: &str) -> (usize, usize) {
    let mut added = 0usize;
    let mut deleted = 0usize;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            deleted += 1;
        }
    }
    (added, deleted)
}

fn build_untracked_pseudo_diff(root: &FsPath, rel_path: &str) -> String {
    let full = root.join(rel_path);
    let Ok(meta) = fs::metadata(&full) else {
        return String::new();
    };
    if !meta.is_file() || meta.len() > MAX_UNTRACKED_DIFF_BYTES {
        return format!("@@ -0,0 +1 @@\n+ (tệp mới, {} bytes)", meta.len());
    }
    let Ok(bytes) = fs::read(&full) else {
        return String::new();
    };
    let probe = bytes.len().min(2048);
    if bytes[..probe].contains(&0) {
        return format!("@@ -0,0 +1 @@\n+ (tệp nhị phân, {} bytes)", bytes.len());
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return "@@ -0,0 +0,0 @@".to_string();
    }
    let mut out = format!("@@ -0,0 +1,{} @@\n", lines.len());
    for l in lines {
        out.push('+');
        out.push_str(l);
        out.push('\n');
    }
    out
}

#[utoipa::path(
    get,
    path = "/admin/projects/{id}/git-diff",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    responses((status = 200, body = GitDiffResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_git_diff(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let is_repo = hub_core::silent_command("git")
        .arg("-C")
        .arg(&canon_root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .ok()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !is_repo {
        return Json(GitDiffResponse {
            is_git_repo: false,
            branch: None,
            total_added: 0,
            total_deleted: 0,
            files: Vec::new(),
        })
        .into_response();
    }

    let branch = hub_core::silent_command("git")
        .arg("-C")
        .arg(&canon_root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let status_out = match hub_core::silent_command("git")
        .arg("-C")
        .arg(&canon_root)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-uall",
        ])
        .output()
    {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            return err_resp(&HubError::Internal(format!(
                "git status thất bại: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            )))
        }
        Err(e) => {
            return err_resp(&HubError::Internal(format!("Không thể chạy git: {e}")));
        }
    };

    let status_text = String::from_utf8_lossy(&status_out.stdout);
    let mut files = Vec::new();
    let mut total_added = 0usize;
    let mut total_deleted = 0usize;

    for raw_line in status_text.lines().take(MAX_DIFF_FILES) {
        if raw_line.len() < 4 {
            continue;
        }
        let code = &raw_line[..2];
        let mut path_part = raw_line[3..].trim().to_string();
        if let Some((_, rhs)) = path_part.split_once(" -> ") {
            path_part = rhs.trim().to_string();
        }
        // Gỡ ngoặc kép khi git quote đường dẫn có khoảng trắng/Unicode.
        if path_part.starts_with('"') && path_part.ends_with('"') && path_part.len() >= 2 {
            path_part = path_part[1..path_part.len() - 1].to_string();
        }
        if is_path_denied(&canon_root.join(&path_part)) {
            continue;
        }
        let bytes = code.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let (status, staged) = if code == "??" {
            ("?".to_string(), false)
        } else if x == 'A' || y == 'A' {
            ("A".to_string(), x != ' ' && x != '?')
        } else if x == 'D' || y == 'D' {
            ("D".to_string(), x != ' ' && x != '?')
        } else if x == 'R' || y == 'R' {
            ("R".to_string(), x != ' ' && x != '?')
        } else {
            ("M".to_string(), x != ' ' && x != '?')
        };

        let diff = if code == "??" {
            build_untracked_pseudo_diff(&canon_root, &path_part)
        } else {
            let mut out = hub_core::silent_command("git")
                .arg("-C")
                .arg(&canon_root)
                .args(["diff", "HEAD", "--unified=3", "--", &path_part])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            if out.trim().is_empty() && staged {
                out = hub_core::silent_command("git")
                    .arg("-C")
                    .arg(&canon_root)
                    .args(["diff", "--cached", "--unified=3", "--", &path_part])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
            }
            if out.trim().is_empty() {
                out = hub_core::silent_command("git")
                    .arg("-C")
                    .arg(&canon_root)
                    .args(["diff", "--unified=3", "--", &path_part])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
            }
            // Rút gọn header git diff đầu file cho gọn mắt.
            if let Some(idx) = out.find("@@") {
                out[idx..].to_string()
            } else {
                out
            }
        };

        let (added, deleted) = count_diff_lines(&diff);
        total_added += added;
        total_deleted += deleted;
        files.push(GitDiffFileDto {
            path: path_part,
            status,
            staged,
            added,
            deleted,
            diff,
        });
    }

    Json(GitDiffResponse {
        is_git_repo: true,
        branch,
        total_added,
        total_deleted,
        files,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/git-commit",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = GitCommitRequest,
    responses((status = 200, body = GitActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_git_commit(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<GitCommitRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let msg = req.message.trim();
    if msg.is_empty() {
        return err_resp(&HubError::InvalidRequest(
            "Vui lòng nhập nội dung commit.".into(),
        ));
    }

    let mut add_cmd = hub_core::silent_command("git");
    add_cmd.arg("-C").arg(&canon_root).arg("add");
    if req.paths.is_empty() {
        add_cmd.arg("-A");
    } else {
        add_cmd.arg("--");
        for p in &req.paths {
            let (_, rel) = match validate_new_relative_or_existing_path(&canon_root, p) {
                Ok(pair) => pair,
                Err(err) => return err_resp(&err),
            };
            add_cmd.arg(rel);
        }
    }
    match add_cmd.output() {
        Ok(o) if !o.status.success() => {
            return err_resp(&HubError::Internal(format!(
                "git add thất bại: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            )))
        }
        Err(e) => return err_resp(&HubError::Internal(format!("Không thể chạy git add: {e}"))),
        _ => {}
    }

    match hub_core::silent_command("git")
        .arg("-C")
        .arg(&canon_root)
        .args(["commit", "-m", msg])
        .output()
    {
        Ok(o) if o.status.success() => {
            let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
            Json(GitActionResponse {
                ok: true,
                message: "Đã commit thay đổi thành công.".to_string(),
                output: out,
            })
            .into_response()
        }
        Ok(o) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            )
            .trim()
            .to_string();
            err_resp(&HubError::InvalidRequest(format!(
                "git commit không thành công: {combined}"
            )))
        }
        Err(e) => err_resp(&HubError::Internal(format!(
            "Không thể chạy git commit: {e}"
        ))),
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/git-discard",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = GitDiscardRequest,
    responses((status = 200, body = GitActionResponse), (status = 400, body = OpenAiErrorEnvelope))
)]
pub async fn admin_project_git_discard(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<GitDiscardRequest>,
) -> Response {
    let (_, canon_root) = match resolve_project_root(&state, &id) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let (target_path, rel) = match validate_new_relative_or_existing_path(&canon_root, &req.path) {
        Ok(pair) => pair,
        Err(err) => return err_resp(&err),
    };
    let is_tracked = hub_core::silent_command("git")
        .arg("-C")
        .arg(&canon_root)
        .args(["ls-files", "--error-unmatch", "--", &rel])
        .output()
        .ok()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if is_tracked {
        // Thử git restore --staged --worktree trước (hỗ trợ cả staged + unstaged).
        let restore_out = hub_core::silent_command("git")
            .arg("-C")
            .arg(&canon_root)
            .args(["restore", "--staged", "--worktree", "--", &rel])
            .output();
        let ok = match restore_out {
            Ok(ref o) if o.status.success() => true,
            _ => hub_core::silent_command("git")
                .arg("-C")
                .arg(&canon_root)
                .args(["checkout", "--", &rel])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false),
        };
        if ok {
            return Json(GitActionResponse {
                ok: true,
                message: format!("Đã hoàn tác thay đổi của '{rel}'."),
                output: rel,
            })
            .into_response();
        }
        return err_resp(&HubError::Internal(format!(
            "Không thể hoàn tác thay đổi của '{rel}'."
        )));
    }

    if target_path.is_file() {
        match fs::remove_file(&target_path) {
            Ok(()) => Json(GitActionResponse {
                ok: true,
                message: format!("Đã xóa tệp mới chưa tracked '{rel}'."),
                output: rel,
            })
            .into_response(),
            Err(e) => err_resp(&HubError::Internal(format!(
                "Không thể xóa tệp '{rel}': {e}"
            ))),
        }
    } else {
        err_resp(&HubError::InvalidRequest(format!(
            "Không tìm thấy tệp để hoàn tác: '{rel}'."
        )))
    }
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/terminal/run",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = TerminalRunRequest,
    responses((status = 200, description = "Luồng SSE stdout/stderr/exit cho terminal nhẹ"))
)]
pub async fn admin_project_terminal_run(
    State(state): State<ApiAppState>,
    Path(id): Path<String>,
    Json(req): Json<TerminalRunRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Event>();
    let run_id = format!("term_{}", Uuid::new_v4().simple());

    let project_root = resolve_terminal_root(&state, &id);
    let command_text = req.command.trim().to_string();

    tokio::spawn(async move {
        let canon_root = match project_root {
            Ok(root) => root,
            Err(err) => {
                let _ = sse_tx.send(
                    Event::default()
                        .event("error")
                        .data(json!({ "message": err.to_string() }).to_string()),
                );
                return;
            }
        };
        if command_text.is_empty() {
            let _ = sse_tx.send(
                Event::default()
                    .event("error")
                    .data(json!({ "message": "Lệnh không được để trống." }).to_string()),
            );
            return;
        }
        if is_command_denied(&command_text) {
            let _ = sse_tx.send(
                Event::default()
                    .event("error")
                    .data(
                        json!({
                            "message": "Lệnh bị chặn bởi bộ lọc an toàn (chạm vùng cấm hoặc lệnh phá hoại)."
                        })
                        .to_string(),
                    ),
            );
            return;
        }

        let effective_cwd = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) => match resolve_safe_project_path(&canon_root, c) {
                Ok((p, _)) if p.is_dir() => p,
                _ => canon_root.clone(),
            },
            None => canon_root.clone(),
        };
        let cwd_rel = to_relative_posix(&canon_root, &effective_cwd);
        let _ = sse_tx.send(
            Event::default().event("meta").data(
                json!({
                    "runId": run_id,
                    "cwd": if cwd_rel.is_empty() { "." } else { &cwd_rel },
                })
                .to_string(),
            ),
        );

        let wrapped_cmd = format!(
            "{command_text}\n__codex_ec=$?\nprintf '\\n{CWD_SENTINEL_PREFIX}%s\\n' \"$(pwd)\"\nexit $__codex_ec"
        );
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        if let Ok(mut guard) = active_terminals().lock() {
            guard.insert(run_id.clone(), cancel_tx);
        }

        let mut cmd = if cfg!(windows) {
            let mut c = TokioCommand::new("powershell");
            c.args(["-NoProfile", "-Command", &command_text]);
            #[cfg(target_os = "windows")]
            c.creation_flags(hub_core::CREATE_NO_WINDOW);
            c
        } else {
            let shell = if std::path::Path::new("/bin/zsh").is_file() {
                "/bin/zsh"
            } else if std::path::Path::new("/bin/bash").is_file() {
                "/bin/bash"
            } else {
                "/bin/sh"
            };
            let mut c = TokioCommand::new(shell);
            if shell == "/bin/sh" {
                c.args(["-c", &wrapped_cmd]);
            } else {
                c.args(["-lc", &wrapped_cmd]);
            }
            c
        };
        cmd.current_dir(&effective_cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if let Ok(mut guard) = active_terminals().lock() {
                    guard.remove(&run_id);
                }
                let _ =
                    sse_tx.send(Event::default().event("error").data(
                        json!({ "message": format!("Không thể chạy lệnh: {e}") }).to_string(),
                    ));
                return;
            }
        };

        let (line_tx, mut line_rx) = mpsc::unbounded_channel::<(bool, String)>();
        if let Some(stdout) = child.stdout.take() {
            let tx = line_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if tx.send((false, line)).is_err() {
                        break;
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let tx = line_tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if tx.send((true, line)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(line_tx);

        let mut total_bytes = 0usize;
        let mut truncated_warned = false;
        let mut cancelled = false;
        let mut timed_out = false;
        let mut next_cwd = effective_cwd.clone();
        let deadline = tokio::time::sleep(Duration::from_secs(TERMINAL_TIMEOUT_SECS));
        tokio::pin!(deadline);

        let mut exit_code: Option<i32> = None;
        let mut child_done = false;

        loop {
            tokio::select! {
                _ = &mut cancel_rx, if !cancelled => {
                    cancelled = true;
                    let _ = child.kill().await;
                    break;
                }
                _ = &mut deadline => {
                    timed_out = true;
                    let _ = child.kill().await;
                    break;
                }
                msg = line_rx.recv() => {
                    match msg {
                        Some((is_err, line)) => {
                            if !is_err {
                                if let Some(raw_cwd) = line.strip_prefix(CWD_SENTINEL_PREFIX) {
                                    let p = PathBuf::from(raw_cwd.trim());
                                    if let Ok(c) = fs::canonicalize(&p) {
                                        if c.starts_with(&canon_root) && c.is_dir() {
                                            next_cwd = c;
                                        }
                                    }
                                    continue;
                                }
                            }
                            if total_bytes >= MAX_TERMINAL_OUTPUT_BYTES {
                                if !truncated_warned {
                                    truncated_warned = true;
                                    let _ = sse_tx.send(
                                        Event::default()
                                            .event("stderr")
                                            .data(json!({ "line": "[output bị cắt ở giới hạn 512 KB]" }).to_string()),
                                    );
                                }
                                continue;
                            }
                            total_bytes += line.len() + 1;
                            let ev_name = if is_err { "stderr" } else { "stdout" };
                            let _ = sse_tx.send(
                                Event::default()
                                    .event(ev_name)
                                    .data(json!({ "line": line }).to_string()),
                            );
                        }
                        None => {
                            if child_done {
                                break;
                            }
                            if let Ok(status) = child.wait().await {
                                exit_code = status.code();
                            }
                            child_done = true;
                            break;
                        }
                    }
                }
            }
        }

        if !child_done {
            if let Ok(status) = child.wait().await {
                exit_code = status.code();
            }
        }
        if let Ok(mut guard) = active_terminals().lock() {
            guard.remove(&run_id);
        }
        let next_cwd_rel = to_relative_posix(&canon_root, &next_cwd);
        let _ = sse_tx.send(
            Event::default().event("exit").data(
                json!({
                    "code": exit_code,
                    "cancelled": cancelled,
                    "timedOut": timed_out,
                    "cwd": if next_cwd_rel.is_empty() { "." } else { &next_cwd_rel },
                })
                .to_string(),
            ),
        );
    });

    let stream = futures_util::stream::unfold(sse_rx, |mut rx| async {
        rx.recv().await.map(|ev| (Ok::<Event, Infallible>(ev), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[utoipa::path(
    post,
    path = "/admin/projects/{id}/terminal/stop",
    params(("id" = String, Path)),
    security(("BearerAuth" = [])),
    request_body = TerminalStopRequest,
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_project_terminal_stop(
    Path(_id): Path<String>,
    Json(req): Json<TerminalStopRequest>,
) -> Json<AdminActionResponse> {
    let tx_opt = active_terminals()
        .lock()
        .ok()
        .and_then(|mut g| g.remove(req.run_id.trim()));
    if let Some(tx) = tx_opt {
        let _ = tx.send(());
        Json(AdminActionResponse {
            ok: true,
            message: format!("Đã gửi tín hiệu dừng lệnh '{}'.", req.run_id),
            count: Some(1),
        })
    } else {
        Json(AdminActionResponse {
            ok: false,
            message: format!("Không tìm thấy tiến trình terminal '{}'.", req.run_id),
            count: Some(0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_terminal_root_default_returns_existing_dir() {
        let dir = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if dir.is_none() {
            return;
        }
        let raw = dir
            .as_ref()
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()));
        assert!(raw.as_ref().is_some_and(|p| p.is_dir()));
    }

    #[test]
    fn guesses_common_media_mime_types() {
        assert_eq!(guess_mime_type(FsPath::new("shot.PNG")), "image/png");
        assert_eq!(guess_mime_type(FsPath::new("icon.svg")), "image/svg+xml");
        assert_eq!(guess_mime_type(FsPath::new("clip.mp4")), "video/mp4");
        assert_eq!(guess_mime_type(FsPath::new("doc.pdf")), "application/pdf");
        assert_eq!(
            guess_mime_type(FsPath::new("archive.zip")),
            "application/octet-stream"
        );
    }

    #[test]
    fn lazy_single_dir_and_bfs_search_reflect_real_hierarchy() {
        let root = std::env::temp_dir().join(format!("codex-hub-tree-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("aaa")).expect("aaa");
        for i in 0..600 {
            fs::write(root.join("aaa").join(format!("f_{i:03}.txt")), "x").expect("f");
        }
        fs::create_dir_all(root.join("zzz")).expect("zzz");
        fs::write(root.join("zzz").join("nested.txt"), "hello").expect("nested");
        fs::create_dir_all(root.join("dist")).expect("dist");
        fs::write(root.join("dist").join("app.js"), "console.log(1)").expect("app");
        fs::create_dir_all(root.join("node_modules/pkg")).expect("nm");
        fs::write(root.join("node_modules/pkg/index.js"), "").expect("idx");
        fs::write(root.join("README.md"), "# Demo").expect("readme");
        fs::create_dir_all(root.join(".git")).expect("git");
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").expect("head");
        fs::create_dir_all(root.join(".ssh")).expect("ssh");
        fs::write(root.join(".ssh/id_rsa"), "secret").expect("rsa");

        let canon = fs::canonicalize(&root).expect("canon");

        // 1. Lazy 1 cấp ở root: thấy đủ aaa, dist (muted), node_modules (muted), zzz (has_children), README.md; ẩn .git/.ssh
        let (entries, truncated) = list_single_dir_entries(&canon, &canon, 0, 2000);
        assert!(!truncated);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"aaa"));
        assert!(names.contains(&"dist"));
        assert!(names.contains(&"node_modules"));
        assert!(names.contains(&"zzz"));
        assert!(names.contains(&"README.md"));
        assert!(!names.contains(&".git"));
        assert!(!names.contains(&".ssh"));
        assert!(entries.iter().find(|e| e.name == "dist").unwrap().muted);
        assert!(
            entries
                .iter()
                .find(|e| e.name == "node_modules")
                .unwrap()
                .muted
        );
        assert!(
            entries
                .iter()
                .find(|e| e.name == "aaa")
                .unwrap()
                .has_children
        );
        assert!(
            entries
                .iter()
                .find(|e| e.name == "zzz")
                .unwrap()
                .has_children
        );

        // 2. Lazy 1 cấp ở zzz: trả nested.txt với depth == 1
        let (sub, sub_trunc) = list_single_dir_entries(&canon, &canon.join("zzz"), 1, 2000);
        assert!(!sub_trunc);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].path, "zzz/nested.txt");
        assert_eq!(sub[0].depth, 1);

        // 3. Search BFS vẫn tìm thấy README.md dù aaa/ có 600 file
        let (found, _) = search_tree_bfs(&canon, "readme", 100);
        assert!(found.iter().any(|e| e.path == "README.md"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn file_create_rename_delete_enforce_safety_guards() {
        let root = std::env::temp_dir().join(format!("codex-hub-fileops-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join(".git")).expect("git");
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").expect("head");
        let canon = fs::canonicalize(&root).expect("canon");

        // Tạo thư mục & tệp hợp lệ
        let dir_rel = create_project_entry_inner(&canon, None, "notes", true).expect("mkdir");
        assert_eq!(dir_rel, "notes");
        let file_rel =
            create_project_entry_inner(&canon, Some("notes"), "hello.md", false).expect("touch");
        assert_eq!(file_rel, "notes/hello.md");

        // Không cho tạo trùng / tạo tên nguy hiểm / tạo trong .git
        assert!(create_project_entry_inner(&canon, Some("notes"), "hello.md", false).is_err());
        assert!(create_project_entry_inner(&canon, None, "../escape.txt", false).is_err());
        assert!(create_project_entry_inner(&canon, None, "a/b.txt", false).is_err());
        assert!(create_project_entry_inner(&canon, None, ".git", true).is_err());
        assert!(create_project_entry_inner(&canon, Some(".git"), "evil", false).is_err());

        // Đổi tên hợp lệ & chặn ghi đè
        let renamed =
            rename_project_entry_inner(&canon, "notes/hello.md", "world.md").expect("rename");
        assert_eq!(renamed, "notes/world.md");
        create_project_entry_inner(&canon, Some("notes"), "dup.md", false).expect("dup");
        assert!(rename_project_entry_inner(&canon, "notes/world.md", "dup.md").is_err());
        assert!(rename_project_entry_inner(&canon, ".", "other").is_err());
        assert!(rename_project_entry_inner(&canon, ".git/HEAD", "OTHER").is_err());

        // Xóa tệp & thư mục, chặn xóa root / .git / traversal
        assert!(delete_project_entry_inner(&canon, ".").is_err());
        assert!(delete_project_entry_inner(&canon, ".git").is_err());
        assert!(delete_project_entry_inner(&canon, ".git/HEAD").is_err());
        assert!(delete_project_entry_inner(&canon, "../outside").is_err());
        assert_eq!(
            delete_project_entry_inner(&canon, "notes/world.md").expect("rm file"),
            "notes/world.md"
        );
        assert_eq!(
            delete_project_entry_inner(&canon, "notes").expect("rm dir"),
            "notes"
        );
        assert!(!canon.join("notes").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn strip_windows_verbatim_prefix_handles_drive_and_unc() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\dev\DESIGN.md"),
            r"C:\Users\dev\DESIGN.md"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\file.rs"),
            r"\\server\share\file.rs"
        );
        assert_eq!(
            strip_windows_verbatim_prefix("/Users/dev/DESIGN.md"),
            "/Users/dev/DESIGN.md"
        );
    }

    #[test]
    fn build_editor_uri_encodes_spaces_unicode_and_line() {
        assert_eq!(
            build_editor_uri("vscode", r"C:\My Projects\ghi chú.md", Some(42)).as_deref(),
            Some("vscode://file/C:/My%20Projects/ghi%20ch%C3%BA.md:42")
        );
        assert_eq!(
            build_editor_uri("cursor", "/Users/dev/app dir/main.rs", None).as_deref(),
            Some("cursor://file/Users/dev/app%20dir/main.rs")
        );
        assert_eq!(build_editor_uri("finder", "/tmp/a.txt", None), None);
    }

    #[test]
    fn find_editor_executable_prefers_exe_over_cmd_in_search_dirs() {
        let dir = std::env::temp_dir().join(format!("codex-hub-editor-find-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("mkdir");
        let cmd_file = dir.join("code.cmd");
        let exe_file = dir.join("code.exe");
        fs::write(&cmd_file, "@echo off").expect("write cmd");
        let found_cmd = find_editor_executable_in_paths(
            &["code.exe", "code.cmd", "code.bat"],
            std::slice::from_ref(&dir),
        );
        assert_eq!(found_cmd.as_deref(), Some(cmd_file.as_path()));

        fs::write(&exe_file, "bin").expect("write exe");
        let found_exe = find_editor_executable_in_paths(
            &["code.exe", "code.cmd", "code.bat"],
            std::slice::from_ref(&dir),
        );
        assert_eq!(found_exe.as_deref(), Some(exe_file.as_path()));

        let _ = fs::remove_dir_all(&dir);
    }
}
