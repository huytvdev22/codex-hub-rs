//! Route xử lý Image Generation / Edit (OpenAI Images API) và Gemini TTS (`/v1beta/models/...`).

use crate::schema::{
    hub_error_to_http, GeminiTtsRequest, GeminiTtsResponse, GeneratedImageDto, ImageEditEntry,
    ImagesEditRequest, ImagesGenerateRequest, ImagesResponse, OpenAiErrorEnvelope,
};
use crate::sse::unix_now_sec;
use crate::ApiAppState;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_core::{
    HubError, ImageReferenceInput, ImageTurnInput, ProviderId, SpeechSpeakerConfig, SpeechTurnInput,
};
use serde_json::{json, Value};
use std::convert::Infallible;

pub const ROUTE_V1BETA_TTS: &str = "/v1beta/models/{model_and_method}";
pub const ROUTE_V1BETA_TTS_GENERATE: &str = "/v1beta/models/{model}:generateContent";
pub const ROUTE_V1BETA_TTS_STREAM: &str = "/v1beta/models/{model}:streamGenerateContent";

#[utoipa::path(
    post,
    path = "/v1/images/generations",
    request_body = ImagesGenerateRequest,
    responses(
        (status = 200, description = "Ảnh đã tạo dạng base64", body = ImagesResponse),
        (status = 400, body = OpenAiErrorEnvelope),
        (status = 429, body = OpenAiErrorEnvelope),
    )
)]
pub async fn create_image_generation(
    State(state): State<ApiAppState>,
    Json(req): Json<ImagesGenerateRequest>,
) -> Response {
    let _http_guard = state.http_turns.enter();
    let provider = resolve_image_provider(req.model.as_deref());
    let input = ImageTurnInput {
        prompt: req.prompt,
        profile_id: req.profile_id,
        size: req.size,
        aspect_ratio: req.aspect_ratio,
        reference_images: Vec::new(),
        model_slug: req.model,
    };
    match state.engine.generate_image(provider, input).await {
        Ok(out) => Json(ImagesResponse {
            created: unix_now_sec(),
            data: vec![GeneratedImageDto {
                b64_json: BASE64_STANDARD.encode(&out.bytes),
                mime_type: out.mime_type,
                width: out.width,
                height: out.height,
            }],
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/v1/images/edits",
    request_body = ImagesEditRequest,
    responses(
        (status = 200, description = "Ảnh đã chỉnh sửa dạng base64", body = ImagesResponse),
        (status = 400, body = OpenAiErrorEnvelope),
    )
)]
pub async fn create_image_edit(
    State(state): State<ApiAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _http_guard = state.http_turns.enter();
    let content_type_raw = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let content_type_lower = content_type_raw.to_ascii_lowercase();

    let (prompt, model, size, aspect_ratio, profile_id, reference_images) = if content_type_lower
        .contains("multipart/form-data")
    {
        match parse_multipart_edit(content_type_raw, &body) {
            Ok(v) => v,
            Err(err) => return err_resp(&err),
        }
    } else {
        let req: ImagesEditRequest = match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return err_resp(&HubError::InvalidRequest(format!(
                    "JSON /v1/images/edits không hợp lệ: {e}"
                )))
            }
        };
        let mut refs = Vec::new();
        if let Some(single) = req.image_base64.as_deref().filter(|s| !s.trim().is_empty()) {
            match decode_b64_payload(single) {
                Ok((mime, bytes)) => {
                    let ext = mime_to_ext(&mime);
                    refs.push(ImageReferenceInput {
                        filename: format!("reference.{ext}"),
                        mime_type: mime,
                        bytes,
                    });
                }
                Err(err) => return err_resp(&err),
            }
        }
        if let Some(single_entry) = req.image.as_ref() {
            match resolve_image_edit_entry(single_entry, refs.len()) {
                Ok(item) => refs.push(item),
                Err(err) => return err_resp(&err),
            }
        }
        for (idx, entry) in req.images.iter().enumerate() {
            match resolve_image_edit_entry(entry, idx) {
                Ok(item) => refs.push(item),
                Err(err) => return err_resp(&err),
            }
        }
        if refs.is_empty() {
            return err_resp(&HubError::InvalidRequest(
                    "/v1/images/edits cần ít nhất 1 ảnh nguồn trong 'images', 'image' hoặc 'image_base64'."
                        .to_string(),
                ));
        }
        (
            req.prompt,
            req.model,
            req.size,
            req.aspect_ratio,
            req.profile_id,
            refs,
        )
    };

    let provider = resolve_image_provider(model.as_deref());
    let input = ImageTurnInput {
        prompt,
        profile_id,
        size,
        aspect_ratio,
        reference_images,
        model_slug: model,
    };
    match state.engine.generate_image(provider, input).await {
        Ok(out) => Json(ImagesResponse {
            created: unix_now_sec(),
            data: vec![GeneratedImageDto {
                b64_json: BASE64_STANDARD.encode(&out.bytes),
                mime_type: out.mime_type,
                width: out.width,
                height: out.height,
            }],
        })
        .into_response(),
        Err(err) => err_resp(&err),
    }
}

#[utoipa::path(
    post,
    path = "/v1beta/models/{model_and_method}",
    params(("model_and_method" = String, Path, description = "Ví dụ: gemini-2.5-pro-preview-tts:generateContent")),
    request_body = GeminiTtsRequest,
    responses(
        (status = 200, description = "Kết quả audio inlineData chuẩn Gemini TTS", body = GeminiTtsResponse),
        (status = 400, body = OpenAiErrorEnvelope),
    )
)]
pub async fn gemini_tts_generate(
    State(state): State<ApiAppState>,
    Path(model_and_method): Path<String>,
    Json(req): Json<GeminiTtsRequest>,
) -> Response {
    let _http_guard = state.http_turns.enter();
    let Some((model_slug, method)) = model_and_method.split_once(':') else {
        return err_resp(&HubError::InvalidRequest(format!(
            "Path '{model_and_method}' thiếu hậu tố ':generateContent' hoặc ':streamGenerateContent'"
        )));
    };
    if method != "generateContent" && method != "streamGenerateContent" {
        return err_resp(&HubError::InvalidRequest(format!(
            "Phương thức TTS '{method}' không được hỗ trợ"
        )));
    }

    let text = extract_gemini_contents_text(&req.contents);
    if text.trim().is_empty() {
        return err_resp(&HubError::InvalidRequest(
            "Không tìm thấy văn bản trong trường 'contents'".to_string(),
        ));
    }

    let temperature = req
        .generation_config
        .as_ref()
        .and_then(|c| c.get("temperature"))
        .and_then(Value::as_f64)
        .map(|f| f as f32);
    let (voice, speakers) = extract_speech_config(req.generation_config.as_ref());

    let input = SpeechTurnInput {
        text,
        voice,
        model_slug: model_slug.to_string(),
        temperature,
        speakers,
    };
    match state
        .engine
        .synthesize_speech(ProviderId::AiStudio, input, req.profile_id.as_deref())
        .await
    {
        Ok(out) => {
            let payload = GeminiTtsResponse {
                candidates: json!([{
                    "content": {
                        "role": "model",
                        "parts": [{
                            "inlineData": {
                                "mimeType": out.mime_type,
                                "data": BASE64_STANDARD.encode(&out.audio_bytes),
                            }
                        }]
                    },
                    "finishReason": "STOP"
                }]),
            };
            if method == "streamGenerateContent" {
                let json_line = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
                let stream =
                    tokio_stream::once(Ok::<Event, Infallible>(Event::default().data(json_line)));
                Sse::new(stream).into_response()
            } else {
                Json(payload).into_response()
            }
        }
        Err(err) => err_resp(&err),
    }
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

fn mime_to_ext(mime: &str) -> &'static str {
    let lower = mime.trim().to_ascii_lowercase();
    if lower.contains("jpeg") || lower.contains("jpg") {
        "jpg"
    } else if lower.contains("webp") {
        "webp"
    } else if lower.contains("gif") {
        "gif"
    } else {
        "png"
    }
}

fn resolve_image_edit_entry(
    entry: &ImageEditEntry,
    idx: usize,
) -> Result<ImageReferenceInput, HubError> {
    match entry {
        ImageEditEntry::Raw(raw) => {
            let (mime, bytes) = decode_b64_payload(raw)?;
            let ext = mime_to_ext(&mime);
            Ok(ImageReferenceInput {
                filename: format!("reference-{idx}.{ext}"),
                mime_type: mime,
                bytes,
            })
        }
        ImageEditEntry::Object(item) => {
            let source = item
                .b64_json
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    item.image_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                });
            let Some(raw) = source else {
                if item
                    .file_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty())
                {
                    return Err(HubError::InvalidRequest(format!(
                        "images[{idx}].file_id chưa được hỗ trợ; hãy truyền data:image/*;base64,... qua 'image_url' hoặc 'b64_json'."
                    )));
                }
                return Err(HubError::InvalidRequest(format!(
                    "images[{idx}] thiếu dữ liệu ảnh ('image_url' hoặc 'b64_json')."
                )));
            };
            let (detected_mime, bytes) = decode_b64_payload(raw)?;
            let mime_type = item
                .mime_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or(detected_mime);
            let ext = mime_to_ext(&mime_type);
            let filename = item
                .filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("reference-{idx}.{ext}"));
            Ok(ImageReferenceInput {
                filename,
                mime_type,
                bytes,
            })
        }
    }
}

fn decode_b64_payload(raw: &str) -> Result<(String, Vec<u8>), HubError> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(HubError::InvalidRequest(
            "Chưa hỗ trợ tải ảnh trực tiếp từ URL ngoài; hãy truyền data:image/*;base64,... hoặc chuỗi base64."
                .to_string(),
        ));
    }
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let (header, data) = rest
            .split_once(',')
            .ok_or_else(|| HubError::InvalidRequest("Data URL ảnh không hợp lệ".to_string()))?;
        let mime = header
            .strip_suffix(";base64")
            .unwrap_or(header)
            .trim()
            .to_string();
        let cleaned: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let bytes = BASE64_STANDARD
            .decode(cleaned)
            .map_err(|e| HubError::InvalidRequest(format!("Base64 ảnh lỗi: {e}")))?;
        if bytes.is_empty() {
            return Err(HubError::InvalidRequest(
                "Dữ liệu ảnh base64 rỗng".to_string(),
            ));
        }
        return Ok((
            if mime.is_empty() {
                "image/png".to_string()
            } else {
                mime
            },
            bytes,
        ));
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let bytes = BASE64_STANDARD
        .decode(cleaned)
        .map_err(|e| HubError::InvalidRequest(format!("Base64 ảnh lỗi: {e}")))?;
    if bytes.is_empty() {
        return Err(HubError::InvalidRequest(
            "Dữ liệu ảnh base64 rỗng".to_string(),
        ));
    }
    Ok(("image/png".to_string(), bytes))
}

fn extract_gemini_contents_text(contents: &Value) -> String {
    let mut parts_text = Vec::new();
    if let Some(arr) = contents.as_array() {
        for item in arr {
            if let Some(parts) = item.get("parts").and_then(Value::as_array) {
                for p in parts {
                    if let Some(t) = p.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            parts_text.push(t.to_string());
                        }
                    }
                }
            } else if let Some(t) = item.get("text").and_then(Value::as_str) {
                parts_text.push(t.to_string());
            }
        }
    } else if let Some(t) = contents.as_str() {
        parts_text.push(t.to_string());
    }
    parts_text.join("\n")
}

fn extract_speech_config(cfg: Option<&Value>) -> (Option<String>, Vec<SpeechSpeakerConfig>) {
    let Some(speech) = cfg.and_then(|c| c.get("speechConfig")) else {
        return (None, Vec::new());
    };
    let single_voice = speech
        .get("voiceConfig")
        .and_then(|v| v.get("prebuiltVoiceConfig"))
        .and_then(|v| v.get("voiceName"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let mut speakers = Vec::new();
    if let Some(arr) = speech
        .get("multiSpeakerVoiceConfig")
        .and_then(|m| m.get("speakerVoiceConfigs"))
        .and_then(Value::as_array)
    {
        for entry in arr {
            let speaker = entry
                .get("speaker")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let voice = entry
                .get("voiceConfig")
                .and_then(|v| v.get("prebuiltVoiceConfig"))
                .and_then(|v| v.get("voiceName"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !speaker.is_empty() && !voice.is_empty() {
                speakers.push(SpeechSpeakerConfig {
                    speaker: speaker.to_string(),
                    voice_name: voice.to_string(),
                });
            }
        }
    }
    (single_voice, speakers)
}

#[allow(clippy::type_complexity)]
fn parse_multipart_edit(
    content_type: &str,
    body: &[u8],
) -> Result<
    (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Vec<ImageReferenceInput>,
    ),
    HubError,
> {
    let boundary = content_type
        .split(';')
        .find_map(|part| {
            let trimmed = part.trim();
            if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("boundary=") {
                Some(&trimmed[9..])
            } else {
                None
            }
        })
        .map(|b| b.trim_matches('"').to_string())
        .ok_or_else(|| HubError::InvalidRequest("Multipart thiếu boundary".to_string()))?;

    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();
    let mut prompt = String::new();
    let mut model = None;
    let mut size = None;
    let mut aspect_ratio = None;
    let mut profile_id = None;
    let mut images = Vec::new();

    let mut pos = 0usize;
    while let Some(start_rel) = find_bytes(&body[pos..], delim_bytes) {
        let part_start = pos + start_rel + delim_bytes.len();
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let body_after_crlf = if body[part_start..].starts_with(b"\r\n") {
            part_start + 2
        } else {
            part_start
        };
        let Some(next_rel) = find_bytes(&body[body_after_crlf..], delim_bytes) else {
            break;
        };
        let mut part = &body[body_after_crlf..body_after_crlf + next_rel];
        if let Some(stripped) = part.strip_suffix(b"\r\n") {
            part = stripped;
        }
        if let Some(hdr_end) = find_bytes(part, b"\r\n\r\n") {
            let hdr_str = String::from_utf8_lossy(&part[..hdr_end]);
            let data = &part[hdr_end + 4..];
            let name = extract_header_param(&hdr_str, "name");
            let filename = extract_header_param(&hdr_str, "filename");
            let mime = hdr_str
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("content-type:"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_else(|| "image/png".to_string());

            if let Some(fname) = filename {
                images.push(ImageReferenceInput {
                    filename: fname,
                    mime_type: mime,
                    bytes: data.to_vec(),
                });
            } else {
                let text = String::from_utf8_lossy(data).trim().to_string();
                match name.as_deref() {
                    Some("prompt") => prompt = text,
                    Some("model") if !text.is_empty() => model = Some(text),
                    Some("size") if !text.is_empty() => size = Some(text),
                    Some("aspect_ratio") if !text.is_empty() => aspect_ratio = Some(text),
                    Some("profile_id") if !text.is_empty() => profile_id = Some(text),
                    _ => {}
                }
            }
        }
        pos = body_after_crlf + next_rel;
    }

    Ok((prompt, model, size, aspect_ratio, profile_id, images))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_header_param(headers: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let idx = headers.find(&needle)?;
    let rest = &headers[idx + needle.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn err_resp(err: &HubError) -> Response {
    let (status, env) = hub_error_to_http(err);
    (status, Json(env)).into_response()
}
