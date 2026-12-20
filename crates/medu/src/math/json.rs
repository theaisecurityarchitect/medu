//! Formulas put together from JSON, part by part.
//!
//! A string holds plain signs, so that data in it cannot change the formula;
//! the notation of LaTeX has a part of its own, `tex`.

use serde_json::{Map, Value, json};

use super::symbols::ACCENTS;
use super::{
    Alphabet, Class, ColumnAlign, Formula, Limits, LineMark, Math, Size, TextStyle, Variant,
    class_of, limits_of, parse,
};
use crate::decode::{Cx, Decode, Defs, decode_map, describe, suggest};
use crate::geom::Color;
use crate::{keyword, object};

/// How deep the parts of a whole formula may be nested, those written in
/// LaTeX included.
const MAX_DEPTH: usize = 80;

/// The most signs and parts a formula may have.
const MAX_PARTS: usize = 100_000;

/// Counts signs or parts of a formula. `false` if there are too many, which
/// is said once.
pub fn take(n: usize, cx: &mut Cx) -> bool {
    let left = cx.formula_left.unwrap_or(MAX_PARTS);
    let message = if n > cx.formula_room {
        if std::mem::replace(&mut cx.formulas_told.1, true) {
            return false;
        }
        "the formulas of the document have too many signs and parts".to_owned()
    } else if n > left {
        if std::mem::replace(&mut cx.formulas_told.0, true) {
            return false;
        }
        format!("a formula has at most {MAX_PARTS} signs and parts")
    } else {
        cx.formula_room -= n;
        cx.formula_left = cx.formula_left.map(|_| left - n);
        return true;
    };
    cx.error(message, None);
    false
}

/// A name or a tag, which is not empty.
fn named(key: &str, name: Option<&String>, cx: &mut Cx) {
    if name.is_some_and(|n| n.trim().is_empty()) {
        cx.key(key, |cx| {
            cx.error("this is empty", Some("leave it out".into()))
        });
    }
}

/// A formula, or a part of one, put together from JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Part(pub Math);

impl Default for Part {
    fn default() -> Self {
        Self(Math::Row(Vec::new()))
    }
}

keyword! {
    /// The alignment of columns in a formula.
    pub enum Columns { Center = "center", Left = "left", Right = "right" }
}

keyword! {
    /// The families of letters in formulas.
    pub enum Letters { Plain = "plain", Double = "double", Calligraphic = "calligraphic", Script = "script", Fraktur = "fraktur", Sans = "sans", Mono = "mono" }
}

keyword! {
    /// The sizes of formulas.
    pub enum Sizes { Text = "text", Display = "display", Script = "script", ScriptScript = "script-script" }
}

object! {
    /// A part in the notation of LaTeX.
    pub struct TexPart {
        /// The part, such as "\\frac{a}{b}".
        pub tex: String,
    }
    required(tex)
}

object! {
    /// A fraction.
    pub struct FractionPart {
        /// Above the line.
        pub above: Part,
        /// Below the line.
        pub below: Part,
        /// Whether there is a line.
        pub line: bool = true,
        /// Whether round brackets stand around it. Without a line this is a binomial.
        pub brackets: bool,
    }
    required(above, below)
}

object! {
    /// A root.
    pub struct RootPart {
        /// What is under the root.
        pub of: Part,
        /// Which root, such as 3. A square root without it.
        pub index: Option<Part>,
    }
    required(of)
}

object! {
    /// Exponents and indices, or limits.
    pub struct ScriptsPart {
        /// What they belong to.
        pub of: Part,
        /// The exponent or the upper limit.
        pub above: Option<Part>,
        /// The index or the lower limit.
        pub below: Option<Part>,
        /// Whether they stand above and below instead of beside it. By default sums and the like decide for themselves.
        pub limits: Option<bool>,
    }
    required(of)
}

object! {
    /// Ordinary text in a formula, in the font of the text around.
    pub struct TextPart {
        /// The text.
        pub text: String,
        /// Whether it is bold.
        pub bold: bool,
        /// Whether it is italic.
        pub italic: bool,
    }
    required(text)
}

object! {
    /// A named function such as "sin", in upright letters.
    pub struct OperatorPart {
        /// The name.
        pub name: String,
        /// Whether its limits stand above and below it, as with "lim".
        pub limits: bool,
    }
    required(name)
}

object! {
    /// Something between brackets that grow with it.
    pub struct FencedPart {
        /// What stands between them.
        pub of: Part,
        /// The opening bracket; null for none.
        pub open: Option<String> = Some("(".into()),
        /// The closing bracket; null for none.
        pub close: Option<String> = Some(")".into()),
    }
    required(of)
}

object! {
    /// A matrix or a vector.
    pub struct MatrixPart {
        /// The rows, each an array of cells.
        pub rows: Vec<Vec<Part>>,
        /// The opening bracket; null for none.
        pub open: Option<String> = Some("(".into()),
        /// The closing bracket; null for none.
        pub close: Option<String> = Some(")".into()),
        /// How the columns are aligned.
        pub align: Columns,
    }
    required(rows)
}

object! {
    /// Several cases behind a brace.
    pub struct CasesPart {
        /// The cases, each an array of what is so and when.
        pub rows: Vec<Vec<Part>>,
    }
    required(rows)
}

object! {
    /// Lines below each other.
    pub struct LinesPart {
        /// The lines. With several cells in a line the first ends where the second begins, so that a second cell that begins with "=" aligns the lines at that sign; the next two cells are the next such pair.
        pub rows: Vec<LineRow>,
    }
    required(rows)
}

object! {
    /// A line of a formula and what is said about it.
    pub struct LineParts {
        /// The cells of the line.
        pub cells: Vec<Part>,
        /// Whether the line has a number, if the lines are numbered.
        pub number: bool = true,
        /// A name by which the line can be referenced.
        pub label: Option<String>,
        /// What stands in the brackets instead of a number.
        pub tag: Option<String>,
    }
    required(cells)
}

object! {
    /// A mark over or under something.
    pub struct AccentPart {
        /// What it belongs to.
        pub of: Part,
        /// The mark: "hat", "bar", "vec", "dot", "ddot", "tilde", "overbrace", "underbrace", "overline", "underline", "widehat" and others that LaTeX knows.
        pub mark: String,
    }
    required(of, mark)
}

object! {
    /// Something in other letters, another size or another colour.
    pub struct StyledPart {
        /// What is changed.
        pub of: Part,
        /// The family of letters.
        pub letters: Option<Letters>,
        /// Whether they are bold.
        pub bold: Option<bool>,
        /// Whether they are slanted. By default variables are.
        pub italic: Option<bool>,
        /// The size.
        pub size: Option<Sizes>,
        /// The colour.
        pub color: Option<Color>,
    }
    required(of)
}

object! {
    /// Something struck through.
    pub struct CancelPart {
        /// What is struck through.
        pub of: Part,
        /// Whether the line falls instead of rising.
        pub down: bool,
    }
    required(of)
}

object! {
    /// Something in a frame.
    pub struct BoxedPart {
        /// What is framed.
        pub of: Part,
    }
    required(of)
}

/// A line of a formula: its cells, or an object with its number and label.
#[derive(Debug, Clone, PartialEq)]
pub struct LineRow(LineParts);

impl Decode for LineRow {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Object(m) if !m.contains_key("type") => {
                let line: LineParts = decode_map(m, cx);
                if m.contains_key("number") && line.number && line.tag.is_some() {
                    cx.error("a line has a number or a tag, not both", None);
                }
                named("label", line.label.as_ref(), cx);
                named("tag", line.tag.as_ref(), cx);
                Some(Self(line))
            }
            Value::Array(_) => Vec::decode(v, cx).map(|cells| {
                Self(LineParts {
                    cells,
                    ..LineParts::default()
                })
            }),
            _ => Part::decode(v, cx).map(|cell| {
                Self(LineParts {
                    cells: vec![cell],
                    ..LineParts::default()
                })
            }),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({
            "description": "A line: an array of its cells, a single part, or an object with \"cells\".",
            "anyOf": [{ "type": "array", "items": Part::schema(defs) }, Part::schema(defs), LineParts::schema(defs)]
        })
    }
}

/// The parts there are, with what reads them.
const KINDS: &[&str] = &[
    "tex", "fraction", "root", "scripts", "text", "operator", "fenced", "matrix", "cases", "lines",
    "accent", "styled", "cancel", "boxed",
];

impl Decode for Part {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        // The outermost part begins the count of a formula.
        if cx.formula_left.is_none() {
            cx.formula_left = Some(MAX_PARTS);
            cx.formulas_told.0 = false;
            let part = Self::decode(v, cx);
            cx.formula_left = None;
            return part;
        }
        let count = match v {
            Value::String(s) => s.len().max(1),
            _ => 1,
        };
        if !take(count, cx) {
            return None;
        }
        match v {
            Value::String(s) => signs(s, cx).map(Self),
            Value::Number(n) => number(n, cx).map(Self),
            Value::Array(_) => {
                let parts = cx.nested(|cx| Vec::<Self>::decode(v, cx))?;
                Some(Self(Math::Row(parts.into_iter().map(|p| p.0).collect())))
            }
            Value::Object(m) => cx.nested(|cx| object(m, cx)).map(Self),
            _ => {
                cx.error(
                    format!("expected a part of a formula, found {}", describe(v)),
                    Some("a string, an array of parts or an object with \"type\"".into()),
                );
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("FormulaPart", |defs| {
            let mut variants = vec![
                json!({ "type": "string", "description": "Plain signs: letters are variables, \"*\" and \"-\" become the signs of mathematics. No LaTeX." }),
                json!({ "type": "number" }),
                json!({ "type": "array", "description": "Parts one after the other.", "items": { "$ref": "#/$defs/FormulaPart" } }),
            ];
            let mut add = |name: &str, schema: Value| {
                variants.push(json!({
                    "allOf": [schema],
                    "properties": { "type": { "const": name } },
                    "required": ["type"]
                }));
            };
            add("tex", TexPart::schema(defs));
            add("fraction", FractionPart::schema(defs));
            add("root", RootPart::schema(defs));
            add("scripts", ScriptsPart::schema(defs));
            add("text", TextPart::schema(defs));
            add("operator", OperatorPart::schema(defs));
            add("fenced", FencedPart::schema(defs));
            add("matrix", MatrixPart::schema(defs));
            add("cases", CasesPart::schema(defs));
            add("lines", LinesPart::schema(defs));
            add("accent", AccentPart::schema(defs));
            add("styled", StyledPart::schema(defs));
            add("cancel", CancelPart::schema(defs));
            add("boxed", BoxedPart::schema(defs));
            let marks: Vec<&str> = ACCENTS.iter().map(|(name, ..)| *name).collect();
            let marks = [marks, vec!["overline", "underline"]].concat();
            defs.refine("AccentPart", "mark", json!({ "enum": marks }));
            let one = |key: &str| json!({ "required": [key], "properties": { key: { "not": { "type": "null" } } } });
            defs.refine("ScriptsPart", "", json!({ "anyOf": [one("above"), one("below")] }));
            defs.refine("OperatorPart", "name", json!({ "pattern": "\\S" }));
            for key in ["label", "tag"] {
                defs.refine("LineParts", key, json!({ "pattern": "\\S" }));
            }
            let signs: String = (0x21..0x3000)
                .filter_map(char::from_u32)
                .filter(|c| is_bracket(*c))
                .flat_map(|c| ['\\', c].into_iter().skip(usize::from(!c.is_ascii())))
                .collect();
            for name in ["FencedPart", "MatrixPart"] {
                for key in ["open", "close"] {
                    defs.refine(name, key, json!({ "pattern": format!("^\\s*[{signs}]\\s*$") }));
                }
            }
            json!({ "description": "A formula or a part of one.", "anyOf": variants })
        })
    }
}

/// A number, written out. Very large and very small ones are written with a
/// power of ten.
fn number(n: &serde_json::Number, cx: &mut Cx) -> Option<Math> {
    let written = n.to_string();
    let value = match n.as_f64() {
        Some(v) if written.contains(['e', 'E']) => v,
        _ => return signs(&written, cx),
    };
    if value == 0.0 || (1e-12..1e21).contains(&value.abs()) {
        return signs(&value.to_string(), cx);
    }
    let written = format!("{value:e}");
    let (digits, power) = written.split_once('e')?;
    Some(Math::Row(vec![
        signs(digits, cx)?,
        signs("·", cx)?,
        Math::Scripts {
            base: Box::new(Math::Group(Box::new(signs("10", cx)?))),
            below: None,
            above: Some(Box::new(signs(power, cx)?)),
        },
    ]))
}

/// Whether a sign can stand at either side of something.
fn is_bracket(c: char) -> bool {
    matches!(class_of(c), Class::Opening | Class::Closing | Class::Fence) && !matches!(c, '!' | '?')
        || matches!(c, '/' | '\\')
}

/// A string: every character is a sign.
fn signs(s: &str, cx: &mut Cx) -> Option<Math> {
    if let Some(c) = s.chars().find(|c| matches!(c, '\\' | '^' | '_' | '$')) {
        cx.error(
            format!("\"{c}\" has no meaning in a part of a formula, which holds plain signs"),
            Some("write { \"type\": \"tex\", \"tex\": \"…\" } for the notation of LaTeX, or { \"type\": \"scripts\" } for exponents and indices".into()),
        );
        return None;
    }
    let mut parts: Vec<Math> = Vec::new();
    let mut before = ' ';
    let mut rest = s.chars().peekable();
    while let Some(c) = rest.next() {
        // "1,5" and "1.234" are numbers, not lists.
        let in_number = matches!(c, '.' | ',')
            && before.is_ascii_digit()
            && rest.peek().is_some_and(char::is_ascii_digit);
        before = c;
        let c = match c {
            '-' => '−',
            '*' => '∗',
            '\'' => '′',
            c if c.is_whitespace() || c.is_control() => continue,
            c => c,
        };
        parts.push(Math::Symbol(
            c,
            if in_number {
                Class::Normal
            } else {
                class_of(c)
            },
            Variant::default(),
            limits_of(c),
        ));
    }
    Some(if parts.len() == 1 {
        parts.remove(0)
    } else {
        Math::Row(parts)
    })
}

/// A bracket given by its sign.
fn bracket(key: &str, given: Option<String>, cx: &mut Cx) -> Option<char> {
    let given = given?;
    let mut chars = given.trim().chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if is_bracket(c) => Some(c),
        _ => {
            cx.key(key, |cx| {
                cx.error(
                    "this is no bracket",
                    Some("one of ( ) [ ] { } | ‖ ⟨ ⟩ ⌈ ⌉ ⌊ ⌋, or null for none".into()),
                );
            });
            None
        }
    }
}

fn boxed(p: Part) -> Box<Math> {
    Box::new(p.0)
}

/// One thing, whatever it is made of.
fn grouped(p: Part) -> Math {
    match p.0 {
        one @ (Math::Symbol(..) | Math::Operator(..) | Math::Class(..) | Math::Group(_)) => one,
        other => Math::Group(Box::new(other)),
    }
}

fn plain_rows(rows: Vec<Vec<Part>>) -> Vec<Vec<Math>> {
    rows.into_iter()
        .map(|row| row.into_iter().map(|p| p.0).collect())
        .collect()
}

fn object(m: &Map<String, Value>, cx: &mut Cx) -> Option<Math> {
    let kind = match m.get("type") {
        Some(Value::String(kind)) => kind.as_str(),
        Some(other) => {
            cx.key("type", |cx| cx.expected("the name of a part", other));
            return None;
        }
        None => {
            cx.error(
                "a part of a formula needs a \"type\"",
                Some(format!("one of {}", KINDS.join(", "))),
            );
            return None;
        }
    };
    Some(match kind {
        "tex" => {
            let p: TexPart = decode_map(m, cx);
            if !take(p.tex.len(), cx) {
                return None;
            }
            let wrong = match parse(&p.tex) {
                Ok(f) if f.lines.iter().all(LineMark::is_usual) => return Some(f.body),
                Ok(_) => (
                    "\\label, \\tag and \\notag do not belong in a part of a formula".into(),
                    Some("write them as \"label\", \"tag\" and \"number\" of the line".into()),
                ),
                Err(e) => e,
            };
            cx.key("tex", |cx| cx.error(wrong.0, wrong.1));
            return None;
        }
        "fraction" => {
            let p: FractionPart = decode_map(m, cx);
            Math::Fraction {
                above: boxed(p.above),
                below: boxed(p.below),
                line: p.line,
                size: None,
                brackets: p.brackets,
            }
        }
        "root" => {
            let p: RootPart = decode_map(m, cx);
            Math::Root {
                body: boxed(p.of),
                index: p.index.map(boxed),
            }
        }
        "scripts" => {
            let p: ScriptsPart = decode_map(m, cx);
            let mut base = grouped(p.of);
            if let Some(limits) = p.limits {
                let to = if limits {
                    Limits::Always
                } else {
                    Limits::Never
                };
                match &mut base {
                    Math::Symbol(_, _, _, l) | Math::Operator(_, l, _) | Math::Class(_, _, l) => {
                        *l = to;
                    }
                    _ if limits => {
                        base = Math::Class(Box::new(base), Class::Normal, to);
                    }
                    _ => {}
                }
            }
            if p.above.is_none() && p.below.is_none() {
                cx.error("scripts need \"above\", \"below\" or both", None);
            }
            Math::Scripts {
                base: Box::new(base),
                below: p.below.map(boxed),
                above: p.above.map(boxed),
            }
        }
        "text" => {
            let p: TextPart = decode_map(m, cx);
            let text = p
                .text
                .chars()
                .filter(|c| !c.is_control() || c.is_whitespace())
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            Math::Group(Box::new(Math::Text(
                text,
                TextStyle {
                    bold: p.bold,
                    italic: p.italic,
                    mono: false,
                },
            )))
        }
        "operator" => {
            let p: OperatorPart = decode_map(m, cx);
            let name = p.name.trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                cx.key("name", |cx| cx.error("this is no name of a function", None));
                return None;
            }
            Math::Operator(
                name.into(),
                if p.limits {
                    Limits::Display
                } else {
                    Limits::Never
                },
                Variant {
                    italic: Some(false),
                    ..Variant::default()
                },
            )
        }
        "fenced" => {
            let p: FencedPart = decode_map(m, cx);
            Math::Fenced {
                open: bracket("open", p.open, cx),
                parts: vec![p.of.0],
                bars: Vec::new(),
                close: bracket("close", p.close, cx),
            }
        }
        "matrix" => {
            let p: MatrixPart = decode_map(m, cx);
            let align = match p.align {
                Columns::Center => ColumnAlign::Center,
                Columns::Left => ColumnAlign::Left,
                Columns::Right => ColumnAlign::Right,
            };
            let open = bracket("open", p.open, cx);
            let close = bracket("close", p.close, cx);
            Math::Table(super::parse::matrix(plain_rows(p.rows), align, open, close))
        }
        "cases" => {
            let p: CasesPart = decode_map(m, cx);
            Math::Table(super::parse::matrix(
                plain_rows(p.rows),
                ColumnAlign::Left,
                Some('{'),
                None,
            ))
        }
        "lines" => {
            let p: LinesPart = decode_map(m, cx);
            let mut rows = Vec::with_capacity(p.rows.len());
            let mut marks = Vec::with_capacity(p.rows.len());
            for LineRow(line) in p.rows {
                rows.push(line.cells.into_iter().map(|p| p.0).collect::<Vec<_>>());
                marks.push(LineMark {
                    number: line.number,
                    label: line.label,
                    tag: line.tag,
                });
            }
            let aligned = rows.iter().any(|row| row.len() > 1);
            Math::Table(super::parse::lines(rows, Vec::new(), marks, aligned))
        }
        "accent" => {
            let p: AccentPart = decode_map(m, cx);
            let name = p.mark.trim();
            if matches!(name, "overline" | "underline") {
                return Some(Math::Line(boxed(p.of), name == "overline"));
            }
            let Some((_, mark, below, wide, brace)) = ACCENTS.iter().find(|(n, ..)| *n == name)
            else {
                let names: Vec<&str> = ACCENTS.iter().map(|(n, ..)| *n).collect();
                let hint = suggest(name, &names);
                cx.key("mark", |cx| cx.error("this mark is not known", hint));
                return None;
            };
            Math::Accent {
                base: boxed(p.of),
                mark: *mark,
                below: *below,
                wide: *wide,
                brace: *brace,
            }
        }
        "styled" => {
            let p: StyledPart = decode_map(m, cx);
            let mut inner = p.of.0;
            let family = p.letters.map(|l| match l {
                Letters::Plain => Alphabet::Plain,
                Letters::Double => Alphabet::Double,
                Letters::Calligraphic => Alphabet::Calligraphic,
                Letters::Script => Alphabet::Script,
                Letters::Fraktur => Alphabet::Fraktur,
                Letters::Sans => Alphabet::Sans,
                Letters::Mono => Alphabet::Mono,
            });
            if family.is_some() || p.bold.is_some() || p.italic.is_some() {
                inner.restyle(&|v: &mut Variant| {
                    // What was said further inside stays.
                    if let Some(f) = family
                        && !v.own_family
                        && v.alphabet == Alphabet::Plain
                    {
                        v.alphabet = f;
                        v.own_family = true;
                    }
                    if let Some(bold) = p.bold
                        && !v.own_bold
                        && !v.bold
                    {
                        v.bold = bold;
                        v.own_bold = true;
                    }
                    v.italic = v.italic.or(p.italic);
                });
            }
            if let Some(size) = p.size {
                let size = match size {
                    Sizes::Display => Size::Display,
                    Sizes::Text => Size::Text,
                    Sizes::Script => Size::Script,
                    Sizes::ScriptScript => Size::ScriptScript,
                };
                inner = Math::Size(Box::new(inner), size);
            }
            match p.color {
                Some(color) => Math::Color(Box::new(inner), color),
                None => inner,
            }
        }
        "cancel" => {
            let p: CancelPart = decode_map(m, cx);
            Math::Cancel(boxed(p.of), !p.down, p.down)
        }
        "boxed" => Math::Boxed(boxed(decode_map::<BoxedPart>(m, cx).of)),
        _ => {
            let shown: String = kind.chars().take(40).collect();
            cx.key("type", |cx| {
                cx.error(
                    format!("\"{shown}\" is no part of a formula"),
                    suggest(&shown, KINDS),
                );
            });
            return None;
        }
    })
}

/// The whole formula.
pub fn formula(part: &Part, cx: &mut Cx) -> Option<Formula> {
    let mut body = part.0.clone();
    if body.depth() > MAX_DEPTH {
        cx.error(
            format!("the formula is nested deeper than {MAX_DEPTH} levels"),
            None,
        );
        return None;
    }
    let mut of = Formula::of(body);
    if lost_marks(&mut of.body, true) {
        cx.error(
            "only the lines of the whole formula have numbers, labels and tags; these lines stand inside of another part",
            Some("make the \"lines\" the outermost part, or leave out \"number\", \"label\" and \"tag\"".into()),
        );
        return None;
    }
    Some(of)
}

/// Whether something is said about lines that are not those of the formula.
fn lost_marks(m: &mut Math, outermost: bool) -> bool {
    if let Math::Table(t) = m
        && !(outermost && t.lines)
        && !t.marks.iter().all(LineMark::is_usual)
    {
        return true;
    }
    let mut lost = false;
    m.inside(&mut |m| lost |= lost_marks(m, false));
    lost
}
