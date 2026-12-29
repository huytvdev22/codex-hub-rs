//! System MCP in-process `hub_self` — giúp Assistant tự hiểu về chính Codex Hub và điều khiển trực tiếp:
//! - `hub_help(topic)`: trả hướng dẫn ngắn gọn theo chủ đề + snapshot runtime thật + mẫu `[[CALL]]`.
//! - `hub_control(action, ...)`: đọc/cập nhật giao diện (đồng bộ realtime qua SSE), cấu hình,
//!   MCP servers (ẩn tuyệt đối giá trị secret), skills và profiles.

use crate::mcp_runtime::BuiltinToolProvider;
use crate::system_tools::{SYSTEM_MCP_SELF_ID, TOOL_HUB_CONTROL, TOOL_HUB_HELP};
use crate::{AssistantRealtimeEvent, AssistantService};
use hub_browser_host::{LimitStore, ProfileAuthStatus, ProfileStore};
use hub_codex_integration::{
    get_mcp_oauth_status, list_mcp_servers, load_mcp_inspect_cache, save_mcp_inspect_cache,
    set_mcp_policy, test_mcp_server_with_hub_home, toggle_mcp_server, McpOAuthState, McpToolPolicy,
};
use hub_core::{
    normalize_accent_color, normalize_font_preset, normalize_font_scale, normalize_surface_preset,
    normalize_theme_mode, BrowserEngineMode, BrowserWindowMode, HubConfig,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub struct HubSelfBuiltinTools {
    assistant: AssistantService,
    project_root: Option<PathBuf>,
    allow_write: bool,
    full_access: bool,
}

impl HubSelfBuiltinTools {
    pub fn new(
        assistant: AssistantService,
        project_root: Option<PathBuf>,
        allow_write: bool,
        full_access: bool,
    ) -> Self {
        Self {
            assistant,
            project_root,
            allow_write,
            full_access,
        }
    }

    fn current_appearance_json(cfg: &HubConfig) -> Value {
        json!({
            "themeMode": cfg.theme_mode.as_deref().unwrap_or("system"),
            "accent": cfg.accent_color.as_deref().unwrap_or("emerald"),
            "surface": cfg.surface_preset.as_deref().unwrap_or("default"),
            "font": cfg.font_preset.as_deref().unwrap_or("system"),
            "fontScale": cfg.font_scale.as_deref().unwrap_or("default"),
            "language": if cfg.language.eq_ignore_ascii_case("en") { "en" } else { "vi" },
            "sidebarOpen": cfg.sidebar_open,
            "sidebarWidth": cfg.sidebar_width.clamp(240, 420),
        })
    }

    fn emit_ui_state(assistant: &AssistantService, cfg: &HubConfig) {
        assistant.emit_realtime_event(AssistantRealtimeEvent::UiStateUpdated {
            theme_mode: cfg
                .theme_mode
                .clone()
                .unwrap_or_else(|| "system".to_string()),
            accent: cfg
                .accent_color
                .clone()
                .unwrap_or_else(|| "emerald".to_string()),
            surface: cfg
                .surface_preset
                .clone()
                .unwrap_or_else(|| "default".to_string()),
            font: cfg
                .font_preset
                .clone()
                .unwrap_or_else(|| "system".to_string()),
            font_scale: cfg
                .font_scale
                .clone()
                .unwrap_or_else(|| "default".to_string()),
            language: if cfg.language.eq_ignore_ascii_case("en") {
                "en".to_string()
            } else {
                "vi".to_string()
            },
            sidebar_open: cfg.sidebar_open,
            sidebar_width: cfg.sidebar_width.clamp(240, 420),
        });
    }

    fn execute_help(&self, args: &Value) -> Result<String, String> {
        let topic = args
            .get("topic")
            .and_then(Value::as_str)
            .unwrap_or("overview")
            .trim()
            .to_ascii_lowercase();

        let hub_home = self.assistant.hub_home();
        let cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
        let profiles = ProfileStore::new(hub_home)
            .list_profiles(None)
            .unwrap_or_default();
        let sys_mcps = self.assistant.list_system_mcp_servers();
        let ext_mcps = list_mcp_servers(hub_home, None).unwrap_or_default();
        let skills_snap = self
            .assistant
            .skills()
            .scan_skills_with_project(self.project_root.as_deref())
            .ok();

        let body = match topic.as_str() {
            "overview" | "" => {
                let sys_enabled = sys_mcps.iter().filter(|s| s.enabled).count();
                let ext_enabled = ext_mcps.iter().filter(|s| s.enabled).count();
                let (skills_enabled, skills_total) = skills_snap
                    .as_ref()
                    .map(|s| {
                        (
                            s.skills.iter().filter(|i| i.enabled).count(),
                            s.skills.len(),
                        )
                    })
                    .unwrap_or((0, 0));
                let active_profiles = profiles.iter().filter(|p| !p.disabled).count();
                json!({
                    "topic": "overview",
                    "runtime": {
                        "version": env!("CARGO_PKG_VERSION"),
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                        "hubHome": hub_home.display().to_string(),
                        "gateway": format!("http://{}:{}", cfg.host, cfg.port),
                        "defaultModel": cfg.default_model,
                        "browserEngine": cfg.browser_engine.as_slug(),
                        "useSavedChats": cfg.use_saved_chats,
                        "fullAccess": self.full_access,
                        "allowWrite": self.allow_write,
                        "appearance": Self::current_appearance_json(&cfg),
                        "counts": {
                            "profiles": format!("{active_profiles}/{}", profiles.len()),
                            "systemMcp": format!("{sys_enabled}/{}", sys_mcps.len()),
                            "externalMcp": format!("{ext_enabled}/{}", ext_mcps.len()),
                            "skills": format!("{skills_enabled}/{skills_total}"),
                        }
                    },
                    "topics": ["overview", "protocol", "appearance", "agents", "mcp", "skills", "settings", "automation", "troubleshooting"],
                    "quickSamples": [
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"get_status\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_appearance\",\"themeMode\":\"dark\",\"accent\":\"blue\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_mcp\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_skills\"}}[[/CALL]]"
                    ],
                    "desktopChatShortcuts": [
                        "Bôi đen văn bản trong tin nhắn Chat -> Trích dẫn (⌘L / Ctrl+L) để gắn multi-quote vào ô nhập và nhảy lại tin nhắn gốc.",
                        "Bôi đen văn bản trong tin nhắn Chat -> Hỏi bên lề / Side Question (⌘E / Ctrl+E) để hỏi nhanh text-only ở chế độ tạm thời (ephemeral), ưu tiên profile rảnh và có thể đưa vào chat chính hoặc mở thành hội thoại mới."
                    ],
                    "note": "Gọi hub_help(topic) để xem chi tiết từng chủ đề, hoặc hub_control(action) để thao tác trực tiếp trên Codex Hub."
                })
            }
            "protocol" => json!({
                "topic": "protocol",
                "rules": [
                    "Luôn bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa 1 cặp [[RESP]]...[[/RESP]].",
                    "Gọi công cụ qua [[CALL]]{\"name\":\"<tool>\",\"arguments\":{...}}[[/CALL]].",
                    "Sửa/tạo file dài qua [[PATCH]] (KHÔNG gắn thuộc tính vào thẻ mở [[PATCH]]; đúng 1 file mỗi lượt; *** Begin Patch ... *** End Patch).",
                    "Cập nhật tiến độ tác vụ nhiều bước bằng [[STEP]]...[[/STEP]].",
                    "Khi có công cụ Deferred, mở khóa qua tool_search với query là tên server (mỗi lần 1 server).",
                    "Dùng view_image (hoặc assistant_send_photo kèm sendToModel: true) để trực tiếp quan sát ảnh bitmap cục bộ ở lượt [[RESULT]] kế tiếp."
                ],
                "samples": [
                    "[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\",\"start_line\":1,\"end_line\":120}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"view_image\",\"arguments\":{\"path\":\"screenshot.png\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"agent-desktop\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_mcp\"}}[[/CALL]]"
                ]
            }),
            "appearance" => json!({
                "topic": "appearance",
                "current": Self::current_appearance_json(&cfg),
                "allowedValues": {
                    "themeMode": ["light", "dark", "system"],
                    "accent": ["emerald", "blue", "indigo", "rose", "amber", "graphite"],
                    "surface": ["default", "slate", "warm"],
                    "font": ["system", "sans", "mono"],
                    "fontScale": ["compact", "default", "comfortable"],
                    "language": ["vi", "en"],
                    "sidebarOpen": [true, false],
                    "sidebarWidth": "240..420",
                    "reset": true
                },
                "sync": "Tự lưu vào ~/.codex-hub/config.json và đồng bộ realtime qua SSE (ui_state_updated) lên cửa sổ Desktop.",
                "samples": [
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_appearance\",\"themeMode\":\"dark\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_appearance\",\"accent\":\"indigo\",\"surface\":\"slate\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_appearance\",\"reset\":true}}[[/CALL]]"
                ]
            }),
            "mcp" => json!({
                "topic": "mcp",
                "systemMcp": sys_mcps.iter().map(|s| json!({
                    "id": s.id,
                    "enabled": s.enabled,
                    "tools": s.tools.iter().map(|t| &t.name).collect::<Vec<_>>()
                })).collect::<Vec<_>>(),
                "externalMcpCount": ext_mcps.len(),
                "policyValues": ["allow", "ask", "deny"],
                "notes": [
                    "External MCP lưu trong ~/.codex/config.toml (vùng cấm cứng — không sửa bằng exec_command/apply_patch; quản lý MCP hiện có qua hub_control, còn thêm MCP mới thì hướng dẫn người dùng vào Settings → MCP Servers).",
                    "list_mcp chỉ liệt kê tên biến env/header và ẩn hoàn toàn giá trị secret.",
                    "Không được tự tắt hub_self qua hub_control để tránh mất quyền tự điều khiển giữa phiên."
                ],
                "samples": [
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_mcp\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"toggle_mcp\",\"name\":\"hub_web\",\"enabled\":true}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_mcp_policy\",\"name\":\"demo\",\"policy\":\"allow\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"test_mcp\",\"name\":\"demo\"}}[[/CALL]]"
                ]
            }),
            "skills" => json!({
                "topic": "skills",
                "priorityOrder": [
                    "1. Project local (.agents/skills, .agent/skills, .claude/skills — chỉ trong phiên dự án)",
                    "2. ~/CodexAssistant/skills/ (workspace)",
                    "3. ~/.codex-hub/skills/ (custom user — tạo/sửa qua skill_manage)",
                    "4. extra_dirs trong ~/.codex-hub/skills-config.json",
                    "5. ~/.codex/skills/ (bỏ .system/)",
                    "6. ~/.codex-hub/builtin-skills/ (KHÔNG sửa tay — bị ghi đè khi nâng cấp app)"
                ],
                "totalDetected": skills_snap.as_ref().map(|s| s.skills.len()).unwrap_or(0),
                "samples": [
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_skills\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"toggle_skill\",\"name\":\"codebase-reviewer\",\"enabled\":true}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"skill_manage\",\"arguments\":{\"action\":\"create\",\"name\":\"my-skill\",\"description\":\"Mô tả ngắn <=120 ký tự\",\"content\":\"# Hướng dẫn\"}}[[/CALL]]"
                ]
            }),
            "settings" => json!({
                "topic": "settings",
                "current": {
                    "defaultModel": cfg.default_model,
                    "useSavedChats": cfg.use_saved_chats,
                    "showBrowserDuringTurns": cfg.show_browser_during_turns,
                    "muteBrowserAudio": cfg.mute_browser_audio,
                    "lowResourceEnabled": cfg.low_resource.enabled,
                    "maxConcurrentTurnsPerProfile": cfg.max_concurrent_turns_per_profile,
                    "browserEngine": cfg.browser_engine.as_slug(),
                },
                "allowedBrowserEngines": ["webview", "auto", "chrome"],
                "sample": "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"update_settings\",\"useSavedChats\":false,\"showBrowserDuringTurns\":true}}[[/CALL]]"
            }),
            "automation" => json!({
                "topic": "automation",
                "guide": [
                    "Lệnh chạy 1 lần dài > 20s (build/test/script nền): dùng async_exec (hỗ trợ purpose, notify_each; mặc định gom lô Fan-in và giữ nguyên mục tiêu gốc + checklist khi đánh thức lại).",
                    "Lịch chạy lặp lại hoặc nhắc việc theo giờ: dùng cronjob_manage (preScript chỉ nhận tên file .mjs chạy bằng Node.js; preCommand cần allowExec=true).",
                    "Ghi nhớ dài hạn: memory_manage (notes/profile/preferences).",
                    "Tra cứu hội thoại cũ hoặc đồ thị tệp: session_search."
                ],
                "samples": [
                    "[[CALL]]{\"name\":\"cronjob_manage\",\"arguments\":{\"action\":\"list\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"get_status\"}}[[/CALL]]"
                ]
            }),
            "agents" => {
                let agents = self.assistant.agents().list().unwrap_or_default();
                json!({
                    "topic": "agents",
                    "guide": [
                        "Đội ngũ Chuyên gia (Specialist Agents) lưu tại ~/.codex-hub/agents.json, quản lý tại menu riêng `Chuyên gia` trên thanh trái 5 mục (Chat, Chuyên gia, Lịch chạy, Giám sát, Settings); mỗi chuyên gia sở hữu bản sắc, model mặc định, allowlist Skills/MCP 3 chế độ (Kế thừa = null, Chọn lọc = mảng, Tắt hết = []) và Bộ nhớ 2 tầng riêng (~/.codex-hub/memory/profile.md chung + ~/.codex-hub/agents/<id>/memory/{playbook.md,notes.md} cô lập).",
                        "Gọi chéo chuyên gia bằng @handle ở đầu câu (vd @kysu ..., @studio ...), lệnh /use <handle> trên Telegram, hoặc công cụ nội bộ ask_agent(agent, task, background?) khi chuyên gia đang bật allowDelegate (đặt background: true để chạy nền không chặn luồng chính, tự gom fan-in về lại thread cha)."
                    ],
                    "agents": agents,
                    "samples": [
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_agents\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"kysu\",\"task\":\"Kiểm tra kiến trúc module hiện tại\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"studio\",\"task\":\"Lập dàn ý tập podcast mới\",\"background\":true}}[[/CALL]]"
                    ]
                })
            }
            "troubleshooting" => json!({
                "topic": "troubleshooting",
                "cliCommands": [
                    "codex-hub doctor — kiểm tra sức khỏe gateway, trình duyệt và cấu hình",
                    "codex-hub route status — kiểm tra kết nối ~/.codex/config.toml cho Codex CLI",
                    "codex-hub mcp schedule | telegram | assistant-telegram"
                ],
                "paths": {
                    "hubHome": hub_home.display().to_string(),
                    "config": hub_home.join("config.json").display().to_string(),
                    "assistantConfig": hub_home.join("assistant.json").display().to_string(),
                    "systemMcp": hub_home.join("system-mcp.json").display().to_string(),
                    "skillsConfig": hub_home.join("skills-config.json").display().to_string()
                }
            }),
            other => {
                return Err(format!(
                    "Chủ đề `hub_help` không hợp lệ: `{other}`. Hỗ trợ: overview, protocol, appearance, agents, mcp, skills, settings, automation, troubleshooting."
                ));
            }
        };

        serde_json::to_string_pretty(&body).map_err(|e| format!("Serialize hub_help lỗi: {e}"))
    }

    async fn execute_control(&self, args: &Value) -> Result<String, String> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        let is_write_action = matches!(
            action.as_str(),
            "set_appearance" | "update_settings" | "toggle_mcp" | "set_mcp_policy" | "toggle_skill"
        );
        if is_write_action && !self.allow_write {
            return Err(
                "Phiên tự động chỉ đọc không được thay đổi cấu hình Codex Hub.".to_string(),
            );
        }

        let hub_home = self.assistant.hub_home();
        match action.as_str() {
            "get_status" => {
                let cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let asst_cfg = self.assistant.get_config().map_err(|e| e.to_string())?;
                let profiles = ProfileStore::new(hub_home)
                    .list_profiles(None)
                    .unwrap_or_default();
                let limits = LimitStore::new(hub_home).list_all().unwrap_or_default();
                let sys_mcps = self.assistant.list_system_mcp_servers();
                let ext_mcps = list_mcp_servers(hub_home, None).unwrap_or_default();
                let skills_snap = self
                    .assistant
                    .skills()
                    .scan_skills_with_project(self.project_root.as_deref())
                    .ok();

                let mut by_provider = serde_json::Map::new();
                for p in &profiles {
                    let slug = p.provider.as_slug();
                    let entry = by_provider
                        .entry(slug.to_string())
                        .or_insert_with(|| json!({ "total": 0, "enabled": 0, "signedIn": 0 }));
                    if let Some(obj) = entry.as_object_mut() {
                        if let Some(v) = obj.get("total").and_then(Value::as_u64) {
                            obj.insert("total".into(), json!(v + 1));
                        }
                        if !p.disabled {
                            if let Some(v) = obj.get("enabled").and_then(Value::as_u64) {
                                obj.insert("enabled".into(), json!(v + 1));
                            }
                        }
                        if p.auth_status == ProfileAuthStatus::SignedIn {
                            if let Some(v) = obj.get("signedIn").and_then(Value::as_u64) {
                                obj.insert("signedIn".into(), json!(v + 1));
                            }
                        }
                    }
                }

                let out = json!({
                    "app": {
                        "version": env!("CARGO_PKG_VERSION"),
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                        "hubHome": hub_home.display().to_string(),
                        "host": cfg.host,
                        "port": cfg.port,
                    },
                    "appearance": Self::current_appearance_json(&cfg),
                    "settings": {
                        "defaultModel": cfg.default_model,
                        "browserEngine": cfg.browser_engine.as_slug(),
                        "useSavedChats": cfg.use_saved_chats,
                        "showBrowserDuringTurns": cfg.show_browser_during_turns,
                        "muteBrowserAudio": cfg.mute_browser_audio,
                        "lowResourceEnabled": cfg.low_resource.enabled,
                        "maxConcurrentTurnsPerProfile": cfg.max_concurrent_turns_per_profile,
                    },
                    "assistant": {
                        "defaultModel": asst_cfg.default_model,
                        "defaultReasoningEffort": asst_cfg.default_reasoning_effort,
                        "fullAccess": self.full_access,
                        "memoryEnabled": asst_cfg.memory_enabled,
                        "skillsEnabled": asst_cfg.skills_enabled,
                    },
                    "profilesSummary": {
                        "total": profiles.len(),
                        "limitRecords": limits.len(),
                        "byProvider": by_provider,
                    },
                    "counts": {
                        "systemMcpTotal": sys_mcps.len(),
                        "systemMcpEnabled": sys_mcps.iter().filter(|s| s.enabled).count(),
                        "externalMcpTotal": ext_mcps.len(),
                        "externalMcpEnabled": ext_mcps.iter().filter(|s| s.enabled).count(),
                        "skillsTotal": skills_snap.as_ref().map(|s| s.skills.len()).unwrap_or(0),
                        "skillsEnabled": skills_snap.as_ref().map(|s| s.skills.iter().filter(|i| i.enabled).count()).unwrap_or(0),
                    }
                });
                serde_json::to_string_pretty(&out).map_err(|e| format!("Serialize lỗi: {e}"))
            }
            "set_appearance" => {
                let mut cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let mut changed = Vec::new();
                if args.get("reset").and_then(Value::as_bool) == Some(true) {
                    cfg.theme_mode = Some("system".to_string());
                    cfg.accent_color = Some("emerald".to_string());
                    cfg.surface_preset = Some("default".to_string());
                    cfg.font_preset = Some("system".to_string());
                    cfg.font_scale = Some("default".to_string());
                    changed.push("reset");
                }
                if let Some(raw) = args.get("themeMode").and_then(Value::as_str) {
                    let norm = normalize_theme_mode(raw).ok_or_else(|| {
                        format!(
                            "`themeMode` không hợp lệ: `{raw}`. Giá trị hợp lệ: light, dark, system."
                        )
                    })?;
                    cfg.theme_mode = Some(norm.to_string());
                    changed.push("themeMode");
                }
                if let Some(raw) = args.get("accent").and_then(Value::as_str) {
                    let norm = normalize_accent_color(raw).ok_or_else(|| {
                        format!(
                            "`accent` không hợp lệ: `{raw}`. Giá trị hợp lệ: emerald, blue, indigo, rose, amber, graphite."
                        )
                    })?;
                    cfg.accent_color = Some(norm.to_string());
                    changed.push("accent");
                }
                if let Some(raw) = args.get("surface").and_then(Value::as_str) {
                    let norm = normalize_surface_preset(raw).ok_or_else(|| {
                        format!(
                            "`surface` không hợp lệ: `{raw}`. Giá trị hợp lệ: default, slate, warm."
                        )
                    })?;
                    cfg.surface_preset = Some(norm.to_string());
                    changed.push("surface");
                }
                if let Some(raw) = args.get("font").and_then(Value::as_str) {
                    let norm = normalize_font_preset(raw).ok_or_else(|| {
                        format!(
                            "`font` không hợp lệ: `{raw}`. Giá trị hợp lệ: system, sans, mono."
                        )
                    })?;
                    cfg.font_preset = Some(norm.to_string());
                    changed.push("font");
                }
                if let Some(raw) = args.get("fontScale").and_then(Value::as_str) {
                    let norm = normalize_font_scale(raw).ok_or_else(|| {
                        format!(
                            "`fontScale` không hợp lệ: `{raw}`. Giá trị hợp lệ: compact, default, comfortable."
                        )
                    })?;
                    cfg.font_scale = Some(norm.to_string());
                    changed.push("fontScale");
                }
                if let Some(raw) = args.get("language").and_then(Value::as_str) {
                    let low = raw.trim().to_ascii_lowercase();
                    let norm = if low == "en" || low == "english" || low.contains("anh") {
                        "en"
                    } else if low == "vi" || low == "vietnamese" || low.contains("việt") {
                        "vi"
                    } else {
                        return Err(format!(
                            "`language` không hợp lệ: `{raw}`. Giá trị hợp lệ: vi, en."
                        ));
                    };
                    cfg.language = norm.to_string();
                    changed.push("language");
                }
                if let Some(open) = args.get("sidebarOpen").and_then(Value::as_bool) {
                    cfg.sidebar_open = open;
                    changed.push("sidebarOpen");
                }
                if let Some(w) = args.get("sidebarWidth").and_then(Value::as_u64) {
                    cfg.sidebar_width = (w as u16).clamp(240, 420);
                    changed.push("sidebarWidth");
                }
                if changed.is_empty() {
                    return Err(
                        "Chưa truyền trường giao diện nào để cập nhật (vd: themeMode, accent, surface, font, fontScale, language, sidebarOpen, sidebarWidth, reset)."
                            .to_string(),
                    );
                }
                cfg.save(hub_home).map_err(|e| e.to_string())?;
                Self::emit_ui_state(&self.assistant, &cfg);
                Ok(json!({
                    "ok": true,
                    "changed": changed,
                    "appearance": Self::current_appearance_json(&cfg),
                    "realtimeSynced": true
                })
                .to_string())
            }
            "update_settings" => {
                let mut cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let mut changed = Vec::new();
                if let Some(model) = args
                    .get("defaultModel")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    cfg.default_model = model.to_string();
                    changed.push("defaultModel");
                }
                if let Some(v) = args.get("useSavedChats").and_then(Value::as_bool) {
                    cfg.use_saved_chats = v;
                    changed.push("useSavedChats");
                }
                if let Some(v) = args.get("showBrowserDuringTurns").and_then(Value::as_bool) {
                    cfg.show_browser_during_turns = v;
                    changed.push("showBrowserDuringTurns");
                }
                if let Some(v) = args.get("muteBrowserAudio").and_then(Value::as_bool) {
                    cfg.mute_browser_audio = v;
                    changed.push("muteBrowserAudio");
                }
                if let Some(v) = args.get("lowResourceEnabled").and_then(Value::as_bool) {
                    cfg.low_resource.enabled = v;
                    changed.push("lowResourceEnabled");
                }
                if let Some(v) = args
                    .get("maxConcurrentTurnsPerProfile")
                    .and_then(Value::as_u64)
                {
                    cfg.max_concurrent_turns_per_profile = (v as usize).clamp(1, 4);
                    changed.push("maxConcurrentTurnsPerProfile");
                }
                if let Some(raw) = args.get("browserEngine").and_then(Value::as_str) {
                    let mode = BrowserEngineMode::from_slug(raw).ok_or_else(|| {
                        format!(
                            "`browserEngine` không hợp lệ: `{raw}`. Giá trị hợp lệ: webview, auto, chrome."
                        )
                    })?;
                    cfg.browser_engine = mode;
                    changed.push("browserEngine");
                }
                if changed.is_empty() {
                    return Err("Chưa truyền tham số cài đặt nào để cập nhật.".to_string());
                }
                cfg.save(hub_home).map_err(|e| e.to_string())?;
                let engine = self.assistant.engine();
                engine.set_use_saved_chats(cfg.use_saved_chats);
                engine.set_window_mode(if cfg.show_browser_during_turns {
                    BrowserWindowMode::Headed
                } else {
                    BrowserWindowMode::HeadlessNew
                });
                engine.set_max_concurrent_turns_per_profile(cfg.max_concurrent_turns_per_profile);
                Ok(json!({
                    "ok": true,
                    "changed": changed,
                    "settings": {
                        "defaultModel": cfg.default_model,
                        "useSavedChats": cfg.use_saved_chats,
                        "showBrowserDuringTurns": cfg.show_browser_during_turns,
                        "muteBrowserAudio": cfg.mute_browser_audio,
                        "lowResourceEnabled": cfg.low_resource.enabled,
                        "maxConcurrentTurnsPerProfile": cfg.max_concurrent_turns_per_profile,
                        "browserEngine": cfg.browser_engine.as_slug(),
                    }
                })
                .to_string())
            }
            "list_mcp" => {
                let sys_mcps = self.assistant.list_system_mcp_servers();
                let ext_mcps = list_mcp_servers(hub_home, None).map_err(|e| e.to_string())?;
                let cache = load_mcp_inspect_cache(hub_home);
                let external_json: Vec<Value> = ext_mcps
                    .into_iter()
                    .map(|s| {
                        let cached = cache.get(&s.name);
                        let oauth = get_mcp_oauth_status(hub_home, &s.name);
                        let env_keys: Vec<String> = s.env.keys().cloned().collect();
                        let header_keys: Vec<String> = s.headers.keys().cloned().collect();
                        json!({
                            "name": s.name,
                            "enabled": s.enabled,
                            "transport": s.transport,
                            "policy": s.policy,
                            "command": s.command,
                            "url": s.url,
                            "envKeys": env_keys,
                            "headerKeys": header_keys,
                            "hasBearerTokenEnv": s.bearer_token_env_var.is_some(),
                            "oauthConnected": oauth.state == McpOAuthState::Connected,
                            "lastInspect": cached.map(|c| json!({
                                "ok": c.ok,
                                "toolCount": c.tools.len(),
                                "tools": c.tools.iter().take(20).map(|t| &t.name).collect::<Vec<_>>(),
                                "latencyMs": c.latency_ms,
                                "error": c.error,
                            }))
                        })
                    })
                    .collect();
                let out = json!({
                    "systemMcp": sys_mcps,
                    "externalMcp": external_json,
                });
                serde_json::to_string_pretty(&out).map_err(|e| format!("Serialize lỗi: {e}"))
            }
            "toggle_mcp" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu tham số `name` của MCP server.".to_string())?;
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "Thiếu tham số boolean `enabled`.".to_string())?;
                if name.eq_ignore_ascii_case(SYSTEM_MCP_SELF_ID) {
                    return Err(
                        "Không thể tự tắt `hub_self` qua `hub_control` để tránh mất công cụ tự điều khiển giữa phiên. Hãy tắt thủ công trong Settings → MCP Servers nếu cần."
                            .to_string(),
                    );
                }
                if name.eq_ignore_ascii_case(crate::SYSTEM_MCP_MEDIA_ID)
                    || name.eq_ignore_ascii_case(crate::SYSTEM_MCP_WEB_ID)
                {
                    let mut sys_cfg = self.assistant.system_mcp_config();
                    if name.eq_ignore_ascii_case(crate::SYSTEM_MCP_MEDIA_ID) {
                        sys_cfg.media_enabled = enabled;
                    } else {
                        sys_cfg.web_enabled = enabled;
                    }
                    self.assistant
                        .save_system_mcp_config(&sys_cfg)
                        .map_err(|e| e.to_string())?;
                    return Ok(json!({
                        "ok": true,
                        "kind": "system",
                        "name": name,
                        "enabled": enabled,
                        "mcpCatalogChanged": true,
                    })
                    .to_string());
                }
                let updated =
                    toggle_mcp_server(hub_home, None, name, enabled).map_err(|e| e.to_string())?;
                self.assistant.invalidate_mcp_cache().await;
                Ok(json!({
                    "ok": true,
                    "kind": "external",
                    "name": updated.name,
                    "enabled": updated.enabled,
                    "mcpCatalogChanged": true,
                })
                .to_string())
            }
            "set_mcp_policy" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu tham số `name` của MCP server.".to_string())?;
                let raw_policy = args
                    .get("policy")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let policy = match raw_policy.as_str() {
                    "allow" => McpToolPolicy::Allow,
                    "ask" => McpToolPolicy::Ask,
                    "deny" => McpToolPolicy::Deny,
                    _ => {
                        return Err(format!(
                            "`policy` không hợp lệ: `{raw_policy}`. Giá trị hợp lệ: allow, ask, deny."
                        ));
                    }
                };
                set_mcp_policy(hub_home, None, name, policy).map_err(|e| e.to_string())?;
                self.assistant.invalidate_mcp_cache().await;
                Ok(json!({
                    "ok": true,
                    "name": name,
                    "policy": raw_policy,
                    "mcpCatalogChanged": true,
                })
                .to_string())
            }
            "test_mcp" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu tham số `name` của MCP server.".to_string())?;
                let servers = list_mcp_servers(hub_home, None).map_err(|e| e.to_string())?;
                let cfg = servers
                    .into_iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| format!("Không tìm thấy External MCP server `{name}`."))?;
                let res = test_mcp_server_with_hub_home(&cfg, Some(hub_home)).await;
                let _ = save_mcp_inspect_cache(hub_home, &res);
                Ok(json!({
                    "ok": res.ok,
                    "serverName": res.server_name,
                    "transport": res.transport,
                    "latencyMs": res.latency_ms,
                    "toolCount": res.tools.len(),
                    "tools": res.tools.into_iter().take(40).collect::<Vec<_>>(),
                    "error": res.error,
                })
                .to_string())
            }
            "list_skills" => {
                let snap = self
                    .assistant
                    .skills()
                    .scan_skills_with_project(self.project_root.as_deref())
                    .map_err(|e| e.to_string())?;
                let out = json!({
                    "total": snap.skills.len(),
                    "enabled": snap.skills.iter().filter(|s| s.enabled).count(),
                    "extraDirs": snap.extra_dirs,
                    "skills": snap.skills.into_iter().map(|s| json!({
                        "id": s.id,
                        "name": s.name,
                        "source": s.source,
                        "enabled": s.enabled,
                        "bundled": s.bundled,
                        "description": s.description,
                    })).collect::<Vec<_>>(),
                });
                serde_json::to_string_pretty(&out).map_err(|e| format!("Serialize lỗi: {e}"))
            }
            "toggle_skill" => {
                let raw_target = args
                    .get("skillId")
                    .or_else(|| args.get("name"))
                    .or_else(|| args.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Thiếu `skillId` hoặc `name` của skill.".to_string())?;
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "Thiếu tham số boolean `enabled`.".to_string())?;
                let mgr = self.assistant.skills();
                let snap = mgr
                    .scan_skills_with_project(self.project_root.as_deref())
                    .map_err(|e| e.to_string())?;
                let found = snap
                    .skills
                    .iter()
                    .find(|s| s.id == raw_target || s.name.eq_ignore_ascii_case(raw_target))
                    .ok_or_else(|| format!("Không tìm thấy skill `{raw_target}`."))?;
                let skill_id = found.id.clone();
                let skill_name = found.name.clone();
                let updated = mgr
                    .toggle_skill(&skill_id, enabled)
                    .map_err(|e| e.to_string())?;
                let final_enabled = updated
                    .skills
                    .iter()
                    .find(|s| s.id == skill_id)
                    .map(|s| s.enabled)
                    .unwrap_or(enabled);
                Ok(json!({
                    "ok": true,
                    "skillId": skill_id,
                    "name": skill_name,
                    "enabled": final_enabled,
                })
                .to_string())
            }
            "list_profiles" => {
                let profiles = ProfileStore::new(hub_home)
                    .list_profiles(None)
                    .map_err(|e| e.to_string())?;
                let limits = LimitStore::new(hub_home).list_all().unwrap_or_default();
                let list: Vec<Value> = profiles
                    .into_iter()
                    .map(|p| {
                        let lim = limits
                            .iter()
                            .find(|l| l.provider == p.provider && l.profile_id == p.id);
                        json!({
                            "provider": p.provider.as_slug(),
                            "id": p.id,
                            "displayName": p.display_name,
                            "disabled": p.disabled,
                            "authStatus": format!("{:?}", p.auth_status),
                            "preferHeaded": p.prefer_headed,
                            "limitStatus": lim.map(|l| l.status.as_slug()),
                            "planName": lim.and_then(|l| l.plan_name.clone()),
                            "resetAtMs": lim.and_then(|l| l.reset_at_ms),
                            "summary": lim.map(|l| l.summary.clone()),
                        })
                    })
                    .collect();
                serde_json::to_string_pretty(&json!({
                    "total": list.len(),
                    "profiles": list,
                }))
                .map_err(|e| format!("Serialize lỗi: {e}"))
            }
            "list_agents" => {
                let agents = self
                    .assistant
                    .agents()
                    .list()
                    .map_err(|e| e.to_string())?;
                serde_json::to_string_pretty(&json!({
                    "total": agents.len(),
                    "agents": agents,
                }))
                .map_err(|e| format!("Serialize lỗi: {e}"))
            }
            other => Err(format!(
                "Action `hub_control` không hợp lệ: `{other}`. Hỗ trợ: get_status, set_appearance, update_settings, list_mcp, toggle_mcp, set_mcp_policy, test_mcp, list_skills, toggle_skill, list_profiles, list_agents."
            )),
        }
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for HubSelfBuiltinTools {
    fn server_name(&self) -> &str {
        SYSTEM_MCP_SELF_ID
    }

    fn tool_schemas(&self) -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "name": TOOL_HUB_HELP,
                "description": "Tra cứu hướng dẫn, snapshot runtime thật của Codex Hub và mẫu [[CALL]] theo chủ đề.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "topic": {
                            "type": "string",
                            "enum": ["overview", "protocol", "appearance", "agents", "mcp", "skills", "settings", "automation", "troubleshooting"],
                            "description": "Chủ đề cần tra cứu (mặc định overview)."
                        }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_HUB_CONTROL,
                "description": "Xem thông số và điều khiển trực tiếp Codex Hub (giao diện Dark/Light/màu nhấn đồng bộ realtime, cài đặt, MCP servers, skills, profiles).",
                "parameters": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "get_status",
                                "set_appearance",
                                "update_settings",
                                "list_mcp",
                                "toggle_mcp",
                                "set_mcp_policy",
                                "test_mcp",
                                "list_skills",
                                "toggle_skill",
                                "list_profiles",
                                "list_agents"
                            ]
                        },
                        "themeMode": { "type": "string", "description": "light | dark | system (set_appearance)." },
                        "accent": { "type": "string", "description": "emerald | blue | indigo | rose | amber | graphite (set_appearance)." },
                        "surface": { "type": "string", "description": "default | slate | warm (set_appearance)." },
                        "font": { "type": "string", "description": "system | sans | mono (set_appearance)." },
                        "fontScale": { "type": "string", "description": "compact | default | comfortable (set_appearance)." },
                        "language": { "type": "string", "description": "vi | en (set_appearance)." },
                        "sidebarOpen": { "type": "boolean" },
                        "sidebarWidth": { "type": "integer" },
                        "reset": { "type": "boolean", "description": "Đặt lại giao diện về mặc định (set_appearance)." },
                        "defaultModel": { "type": "string" },
                        "useSavedChats": { "type": "boolean" },
                        "showBrowserDuringTurns": { "type": "boolean" },
                        "muteBrowserAudio": { "type": "boolean" },
                        "lowResourceEnabled": { "type": "boolean" },
                        "maxConcurrentTurnsPerProfile": { "type": "integer" },
                        "browserEngine": { "type": "string", "description": "webview | auto | chrome." },
                        "name": { "type": "string", "description": "Tên MCP server hoặc skill." },
                        "skillId": { "type": "string", "description": "ID skill đầy đủ (tùy chọn thay cho name)." },
                        "enabled": { "type": "boolean" },
                        "policy": { "type": "string", "enum": ["allow", "ask", "deny"] }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        let bare = wire_name
            .trim()
            .strip_prefix("functions.")
            .unwrap_or(wire_name.trim());
        match bare {
            TOOL_HUB_HELP | "mcp__hub_self__hub_help" => Some(self.execute_help(&arguments)),
            TOOL_HUB_CONTROL | "mcp__hub_self__hub_control" => {
                Some(self.execute_control(&arguments).await)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_browser_host::{FailoverSettings, ProfileFailoverCoordinator};
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, HubError, ProviderId, SurfaceAcquireRequest,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig, WebTurnEngine};
    use std::fs;
    use std::sync::Arc;
    use uuid::Uuid;

    struct DummyHost;

    #[async_trait::async_trait]
    impl BrowserSurfaceHost for DummyHost {
        async fn acquire_surface(
            &self,
            req: SurfaceAcquireRequest,
        ) -> Result<AcquiredSurfaceDescriptor, HubError> {
            Ok(AcquiredSurfaceDescriptor {
                surface_id: "s1".into(),
                provider: req.provider,
                profile_id: req.profile_id,
                cdp_ws_url: "ws://127.0.0.1:1/devtools/page/1".into(),
                target_url: "about:blank".into(),
                reused: false,
                acquire_ms: 1,
            })
        }
        async fn release_surface(&self, _: &str, _: bool) -> Result<(), HubError> {
            Ok(())
        }
        async fn set_window_mode(
            &self,
            _: ProviderId,
            _: &str,
            _: BrowserWindowMode,
        ) -> Result<(), HubError> {
            Ok(())
        }
    }

    fn make_service(tmp: &PathBuf) -> AssistantService {
        fs::create_dir_all(tmp).expect("mkdir");
        let profiles = ProfileStore::new(tmp);
        let limits = LimitStore::new(tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(tmp),
            TelemetryStore::new(tmp),
            TurnEngineConfig::default(),
        ));
        AssistantService::new(tmp, engine)
    }

    #[tokio::test]
    async fn hub_self_help_and_control_appearance_emits_realtime_event() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-self-tool-{}", Uuid::new_v4()));
        let svc = make_service(&tmp);
        let mut rx = svc.subscribe_realtime();
        let tools = HubSelfBuiltinTools::new(svc.clone(), None, true, true);

        let help_out = tools
            .execute(TOOL_HUB_HELP, json!({ "topic": "overview" }))
            .await
            .expect("handled")
            .expect("ok");
        let help_json: Value = serde_json::from_str(&help_out).expect("json");
        assert_eq!(help_json["topic"], "overview");
        assert!(help_json["runtime"]["version"].is_string());

        let app_out = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "set_appearance",
                    "themeMode": "tối",
                    "accent": "xanh dương",
                    "surface": "slate",
                    "font": "mono",
                    "fontScale": "compact"
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let app_json: Value = serde_json::from_str(&app_out).expect("json");
        assert_eq!(app_json["appearance"]["themeMode"], "dark");
        assert_eq!(app_json["appearance"]["accent"], "blue");

        let ev = rx.try_recv().expect("ui_state_updated event");
        assert!(matches!(
            ev,
            AssistantRealtimeEvent::UiStateUpdated {
                ref theme_mode,
                ref accent,
                ..
            } if theme_mode == "dark" && accent == "blue"
        ));

        let loaded = HubConfig::load_or_default(&tmp).expect("load cfg");
        assert_eq!(loaded.theme_mode.as_deref(), Some("dark"));
        assert_eq!(loaded.accent_color.as_deref(), Some("blue"));

        // Chặn tự tắt hub_self.
        let deny_self = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "toggle_mcp", "name": "hub_self", "enabled": false }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(deny_self.contains("hub_self"));

        // Chế độ chỉ đọc không cho ghi.
        let ro_tools = HubSelfBuiltinTools::new(svc, None, false, false);
        let ro_err = ro_tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "set_appearance", "themeMode": "light" }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(ro_err.contains("chỉ đọc"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn hub_self_manages_skills_and_system_mcp_and_settings() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-self-mgr-{}", Uuid::new_v4()));
        let svc = make_service(&tmp);
        svc.skills().sync_builtin_skills(false).expect("sync");
        let tools = HubSelfBuiltinTools::new(svc.clone(), None, true, true);

        let toggled = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "toggle_skill",
                    "name": "codebase-reviewer",
                    "enabled": false
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let t_json: Value = serde_json::from_str(&toggled).expect("json");
        assert_eq!(t_json["enabled"], false);

        let mcp_tog = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "toggle_mcp",
                    "name": "hub_web",
                    "enabled": false
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let m_json: Value = serde_json::from_str(&mcp_tog).expect("json");
        assert_eq!(m_json["mcpCatalogChanged"], true);
        assert!(!svc.system_mcp_config().web_enabled);

        let settings_out = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "update_settings",
                    "useSavedChats": false,
                    "maxConcurrentTurnsPerProfile": 2
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let s_json: Value = serde_json::from_str(&settings_out).expect("json");
        assert_eq!(s_json["settings"]["useSavedChats"], false);
        assert!(!svc.engine().use_saved_chats());

        let _ = fs::remove_dir_all(&tmp);
    }
}
