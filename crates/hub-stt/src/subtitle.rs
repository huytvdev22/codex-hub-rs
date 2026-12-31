//! Định dạng kết quả STT sang text, SRT, WebVTT và verbose_json.
//! Cue SRT mặc định ~82 ký tự / 6.0s, ưu tiên ngắt ở dấu câu / khoảng nghỉ thay vì cắt giữa cụm từ.

use hub_core::{
    SubtitleFormat, TranscriptSegment, TranscriptWord, DEFAULT_SRT_MAX_CHARS_PER_CUE,
    DEFAULT_SRT_MAX_CUE_DURATION_SEC,
};
use serde_json::{json, Value};

/// Nối danh sách từ thành chuỗi văn bản (tôn trọng cờ `join`).
pub fn words_to_text(words: &[TranscriptWord]) -> String {
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 && !w.join {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

fn is_sentence_end(text: &str) -> bool {
    text.ends_with('.') || text.ends_with('?') || text.ends_with('!') || text.ends_with('…')
}

fn is_clause_break(text: &str) -> bool {
    text.ends_with(',') || text.ends_with(';') || text.ends_with(':')
}

fn is_soft_conjunction(text: &str) -> bool {
    let lower = text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    matches!(
        lower.as_str(),
        "và" | "hoặc"
            | "nhưng"
            | "nên"
            | "rồi"
            | "mà"
            | "thì"
            | "để"
            | "khi"
            | "vì"
            | "nếu"
            | "and"
            | "but"
            | "or"
            | "so"
            | "then"
            | "because"
            | "when"
            | "if"
    )
}

fn words_char_len(words: &[&TranscriptWord]) -> usize {
    let mut len = 0usize;
    for (i, w) in words.iter().enumerate() {
        if i > 0 && !w.join {
            len += 1;
        }
        len += w.text.chars().count();
    }
    len
}

fn flush_segment(buf: Vec<&TranscriptWord>, segments: &mut Vec<TranscriptSegment>) {
    if buf.is_empty() {
        return;
    }
    let mut start = buf[0].start.max(0.0);
    let end = buf[buf.len() - 1].end.max(start + 0.12);
    if let Some(prev) = segments.last() {
        if start < prev.end {
            start = prev.end;
        }
    }
    let mut text = String::new();
    for (i, w) in buf.iter().enumerate() {
        if i > 0 && !w.join {
            text.push(' ');
        }
        text.push_str(&w.text);
    }
    segments.push(TranscriptSegment {
        index: segments.len() + 1,
        start,
        end: end.max(start + 0.08),
        text,
    });
}

/// Tìm điểm cắt đẹp nhất gần cuối `cur` (tối đa nhìn lùi 4 từ) để không chặt giữa cụm từ.
fn find_best_break_index(cur: &[&TranscriptWord]) -> Option<usize> {
    if cur.len() < 4 {
        return None;
    }
    let min_keep = cur.len() / 2;
    let lookback_start = cur.len().saturating_sub(5).max(min_keep);

    // 1. Ưu tiên cắt ngay sau dấu câu phụ (, ; :)
    for idx in (lookback_start..cur.len()).rev() {
        if is_clause_break(&cur[idx - 1].text) {
            return Some(idx);
        }
    }
    // 2. Cắt ngay trước liên từ ("và", "nhưng", "and", ...)
    for idx in (lookback_start..cur.len()).rev() {
        if is_soft_conjunction(&cur[idx].text) {
            return Some(idx);
        }
    }
    // 3. Cắt tại khoảng nghỉ lớn nhất giữa 2 từ liền kề (nếu >= 0.18s)
    let mut best_gap: Option<(f32, usize)> = None;
    for idx in lookback_start..cur.len() {
        let gap = cur[idx].start - cur[idx - 1].end;
        if gap >= 0.18 && best_gap.is_none_or(|(g, _)| gap > g) {
            best_gap = Some((gap, idx));
        }
    }
    best_gap.map(|(_, idx)| idx)
}

/// Chia danh sách `TranscriptWord` thành các cue phụ đề mượt mà, đơn điệu không chồng lấn.
pub fn build_segments(
    words: &[TranscriptWord],
    max_chars: Option<usize>,
    max_dur_sec: Option<f32>,
) -> Vec<TranscriptSegment> {
    let char_limit = max_chars
        .unwrap_or(DEFAULT_SRT_MAX_CHARS_PER_CUE)
        .clamp(24, 160);
    let dur_limit = max_dur_sec
        .unwrap_or(DEFAULT_SRT_MAX_CUE_DURATION_SEC)
        .clamp(1.5, 15.0);
    let comma_soft_threshold = (char_limit as f32 * 0.58) as usize;

    let mut segments = Vec::new();
    let mut cur: Vec<&TranscriptWord> = Vec::new();

    for w in words {
        if let Some(last) = cur.last() {
            let cur_len = words_char_len(&cur);
            let add_len = usize::from(!w.join) + w.text.chars().count();
            let gap = w.start - last.end;
            let dur = w.end - cur[0].start;
            let hard_punct = is_sentence_end(&last.text);
            let soft_punct = is_clause_break(&last.text) && cur_len >= comma_soft_threshold;

            if hard_punct || gap >= 0.7 || soft_punct {
                let flushed = std::mem::take(&mut cur);
                flush_segment(flushed, &mut segments);
            } else if cur_len + add_len > char_limit || dur > dur_limit {
                if let Some(split_at) = find_best_break_index(&cur) {
                    let tail = cur.split_off(split_at);
                    let head = std::mem::replace(&mut cur, tail);
                    flush_segment(head, &mut segments);
                } else {
                    let flushed = std::mem::take(&mut cur);
                    flush_segment(flushed, &mut segments);
                }
            }
        }
        cur.push(w);
    }

    if !cur.is_empty() {
        flush_segment(cur, &mut segments);
    }
    segments
}

fn format_timestamp(secs: f32, ms_sep: char) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    format!("{h:02}:{m:02}:{s:02}{ms_sep}{ms:03}")
}

/// Xuất chuỗi phụ đề chuẩn SubRip (`.srt`).
pub fn format_srt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::new();
    for seg in segments {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            seg.index,
            format_timestamp(seg.start, ','),
            format_timestamp(seg.end, ','),
            seg.text
        ));
    }
    out
}

/// Xuất chuỗi phụ đề chuẩn WebVTT (`.vtt`).
pub fn format_vtt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_timestamp(seg.start, '.'),
            format_timestamp(seg.end, '.'),
            seg.text
        ));
    }
    out
}

/// Xuất định dạng OpenAI `verbose_json`.
pub fn format_verbose_json(
    language: &str,
    duration_sec: f32,
    text: &str,
    segments: &[TranscriptSegment],
    words: &[TranscriptWord],
    aligned_to_reference: bool,
) -> Value {
    json!({
        "task": "transcribe",
        "language": language,
        "duration": duration_sec,
        "text": text,
        "alignedToReference": aligned_to_reference,
        "segments": segments.iter().map(|s| json!({
            "id": s.index.saturating_sub(1),
            "start": s.start,
            "end": s.end,
            "text": s.text,
        })).collect::<Vec<_>>(),
        "words": words.iter().map(|w| json!({
            "word": w.text,
            "start": w.start,
            "end": w.end,
        })).collect::<Vec<_>>(),
    })
}

/// Định dạng chuỗi đầu ra theo `SubtitleFormat`.
pub fn render_output(
    format: SubtitleFormat,
    language: &str,
    duration_sec: f32,
    text: &str,
    segments: &[TranscriptSegment],
    words: &[TranscriptWord],
    aligned_to_reference: bool,
) -> String {
    match format {
        SubtitleFormat::Text => text.to_string(),
        SubtitleFormat::Srt => format_srt(segments),
        SubtitleFormat::Vtt => format_vtt(segments),
        SubtitleFormat::Json => json!({ "text": text }).to_string(),
        SubtitleFormat::VerboseJson => format_verbose_json(
            language,
            duration_sec,
            text,
            segments,
            words,
            aligned_to_reference,
        )
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_word(text: &str, start: f32, end: f32) -> TranscriptWord {
        TranscriptWord {
            text: text.to_string(),
            start,
            end,
            join: false,
        }
    }

    #[test]
    fn prefers_breaking_before_conjunction_and_keeps_monotonic_srt() {
        let words = vec![
            mk_word("Chúng", 0.0, 0.2),
            mk_word("tôi", 0.22, 0.4),
            mk_word("đã", 0.42, 0.55),
            mk_word("kiểm", 0.57, 0.75),
            mk_word("tra", 0.77, 0.9),
            mk_word("toàn", 0.92, 1.1),
            mk_word("bộ", 1.12, 1.25),
            mk_word("cấu", 1.27, 1.45),
            mk_word("hình", 1.47, 1.65),
            mk_word("hệ", 1.67, 1.8),
            mk_word("thống", 1.82, 2.0),
            mk_word("và", 2.05, 2.18),
            mk_word("hoàn", 2.2, 2.4),
            mk_word("thành", 2.42, 2.65),
            mk_word("kiểm", 2.67, 2.85),
            mk_word("thử.", 2.87, 3.1),
        ];
        let segs = build_segments(&words, Some(60), Some(6.0));
        assert!(segs.len() >= 2);
        // Không tách rời "và | hoàn thành" mà đặt "và hoàn thành..." ở đầu cue kế tiếp.
        assert!(segs[1].text.starts_with("và "), "got: {:?}", segs[1].text);
        for pair in segs.windows(2) {
            assert!(pair[1].start >= pair[0].end);
        }
        let srt = format_srt(&segs);
        assert!(srt.contains("1\n00:00:00,000 --> "));
        let vtt = format_vtt(&segs);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("."));
    }

    #[test]
    fn breaks_at_sentence_end_and_long_pause() {
        let words = vec![
            mk_word("Xin", 0.0, 0.2),
            mk_word("chào.", 0.25, 0.5),
            mk_word("Mình", 0.7, 0.9),
            mk_word("là", 0.95, 1.1),
            mk_word("Codex", 2.1, 2.5),
            mk_word("Hub", 2.55, 2.8),
        ];
        let segs = build_segments(&words, Some(82), Some(6.0));
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].text, "Xin chào.");
        assert_eq!(segs[1].text, "Mình là");
        assert_eq!(segs[2].text, "Codex Hub");
    }
}
