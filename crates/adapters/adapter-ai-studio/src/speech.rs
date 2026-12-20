//! Bộ parser kịch bản TTS đa nhân vật và điều khiển Speech Generation trên Google AI Studio.

use crate::{wait_for_selector, AiStudioAdapter};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, SpeechTurnInput, SpeechTurnOutput,
    WebProtocolErrorCode,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const AI_STUDIO_SPEECH_URL: &str = "https://aistudio.google.com/generate-speech";
pub const AI_STUDIO_DEFAULT_TTS_MODEL: &str = "gemini-2.5-pro-preview-tts";

pub const SPEECH_TEXT_MODE_TOGGLE: &str =
    "button.toggle-button[data-value=\"TEXT\"], button[role=\"radio\"][data-value=\"TEXT\"], button.toggle-button";
pub const SPEECH_SCENE_TEXTAREA: &str = "textarea[aria-label=\"Scene\"]";
pub const SPEECH_SAMPLE_CONTEXT_TEXTAREA: &str = "textarea[aria-label=\"Sample Context\"]";
pub const SPEECH_PROMPT_TEXTAREA: &str = "textarea[aria-label=\"Enter a prompt\"]";
pub const SPEECH_RUN_BUTTON: &str = "button.ctrl-enter-submits";
pub const SPEECH_TEMPERATURE_INPUT: &str = "input.slider-number-input[role=\"spinbutton\"]";
pub const SPEECH_DOWNLOAD_BUTTON: &str = "button.download-button[aria-label=\"Download\"]";
pub const SPEECH_ERROR_BANNER: &str =
    "[role=\"alert\"], mat-snack-bar-container, simple-snack-bar, .mdc-snackbar";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedSpeechScript {
    pub scene: String,
    pub sample_context: String,
    pub transcript: String,
    pub audio_profiles: BTreeMap<String, String>,
}

/// Tách các section `# Scene`, `# Sample Context`, `# Audio Profile`, `# Transcript` bằng bộ quét dòng `O(n)`.
pub fn parse_speech_script(raw: &str) -> ParsedSpeechScript {
    let mut current: Option<&str> = None;
    let mut scene_lines = Vec::new();
    let mut context_lines = Vec::new();
    let mut transcript_lines = Vec::new();
    let mut profile_lines = Vec::new();
    let mut saw_heading = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        let heading = if trimmed.starts_with('#') {
            Some(trimmed.trim_start_matches('#').trim().to_ascii_lowercase())
        } else {
            None
        };
        if let Some(h) = heading {
            saw_heading = true;
            if h.contains("scene") {
                current = Some("scene");
            } else if h.contains("sample context") || h.contains("context") {
                current = Some("context");
            } else if h.contains("audio profile") || h.contains("profile") {
                current = Some("profile");
            } else if h.contains("transcript") || h.contains("script") {
                current = Some("transcript");
            } else {
                current = Some("other");
            }
            continue;
        }
        match current {
            Some("scene") => scene_lines.push(line),
            Some("context") => context_lines.push(line),
            Some("profile") => profile_lines.push(line),
            Some("transcript") => transcript_lines.push(line),
            _ => {}
        }
    }

    let mut audio_profiles = BTreeMap::new();
    for line in profile_lines {
        let clean = line.trim().trim_start_matches(['-', '*']).trim();
        if let Some((speaker, desc)) = clean.split_once(':') {
            let k = speaker.trim();
            let v = desc.trim();
            if !k.is_empty() && !v.is_empty() {
                audio_profiles.insert(k.to_string(), v.to_string());
            }
        }
    }

    let transcript = if saw_heading && !transcript_lines.is_empty() {
        transcript_lines.join("\n").trim().to_string()
    } else {
        raw.trim().to_string()
    };

    ParsedSpeechScript {
        scene: scene_lines.join("\n").trim().to_string(),
        sample_context: context_lines.join("\n").trim().to_string(),
        transcript,
        audio_profiles,
    }
}

fn decode_audio_data_url(data_url: &str) -> Result<(String, Vec<u8>), HubError> {
    let rest = data_url
        .strip_prefix("data:")
        .ok_or_else(|| HubError::Protocol {
            code: WebProtocolErrorCode::InvalidToolShape,
            message: "URL âm thanh không phải data URL".to_string(),
        })?;
    let (header, payload) = rest.split_once(',').ok_or_else(|| HubError::Protocol {
        code: WebProtocolErrorCode::InvalidToolShape,
        message: "Data URL âm thanh thiếu dấu phẩy".to_string(),
    })?;
    let mime = header.strip_suffix(";base64").unwrap_or(header).trim();
    let mime_type = if mime.is_empty() {
        "audio/wav".to_string()
    } else {
        mime.to_string()
    };
    let bytes = BASE64_STANDARD
        .decode(payload.trim())
        .map_err(|e| HubError::Protocol {
            code: WebProtocolErrorCode::InvalidToolShape,
            message: format!("Base64 audio không hợp lệ: {e}"),
        })?;
    Ok((mime_type, bytes))
}

pub async fn run_ai_studio_speech(
    adapter: &AiStudioAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: SpeechTurnInput,
) -> Result<SpeechTurnOutput, HubError> {
    if input.text.trim().is_empty() {
        return Err(HubError::InvalidRequest(
            "Nội dung văn bản TTS không được để trống.".to_string(),
        ));
    }
    let _permit = adapter
        .speech_pool()
        .acquire()
        .await
        .map_err(|e| HubError::Internal(format!("Không thể cấp slot TTS: {e}")))?;

    let (session, _) = adapter.get_or_connect_session(surface).await?;
    let speech_url = adapter
        .config()
        .custom_base_url
        .as_deref()
        .map(|b| format!("{}/generate-speech", b.trim_end_matches('/')))
        .unwrap_or_else(|| AI_STUDIO_SPEECH_URL.to_string());

    let cur_url: String = session
        .eval_json("location.href", Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if !cur_url.contains("generate-speech") {
        session
            .navigate(&speech_url, Duration::from_secs(25))
            .await?;
    }

    wait_for_selector(
        &session,
        SPEECH_PROMPT_TEXTAREA,
        Duration::from_secs(15),
        "khung nhập TTS AI Studio",
    )
    .await?;

    let parsed = parse_speech_script(&input.text);
    let fill_js = format!(
        r#"(() => {{
            const setVal = (sel, val) => {{
                const el = document.querySelector(sel);
                if (!el || !val) return;
                const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
                if (setter) setter.call(el, val); else el.value = val;
                el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            }};
            setVal({}, {});
            setVal({}, {});
            setVal({}, {});
            const tempVal = {};
            if (tempVal !== null) {{
                const tempEl = document.querySelector({});
                if (tempEl) {{
                    tempEl.value = String(tempVal);
                    tempEl.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    tempEl.dispatchEvent(new Event('change', {{ bubbles: true }}));
                }}
            }}
            const runBtn = document.querySelector({});
            if (runBtn) {{ runBtn.click(); return true; }}
            return false;
        }})()"#,
        serde_json::to_string(SPEECH_SCENE_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(&parsed.scene).unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(SPEECH_SAMPLE_CONTEXT_TEXTAREA)
            .unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(&parsed.sample_context).unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(SPEECH_PROMPT_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(&parsed.transcript).unwrap_or_else(|_| "\"\"".to_string()),
        input
            .temperature
            .map(|t| t.to_string())
            .unwrap_or_else(|| "null".to_string()),
        serde_json::to_string(SPEECH_TEMPERATURE_INPUT).unwrap_or_else(|_| "\"\"".to_string()),
        serde_json::to_string(SPEECH_RUN_BUTTON).unwrap_or_else(|_| "\"\"".to_string()),
    );
    session.eval_value(&fill_js, Duration::from_secs(5)).await?;

    let err_sel_json =
        serde_json::to_string(SPEECH_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let hard_timeout = Duration::from_millis(adapter.config().hard_timeout_ms.min(180_000));
    let started = Instant::now();

    let data_url = loop {
        if started.elapsed() >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Hết thời gian chờ AI Studio tổng hợp giọng nói.".to_string(),
            });
        }
        let poll_js = format!(
            r#"(async () => {{
                const audio = document.querySelector('audio[src], audio source[src]');
                if (audio) {{
                    const src = audio.currentSrc || audio.getAttribute('src') || '';
                    if (src.startsWith('data:')) return {{ state: 'ready', dataUrl: src }};
                    if (src.startsWith('blob:') || src.startsWith('http')) {{
                        try {{
                            const r = await fetch(src);
                            if (r.ok) {{
                                const b = await r.blob();
                                const d = await new Promise((res, rej) => {{
                                    const fr = new FileReader();
                                    fr.onloadend = () => res(String(fr.result || ''));
                                    fr.onerror = () => rej(new Error('read fail'));
                                    fr.readAsDataURL(b);
                                }});
                                if (d.startsWith('data:')) return {{ state: 'ready', dataUrl: d }};
                            }}
                        }} catch (_) {{}}
                    }}
                }}
                const errEl = document.querySelector({err_sel_json});
                const errText = errEl ? (errEl.innerText || errEl.textContent || '').trim() : '';
                if (errText && /quota|rate limit|failed|permission|unauthenticated|forbidden/i.test(errText)) {{
                    return {{ state: 'error', message: errText }};
                }}
                return {{ state: 'waiting' }};
            }})()"#
        );
        let val = session
            .eval_value(&poll_js, Duration::from_secs(10))
            .await
            .unwrap_or(serde_json::Value::Null);
        match val.get("state").and_then(|v| v.as_str()) {
            Some("ready") => {
                let d = val
                    .get("dataUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !d.is_empty() {
                    break d;
                }
            }
            Some("error") => {
                let msg = val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("AI Studio TTS error");
                let lower = msg.to_ascii_lowercase();
                if lower.contains("quota") || lower.contains("rate limit") {
                    return Err(HubError::QuotaExhausted {
                        provider: ProviderId::AiStudio,
                        profile_id: surface.profile_id.clone(),
                        reset_at: None,
                        message: msg.to_string(),
                    });
                }
                return Err(HubError::Upstream(msg.to_string()));
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };

    let (mime_type, audio_bytes) = decode_audio_data_url(&data_url)?;
    Ok(SpeechTurnOutput {
        mime_type,
        audio_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_structured_speech_script_markdown() {
        let raw = "# Scene\nStudio ấm áp\n# Sample Context\nPodcast công nghệ\n# Audio Profile\n- Host: Giọng vui tươi\n# Transcript\nXin chào các bạn!";
        let parsed = parse_speech_script(raw);
        assert_eq!(parsed.scene, "Studio ấm áp");
        assert_eq!(parsed.sample_context, "Podcast công nghệ");
        assert_eq!(
            parsed.audio_profiles.get("Host").map(String::as_str),
            Some("Giọng vui tươi")
        );
        assert_eq!(parsed.transcript, "Xin chào các bạn!");
    }

    #[test]
    fn parses_plain_text_as_transcript() {
        let parsed = parse_speech_script("Đọc câu này thôi.");
        assert_eq!(parsed.transcript, "Đọc câu này thôi.");
        assert!(parsed.scene.is_empty());
    }
}
