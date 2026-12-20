//! Finds the words of Thai, Lao, Khmer and Burmese, which are written
//! without spaces between them.

use super::Result;
use icu_segmenter::LineSegmenter;
use icu_segmenter::options::LineBreakOptions;
use unicode_linebreak::{BreakClass, break_property};

/// Longer pieces without any other place to break are cut before they are
/// searched, so that a model never sees a whole book at once.
const MAX_PIECE: usize = 6000;

fn is_complex(c: char) -> bool {
    c >= '\u{e00}' && break_property(c as u32) == BreakClass::ComplexContext
}

#[cfg(test)]
fn inner_breaks(text: &str) -> Vec<usize> {
    breaks_in(text, &mut || Ok(())).unwrap_or_default()
}

/// Whether a text has writing without spaces between its words.
pub fn is_needed(text: &str) -> bool {
    text.chars().any(is_complex)
}

/// The offsets inside of words written together at which a line may end, in
/// order. Empty for text of other scripts. `tick` is called now and then.
pub fn breaks_in(text: &str, tick: &mut dyn FnMut() -> Result<()>) -> Result<Vec<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if is_complex(c) {
            let from = *start.get_or_insert(i);
            if i - from >= MAX_PIECE {
                tick()?;
                search(text, from, i, &mut found);
                start = Some(i);
            }
        } else if let Some(from) = start.take() {
            tick()?;
            search(text, from, i, &mut found);
        }
    }
    if let Some(from) = start {
        search(text, from, text.len(), &mut found);
    }
    Ok(found)
}

fn search(text: &str, from: usize, to: usize, found: &mut Vec<usize>) {
    let segmenter = LineSegmenter::new_lstm(LineBreakOptions::default());
    found.extend(
        segmenter
            .segment_str(&text[from..to])
            .filter(|i| *i > 0 && *i < to - from)
            .map(|i| from + i)
            .filter(|i| {
                let (before, after) = text.split_at(*i);
                !before.ends_with(is_leading) && !after.starts_with(is_trailing)
            }),
    );
}

/// Whether no line begins with a character: marks and vowels that belong to
/// the letter before them, signs of repetition, abbreviation and the end of a
/// sentence. The models put a break before some of them.
fn is_trailing(c: char) -> bool {
    matches!(c,
        // Thai
        '\u{e2f}'..='\u{e3a}' | '\u{e45}'..='\u{e4e}' | '\u{e5a}' | '\u{e5b}'
        // Lao
        | '\u{eaf}'..='\u{ebc}' | '\u{ec6}'..='\u{ece}'
        // Burmese
        | '\u{102b}'..='\u{103e}' | '\u{104a}' | '\u{104b}'
        | '\u{1056}'..='\u{1059}' | '\u{105e}'..='\u{1060}'
        | '\u{1062}'..='\u{1064}' | '\u{1067}'..='\u{106d}'
        | '\u{1071}'..='\u{1074}' | '\u{1082}'..='\u{108d}' | '\u{108f}'
        | '\u{109a}'..='\u{109d}'
        // Khmer
        | '\u{17b4}'..='\u{17d7}' | '\u{17dd}')
}

/// Whether no line ends with a character: vowels written before their letter,
/// and signs that join two letters.
fn is_leading(c: char) -> bool {
    matches!(
        c,
        '\u{e40}'..='\u{e44}' | '\u{ec0}'..='\u{ec4}' | '\u{1039}' | '\u{17d2}'
    )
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
    fn no_line_begins_with_what_belongs_to_the_word_before() {
        for text in [
            "เด็กๆ ทำต่างๆ นานาๆ",
            "กรุงเทพฯ เป็นเมืองหลวง",
            "ຕ່າງໆ ລາວໆ",
            "ប្រទេសកម្ពុជា។ល។ ផ្សេងៗ",
            "ကမ္ဘာ့ မြန်မာနိုင်ငံ။",
        ] {
            for i in inner_breaks(text) {
                let (before, after) = text.split_at(i);
                assert!(!after.starts_with(is_trailing), "{before}|{after}");
                assert!(!before.ends_with(is_leading), "{before}|{after}");
            }
        }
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
