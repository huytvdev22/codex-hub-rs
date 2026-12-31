//! Trích xuất từ khóa cho `ContextGraph` và đối sánh chuỗi (sequence alignment)
//! giữa văn bản ASR với kịch bản gốc (`reference_script`) để xuất `.srt` chính xác 100%.

use hub_core::TranscriptWord;
use std::collections::HashSet;

const MAX_FULL_DP_CELLS: usize = 2_250_000; // ~1500 x 1500 ô DP tối đa cho 1 lần chạy.
const WINDOW_REF_WORDS: usize = 600;

/// Trích danh sách thuật ngữ, tên riêng, từ viết hoa, từ có số/gạch nối/chấm để bơm vào `ContextGraph`.
pub fn extract_context_terms(script: &str, max_terms: usize) -> Vec<String> {
    if max_terms == 0 {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut terms = Vec::new();

    for raw in script.split_whitespace() {
        let cleaned = raw
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
            .trim_matches('.');
        if cleaned.chars().count() < 2 {
            continue;
        }
        let has_upper = cleaned.chars().any(|c| c.is_uppercase());
        let has_ascii_alpha = cleaned.chars().any(|c| c.is_ascii_alphabetic());
        let has_non_ascii = !cleaned.is_ascii();
        let has_special = cleaned.contains('.') || cleaned.contains('_') || cleaned.contains('-');
        let is_likely_term = has_special
            || (has_ascii_alpha && !has_non_ascii && cleaned.chars().count() >= 3)
            || has_upper;
        if !is_likely_term {
            continue;
        }
        let key = cleaned.to_lowercase();
        if seen.insert(key) {
            terms.push(cleaned.to_string());
            if terms.len() >= max_terms {
                break;
            }
        }
    }
    terms
}

/// Chuẩn hóa 1 từ để so khớp (chữ thường, bỏ dấu câu hai đầu).
fn normalize_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Tách danh sách từ gốc của `reference_script` (giữ nguyên chữ hoa và dấu câu gắn liền).
fn tokenize_reference(script: &str) -> Vec<String> {
    script
        .split_whitespace()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Gióng 100% chuỗi từ trong `reference_script` vào timestamps của `asr_words`.
///
/// - Các từ khớp (chính xác hoặc tương đồng ký tự) nhận trực tiếp `(start, end)` từ ASR.
/// - Các từ không khớp hoặc bị bỏ sót được nội suy tuyến tính giữa 2 mốc khớp gần nhất,
///   đảm bảo đầu ra luôn chứa chính xác từng từ của `reference_script` với timestamp đơn điệu tăng.
pub fn align_words_with_reference_script(
    asr_words: &[TranscriptWord],
    reference_script: &str,
) -> Vec<TranscriptWord> {
    let ref_tokens = tokenize_reference(reference_script);
    if ref_tokens.is_empty() {
        return asr_words.to_vec();
    }
    if asr_words.is_empty() {
        let mut t = 0.0f32;
        return ref_tokens
            .into_iter()
            .map(|text| {
                let dur = (text.chars().count().max(2) as f32 * 0.06).clamp(0.16, 0.55);
                let start = t;
                let end = start + dur;
                t = end + 0.02;
                TranscriptWord {
                    text,
                    start,
                    end,
                    join: false,
                }
            })
            .collect();
    }

    let ref_norm: Vec<String> = ref_tokens.iter().map(|s| normalize_token(s)).collect();
    let asr_norm: Vec<String> = asr_words.iter().map(|w| normalize_token(&w.text)).collect();

    // Tính ánh xạ ref_idx -> Option<asr_idx> theo DP (hoặc chia cửa sổ khi tệp quá dài).
    let mapping = if ref_norm.len().saturating_mul(asr_norm.len()) <= MAX_FULL_DP_CELLS {
        dp_align(&ref_norm, &asr_norm)
    } else {
        windowed_align(&ref_norm, &asr_norm)
    };

    // Nội suy timestamps cho các từ chưa khớp.
    let first_start = asr_words.first().map(|w| w.start).unwrap_or(0.0).max(0.0);
    let last_end = asr_words
        .last()
        .map(|w| w.end)
        .unwrap_or(first_start + ref_tokens.len() as f32 * 0.25)
        .max(first_start + 0.12);

    let n = ref_tokens.len();
    let mut anchors: Vec<Option<(f32, f32)>> = mapping
        .iter()
        .map(|opt| {
            opt.and_then(|ai| asr_words.get(ai))
                .map(|w| (w.start, w.end))
        })
        .collect();

    // Gán biên tạm thời để nội suy tuyến tính không bị trôi.
    let mut result = vec![(0.0f32, 0.0f32); n];
    let mut i = 0usize;
    while i < n {
        if let Some(span) = anchors[i].take() {
            result[i] = span;
            i += 1;
            continue;
        }
        let gap_start = i;
        while i < n && anchors[i].is_none() {
            i += 1;
        }
        let gap_end = i;
        let t_lo = if gap_start > 0 {
            result[gap_start - 1].1
        } else {
            first_start
        };
        let t_hi = if gap_end < n {
            anchors[gap_end].map(|s| s.0).unwrap_or(last_end)
        } else {
            last_end
        }
        .max(t_lo + 0.08 * (gap_end - gap_start) as f32);

        let weights: Vec<f32> = ref_tokens[gap_start..gap_end]
            .iter()
            .map(|t| t.chars().count().max(1) as f32)
            .collect();
        let w_sum: f32 = weights.iter().sum::<f32>().max(1.0);
        let mut cursor = t_lo;
        for (offset, w) in weights.into_iter().enumerate() {
            let dur = (t_hi - t_lo) * (w / w_sum);
            let s = cursor;
            let e = (cursor + dur).max(s + 0.04);
            result[gap_start + offset] = (s, e);
            cursor = e;
        }
    }

    // Đảm bảo timestamps đơn điệu không chồng lấn.
    let mut prev_end = 0.0f32;
    ref_tokens
        .into_iter()
        .zip(result)
        .map(|(text, (mut start, mut end))| {
            if start < prev_end {
                start = prev_end;
            }
            if end < start + 0.04 {
                end = start + 0.04;
            }
            prev_end = end;
            TranscriptWord {
                text,
                start,
                end,
                join: false,
            }
        })
        .collect()
}

fn similarity_score(a: &str, b: &str) -> i32 {
    if a.is_empty() && b.is_empty() {
        return 0;
    }
    if a == b {
        return 4;
    }
    if a.is_empty() || b.is_empty() {
        return -2;
    }
    // So khớp mờ nhẹ cho trường hợp lệch nhỏ như "route" vs "routes" hoặc "endpoint" vs "point".
    if a.contains(b) || b.contains(a) {
        let min_len = a.chars().count().min(b.chars().count());
        let max_len = a.chars().count().max(b.chars().count()).max(1);
        if min_len * 4 >= max_len * 3 {
            return 2;
        }
    }
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(ca, cb)| ca == cb)
        .count();
    let max_len = a.chars().count().max(b.chars().count()).max(1);
    if prefix * 3 >= max_len * 2 {
        return 1;
    }
    -2
}

/// Needleman-Wunsch alignment trả về ánh xạ `ref_idx -> Option<asr_idx>`.
fn dp_align(ref_norm: &[String], asr_norm: &[String]) -> Vec<Option<usize>> {
    let r = ref_norm.len();
    let a = asr_norm.len();
    let cols = a + 1;
    let mut dp = vec![0i32; (r + 1) * cols];
    // 1 = diag, 2 = up (skip ref), 3 = left (skip asr)
    let mut bt = vec![0u8; (r + 1) * cols];

    for i in 1..=r {
        dp[i * cols] = -(i as i32) * 2;
        bt[i * cols] = 2;
    }
    for j in 1..=a {
        dp[j] = -(j as i32) * 2;
        bt[j] = 3;
    }

    for i in 1..=r {
        for j in 1..=a {
            let match_score =
                dp[(i - 1) * cols + (j - 1)] + similarity_score(&ref_norm[i - 1], &asr_norm[j - 1]);
            let up_score = dp[(i - 1) * cols + j] - 2;
            let left_score = dp[i * cols + (j - 1)] - 2;

            let (best, dir) = if match_score >= up_score && match_score >= left_score {
                (match_score, 1u8)
            } else if up_score >= left_score {
                (up_score, 2u8)
            } else {
                (left_score, 3u8)
            };
            dp[i * cols + j] = best;
            bt[i * cols + j] = dir;
        }
    }

    let mut out = vec![None; r];
    let mut i = r;
    let mut j = a;
    while i > 0 || j > 0 {
        let dir = bt[i * cols + j];
        match dir {
            1 if i > 0 && j > 0 => {
                if similarity_score(&ref_norm[i - 1], &asr_norm[j - 1]) > 0 {
                    out[i - 1] = Some(j - 1);
                }
                i -= 1;
                j -= 1;
            }
            2 if i > 0 => {
                i -= 1;
            }
            _ => {
                if j > 0 {
                    j -= 1;
                } else {
                    i = i.saturating_sub(1);
                }
            }
        }
    }
    out
}

/// Chia cửa sổ theo tỷ lệ tuyến tính khi script rất dài (> ~1500 từ) để giữ RAM nhỏ.
fn windowed_align(ref_norm: &[String], asr_norm: &[String]) -> Vec<Option<usize>> {
    let r_len = ref_norm.len();
    let a_len = asr_norm.len();
    let mut out = vec![None; r_len];
    let mut r_start = 0usize;
    while r_start < r_len {
        let r_end = (r_start + WINDOW_REF_WORDS).min(r_len);
        let a_center_lo = r_start * a_len / r_len.max(1);
        let a_center_hi = r_end * a_len / r_len.max(1);
        let pad = WINDOW_REF_WORDS / 4;
        let a_start = a_center_lo.saturating_sub(pad);
        let a_end = (a_center_hi + pad).min(a_len);
        if a_start >= a_end {
            break;
        }
        let local = dp_align(&ref_norm[r_start..r_end], &asr_norm[a_start..a_end]);
        for (idx, opt) in local.into_iter().enumerate() {
            out[r_start + idx] = opt.map(|aj| a_start + aj);
        }
        r_start = r_end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_context_terms_without_duplicates() {
        let script = "Mở Codex Hub, sửa routes.rs và kiểm tra endpoint /admin/settings. Codex Hub build tốt.";
        let terms = extract_context_terms(script, 20);
        assert!(terms.iter().any(|t| t == "Codex"));
        assert!(terms.iter().any(|t| t == "Hub"));
        assert!(terms.iter().any(|t| t == "routes.rs"));
        assert!(terms.iter().any(|t| t == "endpoint"));
        assert_eq!(terms.iter().filter(|t| *t == "Codex").count(), 1);
    }

    #[test]
    fn aligns_reference_script_with_exact_text_and_monotonic_timestamps() {
        let asr = vec![
            TranscriptWord {
                text: "Mở".into(),
                start: 0.2,
                end: 0.4,
                join: false,
            },
            TranscriptWord {
                text: "file".into(),
                start: 0.45,
                end: 0.7,
                join: false,
            },
            TranscriptWord {
                text: "route".into(),
                start: 0.75,
                end: 1.1,
                join: false,
            },
            TranscriptWord {
                text: "sửa".into(),
                start: 1.2,
                end: 1.4,
                join: false,
            },
            TranscriptWord {
                text: "end".into(),
                start: 1.5,
                end: 1.7,
                join: false,
            },
            TranscriptWord {
                text: "point".into(),
                start: 1.72,
                end: 2.0,
                join: false,
            },
        ];
        let reference = "Mở file routes.rs sửa endpoint.";
        let aligned = align_words_with_reference_script(&asr, reference);
        let texts: Vec<&str> = aligned.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, vec!["Mở", "file", "routes.rs", "sửa", "endpoint."]);
        assert!((aligned[0].start - 0.2).abs() < 0.01);
        for pair in aligned.windows(2) {
            assert!(pair[1].start >= pair[0].end - 0.001);
        }
    }
}
