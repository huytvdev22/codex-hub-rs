//! Các System MCP / Built-in Tool Providers chạy 100% in-process bằng Rust
//! (không phụ thuộc Node.js, Python hay tiến trình ngoài — đồng nhất Windows/macOS/Linux):
//! - `hub_media`: `media_generate_image` (Gemini Image) và `media_synthesize_speech` (AI Studio TTS).
//! - `hub_web`: `web_fetch` (đọc URL tĩnh/động với `reqwest` + tự nâng cấp sang Obscura khi cần JS), `web_screenshot` (chụp ảnh PNG qua Obscura), `web_scrape_batch` (thu thập hàng loạt song song qua Obscura, fallback `reqwest`).

use crate::local_tools::is_path_denied;
use crate::mcp_runtime::BuiltinToolProvider;
use crate::media_inbox::{guess_mime_from_path, save_generated_bytes_in_inbox};
use crate::AssistantTurnEvent;
use hub_core::{
    atomic_write_private_file, HubError, ImageReferenceInput, ImageTurnInput, ProviderId,
    SpeechSpeakerConfig, SpeechTurnInput,
};
use hub_turn_engine::WebTurnEngine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

pub const SYSTEM_MCP_CONFIG_FILE: &str = "system-mcp.json";
pub const SYSTEM_MCP_MEDIA_ID: &str = "hub_media";
pub const SYSTEM_MCP_WEB_ID: &str = "hub_web";
pub const SYSTEM_MCP_SELF_ID: &str = "hub_self";

pub const TOOL_MEDIA_GENERATE_IMAGE: &str = "media_generate_image";
pub const TOOL_MEDIA_SYNTHESIZE_SPEECH: &str = "media_synthesize_speech";
pub const TOOL_WEB_FETCH: &str = "web_fetch";
pub const TOOL_WEB_SCREENSHOT: &str = "web_screenshot";
pub const TOOL_WEB_SCRAPE_BATCH: &str = "web_scrape_batch";
pub const TOOL_HUB_HELP: &str = "hub_help";
pub const TOOL_HUB_CONTROL: &str = "hub_control";

const MAX_WEB_FETCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_WEB_FETCH_REDIRECTS: usize = 3;
const DEFAULT_WEB_FETCH_MAX_CHARS: usize = 12_000;
const MIN_WEB_FETCH_MAX_CHARS: usize = 500;
const MAX_WEB_FETCH_MAX_CHARS: usize = 40_000;
const WEB_FETCH_TIMEOUT_SECS: u64 = 15;
const OBSCURA_FETCH_TIMEOUT_SECS: u64 = 25;
const OBSCURA_SCRAPE_TIMEOUT_SECS: u64 = 45;
const MAX_SCRAPE_BATCH_URLS: usize = 25;
const DEFAULT_SCRAPE_CONCURRENCY: usize = 6;
const MAX_SCRAPE_OUTPUT_CHARS: usize = 22_000;
const MAX_REFERENCE_IMAGES: usize = 4;
const DEFAULT_SCRAPE_EVAL_JS: &str = "JSON.stringify({title: document.title || '', text: (document.body && document.body.innerText || '').trim().slice(0, 1500)})";

fn default_true() -> bool {
    true
}

/// Cấu hình bật/tắt các System MCP in-process (`~/.codex-hub/system-mcp.json`, quyền `0600`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpConfig {
    #[serde(default = "default_true")]
    pub media_enabled: bool,
    #[serde(default = "default_true")]
    pub web_enabled: bool,
    #[serde(default = "default_true")]
    pub self_enabled: bool,
}

impl Default for SystemMcpConfig {
    fn default() -> Self {
        Self {
            media_enabled: true,
            web_enabled: true,
            self_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpToolInfo {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMcpServerInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub tools: Vec<SystemMcpToolInfo>,
}

pub fn load_system_mcp_config(hub_home: &Path) -> SystemMcpConfig {
    let path = hub_home.join(SYSTEM_MCP_CONFIG_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return SystemMcpConfig::default();
    };
    serde_json::from_str::<SystemMcpConfig>(&raw).unwrap_or_default()
}

pub fn save_system_mcp_config(hub_home: &Path, cfg: &SystemMcpConfig) -> Result<(), HubError> {
    let bytes = serde_json::to_vec_pretty(cfg)
        .map_err(|e| HubError::Internal(format!("Serialize system-mcp.json lỗi: {e}")))?;
    atomic_write_private_file(&hub_home.join(SYSTEM_MCP_CONFIG_FILE), &bytes)
}

pub fn list_system_mcp_servers(hub_home: &Path) -> Vec<SystemMcpServerInfo> {
    let cfg = load_system_mcp_config(hub_home);
    vec![
        SystemMcpServerInfo {
            id: SYSTEM_MCP_MEDIA_ID.to_string(),
            name: "Hub Media (Ảnh & Giọng nói)".to_string(),
            description: "Sinh/chỉnh sửa ảnh qua Gemini Image và tổng hợp giọng nói TTS qua AI Studio — tự đính kèm kết quả vào khung chat.".to_string(),
            enabled: cfg.media_enabled,
            tools: vec![
                SystemMcpToolInfo {
                    name: TOOL_MEDIA_GENERATE_IMAGE.to_string(),
                    description: "Tạo hoặc chỉnh sửa ảnh qua Gemini Image cục bộ.".to_string(),
                },
                SystemMcpToolInfo {
                    name: TOOL_MEDIA_SYNTHESIZE_SPEECH.to_string(),
                    description: "Chuyển văn bản thành giọng nói (TTS) qua AI Studio.".to_string(),
                },
            ],
        },
        SystemMcpServerInfo {
            id: SYSTEM_MCP_WEB_ID.to_string(),
            name: "Hub Web (Đọc web, Chụp ảnh & Scrape)".to_string(),
            description: "Đọc URL công khai (chặn SSRF 2 lớp), tự động dùng Obscura cho JS động, chụp ảnh màn hình và thu thập dữ liệu hàng loạt (fallback `reqwest`).".to_string(),
            enabled: cfg.web_enabled,
            tools: vec![
                SystemMcpToolInfo {
                    name: TOOL_WEB_FETCH.to_string(),
                    description: "Đọc nội dung trang web/tài liệu và chuyển sang Markdown (hỗ trợ JS động qua Obscura).".to_string(),
                },
                SystemMcpToolInfo {
                    name: TOOL_WEB_SCREENSHOT.to_string(),
                    description: "Chụp ảnh màn hình PNG trang web công khai bằng Obscura và tự đính kèm vào khung chat.".to_string(),
                },
                SystemMcpToolInfo {
                    name: TOOL_WEB_SCRAPE_BATCH.to_string(),
                    description: "Thu thập dữ liệu song song tối đa 25 URL công khai bằng Obscura (fallback `reqwest`).".to_string(),
                },
            ],
        },
        SystemMcpServerInfo {
            id: SYSTEM_MCP_SELF_ID.to_string(),
            name: "Hub Self (Tự nhận thức & Điều khiển)".to_string(),
            description: "Tự tra cứu hướng dẫn/runtime thật và điều khiển trực tiếp giao diện, MCP, skills, cấu hình của Codex Hub.".to_string(),
            enabled: cfg.self_enabled,
            tools: vec![
                SystemMcpToolInfo {
                    name: TOOL_HUB_HELP.to_string(),
                    description: "Tra cứu hướng dẫn, snapshot runtime thật và mẫu `[[CALL]]` theo chủ đề.".to_string(),
                },
                SystemMcpToolInfo {
                    name: TOOL_HUB_CONTROL.to_string(),
                    description: "Xem trạng thái và điều khiển giao diện, cài đặt, MCP, skills, profiles của Codex Hub.".to_string(),
                },
            ],
        },
    ]
}

fn expand_home_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(h) = dirs::home_dir() {
            return h;
        }
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn resolve_image_provider(model: Option<&str>) -> ProviderId {
    if let Some(m) = model {
        if let Some((prefix, _)) = m.split_once('/') {
            if let Some(p) = ProviderId::parse_slug(prefix) {
                return p;
            }
        }
    }
    ProviderId::Gemini
}

/// Provider nội bộ `hub_media` gọi thẳng `WebTurnEngine::generate_image` & `synthesize_speech`.
pub struct HubMediaBuiltinTools {
    hub_home: PathBuf,
    engine: Arc<WebTurnEngine>,
    progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
}

impl HubMediaBuiltinTools {
    pub fn new(
        hub_home: impl Into<PathBuf>,
        engine: Arc<WebTurnEngine>,
        progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
    ) -> Self {
        Self {
            hub_home: hub_home.into(),
            engine,
            progress_tx,
        }
    }

    async fn handle_generate_image(&self, args: Value) -> Result<String, String> {
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `prompt`.".to_string())?
            .to_string();
        let aspect_ratio = args
            .get("aspect_ratio")
            .or_else(|| args.get("aspectRatio"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let size = args
            .get("size")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let model_slug = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut reference_images = Vec::new();
        if let Some(arr) = args
            .get("reference_images")
            .or_else(|| args.get("referenceImages"))
            .and_then(Value::as_array)
        {
            for item in arr.iter().take(MAX_REFERENCE_IMAGES) {
                let Some(raw_path) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let path = expand_home_path(raw_path);
                if is_path_denied(&path) {
                    return Err(format!(
                        "Từ chối đọc ảnh tham chiếu trong vùng cấm: {}",
                        path.display()
                    ));
                }
                let bytes = fs::read(&path).map_err(|e| {
                    format!("Không đọc được ảnh tham chiếu {}: {e}", path.display())
                })?;
                let mime = guess_mime_from_path(&path).to_string();
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("reference.png")
                    .to_string();
                reference_images.push(ImageReferenceInput {
                    filename,
                    mime_type: mime,
                    bytes,
                });
            }
        }

        let provider = resolve_image_provider(model_slug.as_deref());
        let input = ImageTurnInput {
            prompt,
            profile_id: None,
            size,
            aspect_ratio,
            reference_images,
            model_slug,
        };
        let out = self
            .engine
            .generate_image_with_client(provider, input, hub_turn_engine::TurnClientType::Assistant)
            .await
            .map_err(|e| format!("Sinh ảnh thất bại: {e}"))?;

        let (att, abs_path) = save_generated_bytes_in_inbox(
            &self.hub_home,
            "generated-image",
            &out.mime_type,
            &out.bytes,
            caption.clone(),
            "image",
        )?;
        if let Some(tx) = &self.progress_tx {
            let _ = tx.send(AssistantTurnEvent::Attachment(att.clone()));
        }

        Ok(json!({
            "ok": true,
            "attachedTo": "desktop_chat",
            "alreadyAttachedToChat": true,
            "note": "Ảnh đã được tự động đính kèm vào khung chat cho người dùng. Không cần gọi lại `assistant_send_photo` chỉ để gửi lại tệp này; nếu muốn tự quan sát ảnh, hãy gọi `view_image`.",
            "relativePath": att.relative_path,
            "fileName": att.file_name,
            "filePath": abs_path.display().to_string(),
            "kind": att.kind,
            "mimeType": att.mime_type,
            "sizeBytes": att.size_bytes,
            "width": out.width,
            "height": out.height,
            "caption": caption,
        })
        .to_string())
    }

    async fn handle_synthesize_speech(&self, args: Value) -> Result<String, String> {
        let raw_text = args
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `text`.".to_string())?;
        let style_instructions = args
            .get("style_instructions")
            .or_else(|| args.get("styleInstructions"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let text = match style_instructions {
            Some(style) => format!("[Style: {style}]\n{raw_text}"),
            None => raw_text.to_string(),
        };
        let voice = args
            .get("voice")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let model_slug = args
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("gemini-2.5-flash-preview-tts")
            .to_string();
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut speakers = Vec::new();
        if let Some(arr) = args.get("speakers").and_then(Value::as_array) {
            for item in arr {
                let speaker = item
                    .get("speaker")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let sp_voice = item
                    .get("voice")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let (Some(sp), Some(vc)) = (speaker, sp_voice) {
                    speakers.push(SpeechSpeakerConfig {
                        speaker: sp.to_string(),
                        voice_name: vc.to_string(),
                    });
                }
            }
        }

        let input = SpeechTurnInput {
            text,
            voice,
            model_slug,
            temperature: None,
            speakers,
        };
        let out = self
            .engine
            .synthesize_speech_with_client(
                ProviderId::AiStudio,
                input,
                None,
                hub_turn_engine::TurnClientType::Assistant,
            )
            .await
            .map_err(|e| format!("Tổng hợp giọng nói thất bại: {e}"))?;

        let (att, abs_path) = save_generated_bytes_in_inbox(
            &self.hub_home,
            "generated-speech",
            &out.mime_type,
            &out.audio_bytes,
            caption.clone(),
            "audio",
        )?;
        if let Some(tx) = &self.progress_tx {
            let _ = tx.send(AssistantTurnEvent::Attachment(att.clone()));
        }

        Ok(json!({
            "ok": true,
            "attachedTo": "desktop_chat",
            "alreadyAttachedToChat": true,
            "note": "Tệp âm thanh đã được tự động đính kèm vào khung chat cho người dùng. Không cần gọi lại `assistant_send_file` chỉ để gửi lại tệp này.",
            "relativePath": att.relative_path,
            "fileName": att.file_name,
            "filePath": abs_path.display().to_string(),
            "kind": att.kind,
            "mimeType": att.mime_type,
            "sizeBytes": att.size_bytes,
            "caption": caption,
        })
        .to_string())
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for HubMediaBuiltinTools {
    fn server_name(&self) -> &str {
        SYSTEM_MCP_MEDIA_ID
    }

    fn tool_schemas(&self) -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "name": TOOL_MEDIA_GENERATE_IMAGE,
                "description": "Tạo hoặc chỉnh sửa ảnh bằng Gemini Image cục bộ của Codex Hub và tự đính kèm thẳng vào khung chat.",
                "parameters": {
                    "type": "object",
                    "required": ["prompt"],
                    "properties": {
                        "prompt": { "type": "string", "description": "Mô tả chi tiết ảnh cần tạo hoặc thay đổi cần áp dụng." },
                        "aspect_ratio": { "type": "string", "description": "Tỷ lệ khung hình tùy chọn: 1:1, 16:9, 9:16, 4:3, 3:4." },
                        "size": { "type": "string", "description": "Kích thước tùy chọn (nếu provider hỗ trợ)." },
                        "model": { "type": "string", "description": "Slug model tùy chọn (mặc định Gemini Image)." },
                        "reference_images": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Danh sách đường dẫn ảnh tham chiếu trên máy (tối đa 4 ảnh)."
                        },
                        "caption": { "type": "string", "description": "Chú thích ngắn hiển thị kèm ảnh." }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_MEDIA_SYNTHESIZE_SPEECH,
                "description": "Tổng hợp giọng nói (TTS) từ văn bản bằng AI Studio cục bộ của Codex Hub và tự đính kèm tệp audio vào khung chat.",
                "parameters": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Nội dung văn bản cần đọc." },
                        "voice": { "type": "string", "description": "Tên giọng đọc AI Studio (tùy chọn)." },
                        "style_instructions": { "type": "string", "description": "Hướng dẫn phong cách/tốc độ đọc (tùy chọn)." },
                        "speakers": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["speaker", "voice"],
                                "properties": {
                                    "speaker": { "type": "string" },
                                    "voice": { "type": "string" }
                                }
                            },
                            "description": "Danh sách cấu hình nhiều giọng đọc (nếu là hội thoại)."
                        },
                        "model": { "type": "string", "description": "Model TTS tùy chọn (mặc định gemini-2.5-flash-preview-tts)." },
                        "caption": { "type": "string", "description": "Chú thích ngắn đi kèm tệp audio." }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        match wire_name {
            TOOL_MEDIA_GENERATE_IMAGE => Some(self.handle_generate_image(arguments).await),
            TOOL_MEDIA_SYNTHESIZE_SPEECH => Some(self.handle_synthesize_speech(arguments).await),
            _ => None,
        }
    }
}

/// Kiểm tra một địa chỉ IP có thuộc vùng nội bộ/nhạy cảm bị chặn SSRF hay không.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1])
            // CGNAT 100.64.0.0/10
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
        }
    }
}

pub fn validate_web_fetch_url(raw_url: &str) -> Result<reqwest::Url, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("Thiếu tham số `url`.".to_string());
    }
    let url =
        reqwest::Url::parse(trimmed).map_err(|e| format!("URL không hợp lệ ({trimmed}): {e}"))?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Chỉ hỗ trợ giao thức http/https (từ chối `{other}`).",
            ))
        }
    }
    let host = url
        .host_str()
        .map(|h| {
            h.trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_ascii_lowercase()
        })
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "URL thiếu tên miền/host.".to_string())?;
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(format!(
            "Từ chối truy cập địa chỉ nội bộ `{host}` (SSRF guard)."
        ));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_blocked_ip(ip) {
            return Err(format!("Từ chối truy cập IP nội bộ `{ip}` (SSRF guard)."));
        }
    }
    Ok(url)
}

async fn ensure_public_dns(url: &reqwest::Url) -> Result<(), String> {
    let Some(host) = url.host_str() else {
        return Err("URL thiếu host.".to_string());
    };
    let clean_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        return if is_blocked_ip(ip) {
            Err(format!("Từ chối truy cập IP nội bộ `{ip}` (SSRF guard)."))
        } else {
            Ok(())
        };
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("Không phân giải được DNS cho `{clean_host}`: {e}"))?;
    let mut saw_any = false;
    for sock in addrs {
        saw_any = true;
        if is_blocked_ip(sock.ip()) {
            return Err(format!(
                "Từ chối `{clean_host}` vì phân giải ra IP nội bộ `{}` (SSRF guard).",
                sock.ip()
            ));
        }
    }
    if !saw_any {
        return Err(format!("Không tìm thấy địa chỉ IP cho `{clean_host}`."));
    }
    Ok(())
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let gt = lower[start..].find('>')? + start + 1;
    let end = lower[gt..].find("</title>")? + gt;
    let title = html[gt..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

fn truncate_utf8_chars(input: &str, max_chars: usize) -> (String, bool) {
    let mut iter = input.char_indices();
    match iter.nth(max_chars) {
        Some((idx, _)) => (input[..idx].to_string(), true),
        None => (input.to_string(), false),
    }
}

pub fn html_to_clean_markdown(html: &str, max_chars: usize) -> (Option<String>, String, bool) {
    let title = extract_html_title(html);
    let md = htmd::convert(html).unwrap_or_else(|_| html.to_string());
    let mut compact_lines = Vec::new();
    let mut blank_run = 0usize;
    for line in md.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                compact_lines.push(String::new());
            }
        } else {
            blank_run = 0;
            compact_lines.push(line.trim_end().to_string());
        }
    }
    let cleaned = compact_lines.join("\n").trim().to_string();
    let (sliced, truncated) = truncate_utf8_chars(&cleaned, max_chars);
    (title, sliced, truncated)
}

/// Tìm binary `obscura` theo thứ tự: `OBSCURA_BIN` -> `PATH` -> `~/.local/bin/obscura`.
pub fn resolve_obscura_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("OBSCURA_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let bin_name = if cfg!(target_os = "windows") {
        "obscura.exe"
    } else {
        "obscura"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        let local = home.join(".local").join("bin").join(bin_name);
        if local.is_file() {
            return Some(local);
        }
    }
    None
}

/// Kiểm tra nhanh HTML trả về có giống vỏ SPA rỗng cần chạy JS (để tự nâng cấp sang Obscura).
pub fn looks_like_js_shell_html(raw_html: &str, markdown: &str) -> bool {
    let md_len = markdown.trim().chars().count();
    if md_len >= 220 {
        return false;
    }
    let lower = raw_html.to_ascii_lowercase();
    let has_script = lower.contains("<script");
    if !has_script {
        return false;
    }
    const SPA_MARKERS: &[&str] = &[
        "id=\"root\"",
        "id='root'",
        "id=\"app\"",
        "id='app'",
        "id=\"__next\"",
        "id=\"__nuxt\"",
        "data-reactroot",
        "enable javascript",
        "you need to enable javascript",
        "javascript is required",
        "please enable javascript",
    ];
    SPA_MARKERS.iter().any(|m| lower.contains(m))
}

async fn run_obscura_command(
    bin: &Path,
    args: &[String],
    timeout_secs: u64,
    envs: &[(&str, String)],
) -> Result<(String, String), String> {
    let mut cmd = tokio::process::Command::new(bin);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Không chạy được Obscura ({}): {e}", bin.display()))?;
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| format!("Obscura quá thời gian chờ ({timeout_secs}s)."))?
        .map_err(|e| format!("Lỗi thực thi Obscura: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        let detail = stderr.trim();
        let hint = if detail.is_empty() {
            format!("exit {}", output.status)
        } else {
            detail.chars().take(400).collect::<String>()
        };
        return Err(format!("Obscura thất bại: {hint}"));
    }
    Ok((stdout, stderr))
}

async fn fetch_markdown_with_obscura(
    bin: &Path,
    url: &str,
    max_chars: usize,
) -> Result<(String, bool), String> {
    let args = vec![
        "--stealth".to_string(),
        "fetch".to_string(),
        url.to_string(),
        "--wait-until".to_string(),
        "networkidle0".to_string(),
        "--dump".to_string(),
        "markdown".to_string(),
        "--quiet".to_string(),
        "--timeout".to_string(),
        OBSCURA_FETCH_TIMEOUT_SECS.to_string(),
    ];
    let (stdout, _) = run_obscura_command(bin, &args, OBSCURA_FETCH_TIMEOUT_SECS + 5, &[]).await?;
    let cleaned = stdout.trim();
    if cleaned.is_empty() {
        return Err("Obscura trả về nội dung rỗng.".to_string());
    }
    Ok(truncate_utf8_chars(cleaned, max_chars))
}

/// Provider nội bộ `hub_web` đọc URL an toàn (kèm Obscura cho JS động, chụp ảnh màn hình và batch scrape).
pub struct HubWebBuiltinTools {
    client: reqwest::Client,
    hub_home: Option<PathBuf>,
    progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
}

impl Default for HubWebBuiltinTools {
    fn default() -> Self {
        Self::new()
    }
}

impl HubWebBuiltinTools {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(WEB_FETCH_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("CodexHub/1.0 (+https://github.com/huytvdev22/codex-hub-rs)")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            hub_home: None,
            progress_tx: None,
        }
    }

    pub fn with_hub_home(
        hub_home: impl Into<PathBuf>,
        progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
    ) -> Self {
        let mut s = Self::new();
        s.hub_home = Some(hub_home.into());
        s.progress_tx = progress_tx;
        s
    }

    async fn fetch_static_with_reqwest(
        &self,
        initial: reqwest::Url,
    ) -> Result<(reqwest::Url, u16, String, String), String> {
        let mut current = initial;
        let mut hops = 0usize;
        let resp = loop {
            let res = self
                .client
                .get(current.clone())
                .send()
                .await
                .map_err(|e| format!("Lỗi tải URL {}: {e}", current))?;
            if res.status().is_redirection() && hops < MAX_WEB_FETCH_REDIRECTS {
                if let Some(loc) = res.headers().get(reqwest::header::LOCATION) {
                    let loc_str = loc
                        .to_str()
                        .map_err(|_| "Header Location redirect không hợp lệ.".to_string())?;
                    let next_url = current
                        .join(loc_str)
                        .map_err(|e| format!("URL redirect không hợp lệ: {e}"))?;
                    let validated = validate_web_fetch_url(next_url.as_str())?;
                    ensure_public_dns(&validated).await?;
                    current = validated;
                    hops += 1;
                    continue;
                }
            }
            break res;
        };

        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let mut body_bytes = Vec::new();
        let mut resp = resp;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Lỗi đọc phản hồi từ {current}: {e}"))?
        {
            let remaining = MAX_WEB_FETCH_BYTES.saturating_sub(body_bytes.len());
            if remaining == 0 {
                break;
            }
            let take = chunk.len().min(remaining);
            body_bytes.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                break;
            }
        }
        let body_text = String::from_utf8_lossy(&body_bytes).to_string();
        Ok((current, status, content_type, body_text))
    }

    async fn handle_web_fetch(&self, args: Value) -> Result<String, String> {
        let raw_url = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `url`.".to_string())?;
        let max_chars = args
            .get("max_chars")
            .or_else(|| args.get("maxChars"))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_WEB_FETCH_MAX_CHARS)
            .clamp(MIN_WEB_FETCH_MAX_CHARS, MAX_WEB_FETCH_MAX_CHARS);
        let render_js = args
            .get("render_js")
            .or_else(|| args.get("renderJs"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let validated = validate_web_fetch_url(raw_url)?;
        ensure_public_dns(&validated).await?;

        if render_js {
            if let Some(bin) = resolve_obscura_binary() {
                let (markdown, truncated) =
                    fetch_markdown_with_obscura(&bin, validated.as_str(), max_chars).await?;
                return Ok(json!({
                    "ok": true,
                    "engine": "obscura",
                    "url": validated.to_string(),
                    "status": 200,
                    "contentType": "text/markdown; source=obscura",
                    "title": Value::Null,
                    "markdown": markdown,
                    "truncated": truncated,
                })
                .to_string());
            }
        }

        let (current, status, content_type, body_text) =
            self.fetch_static_with_reqwest(validated).await?;
        let lower_ct = content_type.to_ascii_lowercase();
        let is_html = lower_ct.contains("html")
            || (lower_ct.is_empty() && body_text.trim_start().starts_with('<'));
        let (title, mut markdown, mut truncated) = if is_html {
            html_to_clean_markdown(&body_text, max_chars)
        } else {
            let (sliced, cut) = truncate_utf8_chars(body_text.trim(), max_chars);
            (None, sliced, cut)
        };

        let mut engine = "reqwest";
        let needs_obscura_upgrade = (matches!(status, 403 | 429) && is_html)
            || (status == 200 && is_html && looks_like_js_shell_html(&body_text, &markdown));
        if needs_obscura_upgrade {
            if let Some(bin) = resolve_obscura_binary() {
                if let Ok((js_md, js_cut)) =
                    fetch_markdown_with_obscura(&bin, current.as_str(), max_chars).await
                {
                    if js_md.chars().count() > markdown.chars().count() || status != 200 {
                        markdown = js_md;
                        truncated = js_cut;
                        engine = "obscura-auto-js";
                    }
                }
            }
        }

        Ok(json!({
            "ok": (200..300).contains(&status) || engine == "obscura-auto-js",
            "engine": engine,
            "url": current.to_string(),
            "status": status,
            "contentType": content_type,
            "title": title,
            "markdown": markdown,
            "truncated": truncated,
        })
        .to_string())
    }

    async fn handle_web_screenshot(&self, args: Value) -> Result<String, String> {
        let raw_url = args
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `url`.".to_string())?;
        let width = args
            .get("width")
            .and_then(Value::as_u64)
            .unwrap_or(1280)
            .clamp(320, 2560);
        let height = args
            .get("height")
            .and_then(Value::as_u64)
            .unwrap_or(720)
            .clamp(240, 2560);
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // SSRF guard luôn chạy TRƯỚC khi gọi tiến trình ngoài.
        let validated = validate_web_fetch_url(raw_url)?;
        ensure_public_dns(&validated).await?;

        let bin = resolve_obscura_binary().ok_or_else(|| {
            "Chưa cài đặt Obscura (`obscura`) trên máy. Hãy cài Obscura hoặc chuyển sang MCP trình duyệt dự phòng (`chrome-devtools`).".to_string()
        })?;

        let tmp_png = std::env::temp_dir().join(format!(
            "codex-hub-obscura-shot-{}.png",
            uuid::Uuid::new_v4().simple()
        ));
        let cli_args = vec![
            "--stealth".to_string(),
            "fetch".to_string(),
            validated.to_string(),
            "--wait-until".to_string(),
            "networkidle0".to_string(),
            "-s".to_string(),
            tmp_png.display().to_string(),
            "--quiet".to_string(),
            "--timeout".to_string(),
            OBSCURA_FETCH_TIMEOUT_SECS.to_string(),
        ];
        let envs = [
            ("OBSCURA_SHOT_W", width.to_string()),
            ("OBSCURA_SHOT_H", height.to_string()),
        ];
        let run_res =
            run_obscura_command(&bin, &cli_args, OBSCURA_FETCH_TIMEOUT_SECS + 5, &envs).await;
        if let Err(err) = run_res {
            let _ = fs::remove_file(&tmp_png);
            return Err(err);
        }
        let png_bytes = fs::read(&tmp_png).map_err(|e| format!("Không đọc được ảnh chụp: {e}"))?;
        let _ = fs::remove_file(&tmp_png);
        if png_bytes.is_empty() {
            return Err("Obscura tạo tệp ảnh PNG rỗng.".to_string());
        }

        let hub_home = self
            .hub_home
            .clone()
            .unwrap_or_else(hub_core::resolve_hub_home);
        let (att, abs_path) = save_generated_bytes_in_inbox(
            &hub_home,
            "web-screenshot",
            "image/png",
            &png_bytes,
            caption.clone(),
            "image",
        )?;
        if let Some(tx) = &self.progress_tx {
            let _ = tx.send(AssistantTurnEvent::Attachment(att.clone()));
        }

        Ok(json!({
            "ok": true,
            "engine": "obscura",
            "url": validated.to_string(),
            "width": width,
            "height": height,
            "attachedTo": "desktop_chat",
            "alreadyAttachedToChat": true,
            "relativePath": att.relative_path,
            "fileName": att.file_name,
            "filePath": abs_path.display().to_string(),
            "sizeBytes": att.size_bytes,
            "caption": caption,
            "note": "Ảnh chụp màn hình đã tự động đính kèm vào khung chat. Nếu cần xem chi tiết trong ảnh, hãy gọi `view_image`.",
        })
        .to_string())
    }

    async fn handle_web_scrape_batch(&self, args: Value) -> Result<String, String> {
        let raw_urls: Vec<String> = args
            .get("urls")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if raw_urls.is_empty() {
            return Err("Thiếu tham số `urls` (mảng ít nhất 1 URL công khai).".to_string());
        }
        if raw_urls.len() > MAX_SCRAPE_BATCH_URLS {
            return Err(format!(
                "Số lượng URL vượt giới hạn ({} > {MAX_SCRAPE_BATCH_URLS}). Hãy chia nhỏ thành nhiều lô.",
                raw_urls.len()
            ));
        }
        let concurrency = args
            .get("concurrency")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_SCRAPE_CONCURRENCY)
            .clamp(1, 10);
        let eval_js = args
            .get("eval_js")
            .or_else(|| args.get("evalJs"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_SCRAPE_EVAL_JS);

        // Chặn SSRF trên TẤT CẢ URL trước khi thực thi batch.
        let mut validated_urls = Vec::with_capacity(raw_urls.len());
        for raw in &raw_urls {
            let parsed = validate_web_fetch_url(raw)?;
            ensure_public_dns(&parsed).await?;
            validated_urls.push(parsed);
        }

        if let Some(bin) = resolve_obscura_binary() {
            let mut cli_args = vec![
                "--stealth".to_string(),
                "scrape".to_string(),
                "--concurrency".to_string(),
                concurrency.to_string(),
                "--eval".to_string(),
                eval_js.to_string(),
                "--format".to_string(),
                "json".to_string(),
                "--quiet".to_string(),
            ];
            for u in &validated_urls {
                cli_args.push(u.to_string());
            }
            let (stdout, _) =
                run_obscura_command(&bin, &cli_args, OBSCURA_SCRAPE_TIMEOUT_SECS, &[]).await?;
            let (sliced, truncated) = truncate_utf8_chars(stdout.trim(), MAX_SCRAPE_OUTPUT_CHARS);
            if !truncated {
                if let Ok(mut parsed) = serde_json::from_str::<Value>(&sliced) {
                    if let Some(obj) = parsed.as_object_mut() {
                        obj.insert("ok".to_string(), json!(true));
                        obj.insert("engine".to_string(), json!("obscura"));
                    }
                    return Ok(parsed.to_string());
                }
            }
            return Ok(json!({
                "ok": true,
                "engine": "obscura",
                "totalUrls": validated_urls.len(),
                "truncated": truncated,
                "rawOutput": sliced,
            })
            .to_string());
        }

        // Fallback `reqwest` tĩnh khi chưa cài đặt Obscura.
        let mut results = Vec::with_capacity(validated_urls.len());
        for u in validated_urls {
            let item = match self.fetch_static_with_reqwest(u.clone()).await {
                Ok((final_url, status, _, body)) => {
                    let (title, md, _) = html_to_clean_markdown(&body, 1500);
                    json!({
                        "url": final_url.to_string(),
                        "status": status,
                        "title": title,
                        "text": md,
                    })
                }
                Err(err) => json!({
                    "url": u.to_string(),
                    "error": err,
                }),
            };
            results.push(item);
        }
        let body = json!({
            "ok": true,
            "engine": "reqwest-fallback",
            "total_urls": results.len(),
            "results": results,
        })
        .to_string();
        let (sliced, truncated) = truncate_utf8_chars(&body, MAX_SCRAPE_OUTPUT_CHARS);
        if truncated {
            Ok(json!({
                "ok": true,
                "engine": "reqwest-fallback",
                "truncated": true,
                "rawOutput": sliced,
            })
            .to_string())
        } else {
            Ok(sliced)
        }
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for HubWebBuiltinTools {
    fn server_name(&self) -> &str {
        SYSTEM_MCP_WEB_ID
    }

    fn tool_schemas(&self) -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "name": TOOL_WEB_FETCH,
                "description": "Đọc nội dung trang web hoặc tài liệu công khai (HTTP/HTTPS, bảo vệ SSRF 2 lớp) và chuyển sang Markdown gọn. Tự động dùng Obscura cho trang SPA/JS động hoặc khi truyền `render_js: true`.",
                "parameters": {
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": { "type": "string", "description": "Địa chỉ URL http:// hoặc https:// công khai cần đọc." },
                        "max_chars": { "type": "integer", "description": "Giới hạn số ký tự trả về (500–40000, mặc định 12000)." },
                        "render_js": { "type": "boolean", "description": "Bật true để ép render JavaScript bằng Obscura ngay từ đầu (mặc định false)." }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_WEB_SCREENSHOT,
                "description": "Chụp ảnh màn hình PNG trang web công khai bằng Obscura (tiết kiệm RAM hơn Chrome ~95%) và tự đính kèm vào khung chat.",
                "parameters": {
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": { "type": "string", "description": "Địa chỉ URL http:// hoặc https:// công khai cần chụp." },
                        "width": { "type": "integer", "description": "Chiều rộng viewport CSS (320–2560, mặc định 1280)." },
                        "height": { "type": "integer", "description": "Chiều cao viewport CSS (240–2560, mặc định 720)." },
                        "caption": { "type": "string", "description": "Chú thích ngắn hiển thị kèm ảnh." }
                    }
                }
            }),
            json!({
                "type": "function",
                "name": TOOL_WEB_SCRAPE_BATCH,
                "description": "Thu thập dữ liệu hàng loạt song song từ nhiều URL công khai (1–25 URL) bằng `obscura scrape` (tự fallback `reqwest` nếu chưa cài Obscura).",
                "parameters": {
                    "type": "object",
                    "required": ["urls"],
                    "properties": {
                        "urls": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Danh sách URL http:// hoặc https:// công khai (1–25 mục)."
                        },
                        "eval_js": { "type": "string", "description": "Biểu thức JS tùy chọn để trích xuất dữ liệu trên mỗi trang." },
                        "concurrency": { "type": "integer", "description": "Số worker chạy song song (1–10, mặc định 6)." }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        match wire_name {
            TOOL_WEB_FETCH => Some(self.handle_web_fetch(arguments).await),
            TOOL_WEB_SCREENSHOT => Some(self.handle_web_screenshot(arguments).await),
            TOOL_WEB_SCRAPE_BATCH => Some(self.handle_web_scrape_batch(arguments).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use hub_browser_host::{
        FailoverSettings, LimitStore, ProfileFailoverCoordinator, ProfileStore,
    };
    use hub_core::{
        AcquiredSurfaceDescriptor, BrowserSurfaceHost, BrowserWindowMode, ImageGenerationProvider,
        ImageTurnOutput, SpeechSynthesisProvider, SpeechTurnOutput, SurfaceAcquireRequest,
        WebTextTurnInput, WebTextTurnOutput, WebTextTurnProvider,
    };
    use hub_turn_engine::{ModelCatalogStore, TelemetryStore, TurnEngineConfig};
    use uuid::Uuid;

    struct DummyHost;

    #[async_trait]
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

    struct DummyMediaAdapter;

    #[async_trait]
    impl WebTextTurnProvider for DummyMediaAdapter {
        fn provider_id(&self) -> ProviderId {
            ProviderId::Gemini
        }
        fn origin_url(&self) -> &'static str {
            "https://gemini.google.com"
        }
        async fn run_text_turn(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: WebTextTurnInput,
        ) -> Result<WebTextTurnOutput, HubError> {
            unreachable!()
        }
    }

    #[async_trait]
    impl ImageGenerationProvider for DummyMediaAdapter {
        async fn generate_image(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: ImageTurnInput,
        ) -> Result<ImageTurnOutput, HubError> {
            Ok(ImageTurnOutput {
                bytes: vec![0x89, 0x50, 0x4e, 0x47, 1, 2, 3, 4],
                mime_type: "image/png".to_string(),
                width: Some(512),
                height: Some(512),
            })
        }
    }

    struct DummySpeechAdapter;

    #[async_trait]
    impl SpeechSynthesisProvider for DummySpeechAdapter {
        async fn synthesize_speech(
            &self,
            _surface: &AcquiredSurfaceDescriptor,
            _input: SpeechTurnInput,
        ) -> Result<SpeechTurnOutput, HubError> {
            Ok(SpeechTurnOutput {
                audio_bytes: vec![b'R', b'I', b'F', b'F', 1, 2, 3, 4],
                mime_type: "audio/wav".to_string(),
            })
        }
    }

    #[test]
    fn ssrf_guard_blocks_private_and_local_urls() {
        assert!(validate_web_fetch_url("http://localhost:17841/healthz").is_err());
        assert!(validate_web_fetch_url("http://127.0.0.1/secret").is_err());
        assert!(validate_web_fetch_url("http://192.168.1.10/admin").is_err());
        assert!(validate_web_fetch_url("http://10.0.0.5/").is_err());
        assert!(validate_web_fetch_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(validate_web_fetch_url("http://[::1]/").is_err());
        assert!(validate_web_fetch_url("file:///etc/passwd").is_err());
        assert!(validate_web_fetch_url("https://example.com/docs").is_ok());
    }

    #[test]
    fn html_to_markdown_extracts_title_and_truncates_utf8() {
        let html = "<html><head><title>Tài liệu mẫu</title></head><body><h1>Xin chào</h1><p>Nội dung tiếng Việt dài.</p></body></html>";
        let (title, md, truncated) = html_to_clean_markdown(html, 500);
        assert_eq!(title.as_deref(), Some("Tài liệu mẫu"));
        assert!(md.contains("Xin chào"));
        assert!(md.contains("Nội dung tiếng Việt"));
        assert!(!truncated);

        let (_, short, cut) = html_to_clean_markdown(html, 10);
        assert!(cut);
        assert!(short.chars().count() <= 10);
    }

    #[test]
    fn system_mcp_config_roundtrips_with_defaults() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-sysmcp-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let def = load_system_mcp_config(&tmp);
        assert!(def.media_enabled && def.web_enabled && def.self_enabled);
        let updated = SystemMcpConfig {
            media_enabled: false,
            web_enabled: true,
            self_enabled: true,
        };
        save_system_mcp_config(&tmp, &updated).expect("save");
        assert_eq!(load_system_mcp_config(&tmp), updated);
        let list = list_system_mcp_servers(&tmp);
        assert_eq!(list.len(), 3);
        assert!(!list[0].enabled);
        assert!(list[1].enabled);
        assert!(list[2].enabled);
        assert_eq!(list[2].id, SYSTEM_MCP_SELF_ID);
        assert_eq!(list[1].tools.len(), 3);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_spa_js_shell_html_accurately() {
        let spa = r#"<!doctype html><html><body><div id="root"></div><script src="/app.js"></script></body></html>"#;
        assert!(looks_like_js_shell_html(spa, ""));
        let static_doc = format!(
            "<html><body><div id=\"root\">{}</div><script src=\"/a.js\"></script></body></html>",
            "Nội dung dài ".repeat(30)
        );
        assert!(!looks_like_js_shell_html(
            &static_doc,
            &"Nội dung dài ".repeat(30)
        ));
        let plain_short = "<html><body><h1>Xin chào</h1><p>Trang tĩnh ngắn.</p></body></html>";
        assert!(!looks_like_js_shell_html(
            plain_short,
            "Xin chào Trang tĩnh ngắn."
        ));
    }

    #[tokio::test]
    async fn web_screenshot_and_scrape_batch_enforce_ssrf_and_bounds() {
        let tool = HubWebBuiltinTools::new();

        for bad in [
            "http://127.0.0.1:17841/healthz",
            "http://169.254.169.254/latest/meta-data/",
            "file:///etc/passwd",
        ] {
            let err_shot = tool
                .execute(TOOL_WEB_SCREENSHOT, json!({ "url": bad }))
                .await
                .expect("handled")
                .expect_err("must reject SSRF");
            assert!(
                err_shot.contains("SSRF") || err_shot.contains("http/https"),
                "unexpected error for {bad}: {err_shot}"
            );

            let err_batch = tool
                .execute(TOOL_WEB_SCRAPE_BATCH, json!({ "urls": [bad] }))
                .await
                .expect("handled")
                .expect_err("must reject SSRF");
            assert!(
                err_batch.contains("SSRF") || err_batch.contains("http/https"),
                "unexpected error for {bad}: {err_batch}"
            );
        }

        let err_empty = tool
            .execute(TOOL_WEB_SCRAPE_BATCH, json!({ "urls": [] }))
            .await
            .expect("handled")
            .expect_err("must reject empty urls");
        assert!(err_empty.contains("urls"));

        let too_many: Vec<String> = (0..=MAX_SCRAPE_BATCH_URLS)
            .map(|i| format!("https://example.com/{i}"))
            .collect();
        let err_many = tool
            .execute(TOOL_WEB_SCRAPE_BATCH, json!({ "urls": too_many }))
            .await
            .expect("handled")
            .expect_err("must reject > 25 urls");
        assert!(err_many.contains("giới hạn"));
    }

    #[tokio::test]
    async fn hub_media_saves_image_and_audio_and_emits_attachment_events() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-media-tool-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "g1", Some("Gemini"))
            .expect("add gemini");
        profiles
            .create_profile(ProviderId::AiStudio, "a1", Some("AI Studio"))
            .expect("add ai studio");
        let limits = LimitStore::new(&tmp);
        let failover =
            ProfileFailoverCoordinator::new(profiles, limits.clone(), FailoverSettings::default());
        let engine = Arc::new(WebTurnEngine::new(
            Arc::new(DummyHost),
            failover,
            limits,
            ModelCatalogStore::new(&tmp),
            TelemetryStore::new(&tmp),
            TurnEngineConfig::default(),
        ));
        let gemini = Arc::new(DummyMediaAdapter);
        engine.register_text_provider(gemini.clone());
        engine.register_image_provider(ProviderId::Gemini, gemini);
        engine.register_speech_provider(ProviderId::AiStudio, Arc::new(DummySpeechAdapter));

        let (tx, mut rx) = mpsc::unbounded_channel();
        let tool = HubMediaBuiltinTools::new(&tmp, engine, Some(tx));

        let img_res = tool
            .execute(
                TOOL_MEDIA_GENERATE_IMAGE,
                json!({ "prompt": "Một chú mèo phi hành gia", "caption": "Ảnh thử nghiệm" }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let img_json: Value = serde_json::from_str(&img_res).expect("json");
        assert_eq!(img_json["kind"], "image");
        assert_eq!(img_json["attachedTo"], "desktop_chat");
        assert!(Path::new(img_json["filePath"].as_str().unwrap()).is_file());
        assert!(matches!(
            rx.recv().await,
            Some(AssistantTurnEvent::Attachment(ref a)) if a.kind == "image"
        ));

        let aud_res = tool
            .execute(
                TOOL_MEDIA_SYNTHESIZE_SPEECH,
                json!({ "text": "Xin chào từ Codex Hub", "voice": "Kore" }),
            )
            .await
            .expect("handled")
            .expect("ok");
        let aud_json: Value = serde_json::from_str(&aud_res).expect("json");
        assert_eq!(aud_json["kind"], "audio");
        assert!(Path::new(aud_json["filePath"].as_str().unwrap()).is_file());
        assert!(matches!(
            rx.recv().await,
            Some(AssistantTurnEvent::Attachment(ref a)) if a.kind == "audio"
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
