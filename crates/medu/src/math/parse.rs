//! Reads formulas in the notation of LaTeX.
//!
//! Only the notation for formulas is known, not TeX as a programming
//! language: there are no definitions, so a formula is never larger than its
//! text makes it.

use super::symbols::{ACCENTS, ARROWS, COMMANDS, ENVIRONMENTS, NEGATED, OPERATORS, SYMBOLS};
use super::{
    Alphabet, Class, ColumnAlign, Edge, Formula, Limits, LineMark, Math, Size, Table, TextStyle,
    Variant, class_of, limits_of,
};
use std::borrow::Cow;

/// The longest formula, in bytes.
const MAX_LENGTH: usize = 100_000;
/// How deep the parts of a formula may be nested.
const MAX_DEPTH: usize = 40;

/// What is wrong with a formula, and what may help.
type Wrong = (String, Option<String>);
type Result<T> = std::result::Result<T, Wrong>;

fn wrong<T>(message: impl Into<String>) -> Result<T> {
    Err((message.into(), None))
}

fn wrong_hint<T>(message: impl Into<String>, hint: impl Into<String>) -> Result<T> {
    Err((message.into(), Some(hint.into())))
}

/// Reads a formula.
pub fn parse(tex: &str) -> Result<Formula> {
    if tex.len() > MAX_LENGTH {
        return wrong(format!("a formula is at most {MAX_LENGTH} bytes long"));
    }
    let mut inner = tex.trim();
    // Signs that set a formula apart in a text are not part of it.
    for (open, close) in [("$$", "$$"), ("$", "$"), ("\\[", "\\]"), ("\\(", "\\)")] {
        if let Some(rest) = inner
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
        {
            inner = rest;
            break;
        }
    }
    let mut p = Parser {
        chars: inner.chars().collect(),
        at: 0,
        depth: 0,
        variant: Variant::default(),
        in_brackets: false,
        mark: LineMark::default(),
        named: 0,
    };
    let Cells {
        mut rows,
        extra,
        marks,
        ..
    } = p.cells(Some("a formula"))?;
    if p.at < p.chars.len() {
        return p.stray();
    }
    let single = rows.len() <= 1 && rows.first().is_none_or(|row| row.len() <= 1);
    let body = if single {
        rows.pop()
            .and_then(|mut row| row.pop())
            .unwrap_or(Math::Row(Vec::new()))
    } else {
        let aligned = rows.iter().any(|row| row.len() > 1);
        Math::Table(lines(rows, extra, marks.clone(), aligned))
    };
    let mut formula = Formula::of(body);
    if single && formula.lines.len() <= 1 {
        // The mark of a formula of one line.
        let inner = formula.lines.pop().filter(|m| !m.is_usual());
        formula.lines = inner.map_or(marks, |m| vec![m]);
    }
    let named = |m: &LineMark| usize::from(m.label.is_some()) + usize::from(m.tag.is_some());
    if p.named > formula.lines.iter().map(named).sum() {
        return wrong_hint(
            "\\label and \\tag belong to the lines of a whole formula, once each",
            "they do not work in a matrix or inside of brackets",
        );
    }
    Ok(formula)
}

/// Lines of a formula below each other.
pub(super) fn lines(
    mut rows: Vec<Vec<Math>>,
    extra: Extra,
    marks: Vec<LineMark>,
    aligned: bool,
) -> Table {
    if aligned {
        for row in &mut rows {
            for cell in row.iter_mut().skip(1).step_by(2) {
                // What stands before the sign is in the column before.
                let empty = Math::Group(Box::new(Math::Row(Vec::new())));
                match cell {
                    Math::Row(parts) => parts.insert(0, empty),
                    other => {
                        let own = std::mem::replace(other, Math::Row(Vec::new()));
                        *other = Math::Row(vec![empty, own]);
                    }
                }
            }
        }
    }
    Table {
        rows,
        align: if aligned {
            Vec::new()
        } else {
            vec![ColumnAlign::Center]
        },
        vertical: Vec::new(),
        horizontal: Vec::new(),
        lines: true,
        marks,
        extra,
        on_line: None,
        size: None,
        open: None,
        close: None,
    }
}

/// Rows and columns between brackets.
pub(super) fn matrix(
    rows: Vec<Vec<Math>>,
    align: ColumnAlign,
    open: Option<char>,
    close: Option<char>,
) -> Table {
    Table {
        align: vec![align],
        lines: false,
        open,
        close,
        ..lines(rows, Extra::new(), Vec::new(), false)
    }
}

/// Room below rows; see [`Table::extra`].
type Extra = Vec<(usize, f64, bool)>;

/// Rows and columns as they were read.
struct Cells {
    rows: Vec<Vec<Math>>,
    /// The rows that have a line above.
    ruled: Vec<usize>,
    extra: Extra,
    marks: Vec<LineMark>,
}

/// Commands that say where a line may end or a number goes, which the
/// document decides.
const NOTHING: &[&str] = &[
    "strut",
    "mathstrut",
    "allowbreak",
    "nobreak",
    "relax",
    "null",
];

/// What an operator, a sign or a group around it does.
fn class_of_part(m: &Math) -> Class {
    match m {
        Math::Symbol(_, class, ..) | Math::Class(_, class, _) => *class,
        Math::Operator(..) => Class::Large,
        Math::Group(g) => class_of_part(g),
        _ => Class::Normal,
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    depth: usize,
    /// The letters used here.
    variant: Variant,
    /// Whether a square bracket ends what is being read.
    in_brackets: bool,
    /// What was said about the line that is being read.
    mark: LineMark,
    /// How many labels and tags were read.
    named: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    /// Where the reader is, for messages.
    fn place(&self, at: usize) -> String {
        let shown: String = self.chars[at.min(self.chars.len())..]
            .iter()
            .take(16)
            .collect();
        if shown.trim().is_empty() {
            "at the end of the formula".into()
        } else {
            format!("at \"{}\" (character {})", shown.trim(), at + 1)
        }
    }

    /// The name of the command that starts here, without moving on.
    fn command(&self) -> Option<(String, usize)> {
        if self.peek() != Some('\\') {
            return None;
        }
        let mut name = String::new();
        let mut at = self.at + 1;
        while let Some(c) = self.chars.get(at).filter(|c| c.is_ascii_alphabetic()) {
            name.push(*c);
            at += 1;
        }
        if name.is_empty() {
            name.extend(self.chars.get(at));
            at += 1;
        }
        Some((name, at.min(self.chars.len())))
    }

    /// Whether a command with this name starts here. Takes it, if so.
    fn take_command(&mut self, wanted: &str) -> bool {
        match self.command() {
            Some((name, after)) if name == wanted => {
                self.at = after;
                true
            }
            _ => false,
        }
    }

    /// Something that is not expected where it stands.
    fn stray<T>(&self) -> Result<T> {
        let place = self.place(self.at);
        match self.peek() {
            Some('}') => wrong(format!("a closing brace has no opening one {place}")),
            Some('&') => wrong_hint(
                format!("\"&\" does not belong here, {place}"),
                "it divides columns in a matrix or an aligned formula; write \\& for the character",
            ),
            Some('$') => wrong_hint(
                format!("\"$\" does not belong in a formula, {place}"),
                "the whole text is the formula already",
            ),
            Some(']') => wrong(format!("a square bracket is missing its partner {place}")),
            Some('\\') => match self.command() {
                Some((name, _)) if name == "right" || name == "middle" => {
                    wrong(format!("\\{name} has no \\left {place}"))
                }
                Some((name, _)) if name == "end" => wrong(format!("\\end has no \\begin {place}")),
                _ => wrong(format!("a new line is not possible here, {place}")),
            },
            _ => wrong(format!("something is missing {place}")),
        }
    }

    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return wrong(format!(
                "the formula is nested deeper than {MAX_DEPTH} levels"
            ));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    /// Rows and columns up to what ends them. `plain` names what is read if
    /// there can be no lines between its rows.
    fn cells(&mut self, plain: Option<&str>) -> Result<Cells> {
        let mut rows: Vec<Vec<Math>> = vec![Vec::new()];
        let mut ruled = Vec::new();
        let mut extra = Extra::new();
        let outer = std::mem::take(&mut self.mark);
        let mut marks = Vec::new();
        loop {
            self.skip_space();
            while self.take_command("hline") {
                if let Some(what) = plain {
                    return wrong_hint(
                        format!("there are no lines between the rows of {what}"),
                        "\\hline belongs into an array or a matrix",
                    );
                }
                if ruled.last() != Some(&(rows.len() - 1)) {
                    ruled.push(rows.len() - 1);
                }
                self.skip_space();
            }
            let cell = self.row()?;
            let last = rows.len() - 1;
            rows[last].push(cell);
            if self.peek() == Some('&') {
                self.at += 1;
            } else if self.take_command("\\") || self.take_command("cr") {
                if self.peek() == Some('*') {
                    self.at += 1;
                }
                // More room, or less. Other square brackets are content.
                if self.peek() == Some('[')
                    && let Some(end) = self.chars[self.at..]
                        .iter()
                        .take(24)
                        .position(|c| *c == ']')
                {
                    let inner: String = self.chars[self.at + 1..self.at + end].iter().collect();
                    if let Some((room, points)) = length(inner.trim()) {
                        extra.push((rows.len() - 1, room, points));
                        self.at += end + 1;
                    }
                }
                rows.push(Vec::new());
                marks.push(std::mem::take(&mut self.mark));
            } else {
                break;
            }
        }
        // A new line at the very end begins no further row.
        let empty = |row: &Vec<Math>| {
            row.len() <= 1
                && row
                    .first()
                    .is_none_or(|m| matches!(m, Math::Row(parts) if parts.is_empty()))
        };
        let last = std::mem::replace(&mut self.mark, outer);
        if rows.len() > 1 && rows.last().is_some_and(empty) {
            rows.pop();
            // What follows the last line still belongs to it.
            if let Some(mark) = marks.last_mut()
                && !last.is_usual()
            {
                mark.number &= last.number;
                mark.label = last.label.or(mark.label.take());
                mark.tag = last.tag.or(mark.tag.take());
            }
        } else {
            marks.push(last);
        }
        Ok(Cells {
            rows,
            ruled,
            extra,
            marks,
        })
    }

    /// The parts up to what ends them, which is not taken.
    fn row(&mut self) -> Result<Math> {
        let mut parts: Vec<Math> = Vec::new();
        loop {
            self.skip_space();
            let Some(c) = self.peek() else { break };
            if matches!(c, '}' | '&' | '$') || (c == ']' && self.in_brackets) {
                break;
            }
            let start = self.at;
            if let Some((name, after)) = self.command() {
                match name.as_str() {
                    "\\" | "cr" | "right" | "middle" | "end" => break,
                    // These hold up to the end of the group.
                    "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" => {
                        self.at = after;
                        let size = match name.as_str() {
                            "displaystyle" => Size::Display,
                            "textstyle" => Size::Text,
                            "scriptstyle" => Size::Script,
                            _ => Size::ScriptScript,
                        };
                        let rest = self.deeper(Self::row)?;
                        parts.push(Math::Size(Box::new(rest), size));
                        break;
                    }
                    "color" => {
                        self.at = after;
                        let color = self.color()?;
                        let rest = self.deeper(Self::row)?;
                        parts.push(Math::Color(Box::new(rest), color));
                        break;
                    }
                    // So do the old names of letters.
                    "rm" | "bf" | "it" | "cal" | "sf" | "tt" => {
                        self.at = after;
                        let letters = Variant {
                            alphabet: match name.as_str() {
                                "cal" => Alphabet::Calligraphic,
                                "sf" => Alphabet::Sans,
                                "tt" => Alphabet::Mono,
                                _ => Alphabet::Plain,
                            },
                            bold: name == "bf",
                            italic: match name.as_str() {
                                "it" => Some(true),
                                "cal" => None,
                                _ => Some(false),
                            },
                            ..Variant::default()
                        };
                        let outer = std::mem::replace(&mut self.variant, letters);
                        let rest = self.deeper(Self::row);
                        self.variant = outer;
                        parts.push(rest?);
                        break;
                    }
                    "limits" | "nolimits" | "displaylimits" => {
                        self.at = after;
                        let to = match name.as_str() {
                            "limits" => Limits::Always,
                            "nolimits" => Limits::Never,
                            _ => Limits::Display,
                        };
                        let set = match parts.last_mut() {
                            Some(
                                Math::Symbol(_, Class::Large, _, limits)
                                | Math::Operator(_, limits, _)
                                | Math::Class(_, _, limits),
                            ) => {
                                *limits = to;
                                true
                            }
                            _ => false,
                        };
                        if !set {
                            return wrong(format!(
                                "\\{name} follows a large operator such as \\sum, {}",
                                self.place(start)
                            ));
                        }
                        let Some(base) = parts.pop() else { break };
                        parts.push(self.scripts(base)?);
                        continue;
                    }
                    _ => {}
                }
            }
            if matches!(c, '^' | '_' | '\'') {
                let base = Math::Group(Box::new(Math::Row(Vec::new())));
                parts.push(self.scripts(base)?);
                continue;
            }
            if let Some(atom) = self.atom()? {
                // Where limits go may still be said before they come.
                self.skip_space();
                while let Some((_, after)) = self
                    .command()
                    .filter(|(n, _)| NOTHING.contains(&n.as_str()))
                {
                    self.at = after;
                    self.skip_space();
                }
                let waits = self.command().is_some_and(|(n, _)| {
                    matches!(n.as_str(), "limits" | "nolimits" | "displaylimits")
                });
                parts.push(if waits { atom } else { self.scripts(atom)? });
            }
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap_or(Math::Row(Vec::new()))
        } else {
            Math::Row(parts)
        })
    }

    /// Takes the exponents, indices and primes that follow.
    fn scripts(&mut self, base: Math) -> Result<Math> {
        let (mut below, mut above): (Option<Math>, Option<Math>) = (None, None);
        let mut primes: Vec<Math> = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                Some('\'') => {
                    if above.is_some() || primes.len() >= 32 {
                        return wrong(format!(
                            "a prime comes before the exponent, {}",
                            self.place(self.at)
                        ));
                    }
                    self.at += 1;
                    primes.push(Math::Symbol(
                        '′',
                        Class::Normal,
                        Variant::default(),
                        Limits::Never,
                    ));
                }
                Some(c @ ('^' | '_')) => {
                    let slot = if c == '^' { &above } else { &below };
                    if slot.is_some() {
                        return wrong_hint(
                            format!(
                                "there is a second {} {}",
                                if c == '^' { "exponent" } else { "index" },
                                self.place(self.at)
                            ),
                            "put the inner part in braces: x^{a^b}",
                        );
                    }
                    self.at += 1;
                    let script = self.argument(if c == '^' { "^" } else { "_" })?;
                    if c == '^' {
                        above = Some(script);
                    } else {
                        below = Some(script);
                    }
                }
                _ => break,
            }
        }
        if !primes.is_empty() {
            primes.extend(above);
            above = Some(Math::Row(primes));
        }
        if below.is_none() && above.is_none() {
            return Ok(base);
        }
        Ok(Math::Scripts {
            base: Box::new(base),
            below: below.map(Box::new),
            above: above.map(Box::new),
        })
    }

    /// What follows a command: a group in braces, or a single symbol.
    fn argument(&mut self, whose: &str) -> Result<Math> {
        self.skip_space();
        let start = self.at;
        let missing = |p: &Self| {
            let name = if whose.len() > 1 || whose.starts_with(|c: char| c.is_alphabetic()) {
                format!("\\{whose}")
            } else {
                format!("\"{whose}\"")
            };
            wrong(format!(
                "something is missing after {name}, {}",
                p.place(start)
            ))
        };
        match self.peek() {
            None | Some('}' | '&' | '$' | '^' | '_') => return missing(self),
            Some(']') if self.in_brackets => return missing(self),
            _ => {}
        }
        if self
            .command()
            .is_some_and(|(n, _)| matches!(n.as_str(), "\\" | "cr" | "right" | "middle" | "end"))
        {
            return missing(self);
        }
        self.deeper(|p| match p.atom()? {
            Some(m) => Ok(m),
            None => missing(p),
        })
    }

    /// The letters of the name of a function: upright whatever surrounds it,
    /// and bold only if all signs are.
    fn name_letters(&self) -> Variant {
        Variant {
            bold: self.variant.bold && self.variant.italic.is_none(),
            italic: Some(false),
            ..Variant::default()
        }
    }

    /// Whether a letter stands here alone in square brackets. Takes it, if so.
    fn take_option(&mut self, letter: &str) -> bool {
        let start = self.at;
        self.skip_space();
        let wanted = ['['].into_iter().chain(letter.chars()).chain([']']);
        for c in wanted {
            if self.peek() != Some(c) {
                self.at = start;
                return false;
            }
            self.at += 1;
        }
        true
    }

    /// What stands in square brackets, if anything does.
    fn option(&mut self) -> Result<Option<Math>> {
        self.skip_space();
        if self.peek() != Some('[') {
            return Ok(None);
        }
        self.at += 1;
        let before = std::mem::replace(&mut self.in_brackets, true);
        let inner = self.deeper(Self::row);
        self.in_brackets = before;
        let inner = inner?;
        if self.peek() != Some(']') {
            return self.unclosed("a square bracket");
        }
        self.at += 1;
        Ok(Some(inner))
    }

    fn unclosed<T>(&self, what: &str) -> Result<T> {
        if self.at >= self.chars.len() {
            wrong(format!("{what} is not closed"))
        } else {
            self.stray()
        }
    }

    /// The characters between braces, as they are.
    fn raw(&mut self, whose: &str) -> Result<String> {
        self.skip_space();
        if self.peek() != Some('{') {
            return wrong(format!(
                "\\{whose} needs something in braces, {}",
                self.place(self.at)
            ));
        }
        let rest = &self.chars[self.at + 1..];
        let Some(end) = rest.iter().position(|c| matches!(c, '}' | '{')) else {
            return wrong(format!("the brace after \\{whose} is not closed"));
        };
        if rest[end] == '{' {
            return wrong(format!("\\{whose} takes plain characters only"));
        }
        let out: String = rest[..end].iter().collect();
        self.at += end + 2;
        Ok(out)
    }

    fn color(&mut self) -> Result<crate::geom::Color> {
        let name = self.raw("color")?;
        crate::values::parse_color(name.trim()).map_err(|e| (e, None))
    }

    /// What is in braces, which begin here.
    fn group(&mut self) -> Result<Math> {
        self.at += 1;
        let brackets = std::mem::replace(&mut self.in_brackets, false);
        let inner = self.deeper(Self::row);
        self.in_brackets = brackets;
        let inner = inner?;
        if self.peek() != Some('}') {
            return self.unclosed("a brace");
        }
        self.at += 1;
        Ok(Math::Group(Box::new(inner)))
    }

    fn symbol(&self, c: char) -> Math {
        Math::Symbol(c, class_of(c), self.variant, limits_of(c))
    }

    /// The bracket that follows `\left` and the like. `None` is the dot that
    /// stands for no bracket.
    fn bracket(&mut self, whose: &str) -> Result<Option<char>> {
        self.skip_space();
        let start = self.at;
        let found = match self.command() {
            Some((name, after)) => {
                self.at = after;
                match name.as_str() {
                    "{" => Some('{'),
                    "}" => Some('}'),
                    "|" => Some('‖'),
                    _ => SYMBOLS
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, c)| *c)
                        .filter(|c| {
                            matches!(class_of(*c), Class::Opening | Class::Closing | Class::Fence)
                                || matches!(c, '\\' | '↑' | '↓' | '↕' | '⇑' | '⇓' | '⇕')
                        }),
                }
            }
            None => {
                let c = self.peek();
                self.at += 1;
                match c {
                    Some('.') => return Ok(None),
                    Some('<') => Some('⟨'),
                    Some('>') => Some('⟩'),
                    Some('/') => Some('/'),
                    Some(c)
                        if matches!(
                            class_of(c),
                            Class::Opening | Class::Closing | Class::Fence
                        ) && !matches!(c, '{' | '}' | '!' | '?') =>
                    {
                        Some(c)
                    }
                    _ => None,
                }
            }
        };
        match found {
            Some(c) => Ok(Some(c)),
            None => wrong_hint(
                format!("\\{whose} needs a bracket, {}", self.place(start)),
                "such as ( ) [ ] \\{ \\} | \\langle \\rangle, or a dot for none",
            ),
        }
    }

    /// Text in braces; formulas between dollar signs are read as such.
    fn text(&mut self, whose: &str, style: TextStyle) -> Result<Math> {
        self.skip_space();
        if self.peek() != Some('{') {
            return wrong(format!(
                "\\{whose} needs text in braces, {}",
                self.place(self.at)
            ));
        }
        self.at += 1;
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut open = 0usize;
        loop {
            let Some(c) = self.peek() else {
                return wrong(format!("the brace after \\{whose} is not closed"));
            };
            let start = self.at;
            self.at += 1;
            match c {
                '}' if open == 0 => break,
                '}' => open -= 1,
                '{' => open += 1,
                '~' => text.push('\u{a0}'),
                '$' => {
                    if !text.is_empty() {
                        parts.push(Math::Text(std::mem::take(&mut text), style));
                    }
                    let outer = std::mem::take(&mut self.variant);
                    let brackets = std::mem::replace(&mut self.in_brackets, false);
                    let inner = self.deeper(Self::row);
                    (self.variant, self.in_brackets) = (outer, brackets);
                    parts.push(inner?);
                    if self.peek() != Some('$') {
                        return self.unclosed("a formula in the text");
                    }
                    self.at += 1;
                }
                '\\' => {
                    self.at = start;
                    let (name, after) = self.command().unwrap_or_default();
                    self.at = after;
                    match name.as_str() {
                        "{" | "}" | "%" | "$" | "&" | "#" | "_" => text.push_str(&name),
                        " " | "," | ";" | ":" | "quad" => text.push(' '),
                        "textbackslash" | "backslash" => text.push('\\'),
                        "textasciitilde" => text.push('~'),
                        "euro" => text.push('€'),
                        _ => {
                            return wrong_hint(
                                format!("\\{name} does not belong in text, {}", self.place(start)),
                                "write symbols in text between dollar signs: \\text{for $x$}",
                            );
                        }
                    }
                }
                c if c.is_whitespace() => text.push(' '),
                c if c.is_control() => {}
                c => text.push(c),
            }
        }
        if !text.is_empty() {
            parts.push(Math::Text(text, style));
        }
        Ok(Math::Group(Box::new(if parts.len() == 1 {
            parts.pop().unwrap_or(Math::Row(Vec::new()))
        } else {
            Math::Row(parts)
        })))
    }

    /// The argument of a command that changes the letters.
    fn with_variant(&mut self, whose: &str, change: impl FnOnce(&mut Variant)) -> Result<Math> {
        let outer = self.variant;
        change(&mut self.variant);
        let out = self.argument(whose);
        self.variant = outer;
        out
    }

    /// One part. `None` for commands that show nothing.
    fn atom(&mut self) -> Result<Option<Math>> {
        let start = self.at;
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        if c == '{' {
            return self.group().map(Some);
        }
        let Some((name, after)) = self.command() else {
            self.at += 1;
            return Ok(Some(match c {
                '-' => self.symbol('−'),
                '*' => self.symbol('∗'),
                '~' => Math::Space(0.25, false),
                '%' | '#' => {
                    return wrong_hint(
                        format!("\"{c}\" has no meaning here, {}", self.place(start)),
                        format!("write \\{c} for the character"),
                    );
                }
                c if c.is_control() => return Ok(None),
                c => self.symbol(c),
            }));
        };
        self.at = after;
        self.named(&name, start)
    }

    fn named(&mut self, name: &str, start: usize) -> Result<Option<Math>> {
        let normal = |c: char, v: Variant| Math::Symbol(c, Class::Normal, v, Limits::Never);
        let upright = Variant {
            italic: Some(false),
            ..self.variant
        };
        let space = |em: f64| Ok(Some(Math::Space(em, false)));
        match name {
            "" => return wrong("a backslash at the end of the formula has no meaning"),
            "," | "thinspace" => return space(1.0 / 6.0),
            ":" | ">" | "medspace" => return space(2.0 / 9.0),
            ";" | "thickspace" => return space(5.0 / 18.0),
            "!" | "negthinspace" => return space(-1.0 / 6.0),
            "negmedspace" => return space(-2.0 / 9.0),
            "negthickspace" => return space(-5.0 / 18.0),
            " " | "space" | "nobreakspace" => return space(0.25),
            "enspace" => return space(0.5),
            "quad" => return space(1.0),
            "qquad" => return space(2.0),
            "hspace" | "mspace" => {
                let width = self.raw(name)?;
                return match length(width.trim()) {
                    Some((w, points)) => Ok(Some(Math::Space(w, points))),
                    None => wrong_hint(
                        format!(
                            "\"{}\" is no width",
                            width.chars().take(20).collect::<String>()
                        ),
                        "for example \\hspace{1em} or \\hspace{4mm}",
                    ),
                };
            }
            "{" | "}" => return Ok(Some(self.symbol(name.chars().next().unwrap_or('{')))),
            "|" => return Ok(Some(self.symbol('‖'))),
            "%" | "#" | "&" | "$" | "_" => {
                return Ok(Some(normal(name.chars().next().unwrap_or(' '), upright)));
            }
            "colon" => {
                return Ok(Some(Math::Symbol(
                    ':',
                    Class::Punctuation,
                    self.variant,
                    Limits::Never,
                )));
            }
            "triangle" | "bigstar" => {
                let c = if name == "triangle" { '△' } else { '★' };
                return Ok(Some(normal(c, self.variant)));
            }
            // Numbers are set by the document, not in the formula.
            name if NOTHING.contains(&name) => return Ok(None),
            "lvert" | "lVert" | "rvert" | "rVert" => {
                let c = if name.ends_with("Vert") { '‖' } else { '|' };
                let class = if name.starts_with('l') {
                    Class::Opening
                } else {
                    Class::Closing
                };
                return Ok(Some(Math::Symbol(c, class, self.variant, Limits::Never)));
            }
            "lhd" | "rhd" | "unlhd" | "unrhd" | "bigcirc" => {
                let c = match name {
                    "lhd" => '⊲',
                    "rhd" => '⊳',
                    "unlhd" => '⊴',
                    "unrhd" => '⊵',
                    _ => '◯',
                };
                return Ok(Some(Math::Symbol(
                    c,
                    Class::Binary,
                    self.variant,
                    Limits::Never,
                )));
            }
            "varlimsup" | "varliminf" => {
                let lim = Math::Operator(
                    "lim".into(),
                    Limits::Never,
                    Variant {
                        italic: Some(false),
                        ..Variant::default()
                    },
                );
                return Ok(Some(Math::Class(
                    Box::new(Math::Line(Box::new(lim), name == "varlimsup")),
                    Class::Large,
                    Limits::Display,
                )));
            }
            "notag" | "nonumber" => {
                self.mark.number = false;
                return Ok(None);
            }
            "label" | "tag" => {
                let given = self.raw(name)?;
                let given = given.trim();
                if given.is_empty() || given.chars().any(char::is_control) {
                    return wrong(format!("\\{name} needs something in braces"));
                }
                let slot = if name == "tag" {
                    &mut self.mark.tag
                } else {
                    &mut self.mark.label
                };
                if slot.replace(given.to_owned()).is_some() {
                    return wrong(format!("a line has a second \\{name}"));
                }
                self.named += 1;
                return Ok(None);
            }
            "ref" | "eqref" => {
                return wrong_hint(
                    format!("\\{name} is not used in Medu"),
                    "refer to a formula with a \"ref\" element in the text",
                );
            }
            "newcommand" | "renewcommand" | "def" | "let" | "DeclareMathOperator" => {
                return wrong_hint(
                    format!("\\{name} is not possible: formulas have no commands of their own"),
                    "use \"let\" and \"for\" of the document to repeat things",
                );
            }
            "over" | "choose" | "atop" => {
                return wrong_hint(
                    format!("\\{name} is not supported"),
                    "write \\frac{a}{b} or \\binom{a}{b}",
                );
            }
            _ => {}
        }
        if let Some(m) = self.structure(name, start)? {
            return Ok(Some(m));
        }
        if let Some((_, c)) = SYMBOLS.iter().find(|(n, _)| *n == name) {
            return Ok(Some(self.symbol(*c)));
        }
        if let Some((_, text, limits)) = OPERATORS.iter().find(|(n, ..)| *n == name) {
            let limits = if *limits {
                Limits::Display
            } else {
                Limits::Never
            };
            return Ok(Some(Math::Operator(
                (*text).into(),
                limits,
                self.name_letters(),
            )));
        }
        let known = SYMBOLS
            .iter()
            .map(|(n, _)| *n)
            .chain(OPERATORS.iter().map(|(n, ..)| *n))
            .chain(ACCENTS.iter().map(|(n, ..)| *n))
            .chain(ARROWS.iter().map(|(n, _)| *n))
            .chain(COMMANDS.iter().copied());
        let shown: String = name.chars().take(40).collect();
        if COMMANDS.contains(&name) {
            return wrong_hint(
                format!(
                    "\\{shown} is not possible at this place, {}",
                    self.place(start)
                ),
                "put what it is about in braces together with it: {\\… x}",
            );
        }
        Err((
            format!("\\{shown} is not known, {}", self.place(start)),
            crate::decode::closest(name, known).map(|n| format!("did you mean \\{n}?")),
        ))
    }

    /// Commands that take something.
    fn structure(&mut self, name: &str, start: usize) -> Result<Option<Math>> {
        if let Some((_, mark, below, wide, brace)) = ACCENTS.iter().find(|(n, ..)| *n == name) {
            let base = Box::new(self.argument(name)?);
            return Ok(Some(Math::Accent {
                base,
                mark: *mark,
                below: *below,
                wide: *wide,
                brace: *brace,
            }));
        }
        if let Some((_, mark)) = ARROWS.iter().find(|(n, _)| *n == name) {
            let below = self.option()?.map(Box::new);
            let above = Box::new(self.argument(name)?);
            return Ok(Some(Math::Arrow {
                mark: *mark,
                above,
                below,
            }));
        }
        let class = match name {
            "mathbin" => Some(Class::Binary),
            "mathrel" => Some(Class::Relation),
            "mathop" => Some(Class::Large),
            "mathord" | "mathinner" => Some(Class::Normal),
            "mathopen" => Some(Class::Opening),
            "mathclose" => Some(Class::Closing),
            "mathpunct" => Some(Class::Punctuation),
            _ => None,
        };
        if let Some(class) = class {
            let limits = if class == Class::Large {
                Limits::Display
            } else {
                Limits::Never
            };
            let inner = self.argument(name)?;
            return Ok(Some(Math::Class(Box::new(inner), class, limits)));
        }
        let sized = [("bigg", 2.4), ("Bigg", 3.0), ("big", 1.2), ("Big", 1.8)]
            .into_iter()
            .find_map(|(n, h)| Some((name.strip_prefix(n)?, h)));
        if let Some((which, height)) = sized {
            let class = match which {
                "" => Some(Class::Normal),
                "l" => Some(Class::Opening),
                "r" => Some(Class::Closing),
                "m" => Some(Class::Relation),
                _ => None,
            };
            if let Some(class) = class {
                let c = self.bracket(name)?;
                return Ok(Some(match c {
                    Some(c) => Math::Sized(c, height, class),
                    None => Math::Row(Vec::new()),
                }));
            }
        }
        let boxed = |m: Math| Box::new(m);
        let upright = Variant {
            italic: Some(false),
            ..Variant::default()
        };
        Ok(Some(match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" | "binom" | "dbinom" | "tbinom" => {
                let above = boxed(self.argument(name)?);
                let below = boxed(self.argument(name)?);
                Math::Fraction {
                    above,
                    below,
                    line: name.ends_with("frac"),
                    size: match name {
                        "dfrac" | "cfrac" | "dbinom" => Some(Size::Display),
                        "tfrac" | "tbinom" => Some(Size::Text),
                        _ => None,
                    },
                    brackets: name.ends_with("binom"),
                }
            }
            "sqrt" => {
                let index = self.option()?.map(boxed);
                Math::Root {
                    body: boxed(self.argument(name)?),
                    index,
                }
            }
            "text" | "textrm" | "textnormal" | "mbox" | "textup" => {
                self.text(name, TextStyle::default())?
            }
            "textsf" => {
                return wrong_hint(
                    "\\textsf is not possible: text in a formula has the font of the text around it",
                    "write \\mathsf{…} for letters without serifs",
                );
            }
            "textbf" => self.text(
                name,
                TextStyle {
                    bold: true,
                    ..TextStyle::default()
                },
            )?,
            "textit" | "emph" => self.text(
                name,
                TextStyle {
                    italic: true,
                    ..TextStyle::default()
                },
            )?,
            "texttt" => self.text(
                name,
                TextStyle {
                    mono: true,
                    ..TextStyle::default()
                },
            )?,
            "mathrm" | "mathup" => self.with_variant(name, |v| {
                *v = Variant {
                    italic: Some(false),
                    ..Variant::default()
                };
            })?,
            "mathnormal" => self.with_variant(name, |v| *v = Variant::default())?,
            "mathit" => self.with_variant(name, |v| v.italic = Some(true))?,
            "mathbf" => self.with_variant(name, |v| {
                v.bold = true;
                v.italic = Some(false);
            })?,
            "boldsymbol" | "bm" | "mathbold" => self.with_variant(name, |v| v.bold = true)?,
            "mathbb" | "Bbb" => self.with_variant(name, |v| v.alphabet = Alphabet::Double)?,
            "mathcal" => self.with_variant(name, |v| v.alphabet = Alphabet::Calligraphic)?,
            "mathscr" => self.with_variant(name, |v| v.alphabet = Alphabet::Script)?,
            "mathfrak" | "frak" => self.with_variant(name, |v| v.alphabet = Alphabet::Fraktur)?,
            "mathsf" => self.with_variant(name, |v| v.alphabet = Alphabet::Sans)?,
            "mathtt" => self.with_variant(name, |v| v.alphabet = Alphabet::Mono)?,
            "operatorname" => {
                let limits = if self.peek() == Some('*') {
                    self.at += 1;
                    Limits::Display
                } else {
                    Limits::Never
                };
                let text = self.raw(name)?.replace("\\,", " ");
                if let Some(c) = text
                    .chars()
                    .find(|c| c.is_control() || matches!(c, '\\' | '$'))
                {
                    return wrong(format!("the name of a function cannot hold {c:?}"));
                }
                if text.trim().is_empty() {
                    return wrong("the name of a function is empty");
                }
                Math::Operator(text.trim().into(), limits, self.name_letters())
            }
            "bmod" => Math::Class(
                boxed(Math::Operator("mod".into(), Limits::Never, upright)),
                Class::Binary,
                Limits::Never,
            ),
            "pmod" | "pod" => {
                let inner = self.argument(name)?;
                let mut parts = vec![Math::Space(1.0, false), self.symbol('(')];
                if name == "pmod" {
                    parts.push(Math::Operator("mod".into(), Limits::Never, upright));
                    parts.push(Math::Space(1.0 / 6.0, false));
                }
                parts.push(inner);
                parts.push(self.symbol(')'));
                Math::Row(parts)
            }
            "left" => self.fenced()?,
            "overline" | "underline" | "underbar" => {
                Math::Line(boxed(self.argument(name)?), name == "overline")
            }
            "overset" | "underset" | "stackrel" => {
                let small = boxed(self.argument(name)?);
                let base = self.argument(name)?;
                let class = if name == "stackrel" {
                    Class::Relation
                } else {
                    class_of_part(&base)
                };
                let (above, below) = if name == "underset" {
                    (None, Some(small))
                } else {
                    (Some(small), None)
                };
                Math::Stack {
                    base: boxed(base),
                    above,
                    below,
                    class,
                }
            }
            "substack" => {
                self.skip_space();
                if self.peek() != Some('{') {
                    return wrong("\\substack needs its lines in braces");
                }
                self.at += 1;
                let cells = self.deeper(|p| p.cells(Some("\\substack")))?;
                if self.peek() != Some('}') {
                    return self.unclosed("a brace");
                }
                self.at += 1;
                Math::Table(lines(cells.rows, cells.extra, Vec::new(), false))
            }
            "begin" => self.environment()?,
            "phantom" => Math::Phantom(boxed(self.argument(name)?), true, true),
            "hphantom" => Math::Phantom(boxed(self.argument(name)?), true, false),
            "vphantom" => Math::Phantom(boxed(self.argument(name)?), false, true),
            "cancel" => Math::Cancel(boxed(self.argument(name)?), true, false),
            "bcancel" => Math::Cancel(boxed(self.argument(name)?), false, true),
            "xcancel" => Math::Cancel(boxed(self.argument(name)?), true, true),
            "boxed" => Math::Boxed(boxed(self.argument(name)?)),
            "fbox" => Math::Boxed(boxed(self.text(name, TextStyle::default())?)),
            "mod" => Math::Row(vec![
                Math::Space(1.0, false),
                Math::Operator("mod".into(), Limits::Never, upright),
                Math::Space(1.0 / 6.0, false),
            ]),
            "smash" => {
                let (top, bottom) = if self.take_option("t") {
                    (true, false)
                } else if self.take_option("b") {
                    (false, true)
                } else {
                    (true, true)
                };
                Math::Smash(boxed(self.argument(name)?), top, bottom)
            }
            "textcolor" => {
                let color = self.color()?;
                Math::Color(boxed(self.argument(name)?), color)
            }
            "not" => {
                let mut inner = self.argument(name)?;
                while let Math::Group(g) = inner {
                    inner = *g;
                }
                let Math::Symbol(c, class, v, limits) = inner else {
                    return wrong(format!(
                        "\\not strikes out a single sign, {}",
                        self.place(start)
                    ));
                };
                match NEGATED.iter().find(|(from, _)| *from == c) {
                    Some((_, to)) => Math::Symbol(*to, class_of(*to), v, limits),
                    None => Math::Class(
                        boxed(Math::Cancel(
                            boxed(Math::Symbol(c, class, v, limits)),
                            true,
                            false,
                        )),
                        class,
                        limits,
                    ),
                }
            }
            _ => return Ok(None),
        }))
    }

    /// What stands between `\left` and `\right`.
    fn fenced(&mut self) -> Result<Math> {
        let open = self.bracket("left")?;
        let mut parts = Vec::new();
        let mut bars = Vec::new();
        let brackets = std::mem::replace(&mut self.in_brackets, false);
        loop {
            let part = self.deeper(Self::row)?;
            parts.push(part);
            if self.take_command("middle") {
                bars.push(self.bracket("middle")?);
            } else if self.take_command("right") {
                break;
            } else if self.at >= self.chars.len() {
                return wrong_hint(
                    "\\left has no \\right",
                    "end it with \\right and a bracket, or \"\\right.\" for none",
                );
            } else {
                return self.stray();
            }
        }
        self.in_brackets = brackets;
        let close = self.bracket("right")?;
        Ok(Math::Fenced {
            open,
            parts,
            bars,
            close,
        })
    }

    /// What stands between `\begin` and `\end`.
    fn environment(&mut self) -> Result<Math> {
        let name = self.raw("begin")?;
        let name = name.trim();
        if !ENVIRONMENTS.contains(&name) {
            let shown: String = name.chars().take(40).collect();
            return Err((
                format!("the environment \"{shown}\" is not known"),
                crate::decode::closest(name, ENVIRONMENTS.iter().copied())
                    .map(|n| format!("did you mean \"{n}\"?")),
            ));
        }
        let mut align = vec![ColumnAlign::Center];
        let mut vertical = Vec::new();
        let mut on_line = None;
        if matches!(name, "aligned" | "alignedat" | "gathered" | "array") {
            on_line = if self.take_option("t") {
                Some(Edge::First)
            } else if self.take_option("b") {
                Some(Edge::Last)
            } else {
                self.take_option("c");
                None
            };
        }
        if name.starts_with(|c: char| "pbBvVm".contains(c)) && name.ends_with('*') {
            for (letter, to) in [
                ("l", ColumnAlign::Left),
                ("c", ColumnAlign::Center),
                ("r", ColumnAlign::Right),
            ] {
                if self.take_option(letter) {
                    align = vec![to];
                }
            }
        }
        if name == "alignedat" {
            self.raw(name)?;
        }
        if name == "array" {
            align.clear();
            let columns = self.raw(name)?;
            for c in columns.chars().filter(|c| !c.is_whitespace()) {
                match c {
                    'l' => align.push(ColumnAlign::Left),
                    'c' => align.push(ColumnAlign::Center),
                    'r' => align.push(ColumnAlign::Right),
                    '|' => {
                        if vertical.last() != Some(&align.len()) {
                            vertical.push(align.len());
                        }
                    }
                    _ => {
                        return wrong_hint(
                            format!("\"{c}\" is no column of an array"),
                            "columns are l, c, r and lines between them |",
                        );
                    }
                }
            }
            if align.is_empty() {
                return wrong("an array needs at least one column, such as {cc}");
            }
        }
        let brackets = std::mem::replace(&mut self.in_brackets, false);
        let has_columns = name == "array" || name.contains("matrix") || name.ends_with("cases");
        let plain = format!("\"{name}\"");
        let read = self.deeper(|p| p.cells((!has_columns).then_some(plain.as_str())));
        self.in_brackets = brackets;
        let Cells {
            rows,
            ruled: horizontal,
            extra,
            marks,
        } = read?;
        if !self.take_command("end") {
            if self.at >= self.chars.len() {
                return wrong(format!("\\begin{{{name}}} has no \\end{{{name}}}"));
            }
            return self.stray();
        }
        let end = self.raw("end")?;
        if end.trim() != name {
            let shown: String = end.trim().chars().take(40).collect();
            return wrong(format!("\\begin{{{name}}} is closed by \\end{{{shown}}}"));
        }
        match name {
            "aligned" | "align" | "align*" | "alignedat" | "split" => {
                return Ok(Math::Table(Table {
                    on_line,
                    ..lines(rows, extra, marks, true)
                }));
            }
            "gathered" | "gather" | "gather*" | "equation" | "equation*" => {
                if rows.iter().any(|row| row.len() > 1) {
                    return wrong_hint(
                        format!("\"{name}\" has no columns to divide with \"&\""),
                        "use \"aligned\"",
                    );
                }
                return Ok(Math::Table(Table {
                    on_line,
                    ..lines(rows, extra, marks, false)
                }));
            }
            _ => {}
        }
        let (open, close) = match name.trim_end_matches('*') {
            "pmatrix" => (Some('('), Some(')')),
            "bmatrix" => (Some('['), Some(']')),
            "Bmatrix" => (Some('{'), Some('}')),
            "vmatrix" => (Some('|'), Some('|')),
            "Vmatrix" => (Some('‖'), Some('‖')),
            "cases" | "dcases" => (Some('{'), None),
            "rcases" => (None, Some('}')),
            _ => (None, None),
        };
        if name.ends_with("cases") {
            align = vec![ColumnAlign::Left];
        }
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if name == "array" && columns > align.len() {
            return wrong(format!(
                "the array has {} columns, but a row with {columns}",
                align.len()
            ));
        }
        Ok(Math::Table(Table {
            rows,
            align,
            vertical,
            horizontal,
            lines: false,
            marks: Vec::new(),
            extra,
            on_line,
            size: match name {
                "smallmatrix" => Some(Size::Script),
                "dcases" => Some(Size::Display),
                _ => None,
            },
            open,
            close,
        }))
    }
}

/// A width: a multiple of the font size, or points.
fn length(s: &str) -> Option<(f64, bool)> {
    let split = s.find(|c: char| c.is_ascii_alphabetic())?;
    let value: f64 = s[..split].trim().parse().ok()?;
    let (w, points) = match s[split..].trim() {
        "em" => (value, false),
        "mu" => (value / 18.0, false),
        "ex" => (value * 0.45, false),
        "pt" => (value, true),
        "mm" => (value * 72.0 / 25.4, true),
        "cm" => (value * 72.0 / 2.54, true),
        "in" => (value * 72.0, true),
        _ => return None,
    };
    (w.is_finite() && w.abs() <= 2000.0).then_some((w, points))
}

/// A number, or a part of a formula, as it stands after `before`. After a
/// command only its first sign would count without braces, in `x^` as well; a
/// letter would become a part of the command's name, and nothing at all would
/// let what follows belong to what is in front.
pub fn as_one<'t>(before: &str, text: &'t str) -> Cow<'t, str> {
    let before = before.trim_end();
    let start = before
        .trim_end_matches('*')
        .trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let command = if begins_command(start) {
        before[start.len()..].trim_end_matches('*')
    } else {
        ""
    };
    if let Some(bracket) = bracket(command, text) {
        return bracket.into();
    }
    if text.is_empty() {
        return "{}".into();
    }
    // A sign between two parts keeps the room around it.
    let sign = |c: char| !c.is_alphanumeric();
    let lone = text.chars().nth(1).is_none() && text.chars().all(sign);
    if before.ends_with(['^', '_'])
        || (!lone || takes_parts(command)) && !command.is_empty()
        || !lone && (before.ends_with(['}', ']']) || is_second(before))
    {
        return format!("{{{text}}}").into();
    }
    text.into()
}

/// Whether a command needs parts of a formula behind it.
fn takes_parts(command: &str) -> bool {
    command.ends_with("frac") || command.ends_with("binom") || command == "sqrt"
}

/// Whether what follows is the second part of a command whose first part is a
/// single sign without braces, as in `\frac1`.
fn is_second(before: &str) -> bool {
    let mut signs = before.chars();
    if signs.next_back().is_none() {
        return false;
    }
    let start = signs.as_str().trim_end();
    let name = start.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    begins_command(name)
        && match &start[name.len()..] {
            "sqrt" => false,
            "overset" | "underset" | "stackrel" => true,
            command => takes_parts(command),
        }
}

/// Whether the letters behind a text are the name of a command. Two backslashes
/// are a new line, and what follows them are only letters.
fn begins_command(text: &str) -> bool {
    (text.len() - text.trim_end_matches('\\').len()) % 2 == 1
}

/// The bracket that a command such as `\left` asks for, if a text is one. The
/// space ends the name of a command.
fn bracket<'t>(command: &str, text: &'t str) -> Option<&'t str> {
    let sized = command.trim_end_matches(['l', 'r', 'm']);
    let asks = matches!(command, "left" | "right" | "middle")
        || matches!(sized, "big" | "Big" | "bigg" | "Bigg");
    if !asks {
        return None;
    }
    Some(match text {
        "(" | ")" | "[" | "]" | "|" | "/" | "." | "<" | ">" => text,
        // A dot stands for none.
        "" => ".",
        "{" => "\\{",
        "}" => "\\}",
        "‖" | "∥" => "\\|",
        "∣" => "|",
        "（" => "(",
        "）" => ")",
        "⌊" => "\\lfloor ",
        "⌋" => "\\rfloor ",
        "⌈" => "\\lceil ",
        "⌉" => "\\rceil ",
        "⟨" => "\\langle ",
        "⟩" => "\\rangle ",
        _ => return None,
    })
}

/// A text from the data as it stands in a formula after `before`, so that it
/// is shown as it is and commands in it mean nothing.
pub fn plain<'t>(before: &str, text: &'t str) -> Cow<'t, str> {
    // Which of the open braces hold text. A dollar sign in text begins a
    // formula, which ends with the next one.
    let mut open: Vec<bool> = Vec::new();
    // Whether the innermost braces hold plain characters, such as a colour.
    let mut raw = false;
    // Whether the next braces hold the columns of a table.
    let (mut table, mut columns) = (false, false);
    let mut command = "";
    let mut rest = before;
    while let Some(c) = rest.chars().next() {
        let in_text = open.last().copied().unwrap_or(false);
        let mut len = c.len_utf8();
        match c {
            '\\' => {
                let name = &rest[1..];
                let letters = name.bytes().take_while(u8::is_ascii_alphabetic).count();
                let letters = if letters == 0 {
                    name.chars().next().map_or(0, char::len_utf8)
                } else {
                    letters
                };
                command = &name[..letters];
                columns = false;
                len += letters;
            }
            '{' => {
                raw = columns || holds_plain(command);
                columns = false;
                let name = rest[1..].split('}').next().unwrap_or_default();
                table = command == "begin" && matches!(name.trim(), "array" | "alignedat");
                open.push(holds_text(command) || in_text);
                command = "";
            }
            '}' => {
                open.pop();
                raw = false;
                command = "";
                columns = std::mem::take(&mut table);
            }
            '$' if in_text => open.push(false),
            '$' => {
                open.pop();
            }
            '*' | ' ' => {}
            // Where a table stands may be said before its columns.
            '[' | ']' | 't' | 'b' | 'c' if columns => {}
            _ => {
                command = "";
                columns = false;
            }
        }
        rest = &rest[len..];
    }
    let in_text = open.last().copied().unwrap_or(false);
    if !in_text
        && !raw
        && let Some(bracket) = bracket(command, text)
    {
        return bracket.into();
    }
    // What takes text or plain characters takes them in braces.
    let is_safe = !text.contains(['{', '}', '\\']);
    if !in_text && !raw {
        if holds_text(command) {
            return format!("{{{}}}", escaped(text)).into();
        }
        if (columns || holds_plain(command)) && is_safe {
            return format!("{{{text}}}").into();
        }
    }
    // Numbers and names need nothing, and plain characters are read as they
    // are up to the closing brace.
    if (raw && is_safe)
        || text.bytes().all(|b| b.is_ascii_alphanumeric())
        || (!in_text
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || b"+-.".contains(&b)))
    {
        // Of several signs only the first would be raised in `x^ab`.
        return if raw || in_text {
            Cow::Borrowed(text)
        } else {
            as_one(before, text)
        };
    }
    let inner = escaped(text);
    Cow::Owned(if in_text {
        inner
    } else {
        format!("{{\\text{{{inner}}}}}")
    })
}

/// Whether a command is followed by text in braces.
fn holds_text(command: &str) -> bool {
    matches!(
        command,
        "text"
            | "textrm"
            | "textnormal"
            | "mbox"
            | "fbox"
            | "textup"
            | "textbf"
            | "textit"
            | "emph"
            | "texttt"
    )
}

/// Whether a command is followed by plain characters in braces, such as the
/// name of a colour.
fn holds_plain(command: &str) -> bool {
    matches!(
        command,
        "operatorname"
            | "color"
            | "textcolor"
            | "begin"
            | "end"
            | "hspace"
            | "mspace"
            | "tag"
            | "label"
    )
}

/// A text with everything that has a meaning in formulas written out.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '{' | '}' | '$' | '%' | '#' | '&' | '_' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_is_plain_in_formulas() {
        for (before, text, wanted) in [
            ("x = ", "12.5", "12.5"),
            ("x = ", "-3", "-3"),
            ("x = ", "1.234,50 €", "{\\text{1.234,50 €}}"),
            ("x_", "a b", "{\\text{a b}}"),
            ("x_", "ab", "{ab}"),
            ("x^", "12", "{12}"),
            ("f = ", "x''", "{\\text{x''}}"),
            ("x = \\text{for ", "a_b $5", "a\\_b \\$5"),
            ("\\text{if $x = ", "a b", "{\\text{a b}}"),
            ("\\text{if $x$ is ", "a}b", "a\\}b"),
            ("\\text {a} + ", "c d", "{\\text{c d}}"),
            ("\\textcolor{", "#ff0000", "#ff0000"),
            ("\\color{ ", "#ff0000", "#ff0000"),
            ("\\textcolor", "#ff0000", "{#ff0000}"),
            ("\\tag{", "A_1 b", "A_1 b"),
            ("\\begin{array}", "c|c", "{c|c}"),
            ("\\begin{array}[t]{", "c|c", "c|c"),
            ("\\begin{matrix}", "c|c", "{\\text{c|c}}"),
            ("\\text", "a_b c", "{a\\_b c}"),
            ("\\textbf ", "50 %", "{50 \\%}"),
            ("\\hspace", "1.5em", "{1.5em}"),
            ("\\frac1", "34", "{34}"),
            ("\\binom n ", "ab", "{ab}"),
            ("\\overset a", "bc", "{bc}"),
            ("\\frac1", "3", "{3}"),
            ("x", "34", "34"),
            ("x", "", "{}"),
            ("\\text{x", "", ""),
            ("\\textcolor{red}{", "#1", "{\\text{\\#1}}"),
            (
                "",
                "\\frac{1}{2}",
                "{\\text{\\textbackslash{}frac\\{1\\}\\{2\\}}}",
            ),
        ] {
            assert_eq!(plain(before, text), wanted, "{before}");
        }
        // Whatever stands there, it cannot leave its place.
        let hostile = "}$%#&_~^\\\\{\\frac12 \u{0}\n[]é";
        for (before, after) in [
            ("\\frac{", "}{2}"),
            ("x^", ""),
            ("\\text{a", "}"),
            ("\\sqrt[", "]{2}"),
        ] {
            let tex = format!("{before}{}{after}", plain(before, hostile));
            let formula = format!("{:?}", parse(&tex).expect("readable"));
            assert!(
                !formula.contains("Fraction { above: Symbol('1'"),
                "{formula}"
            );
        }
        let tex = format!("\\textcolor{{{}}}{{x}}", plain("\\textcolor{", "red}{y}{"));
        assert!(parse(&tex).is_err());
    }
}
