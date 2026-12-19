//! Formulas: the tree a formula is read into, and the letters of the
//! mathematical alphabets. How it is drawn is in `layout/math.rs`.

pub mod json;
mod parse;
mod symbols;

pub use parse::{as_one, parse, plain};

use crate::geom::Color;

/// What a symbol does in a formula. It decides the space around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Letters, digits and everything without a role of its own.
    Normal,
    /// Sums, integrals and named functions.
    Large,
    /// Between two terms, such as a plus.
    Binary,
    /// Between two statements, such as an equals sign.
    Relation,
    /// An opening bracket.
    Opening,
    /// A closing bracket.
    Closing,
    /// A bar that may open, close or divide.
    Fence,
    /// A comma.
    Punctuation,
}

/// Where the limits of a symbol go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    /// Beside it.
    Never,
    /// Above and below it in a formula of its own, beside it in a line.
    Display,
    /// Above and below it.
    Always,
}

/// The families of mathematical letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum Alphabet {
    #[default]
    Plain,
    Double,
    Calligraphic,
    Script,
    Fraktur,
    Sans,
    Mono,
}

/// Which letters are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Variant {
    /// The family.
    pub alphabet: Alphabet,
    /// Whether they are bold.
    pub bold: bool,
    /// Whether they are slanted; by default variables are.
    pub italic: Option<bool>,
    /// Whether the family was said where the letters stand, so that nothing
    /// around them changes it.
    pub own_family: bool,
    /// The same for the weight.
    pub own_bold: bool,
}

/// How large a formula is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    /// An exponent of an exponent.
    ScriptScript,
    /// An exponent.
    Script,
    /// A formula in a line.
    Text,
    /// A formula of its own.
    Display,
}

/// How a column of a table is aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum ColumnAlign {
    Left,
    Center,
    Right,
}

/// The first or the last row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Edge {
    First,
    Last,
}

/// Rows and columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    /// The cells by row. A row may be shorter than others.
    pub rows: Vec<Vec<Math>>,
    /// The alignment of the columns; the last one goes on.
    pub align: Vec<ColumnAlign>,
    /// Lines before the columns with these numbers.
    pub vertical: Vec<usize>,
    /// Lines before the rows with these numbers.
    pub horizontal: Vec<usize>,
    /// Whether these are lines of a formula that are aligned with each
    /// other, rather than a matrix.
    pub lines: bool,
    /// What is said about each of these lines.
    pub marks: Vec<LineMark>,
    /// Room added below the rows with these numbers: a multiple of the font
    /// size, or points.
    pub extra: Vec<(usize, f64, bool)>,
    /// Whether the first row or the last one is on the line, instead of the
    /// middle of the whole.
    pub on_line: Option<Edge>,
    /// The size of the cells, if it is not that of a matrix.
    pub size: Option<Size>,
    /// The brackets around it.
    pub open: Option<char>,
    /// The closing bracket.
    pub close: Option<char>,
}

/// A part of a formula.
#[derive(Debug, Clone, PartialEq)]
pub enum Math {
    /// One after the other.
    Row(Vec<Math>),
    /// A part in braces: it acts as one letter.
    Group(Box<Math>),
    /// A symbol.
    Symbol(char, Class, Variant, Limits),
    /// Ordinary text.
    Text(String, TextStyle),
    /// A named function such as "sin".
    Operator(String, Limits, Variant),
    /// Space as a multiple of the font size, or in points.
    Space(f64, bool),
    /// A fraction, or two things above each other without a line.
    Fraction {
        /// Above.
        above: Box<Math>,
        /// Below.
        below: Box<Math>,
        /// Whether there is a line between them.
        line: bool,
        /// The size, if it is not that of the place.
        size: Option<Size>,
        /// Whether it stands in round brackets.
        brackets: bool,
    },
    /// A root.
    Root {
        /// What is under the root.
        body: Box<Math>,
        /// Which root.
        index: Option<Box<Math>>,
    },
    /// Something with exponents and indices, or with limits.
    Scripts {
        /// What they belong to.
        base: Box<Math>,
        /// Below.
        below: Option<Box<Math>>,
        /// Above.
        above: Option<Box<Math>>,
    },
    /// A mark above or below something.
    Accent {
        /// What it belongs to.
        base: Box<Math>,
        /// The mark.
        mark: char,
        /// Whether it stands below.
        below: bool,
        /// Whether it grows to the width of what it belongs to.
        wide: bool,
        /// Whether it is a brace that takes a label.
        brace: bool,
    },
    /// A line above or below something.
    Line(Box<Math>, bool),
    /// Something between brackets that grow with it.
    Fenced {
        /// The opening bracket.
        open: Option<char>,
        /// The parts, divided by the growing bars between them.
        parts: Vec<Math>,
        /// These bars.
        bars: Vec<Option<char>>,
        /// The closing bracket.
        close: Option<char>,
    },
    /// A bracket of a certain height as a multiple of the font size.
    Sized(char, f64, Class),
    /// An arrow that grows with what stands above and below it.
    Arrow {
        /// The arrow.
        mark: char,
        /// Above it.
        above: Box<Math>,
        /// Below it.
        below: Option<Box<Math>>,
    },
    /// Something small set above or below something else.
    Stack {
        /// What it belongs to.
        base: Box<Math>,
        /// Above it.
        above: Option<Box<Math>>,
        /// Below it.
        below: Option<Box<Math>>,
        /// What the whole does.
        class: Class,
    },
    /// Rows and columns.
    Table(Table),
    /// Something that acts as another class.
    Class(Box<Math>, Class, Limits),
    /// Something in another size.
    Size(Box<Math>, Size),
    /// Something in another colour.
    Color(Box<Math>, Color),
    /// Something struck through, upwards, downwards or both.
    Cancel(Box<Math>, bool, bool),
    /// Something in a frame.
    Boxed(Box<Math>),
    /// The room of something: its width, its height or both.
    Phantom(Box<Math>, bool, bool),
    /// Something whose height, depth or both take no room.
    Smash(Box<Math>, bool, bool),
}

/// How ordinary text in a formula is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
}

/// A formula that was read.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    /// Its parts.
    pub body: Math,
    /// What it says in plain characters.
    pub words: String,
    /// What is said about its lines; at least one.
    pub lines: Vec<LineMark>,
}

/// What is said about a line of a formula.
#[derive(Debug, Clone, PartialEq)]
pub struct LineMark {
    /// Whether it has a number, if the lines are numbered.
    pub number: bool,
    /// A name by which it can be referenced.
    pub label: Option<String>,
    /// What stands in the brackets instead of a number.
    pub tag: Option<String>,
}

impl Default for LineMark {
    fn default() -> Self {
        Self {
            number: true,
            label: None,
            tag: None,
        }
    }
}

impl LineMark {
    /// Whether nothing was said.
    pub fn is_usual(&self) -> bool {
        self.number && self.label.is_none() && self.tag.is_none()
    }
}

impl Formula {
    /// The formula made of these parts.
    fn of(body: Math) -> Self {
        let mut body = body;
        // A part that holds nothing but another is that other.
        while let Math::Row(parts) = &mut body
            && parts.len() == 1
        {
            body = parts.remove(0);
        }
        let lines = match &body {
            Math::Table(t) if t.lines => {
                let mut marks = t.marks.clone();
                marks.resize(t.rows.len().max(1), LineMark::default());
                marks
            }
            _ => vec![LineMark::default()],
        };
        Self {
            words: words(&body),
            body,
            lines,
        }
    }
}

impl Math {
    /// Calls `f` for the parts directly in this one.
    fn inside<'a>(&'a mut self, f: &mut dyn FnMut(&'a mut Math)) {
        match self {
            Self::Symbol(..)
            | Self::Text(..)
            | Self::Operator(..)
            | Self::Space(..)
            | Self::Sized(..) => {}
            Self::Row(parts) => parts.iter_mut().for_each(f),
            Self::Group(b)
            | Self::Line(b, _)
            | Self::Class(b, ..)
            | Self::Size(b, _)
            | Self::Color(b, _)
            | Self::Cancel(b, ..)
            | Self::Boxed(b)
            | Self::Phantom(b, ..)
            | Self::Smash(b, ..) => f(b),
            Self::Fraction { above, below, .. } => {
                f(above);
                f(below);
            }
            Self::Root { body, index } => {
                f(body);
                index.iter_mut().for_each(|m| f(m));
            }
            Self::Scripts { base, below, above }
            | Self::Stack {
                base, below, above, ..
            } => {
                f(base);
                below.iter_mut().chain(above).for_each(|m| f(m));
            }
            Self::Accent { base, .. } => f(base),
            Self::Fenced { parts, .. } => parts.iter_mut().for_each(f),
            Self::Arrow { above, below, .. } => {
                f(above);
                below.iter_mut().for_each(|m| f(m));
            }
            Self::Table(t) => t.rows.iter_mut().flatten().for_each(f),
        }
    }

    /// Changes the letters of all parts.
    fn restyle(&mut self, change: &dyn Fn(&mut Variant)) {
        if let Self::Symbol(_, _, v, _) | Self::Operator(_, _, v) = self {
            change(v);
        }
        self.inside(&mut |m| m.restyle(change));
    }

    /// How deep parts lie in each other.
    fn depth(&mut self) -> usize {
        let mut most = 0;
        self.inside(&mut |m| most = most.max(m.depth()));
        most + 1
    }
}

/// The class of a character that is used as it is.
pub fn class_of(c: char) -> Class {
    use Class::{Binary, Closing, Fence, Large, Normal, Opening, Punctuation, Relation};
    match c {
        '(' | '[' | '{' | '⌈' | '⌊' | '⟨' | '⟦' | '⟪' | '⌜' | '⌞' | '⟮' | '⦃' => {
            Opening
        }
        ')' | ']' | '}' | '⌉' | '⌋' | '⟩' | '⟧' | '⟫' | '⌝' | '⌟' | '⟯' | '⦄' | '!' | '?' => {
            Closing
        }
        '|' | '‖' | '⦀' => Fence,
        ',' | ';' => Punctuation,
        '+' | '±' | '×' | '÷' | '·' | '*' | '†' | '‡' | '•' | '⁎' => Binary,
        '=' | '<' | '>' | ':' => Relation,
        '∏'..='∑' | '∫'..='∳' | '⋀'..='⋃' | '⨀'..='⨜' | '⫿' => Large,
        '−'..='∔'
        | '∖'..='∙'
        | '∧'..='∪'
        | '∸'
        | '≀'
        | '⊌'..='⊎'
        | '⊓'..='⊡'
        | '⊺'..='⊽'
        | '⋄'..='⋇'
        | '⋉'..='⋌'
        | '⋎'
        | '⋏'
        | '⋒'
        | '⋓'
        | '△'
        | '▽'
        | '▷'
        | '◁'
        | '◦'
        | '⨝'..='⩥' => Binary,
        '∈'..='∍'
        | '∝'
        | '∣'..='∦'
        | '∴'..='∷'
        | '∹'..='∿'
        | '≁'..='⊋'
        | '⊏'..='⊒'
        | '⊢'
        | '⊣'
        | '⊦'..='⊸'
        | '⋈'
        | '⋍'
        | '⋐'
        | '⋑'
        | '⋔'..='⋭'
        | '←'..='⇿'
        | '⟂'
        | '⟰'..='⟿'
        | '⤀'..='⥿'
        | '⩦'..='⫾'
        | '⌢'
        | '⌣'
        | '◃'
        | '▹' => Relation,
        _ => Normal,
    }
}

/// Where the limits of a character go that is used as it is.
pub fn limits_of(c: char) -> Limits {
    match c {
        '∫'..='∳' | '⨋'..='⨜' => Limits::Never,
        _ if class_of(c) == Class::Large => Limits::Display,
        _ => Limits::Never,
    }
}

/// Whether a character is a variable, which is slanted by custom.
fn is_variable(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(
            c,
            'α'..='ω' | '∂' | 'ϵ' | 'ϑ' | 'ϰ' | 'ϕ' | 'ϱ' | 'ϖ' | 'ı' | 'ȷ'
        )
}

/// The character of a mathematical alphabet for a letter or digit, and the
/// sign that chooses between two kinds of handwriting.
pub fn styled(c: char, v: Variant) -> (char, Option<char>) {
    use Alphabet::{Calligraphic, Double, Fraktur, Mono, Plain, Sans, Script};
    let italic = v.italic.unwrap_or_else(|| is_variable(c));
    let at = |base: u32, i: u32| char::from_u32(base + i).unwrap_or(c);
    if c.is_ascii_alphabetic() {
        let i = if c.is_ascii_uppercase() {
            c as u32 - 65
        } else {
            c as u32 - 97 + 26
        };
        let base = match (v.alphabet, v.bold, italic) {
            (Plain, false, false) => return (c, None),
            (Plain, true, false) => 0x1D400,
            (Plain, false, true) => 0x1D434,
            (Plain, true, true) => 0x1D468,
            (Calligraphic | Script, false, _) => 0x1D49C,
            (Calligraphic | Script, true, _) => 0x1D4D0,
            (Fraktur, false, _) => 0x1D504,
            (Fraktur, true, _) => 0x1D56C,
            (Double, ..) => 0x1D538,
            (Sans, ..) => {
                let slanted = v.italic == Some(true);
                0x1D5A0 + 52 * (u32::from(v.bold) + 2 * u32::from(slanted))
            }
            (Mono, ..) => 0x1D670,
        };
        // These were in use before the rest and have kept their places.
        let old = match (base, c) {
            (0x1D434, 'h') => 'ℎ',
            (0x1D49C, 'B') => 'ℬ',
            (0x1D49C, 'E') => 'ℰ',
            (0x1D49C, 'F') => 'ℱ',
            (0x1D49C, 'H') => 'ℋ',
            (0x1D49C, 'I') => 'ℐ',
            (0x1D49C, 'L') => 'ℒ',
            (0x1D49C, 'M') => 'ℳ',
            (0x1D49C, 'R') => 'ℛ',
            (0x1D49C, 'e') => 'ℯ',
            (0x1D49C, 'g') => 'ℊ',
            (0x1D49C, 'o') => 'ℴ',
            (0x1D504, 'C') => 'ℭ',
            (0x1D504, 'H') => 'ℌ',
            (0x1D504, 'I') => 'ℑ',
            (0x1D504, 'R') => 'ℜ',
            (0x1D504, 'Z') => 'ℨ',
            (0x1D538, 'C') => 'ℂ',
            (0x1D538, 'H') => 'ℍ',
            (0x1D538, 'N') => 'ℕ',
            (0x1D538, 'P') => 'ℙ',
            (0x1D538, 'Q') => 'ℚ',
            (0x1D538, 'R') => 'ℝ',
            (0x1D538, 'Z') => 'ℤ',
            _ => at(base, i),
        };
        let hand = match v.alphabet {
            Calligraphic => Some('\u{fe00}'),
            Script => Some('\u{fe01}'),
            _ => None,
        };
        return (old, hand);
    }
    if c.is_ascii_digit() {
        let base = match (v.alphabet, v.bold) {
            (Plain | Calligraphic | Script | Fraktur, false) => return (c, None),
            (Plain | Calligraphic | Script | Fraktur, true) => 0x1D7CE,
            (Double, _) => 0x1D7D8,
            (Sans, false) => 0x1D7E2,
            (Sans, true) => 0x1D7EC,
            (Mono, _) => 0x1D7F6,
        };
        return (at(base, c as u32 - 48), None);
    }
    if italic && !v.bold && matches!(c, 'ı' | 'ȷ') {
        return (if c == 'ı' { '𝚤' } else { '𝚥' }, None);
    }
    if italic && c == 'ħ' {
        return ('ℏ', None);
    }
    let i = match c {
        'Α'..='Ρ' | 'Σ'..='Ω' => c as u32 - 0x391,
        'ϴ' => 17,
        '∇' => 25,
        'α'..='ω' => c as u32 - 0x3B1 + 26,
        '∂' => 51,
        'ϵ' => 52,
        'ϑ' => 53,
        'ϰ' => 54,
        'ϕ' => 55,
        'ϱ' => 56,
        'ϖ' => 57,
        _ => return (c, None),
    };
    let base = match (v.alphabet, v.bold, italic) {
        (Sans, true, false) => 0x1D756,
        (Sans, true, true) => 0x1D790,
        (_, false, false) => return (c, None),
        (_, true, false) => 0x1D6A8,
        (_, false, true) => 0x1D6E2,
        (_, true, true) => 0x1D71C,
    };
    (at(base, i), None)
}

/// The longest description of a formula in plain characters.
const MAX_WORDS: usize = 4000;

/// The name of a mark in the notation formulas are written in.
fn name_of(mark: char) -> &'static str {
    symbols::ACCENTS
        .iter()
        .find(|(_, m, ..)| *m == mark)
        .map_or("mark", |(n, ..)| n)
}

/// Whether a part is one thing, also without brackets around it.
fn is_single(m: &Math) -> bool {
    match m {
        Math::Row(parts) => match &parts[..] {
            [] => true,
            [one] => is_single(one),
            parts => parts
                .iter()
                .all(|p| matches!(p, Math::Symbol(c, ..) if c.is_ascii_digit())),
        },
        Math::Group(b) | Math::Class(b, ..) | Math::Size(b, _) | Math::Color(b, _) => is_single(b),
        Math::Smash(b, ..) => is_single(b),
        Math::Symbol(..)
        | Math::Operator(..)
        | Math::Text(..)
        | Math::Accent { .. }
        | Math::Line(..)
        | Math::Cancel(..)
        | Math::Sized(..) => true,
        Math::Fenced { open, close, .. } => open.is_some() && close.is_some(),
        Math::Table(t) => t.open.is_some() && t.close.is_some(),
        Math::Root { index, .. } => index.is_some(),
        Math::Fraction { brackets, .. } => *brackets,
        _ => false,
    }
}

/// Writes a formula in plain characters, for those who cannot see it and
/// for bookmarks. What brackets or the place of a sign say on paper is said
/// with brackets and spaces; spaces that are too many go in the end.
fn write_words(m: &Math, out: &mut String) {
    if out.len() > MAX_WORDS {
        return;
    }
    // In brackets, unless it is one thing anyway.
    fn tight(m: &Math, out: &mut String) {
        let mut part = String::new();
        write_words(m, &mut part);
        let part = part.trim();
        if is_single(m) {
            out.push_str(part);
        } else {
            out.push('(');
            out.push_str(part);
            out.push(')');
        }
    }
    fn called(name: &str, parts: &[&Math], out: &mut String) {
        out.push_str(name);
        out.push('(');
        for (i, m) in parts.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write_words(m, out);
        }
        out.push_str(") ");
    }
    // What is one thing with the sign before it would change its meaning.
    let apart = |out: &mut String| {
        if out.ends_with(|c: char| c.is_alphanumeric() || c == ')') {
            out.push(' ');
        }
    };
    let spaced = |s: &str, out: &mut String| {
        out.push(' ');
        out.push_str(s);
        out.push(' ');
    };
    match m {
        Math::Row(parts) => parts.iter().for_each(|p| write_words(p, out)),
        Math::Class(b, class, _) => match b.as_ref() {
            // A sign struck out by \not.
            Math::Cancel(inner, ..)
                if matches!(class, Class::Relation | Class::Binary)
                    && matches!(inner.as_ref(), Math::Symbol(..)) =>
            {
                out.push_str(" not");
                write_words(inner, out);
            }
            _ => write_words(b, out),
        },
        Math::Group(b)
        | Math::Size(b, _)
        | Math::Color(b, _)
        | Math::Boxed(b)
        | Math::Smash(b, ..) => write_words(b, out),
        Math::Cancel(b, ..) => called("cancel", &[b], out),
        Math::Symbol(c, class, ..) => match class {
            Class::Relation | Class::Binary => spaced(c.encode_utf8(&mut [0; 4]), out),
            Class::Punctuation => {
                out.push(*c);
                out.push(' ');
            }
            _ => out.push(*c),
        },
        Math::Text(s, _) => out.push_str(s),
        Math::Operator(s, ..) => spaced(s, out),
        Math::Space(w, _) => {
            if *w >= 0.15 {
                out.push(' ');
            }
        }
        Math::Fraction {
            above,
            below,
            line,
            brackets,
            ..
        } => {
            apart(out);
            if *brackets {
                out.push('(');
            }
            tight(above, out);
            out.push_str(if *line { "/" } else { " over " });
            tight(below, out);
            out.push_str(if *brackets { ") " } else { " " });
        }
        Math::Root { body, index } => {
            apart(out);
            match index {
                Some(index) => called("root", &[index, body], out),
                None => {
                    out.push('√');
                    tight(body, out);
                    out.push(' ');
                }
            }
        }
        Math::Scripts { base, below, above } => {
            tight(base, out);
            if let Some(below) = below {
                out.push('_');
                tight(below, out);
            }
            match above.as_deref() {
                Some(Math::Row(p))
                    if !p.is_empty() && p.iter().all(|m| matches!(m, Math::Symbol('′', ..))) =>
                {
                    p.iter().for_each(|_| out.push('′'));
                }
                Some(above) => {
                    out.push('^');
                    tight(above, out);
                }
                None => {}
            }
            out.push(' ');
        }
        Math::Accent { base, mark, .. } => {
            apart(out);
            called(name_of(*mark), &[base], out);
        }
        Math::Line(base, over) => {
            apart(out);
            called(if *over { "overline" } else { "underline" }, &[base], out);
        }
        Math::Fenced {
            open,
            parts,
            bars,
            close,
        } => {
            out.extend(open);
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                    out.extend(bars.get(i - 1).copied().flatten());
                    out.push(' ');
                }
                write_words(part, out);
            }
            out.extend(close);
        }
        Math::Sized(c, ..) => out.push(*c),
        Math::Arrow { mark, above, below } => {
            spaced(mark.encode_utf8(&mut [0; 4]), out);
            for m in std::iter::once(above).chain(below) {
                let mut part = String::new();
                write_words(m, &mut part);
                if !part.trim().is_empty() {
                    out.push('(');
                    out.push_str(part.trim());
                    out.push_str(") ");
                }
            }
        }
        Math::Stack {
            base, above, below, ..
        } => {
            apart(out);
            if let Some(above) = above {
                called("overset", &[above, base], out);
            } else if let Some(below) = below {
                called("underset", &[below, base], out);
            }
        }
        Math::Table(t) => {
            out.extend(t.open);
            for (i, row) in t.rows.iter().enumerate() {
                if i > 0 {
                    out.push_str("; ");
                }
                for (k, cell) in row.iter().enumerate() {
                    if k > 0 {
                        out.push_str(if t.lines { " " } else { ", " });
                    }
                    write_words(cell, out);
                }
            }
            out.extend(t.close);
        }
        Math::Phantom(..) => {}
    }
}

/// What a formula says in plain characters.
fn words(m: &Math) -> String {
    let mut raw = String::new();
    write_words(m, &mut raw);
    let mut out = String::with_capacity(raw.len());
    for word in raw.split_whitespace() {
        // No space before what closes or goes on, and none after what opens.
        if !out.is_empty()
            && !word.starts_with([')', ']', '}', ',', ';'])
            && !out.ends_with(['(', '[', '{'])
        {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.len() > MAX_WORDS {
        let cut = (0..=MAX_WORDS)
            .rev()
            .find(|i| out.is_char_boundary(*i))
            .unwrap_or(0);
        out.truncate(cut);
        out.push('…');
    }
    out
}
