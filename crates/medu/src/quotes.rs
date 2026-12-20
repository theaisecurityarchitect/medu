//! Typographic quotes: turns the straight `"` and `'` of plain text into the
//! quotes of the language.
//!
//! The decision whether a quote opens or closes follows the rules Typst
//! uses, so that the same text gives the same marks.

/// The quote marks of a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quotes {
    /// Opens a quotation within a quotation.
    pub single_open: &'static str,
    /// Closes a quotation within a quotation.
    pub single_close: &'static str,
    /// Opens a quotation.
    pub double_open: &'static str,
    /// Closes a quotation.
    pub double_close: &'static str,
}

const fn quotes(
    single_open: &'static str,
    single_close: &'static str,
    double_open: &'static str,
    double_close: &'static str,
) -> Quotes {
    Quotes {
        single_open,
        single_close,
        double_open,
        double_close,
    }
}

const DEFAULT: Quotes = quotes("\u{2018}", "\u{2019}", "\u{201c}", "\u{201d}");
const LOW_HIGH: Quotes = quotes("\u{201a}", "\u{2018}", "\u{201e}", "\u{201c}");
const GUILLEMETS_IN: Quotes = quotes("\u{203a}", "\u{2039}", "\u{bb}", "\u{ab}");
const GUILLEMETS_OUT: Quotes = quotes("\u{2039}", "\u{203a}", "\u{ab}", "\u{bb}");

impl Quotes {
    /// The marks for a language and region. `alternative` asks for the
    /// second convention of languages that have two, such as guillemets in
    /// German.
    pub fn of(lang: &str, region: Option<&str>, alternative: bool) -> Self {
        let lang = lang.to_ascii_lowercase();
        let region = region.map(str::to_ascii_uppercase);
        let region = region.as_deref();
        match lang.as_str() {
            "de" if matches!(region, Some("CH" | "LI")) => {
                if alternative {
                    LOW_HIGH
                } else {
                    GUILLEMETS_OUT
                }
            }
            "fr" if region == Some("CH") => {
                if alternative {
                    DEFAULT
                } else {
                    quotes(
                        "\u{2039}\u{202f}",
                        "\u{202f}\u{203a}",
                        "\u{ab}\u{202f}",
                        "\u{202f}\u{bb}",
                    )
                }
            }
            "cs" | "da" | "de" | "sk" | "sl" if alternative => GUILLEMETS_IN,
            "cs" | "de" | "et" | "is" | "lt" | "lv" | "sk" | "sl" => LOW_HIGH,
            "da" => DEFAULT,
            "fr" if alternative => DEFAULT,
            "fr" => quotes("\u{201c}", "\u{201d}", "\u{ab}\u{202f}", "\u{202f}\u{bb}"),
            "fi" | "sv" if alternative => quotes("\u{2019}", "\u{2019}", "\u{bb}", "\u{bb}"),
            "bs" | "fi" | "sv" => quotes("\u{2019}", "\u{2019}", "\u{201d}", "\u{201d}"),
            "it" if alternative => DEFAULT,
            "la" if alternative => {
                quotes("\u{201c}", "\u{201d}", "\u{ab}\u{202f}", "\u{202f}\u{bb}")
            }
            "it" | "la" => quotes("\u{201c}", "\u{201d}", "\u{ab}", "\u{bb}"),
            "es" if matches!(region, Some("ES") | None) => {
                quotes("\u{201c}", "\u{201d}", "\u{ab}", "\u{bb}")
            }
            "hu" | "pl" | "ro" => quotes("\u{2019}", "\u{2019}", "\u{201e}", "\u{201d}"),
            "no" | "nb" | "nn" if alternative => LOW_HIGH,
            "no" | "nb" | "nn" => quotes("\u{2019}", "\u{2019}", "\u{ab}", "\u{bb}"),
            "ru" | "uk" => quotes("\u{201e}", "\u{201c}", "\u{ab}", "\u{bb}"),
            "el" => quotes("\u{2018}", "\u{2019}", "\u{ab}", "\u{bb}"),
            "he" => quotes("\u{2019}", "\u{2019}", "\u{201d}", "\u{201d}"),
            "hr" => quotes("\u{2018}", "\u{2019}", "\u{201e}", "\u{201d}"),
            "bg" => quotes("\u{2019}", "\u{2019}", "\u{201e}", "\u{201c}"),
            "ar" if !alternative => quotes("\u{2019}", "\u{2018}", "\u{ab}", "\u{bb}"),
            "ar" | "fa" | "ur" | "ps" | "yi" | "dv" | "sd" | "ug" | "ku" => {
                quotes("\u{2019}", "\u{2018}", "\u{201d}", "\u{201c}")
            }
            _ => DEFAULT,
        }
    }

    fn open(&self, double: bool) -> &'static str {
        if double {
            self.double_open
        } else {
            self.single_open
        }
    }

    fn close(&self, double: bool) -> &'static str {
        if double {
            self.double_close
        } else {
            self.single_close
        }
    }
}

/// Decides, quote after quote, which mark a straight quote becomes. It
/// remembers which quotations are open, so one is kept for a whole
/// paragraph.
#[derive(Debug, Clone, Default)]
pub struct Quoter {
    /// The open quotations, innermost last: `true` for double.
    open: Vec<bool>,
}

/// Deeper nesting than this is not tracked; a hostile text cannot grow the
/// stack.
const MAX_OPEN: usize = 32;

fn opens_bracket(c: char) -> bool {
    matches!(c, '(' | '{' | '[')
}

impl Quoter {
    /// A quoter with no quotation open.
    pub fn new() -> Self {
        Self::default()
    }

    /// The mark for a straight quote. `before` is the character in front of
    /// it, if any; `double` tells `"` from `'`.
    pub fn quote(&mut self, before: Option<char>, marks: &Quotes, double: bool) -> &'static str {
        let opened = self.open.last().copied();
        let before = before.unwrap_or(' ');

        // After a digit: feet and inches, minutes and seconds.
        if before.is_numeric() && opened != Some(double) {
            return if double { "\u{2033}" } else { "\u{2032}" };
        }

        // Within or after a word: an apostrophe.
        if !double && opened != Some(false) && (before.is_alphabetic() || before == '\u{fffc}') {
            return "\u{2019}";
        }

        // The innermost quotation is of this kind and something stands
        // before the quote: it ends here.
        if opened == Some(double) && !before.is_whitespace() && !opens_bracket(before) {
            self.open.pop();
            return marks.close(double);
        }

        if self.open.len() < MAX_OPEN {
            self.open.push(double);
        }
        marks.open(double)
    }

    /// Replaces every straight quote in `text`. `before` is the character
    /// that precedes the text in its paragraph. Returns the last character,
    /// to be handed to the next call.
    pub fn apply(
        &mut self,
        text: &str,
        mut before: Option<char>,
        marks: &Quotes,
        out: &mut String,
    ) -> Option<char> {
        for c in text.chars() {
            match c {
                '"' | '\'' => out.push_str(self.quote(before, marks, c == '"')),
                _ => out.push(c),
            }
            before = Some(c);
        }
        before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smart(lang: &str, text: &str) -> String {
        let mut out = String::new();
        Quoter::new().apply(text, None, &Quotes::of(lang, None, false), &mut out);
        out
    }

    #[test]
    fn english() {
        assert_eq!(
            smart("en", r#""Hello," she said, "it's 'fine'.""#),
            "\u{201c}Hello,\u{201d} she said, \u{201c}it\u{2019}s \u{2018}fine\u{2019}.\u{201d}"
        );
    }

    #[test]
    fn german() {
        assert_eq!(
            smart("de", r#"Er sagte: "Das ist 'gut' so.""#),
            "Er sagte: \u{201e}Das ist \u{201a}gut\u{2018} so.\u{201c}"
        );
    }

    #[test]
    fn french_has_thin_spaces() {
        assert_eq!(
            smart("fr", r#""Bonjour""#),
            "\u{ab}\u{202f}Bonjour\u{202f}\u{bb}"
        );
    }

    #[test]
    fn primes_after_digits() {
        assert_eq!(smart("en", r#"6' 2" tall"#), "6\u{2032} 2\u{2033} tall");
    }

    #[test]
    fn apostrophes() {
        assert_eq!(smart("en", "don't"), "don\u{2019}t");
        assert_eq!(smart("en", "the dogs' bowl"), "the dogs\u{2019} bowl");
    }

    #[test]
    fn brackets_open() {
        assert_eq!(smart("en", r#"("a")"#), "(\u{201c}a\u{201d})");
    }

    #[test]
    fn region_and_alternative() {
        assert_eq!(Quotes::of("de", Some("ch"), false).double_open, "\u{ab}");
        assert_eq!(Quotes::of("DE", None, true).double_open, "\u{bb}");
        assert_eq!(Quotes::of("xx", None, false), DEFAULT);
    }

    #[test]
    fn endless_opening_is_bounded() {
        let mut q = Quoter::new();
        let marks = Quotes::of("en", None, false);
        for _ in 0..10_000 {
            q.quote(Some(' '), &marks, true);
        }
        assert!(q.open.len() <= MAX_OPEN);
    }
}
