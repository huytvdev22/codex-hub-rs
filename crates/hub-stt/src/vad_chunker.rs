//! Smart VAD Pre-Chunker: dùng Silero VAD cắt audio dài tại khoảng lặng tự nhiên
//! trước trần cứng 20s và đệm 0.3s silence ở đuôi mỗi chunk để tránh mất/dư chữ mép cắt.

use tinyasr::{Vad, VadState, SAMPLE_RATE};

/// Độ dài 1 frame Silero VAD (512 mẫu = 32 ms ở 16 kHz).
pub const VAD_FRAME_SAMPLES: usize = 512;
/// Đệm im lặng thêm vào cuối mỗi chunk (0.3s = 4.800 mẫu ở 16 kHz).
pub const CHUNK_TAIL_SILENCE_SAMPLES: usize = (SAMPLE_RATE as usize * 3) / 10;

/// Quét toàn bộ PCM mono 16 kHz bằng Silero VAD và trả về danh sách khoảng `(start_sample, end_sample)`.
///
/// - Nếu audio <= 16s: giữ nguyên 1 chunk duy nhất.
/// - Nếu audio dài hơn: ưu tiên khoảng lặng liên tục >= 256 ms (`prob < 0.35`) trong cửa sổ `[8s, 16s]`.
/// - Nếu người nói không ngừng nghỉ: fallback trung bình trượt xác suất thấp nhất trong `[8s, 18s]`.
pub fn smart_vad_chunks(vad: &Vad, samples: &[f32]) -> Vec<(usize, usize)> {
    if samples.is_empty() {
        return Vec::new();
    }
    let min_frames = (8.0 * SAMPLE_RATE as f32 / VAD_FRAME_SAMPLES as f32) as usize;
    let max_frames = (16.0 * SAMPLE_RATE as f32 / VAD_FRAME_SAMPLES as f32) as usize;
    let hard_frames = (18.0 * SAMPLE_RATE as f32 / VAD_FRAME_SAMPLES as f32) as usize;
    let quiet_run_frames = 8usize; // 8 * 32 ms = 256 ms

    let n_frames = samples.len() / VAD_FRAME_SAMPLES;
    if n_frames <= max_frames {
        return vec![(0, samples.len())];
    }

    let mut st = VadState::new();
    let mut probs = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let start = f * VAD_FRAME_SAMPLES;
        let end = start + VAD_FRAME_SAMPLES;
        let p = vad.chunk(&mut st, &samples[start..end]);
        probs.push(p);
    }

    let mut chunks = Vec::new();
    let mut start_f = 0usize;
    while start_f < n_frames {
        if n_frames - start_f <= max_frames {
            chunks.push((start_f * VAD_FRAME_SAMPLES, samples.len()));
            break;
        }
        let search_lo = (start_f + min_frames).min(n_frames);
        let search_hi = (start_f + max_frames).min(n_frames);
        let mut best_cut: Option<(f32, usize)> = None;

        // 1. Tìm thung lũng lặng liên tục >= 256 ms.
        let mut run = 0usize;
        let mut run_sum = 0.0f32;
        for (f, &prob) in probs.iter().enumerate().take(search_hi).skip(search_lo) {
            if prob < 0.35 {
                run += 1;
                run_sum += prob;
                if run >= quiet_run_frames {
                    let mid = f + 1 - run / 2;
                    let avg = run_sum / run as f32;
                    if best_cut.is_none_or(|(bp, _)| avg < bp) {
                        best_cut = Some((avg, mid));
                    }
                }
            } else {
                run = 0;
                run_sum = 0.0;
            }
        }

        // 2. Fallback: cửa sổ 4 frame (~128 ms) có xác suất tiếng nói trung bình thấp nhất trong [8s, 18s].
        let cut_f = if let Some((_, mid)) = best_cut {
            mid
        } else {
            let hi2 = (start_f + hard_frames).min(n_frames);
            let mut best = (f32::MAX, search_hi);
            for f in search_lo..hi2 {
                let end = (f + 4).min(n_frames);
                let len = end.saturating_sub(f).max(1);
                let avg = probs[f..end].iter().sum::<f32>() / len as f32;
                if avg < best.0 {
                    best = (avg, (f + end) / 2);
                }
            }
            best.1
        };

        let cut_s = (cut_f * VAD_FRAME_SAMPLES).min(samples.len());
        let start_s = start_f * VAD_FRAME_SAMPLES;
        if cut_s > start_s {
            chunks.push((start_s, cut_s));
        }
        start_f = cut_f.max(start_f + 1);
    }

    chunks
}

/// Tạo bản sao chunk kèm đệm `0.3s` silence ở đuôi.
pub fn slice_chunk_with_tail_silence(samples: &[f32], start: usize, end: usize) -> Vec<f32> {
    let lo = start.min(samples.len());
    let hi = end.clamp(lo, samples.len());
    let mut buf = Vec::with_capacity((hi - lo) + CHUNK_TAIL_SILENCE_SAMPLES);
    buf.extend_from_slice(&samples[lo..hi]);
    buf.resize(buf.len() + CHUNK_TAIL_SILENCE_SAMPLES, 0.0);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_tail_with_300ms_silence() {
        let src = vec![0.5f32; 100];
        let out = slice_chunk_with_tail_silence(&src, 10, 60);
        assert_eq!(out.len(), 50 + CHUNK_TAIL_SILENCE_SAMPLES);
        assert_eq!(CHUNK_TAIL_SILENCE_SAMPLES, 4800);
        assert!(out[..50].iter().all(|&v| (v - 0.5).abs() < f32::EPSILON));
        assert!(out[50..].iter().all(|&v| v == 0.0));
    }
}
