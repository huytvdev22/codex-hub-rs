//! Engine STT cục bộ `TinyAsrProvider` implement `SpeechTranscriptionProvider`:
//! - Lazy-load + Idle TTL eviction giữ RAM nền bằng 0 khi không sử dụng.
//! - Smart VAD Pre-Chunker cắt trước trần cứng 20s + đệm 0.3s silence.
//! - `ContextGraph` luôn giữ `tinyasr::DEFAULT_CONTEXT_SCORE` (không đẩy quá cao).
//! - Tự tắt `tinypar` cho Telegram Voice ngắn, Desktop Mic và khi xuất `.srt`/`.vtt`.
//! - Hỗ trợ `reference_script` alignment xuất phụ đề khớp 100% kịch bản gốc.

use crate::align::{align_words_with_reference_script, extract_context_terms};
use crate::audio_decode::{decode_audio_to_16k_mono, TARGET_SAMPLE_RATE};
use crate::model_store::{
    compute_stt_models_disk_bytes, delete_model_pack, download_and_extract_model_file,
    find_pack_for_language, find_pack_spec, inspect_model_packs, installed_languages, is_stt_ready,
    stt_models_dir, DEFAULT_STT_PACKS, FILE_SILERO_VAD, FILE_TINYLID, FILE_TINYPAR,
};
use crate::subtitle::{build_segments, render_output, words_to_text};
use crate::vad_chunker::{slice_chunk_with_tail_silence, smart_vad_chunks};
use async_trait::async_trait;
use hub_core::{
    HubError, SpeechTranscriptionProvider, SttConfig, SttDownloadSummary, SttLiveStreamHandle,
    SttStatusSnapshot, SttStreamEvent, SubtitleFormat, TranscriptWord, TranscriptionInput,
    TranscriptionOutput,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tinyasr::{
    Files, Models, Options, Session, Transcription, Vad, DEFAULT_BEAM, DEFAULT_CONTEXT_SCORE,
};

struct CachedAsrModel {
    model: Arc<Models>,
    last_used: Instant,
}

struct CachedLidModel {
    model: Arc<tinyasr::lid::Model>,
    last_used: Instant,
}

struct CachedVadModel {
    model: Arc<Vad>,
    last_used: Instant,
}

#[derive(Default)]
struct ModelCache {
    /// Key: `(pack_id, with_tinypar)`
    asr: HashMap<(String, bool), CachedAsrModel>,
    lid: Option<CachedLidModel>,
    vad: Option<CachedVadModel>,
}

/// Engine STT cục bộ mặc định dùng `vendor-tinyasr` (Apache-2.0, pure Rust).
#[derive(Clone)]
pub struct TinyAsrProvider {
    hub_home: PathBuf,
    config: Arc<RwLock<SttConfig>>,
    low_resource: Arc<RwLock<bool>>,
    cache: Arc<Mutex<ModelCache>>,
    http: reqwest::Client,
}

impl TinyAsrProvider {
    pub fn new(hub_home: impl Into<PathBuf>, config: SttConfig) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("codex-hub-rs-stt/1.0")
            .build()
            .unwrap_or_default();
        Self {
            hub_home: hub_home.into(),
            config: Arc::new(RwLock::new(config)),
            low_resource: Arc::new(RwLock::new(false)),
            cache: Arc::new(Mutex::new(ModelCache::default())),
            http,
        }
    }

    /// Mở phiên live streaming STT (sẵn sàng cho WebSocket Mic Giai đoạn 4 — luôn tắt `tinypar`).
    pub fn open_live_session(
        &self,
        language: &str,
        context_hints: &[String],
    ) -> Result<(Arc<Models>, String), HubError> {
        let cfg = self.current_config();
        let pack = find_pack_for_language(language).ok_or_else(|| {
            HubError::InvalidRequest(format!("Chưa hỗ trợ gói ngôn ngữ STT cho '{language}'."))
        })?;
        let model = self.load_or_get_asr_model(pack.id, false, cfg.threads.clamp(1, 8))?;
        let _ = context_hints;
        let resolved_lang =
            pick_matching_lang(&model.langs(), language).unwrap_or_else(|| language.to_string());
        Ok((model, resolved_lang))
    }

    /// Helper tạo `tinyasr::Session` từ `(Arc<Models>, lang)`.
    pub fn create_streaming_session<'m>(
        model: &'m Models,
        lang: &str,
    ) -> Result<Session<'m>, HubError> {
        Session::new(
            model,
            lang,
            Options {
                beam: DEFAULT_BEAM,
                low_cpu: false,
                ..Default::default()
            },
        )
        .map_err(|e| HubError::Internal(format!("Không tạo được phiên STT live: {e}")))
    }

    fn current_config(&self) -> SttConfig {
        self.config.read().map(|g| g.clone()).unwrap_or_default()
    }

    fn effective_ttl(&self) -> Duration {
        let cfg = self.current_config();
        let base_secs = cfg.idle_ttl_secs.max(30);
        let low = self.low_resource.read().map(|g| *g).unwrap_or(false);
        let secs = if low { base_secs.min(120) } else { base_secs };
        Duration::from_secs(secs)
    }

    fn loaded_count(&self) -> usize {
        self.cache
            .lock()
            .map(|c| c.asr.len() + usize::from(c.lid.is_some()) + usize::from(c.vad.is_some()))
            .unwrap_or(0)
    }

    fn load_or_get_vad(&self) -> Result<Arc<Vad>, HubError> {
        if let Ok(mut guard) = self.cache.lock() {
            if let Some(cached) = guard.vad.as_mut() {
                cached.last_used = Instant::now();
                return Ok(cached.model.clone());
            }
        }
        let vad_path = stt_models_dir(&self.hub_home).join(FILE_SILERO_VAD);
        let vad_bytes = fs::read(&vad_path).map_err(|_| {
            HubError::InvalidRequest(
                "Thiếu model Silero VAD (silero_vad.onnx). Hãy tải gói 'core' trong Cài đặt → Giọng nói (STT).".to_string(),
            )
        })?;
        let vad = Arc::new(
            Vad::from_onnx(&vad_bytes)
                .map_err(|e| HubError::Internal(format!("Lỗi nạp silero_vad.onnx: {e}")))?,
        );
        if let Ok(mut guard) = self.cache.lock() {
            guard.vad = Some(CachedVadModel {
                model: vad.clone(),
                last_used: Instant::now(),
            });
        }
        Ok(vad)
    }

    fn load_or_get_lid(&self, threads: usize) -> Result<Arc<tinyasr::lid::Model>, HubError> {
        if let Ok(mut guard) = self.cache.lock() {
            if let Some(cached) = guard.lid.as_mut() {
                cached.last_used = Instant::now();
                return Ok(cached.model.clone());
            }
        }
        let dir = stt_models_dir(&self.hub_home);
        let lid_bytes = fs::read(dir.join(FILE_TINYLID)).map_err(|_| {
            HubError::InvalidRequest(
                "Thiếu model nhận diện ngôn ngữ (tinylid.bin). Hãy tải gói 'core' trong Cài đặt → Giọng nói (STT).".to_string(),
            )
        })?;
        let vad_bytes = fs::read(dir.join(FILE_SILERO_VAD)).map_err(|_| {
            HubError::InvalidRequest(
                "Thiếu silero_vad.onnx. Hãy tải gói 'core' trong Cài đặt → Giọng nói (STT)."
                    .to_string(),
            )
        })?;
        let mut lid = tinyasr::lid::Model::from_bytes(&lid_bytes)
            .map_err(|e| HubError::Internal(format!("Lỗi nạp tinylid.bin: {e}")))?;
        lid.set_vad(&vad_bytes)
            .map_err(|e| HubError::Internal(format!("Lỗi gắn VAD vào tinylid: {e}")))?;
        lid.set_threads(threads);
        let arc = Arc::new(lid);
        if let Ok(mut guard) = self.cache.lock() {
            guard.lid = Some(CachedLidModel {
                model: arc.clone(),
                last_used: Instant::now(),
            });
        }
        Ok(arc)
    }

    fn load_or_get_asr_model(
        &self,
        pack_id: &str,
        with_tinypar: bool,
        threads: usize,
    ) -> Result<Arc<Models>, HubError> {
        let key = (pack_id.to_string(), with_tinypar);
        if let Ok(mut guard) = self.cache.lock() {
            if let Some(cached) = guard.asr.get_mut(&key) {
                cached.last_used = Instant::now();
                return Ok(cached.model.clone());
            }
        }

        let spec = find_pack_spec(pack_id).ok_or_else(|| {
            HubError::InvalidRequest(format!("Gói model STT '{pack_id}' không hợp lệ."))
        })?;
        let model_file =
            spec.files.first().copied().ok_or_else(|| {
                HubError::Internal(format!("Gói '{pack_id}' không có tệp model."))
            })?;

        let dir = stt_models_dir(&self.hub_home);
        let asr_path = dir.join(model_file);
        let vad_path = dir.join(FILE_SILERO_VAD);
        if !asr_path.is_file() {
            return Err(HubError::InvalidRequest(format!(
                "Chưa tải gói model STT '{pack_id}' ({model_file}). Hãy tải trong Cài đặt → Giọng nói (STT)."
            )));
        }
        if !vad_path.is_file() {
            return Err(HubError::InvalidRequest(
                "Chưa tải gói lõi 'core' (silero_vad.onnx).".to_string(),
            ));
        }

        let mut model = Models::load_file(&asr_path, &vad_path)
            .map_err(|e| HubError::Internal(format!("Lỗi nạp model STT '{model_file}': {e}")))?;
        model.set_threads(threads);

        if with_tinypar {
            let para_path = dir.join(FILE_TINYPAR);
            if para_path.is_file() {
                let _ = model.set_para_file(Some(&para_path));
            }
        }

        let arc = Arc::new(model);
        if let Ok(mut guard) = self.cache.lock() {
            guard.asr.insert(
                key,
                CachedAsrModel {
                    model: arc.clone(),
                    last_used: Instant::now(),
                },
            );
        }
        Ok(arc)
    }

    fn resolve_language_and_pack(
        &self,
        samples: &[f32],
        requested_lang: Option<&str>,
        threads: usize,
    ) -> Result<(String, Option<f32>, &'static str), HubError> {
        let installed = installed_languages(&self.hub_home);
        if installed.is_empty() {
            return Err(HubError::InvalidRequest(
                "Chưa cài đặt gói ngôn ngữ STT nào. Hãy mở Cài đặt → Giọng nói (STT) hoặc gọi POST /admin/stt/models/download.".to_string(),
            ));
        }

        let req = requested_lang
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        match req.as_deref() {
            None | Some("auto") => {
                if installed.len() == 1 {
                    let only = installed[0].clone();
                    let pack = find_pack_for_language(&only).ok_or_else(|| {
                        HubError::Internal("Không ánh xạ được gói STT.".to_string())
                    })?;
                    return Ok((only, None, pack.id));
                }
                let lid = self.load_or_get_lid(threads)?;
                let cand_refs: Vec<&str> = installed.iter().map(String::as_str).collect();
                if let Some((lang, conf)) = lid.detect(samples, &cand_refs) {
                    if let Some(pack) = find_pack_for_language(&lang) {
                        return Ok((lang, Some(conf), pack.id));
                    }
                }
                let fallback = if installed.iter().any(|l| l == "vi") {
                    "vi".to_string()
                } else {
                    installed[0].clone()
                };
                let pack = find_pack_for_language(&fallback)
                    .ok_or_else(|| HubError::Internal("Không ánh xạ được gói STT.".to_string()))?;
                Ok((fallback, None, pack.id))
            }
            Some(lang_code) => {
                let pack = find_pack_for_language(lang_code).ok_or_else(|| {
                    HubError::InvalidRequest(format!(
                        "Ngôn ngữ STT '{lang_code}' chưa được hỗ trợ (hiện có: {}).",
                        installed.join(", ")
                    ))
                })?;
                if !pack
                    .files
                    .iter()
                    .all(|f| stt_models_dir(&self.hub_home).join(f).is_file())
                {
                    return Err(HubError::InvalidRequest(format!(
                        "Gói ngôn ngữ '{lang_code}' (pack '{}') chưa được tải về máy.",
                        pack.id
                    )));
                }
                let base = lang_code.split(['-', '_']).next().unwrap_or(lang_code);
                Ok((base.to_string(), None, pack.id))
            }
        }
    }

    fn run_transcribe_blocking(
        &self,
        input: TranscriptionInput,
    ) -> Result<TranscriptionOutput, HubError> {
        let started = Instant::now();
        let cfg = self.current_config();
        let threads = cfg.threads.clamp(1, 8);

        let samples = decode_audio_to_16k_mono(&input.audio_bytes, input.file_name.as_deref())?;
        let duration_sec = samples.len() as f32 / TARGET_SAMPLE_RATE as f32;

        let effective_lang = input
            .language
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or(Some(cfg.default_language.as_str()));

        let (lang_code, confidence, pack_id) =
            self.resolve_language_and_pack(&samples, effective_lang, threads)?;

        let ref_script_clean = input
            .reference_script
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // Bắt buộc tắt `tinypar` cho SRT/VTT/JSON/reference_script; chỉ bật khi `format == Text` dài & được yêu cầu.
        let use_tinypar = input.enable_paragraphing
            && input.format == SubtitleFormat::Text
            && ref_script_clean.is_none();

        let model = self.load_or_get_asr_model(pack_id, use_tinypar, threads)?;
        let vad = self.load_or_get_vad()?;
        let model_lang =
            pick_matching_lang(&model.langs(), &lang_code).unwrap_or(lang_code.clone());

        // Gộp context hints từ tham số + từ khóa trích từ `reference_script` (giữ DEFAULT_CONTEXT_SCORE!).
        let mut hints = collect_dedup_hints(&input.context_hints, ref_script_clean);
        hints.truncate(120);
        let hint_refs: Vec<&str> = hints.iter().map(String::as_str).collect();

        // Smart VAD Pre-Chunker cắt trước trần 20s + đệm 0.3s silence ở đuôi mỗi chunk.
        let chunks = smart_vad_chunks(&vad, &samples);
        let mut asr_words: Vec<TranscriptWord> = Vec::new();
        for (start_s, end_s) in chunks {
            let chunk_pcm = slice_chunk_with_tail_silence(&samples, start_s, end_s);
            let offset_sec = start_s as f32 / TARGET_SAMPLE_RATE as f32;

            let mut tx = Transcription::new(&model, &model_lang, DEFAULT_BEAM)
                .map_err(|e| HubError::Internal(format!("Lỗi khởi tạo Transcription: {e}")))?;
            if !hint_refs.is_empty() {
                tx.set_context_phrases(&hint_refs, DEFAULT_CONTEXT_SCORE);
            }
            tx.push(&chunk_pcm);
            tx.finish();

            for piece in tx {
                for w in piece {
                    asr_words.push(TranscriptWord {
                        text: w.text,
                        start: (w.start + offset_sec).max(0.0),
                        end: (w.end + offset_sec).max(w.start + offset_sec + 0.04),
                        join: w.join,
                    });
                }
            }
        }

        // Gióng văn bản chuẩn 100% nếu user cung cấp `reference_script`.
        let (final_words, aligned_to_reference) = if let Some(script) = ref_script_clean {
            (align_words_with_reference_script(&asr_words, script), true)
        } else {
            (asr_words, false)
        };

        let text = if let Some(script) = ref_script_clean {
            script.to_string()
        } else {
            words_to_text(&final_words)
        };

        let segments = build_segments(
            &final_words,
            input.max_chars_per_cue,
            input.max_cue_duration_sec,
        );
        let formatted_output = render_output(
            input.format,
            &model_lang,
            duration_sec,
            &text,
            &segments,
            &final_words,
            aligned_to_reference,
        );

        Ok(TranscriptionOutput {
            engine: "tinyasr".to_string(),
            language: model_lang,
            language_confidence: confidence,
            duration_sec,
            elapsed_ms: started.elapsed().as_millis() as u64,
            text,
            formatted_output,
            format: input.format,
            words: final_words,
            segments,
            aligned_to_reference,
        })
    }
}

fn pick_matching_lang(model_langs: &[&str], target: &str) -> Option<String> {
    let t = target.trim().to_ascii_lowercase();
    let base = t.split(['-', '_']).next().unwrap_or(t.as_str());
    model_langs
        .iter()
        .find(|l| l.eq_ignore_ascii_case(&t))
        .or_else(|| {
            model_langs.iter().find(|l| {
                l.split(['-', '_'])
                    .next()
                    .is_some_and(|b| b.eq_ignore_ascii_case(base))
            })
        })
        .map(|s| (*s).to_string())
}

fn collect_dedup_hints(explicit_hints: &[String], reference_script: Option<&str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.chars().count() < 2 {
            return;
        }
        let key = trimmed.to_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    };
    for h in explicit_hints {
        push(h);
    }
    if let Some(script) = reference_script {
        for term in extract_context_terms(script, 80) {
            push(&term);
        }
    }
    out
}

#[async_trait]
impl SpeechTranscriptionProvider for TinyAsrProvider {
    fn engine_id(&self) -> &'static str {
        "tinyasr"
    }

    fn status(&self) -> SttStatusSnapshot {
        let cfg = self.current_config();
        let packs = inspect_model_packs(&self.hub_home);
        SttStatusSnapshot {
            engine: if cfg.engine.trim().is_empty() {
                "tinyasr".to_string()
            } else {
                cfg.engine
            },
            enabled: cfg.enabled,
            ready: is_stt_ready(&self.hub_home),
            models_dir: stt_models_dir(&self.hub_home).display().to_string(),
            loaded_models_count: self.loaded_count(),
            total_disk_bytes: compute_stt_models_disk_bytes(&self.hub_home),
            default_language: cfg.default_language,
            idle_ttl_secs: cfg.idle_ttl_secs,
            telegram_auto_transcribe: cfg.telegram_auto_transcribe,
            telegram_echo_transcript: cfg.telegram_echo_transcript,
            threads: cfg.threads,
            packs,
        }
    }

    fn update_config(&self, cfg: SttConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = cfg;
        }
    }

    fn update_low_resource(&self, low_resource: bool) {
        if let Ok(mut guard) = self.low_resource.write() {
            *guard = low_resource;
        }
    }

    async fn ensure_default_models(&self) -> Result<SttDownloadSummary, HubError> {
        let packs: Vec<String> = DEFAULT_STT_PACKS.iter().map(|s| (*s).to_string()).collect();
        self.download_packs(packs).await
    }

    async fn download_packs(&self, pack_ids: Vec<String>) -> Result<SttDownloadSummary, HubError> {
        let targets: Vec<String> = if pack_ids.is_empty() {
            DEFAULT_STT_PACKS.iter().map(|s| (*s).to_string()).collect()
        } else {
            let mut v = Vec::new();
            if !pack_ids.iter().any(|p| p.eq_ignore_ascii_case("core")) {
                v.push("core".to_string());
            }
            for p in pack_ids {
                let norm = p.trim().to_ascii_lowercase();
                if !norm.is_empty() && !v.contains(&norm) {
                    v.push(norm);
                }
            }
            v
        };

        let models_dir = stt_models_dir(&self.hub_home);
        let mut downloaded_packs = Vec::new();
        let mut skipped_packs = Vec::new();
        let mut downloaded_files = Vec::new();
        let mut total_bytes_written = 0u64;

        for pack_id in targets {
            let spec = find_pack_spec(&pack_id).ok_or_else(|| {
                HubError::InvalidRequest(format!("Gói model STT '{pack_id}' không tồn tại."))
            })?;
            let mut pack_downloaded_any = false;
            for file_name in spec.files {
                let written =
                    download_and_extract_model_file(&self.http, &models_dir, file_name).await?;
                if written > 0 {
                    pack_downloaded_any = true;
                    downloaded_files.push((*file_name).to_string());
                    total_bytes_written = total_bytes_written.saturating_add(written);
                }
            }
            if pack_downloaded_any {
                downloaded_packs.push(spec.id.to_string());
            } else {
                skipped_packs.push(spec.id.to_string());
            }
        }

        // Xóa cache cũ nếu vừa cập nhật gói.
        if !downloaded_packs.is_empty() {
            if let Ok(mut guard) = self.cache.lock() {
                guard.asr.clear();
                guard.lid = None;
                guard.vad = None;
            }
        }

        Ok(SttDownloadSummary {
            downloaded_packs,
            skipped_packs,
            downloaded_files,
            total_bytes_written,
            status: self.status(),
        })
    }

    async fn delete_pack(&self, pack_id: &str) -> Result<bool, HubError> {
        let removed = delete_model_pack(&self.hub_home, pack_id)?;
        if removed {
            if let Ok(mut guard) = self.cache.lock() {
                if pack_id.eq_ignore_ascii_case("core") {
                    guard.asr.clear();
                    guard.lid = None;
                    guard.vad = None;
                } else {
                    guard
                        .asr
                        .retain(|(id, _), _| !id.eq_ignore_ascii_case(pack_id));
                }
            }
        }
        Ok(removed)
    }

    async fn transcribe(&self, input: TranscriptionInput) -> Result<TranscriptionOutput, HubError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.run_transcribe_blocking(input))
            .await
            .map_err(|e| HubError::Internal(format!("Lỗi thread STT: {e}")))?
    }

    async fn start_live_stream(
        &self,
        language: Option<String>,
        context_hints: Vec<String>,
    ) -> Result<SttLiveStreamHandle, HubError> {
        let cfg = self.current_config();
        let installed = installed_languages(&self.hub_home);
        if installed.is_empty() {
            return Err(HubError::InvalidRequest(
                "Chưa cài đặt gói model STT nào. Hãy tải trong Cài đặt → Giọng nói (STT)."
                    .to_string(),
            ));
        }

        let requested = language
            .as_deref()
            .or(Some(cfg.default_language.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        let target_lang = match requested.as_deref() {
            None | Some("auto") => {
                if installed.iter().any(|l| l == "vi") {
                    "vi".to_string()
                } else if installed.iter().any(|l| l == "en") {
                    "en".to_string()
                } else {
                    installed[0].clone()
                }
            }
            Some(code) => code.split(['-', '_']).next().unwrap_or(code).to_string(),
        };

        let pack = find_pack_for_language(&target_lang).ok_or_else(|| {
            HubError::InvalidRequest(format!("Chưa hỗ trợ gói ngôn ngữ STT '{target_lang}'."))
        })?;
        let pack_id = pack.id.to_string();
        let threads = cfg.threads.clamp(1, 8);
        let this = self.clone();

        // Nạp model không chặn Tokio runtime (luôn tắt `tinypar` cho Mic realtime).
        let model = tokio::task::spawn_blocking(move || {
            this.load_or_get_asr_model(&pack_id, false, threads)
        })
        .await
        .map_err(|e| HubError::Internal(format!("Lỗi join nạp model STT live: {e}")))??;

        let model_lang =
            pick_matching_lang(&model.langs(), &target_lang).unwrap_or(target_lang.clone());
        let (audio_tx, mut audio_rx) = tokio::sync::mpsc::channel::<Vec<f32>>(64);
        let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel::<SttStreamEvent>();

        let hints = collect_dedup_hints(&context_hints, None);
        let cache = self.cache.clone();
        let pack_key = (pack.id.to_string(), false);

        std::thread::spawn(move || {
            let mut session = match Self::create_streaming_session(&model, &model_lang) {
                Ok(s) => s,
                Err(err) => {
                    let _ = event_tx.send(SttStreamEvent::Error {
                        message: err.to_string(),
                    });
                    let _ = event_tx.send(SttStreamEvent::Done);
                    return;
                }
            };
            if !hints.is_empty() {
                let refs: Vec<&str> = hints.iter().take(80).map(String::as_str).collect();
                session.set_context_phrases(&refs, DEFAULT_CONTEXT_SCORE);
            }
            let _ = event_tx.send(SttStreamEvent::Ready {
                language: model_lang.clone(),
            });

            let emit_events = |events: Vec<tinyasr::Event>| {
                for ev in events {
                    match ev {
                        tinyasr::Event::Partial { open, tail } => {
                            let open_words: Vec<TranscriptWord> = open
                                .into_iter()
                                .map(|w| TranscriptWord {
                                    text: w.text,
                                    start: w.start,
                                    end: w.end,
                                    join: w.join,
                                })
                                .collect();
                            let tail_words: Vec<TranscriptWord> = tail
                                .into_iter()
                                .map(|w| TranscriptWord {
                                    text: w.text,
                                    start: w.start,
                                    end: w.end,
                                    join: w.join,
                                })
                                .collect();
                            let _ = event_tx.send(SttStreamEvent::Partial {
                                open: words_to_text(&open_words),
                                tail: words_to_text(&tail_words),
                            });
                        }
                        tinyasr::Event::Commit(words) => {
                            let tw: Vec<TranscriptWord> = words
                                .into_iter()
                                .map(|w| TranscriptWord {
                                    text: w.text,
                                    start: w.start,
                                    end: w.end,
                                    join: w.join,
                                })
                                .collect();
                            let text = words_to_text(&tw);
                            if !text.trim().is_empty() {
                                let _ = event_tx.send(SttStreamEvent::Commit { text });
                            }
                        }
                        tinyasr::Event::Replace(words) => {
                            let tw: Vec<TranscriptWord> = words
                                .into_iter()
                                .map(|w| TranscriptWord {
                                    text: w.text,
                                    start: w.start,
                                    end: w.end,
                                    join: w.join,
                                })
                                .collect();
                            let text = words_to_text(&tw);
                            if !text.trim().is_empty() {
                                let _ = event_tx.send(SttStreamEvent::Commit { text });
                            }
                        }
                        tinyasr::Event::Eou { .. } => {}
                    }
                }
            };

            while let Some(chunk) = audio_rx.blocking_recv() {
                if let Ok(mut guard) = cache.lock() {
                    if let Some(entry) = guard.asr.get_mut(&pack_key) {
                        entry.last_used = Instant::now();
                    }
                }
                if chunk.is_empty() {
                    break;
                }
                emit_events(session.push(&chunk));
            }
            emit_events(session.finish());
            let _ = event_tx.send(SttStreamEvent::Done);
        });

        Ok(SttLiveStreamHandle { audio_tx, event_rx })
    }

    async fn evict_idle_models(&self) -> usize {
        let ttl = self.effective_ttl();
        let now = Instant::now();
        let mut evicted = 0usize;
        if let Ok(mut guard) = self.cache.lock() {
            let before = guard.asr.len();
            guard
                .asr
                .retain(|_, v| now.duration_since(v.last_used) < ttl);
            evicted += before.saturating_sub(guard.asr.len());

            if guard
                .lid
                .as_ref()
                .is_some_and(|v| now.duration_since(v.last_used) >= ttl)
            {
                guard.lid = None;
                evicted += 1;
            }
            if guard
                .vad
                .as_ref()
                .is_some_and(|v| now.duration_since(v.last_used) >= ttl)
            {
                guard.vad = None;
                evicted += 1;
            }
        }
        evicted
    }
}

/// Helper nội bộ dùng cho test thực tế trực tiếp từ đường dẫn thư mục model có sẵn.
pub fn load_models_from_dir(
    dir: &Path,
    asr_file: &str,
    threads: usize,
) -> Result<Models, HubError> {
    let asr_bytes = fs::read(dir.join(asr_file))?;
    let vad_bytes = fs::read(dir.join(FILE_SILERO_VAD))?;
    let mut m = Models::load(Files {
        asr: &asr_bytes,
        vad: &vad_bytes,
    })
    .map_err(|e| HubError::Internal(format!("Lỗi nạp model từ dir: {e}")))?;
    m.set_threads(threads);
    Ok(m)
}
