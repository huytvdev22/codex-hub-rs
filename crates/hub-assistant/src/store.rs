//! Kho lưu trữ SQLite + FTS5 cục bộ (`~/.codex-hub/assistant.db`, quyền `0600`)
//! cho hội thoại Assistant hợp nhất (Desktop / Telegram / Cron / API) và derived index của Memory.
//!
//! Nguyên tắc:
//! - Markdown (`~/.codex-hub/memory/*.md`) là Single Source of Truth; `memory_index` chỉ là chỉ mục dẫn xuất.
//! - Không giữ `MutexGuard<Connection>` qua `.await`; mọi hàm đều đồng bộ, ngắn gọn và an toàn luồng.
//! - Tìm kiếm FTS5 chuẩn hóa Tiếng Việt không dấu (`content_folded`) và hạ hạng `source = 'cron'`.

use crate::media_inbox::ChatAttachment;
use crate::memory::{MemoryFilesStore, MemoryTab};
use crate::AssistantThreadSummary;
use hub_core::{ensure_private_dir, HubError};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ASSISTANT_DB_FILE: &str = "assistant.db";
const LEGACY_THREADS_FILE: &str = "assistant-threads.json";
const MAX_SEARCH_CONTENT_CHARS: usize = 1_500;

/// Bản ghi Project gắn với một thư mục cục bộ cho trợ lý Desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantProjectRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Bản ghi tin nhắn đầy đủ lưu trong `assistant.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessageRecord {
    pub id: i64,
    pub thread_id: String,
    pub role: String,
    pub source: String,
    pub content: String,
    #[serde(default)]
    pub tool_summary: Option<String>,
    #[serde(default)]
    pub attachments: Vec<ChatAttachment>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub worked_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_ms: Option<u64>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct NewAssistantMessage<'a> {
    pub thread_id: &'a str,
    pub role: &'a str,
    pub source: &'a str,
    pub content: &'a str,
    pub tool_summary: Option<&'a str>,
    pub attachments: &'a [ChatAttachment],
    pub model: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub worked_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub generation_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchHit {
    pub entry_id: i64,
    pub tab: String,
    pub tag: String,
    pub status: String,
    pub content: String,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchHit {
    pub message_id: i64,
    pub thread_id: String,
    pub thread_title: String,
    pub role: String,
    pub source: String,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChatAttachment>,
    pub created_at_ms: u64,
}

/// Dữ liệu đầu vào ghi một cạnh vào bảng đồ thị ngữ cảnh `context_edges`.
#[derive(Debug, Clone)]
pub struct ContextEdgeInput<'a> {
    pub edge_type: &'a str,
    pub target_key: &'a str,
    pub detail: Option<&'a str>,
}

/// Tóm tắt gọn đồ thị tệp/lỗi mà một thread (hoặc nhánh cha) đã tác động.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadArtifactGraphSummary {
    pub modified_files: Vec<String>,
    pub read_files: Vec<String>,
    pub recent_errors: Vec<String>,
}

/// Bản ghi tác vụ chạy nền (`async_exec`) lưu bền vững trong bảng `async_jobs` của `assistant.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedAsyncJobRow {
    pub id: String,
    pub thread_id: String,
    pub origin_turn_id: String,
    pub purpose: Option<String>,
    pub cmd: String,
    pub workdir: String,
    pub pid: Option<u32>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub output_tail: String,
    pub notify_each: bool,
    pub continuation_json: Option<String>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub timeout_secs: u64,
}

/// Giao diện trừu tượng tìm kiếm bộ nhớ & hội thoại (mặc định: `SqliteFts5Backend`).
pub trait MemorySearchBackend: Send + Sync {
    fn search_memory(
        &self,
        query: &str,
        tab_filter: Option<MemoryTab>,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySearchHit>, HubError>;

    fn search_sessions(
        &self,
        query: &str,
        thread_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, HubError>;
}

/// Chuẩn hóa chuỗi Tiếng Việt về chữ thường không dấu để FTS5 khớp cả có dấu lẫn không dấu.
pub fn fold_vietnamese_search(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            'á' | 'à' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ấ' | 'ầ'
            | 'ẩ' | 'ẫ' | 'ậ' | 'Á' | 'À' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ắ' | 'Ằ' | 'Ẳ' | 'Ẵ' | 'Ặ'
            | 'Â' | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' => 'a',
            'đ' | 'Đ' => 'd',
            'é' | 'è' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' | 'É' | 'È' | 'Ẻ'
            | 'Ẽ' | 'Ẹ' | 'Ê' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
            'í' | 'ì' | 'ỉ' | 'ĩ' | 'ị' | 'Í' | 'Ì' | 'Ỉ' | 'Ĩ' | 'Ị' => 'i',
            'ó' | 'ò' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ớ' | 'ờ'
            | 'ở' | 'ỡ' | 'ợ' | 'Ó' | 'Ò' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ố' | 'Ồ' | 'Ổ' | 'Ỗ' | 'Ộ'
            | 'Ơ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' => 'o',
            'ú' | 'ù' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' | 'Ú' | 'Ù' | 'Ủ'
            | 'Ũ' | 'Ụ' | 'Ư' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
            'ý' | 'ỳ' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ý' | 'Ỳ' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'y',
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
                continue;
            }
        };
        out.push(mapped);
    }
    out
}

/// Sanitize chuỗi query thành biểu thức FTS5 an toàn (bọc ngoặc kép từng token).
fn build_safe_fts_query(raw: &str) -> Option<String> {
    let folded = fold_vietnamese_search(raw);
    let tokens: Vec<String> = folded
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(12)
        .map(|t| {
            let escaped = t.replace('"', "");
            format!("\"{escaped}\"*")
        })
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" OR "))
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{head}...")
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn map_sqlite_err(e: rusqlite::Error) -> HubError {
    HubError::Internal(format!("Lỗi SQLite assistant.db: {e}"))
}

fn set_private_file_perm(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mut perm = meta.permissions();
            perm.set_mode(0o600);
            let _ = fs::set_permissions(path, perm);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn extract_tag_from_line(line: &str) -> String {
    let mut rest = line;
    while let Some(start) = rest.find("[#") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find(']') {
            let candidate = after[..end].trim();
            if !candidate.is_empty()
                && candidate
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return candidate.to_ascii_lowercase();
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    for tok in line.split_whitespace() {
        if let Some(tag) = tok.strip_prefix('#') {
            let clean: String = tag
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect();
            if !clean.is_empty() && !tok.starts_with("##") {
                return clean.to_ascii_lowercase();
            }
        }
    }
    String::new()
}

/// Kho SQLite + FTS5 thread-safe.
pub struct AssistantStore {
    hub_home: PathBuf,
    db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl AssistantStore {
    pub fn open(hub_home: impl Into<PathBuf>) -> Result<Self, HubError> {
        let hub_home = hub_home.into();
        ensure_private_dir(&hub_home)?;
        let db_path = hub_home.join(ASSISTANT_DB_FILE);
        let conn = Connection::open(&db_path).map_err(map_sqlite_err)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS projects (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 root_path TEXT NOT NULL UNIQUE,
                 default_model TEXT,
                 default_agent_id TEXT,
                 pinned INTEGER NOT NULL DEFAULT 0,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS threads (
                 thread_id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 source TEXT NOT NULL DEFAULT 'api',
                 last_model TEXT NOT NULL,
                 reasoning_effort TEXT,
                 pinned INTEGER NOT NULL DEFAULT 0,
                 message_count INTEGER NOT NULL DEFAULT 0,
                 unlocked_tools_json TEXT NOT NULL DEFAULT '[]',
                 project_id TEXT,
                 parent_thread_id TEXT,
                 forked_from_message_id INTEGER,
                 forked_from_model TEXT,
                 agent_id TEXT,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS context_edges (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 thread_id TEXT NOT NULL,
                 message_id INTEGER,
                 edge_type TEXT NOT NULL,
                 target_key TEXT NOT NULL,
                 detail TEXT,
                 created_at_ms INTEGER NOT NULL,
                 FOREIGN KEY(thread_id) REFERENCES threads(thread_id) ON DELETE CASCADE
             );
             CREATE INDEX IF NOT EXISTS idx_context_edges_thread ON context_edges(thread_id, edge_type, id DESC);
             CREATE INDEX IF NOT EXISTS idx_context_edges_target ON context_edges(edge_type, target_key, created_at_ms DESC);
             CREATE TABLE IF NOT EXISTS messages (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 thread_id TEXT NOT NULL,
                 role TEXT NOT NULL,
                 source TEXT NOT NULL,
                 content_raw TEXT NOT NULL,
                 content_folded TEXT NOT NULL,
                 tool_summary TEXT,
                 attachments_json TEXT NOT NULL DEFAULT '[]',
                 model TEXT,
                 reasoning_effort TEXT,
                 worked_ms INTEGER,
                 input_tokens INTEGER,
                 output_tokens INTEGER,
                 generation_ms INTEGER,
                 created_at_ms INTEGER NOT NULL,
                 FOREIGN KEY(thread_id) REFERENCES threads(thread_id) ON DELETE CASCADE
             );
             CREATE INDEX IF NOT EXISTS idx_messages_thread_id ON messages(thread_id, id);
             CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                 content_raw,
                 content_folded,
                 thread_id UNINDEXED,
                 source UNINDEXED
             );
             CREATE TABLE IF NOT EXISTS memory_index (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 tab TEXT NOT NULL,
                 tag TEXT NOT NULL DEFAULT '',
                 status TEXT NOT NULL DEFAULT 'active',
                 content_raw TEXT NOT NULL,
                 content_folded TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
                 content_raw,
                 content_folded,
                 tab UNINDEXED,
                 tag UNINDEXED
             );
             CREATE TABLE IF NOT EXISTS meta_kv (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS async_jobs (
                 id TEXT PRIMARY KEY,
                 thread_id TEXT NOT NULL,
                 origin_turn_id TEXT NOT NULL DEFAULT '',
                 purpose TEXT,
                 cmd TEXT NOT NULL,
                 workdir TEXT NOT NULL,
                 pid INTEGER,
                 status TEXT NOT NULL,
                 exit_code INTEGER,
                 output_tail TEXT NOT NULL DEFAULT '',
                 notify_each INTEGER NOT NULL DEFAULT 0,
                 continuation_json TEXT,
                 started_at_ms INTEGER NOT NULL,
                 finished_at_ms INTEGER,
                 elapsed_ms INTEGER,
                 timeout_secs INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_async_jobs_thread ON async_jobs(thread_id, started_at_ms DESC);
             CREATE INDEX IF NOT EXISTS idx_async_jobs_origin_turn ON async_jobs(origin_turn_id, started_at_ms ASC);",
        )
        .map_err(map_sqlite_err)?;
        let project_cols: std::collections::HashSet<String> = conn
            .prepare("PRAGMA table_info(projects)")
            .and_then(|mut stmt| {
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                let mut cols = std::collections::HashSet::new();
                for name in rows.flatten() {
                    cols.insert(name);
                }
                Ok(cols)
            })
            .map_err(map_sqlite_err)?;
        if !project_cols.contains("default_agent_id") {
            conn.execute("ALTER TABLE projects ADD COLUMN default_agent_id TEXT", [])
                .map_err(map_sqlite_err)?;
        }

        // Migration an toàn cho DB cũ chưa có cột project_id / agent_id / các cột phả hệ Fork trên bảng threads.
        let thread_cols: std::collections::HashSet<String> = conn
            .prepare("PRAGMA table_info(threads)")
            .and_then(|mut stmt| {
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                let mut cols = std::collections::HashSet::new();
                for name in rows.flatten() {
                    cols.insert(name);
                }
                Ok(cols)
            })
            .map_err(map_sqlite_err)?;
        for (col, ddl) in [
            (
                "project_id",
                "ALTER TABLE threads ADD COLUMN project_id TEXT",
            ),
            (
                "parent_thread_id",
                "ALTER TABLE threads ADD COLUMN parent_thread_id TEXT",
            ),
            (
                "forked_from_message_id",
                "ALTER TABLE threads ADD COLUMN forked_from_message_id INTEGER",
            ),
            (
                "forked_from_model",
                "ALTER TABLE threads ADD COLUMN forked_from_model TEXT",
            ),
            ("agent_id", "ALTER TABLE threads ADD COLUMN agent_id TEXT"),
        ] {
            if !thread_cols.contains(col) {
                conn.execute(ddl, []).map_err(map_sqlite_err)?;
            }
        }
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_threads_project_id ON threads(project_id, updated_at_ms DESC)",
            [],
        )
        .map_err(map_sqlite_err)?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_threads_agent_id ON threads(agent_id, updated_at_ms DESC)",
            [],
        )
        .map_err(map_sqlite_err)?;
        // Migration an toàn cho DB cũ chưa có cột token/generation_ms trên bảng messages.
        let message_cols: std::collections::HashSet<String> = conn
            .prepare("PRAGMA table_info(messages)")
            .and_then(|mut stmt| {
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                let mut cols = std::collections::HashSet::new();
                for name in rows.flatten() {
                    cols.insert(name);
                }
                Ok(cols)
            })
            .map_err(map_sqlite_err)?;
        for (col, ddl) in [
            (
                "input_tokens",
                "ALTER TABLE messages ADD COLUMN input_tokens INTEGER",
            ),
            (
                "output_tokens",
                "ALTER TABLE messages ADD COLUMN output_tokens INTEGER",
            ),
            (
                "generation_ms",
                "ALTER TABLE messages ADD COLUMN generation_ms INTEGER",
            ),
        ] {
            if !message_cols.contains(col) {
                conn.execute(ddl, []).map_err(map_sqlite_err)?;
            }
        }
        let _ = backfill_default_thread_titles(&conn);
        set_private_file_perm(&db_path);

        let store = Self {
            hub_home,
            db_path,
            conn: Mutex::new(conn),
        };
        let _ = store.migrate_legacy_threads_if_empty();
        let _ = store.sync_memory_index(false);
        Ok(store)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn migrate_legacy_threads_if_empty(&self) -> Result<(), HubError> {
        let legacy_path = self.hub_home.join(LEGACY_THREADS_FILE);
        if !legacy_path.is_file() {
            return Ok(());
        }
        let Ok(raw) = fs::read_to_string(&legacy_path) else {
            return Ok(());
        };
        let Ok(items) = serde_json::from_str::<Vec<AssistantThreadSummary>>(&raw) else {
            return Ok(());
        };
        if items.is_empty() {
            return Ok(());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM threads", [], |r| r.get(0))
            .map_err(map_sqlite_err)?;
        if count > 0 {
            return Ok(());
        }
        for item in items {
            let inferred_source = if item.thread_id.contains("cron:") {
                "cron"
            } else if item.thread_id.contains("tg:") || item.thread_id.contains("telegram") {
                "telegram"
            } else if !item.source.trim().is_empty() {
                item.source.as_str()
            } else {
                "api"
            };
            let _ = conn.execute(
                "INSERT OR IGNORE INTO threads
                 (thread_id, title, source, last_model, reasoning_effort, pinned, message_count, unlocked_tools_json, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '[]', ?8, ?9)",
                params![
                    item.thread_id,
                    item.title,
                    inferred_source,
                    item.last_model,
                    item.reasoning_effort,
                    i64::from(item.pinned),
                    item.message_count as i64,
                    if item.created_at_ms > 0 {
                        item.created_at_ms as i64
                    } else {
                        item.updated_at_ms as i64
                    },
                    item.updated_at_ms as i64,
                ],
            );
        }
        Ok(())
    }

    fn collect_memory_sources(&self) -> Vec<(String, PathBuf)> {
        let mem = MemoryFilesStore::new(&self.hub_home);
        let mut sources = vec![
            ("profile".to_string(), mem.file_path(MemoryTab::Profile)),
            (
                "preferences".to_string(),
                mem.file_path(MemoryTab::Preferences),
            ),
            ("notes".to_string(), mem.file_path(MemoryTab::Notes)),
        ];
        let agents_root = self.hub_home.join(crate::agents::AGENTS_DIR_NAME);
        if let Ok(entries) = fs::read_dir(&agents_root) {
            let mut agent_ids: Vec<String> = entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| crate::agents::sanitize_agent_id(name).is_ok())
                .collect();
            agent_ids.sort();
            for aid in agent_ids {
                let dir = agents_root.join(&aid).join(crate::memory::MEMORY_DIR_NAME);
                sources.push((format!("{aid}:playbook"), dir.join("playbook.md")));
                sources.push((format!("{aid}:notes"), dir.join("notes.md")));
            }
        }
        sources
    }

    fn compute_memory_fingerprint(&self) -> String {
        let mut parts = Vec::new();
        for (tab_key, p) in self.collect_memory_sources() {
            match fs::metadata(&p) {
                Ok(m) => {
                    let mtime = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    parts.push(format!("{tab_key}:{}:{mtime}", m.len()));
                }
                Err(_) => parts.push(format!("{tab_key}:missing")),
            }
        }
        parts.join("|")
    }

    /// Đồng bộ chỉ mục dẫn xuất `memory_index` + `memory_fts` từ các tệp Markdown (cả tầng chung lẫn từng chuyên gia).
    pub fn sync_memory_index(&self, force: bool) -> Result<(), HubError> {
        let fp = self.compute_memory_fingerprint();
        let sources = self.collect_memory_sources();
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        if !force {
            let prev: Option<String> = conn
                .query_row(
                    "SELECT value FROM meta_kv WHERE key = 'memory_fingerprint'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_sqlite_err)?;
            if prev.as_deref() == Some(fp.as_str()) {
                return Ok(());
            }
        }

        let now = unix_now_ms() as i64;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        tx.execute("DELETE FROM memory_fts", [])
            .map_err(map_sqlite_err)?;
        tx.execute("DELETE FROM memory_index", [])
            .map_err(map_sqlite_err)?;

        for (tab_str, p) in sources {
            if !p.is_file() {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&p) else {
                continue;
            };
            for line in raw.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || t.starts_with("<!--") {
                    continue;
                }
                let tag = extract_tag_from_line(t);
                let status = if t.to_ascii_lowercase().contains("[superseded]") {
                    "superseded"
                } else {
                    "active"
                };
                let folded = fold_vietnamese_search(t);
                tx.execute(
                    "INSERT INTO memory_index (tab, tag, status, content_raw, content_folded, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![tab_str, tag, status, t, folded, now],
                )
                .map_err(map_sqlite_err)?;
                let row_id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO memory_fts (rowid, content_raw, content_folded, tab, tag)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![row_id, t, folded, tab_str, tag],
                )
                .map_err(map_sqlite_err)?;
            }
        }
        tx.execute(
            "INSERT INTO meta_kv (key, value) VALUES ('memory_fingerprint', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![fp],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Tạo hoặc cập nhật thông tin luồng hội thoại (không ghi đè `source` gốc nếu luồng đã tồn tại).
    pub fn upsert_thread(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
    ) -> Result<AssistantThreadSummary, HubError> {
        self.upsert_thread_with_agent(thread_id, title, source, model, reasoning_effort, None)
    }

    pub fn upsert_thread_with_agent(
        &self,
        thread_id: &str,
        title: &str,
        source: &str,
        model: &str,
        reasoning_effort: Option<&str>,
        agent_id: Option<&str>,
    ) -> Result<AssistantThreadSummary, HubError> {
        let now = unix_now_ms() as i64;
        let effective_title = derive_thread_title_from_text(title, 80)
            .unwrap_or_else(|| "Cuộc trò chuyện mới".to_string());
        let clean_agent = agent_id.map(str::trim).filter(|s| !s.is_empty());
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        conn.execute(
            "INSERT INTO threads (thread_id, title, source, last_model, reasoning_effort, pinned, message_count, unlocked_tools_json, agent_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, '[]', ?6, ?7, ?7)
             ON CONFLICT(thread_id) DO UPDATE SET
                 last_model = excluded.last_model,
                 reasoning_effort = COALESCE(excluded.reasoning_effort, threads.reasoning_effort),
                 agent_id = COALESCE(excluded.agent_id, threads.agent_id),
                 updated_at_ms = excluded.updated_at_ms",
            params![thread_id, effective_title, source, model, reasoning_effort, clean_agent, now],
        )
        .map_err(map_sqlite_err)?;
        if !is_default_thread_title(&effective_title) {
            if let Some(current_title) = conn
                .query_row(
                    "SELECT title FROM threads WHERE thread_id = ?1",
                    params![thread_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(map_sqlite_err)?
            {
                if is_default_thread_title(&current_title)
                    || (is_placeholder_or_greeting_thread_title(&current_title)
                        && !is_placeholder_or_greeting_thread_title(&effective_title))
                {
                    conn.execute(
                        "UPDATE threads SET title = ?1 WHERE thread_id = ?2",
                        params![effective_title, thread_id],
                    )
                    .map_err(map_sqlite_err)?;
                }
            }
        }
        row_to_thread(&conn, thread_id)
    }

    /// Cập nhật tiêu đề, model, reasoning effort hoặc trạng thái ghim của thread.
    pub fn update_thread_meta(
        &self,
        thread_id: &str,
        title: Option<&str>,
        model: Option<&str>,
        reasoning_effort: Option<Option<&str>>,
        pinned: Option<bool>,
    ) -> Result<Option<AssistantThreadSummary>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT thread_id FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if exists.is_none() {
            return Ok(None);
        }
        if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
            let capped: String = t.chars().take(80).collect();
            conn.execute(
                "UPDATE threads SET title = ?1 WHERE thread_id = ?2",
                params![capped, thread_id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            conn.execute(
                "UPDATE threads SET last_model = ?1 WHERE thread_id = ?2",
                params![m, thread_id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(eff_opt) = reasoning_effort {
            conn.execute(
                "UPDATE threads SET reasoning_effort = ?1 WHERE thread_id = ?2",
                params![eff_opt, thread_id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(pin) = pinned {
            conn.execute(
                "UPDATE threads SET pinned = ?1 WHERE thread_id = ?2",
                params![i64::from(pin), thread_id],
            )
            .map_err(map_sqlite_err)?;
        }
        Ok(Some(row_to_thread(&conn, thread_id)?))
    }

    /// Gắn hoặc gỡ `project_id` cho một thread.
    pub fn set_thread_project(
        &self,
        thread_id: &str,
        project_id: Option<&str>,
    ) -> Result<Option<AssistantThreadSummary>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT thread_id FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if exists.is_none() {
            return Ok(None);
        }
        let clean_pid = project_id.map(str::trim).filter(|s| !s.is_empty());
        conn.execute(
            "UPDATE threads SET project_id = ?1 WHERE thread_id = ?2",
            params![clean_pid, thread_id],
        )
        .map_err(map_sqlite_err)?;
        Ok(Some(row_to_thread(&conn, thread_id)?))
    }

    /// Gắn hoặc gỡ chuyên gia (`agent_id`) cho một thread.
    pub fn set_thread_agent(
        &self,
        thread_id: &str,
        agent_id: Option<&str>,
    ) -> Result<Option<AssistantThreadSummary>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT thread_id FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if exists.is_none() {
            return Ok(None);
        }
        let clean_aid = agent_id.map(str::trim).filter(|s| !s.is_empty());
        conn.execute(
            "UPDATE threads SET agent_id = ?1 WHERE thread_id = ?2",
            params![clean_aid, thread_id],
        )
        .map_err(map_sqlite_err)?;
        Ok(Some(row_to_thread(&conn, thread_id)?))
    }

    /// Dọn tham chiếu khi người dùng xóa một chuyên gia tùy chỉnh.
    pub fn clear_deleted_agent_references(&self, agent_id: &str) -> Result<(), HubError> {
        let clean = agent_id.trim();
        if clean.is_empty() {
            return Ok(());
        }
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE projects SET default_agent_id = NULL WHERE default_agent_id = ?1",
            params![clean],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE threads SET agent_id = NULL WHERE agent_id = ?1",
            params![clean],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)
    }

    pub fn list_projects(&self) -> Result<Vec<AssistantProjectRecord>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, root_path, default_model, default_agent_id, pinned, created_at_ms, updated_at_ms
                 FROM projects
                 ORDER BY pinned DESC, updated_at_ms DESC",
            )
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], map_project_row)
            .map_err(map_sqlite_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(map_sqlite_err)?);
        }
        Ok(out)
    }

    pub fn get_project(&self, id: &str) -> Result<Option<AssistantProjectRecord>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        conn.query_row(
            "SELECT id, name, root_path, default_model, default_agent_id, pinned, created_at_ms, updated_at_ms
             FROM projects WHERE id = ?1",
            params![id],
            map_project_row,
        )
        .optional()
        .map_err(map_sqlite_err)
    }

    pub fn create_project(
        &self,
        name: &str,
        root_path: &str,
        default_model: Option<&str>,
    ) -> Result<AssistantProjectRecord, HubError> {
        self.create_project_with_agent(name, root_path, default_model, None)
    }

    pub fn create_project_with_agent(
        &self,
        name: &str,
        root_path: &str,
        default_model: Option<&str>,
        default_agent_id: Option<&str>,
    ) -> Result<AssistantProjectRecord, HubError> {
        let clean_root = root_path.trim();
        if clean_root.is_empty() {
            return Err(HubError::InvalidRequest(
                "Đường dẫn thư mục project không được để trống.".into(),
            ));
        }
        let fallback_name = Path::new(clean_root)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Project");
        let trimmed_name = name.trim();
        let final_name: String = if trimmed_name.is_empty() {
            fallback_name.chars().take(80).collect()
        } else {
            trimmed_name.chars().take(80).collect()
        };
        let model_opt = default_model.map(str::trim).filter(|s| !s.is_empty());
        let agent_opt = default_agent_id.map(str::trim).filter(|s| !s.is_empty());
        let id = format!("proj_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let now = unix_now_ms() as i64;
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let dup: Option<String> = conn
            .query_row(
                "SELECT id FROM projects WHERE root_path = ?1",
                params![clean_root],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if dup.is_some() {
            return Err(HubError::InvalidRequest(format!(
                "Thư mục project đã tồn tại trong danh sách: '{clean_root}'."
            )));
        }
        conn.execute(
            "INSERT INTO projects (id, name, root_path, default_model, default_agent_id, pinned, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6)",
            params![id, final_name, clean_root, model_opt, agent_opt, now],
        )
        .map_err(map_sqlite_err)?;
        row_to_project(&conn, &id)
    }

    pub fn update_project(
        &self,
        id: &str,
        name: Option<&str>,
        pinned: Option<bool>,
        default_model: Option<Option<&str>>,
    ) -> Result<Option<AssistantProjectRecord>, HubError> {
        self.update_project_with_agent(id, name, pinned, default_model, None)
    }

    pub fn update_project_with_agent(
        &self,
        id: &str,
        name: Option<&str>,
        pinned: Option<bool>,
        default_model: Option<Option<&str>>,
        default_agent_id: Option<Option<&str>>,
    ) -> Result<Option<AssistantProjectRecord>, HubError> {
        let now = unix_now_ms() as i64;
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let exists: Option<String> = conn
            .query_row("SELECT id FROM projects WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(map_sqlite_err)?;
        if exists.is_none() {
            return Ok(None);
        }
        if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
            let capped: String = n.chars().take(80).collect();
            conn.execute(
                "UPDATE projects SET name = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![capped, now, id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(pin) = pinned {
            conn.execute(
                "UPDATE projects SET pinned = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![i64::from(pin), now, id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(model_patch) = default_model {
            let clean = model_patch.map(str::trim).filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE projects SET default_model = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![clean, now, id],
            )
            .map_err(map_sqlite_err)?;
        }
        if let Some(agent_patch) = default_agent_id {
            let clean = agent_patch.map(str::trim).filter(|s| !s.is_empty());
            conn.execute(
                "UPDATE projects SET default_agent_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![clean, now, id],
            )
            .map_err(map_sqlite_err)?;
        }
        Ok(Some(row_to_project(&conn, id)?))
    }

    /// Xóa project và gỡ liên kết `project_id = NULL` trên mọi thread để không mất lịch sử chat.
    pub fn delete_project(&self, id: &str) -> Result<bool, HubError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE threads SET project_id = NULL WHERE project_id = ?1",
            params![id],
        )
        .map_err(map_sqlite_err)?;
        let affected = tx
            .execute("DELETE FROM projects WHERE id = ?1", params![id])
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(affected > 0)
    }

    pub fn get_thread(&self, thread_id: &str) -> Result<Option<AssistantThreadSummary>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        conn.query_row(
            "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
             FROM threads WHERE thread_id = ?1",
            params![thread_id],
            map_thread_row,
        )
        .optional()
        .map_err(map_sqlite_err)
    }

    pub fn list_threads(
        &self,
        source_filter: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Vec<AssistantThreadSummary> {
        let cap = limit.clamp(1, 2000) as i64;
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let src = source_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
        let q = query.map(str::trim).filter(|s| !s.is_empty());

        if let Some(q_raw) = q {
            let folded = fold_vietnamese_search(q_raw);
            let like_pat = format!("%{folded}%");
            let mut ids_from_fts = Vec::new();
            if let Some(fts_q) = build_safe_fts_query(q_raw) {
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT DISTINCT thread_id FROM messages_fts WHERE messages_fts MATCH ?1 LIMIT 500",
                ) {
                    if let Ok(rows) = stmt.query_map(params![fts_q], |r| r.get::<_, String>(0)) {
                        for id in rows.flatten() {
                            ids_from_fts.push(id);
                        }
                    }
                }
            }
            let Ok(mut stmt) = conn.prepare(
                "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
                 FROM threads
                 ORDER BY pinned DESC, updated_at_ms DESC",
            ) else {
                return Vec::new();
            };
            let Ok(rows) = stmt.query_map([], map_thread_row) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for item in rows.flatten() {
                if let Some(sf) = src {
                    if !item.source.eq_ignore_ascii_case(sf) {
                        continue;
                    }
                }
                let title_folded = fold_vietnamese_search(&item.title);
                let matched = title_folded.contains(&folded)
                    || item.thread_id.to_ascii_lowercase().contains(&folded)
                    || ids_from_fts.iter().any(|id| id == &item.thread_id)
                    || like_pat == "%%";
                if matched {
                    out.push(item);
                    if out.len() >= cap as usize {
                        break;
                    }
                }
            }
            return out;
        }

        let sql = if src.is_some() {
            "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
             FROM threads WHERE LOWER(source) = LOWER(?1)
             ORDER BY pinned DESC, updated_at_ms DESC LIMIT ?2"
        } else {
            "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
             FROM threads ORDER BY pinned DESC, updated_at_ms DESC LIMIT ?1"
        };
        let Ok(mut stmt) = conn.prepare(sql) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(sf) = src {
            if let Ok(rows) = stmt.query_map(params![sf, cap], map_thread_row) {
                for r in rows.flatten() {
                    out.push(r);
                }
            }
        } else if let Ok(rows) = stmt.query_map(params![cap], map_thread_row) {
            for r in rows.flatten() {
                out.push(r);
            }
        }
        out
    }

    pub fn delete_thread(&self, thread_id: &str) -> Result<bool, HubError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "DELETE FROM messages_fts WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(map_sqlite_err)?;
        let affected = tx
            .execute(
                "DELETE FROM threads WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(affected > 0)
    }

    /// Sao chép (fork) toàn bộ hoặc một phần lịch sử hội thoại sang một luồng Desktop mới độc lập.
    pub fn fork_thread(
        &self,
        source_thread_id: &str,
        up_to_message_id: Option<i64>,
        title_override: Option<&str>,
    ) -> Result<AssistantThreadSummary, HubError> {
        let now = unix_now_ms() as i64;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;

        type SourceThreadMeta = (
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
        );
        let src_row: Option<SourceThreadMeta> = tx
            .query_row(
                "SELECT title, last_model, reasoning_effort, unlocked_tools_json, project_id, agent_id
                 FROM threads WHERE thread_id = ?1",
                params![source_thread_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?;

        let Some((
            src_title,
            last_model,
            reasoning_effort,
            unlocked_tools_json,
            project_id,
            agent_id,
        )) = src_row
        else {
            return Err(HubError::InvalidRequest(
                "Không tìm thấy cuộc trò chuyện nguồn.".into(),
            ));
        };

        struct CopiedForkMessageRow {
            id: i64,
            role: String,
            source: String,
            content_raw: String,
            content_folded: String,
            tool_summary: Option<String>,
            attachments_json: String,
            model: Option<String>,
            reasoning_effort: Option<String>,
            worked_ms: Option<i64>,
            input_tokens: Option<i64>,
            output_tokens: Option<i64>,
            generation_ms: Option<i64>,
            created_at_ms: i64,
        }
        let map_copied_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<CopiedForkMessageRow> {
            Ok(CopiedForkMessageRow {
                id: r.get(0)?,
                role: r.get(1)?,
                source: r.get(2)?,
                content_raw: r.get(3)?,
                content_folded: r.get(4)?,
                tool_summary: r.get(5)?,
                attachments_json: r.get(6)?,
                model: r.get(7)?,
                reasoning_effort: r.get(8)?,
                worked_ms: r.get(9)?,
                input_tokens: r.get(10)?,
                output_tokens: r.get(11)?,
                generation_ms: r.get(12)?,
                created_at_ms: r.get(13)?,
            })
        };
        let mut copied: Vec<CopiedForkMessageRow> = Vec::new();
        if let Some(max_id) = up_to_message_id {
            let mut stmt = tx
                .prepare(
                    "SELECT id, role, source, content_raw, content_folded, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
                     FROM messages WHERE thread_id = ?1 AND id <= ?2
                     ORDER BY id ASC",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![source_thread_id, max_id], map_copied_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                copied.push(item);
            }
        } else {
            let mut stmt = tx
                .prepare(
                    "SELECT id, role, source, content_raw, content_folded, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
                     FROM messages WHERE thread_id = ?1
                     ORDER BY id ASC",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![source_thread_id], map_copied_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                copied.push(item);
            }
        }

        let effective_fork_msg_id: Option<i64> = copied.last().map(|row| row.id);
        let effective_fork_model: String = copied
            .iter()
            .rev()
            .find_map(|row| {
                row.model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| last_model.clone());
        let new_thread_id = format!(
            "assistant:desk_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let raw_title = if let Some(ov) = title_override.map(str::trim).filter(|s| !s.is_empty()) {
            ov.to_string()
        } else if src_title.starts_with("Fork: ") {
            src_title
        } else {
            format!("Fork: {src_title}")
        };
        let new_title: String = raw_title.chars().take(80).collect();
        let count = copied.len() as i64;

        tx.execute(
            "INSERT INTO threads (thread_id, title, source, last_model, reasoning_effort, pinned, message_count, unlocked_tools_json, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, 'desktop', ?3, ?4, 0, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
            params![
                new_thread_id,
                new_title,
                effective_fork_model,
                reasoning_effort,
                count,
                unlocked_tools_json,
                project_id,
                source_thread_id,
                effective_fork_msg_id,
                effective_fork_model,
                agent_id,
                now
            ],
        )
        .map_err(map_sqlite_err)?;

        let mut msg_id_map: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
        let mut last_new_msg_id: Option<i64> = None;
        for row in copied {
            let old_msg_id = row.id;
            let content_raw = row.content_raw;
            let content_folded = row.content_folded;
            let source = row.source;
            tx.execute(
                "INSERT INTO messages (thread_id, role, source, content_raw, content_folded, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    new_thread_id,
                    row.role,
                    source,
                    content_raw,
                    content_folded,
                    row.tool_summary,
                    row.attachments_json,
                    row.model,
                    row.reasoning_effort,
                    row.worked_ms,
                    row.input_tokens,
                    row.output_tokens,
                    row.generation_ms,
                    row.created_at_ms,
                ],
            )
            .map_err(map_sqlite_err)?;
            let new_msg_id = tx.last_insert_rowid();
            msg_id_map.insert(old_msg_id, new_msg_id);
            last_new_msg_id = Some(new_msg_id);
            tx.execute(
                "INSERT INTO messages_fts (rowid, content_raw, content_folded, thread_id, source)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    new_msg_id,
                    content_raw,
                    content_folded,
                    new_thread_id,
                    source
                ],
            )
            .map_err(map_sqlite_err)?;
        }

        // Sao chép các cạnh context_edges thuộc phần lịch sử đã fork (bỏ cạnh FORKED_FROM cũ).
        type CopiedEdgeRow = (Option<i64>, String, String, Option<String>, i64);
        let mut copied_edges: Vec<CopiedEdgeRow> = Vec::new();
        {
            let mut estmt = tx
                .prepare(
                    "SELECT message_id, edge_type, target_key, detail, created_at_ms
                     FROM context_edges
                     WHERE thread_id = ?1 AND edge_type != 'FORKED_FROM'
                     ORDER BY id ASC",
                )
                .map_err(map_sqlite_err)?;
            let mapped = estmt
                .query_map(params![source_thread_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                let keep = match (item.0, effective_fork_msg_id) {
                    (None, _) => true,
                    (Some(mid), Some(max_mid)) => mid <= max_mid,
                    (Some(_), None) => false,
                };
                if keep {
                    copied_edges.push(item);
                }
            }
        }
        for (old_mid, edge_type, target_key, detail, created_at_ms) in copied_edges {
            let mapped_mid = old_mid.and_then(|mid| msg_id_map.get(&mid).copied());
            if old_mid.is_some() && mapped_mid.is_none() {
                continue;
            }
            tx.execute(
                "INSERT INTO context_edges (thread_id, message_id, edge_type, target_key, detail, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![new_thread_id, mapped_mid, edge_type, target_key, detail, created_at_ms],
            )
            .map_err(map_sqlite_err)?;
        }
        // Ghi cạnh phả hệ FORKED_FROM trỏ thẳng về thread cha.
        tx.execute(
            "INSERT INTO context_edges (thread_id, message_id, edge_type, target_key, detail, created_at_ms)
             VALUES (?1, ?2, 'FORKED_FROM', ?3, ?4, ?5)",
            params![new_thread_id, last_new_msg_id, source_thread_id, effective_fork_model, now],
        )
        .map_err(map_sqlite_err)?;

        let summary = row_to_thread(&tx, &new_thread_id)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(summary)
    }

    /// Ghi tin nhắn mới vào `messages`, đồng bộ `messages_fts` và tăng `message_count`.
    pub fn append_message(
        &self,
        msg: NewAssistantMessage<'_>,
    ) -> Result<AssistantMessageRecord, HubError> {
        let now = unix_now_ms() as i64;
        let folded = fold_vietnamese_search(msg.content);
        let atts_json = serde_json::to_string(msg.attachments).unwrap_or_else(|_| "[]".to_string());
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;

        let auto_title = if msg.role == "user" {
            derive_thread_title_from_text(msg.content, 60)
        } else {
            None
        };
        let title_fallback = auto_title.as_deref().unwrap_or("Cuộc trò chuyện mới");
        tx.execute(
            "INSERT INTO threads (thread_id, title, source, last_model, reasoning_effort, pinned, message_count, unlocked_tools_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, '[]', ?6, ?6)
             ON CONFLICT(thread_id) DO NOTHING",
            params![
                msg.thread_id,
                title_fallback,
                msg.source,
                msg.model.unwrap_or("gemini/auto"),
                msg.reasoning_effort,
                now
            ],
        )
        .map_err(map_sqlite_err)?;
        if let Some(new_title) = auto_title.as_deref() {
            if let Some(current_title) = tx
                .query_row(
                    "SELECT title FROM threads WHERE thread_id = ?1",
                    params![msg.thread_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(map_sqlite_err)?
            {
                if is_default_thread_title(&current_title)
                    || (is_placeholder_or_greeting_thread_title(&current_title)
                        && !is_placeholder_or_greeting_thread_title(new_title))
                {
                    tx.execute(
                        "UPDATE threads SET title = ?1 WHERE thread_id = ?2",
                        params![new_title, msg.thread_id],
                    )
                    .map_err(map_sqlite_err)?;
                }
            }
        }

        tx.execute(
            "INSERT INTO messages (thread_id, role, source, content_raw, content_folded, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                msg.thread_id,
                msg.role,
                msg.source,
                msg.content,
                folded,
                msg.tool_summary,
                atts_json,
                msg.model,
                msg.reasoning_effort,
                msg.worked_ms.map(|v| v as i64),
                msg.input_tokens.map(|v| v as i64),
                msg.output_tokens.map(|v| v as i64),
                msg.generation_ms.map(|v| v as i64),
                now,
            ],
        )
        .map_err(map_sqlite_err)?;
        let msg_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO messages_fts (rowid, content_raw, content_folded, thread_id, source)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![msg_id, msg.content, folded, msg.thread_id, msg.source],
        )
        .map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE threads
             SET message_count = message_count + 1,
                 updated_at_ms = ?1,
                 last_model = COALESCE(?2, last_model)
             WHERE thread_id = ?3",
            params![now, msg.model, msg.thread_id],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;

        Ok(AssistantMessageRecord {
            id: msg_id,
            thread_id: msg.thread_id.to_string(),
            role: msg.role.to_string(),
            source: msg.source.to_string(),
            content: msg.content.to_string(),
            tool_summary: msg.tool_summary.map(str::to_string),
            attachments: msg.attachments.to_vec(),
            model: msg.model.map(str::to_string),
            reasoning_effort: msg.reasoning_effort.map(str::to_string),
            worked_ms: msg.worked_ms,
            input_tokens: msg.input_tokens,
            output_tokens: msg.output_tokens,
            generation_ms: msg.generation_ms,
            created_at_ms: now as u64,
        })
    }

    /// Lấy lịch sử tin nhắn theo thứ tự thời gian tăng dần (hỗ trợ phân trang `before_id`).
    pub fn list_messages(
        &self,
        thread_id: &str,
        before_id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<AssistantMessageRecord>, HubError> {
        let cap = limit.clamp(1, 200) as i64;
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let mut rows_out = Vec::new();
        if let Some(before) = before_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, thread_id, role, source, content_raw, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
                     FROM messages WHERE thread_id = ?1 AND id < ?2
                     ORDER BY id DESC LIMIT ?3",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![thread_id, before, cap], map_message_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                rows_out.push(item);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, thread_id, role, source, content_raw, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
                     FROM messages WHERE thread_id = ?1
                     ORDER BY id DESC LIMIT ?2",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![thread_id, cap], map_message_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                rows_out.push(item);
            }
        }
        rows_out.reverse();
        Ok(rows_out)
    }

    /// Lấy tin nhắn User đầu tiên của thread (giữ mục tiêu mở đầu cho hội thoại siêu dài > 200 tin).
    pub fn first_user_message(
        &self,
        thread_id: &str,
    ) -> Result<Option<AssistantMessageRecord>, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        conn.query_row(
            "SELECT id, thread_id, role, source, content_raw, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
             FROM messages WHERE thread_id = ?1 AND role = 'user'
             ORDER BY id ASC LIMIT 1",
            params![thread_id],
            map_message_row,
        )
        .optional()
        .map_err(map_sqlite_err)
    }

    /// Ghi nhận các cạnh đồ thị xác định (chống trùng theo `(edge_type, target_key)` trong cùng 1 lời gọi).
    pub fn record_context_edges(
        &self,
        thread_id: &str,
        message_id: Option<i64>,
        edges: &[ContextEdgeInput<'_>],
    ) -> Result<(), HubError> {
        if edges.is_empty() {
            return Ok(());
        }
        let now = unix_now_ms() as i64;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let tx = conn.transaction().map_err(map_sqlite_err)?;
        let mut seen = std::collections::HashSet::new();
        for edge in edges {
            let et = edge.edge_type.trim();
            let tk = edge.target_key.trim();
            if et.is_empty() || tk.is_empty() {
                continue;
            }
            if !seen.insert((et.to_string(), tk.to_ascii_lowercase())) {
                continue;
            }
            let target_clipped = truncate_chars(tk, 320);
            let detail_clipped = edge
                .detail
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 300));
            tx.execute(
                "INSERT INTO context_edges (thread_id, message_id, edge_type, target_key, detail, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![thread_id, message_id, et, target_clipped, detail_clipped, now],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Lần ngược chuỗi phả hệ `parent_thread_id` tối đa `max_depth.min(6)` cấp (chống chu trình).
    pub fn get_thread_lineage(
        &self,
        thread_id: &str,
        max_depth: usize,
    ) -> Vec<AssistantThreadSummary> {
        let cap = max_depth.min(6);
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let mut visited = std::collections::HashSet::new();
        let mut cur_id = thread_id.trim().to_string();
        let mut chain = Vec::new();
        for _ in 0..=cap {
            if cur_id.is_empty() || !visited.insert(cur_id.clone()) {
                break;
            }
            let Ok(Some(th)) = conn
                .query_row(
                    "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
                     FROM threads WHERE thread_id = ?1",
                    params![cur_id],
                    map_thread_row,
                )
                .optional()
            else {
                break;
            };
            let next_parent = th.parent_thread_id.clone();
            chain.push(th);
            match next_parent {
                Some(p) => cur_id = p,
                None => break,
            }
        }
        chain
    }

    /// Gom bản đồ tệp đã sửa / đã đọc / lỗi gần đây từ `context_edges` của thread.
    pub fn summarize_thread_artifact_graph(
        &self,
        thread_id: &str,
        max_items_per_kind: usize,
    ) -> ThreadArtifactGraphSummary {
        let mut out = ThreadArtifactGraphSummary::default();
        let cap = max_items_per_kind.clamp(1, 20);
        let Ok(conn) = self.conn.lock() else {
            return out;
        };
        let fetch_kind = |edge_type: &str, include_msg: bool| -> Vec<String> {
            let Ok(mut stmt) = conn.prepare(
                "SELECT target_key, message_id FROM context_edges
                 WHERE thread_id = ?1 AND edge_type = ?2
                 ORDER BY id DESC LIMIT 120",
            ) else {
                return Vec::new();
            };
            let Ok(rows) = stmt.query_map(params![thread_id, edge_type], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            }) else {
                return Vec::new();
            };
            let mut seen = std::collections::HashSet::new();
            let mut items = Vec::new();
            for (target, mid) in rows.flatten() {
                if !seen.insert(target.to_ascii_lowercase()) {
                    continue;
                }
                if include_msg {
                    if let Some(m) = mid {
                        items.push(format!("{target} (#{m})"));
                    } else {
                        items.push(target);
                    }
                } else {
                    items.push(target);
                }
                if items.len() >= cap {
                    break;
                }
            }
            items
        };
        out.modified_files = fetch_kind("MODIFIED_FILE", false);
        out.read_files = fetch_kind("READ_FILE", false);
        out.recent_errors = fetch_kind("TOOL_ERROR", true);
        out
    }

    /// Tìm các tin nhắn chạm tới một tệp/lệnh qua bảng đồ thị `context_edges` (tùy chọn xuyên nhánh cha).
    pub fn search_messages_by_artifact(
        &self,
        target_query: &str,
        thread_filter: Option<&str>,
        include_ancestors: bool,
        limit: usize,
    ) -> Result<Vec<AssistantMessageRecord>, HubError> {
        let q = target_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let cap = limit.clamp(1, 20);
        let scope = self.collect_lineage_scope(thread_filter, include_ancestors);
        let like_pat = format!("%{q}%");
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let mut results: Vec<AssistantMessageRecord> = Vec::new();
        let mut seen_msg_ids = std::collections::HashSet::new();

        if scope.is_empty() {
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT m.id, m.thread_id, m.role, m.source, m.content_raw, m.tool_summary, m.attachments_json, m.model, m.reasoning_effort, m.worked_ms, m.input_tokens, m.output_tokens, m.generation_ms, m.created_at_ms
                     FROM context_edges e
                     JOIN messages m ON m.id = e.message_id
                     WHERE LOWER(e.target_key) LIKE ?1
                       AND e.edge_type IN ('MODIFIED_FILE', 'READ_FILE', 'RAN_CMD', 'TOOL_ERROR')
                     ORDER BY m.created_at_ms DESC, m.id DESC
                     LIMIT ?2",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![like_pat, cap as i64], map_message_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                if seen_msg_ids.insert(item.id) {
                    results.push(item);
                }
            }
            return Ok(results);
        }

        for (tid, max_mid) in scope {
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT m.id, m.thread_id, m.role, m.source, m.content_raw, m.tool_summary, m.attachments_json, m.model, m.reasoning_effort, m.worked_ms, m.input_tokens, m.output_tokens, m.generation_ms, m.created_at_ms
                     FROM context_edges e
                     JOIN messages m ON m.id = e.message_id
                     WHERE e.thread_id = ?1
                       AND (?2 IS NULL OR m.id <= ?2)
                       AND LOWER(e.target_key) LIKE ?3
                       AND e.edge_type IN ('MODIFIED_FILE', 'READ_FILE', 'RAN_CMD', 'TOOL_ERROR')
                     ORDER BY m.created_at_ms DESC, m.id DESC
                     LIMIT ?4",
                )
                .map_err(map_sqlite_err)?;
            let mapped = stmt
                .query_map(params![tid, max_mid, like_pat, cap as i64], map_message_row)
                .map_err(map_sqlite_err)?;
            for item in mapped.flatten() {
                if seen_msg_ids.insert(item.id) {
                    results.push(item);
                }
            }
        }
        results.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        results.truncate(cap);
        Ok(results)
    }

    fn collect_lineage_scope(
        &self,
        thread_filter: Option<&str>,
        include_ancestors: bool,
    ) -> Vec<(String, Option<i64>)> {
        let Some(tf) = thread_filter.map(str::trim).filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        if !include_ancestors {
            return vec![(tf.to_string(), None)];
        }
        let chain = self.get_thread_lineage(tf, 6);
        if chain.is_empty() {
            return vec![(tf.to_string(), None)];
        }
        let mut scope = Vec::with_capacity(chain.len());
        let mut pending_max_mid: Option<i64> = None;
        for th in chain {
            scope.push((th.thread_id, pending_max_mid));
            pending_max_mid = th.forked_from_message_id;
        }
        scope
    }

    /// Đọc cửa sổ ±`radius` tin nhắn quanh `around_message_id` (chế độ L2 của `session_search`).
    pub fn read_message_window(
        &self,
        thread_id: &str,
        around_message_id: i64,
        radius: usize,
    ) -> Result<Vec<AssistantMessageRecord>, HubError> {
        let r = radius.clamp(1, 10) as i64;
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, thread_id, role, source, content_raw, tool_summary, attachments_json, model, reasoning_effort, worked_ms, input_tokens, output_tokens, generation_ms, created_at_ms
                 FROM messages
                 WHERE thread_id = ?1 AND id BETWEEN ?2 AND ?3
                 ORDER BY id ASC",
            )
            .map_err(map_sqlite_err)?;
        let mut out = Vec::new();
        let mapped = stmt
            .query_map(
                params![
                    thread_id,
                    around_message_id.saturating_sub(r),
                    around_message_id.saturating_add(r)
                ],
                map_message_row,
            )
            .map_err(map_sqlite_err)?;
        for mut item in mapped.flatten() {
            item.content = truncate_chars(&item.content, MAX_SEARCH_CONTENT_CHARS);
            out.push(item);
        }
        Ok(out)
    }

    pub fn load_unlocked_tools(&self, thread_id: &str) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        conn.query_row(
            "SELECT unlocked_tools_json FROM threads WHERE thread_id = ?1",
            params![thread_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
    }

    pub fn save_unlocked_tools(&self, thread_id: &str, tools: &[String]) {
        let Ok(json_str) = serde_json::to_string(tools) else {
            return;
        };
        let Ok(conn) = self.conn.lock() else {
            return;
        };
        let _ = conn.execute(
            "UPDATE threads SET unlocked_tools_json = ?1 WHERE thread_id = ?2",
            params![json_str, thread_id],
        );
    }

    pub fn search_memory_fts(
        &self,
        query: &str,
        tab_filter: Option<MemoryTab>,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySearchHit>, HubError> {
        self.search_memory_fts_scoped(query, None, tab_filter, tag_filter, limit)
    }

    /// Tìm kiếm FTS5 trong bộ nhớ 2 tầng, có cô lập theo `agent_id` (`None` / `"all"` = toàn cục, `"shared"` = chỉ `profile`, `<agent_id>` = `profile` + bộ nhớ riêng của chuyên gia đó).
    pub fn search_memory_fts_scoped(
        &self,
        query: &str,
        agent_id: Option<&str>,
        tab_filter: Option<MemoryTab>,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySearchHit>, HubError> {
        self.sync_memory_index(false)?;
        let cap = limit.clamp(1, 30);
        let scope_clean = agent_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(str::to_ascii_lowercase);
        let tag_clean = tag_filter
            .map(|s| s.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let uses_legacy_root = scope_clean
            .as_deref()
            .filter(|sc| *sc != "shared")
            .is_some_and(|sc| {
                crate::agents::AgentsStore::new(&self.hub_home)
                    .find(sc)
                    .ok()
                    .flatten()
                    .is_some_and(|a| a.use_root_memory)
            });

        let tab_matches = |row_tab: &str| -> bool {
            let rt = row_tab.trim().to_ascii_lowercase();
            if let Some(ref sc) = scope_clean {
                if sc == "shared" {
                    if rt != "profile" {
                        return false;
                    }
                } else {
                    let prefix = format!("{sc}:");
                    let is_default_legacy =
                        uses_legacy_root && (rt == "notes" || rt == "preferences");
                    if rt != "profile" && !rt.starts_with(&prefix) && !is_default_legacy {
                        return false;
                    }
                }
            }
            if let Some(tf) = tab_filter {
                match tf {
                    MemoryTab::Profile => rt == "profile",
                    MemoryTab::Preferences => rt == "preferences" || rt.ends_with(":playbook"),
                    MemoryTab::Notes => rt == "notes" || rt.ends_with(":notes"),
                }
            } else {
                true
            }
        };

        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;

        let fetch_cap = (cap * 6).max(60) as i64;
        let Some(fts_q) = build_safe_fts_query(query) else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, tab, tag, status, content_raw, updated_at_ms
                     FROM memory_index
                     WHERE (?1 IS NULL OR tag = ?1)
                     ORDER BY id DESC LIMIT ?2",
                )
                .map_err(map_sqlite_err)?;
            let mut out = Vec::new();
            let rows = stmt
                .query_map(params![tag_clean, fetch_cap], |r| {
                    Ok(MemorySearchHit {
                        entry_id: r.get(0)?,
                        tab: r.get(1)?,
                        tag: r.get(2)?,
                        status: r.get(3)?,
                        content: truncate_chars(&r.get::<_, String>(4)?, MAX_SEARCH_CONTENT_CHARS),
                        updated_at_ms: r.get::<_, i64>(5)?.max(0) as u64,
                    })
                })
                .map_err(map_sqlite_err)?;
            for item in rows.flatten() {
                if tab_matches(&item.tab) {
                    out.push(item);
                    if out.len() >= cap {
                        break;
                    }
                }
            }
            return Ok(out);
        };

        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.tab, m.tag, m.status, m.content_raw, m.updated_at_ms, bm25(memory_fts) AS rank
                 FROM memory_fts
                 JOIN memory_index m ON m.id = memory_fts.rowid
                 WHERE memory_fts MATCH ?1
                   AND (?2 IS NULL OR m.tag = ?2)
                 ORDER BY CASE WHEN m.status = 'active' THEN 0 ELSE 1 END ASC, rank ASC, m.id DESC
                 LIMIT ?3",
            )
            .map_err(map_sqlite_err)?;
        let mut out = Vec::new();
        let rows = stmt
            .query_map(params![fts_q, tag_clean, fetch_cap], |r| {
                Ok(MemorySearchHit {
                    entry_id: r.get(0)?,
                    tab: r.get(1)?,
                    tag: r.get(2)?,
                    status: r.get(3)?,
                    content: truncate_chars(&r.get::<_, String>(4)?, MAX_SEARCH_CONTENT_CHARS),
                    updated_at_ms: r.get::<_, i64>(5)?.max(0) as u64,
                })
            })
            .map_err(map_sqlite_err)?;
        for item in rows.flatten() {
            if tab_matches(&item.tab) {
                out.push(item);
                if out.len() >= cap {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub fn search_sessions_fts(
        &self,
        query: &str,
        thread_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, HubError> {
        self.search_sessions_with_lineage(query, thread_filter, false, limit)
    }

    pub fn search_sessions_with_lineage(
        &self,
        query: &str,
        thread_filter: Option<&str>,
        include_ancestors: bool,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, HubError> {
        let cap = limit.clamp(1, 20);
        let Some(fts_q) = build_safe_fts_query(query) else {
            return Ok(Vec::new());
        };
        let scope = self.collect_lineage_scope(thread_filter, include_ancestors);
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;

        let now = unix_now_ms() as f64;
        let mut scored: Vec<(f64, SessionSearchHit)> = Vec::new();
        let mut seen_msg_ids = std::collections::HashSet::new();

        let map_hit = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(f64, SessionSearchHit)> {
            let rank: f64 = r.get(9)?;
            let created_ms = r.get::<_, i64>(8)?.max(0) as u64;
            let source: String = r.get(4)?;
            let raw: String = r.get(5)?;
            let atts_raw: String = r.get(7)?;
            let attachments: Vec<ChatAttachment> =
                serde_json::from_str(&atts_raw).unwrap_or_default();
            Ok((
                rank,
                SessionSearchHit {
                    message_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    thread_title: r.get(2)?,
                    role: r.get(3)?,
                    source,
                    snippet: truncate_chars(&raw, MAX_SEARCH_CONTENT_CHARS),
                    tool_summary: r.get(6)?,
                    attachments,
                    created_at_ms: created_ms,
                },
            ))
        };

        let mut push_scored = |bm25: f64, hit: SessionSearchHit, lineage_penalty: f64| {
            if !seen_msg_ids.insert(hit.message_id) {
                return;
            }
            let mut score = -bm25 - lineage_penalty;
            let age_days = ((now - hit.created_at_ms as f64).max(0.0)) / 86_400_000.0;
            score += (1.0 / (1.0 + age_days / 7.0)) * 0.8;
            if hit.source.eq_ignore_ascii_case("cron") {
                score -= 10.0;
            }
            scored.push((score, hit));
        };

        if scope.is_empty() {
            let mut stmt = conn
                .prepare(
                    "SELECT m.id, m.thread_id, t.title, m.role, m.source, m.content_raw, m.tool_summary, m.attachments_json, m.created_at_ms, bm25(messages_fts) AS rank
                     FROM messages_fts
                     JOIN messages m ON m.id = messages_fts.rowid
                     JOIN threads t ON t.thread_id = m.thread_id
                     WHERE messages_fts MATCH ?1
                     LIMIT 80",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![fts_q], map_hit)
                .map_err(map_sqlite_err)?;
            for (bm25, hit) in rows.flatten() {
                push_scored(bm25, hit, 0.0);
            }
        } else {
            for (depth, (tid, max_mid)) in scope.into_iter().enumerate() {
                let mut stmt = conn
                    .prepare(
                        "SELECT m.id, m.thread_id, t.title, m.role, m.source, m.content_raw, m.tool_summary, m.attachments_json, m.created_at_ms, bm25(messages_fts) AS rank
                         FROM messages_fts
                         JOIN messages m ON m.id = messages_fts.rowid
                         JOIN threads t ON t.thread_id = m.thread_id
                         WHERE messages_fts MATCH ?1
                           AND m.thread_id = ?2
                           AND (?3 IS NULL OR m.id <= ?3)
                         LIMIT 40",
                    )
                    .map_err(map_sqlite_err)?;
                let rows = stmt
                    .query_map(params![fts_q, tid, max_mid], map_hit)
                    .map_err(map_sqlite_err)?;
                let penalty = (depth as f64) * 0.25;
                for (bm25, hit) in rows.flatten() {
                    push_scored(bm25, hit, penalty);
                }
            }
        }

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.1.created_at_ms.cmp(&a.1.created_at_ms))
        });

        Ok(scored.into_iter().take(cap).map(|(_, h)| h).collect())
    }

    /// Lưu hoặc cập nhật một bản ghi tác vụ nền `async_exec` vào SQLite.
    pub fn upsert_async_job(&self, row: &PersistedAsyncJobRow) -> Result<(), HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        conn.execute(
            "INSERT INTO async_jobs (
                id, thread_id, origin_turn_id, purpose, cmd, workdir, pid, status,
                exit_code, output_tail, notify_each, continuation_json,
                started_at_ms, finished_at_ms, elapsed_ms, timeout_secs
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16
            )
            ON CONFLICT(id) DO UPDATE SET
                thread_id = excluded.thread_id,
                origin_turn_id = excluded.origin_turn_id,
                purpose = excluded.purpose,
                cmd = excluded.cmd,
                workdir = excluded.workdir,
                pid = excluded.pid,
                status = excluded.status,
                exit_code = excluded.exit_code,
                output_tail = excluded.output_tail,
                notify_each = excluded.notify_each,
                continuation_json = excluded.continuation_json,
                started_at_ms = excluded.started_at_ms,
                finished_at_ms = excluded.finished_at_ms,
                elapsed_ms = excluded.elapsed_ms,
                timeout_secs = excluded.timeout_secs",
            params![
                row.id,
                row.thread_id,
                row.origin_turn_id,
                row.purpose,
                row.cmd,
                row.workdir,
                row.pid.map(i64::from),
                row.status,
                row.exit_code,
                row.output_tail,
                i32::from(row.notify_each),
                row.continuation_json,
                row.started_at_ms as i64,
                row.finished_at_ms.map(|v| v as i64),
                row.elapsed_ms.map(|v| v as i64),
                row.timeout_secs as i64,
            ],
        )
        .map_err(map_sqlite_err)?;
        Ok(())
    }

    /// Liệt kê các tác vụ nền mới nhất (có thể lọc theo `thread_id`).
    pub fn list_async_jobs(
        &self,
        thread_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<PersistedAsyncJobRow>, HubError> {
        let cap = limit.clamp(1, 200) as i64;
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<PersistedAsyncJobRow> {
            Ok(PersistedAsyncJobRow {
                id: r.get(0)?,
                thread_id: r.get(1)?,
                origin_turn_id: r.get(2)?,
                purpose: r.get(3)?,
                cmd: r.get(4)?,
                workdir: r.get(5)?,
                pid: r
                    .get::<_, Option<i64>>(6)?
                    .and_then(|v| u32::try_from(v).ok()),
                status: r.get(7)?,
                exit_code: r.get(8)?,
                output_tail: r.get(9)?,
                notify_each: r.get::<_, i64>(10)? != 0,
                continuation_json: r.get(11)?,
                started_at_ms: r.get::<_, i64>(12)?.max(0) as u64,
                finished_at_ms: r.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                elapsed_ms: r.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u64),
                timeout_secs: r.get::<_, i64>(15)?.max(0) as u64,
            })
        };
        let mut out = Vec::new();
        if let Some(tid) = thread_filter.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = conn
                .prepare(
                    "SELECT id, thread_id, origin_turn_id, purpose, cmd, workdir, pid, status,
                            exit_code, output_tail, notify_each, continuation_json,
                            started_at_ms, finished_at_ms, elapsed_ms, timeout_secs
                     FROM async_jobs
                     WHERE thread_id = ?1
                     ORDER BY started_at_ms DESC
                     LIMIT ?2",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![tid, cap], map_row)
                .map_err(map_sqlite_err)?;
            for row in rows.flatten() {
                out.push(row);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, thread_id, origin_turn_id, purpose, cmd, workdir, pid, status,
                            exit_code, output_tail, notify_each, continuation_json,
                            started_at_ms, finished_at_ms, elapsed_ms, timeout_secs
                     FROM async_jobs
                     ORDER BY started_at_ms DESC
                     LIMIT ?1",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![cap], map_row)
                .map_err(map_sqlite_err)?;
            for row in rows.flatten() {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// Chuyển mọi job nền còn kẹt ở trạng thái `running` từ phiên trước sang `interrupted`.
    pub fn mark_stale_running_async_jobs_interrupted(
        &self,
        now_ms: u64,
    ) -> Result<usize, HubError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| HubError::Internal("Khóa assistant.db bị poison.".into()))?;
        let note = "Ứng dụng đã khởi động lại trong khi tác vụ nền đang chạy.";
        let updated = conn
            .execute(
                "UPDATE async_jobs
                 SET status = 'interrupted',
                     finished_at_ms = ?1,
                     output_tail = CASE
                         WHEN TRIM(output_tail) = '' THEN ?2
                         ELSE output_tail || char(10) || ?2
                     END
                 WHERE status = 'running'",
                params![now_ms as i64, note],
            )
            .map_err(map_sqlite_err)?;
        Ok(updated)
    }
}

fn map_project_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantProjectRecord> {
    Ok(AssistantProjectRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        root_path: r.get(2)?,
        default_model: r.get(3)?,
        default_agent_id: r.get(4)?,
        pinned: r.get::<_, i64>(5)? != 0,
        created_at_ms: r.get::<_, i64>(6)?.max(0) as u64,
        updated_at_ms: r.get::<_, i64>(7)?.max(0) as u64,
    })
}

fn row_to_project(conn: &Connection, id: &str) -> Result<AssistantProjectRecord, HubError> {
    conn.query_row(
        "SELECT id, name, root_path, default_model, default_agent_id, pinned, created_at_ms, updated_at_ms
         FROM projects WHERE id = ?1",
        params![id],
        map_project_row,
    )
    .map_err(map_sqlite_err)
}

fn map_thread_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantThreadSummary> {
    Ok(AssistantThreadSummary {
        thread_id: r.get(0)?,
        title: r.get(1)?,
        source: r.get(2)?,
        last_model: r.get(3)?,
        reasoning_effort: r.get(4)?,
        pinned: r.get::<_, i64>(5)? != 0,
        message_count: r.get::<_, i64>(6)?.max(0) as u64,
        project_id: r.get(7)?,
        parent_thread_id: r.get(8)?,
        forked_from_message_id: r.get(9)?,
        forked_from_model: r.get(10)?,
        agent_id: r.get(11)?,
        created_at_ms: r.get::<_, i64>(12)?.max(0) as u64,
        updated_at_ms: r.get::<_, i64>(13)?.max(0) as u64,
    })
}

fn row_to_thread(conn: &Connection, thread_id: &str) -> Result<AssistantThreadSummary, HubError> {
    conn.query_row(
        "SELECT thread_id, title, source, last_model, reasoning_effort, pinned, message_count, project_id, parent_thread_id, forked_from_message_id, forked_from_model, agent_id, created_at_ms, updated_at_ms
         FROM threads WHERE thread_id = ?1",
        params![thread_id],
        map_thread_row,
    )
    .map_err(map_sqlite_err)
}

fn map_message_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AssistantMessageRecord> {
    let atts_raw: String = r.get(6)?;
    let attachments: Vec<ChatAttachment> = serde_json::from_str(&atts_raw).unwrap_or_default();
    Ok(AssistantMessageRecord {
        id: r.get(0)?,
        thread_id: r.get(1)?,
        role: r.get(2)?,
        source: r.get(3)?,
        content: r.get(4)?,
        tool_summary: r.get(5)?,
        attachments,
        model: r.get(7)?,
        reasoning_effort: r.get(8)?,
        worked_ms: r.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
        input_tokens: r.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u64),
        output_tokens: r.get::<_, Option<i64>>(11)?.map(|v| v.max(0) as u64),
        generation_ms: r.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
        created_at_ms: r.get::<_, i64>(13)?.max(0) as u64,
    })
}

/// Triển khai mặc định `MemorySearchBackend` bằng SQLite FTS5.
pub struct SqliteFts5Backend {
    store: Arc<AssistantStore>,
}

impl SqliteFts5Backend {
    pub fn new(store: Arc<AssistantStore>) -> Self {
        Self { store }
    }
}

impl MemorySearchBackend for SqliteFts5Backend {
    fn search_memory(
        &self,
        query: &str,
        tab_filter: Option<MemoryTab>,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySearchHit>, HubError> {
        self.store
            .search_memory_fts(query, tab_filter, tag_filter, limit)
    }

    fn search_sessions(
        &self,
        query: &str,
        thread_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, HubError> {
        self.store.search_sessions_fts(query, thread_filter, limit)
    }
}

/// Kiểm tra tiêu đề có phải placeholder mặc định chưa được đặt tên hay không.
pub fn is_default_thread_title(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    lower.is_empty()
        || matches!(
            lower.as_str(),
            "cuộc trò chuyện mới" | "new conversation" | "new chat"
        )
}

/// Kiểm tra tiêu đề là placeholder mặc định hoặc lời chào ngắn ở Turn 1 (sẵn sàng nâng cấp ở lượt sau).
pub fn is_placeholder_or_greeting_thread_title(title: &str) -> bool {
    if is_default_thread_title(title) {
        return true;
    }
    let normalized = title
        .trim()
        .trim_end_matches(['!', '.', ',', '?', '…', '~', ' '])
        .to_lowercase();
    matches!(
        normalized.as_str(),
        "xin chào"
            | "xin chao"
            | "chào"
            | "chao"
            | "chào bạn"
            | "chao ban"
            | "hi"
            | "hello"
            | "hey"
            | "alo"
    )
}

/// Sinh tiêu đề 1 dòng gọn gàng từ nội dung tin nhắn đầu tiên (cắt theo ký tự Unicode, nối `…`).
pub fn derive_thread_title_from_text(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let total_chars = collapsed.chars().count();
    if total_chars <= max_chars {
        return Some(collapsed);
    }
    let head: String = collapsed.chars().take(max_chars).collect();
    Some(format!("{}…", head.trim_end()))
}

/// Idempotent: điền lại tiêu đề từ tin nhắn user đầu tiên cho các thread cũ còn giữ placeholder mặc định.
fn backfill_default_thread_titles(conn: &Connection) -> Result<(), HubError> {
    let mut stmt = conn
        .prepare("SELECT thread_id, title FROM threads")
        .map_err(map_sqlite_err)?;
    let candidates: Vec<String> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(map_sqlite_err)?
        .filter_map(|res| res.ok())
        .filter(|(_, title)| is_default_thread_title(title))
        .map(|(tid, _)| tid)
        .collect();
    drop(stmt);

    for tid in candidates {
        let first_user_msg: Option<String> = conn
            .query_row(
                "SELECT content_raw FROM messages
                 WHERE thread_id = ?1 AND role = 'user' AND TRIM(content_raw) != ''
                 ORDER BY id ASC LIMIT 1",
                params![tid],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;
        if let Some(content) = first_user_msg {
            if let Some(derived) = derive_thread_title_from_text(&content, 60) {
                conn.execute(
                    "UPDATE threads SET title = ?1 WHERE thread_id = ?2",
                    params![derived, tid],
                )
                .map_err(map_sqlite_err)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn folds_vietnamese_searches_fts5_and_demotes_cron() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-store-{}", Uuid::new_v4()));
        let store = AssistantStore::open(&tmp).expect("open store");

        assert_eq!(
            fold_vietnamese_search("Lịch họp ĐẶC BIỆT"),
            "lich hop dac biet"
        );

        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:cron:daily",
                role: "assistant",
                source: "cron",
                content: "Báo cáo tự động: lịch họp sáng mai lúc 9h với team backend",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: Some(1200),
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append cron");

        store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:tg:1",
                role: "user",
                source: "telegram",
                content: "Nhắc mình lịch họp sáng mai với anh Minh nhé",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append tg");

        let hits = store
            .search_sessions_fts("lich hop", None, 10)
            .expect("fts search");
        assert_eq!(hits.len(), 2);
        // Phiên chat tương tác (telegram) phải xếp trên cron dù cron có cùng từ khóa.
        assert_eq!(hits[0].source, "telegram");
        assert_eq!(hits[1].source, "cron");

        let win = store
            .read_message_window("assistant:tg:1", hits[0].message_id, 2)
            .expect("window");
        assert_eq!(win.len(), 1);

        // Di trú unlocked tools
        store.save_unlocked_tools("assistant:tg:1", &["mcp__demo__ping".to_string()]);
        assert_eq!(
            store.load_unlocked_tools("assistant:tg:1"),
            vec!["mcp__demo__ping".to_string()]
        );

        // Xóa thread đã có tin nhắn không được lỗi FTS5 và không còn xuất hiện khi tìm lại.
        assert!(store
            .delete_thread("assistant:tg:1")
            .expect("delete thread"));
        let after_delete = store
            .search_sessions_fts("lich hop", None, 10)
            .expect("fts search after delete");
        assert!(after_delete.iter().all(|h| h.thread_id != "assistant:tg:1"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn migrates_legacy_threads_and_indexes_memory_markdown() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-store-mig-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let legacy = serde_json::json!([
            {
                "threadId": "assistant:tg:42",
                "title": "Chat cũ",
                "lastModel": "gemini/auto",
                "messageCount": 3,
                "updatedAtMs": 1700000000000u64
            }
        ]);
        fs::write(tmp.join(LEGACY_THREADS_FILE), legacy.to_string()).expect("write legacy");

        let mem = MemoryFilesStore::new(&tmp);
        mem.write_memory_file(
            MemoryTab::Notes,
            "# Notes\n- [2026-12-22] [#work] Ưu tiên hoàn thiện giao diện chat Desktop\n",
        )
        .expect("write notes");

        let store = AssistantStore::open(&tmp).expect("open store");
        let threads = store.list_threads(None, None, 20);
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].thread_id, "assistant:tg:42");
        assert_eq!(threads[0].source, "telegram");

        let mem_hits = store
            .search_memory_fts("giao dien", Some(MemoryTab::Notes), Some("work"), 5)
            .expect("mem search");
        assert_eq!(mem_hits.len(), 1);
        assert_eq!(mem_hits[0].tag, "work");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn projects_crud_detach_on_delete_and_legacy_thread_migration() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-store-proj-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        // Giả lập DB cũ chưa có cột project_id và chưa có bảng projects.
        {
            let db_path = tmp.join(ASSISTANT_DB_FILE);
            let conn = Connection::open(&db_path).expect("open raw sqlite");
            conn.execute_batch(
                "CREATE TABLE threads (
                    thread_id TEXT PRIMARY KEY,
                    title TEXT NOT NULL,
                    source TEXT NOT NULL DEFAULT 'desktop',
                    last_model TEXT NOT NULL,
                    reasoning_effort TEXT,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    message_count INTEGER NOT NULL DEFAULT 0,
                    unlocked_tools_json TEXT NOT NULL DEFAULT '[]',
                    created_at_ms INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                INSERT INTO threads VALUES ('assistant:legacy_1', 'Cũ', 'desktop', 'gemini/auto', NULL, 0, 1, '[]', 1000, 1000);",
            )
            .expect("seed legacy db");
        }

        let store = AssistantStore::open(&tmp).expect("open migrated store");
        let legacy_th = store
            .get_thread("assistant:legacy_1")
            .expect("get legacy")
            .expect("exists");
        assert_eq!(legacy_th.project_id, None);

        let proj = store
            .create_project("", "/tmp/demo-project", Some("gemini/auto"))
            .expect("create project");
        assert_eq!(proj.name, "demo-project");
        assert!(!proj.pinned);

        // Chặn trùng root_path
        assert!(store
            .create_project("Dup", "/tmp/demo-project", None)
            .is_err());

        let updated = store
            .update_project(&proj.id, Some("Demo Đổi Tên"), Some(true), Some(None))
            .expect("update project")
            .expect("found");
        assert_eq!(updated.name, "Demo Đổi Tên");
        assert!(updated.pinned);
        assert_eq!(updated.default_model, None);

        let attached = store
            .set_thread_project("assistant:legacy_1", Some(&proj.id))
            .expect("attach")
            .expect("found");
        assert_eq!(attached.project_id.as_deref(), Some(proj.id.as_str()));

        let list = store.list_projects().expect("list");
        assert_eq!(list.len(), 1);

        // Xóa project phải giữ lại thread và đặt project_id = NULL.
        assert!(store.delete_project(&proj.id).expect("delete project"));
        assert!(store.list_projects().expect("list after").is_empty());
        let after = store
            .get_thread("assistant:legacy_1")
            .expect("get after")
            .expect("thread preserved");
        assert_eq!(after.project_id, None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn auto_titles_threads_from_turn1_and_backfills_legacy_placeholders() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-store-title-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");

        {
            let store = AssistantStore::open(&tmp).expect("open store");
            // 1. Tạo thread placeholder rồi gửi tin nhắn Turn 1 nhiều dòng dài hơn 60 ký tự.
            store
                .upsert_thread(
                    "assistant:t1",
                    "Cuộc trò chuyện mới",
                    "desktop",
                    "gemini/auto",
                    None,
                )
                .expect("create placeholder");
            store
                .append_message(NewAssistantMessage {
                    thread_id: "assistant:t1",
                    role: "user",
                    source: "desktop",
                    content: "Kiểm tra\n  lỗi giao diện   của thanh chỉ mục tin nhắn bên trái khi mở trên màn hình nhỏ nhé bạn",
                    tool_summary: None,
                    attachments: &[],
                    model: Some("gemini/auto"),
                    reasoning_effort: None,
                    worked_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    generation_ms: None,
                })
                .expect("append turn 1");
            let t1 = store
                .get_thread("assistant:t1")
                .expect("get t1")
                .expect("exists");
            assert_eq!(
                t1.title,
                "Kiểm tra lỗi giao diện của thanh chỉ mục tin nhắn bên trái k…"
            );

            // 2. Turn 2 không được ghi đè tiêu đề Turn 1.
            store
                .append_message(NewAssistantMessage {
                    thread_id: "assistant:t1",
                    role: "user",
                    source: "desktop",
                    content: "Tin nhắn thứ hai hoàn toàn khác",
                    tool_summary: None,
                    attachments: &[],
                    model: Some("gemini/auto"),
                    reasoning_effort: None,
                    worked_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    generation_ms: None,
                })
                .expect("append turn 2");
            let t1_after = store
                .get_thread("assistant:t1")
                .expect("get t1")
                .expect("exists");
            assert_eq!(t1_after.title, t1.title);

            // 2b. Nếu Turn 1 chỉ là lời chào ngắn ("xin chào!"), Turn 2 phải tự nâng cấp tiêu đề.
            store
                .upsert_thread(
                    "assistant:t_greet",
                    "xin chào!",
                    "desktop",
                    "gemini/auto",
                    None,
                )
                .expect("create greet");
            store
                .append_message(NewAssistantMessage {
                    thread_id: "assistant:t_greet",
                    role: "user",
                    source: "desktop",
                    content: "Phân tích giúp mình lỗi treo build release macOS",
                    tool_summary: None,
                    attachments: &[],
                    model: Some("gemini/auto"),
                    reasoning_effort: None,
                    worked_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    generation_ms: None,
                })
                .expect("append greet turn 2");
            let t_greet = store
                .get_thread("assistant:t_greet")
                .expect("get greet")
                .expect("exists");
            assert_eq!(
                t_greet.title,
                "Phân tích giúp mình lỗi treo build release macOS"
            );

            // 3. Tiêu đề đặt riêng không bị ghi đè.
            store
                .upsert_thread(
                    "assistant:t2",
                    "Lịch: Báo cáo sáng",
                    "cron",
                    "gemini/auto",
                    None,
                )
                .expect("create custom");
            store
                .append_message(NewAssistantMessage {
                    thread_id: "assistant:t2",
                    role: "user",
                    source: "cron",
                    content: "Chạy tổng hợp hôm nay",
                    tool_summary: None,
                    attachments: &[],
                    model: Some("gemini/auto"),
                    reasoning_effort: None,
                    worked_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    generation_ms: None,
                })
                .expect("append cron msg");
            let t2 = store
                .get_thread("assistant:t2")
                .expect("get t2")
                .expect("exists");
            assert_eq!(t2.title, "Lịch: Báo cáo sáng");

            // 4. Thread rỗng chưa có tin nhắn user giữ nguyên placeholder mặc định.
            store
                .upsert_thread(
                    "assistant:t3",
                    "Cuộc trò chuyện mới",
                    "desktop",
                    "gemini/auto",
                    None,
                )
                .expect("create empty");
            // Giả lập bản ghi cũ còn placeholder dù đã có tin nhắn user (set trực tiếp qua SQL).
            store
                .update_thread_meta(
                    "assistant:t1",
                    Some("Cuộc trò chuyện mới"),
                    None,
                    None,
                    None,
                )
                .expect("reset placeholder");
        }

        // Mở lại DB để kiểm chứng backfill idempotent.
        let reopened = AssistantStore::open(&tmp).expect("reopen store");
        let t1_backfilled = reopened
            .get_thread("assistant:t1")
            .expect("get t1")
            .expect("exists");
        assert_eq!(
            t1_backfilled.title,
            "Kiểm tra lỗi giao diện của thanh chỉ mục tin nhắn bên trái k…"
        );
        let t2_kept = reopened
            .get_thread("assistant:t2")
            .expect("get t2")
            .expect("exists");
        assert_eq!(t2_kept.title, "Lịch: Báo cáo sáng");
        let t3_empty = reopened
            .get_thread("assistant:t3")
            .expect("get t3")
            .expect("exists");
        assert_eq!(t3_empty.title, "Cuộc trò chuyện mới");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn forks_full_and_partial_threads_independently_with_fts_sync() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-store-fork-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = AssistantStore::open(&tmp).expect("open store");

        let proj_dir = tmp.join("demo-proj");
        fs::create_dir_all(&proj_dir).expect("proj dir");
        let proj = store
            .create_project("DemoFork", &proj_dir.to_string_lossy(), None)
            .expect("create project");
        store
            .upsert_thread(
                "assistant:src_1",
                "Bàn về Rust",
                "desktop",
                "gemini/helium",
                Some("high"),
            )
            .expect("upsert src");
        store
            .set_thread_project("assistant:src_1", Some(&proj.id))
            .expect("set proj");
        let m1 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:src_1",
                role: "user",
                source: "desktop",
                content: "Câu hỏi đầu tiên về ownership",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/helium"),
                reasoning_effort: Some("high"),
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m1");
        let m2 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:src_1",
                role: "assistant",
                source: "desktop",
                content: "Ownership đảm bảo an toàn bộ nhớ lúc biên dịch",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/helium"),
                reasoning_effort: Some("high"),
                worked_ms: Some(1200),
                input_tokens: Some(120),
                output_tokens: Some(312),
                generation_ms: Some(4200),
            })
            .expect("m2");
        let _m3 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:src_1",
                role: "user",
                source: "desktop",
                content: "Câu hỏi cuối về lifetimes",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/helium"),
                reasoning_effort: Some("high"),
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m3");

        // Fork toàn bộ.
        let full = store
            .fork_thread("assistant:src_1", None, None)
            .expect("fork full");
        assert!(full.thread_id.starts_with("assistant:desk_"));
        assert_ne!(full.thread_id, "assistant:src_1");
        assert_eq!(full.title, "Fork: Bàn về Rust");
        assert_eq!(full.message_count, 3);
        assert_eq!(full.project_id.as_deref(), Some(proj.id.as_str()));
        assert_eq!(full.last_model, "gemini/helium");
        assert_eq!(full.reasoning_effort.as_deref(), Some("high"));
        assert!(!full.pinned);

        // Fork lại từ thread đã có tiền tố "Fork: " không nhân đôi tiền tố.
        let refork = store
            .fork_thread(&full.thread_id, Some(full.message_count as i64), None)
            .expect("refork");
        assert_eq!(refork.title, "Fork: Bàn về Rust");

        // Fork đến đúng m2 với tiêu đề tùy chỉnh.
        let partial = store
            .fork_thread("assistant:src_1", Some(m2.id), Some("Nhánh thử nghiệm"))
            .expect("fork partial");
        assert_eq!(partial.title, "Nhánh thử nghiệm");
        assert_eq!(partial.message_count, 2);
        let partial_msgs = store
            .list_messages(&partial.thread_id, None, 20)
            .expect("list partial");
        assert_eq!(partial_msgs.len(), 2);
        assert_eq!(partial_msgs[0].content, m1.content);
        assert_eq!(partial_msgs[1].content, m2.content);
        assert_eq!(partial_msgs[1].input_tokens, Some(120));
        assert_eq!(partial_msgs[1].output_tokens, Some(312));
        assert_eq!(partial_msgs[1].generation_ms, Some(4200));

        // FTS phải tìm được nội dung trong nhánh đã fork.
        let hits = store.list_threads(None, Some("ownership"), 20);
        assert!(hits.iter().any(|t| t.thread_id == partial.thread_id));

        // Thêm tin mới vào nhánh fork không ảnh hưởng thread gốc.
        store
            .append_message(NewAssistantMessage {
                thread_id: &partial.thread_id,
                role: "user",
                source: "desktop",
                content: "Chỉ có ở nhánh fork",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/helium"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("append fork");
        let src_after = store
            .get_thread("assistant:src_1")
            .expect("get src")
            .expect("exists");
        assert_eq!(src_after.message_count, 3);

        // Lỗi khi source không tồn tại.
        assert!(store
            .fork_thread("assistant:khong_ton_tai", None, None)
            .is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fork_thread_preserves_lineage_and_copies_context_edges() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-graph-{}", Uuid::new_v4()));
        let store = AssistantStore::open(&tmp).expect("open store");
        store
            .upsert_thread(
                "assistant:parent_1",
                "Gốc ChatGPT",
                "desktop",
                "chatgpt/auto",
                None,
            )
            .expect("upsert parent");
        let m1 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:parent_1",
                role: "user",
                source: "desktop",
                content: "Sửa giúp mình lỗi engine.rs",
                tool_summary: None,
                attachments: &[],
                model: Some("chatgpt/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m1");
        let m2 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:parent_1",
                role: "assistant",
                source: "desktop",
                content: "Mình đã cập nhật điều phối xong.",
                tool_summary: Some(
                    r#"{"version":2,"tools":[{"step":1,"toolName":"apply_patch","ok":true,"summary":"ok","target":"crates/hub-turn-engine/src/engine.rs"}],"changedFiles":["crates/hub-turn-engine/src/engine.rs"]}"#,
                ),
                attachments: &[],
                model: Some("chatgpt/auto"),
                reasoning_effort: None,
                worked_ms: Some(1_200),
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m2");
        store
            .record_context_edges(
                "assistant:parent_1",
                Some(m2.id),
                &[
                    ContextEdgeInput {
                        edge_type: "MODIFIED_FILE",
                        target_key: "crates/hub-turn-engine/src/engine.rs",
                        detail: Some("patched"),
                    },
                    ContextEdgeInput {
                        edge_type: "READ_FILE",
                        target_key: "crates/hub-assistant/src/store.rs",
                        detail: None,
                    },
                ],
            )
            .expect("record edges");

        // Thêm tin mới ở parent (với model khác) sau điểm fork để kiểm chứng giới hạn forked_from_message_id và effective_fork_model.
        let m3 = store
            .append_message(NewAssistantMessage {
                thread_id: "assistant:parent_1",
                role: "assistant",
                source: "desktop",
                content: "Tin phát sinh sau fork",
                tool_summary: None,
                attachments: &[],
                model: Some("gemini/auto"),
                reasoning_effort: None,
                worked_ms: None,
                input_tokens: None,
                output_tokens: None,
                generation_ms: None,
            })
            .expect("m3");
        store
            .record_context_edges(
                "assistant:parent_1",
                Some(m3.id),
                &[ContextEdgeInput {
                    edge_type: "MODIFIED_FILE",
                    target_key: "crates/after_fork.rs",
                    detail: None,
                }],
            )
            .expect("record m3 edge");

        let forked = store
            .fork_thread("assistant:parent_1", Some(m2.id), Some("Nhánh Claude"))
            .expect("fork");
        assert_eq!(
            forked.parent_thread_id.as_deref(),
            Some("assistant:parent_1")
        );
        assert_eq!(forked.forked_from_message_id, Some(m2.id));
        assert_eq!(forked.forked_from_model.as_deref(), Some("chatgpt/auto"));
        assert_eq!(forked.last_model, "chatgpt/auto");
        assert_eq!(forked.message_count, 2);

        let lineage = store.get_thread_lineage(&forked.thread_id, 4);
        assert_eq!(lineage.len(), 2);
        assert_eq!(lineage[0].thread_id, forked.thread_id);
        assert_eq!(lineage[1].thread_id, "assistant:parent_1");

        let art = store.summarize_thread_artifact_graph(&forked.thread_id, 6);
        assert_eq!(
            art.modified_files,
            vec!["crates/hub-turn-engine/src/engine.rs".to_string()]
        );
        assert_eq!(
            art.read_files,
            vec!["crates/hub-assistant/src/store.rs".to_string()]
        );

        let hits = store
            .search_messages_by_artifact("engine.rs", Some(&forked.thread_id), true, 10)
            .expect("artifact search");
        assert!(!hits.is_empty());
        assert!(hits
            .iter()
            .all(|h| h.content != "Tin phát sinh sau fork" && h.id != m3.id));

        // Cạnh sau fork không được rò sang nhánh con.
        let after_hits = store
            .search_messages_by_artifact("after_fork.rs", Some(&forked.thread_id), true, 10)
            .expect("after fork search");
        assert!(after_hits.is_empty());

        // Kiểm tra first_user_message.
        let first_u = store
            .first_user_message("assistant:parent_1")
            .expect("first user")
            .expect("exists");
        assert_eq!(first_u.id, m1.id);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn migrates_legacy_messages_table_without_token_columns() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-msg-mig-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let db_path = tmp.join(ASSISTANT_DB_FILE);
        {
            let conn = Connection::open(&db_path).expect("open legacy db");
            conn.execute_batch(
                "CREATE TABLE messages (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    thread_id TEXT NOT NULL,
                    role TEXT NOT NULL,
                    source TEXT NOT NULL,
                    content_raw TEXT NOT NULL,
                    content_folded TEXT NOT NULL,
                    tool_summary TEXT,
                    attachments_json TEXT NOT NULL DEFAULT '[]',
                    model TEXT,
                    reasoning_effort TEXT,
                    worked_ms INTEGER,
                    created_at_ms INTEGER NOT NULL
                );",
            )
            .expect("create legacy messages");
            conn.execute(
                "INSERT INTO messages (thread_id, role, source, content_raw, content_folded, tool_summary, attachments_json, model, reasoning_effort, worked_ms, created_at_ms)
                 VALUES ('assistant:old', 'assistant', 'desktop', 'Xin chào', 'xin chao', NULL, '[]', 'gemini/auto', 'medium', 1200, 1700000000000)",
                [],
            )
            .expect("insert legacy row");
        }

        let store = AssistantStore::open(&tmp).expect("open migrated store");
        let msgs = store
            .list_messages("assistant:old", None, 10)
            .expect("list migrated messages");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].worked_ms, Some(1200));
        assert_eq!(msgs[0].input_tokens, None);
        assert_eq!(msgs[0].output_tokens, None);
        assert_eq!(msgs[0].generation_ms, None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn persists_async_jobs_and_marks_stale_running_interrupted() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-async-store-{}", Uuid::new_v4()));
        let store = AssistantStore::open(&tmp).expect("open store");
        let row = PersistedAsyncJobRow {
            id: "job_boot_1".into(),
            thread_id: "assistant:t_boot".into(),
            origin_turn_id: "turn_boot".into(),
            purpose: Some("Build release".into()),
            cmd: "cargo build --release".into(),
            workdir: "/tmp".into(),
            pid: Some(4242),
            status: "running".into(),
            exit_code: None,
            output_tail: String::new(),
            notify_each: false,
            continuation_json: Some(
                r#"{"originTurnId":"turn_boot","originalGoal":"Ship v2"}"#.into(),
            ),
            started_at_ms: 1_700_000_000_000,
            finished_at_ms: None,
            elapsed_ms: None,
            timeout_secs: 1800,
        };
        store.upsert_async_job(&row).expect("upsert running");
        let changed = store
            .mark_stale_running_async_jobs_interrupted(1_700_000_005_000)
            .expect("mark interrupted");
        assert_eq!(changed, 1);

        let loaded = store
            .list_async_jobs(Some("assistant:t_boot"), 10)
            .expect("list");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].status, "interrupted");
        assert_eq!(loaded[0].finished_at_ms, Some(1_700_000_005_000));
        assert!(loaded[0].output_tail.contains("khởi động lại"));
        assert_eq!(loaded[0].purpose.as_deref(), Some("Build release"));
        assert_eq!(loaded[0].origin_turn_id, "turn_boot");
        assert!(!loaded[0].notify_each);

        // Chạy lại phải idempotent (0 dòng đổi thêm).
        let changed_again = store
            .mark_stale_running_async_jobs_interrupted(1_700_000_010_000)
            .expect("idempotent mark");
        assert_eq!(changed_again, 0);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn list_threads_supports_more_than_200_threads() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-many-threads-{}", Uuid::new_v4()));
        let store = AssistantStore::open(&tmp).expect("open store");
        for i in 0..210 {
            let tid = format!("assistant:t_{i:03}");
            let title = format!("Thread {i}");
            store
                .upsert_thread(&tid, &title, "desktop", "gemini/auto", None)
                .expect("upsert thread");
        }
        let threads = store.list_threads(None, None, 1000);
        assert_eq!(threads.len(), 210);
        let _ = fs::remove_dir_all(&tmp);
    }
}
