//! Lõi nhận dạng giọng nói cục bộ (`Speech-to-Text`) dựa trên `vendor-tinyasr` (Apache-2.0).

pub mod align;
pub mod audio_decode;
pub mod engine;
pub mod model_store;
pub mod subtitle;
pub mod vad_chunker;

pub use align::{align_words_with_reference_script, extract_context_terms};
pub use audio_decode::{decode_audio_to_16k_mono, resample_to_16k, TARGET_SAMPLE_RATE};
pub use engine::{load_models_from_dir, TinyAsrProvider};
pub use model_store::{
    compute_stt_models_disk_bytes, delete_model_pack, find_pack_for_language, find_pack_spec,
    inspect_model_packs, installed_languages, is_stt_ready, stt_models_dir, DEFAULT_STT_PACKS,
    FILE_EN_MODEL, FILE_SILERO_VAD, FILE_TINYLID, FILE_TINYPAR, FILE_VI_MODEL, PACK_CORE, PACK_EN,
    PACK_VI, STT_MODELS_REL_DIR, STT_MODEL_PACKS,
};
pub use subtitle::{
    build_segments, format_srt, format_verbose_json, format_vtt, render_output, words_to_text,
};
pub use vad_chunker::{
    slice_chunk_with_tail_silence, smart_vad_chunks, CHUNK_TAIL_SILENCE_SAMPLES, VAD_FRAME_SAMPLES,
};
