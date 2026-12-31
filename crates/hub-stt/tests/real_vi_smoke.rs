//! Bài kiểm thử tích hợp thực tế trên file audio Tiếng Việt (skip tự động nếu không có model cục bộ).

use hub_core::{SpeechTranscriptionProvider, SttConfig, SubtitleFormat, TranscriptionInput};
use hub_stt::TinyAsrProvider;
use std::fs;
use std::path::Path;

#[tokio::test]
#[ignore = "chạy thủ công khi có audio/model mẫu cục bộ"]
async fn real_vi_audio_smart_vad_context_and_reference_script_srt() {
    let Ok(base_dir) = std::env::var("CODEX_HUB_STT_SMOKE_DIR") else {
        eprintln!("Bỏ qua vì chưa đặt biến môi trường CODEX_HUB_STT_SMOKE_DIR.");
        return;
    };
    let base = Path::new(&base_dir);
    let model_src = base.join("models");
    let wav_path = base.join("sample_vi_16k.wav");
    let script_path = base.join("script_vi.txt");
    if !model_src.join("vi.tzf").is_file() || !wav_path.is_file() {
        eprintln!("Bỏ qua vì thiếu tệp mẫu.");
        return;
    }

    let tmp_home =
        std::env::temp_dir().join(format!("codex-hub-stt-real-{}", uuid::Uuid::new_v4()));
    let dst_models = tmp_home.join("models/asr");
    fs::create_dir_all(&dst_models).unwrap();
    for f in ["silero_vad.onnx", "tinylid.bin", "tinypar.tpar", "vi.tzf"] {
        let src = model_src.join(f);
        if src.is_file() {
            fs::copy(src, dst_models.join(f)).unwrap();
        }
    }

    let cfg = SttConfig {
        enabled: true,
        threads: 4,
        ..Default::default()
    };
    let provider = TinyAsrProvider::new(&tmp_home, cfg);
    assert!(provider.status().ready);

    let audio_bytes = fs::read(&wav_path).unwrap();
    let script = fs::read_to_string(&script_path).unwrap();

    // 1. Không truyền reference_script (chỉ ContextGraph mặc định với từ khóa kỹ thuật)
    let out_auto = provider
        .transcribe(TranscriptionInput {
            audio_bytes: audio_bytes.clone(),
            file_name: Some("sample_vi_16k.wav".into()),
            language: Some("auto".into()),
            format: SubtitleFormat::Srt,
            context_hints: vec![
                "Codex Hub".into(),
                "endpoint".into(),
                "routes".into(),
                "Telegram".into(),
                "SRT".into(),
                "build".into(),
                "commit".into(),
            ],
            reference_script: None,
            enable_paragraphing: false,
            max_chars_per_cue: Some(82),
            max_cue_duration_sec: Some(6.0),
        })
        .await
        .unwrap();

    println!(
        "=== AUTO (no ref) lang={} conf={:?} dur={:.2}s elapsed={}ms cues={} ===",
        out_auto.language,
        out_auto.language_confidence,
        out_auto.duration_sec,
        out_auto.elapsed_ms,
        out_auto.segments.len()
    );
    println!("{}", out_auto.formatted_output);

    // 2. Có reference_script -> gióng 100% văn bản chuẩn vào timestamps
    let out_ref = provider
        .transcribe(TranscriptionInput {
            audio_bytes,
            file_name: Some("sample_vi_16k.wav".into()),
            language: Some("vi".into()),
            format: SubtitleFormat::Srt,
            context_hints: Vec::new(),
            reference_script: Some(script.trim().to_string()),
            enable_paragraphing: false,
            max_chars_per_cue: Some(82),
            max_cue_duration_sec: Some(6.0),
        })
        .await
        .unwrap();

    assert!(out_ref.aligned_to_reference);
    assert_eq!(out_ref.text.trim(), script.trim());
    for pair in out_ref.segments.windows(2) {
        assert!(pair[1].start >= pair[0].end, "SRT overlap: {:?}", pair);
    }
    println!(
        "=== ALIGNED (with ref) elapsed={}ms cues={} words={} ===",
        out_ref.elapsed_ms,
        out_ref.segments.len(),
        out_ref.words.len()
    );
    println!("{}", out_ref.formatted_output);

    let evicted = provider.evict_idle_models().await;
    assert_eq!(evicted, 0, "mới dùng xong chưa được evict");
    let _ = fs::remove_dir_all(&tmp_home);
}
