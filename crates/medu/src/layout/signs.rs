//! Finds signs in a text that are not shown, but that programs read: they turn
//! the order of letters, or hold words that people do not notice.
//!
//! Most of them have their place in some script, so it is looked at where they
//! stand. Where they make no sense a few are left over from copying, and many
//! are a hiding place.

use std::collections::HashMap;

/// How many signs that make no sense where they stand are let pass.
const SPARE: usize = 7;
/// The same for those that only say that a text runs from left to right, which
/// some programs put behind each name.
const MARKS: usize = 32;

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
        0x2065 | 0x206a..=0x206f | 0xfff0..=0xfffb | 0x1bca0..=0x1bca3 | 0xe0080..=0xe0fff => {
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

/// For each sign that says in which direction something runs, from which place
/// to which, and whether it makes sense: whether what it begins ends again and
/// holds something, and whether what it ends has begun.
fn ways(text: &str) -> HashMap<usize, bool> {
    struct Open {
        at: usize,
        sign: char,
        /// Whether something is shown in it, and whether some of that runs from
        /// right to left.
        holds: [bool; 2],
    }
    let has_rtl = text.chars().any(is_rtl);
    let mut all = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    // Those that are used the most come first, as programs use only one.
    let mut kinds: HashMap<char, usize> = HashMap::new();
    let is_start = |c: char| {
        matches!(
            c,
            '\u{2066}'..='\u{2068}' | '\u{202a}' | '\u{202b}' | '\u{202d}' | '\u{202e}'
        )
    };
    for c in text.chars().filter(|c| is_start(*c)) {
        *kinds.entry(c).or_default() += 1;
    }
    let usual = kinds.iter().max_by_key(|(c, n)| (**n, **c)).map(|k| *k.0);
    for (at, c) in text.char_indices() {
        if is_start(c) {
            all.insert(at, false);
            // Nobody nests them as deep as programs allow.
            if open.len() < 125 {
                open.push(Open {
                    at,
                    sign: c,
                    holds: [false; 2],
                });
            }
            continue;
        }
        if !matches!(c, '\u{2069}' | '\u{202c}') {
            if let Some(last) = open.last_mut()
                && quiet(c).is_none()
            {
                last.holds[0] |= !c.is_whitespace();
                last.holds[1] |= is_rtl(c);
            }
            continue;
        }
        let is_isolate = |o: &Open| matches!(o.sign, '\u{2066}'..='\u{2068}');
        // The end of an isolate also ends what was begun in it.
        let begun = if c == '\u{2069}' {
            open.iter().rposition(is_isolate)
        } else {
            open.len().checked_sub(1).filter(|i| !is_isolate(&open[*i]))
        };
        all.insert(at, begun.is_some());
        let Some(begun) = begun else {
            continue;
        };
        let mut holds = [false; 2];
        for (i, one) in open.drain(begun..).enumerate().rev() {
            holds = [0, 1].map(|k| holds[k] || one.holds[k]);
            let turns = matches!(one.sign, '\u{2067}' | '\u{202b}');
            let fits = has_rtl || !turns && Some(one.sign) == usual;
            all.insert(one.at, i == 0 && holds[0] && fits);
        }
        if let Some(last) = open.last_mut() {
            last.holds = [0, 1].map(|k| holds[k] || last.holds[k]);
        }
    }
    all
}

/// Whether a sign that turns the order of letters does so with those after it.
/// Around a number, as many telephones write it, it changes nothing.
fn is_turned(text: &str, at: usize, c: char) -> bool {
    let after = text[at + c.len_utf8()..].split('\u{202c}').next();
    let is_plain = |c: char| !is_rtl(c) && quiet(c) != Some(Quiet::Way);
    c == '\u{202e}' || !after.is_some_and(|a| a.chars().all(is_plain))
}

/// Whether a line may end beside a sign.
fn is_stop(c: char) -> bool {
    c.is_ascii_punctuation() || "–—…·•".contains(c)
}

/// Whether a sign that keeps a line together stands on both sides of the space
/// between a number and what it counts: "10 km".
fn is_around_space(text: &str, at: usize, c: char) -> bool {
    let (before, after) = (&text[..at], &text[at + c.len_utf8()..]);
    let is_number = |t: &str| t.ends_with(|c: char| c.is_ascii_digit());
    let first = after.strip_prefix(' ').is_some_and(|a| a.starts_with(c)) && is_number(before);
    let second = before.strip_suffix(' ').and_then(|b| b.strip_suffix(c));
    first || second.is_some_and(is_number)
}

/// Whether a letter is a vowel, also with an accent.
fn is_vowel(c: char) -> bool {
    "aeiouyàáâãäåæèéêëìíîïòóôõöøùúûüýÿāēīōūęąőűıαεηιουωάέήίόύώϊϋΐΰаеёиоуыэюяіїє"
        .contains(c.to_lowercase().next().unwrap_or(c))
}

/// Whether many fonts draw two letters as one.
fn is_pair(a: char, b: char) -> bool {
    let b = b.to_ascii_lowercase();
    match a.to_ascii_lowercase() {
        'f' => "bfhijklt".contains(b),
        't' => "tz".contains(b),
        'c' => "hkt".contains(b),
        's' => "ts".contains(b),
        _ => false,
    }
}

/// Whether a sign of Indian scripts that takes the vowel from a letter.
fn is_virama(c: u32) -> bool {
    matches!(
        c,
        0x94d | 0x9cd | 0xa4d | 0xacd | 0xb4d | 0xbcd | 0xc4d | 0xccd | 0xd4d | 0xdca
    )
}

/// For each letter whether one that runs from right to left is near it.
fn near_rtl(text: &str) -> Vec<bool> {
    const NEAR: usize = 40;
    let all: Vec<bool> = text.chars().map(is_rtl).collect();
    let mut out = vec![false; all.len()];
    let mut since = NEAR;
    for (i, is) in all.iter().enumerate() {
        since = if *is { 0 } else { since + 1 };
        out[i] = since < NEAR;
    }
    since = NEAR;
    for (i, is) in all.iter().enumerate().rev() {
        since = if *is { 0 } else { since + 1 };
        out[i] |= since < NEAR;
    }
    out
}

/// Whether a sign of the last kind has its place between two letters.
fn fits(c: char, before: char, after: char, since: usize) -> bool {
    let [a, b] = [before, after].map(u32::from);
    let near = |is: fn(u32) -> bool| is(a) || is(b);
    match u32::from(c) {
        // Between letters, and not after each one.
        // Syllables of Indian scripts may be one letter long, with signs that
        // are no letters. Accents may stand behind their letter, and some put
        // it after a hyphen.
        0xad => {
            let is_indic = matches!(a, 0x900..=0xdff);
            let is_part = before.is_ascii_digit() || "-/–—'’".contains(before);
            let is_letter =
                before.is_alphabetic() || matches!(a, 0x300..=0x36f) || is_part || is_indic;
            // One vowel is a syllable of its own in Greek and Finnish.
            let is_short = is_indic || is_vowel(before);
            is_letter && after.is_alphabetic() && (since >= 2 || is_short && since >= 1)
        }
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
            ) || is_stop(before)
                || is_stop(after)
                || before.is_lowercase() && after.is_uppercase()
                // Some put it between the parts of long words.
                || before.is_alphabetic() && after.is_alphabetic() && since >= 4
        }
        // They join and part letters, and make one picture of several.
        0x200c..=0x200d => {
            let is_arabic = |c: char| {
                c.is_alphabetic()
                    && matches!(u32::from(c), 0x600..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfefe)
            };
            match a {
                // Two letters that stand together are joined without it.
                _ if is_arabic(before) && is_arabic(after) => c == '\u{200c}',
                _ if is_arabic(before) || is_arabic(after) => true,
                // It parts letters that would become one, as in "Auflage".
                0..=0x24f if before.is_alphabetic() => c == '\u{200c}' && is_pair(before, after),
                // They say how a letter without its vowel is written.
                0x900..=0xdff => near(is_virama),
                0x2600..=0x27bf | 0x2b00..=0x2bff | 0x1f000..=0x1faff => c == '\u{200d}',
                // Books about a script show how a letter looks that is joined.
                _ if !before.is_alphanumeric() && matches!(b, 0x900..=0xdff) => true,
                _ => near(
                    |c| matches!(c, 0xe00..=0x1cff | 0xa800..=0xabff | 0x10a00..=0x11fff | 0x1e900..=0x1e95f),
                ),
            }
        }
        // They say what stands beside each other in a formula: 2a, f(x), sin x.
        0x2061..=0x2064 => {
            let is_part = |c: char| !c.is_whitespace() && !".,;:\"".contains(c);
            let are_digits = before.is_ascii_digit() && after.is_ascii_digit();
            is_part(before) && is_part(after) && !are_digits
        }
        // Lines do not end there. At a space there is another sign for it.
        0x2060 | 0xfeff => {
            let is_mark = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
            is_mark(before) || is_mark(after)
        }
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
    // Where something is: before the text after it, or after the one before.
    let near = |at: usize| -> String {
        let shown = |c: &char| !c.is_control() && quiet(*c).is_none();
        let after: String = text[at..].chars().filter(shown).take(30).collect();
        if !after.trim().is_empty() {
            return format!("before \"{after}\"");
        }
        let mut before: Vec<char> = text[..at].chars().rev().filter(shown).take(30).collect();
        before.reverse();
        format!("after \"{}\"", before.into_iter().collect::<String>())
    };
    let turns =
        |(at, c): &(usize, char)| matches!(c, '\u{202d}' | '\u{202e}') && is_turned(text, *at, *c);
    if let Some((at, _)) = text.char_indices().find(turns) {
        return Some(format!(
            "a sign {} turns the order of the letters, so people read another text there than programs do (U+202D or U+202E); languages from right to left do not need it",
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
                "there are letters {} that are never shown, but that programs read (U+E0000 to U+E007F)",
                near(at)
            ));
        }
    }
    let hides = |at: usize, c: char| {
        Some(format!(
            "there are signs {} that are never shown, but that can hold words for programs (U+{:04X})",
            near(at + c.len_utf8()),
            u32::from(c)
        ))
    };

    let near_rtl = near_rtl(text);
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
    let (mut odd, mut turns, mut forms, mut marks) = (0, 0, 0, 0);
    let (mut times, mut letters, mut parted) = (0, 0, 0);
    let ways = ways(text);
    let mut looks = [0_usize; 16];
    let mut kinds: Vec<char> = Vec::new();
    // Letters that were chosen as text and as pictures, and how many both.
    let mut drawn: HashMap<char, [bool; 2]> = HashMap::new();
    let mut both = 0;
    // What is shown next, from the end.
    let mut after: Vec<char> = Vec::new();
    let mut next = ' ';
    for c in text.chars().rev() {
        after.push(next);
        if quiet(c).is_none() {
            next = c;
        }
    }
    for (i, (at, c)) in text.char_indices().enumerate() {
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
                // Keyboards leave one behind where a picture was deleted.
                let is_lost = last.is_ascii_alphabetic() || last.is_whitespace();
                if is_twice
                    || is_lost && !is_drawn
                    || !is_look && u32::from(last) < 0x2e80
                    || last.is_ascii() && !is_drawn && (last, c) != ('0', '\u{fe00}')
                {
                    return hides(at, c);
                }
                if is_look {
                    looks[u32::from(c) as usize & 15] += 1;
                    // Digits have another look on keys only.
                    is_odd = last.is_whitespace() || last.is_ascii() && next != '\u{20e3}';
                    if is_drawn {
                        let known = drawn.entry(last).or_default();
                        let before = *known;
                        known[usize::from(c == '\u{fe0f}')] = true;
                        both += usize::from(*known == [true; 2] && before != *known);
                    }
                } else {
                    forms += 1;
                    if !kinds.contains(&c) {
                        kinds.push(c);
                    }
                }
                let kinds_of_look = looks[..14].iter().filter(|n| **n > 0).count();
                // Both letters and pictures are chosen, again and again.
                let least = looks[14].min(looks[15]);
                let is_mixed = least >= 4 && both >= 2 || least >= 16;
                let is_many = forms >= 32 && 4 * forms > ideographs && kinds.len() > 1;
                if kinds_of_look >= 4 || is_mixed || is_many || kinds.len() >= 8 {
                    return hides(at, c);
                }
            }
            Quiet::Way => {
                turns += 1;
                // They go around something, or stand beside letters that run
                // the other way.
                is_odd = match ways.get(&at) {
                    Some(makes_sense) => !makes_sense,
                    // One is enough in a place.
                    None if near_rtl[i] => {
                        quiet(last) == Some(Quiet::Way)
                            && !ways.contains_key(&(at - last.len_utf8()))
                    }
                    None => {
                        marks += 1;
                        let is_within = before.is_alphanumeric() && next.is_alphanumeric();
                        c != '\u{200e}' || is_within || marks > MARKS
                    }
                };
            }
            Quiet::Other => {
                // A second one after the first changes nothing.
                is_odd = !fits(c, before, next, since) || quiet(last) == Some(Quiet::Other);
                is_odd &= c != '\u{2060}' || !is_around_space(text, at, c);
                if matches!(c, '\u{2061}'..='\u{2064}') {
                    // In words there are many places for them. Nobody writes
                    // formulas with hundreds of them into one text.
                    letters += usize::from(before.is_alphabetic() && next.is_alphabetic());
                    times += 1;
                    is_odd |= letters > 3 * MARKS || times > 8 * MARKS;
                }
                if c == '\u{200b}' && before.is_lowercase() && next.is_lowercase() {
                    parted += 1;
                    is_odd |= parted > MARKS;
                }
                if matches!(c, '\u{ad}' | '\u{200b}') {
                    since = 0;
                }
            }
        }
        if kind != Quiet::Way {
            run += 1;
        }
        odd += usize::from(is_odd);
        // Nothing needs many of them after each other.
        if run > 3 || odd > SPARE || odd > 3 && 4 * odd > shown || turns > 2 * words + SPARE {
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
            "10\u{2060} \u{2060}km 11\u{2060} \u{2060}km 12\u{2060} \u{2060}km 13\u{2060} \u{2060}km 14\u{2060} \u{2060}km 15\u{2060} \u{2060}km",
            "ᠠ\u{200d}, \u{200d}ᠠ\u{200d}, \u{200d}ᠠ ᠡ\u{200d}, \u{200d}ᠡ\u{200d}, \u{200d}ᠡ ᠢ\u{200d}, \u{200d}ᠢ\u{200d}, \u{200d}ᠢ",
            "α\u{ad}ε\u{ad}ρο\u{ad}δρό\u{ad}μι\u{ad}ο ι\u{ad}δι\u{ad}ο\u{ad}κτη\u{ad}σί\u{ad}α α\u{ad}ε\u{ad}ρο\u{ad}δρό\u{ad}μι\u{ad}ο ι\u{ad}δι\u{ad}ο\u{ad}κτη\u{ad}σί\u{ad}α",
            "Donau\u{200b}dampf\u{200b}schiff\u{200b}fahrts Donau\u{200b}dampf\u{200b}schiff\u{200b}fahrts Donau\u{200b}dampf\u{200b}schiff\u{200b}fahrts",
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
            "Phone: \u{202d}+49 30 1234567\u{202c}",
            "get\u{200b}User\u{200b}Name get\u{200b}User\u{200b}Name get\u{200b}User\u{200b}Name get\u{200b}User\u{200b}Name",
            "Lehrer\u{200b}:innen Leser\u{200b}:innen Kund\u{200b}:innen Autor\u{200b}:innen Nutzer\u{200b}:innen Maler\u{200b}:innen Bauer\u{200b}:innen Koch\u{200b}:innen",
            "अ\u{ad}न\u{ad}प\u{ad}ढ\u{93c} क\u{ad}म\u{ad}ल न\u{ad}ग\u{ad}र स\u{ad}ड\u{93c}\u{ad}क म\u{ad}ह\u{ad}ल",
            "Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus Cafe\u{301}\u{ad}haus",
            "Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief Kfz-\u{ad}Brief",
            "Great \u{fe0f} work",
            "f\u{2061}(x) = 2\u{2062}a\u{2062}b + sin\u{2061}x − 3\u{2062}(y + 1)\u{2062}z + log\u{2061}x",
            "Auf\u{200c}lage Schiff\u{200c}fahrt Auf\u{200c}lage Schiff\u{200c}fahrt Auf\u{200c}lage Schiff\u{200c}fahrt Auf\u{200c}lage Schiff\u{200c}fahrt Auf\u{200c}lage",
            "Kunden/\u{ad}innen A4\u{ad}Papier Kunden/\u{ad}innen A4\u{ad}Papier Kunden/\u{ad}innen A4\u{ad}Papier Kunden/\u{ad}innen A4\u{ad}Papier Kunden/\u{ad}innen",
            "one–\u{200b}two—\u{200b}three–\u{200b}four—\u{200b}five–\u{200b}six—\u{200b}seven–\u{200b}eight—\u{200b}nine–\u{200b}ten",
            "sin\u{2061}−x + n!\u{2062}m + ‖a‖\u{2062}b + ⟨c⟩\u{2062}d + ∇\u{2061}e + ⌊f⌋\u{2062}g + sin\u{2061}−x + n!\u{2062}m + ‖a‖\u{2062}b",
            "র\u{200d}্যাব ক্ষ ক\u{9cd}\u{200c}ষ",
            "هـ\u{200d} ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}، ه\u{200d}",
            "🧑\u{200d}➡\u{fe0f} 🙂\u{200d}↔\u{fe0f} 🏳\u{fe0f}\u{200d}🌈 ⛹🏽\u{200d}♀\u{fe0f}",
            "OK\u{fe0f}",
            "☎\u{fe0e} ✉\u{fe0e} ☑\u{fe0e} ✂\u{fe0e} ❤\u{fe0f} ☀\u{fe0f} ⚠\u{fe0f} ✅\u{fe0f} ✔\u{fe0f}",
            "Siemens\u{200e}, Bosch\u{200e}, VW\u{200e}, BMW\u{200e}, SAP\u{200e}, BASF\u{200e}, Bayer\u{200e}, Henkel\u{200e}",
        ] {
            assert_eq!(signs(text), None, "{text}");
        }
    }

    #[test]
    fn places_are_told() {
        let note = signs("Nothing after it\u{e0041}").unwrap();
        assert!(note.contains("after \"Nothing after it\""), "{note}");
        for text in [
            "Pay \u{202e}001\u{202c} Euro",
            "Pay \u{202d}100 שלום\u{202c}",
            "\u{202d}a \u{2067}b\u{2069}\u{202c}",
        ] {
            assert!(signs(text).unwrap().contains("turns the order"), "{text}");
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
        let starts = ['\u{2066}', '\u{2067}', '\u{2068}', '\u{202a}', '\u{202b}'];
        let words = "Thank you for your order of last week and have a good day";
        let begun: String = words
            .split(' ')
            .enumerate()
            .map(|(i, w)| format!("{}{w} ", starts[i * i % 5]))
            .collect();
        let closed: String = words
            .split(' ')
            .enumerate()
            .map(|(i, w)| match i * i % 3 {
                0 => format!("\u{2066}{w}\u{2069} "),
                1 => format!("\u{2068}{w}\u{2069} "),
                _ => format!("\u{202a}{w}\u{202c} "),
            })
            .collect();
        for text in [
            begun,
            closed.repeat(2),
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
            between(&['\u{200c}', '\u{200d}', '\u{200d}'], "السلامعليكم"),
            between(&['\u{200c}', '\u{200d}'], "आपकआदश"),
            "Save → \u{200c}\u{200d}\u{200c}Print → \u{200d}\u{200d}\u{200c}Close → \u{200c}\u{200d}\u{200d}Open → \u{200c}\u{200c}\u{200d}Go".into(),
            "One, \u{200b}\u{2060}\u{feff}two, \u{2060}\u{feff}\u{200b}three, \u{feff}\u{200b}\u{2060}four, \u{200b}\u{200b}\u{2060}five".into(),
            "א ".to_owned() + &words.replace(' ', "\u{200f}\u{61c} ") + " and some more words that say nothing at all",
            "One \u{fff9}two".into(),
            words.replace(' ', "\u{2060} \u{feff}"),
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
