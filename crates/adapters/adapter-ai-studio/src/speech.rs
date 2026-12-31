//! Bộ parser kịch bản TTS đa nhân vật và điều khiển Speech Generation trên Google AI Studio.

use crate::{
    encode_url_query_value, extract_url_query_param, normalize_ai_studio_model_id,
    wait_for_selector, AiStudioAdapter,
};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use hub_cdp::HumanInteractionDriver;
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, SpeechSpeakerConfig, SpeechTurnInput,
    SpeechTurnOutput, TurnExecutionPhase, TurnPhaseSink, WebProtocolErrorCode,
};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const AI_STUDIO_SPEECH_URL: &str = "https://aistudio.google.com/generate-speech";
pub const AI_STUDIO_DEFAULT_TTS_MODEL: &str = "gemini-2.5-pro-preview-tts";

pub const SPEECH_TEXT_MODE_TOGGLE: &str =
    "button.toggle-button[data-value=\"TEXT\"], button[role=\"radio\"][data-value=\"TEXT\"]";
pub const SPEECH_SCENE_TEXTAREA: &str = "textarea[aria-label=\"Scene\"]";
pub const SPEECH_SAMPLE_CONTEXT_TEXTAREA: &str = "textarea[aria-label=\"Sample Context\"]";
pub const SPEECH_PROMPT_TEXTAREA: &str = "textarea[aria-label=\"Enter a prompt\"]";
pub const SPEECH_RUN_BUTTON: &str = "button.ctrl-enter-submits";
pub const SPEECH_TEMPERATURE_INPUT: &str = "input.slider-number-input[role=\"spinbutton\"]";
pub const SPEECH_DOWNLOAD_BUTTON: &str = "button.download-button[aria-label=\"Download\"]";
pub const SPEECH_ERROR_BANNER: &str = concat!(
    "[role=\"alert\"], [role=\"status\"], [aria-live=\"assertive\"], ",
    "mat-snack-bar-container, simple-snack-bar, .mdc-snackbar, ",
    ".error-message, ms-error, [class*=\"error-message\" i], ",
    "[class*=\"error-banner\" i], [class*=\"toast\" i], [class*=\"snackbar\" i]"
);

pub const SPEECH_VOICE_SETTINGS_CARD: &str = "ms-voice-settings";
pub const SPEECH_VOICE_CARD_FALLBACK: &str = ".active-voice-card";
pub const SPEECH_SPEAKER_ALIAS_INPUT: &str =
    "input[aria-label=\"Speaker name\"], input.speaker-alias-input";
pub const SPEECH_SPEAKER_ALIAS_TAG: &str = ".speaker-alias-tag";
pub const SPEECH_VOICE_PERSONA_TEXTAREA: &str = "textarea[aria-label*=\"voice persona\" i]";
pub const SPEECH_MODEL_SETTINGS_TOGGLE: &str =
    "button[aria-label=\"Expand or collapse Model settings\"]";
pub const SPEECH_RUN_SETTINGS_TOGGLE: &str = concat!(
    "button.runsettings-toggle-button, ",
    "button[aria-label=\"Toggle run settings panel\"], ",
    "button[aria-label=\"Toggle run settings\"], ",
    "button[aria-label=\"Open run settings panel\"], ",
    "button[aria-label=\"Open run settings\"], ",
    "button[aria-label=\"Run settings\"]"
);
pub const SPEECH_RUN_SETTINGS_CLOSE: &str = concat!(
    "ms-right-side-panel button[aria-label=\"Close run settings panel\"], ",
    "button[aria-label=\"Close run settings panel\"], ",
    "ms-right-side-panel button[aria-label=\"Close\"]"
);

const SPEECH_ERROR_PATTERN_JS: &str = concat!(
    "failed to generate content|failed to generate|http response at 400 or 500 level|",
    "http status code:\\s*(?:4\\d\\d|5\\d\\d)|permission denied|quota exceeded|",
    "daily limit|rate limit|service unavailable|service is unavailable|",
    "model isn['’]t available|model is not available|model unavailable|",
    "invalid argument|internal error|something went wrong|unauthenticated|forbidden|",
    "an error occurred|unable to generate|try again|safety|blocked|connection interrupted"
);

const MAX_TRANSIENT_SPEECH_RETRIES: u8 = 1;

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
pub const SPEECH_AVAILABLE_VOICES_REGION: &str =
    "mat-dialog-container, ms-speaker-settings-panel, [aria-label=\"Available voices\"]";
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
    driver: &HumanInteractionDriver,
    profile_id: &str,
    cold_load: bool,
) -> Result<(), HubError> {
    let prompt_json =
        serde_json::to_string(SPEECH_PROMPT_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut clicked_preset = false;
    let mut clicked_text_toggle = false;
    let mut confirmed_cold_prompt = false;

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
                if (document.readyState === 'loading') return 'loading';
                const isVis = (el) => {{
                    if (!el) return false;
                    const r = el.getBoundingClientRect();
                    return r.width > 0 && r.height > 0;
                }};
                // Đóng dialog chào mừng nếu che màn hình.
                const dismissSelectors = ['#g1-welcome-dialog', 'ms-g1-welcome-dialog', 'ms-tos-disclaimer'];
                for (const sel of dismissSelectors) {{
                    const raw = document.querySelector(sel);
                    if (!raw) continue;
                    const container = raw.closest('mat-dialog-container') || raw;
                    if (!isVis(container)) continue;
                    const btn = container.querySelector('[mat-dialog-actions] button.ms-button-primary:not([disabled]):not([aria-disabled="true"])')
                        || container.querySelector('button.ms-button-primary:not([disabled]):not([aria-disabled="true"])')
                        || container.querySelector('[mat-dialog-actions] button:not([disabled]):not([aria-disabled="true"])')
                        || container.querySelector('button[aria-label="Close dialog"]:not([disabled]):not([aria-disabled="true"])');
                    if (btn) btn.click();
                }}
                const dismissBtns = Array.from(document.querySelectorAll('mat-dialog-container button, [role="dialog"] button'));
                for (const b of dismissBtns) {{
                    const t = (b.innerText || b.getAttribute('aria-label') || '').trim().toLowerCase();
                    if (/^(got it|close|dismiss|ok|continue|skip|bỏ qua|đóng)$/.test(t) && isVis(b)) {{
                        b.click();
                    }}
                }}

                // Ưu tiên kiểm tra toggle TEXT mode TRƯỚC khi chốt prompt_ready (tránh Angular đang chuyển view).
                for (const prev of document.querySelectorAll('[data-codex-text-toggle="1"]')) {{
                    prev.removeAttribute('data-codex-text-toggle');
                }}
                const toggles = Array.from(document.querySelectorAll('button.toggle-button, button[role="radio"]'));
                const textToggle = toggles.find(el => {{
                    const dv = (el.getAttribute('data-value') || '').trim().toUpperCase();
                    const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().toLowerCase();
                    return (dv === 'TEXT' || txt === 'text' || txt === 'script' || txt === 'text input' || txt === 'raw structure') && isVis(el);
                }});
                if (textToggle) {{
                    const pressed = textToggle.getAttribute('aria-pressed');
                    const checked = textToggle.getAttribute('aria-checked');
                    if (pressed !== 'true' && checked !== 'true') {{
                        textToggle.setAttribute('data-codex-text-toggle', '1');
                        return 'need_text_toggle';
                    }}
                }}

                const promptEl = document.querySelector({prompt_json});
                if (promptEl && isVis(promptEl)) return 'prompt_ready';
                if (textToggle) return 'text_toggle_active';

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
            "prompt_ready" => {
                if cold_load && !confirmed_cold_prompt {
                    // Chờ Angular hoàn tất hydration rồi xác nhận lại 1 lần nữa trước khi chốt sẵn sàng.
                    confirmed_cold_prompt = true;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    continue;
                }
                return Ok(());
            }
            "need_text_toggle" => {
                clicked_text_toggle = true;
                confirmed_cold_prompt = false;
                if driver
                    .click_selector(
                        session,
                        "[data-codex-text-toggle=\"1\"]",
                        Duration::from_secs(3),
                    )
                    .await
                    .is_err()
                {
                    let _ = session
                        .eval_value(
                            r#"(() => {
                                const btn = document.querySelector('[data-codex-text-toggle="1"]');
                                if (!btn) return false;
                                btn.click();
                                return true;
                            })()"#,
                            Duration::from_secs(2),
                        )
                        .await;
                }
                let _ = session
                    .eval_value(
                        r#"(() => {
                            for (const el of document.querySelectorAll('[data-codex-text-toggle="1"]')) {
                                el.removeAttribute('data-codex-text-toggle');
                            }
                            return true;
                        })()"#,
                        Duration::from_secs(1),
                    )
                    .await;
                tokio::time::sleep(Duration::from_millis(450)).await;
            }
            "clicked_preset" => {
                clicked_preset = true;
                confirmed_cold_prompt = false;
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
            _ => {
                confirmed_cold_prompt = false;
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
    pub director_notes: BTreeMap<String, String>,
}

fn parse_per_speaker_entries(lines: &[&str]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Ưu tiên định dạng chuẩn `For <speaker>: <desc>` từ Daily Podcast Studio / codex-chatgpt-web.
        let body = if trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("for ") {
            trimmed[4..].trim()
        } else {
            trimmed.trim_start_matches(['-', '*']).trim()
        };
        if let Some((speaker, desc)) = body.split_once(':') {
            let k = speaker.trim();
            let v = desc.trim();
            if !k.is_empty() && !v.is_empty() {
                out.insert(k.to_string(), v.to_string());
            }
        }
    }
    out
}

/// Tách các section `# Scene`, `# Sample Context`, `# Audio Profile`, `# Director's note`, `# Transcript`
/// khớp 100% `parseGeminiSpeechScript` của `codex-chatgpt-web` bằng bộ quét dòng `O(n)`.
pub fn parse_speech_script(raw: &str) -> ParsedSpeechScript {
    let mut current: Option<&str> = None;
    let mut scene_lines = Vec::new();
    let mut context_lines = Vec::new();
    let mut transcript_lines = Vec::new();
    let mut profile_lines = Vec::new();
    let mut director_lines = Vec::new();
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
            if h.starts_with("scene") || h.contains("scene") {
                current = Some("scene");
            } else if h.contains("sample context") || h.contains("context") {
                current = Some("context");
            } else if h.contains("audio profile") || h.contains("profile") {
                current = Some("profile");
            } else if h.contains("director's note")
                || h.contains("directors note")
                || h.contains("director’s note")
            {
                current = Some("director");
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
            Some("director") => director_lines.push(line),
            Some("transcript") => transcript_lines.push(line),
            _ => {}
        }
    }

    let audio_profiles = parse_per_speaker_entries(&profile_lines);
    let director_notes = parse_per_speaker_entries(&director_lines);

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
        director_notes,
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

/// Sắp xếp danh sách speaker theo thứ tự xuất hiện lần đầu trong transcript (`<speaker>:`)
/// bằng bộ quét dòng `O(n)` (không dùng regex lookaround/backreference).
pub fn order_speakers_by_transcript(
    speakers: &[SpeechSpeakerConfig],
    transcript: &str,
) -> Vec<SpeechSpeakerConfig> {
    let find_first_pos = |speaker_name: &str| -> usize {
        let needle = speaker_name.trim().to_lowercase();
        if needle.is_empty() {
            return usize::MAX;
        }
        let mut offset = 0usize;
        for line in transcript.split('\n') {
            let trimmed_start = line.trim_start();
            let trimmed_lower = trimmed_start.to_lowercase();
            if trimmed_lower.starts_with(&needle) {
                let after = trimmed_start.chars().skip(needle.chars().count());
                let after_str: String = after.collect();
                if after_str.trim_start().starts_with(':') {
                    return offset;
                }
            }
            offset = offset.saturating_add(line.len()).saturating_add(1);
        }
        usize::MAX
    };

    let mut indexed: Vec<(usize, usize, SpeechSpeakerConfig)> = speakers
        .iter()
        .cloned()
        .enumerate()
        .map(|(orig_idx, sp)| (find_first_pos(&sp.speaker), orig_idx, sp))
        .collect();
    indexed.sort_by_key(|(pos, orig_idx, _)| (*pos, *orig_idx));
    indexed.into_iter().map(|(_, _, sp)| sp).collect()
}

/// Nhận diện lỗi tạm thời trên AI Studio `/generate-speech` (BotGuard/WAA 403 hoặc `Failed to generate content`)
/// có thể tự phục hồi bằng reload + retry 1 lần, loại trừ quota/auth/model unavailable/invalid argument.
pub fn is_transient_ai_studio_speech_error(err: &HubError) -> bool {
    if matches!(
        err,
        HubError::AuthRequired { .. } | HubError::QuotaExhausted { .. }
    ) {
        return false;
    }
    let msg = err.to_string().to_ascii_lowercase();
    if msg.is_empty() || msg.contains("webview 60s limit") {
        return false;
    }
    if [
        "quota exceeded",
        "daily limit",
        "daily quota",
        "insufficient_quota",
        "rate limit",
        "exceeded your quota",
        "exceeded your current quota",
        "model isn't available",
        "model isn’t available",
        "model is not available",
        "model unavailable",
        "service is unavailable",
        "service unavailable",
        "invalid argument",
        "unauthenticated",
        "phiên đăng nhập",
        "chưa đăng nhập",
        "sign in",
        "signed out",
        "đã bị hủy",
        "aborted",
    ]
    .iter()
    .any(|s| msg.contains(s))
    {
        return false;
    }
    msg.contains("permission denied")
        || msg.contains("failed to generate content")
        || msg.contains("http status code: 403")
        || msg.contains("http status code:403")
        || msg.contains("connection interrupted")
        || msg.contains("[transient_stopped_without_audio]")
        || msg.contains("[transient_editor_not_ready]")
}

async fn ensure_run_settings_panel_open(session: &hub_cdp::CdpPageSession) -> bool {
    let card_json =
        serde_json::to_string(SPEECH_VOICE_SETTINGS_CARD).unwrap_or_else(|_| "\"\"".to_string());
    let fallback_json =
        serde_json::to_string(SPEECH_VOICE_CARD_FALLBACK).unwrap_or_else(|_| "\"\"".to_string());
    let temp_json =
        serde_json::to_string(SPEECH_TEMPERATURE_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let toggle_json =
        serde_json::to_string(SPEECH_RUN_SETTINGS_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());

    let already_open: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    return Array.from(document.querySelectorAll({card_json})).some(isVis)
                        || Array.from(document.querySelectorAll({fallback_json})).some(isVis);
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if already_open {
        return false;
    }

    let clicked: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const btn = Array.from(document.querySelectorAll({toggle_json})).find(isVis);
                    if (!btn) return false;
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
    if !clicked {
        return false;
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let ready: bool = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const isVis = (el) => {{
                            if (!el) return false;
                            const r = el.getBoundingClientRect();
                            return r.width > 0 && r.height > 0;
                        }};
                        return Array.from(document.querySelectorAll({card_json})).some(isVis)
                            || Array.from(document.querySelectorAll({fallback_json})).some(isVis)
                            || Array.from(document.querySelectorAll({temp_json})).some(isVis);
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    true
}

async fn close_run_settings_panel_if_opened(session: &hub_cdp::CdpPageSession, opened: bool) {
    if !opened {
        return;
    }
    let close_json =
        serde_json::to_string(SPEECH_RUN_SETTINGS_CLOSE).unwrap_or_else(|_| "\"\"".to_string());
    let toggle_json =
        serde_json::to_string(SPEECH_RUN_SETTINGS_TOGGLE).unwrap_or_else(|_| "\"\"".to_string());
    let closed: bool = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const btn = Array.from(document.querySelectorAll({close_json})).find(isVis)
                        || Array.from(document.querySelectorAll({toggle_json})).find(isVis);
                    if (!btn) return false;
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
    if !closed {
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
    tokio::time::sleep(Duration::from_millis(250)).await;
}

async fn dismiss_welcome_dialogs(session: &hub_cdp::CdpPageSession) {
    let js = r#"(() => {
        const selectors = [
            '#g1-welcome-dialog',
            'ms-g1-welcome-dialog',
            'ms-tos-disclaimer',
        ];
        const isVis = (el) => {
            if (!el) return false;
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0;
        };
        let clicked = false;
        for (const sel of selectors) {
            const raw = document.querySelector(sel);
            if (!raw) continue;
            const container = raw.closest('mat-dialog-container') || raw;
            if (!isVis(container)) continue;
            const btn = container.querySelector('[mat-dialog-actions] button.ms-button-primary:not([disabled]):not([aria-disabled="true"])')
                || container.querySelector('button.ms-button-primary:not([disabled]):not([aria-disabled="true"])')
                || container.querySelector('[mat-dialog-actions] button:not([disabled]):not([aria-disabled="true"])')
                || container.querySelector('button[aria-label="Close dialog"]:not([disabled]):not([aria-disabled="true"])');
            if (btn) {
                btn.click();
                clicked = true;
            }
        }
        return clicked;
    })()"#;
    for _ in 0..2 {
        let dismissed = session
            .eval_value(js, Duration::from_secs(2))
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !dismissed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
}

async fn wait_for_botguard_ready(
    session: &hub_cdp::CdpPageSession,
    min_page_age_ms: u64,
    max_wait_ms: u64,
) {
    let started = Instant::now();
    while (started.elapsed().as_millis() as u64) < max_wait_ms {
        let js = r#"(() => {
            const resources = performance.getEntriesByType('resource') || [];
            let waaReady = false;
            let bgScriptDone = false;
            for (const entry of resources) {
                const name = String(entry?.name || '');
                const end = entry?.responseEnd;
                const loaded = !Number.isFinite(end) || end > 0;
                if (!loaded) continue;
                if (/waa-pa\.clients6\.google\.com/i.test(name)) waaReady = true;
                if (/www\.google\.com\/js\/(?:bg|th)\/|google\.com\/js\/th/i.test(name)) bgScriptDone = true;
            }
            return { waaReady, bgScriptDone, pageAgeMs: performance.now() };
        })()"#;
        let val = session
            .eval_value(js, Duration::from_secs(2))
            .await
            .unwrap_or(serde_json::Value::Null);
        let waa_ready = val
            .get("waaReady")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let bg_done = val
            .get("bgScriptDone")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let age_ms = val.get("pageAgeMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if age_ms >= 4_000.0 && (waa_ready || bg_done || age_ms >= 6_000.0) {
            return;
        }
        if waa_ready && age_ms >= min_page_age_ms as f64 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(180)).await;
    }
}

async fn fill_field_natural(
    session: &hub_cdp::CdpPageSession,
    driver: &HumanInteractionDriver,
    selector: &str,
    value: &str,
    optional: bool,
) -> Result<bool, String> {
    let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".to_string());
    let val_json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    let check_js = format!(
        r#"(() => {{
            const el = document.querySelector({sel_json});
            if (!el) return 'missing';
            try {{ el.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
            const r = el.getBoundingClientRect();
            return (r.width > 0 && r.height > 0) ? 'visible' : 'hidden';
        }})()"#
    );

    let deadline = if optional {
        Instant::now()
    } else {
        Instant::now() + Duration::from_secs(5)
    };
    let mut last_probe;
    let mut found_visible = false;
    loop {
        match session.eval_value(&check_js, Duration::from_secs(2)).await {
            Ok(v) => {
                let s = v.as_str().unwrap_or("unknown");
                last_probe = s.to_string();
                if s == "visible" {
                    found_visible = true;
                    break;
                }
            }
            Err(err) => {
                last_probe = format!("eval_err:{err}");
            }
        }
        if optional || Instant::now() >= deadline {
            break;
        }
        dismiss_welcome_dialogs(session).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    if !found_visible {
        if optional {
            return Ok(false);
        }
        return Err(format!("field={selector} not ready ({last_probe})"));
    }

    // Tạo quỹ đạo chuột Bézier + click focus thật (`isTrusted: true`) trước khi nhập liệu.
    let _ = driver
        .click_selector(session, selector, Duration::from_secs(2))
        .await;
    driver.pause(180, 340).await;

    let mut filled_via_cdp = false;
    if !session.is_webview() {
        let _ = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const el = document.querySelector({sel_json});
                        if (el) el.focus();
                        return Boolean(el);
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await;
        if session
            .select_all_and_delete(Duration::from_secs(2))
            .await
            .is_ok()
        {
            let insert_ok = if value.is_empty() {
                true
            } else {
                session
                    .insert_text_raw(value, Duration::from_secs(6))
                    .await
                    .is_ok()
            };
            if insert_ok {
                let actual_len: usize = session
                    .eval_value(
                        &format!(
                            r#"(() => {{
                                const el = document.querySelector({sel_json});
                                return el ? String(el.value || '').length : -1;
                            }})()"#
                        ),
                        Duration::from_secs(2),
                    )
                    .await
                    .ok()
                    .and_then(|v| v.as_i64())
                    .filter(|&n| n >= 0)
                    .unwrap_or(usize::MAX as i64) as usize;
                let expected_len = value.chars().count();
                if actual_len == expected_len || actual_len == value.encode_utf16().count() {
                    filled_via_cdp = true;
                }
            }
        }
    }

    let ok = if filled_via_cdp {
        Ok(true)
    } else {
        let js = format!(
            r#"(() => {{
                const el = document.querySelector({sel_json});
                if (!el) return 'missing';
                try {{ el.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
                el.focus();
                try {{ el.click(); }} catch (_) {{}}
                const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
                if (setter) setter.call(el, {val_json}); else el.value = {val_json};
                el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                try {{
                    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: {val_json} }}));
                }} catch (_) {{}}
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                el.blur();
                return 'ok';
            }})()"#
        );
        match session.eval_value(&js, Duration::from_secs(4)).await {
            Ok(v) if v.as_str() == Some("ok") => Ok(true),
            Ok(v) => Err(format!("js_fallback={}", v.as_str().unwrap_or("unknown"))),
            Err(err) => Err(format!("js_fallback_err:{err}")),
        }
    };
    if matches!(ok, Ok(true)) {
        driver.pause(240, 420).await;
    }
    ok
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpeakerCardSnapshot {
    index: usize,
    alias: String,
    alias_lower: String,
    has_alias_input: bool,
    current_voice_lower: String,
}

async fn read_speaker_card_snapshots(
    session: &hub_cdp::CdpPageSession,
    card_selector: &str,
) -> Vec<SpeakerCardSnapshot> {
    let card_json = serde_json::to_string(card_selector).unwrap_or_else(|_| "\"\"".to_string());
    let input_json =
        serde_json::to_string(SPEECH_SPEAKER_ALIAS_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let tag_json =
        serde_json::to_string(SPEECH_SPEAKER_ALIAS_TAG).unwrap_or_else(|_| "\"\"".to_string());
    let trig_json =
        serde_json::to_string(SPEECH_VOICE_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => Array.from(document.querySelectorAll({card_json})).map((card, idx) => {{
            const inputEl = card.querySelector({input_json});
            const tagEl = card.querySelector({tag_json});
            const triggerEl = card.querySelector({trig_json});
            const cardText = (card.innerText || card.textContent || '').trim();
            const lines = cardText.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
            let alias = ((inputEl && inputEl.value) || (tagEl && tagEl.textContent) || '').trim();
            if (!alias) {{
                const m = lines.find(l => /^speaker\s*\d+$/i.test(l));
                if (m) alias = m;
            }}
            const voiceEl = card.querySelector('.voice-display-name, .voice-name, [class*="voice-name" i]');
            const rawTrig = ((voiceEl && voiceEl.textContent) || (triggerEl && (triggerEl.innerText || triggerEl.textContent)) || '').trim();
            const vLines = rawTrig.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
            const curVoice = (vLines[0] || lines[0] || '').trim();
            return {{
                index: idx,
                alias,
                aliasLower: alias.toLowerCase(),
                hasAliasInput: Boolean(inputEl),
                currentVoiceLower: curVoice.toLowerCase(),
            }};
        }}))()"#
    );
    session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

async fn set_card_speaker_alias(
    session: &hub_cdp::CdpPageSession,
    card_selector: &str,
    card_index: usize,
    alias_value: &str,
) -> bool {
    let clean_target = alias_value.trim();
    if clean_target.is_empty() {
        return false;
    }
    let card_json = serde_json::to_string(card_selector).unwrap_or_else(|_| "\"\"".to_string());
    let input_json =
        serde_json::to_string(SPEECH_SPEAKER_ALIAS_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let val_json = serde_json::to_string(clean_target).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const cards = Array.from(document.querySelectorAll({card_json}));
            const card = cards[{card_index}];
            if (!card) return false;
            const input = card.querySelector({input_json});
            if (!input) return false;
            const cur = (input.value || '').trim().toLowerCase();
            if (cur === {val_json}.toLowerCase()) return true;
            try {{ card.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
            input.focus();
            const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
            if (setter) setter.call(input, {val_json}); else input.value = {val_json};
            input.dispatchEvent(new Event('input', {{ bubbles: true }}));
            try {{
                input.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: {val_json} }}));
            }} catch (_) {{}}
            input.dispatchEvent(new Event('change', {{ bubbles: true }}));
            input.blur();
            return (input.value || '').trim().toLowerCase() === {val_json}.toLowerCase();
        }})()"#
    );
    let ok = session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    tokio::time::sleep(Duration::from_millis(240)).await;
    ok
}

async fn set_card_voice_persona(
    session: &hub_cdp::CdpPageSession,
    card_selector: &str,
    card_index: usize,
    persona_text: &str,
) {
    let card_json = serde_json::to_string(card_selector).unwrap_or_else(|_| "\"\"".to_string());
    let persona_sel_json =
        serde_json::to_string(SPEECH_VOICE_PERSONA_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string());
    let text_json = serde_json::to_string(persona_text).unwrap_or_else(|_| "\"\"".to_string());
    let js = format!(
        r#"(() => {{
            const cards = Array.from(document.querySelectorAll({card_json}));
            const card = cards[{card_index}];
            if (!card) return false;
            const el = card.querySelector({persona_sel_json});
            if (!el) return false;
            const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
            if (setter) setter.call(el, {text_json}); else el.value = {text_json};
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            return true;
        }})()"#
    );
    let _ = session.eval_value(&js, Duration::from_secs(2)).await;
}

async fn is_voices_region_visible(session: &hub_cdp::CdpPageSession) -> bool {
    let region_json = serde_json::to_string(SPEECH_AVAILABLE_VOICES_REGION)
        .unwrap_or_else(|_| "\"\"".to_string());
    session
        .eval_value(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    return Array.from(document.querySelectorAll({region_json})).some(isVis);
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

async fn open_voice_picker_for_card(
    session: &hub_cdp::CdpPageSession,
    card_selector: &str,
    card_index: usize,
) -> bool {
    let card_json = serde_json::to_string(card_selector).unwrap_or_else(|_| "\"\"".to_string());
    let trig_json =
        serde_json::to_string(SPEECH_VOICE_PICKER_TRIGGER).unwrap_or_else(|_| "\"\"".to_string());
    let opened = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const cards = Array.from(document.querySelectorAll({card_json}));
                    const card = cards[{card_index}];
                    if (card) {{
                        try {{ card.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
                    }}
                    const scoped = card ? Array.from(card.querySelectorAll({trig_json})) : [];
                    const list = scoped.length > 0 ? scoped : Array.from(document.querySelectorAll({trig_json}));
                    const vis = list.filter(el => {{ const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }});
                    const el = scoped.length > 0 ? (vis[0] || scoped[0]) : (vis[{card_index}] || vis[0]);
                    if (!el) return false;
                    try {{ el.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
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

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if is_voices_region_visible(session).await {
            tokio::time::sleep(Duration::from_millis(350)).await;
            return true;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    false
}

async fn close_voice_picker_drawer(session: &hub_cdp::CdpPageSession) {
    if !is_voices_region_visible(session).await {
        return;
    }
    let region_json = serde_json::to_string(SPEECH_AVAILABLE_VOICES_REGION)
        .unwrap_or_else(|_| "\"\"".to_string());
    let close_json =
        serde_json::to_string(SPEECH_CLOSE_DRAWER_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    // Tuyệt đối chỉ tìm nút đóng BÊN TRONG drawer giọng nói để không đóng nhầm ms-right-side-panel trên cửa sổ 860px.
    let _ = session
        .eval_value(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const regions = Array.from(document.querySelectorAll({region_json})).filter(isVis);
                    for (const region of regions) {{
                        const btn = Array.from(region.querySelectorAll({close_json})).find(isVis)
                            || Array.from(region.querySelectorAll('button[aria-label*="Close" i]')).find(isVis);
                        if (btn) {{
                            btn.click();
                            return true;
                        }}
                    }}
                    return false;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(220)).await;
    if is_voices_region_visible(session).await {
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
        let deadline = Instant::now() + Duration::from_millis(1_500);
        while Instant::now() < deadline {
            if !is_voices_region_visible(session).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
    tokio::time::sleep(Duration::from_millis(220)).await;
}

async fn select_voice_for_card(
    session: &hub_cdp::CdpPageSession,
    card_selector: &str,
    card_index: usize,
    voice_name: &str,
) -> bool {
    let voice_trimmed = voice_name.trim();
    if voice_trimmed.is_empty() {
        return false;
    }
    let want_lower = voice_trimmed.to_ascii_lowercase();
    let card_json = serde_json::to_string(card_selector).unwrap_or_else(|_| "\"\"".to_string());
    let region_json = serde_json::to_string(SPEECH_AVAILABLE_VOICES_REGION)
        .unwrap_or_else(|_| "\"\"".to_string());
    let opt_json =
        serde_json::to_string(SPEECH_VOICE_OPTION).unwrap_or_else(|_| "\"\"".to_string());
    let search_json =
        serde_json::to_string(SPEECH_VOICE_SEARCH_INPUT).unwrap_or_else(|_| "\"\"".to_string());
    let voice_json = serde_json::to_string(voice_trimmed).unwrap_or_else(|_| "\"\"".to_string());

    let try_pick_js = format!(
        r#"(() => {{
            const want = {voice_json}.toLowerCase();
            const isVis = (el) => {{
                if (!el) return false;
                const r = el.getBoundingClientRect();
                return r.width > 0 && r.height > 0;
            }};
            const region = Array.from(document.querySelectorAll({region_json})).find(isVis) || null;
            const root = region || document;
            // Ưu tiên thẻ .voice-card[data-voice-name] chuẩn mới của AI Studio (không bỏ qua card đang cuộn khuất).
            const vCards = Array.from(root.querySelectorAll('.voice-card'));
            for (const vc of vCards) {{
                const dataName = (vc.getAttribute('data-voice-name') || '').trim().toLowerCase();
                const nameEl = vc.querySelector('.voice-name');
                const nameText = ((nameEl && nameEl.textContent) || '').trim().toLowerCase();
                if (dataName === want || nameText === want) {{
                    try {{ vc.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
                    const btn = vc.querySelector('button.voice-card-content') || vc;
                    try {{ btn.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
                    btn.click();
                    return true;
                }}
            }}
            const opts = region
                ? Array.from(region.querySelectorAll('button, [role="button"], [role="option"]'))
                : Array.from(document.querySelectorAll({opt_json}));
            const hit = opts.find(o => {{
                const txt = (o.innerText || o.textContent || '').trim();
                const lines = txt.split(/\r?\n/).map(s => s.trim().toLowerCase()).filter(Boolean);
                return lines.includes(want) || txt.toLowerCase().startsWith(want);
            }}) || opts.find(o => (o.innerText || o.textContent || '').toLowerCase().includes(want));
            if (!hit) return false;
            try {{ hit.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
            hit.click();
            return true;
        }})()"#
    );

    let search_js = format!(
        r#"(() => {{
            const isVis = (el) => {{
                if (!el) return false;
                const r = el.getBoundingClientRect();
                return r.width > 0 && r.height > 0;
            }};
            const region = Array.from(document.querySelectorAll({region_json})).find(isVis) || null;
            const input = (region && region.querySelector({search_json}))
                || document.querySelector({search_json});
            if (!input) return false;
            input.focus();
            const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
            if (setter) setter.call(input, {voice_json}); else input.value = {voice_json};
            input.dispatchEvent(new Event('input', {{ bubbles: true }}));
            try {{
                input.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: {voice_json} }}));
            }} catch (_) {{}}
            input.dispatchEvent(new Event('change', {{ bubbles: true }}));
            return true;
        }})()"#
    );

    let mut picked = false;
    let mut verified = false;
    for _attempt in 0..3 {
        if !is_voices_region_visible(session).await {
            let _ = ensure_run_settings_panel_open(session).await;
            if !open_voice_picker_for_card(session, card_selector, card_index).await {
                continue;
            }
        }

        let mut clicked = session
            .eval_value(&try_pick_js, Duration::from_secs(2))
            .await
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if !clicked {
            let searched = session
                .eval_value(&search_js, Duration::from_secs(2))
                .await
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if searched {
                tokio::time::sleep(Duration::from_millis(500)).await;
                clicked = session
                    .eval_value(&try_pick_js, Duration::from_secs(2))
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
        }

        if clicked {
            picked = true;
            tokio::time::sleep(Duration::from_millis(320)).await;
            let after = read_speaker_card_snapshots(session, card_selector).await;
            if after
                .get(card_index)
                .is_some_and(|c| c.current_voice_lower == want_lower)
            {
                verified = true;
                break;
            }
        } else {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    if !verified {
        let diag = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const isVis = (el) => {{
                            if (!el) return false;
                            const r = el.getBoundingClientRect();
                            return r.width > 0 && r.height > 0;
                        }};
                        const cards = document.querySelectorAll({card_json}).length;
                        const region = Array.from(document.querySelectorAll({region_json})).find(isVis) || null;
                        const root = region || document;
                        const voiceCardCount = root.querySelectorAll('.voice-card').length;
                        const searchInputFound = Boolean((region && region.querySelector({search_json})) || document.querySelector({search_json}));
                        return {{ cardCount: cards, regionVisible: Boolean(region), voiceCardCount, searchInputFound }};
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        close_voice_picker_drawer(session).await;
        let after = read_speaker_card_snapshots(session, card_selector).await;
        let actual_voice = after
            .get(card_index)
            .map(|c| c.current_voice_lower.as_str())
            .unwrap_or("");
        if actual_voice == want_lower {
            return true;
        }
        let card_count = diag.get("cardCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let region_visible = diag
            .get("regionVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let voice_card_count = diag
            .get("voiceCardCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let search_input_found = diag
            .get("searchInputFound")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if picked {
            eprintln!(
                "[adapter-ai-studio][speech] voice verify mismatch card#{card_index}: want='{voice_trimmed}' got='{actual_voice}' diag={{cardCount={card_count}, regionVisible={region_visible}, voiceCardCount={voice_card_count}, searchInputFound={search_input_found}}}"
            );
        } else {
            eprintln!(
                "[adapter-ai-studio][speech] could not pick voice '{voice_trimmed}' on card#{card_index} diag={{cardCount={card_count}, regionVisible={region_visible}, voiceCardCount={voice_card_count}, searchInputFound={search_input_found}, actualVoice='{actual_voice}'}}"
            );
        }
        return false;
    }

    close_voice_picker_drawer(session).await;
    true
}

async fn configure_speakers(
    session: &hub_cdp::CdpPageSession,
    profile_id: &str,
    ordered_speakers: &[SpeechSpeakerConfig],
    audio_profiles: &BTreeMap<String, String>,
    director_notes: &BTreeMap<String, String>,
    reused_surface: bool,
) {
    let primary_json =
        serde_json::to_string(SPEECH_VOICE_SETTINGS_CARD).unwrap_or_else(|_| "\"\"".to_string());
    let primary_count: usize = session
        .eval_json(
            &format!("(() => document.querySelectorAll({primary_json}).length)()"),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or(0);
    let card_selector = if primary_count > 0 {
        SPEECH_VOICE_SETTINGS_CARD
    } else {
        SPEECH_VOICE_CARD_FALLBACK
    };

    let cards_before = read_speaker_card_snapshots(session, card_selector).await;
    if cards_before.is_empty() {
        eprintln!(
            "[adapter-ai-studio][speech] profile={profile_id} no speaker cards found ({card_selector})"
        );
        return;
    }

    let has_editable_alias = cards_before.iter().any(|c| c.has_alias_input);
    let mut assignments: Vec<(usize, &SpeechSpeakerConfig)> = Vec::new();

    if has_editable_alias {
        let mut current_aliases: Vec<String> =
            cards_before.iter().map(|c| c.alias_lower.clone()).collect();
        let pair_count = cards_before.len().min(ordered_speakers.len());
        for (i, cfg) in ordered_speakers.iter().take(pair_count).enumerate() {
            let target_name = cfg.speaker.trim();
            let target_lower = target_name.to_lowercase();
            if current_aliases[i] != target_lower {
                for (j, existing_alias) in current_aliases.iter_mut().enumerate().skip(i + 1) {
                    if *existing_alias == target_lower {
                        let tmp_alias = format!("__speaker_tmp_{j}__");
                        let _ = set_card_speaker_alias(session, card_selector, j, &tmp_alias).await;
                        *existing_alias = tmp_alias;
                    }
                }
                let _ = set_card_speaker_alias(session, card_selector, i, target_name).await;
                current_aliases[i] = target_lower;
            }
            assignments.push((i, cfg));
        }
    } else {
        let mut used = HashSet::new();
        for (i, cfg) in ordered_speakers.iter().enumerate() {
            let target_lower = cfg.speaker.trim().to_lowercase();
            if let Some(m) = cards_before
                .iter()
                .find(|c| !used.contains(&c.index) && c.alias_lower == target_lower)
            {
                used.insert(m.index);
                assignments.push((m.index, cfg));
            } else if let Some(fb) = cards_before
                .iter()
                .find(|c| !used.contains(&c.index))
                .or_else(|| cards_before.get(i))
            {
                used.insert(fb.index);
                assignments.push((fb.index, cfg));
            }
        }
    }

    let mut normalized_profiles: BTreeMap<String, &str> = BTreeMap::new();
    for (k, v) in audio_profiles {
        normalized_profiles.insert(canonicalize_speaker_alias(k), v.as_str());
    }
    let mut normalized_notes: BTreeMap<String, &str> = BTreeMap::new();
    for (k, v) in director_notes {
        normalized_notes.insert(canonicalize_speaker_alias(k), v.as_str());
    }

    for (card_index, cfg) in assignments {
        let _ = ensure_run_settings_panel_open(session).await;
        let alias_key = canonicalize_speaker_alias(&cfg.speaker);
        let prof = normalized_profiles.get(&alias_key).copied().unwrap_or("");
        let note = normalized_notes.get(&alias_key).copied().unwrap_or("");
        let persona_text = [prof, note]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !persona_text.is_empty() || reused_surface {
            set_card_voice_persona(session, card_selector, card_index, &persona_text).await;
        }

        let target_voice = cfg.voice_name.trim();
        let target_voice_lower = target_voice.to_ascii_lowercase();
        let snap = read_speaker_card_snapshots(session, card_selector).await;
        if snap
            .get(card_index)
            .is_some_and(|c| c.current_voice_lower == target_voice_lower)
        {
            continue;
        }
        let _ = select_voice_for_card(session, card_selector, card_index, target_voice).await;
    }

    let final_cards = read_speaker_card_snapshots(session, card_selector).await;
    let summary: Vec<String> = final_cards
        .iter()
        .map(|c| format!("#{}:{}={}", c.index, c.alias, c.current_voice_lower))
        .collect();
    eprintln!(
        "[adapter-ai-studio][speech] profile={profile_id} configured_speakers=[{}]",
        summary.join(", ")
    );
}

pub async fn run_ai_studio_speech(
    adapter: &AiStudioAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: SpeechTurnInput,
) -> Result<SpeechTurnOutput, HubError> {
    run_ai_studio_speech_with_sink(adapter, surface, input, None).await
}

pub async fn run_ai_studio_speech_with_sink(
    adapter: &AiStudioAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: SpeechTurnInput,
    phase_sink: Option<Arc<dyn TurnPhaseSink>>,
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
    if !session.is_webview() {
        let _ = session
            .send(
                "Emulation.setFocusEmulationEnabled",
                serde_json::json!({ "enabled": true }),
            )
            .await;
        // Phòng thủ lớp 2: đảm bảo User-Agent runtime không còn dấu vết `HeadlessChrome/`.
        if let Ok(ua_val) = session
            .eval_value("navigator.userAgent", Duration::from_secs(2))
            .await
        {
            if let Some(raw_ua) = ua_val.as_str() {
                if raw_ua.contains("HeadlessChrome/") {
                    let clean_ua = raw_ua.replace("HeadlessChrome/", "Chrome/");
                    let _ = session
                        .send(
                            "Emulation.setUserAgentOverride",
                            serde_json::json!({ "userAgent": clean_ua }),
                        )
                        .await;
                }
            }
        }
    }
    let base_url = adapter
        .config()
        .custom_base_url
        .as_deref()
        .unwrap_or(crate::AI_STUDIO_ORIGIN);
    let wanted_model = normalize_ai_studio_model_id(&input.model_slug)
        .unwrap_or_else(|| AI_STUDIO_DEFAULT_TTS_MODEL.to_string());
    let speech_url = build_ai_studio_speech_url(base_url, &wanted_model);

    let mut force_reload = false;
    let mut last_err: Option<HubError> = None;
    for attempt in 0..=MAX_TRANSIENT_SPEECH_RETRIES {
        match run_ai_studio_speech_once(
            adapter,
            &session,
            surface,
            &input,
            &speech_url,
            &wanted_model,
            force_reload,
            phase_sink.as_deref(),
        )
        .await
        {
            Ok(out) => return Ok(out),
            Err(err) => {
                if attempt < MAX_TRANSIENT_SPEECH_RETRIES
                    && !session.is_closed()
                    && is_transient_ai_studio_speech_error(&err)
                {
                    eprintln!(
                        "[adapter-ai-studio][speech] profile={} transient error ({err}), reload & retry ({}/{})",
                        surface.profile_id,
                        attempt + 1,
                        MAX_TRANSIENT_SPEECH_RETRIES
                    );
                    force_reload = true;
                    last_err = Some(err);
                    tokio::time::sleep(Duration::from_millis(2_200)).await;
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| HubError::Upstream("AI Studio TTS thất bại.".to_string())))
}

#[allow(clippy::too_many_arguments)]
async fn run_ai_studio_speech_once(
    adapter: &AiStudioAdapter,
    session: &hub_cdp::CdpPageSession,
    surface: &AcquiredSurfaceDescriptor,
    input: &SpeechTurnInput,
    speech_url: &str,
    wanted_model: &str,
    force_reload: bool,
    phase_sink: Option<&dyn TurnPhaseSink>,
) -> Result<SpeechTurnOutput, HubError> {
    let notify_phase = |phase: TurnExecutionPhase| {
        if let Some(sink) = phase_sink {
            sink.on_phase(phase);
        }
    };

    notify_phase(TurnExecutionPhase::Navigating);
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
    let need_navigate = force_reload
        || !cur_url.contains("/generate-speech")
        || !cur_model.eq_ignore_ascii_case(wanted_model);
    if need_navigate {
        session
            .navigate(speech_url, Duration::from_secs(25))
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

    let driver = HumanInteractionDriver::new(adapter.config().interaction_profile);
    prepare_speech_editor(
        session,
        &driver,
        &surface.profile_id,
        need_navigate || !surface.reused,
    )
    .await?;

    // Chụp TOÀN BỘ URL `<audio>` đang có trên trang (tránh trúng audio mẫu gstatic.com/aistudio/tts/...).
    let baseline_audio_srcs: Vec<String> = session
        .eval_value(
            r#"(() => {
                const srcs = new Set();
                for (const a of document.querySelectorAll('audio')) {
                    const s = (a.currentSrc || a.src || a.getAttribute('src') || '').trim();
                    if (s) srcs.add(s);
                    for (const srcEl of a.querySelectorAll('source[src]')) {
                        const cs = (srcEl.getAttribute('src') || '').trim();
                        if (cs) srcs.add(cs);
                    }
                }
                return Array.from(srcs);
            })()"#,
            Duration::from_secs(2),
        )
        .await
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let baseline_json =
        serde_json::to_string(&baseline_audio_srcs).unwrap_or_else(|_| "[]".to_string());

    let parsed = parse_speech_script(&input.text);
    notify_phase(TurnExecutionPhase::Submitting);
    if !parsed.scene.is_empty() || !need_navigate {
        let _ =
            fill_field_natural(session, &driver, SPEECH_SCENE_TEXTAREA, &parsed.scene, true).await;
    }
    if !parsed.sample_context.is_empty() || !need_navigate {
        let _ = fill_field_natural(
            session,
            &driver,
            SPEECH_SAMPLE_CONTEXT_TEXTAREA,
            &parsed.sample_context,
            true,
        )
        .await;
    }
    let first_fill = fill_field_natural(
        session,
        &driver,
        SPEECH_PROMPT_TEXTAREA,
        &parsed.transcript,
        false,
    )
    .await;
    let prompt_fill_err = match first_fill {
        Ok(true) => None,
        Ok(false) | Err(_) => {
            prepare_speech_editor(session, &driver, &surface.profile_id, true).await?;
            match fill_field_natural(
                session,
                &driver,
                SPEECH_PROMPT_TEXTAREA,
                &parsed.transcript,
                false,
            )
            .await
            {
                Ok(true) => None,
                Ok(false) => Some("returned_false".to_string()),
                Err(reason) => Some(reason),
            }
        }
    };
    if let Some(reason) = prompt_fill_err {
        let prompt_json =
            serde_json::to_string(SPEECH_PROMPT_TEXTAREA).unwrap_or_else(|_| "\"\"".to_string());
        let diag = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        const toggles = Array.from(document.querySelectorAll('button.toggle-button, button[role="radio"]'));
                        const textToggle = toggles.find(el => {{
                            const dv = (el.getAttribute('data-value') || '').trim().toUpperCase();
                            const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim().toLowerCase();
                            return dv === 'TEXT' || txt === 'text' || txt === 'script' || txt === 'text input' || txt === 'raw structure';
                        }});
                        return {{
                            url: location.href || '',
                            readyState: document.readyState || '',
                            promptCount: document.querySelectorAll({prompt_json}).length,
                            textToggleActive: textToggle ? (textToggle.getAttribute('aria-pressed') === 'true' || textToggle.getAttribute('aria-checked') === 'true') : null,
                            dialogCount: document.querySelectorAll('mat-dialog-container, [role="dialog"]').length,
                        }};
                    }})()"#
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or(serde_json::Value::Null);
        let cur_diag_url = diag.get("url").and_then(|v| v.as_str()).unwrap_or("");
        if cur_diag_url.contains("accounts.google.com") {
            return Err(HubError::AuthRequired {
                provider: ProviderId::AiStudio,
                profile_id: surface.profile_id.clone(),
                message: "Phiên Google AI Studio chưa đăng nhập.".to_string(),
            });
        }
        return Err(HubError::Upstream(format!(
            "Không tìm thấy ô nhập transcript trên AI Studio /generate-speech (reason={reason}, url='{cur_diag_url}', readyState={}, promptCount={}, textToggleActive={}, dialogCount={}). [transient_editor_not_ready]",
            diag.get("readyState").and_then(|v| v.as_str()).unwrap_or("?"),
            diag.get("promptCount").and_then(|v| v.as_u64()).unwrap_or(0),
            diag.get("textToggleActive").map(|v| v.to_string()).unwrap_or_else(|| "null".to_string()),
            diag.get("dialogCount").and_then(|v| v.as_u64()).unwrap_or(0),
        )));
    }

    // Chờ Angular cập nhật speaker cards theo transcript.
    tokio::time::sleep(Duration::from_millis(700)).await;

    notify_phase(TurnExecutionPhase::SelectingModel);
    // Trên cửa sổ worker WebView 860px, panel Run settings bên phải bị thu gọn nên Angular chưa mount
    // ms-voice-settings / .active-voice-card / temperature input cho tới khi bấm mở.
    let opened_run_settings = ensure_run_settings_panel_open(session).await;
    if !input.speakers.is_empty() {
        let ordered = order_speakers_by_transcript(&input.speakers, &parsed.transcript);
        configure_speakers(
            session,
            &surface.profile_id,
            &ordered,
            &parsed.audio_profiles,
            &parsed.director_notes,
            !need_navigate,
        )
        .await;
    } else if let Some(voice) = input.voice.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = select_voice_in_picker_drawer(session, 0, voice).await;
    }

    if let Some(temp_val) = input.temperature.filter(|t| t.is_finite()) {
        let temp_sel_json =
            serde_json::to_string(SPEECH_TEMPERATURE_INPUT).unwrap_or_else(|_| "\"\"".to_string());
        let toggle_sel_json = serde_json::to_string(SPEECH_MODEL_SETTINGS_TOGGLE)
            .unwrap_or_else(|_| "\"\"".to_string());
        let _ = session
            .eval_value(
                &format!(
                    r#"(() => {{
                        let el = document.querySelector({temp_sel_json});
                        if (!el) {{
                            const toggle = document.querySelector({toggle_sel_json});
                            if (toggle) toggle.click();
                            el = document.querySelector({temp_sel_json});
                        }}
                        if (!el) return false;
                        el.focus();
                        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
                        if (setter) setter.call(el, String({temp_val})); else el.value = String({temp_val});
                        el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                        el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                        el.blur();
                        return true;
                    }})()"#
                ),
                Duration::from_secs(3),
            )
            .await;
    }
    close_run_settings_panel_if_opened(session, opened_run_settings).await;

    if need_navigate || !surface.reused {
        wait_for_botguard_ready(session, 2_500, 6_000).await;
    }
    dismiss_welcome_dialogs(session).await;
    driver.pause(550, 950).await;
    notify_phase(TurnExecutionPhase::Submitting);

    let run_btn_json =
        serde_json::to_string(SPEECH_RUN_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let check_run_js = format!(
        r#"(() => {{
            const runBtn = document.querySelector({run_btn_json});
            if (!runBtn) return {{ ok: false, reason: 'missing' }};
            const ariaDis = runBtn.getAttribute('aria-disabled') === 'true';
            if (runBtn.disabled || ariaDis) return {{ ok: false, reason: 'disabled' }};
            try {{ runBtn.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
            return {{ ok: true, reason: 'ready' }};
        }})()"#
    );
    let click_run_js = format!(
        r#"(() => {{
            const runBtn = document.querySelector({run_btn_json});
            if (!runBtn) return {{ ok: false, reason: 'missing' }};
            const ariaDis = runBtn.getAttribute('aria-disabled') === 'true';
            if (runBtn.disabled || ariaDis) return {{ ok: false, reason: 'disabled' }};
            try {{ runBtn.scrollIntoView({{ block: 'center' }}); }} catch (_) {{}}
            runBtn.click();
            return {{ ok: true, reason: 'clicked' }};
        }})()"#
    );
    let ready_res = session
        .eval_value(&check_run_js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    if !ready_res
        .get("ok")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        let reason = ready_res
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        return Err(HubError::Upstream(format!(
            "Không bấm được nút Run trên AI Studio /generate-speech (reason={reason})."
        )));
    }
    // Ưu tiên bấm bằng chuột CDP thật (Bézier + isTrusted: true) để vượt BotGuard/WAA.
    if driver
        .click_selector(session, SPEECH_RUN_BUTTON, Duration::from_secs(4))
        .await
        .is_err()
    {
        let click_res = session
            .eval_value(&click_run_js, Duration::from_secs(5))
            .await
            .unwrap_or(serde_json::Value::Null);
        if !click_res
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let reason = click_res
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            return Err(HubError::Upstream(format!(
                "Không bấm được nút Run trên AI Studio /generate-speech (reason={reason})."
            )));
        }
    }

    notify_phase(TurnExecutionPhase::Generating);
    let err_sel_json =
        serde_json::to_string(SPEECH_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let err_pat_json =
        serde_json::to_string(SPEECH_ERROR_PATTERN_JS).unwrap_or_else(|_| "\"\"".to_string());
    let hard_timeout =
        Duration::from_millis(adapter.config().hard_timeout_ms.clamp(120_000, 300_000));
    let started = Instant::now();
    let mut consecutive_eval_errors = 0u32;
    let mut consecutive_fetch_errors = 0u32;
    let mut seen_generating = false;
    let mut gen_started_at: Option<Instant> = None;
    let mut gen_stopped_without_audio_since: Option<Instant> = None;
    let mut observed_banners: Vec<String> = Vec::new();
    let mut retried_run_click = false;
    let mut last_snapshot = String::from("no_poll_data");

    let (mime_type, audio_base64) = loop {
        if started.elapsed() >= hard_timeout {
            let banners_joined = if observed_banners.is_empty() {
                String::new()
            } else {
                format!(", observedBanners=[{}]", observed_banners.join(" | "))
            };
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: started.elapsed().as_millis() as u64,
                message: format!(
                    "Hết thời gian chờ AI Studio tổng hợp giọng nói ({last_snapshot}{banners_joined})."
                ),
            });
        }
        if session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt AI Studio TTS đã bị đóng giữa chừng.".to_string(),
            ));
        }
        let poll_js = format!(
            r#"(async () => {{
                const errPat = new RegExp({err_pat_json}, 'i');
                const baseline = new Set({baseline_json});
                const runBtn = document.querySelector({run_btn_json});
                const runText = ((runBtn && (runBtn.innerText || runBtn.textContent)) || '').replace(/\s+/g, ' ').trim();
                const runTextLower = runText.toLowerCase();
                const isGenerating = runTextLower.includes('stop') || runTextLower.includes('cancel') || Boolean(runBtn && runBtn.disabled);

                const errEls = Array.from(document.querySelectorAll({err_sel_json}));
                let bannerText = '';
                for (const errEl of errEls) {{
                    const t = (errEl.innerText || errEl.textContent || '').replace(/\s+/g, ' ').trim();
                    if (!t) continue;
                    if (!bannerText) bannerText = t.slice(0, 180);
                    if (errPat.test(t)) {{
                        return {{
                            state: 'error',
                            message: t.slice(0, 300),
                            isGenerating,
                            runText: runText.slice(0, 48),
                            hasNewAudio: false,
                            audioSrcPrefix: '',
                            audioCount: 0,
                            bannerText: t.slice(0, 180),
                        }};
                    }}
                }}

                // Quét TẤT CẢ thẻ <audio> trên trang để tránh kẹt ở audio mẫu gstatic.com/aistudio/tts/...
                const allSrcs = [];
                for (const a of document.querySelectorAll('audio')) {{
                    const s = (a.currentSrc || a.src || a.getAttribute('src') || '').trim();
                    if (s) allSrcs.push(s);
                    for (const srcEl of a.querySelectorAll('source[src]')) {{
                        const cs = (srcEl.getAttribute('src') || '').trim();
                        if (cs) allSrcs.push(cs);
                    }}
                }}
                const newSrcs = allSrcs.filter(s => !baseline.has(s));
                const preferred = newSrcs.find(s => s.startsWith('blob:'))
                    || newSrcs.find(s => s.startsWith('data:'))
                    || newSrcs[newSrcs.length - 1]
                    || '';
                const src = preferred || allSrcs[allSrcs.length - 1] || '';
                const audioSrcPrefix = src ? src.slice(0, 48) : '';
                const hasNewAudio = Boolean(preferred);

                if (hasNewAudio && !isGenerating) {{
                    if (preferred.startsWith('data:')) {{
                        return {{ state: 'ready_dataurl', dataUrl: preferred, isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
                    }}
                    if (preferred.startsWith('blob:') || preferred.startsWith('http')) {{
                        try {{
                            const r = await fetch(preferred);
                            if (!r.ok) {{
                                return {{ state: 'fetch_error', status: r.status, error: 'http_' + r.status, isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
                            }}
                            const mimeType = (r.headers.get('content-type') || 'audio/wav').split(';')[0].trim() || 'audio/wav';
                            const buf = await r.arrayBuffer();
                            const bytes = new Uint8Array(buf);
                            if (bytes.length > 0) {{
                                let binary = '';
                                const chunk = 0x8000;
                                for (let i = 0; i < bytes.length; i += chunk) {{
                                    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
                                }}
                                return {{ state: 'ready_b64', mimeType, audioBase64: btoa(binary), isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
                            }}
                            return {{ state: 'fetch_error', status: r.status, error: 'empty_body', isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
                        }} catch (err) {{
                            return {{ state: 'fetch_error', status: 0, error: String(err || 'fetch_failed').slice(0, 160), isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
                        }}
                    }}
                }}
                return {{ state: 'waiting', isGenerating, runText: runText.slice(0, 48), hasNewAudio, audioSrcPrefix, audioCount: allSrcs.length, bannerText }};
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
        let is_generating = val
            .get("isGenerating")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let has_new_audio = val
            .get("hasNewAudio")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let run_text = val.get("runText").and_then(|v| v.as_str()).unwrap_or("");
        let audio_prefix = val
            .get("audioSrcPrefix")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let audio_count = val.get("audioCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let banner_text = val
            .get("bannerText")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();

        if !banner_text.is_empty()
            && observed_banners.len() < 5
            && !observed_banners.iter().any(|b| b == banner_text)
        {
            observed_banners.push(banner_text.to_string());
        }

        if is_generating {
            seen_generating = true;
            gen_started_at.get_or_insert_with(Instant::now);
            gen_stopped_without_audio_since = None;
        } else if seen_generating && !has_new_audio {
            gen_stopped_without_audio_since.get_or_insert_with(Instant::now);
        } else if has_new_audio {
            gen_stopped_without_audio_since = None;
        }

        if !val.is_null() {
            last_snapshot = format!(
                "seenGen={seen_generating}, isGen={is_generating}, hasNewAudio={has_new_audio}, audioCount={audio_count}, runText='{run_text}', audio='{audio_prefix}', banner='{banner_text}'"
            );
        }

        match val.get("state").and_then(|v| v.as_str()) {
            Some("ready_b64") => {
                notify_phase(TurnExecutionPhase::Extracting);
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
                        || !baseline_audio_srcs.is_empty()
                        || started.elapsed() >= Duration::from_millis(800))
                {
                    break (mime, b64);
                }
                notify_phase(TurnExecutionPhase::Generating);
            }
            Some("ready_dataurl") => {
                notify_phase(TurnExecutionPhase::Extracting);
                let d = val
                    .get("dataUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !d.is_empty() {
                    let (mime, bytes) = decode_audio_data_url(&d)?;
                    pause_generated_audio_playback(session).await;
                    return Ok(SpeechTurnOutput {
                        mime_type: mime,
                        audio_bytes: bytes,
                    });
                }
                notify_phase(TurnExecutionPhase::Generating);
            }
            Some("fetch_error") => {
                consecutive_fetch_errors += 1;
                let ferr = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("fetch_failed");
                if consecutive_fetch_errors >= 3 {
                    return Err(HubError::Upstream(format!(
                        "Không tải được audio từ AI Studio sau 3 lần thử ({ferr}; {last_snapshot})."
                    )));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            Some("error") => {
                let msg = val
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("AI Studio TTS error");
                let lower = msg.to_ascii_lowercase();
                if lower.contains("quota")
                    || lower.contains("daily limit")
                    || lower.contains("rate limit")
                {
                    return Err(HubError::QuotaExhausted {
                        provider: ProviderId::AiStudio,
                        profile_id: surface.profile_id.clone(),
                        reset_at: None,
                        message: msg.to_string(),
                    });
                }
                if lower.contains("unauthenticated")
                    || lower.contains("sign in")
                    || lower.contains("signed out")
                {
                    return Err(HubError::AuthRequired {
                        provider: ProviderId::AiStudio,
                        profile_id: surface.profile_id.clone(),
                        message: msg.to_string(),
                    });
                }
                if cfg!(target_os = "macos")
                    && surface.cdp_ws_url.starts_with("webview://")
                    && lower.contains("connection interrupted")
                    && started.elapsed() >= Duration::from_secs(52)
                {
                    return Err(HubError::Upstream(format!(
                        "[AI Studio WebView 60s Limit] macOS WKWebView tự ngắt kết nối fetch sau 60s chờ dữ liệu đầu tiên (NSURLSession timeoutIntervalForRequest=60s). Chunk TTS dài (>60s tổng hợp) cần chạy trên Chrome (Cài đặt -> Trình duyệt -> Chrome) hoặc rút ngắn độ dài chunk. Chi tiết gốc: {msg}"
                    )));
                }
                return Err(HubError::Upstream(format!("[AI Studio Web Error] {msg}")));
            }
            _ => {
                let elapsed = started.elapsed();
                // Fail-fast nếu AI Studio đã dừng sinh (`seenGen=true -> isGen=false`) mà không xuất hiện audio mới sau 20s.
                if let Some(stopped_at) = gen_stopped_without_audio_since {
                    if stopped_at.elapsed() >= Duration::from_secs(20) {
                        let gen_ms = gen_started_at
                            .map(|t| t.elapsed().as_millis() as u64)
                            .unwrap_or(0);
                        let banners_joined = if observed_banners.is_empty() {
                            String::new()
                        } else {
                            format!(", observedBanners=[{}]", observed_banners.join(" | "))
                        };
                        let transient_tag = if gen_ms < 25_000 {
                            " [transient_stopped_without_audio]"
                        } else {
                            ""
                        };
                        return Err(HubError::Upstream(format!(
                            "AI Studio đã dừng tổng hợp nhưng không tạo audio mới (genMs={gen_ms}, {last_snapshot}{banners_joined}).{transient_tag}"
                        )));
                    }
                }
                // Fail-fast nếu nút Run không thực sự khởi chạy.
                if !seen_generating
                    && !has_new_audio
                    && elapsed >= Duration::from_secs(25)
                    && !retried_run_click
                {
                    retried_run_click = true;
                    if driver
                        .click_selector(session, SPEECH_RUN_BUTTON, Duration::from_secs(3))
                        .await
                        .is_err()
                    {
                        let _ = session
                            .eval_value(&click_run_js, Duration::from_secs(3))
                            .await;
                    }
                } else if !seen_generating && !has_new_audio && elapsed >= Duration::from_secs(45) {
                    return Err(HubError::Upstream(format!(
                        "AI Studio không khởi chạy tổng hợp giọng nói sau 45s ({last_snapshot})."
                    )));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };

    pause_generated_audio_playback(session).await;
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
    fn parses_daily_podcast_studio_speech_script_parity() {
        let raw = "Read the following transcript based on the audio profile and director's note.\n\n# Audio Profile\nFor Speaker 1: Warm steady host.\nFor Speaker 2: Expressive co-host.\n\n# Director's note\nFor Speaker 1: Style: Calm. Pace: Slow.\n\n## Scene:\nLate-night fireside studio.\n\n## Sample Context:\nChinese podcast HSK 3-4.\n\n## Transcript:\nSpeaker 1: 大家好。\nSpeaker 2: 你好！";
        let parsed = parse_speech_script(raw);
        assert_eq!(parsed.scene, "Late-night fireside studio.");
        assert_eq!(parsed.sample_context, "Chinese podcast HSK 3-4.");
        assert_eq!(
            parsed.audio_profiles.get("Speaker 1").map(String::as_str),
            Some("Warm steady host.")
        );
        assert_eq!(
            parsed.audio_profiles.get("Speaker 2").map(String::as_str),
            Some("Expressive co-host.")
        );
        assert_eq!(
            parsed.director_notes.get("Speaker 1").map(String::as_str),
            Some("Style: Calm. Pace: Slow.")
        );
        assert_eq!(parsed.transcript, "Speaker 1: 大家好。\nSpeaker 2: 你好！");
    }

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
    fn orders_speakers_by_first_appearance_including_cjk() {
        let speakers = vec![
            SpeechSpeakerConfig {
                speaker: "王雨".to_string(),
                voice_name: "Callirrhoe".to_string(),
            },
            SpeechSpeakerConfig {
                speaker: "李明".to_string(),
                voice_name: "Umbriel".to_string(),
            },
        ];
        let transcript = "李明: 大家好！\n王雨: 你好！\n李明: 我们开始吧。";
        let ordered = order_speakers_by_transcript(&speakers, transcript);
        assert_eq!(ordered[0].speaker, "李明");
        assert_eq!(ordered[1].speaker, "王雨");
    }

    #[test]
    fn classifies_transient_speech_errors_accurately() {
        assert!(is_transient_ai_studio_speech_error(&HubError::Upstream(
            "[AI Studio Web Error] Http response at 400 or 500 level, error: , http status code: 403".to_string()
        )));
        assert!(is_transient_ai_studio_speech_error(&HubError::Upstream(
            "Permission denied on generate-speech".to_string()
        )));
        assert!(is_transient_ai_studio_speech_error(&HubError::Upstream(
            "Failed to generate content".to_string()
        )));
        assert!(is_transient_ai_studio_speech_error(&HubError::Upstream(
            "[AI Studio Web Error] error Connection interrupted. Keep this app open while waiting for a response, then try again. close".to_string()
        )));
        assert!(is_transient_ai_studio_speech_error(&HubError::Upstream(
            "Không tìm thấy ô nhập transcript trên AI Studio /generate-speech. [transient_editor_not_ready]".to_string()
        )));
        assert!(!is_transient_ai_studio_speech_error(&HubError::Upstream(
            "[AI Studio WebView 60s Limit] macOS WKWebView tự ngắt kết nối fetch sau 60s... Connection interrupted".to_string()
        )));
        assert!(!is_transient_ai_studio_speech_error(
            &HubError::QuotaExhausted {
                provider: ProviderId::AiStudio,
                profile_id: "p1".to_string(),
                reset_at: None,
                message: "Quota exceeded".to_string(),
            }
        ));
        assert!(!is_transient_ai_studio_speech_error(
            &HubError::AuthRequired {
                provider: ProviderId::AiStudio,
                profile_id: "p1".to_string(),
                message: "Sign in required".to_string(),
            }
        ));
        assert!(!is_transient_ai_studio_speech_error(&HubError::Upstream(
            "Model isn't available right now".to_string()
        )));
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
