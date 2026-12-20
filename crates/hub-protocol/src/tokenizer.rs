//! Bộ đếm token chuẩn OpenAI (`o200k_base`) được cache singleton bằng `OnceLock`.

use std::sync::OnceLock;
use tiktoken_rs::{o200k_base, CoreBPE};

fn cached_encoder() -> Option<&'static CoreBPE> {
    static ENCODER: OnceLock<Option<CoreBPE>> = OnceLock::new();
    ENCODER.get_or_init(|| o200k_base().ok()).as_ref()
}

/// Đếm số lượng token của chuỗi văn bản.
/// Nếu không khởi tạo được BPE encoder (môi trường đặc biệt), fallback ước lượng `chars / 4`.
pub fn count_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    if let Some(bpe) = cached_encoder() {
        bpe.encode_ordinary(text).len()
    } else {
        text.chars().count().div_ceil(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_english_and_vietnamese_tokens() {
        assert_eq!(count_tokens(""), 0);
        let count = count_tokens("Xin chào Codex Hub Rust!");
        assert!(count > 0 && count < 30);
    }
}
