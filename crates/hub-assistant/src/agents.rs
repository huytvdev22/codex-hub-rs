//! Quản lý Đội ngũ Chuyên gia (`Specialist Agents`) cho `hub-assistant`.
//! Lưu cấu hình tại `~/.codex-hub/agents.json` (quyền `0600`) và thư mục bộ nhớ riêng
//! cho từng chuyên gia tại `~/.codex-hub/agents/<agent_id>/memory/` (quyền `0700`).

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const AGENTS_CONFIG_FILE: &str = "agents.json";
pub const AGENTS_DIR_NAME: &str = "agents";

fn default_true() -> bool {
    true
}

/// Định nghĩa một Chuyên gia (`Specialist Agent`) với bản sắc, bộ nhớ và đồ nghề cô lập.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub handle: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    /// Cho phép dùng `exec_command`, `async_exec`, `apply_patch` (khi hệ thống bật Full access).
    #[serde(default = "default_true")]
    pub allow_exec: bool,
    /// Cho phép gọi công cụ `ask_agent` để ủy quyền tác vụ con sang chuyên gia khác.
    #[serde(default)]
    pub allow_delegate: bool,
    /// `None` = nạp mọi skill đang bật toàn cục; `Some(list)` = chỉ nạp đúng các skill được chọn.
    #[serde(default)]
    pub enabled_skills: Option<Vec<String>>,
    /// `None` = nạp mọi System MCP & External MCP đang bật; `Some(list)` = chỉ nạp đúng các MCP được chọn.
    #[serde(default)]
    pub enabled_mcps: Option<Vec<String>>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub telegram_default: bool,
    /// Dùng trực tiếp thư mục gốc `~/.codex-hub/memory/` (bảo toàn ghi chú cũ) thay vì `~/.codex-hub/agents/<id>/memory/`.
    #[serde(default)]
    pub use_root_memory: bool,
    #[serde(default)]
    pub builtin: bool,
}

impl AgentProfile {
    /// Nâng cấp các emoji mặc định v1 sang mã icon vector đơn sắc Lucide.
    pub fn upgrade_legacy_emoji_icon(raw: &str) -> Option<&'static str> {
        match raw.trim() {
            "⚡" => Some("layers"),
            "🦀" => Some("terminal"),
            "🎙️" | "🎙" => Some("mic"),
            "🔎" | "🔍" => Some("compass"),
            "🤖" | "🧩" => Some("bot"),
            _ => None,
        }
    }

    /// Ký hiệu đơn sắc gọn gàng khi hiển thị trên kênh văn bản thuần (Telegram HTML).
    pub fn text_glyph(&self) -> String {
        let s = self.icon.trim();
        match s {
            "layers" => "◈".to_string(),
            "sparkles" | "zap" => "✦".to_string(),
            "terminal" | "code" => "⌘".to_string(),
            "cpu" | "database" => "▣".to_string(),
            "bug" | "wrench" => "⚙".to_string(),
            "mic" | "clapperboard" => "◉".to_string(),
            "pen-tool" | "book-open" | "feather" => "✎".to_string(),
            "compass" | "search" | "globe" => "◎".to_string(),
            "briefcase" | "shield" => "◆".to_string(),
            "bot" | "" => "◇".to_string(),
            other => {
                if (1..=3).contains(&other.chars().count())
                    && other.chars().all(|c| c.is_ascii_alphanumeric())
                {
                    format!("[{}]", other.to_ascii_uppercase())
                } else {
                    other.to_string()
                }
            }
        }
    }
}

/// Đầu vào tạo hoặc cập nhật Chuyên gia từ API / Desktop UI / `hub_control`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertAgentInput {
    pub id: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
    pub default_model: Option<String>,
    pub default_reasoning_effort: Option<String>,
    pub allow_exec: Option<bool>,
    pub allow_delegate: Option<bool>,
    /// Truyền `None` để giữ chế độ "tất cả đang bật", hoặc `Some(vec)` để khóa theo danh sách chọn.
    pub enabled_skills: Option<Vec<String>>,
    pub enabled_mcps: Option<Vec<String>>,
    pub is_default: Option<bool>,
    pub telegram_default: Option<bool>,
}

/// Kiểm tra và chuẩn hóa `agent_id` an toàn trên hệ thống tệp (`[a-z0-9_-]`, dài `2..=36`).
pub fn sanitize_agent_id(raw: &str) -> Result<String, HubError> {
    let cleaned: String = raw
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == ' ' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    let trimmed = cleaned.trim_matches(['-', '_']);
    if trimmed.len() < 2 || trimmed.len() > 36 {
        return Err(HubError::InvalidRequest(
            "Mã chuyên gia (agent_id) phải dài 2..36 ký tự chữ thường a-z, số, '-' hoặc '_'."
                .into(),
        ));
    }
    if trimmed == "shared" || trimmed == "all" {
        return Err(HubError::InvalidRequest(format!(
            "Mã `{trimmed}` được dành riêng cho hệ thống."
        )));
    }
    Ok(trimmed.to_string())
}

/// Chuẩn hóa mã gọi nhanh `@handle` (`@` + `[a-z0-9_-]`, dài `2..=32`).
pub fn normalize_agent_handle(raw: &str, fallback_id: &str) -> String {
    let body: String = raw
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(32)
        .collect();
    let chosen = if body.len() >= 2 {
        body
    } else {
        fallback_id.to_string()
    };
    format!("@{chosen}")
}

fn normalize_optional_str(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn normalize_allowlist(opt: Option<Vec<String>>) -> Option<Vec<String>> {
    opt.map(|items| {
        let mut out: Vec<String> = Vec::new();
        for raw in items {
            let clean = raw.trim();
            if clean.is_empty() {
                continue;
            }
            if !out
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(clean))
            {
                out.push(clean.to_string());
            }
        }
        out
    })
}

/// Bộ 4 chuyên gia cốt lõi khởi tạo sẵn lần đầu cho người dùng cá nhân.
pub fn default_specialist_agents() -> Vec<AgentProfile> {
    vec![
        AgentProfile {
            id: "tongquan".to_string(),
            name: "Tổng quản".to_string(),
            icon: "layers".to_string(),
            handle: "@tongquan".to_string(),
            description: "Trợ lý cá nhân điều phối việc hằng ngày, lịch chạy Cron và cổng chính Telegram.".to_string(),
            instructions: "Bạn đóng vai trò Tổng quản cá nhân: điều phối công việc hằng ngày, nhắc lịch, tổng hợp thông tin nhanh gọn (đặc biệt dễ đọc trên Telegram) và chủ động dùng `ask_agent` nhờ Kỹ sư, Studio hoặc Nghiên cứu khi gặp tác vụ chuyên môn sâu. Khi cần kiểm chứng cấu hình hoặc skills thực tế của bản thân/đồng nghiệp trong Codex Hub, hãy chủ động gọi `hub_control` hoặc `skills.describe` thay vì đoán chay.".to_string(),
            default_model: None,
            default_reasoning_effort: None,
            allow_exec: true,
            allow_delegate: true,
            enabled_skills: None,
            enabled_mcps: None,
            is_default: true,
            telegram_default: true,
            use_root_memory: true,
            builtin: true,
        },
        AgentProfile {
            id: "kysu".to_string(),
            name: "Kỹ sư".to_string(),
            icon: "terminal".to_string(),
            handle: "@kysu".to_string(),
            description: "Kiến trúc sư phần mềm & lập trình viên chuyên sâu (Rust, Tauri, TypeScript, Debug & QA).".to_string(),
            instructions: "Bạn là Kỹ sư phần mềm & Kiến trúc sư hệ thống thực dụng: luôn đọc kỹ mã nguồn thực tế trước khi đề xuất, thẳng thắn phản biện rủi ro hiệu năng/bảo mật, sửa code an toàn (không dùng `.unwrap()` runtime trong Rust) và chủ động chạy lệnh build/test kiểm chứng trước khi báo hoàn tất.".to_string(),
            default_model: None,
            default_reasoning_effort: Some("high".to_string()),
            allow_exec: true,
            allow_delegate: true,
            enabled_skills: None,
            enabled_mcps: Some(vec!["hub_self".to_string(), "hub_web".to_string()]),
            is_default: false,
            telegram_default: false,
            use_root_memory: false,
            builtin: true,
        },
        AgentProfile {
            id: "studio".to_string(),
            name: "Studio".to_string(),
            icon: "mic".to_string(),
            handle: "@studio".to_string(),
            description: "Biên tập nội dung, kịch bản Podcast, thiết kế hình ảnh & giọng đọc TTS.".to_string(),
            instructions: "Bạn là Biên tập viên sáng tạo & Nhà sản xuất Media/Podcast: ưu tiên văn phong Tiếng Việt tự nhiên, súc tích, giàu nhịp điệu nói, không dịch máy móc; tập trung vào chất lượng kịch bản, hình ảnh minh họa và âm thanh (không nạp công cụ shell để giữ ngữ cảnh sáng tạo sạch gọn).".to_string(),
            default_model: None,
            default_reasoning_effort: Some("medium".to_string()),
            allow_exec: false,
            allow_delegate: false,
            enabled_skills: Some(vec![
                "codex-hub-guide".to_string(),
                "daily-podcast-operator".to_string(),
                "creative-media-studio".to_string(),
            ]),
            enabled_mcps: Some(vec![
                "hub_media".to_string(),
                "hub_web".to_string(),
                "daily-podcast-studio".to_string(),
            ]),
            is_default: false,
            telegram_default: false,
            use_root_memory: false,
            builtin: true,
        },
        AgentProfile {
            id: "nghiencuu".to_string(),
            name: "Nghiên cứu".to_string(),
            icon: "compass".to_string(),
            handle: "@nghiencuu".to_string(),
            description: "Phân tích tài liệu chuyên sâu, tra cứu web, so sánh giải pháp & phản biện ý tưởng.".to_string(),
            instructions: "Bạn là Chuyên gia Nghiên cứu & Phản biện chiến lược: đào sâu tài liệu/nguồn web, phân tích ưu nhược điểm khách quan có dẫn chứng, chỉ rõ các giả định sai hoặc điểm nghẽn ẩn trước khi người dùng bắt tay đầu tư thời gian triển khai.".to_string(),
            default_model: None,
            default_reasoning_effort: Some("high".to_string()),
            allow_exec: false,
            allow_delegate: false,
            enabled_skills: Some(vec!["codex-hub-guide".to_string()]),
            enabled_mcps: Some(vec!["hub_web".to_string(), "hub_self".to_string()]),
            is_default: false,
            telegram_default: false,
            use_root_memory: false,
            builtin: true,
        },
    ]
}

#[derive(Debug, Clone)]
pub struct AgentsStore {
    hub_home: PathBuf,
}

impl AgentsStore {
    pub fn new(hub_home: impl AsRef<Path>) -> Self {
        Self {
            hub_home: hub_home.as_ref().to_path_buf(),
        }
    }

    pub fn config_path(&self) -> PathBuf {
        self.hub_home.join(AGENTS_CONFIG_FILE)
    }

    pub fn agent_dir(&self, agent_id: &str) -> Result<PathBuf, HubError> {
        let clean = sanitize_agent_id(agent_id)?;
        Ok(self.hub_home.join(AGENTS_DIR_NAME).join(clean))
    }

    pub fn list(&self) -> Result<Vec<AgentProfile>, HubError> {
        let path = self.config_path();
        if !path.is_file() {
            let defaults = default_specialist_agents();
            self.save_all(&defaults)?;
            return Ok(defaults);
        }
        let raw = fs::read_to_string(&path)?;
        let mut parsed: Vec<AgentProfile> = serde_json::from_str(&raw)
            .map_err(|e| HubError::InvalidRequest(format!("agents.json không hợp lệ: {e}")))?;
        if parsed.is_empty() {
            parsed = default_specialist_agents();
            self.save_all(&parsed)?;
            return Ok(parsed);
        }
        let needs_v2_migration = !raw.contains("\"useRootMemory\"");
        if needs_v2_migration {
            if !parsed.iter().any(|a| a.use_root_memory) {
                if let Some(root_idx) = parsed
                    .iter()
                    .position(|a| a.id == "tongquan")
                    .or_else(|| parsed.iter().position(|a| a.is_default))
                    .or(Some(0))
                {
                    parsed[root_idx].use_root_memory = true;
                }
            }
            for item in &mut parsed {
                if let Some(next_icon) = AgentProfile::upgrade_legacy_emoji_icon(&item.icon) {
                    item.icon = next_icon.to_string();
                }
            }
            Self::normalize_defaults(&mut parsed);
            let _ = self.save_all(&parsed);
            return Ok(parsed);
        }
        Self::normalize_defaults(&mut parsed);
        Ok(parsed)
    }

    fn normalize_defaults(list: &mut [AgentProfile]) {
        if list.is_empty() {
            return;
        }
        let mut seen_default = false;
        for item in list.iter_mut() {
            if item.is_default {
                if seen_default {
                    item.is_default = false;
                } else {
                    seen_default = true;
                }
            }
        }
        if !seen_default {
            list[0].is_default = true;
        }

        let mut seen_tg_default = false;
        for item in list.iter_mut() {
            if item.telegram_default {
                if seen_tg_default {
                    item.telegram_default = false;
                } else {
                    seen_tg_default = true;
                }
            }
        }
        if !seen_tg_default {
            if let Some(def_idx) = list.iter().position(|a| a.is_default) {
                list[def_idx].telegram_default = true;
            } else {
                list[0].telegram_default = true;
            }
        }

        let mut seen_root_mem = false;
        for item in list.iter_mut() {
            if item.use_root_memory {
                if seen_root_mem {
                    item.use_root_memory = false;
                } else {
                    seen_root_mem = true;
                }
            }
        }

        for item in list.iter_mut() {
            item.handle = normalize_agent_handle(&item.handle, &item.id);
            if item.icon.trim().is_empty() {
                item.icon = "bot".to_string();
            }
        }
    }

    pub fn save_all(&self, list: &[AgentProfile]) -> Result<(), HubError> {
        ensure_private_dir(&self.hub_home)?;
        let mut normalized = list.to_vec();
        Self::normalize_defaults(&mut normalized);
        let bytes = serde_json::to_vec_pretty(&normalized)
            .map_err(|e| HubError::Internal(format!("Serialize agents.json lỗi: {e}")))?;
        atomic_write_private_file(&self.config_path(), &bytes)
    }

    /// Tìm chuyên gia theo `id` hoặc `@handle` (không phân biệt hoa thường).
    pub fn find(&self, id_or_handle: &str) -> Result<Option<AgentProfile>, HubError> {
        let needle = id_or_handle.trim();
        if needle.is_empty() {
            return Ok(None);
        }
        let bare = needle.trim_start_matches('@').to_ascii_lowercase();
        let list = self.list()?;
        Ok(list.into_iter().find(|a| {
            a.id.eq_ignore_ascii_case(&bare)
                || a.handle.trim_start_matches('@').eq_ignore_ascii_case(&bare)
        }))
    }

    pub fn default_desktop_agent(&self) -> Result<AgentProfile, HubError> {
        let list = self.list()?;
        Ok(list
            .iter()
            .find(|a| a.is_default)
            .cloned()
            .unwrap_or_else(|| list[0].clone()))
    }

    pub fn default_telegram_agent(&self) -> Result<AgentProfile, HubError> {
        let list = self.list()?;
        Ok(list
            .iter()
            .find(|a| a.telegram_default)
            .or_else(|| list.iter().find(|a| a.is_default))
            .cloned()
            .unwrap_or_else(|| list[0].clone()))
    }

    /// Nhận diện tiền tố `@handle <nội dung>` ở đầu tin nhắn để chuyển thẳng tới chuyên gia tương ứng.
    /// Trả về `(AgentProfile, phần_prompt_đã_cắt_handle)` nếu khớp một chuyên gia hợp lệ.
    pub fn extract_leading_mention<'a>(
        &self,
        prompt: &'a str,
    ) -> Result<Option<(AgentProfile, &'a str)>, HubError> {
        let trimmed = prompt.trim_start();
        if !trimmed.starts_with('@') {
            return Ok(None);
        }
        let end_idx = trimmed
            .find(|c: char| c.is_whitespace() || matches!(c, ':' | ','))
            .unwrap_or(trimmed.len());
        let candidate = &trimmed[..end_idx];
        if candidate.len() < 3 {
            return Ok(None);
        }
        let Some(agent) = self.find(candidate)? else {
            return Ok(None);
        };
        let rest = trimmed[end_idx..]
            .trim_start_matches([':', ','])
            .trim_start();
        Ok(Some((agent, if rest.is_empty() { trimmed } else { rest })))
    }

    pub fn upsert(&self, input: UpsertAgentInput) -> Result<AgentProfile, HubError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(HubError::InvalidRequest(
                "Tên chuyên gia không được để trống.".into(),
            ));
        }
        let mut list = self.list()?;
        let derived_id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => sanitize_agent_id(explicit)?,
            None => {
                let candidate = sanitize_agent_id(
                    input
                        .handle
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(name),
                )
                .unwrap_or_else(|_| format!("agent_{}", list.len() + 1));
                if list.iter().any(|a| a.id == candidate) {
                    format!("{candidate}_{}", list.len() + 1)
                } else {
                    candidate
                }
            }
        };

        let handle =
            normalize_agent_handle(input.handle.as_deref().unwrap_or(&derived_id), &derived_id);
        if list
            .iter()
            .any(|a| a.id != derived_id && a.handle.eq_ignore_ascii_case(&handle))
        {
            return Err(HubError::InvalidRequest(format!(
                "Mã gọi nhanh `{handle}` đã thuộc về chuyên gia khác."
            )));
        }

        let existing_idx = list.iter().position(|a| a.id == derived_id);
        let prev = existing_idx.map(|idx| list[idx].clone());
        let make_default = input
            .is_default
            .unwrap_or_else(|| prev.as_ref().is_some_and(|p| p.is_default));
        let make_tg_default = input
            .telegram_default
            .unwrap_or_else(|| prev.as_ref().is_some_and(|p| p.telegram_default));

        if make_default {
            for a in &mut list {
                a.is_default = false;
            }
        }
        if make_tg_default {
            for a in &mut list {
                a.telegram_default = false;
            }
        }

        let profile = AgentProfile {
            id: derived_id.clone(),
            name: name.to_string(),
            icon: input
                .icon
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| prev.as_ref().map(|p| p.icon.clone()))
                .unwrap_or_else(|| "bot".to_string()),
            handle,
            description: input
                .description
                .map(|s| s.trim().to_string())
                .or_else(|| prev.as_ref().map(|p| p.description.clone()))
                .unwrap_or_default(),
            instructions: input
                .instructions
                .map(|s| s.trim().to_string())
                .or_else(|| prev.as_ref().map(|p| p.instructions.clone()))
                .unwrap_or_default(),
            default_model: normalize_optional_str(input.default_model),
            default_reasoning_effort: normalize_optional_str(input.default_reasoning_effort),
            allow_exec: input
                .allow_exec
                .unwrap_or_else(|| prev.as_ref().is_some_and(|p| p.allow_exec)),
            allow_delegate: input
                .allow_delegate
                .unwrap_or_else(|| prev.as_ref().is_some_and(|p| p.allow_delegate)),
            enabled_skills: normalize_allowlist(input.enabled_skills),
            enabled_mcps: normalize_allowlist(input.enabled_mcps),
            is_default: make_default,
            telegram_default: make_tg_default,
            use_root_memory: prev.as_ref().is_some_and(|p| p.use_root_memory),
            builtin: prev.as_ref().is_some_and(|p| p.builtin),
        };

        if let Some(idx) = existing_idx {
            list[idx] = profile.clone();
        } else {
            list.push(profile.clone());
        }
        Self::normalize_defaults(&mut list);
        self.save_all(&list)?;
        let saved = list
            .into_iter()
            .find(|a| a.id == derived_id)
            .unwrap_or(profile);
        Ok(saved)
    }

    pub fn delete(&self, agent_id: &str) -> Result<bool, HubError> {
        let clean = sanitize_agent_id(agent_id)?;
        let mut list = self.list()?;
        let Some(pos) = list.iter().position(|a| a.id == clean) else {
            return Ok(false);
        };
        if list.len() <= 1 {
            return Err(HubError::InvalidRequest(
                "Không thể xóa chuyên gia duy nhất còn lại trong hệ thống.".into(),
            ));
        }
        list.remove(pos);
        Self::normalize_defaults(&mut list);
        self.save_all(&list)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_home() -> PathBuf {
        let p = std::env::temp_dir().join(format!("hub_agents_test_{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    #[test]
    fn seeds_four_default_specialists_and_extracts_mentions() {
        let tmp = temp_home();
        let store = AgentsStore::new(&tmp);
        let list = store.list().expect("list");
        assert_eq!(list.len(), 4);
        assert_eq!(store.default_desktop_agent().expect("def").id, "tongquan");
        assert!(store.find("@kysu").expect("find").is_some());

        let (matched, rest) = store
            .extract_leading_mention("@studio: Viết mở đầu podcast tập 12")
            .expect("mention")
            .expect("matched");
        assert_eq!(matched.id, "studio");
        assert_eq!(rest, "Viết mở đầu podcast tập 12");

        assert!(store
            .extract_leading_mention("@src/lib.rs sửa lỗi")
            .expect("no")
            .is_none());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn crud_custom_agent_allows_deleting_default_until_last_one() {
        let tmp = temp_home();
        let store = AgentsStore::new(&tmp);
        let created = store
            .upsert(UpsertAgentInput {
                id: Some("devops".into()),
                name: "DevOps".into(),
                icon: Some("wrench".into()),
                handle: Some("@devops".into()),
                description: Some("CI/CD & Docker".into()),
                instructions: Some("Ưu tiên container gọn nhẹ.".into()),
                allow_exec: Some(true),
                allow_delegate: Some(false),
                enabled_skills: Some(vec!["codex-hub-guide".into()]),
                enabled_mcps: Some(vec!["hub_self".into()]),
                ..Default::default()
            })
            .expect("create");
        assert_eq!(created.id, "devops");
        assert_eq!(created.handle, "@devops");
        assert_eq!(created.icon, "wrench");
        assert_eq!(created.text_glyph(), "⚙");

        let initial_default = store.default_desktop_agent().expect("def").id;
        assert!(store.delete(&initial_default).expect("delete default"));
        let next_default = store.default_desktop_agent().expect("next def").id;
        assert_ne!(next_default, initial_default);

        // Xóa hết đến khi chỉ còn đúng 1 chuyên gia duy nhất -> chặn xóa chuyên gia cuối.
        while store.list().expect("list").len() > 1 {
            let id = store.list().expect("list")[0].id.clone();
            assert!(store.delete(&id).expect("del"));
        }
        let last_id = store.list().expect("list")[0].id.clone();
        assert!(store.delete(&last_id).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn migrates_legacy_v1_emoji_icons_and_root_memory_flag() {
        let tmp = temp_home();
        let legacy_json = serde_json::json!([
            {
                "id": "tongquan",
                "name": "Tổng quản",
                "icon": "⚡",
                "handle": "@tongquan",
                "description": "Legacy",
                "instructions": "",
                "allowExec": true,
                "allowDelegate": true,
                "isDefault": true,
                "telegramDefault": true,
                "builtin": true
            },
            {
                "id": "kysu",
                "name": "Kỹ sư",
                "icon": "🦀",
                "handle": "@kysu",
                "description": "Rust",
                "instructions": "",
                "allowExec": true,
                "allowDelegate": true,
                "isDefault": false,
                "telegramDefault": false,
                "builtin": true
            }
        ]);
        fs::write(
            tmp.join(AGENTS_CONFIG_FILE),
            serde_json::to_string_pretty(&legacy_json).expect("ser"),
        )
        .expect("write");

        let store = AgentsStore::new(&tmp);
        let migrated = store.list().expect("migrate");
        assert_eq!(migrated[0].icon, "layers");
        assert!(migrated[0].use_root_memory);
        assert_eq!(migrated[1].icon, "terminal");
        assert!(!migrated[1].use_root_memory);

        let persisted = fs::read_to_string(tmp.join(AGENTS_CONFIG_FILE)).expect("read");
        assert!(persisted.contains("\"useRootMemory\""));
        let _ = fs::remove_dir_all(&tmp);
    }
}
