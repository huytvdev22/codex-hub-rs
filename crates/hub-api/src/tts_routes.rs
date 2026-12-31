//! Các route Text-to-Speech (`TTS`) cục bộ on-demand (`VieNeu-TTS-Rust` sidecar):
//! - Public OpenAI-compatible: `POST /v1/audio/speech` (JSON: `model`, `input`, `voice`, `response_format`, `speed`, `stream`, `preprocess_markdown`).
//! - Admin quản lý vòng đời sidecar & cài đặt on-demand:
//!   - `GET /admin/tts/status`
//!   - `POST /admin/tts/install`
//!   - `DELETE /admin/tts/install`
//!   - `POST /admin/tts/unload`

use crate::schema::{hub_error_to_http, AdminActionResponse, OpenAiErrorEnvelope};
use crate::ApiAppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::stream;
use hub_core::{
    HubConfig, HubError, TtsInstallSummary, TtsStatusSnapshot, TtsSynthesizeInput, TtsVoiceInfo,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub const ROUTE_V1_AUDIO_SPEECH: &str = "/v1/audio/speech";
pub const ROUTE_ADMIN_TTS_STATUS: &str = "/admin/tts/status";
pub const ROUTE_ADMIN_TTS_INSTALL: &str = "/admin/tts/install";
pub const ROUTE_ADMIN_TTS_UNLOAD: &str = "/admin/tts/unload";

pub const HEADER_TTS_ENGINE: &str = "x-codex-hub-tts-engine";
pub const HEADER_TTS_VOICE: &str = "x-codex-hub-tts-voice";
pub const HEADER_TTS_SAMPLE_RATE: &str = "x-codex-hub-tts-sample-rate";

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsVoiceDto {
    pub id: String,
    pub name: String,
    pub gender: String,
    pub region: String,
    pub style: String,
    pub description: String,
    pub featured: Option<u32>,
    pub is_custom: bool,
}

impl From<TtsVoiceInfo> for TtsVoiceDto {
    fn from(v: TtsVoiceInfo) -> Self {
        Self {
            id: v.id,
            name: v.name,
            gender: v.gender,
            region: v.region,
            style: v.style,
            description: v.description,
            featured: v.featured,
            is_custom: v.is_custom,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsStatusDto {
    pub engine: String,
    pub enabled: bool,
    pub ready: bool,
    pub binary_installed: bool,
    pub binary_version: Option<String>,
    pub model_installed: bool,
    pub sidecar_running: bool,
    pub sidecar_port: Option<u16>,
    pub tts_dir: String,
    pub total_disk_bytes: u64,
    pub model: String,
    pub voice: String,
    pub speed: f32,
    pub device: String,
    pub idle_ttl_secs: u64,
    pub install_phase: String,
    pub install_progress_pct: u8,
    pub install_message: Option<String>,
    pub last_error: Option<String>,
    pub voices: Vec<TtsVoiceDto>,
}

impl From<TtsStatusSnapshot> for TtsStatusDto {
    fn from(s: TtsStatusSnapshot) -> Self {
        Self {
            engine: s.engine,
            enabled: s.enabled,
            ready: s.ready,
            binary_installed: s.binary_installed,
            binary_version: s.binary_version,
            model_installed: s.model_installed,
            sidecar_running: s.sidecar_running,
            sidecar_port: s.sidecar_port,
            tts_dir: s.tts_dir,
            total_disk_bytes: s.total_disk_bytes,
            model: s.model,
            voice: s.voice,
            speed: s.speed,
            device: s.device,
            idle_ttl_secs: s.idle_ttl_secs,
            install_phase: s.install_phase,
            install_progress_pct: s.install_progress_pct,
            install_message: s.install_message,
            last_error: s.last_error,
            voices: s.voices.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsInstallRequest {
    /// Biến thể model muốn tải (`q8` | `base` | `nano`). Nếu bỏ trống sẽ dùng cấu hình hiện tại.
    #[serde(default)]
    pub model: Option<String>,
    /// Nếu `true`, tự bật `config.tts.enabled = true` sau khi cài xong.
    #[serde(default)]
    pub enable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsInstallResponse {
    pub binary_downloaded: bool,
    pub model_downloaded: bool,
    pub binary_version: String,
    pub model: String,
    pub total_bytes_written: u64,
    pub status: TtsStatusDto,
}

impl From<TtsInstallSummary> for TtsInstallResponse {
    fn from(s: TtsInstallSummary) -> Self {
        Self {
            binary_downloaded: s.binary_downloaded,
            model_downloaded: s.model_downloaded,
            binary_version: s.binary_version,
            model: s.model,
            total_bytes_written: s.total_bytes_written,
            status: s.status.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpeechCreateRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub input: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default, alias = "responseFormat")]
    pub response_format: Option<String>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub stream: Option<bool>,
    #[serde(default = "default_preprocess_markdown", alias = "preprocessMarkdown")]
    pub preprocess_markdown: bool,
}

fn default_preprocess_markdown() -> bool {
    true
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}

fn apply_tts_headers(resp: &mut Response, engine: &str, voice: &str, sample_rate: u32) {
    if let Ok(v) = HeaderValue::from_str(engine) {
        resp.headers_mut()
            .insert(HeaderName::from_static(HEADER_TTS_ENGINE), v);
    }
    if let Ok(v) = HeaderValue::from_str(voice) {
        resp.headers_mut()
            .insert(HeaderName::from_static(HEADER_TTS_VOICE), v);
    }
    if let Ok(v) = HeaderValue::from_str(&sample_rate.to_string()) {
        resp.headers_mut()
            .insert(HeaderName::from_static(HEADER_TTS_SAMPLE_RATE), v);
    }
}

#[utoipa::path(
    post,
    path = "/v1/audio/speech",
    request_body = SpeechCreateRequest,
    responses(
        (status = 200, description = "Audio stream/bytes (audio/wav hoặc audio/pcm)", content_type = "application/octet-stream", body = Vec<u8>),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 502, body = OpenAiErrorEnvelope)
    )
)]
pub async fn create_audio_speech(
    State(state): State<ApiAppState>,
    Json(req): Json<SpeechCreateRequest>,
) -> Response {
    let Some(tts) = state.tts.as_ref() else {
        return err_resp(&HubError::InvalidRequest(
            "TTS cục bộ chưa được khởi tạo trên Gateway này.".to_string(),
        ));
    };

    let format = req
        .response_format
        .as_deref()
        .unwrap_or("wav")
        .trim()
        .to_ascii_lowercase();
    if !matches!(format.as_str(), "wav" | "pcm") {
        return err_resp(&HubError::InvalidRequest(format!(
            "response_format '{format}' không hỗ trợ (chỉ hỗ trợ 'wav' hoặc 'pcm')."
        )));
    }
    let want_stream = req.stream.unwrap_or(false) || format == "pcm";
    let synth_input = TtsSynthesizeInput {
        text: req.input,
        voice: req.voice,
        speed: req.speed,
        format,
        preprocess_markdown: req.preprocess_markdown,
        stream: want_stream,
    };

    if want_stream {
        match tts.synthesize_stream(synth_input).await {
            Ok(audio_stream) => {
                let voice = audio_stream.voice;
                let sample_rate = audio_stream.sample_rate;
                let content_type = audio_stream.content_type;
                let body_stream = stream::unfold(audio_stream.chunks, |mut rx| async move {
                    match rx.recv().await {
                        Some(Ok(chunk)) => Some((Ok::<_, std::io::Error>(chunk), rx)),
                        Some(Err(e)) => Some((Err(std::io::Error::other(e.to_string())), rx)),
                        None => None,
                    }
                });
                let mut resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, content_type)
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from_stream(body_stream))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                apply_tts_headers(&mut resp, tts.engine_id(), &voice, sample_rate);
                resp
            }
            Err(err) => err_resp(&err),
        }
    } else {
        match tts.synthesize(synth_input).await {
            Ok(out) => {
                let mut resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, out.content_type)
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from(out.audio_bytes))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                apply_tts_headers(&mut resp, tts.engine_id(), &out.voice, out.sample_rate);
                resp
            }
            Err(err) => err_resp(&err),
        }
    }
}

#[utoipa::path(
    get,
    path = "/admin/tts/status",
    responses((status = 200, body = TtsStatusDto))
)]
pub async fn admin_tts_status(State(state): State<ApiAppState>) -> Response {
    let Some(tts) = state.tts.as_ref() else {
        return err_resp(&HubError::InvalidRequest(
            "TTS cục bộ chưa được khởi tạo.".to_string(),
        ));
    };
    Json(TtsStatusDto::from(tts.status())).into_response()
}

#[utoipa::path(
    post,
    path = "/admin/tts/install",
    request_body = TtsInstallRequest,
    responses((status = 200, body = TtsInstallResponse), (status = 502, body = OpenAiErrorEnvelope))
)]
pub async fn admin_tts_install(
    State(state): State<ApiAppState>,
    Json(req): Json<TtsInstallRequest>,
) -> Response {
    let Some(tts) = state.tts.as_ref() else {
        return err_resp(&HubError::InvalidRequest(
            "TTS cục bộ chưa được khởi tạo.".to_string(),
        ));
    };

    match tts.install(req.model).await {
        Ok(mut summary) => {
            if let Ok(mut cfg) = HubConfig::load_or_default(&state.hub_home) {
                let mut dirty = false;
                if cfg.tts.model != summary.model {
                    cfg.tts.model = summary.model.clone();
                    dirty = true;
                }
                if req.enable == Some(true) && !cfg.tts.enabled {
                    cfg.tts.enabled = true;
                    dirty = true;
                }
                if dirty && cfg.save(&state.hub_home).is_ok() {
                    tts.update_config(cfg.tts.clone(), cfg.low_resource.enabled);
                    summary.status = tts.status();
                }
            }
            Json(TtsInstallResponse::from(summary)).into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    delete,
    path = "/admin/tts/install",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_tts_uninstall(State(state): State<ApiAppState>) -> Response {
    let Some(tts) = state.tts.as_ref() else {
        return err_resp(&HubError::InvalidRequest(
            "TTS cục bộ chưa được khởi tạo.".to_string(),
        ));
    };

    match tts.uninstall().await {
        Ok(freed) => {
            if let Ok(mut cfg) = HubConfig::load_or_default(&state.hub_home) {
                if cfg.tts.enabled {
                    cfg.tts.enabled = false;
                    let _ = cfg.save(&state.hub_home);
                    tts.update_config(cfg.tts.clone(), cfg.low_resource.enabled);
                }
            }
            Json(AdminActionResponse {
                ok: true,
                message: format!(
                    "Đã gỡ VieNeu-TTS cục bộ (giải phóng {:.1} MB).",
                    freed as f64 / 1_048_576.0
                ),
                count: None,
            })
            .into_response()
        }
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/admin/tts/unload",
    responses((status = 200, body = AdminActionResponse))
)]
pub async fn admin_tts_unload(State(state): State<ApiAppState>) -> Response {
    let Some(tts) = state.tts.as_ref() else {
        return err_resp(&HubError::InvalidRequest(
            "TTS cục bộ chưa được khởi tạo.".to_string(),
        ));
    };
    tts.shutdown().await;
    Json(AdminActionResponse {
        ok: true,
        message: "Đã tắt sidecar VieNeu-TTS để giải phóng RAM.".to_string(),
        count: None,
    })
    .into_response()
}
