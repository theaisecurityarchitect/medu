//! What Chinese and Japanese text needs of its own.
//!
//! Its signs fill a square each, and most punctuation marks fill half of
//! one. Lines are made even by taking from the empty halves and by adding
//! between any two signs. The rules are those of the W3C's "Requirements for
//! Chinese Text Layout" and "Requirements for Japanese Text Layout"; which
//! marks count as what follows Typst (Apache-2.0), see `NOTICE`.

use crate::geom::Abs;

/// Where the marks stand in their squares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marks {
    /// As in mainland China (GB/T 15834).
    China,
    /// As in Taiwan and Hong Kong: in the middle.
    Taiwan,
    /// As in Japan (JIS X 4051).
    Japan,
}

impl Marks {
    /// The way of a language and region.
    pub fn of(lang: &str, region: Option<&str>) -> Self {
        match (lang, region) {
            ("zh", Some("TW" | "HK")) => Self::Taiwan,
            ("ja", _) => Self::Japan,
            _ => Self::China,
        }
    }
}

/// Whether a character is a Chinese or Japanese sign. Korean has spaces
/// between its words and is set like other text.
pub fn is_sign(c: char) -> bool {
    matches!(c as u32,
        0x2e80..=0x2e99 | 0x2e9b..=0x2ef3 | 0x2f00..=0x2fd5
        | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303b
        | 0x3041..=0x3096 | 0x309d..=0x309f | 0x30a1..=0x30fa | 0x30fc..=0x30ff
        | 0x31f0..=0x31ff | 0x32d0..=0x32fe | 0x3300..=0x3357
        | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfa6d | 0xfa70..=0xfad9
        | 0xff66..=0xff6f | 0xff71..=0xff9d
        | 0x1aff0..=0x1b167 | 0x1f200 | 0x20000..=0x323af)
}

/// Whether a character is a Latin, Greek or Cyrillic letter, a digit or a
/// sign that goes with them.
pub fn is_western(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '#' | '$' | '%' | '&')
        || (c.is_alphabetic()
            && matches!(c as u32, 0xaa..=0x2b8 | 0x370..=0x52f | 0x1d00..=0x1fff | 0x2c60..=0x2c7f | 0xa722..=0xa7ff | 0xfb00..=0xfb06))
}

fn is_square(adv: Abs, em: Abs) -> bool {
    (adv - em).abs() < em * 1e-6
}

/// Whether the right half of a mark is empty. Chinese quotation marks are the
/// same characters as Latin ones and are told by their width.
pub fn closes(c: char, adv: Abs, em: Abs, marks: Marks) -> bool {
    match c {
        '”' | '’' => is_square(adv, em),
        '，' | '。' | '．' | '、' | '：' | '；' => marks != Marks::Taiwan,
        '？' | '！' => marks == Marks::China,
        '》' | '）' | '』' | '」' | '】' | '〗' | '〕' | '〉' | '］' | '｝' => true,
        _ => false,
    }
}

/// Whether a line may end between two characters although one of them is a
/// quotation mark that Latin text has too. The general rules keep a mark with
/// what stands at either side; between Chinese and Japanese signs it stays
/// only with what it quotes.
pub fn breaks_at_quote(before: &str, after: &str) -> bool {
    let (Some(last), Some(next)) = (before.chars().next_back(), after.chars().next()) else {
        return false;
    };
    let ends = |c: char| {
        is_sign(c)
            || matches!(
                c,
                '，' | '。'
                    | '．'
                    | '、'
                    | '：'
                    | '；'
                    | '？'
                    | '！'
                    | '》'
                    | '）'
                    | '』'
                    | '」'
                    | '】'
                    | '〗'
                    | '〕'
                    | '〉'
                    | '］'
                    | '｝'
            )
    };
    // Small kana and marks like these never begin a line.
    let begins = |c: char| {
        use unicode_linebreak::BreakClass as B;
        opens(c, 1.0, 1.0)
            || is_sign(c)
                && !matches!(
                    unicode_linebreak::break_property(c as u32),
                    B::NonStarter | B::ConditionalJapaneseStarter | B::ClosePunctuation
                )
    };
    if matches!(next, '“' | '‘') {
        ends(last) && after.chars().nth(1).is_some_and(begins)
    } else if matches!(last, '”' | '’') {
        begins(next) && before.chars().nth_back(1).is_some_and(ends)
    } else {
        false
    }
}

/// Whether the left half of a mark is empty.
pub fn opens(c: char, adv: Abs, em: Abs) -> bool {
    match c {
        '“' | '‘' => is_square(adv, em),
        '《' | '（' | '『' | '「' | '【' | '〖' | '〔' | '〈' | '［' | '｛' => true,
        _ => false,
    }
}

/// Whether a mark stands in the middle of its square.
pub fn is_centered(c: char, adv: Abs, em: Abs, marks: Marks) -> bool {
    match c {
        '，' | '。' | '．' | '、' | '：' | '；' => marks == Marks::Taiwan,
        '\u{30fb}' => true,
        // Catalan and others have the same character, only narrow.
        '\u{b7}' => is_square(adv, em),
        _ => false,
    }
}

/// Whether a character is any such mark.
pub fn is_mark(c: char, adv: Abs, em: Abs) -> bool {
    closes(c, adv, em, Marks::China) || opens(c, adv, em) || is_centered(c, adv, em, Marks::China)
}
