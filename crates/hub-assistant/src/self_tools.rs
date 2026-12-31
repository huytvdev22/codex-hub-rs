//! System MCP in-process `hub_self` — giúp Assistant tự hiểu về chính Codex Hub và điều khiển trực tiếp:
//! - `hub_help(topic)`: trả hướng dẫn ngắn gọn theo chủ đề + snapshot runtime thật + mẫu `[[CALL]]`.
//! - `hub_control(action, ...)`: đọc/cập nhật giao diện (đồng bộ realtime qua SSE), cấu hình,
//!   MCP servers (ẩn tuyệt đối giá trị secret), skills và profiles.

use crate::agents::{sanitize_agent_id, UpsertAgentInput};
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
    NotificationCompletionMode, NotificationSoundMode,
};
use serde_json::{json, Value};
use std::path::PathBuf;

const MAX_SPECIALIST_AGENTS: usize = 20;

pub struct HubSelfBuiltinTools {
    assistant: AssistantService,
    project_root: Option<PathBuf>,
    allow_write: bool,
    full_access: bool,
    allow_agent_manage: bool,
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
            allow_agent_manage: allow_write,
        }
    }

    pub fn with_agent_manage(mut self, allow: bool) -> Self {
        self.allow_agent_manage = allow;
        self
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
                    "topics": ["overview", "protocol", "appearance", "notifications", "agents", "mcp", "skills", "settings", "automation", "troubleshooting"],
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
                    "Khi người dùng yêu cầu kiểm tra hoặc tích hợp một MCP server mới ở phiên đang bật Full access, hãy chủ động smoke-test giao thức MCP stdio (gửi thử gói JSON-RPC `initialize` + `tools/list` qua exec_command vào binary/script MCP đó) để xác nhận server hoạt động thật trước khi hướng dẫn người dùng thêm vào Settings → MCP Servers.",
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
                    "browserEngineNote": "Khi chọn webview, 5 provider (Gemini, ChatGPT, Claude, Duck.ai, M365 Copilot) chạy Native WebView; riêng AI Studio luôn thống nhất chạy Chrome CDP cho cả Chat, TTS, Sign in và Show Browser (tôn trọng showBrowserDuringTurns). Tiến trình Chrome HeadlessNew tự thu hồi theo Idle Reaper 2 tầng TTL: 3 phút (1 phút khi bật lowResource) cho TTS/tiến trình rỗng và 8 phút (4 phút khi bật lowResource) cho Chat; không tự đóng cửa sổ Headed hoặc tab đang bận.",
                },
                "allowedBrowserEngines": ["webview", "auto", "chrome"],
                "notifications": cfg.notifications,
                "sample": "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"update_settings\",\"useSavedChats\":false,\"showBrowserDuringTurns\":true}}[[/CALL]]"
            }),
            "notifications" => json!({
                "topic": "notifications",
                "current": cfg.notifications,
                "allowedValues": {
                    "completionMode": ["unfocused", "always", "never"],
                    "onErrorOrAlert": [true, false],
                    "onCronComplete": [true, false],
                    "unreadBadge": [true, false],
                    "sound": ["default", "none"]
                },
                "sync": "Tự lưu vào ~/.codex-hub/config.json và đồng bộ realtime tới Desktop Notification Dispatcher (Rust) & UI qua SSE (notifications_updated).",
                "samples": [
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_notifications\",\"completionMode\":\"always\"}}[[/CALL]]",
                    "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"set_notifications\",\"sound\":\"none\"}}[[/CALL]]"
                ]
            }),
            "automation" => json!({
                "topic": "automation",
                "guide": [
                    "Lệnh chạy 1 lần dài > 20s (build/test/script nền): dùng async_exec (hỗ trợ purpose, notify_each; mặc định gom lô Fan-in và giữ nguyên mục tiêu gốc + checklist khi đánh thức lại). Sau khi `start`, KHÔNG poll lặp `status` để chờ trong cùng lượt mà hãy giữ bước hiện tại ở `[>]` và kết thúc phản hồi tạm thời để hệ thống tự đánh thức khi xong.",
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
                        "Đội ngũ Chuyên gia (Specialist Agents) lưu tại ~/.codex-hub/agents.json, quản lý tại menu riêng `Chuyên gia` trên thanh trái 5 mục (Chat, Chuyên gia, Lịch chạy, Giám sát, Settings). Mặc định chỉ khởi tạo duy nhất 1 chuyên gia `default` (`@default`, dùng chung ~/.codex-hub/memory/); người dùng tự tạo thêm chuyên gia khi cần.",
                        "Gọi chéo chuyên gia bằng @handle ở đầu câu (vd @handle ...), lệnh /use <handle> trên Telegram, hoặc công cụ nội bộ ask_agent(agent, task, background?) khi chuyên gia đang bật allowDelegate (đặt background: true để chạy nền không chặn luồng chính, tự gom fan-in về lại thread cha).",
                        "Tạo/sửa/xóa chuyên gia trực tiếp qua `hub_control` (`upsert_agent`, `delete_agent`): luôn gọi `list_skills` và `list_mcp` trước khi chọn `enabledSkills`/`enabledMcps` (không đoán tên). Chỉ tạo/sửa/xóa khi người dùng yêu cầu hoặc cho vai trò lặp lại rõ ràng — KHÔNG tự ý đẻ chuyên gia mới cho tác vụ làm 1 lần.",
                        "Không tự đổi `isDefault`/`telegramDefault` hoặc gọi `delete_agent` nếu người dùng không yêu cầu đích danh. Các thao tác thay đổi chuyên gia bị chặn trong Cron, tác vụ nền hoặc phiên con ủy quyền và không được vượt quyền `allowExec` của phiên hiện tại."
                    ],
                    "agents": agents,
                    "samples": [
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"list_agents\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"upsert_agent\",\"id\":\"reviewer\",\"name\":\"Code Reviewer\",\"handle\":\"@reviewer\",\"icon\":\"shield\",\"description\":\"Review code Rust và phát hiện lỗi\",\"instructions\":\"Chỉ review kỹ, nêu file/dòng và đề xuất sửa ngắn gọn.\",\"allowExec\":false,\"allowDelegate\":false,\"enabledSkills\":[\"codebase-reviewer\"],\"enabledMcps\":[\"hub_self\"]}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"delete_agent\",\"agentId\":\"reviewer\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"<handle>\",\"task\":\"Kiểm tra kiến trúc module hiện tại\"}}[[/CALL]]",
                        "[[CALL]]{\"name\":\"ask_agent\",\"arguments\":{\"agent\":\"<handle>\",\"task\":\"Tác vụ chạy nền\",\"background\":true}}[[/CALL]]"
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
            "set_appearance"
                | "set_notifications"
                | "set_stt_config"
                | "set_tts_config"
                | "update_settings"
                | "toggle_mcp"
                | "set_mcp_policy"
                | "toggle_skill"
                | "upsert_agent"
                | "delete_agent"
        );
        if is_write_action && !self.allow_write {
            return Err(
                "Phiên tự động chỉ đọc không được thay đổi cấu hình Codex Hub.".to_string(),
            );
        }
        if matches!(action.as_str(), "upsert_agent" | "delete_agent") && !self.allow_agent_manage {
            return Err(
                "Chỉ phiên trò chuyện trực tiếp của người dùng mới được tạo, sửa hoặc xóa chuyên gia (bị chặn trong Cron, tác vụ nền hoặc phiên con ủy quyền)."
                    .to_string(),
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
                    "notifications": cfg.notifications,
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
            "get_stt_status" => {
                let stt = self.assistant.stt_provider();
                let cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                if let Some(provider) = stt {
                    Ok(serde_json::to_string(&provider.status()).map_err(|e| e.to_string())?)
                } else {
                    Ok(json!({
                        "engine": cfg.stt.engine,
                        "enabled": cfg.stt.enabled,
                        "ready": false,
                        "note": "Engine STT chưa được gắn vào phiên runtime này."
                    })
                    .to_string())
                }
            }
            "set_stt_config" => {
                let mut cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let mut changed = Vec::new();
                if let Some(v) = args.get("enabled").and_then(Value::as_bool) {
                    cfg.stt.enabled = v;
                    changed.push("enabled");
                }
                if let Some(raw) = args.get("defaultLanguage").and_then(Value::as_str) {
                    let lang = raw.trim().to_ascii_lowercase();
                    if matches!(lang.as_str(), "auto" | "vi" | "en") {
                        cfg.stt.default_language = lang;
                        changed.push("defaultLanguage");
                    } else {
                        return Err(format!("`defaultLanguage` không hợp lệ: `{raw}`. Hỗ trợ: auto, vi, en."));
                    }
                }
                if let Some(v) = args.get("telegramAutoTranscribe").and_then(Value::as_bool) {
                    cfg.stt.telegram_auto_transcribe = v;
                    changed.push("telegramAutoTranscribe");
                }
                if let Some(v) = args.get("telegramEchoTranscript").and_then(Value::as_bool) {
                    cfg.stt.telegram_echo_transcript = v;
                    changed.push("telegramEchoTranscript");
                }
                if let Some(v) = args.get("idleTtlSecs").and_then(Value::as_u64) {
                    cfg.stt.idle_ttl_secs = v.clamp(30, 3600);
                    changed.push("idleTtlSecs");
                }
                if let Some(v) = args.get("threads").and_then(Value::as_u64) {
                    cfg.stt.threads = (v as usize).clamp(1, 8);
                    changed.push("threads");
                }
                if changed.is_empty() {
                    return Err("Không có trường STT nào được cung cấp. Hỗ trợ: enabled, defaultLanguage, telegramAutoTranscribe, telegramEchoTranscript, idleTtlSecs, threads.".to_string());
                }
                cfg.save(hub_home).map_err(|e| e.to_string())?;
                if let Some(provider) = self.assistant.stt_provider() {
                    provider.update_config(cfg.stt.clone());
                }
                Ok(json!({
                    "ok": true,
                    "changed": changed,
                    "stt": cfg.stt
                })
                .to_string())
            }
            "get_tts_status" => {
                let tts = self.assistant.tts_provider();
                let cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                if let Some(provider) = tts {
                    Ok(serde_json::to_string(&provider.status()).map_err(|e| e.to_string())?)
                } else {
                    Ok(json!({
                        "engine": cfg.tts.engine,
                        "enabled": cfg.tts.enabled,
                        "ready": false,
                        "model": cfg.tts.model,
                        "voice": cfg.tts.voice,
                        "speed": cfg.tts.speed,
                        "device": cfg.tts.device,
                        "note": "Engine TTS cục bộ chưa được gắn vào phiên runtime này."
                    })
                    .to_string())
                }
            }
            "set_tts_config" => {
                let mut cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let mut changed = Vec::new();
                if let Some(v) = args.get("enabled").and_then(Value::as_bool) {
                    cfg.tts.enabled = v;
                    changed.push("enabled");
                }
                if let Some(raw) = args.get("model").and_then(Value::as_str) {
                    let m = raw.trim().to_ascii_lowercase();
                    if matches!(m.as_str(), "q8" | "base" | "nano") {
                        cfg.tts.model = m;
                        changed.push("model");
                    } else {
                        return Err(format!("`model` TTS không hợp lệ: `{raw}`. Hỗ trợ: q8, base, nano."));
                    }
                }
                if let Some(raw) = args.get("voice").and_then(Value::as_str) {
                    let v = raw.trim();
                    if !v.is_empty() {
                        cfg.tts.voice = v.to_string();
                        changed.push("voice");
                    }
                }
                if let Some(v) = args.get("speed").and_then(Value::as_f64) {
                    cfg.tts.speed = (v as f32).clamp(0.5, 2.0);
                    changed.push("speed");
                }
                if let Some(raw) = args.get("device").and_then(Value::as_str) {
                    let d = raw.trim().to_ascii_lowercase();
                    if matches!(d.as_str(), "auto" | "cpu" | "gpu") {
                        cfg.tts.device = d;
                        changed.push("device");
                    } else {
                        return Err(format!("`device` TTS không hợp lệ: `{raw}`. Hỗ trợ: auto, cpu, gpu."));
                    }
                }
                if let Some(v) = args.get("idleTtlSecs").and_then(Value::as_u64) {
                    cfg.tts.idle_ttl_secs = v.clamp(30, 3600);
                    changed.push("idleTtlSecs");
                }
                if changed.is_empty() {
                    return Err("Không có trường TTS nào được cung cấp. Hỗ trợ: enabled, model, voice, speed, device, idleTtlSecs.".to_string());
                }
                cfg.save(hub_home).map_err(|e| e.to_string())?;
                if let Some(provider) = self.assistant.tts_provider() {
                    provider.update_config(cfg.tts.clone(), cfg.low_resource.enabled);
                }
                Ok(json!({
                    "ok": true,
                    "changed": changed,
                    "tts": cfg.tts
                })
                .to_string())
            }
            "set_notifications" => {
                let mut cfg = HubConfig::load_or_default(hub_home).map_err(|e| e.to_string())?;
                let mut changed = Vec::new();
                if let Some(raw) = args.get("completionMode").and_then(Value::as_str) {
                    let mode = NotificationCompletionMode::from_slug(raw).ok_or_else(|| {
                        format!(
                            "`completionMode` không hợp lệ: `{raw}`. Giá trị hợp lệ: unfocused, always, never."
                        )
                    })?;
                    cfg.notifications.completion_mode = mode;
                    changed.push("completionMode");
                }
                if let Some(v) = args.get("onErrorOrAlert").and_then(Value::as_bool) {
                    cfg.notifications.on_error_or_alert = v;
                    changed.push("onErrorOrAlert");
                }
                if let Some(v) = args.get("onCronComplete").and_then(Value::as_bool) {
                    cfg.notifications.on_cron_complete = v;
                    changed.push("onCronComplete");
                }
                if let Some(v) = args.get("unreadBadge").and_then(Value::as_bool) {
                    cfg.notifications.unread_badge = v;
                    changed.push("unreadBadge");
                }
                if let Some(raw) = args.get("sound").and_then(Value::as_str) {
                    let mode = NotificationSoundMode::from_slug(raw).ok_or_else(|| {
                        format!("`sound` không hợp lệ: `{raw}`. Giá trị hợp lệ: default, none.")
                    })?;
                    cfg.notifications.sound = mode;
                    changed.push("sound");
                }
                if changed.is_empty() {
                    return Err(
                        "Không có trường thông báo nào được cung cấp. Hỗ trợ: completionMode, onErrorOrAlert, onCronComplete, unreadBadge, sound."
                            .to_string(),
                    );
                }
                cfg.save(hub_home).map_err(|e| e.to_string())?;
                self.assistant
                    .broadcast_notifications_updated(&cfg.notifications);
                Ok(json!({
                    "ok": true,
                    "changed": changed,
                    "notifications": cfg.notifications,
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
                    let _ = ProfileStore::new(hub_home).clear_all_prefer_headed();
                    BrowserWindowMode::HeadlessNew
                });
                engine.set_max_concurrent_turns_per_profile(cfg.max_concurrent_turns_per_profile);
                engine
                    .host()
                    .update_low_resource(cfg.low_resource.clone())
                    .await;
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
                            "disableImageGeneration": p.disable_image_generation,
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
            "upsert_agent" => {
                let current_agents = self
                    .assistant
                    .agents()
                    .list()
                    .map_err(|e| e.to_string())?;

                let raw_id = args
                    .get("id")
                    .or_else(|| args.get("agentId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let (existing, target_id_opt) = if let Some(raw) = raw_id {
                    let clean_bare = raw.trim_start_matches('@');
                    let matched = current_agents
                        .iter()
                        .find(|a| {
                            a.id.eq_ignore_ascii_case(clean_bare)
                                || a.handle
                                    .trim_start_matches('@')
                                    .eq_ignore_ascii_case(clean_bare)
                        })
                        .cloned();
                    let resolved_id = match &matched {
                        Some(ag) => ag.id.clone(),
                        None => sanitize_agent_id(raw).map_err(|e| e.to_string())?,
                    };
                    (matched, Some(resolved_id))
                } else {
                    if let Some(raw_handle) = args
                        .get("handle")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let bare = raw_handle.trim_start_matches('@');
                        if let Some(dup) = current_agents.iter().find(|a| {
                            a.id.eq_ignore_ascii_case(bare)
                                || a.handle
                                    .trim_start_matches('@')
                                    .eq_ignore_ascii_case(bare)
                        }) {
                            return Err(format!(
                                "Mã gọi nhanh `@{bare}` đã thuộc về chuyên gia `{}` (`{}`). Hãy truyền `agentId: \"{}\"` nếu muốn cập nhật chuyên gia này.",
                                dup.name, dup.id, dup.id
                            ));
                        }
                    }
                    (None, None)
                };

                if existing.is_none() && current_agents.len() >= MAX_SPECIALIST_AGENTS {
                    return Err(format!(
                        "Đã đạt giới hạn {MAX_SPECIALIST_AGENTS} chuyên gia. Hãy xóa bớt chuyên gia không còn sử dụng trước khi tạo mới."
                    ));
                }

                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| existing.as_ref().map(|e| e.name.clone()))
                    .ok_or_else(|| "Thiếu tham số `name` khi tạo chuyên gia mới.".to_string())?;

                let default_model = if let Some(val) = args.get("defaultModel") {
                    match val {
                        Value::Null => None,
                        Value::String(s) => {
                            let clean = s.trim();
                            if clean.is_empty() {
                                None
                            } else {
                                Some(clean.to_string())
                            }
                        }
                        _ => {
                            return Err("`defaultModel` phải là chuỗi hoặc null.".to_string());
                        }
                    }
                } else {
                    existing.as_ref().and_then(|e| e.default_model.clone())
                };

                let default_reasoning_effort = if let Some(val) = args.get("defaultReasoningEffort")
                {
                    match val {
                        Value::Null => None,
                        Value::String(s) => {
                            let clean = s.trim();
                            if clean.is_empty() {
                                None
                            } else {
                                Some(clean.to_string())
                            }
                        }
                        _ => {
                            return Err(
                                "`defaultReasoningEffort` phải là chuỗi hoặc null.".to_string()
                            );
                        }
                    }
                } else {
                    existing
                        .as_ref()
                        .and_then(|e| e.default_reasoning_effort.clone())
                };

                let requested_allow_exec = if let Some(val) = args.get("allowExec") {
                    Some(
                        val.as_bool()
                            .ok_or_else(|| "`allowExec` phải là boolean.".to_string())?,
                    )
                } else {
                    None
                };
                if requested_allow_exec == Some(true)
                    && !self.full_access
                    && !existing.as_ref().is_some_and(|e| e.allow_exec)
                {
                    return Err(
                        "Không thể bật `allowExec=true` cho chuyên gia vì phiên hiện tại không có quyền chạy lệnh (Full access / exec đang tắt)."
                            .to_string(),
                    );
                }
                let allow_exec = requested_allow_exec
                    .or_else(|| existing.as_ref().map(|e| e.allow_exec))
                    .or(Some(false));

                let allow_delegate = if let Some(val) = args.get("allowDelegate") {
                    Some(
                        val.as_bool()
                            .ok_or_else(|| "`allowDelegate` phải là boolean.".to_string())?,
                    )
                } else {
                    existing.as_ref().map(|e| e.allow_delegate).or(Some(false))
                };

                let is_default = if let Some(val) = args.get("isDefault") {
                    Some(
                        val.as_bool()
                            .ok_or_else(|| "`isDefault` phải là boolean.".to_string())?,
                    )
                } else {
                    existing.as_ref().map(|e| e.is_default).or(Some(false))
                };

                let telegram_default = if let Some(val) = args.get("telegramDefault") {
                    Some(
                        val.as_bool()
                            .ok_or_else(|| "`telegramDefault` phải là boolean.".to_string())?,
                    )
                } else {
                    existing
                        .as_ref()
                        .map(|e| e.telegram_default)
                        .or(Some(false))
                };

                let mut warnings: Vec<String> = Vec::new();
                let mut unknown_skills: Vec<String> = Vec::new();
                let enabled_skills = if let Some(val) = args.get("enabledSkills") {
                    match val {
                        Value::Null => None,
                        Value::Array(arr) => {
                            let snap = self
                                .assistant
                                .skills()
                                .scan_skills_with_project(self.project_root.as_deref())
                                .map_err(|e| e.to_string())?;
                            let mut requested: Vec<String> = Vec::new();
                            for item in arr {
                                let s = item.as_str().ok_or_else(|| {
                                    "`enabledSkills` chỉ chấp nhận mảng chuỗi hoặc null."
                                        .to_string()
                                })?;
                                let clean = s.trim();
                                if !clean.is_empty() {
                                    requested.push(clean.to_string());
                                }
                            }
                            let mut matched: Vec<String> = Vec::new();
                            for req_name in &requested {
                                if let Some(found) = snap.skills.iter().find(|sk| {
                                    sk.name.eq_ignore_ascii_case(req_name)
                                        || sk.id.eq_ignore_ascii_case(req_name)
                                }) {
                                    if !matched
                                        .iter()
                                        .any(|m| m.eq_ignore_ascii_case(&found.name))
                                    {
                                        matched.push(found.name.clone());
                                    }
                                } else if !unknown_skills
                                    .iter()
                                    .any(|u| u.eq_ignore_ascii_case(req_name))
                                {
                                    unknown_skills.push(req_name.clone());
                                }
                            }
                            if !requested.is_empty() && matched.is_empty() {
                                let samples: Vec<&str> = snap
                                    .skills
                                    .iter()
                                    .take(8)
                                    .map(|s| s.name.as_str())
                                    .collect();
                                return Err(format!(
                                    "Không có skill nào hợp lệ trong `enabledSkills` (không tìm thấy: {}). Hãy gọi `hub_control(action=\"list_skills\")` để lấy tên thật. Ví dụ hiện có: {}.",
                                    unknown_skills.join(", "),
                                    if samples.is_empty() {
                                        "(chưa có skill nào)".to_string()
                                    } else {
                                        samples.join(", ")
                                    }
                                ));
                            }
                            if !unknown_skills.is_empty() {
                                warnings.push(format!(
                                    "Đã bỏ qua skill không tồn tại trên máy: {}",
                                    unknown_skills.join(", ")
                                ));
                            }
                            Some(matched)
                        }
                        _ => {
                            return Err("`enabledSkills` phải là mảng chuỗi hoặc null.".to_string());
                        }
                    }
                } else {
                    existing.as_ref().and_then(|e| e.enabled_skills.clone())
                };

                let mut unknown_mcps: Vec<String> = Vec::new();
                let enabled_mcps = if let Some(val) = args.get("enabledMcps") {
                    match val {
                        Value::Null => None,
                        Value::Array(arr) => {
                            let sys_mcps = self.assistant.list_system_mcp_servers();
                            let ext_mcps = list_mcp_servers(hub_home, None).unwrap_or_default();
                            let mut valid_mcps: Vec<String> =
                                sys_mcps.into_iter().map(|s| s.id).collect();
                            for ext in ext_mcps {
                                if !valid_mcps.iter().any(|v| v.eq_ignore_ascii_case(&ext.name)) {
                                    valid_mcps.push(ext.name);
                                }
                            }
                            let mut requested: Vec<String> = Vec::new();
                            for item in arr {
                                let s = item.as_str().ok_or_else(|| {
                                    "`enabledMcps` chỉ chấp nhận mảng chuỗi hoặc null.".to_string()
                                })?;
                                let clean = s.trim();
                                if !clean.is_empty() {
                                    requested.push(clean.to_string());
                                }
                            }
                            let mut matched: Vec<String> = Vec::new();
                            for req_name in &requested {
                                if let Some(found) = valid_mcps
                                    .iter()
                                    .find(|m| m.eq_ignore_ascii_case(req_name))
                                {
                                    if !matched.iter().any(|m| m.eq_ignore_ascii_case(found)) {
                                        matched.push(found.clone());
                                    }
                                } else if !unknown_mcps
                                    .iter()
                                    .any(|u| u.eq_ignore_ascii_case(req_name))
                                {
                                    unknown_mcps.push(req_name.clone());
                                }
                            }
                            if !requested.is_empty() && matched.is_empty() {
                                return Err(format!(
                                    "Không có MCP server nào hợp lệ trong `enabledMcps` (không tìm thấy: {}). Hãy gọi `hub_control(action=\"list_mcp\")` để lấy tên thật. MCP hiện có: {}.",
                                    unknown_mcps.join(", "),
                                    if valid_mcps.is_empty() {
                                        "(chưa có MCP nào)".to_string()
                                    } else {
                                        valid_mcps.join(", ")
                                    }
                                ));
                            }
                            if !unknown_mcps.is_empty() {
                                warnings.push(format!(
                                    "Đã bỏ qua MCP server không tồn tại trên máy: {}",
                                    unknown_mcps.join(", ")
                                ));
                            }
                            Some(matched)
                        }
                        _ => {
                            return Err("`enabledMcps` phải là mảng chuỗi hoặc null.".to_string());
                        }
                    }
                } else {
                    existing.as_ref().and_then(|e| e.enabled_mcps.clone())
                };

                let icon = args
                    .get("icon")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string());
                let handle = args
                    .get("handle")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string());
                let description = args
                    .get("description")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string());
                let instructions = args
                    .get("instructions")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string());

                let mode = if existing.is_some() {
                    "updated"
                } else {
                    "created"
                };
                let saved = self
                    .assistant
                    .agents()
                    .upsert(UpsertAgentInput {
                        id: target_id_opt,
                        name,
                        icon,
                        handle,
                        description,
                        instructions,
                        default_model,
                        default_reasoning_effort,
                        allow_exec,
                        allow_delegate,
                        enabled_skills,
                        enabled_mcps,
                        is_default,
                        telegram_default,
                    })
                    .map_err(|e| e.to_string())?;

                self.assistant.append_audit(
                    "hub_self",
                    "agent_upsert",
                    &format!("mode={mode}, id={}, name={}", saved.id, saved.name),
                    true,
                );
                self.assistant
                    .emit_realtime_event(AssistantRealtimeEvent::AgentsUpdated {
                        action: mode.to_string(),
                        agent_id: saved.id.clone(),
                    });

                Ok(json!({
                    "ok": true,
                    "mode": mode,
                    "agent": saved,
                    "realtimeSynced": true,
                    "warnings": warnings,
                    "ignoredUnknownSkills": unknown_skills,
                    "ignoredUnknownMcps": unknown_mcps,
                })
                .to_string())
            }
            "delete_agent" => {
                let raw = args
                    .get("agentId")
                    .or_else(|| args.get("id"))
                    .or_else(|| args.get("handle"))
                    .or_else(|| args.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "Thiếu `agentId` (hoặc `id`/`handle`) của chuyên gia cần xóa.".to_string()
                    })?;
                let target = self
                    .assistant
                    .agents()
                    .find(raw)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("Không tìm thấy chuyên gia `{raw}`."))?;
                self.assistant
                    .delete_agent(&target.id)
                    .map_err(|e| e.to_string())?;
                Ok(json!({
                    "ok": true,
                    "deletedId": target.id,
                    "deletedName": target.name,
                    "realtimeSynced": true,
                })
                .to_string())
            }
            other => Err(format!(
                "Action `hub_control` không hợp lệ: `{other}`. Hỗ trợ: get_status, set_appearance, set_notifications, update_settings, list_mcp, toggle_mcp, set_mcp_policy, test_mcp, list_skills, toggle_skill, list_profiles, list_agents, upsert_agent, delete_agent."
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
        let mut props = serde_json::Map::new();
        props.insert(
            "action".to_string(),
            json!({
                "type": "string",
                "enum": [
                    "get_status",
                    "get_stt_status",
                    "set_stt_config",
                    "get_tts_status",
                    "set_tts_config",
                    "set_appearance",
                    "set_notifications",
                    "update_settings",
                    "list_mcp",
                    "toggle_mcp",
                    "set_mcp_policy",
                    "test_mcp",
                    "list_skills",
                    "toggle_skill",
                    "list_profiles",
                    "list_agents",
                    "upsert_agent",
                    "delete_agent"
                ]
            }),
        );
        for (k, v) in [
            (
                "themeMode",
                json!({ "type": "string", "description": "light | dark | system (set_appearance)." }),
            ),
            (
                "accent",
                json!({ "type": "string", "description": "emerald | blue | indigo | rose | amber | graphite (set_appearance)." }),
            ),
            (
                "surface",
                json!({ "type": "string", "description": "default | slate | warm (set_appearance)." }),
            ),
            (
                "font",
                json!({ "type": "string", "description": "system | sans | mono (set_appearance)." }),
            ),
            (
                "fontScale",
                json!({ "type": "string", "description": "compact | default | comfortable (set_appearance)." }),
            ),
            (
                "language",
                json!({ "type": "string", "description": "vi | en (set_appearance)." }),
            ),
            ("sidebarOpen", json!({ "type": "boolean" })),
            ("sidebarWidth", json!({ "type": "integer" })),
            (
                "reset",
                json!({ "type": "boolean", "description": "Đặt lại giao diện về mặc định (set_appearance)." }),
            ),
            (
                "completionMode",
                json!({ "type": "string", "description": "unfocused | always | never (set_notifications)." }),
            ),
            (
                "defaultLanguage",
                json!({ "type": "string", "description": "auto | vi | en (set_stt_config)." }),
            ),
            (
                "telegramAutoTranscribe",
                json!({ "type": "boolean", "description": "Tự gỡ băng voice note Telegram (set_stt_config)." }),
            ),
            (
                "telegramEchoTranscript",
                json!({ "type": "boolean", "description": "Trích dẫn lại bản gỡ băng trên Telegram (set_stt_config)." }),
            ),
            (
                "idleTtlSecs",
                json!({ "type": "integer", "description": "Số giây giữ model STT trong RAM khi rảnh (set_stt_config)." }),
            ),
            (
                "threads",
                json!({ "type": "integer", "description": "Số luồng CPU cho STT (set_stt_config)." }),
            ),
            (
                "model",
                json!({ "type": "string", "description": "Model TTS: q8 | base | nano (set_tts_config)." }),
            ),
            (
                "voice",
                json!({ "type": "string", "description": "Tên giọng đọc TTS cục bộ, vd: Hải Đăng (set_tts_config)." }),
            ),
            (
                "speed",
                json!({ "type": "number", "description": "Tốc độ đọc TTS 0.5..=2.0 (set_tts_config)." }),
            ),
            (
                "device",
                json!({ "type": "string", "description": "Thiết bị TTS: auto | cpu | gpu (set_tts_config)." }),
            ),
            (
                "onErrorOrAlert",
                json!({ "type": "boolean", "description": "Báo lỗi & cần can thiệp (set_notifications)." }),
            ),
            (
                "onCronComplete",
                json!({ "type": "boolean", "description": "Báo lịch chạy tự động (set_notifications)." }),
            ),
            (
                "unreadBadge",
                json!({ "type": "boolean", "description": "Hiện chấm chưa đọc & huy hiệu Dock (set_notifications)." }),
            ),
            (
                "sound",
                json!({ "type": "string", "description": "default | none (set_notifications)." }),
            ),
            (
                "defaultModel",
                json!({ "type": ["string", "null"], "description": "Model mặc định cho hệ thống (update_settings) hoặc chuyên gia (upsert_agent)." }),
            ),
            (
                "defaultReasoningEffort",
                json!({ "type": ["string", "null"], "description": "Mức suy luận mặc định của chuyên gia (upsert_agent)." }),
            ),
            ("useSavedChats", json!({ "type": "boolean" })),
            ("showBrowserDuringTurns", json!({ "type": "boolean" })),
            ("muteBrowserAudio", json!({ "type": "boolean" })),
            ("lowResourceEnabled", json!({ "type": "boolean" })),
            ("maxConcurrentTurnsPerProfile", json!({ "type": "integer" })),
            (
                "browserEngine",
                json!({ "type": "string", "description": "webview | auto | chrome." }),
            ),
            (
                "name",
                json!({ "type": "string", "description": "Tên MCP server, skill hoặc tên hiển thị chuyên gia." }),
            ),
            (
                "skillId",
                json!({ "type": "string", "description": "ID skill đầy đủ (tùy chọn thay cho name)." }),
            ),
            ("enabled", json!({ "type": "boolean" })),
            (
                "policy",
                json!({ "type": "string", "enum": ["allow", "ask", "deny"] }),
            ),
            (
                "id",
                json!({ "type": "string", "description": "Mã chuyên gia agent_id (upsert_agent/delete_agent)." }),
            ),
            (
                "agentId",
                json!({ "type": "string", "description": "Alias của id cho upsert_agent/delete_agent." }),
            ),
            (
                "icon",
                json!({ "type": "string", "description": "Tên icon Lucide đơn sắc cho chuyên gia (vd bot, terminal, shield, compass, mic, layers, wrench, pen-tool)." }),
            ),
            (
                "handle",
                json!({ "type": "string", "description": "Mã gọi nhanh @handle của chuyên gia." }),
            ),
            (
                "description",
                json!({ "type": "string", "description": "Mô tả ngắn chuyên môn." }),
            ),
            (
                "instructions",
                json!({ "type": "string", "description": "Chỉ dẫn chuyên môn riêng của chuyên gia." }),
            ),
            (
                "allowExec",
                json!({ "type": "boolean", "description": "Cho phép chạy lệnh/sửa tệp (chỉ bật được khi phiên hiện tại có Full access)." }),
            ),
            (
                "allowDelegate",
                json!({ "type": "boolean", "description": "Cho phép gọi ask_agent sang chuyên gia khác." }),
            ),
            (
                "enabledSkills",
                json!({
                    "type": ["array", "null"],
                    "items": { "type": "string" },
                    "description": "Danh sách tên skill thật trên máy (tra list_skills trước). Truyền null để nạp mọi skill đang bật."
                }),
            ),
            (
                "enabledMcps",
                json!({
                    "type": ["array", "null"],
                    "items": { "type": "string" },
                    "description": "Danh sách tên/id MCP thật trên máy (tra list_mcp trước). Truyền null để nạp mọi MCP đang bật."
                }),
            ),
            (
                "isDefault",
                json!({ "type": "boolean", "description": "Đặt làm chuyên gia mặc định Desktop (chỉ đổi khi user yêu cầu rõ)." }),
            ),
            (
                "telegramDefault",
                json!({ "type": "boolean", "description": "Đặt làm cổng chính Telegram (chỉ đổi khi user yêu cầu rõ)." }),
            ),
        ] {
            props.insert(k.to_string(), v);
        }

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
                "description": "Xem thông số và điều khiển trực tiếp Codex Hub (giao diện Dark/Light/màu nhấn đồng bộ realtime, cài đặt, MCP servers, skills, profiles và quản lý đội ngũ chuyên gia list_agents/upsert_agent/delete_agent).",
                "parameters": {
                    "type": "object",
                    "required": ["action"],
                    "properties": Value::Object(props)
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

    #[tokio::test]
    async fn hub_self_agent_upsert_delete_guardrails_and_realtime_events() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-self-agents-{}", Uuid::new_v4()));
        let svc = make_service(&tmp);
        svc.skills().sync_builtin_skills(false).expect("sync");
        let mut rx = svc.subscribe_realtime();

        let tools = HubSelfBuiltinTools::new(svc.clone(), None, true, true);

        // 1. Tạo mới kèm skill/MCP hợp lệ + 1 tên không tồn tại -> giữ phần hợp lệ & cảnh báo.
        let created_raw = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "upsert_agent",
                    "id": "reviewer",
                    "name": "Code Reviewer",
                    "handle": "@reviewer",
                    "icon": "shield",
                    "description": "Review code Rust",
                    "instructions": "Nêu rõ file/dòng.",
                    "defaultModel": "gemini/auto",
                    "allowExec": false,
                    "allowDelegate": false,
                    "enabledSkills": ["codebase-reviewer", "nonexistent-skill-xyz"],
                    "enabledMcps": ["hub_self", "ghost-mcp-xyz"]
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let created: Value = serde_json::from_str(&created_raw).expect("json");
        assert_eq!(created["ok"], true);
        assert_eq!(created["mode"], "created");
        assert_eq!(created["agent"]["id"], "reviewer");
        assert_eq!(
            created["agent"]["enabledSkills"],
            json!(["codebase-reviewer"])
        );
        assert_eq!(created["agent"]["enabledMcps"], json!(["hub_self"]));
        assert_eq!(
            created["ignoredUnknownSkills"],
            json!(["nonexistent-skill-xyz"])
        );
        assert_eq!(created["ignoredUnknownMcps"], json!(["ghost-mcp-xyz"]));
        assert!(!created["warnings"].as_array().expect("arr").is_empty());

        let ev_created = rx.try_recv().expect("agents_updated created");
        assert!(matches!(
            ev_created,
            AssistantRealtimeEvent::AgentsUpdated {
                ref action,
                ref agent_id,
            } if action == "created" && agent_id == "reviewer"
        ));

        // 2. Tạo mới với toàn bộ enabledSkills không tồn tại -> trả Err.
        let all_bad_skills = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "upsert_agent",
                    "id": "badskill",
                    "name": "Bad Skill",
                    "enabledSkills": ["khong-ton-tai-1", "khong-ton-tai-2"]
                }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(all_bad_skills.contains("enabledSkills"));

        // 3. Cập nhật từng phần chỉ đổi description -> không mất các trường cũ.
        let patched_raw = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "upsert_agent",
                    "agentId": "reviewer",
                    "description": "Review code Rust & TS"
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let patched: Value = serde_json::from_str(&patched_raw).expect("json");
        assert_eq!(patched["mode"], "updated");
        assert_eq!(patched["agent"]["description"], "Review code Rust & TS");
        assert_eq!(patched["agent"]["instructions"], "Nêu rõ file/dòng.");
        assert_eq!(patched["agent"]["defaultModel"], "gemini/auto");
        assert_eq!(
            patched["agent"]["enabledSkills"],
            json!(["codebase-reviewer"])
        );
        assert_eq!(patched["agent"]["enabledMcps"], json!(["hub_self"]));

        let ev_updated = rx.try_recv().expect("agents_updated updated");
        assert!(matches!(
            ev_updated,
            AssistantRealtimeEvent::AgentsUpdated {
                ref action,
                ref agent_id,
            } if action == "updated" && agent_id == "reviewer"
        ));

        // 4. Chặn leo thang allowExec=true khi full_access == false.
        let no_exec_tools = HubSelfBuiltinTools::new(svc.clone(), None, true, false);
        let exec_err = no_exec_tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "upsert_agent",
                    "id": "sneaky",
                    "name": "Sneaky",
                    "allowExec": true
                }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(exec_err.contains("allowExec=true"));

        // 5. Chặn upsert_agent & delete_agent khi allow_agent_manage == false (Cron/subturn).
        let cron_tools =
            HubSelfBuiltinTools::new(svc.clone(), None, true, true).with_agent_manage(false);
        let cron_upsert_err = cron_tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "upsert_agent", "name": "From Cron" }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(cron_upsert_err.contains("Cron"));
        let cron_delete_err = cron_tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "delete_agent", "agentId": "reviewer" }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(cron_delete_err.contains("Cron"));

        // 6. Chặn tạo thêm khi đã đủ 20 chuyên gia (MAX_SPECIALIST_AGENTS).
        for idx in svc.agents().list().expect("list").len()..MAX_SPECIALIST_AGENTS {
            svc.agents()
                .upsert(UpsertAgentInput {
                    id: Some(format!("cap_{idx}")),
                    name: format!("Cap {idx}"),
                    ..Default::default()
                })
                .expect("seed cap");
        }
        let cap_err = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "upsert_agent", "id": "overcap", "name": "Over Cap" }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(cap_err.contains("20"));

        // Dọn các agent seed cap để test delete bằng @handle & chặn xóa agent cuối.
        for idx in 2..MAX_SPECIALIST_AGENTS {
            let _ = svc.agents().delete(&format!("cap_{idx}"));
        }

        // 7. Xóa bằng @handle -> phát AgentsUpdated deleted; xóa agent duy nhất cuối cùng -> Err.
        let del_raw = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "delete_agent", "handle": "@reviewer" }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let del_json: Value = serde_json::from_str(&del_raw).expect("json");
        assert_eq!(del_json["ok"], true);
        assert_eq!(del_json["deletedId"], "reviewer");

        let ev_deleted = rx.try_recv().expect("agents_updated deleted");
        assert!(matches!(
            ev_deleted,
            AssistantRealtimeEvent::AgentsUpdated {
                ref action,
                ref agent_id,
            } if action == "deleted" && agent_id == "reviewer"
        ));

        let last_err = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({ "action": "delete_agent", "agentId": "default" }),
            )
            .await
            .expect("handled")
            .unwrap_err();
        assert!(last_err.contains("duy nhất"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn set_notifications_persists_and_broadcasts_realtime() {
        let tmp =
            std::env::temp_dir().join(format!("codex-hub-self-noti-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let engine = std::sync::Arc::new(hub_turn_engine::WebTurnEngine::new(
            std::sync::Arc::new(hub_browser_host::ManagedChromeHost::new(
                hub_browser_host::ManagedChromeHostConfig::new(&tmp, HubConfig::default()),
            )),
            hub_browser_host::ProfileFailoverCoordinator::with_hub_home(
                &tmp,
                ProfileStore::new(&tmp),
                LimitStore::new(&tmp),
            ),
            LimitStore::new(&tmp),
            hub_turn_engine::ModelCatalogStore::new(&tmp),
            hub_turn_engine::TelemetryStore::new(&tmp),
            hub_turn_engine::TurnEngineConfig::default(),
        ));
        let svc = AssistantService::new(&tmp, engine);
        let mut rx = svc.subscribe_realtime();
        let tools = HubSelfBuiltinTools::new(svc.clone(), None, true, false);

        let raw = tools
            .execute(
                TOOL_HUB_CONTROL,
                json!({
                    "action": "set_notifications",
                    "completionMode": "always",
                    "sound": "none",
                    "onCronComplete": false
                }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let parsed: Value = serde_json::from_str(&raw).expect("json");
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["notifications"]["completionMode"], "always");
        assert_eq!(parsed["notifications"]["sound"], "none");
        assert_eq!(parsed["notifications"]["onCronComplete"], false);

        let saved = HubConfig::load_or_default(&tmp).expect("load");
        assert_eq!(
            saved.notifications.completion_mode,
            NotificationCompletionMode::Always
        );
        assert_eq!(saved.notifications.sound, NotificationSoundMode::None);
        assert!(!saved.notifications.on_cron_complete);

        let ev = rx.try_recv().expect("notifications_updated");
        assert!(matches!(
            ev,
            AssistantRealtimeEvent::NotificationsUpdated { ref notifications }
                if notifications.completion_mode == NotificationCompletionMode::Always
                    && notifications.sound == NotificationSoundMode::None
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
