//! Finds the words of Thai, Lao, Khmer and Burmese, which are written
//! without spaces between them.

use icu_segmenter::LineSegmenter;
use icu_segmenter::options::LineBreakOptions;
use unicode_linebreak::{BreakClass, break_property};

/// Longer pieces without any other place to break are cut before they are
/// searched, so that a model never sees a whole book at once.
const MAX_PIECE: usize = 6000;

fn is_complex(c: char) -> bool {
    c >= '\u{e00}' && break_property(c as u32) == BreakClass::ComplexContext
}

/// The offsets inside of words written together at which a line may end, in
/// order. Empty for text of other scripts.
pub fn inner_breaks(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if is_complex(c) {
            let from = *start.get_or_insert(i);
            if i - from >= MAX_PIECE {
                search(text, from, i, &mut found);
                start = Some(i);
            }
        } else if let Some(from) = start.take() {
            search(text, from, i, &mut found);
        }
    }
    if let Some(from) = start {
        search(text, from, text.len(), &mut found);
    }
    found
}

fn search(text: &str, from: usize, to: usize, found: &mut Vec<usize>) {
    let segmenter = LineSegmenter::new_lstm(LineBreakOptions::default());
    found.extend(
        segmenter
            .segment_str(&text[from..to])
            .filter(|i| *i > 0 && *i < to - from)
            .map(|i| from + i),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str) -> Vec<&str> {
        let mut last = 0;
        let mut out = Vec::new();
        for i in inner_breaks(text) {
            out.push(&text[last..i]);
            last = i;
        }
        out.push(&text[last..]);
        out
    }

    #[test]
    fn words_are_found() {
        assert_eq!(pieces("ภาษาไทย"), ["ภาษา", "ไทย"]);
        assert_eq!(pieces("ພາສາລາວ"), ["ພາສາ", "ລາວ"]);
        assert!(pieces("ប្រទេសកម្ពុជាមានទីតាំងស្ថិតនៅ").len() > 2);
        assert!(pieces("မြန်မာဘာသာ").len() > 1);
        assert_eq!(pieces("plain text, 中文"), ["plain text, 中文"]);
    }

    #[test]
    fn long_runs_are_searched_in_pieces() {
        let text = "ภาษาไทย".repeat(5000);
        let found = inner_breaks(&text);
        assert!(found.len() > 5000);
        assert!(found.is_sorted());
        assert!(found.iter().all(|i| text.is_char_boundary(*i)));
    }
}
