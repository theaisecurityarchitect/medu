//! Colours for program code: a small reader of words, strings, numbers and
//! comments, the same for all languages and led by a table. It does not
//! understand the code, and it never fails: what it does not know stays plain.

use crate::geom::Color;

/// What a piece of code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Anything else.
    Plain,
    /// A word of the language.
    Keyword,
    /// A string.
    Text,
    /// A number.
    Number,
    /// A comment.
    Comment,
    /// The name of a function, a key or an attribute.
    Name,
}

impl Class {
    /// All classes, in the order of their values.
    pub const ALL: [Self; 6] = [
        Self::Plain,
        Self::Keyword,
        Self::Text,
        Self::Number,
        Self::Comment,
        Self::Name,
    ];

    /// The colour; plain code has that of the text. All are dark enough to
    /// be read on white.
    pub fn color(self) -> Option<Color> {
        let (r, g, b) = match self {
            Self::Plain => return None,
            Self::Keyword => (0xc2, 0x25, 0x3a),
            Self::Text => (0x1f, 0x75, 0x0a),
            Self::Number => (0xb6, 0x01, 0x57),
            Self::Comment => (0x6a, 0x6a, 0x72),
            Self::Name => (0x3b, 0x5b, 0xb8),
        };
        Some(Color::Rgb(
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            1.0,
        ))
    }
}

/// A line of code in pieces.
pub type Line = Vec<(String, Class)>;

struct Language {
    names: &'static [&'static str],
    words: &'static str,
    /// What begins a comment to the end of the line.
    line: &'static [&'static str],
    /// What begins and ends a longer comment.
    block: &'static [(&'static str, &'static str)],
    /// What begins and ends a string over several lines.
    long: &'static [&'static str],
    /// The signs around strings within a line.
    quotes: &'static [char],
    /// Whether capitals do not matter.
    any_case: bool,
}

const PLAIN: Language = Language {
    names: &["text", "txt", "plain"],
    words: "",
    line: &[],
    block: &[],
    long: &[],
    quotes: &[],
    any_case: false,
};
const C_STYLE: Language = Language {
    line: &["//"],
    block: &[("/*", "*/")],
    quotes: &['"', '\''],
    ..PLAIN
};
const HASH: Language = Language {
    line: &["#"],
    quotes: &['"', '\''],
    ..PLAIN
};
const LANGUAGES: &[Language] = &[
    PLAIN,
    Language {
        names: &["rust", "rs"],
        words: "as async await box break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while",
        quotes: &['"'],
        ..C_STYLE
    },
    Language {
        names: &["python", "py"],
        words: "and as assert async await break case class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return self True try while with yield",
        long: &["\"\"\"", "'''"],
        ..HASH
    },
    Language {
        names: &["javascript", "js", "typescript", "ts", "jsx", "tsx"],
        words: "abstract any as async await boolean break case catch class const continue debugger declare default delete do else enum export extends false finally for from function get if implements import in instanceof interface keyof let namespace never new null number of private protected public readonly return set static string super switch this throw true try type typeof undefined unknown var void while with yield",
        long: &["`"],
        ..C_STYLE
    },
    Language {
        names: &["json", "jsonc"],
        words: "true false null",
        quotes: &['"'],
        ..C_STYLE
    },
    Language {
        names: &["java"],
        words: "abstract assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for if implements import instanceof int interface long native new null package private protected public record return sealed short static super switch synchronized this throw throws transient true try var void volatile while yield",
        long: &["\"\"\""],
        ..C_STYLE
    },
    Language {
        names: &["kotlin", "kt"],
        words: "abstract as break by catch class companion constructor continue data do else enum false final finally for fun if import in init inner interface internal is lateinit null object open operator out override package private protected public return sealed super suspend this throw true try typealias val var when where while",
        long: &["\"\"\""],
        ..C_STYLE
    },
    Language {
        names: &["c", "cpp", "c++", "h", "hpp"],
        words: "alignas alignof auto bool break case catch char class const consteval constexpr continue decltype default delete do double else enum explicit extern false float for friend goto if inline int long mutable namespace new noexcept nullptr operator private protected public register return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while #include #define #if #ifdef #ifndef #else #elif #endif #pragma #undef",
        ..C_STYLE
    },
    Language {
        names: &["csharp", "cs", "c#"],
        words: "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event explicit extern false finally fixed float for foreach get if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly record ref return sealed set short static string struct switch this throw true try typeof uint ulong unsafe ushort using var virtual void volatile while yield",
        long: &["\"\"\""],
        ..C_STYLE
    },
    Language {
        names: &["go", "golang"],
        words: "any bool break byte case chan const continue default defer else error fallthrough false float32 float64 for func go goto if import int int32 int64 interface iota map nil package range return rune select string struct switch true type uint var",
        long: &["`"],
        ..C_STYLE
    },
    Language {
        names: &["swift"],
        words: "actor as associatedtype async await break case catch class continue default defer deinit do else enum extension false fileprivate for func guard if import in init inout internal is let nil open override private protocol public repeat rethrows return self Self some static struct subscript super switch throw throws true try typealias var where while",
        long: &["\"\"\""],
        ..C_STYLE
    },
    Language {
        names: &["php"],
        words: "abstract and array as break case catch class clone const continue declare default do echo else elseif empty enum extends false final finally fn for foreach function global if implements include instanceof interface isset match namespace new null or print private protected public readonly require require_once return static switch throw trait true try unset use var while yield",
        line: &["//", "#"],
        ..C_STYLE
    },
    Language {
        names: &["css", "scss"],
        words: "@media @import @font-face @keyframes @supports @page @layer !important",
        line: &[],
        ..C_STYLE
    },
    Language {
        names: &["ruby", "rb"],
        words: "alias and begin break case class def defined? do else elsif end ensure false for if in module next nil not or redo require rescue retry return self super then true undef unless until when while yield",
        ..HASH
    },
    Language {
        names: &["bash", "sh", "shell", "zsh"],
        words: "case do done elif else esac exit export fi for function if in local readonly return select set shift then time trap unset until while",
        ..HASH
    },
    Language {
        names: &["yaml", "yml"],
        words: "true false null yes no",
        ..HASH
    },
    Language {
        names: &["toml", "ini", "conf"],
        words: "true false",
        line: &["#", ";"],
        long: &["\"\"\"", "'''"],
        ..HASH
    },
    Language {
        names: &["sql"],
        words: "add all alter and any as asc avg between bigint boolean by case cascade char check column commit constraint count create cross current_date current_timestamp date decimal default delete desc distinct drop else end exists false foreign from full grant group having if in index inner insert int integer into is join key left like limit max min not null numeric offset on or order outer over partition primary references returning right rollback select set sum table text then timestamp true union unique update using values varchar view when where with",
        line: &["--"],
        block: &[("/*", "*/")],
        quotes: &['\'', '"'],
        any_case: true,
        ..PLAIN
    },
    Language {
        names: &["xml", "html", "svg"],
        block: &[("<!--", "-->")],
        ..PLAIN
    },
];

/// The names of all languages.
pub fn names() -> Vec<&'static str> {
    LANGUAGES.iter().flat_map(|l| l.names).copied().collect()
}

fn find(name: &str) -> Option<&'static Language> {
    let name = name.trim().to_ascii_lowercase();
    LANGUAGES.iter().find(|l| l.names.contains(&name.as_str()))
}

/// Whether the language is known.
pub fn knows(name: &str) -> bool {
    find(name).is_some()
}

/// Puts spaces for tabs, up to the next multiple of `tab`, and ends all lines
/// the same way.
pub fn even_out(text: &str, tab: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut column = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                out.push('\n');
                column = 0;
            }
            '\t' => {
                let n = tab - column % tab;
                out.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            c => {
                out.push(c);
                column += 1;
            }
        }
    }
    out
}

struct Painter {
    lines: Vec<Line>,
}

impl Painter {
    fn put(&mut self, text: &str, class: Class) {
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                self.lines.push(Vec::new());
            }
            if part.is_empty() {
                continue;
            }
            let Some(line) = self.lines.last_mut() else {
                continue;
            };
            match line.last_mut() {
                Some((last, c)) if *c == class => last.push_str(part),
                _ => line.push((part.to_owned(), class)),
            }
        }
    }
}

/// The length of a string from its opening sign to its closing one, or to
/// the end of the line.
fn string_len(s: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '\n' => return i,
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return i + c.len_utf8(),
            _ => {}
        }
    }
    s.len()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The lines of the code in coloured pieces. `text` has gone through
/// [`even_out`]. Without a language all of it is plain.
pub fn lines(text: &str, language: Option<&str>) -> Vec<Line> {
    let mut out = Painter {
        lines: vec![Vec::new()],
    };
    let language = language.and_then(find).unwrap_or(&PLAIN);
    if language.names == PLAIN.names {
        out.put(text, Class::Plain);
        return out.lines;
    }
    let words: std::collections::HashSet<&str> = language.words.split(' ').collect();
    let markup = language.names.contains(&"xml");
    let keys = ["json", "yaml", "toml", "css"]
        .iter()
        .any(|l| language.names.contains(l));
    let mut rest = text;
    // Within a tag of XML or HTML.
    let mut in_tag = false;
    'next: while let Some(c) = rest.chars().next() {
        let before = text[..text.len() - rest.len()].chars().next_back();
        let before = before.unwrap_or('\n');
        let mut take = |len: usize, class: Class, rest: &mut &str| {
            let (part, r) = rest.split_at(len);
            out.put(part, class);
            *rest = r;
        };
        for (open, close) in language.block {
            if let Some(inner) = rest.strip_prefix(open) {
                let len = inner
                    .find(close)
                    .map_or(rest.len(), |at| open.len() + at + close.len());
                take(len, Class::Comment, &mut rest);
                continue 'next;
            }
        }
        // A sign such as # may stand within a word or an address.
        let free = before.is_whitespace() || !matches!(c, '#' | ';');
        if free && language.line.iter().any(|l| rest.starts_with(l)) {
            let word = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
            if !words.contains(&rest[..word]) {
                take(
                    rest.find('\n').unwrap_or(rest.len()),
                    Class::Comment,
                    &mut rest,
                );
                continue;
            }
        }
        for mark in language.long {
            if let Some(inner) = rest.strip_prefix(mark) {
                let len = inner
                    .find(mark)
                    .map_or(rest.len(), |at| at + 2 * mark.len());
                take(len, Class::Text, &mut rest);
                continue 'next;
            }
        }
        if markup {
            let name = |from: usize| {
                rest[from..]
                    .find(|c: char| !(is_word(c) || matches!(c, ':' | '-' | '.')))
                    .map_or(rest.len(), |at| from + at)
            };
            match c {
                '<' => {
                    let sign = 1 + usize::from(rest[1..].starts_with(['/', '?', '!']));
                    take(name(sign), Class::Keyword, &mut rest);
                    in_tag = true;
                }
                '>' | '/' | '?' if in_tag => {
                    in_tag = c != '>';
                    take(1, Class::Keyword, &mut rest);
                }
                '"' | '\'' if in_tag => {
                    let len = rest[1..].find(c).map_or(rest.len(), |at| at + 2);
                    take(len, Class::Text, &mut rest);
                }
                c if in_tag && is_word(c) => take(name(0), Class::Name, &mut rest),
                c => take(c.len_utf8(), Class::Plain, &mut rest),
            }
            continue;
        }
        // Letters such as the f in f"..." may stand before a string, but a
        // sign within a longer word does not begin one.
        let prefix = text[..text.len() - rest.len()]
            .chars()
            .rev()
            .take(3)
            .take_while(|c| is_word(*c))
            .count();
        if language.quotes.contains(&c) && prefix < 3 {
            let len = string_len(rest, c);
            let is_key = keys && rest[len..].trim_start_matches(' ').starts_with(':');
            take(
                len,
                if is_key { Class::Name } else { Class::Text },
                &mut rest,
            );
            continue;
        }
        if c.is_ascii_digit() {
            let mut last = c;
            let len = rest
                .char_indices()
                .find(|(i, c)| {
                    let sign = matches!(c, '+' | '-') && matches!(last, 'e' | 'E');
                    let more = c.is_ascii_alphanumeric() || matches!(c, '_' | '.') || sign;
                    last = *c;
                    // Two dots are a range, not a part of the number.
                    !more || rest[*i..].starts_with("..")
                })
                .map_or(rest.len(), |(i, _)| i);
            take(len, Class::Number, &mut rest);
            continue;
        }
        if is_word(c) || matches!(c, '#' | '@' | '!') {
            let len = c.len_utf8()
                + rest[c.len_utf8()..]
                    .find(|c: char| !(is_word(c) || (keys && c == '-')))
                    .unwrap_or(rest.len() - c.len_utf8());
            let word = &rest[..len];
            let lower;
            let known = if language.any_case {
                lower = word.to_ascii_lowercase();
                words.contains(lower.as_str())
            } else {
                words.contains(word)
            };
            let after = rest[len..].trim_start_matches(' ');
            let named = if keys {
                after.starts_with(':') || (after.starts_with('=') && language.names[0] == "toml")
            } else {
                after.starts_with('(') || rest[len..].starts_with("!(")
            };
            let class = if known {
                Class::Keyword
            } else if named && is_word(c) {
                Class::Name
            } else {
                Class::Plain
            };
            take(len, class, &mut rest);
            continue;
        }
        take(c.len_utf8(), Class::Plain, &mut rest);
    }
    out.lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(lines: &[Line]) -> String {
        let lines: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|(s, _)| s.as_str()).collect())
            .collect();
        lines.join("\n")
    }

    fn has(text: &str, language: &str, piece: &str, class: Class) {
        let lines = lines(text, Some(language));
        assert!(
            lines
                .iter()
                .flatten()
                .any(|(s, c)| s == piece && *c == class),
            "{piece}: {lines:?}"
        );
    }

    #[test]
    fn pieces_are_told_apart() {
        let rust = "/// Adds.\nfn add(a: &'a u8) -> u8 { a + 0x1f } // \"end\"\nlet s = \"a \\\" b\"; 0..10";
        has(rust, "rust", "/// Adds.", Class::Comment);
        has(rust, "rust", "fn", Class::Keyword);
        has(rust, "rust", "add", Class::Name);
        has(rust, "rust", "0x1f", Class::Number);
        has(rust, "rust", "// \"end\"", Class::Comment);
        has(rust, "rust", "\"a \\\" b\"", Class::Text);
        has(rust, "rust", "10", Class::Number);
        has(
            "{ \"a\": \"b\", \"c\": 1.5e-3 }",
            "json",
            "\"a\"",
            Class::Name,
        );
        has(
            "{ \"a\": \"b\", \"c\": 1.5e-3 }",
            "json",
            "\"b\"",
            Class::Text,
        );
        has(
            "{ \"a\": \"b\", \"c\": 1.5e-3 }",
            "json",
            "1.5e-3",
            Class::Number,
        );
        has("Select 1 -- x", "SQL", "Select", Class::Keyword);
        has("#include <a>\nint a;", "c", "#include", Class::Keyword);
        has("a#b # c", "sh", "# c", Class::Comment);
        has("key: 'v' # c", "yaml", "key", Class::Name);
        has("<a href=\"x\">it's</a>", "html", "href", Class::Name);
        has("<a href=\"x\">it's</a>", "html", "it's", Class::Plain);
        has("return f\"a {b}\" if c", "python", "\"a {b}\"", Class::Text);
        has("return f\"a {b}\" if c", "python", "if", Class::Keyword);
        has("x = rb'a'", "python", "'a'", Class::Text);
        let python = lines("x = \"\"\"a\nb\"\"\"", Some("py"));
        assert_eq!(python[1], [("b\"\"\"".to_owned(), Class::Text)]);
    }

    #[test]
    fn no_character_is_lost() {
        let odd = "a\n\n  é\"ü\\\n'漢 <!-- /* `\"\"\" # // <é =\"ß\n1..2 9e+ 1é @ü !( #\n\\";
        for name in names().into_iter().map(Some).chain([None, Some("nope")]) {
            for (i, _) in odd.char_indices() {
                for part in [&odd[i..], &odd[..i]] {
                    assert_eq!(join(&lines(part, name)), part, "{name:?}");
                }
            }
        }
    }

    #[test]
    fn tabs_and_line_ends() {
        assert_eq!(even_out("\ta\r\nab\tc\rd", 4), "    a\nab  c\nd");
        assert_eq!(even_out("\t", 1), " ");
    }
}
