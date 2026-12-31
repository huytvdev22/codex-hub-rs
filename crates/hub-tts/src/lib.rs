//! Crate quản lý Text-to-Speech cục bộ on-demand (`VieNeu-TTS-Rust` sidecar).
//! Không kéo theo dependency ML nặng (`candle`, `ort`, ...) vào binary `codex-hub`.

pub mod engine;
pub mod installer;
pub mod markdown_speech;

pub use engine::VieNeuTtsProvider;
pub use installer::{
    compute_tts_disk_bytes, install_binary_and_model, is_binary_installed, is_model_installed,
    load_voices_catalog, normalize_tts_model, tts_root_dir, validate_safe_archive_rel_path,
    verify_sha256_hex, vieneu_binary_path, PlatformAsset, VIENEU_RELEASE_TAG,
};
pub use markdown_speech::markdown_to_speech;
