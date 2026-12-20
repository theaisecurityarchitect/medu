//! Turns the values of BibTeX files into plain text: accents and signs that
//! are written as commands, braces that only protect letters, and names.

use super::Person;
use super::text::{BOLD, ITALIC, LOWERED, PROTECT, RAISED};

/// Accents by the command that sets them, as combining characters.
const ACCENTS: &[(char, char)] = &[
    ('`', '\u{300}'),
    ('\'', '\u{301}'),
    ('^', '\u{302}'),
    ('~', '\u{303}'),
    ('=', '\u{304}'),
    ('u', '\u{306}'),
    ('.', '\u{307}'),
    ('"', '\u{308}'),
    ('r', '\u{30a}'),
    ('H', '\u{30b}'),
    ('v', '\u{30c}'),
    ('d', '\u{323}'),
    ('c', '\u{327}'),
    ('k', '\u{328}'),
    ('b', '\u{331}'),
];

/// Letters with accents as single characters, as most fonts have them.
const COMPOSED: &[(char, &str, &str)] = &[
    ('\u{300}', "AEIOUaeiouNn", "ÀÈÌÒÙàèìòùǸǹ"),
    (
        '\u{301}',
        "AEIOUYaeiouyCcLlNnRrSsZzGg",
        "ÁÉÍÓÚÝáéíóúýĆćĹĺŃńŔŕŚśŹźǴǵ",
    ),
    (
        '\u{302}',
        "AEIOUaeiouCcGgHhJjSsWwYy",
        "ÂÊÎÔÛâêîôûĈĉĜĝĤĥĴĵŜŝŴŵŶŷ",
    ),
    ('\u{303}', "ANOanoIiUu", "ÃÑÕãñõĨĩŨũ"),
    ('\u{304}', "AaEeIiOoUu", "ĀāĒēĪīŌōŪū"),
    ('\u{306}', "AaEeGgIiOoUu", "ĂăĔĕĞğĬĭŎŏŬŭ"),
    ('\u{307}', "CcEeGgIZz", "ĊċĖėĠġİŻż"),
    ('\u{308}', "AEIOUaeiouyY", "ÄËÏÖÜäëïöüÿŸ"),
    ('\u{30a}', "AaUu", "ÅåŮů"),
    ('\u{30b}', "OoUu", "ŐőŰű"),
    ('\u{30c}', "CcDdEeLlNnRrSsTtZzGg", "ČčĎďĚěĽľŇňŘřŠšŤťŽžǦǧ"),
    ('\u{327}', "CcSsTtGKkLlNnRr", "ÇçŞşŢţĢĶķĻļŅņŖŗ"),
    ('\u{328}', "AaEeIiUu", "ĄąĘęĮįŲų"),
];

/// Signs by the name of their command.
const SIGNS: &[(&str, &str)] = &[
    ("ss", "ß"),
    ("SS", "ẞ"),
    ("ae", "æ"),
    ("AE", "Æ"),
    ("oe", "œ"),
    ("OE", "Œ"),
    ("aa", "å"),
    ("AA", "Å"),
    ("o", "ø"),
    ("O", "Ø"),
    ("l", "ł"),
    ("L", "Ł"),
    ("i", "ı"),
    ("j", "ȷ"),
    ("th", "þ"),
    ("TH", "Þ"),
    ("dh", "ð"),
    ("DH", "Ð"),
    ("dj", "đ"),
    ("DJ", "Đ"),
    ("textendash", "–"),
    ("textemdash", "—"),
    ("textquoteright", "’"),
    ("textquoteleft", "‘"),
    ("textquotedblleft", "“"),
    ("textquotedblright", "”"),
    ("textregistered", "®"),
    ("texttrademark", "™"),
    ("copyright", "©"),
    ("ldots", "…"),
    ("dots", "…"),
    ("textellipsis", "…"),
    ("textbackslash", "\\"),
    ("textasciitilde", "~"),
    ("textasciicircum", "^"),
    ("textunderscore", "_"),
    ("textbar", "|"),
    ("textless", "<"),
    ("textgreater", ">"),
    ("textdegree", "°"),
    ("textperiodcentered", "·"),
    ("textquotesingle", "'"),
    ("guillemotleft", "«"),
    ("guillemotright", "»"),
    ("guilsinglleft", "‹"),
    ("guilsinglright", "›"),
    ("quotedblbase", "„"),
    ("quotesinglbase", "‚"),
    ("glqq", "„"),
    ("grqq", "“"),
    ("flqq", "«"),
    ("frqq", "»"),
    ("textexclamdown", "¡"),
    ("textquestiondown", "¿"),
    ("S", "§"),
    ("P", "¶"),
    ("pounds", "£"),
    ("euro", "€"),
    ("LaTeX", "LaTeX"),
    ("TeX", "TeX"),
    ("BibTeX", "BibTeX"),
    ("slash", "/"),
    ("quad", " "),
    ("qquad", " "),
    ("newline", " "),
];

/// The letter without its accents, for putting texts in order.
pub fn base(c: char) -> Option<char> {
    COMPOSED.iter().find_map(|(_, from, to)| {
        let at = to.chars().position(|t| t == c)?;
        from.chars().nth(at)
    })
}

/// Puts an accent on a letter.
pub fn accented(letter: char, accent: char, out: &mut String) {
    // An i or j without its dot is the same letter with one.
    let letter = match letter {
        'ı' => 'i',
        'ȷ' => 'j',
        c => c,
    };
    let single = COMPOSED
        .iter()
        .find(|(a, ..)| *a == accent)
        .and_then(|(_, from, to)| {
            let at = from.chars().position(|c| c == letter)?;
            to.chars().nth(at)
        });
    match single {
        Some(c) => out.push(c),
        None => {
            out.push(letter);
            out.push(accent);
        }
    }
}

/// Plain text of a value.
pub fn plain(value: &str) -> String {
    super::text::bare(&marked(value))
}

/// Text of a value in which marks show what braces protect and what
/// commands set in italics and the like; see [`super::text`].
pub fn marked(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    // What each open brace has to end with.
    let mut open: Vec<char> = Vec::new();
    let mut next = PROTECT;
    // How many single quotation marks are open.
    let mut single = 0usize;
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        i += 1;
        let look = std::mem::replace(&mut next, PROTECT);
        match c {
            '\\' => i = command(&chars, i, &mut out, &mut next),
            '{' => {
                out.push(look.0);
                open.push(look.1);
            }
            '}' => {
                if let Some(end) = open.pop() {
                    out.push(end);
                }
            }
            '$' => {
                let end = chars[i..].iter().position(|c| *c == '$');
                let Some(end) = end else { continue };
                let tex: String = chars[i..i + end].iter().collect();
                // Control characters would be taken for marks.
                let clean = |t: &str| t.chars().filter(|c| !c.is_control()).collect::<String>();
                match crate::math::parse(&tex) {
                    Ok(formula) => out.push_str(&clean(&formula.words)),
                    Err(_) => out.push_str(&clean(&tex)),
                }
                i += end + 1;
            }
            '~' => out.push('\u{a0}'),
            '-' => {
                let run = 1 + chars[i..].iter().take_while(|c| **c == '-').count();
                match run {
                    2 => out.push('–'),
                    3 => out.push('—'),
                    _ => (0..run).for_each(|_| out.push('-')),
                }
                i += run - 1;
            }
            '`' if chars.get(i) == Some(&'`') => {
                out.push('“');
                i += 1;
            }
            '\'' if chars.get(i) == Some(&'\'') => {
                out.push('”');
                i += 1;
            }
            '`' => {
                out.push('‘');
                single += 1;
            }
            '\'' if single > 0
                && !(out.ends_with(char::is_alphanumeric)
                    && chars.get(i).is_some_and(|c| c.is_alphanumeric())) =>
            {
                out.push('’');
                single -= 1;
            }
            c if c.is_whitespace() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    while let Some(end) = open.pop() {
        out.push(end);
    }
    out.trim_matches(' ').to_owned()
}

/// Reads a command whose backslash was read. Returns where to go on; `next`
/// is what the brace that follows means.
fn command(chars: &[char], mut i: usize, out: &mut String, next: &mut (char, char)) -> usize {
    let Some(&first) = chars.get(i) else {
        // Nothing follows: it is only a sign.
        out.push('\\');
        return i;
    };
    let start = i;
    if first.is_ascii_alphabetic() {
        while chars.get(i).is_some_and(char::is_ascii_alphabetic) {
            i += 1;
        }
    } else {
        i += 1;
    }
    let name: String = chars[start..i].iter().collect();
    let accent = ACCENTS
        .iter()
        .find(|(c, _)| i == start + 1 && *c == first)
        .map(|(_, a)| *a);
    if let Some(accent) = accent {
        // The letter may stand in braces, and may be a dotless i.
        let (mut at, mut braces) = (i, 0);
        while let Some(c) = chars.get(at).filter(|c| c.is_whitespace() || **c == '{') {
            braces += usize::from(*c == '{');
            at += 1;
        }
        let letter = match chars.get(at) {
            Some('\\') => match chars.get(at + 1) {
                Some(c @ ('i' | 'j'))
                    if !chars.get(at + 2).is_some_and(char::is_ascii_alphabetic) =>
                {
                    at += 1;
                    Some(*c)
                }
                _ => None,
            },
            Some(c) if c.is_alphabetic() => Some(*c),
            _ => None,
        };
        return match letter {
            Some(letter) => {
                accented(letter, accent, out);
                at += 1;
                while braces > 0 && chars.get(at) == Some(&'}') {
                    braces -= 1;
                    at += 1;
                }
                at
            }
            None => i,
        };
    }
    let space = |mut i: usize| {
        // The space after a command only ends it.
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    };
    if let Some((_, sign)) = SIGNS.iter().find(|(n, _)| *n == name) {
        out.push_str(sign);
        return space(i);
    }
    if matches!(name.as_str(), "url" | "path" | "nolinkurl" | "href") {
        let from = space(i);
        if let Some(to) = closing(chars, from) {
            if name != "href" {
                let address: String = chars[from + 1..to].iter().collect();
                out.push_str(&address_of(&address));
            }
            // Of a link the words that stand for it are shown.
            return to + 1;
        }
        return from;
    }
    match name.as_str() {
        "emph" | "textit" | "textsl" | "mkbibemph" => *next = ITALIC,
        "textbf" | "mkbibbold" => *next = BOLD,
        "textsuperscript" => *next = RAISED,
        "textsubscript" => *next = LOWERED,
        _ => {}
    }
    match first {
        // Signs that have a meaning in TeX, and spaces.
        '&' | '%' | '#' | '_' | '$' | '{' | '}' => out.push(first),
        ' ' | ',' | ';' | ':' | '\\' | '\n' => {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        // Of other commands only the text counts.
        c if c.is_ascii_alphabetic() => return space(i),
        _ => {}
    }
    i
}

/// The place of the brace that closes the one at `from`.
fn closing(chars: &[char], from: usize) -> Option<usize> {
    if chars.get(from) != Some(&'{') {
        return None;
    }
    let mut depth = 0usize;
    // An address is not longer than this.
    for (i, c) in chars.iter().enumerate().skip(from).take(4096) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// An address or number in which signs were written for TeX.
pub fn address_of(value: &str) -> String {
    let mut value = value.trim();
    for command in ["\\url{", "\\nolinkurl{", "\\path{"] {
        if let Some(inner) = value
            .strip_prefix(command)
            .and_then(|v| v.strip_suffix('}'))
        {
            value = inner.trim();
        }
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '\\' => {
                let length = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
                let (name, after) = rest.split_at(length);
                if name.is_empty() {
                    // What a backslash stands before counts as it is; the
                    // braces of "\~{}" go like all others.
                    if let Some(sign) = rest.chars().next()
                        && !sign.is_whitespace()
                    {
                        if !sign.is_control() {
                            out.push(sign);
                        }
                        rest = &rest[sign.len_utf8()..];
                    }
                } else if let Some((_, sign)) = SIGNS.iter().find(|(n, _)| *n == name) {
                    out.push_str(sign);
                    rest = after;
                }
            }
            '{' | '}' => {}
            c if c.is_whitespace() || c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Splits a text at a word that stands outside of braces.
fn split_outside<'a>(text: &'a str, word: &str) -> Vec<&'a str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut from, mut i) = (0i32, 0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ if depth == 0
                && text.is_char_boundary(i)
                && text[i..]
                    .get(..word.len())
                    .is_some_and(|t| t.eq_ignore_ascii_case(word)) =>
            {
                out.push(&text[from..i]);
                i += word.len();
                from = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&text[from..]);
    out
}

/// The words of a name. What stands in braces is one word.
fn words(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut from) = (0i32, None);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if depth == 0 && (b.is_ascii_whitespace() || b == b'~') {
            if let Some(f) = from.take() {
                out.push(&text[f..i]);
            }
        } else {
            from.get_or_insert(i);
            match b {
                b'\\' => i += 1,
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
        }
        i += 1;
    }
    if let Some(f) = from {
        out.push(&text[f..]);
    }
    out
}

/// Whether a word of a name is one like "von" or "de la".
fn is_small(word: &str) -> bool {
    !word.starts_with('{')
        && plain(word)
            .chars()
            .find(|c| c.is_alphabetic())
            .is_some_and(char::is_lowercase)
}

fn joined(words: &[&str]) -> String {
    let words: Vec<String> = words.iter().map(|w| plain(w)).collect();
    words.join(" ").trim().to_owned()
}

/// Takes words like "von der" at the start of a family name for what they
/// are, if a word follows them.
pub fn split_particle(p: &mut Person) {
    let words: Vec<&str> = p.family.split(' ').collect();
    let small = |w: &&&str| {
        w.chars()
            .find(|c| c.is_alphabetic())
            .is_some_and(char::is_lowercase)
    };
    let end = words.iter().take_while(small).count();
    if end > 0 && end < words.len() {
        let (particle, family) = (words[..end].join(" "), words[end..].join(" "));
        (p.particle, p.family) = (particle, family);
    }
}

/// Reads a list of names joined by "and".
pub fn people(value: &str) -> Vec<Person> {
    // A line may end anywhere.
    let flat: String = value
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    split_outside(&flat, " and ")
        .into_iter()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(person)
        .collect()
}

/// Reads one name: "First von Last", "von Last, First" or
/// "von Last, Jr, First". A name in braces is that of a group.
pub fn person(name: &str) -> Person {
    let name = name.trim();
    let whole = words(name);
    if let [one] = whole[..]
        && one.starts_with('{')
        && one.ends_with('}')
    {
        return Person {
            family: plain(one),
            ..Person::default()
        };
    }
    let parts = split_outside(name, ",");
    if parts.len() == 1 {
        // The family name begins with the last word, or with a "von".
        let last = whole.len().saturating_sub(1);
        let small = whole[..last].iter().position(|w| is_small(w));
        let end = small.map_or(last, |s| {
            whole[..last]
                .iter()
                .rposition(|w| is_small(w))
                .map_or(s, |r| r + 1)
        });
        return Person {
            given: joined(&whole[..small.unwrap_or(last)]),
            particle: joined(&whole[small.unwrap_or(end)..end]),
            family: joined(&whole[end..]),
            ..Person::default()
        };
    }
    let family = words(parts[0]);
    let last = family.len().saturating_sub(1);
    let end = family[..last].iter().take_while(|w| is_small(w)).count();
    let (suffix, given) = if parts.len() > 2 {
        (plain(parts[1]), parts[2..].join(","))
    } else {
        (String::new(), parts[1].to_owned())
    };
    Person {
        given: plain(&given),
        particle: joined(&family[..end]),
        family: joined(&family[end..]),
        suffix,
        ..Person::default()
    }
}
