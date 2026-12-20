//! Reads BibTeX and BibLaTeX files.
//!
//! What is in a file is data. Macros are replaced by their text once, when
//! they are used, and what a file can grow to by that is bounded.

use std::collections::BTreeMap;

/// The most entries of a file.
const MAX_ENTRIES: usize = 20_000;
/// The longest text all values of a file may have together.
const MAX_TEXT: usize = 32 * 1024 * 1024;
/// How deep braces may be nested.
const MAX_DEPTH: usize = 64;

/// An entry as it stands in the file: its fields in lower case, with macros
/// replaced and everything else as it was.
#[derive(Debug, Clone, PartialEq)]
pub struct RawEntry {
    /// The kind, such as "article", in lower case.
    pub kind: String,
    /// The key it is cited by.
    pub key: String,
    /// The fields by name in lower case.
    pub fields: BTreeMap<String, String>,
}

/// Reads all entries of a file. An error names the line.
pub fn parse(text: &str) -> Result<Vec<RawEntry>, String> {
    let mut p = Parser {
        bytes: text.as_bytes(),
        text,
        at: 0,
        macros: months(),
        room: MAX_TEXT,
    };
    let mut out: Vec<RawEntry> = Vec::new();
    // Text between entries is a comment.
    while let Some(next) = p.text[p.at..].find('@') {
        p.at += next + 1;
        if let Some(entry) = p.entry()? {
            if out.len() >= MAX_ENTRIES {
                return Err(format!("the file has more than {MAX_ENTRIES} entries"));
            }
            out.push(entry);
        }
    }
    Ok(out)
}

/// The names of months, which files use without defining them.
fn months() -> BTreeMap<String, String> {
    [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ]
    .iter()
    .map(|m| (m[..3].to_ascii_lowercase(), (*m).to_owned()))
    .collect()
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    at: usize,
    macros: BTreeMap<String, String>,
    room: usize,
}

impl Parser<'_> {
    fn error<T>(&self, at: usize, message: impl std::fmt::Display) -> Result<T, String> {
        let line = self.bytes[..at.min(self.bytes.len())]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        Err(format!("line {}: {message}", line + 1))
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    /// A name: letters, digits and the signs that keys are made of.
    fn name(&mut self) -> &str {
        let start = self.at;
        while self.peek().is_some_and(|b| {
            !b.is_ascii_whitespace()
                && !matches!(
                    b,
                    b'{' | b'}' | b'(' | b')' | b',' | b'=' | b'"' | b'#' | b'%' | b'\\'
                )
        }) {
            self.at += 1;
        }
        &self.text[start..self.at]
    }

    /// What follows an `@`.
    fn entry(&mut self) -> Result<Option<RawEntry>, String> {
        let start = self.at;
        self.space();
        let kind = self.name().to_ascii_lowercase();
        self.space();
        let close = match self.peek() {
            Some(b'{') => b'}',
            Some(b'(') => b')',
            // An address in a comment, for example.
            _ => return Ok(None),
        };
        match kind.as_str() {
            "" => return Ok(None),
            "comment" => {
                if close == b'}' {
                    self.braced()?;
                }
                return Ok(None);
            }
            "preamble" => {
                self.at += 1;
                self.value()?;
                self.space();
                return self.end(close, start).map(|()| None);
            }
            _ => {}
        }
        self.at += 1;
        self.space();
        if kind == "string" {
            let name = self.name().to_ascii_lowercase();
            self.equals(&name)?;
            let value = self.value()?;
            self.macros.insert(name, value);
            self.space();
            if self.peek() == Some(b',') {
                self.at += 1;
                self.space();
            }
            return self.end(close, start).map(|()| None);
        }
        let key = self.key(close).to_owned();
        self.space();
        if key.is_empty() || self.peek() == Some(b'=') {
            return self.error(start, format_args!("an entry \"@{kind}\" has no key"));
        }
        let shown: String = key.chars().take(60).collect();
        match self.peek() {
            Some(b',') => {}
            Some(b) if b == close => {}
            None | Some(b'@') => return self.open(start, &shown),
            _ => {
                return self.error(
                    start,
                    format_args!(
                        "a comma is missing after the key \"{shown}\"; a key has no spaces"
                    ),
                );
            }
        }
        let mut fields = BTreeMap::new();
        loop {
            self.space();
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    continue;
                }
                Some(b) if b == close => break,
                None | Some(b'@') => return self.open(start, &shown),
                _ => {}
            }
            let at = self.at;
            let name = self.name().to_ascii_lowercase();
            if name.is_empty() {
                return self.error(
                    at,
                    format_args!("the name of a field is expected in the entry \"{shown}\""),
                );
            }
            self.equals(&name)?;
            let value = self.value()?;
            self.space();
            match self.peek() {
                Some(b',') => {}
                Some(b) if b == close => {}
                None | Some(b'@') => return self.open(start, &shown),
                _ => {
                    return self.error(
                        self.at,
                        format_args!(
                            "a comma is missing after \"{name}\" in the entry \"{shown}\""
                        ),
                    );
                }
            }
            // The first one counts, as in BibTeX.
            fields.entry(name).or_insert(value);
        }
        self.end(close, start)?;
        Ok(Some(RawEntry { kind, key, fields }))
    }

    /// The key of an entry, which may hold nearly all signs.
    fn key(&mut self, close: u8) -> &str {
        let start = self.at;
        while self.peek().is_some_and(|b| {
            !b.is_ascii_whitespace() && !matches!(b, b',' | b'=' | b'{' | b'"') && b != close
        }) {
            self.at += 1;
        }
        &self.text[start..self.at]
    }

    /// Says that an entry is not closed.
    fn open<T>(&self, start: usize, key: &str) -> Result<T, String> {
        self.error(start, format_args!("the entry \"{key}\" is not closed"))
    }

    fn equals(&mut self, name: &str) -> Result<(), String> {
        self.space();
        if self.peek() == Some(b'=') {
            self.at += 1;
            Ok(())
        } else {
            self.error(
                self.at,
                format_args!("an equals sign is missing after \"{name}\""),
            )
        }
    }

    fn end(&mut self, close: u8, start: usize) -> Result<(), String> {
        if self.peek() == Some(close) {
            self.at += 1;
            Ok(())
        } else {
            self.error(start, "this entry is not closed")
        }
    }

    /// A value: texts, numbers and macros joined by `#`.
    fn value(&mut self) -> Result<String, String> {
        let mut out = String::new();
        loop {
            self.space();
            let at = self.at;
            match self.peek() {
                Some(b'{') => {
                    let inner = self.braced()?;
                    self.add(&mut out, inner, at)?;
                }
                Some(b'"') => {
                    let inner = self.quoted()?;
                    self.add(&mut out, inner, at)?;
                }
                _ => {
                    let name = self.name().to_owned();
                    if name.is_empty() {
                        return self.error(at, "a value is missing");
                    }
                    if name.bytes().all(|b| b.is_ascii_digit()) {
                        self.add(&mut out, &name, at)?;
                    } else {
                        // A macro nobody defined stands for its name.
                        let text = self
                            .macros
                            .get(&name.to_ascii_lowercase())
                            .cloned()
                            .unwrap_or(name);
                        self.add(&mut out, &text, at)?;
                    }
                }
            }
            self.space();
            if self.peek() != Some(b'#') {
                return Ok(out);
            }
            self.at += 1;
        }
    }

    fn add(&mut self, out: &mut String, text: &str, at: usize) -> Result<(), String> {
        match self.room.checked_sub(text.len()) {
            Some(left) => {
                self.room = left;
                out.push_str(text);
                Ok(())
            }
            None => self.error(at, "the values of the file are too long together"),
        }
    }

    /// What stands between two braces.
    fn braced<'s>(&mut self) -> Result<&'s str, String>
    where
        Self: 's,
    {
        self.until(b'}')
    }

    fn quoted<'s>(&mut self) -> Result<&'s str, String>
    where
        Self: 's,
    {
        self.until(b'"')
    }
}

impl<'a> Parser<'a> {
    /// Reads up to the sign that closes what begins here, which does not
    /// count within braces.
    fn until(&mut self, close: u8) -> Result<&'a str, String> {
        let start = self.at;
        self.at += 1;
        let mut depth = 0usize;
        while let Some(b) = self.peek() {
            match b {
                // As in BibTeX, a backslash does not keep a brace from
                // counting; before a quotation mark it is an accent.
                b'\\' if close == b'"' && self.bytes.get(self.at + 1) == Some(&b'"') => {
                    self.at += 1;
                }
                b if b == close && depth == 0 => {
                    let text = &self.text[start + 1..self.at];
                    self.at += 1;
                    return Ok(text);
                }
                b'{' => {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return self.error(self.at, "braces are nested too deep");
                    }
                }
                b'}' => match depth.checked_sub(1) {
                    Some(d) => depth = d,
                    None => return self.error(self.at, "a brace is closed that was not opened"),
                },
                _ => {}
            }
            self.at += 1;
        }
        self.at = self.bytes.len();
        self.error(start, "a value is not closed")
    }
}
