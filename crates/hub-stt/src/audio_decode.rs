//! Giải mã đa định dạng âm thanh về PCM `f32` mono `16_000 Hz` 100% Pure Rust:
//! - WAV (PCM 16/24/32-bit, Float32) trực tiếp
//! - Ogg Opus (`.oga` / `.opus` của Telegram Voice) bằng `opus-pure` (zero C dep)
//! - MP3, FLAC, Ogg Vorbis, AAC/M4A/MP4 bằng `symphonia`
//! - Fallback tùy chọn qua `ffmpeg` nếu gặp video container/codec hiếm (vd `video_note` `.mp4`)

use hub_core::{silent_command, HubError};
use opus_pure::{OggOpusReader, Trim, MAX_PACKET_SAMPLES};
use std::io::Cursor;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tinyasr::SAMPLE_RATE;

/// Tần số mẫu mục tiêu của `tinyasr`.
pub const TARGET_SAMPLE_RATE: u32 = SAMPLE_RATE;

/// Kiểm tra byte đầu có phải container Ogg chứa stream `OpusHead` hay không.
fn is_ogg_opus(bytes: &[u8]) -> bool {
    if bytes.len() < 36 || &bytes[0..4] != b"OggS" {
        return false;
    }
    let window = &bytes[..bytes.len().min(256)];
    window.windows(8).any(|w| w == b"OpusHead")
}

/// Giải mã bytes âm thanh sang PCM `f32` mono `16 kHz` (biên độ chuẩn hóa `[-1.0, 1.0]`).
pub fn decode_audio_to_16k_mono(
    bytes: &[u8],
    file_name: Option<&str>,
) -> Result<Vec<f32>, HubError> {
    if bytes.is_empty() {
        return Err(HubError::InvalidRequest(
            "Tệp âm thanh rỗng (0 byte).".to_string(),
        ));
    }

    // 1. Ogg Opus (ưu tiên cho voice note Telegram `.oga` / `.opus`).
    if is_ogg_opus(bytes) {
        if let Ok(samples) = decode_ogg_opus_to_16k_mono(bytes) {
            return Ok(samples);
        }
    }

    // 2. WAV trực tiếp (nhanh nhất, không overhead demux).
    if bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        if let Ok(samples) = decode_wav_to_16k_mono(bytes) {
            return Ok(samples);
        }
    }

    // 3. Symphonia (MP3, FLAC, Ogg Vorbis, AAC/M4A/MP4, WAV khác).
    let symphonia_err = match decode_with_symphonia(bytes, file_name) {
        Ok(samples) => return Ok(samples),
        Err(err) => err,
    };

    // 4. Fallback `ffmpeg` nếu có trên máy (chủ yếu cho `video_note` `.mp4` hoặc codec đặc biệt).
    match decode_with_ffmpeg_fallback(bytes, file_name) {
        Ok(samples) => Ok(samples),
        Err(ffmpeg_err) => Err(HubError::InvalidRequest(format!(
            "Không giải mã được tệp âm thanh (symphonia: {symphonia_err}; ffmpeg fallback: {ffmpeg_err})."
        ))),
    }
}

fn decode_ogg_opus_to_16k_mono(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let mut reader = OggOpusReader::new_strict(Cursor::new(bytes))
        .or_else(|_| OggOpusReader::new(Cursor::new(bytes)))
        .map_err(|e| format!("OggOpusReader: {e}"))?;
    let channels = (reader.head().channel_count as usize).max(1);
    let mut decoder = reader
        .head()
        .decoder(TARGET_SAMPLE_RATE as i32)
        .map_err(|e| format!("OpusDecoder: {e}"))?;
    let mut trim = Trim::new(reader.head(), TARGET_SAMPLE_RATE as i32, channels)
        .map_err(|e| format!("OpusTrim: {e}"))?;

    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut mono = Vec::new();

    for packet in reader.packets() {
        let packet = packet.map_err(|e| format!("Opus packet: {e}"))?;
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(|e| format!("Opus decode: {e}"))?;
        let kept = trim.keep(&packet, &block[..n * channels]);
        append_downmixed_mono(kept, channels, &mut mono);
    }

    if mono.is_empty() {
        return Err("Stream Ogg Opus không chứa mẫu âm thanh nào.".to_string());
    }
    Ok(mono)
}

fn decode_wav_to_16k_mono(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let mut off = 12usize;
    let mut channels = 1u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 16u16;
    let mut audio_format = 1u16;
    let mut data_slice: Option<&[u8]> = None;

    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let size = u32::from_le_bytes([
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]) as usize;
        off += 8;
        let end = off.saturating_add(size).min(bytes.len());
        if id == b"fmt " && size >= 16 {
            audio_format = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
            channels = u16::from_le_bytes([bytes[off + 2], bytes[off + 3]]).max(1);
            sample_rate = u32::from_le_bytes([
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ]);
            bits_per_sample = u16::from_le_bytes([bytes[off + 14], bytes[off + 15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[off..end]);
            break;
        }
        off = end.saturating_add(size % 2);
    }

    if sample_rate == 0 {
        return Err("Thiếu sample rate trong WAV header.".to_string());
    }
    let data = data_slice.ok_or_else(|| "Thiếu chunk 'data' trong WAV.".to_string())?;
    let ch = channels as usize;
    let mut mono = Vec::new();

    if audio_format == 1 && bits_per_sample == 16 {
        let frame_bytes = 2 * ch;
        mono.reserve(data.len() / frame_bytes.max(1));
        for frame in data.chunks_exact(frame_bytes) {
            let mut sum = 0.0f32;
            for c in 0..ch {
                let s = i16::from_le_bytes([frame[c * 2], frame[c * 2 + 1]]);
                sum += s as f32 / 32768.0;
            }
            mono.push((sum / ch as f32).clamp(-1.0, 1.0));
        }
    } else if audio_format == 1 && bits_per_sample == 24 {
        let frame_bytes = 3 * ch;
        mono.reserve(data.len() / frame_bytes.max(1));
        for frame in data.chunks_exact(frame_bytes) {
            let mut sum = 0.0f32;
            for c in 0..ch {
                let b0 = frame[c * 3] as i32;
                let b1 = frame[c * 3 + 1] as i32;
                let b2 = frame[c * 3 + 2] as i32;
                let raw = (b0 | (b1 << 8) | (b2 << 16)) << 8 >> 8;
                sum += raw as f32 / 8_388_608.0;
            }
            mono.push((sum / ch as f32).clamp(-1.0, 1.0));
        }
    } else if audio_format == 1 && bits_per_sample == 32 {
        let frame_bytes = 4 * ch;
        mono.reserve(data.len() / frame_bytes.max(1));
        for frame in data.chunks_exact(frame_bytes) {
            let mut sum = 0.0f32;
            for c in 0..ch {
                let s = i32::from_le_bytes([
                    frame[c * 4],
                    frame[c * 4 + 1],
                    frame[c * 4 + 2],
                    frame[c * 4 + 3],
                ]);
                sum += s as f32 / 2_147_483_648.0;
            }
            mono.push((sum / ch as f32).clamp(-1.0, 1.0));
        }
    } else if audio_format == 3 && bits_per_sample == 32 {
        let frame_bytes = 4 * ch;
        mono.reserve(data.len() / frame_bytes.max(1));
        for frame in data.chunks_exact(frame_bytes) {
            let mut sum = 0.0f32;
            for c in 0..ch {
                let s = f32::from_le_bytes([
                    frame[c * 4],
                    frame[c * 4 + 1],
                    frame[c * 4 + 2],
                    frame[c * 4 + 3],
                ]);
                sum += s;
            }
            mono.push((sum / ch as f32).clamp(-1.0, 1.0));
        }
    } else {
        return Err(format!(
            "Định dạng WAV chưa hỗ trợ trực tiếp (format={audio_format}, bits={bits_per_sample})."
        ));
    }

    if mono.is_empty() {
        return Err("Tệp WAV không có mẫu âm thanh.".to_string());
    }
    Ok(resample_to_16k(&mono, sample_rate))
}

fn decode_with_symphonia(bytes: &[u8], file_name: Option<&str>) -> Result<Vec<f32>, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = file_name
        .and_then(|n| Path::new(n).extension())
        .and_then(|e| e.to_str())
    {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("probe: {e}"))?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "Không tìm thấy audio track.".to_string())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let mut src_rate = codec_params.sample_rate.unwrap_or(TARGET_SAMPLE_RATE);

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("codec: {e}"))?;

    let mut mono = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(_)) => continue,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => return Err(format!("decode: {e}")),
        };
        let spec = *decoded.spec();
        src_rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let buf = sample_buf
            .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        if buf.capacity() < frames * channels {
            *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        append_downmixed_mono(buf.samples(), channels, &mut mono);
    }

    if mono.is_empty() {
        return Err("Không giải mã được mẫu âm thanh nào.".to_string());
    }
    Ok(resample_to_16k(&mono, src_rate))
}

fn decode_with_ffmpeg_fallback(bytes: &[u8], file_name: Option<&str>) -> Result<Vec<f32>, String> {
    let ext = file_name
        .and_then(|n| Path::new(n).extension())
        .and_then(|e| e.to_str())
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    let tmp_in = std::env::temp_dir().join(format!(
        "codex-hub-stt-{}.{ext}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::write(&tmp_in, bytes).map_err(|e| format!("ghi tệp tạm lỗi: {e}"))?;

    let output = silent_command("ffmpeg")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-i")
        .arg(&tmp_in)
        .arg("-ar")
        .arg(TARGET_SAMPLE_RATE.to_string())
        .arg("-ac")
        .arg("1")
        .arg("-f")
        .arg("f32le")
        .arg("pipe:1")
        .output();
    let _ = std::fs::remove_file(&tmp_in);

    let out = output.map_err(|e| format!("ffmpeg không khả dụng: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg thoát với mã {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if out.stdout.len() < 4 {
        return Err("ffmpeg trả về dữ liệu rỗng.".to_string());
    }
    let mut samples = Vec::with_capacity(out.stdout.len() / 4);
    for chunk in out.stdout.as_chunks::<4>().0 {
        samples.push(f32::from_le_bytes(*chunk).clamp(-1.0, 1.0));
    }
    Ok(samples)
}

fn append_downmixed_mono(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels <= 1 {
        out.extend(interleaved.iter().map(|v| v.clamp(-1.0, 1.0)));
        return;
    }
    out.reserve(interleaved.len() / channels);
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        out.push((sum / channels as f32).clamp(-1.0, 1.0));
    }
}

/// Resample tuyến tính kèm lọc thông thấp nhẹ (3-tap) khi giảm tần số mẫu về `16_000 Hz`.
pub fn resample_to_16k(samples: &[f32], src_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || src_rate == TARGET_SAMPLE_RATE {
        return samples.to_vec();
    }
    let filtered: std::borrow::Cow<'_, [f32]> =
        if src_rate > TARGET_SAMPLE_RATE * 3 / 2 && samples.len() >= 3 {
            let mut lp = Vec::with_capacity(samples.len());
            lp.push(samples[0]);
            for i in 1..samples.len() - 1 {
                lp.push(0.25 * samples[i - 1] + 0.5 * samples[i] + 0.25 * samples[i + 1]);
            }
            lp.push(samples[samples.len() - 1]);
            std::borrow::Cow::Owned(lp)
        } else {
            std::borrow::Cow::Borrowed(samples)
        };

    let ratio = src_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = ((filtered.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        if idx + 1 < filtered.len() {
            let v = filtered[idx] * (1.0 - frac) + filtered[idx + 1] * frac;
            out.push(v.clamp(-1.0, 1.0));
        } else if idx < filtered.len() {
            out.push(filtered[idx].clamp(-1.0, 1.0));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OpusEncoder};

    fn make_sine_wav(sample_rate: u32, channels: u16, duration_sec: f32) -> Vec<u8> {
        let frames = (sample_rate as f32 * duration_sec) as usize;
        let data_len = frames * channels as usize * 2;
        let mut buf = Vec::with_capacity(44 + data_len);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * channels as u32 * 2).to_le_bytes());
        buf.extend_from_slice(&(channels * 2).to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&(data_len as u32).to_le_bytes());
        for i in 0..frames {
            let v =
                (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin() * 0.4;
            let s = (v * 32767.0) as i16;
            for _ in 0..channels {
                buf.extend_from_slice(&s.to_le_bytes());
            }
        }
        buf
    }

    #[test]
    fn decodes_wav_16k_mono_and_44k_stereo() {
        let wav16 = make_sine_wav(16_000, 1, 0.5);
        let pcm16 = decode_audio_to_16k_mono(&wav16, Some("a.wav")).unwrap();
        assert_eq!(pcm16.len(), 8_000);

        let wav44 = make_sine_wav(44_100, 2, 0.5);
        let pcm44 = decode_audio_to_16k_mono(&wav44, Some("b.wav")).unwrap();
        assert!((pcm44.len() as i32 - 8_000).abs() <= 5);
    }

    #[test]
    fn decodes_telegram_ogg_opus_to_16k_mono() {
        let src: Vec<f32> = (0..24_000)
            .map(|i| (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 48_000.0).sin() * 0.35)
            .collect();
        let mut enc = OpusEncoder::new(48_000, 1, Application::Voip).unwrap();
        let mut ogg_bytes = Vec::new();
        enc.encode_ogg(&src, &mut ogg_bytes).unwrap();
        assert!(is_ogg_opus(&ogg_bytes));

        let pcm = decode_audio_to_16k_mono(&ogg_bytes, Some("voice.oga")).unwrap();
        assert!((pcm.len() as i32 - 8_000).abs() <= 200);
    }
}
