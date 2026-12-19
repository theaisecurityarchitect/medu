//! Finds signs in a text that are not shown, but that programs read: they turn
//! the order of letters, or hold words that people do not notice.
//!
//! Most of them have their place in some script, so it is looked at where they
//! stand. Where they make no sense a few are left over from copying, and many
//! are a hiding place.

/// How many signs that make no sense where they stand are let pass.
const SPARE: usize = 7;

/// What a sign that is not shown does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quiet {
    /// Nothing that any text needs.
    Never,
    /// It is a letter that names the region of a flag.
    Tag,
    /// It chooses the look of the letter before it.
    Look,
    /// It chooses a form of an ideograph.
    Form,
    /// It says in which direction something runs.
    Way,
    /// Others.
    Other,
}

fn quiet(c: char) -> Option<Quiet> {
    Some(match u32::from(c) {
        0xe0000..=0xe007f => Quiet::Tag,
        0xe0100..=0xe01ef => Quiet::Form,
        0x2065 | 0x206a..=0x206f | 0xfff0..=0xfff8 | 0x1bca0..=0x1bca3 | 0xe0080..=0xe0fff => {
            Quiet::Never
        }
        0xfe00..=0xfe0f => Quiet::Look,
        0x61c | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069 => Quiet::Way,
        0xad
        | 0x34f
        | 0x115f..=0x1160
        | 0x17b4..=0x17b5
        | 0x180b..=0x180f
        | 0x200b..=0x200d
        | 0x2060..=0x2064
        | 0x3164
        | 0xfeff
        | 0xffa0
        | 0x1d173..=0x1d17a => Quiet::Other,
        _ => return None,
    })
}

/// Whether letters of a script that runs from right to left.
fn is_rtl(c: char) -> bool {
    matches!(u32::from(c), 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfefe | 0x10800..=0x10fff | 0x1e800..=0x1efff)
}

/// Whether a sign of the last kind has its place between two letters.
fn fits(c: char, before: char, after: char, since: usize) -> bool {
    let [a, b] = [before, after].map(u32::from);
    let near = |is: fn(u32) -> bool| is(a) || is(b);
    match u32::from(c) {
        // Between letters, and not after each one.
        0xad => before.is_alphabetic() && after.is_alphabetic() && since >= 2,
        0x34f => matches!(b, 0x300..=0x36f | 0x591..=0x5bd | 0x610..=0x65f | 0x1ab0..=0x1aff),
        0x115f..=0x1160 => {
            near(|c| matches!(c, 0x1100..=0x11ff | 0xa960..=0xa97f | 0xd7b0..=0xd7ff))
        }
        0x17b4..=0x17b5 => matches!(a, 0x1780..=0x17ff),
        0x180b..=0x180f => near(|c| matches!(c, 0x1800..=0x18af)),
        // It ends lines within words of some scripts, and in addresses.
        0x200b => {
            near(
                |c| matches!(c, 0xe00..=0x109f | 0x1780..=0x17ff | 0x1950..=0x1aad | 0x2e80..=0xffff | 0x20000..=0x3ffff),
            ) || before.is_ascii_punctuation()
        }
        // They join and part letters, and make one picture of several.
        0x200c..=0x200d => near(
            |c| matches!(c, 0x600..=0x1cff | 0x2190..=0x2bff | 0xa800..=0xabff | 0x10a00..=0x11fff | 0x1e900..=0x1e95f | 0x1f000..=0x1faff),
        ),
        0x2060 | 0xfeff => !before.is_alphanumeric() || !after.is_alphanumeric(),
        0x1d173..=0x1d17a => near(|c| matches!(c, 0x1d100..=0x1d172 | 0x1d17b..=0x1d1ff)),
        _ => false,
    }
}

/// A note on signs in a text that are not shown, but make people and programs
/// read different things.
pub fn signs(text: &str) -> Option<String> {
    if text.is_ascii() || !text.chars().any(|c| quiet(c).is_some()) {
        return None;
    }
    let near = |at: usize| -> String {
        let shown = |c: &char| !c.is_control() && quiet(*c).is_none();
        text[at..].chars().filter(shown).take(30).collect()
    };
    if let Some(at) = text.find(['\u{202d}', '\u{202e}']) {
        return Some(format!(
            "a sign before \"{}\" turns the order of the letters, so people read another text there than programs do (U+202D or U+202E); languages from right to left do not need it",
            near(at)
        ));
    }
    // Letters that only say the region of a flag. There are pictures of three.
    const FLAGS: [&str; 3] = ["gbeng\u{7f}", "gbsct\u{7f}", "gbwls\u{7f}"];
    let mut end = 0;
    for (at, c) in text.char_indices() {
        if at < end {
            continue;
        }
        if c == '\u{1f3f4}' {
            let after = &text[at + c.len_utf8()..];
            let tags = after.chars().take_while(|c| quiet(*c) == Some(Quiet::Tag));
            let name: String = tags
                .take(8)
                .filter_map(|c| char::from_u32(u32::from(c) - 0xe0000))
                .collect();
            if FLAGS.contains(&name.as_str()) {
                end = at + c.len_utf8() + 4 * name.len();
            }
        }
        if quiet(c) == Some(Quiet::Tag) {
            return Some(format!(
                "there are letters before \"{}\" that are never shown, but that programs read (U+E0000 to U+E007F)",
                near(at)
            ));
        }
    }
    let hides = |at: usize, c: char| {
        Some(format!(
            "there are signs before \"{}\" that are never shown, but that can hold words for programs (U+{:04X})",
            near(at + c.len_utf8()),
            u32::from(c)
        ))
    };

    let has_rtl = text.chars().any(is_rtl);
    let words = text.split_whitespace().count();
    let shown = text.chars().filter(|c| quiet(*c).is_none()).count();
    let ideographs = text
        .chars()
        .filter(|c| matches!(u32::from(*c), 0x3400..=0x9fff | 0x20000..=0x3ffff))
        .count();
    // The last sign, the last one that is shown, and how many signs were not
    // shown since then.
    let (mut last, mut before, mut run) = (' ', ' ', 0);
    // How many letters there were since the last place where a word may part.
    let mut since = 2;
    let (mut odd, mut ways, mut forms) = (0, 0, 0);
    let mut looks = [0_usize; 16];
    let mut kinds: Vec<char> = Vec::new();
    let mut open = false;
    // What is shown next, from the end.
    let mut after: Vec<char> = Vec::new();
    let mut next = ' ';
    for c in text.chars().rev() {
        after.push(next);
        if quiet(c).is_none() {
            next = c;
        }
    }
    for (at, c) in text.char_indices() {
        let next = after.pop().unwrap_or(' ');
        let Some(kind) = quiet(c) else {
            (last, before, run) = (c, c, 0);
            since += 1;
            continue;
        };
        let mut is_odd = false;
        match kind {
            Quiet::Never => return hides(at, c),
            Quiet::Tag => {
                last = c;
                continue;
            }
            // One sign that chooses how the letter before it looks is usual,
            // after letters that have several looks.
            Quiet::Look | Quiet::Form => {
                let is_look = kind == Quiet::Look;
                let is_twice = matches!(quiet(last), Some(Quiet::Look | Quiet::Form));
                let is_drawn = matches!(c, '\u{fe0e}' | '\u{fe0f}');
                if is_twice
                    || last.is_ascii_alphabetic()
                    || last.is_whitespace()
                    || !is_look && u32::from(last) < 0x2e80
                    || last.is_ascii() && !is_drawn && (last, c) != ('0', '\u{fe00}')
                {
                    return hides(at, c);
                }
                if is_look {
                    looks[u32::from(c) as usize & 15] += 1;
                    // Digits have another look on keys only.
                    is_odd = last.is_ascii() && next != '\u{20e3}';
                } else {
                    forms += 1;
                    if !kinds.contains(&c) {
                        kinds.push(c);
                    }
                }
                let kinds_of_look = looks[..14].iter().filter(|n| **n > 0).count();
                // Both letters and pictures are chosen, again and again.
                let is_mixed = looks[14].min(looks[15]) >= 4;
                let is_many = forms >= 32 && 4 * forms > ideographs && kinds.len() > 1;
                if kinds_of_look >= 4 || is_mixed || is_many || kinds.len() >= 8 {
                    return hides(at, c);
                }
            }
            Quiet::Way => {
                ways += 1;
                // They go around something, or stand beside letters that run
                // the other way.
                let is_start = matches!(c, '\u{2066}'..='\u{2068}' | '\u{202a}' | '\u{202b}');
                let is_end = matches!(c, '\u{2069}' | '\u{202c}');
                is_odd = if is_start || is_end {
                    is_end && open
                } else {
                    !has_rtl
                };
                open = is_start;
            }
            Quiet::Other => {
                is_odd = !fits(c, before, next, since);
                if c == '\u{ad}' {
                    since = 0;
                }
            }
        }
        if kind != Quiet::Way {
            open = false;
            run += 1;
        }
        odd += usize::from(is_odd);
        // Nothing needs many of them after each other.
        if run > 3 || odd > SPARE || odd > 3 && 4 * odd > shown || ways > 2 * words + SPARE {
            return hides(at, c);
        }
        last = c;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::signs;

    #[test]
    fn signs_that_have_their_place_are_let_pass() {
        for text in [
            "السلام عليكم ورحمة",
            "می\u{200c}خواهم کتاب\u{200c}های خود را \u{200f}(۱۲۳)\u{200f}",
            "❤\u{fe0f}\u{200d}🔥 1\u{fe0f}\u{20e3} #\u{fe0f}\u{20e3} 👨\u{200d}👩\u{200d}👧\u{200d}👦 ✂\u{fe0e}",
            "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f} and 🏴",
            "क्\u{200d}ष क्\u{200c}ष",
            "a ∩\u{fe00} b ≨\u{fe00} c 0\u{fe00}",
            "ᠮᠣᠩᠭᠣᠯ\u{180b} ᠪᠢᠴᠢᠭ\u{180e}ᠠ",
            "葛\u{e0100}飾区と辻\u{e0101}さん、〇\u{fe00}",
            "Donau\u{ad}dampf\u{ad}schiff\u{ad}fahrts\u{ad}gesell\u{ad}schafts\u{ad}kapi\u{ad}täns\u{ad}mütze",
            "https://a.example/\u{200b}one/\u{200b}two/\u{200b}three/\u{200b}four/\u{200b}five/\u{200b}six/\u{200b}seven/\u{200b}eight",
            "Hello \u{2068}Anna\u{2069}, you have \u{2068}3\u{2069} new letters from \u{2068}Bob\u{2069}",
            "A copied\u{200b} text\u{feff}",
        ] {
            assert_eq!(signs(text), None, "{text}");
        }
    }

    #[test]
    fn signs_that_hold_words_are_found() {
        let many = |signs: &[char]| -> String {
            let each = signs.iter().cycle().take(60);
            each.fold("In".to_owned(), |t, c| t + &c.to_string()) + "voice"
        };
        // With letters in between.
        let between = |signs: &[char], letters: &str| -> String {
            let each = signs.iter().cycle().zip(letters.chars().cycle());
            each.take(60).fold(String::new(), |t, (s, c)| {
                t + &c.to_string() + &s.to_string()
            })
        };
        for text in [
            many(&['\u{200e}', '\u{200f}', '\u{61c}']),
            many(&['\u{2066}', '\u{2069}', '\u{2067}', '\u{2069}']),
            many(&['\u{34f}', '\u{ad}']),
            many(&['\u{3164}', '\u{ffa0}', '\u{115f}', '\u{1160}']),
            many(&['\u{180b}', '\u{180c}', '\u{180d}', '\u{180e}']),
            many(&['\u{1d173}', '\u{1d174}']),
            many(&['\u{e0249}', '\u{e0267}']),
            many(&['\u{e00c9}', '\u{e00e7}']),
            between(&['\u{200b}', '\u{200c}'], "A long invoice with many words "),
            between(&['\u{ad}'], "invoice"),
            between(&['\u{fe04}', '\u{fe09}'], "12345"),
            between(&['\u{e0149}', '\u{e0167}', '\u{e0168}'], "日本語文章請求書"),
            between(&['\u{fe0e}', '\u{fe0f}'], "❤✂☎"),
            between(&['\u{200e}', '\u{200f}', '\u{61c}'], "السلام"),
            "🏴\u{e0049}\u{e0067}\u{e006e}\u{e006f}\u{e0072}\u{e0065}".into(),
            "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}\u{e0061}".into(),
        ] {
            assert!(signs(&text).is_some(), "{}", text.escape_unicode());
        }
    }
}
