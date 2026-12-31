//! Các route Speech-to-Text (`STT`):
//! - Public OpenAI-compatible: `POST /v1/audio/transcriptions` (multipart: `file`, `model`, `language`, `prompt`, `response_format`, `reference_script`, `max_chars_per_cue`, `max_cue_duration_sec`).
//! - Admin quản lý model & trạng thái: `GET /admin/stt/status`, `POST /admin/stt/models/download`, `DELETE /admin/stt/models/{pack_id}`.

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use hub_core::{
    HubConfig, HubError, SttDownloadSummary, SttModelPackInfo, SttStatusSnapshot, SttStreamEvent,
    SubtitleFormat, TranscriptionInput,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

pub const ROUTE_V1_AUDIO_TRANSCRIPTIONS: &str = "/v1/audio/transcriptions";
pub const ROUTE_ADMIN_STT_STATUS: &str = "/admin/stt/status";
pub const ROUTE_ADMIN_STT_DOWNLOAD: &str = "/admin/stt/models/download";
pub const ROUTE_ADMIN_STT_DELETE_PACK: &str = "/admin/stt/models/{pack_id}";
pub const ROUTE_ADMIN_STT_STREAM: &str = "/admin/stt/stream";

/// Giới hạn kích thước multipart upload cho audio (100 MiB).
pub const MAX_AUDIO_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SttModelPackDto {
    pub id: String,
    pub display_name: String,
    pub languages: Vec<String>,
    pub required: bool,
    pub installed: bool,
    pub size_bytes: u64,
    pub estimated_download_mb: u32,
    pub files: Vec<String>,
}

impl From<SttModelPackInfo> for SttModelPackDto {
    fn from(p: SttModelPackInfo) -> Self {
        Self {
            id: p.id,
            display_name: p.display_name,
            languages: p.languages,
            required: p.required,
            installed: p.installed,
            size_bytes: p.size_bytes,
            estimated_download_mb: p.estimated_download_mb,
            files: p.files,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SttStatusDto {
    pub engine: String,
    pub enabled: bool,
    pub ready: bool,
    pub models_dir: String,
    pub loaded_models_count: usize,
    pub total_disk_bytes: u64,
    pub default_language: String,
    pub idle_ttl_secs: u64,
    pub telegram_auto_transcribe: bool,
    pub telegram_echo_transcript: bool,
    pub threads: usize,
    pub packs: Vec<SttModelPackDto>,
}

impl From<SttStatusSnapshot> for SttStatusDto {
    fn from(s: SttStatusSnapshot) -> Self {
        Self {
            engine: s.engine,
            enabled: s.enabled,
            ready: s.ready,
            models_dir: s.models_dir,
            loaded_models_count: s.loaded_models_count,
            total_disk_bytes: s.total_disk_bytes,
            default_language: s.default_language,
            idle_ttl_secs: s.idle_ttl_secs,
            telegram_auto_transcribe: s.telegram_auto_transcribe,
            telegram_echo_transcript: s.telegram_echo_transcript,
            threads: s.threads,
            packs: s.packs.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SttDownloadRequest {
    /// Danh sách gói muốn tải (`core`, `vi`, `en`). Nếu để trống, tải mặc định `["core", "vi", "en"]`.
    #[serde(default)]
    pub packs: Vec<String>,
    /// Nếu `true`, tự bật `config.stt.enabled = true` sau khi tải xong.
    #[serde(default)]
    pub enable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SttDownloadResponse {
    pub downloaded_packs: Vec<String>,
    pub skipped_packs: Vec<String>,
    pub downloaded_files: Vec<String>,
    pub total_bytes_written: u64,
    pub status: SttStatusDto,
}

impl From<SttDownloadSummary> for SttDownloadResponse {
    fn from(s: SttDownloadSummary) -> Self {
        Self {
            downloaded_packs: s.downloaded_packs,
            skipped_packs: s.skipped_packs,
            downloaded_files: s.downloaded_files,
            total_bytes_written: s.total_bytes_written,
            status: s.status.into(),
        }
    }
}

fn error_response(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

/// Endpoint chuẩn OpenAI `POST /v1/audio/transcriptions` (hỗ trợ `json`, `text`, `srt`, `vtt`, `verbose_json`
/// cùng mở rộng `reference_script` để gióng 100% văn bản chuẩn vào timestamps).
#[utoipa::path(
    post,
    path = "/v1/audio/transcriptions",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "Multipart fields: file (bắt buộc), model, language, prompt, response_format (json|text|srt|vtt|verbose_json), reference_script, max_chars_per_cue, max_cue_duration_sec"),
    responses(
        (status = 200, description = "Văn bản, SRT, VTT hoặc JSON gỡ băng", body = String),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 500, body = OpenAiErrorEnvelope)
    )
)]
pub async fn create_audio_transcription(
    State(state): State<ApiAppState>,
    mut multipart: Multipart,
) -> Response {
    let mut audio_bytes: Option<Vec<u8>> = None;
    let mut file_name: Option<String> = None;
    let mut language: Option<String> = None;
    let mut prompt: Option<String> = None;
    let mut response_format = SubtitleFormat::Json;
    let mut reference_script: Option<String> = None;
    let mut max_chars_per_cue: Option<usize> = None;
    let mut max_cue_duration_sec: Option<f32> = None;

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(err) => {
                return error_response(&HubError::InvalidRequest(format!(
                    "Lỗi đọc multipart form: {err}"
                )));
            }
        };
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                if let Some(fname) = field.file_name() {
                    file_name = Some(fname.to_string());
                }
                match field.bytes().await {
                    Ok(b) => {
                        if b.len() > MAX_AUDIO_UPLOAD_BYTES {
                            return error_response(&HubError::InvalidRequest(format!(
                                "Tệp audio vượt quá giới hạn {} MiB.",
                                MAX_AUDIO_UPLOAD_BYTES / (1024 * 1024)
                            )));
                        }
                        audio_bytes = Some(b.to_vec());
                    }
                    Err(err) => {
                        return error_response(&HubError::InvalidRequest(format!(
                            "Lỗi đọc dữ liệu tệp audio: {err}"
                        )));
                    }
                }
            }
            "language" => {
                if let Ok(text) = field.text().await {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        language = Some(trimmed.to_string());
                    }
                }
            }
            "prompt" => {
                if let Ok(text) = field.text().await {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        prompt = Some(trimmed.to_string());
                    }
                }
            }
            "response_format" => {
                if let Ok(text) = field.text().await {
                    if let Some(fmt) = SubtitleFormat::parse_slug(&text) {
                        response_format = fmt;
                    } else {
                        return error_response(&HubError::InvalidRequest(format!(
                            "response_format '{text}' không hợp lệ (hỗ trợ: json, text, srt, vtt, verbose_json)."
                        )));
                    }
                }
            }
            "reference_script" => {
                if let Ok(text) = field.text().await {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        reference_script = Some(trimmed.to_string());
                    }
                }
            }
            "max_chars_per_cue" => {
                if let Ok(text) = field.text().await {
                    if let Ok(n) = text.trim().parse::<usize>() {
                        max_chars_per_cue = Some(n);
                    }
                }
            }
            "max_cue_duration_sec" => {
                if let Ok(text) = field.text().await {
                    if let Ok(n) = text.trim().parse::<f32>() {
                        max_cue_duration_sec = Some(n);
                    }
                }
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let Some(bytes) = audio_bytes.filter(|b| !b.is_empty()) else {
        return error_response(&HubError::InvalidRequest(
            "Thiếu trường tệp âm thanh `file` (multipart/form-data).".to_string(),
        ));
    };

    let mut context_hints = Vec::new();
    if let Some(p) = prompt {
        for part in p.split([',', ';', '\n']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                context_hints.push(trimmed.to_string());
            }
        }
    }

    let enable_paragraphing = response_format == SubtitleFormat::Text && reference_script.is_none();
    let input = TranscriptionInput {
        audio_bytes: bytes,
        file_name,
        language,
        format: response_format,
        context_hints,
        reference_script,
        enable_paragraphing,
        max_chars_per_cue,
        max_cue_duration_sec,
    };

    match state.stt.transcribe(input).await {
        Ok(out) => match out.format {
            SubtitleFormat::Text => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                out.formatted_output,
            )
                .into_response(),
            SubtitleFormat::Srt => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/x-subrip; charset=utf-8")],
                out.formatted_output,
            )
                .into_response(),
            SubtitleFormat::Vtt => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/vtt; charset=utf-8")],
                out.formatted_output,
            )
                .into_response(),
            SubtitleFormat::Json => {
                (StatusCode::OK, Json(json!({ "text": out.text }))).into_response()
            }
            SubtitleFormat::VerboseJson => {
                let val: serde_json::Value = serde_json::from_str(&out.formatted_output)
                    .unwrap_or_else(|_| {
                        json!({
                            "language": out.language,
                            "duration": out.duration_sec,
                            "text": out.text,
                        })
                    });
                (StatusCode::OK, Json(val)).into_response()
            }
        },
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    get,
    path = "/admin/stt/status",
    security(("BearerAuth" = [])),
    responses((status = 200, body = SttStatusDto), (status = 401, body = OpenAiErrorEnvelope))
)]
pub async fn admin_stt_status(State(state): State<ApiAppState>) -> Json<SttStatusDto> {
    Json(state.stt.status().into())
}

#[utoipa::path(
    post,
    path = "/admin/stt/models/download",
    security(("BearerAuth" = [])),
    request_body = SttDownloadRequest,
    responses(
        (status = 200, body = SttDownloadResponse),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 401, body = OpenAiErrorEnvelope),
        (status = 502, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_stt_download_models(
    State(state): State<ApiAppState>,
    req: Option<Json<SttDownloadRequest>>,
) -> Response {
    let payload = req.map(|Json(r)| r).unwrap_or_default();
    let res = if payload.packs.is_empty() {
        state.stt.ensure_default_models().await
    } else {
        state.stt.download_packs(payload.packs).await
    };
    match res {
        Ok(mut summary) => {
            if let Some(enable) = payload.enable {
                if let Ok(mut cfg) = HubConfig::load_or_default(&state.hub_home) {
                    cfg.stt.enabled = enable;
                    let _ = cfg.save(&state.hub_home);
                    state.stt.update_config(cfg.stt);
                    summary.status = state.stt.status();
                }
            }
            crate::dashboard_routes::invalidate_dashboard_cache_bytes();
            Json(SttDownloadResponse::from(summary)).into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/stt/models/{pack_id}",
    security(("BearerAuth" = [])),
    params(("pack_id" = String, Path, description = "ID gói model STT: core | vi | en")),
    responses(
        (status = 200, body = AdminActionResponse),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 401, body = OpenAiErrorEnvelope)
    )
)]
pub async fn admin_stt_delete_pack(
    State(state): State<ApiAppState>,
    Path(pack_id): Path<String>,
) -> Response {
    match state.stt.delete_pack(&pack_id).await {
        Ok(removed) => {
            crate::dashboard_routes::invalidate_dashboard_cache_bytes();
            Json(AdminActionResponse {
                ok: true,
                message: if removed {
                    format!("Đã xóa gói model STT '{pack_id}'.")
                } else {
                    format!("Gói model STT '{pack_id}' chưa được cài đặt.")
                },
                count: Some(usize::from(removed)),
            })
            .into_response()
        }
        Err(err) => error_response(&err),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SttStreamQuery {
    pub lang: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
}

fn collect_ws_context_hints(state: &ApiAppState, q: &SttStreamQuery) -> Vec<String> {
    let mut hints = Vec::new();
    if let Some(pid) = q
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(store) = state.assistant.store() {
            if let Ok(Some(proj)) = store.get_project(pid) {
                if !proj.name.trim().is_empty() {
                    hints.push(proj.name.trim().to_string());
                }
                let root = std::path::Path::new(&proj.root_path);
                if root.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(root) {
                        for entry in entries.flatten().take(24) {
                            if let Some(name) = entry.file_name().to_str() {
                                if !name.starts_with('.') {
                                    hints.push(name.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(aid) = q
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(Some(agent)) = state.assistant.agents().find(aid) {
            hints.push(agent.name);
            hints.push(agent.handle.trim_start_matches('@').to_string());
        }
    }
    if let Ok(snap) = state.assistant.skills().scan_skills() {
        for sk in snap.skills.into_iter().filter(|s| s.enabled).take(16) {
            hints.push(sk.name);
        }
    }
    hints.truncate(60);
    hints
}

/// WebSocket streaming nhận dạng giọng nói trực tiếp cho nút Micro trên Desktop Chat.
/// Client gửi binary frames `Int16 LE PCM 16 kHz mono`, hoặc JSON `{ "type": "finish" }`.
#[utoipa::path(
    get,
    path = "/admin/stt/stream",
    params(
        ("lang" = Option<String>, Query, description = "Ngôn ngữ: auto | vi | en"),
        ("project_id" = Option<String>, Query, description = "ID project đang mở để bơm từ khóa ContextGraph"),
        ("agent_id" = Option<String>, Query, description = "ID chuyên gia đang chọn để bơm từ khóa ContextGraph")
    ),
    security(("BearerAuth" = [])),
    responses((status = 101, description = "WebSocket live STT stream"))
)]
pub async fn admin_stt_stream_ws(
    ws: WebSocketUpgrade,
    State(state): State<ApiAppState>,
    Query(q): Query<SttStreamQuery>,
) -> Response {
    let hints = collect_ws_context_hints(&state, &q);
    let lang = q.lang.clone();
    let stt = state.stt.clone();
    ws.on_upgrade(move |socket| handle_stt_ws_session(socket, stt, lang, hints))
}

async fn handle_stt_ws_session(
    socket: WebSocket,
    stt: std::sync::Arc<dyn hub_core::SpeechTranscriptionProvider>,
    lang: Option<String>,
    hints: Vec<String>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let handle = match stt.start_live_stream(lang, hints).await {
        Ok(h) => h,
        Err(err) => {
            if let Ok(txt) = serde_json::to_string(&SttStreamEvent::Error {
                message: err.to_string(),
            }) {
                let _ = ws_tx.send(Message::Text(txt.into())).await;
            }
            return;
        }
    };

    let audio_tx = handle.audio_tx;
    let mut event_rx = handle.event_rx;

    let writer_task = tokio::spawn(async move {
        while let Some(ev) = event_rx.recv().await {
            let is_done = matches!(ev, SttStreamEvent::Done);
            if let Ok(txt) = serde_json::to_string(&ev) {
                if ws_tx.send(Message::Text(txt.into())).await.is_err() {
                    break;
                }
            }
            if is_done {
                let _ = ws_tx.close().await;
                break;
            }
        }
    });

    while let Some(msg) = ws_rx.next().await {
        match msg {
            Ok(Message::Binary(bin)) => {
                if bin.len() >= 2 {
                    let mut samples = Vec::with_capacity(bin.len() / 2);
                    for pair in bin.as_chunks::<2>().0 {
                        let s = i16::from_le_bytes(*pair);
                        samples.push((s as f32 / 32768.0).clamp(-1.0, 1.0));
                    }
                    if audio_tx.send(samples).await.is_err() {
                        break;
                    }
                }
            }
            Ok(Message::Text(txt)) => {
                let is_finish = serde_json::from_str::<serde_json::Value>(&txt)
                    .ok()
                    .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
                    .is_some_and(|t| {
                        t.eq_ignore_ascii_case("finish") || t.eq_ignore_ascii_case("stop")
                    });
                if is_finish {
                    let _ = audio_tx.send(Vec::new()).await;
                    break;
                }
            }
            Ok(Message::Close(_)) | Err(_) => {
                break;
            }
            _ => {}
        }
    }

    drop(audio_tx);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), writer_task).await;
}
