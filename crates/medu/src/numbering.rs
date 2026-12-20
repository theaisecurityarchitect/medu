//! Numbering patterns such as `1.`, `1.1`, `(a)` or `I`.
//!
//! A pattern is made of counting signs and any other characters around them.
//! With more numbers than signs the last sign is repeated with its prefix, so
//! `1.1` numbers any depth. Zeros before a `1` say how many digits there are
//! at least, as in `001`. What stands between two `'` does not count, as in
//! `'Annex' A`.

/// A counting sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Digits, at least so many.
    Arabic(usize),
    /// Digits of another script, which follow on its zero.
    Digits(char),
    /// Letters, and with them all two letters, three and so on.
    Letters(&'static str),
    Roman {
        upper: bool,
    },
    Greek {
        upper: bool,
    },
    Hebrew,
    Chinese {
        formal: bool,
    },
    Circled,
    DoubleCircled,
    Symbol,
}

const LATIN: &str = "abcdefghijklmnopqrstuvwxyz";
const LATIN_UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const ABJAD: &str = "أبجدهوزحطيكلمنسعفصقرشتثخذضظغ";
const BENGALI: &str = "কখগঘঙচছজঝঞটঠডঢণতথদধনপফবভমযরলশষসহ";
const HIRAGANA: &str =
    "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん";
const HIRAGANA_IROHA: &str = "いろはにほへとちりぬるをわかよたれそつねならむうゐのおくやまけふこえてあさきゆめみしゑひもせす";
const KATAKANA: &str =
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
const KATAKANA_IROHA: &str = "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシヱヒモセス";
const JAMO: &str = "ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅊㅋㅌㅍㅎ";
const HANGUL: &str = "가나다라마바사아자차카타파하";

impl Kind {
    fn of(c: char) -> Option<Self> {
        Some(match c {
            '1' => Self::Arabic(1),
            'a' => Self::Letters(LATIN),
            'A' => Self::Letters(LATIN_UPPER),
            'i' => Self::Roman { upper: false },
            'I' => Self::Roman { upper: true },
            '*' => Self::Symbol,
            'α' => Self::Greek { upper: false },
            'Α' => Self::Greek { upper: true },
            'א' => Self::Hebrew,
            'أ' | 'ا' => Self::Letters(ABJAD),
            '١' => Self::Digits('٠'),
            '۱' => Self::Digits('۰'),
            '१' => Self::Digits('०'),
            '১' => Self::Digits('০'),
            'ক' => Self::Letters(BENGALI),
            '①' => Self::Circled,
            '⓵' => Self::DoubleCircled,
            '一' => Self::Chinese { formal: false },
            '壹' => Self::Chinese { formal: true },
            'あ' => Self::Letters(HIRAGANA),
            'い' => Self::Letters(HIRAGANA_IROHA),
            'ア' => Self::Letters(KATAKANA),
            'イ' => Self::Letters(KATAKANA_IROHA),
            'ㄱ' => Self::Letters(JAMO),
            '가' => Self::Letters(HANGUL),
            _ => return None,
        })
    }

    fn apply(self, n: u64, out: &mut String) {
        match self {
            Self::Arabic(digits) => out.push_str(&format!("{n:0digits$}")),
            Self::Digits(zero) => {
                for d in n.to_string().bytes() {
                    out.extend(char::from_u32(zero as u32 + u32::from(d - b'0')));
                }
            }
            Self::Letters(letters) => {
                let count = letters.chars().count() as u64;
                let mut found = Vec::new();
                let mut n = n;
                while n > 0 {
                    n -= 1;
                    found.extend(letters.chars().nth((n % count) as usize));
                    n /= count;
                }
                if found.is_empty() {
                    out.push('-');
                }
                for c in found.into_iter().rev() {
                    out.push(c);
                    if c == 'ه' {
                        // Alone this letter would look like the digit five.
                        out.push('\u{200d}');
                    }
                }
            }
            Self::Roman { upper } => {
                // Beyond that it would be a long row of M.
                if n == 0 || n >= 50_000 {
                    out.push_str(&n.to_string());
                    return;
                }
                const TABLE: &[(u64, &str)] = &[
                    (1000, "M"),
                    (900, "CM"),
                    (500, "D"),
                    (400, "CD"),
                    (100, "C"),
                    (90, "XC"),
                    (50, "L"),
                    (40, "XL"),
                    (10, "X"),
                    (9, "IX"),
                    (5, "V"),
                    (4, "IV"),
                    (1, "I"),
                ];
                let mut n = n;
                let mut s = String::new();
                for (value, name) in TABLE {
                    while n >= *value {
                        s.push_str(name);
                        n -= value;
                    }
                }
                if !upper {
                    s = s.to_lowercase();
                }
                out.push_str(&s);
            }
            Self::Greek { upper } => {
                // Letters stand for ones, tens and hundreds; a sign before a
                // letter makes it thousands.
                const ONES: [&str; 10] = ["", "α", "β", "γ", "δ", "ε", "στ", "ζ", "η", "θ"];
                const TENS: [&str; 10] = ["", "ι", "κ", "λ", "μ", "ν", "ξ", "ο", "π", "ϟ"];
                const HUNDREDS: [&str; 10] = ["", "ρ", "σ", "τ", "υ", "φ", "χ", "ψ", "ω", "ϡ"];
                if n == 0 || n > 9999 {
                    out.push_str(&n.to_string());
                    return;
                }
                let digit = |by: u64| (n / by % 10) as usize;
                let mut s = String::new();
                if n >= 1000 {
                    s.push('͵');
                    s.push_str(ONES[digit(1000)]);
                }
                s.push_str(HUNDREDS[digit(100)]);
                s.push_str(TENS[digit(10)]);
                s.push_str(ONES[digit(1)]);
                if upper {
                    s = s.to_uppercase();
                }
                out.push_str(&s);
            }
            Self::Hebrew => {
                const ONES: [&str; 10] = ["", "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט"];
                const TENS: [&str; 10] = ["", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ"];
                const HUNDREDS: [&str; 5] = ["", "ק", "ר", "ש", "ת"];
                if n == 0 || n > 1200 {
                    out.push_str(&n.to_string());
                    return;
                }
                let mut hundreds = (n / 100) as usize;
                while hundreds > 0 {
                    let part = hundreds.min(4);
                    out.push_str(HUNDREDS[part]);
                    hundreds -= part;
                }
                match n % 100 {
                    // These two would spell a name of God.
                    15 => out.push_str("טו"),
                    16 => out.push_str("טז"),
                    rest => {
                        out.push_str(TENS[(rest / 10) as usize]);
                        out.push_str(ONES[(rest % 10) as usize]);
                    }
                }
            }
            Self::Chinese { formal } => chinese(n, formal, out),
            Self::Circled => match n {
                0 => out.push('⓪'),
                1..=20 => out.extend(char::from_u32(0x2460 + n as u32 - 1)),
                21..=35 => out.extend(char::from_u32(0x3251 + n as u32 - 21)),
                36..=50 => out.extend(char::from_u32(0x32b1 + n as u32 - 36)),
                _ => out.push_str(&n.to_string()),
            },
            Self::DoubleCircled => match n {
                1..=10 => out.extend(char::from_u32(0x24f5 + n as u32 - 1)),
                _ => out.push_str(&n.to_string()),
            },
            Self::Symbol => {
                const SYMBOLS: &[char] = &['*', '†', '‡', '§', '¶', '‖'];
                if n == 0 {
                    out.push('-');
                    return;
                }
                let sym = SYMBOLS[((n - 1) % SYMBOLS.len() as u64) as usize];
                let count = (n - 1) / SYMBOLS.len() as u64 + 1;
                // Nobody counts a longer row of signs.
                if count > 50 {
                    out.push_str(&n.to_string());
                    return;
                }
                for _ in 0..count {
                    out.push(sym);
                }
            }
        }
    }
}

/// Writes a number in Chinese: in the signs of every day, or in those that
/// cannot be changed afterwards, as on cheques.
fn chinese(n: u64, formal: bool, out: &mut String) {
    const DIGITS: [[char; 10]; 2] = [
        ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'],
        ['零', '壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖'],
    ];
    const PLACES: [[&str; 4]; 2] = [["", "十", "百", "千"], ["", "拾", "佰", "仟"]];
    const GROUPS: [&str; 3] = ["", "万", "亿"];
    if n >= 1_000_000_000_000 {
        out.push_str(&n.to_string());
        return;
    }
    let of = usize::from(formal);
    if n == 0 {
        out.push(DIGITS[of][0]);
        return;
    }
    let mut begun = false;
    // Whether places were skipped since the last sign.
    let mut gap = false;
    for group in (0..3).rev() {
        let part = n / 10_000_u64.pow(group as u32) % 10_000;
        for place in (0..4).rev() {
            let digit = (part / 10_u64.pow(place as u32) % 10) as usize;
            if digit == 0 {
                gap = begun;
                continue;
            }
            if std::mem::take(&mut gap) {
                out.push(DIGITS[of][0]);
            }
            // Ten is "ten" at the start and not "one ten".
            if begun || digit != 1 || place != 1 {
                out.push(DIGITS[of][digit]);
            }
            out.push_str(PLACES[of][place]);
            begun = true;
        }
        if part > 0 {
            out.push_str(GROUPS[group]);
        }
    }
}

/// A parsed numbering pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbering {
    pieces: Vec<(String, Kind)>,
    suffix: String,
}

impl Numbering {
    /// The longest pattern, in characters.
    pub const MAX: usize = 256;

    /// Parses a pattern. `None` if it has no counting sign or is too long.
    pub fn parse(pattern: &str) -> Option<Self> {
        let mut pieces = Vec::new();
        let mut prefix = String::new();
        let chars: Vec<char> = pattern.chars().take(Self::MAX + 1).collect();
        if chars.len() > Self::MAX {
            return None;
        }
        let mut i = 0;
        while let Some(&c) = chars.get(i) {
            i += 1;
            if c == '\''
                && let Some(len) = chars[i..].iter().position(|c| *c == '\'')
                && len > 0
            {
                prefix.extend(&chars[i..i + len]);
                i += len + 1;
                continue;
            }
            match Kind::of(c) {
                Some(Kind::Arabic(_)) => {
                    let text = prefix.trim_end_matches('0').len();
                    let zeros = prefix.len() - text;
                    prefix.truncate(text);
                    pieces.push((std::mem::take(&mut prefix), Kind::Arabic(zeros + 1)));
                }
                Some(kind) => pieces.push((std::mem::take(&mut prefix), kind)),
                None => prefix.push(c),
            }
        }
        (!pieces.is_empty()).then_some(Self {
            pieces,
            suffix: prefix,
        })
    }

    /// The pattern with its first counting sign alone, as for the label of a
    /// page: "1 / 1" labels pages as "1".
    #[must_use]
    pub fn first_alone(&self) -> Self {
        Self {
            pieces: vec![(String::new(), self.pieces[0].1)],
            suffix: String::new(),
        }
    }

    /// The pattern for a number that stands in a chapter: the numbers of the
    /// chapters come first, written as `chapters` writes them. A pattern that
    /// has signs for all numbers stays as it is.
    #[must_use]
    pub fn within(mut self, chapters: Option<&Self>, count: usize) -> Self {
        if count == 0 || self.pieces.len() > count {
            return self;
        }
        let mut pieces = Vec::with_capacity(count + self.pieces.len());
        for i in 0..count {
            let kind = chapters.map_or(Kind::Arabic(1), |c| c.pieces[i.min(c.pieces.len() - 1)].1);
            pieces.push((".".to_owned(), kind));
        }
        // What stands before the number now stands before the chapter.
        let first = std::mem::replace(&mut self.pieces[0].0, ".".to_owned());
        pieces[0].0 = first;
        pieces.append(&mut self.pieces);
        Self {
            pieces,
            suffix: self.suffix,
        }
    }

    /// How many counting symbols the pattern has.
    pub fn symbols(&self) -> usize {
        self.pieces.len()
    }

    /// Formats the numbers.
    pub fn apply(&self, numbers: &[u64]) -> String {
        let mut out = String::new();
        let n = self.pieces.len();
        for (i, number) in numbers.iter().enumerate() {
            if let Some((prefix, kind)) = self.pieces.get(i) {
                out.push_str(prefix);
                kind.apply(*number, &mut out);
            } else {
                let (prefix, kind) = &self.pieces[n - 1];
                if prefix.is_empty() {
                    out.push_str(&self.suffix);
                } else {
                    out.push_str(prefix);
                }
                kind.apply(*number, &mut out);
            }
        }
        out.push_str(&self.suffix);
        out
    }

    /// Formats the last number only, as lists do when they do not repeat the
    /// numbers of outer lists.
    pub fn apply_last(&self, numbers: &[u64]) -> String {
        let Some(last) = numbers.last() else {
            return String::new();
        };
        let i = (numbers.len() - 1).min(self.pieces.len() - 1);
        let (prefix, kind) = &self.pieces[i];
        let mut out = String::new();
        // Keep an opening bracket such as "(" but not a separator.
        if i == 0 {
            out.push_str(prefix);
        }
        kind.apply(*last, &mut out);
        out.push_str(&self.suffix);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(p: &str, n: &[u64]) -> String {
        Numbering::parse(p).unwrap().apply(n)
    }

    #[test]
    fn patterns() {
        assert_eq!(fmt("1.", &[3]), "3.");
        assert_eq!(fmt("1.1", &[2, 3]), "2.3");
        assert_eq!(fmt("1.1", &[2, 3, 4]), "2.3.4");
        assert_eq!(fmt("1.", &[1, 2]), "1.2.");
        assert_eq!(fmt("(a)", &[28]), "(ab)");
        assert_eq!(fmt("I", &[1994]), "MCMXCIV");
        assert_eq!(fmt("i)", &[4]), "iv)");
        assert_eq!(fmt("1 / 1", &[3, 10]), "3 / 10");
        assert_eq!(fmt("*", &[2]), "†");
        assert!(Numbering::parse("--").is_none());
    }

    #[test]
    fn zeros_and_quotes() {
        assert_eq!(fmt("001", &[7]), "007");
        assert_eq!(fmt("001", &[1234]), "1234");
        assert_eq!(fmt("R-2001", &[5]), "R-2005");
        assert_eq!(fmt("'Annex' A.1", &[2, 3]), "Annex B.3");
        assert_eq!(fmt("1'", &[2]), "2'");
        assert_eq!(fmt("1''", &[2]), "2''");
        assert!(Numbering::parse("'Annex'").is_none());
        assert_eq!(fmt("一", &[0]), "零");
        assert_eq!(fmt("一", &[10_000_010]), "一千万零一十");
    }

    /// Other scripts count as they do in Typst.
    #[test]
    fn numbers_of_the_world() {
        let known: &[(&str, &[(u64, &str)])] = &[
            (
                "α",
                &[
                    (1, "α"),
                    (5, "ε"),
                    (9, "θ"),
                    (10, "ι"),
                    (11, "ια"),
                    (16, "ιστ"),
                    (20, "κ"),
                    (27, "κζ"),
                    (46, "μστ"),
                    (50, "ν"),
                    (99, "ϟθ"),
                    (110, "ρι"),
                    (199, "ρϟθ"),
                    (305, "τε"),
                    (444, "υμδ"),
                    (999, "ϡϟθ"),
                    (1000, "͵α"),
                    (1001, "͵αα"),
                    (1010, "͵αι"),
                    (1234, "͵ασλδ"),
                    (9999, "͵θϡϟθ"),
                ],
            ),
            (
                "Α",
                &[
                    (1, "Α"),
                    (5, "Ε"),
                    (9, "Θ"),
                    (10, "Ι"),
                    (11, "ΙΑ"),
                    (16, "ΙΣΤ"),
                    (20, "Κ"),
                    (27, "ΚΖ"),
                    (46, "ΜΣΤ"),
                    (50, "Ν"),
                    (99, "ϞΘ"),
                    (110, "ΡΙ"),
                    (199, "ΡϞΘ"),
                    (305, "ΤΕ"),
                    (444, "ΥΜΔ"),
                    (999, "ϠϞΘ"),
                    (1000, "͵Α"),
                    (1001, "͵ΑΑ"),
                    (1010, "͵ΑΙ"),
                    (1234, "͵ΑΣΛΔ"),
                    (9999, "͵ΘϠϞΘ"),
                ],
            ),
            (
                "א",
                &[
                    (1, "א"),
                    (5, "ה"),
                    (9, "ט"),
                    (10, "י"),
                    (11, "יא"),
                    (16, "טז"),
                    (20, "כ"),
                    (27, "כז"),
                    (46, "מו"),
                    (50, "נ"),
                    (99, "צט"),
                    (110, "קי"),
                    (199, "קצט"),
                    (305, "שה"),
                    (444, "תמד"),
                    (999, "תתקצט"),
                    (1000, "תתר"),
                ],
            ),
            (
                "أ",
                &[
                    (1, "أ"),
                    (5, "ه‍"),
                    (9, "ط"),
                    (10, "ي"),
                    (11, "ك"),
                    (16, "ع"),
                    (20, "ر"),
                    (27, "ظ"),
                    (46, "أص"),
                    (50, "أت"),
                    (99, "جس"),
                    (110, "جض"),
                    (199, "زج"),
                    (305, "يذ"),
                    (444, "سخ"),
                    (999, "أزق"),
                    (1000, "أزر"),
                    (1001, "أزش"),
                    (1010, "أحب"),
                    (1234, "أعب"),
                    (9999, "لشج"),
                    (10010, "لشن"),
                    (100000, "دسسل"),
                    (1234567, "أغوقق"),
                    (100000000, "ه‍تقيغع"),
                ],
            ),
            (
                "١",
                &[
                    (1, "١"),
                    (5, "٥"),
                    (9, "٩"),
                    (10, "١٠"),
                    (11, "١١"),
                    (16, "١٦"),
                    (20, "٢٠"),
                    (27, "٢٧"),
                    (46, "٤٦"),
                    (50, "٥٠"),
                    (99, "٩٩"),
                    (110, "١١٠"),
                    (199, "١٩٩"),
                    (305, "٣٠٥"),
                    (444, "٤٤٤"),
                    (999, "٩٩٩"),
                    (1000, "١٠٠٠"),
                    (1001, "١٠٠١"),
                    (1010, "١٠١٠"),
                    (1234, "١٢٣٤"),
                    (9999, "٩٩٩٩"),
                    (10010, "١٠٠١٠"),
                    (100000, "١٠٠٠٠٠"),
                    (1234567, "١٢٣٤٥٦٧"),
                    (100000000, "١٠٠٠٠٠٠٠٠"),
                ],
            ),
            (
                "۱",
                &[
                    (1, "۱"),
                    (5, "۵"),
                    (9, "۹"),
                    (10, "۱۰"),
                    (11, "۱۱"),
                    (16, "۱۶"),
                    (20, "۲۰"),
                    (27, "۲۷"),
                    (46, "۴۶"),
                    (50, "۵۰"),
                    (99, "۹۹"),
                    (110, "۱۱۰"),
                    (199, "۱۹۹"),
                    (305, "۳۰۵"),
                    (444, "۴۴۴"),
                    (999, "۹۹۹"),
                    (1000, "۱۰۰۰"),
                    (1001, "۱۰۰۱"),
                    (1010, "۱۰۱۰"),
                    (1234, "۱۲۳۴"),
                    (9999, "۹۹۹۹"),
                    (10010, "۱۰۰۱۰"),
                    (100000, "۱۰۰۰۰۰"),
                    (1234567, "۱۲۳۴۵۶۷"),
                    (100000000, "۱۰۰۰۰۰۰۰۰"),
                ],
            ),
            (
                "१",
                &[
                    (1, "१"),
                    (5, "५"),
                    (9, "९"),
                    (10, "१०"),
                    (11, "११"),
                    (16, "१६"),
                    (20, "२०"),
                    (27, "२७"),
                    (46, "४६"),
                    (50, "५०"),
                    (99, "९९"),
                    (110, "११०"),
                    (199, "१९९"),
                    (305, "३०५"),
                    (444, "४४४"),
                    (999, "९९९"),
                    (1000, "१०००"),
                    (1001, "१००१"),
                    (1010, "१०१०"),
                    (1234, "१२३४"),
                    (9999, "९९९९"),
                    (10010, "१००१०"),
                    (100000, "१०००००"),
                    (1234567, "१२३४५६७"),
                    (100000000, "१००००००००"),
                ],
            ),
            (
                "১",
                &[
                    (1, "১"),
                    (5, "৫"),
                    (9, "৯"),
                    (10, "১০"),
                    (11, "১১"),
                    (16, "১৬"),
                    (20, "২০"),
                    (27, "২৭"),
                    (46, "৪৬"),
                    (50, "৫০"),
                    (99, "৯৯"),
                    (110, "১১০"),
                    (199, "১৯৯"),
                    (305, "৩০৫"),
                    (444, "৪৪৪"),
                    (999, "৯৯৯"),
                    (1000, "১০০০"),
                    (1001, "১০০১"),
                    (1010, "১০১০"),
                    (1234, "১২৩৪"),
                    (9999, "৯৯৯৯"),
                    (10010, "১০০১০"),
                    (100000, "১০০০০০"),
                    (1234567, "১২৩৪৫৬৭"),
                    (100000000, "১০০০০০০০০"),
                ],
            ),
            (
                "ক",
                &[
                    (1, "ক"),
                    (5, "ঙ"),
                    (9, "ঝ"),
                    (10, "ঞ"),
                    (11, "ট"),
                    (16, "ত"),
                    (20, "ন"),
                    (27, "র"),
                    (46, "কঢ"),
                    (50, "কদ"),
                    (99, "গগ"),
                    (110, "গঢ"),
                    (199, "চছ"),
                    (305, "ঝথ"),
                    (444, "ডল"),
                    (999, "সছ"),
                    (1000, "সজ"),
                    (1001, "সঝ"),
                    (1010, "সদ"),
                    (1234, "কচদ"),
                    (9999, "ঝভণ"),
                    (10010, "ঝভয"),
                    (100000, "গকনহ"),
                    (1234567, "কঙপনছ"),
                    (100000000, "খসটভছহ"),
                ],
            ),
            (
                "①",
                &[
                    (1, "①"),
                    (5, "⑤"),
                    (9, "⑨"),
                    (10, "⑩"),
                    (11, "⑪"),
                    (16, "⑯"),
                    (20, "⑳"),
                    (27, "㉗"),
                    (46, "㊻"),
                    (50, "㊿"),
                    (99, "99"),
                    (110, "110"),
                    (199, "199"),
                    (305, "305"),
                    (444, "444"),
                    (999, "999"),
                    (1000, "1000"),
                    (1001, "1001"),
                    (1010, "1010"),
                    (1234, "1234"),
                    (9999, "9999"),
                    (10010, "10010"),
                    (100000, "100000"),
                    (1234567, "1234567"),
                    (100000000, "100000000"),
                ],
            ),
            (
                "⓵",
                &[
                    (1, "⓵"),
                    (5, "⓹"),
                    (9, "⓽"),
                    (10, "⓾"),
                    (11, "11"),
                    (16, "16"),
                    (20, "20"),
                    (27, "27"),
                    (46, "46"),
                    (50, "50"),
                    (99, "99"),
                    (110, "110"),
                    (199, "199"),
                    (305, "305"),
                    (444, "444"),
                    (999, "999"),
                    (1000, "1000"),
                    (1001, "1001"),
                    (1010, "1010"),
                    (1234, "1234"),
                    (9999, "9999"),
                    (10010, "10010"),
                    (100000, "100000"),
                    (1234567, "1234567"),
                    (100000000, "100000000"),
                ],
            ),
            (
                "一",
                &[
                    (1, "一"),
                    (5, "五"),
                    (9, "九"),
                    (10, "十"),
                    (11, "十一"),
                    (16, "十六"),
                    (20, "二十"),
                    (27, "二十七"),
                    (46, "四十六"),
                    (50, "五十"),
                    (99, "九十九"),
                    (110, "一百一十"),
                    (199, "一百九十九"),
                    (305, "三百零五"),
                    (444, "四百四十四"),
                    (999, "九百九十九"),
                    (1000, "一千"),
                    (1001, "一千零一"),
                    (1010, "一千零一十"),
                    (1234, "一千二百三十四"),
                    (9999, "九千九百九十九"),
                    (10010, "一万零一十"),
                    (100000, "十万"),
                    (1234567, "一百二十三万四千五百六十七"),
                    (100000000, "一亿"),
                ],
            ),
            (
                "壹",
                &[
                    (1, "壹"),
                    (5, "伍"),
                    (9, "玖"),
                    (10, "拾"),
                    (11, "拾壹"),
                    (16, "拾陆"),
                    (20, "贰拾"),
                    (27, "贰拾柒"),
                    (46, "肆拾陆"),
                    (50, "伍拾"),
                    (99, "玖拾玖"),
                    (110, "壹佰壹拾"),
                    (199, "壹佰玖拾玖"),
                    (305, "叁佰零伍"),
                    (444, "肆佰肆拾肆"),
                    (999, "玖佰玖拾玖"),
                    (1000, "壹仟"),
                    (1001, "壹仟零壹"),
                    (1010, "壹仟零壹拾"),
                    (1234, "壹仟贰佰叁拾肆"),
                    (9999, "玖仟玖佰玖拾玖"),
                    (10010, "壹万零壹拾"),
                    (100000, "拾万"),
                    (1234567, "壹佰贰拾叁万肆仟伍佰陆拾柒"),
                    (100000000, "壹亿"),
                ],
            ),
            (
                "あ",
                &[
                    (1, "あ"),
                    (5, "お"),
                    (9, "け"),
                    (10, "こ"),
                    (11, "さ"),
                    (16, "た"),
                    (20, "と"),
                    (27, "ひ"),
                    (46, "ん"),
                    (50, "あえ"),
                    (99, "いき"),
                    (110, "いつ"),
                    (199, "えそ"),
                    (305, "かへ"),
                    (444, "けほ"),
                    (999, "なむ"),
                    (1000, "なめ"),
                    (1001, "なも"),
                    (1010, "なわ"),
                    (1234, "はよ"),
                    (9999, "えむち"),
                    (10010, "えむふ"),
                    (100000, "ああされ"),
                    (1234567, "しまとて"),
                    (100000000, "にそたをい"),
                ],
            ),
            (
                "い",
                &[
                    (1, "い"),
                    (5, "ほ"),
                    (9, "り"),
                    (10, "ぬ"),
                    (11, "る"),
                    (16, "た"),
                    (20, "ね"),
                    (27, "お"),
                    (46, "せ"),
                    (50, "いは"),
                    (99, "ろほ"),
                    (110, "ろた"),
                    (199, "にる"),
                    (305, "へむ"),
                    (444, "りな"),
                    (999, "なを"),
                    (1000, "なわ"),
                    (1001, "なか"),
                    (1010, "なむ"),
                    (1234, "のを"),
                    (9999, "にうて"),
                    (10010, "にうせ"),
                    (100000, "もをけ"),
                    (1234567, "るみみそ"),
                    (100000000, "ねむちたお"),
                ],
            ),
            (
                "ア",
                &[
                    (1, "ア"),
                    (5, "オ"),
                    (9, "ケ"),
                    (10, "コ"),
                    (11, "サ"),
                    (16, "タ"),
                    (20, "ト"),
                    (27, "ヒ"),
                    (46, "ン"),
                    (50, "アエ"),
                    (99, "イキ"),
                    (110, "イツ"),
                    (199, "エソ"),
                    (305, "カヘ"),
                    (444, "ケホ"),
                    (999, "ナム"),
                    (1000, "ナメ"),
                    (1001, "ナモ"),
                    (1010, "ナワ"),
                    (1234, "ハヨ"),
                    (9999, "エムチ"),
                    (10010, "エムフ"),
                    (100000, "アアサレ"),
                    (1234567, "シマトテ"),
                    (100000000, "ニソタヲイ"),
                ],
            ),
            (
                "イ",
                &[
                    (1, "イ"),
                    (5, "ホ"),
                    (9, "リ"),
                    (10, "ヌ"),
                    (11, "ル"),
                    (16, "タ"),
                    (20, "ネ"),
                    (27, "オ"),
                    (46, "セ"),
                    (50, "イハ"),
                    (99, "ロホ"),
                    (110, "ロタ"),
                    (199, "ニル"),
                    (305, "ヘム"),
                    (444, "リナ"),
                    (999, "ナヲ"),
                    (1000, "ナワ"),
                    (1001, "ナカ"),
                    (1010, "ナム"),
                    (1234, "ノヲ"),
                    (9999, "ニウテ"),
                    (10010, "ニウセ"),
                    (100000, "モヲケ"),
                    (1234567, "ルミミソ"),
                    (100000000, "ネムチタオ"),
                ],
            ),
            (
                "ㄱ",
                &[
                    (1, "ㄱ"),
                    (5, "ㅁ"),
                    (9, "ㅈ"),
                    (10, "ㅊ"),
                    (11, "ㅋ"),
                    (16, "ㄱㄴ"),
                    (20, "ㄱㅂ"),
                    (27, "ㄱㅍ"),
                    (46, "ㄷㄹ"),
                    (50, "ㄷㅇ"),
                    (99, "ㅅㄱ"),
                    (110, "ㅅㅌ"),
                    (199, "ㅎㄷ"),
                    (305, "ㄱㅅㅋ"),
                    (444, "ㄴㄷㅊ"),
                    (999, "ㅁㄱㅁ"),
                    (1000, "ㅁㄱㅂ"),
                    (1001, "ㅁㄱㅅ"),
                    (1010, "ㅁㄴㄴ"),
                    (1234, "ㅂㄹㄴ"),
                    (9999, "ㄷㅇㅎㄷ"),
                    (10010, "ㄷㅇㅎㅎ"),
                    (100000, "ㄴㅇㅂㄴㅌ"),
                    (1234567, "ㄴㄹㄱㅌㅋㅁ"),
                    (100000000, "ㅍㄷㅍㄱㄴㄱㄴ"),
                ],
            ),
            (
                "가",
                &[
                    (1, "가"),
                    (5, "마"),
                    (9, "자"),
                    (10, "차"),
                    (11, "카"),
                    (16, "가나"),
                    (20, "가바"),
                    (27, "가파"),
                    (46, "다라"),
                    (50, "다아"),
                    (99, "사가"),
                    (110, "사타"),
                    (199, "하다"),
                    (305, "가사카"),
                    (444, "나다차"),
                    (999, "마가마"),
                    (1000, "마가바"),
                    (1001, "마가사"),
                    (1010, "마나나"),
                    (1234, "바라나"),
                    (9999, "다아하다"),
                    (10010, "다아하하"),
                    (100000, "나아바나타"),
                    (1234567, "나라가타카마"),
                    (100000000, "파다파가나가나"),
                ],
            ),
            (
                "*",
                &[
                    (1, "*"),
                    (5, "¶"),
                    (9, "‡‡"),
                    (10, "§§"),
                    (11, "¶¶"),
                    (16, "§§§"),
                    (20, "††††"),
                ],
            ),
        ];
        for (pattern, values) in known {
            for (n, text) in *values {
                assert_eq!(fmt(pattern, &[*n]), *text, "{pattern} {n}");
            }
        }
    }

    #[test]
    fn large_numbers_do_no_harm() {
        for pattern in "1 a A i I α Α א أ ١ ক ① ⓵ 一 壹 あ い ㄱ 가 *".split(' ') {
            for n in [0, 1, u64::MAX] {
                assert!(fmt(pattern, &[n]).len() < 100, "{pattern} {n}");
            }
        }
    }

    #[test]
    fn long_rows_become_digits() {
        let write = |p: &str, n: u64| Numbering::parse(p).expect("pattern").apply(&[n]);
        assert_eq!(write("I", 49_001), format!("{}I", "M".repeat(49)));
        assert_eq!(write("I", 70_000), "70000");
        assert_eq!(write("*", 49), "*".repeat(9));
        assert_eq!(write("*", 1000), "1000");
        let long = format!("'{}' 1 end", "x".repeat(70));
        assert!(write(&long, 2).ends_with(" 2 end"));
        assert!(Numbering::parse(&"1".repeat(257)).is_none());
    }
}
