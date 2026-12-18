//! Reads formulas in the notation of LaTeX.
//!
//! Only the notation for formulas is known, not TeX as a programming
//! language: there are no definitions, so a formula is never larger than its
//! text makes it.

use super::symbols::{ACCENTS, ARROWS, COMMANDS, ENVIRONMENTS, NEGATED, OPERATORS, SYMBOLS};
use super::{
    Alphabet, Class, ColumnAlign, Formula, Limits, Math, Size, Table, TextStyle, Variant, class_of,
    limits_of, words,
};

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
    };
    let (mut rows, _) = p.cells(true)?;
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
        Math::Table(lines(rows, aligned))
    };
    let words = words(&body);
    Ok(Formula { body, words })
}

/// Lines of a formula below each other.
fn lines(mut rows: Vec<Vec<Math>>, aligned: bool) -> Table {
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
        size: None,
        open: None,
        close: None,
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

    /// Rows and columns up to what ends them, and the rows that have a line
    /// above. `top` is whether this is the formula itself.
    fn cells(&mut self, top: bool) -> Result<(Vec<Vec<Math>>, Vec<usize>)> {
        let mut rows: Vec<Vec<Math>> = vec![Vec::new()];
        let mut ruled = Vec::new();
        loop {
            self.skip_space();
            while self.take_command("hline") {
                if top {
                    return wrong("\\hline belongs into a matrix or an array");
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
                // Extra room between lines is left out.
                if self.peek() == Some('[')
                    && let Some(end) = self.chars[self.at..]
                        .iter()
                        .take(16)
                        .position(|c| *c == ']')
                    && self.chars[self.at + 1..self.at + end]
                        .iter()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ' '))
                    && end > 1
                {
                    self.at += end + 1;
                }
                rows.push(Vec::new());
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
        if rows.len() > 1 && rows.last().is_some_and(empty) {
            rows.pop();
        }
        Ok((rows, ruled))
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
                    "limits" | "nolimits" => {
                        self.at = after;
                        let to = if name == "limits" {
                            Limits::Always
                        } else {
                            Limits::Never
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
                let waits = self
                    .command()
                    .is_some_and(|(n, _)| n == "limits" || n == "nolimits");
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
            "nonumber" | "notag" | "strut" | "mathstrut" | "displaylimits" | "allowbreak"
            | "nobreak" | "relax" | "null" => return Ok(None),
            "tag" | "label" | "ref" | "eqref" => {
                return wrong_hint(
                    format!("\\{name} is not used in Medu"),
                    "give the \"equation\" a \"label\" and a \"numbering\", and refer to it with a \"ref\" element",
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
            return Ok(Some(Math::Operator((*text).into(), limits, upright)));
        }
        let known = SYMBOLS
            .iter()
            .map(|(n, _)| *n)
            .chain(OPERATORS.iter().map(|(n, ..)| *n))
            .chain(ACCENTS.iter().map(|(n, ..)| *n))
            .chain(ARROWS.iter().map(|(n, _)| *n))
            .chain(COMMANDS.iter().copied());
        let shown: String = name.chars().take(40).collect();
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
            "text" | "textrm" | "textnormal" | "mbox" | "textup" | "textsf" => {
                self.text(name, TextStyle::default())?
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
            "mathrm" | "mathup" | "rm" => self.with_variant(name, |v| {
                *v = Variant {
                    italic: Some(false),
                    ..Variant::default()
                };
            })?,
            "mathnormal" => self.with_variant(name, |v| *v = Variant::default())?,
            "mathit" => self.with_variant(name, |v| v.italic = Some(true))?,
            "mathbf" | "bf" => self.with_variant(name, |v| {
                v.bold = true;
                v.italic = Some(false);
            })?,
            "boldsymbol" | "bm" | "mathbold" => self.with_variant(name, |v| v.bold = true)?,
            "mathbb" | "Bbb" => self.with_variant(name, |v| v.alphabet = Alphabet::Double)?,
            "mathcal" | "cal" => {
                self.with_variant(name, |v| v.alphabet = Alphabet::Calligraphic)?
            }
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
                let v = Variant {
                    italic: Some(false),
                    ..self.variant
                };
                Math::Operator(text.trim().into(), limits, v)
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
                let class = match (&base, name) {
                    (_, "stackrel") => Class::Relation,
                    (Math::Symbol(_, class, ..), _) => *class,
                    (Math::Group(g), _) => match g.as_ref() {
                        Math::Symbol(_, class, ..) => *class,
                        _ => Class::Normal,
                    },
                    _ => Class::Normal,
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
                let (rows, _) = self.deeper(|p| p.cells(false))?;
                if self.peek() != Some('}') {
                    return self.unclosed("a brace");
                }
                self.at += 1;
                Math::Table(lines(rows, false))
            }
            "begin" => self.environment()?,
            "phantom" => Math::Phantom(boxed(self.argument(name)?), true, true),
            "hphantom" => Math::Phantom(boxed(self.argument(name)?), true, false),
            "vphantom" => Math::Phantom(boxed(self.argument(name)?), false, true),
            "cancel" => Math::Cancel(boxed(self.argument(name)?), true, false),
            "bcancel" => Math::Cancel(boxed(self.argument(name)?), false, true),
            "xcancel" => Math::Cancel(boxed(self.argument(name)?), true, true),
            "boxed" | "fbox" => Math::Boxed(boxed(self.argument(name)?)),
            "textcolor" => {
                let color = self.color()?;
                Math::Color(boxed(self.argument(name)?), color)
            }
            "not" => {
                let inner = self.argument(name)?;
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
        let read = self.deeper(|p| p.cells(false));
        self.in_brackets = brackets;
        let (rows, horizontal) = read?;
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
                return Ok(Math::Table(lines(rows, true)));
            }
            "gathered" | "gather" | "gather*" | "equation" | "equation*" => {
                if rows.iter().any(|row| row.len() > 1) {
                    return wrong_hint(
                        format!("\"{name}\" has no columns to divide with \"&\""),
                        "use \"aligned\"",
                    );
                }
                return Ok(Math::Table(lines(rows, false)));
            }
            _ => {}
        }
        let (open, close) = match name {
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
