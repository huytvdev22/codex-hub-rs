//! Schema & lưu trữ atomic (`0600`) cho rollback journal của tích hợp Codex CLI.

use hub_core::{atomic_write_private_file, HubError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const JOURNAL_FILE_NAME: &str = "codex-integration-journal.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SubagentProtocol {
    #[default]
    CompatibilityV1,
    Native,
}

impl SubagentProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CompatibilityV1 => "compatibility-v1",
            Self::Native => "native",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "compatibility-v1" | "compat" | "v1" => Some(Self::CompatibilityV1),
            "native" => Some(Self::Native),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PreviousLine {
    pub present: bool,
    pub raw_line: Option<String>,
    pub value: Option<String>,
    pub index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledIntegrationState {
    pub openai_base_url: String,
    pub realtime_webrtc_call_base_url: String,
    pub subagent_protocol: SubagentProtocol,
    pub agent_max_depth: Option<u32>,
    pub interrupt_hook_command: Option<String>,
    #[serde(default)]
    pub model_catalog_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexIntegrationJournal {
    pub version: u32,
    pub active: bool,
    pub config_path: String,
    pub config_existed_before: bool,
    pub installed: InstalledIntegrationState,
    pub previous_openai_base_url: PreviousLine,
    pub previous_realtime_webrtc_call_base_url: PreviousLine,
    pub previous_multi_agent: PreviousLine,
    pub previous_multi_agent_v2: PreviousLine,
    pub previous_agent_max_depth: PreviousLine,
    #[serde(default)]
    pub previous_model_catalog_json: PreviousLine,
    pub line_ending: String,
    pub trailing_newline: bool,
}

pub fn journal_path(hub_home: &Path) -> PathBuf {
    hub_home.join(JOURNAL_FILE_NAME)
}

pub fn read_journal(hub_home: &Path) -> Result<Option<CodexIntegrationJournal>, HubError> {
    let path = journal_path(hub_home);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)?;
    let parsed: CodexIntegrationJournal = serde_json::from_str(&raw).map_err(|e| {
        HubError::InvalidRequest(format!("codex-integration-journal.json không hợp lệ: {e}"))
    })?;
    Ok(Some(parsed))
}

pub fn write_journal(hub_home: &Path, journal: &CodexIntegrationJournal) -> Result<(), HubError> {
    let bytes = serde_json::to_vec_pretty(journal)
        .map_err(|e| HubError::Internal(format!("Serialize journal lỗi: {e}")))?;
    atomic_write_private_file(&journal_path(hub_home), &bytes)
}

pub fn remove_journal(hub_home: &Path) -> Result<bool, HubError> {
    let path = journal_path(hub_home);
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path)?;
    Ok(true)
}
