//! Các System MCP / Built-in Tool Providers chạy 100% in-process bằng Rust
//! (không phụ thuộc Node.js, Python hay tiến trình ngoài — đồng nhất Windows/macOS/Linux):
//! - `hub_media`: `media_generate_image` (Gemini Image) và `media_synthesize_speech` (AI Studio TTS).
//! - `hub_web`: `web_fetch` (đọc URL tĩnh, chống SSRF nghiêm ngặt, chuyển HTML sang Markdown bằng `htmd`).

use crate::local_tools::is_path_denied;
use crate::mcp_runtime::BuiltinToolProvider;
use crate::media_inbox::{guess_mime_from_path, save_generated_bytes_in_inbox};
use crate::AssistantTurnEvent;
use hub_core::{
    atomic_write_private_file, HubError, ImageReferenceInput, ImageTurnInput, ProviderId,
    SpeechSpeakerConfig, SpeechTranscriptionProvider, SpeechTurnInput, SubtitleFormat,
    TranscriptionInput,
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
pub const TOOL_MEDIA_TRANSCRIBE_AUDIO: &str = "media_transcribe_audio";
pub const TOOL_WEB_FETCH: &str = "web_fetch";
pub const TOOL_HUB_HELP: &str = "hub_help";
pub const TOOL_HUB_CONTROL: &str = "hub_control";

const MAX_WEB_FETCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_WEB_FETCH_REDIRECTS: usize = 3;
const DEFAULT_WEB_FETCH_MAX_CHARS: usize = 12_000;
const MIN_WEB_FETCH_MAX_CHARS: usize = 500;
const MAX_WEB_FETCH_MAX_CHARS: usize = 40_000;
const WEB_FETCH_TIMEOUT_SECS: u64 = 15;
const MAX_REFERENCE_IMAGES: usize = 4;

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
            name: "Hub Media (Ảnh, Giọng nói & Gỡ băng)".to_string(),
            description: "Sinh/chỉnh sửa ảnh qua Gemini Image, tổng hợp giọng nói TTS qua AI Studio và gỡ băng âm thanh/xuất SRT offline bằng tinyasr.".to_string(),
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
                SystemMcpToolInfo {
                    name: TOOL_MEDIA_TRANSCRIBE_AUDIO.to_string(),
                    description: "Gỡ băng tệp âm thanh sang text/SRT/VTT/JSON offline (hỗ trợ gióng kịch bản gốc reference_script).".to_string(),
                },
            ],
        },
        SystemMcpServerInfo {
            id: SYSTEM_MCP_WEB_ID.to_string(),
            name: "Hub Web (Đọc trang web)".to_string(),
            description: "Tải nội dung URL công khai (có chặn SSRF), chuyển HTML sang Markdown gọn bằng Rust thuần.".to_string(),
            enabled: cfg.web_enabled,
            tools: vec![SystemMcpToolInfo {
                name: TOOL_WEB_FETCH.to_string(),
                description: "Đọc nội dung trang web/tài liệu và chuyển sang Markdown.".to_string(),
            }],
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

/// Provider nội bộ `hub_media` gọi thẳng `WebTurnEngine::generate_image`, `synthesize_speech` và `SpeechTranscriptionProvider`.
pub struct HubMediaBuiltinTools {
    hub_home: PathBuf,
    engine: Arc<WebTurnEngine>,
    progress_tx: Option<mpsc::UnboundedSender<AssistantTurnEvent>>,
    stt: Option<Arc<dyn SpeechTranscriptionProvider>>,
    default_context_hints: Vec<String>,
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
            stt: None,
            default_context_hints: Vec::new(),
        }
    }

    /// Bổ sung engine STT cục bộ và từ khóa ngữ cảnh tự động (tên project, file, agent, skill).
    pub fn with_stt_and_hints(
        mut self,
        stt: Option<Arc<dyn SpeechTranscriptionProvider>>,
        default_context_hints: Vec<String>,
    ) -> Self {
        self.stt = stt;
        self.default_context_hints = default_context_hints;
        self
    }

    async fn handle_transcribe_audio(&self, args: Value) -> Result<String, String> {
        let stt = self
            .stt
            .as_ref()
            .ok_or_else(|| "Engine STT cục bộ chưa được khởi tạo trong phiên này.".to_string())?;
        let raw_file_path = args
            .get("file_path")
            .or_else(|| args.get("filePath"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Thiếu tham số `file_path`.".to_string())?;
        let audio_path = expand_home_path(raw_file_path);
        if is_path_denied(&audio_path) {
            return Err(format!(
                "Từ chối đọc tệp âm thanh trong vùng cấm: {}",
                audio_path.display()
            ));
        }
        let audio_bytes = fs::read(&audio_path)
            .map_err(|e| format!("Không đọc được tệp âm thanh {}: {e}", audio_path.display()))?;

        let language = args
            .get("language")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let format = args
            .get("format")
            .and_then(Value::as_str)
            .and_then(SubtitleFormat::parse_slug)
            .unwrap_or(SubtitleFormat::Text);

        let mut reference_script = args
            .get("reference_script")
            .or_else(|| args.get("referenceScript"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        if reference_script.is_none() {
            if let Some(raw_script_path) = args
                .get("script_path")
                .or_else(|| args.get("scriptPath"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let script_path = expand_home_path(raw_script_path);
                if is_path_denied(&script_path) {
                    return Err(format!(
                        "Từ chối đọc tệp kịch bản trong vùng cấm: {}",
                        script_path.display()
                    ));
                }
                let content = fs::read_to_string(&script_path).map_err(|e| {
                    format!("Không đọc được tệp kịch bản {}: {e}", script_path.display())
                })?;
                if !content.trim().is_empty() {
                    reference_script = Some(content.trim().to_string());
                }
            }
        }

        let mut context_hints = self.default_context_hints.clone();
        if let Some(arr) = args
            .get("context_hints")
            .or_else(|| args.get("contextHints"))
            .and_then(Value::as_array)
        {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if !context_hints
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(s))
                    {
                        context_hints.push(s.to_string());
                    }
                }
            }
        }

        let max_chars_per_cue = args
            .get("max_chars_per_cue")
            .or_else(|| args.get("maxCharsPerCue"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let max_cue_duration_sec = args
            .get("max_cue_duration_sec")
            .or_else(|| args.get("maxCueDurationSec"))
            .and_then(Value::as_f64)
            .map(|n| n as f32);

        // Chỉ bật `tinypar` cho gỡ băng văn bản dài (`format == Text`) và không có `reference_script`.
        let enable_paragraphing = format == SubtitleFormat::Text && reference_script.is_none();

        let file_name = audio_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string);

        let out = stt
            .transcribe(TranscriptionInput {
                audio_bytes,
                file_name: file_name.clone(),
                language,
                format,
                context_hints,
                reference_script,
                enable_paragraphing,
                max_chars_per_cue,
                max_cue_duration_sec,
            })
            .await
            .map_err(|e| format!("Gỡ băng âm thanh thất bại: {e}"))?;

        let explicit_save = args
            .get("save_output_file")
            .or_else(|| args.get("saveOutputFile"))
            .and_then(Value::as_bool);
        let output_too_long = out.formatted_output.chars().count() > 12_000;
        let should_save = explicit_save
            .unwrap_or(matches!(format, SubtitleFormat::Srt | SubtitleFormat::Vtt))
            || output_too_long;

        let mut saved_attachment: Option<Value> = None;
        if should_save {
            let ext = format.file_extension();
            let base_stem = audio_path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("transcript");
            let out_mime = match format {
                SubtitleFormat::Srt => "application/x-subrip; charset=utf-8",
                SubtitleFormat::Vtt => "text/vtt; charset=utf-8",
                SubtitleFormat::Json | SubtitleFormat::VerboseJson => "application/json",
                SubtitleFormat::Text => "text/plain; charset=utf-8",
            };

            if let Some(raw_out) = args
                .get("output_path")
                .or_else(|| args.get("outputPath"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let out_path = expand_home_path(raw_out);
                if is_path_denied(&out_path) {
                    return Err(format!(
                        "Từ chối ghi tệp kết quả vào vùng cấm: {}",
                        out_path.display()
                    ));
                }
                atomic_write_private_file(&out_path, out.formatted_output.as_bytes())
                    .map_err(|e| format!("Lỗi ghi tệp {}: {e}", out_path.display()))?;
                saved_attachment = Some(json!({
                    "filePath": out_path.display().to_string(),
                    "fileName": out_path.file_name().and_then(|n| n.to_str()).unwrap_or(base_stem),
                    "format": format.as_slug(),
                    "sizeBytes": out.formatted_output.len(),
                }));
            } else {
                let suggested = format!("{base_stem}.{ext}");
                let (att, abs_path) = save_generated_bytes_in_inbox(
                    &self.hub_home,
                    &suggested,
                    out_mime,
                    out.formatted_output.as_bytes(),
                    Some(format!(
                        "Bản gỡ băng {} ({:.1}s, {})",
                        format.as_slug().to_uppercase(),
                        out.duration_sec,
                        out.language
                    )),
                    "document",
                )?;
                if let Some(tx) = &self.progress_tx {
                    let _ = tx.send(AssistantTurnEvent::Attachment(att.clone()));
                }
                saved_attachment = Some(json!({
                    "attachedTo": "desktop_chat",
                    "relativePath": att.relative_path,
                    "fileName": att.file_name,
                    "filePath": abs_path.display().to_string(),
                    "kind": att.kind,
                    "mimeType": att.mime_type,
                    "sizeBytes": att.size_bytes,
                }));
            }
        }

        // Tuân thủ INV-04: nếu quá dài thì chỉ trả đoạn preview + đường dẫn tệp đầy đủ.
        let preview_output = if output_too_long {
            let head: String = out.formatted_output.chars().take(4_000).collect();
            format!(
                "{head}\n\n... [Đã cắt gọn để bảo vệ ngữ cảnh — toàn bộ {} ký tự đã được lưu ra tệp đính kèm.]",
                out.formatted_output.chars().count()
            )
        } else {
            out.formatted_output.clone()
        };

        Ok(json!({
            "ok": true,
            "engine": out.engine,
            "language": out.language,
            "languageConfidence": out.language_confidence,
            "durationSec": out.duration_sec,
            "elapsedMs": out.elapsed_ms,
            "format": out.format.as_slug(),
            "alignedToReference": out.aligned_to_reference,
            "segmentCount": out.segments.len(),
            "wordCount": out.words.len(),
            "output": preview_output,
            "savedFile": saved_attachment,
        })
        .to_string())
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
            .generate_image(provider, input)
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
            .synthesize_speech(ProviderId::AiStudio, input, None)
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
            json!({
                "type": "function",
                "name": TOOL_MEDIA_TRANSCRIBE_AUDIO,
                "description": "Gỡ băng tệp âm thanh sang văn bản hoặc phụ đề (SRT/VTT/JSON) 100% offline bằng tinyasr. Hỗ trợ truyền reference_script/script_path để gióng 100% văn bản chuẩn vào timestamps.",
                "parameters": {
                    "type": "object",
                    "required": ["file_path"],
                    "properties": {
                        "file_path": { "type": "string", "description": "Đường dẫn tệp âm thanh (.wav, .mp3, .ogg, .oga, .flac, .m4a, .mp4)." },
                        "language": { "type": "string", "description": "Ngôn ngữ: auto | vi | en (mặc định auto dùng tinylid)." },
                        "format": { "type": "string", "description": "Định dạng đầu ra: text | srt | vtt | json | verbose_json (mặc định text)." },
                        "reference_script": { "type": "string", "description": "Nội dung kịch bản gốc tùy chọn để gióng 100% text chuẩn vào timestamps." },
                        "script_path": { "type": "string", "description": "Đường dẫn tệp kịch bản gốc (.txt/.md) tùy chọn nếu không truyền trực tiếp reference_script." },
                        "save_output_file": { "type": "boolean", "description": "Lưu thành tệp kết quả và đính kèm vào chat (mặc định true với srt/vtt hoặc nội dung dài)." },
                        "output_path": { "type": "string", "description": "Đường dẫn ghi tệp kết quả tùy chọn." },
                        "context_hints": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Từ khóa/thuật ngữ bổ sung cho ContextGraph."
                        },
                        "max_chars_per_cue": { "type": "integer", "description": "Số ký tự tối đa mỗi cue SRT/VTT (mặc định 82)." },
                        "max_cue_duration_sec": { "type": "number", "description": "Thời lượng tối đa mỗi cue SRT/VTT tính bằng giây (mặc định 6.0)." }
                    }
                }
            }),
        ]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        match wire_name {
            TOOL_MEDIA_GENERATE_IMAGE => Some(self.handle_generate_image(arguments).await),
            TOOL_MEDIA_SYNTHESIZE_SPEECH => Some(self.handle_synthesize_speech(arguments).await),
            TOOL_MEDIA_TRANSCRIBE_AUDIO => Some(self.handle_transcribe_audio(arguments).await),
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

/// Provider nội bộ `hub_web` đọc URL tĩnh an toàn và chuyển HTML sang Markdown.
pub struct HubWebBuiltinTools {
    client: reqwest::Client,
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
        Self { client }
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

        let mut current = validate_web_fetch_url(raw_url)?;
        ensure_public_dns(&current).await?;

        let resp = {
            let mut hops = 0usize;
            loop {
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
            }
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
        let body_text = String::from_utf8_lossy(&body_bytes);
        let lower_ct = content_type.to_ascii_lowercase();
        let (title, markdown, truncated) = if lower_ct.contains("html")
            || lower_ct.is_empty() && body_text.trim_start().starts_with('<')
        {
            html_to_clean_markdown(&body_text, max_chars)
        } else {
            let (sliced, cut) = truncate_utf8_chars(body_text.trim(), max_chars);
            (None, sliced, cut)
        };

        Ok(json!({
            "ok": (200..300).contains(&status),
            "url": current.to_string(),
            "status": status,
            "contentType": content_type,
            "title": title,
            "markdown": markdown,
            "truncated": truncated,
        })
        .to_string())
    }
}

#[async_trait::async_trait]
impl BuiltinToolProvider for HubWebBuiltinTools {
    fn server_name(&self) -> &str {
        SYSTEM_MCP_WEB_ID
    }

    fn tool_schemas(&self) -> Vec<Value> {
        vec![json!({
            "type": "function",
            "name": TOOL_WEB_FETCH,
            "description": "Đọc nội dung trang web hoặc tài liệu công khai (HTTP/HTTPS, có bảo vệ SSRF) và chuyển HTML sang Markdown gọn.",
            "parameters": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string", "description": "Địa chỉ URL http:// hoặc https:// công khai cần đọc." },
                    "max_chars": { "type": "integer", "description": "Giới hạn số ký tự trả về (500–40000, mặc định 12000)." }
                }
            }
        })]
    }

    async fn execute(&self, wire_name: &str, arguments: Value) -> Option<Result<String, String>> {
        match wire_name {
            TOOL_WEB_FETCH => Some(self.handle_web_fetch(arguments).await),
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
        let _ = fs::remove_dir_all(&tmp);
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

    struct DummySttProvider {
        saw_paragraphing: std::sync::Mutex<Option<bool>>,
        saw_reference: std::sync::Mutex<Option<String>>,
    }

    #[async_trait::async_trait]
    impl SpeechTranscriptionProvider for DummySttProvider {
        fn engine_id(&self) -> &'static str {
            "tinyasr"
        }

        fn status(&self) -> hub_core::SttStatusSnapshot {
            hub_core::SttStatusSnapshot {
                engine: "tinyasr".into(),
                enabled: true,
                ready: true,
                models_dir: "/tmp/models".into(),
                loaded_models_count: 1,
                total_disk_bytes: 0,
                default_language: "auto".into(),
                idle_ttl_secs: 300,
                telegram_auto_transcribe: true,
                telegram_echo_transcript: true,
                threads: 4,
                packs: Vec::new(),
            }
        }

        fn update_config(&self, _cfg: hub_core::SttConfig) {}
        fn update_low_resource(&self, _low_resource: bool) {}

        async fn ensure_default_models(&self) -> Result<hub_core::SttDownloadSummary, HubError> {
            Err(HubError::Internal("unused".into()))
        }

        async fn download_packs(
            &self,
            _pack_ids: Vec<String>,
        ) -> Result<hub_core::SttDownloadSummary, HubError> {
            Err(HubError::Internal("unused".into()))
        }

        async fn delete_pack(&self, _pack_id: &str) -> Result<bool, HubError> {
            Ok(false)
        }

        async fn transcribe(
            &self,
            input: TranscriptionInput,
        ) -> Result<hub_core::TranscriptionOutput, HubError> {
            *self.saw_paragraphing.lock().unwrap() = Some(input.enable_paragraphing);
            *self.saw_reference.lock().unwrap() = input.reference_script.clone();
            let text = input
                .reference_script
                .unwrap_or_else(|| "Xin chào từ Codex Hub.".into());
            let formatted = match input.format {
                SubtitleFormat::Srt => format!("1\n00:00:00,000 --> 00:00:02,000\n{text}\n\n"),
                _ => text.clone(),
            };
            Ok(hub_core::TranscriptionOutput {
                engine: "tinyasr".into(),
                language: "vi".into(),
                language_confidence: Some(0.98),
                duration_sec: 2.0,
                elapsed_ms: 50,
                text,
                formatted_output: formatted,
                format: input.format,
                words: Vec::new(),
                segments: Vec::new(),
                aligned_to_reference: true,
            })
        }

        async fn evict_idle_models(&self) -> usize {
            0
        }
    }

    #[tokio::test]
    async fn hub_media_transcribe_audio_saves_srt_and_disables_tinypar() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-stt-tool-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let audio_file = tmp.join("meeting.wav");
        fs::write(&audio_file, b"RIFFfakewav").unwrap();

        let profiles = ProfileStore::new(&tmp);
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
        let stt = Arc::new(DummySttProvider {
            saw_paragraphing: std::sync::Mutex::new(None),
            saw_reference: std::sync::Mutex::new(None),
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let tool = HubMediaBuiltinTools::new(&tmp, engine, Some(tx))
            .with_stt_and_hints(Some(stt.clone()), vec!["Codex Hub".into()]);

        let res = tool
            .execute(
                TOOL_MEDIA_TRANSCRIBE_AUDIO,
                json!({
                    "file_path": audio_file.to_string_lossy(),
                    "format": "srt",
                    "reference_script": "Xin chào từ Codex Hub routes.rs"
                }),
            )
            .await
            .unwrap()
            .unwrap();
        let parsed: Value = serde_json::from_str(&res).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["format"], "srt");
        assert_eq!(parsed["alignedToReference"], true);
        assert_eq!(*stt.saw_paragraphing.lock().unwrap(), Some(false));
        assert_eq!(
            stt.saw_reference.lock().unwrap().as_deref(),
            Some("Xin chào từ Codex Hub routes.rs")
        );
        assert!(parsed["savedFile"]["fileName"]
            .as_str()
            .unwrap()
            .ends_with(".srt"));
        assert!(matches!(
            rx.recv().await,
            Some(AssistantTurnEvent::Attachment(ref a)) if a.file_name.ends_with(".srt")
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
