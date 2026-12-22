//! Bộ parser kịch bản TTS đa nhân vật và điều khiển Speech Generation trên Google AI Studio.

use crate::{
    encode_url_query_value, extract_url_query_param, normalize_ai_studio_model_id,
    wait_for_selector, AiStudioAdapter,
};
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

pub const AI_STUDIO_DEFAULT_VOICES: &[&str] = &["Puck", "Kore", "Zephyr", "Charon", "Aoede"];

pub const SPEECH_VOICE_PICKER_TRIGGER: &str = concat!(
    "ms-voice-settings button.active-voice-card-trigger, ",
    ".active-voice-card-trigger, ",
    "button[aria-label=\"Open voice settings\"], ",
    "button[aria-label*=\"Voice\" i], ",
    "button[data-test-id*=\"voice-picker\" i], ",
    "mat-select[aria-label*=\"Voice\" i]"
);
pub const SPEECH_VOICE_OPTION: &str = concat!(
    "mat-dialog-container button, ",
    "ms-speaker-settings-panel button, ",
    "[aria-label=\"Available voices\"] button, ",
    "[role=\"option\"], [role=\"menuitem\"], mat-option, button.voice-option"
);
pub const SPEECH_VOICE_SEARCH_INPUT: &str =
    "input[aria-label=\"Search voices\"], .voice-search-input input";
pub const SPEECH_CLOSE_DRAWER_BUTTON: &str = concat!(
    "button[aria-label=\"Close panel\"], ",
    "button[data-test-close-button], ",
    "button[mat-dialog-close]"
);
pub const SPEECH_PAUSE_BUTTON: &str = concat!(
    "button[aria-label=\"Pause\"]:not(.ctrl-enter-submits), ",
    "button[aria-label*=\"Pause\" i]:not(.ctrl-enter-submits), ",
    "button[mattooltip=\"Pause\"]:not(.ctrl-enter-submits)"
);

/// Dựng URL `/generate-speech?model=<model>` cho Google AI Studio TTS.
pub fn build_ai_studio_speech_url(base_url: &str, model_slug: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let clean_model = normalize_ai_studio_model_id(model_slug)
        .unwrap_or_else(|| AI_STUDIO_DEFAULT_TTS_MODEL.to_string());
    format!(
        "{base}/generate-speech?model={}",
        encode_url_query_value(&clean_model)
    )
}

/// Ánh xạ alias nhân vật sang tên giọng đọc trên AI Studio Voice Picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceBinding {
    pub speaker: String,
    pub canonical_alias: String,
    pub voice_name: String,
}

fn canonicalize_speaker_alias(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Chuẩn hóa danh sách binding giọng đọc cho kịch bản đa nhân vật (không phân biệt hoa/thường/khoảng trắng).
pub fn resolve_speaker_voice_bindings(
    script: &ParsedSpeechScript,
    explicit_voices: &BTreeMap<String, String>,
) -> Vec<VoiceBinding> {
    let mut normalized_explicit = BTreeMap::new();
    for (k, v) in explicit_voices {
        let key = canonicalize_speaker_alias(k);
        let val = v.trim();
        if !key.is_empty() && !val.is_empty() {
            normalized_explicit.insert(key, val.to_string());
        }
    }

    let mut out = Vec::new();
    for (idx, speaker) in script.audio_profiles.keys().enumerate() {
        let canonical_alias = canonicalize_speaker_alias(speaker);
        let voice_name = normalized_explicit
            .get(&canonical_alias)
            .cloned()
            .unwrap_or_else(|| {
                AI_STUDIO_DEFAULT_VOICES[idx % AI_STUDIO_DEFAULT_VOICES.len()].to_string()
            });
        out.push(VoiceBinding {
            speaker: speaker.clone(),
            canonical_alias,
            voice_name,
        });
    }
    out
}

/// Mở drawer chọn giọng nói và chọn `voice_name` cho nhân vật thứ `speaker_index`.
pub async fn select_voice_in_picker_drawer(
    session: &hub_cdp::CdpPageSession,
    speaker_index: usize,
    voice_name: &str,
) -> bool {
    let trig_json =
        serde_json::to_string(SPEECH_VOICE_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let opt_json =
        serde_json::to_string(SPEECH_VOICE_OPTION).unwrap_or_else(|_| "\"\"".to_string());
    let search_json =
        serde_json::to_string(SPEECH_VOICE_SEARCH_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let close_json =
        serde_json::to_string(SPEECH_CLOSE_DRAWER_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let voice_trimmed = voice_name.trim();
    if voice_trimmed.is_empty() {
        return false;
    }
    let voice_json = serde_json::to_string(voice_trimmed).unwrap_or_else(|_| "\"\"".to_string());
    let opened: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const triggers = Array.from(document.querySelectorAll({trig_json}))
                        .filter(el => {{ const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }});
                    const el = triggers[{speaker_index}] || triggers[0];
                    if (!el) return false;
                    el.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !opened {
        return false;
    }
    tokio::time::sleep(Duration::from_millis(350)).await;

    let try_pick_js = format!(
        r#"(() => {{
            const want = {voice_json}.toLowerCase();
            const opts = Array.from(document.querySelectorAll({opt_json}));
            const hit = opts.find(o => {{
                const r = o.getBoundingClientRect();
                if (r.width <= 0 || r.height <= 0) return false;
                const txt = (o.innerText || o.textContent || '').trim();
                const lines = txt.split(/\r?\n/).map(s => s.trim().toLowerCase()).filter(Boolean);
                return lines.includes(want) || txt.toLowerCase().startsWith(want);
            }}) || opts.find(o => {{
                const r = o.getBoundingClientRect();
                return r.width > 0 && r.height > 0 && (o.innerText || o.textContent || '').toLowerCase().includes(want);
            }});
            if (!hit) return false;
            hit.click();
            return true;
        }})()"#
    );

    let mut picked: bool = session
        .eval_value(&try_pick_js, Duration::from_secs(2))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if !picked {
        let searched: bool = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const input = document.querySelector({search_json});
                        if (!input) return false;
                        input.focus();
                        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
                        if (setter) setter.call(input, {voice_json}); else input.value = {voice_json};
                        input.dispatchEvent(new Event('input', {{ bubbles: true }}));
                        input.dispatchEvent(new Event('change', {{ bubbles: true }}));
                        return true;
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if searched {
            tokio::time::sleep(Duration::from_millis(450)).await;
            picked = session
                .eval_value(&try_pick_js, Duration::from_secs(2))
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        }
    }

    tokio::time::sleep(Duration::from_millis(200)).await;
    let closed_btn: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const btn = document.querySelector({close_json});
                    if (!btn) return false;
                    const r = btn.getBoundingClientRect();
                    if (r.width <= 0 || r.height <= 0) return false;
                    btn.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !closed_btn {
        let _ = session
            .dispatch_key_event(
                "keyDown",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_secs(1),
            )
            .await;
        let _ = session
            .dispatch_key_event(
                "keyUp",
                "Escape",
                "Escape",
                Some(27),
                None,
                Duration::from_secs(1),
            )
            .await;
    }
    picked
}

async fn prepare_speech_editor(
    session: &hub_cdp::CdpPageSession,
    profile_id: &str,
) -> Result<(), HubError> {
    let prompt_json =
        serde_json::to_string(SPEECH_PROMPT_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut clicked_preset = false;
    let mut clicked_text_toggle = false;

    while Instant::now() < deadline {
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt AI Studio TTS đã bị đóng giữa chừng.".to_string(),
            ));
        }
        let step_js = format!(
            r#"(() => {{
                const href = location.href || '';
                if (href.includes('accounts.google.com')) return 'auth';
                const isVis = (el) => {{
                    if (!el) return false;
                    const r = el.getBoundingClientRect();
                    return r.width > 0 && r.height > 0;
                }};
                // Đóng dialog chào mừng nếu che màn hình.
                const dismissBtns = Array.from(document.querySelectorAll('mat-dialog-container button, [role="dialog"] button'));
                for (const b of dismissBtns) {{
                    const t = (b.innerText || b.getAttribute('aria-label') || '').trim().toLowerCase();
                    if (/^(got it|close|dismiss|ok|continue|skip|bỏ qua|đóng)$/.test(t) && isVis(b)) {{
                        b.click();
                    }}
                }}
                const promptEl = document.querySelector({prompt_json});
                if (promptEl && isVis(promptEl)) return 'prompt_ready';

                // Kiểm tra toggle TEXT mode.
                const toggles = Array.from(document.querySelectorAll('button.toggle-button, button[role="radio"]'));
                const textToggle = toggles.find(el => {{
                    const dv = (el.getAttribute('data-value') || '').trim().toUpperCase();
                    const txt = (el.innerText || el.textContent || '').trim().toLowerCase();
                    return (dv === 'TEXT' || txt === 'text' || txt === 'script' || txt === 'text input') && isVis(el);
                }});
                if (textToggle) {{
                    const pressed = textToggle.getAttribute('aria-pressed');
                    const checked = textToggle.getAttribute('aria-checked');
                    if (pressed !== 'true' && checked !== 'true') {{
                        textToggle.click();
                        return 'clicked_text_toggle';
                    }}
                    return 'text_toggle_active';
                }}

                // Nếu còn ở màn landing chọn preset của /generate-speech, click mở 1 preset editor.
                const buttons = Array.from(document.querySelectorAll('button, [role="button"], a'));
                const preset = buttons.find(el => {{
                    if (!isVis(el)) return false;
                    const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().toLowerCase();
                    return txt.includes('the energetic co-host')
                        || txt.includes('single-speaker audio')
                        || txt.includes('multi-speaker audio')
                        || txt.includes('create speech')
                        || txt.includes('try it');
                }});
                if (preset) {{
                    preset.click();
                    return 'clicked_preset';
                }}
                return 'waiting';
            }})()"#
        );
        let state = session
            .eval_value(&step_js, Duration::from_secs(3))
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();

        match state.as_str() {
            "auth" => {
                return Err(HubError::AuthRequired {
                    provider: ProviderId::AiStudio,
                    profile_id: profile_id.to_string(),
                    message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
                });
            }
            "prompt_ready" => return Ok(()),
            "clicked_text_toggle" => {
                clicked_text_toggle = true;
                tokio::time::sleep(Duration::from_millis(450)).await;
            }
            "clicked_preset" => {
                clicked_preset = true;
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
            _ => {
                let wait_ms = if clicked_preset || clicked_text_toggle {
                    250
                } else {
                    200
                };
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            }
        }
    }

    wait_for_selector(
        session,
        SPEECH_PROMPT_TEXTAREA,
        Duration::from_secs(10),
        "khung nhập TTS AI Studio",
    )
    .await
}

async fn pause_generated_audio_playback(session: &hub_cdp::CdpPageSession) {
    let pause_json =
        serde_json::to_string(SPEECH_PAUSE_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const pauseBtn = document.querySelector({pause_json});
            if (pauseBtn) {{
                const r = pauseBtn.getBoundingClientRect();
                if (r.width > 0 && r.height > 0) pauseBtn.click();
            }}
            for (const a of document.querySelectorAll('audio')) {{
                try {{ if (!a.paused) a.pause(); }} catch {{}}
            }}
            window.__codexSpeechAutoPauseUntil = Date.now() + 2000;
            if (!window.__codexSpeechGuardBound) {{
                window.__codexSpeechGuardBound = true;
                const cancel = () => {{ window.__codexSpeechAutoPauseUntil = 0; }};
                document.addEventListener('pointerdown', cancel, {{ capture: true, passive: true }});
                document.addEventListener('keydown', cancel, {{ capture: true, passive: true }});
                document.addEventListener('play', (evt) => {{
                    const t = evt.target;
                    if (t instanceof HTMLAudioElement && window.__codexSpeechAutoPauseUntil && Date.now() <= window.__codexSpeechAutoPauseUntil) {{
                        try {{ t.pause(); }} catch {{}}
                    }}
                }}, true);
            }}
            return true;
        }})()"#
    );
    let _ = session.eval_value(&js, Duration::from_secs(2)).await;
}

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
    let base_url = adapter
        .config()
        .custom_base_url
        .as_deref()
        .unwrap_or(crate::AI_STUDIO_ORIGIN);
    let wanted_model = normalize_ai_studio_model_id(&input.model_slug)
        .unwrap_or_else(|| AI_STUDIO_DEFAULT_TTS_MODEL.to_string());
    let speech_url = build_ai_studio_speech_url(base_url, &wanted_model);

    let cur_url: String = session
        .eval_json("location.href", Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if cur_url.contains("accounts.google.com") {
        return Err(HubError::AuthRequired {
            provider: ProviderId::AiStudio,
            profile_id: surface.profile_id.clone(),
            message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
        });
    }
    let cur_model = extract_url_query_param(&cur_url, "model").unwrap_or_default();
    if !cur_url.contains("/generate-speech") || !cur_model.eq_ignore_ascii_case(&wanted_model) {
        session
            .navigate(&speech_url, Duration::from_secs(25))
            .await?;
        let post_url: String = session
            .eval_json("location.href", Duration::from_secs(3))
            .await
            .unwrap_or_default();
        if post_url.contains("accounts.google.com") {
            return Err(HubError::AuthRequired {
                provider: ProviderId::AiStudio,
                profile_id: surface.profile_id.clone(),
                message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
            });
        }
    }

    prepare_speech_editor(&session, &surface.profile_id).await?;

    let baseline_audio_src: String = session
        .eval_json(
            "(() => document.querySelector('audio')?.getAttribute('src') || document.querySelector('audio source')?.getAttribute('src') || '')()",
            Duration::from_secs(2),
        )
        .await
        .unwrap_or_default();
    let baseline_json =
        serde_json::to_string(&baseline_audio_src).unwrap_or_else(|_| "\"\"".to_string());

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
            return true;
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
    );
    session.eval_value(&fill_js, Duration::from_secs(5)).await?;

    tokio::time::sleep(Duration::from_millis(350)).await;
    if !input.speakers.is_empty() {
        let mut explicit = BTreeMap::new();
        for sp in &input.speakers {
            explicit.insert(sp.speaker.clone(), sp.voice_name.clone());
        }
        let bindings = resolve_speaker_voice_bindings(&parsed, &explicit);
        if bindings.is_empty() {
            for (idx, sp) in input.speakers.iter().enumerate() {
                let _ = select_voice_in_picker_drawer(&session, idx, &sp.voice_name).await;
            }
        } else {
            for (idx, b) in bindings.iter().enumerate() {
                let _ = select_voice_in_picker_drawer(&session, idx, &b.voice_name).await;
            }
        }
    } else if let Some(voice) = input.voice.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = select_voice_in_picker_drawer(&session, 0, voice).await;
    }

    let run_btn_json =
        serde_json::to_string(SPEECH_RUN_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let clicked_run: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const runBtn = document.querySelector({run_btn_json});
                    if (runBtn && !runBtn.disabled) {{ runBtn.click(); return true; }}
                    return false;
                }})()"#
            ),
            Duration::from_secs(5),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !clicked_run {
        return Err(HubError::Upstream(
            "Không bấm được nút Run trên AI Studio /generate-speech.".to_string(),
        ));
    }

    let err_sel_json =
        serde_json::to_string(SPEECH_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let hard_timeout = Duration::from_millis(adapter.config().hard_timeout_ms.min(180_000));
    let started = Instant::now();
    let mut consecutive_eval_errors = 0u32;
    let mut seen_generating = false;

    let (mime_type, audio_base64) = loop {
        if started.elapsed() >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: "Hết thời gian chờ AI Studio tổng hợp giọng nói.".to_string(),
            });
        }
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt AI Studio TTS đã bị đóng giữa chừng.".to_string(),
            ));
        }
        let poll_js = format!(
            r#"(async () => {{
                const runBtn = document.querySelector({run_btn_json});
                const runText = ((runBtn && (runBtn.innerText || runBtn.textContent)) || '').trim().toLowerCase();
                const isGenerating = runText.includes('stop') || runText.includes('cancel') || Boolean(runBtn && runBtn.disabled);

                const audio = document.querySelector('audio[src], audio source[src]');
                const src = audio ? (audio.currentSrc || audio.getAttribute('src') || '') : '';
                const hasNewAudio = Boolean(src) && src !== {baseline_json};
                if (hasNewAudio && !isGenerating) {{
                    if (src.startsWith('data:')) {{
                        return {{ state: 'ready_dataurl', dataUrl: src, isGenerating }};
                    }}
                    if (src.startsWith('blob:') || src.startsWith('http')) {{
                        try {{
                            const r = await fetch(src);
                            if (r.ok) {{
                                const mimeType = (r.headers.get('content-type') || 'audio/wav').split(';')[0].trim() || 'audio/wav';
                                const buf = await r.arrayBuffer();
                                const bytes = new Uint8Array(buf);
                                if (bytes.length > 0) {{
                                    let binary = '';
                                    const chunk = 0x8000;
                                    for (let i = 0; i < bytes.length; i += chunk) {{
                                        binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
                                    }}
                                    return {{ state: 'ready_b64', mimeType, audioBase64: btoa(binary), isGenerating }};
                                }}
                            }}
                        }} catch (_) {{}}
                    }}
                }}
                const errEls = Array.from(document.querySelectorAll({err_sel_json}));
                for (const errEl of errEls) {{
                    const errText = (errEl.innerText || errEl.textContent || '').replace(/\s+/g, ' ').trim();
                    if (errText && /quota|rate limit|failed to generate|permission denied|unauthenticated|forbidden/i.test(errText)) {{
                        return {{ state: 'error', message: errText.slice(0, 300), isGenerating }};
                    }}
                }}
                return {{ state: 'waiting', isGenerating }};
            }})()"#
        );
        let val = match session.eval_value(&poll_js, Duration::from_secs(12)).await {
            Ok(v) => {
                consecutive_eval_errors = 0;
                v
            }
            Err(err) => {
                if session.is_closed() {
                    return Err(HubError::Upstream(
                        "Cửa sổ/phiên trình duyệt AI Studio TTS đã bị đóng giữa chừng.".to_string(),
                    ));
                }
                consecutive_eval_errors += 1;
                if consecutive_eval_errors >= 3 {
                    return Err(err);
                }
                serde_json::Value::Null
            }
        };
        if val
            .get("isGenerating")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            seen_generating = true;
        }
        match val.get("state").and_then(|v| v.as_str()) {
            Some("ready_b64") => {
                let mime = val
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .unwrap_or("audio/wav")
                    .to_string();
                let b64 = val
                    .get("audioBase64")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !b64.is_empty()
                    && (seen_generating
                        || !baseline_audio_src.is_empty()
                        || started.elapsed() >= Duration::from_millis(800))
                {
                    break (mime, b64);
                }
            }
            Some("ready_dataurl") => {
                let d = val
                    .get("dataUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !d.is_empty() {
                    let (mime, bytes) = decode_audio_data_url(&d)?;
                    pause_generated_audio_playback(&session).await;
                    return Ok(SpeechTurnOutput {
                        mime_type: mime,
                        audio_bytes: bytes,
                    });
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

    pause_generated_audio_playback(&session).await;
    let audio_bytes =
        BASE64_STANDARD
            .decode(audio_base64.trim())
            .map_err(|e| HubError::Protocol {
                code: WebProtocolErrorCode::InvalidToolShape,
                message: format!("Base64 audio không hợp lệ: {e}"),
            })?;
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

    #[test]
    fn resolves_multi_speaker_voice_aliases() {
        let raw =
            "# Audio Profile\n- Host A: Trầm ấm\n- Guest B: Sôi nổi\n# Transcript\nHost A: Hi";
        let script = parse_speech_script(raw);
        let mut explicit = BTreeMap::new();
        explicit.insert("  host   a ".to_string(), "Fenrir".to_string());
        let bindings = resolve_speaker_voice_bindings(&script, &explicit);
        assert_eq!(bindings.len(), 2);
        let host = bindings
            .iter()
            .find(|b| b.canonical_alias == "host a")
            .expect("host a");
        let guest = bindings
            .iter()
            .find(|b| b.canonical_alias == "guest b")
            .expect("guest b");
        assert_eq!(host.voice_name, "Fenrir");
        assert_eq!(guest.voice_name, AI_STUDIO_DEFAULT_VOICES[0]);
    }

    #[test]
    fn builds_speech_url_with_default_and_custom_model() {
        assert_eq!(
            build_ai_studio_speech_url("https://aistudio.google.com/", "auto"),
            "https://aistudio.google.com/generate-speech?model=gemini-2.5-pro-preview-tts"
        );
        assert_eq!(
            build_ai_studio_speech_url(
                "https://aistudio.google.com",
                "ai-studio/gemini-2.5-flash-preview-tts"
            ),
            "https://aistudio.google.com/generate-speech?model=gemini-2.5-flash-preview-tts"
        );
    }
}
