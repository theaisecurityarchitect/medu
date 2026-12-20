//! Texts with marks: what was protected by braces, set in italics and so on
//! stays with the text as control characters, which no text from outside can
//! hold.

/// Letters that keep their case.
pub const PROTECT: (char, char) = ('\u{1}', '\u{2}');
/// Italics.
pub const ITALIC: (char, char) = ('\u{3}', '\u{4}');
/// Bold.
pub const BOLD: (char, char) = ('\u{5}', '\u{6}');
/// Superscript.
pub const RAISED: (char, char) = ('\u{7}', '\u{8}');
/// Subscript.
pub const LOWERED: (char, char) = ('\u{e}', '\u{f}');
/// Small capitals.
pub const SMALL: (char, char) = ('\u{10}', '\u{11}');

/// The text without its marks.
pub fn bare(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// Reads a text from JSON, in which tags such as `<i>` may stand, as
/// programs that manage literature write them.
pub fn tagged(text: &str) -> String {
    const TAGS: &[(&str, (char, char))] = &[
        ("<i>", ITALIC),
        ("<em>", ITALIC),
        ("<b>", BOLD),
        ("<strong>", BOLD),
        ("<sup>", RAISED),
        ("<sub>", LOWERED),
        ("<sc>", SMALL),
        ("<span class=\"nocase\">", PROTECT),
        ("<span style=\"font-variant:small-caps;\">", SMALL),
        ("<span style=\"font-variant: small-caps;\">", SMALL),
    ];
    let mut out = String::with_capacity(text.len());
    let mut open: Vec<(&str, char)> = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            if let Some((tag, mark)) = TAGS.iter().find(|(t, _)| rest.starts_with(t)) {
                let name = tag[1..].split([' ', '>']).next().unwrap_or("");
                out.push(mark.0);
                open.push((name, mark.1));
                rest = &rest[tag.len()..];
                continue;
            }
            if let Some((name, end)) = open.last()
                && let Some(after) = rest
                    .strip_prefix("</")
                    .and_then(|r| r.strip_prefix(name))
                    .and_then(|r| r.strip_prefix('>'))
            {
                out.push(*end);
                open.pop();
                rest = after;
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        if c.is_whitespace() {
            if c == '\u{a0}' || c == '\u{202f}' {
                out.push(c);
            } else if !out.ends_with(' ') {
                out.push(' ');
            }
        } else if !c.is_control() {
            out.push(c);
        }
    }
    while let Some((_, end)) = open.pop() {
        out.push(end);
    }
    out.trim_matches(' ').to_owned()
}
