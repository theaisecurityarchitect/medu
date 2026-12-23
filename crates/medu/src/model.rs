//! The document model: what a document written in JSON may contain.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::apart::{Edge, Side, of_cell};
use crate::curve::{CurvePath, RelPoint};
use crate::decode::{Blank, Cx, Decode, Defs, Lean, Object, OneOrMany, decode_map, suggest};
use crate::geom::{
    Align, Angle, Color, Corners, Dir, Length, LineCap, LineJoin, Rel, Sides, Sizing, Spacing,
};
use crate::math::json::Part;
use crate::paint::Paint;
use crate::{keyword, object};

/// The version of the document format this build reads.
pub const FORMAT_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Small value types
// ---------------------------------------------------------------------------

/// A font weight from 100 (thin) to 900 (black).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Weight(pub u16);

impl Weight {
    /// Regular.
    pub const REGULAR: Self = Self(400);
    /// Bold.
    pub const BOLD: Self = Self(700);
}

const WEIGHTS: &[(&str, u16)] = &[
    ("thin", 100),
    ("extralight", 200),
    ("light", 300),
    ("regular", 400),
    ("normal", 400),
    ("medium", 500),
    ("semibold", 600),
    ("bold", 700),
    ("extrabold", 800),
    ("black", 900),
];

impl Decode for Weight {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Number(n) => match n.as_u64() {
                Some(w @ 1..=1000) => Some(Self(w as u16)),
                _ => {
                    cx.error("a font weight is a number from 1 to 1000", None);
                    None
                }
            },
            Value::String(s) => {
                let lower = s.to_ascii_lowercase().replace(['-', '_', ' '], "");
                if let Some((_, w)) = WEIGHTS.iter().find(|(n, _)| *n == lower) {
                    return Some(Self(*w));
                }
                let names: Vec<&str> = WEIGHTS.iter().map(|(n, _)| *n).collect();
                cx.error(
                    format!("\"{s}\" is not a font weight"),
                    suggest(&lower, &names),
                );
                None
            }
            _ => {
                cx.expected("a font weight", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        json!({
            "description": "A font weight: a number from 100 to 900, or thin, extralight, light, regular, medium, semibold, bold, extrabold, black.",
            "anyOf": [{ "type": "integer", "minimum": 1, "maximum": 1000 }, { "type": "string" }]
        })
    }
}

/// A fill that may be set, left alone or switched off.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Fill {
    /// Not said: the default applies.
    #[default]
    Unset,
    /// No fill.
    None,
    /// This paint.
    Paint(Paint),
}

impl Fill {
    /// The paint, if there is one, falling back to `default` when unset.
    pub fn resolve(&self, default: Option<Paint>) -> Option<Paint> {
        match self {
            Self::Unset => default,
            Self::None => None,
            Self::Paint(p) => Some(p.clone()),
        }
    }
}

impl Decode for Fill {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null | Value::Bool(false) => Some(Self::None),
            Value::String(s) if s == "none" => Some(Self::None),
            _ => Paint::decode(v, cx).map(Self::Paint),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "anyOf": [Paint::schema(defs), { "type": "null" }, { "const": "none" }] })
    }
}

/// A dash pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct Dash {
    /// Lengths of dashes and gaps in turn; `None` is a dot, as long as the
    /// line is thick.
    pub array: Vec<Option<Length>>,
    /// Where in the pattern the line starts.
    pub phase: Length,
}

/// The names of dash patterns.
const DASHES: &[&str] = &[
    "solid",
    "dotted",
    "densely-dotted",
    "loosely-dotted",
    "dashed",
    "densely-dashed",
    "loosely-dashed",
    "dash-dotted",
    "densely-dash-dotted",
    "loosely-dash-dotted",
];

impl Decode for Dash {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        const DOT: Option<f64> = None;
        let of = |p: f64| Some(p);
        match v {
            Value::String(s) => {
                let pattern: Vec<Option<f64>> = match s.as_str() {
                    "solid" => vec![],
                    "dotted" => vec![DOT, of(2.0)],
                    "densely-dotted" => vec![DOT, of(1.0)],
                    "loosely-dotted" => vec![DOT, of(4.0)],
                    "dashed" => vec![of(3.0), of(3.0)],
                    "densely-dashed" => vec![of(3.0), of(2.0)],
                    "loosely-dashed" => vec![of(3.0), of(6.0)],
                    "dash-dotted" => vec![of(3.0), of(2.0), DOT, of(2.0)],
                    "densely-dash-dotted" => vec![of(3.0), of(1.0), DOT, of(1.0)],
                    "loosely-dash-dotted" => vec![of(3.0), of(4.0), DOT, of(4.0)],
                    _ => {
                        cx.error(format!("\"{s}\" is not a dash pattern"), suggest(s, DASHES));
                        return None;
                    }
                };
                let pattern = pattern.into_iter();
                Some(Self {
                    array: pattern.map(|p| p.map(Length::pt)).collect(),
                    phase: Length::ZERO,
                })
            }
            Value::Array(items) => {
                if items.len() > 16 {
                    cx.error("a dash pattern has at most 16 entries", None);
                    return None;
                }
                let mut array = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    if item.as_str() == Some("dot") {
                        array.push(None);
                        continue;
                    }
                    let l = cx.index(i, |cx| Length::decode(item, cx))?;
                    if l.abs < 0.0 || l.em < 0.0 {
                        cx.error("the lengths of a dash pattern cannot be negative", None);
                        return None;
                    }
                    array.push(Some(l));
                }
                Some(Self {
                    array,
                    phase: Length::ZERO,
                })
            }
            Value::Object(m) if m.get("array").is_some_and(|a| !a.is_object()) => {
                let parts: DashParts = decode_map(m, cx);
                parts.array.map(|dash| Self {
                    phase: parts.phase,
                    ..dash
                })
            }
            _ => {
                cx.expected("a dash pattern", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let length = Length::schema(defs);
        let array = json!({ "type": "array", "maxItems": 16, "items": { "anyOf": [{ "const": "dot" }, length] } });
        let phase = Length::schema(defs);
        json!({
            "description": "A dash pattern: a name, an array of dash and gap lengths (\"dot\" is as long as the line is thick), or an object with such an array and the phase, the point of the pattern where the line starts.",
            "anyOf": [
                { "enum": DASHES },
                array,
                { "type": "object", "properties": { "array": { "anyOf": [{ "enum": DASHES }, array] }, "phase": phase },
                  "required": ["array"], "additionalProperties": false }
            ]
        })
    }
}

object! {
    /// A dash pattern and where it starts.
    pub struct DashParts {
        /// The pattern.
        pub array: Option<Dash>,
        /// The point of the pattern where the line starts.
        pub phase: Length,
    }
}

object! {
    /// The parts of a stroke. Parts left out keep their default.
    pub struct StrokeParts {
        /// The colour, gradient or pattern of the line.
        pub paint: Option<Paint>,
        /// The width of the line.
        pub thickness: Option<Length>,
        /// The dash pattern.
        pub dash: Option<Dash>,
        /// The shape of line ends.
        pub cap: Option<LineCap>,
        /// The shape of corners.
        pub join: Option<LineJoin>,
        /// The limit for sharp corners.
        pub miter_limit: Option<f64>,
    }
}

/// A stroke that may be set, left alone or switched off.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum StrokeSpec {
    /// Not said: the default applies.
    #[default]
    Unset,
    /// No line.
    None,
    /// A line with these parts.
    Line(StrokeParts),
}

impl StrokeSpec {
    /// The finished stroke at a font size. `default` is used when nothing was
    /// said; parts left out are taken from a 1pt black line.
    pub fn resolve(
        &self,
        font_size: f64,
        default: Option<crate::geom::Stroke>,
    ) -> Option<crate::geom::Stroke> {
        match self {
            Self::Unset => default,
            Self::None => None,
            Self::Line(p) => {
                let base = default.unwrap_or_default();
                let thickness = p
                    .thickness
                    .map_or(base.thickness, |t| t.at(font_size).max(0.0));
                let dash = match &p.dash {
                    Some(d) if !d.array.is_empty() => Some((
                        d.array
                            .iter()
                            .map(|l| l.map_or(thickness, |l| l.at(font_size)))
                            .collect(),
                        d.phase.at(font_size),
                    )),
                    Some(_) => None,
                    None => base.dash,
                };
                Some(crate::geom::Stroke {
                    paint: p.paint.clone().unwrap_or(base.paint),
                    thickness,
                    cap: p.cap.unwrap_or(base.cap),
                    join: p.join.unwrap_or(base.join),
                    dash,
                    miter_limit: p.miter_limit.unwrap_or(base.miter_limit).clamp(1.0, 100.0),
                })
            }
        }
    }

    /// Whether nothing was said.
    pub fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

impl Decode for StrokeSpec {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null | Value::Bool(false) => Some(Self::None),
            Value::Bool(true) => Some(Self::Line(StrokeParts::default())),
            Value::Number(_) => Length::decode(v, cx).map(|t| {
                Self::Line(StrokeParts {
                    thickness: Some(t),
                    ..Default::default()
                })
            }),
            Value::String(s) if s == "none" => Some(Self::None),
            Value::String(s) => {
                // "0.5pt", "#ccc", or both joined: "0.5pt + #ccc" / "0.5pt #ccc".
                let mut parts = StrokeParts::default();
                for word in split_stroke_words(s) {
                    let first = word.chars().next().unwrap_or(' ');
                    if first.is_ascii_digit() || first == '.' {
                        parts.thickness =
                            Some(Length::decode(&Value::String(word.to_owned()), cx)?);
                    } else if let Some(d) = DASHES.iter().find(|d| **d == word) {
                        parts.dash = Dash::decode(&Value::String((*d).to_owned()), cx);
                    } else {
                        parts.paint =
                            Some(Color::decode(&Value::String(word.to_owned()), cx)?.into());
                    }
                }
                Some(Self::Line(parts))
            }
            Value::Object(_) => StrokeParts::decode(v, cx).map(Self::Line),
            Value::Array(_) => {
                cx.expected("a stroke", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({
            "description": "A line: null or \"none\" for no line, a thickness such as \"0.5pt\", a colour, both as in \"0.5pt + #999\" (optionally with dashed or dotted), or an object with paint, thickness, dash, cap, join.",
            "anyOf": [{ "type": "string" }, { "type": "number" }, { "type": "null" }, { "type": "boolean" }, StrokeParts::schema(defs)]
        })
    }
}

/// Splits a stroke string into words, keeping function calls such as
/// `rgb(1, 2, 3)` together.
fn split_stroke_words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
    for (i, c) in s.char_indices() {
        match c {
            '(' => {
                depth += 1;
                start.get_or_insert(i);
            }
            ')' => depth = depth.saturating_sub(1),
            ' ' | '+' if depth == 0 => {
                if let Some(st) = start.take() {
                    out.push(&s[st..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

keyword! {
    /// How line breaks are chosen.
    pub enum Linebreaks {
        Auto = "auto",
        Simple = "simple",
        Optimized = "optimized",
    }
}

keyword! {
    /// Which figures a font should use.
    pub enum NumberType { Auto = "auto", Lining = "lining", OldStyle = "old-style" }
}

keyword! {
    /// How wide figures are.
    pub enum NumberWidth { Auto = "auto", Proportional = "proportional", Tabular = "tabular" }
}

keyword! {
    /// A change of letter case.
    pub enum Case { None = "none", Upper = "upper", Lower = "lower" }
}

keyword! {
    /// Where the top of a line of text is measured from.
    pub enum TopEdge {
        CapHeight = "cap-height",
        Ascender = "ascender",
        XHeight = "x-height",
        Baseline = "baseline",
    }
}

/// Whether straight quotes are replaced by typographic ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmartQuotes {
    /// Quotes stay as they are written.
    Off,
    /// The usual quotes of the language.
    #[default]
    On,
    /// The second convention of the language, where it has one.
    Alternative,
}

impl Decode for SmartQuotes {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Bool(true) => Some(Self::On),
            Value::Bool(false) => Some(Self::Off),
            Value::String(s) if s == "alternative" => Some(Self::Alternative),
            _ => {
                cx.expected("true, false or \"alternative\"", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({ "anyOf": [{ "type": "boolean" }, { "const": "alternative" }] })
    }
}

keyword! {
    /// Where the bottom of a line of text is measured to.
    pub enum BottomEdge { Baseline = "baseline", Descender = "descender" }
}

object! {
    /// A line along the text. Parts left out follow the font.
    pub struct LineParts {
        /// The line itself. By default it has the colour of the text and the thickness the font asks for.
        pub stroke: StrokeSpec,
        /// How far below the baseline the line runs; negative is above.
        pub offset: Option<Length>,
        /// How far the line goes beyond the text on both sides.
        pub extent: Length,
        /// Whether the line leaves gaps where letters cross it. By default lines under and over the text do.
        pub evade: Option<bool>,
        /// Whether the line lies behind the text.
        pub background: bool,
    }
}

/// A line along the text: on, off, or described.
#[derive(Debug, Clone, PartialEq)]
pub enum TextLine {
    /// No line.
    Off,
    /// A line with these parts.
    On(std::sync::Arc<LineParts>),
}

impl TextLine {
    /// The parts of the line, if there is one.
    pub fn parts(&self) -> Option<std::sync::Arc<LineParts>> {
        match self {
            Self::Off => None,
            Self::On(p) => Some(p.clone()),
        }
    }
}

impl Decode for TextLine {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null | Value::Bool(false) => Some(Self::Off),
            Value::Bool(true) => Some(Self::On(std::sync::Arc::default())),
            Value::Object(_) => LineParts::decode(v, cx).map(|p| Self::On(p.into())),
            _ => {
                cx.expected(
                    "true, false or an object with stroke, offset, extent, evade and background",
                    v,
                );
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "anyOf": [{ "type": "boolean" }, { "type": "null" }, LineParts::schema(defs)] })
    }
}

object! {
    /// A background behind the text. Parts left out keep their default.
    pub struct HighlightParts {
        /// The colour. Yellow by default.
        pub fill: Fill,
        /// A line around it.
        pub stroke: StrokeSpec,
        /// Rounded corners.
        pub radius: Length,
        /// How far it goes beyond the text on both sides.
        pub extent: Length,
        /// Where its top is measured from.
        pub top_edge: TopEdge = TopEdge::Ascender,
        /// Where its bottom is measured to.
        pub bottom_edge: BottomEdge = BottomEdge::Descender,
    }
}

/// A background behind the text.
#[derive(Debug, Clone, PartialEq)]
pub enum Highlight {
    /// No background.
    Off,
    /// A background with these parts.
    On(std::sync::Arc<HighlightParts>),
}

impl Highlight {
    /// The yellow of a marker pen.
    pub fn marker() -> Self {
        Self::On(std::sync::Arc::default())
    }
}

impl Decode for Highlight {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Bool(true) => return Some(Self::marker()),
            Value::Object(m) if !Paint::is_meant(m) => {
                return HighlightParts::decode(v, cx).map(|p| Self::On(p.into()));
            }
            _ => {}
        }
        Fill::decode(v, cx).map(|fill| match fill {
            Fill::None => Self::Off,
            fill => Self::On(std::sync::Arc::new(HighlightParts {
                fill,
                ..Default::default()
            })),
        })
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "anyOf": [{ "type": "boolean" }, Fill::schema(defs), HighlightParts::schema(defs)] })
    }
}

/// Values by the names fonts use for their features and axes, which have four
/// characters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tagged<T>(pub BTreeMap<String, T>);

impl<T: Decode> Decode for Tagged<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let map = BTreeMap::<String, T>::decode(v, cx)?;
        for tag in map.keys() {
            if tag.len() != 4 || !tag.bytes().all(|b| (0x20..0x7f).contains(&b)) {
                let shown: String = tag.chars().take(20).collect();
                cx.error(
                    format!("\"{shown}\" is no name of a font feature or axis: these have four characters"),
                    None,
                );
                return None;
            }
        }
        Some(Self(map))
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({
            "type": "object",
            "maxProperties": crate::decode::MAX_ENTRIES,
            "propertyNames": { "pattern": "^[ -~]{4}$" },
            "additionalProperties": T::schema(defs)
        })
    }
}

/// The width of letters as a share of the usual one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontWidth(pub f64);

impl Decode for FontWidth {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let share = Share::decode(v, cx)?.0;
        if !(0.5..=2.0).contains(&share) {
            cx.error("letters are from 50% to 200% wide", None);
            return None;
        }
        Some(Self(share))
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "description": "A percentage from 50% to 200%.", "anyOf": [{ "type": "string" }, { "type": "number", "minimum": 0.5, "maximum": 2 }] })
    }
}

/// Something whose parts have to fit each other.
pub trait Check {
    /// Records what is wrong.
    fn check(&self, cx: &mut Cx);
}

/// A value that was checked as a whole.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Checked<T>(pub T);

impl<T: Decode + Check> Decode for Checked<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let x = T::decode(v, cx)?;
        x.check(cx);
        Some(Self(x))
    }

    fn schema(defs: &mut Defs) -> Value {
        T::schema(defs)
    }
}

/// A share written as a percentage, or as a number where 1 is the whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Share(pub f64);

impl Decode for Share {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let share = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(_) => {
                let r = Rel::decode(v, cx)?;
                r.length.is_zero().then_some(r.ratio)
            }
            _ => None,
        };
        match share {
            Some(r) if r.is_finite() && r >= 0.0 => Some(Self(r)),
            _ => {
                cx.expected("a percentage such as \"80%\"", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "description": "A percentage such as \"80%\".", "anyOf": [{ "type": "string" }, { "type": "number", "minimum": 0 }] })
    }
}

object! {
    /// How hard breaking lines and pages tries to avoid what looks bad.
    /// 100% is the usual effort, 0% does not care.
    pub struct Costs {
        /// Hyphenated words.
        pub hyphenation: Option<Share>,
        /// A single word in the last line of a paragraph.
        pub runt: Option<Share>,
        /// The last line of a paragraph alone on a new page. Anything above 0% avoids it.
        pub widow: Option<Share>,
        /// The first line of a paragraph alone at the end of a page. Anything above 0% avoids it.
        pub orphan: Option<Share>,
    }
}

object! {
    /// The least and the most something may become.
    pub struct SpacingLimits {
        /// The least, as a part of the natural space.
        pub min: Option<Share>,
        /// The most, as a part of the natural space.
        pub max: Option<Share>,
    }
}

object! {
    /// The least and the most that is added between letters.
    pub struct TrackingLimits {
        /// The least; negative moves the letters together.
        pub min: Option<Length>,
        /// The most.
        pub max: Option<Length>,
    }
}

object! {
    /// How far justified lines may change the space between words and letters.
    pub struct JustificationLimits {
        /// The space between words: 66.67% to 150% by default.
        pub spacing: SpacingLimits,
        /// What is added between letters: nothing by default.
        pub tracking: TrackingLimits,
    }
}

impl Check for JustificationLimits {
    fn check(&self, cx: &mut Cx) {
        let spacing =
            matches!((self.spacing.min, self.spacing.max), (Some(a), Some(b)) if a.0 > b.0);
        let tracking = matches!((self.tracking.min, self.tracking.max), (Some(a), Some(b))
            if a.abs >= b.abs && a.em >= b.em && a != b);
        for (wrong, key) in [(spacing, "spacing"), (tracking, "tracking")] {
            if wrong {
                cx.key(key, |cx| cx.error("\"min\" is more than \"max\"", None));
            }
        }
    }
}

impl Check for LineNumbers {
    fn check(&self, cx: &mut Cx) {
        if self.every == 0 {
            cx.key("every", |cx| {
                cx.error("the least is 1, for every line", None)
            });
        }
        if self.side == Some(crate::geom::HAlign::Center) {
            cx.key("side", |cx| {
                cx.error(
                    "the numbers stand on one side of the text, not in its middle",
                    None,
                );
            });
        }
    }
}

keyword! {
    /// From where the lines are counted.
    pub enum LineCount { Document = "document", Page = "page" }
}

object! {
    /// Numbers beside the lines of text.
    pub struct LineNumbers {
        /// How the number looks, such as "1" or "a)".
        pub pattern: String = "1".into(),
        /// From where the lines are counted.
        pub count: LineCount,
        /// Only every so many lines show their number.
        pub every: u32 = 1,
        /// The space between the number and the text. By default it depends on the margin.
        pub distance: Option<Length>,
        /// The side the numbers stand on. By default the start side, and the end side of the last of several columns.
        pub side: Option<crate::geom::HAlign>,
        /// How the numbers are aligned among themselves. By default towards the text.
        pub align: Option<crate::geom::HAlign>,
        /// How the numbers look.
        pub style: StyleProps,
    }
}

/// Numbers beside the lines: off, a pattern, or described.
#[derive(Debug, Clone, PartialEq)]
pub enum LineNumbering {
    /// No numbers.
    Off,
    /// Numbers of this kind.
    On(std::sync::Arc<LineNumbers>),
}

impl Decode for LineNumbering {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null | Value::Bool(false) => Some(Self::Off),
            Value::Bool(true) => Some(Self::On(std::sync::Arc::default())),
            Value::String(pattern) => Some(Self::On(std::sync::Arc::new(LineNumbers {
                pattern: pattern.clone(),
                ..Default::default()
            }))),
            Value::Object(_) => cx
                .nested(|cx| Checked::<LineNumbers>::decode(v, cx))
                .map(|n| Self::On(n.0.into())),
            _ => {
                cx.expected("true, false, a pattern or an object", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let numbers = LineNumbers::schema(defs);
        defs.refine("LineNumbers", "every", json!({ "minimum": 1 }));
        defs.refine(
            "LineNumbers",
            "side",
            json!({ "not": { "const": "center" } }),
        );
        json!({ "anyOf": [{ "type": "boolean" }, { "type": "null" }, { "type": "string" }, numbers] })
    }
}

object! {
    /// Properties of text and paragraphs. They are inherited: set on an
    /// element they apply to everything inside it.
    pub struct StyleProps {
        /// The font family, or a list of families tried in order.
        pub font: Option<OneOrMany<String>>,
        /// The font size. An em value is relative to the surrounding size.
        pub size: Option<Length>,
        /// The font weight.
        pub weight: Option<Weight>,
        /// Whether the text is italic.
        pub italic: Option<bool>,
        /// How wide the letters are, from 50% (narrow) to 200% (wide), for families that have several widths.
        pub font_width: Option<FontWidth>,
        /// The axes of a variable font, for example {"GRAD": 50}. Weight, width, slant and optical size are set by themselves.
        pub variations: Option<Tagged<f64>>,
        /// The text colour.
        pub color: Option<Paint>,
        /// An outline around the letters.
        pub text_stroke: Option<StrokeSpec>,
        /// Extra space between characters.
        pub tracking: Option<Length>,
        /// The width of the space between words, relative to the font's own.
        pub word_spacing: Option<Rel>,
        /// The language as a code such as "en" or "de". It selects hyphenation and quotes.
        pub lang: Option<String>,
        /// The region as a code such as "CH".
        pub region: Option<String>,
        /// Whether words may be hyphenated. By default they are in justified text.
        pub hyphenate: Option<bool>,
        /// Whether lines are stretched to the full width.
        pub justify: Option<bool>,
        /// The alignment of text and of blocks in their container.
        pub align: Option<Align>,
        /// The space between lines of a paragraph.
        pub leading: Option<Length>,
        /// The space between paragraphs.
        pub par_spacing: Option<Length>,
        /// The indent of the first line of a paragraph.
        pub first_line_indent: Option<Length>,
        /// The indent of all lines but the first.
        pub hanging_indent: Option<Length>,
        /// How line breaks are chosen. By default optimised in justified text.
        pub linebreaks: Option<Linebreaks>,
        /// What breaking lines and pages tries to avoid.
        pub costs: Option<Costs>,
        /// How far justified lines may change the space between words and letters.
        pub justification_limits: Option<Checked<JustificationLimits>>,
        /// Numbers beside the lines: true, a pattern such as "1", or an object.
        pub line_numbers: Option<LineNumbering>,
        /// Whether a little space is set between Chinese or Japanese signs and Latin letters.
        pub cjk_latin_spacing: Option<bool>,
        /// Whether pairs of letters are kerned.
        pub kerning: Option<bool>,
        /// Whether standard ligatures are used.
        pub ligatures: Option<bool>,
        /// OpenType features by tag, for example {"ss01": 1, "frac": 1}.
        pub features: Option<Tagged<u32>>,
        /// Lining or old-style figures.
        pub number_type: Option<NumberType>,
        /// Proportional or tabular figures.
        pub number_width: Option<NumberWidth>,
        /// Whether lowercase letters are set as small capitals.
        pub smallcaps: Option<bool>,
        /// A change of letter case.
        pub case: Option<Case>,
        /// A line under the text.
        pub underline: Option<TextLine>,
        /// A line through the text.
        pub strike: Option<TextLine>,
        /// A line over the text.
        pub overline: Option<TextLine>,
        /// A background behind the text: a colour, or an object with fill, stroke, radius, extent, top_edge and bottom_edge.
        pub highlight: Option<Highlight>,
        /// How far the text is moved up from its baseline.
        pub baseline_shift: Option<Length>,
        /// The base direction of text.
        pub dir: Option<Dir>,
        /// Where the top of a line is measured from.
        pub top_edge: Option<TopEdge>,
        /// Where the bottom of a line is measured to.
        pub bottom_edge: Option<BottomEdge>,
        /// Whether punctuation at the end of a line hangs into the margin.
        pub overhang: Option<bool>,
        /// Whether straight quotes become the quotes of the language. `"alternative"` chooses the second convention of a language, such as guillemets in German.
        pub smart_quotes: Option<SmartQuotes>,
    }
}

impl Blank for StyleProps {
    fn blank() -> &'static Self {
        static NOTHING: std::sync::OnceLock<StyleProps> = std::sync::OnceLock::new();
        NOTHING.get_or_init(Self::default)
    }
}

impl Blank for Sides<StrokeSpec> {
    fn blank() -> &'static Self {
        static NOTHING: std::sync::OnceLock<Sides<StrokeSpec>> = std::sync::OnceLock::new();
        NOTHING.get_or_init(Self::default)
    }
}

impl StyleProps {
    /// Whether no property is set.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

/// A sequence of blocks: paragraphs, tables, figures and so on.
///
/// In JSON: a string (one paragraph), an element object, or an array. In an
/// array every entry is one block; a string is a paragraph, and a nested
/// array is one paragraph made of several runs of text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Content(pub Vec<Node>);

/// A run of text within a paragraph.
///
/// In JSON: a string, an element object such as `{"type": "strong", ...}`, or
/// an array of these.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Inline(pub Vec<Node>);

fn decode_inline_into(v: &Value, cx: &mut Cx, out: &mut Vec<Node>) {
    match v {
        Value::String(s) => {
            crate::markdown::look(s, cx);
            out.push(Node::Text(s.clone()));
        }
        Value::Number(n) => out.push(Node::Text(n.to_string())),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                cx.index(i, |cx| decode_inline_into(item, cx, out));
            }
        }
        Value::Object(_) => {
            if let Some(n) = Node::decode(v, cx) {
                out.push(n);
            }
        }
        Value::Null => {}
        Value::Bool(_) => cx.expected("text", v),
    }
}

impl Decode for Inline {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let mut out = Vec::new();
        // Levels are counted where elements are decoded, once each.
        decode_inline_into(v, cx, &mut out);
        Some(Self(out))
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("Inline", |defs| {
            let node = Node::schema(defs);
            json!({
                "description": "Text within a paragraph: a string, an element, or an array of these.",
                "anyOf": [
                    { "type": "string" },
                    { "type": "number" },
                    node,
                    { "type": "array", "items": { "$ref": "#/$defs/Inline" } }
                ]
            })
        })
    }
}

fn decode_block(v: &Value, cx: &mut Cx) -> Option<Node> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Array(_) => {
            let text = Inline::decode(v, cx)?;
            Some(Node::Par(Box::new(Par {
                text,
                ..Default::default()
            })))
        }
        Value::Object(_) => Node::decode(v, cx),
        _ => {
            cx.expected("an element", v);
            None
        }
    }
}

impl Decode for Content {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null => Some(Self(Vec::new())),
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    if let Some(n) = cx.index(i, |cx| decode_block(item, cx)) {
                        out.push(n);
                    }
                }
                Some(Self(out))
            }
            _ => decode_block(v, cx).map(|n| Self(vec![n])),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("Content", |defs| {
            let node = Node::schema(defs);
            let inline = Inline::schema(defs);
            json!({
                "description": "Blocks: a string (one paragraph), an element, or an array in which every entry is one block. Inside the array a string is a paragraph and a nested array is one paragraph made of several runs.",
                "anyOf": [
                    { "type": "string" },
                    node,
                    { "type": "array", "items": { "anyOf": [{ "type": "string" }, node, inline] } },
                    { "type": "null" }
                ]
            })
        })
    }
}

object! {
    /// A paragraph of text.
    pub struct Par {
        /// The text.
        pub text: Inline,
        /// The space above, in place of the paragraph spacing.
        pub above: Option<Length>,
        /// The space below, in place of the paragraph spacing.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// The title of the document, as shown on the page.
    pub struct Title {
        /// The text. By default the title in info.
        pub text: Option<Inline>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Program code or other text in which every space and line counts. It stands as a block of its own, or in a line of text if it is among other text.
    pub struct Code {
        /// The code.
        pub text: String,
        /// The language, for colours: "rust", "python", "json", "sql", "html" and others. Without it all has one colour.
        pub language: Option<String>,
        /// Whether lines are numbered. Only in a block.
        pub line_numbers: bool,
        /// The number of the first line.
        pub first_line: u32 = 1,
        /// Numbers of lines to mark with a background. Only in a block.
        pub marked_lines: Vec<u32>,
        /// The background of marked lines, a light yellow by default.
        pub marked_fill: Option<Paint>,
        /// Up to which column a tab reaches: a multiple of this number.
        pub tab: u32 = 2,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
    required(text)
}

object! {
    /// A section heading.
    pub struct Heading {
        /// The text of the heading.
        pub text: Inline,
        /// The level, 1 for the top.
        pub level: u8 = 1,
        /// How headings are numbered, for example "1.1" or "1.a)". No numbers by default.
        pub numbering: Option<String>,
        /// Whether the heading appears in the table of contents.
        pub outlined: bool = true,
        /// Whether the heading appears in the bookmarks of the PDF.
        pub bookmarked: bool = true,
        /// A name by which the heading can be referenced.
        pub label: Option<String>,
        /// The space above the heading.
        pub above: Option<Length>,
        /// The space below the heading.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
}

/// The kinds of styled runs that have their own element name.
pub const SPAN_KINDS: &[&str] = &[
    "span",
    "strong",
    "emph",
    "underline",
    "strike",
    "overline",
    "highlight",
    "sub",
    "super",
    "smallcaps",
    "upper",
    "lower",
];

object! {
    /// A run of text with its own style. The element names strong, emph,
    /// underline, strike, overline, highlight, sub, super, smallcaps, upper
    /// and lower are spans with a preset style.
    pub struct Span {
        /// The text.
        pub text: Inline,
        /// Set by the element name.
        pub kind: String,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// A link to a web address or to a labelled element.
    pub struct Link {
        /// The target: a URL, or the label of an element in the document.
        pub to: String,
        /// The text shown. The target itself by default.
        pub text: Inline,
    }
    flatten(style: Lean<StyleProps>)
    required(to)
}

object! {
    /// A forced line break.
    pub struct Linebreak {
        /// Whether the line before the break is justified.
        pub justify: bool,
    }
}

object! {
    /// Vertical space between blocks, or horizontal space within a line.
    pub struct Space {
        /// The amount. A fraction such as "1fr" takes a share of the space left.
        pub amount: Spacing,
        /// Weak space disappears at the start and end of a page and next to larger space.
        pub weak: bool,
    }
}

keyword! {
    /// Which page a page break continues on.
    pub enum Parity { Any = "any", Odd = "odd", Even = "even" }
}

object! {
    /// A page break.
    pub struct Pagebreak {
        /// A weak break does nothing on a page that is still empty.
        pub weak: bool,
        /// Continue on an odd or an even page, inserting an empty page if needed.
        pub to: Parity,
        /// What changes about the page setup from here on. What is not named stays; null takes a header or the like away.
        pub page: Option<Box<PageChange>>,
        /// The number the next page gets; the pages after it count on.
        pub number: Option<u32>,
    }
}

/// Properties of the page setup that change within a document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageChange {
    /// The new values.
    pub setup: PageSetup,
    /// Which of them were given.
    pub given: Vec<String>,
}

impl PageChange {
    /// Whether a property was given.
    pub fn has(&self, name: &str) -> bool {
        self.given.iter().any(|g| g == name)
    }
}

impl Decode for PageChange {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let setup = PageSetup::decode(v, cx)?;
        let mut known = Vec::new();
        PageSetup::field_names(&mut known);
        let given = v
            .as_object()?
            .keys()
            .map(|k| k.replace('-', "_"))
            .filter(|k| known.contains(&k.as_str()))
            .collect();
        Some(Self { setup, given })
    }

    fn schema(defs: &mut Defs) -> Value {
        PageSetup::schema(defs)
    }
}

object! {
    /// A column break.
    pub struct Colbreak {
        /// A weak break does nothing in a column that is still empty.
        pub weak: bool,
    }
}

object! {
    /// A container for blocks, with an optional size, background, border and padding.
    pub struct Block {
        /// What is inside.
        pub content: Content,
        /// The width. By default the available width.
        pub width: Sizing,
        /// The height. By default as high as the content.
        pub height: Sizing,
        /// The background.
        pub fill: Fill,
        /// The border: one line, or one per side.
        pub stroke: Sides<StrokeSpec>,
        /// How round the corners are.
        pub radius: Corners<Rel>,
        /// The space between border and content.
        pub inset: Sides<Rel>,
        /// How far background and border reach beyond the block.
        pub outset: Sides<Rel>,
        /// Whether the block may continue on the next page.
        pub breakable: bool = true,
        /// Whether content is cut off at the block's edge.
        pub clip: bool,
        /// Whether the block stays on the same page as what follows.
        pub sticky: bool,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
        /// The space between the blocks inside.
        pub spacing: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// A container within a line of text.
    pub struct InlineBox {
        /// What is inside.
        pub content: Content,
        /// The width. By default as wide as the content.
        pub width: Sizing,
        /// The height. By default as high as the content.
        pub height: Sizing,
        /// How far the box is moved up from the baseline.
        pub baseline: Rel,
        /// The background.
        pub fill: Fill,
        /// The border.
        pub stroke: Sides<StrokeSpec>,
        /// How round the corners are.
        pub radius: Corners<Rel>,
        /// The space between border and content.
        pub inset: Sides<Rel>,
        /// How far background and border reach beyond the box.
        pub outset: Sides<Rel>,
        /// Whether content is cut off at the box's edge.
        pub clip: bool,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Items one after another, down or across.
    pub struct Stack {
        /// The items. A length or fraction between items is extra space.
        pub items: Vec<StackItem>,
        /// The direction: ttb (down), btt, ltr or rtl.
        pub dir: Dir = Dir::Ttb,
        /// The space between items. By default text stands as far from its neighbours as lines do, or "1em" side by side; shapes and pictures touch.
        pub spacing: Option<Spacing>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

/// An entry of a stack: content, or space.
#[derive(Debug, Clone, PartialEq)]
pub enum StackItem {
    /// Content.
    Content(Content),
    /// Space.
    Space(Spacing),
}

impl Decode for StackItem {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        if let Value::Object(m) = v
            && m.get("type").and_then(Value::as_str) == Some("space")
        {
            return Some(Self::Space(decode_map::<Space>(m, cx).amount));
        }
        Content::decode(v, cx).map(Self::Content)
    }

    fn schema(defs: &mut Defs) -> Value {
        Content::schema(defs)
    }
}

/// The columns of a table or grid: a count, or the size of each column.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tracks(pub Vec<Sizing>);

/// The most columns or rows a single track list may declare.
pub const MAX_TRACKS: usize = 1000;

impl Decode for Tracks {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Number(_) => {
                let n = usize::decode(v, cx)?;
                if n == 0 || n > MAX_TRACKS {
                    cx.error(format!("the count must be from 1 to {MAX_TRACKS}"), None);
                    return None;
                }
                Some(Self(vec![Sizing::Auto; n]))
            }
            Value::Array(items) => {
                if items.len() > MAX_TRACKS {
                    cx.error(format!("at most {MAX_TRACKS} tracks are allowed"), None);
                    return None;
                }
                Vec::<Sizing>::decode(v, cx).map(Self)
            }
            _ => Sizing::decode(v, cx).map(|s| Self(vec![s])),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let size = Sizing::schema(defs);
        json!({
            "description": "Columns or rows: a count, or an array with the size of each: \"auto\", a length, or a share such as \"1fr\".",
            "anyOf": [{ "type": "integer", "minimum": 1 }, { "type": "array", "items": size }, size]
        })
    }
}

object! {
    /// A cell of a table or grid with its own settings. A cell without
    /// settings is written as its content alone.
    pub struct Cell {
        /// What is inside.
        pub content: Content,
        /// How many columns the cell covers.
        pub colspan: usize = 1,
        /// How many rows the cell covers.
        pub rowspan: usize = 1,
        /// The background.
        pub fill: Fill,
        /// The lines around the cell.
        pub stroke: Lean<Sides<StrokeSpec>>,
        /// The space between the cell's edge and its content.
        pub inset: Option<Sides<Rel>>,
        /// Whether the cell may continue on the next page.
        pub breakable: Option<bool>,
        /// The column the cell starts in, counted from 1. By default the next one that is free.
        pub column: Option<usize>,
        /// What the cell is a heading of, for those who have the table read out. By default header rows name columns, and header-columns name rows.
        pub heads: Option<Heads>,
    }
    flatten(style: Lean<StyleProps>, given: PadGiven)
}

keyword! {
    /// What a cell of a table is a heading of.
    pub enum Heads {
        None = "none",
        Column = "column",
        Row = "row",
        Both = "both",
    }
}

/// A cell: content alone, or `{"type": "cell", ...}` with settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CellSpec(pub Cell);

impl Decode for CellSpec {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        if let Value::Object(m) = v
            && m.get("type").and_then(Value::as_str) == Some("cell")
        {
            let merged = merge_styles("cell", m, cx);
            let m = merged.as_ref().unwrap_or(m);
            let mut cell = decode_map::<Cell>(m, cx);
            cell.given = PadGiven::of(m);
            if cell.colspan == 0 || cell.rowspan == 0 {
                cx.error("colspan and rowspan must be at least 1", None);
                return None;
            }
            if cell.column == Some(0) {
                cx.key("column", |cx| cx.error("columns are counted from 1", None));
                return None;
            }
            return Some(Self(cell));
        }
        Content::decode(v, cx).map(|content| {
            Self(Cell {
                content,
                ..Default::default()
            })
        })
    }

    fn schema(defs: &mut Defs) -> Value {
        let content = Content::schema(defs);
        let cell = Cell::schema(defs);
        for key in ["column", "colspan", "rowspan"] {
            defs.refine("Cell", key, json!({ "minimum": 1 }));
        }
        json!({ "anyOf": [content, cell] })
    }
}

object! {
    /// A row of a table with its own settings. A row without settings is
    /// written as the array of its cells.
    pub struct Row {
        /// The cells.
        pub cells: Vec<CellSpec>,
        /// Makes the row a heading of the rows after it, at this level from 1. It is repeated on further pages until a heading of the same or a lower level takes its place.
        pub header: Option<usize>,
        /// The height of the row. By default that of its content.
        pub height: Sizing,
        /// The background of its cells.
        pub fill: Fill,
    }
    flatten(style: Lean<StyleProps>)
}

/// A row: an array of cells, or `{"type": "row", ...}` with settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowSpec(pub Row);

impl Decode for RowSpec {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(m) = v else {
            return Vec::decode(v, cx).map(|cells| {
                Self(Row {
                    cells,
                    ..Default::default()
                })
            });
        };
        if m.get("type").and_then(Value::as_str) != Some("row") {
            cx.error(
                "expected a row: an array of cells, or an object with the type \"row\"",
                Some(
                    "write [\"a\", \"b\"] or {\"type\": \"row\", \"cells\": [\"a\", \"b\"]}".into(),
                ),
            );
            return None;
        }
        let merged = merge_styles("row", m, cx);
        let row = decode_map::<Row>(merged.as_ref().unwrap_or(m), cx);
        if row.header.is_some_and(|l| !(1..=6).contains(&l)) {
            cx.key("header", |cx| {
                cx.error("the level of a heading row is from 1 to 6", None);
            });
        }
        if matches!(row.height, Sizing::Fr(_)) {
            cx.key("height", |cx| {
                cx.error("a row has a height or \"auto\", not a share", None);
            });
        }
        if let Sizing::Rel(rel) = row.height
            && (rel.ratio < 0.0 || rel.length.abs < 0.0 || rel.length.em < 0.0)
            && rel.ratio <= 0.0
            && rel.length.abs <= 0.0
            && rel.length.em <= 0.0
        {
            cx.key("height", |cx| cx.error("a height cannot be negative", None));
        }
        Some(Self(row))
    }

    fn schema(defs: &mut Defs) -> Value {
        let cells = Vec::<CellSpec>::schema(defs);
        let row = Row::schema(defs);
        defs.refine("Row", "header", json!({ "minimum": 1, "maximum": 6 }));
        defs.refine(
            "Row",
            "height",
            json!({
                "minimum": 0,
                "not": { "type": "string", "pattern": "fr\\s*$|^\\s*-[^%]*$" }
            }),
        );
        json!({ "anyOf": [cells, row] })
    }
}

object! {
    /// A line in a table at one place. It is drawn over the lines of `stroke`
    /// and of the cells, but not through cells that cover several rows or columns.
    pub struct Rule {
        /// Draws the line under this row, counted from 1 with header and footer; 0 is the top, -1 the last row.
        pub under: Option<i64>,
        /// Draws the line after this column, counted from 1; 0 is the start, -1 the last column.
        pub after: Option<i64>,
        /// The first column (or row) the line runs along.
        pub from: Option<usize>,
        /// The last column (or row) the line runs along.
        pub to: Option<usize>,
        /// How the line looks. "none" takes away the line there.
        pub stroke: StrokeSpec,
    }
}

/// A fill for the cells of a table: one for all, or by position.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CellFill {
    /// All cells.
    pub all: Fill,
    /// Rows 1, 3, 5, ... of the body.
    pub odd: Fill,
    /// Rows 2, 4, 6, ... of the body.
    pub even: Fill,
    /// Header rows.
    pub header: Fill,
    /// Footer rows.
    pub footer: Fill,
}

impl Decode for CellFill {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let map = match v {
            Value::Object(map) if !Paint::is_meant(map) => map,
            _ => {
                return Fill::decode(v, cx).map(|all| Self {
                    all,
                    ..Default::default()
                });
            }
        };
        let mut out = Self::default();
        const KEYS: &[&str] = &["all", "odd", "even", "header", "footer"];
        for (key, fv) in map {
            let Some(fill) = cx.key(key, |cx| Fill::decode(fv, cx)) else {
                continue;
            };
            match key.as_str() {
                "all" => out.all = fill,
                "odd" => out.odd = fill,
                "even" => out.even = fill,
                "header" => out.header = fill,
                "footer" => out.footer = fill,
                _ => cx.key(key, |cx| {
                    cx.error(format!("unknown property \"{key}\""), suggest(key, KEYS));
                }),
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        let fill = Fill::schema(defs);
        json!({
            "description": "A fill for all cells, or an object with all, odd, even (rows of the body), header and footer.",
            "anyOf": [fill, { "type": "object", "properties": {
                "all": fill, "odd": fill, "even": fill, "header": fill, "footer": fill
            }, "additionalProperties": false }]
        })
    }
}

object! {
    /// The lines of a table.
    pub struct TableLines {
        /// The line around the whole table.
        pub outer: StrokeSpec,
        /// Horizontal lines between rows.
        pub rows: StrokeSpec,
        /// Vertical lines between columns.
        pub columns: StrokeSpec,
        /// The line under the header.
        pub header: StrokeSpec,
        /// The line above the footer.
        pub footer: StrokeSpec,
        /// The line at the top of the table.
        pub top: StrokeSpec,
        /// The line at the bottom of the table.
        pub bottom: StrokeSpec,
    }
}

/// The lines of a table: one stroke for every line, or an object naming them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableStroke {
    /// Every line.
    pub all: StrokeSpec,
    /// Lines by place; these override `all`.
    pub lines: TableLines,
}

impl Decode for TableStroke {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        const PLACES: &[&str] = &[
            "outer", "rows", "columns", "header", "footer", "top", "bottom",
        ];
        if let Value::Object(m) = v
            && (m.is_empty() || m.keys().any(|k| PLACES.contains(&k.as_str())))
        {
            return TableLines::decode(v, cx).map(|lines| Self {
                all: StrokeSpec::Unset,
                lines,
            });
        }
        StrokeSpec::decode(v, cx).map(|all| Self {
            all,
            lines: TableLines::default(),
        })
    }

    fn schema(defs: &mut Defs) -> Value {
        let stroke = StrokeSpec::schema(defs);
        let lines = TableLines::schema(defs);
        json!({
            "description": "One stroke for every line of the table, or an object naming the lines: outer, rows, columns, header, footer, top, bottom. Lines not named keep their default.",
            "anyOf": [stroke, lines]
        })
    }
}

/// Which parts of a table are repeated on every page it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRepeat {
    /// The header.
    pub header: bool,
    /// The footer.
    pub footer: bool,
}

impl Default for TableRepeat {
    fn default() -> Self {
        Self {
            header: true,
            footer: true,
        }
    }
}

impl Decode for TableRepeat {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let (header, footer) = match v {
            Value::Bool(both) => (*both, *both),
            Value::String(s) if s == "header" => (true, false),
            Value::String(s) if s == "footer" => (false, true),
            other => {
                cx.expected("true, false, \"header\" or \"footer\"", other);
                return None;
            }
        };
        Some(Self { header, footer })
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": [true, false, "header", "footer"] })
    }
}

object! {
    /// A table. Also the element for layout grids: a grid is a table
    /// without lines and padding.
    pub struct Table {
        /// The columns: a count, or the size of each column.
        pub columns: Tracks,
        /// The height of rows, in order; further rows are as high as their content.
        pub row_heights: Tracks,
        /// The rows of the body. Each row is an array of cells.
        pub rows: Vec<RowSpec>,
        /// Rows repeated at the top of every page the table covers.
        pub header: Vec<RowSpec>,
        /// Rows repeated at the bottom of every page the table covers.
        pub footer: Vec<RowSpec>,
        /// Whether header and footer are repeated on every page: true, false, or "header" or "footer" for one of them.
        pub repeat: TableRepeat,
        /// How many columns at the start name their rows. They are bold like the header.
        pub header_columns: usize,
        /// The lines.
        pub stroke: Option<TableStroke>,
        /// Lines at single places.
        pub rules: Vec<Rule>,
        /// The background of cells.
        pub fill: CellFill,
        /// The space between a cell's edge and its content: "5pt" in a table by default, and in a grid with lines or fills around text. In other grids there is none.
        pub inset: Option<Sides<Rel>>,
        /// The alignment of each column, in order. The last one applies to further columns.
        pub column_align: Vec<Align>,
        /// The gap between columns. A grid has one of "1em" by default if it has up to 6 columns and one is as wide as its content; next to lines, fills, an `inset` or a given width there is none, nor in a table.
        pub column_gutter: Rel,
        /// The gap between rows. A grid has one of "0.65em" by default, like that between lines; next to lines, fills, an `inset` or where all rows have a given height there is none, nor in a table.
        pub row_gutter: Rel,
        /// The width of the table. With "100%" columns of size auto share the space left.
        pub width: Sizing,
        /// Whether the table may continue on the next page.
        pub breakable: bool = true,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
        /// A name by which the table can be referenced.
        pub label: Option<String>,
        /// Set by the element name: a grid has no lines and no padding by default.
        pub grid: bool,
    }
    flatten(style: Lean<StyleProps>, serial: Serial, apart: Apart)
}

object! {
    /// A bulleted list.
    pub struct List {
        /// The items.
        pub items: Vec<Content>,
        /// The markers by nesting level; the list is repeated for deeper levels.
        pub marker: OneOrMany<Inline>,
        /// How far the list is indented.
        pub indent: Length,
        /// The space between marker and text.
        pub body_indent: Length = Length::em(0.5),
        /// The space between items. By default the line spacing if tight, the paragraph spacing otherwise.
        pub spacing: Option<Length>,
        /// Whether items sit close together.
        pub tight: bool = true,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

/// An item of a numbered list: content alone, or an object with a number and
/// content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EnumItem {
    /// The number, if it does not follow from the item before.
    pub number: Option<i64>,
    /// What the item says.
    pub content: Content,
}

object! {
    /// An item of a numbered list that brings its number.
    pub struct NumberedItem {
        /// The number of the item. Those after it go on from there.
        pub number: Option<i64>,
        /// What the item says.
        pub content: Content,
    }
}

impl Decode for EnumItem {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        if let Value::Object(m) = v
            && !m.contains_key("type")
            && m.contains_key("number")
        {
            let item: NumberedItem = decode_map(m, cx);
            return Some(Self {
                number: item.number,
                content: item.content,
            });
        }
        Content::decode(v, cx).map(|content| Self {
            number: None,
            content,
        })
    }

    fn schema(defs: &mut Defs) -> Value {
        let content = Content::schema(defs);
        let item = NumberedItem::schema(defs);
        defs.refine("NumberedItem", "", json!({ "required": ["number"] }));
        json!({ "anyOf": [content, item] })
    }
}

object! {
    /// A numbered list.
    pub struct Enum {
        /// The items.
        pub items: Vec<EnumItem>,
        /// The numbering pattern, for example "1.", "a)" or "(i)".
        pub numbering: String = "1.".to_owned(),
        /// The number of the first item.
        pub start: i64 = 1,
        /// Whether numbers of outer lists are repeated, as in 1.1, 1.2.
        pub full: bool,
        /// Whether numbers count down.
        pub reversed: bool,
        /// How far the list is indented.
        pub indent: Length,
        /// The space between number and text.
        pub body_indent: Length = Length::em(0.5),
        /// The space between items.
        pub spacing: Option<Length>,
        /// Whether items sit close together.
        pub tight: bool = true,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// An entry of a list of terms.
    pub struct TermItem {
        /// The term.
        pub term: Inline,
        /// Its description.
        pub description: Content,
    }
}

object! {
    /// A list of terms with their descriptions.
    pub struct Terms {
        /// The entries.
        pub items: Vec<TermItem>,
        /// What follows the term, such as ": "; a space of 0.6em if left out.
        pub separator: Option<String>,
        /// How far the list is indented.
        pub indent: Length,
        /// How far everything after the first line of an entry is indented.
        pub hanging_indent: Length = Length::em(2.0),
        /// The space between items.
        pub spacing: Option<Length>,
        /// Whether items sit close together.
        pub tight: bool = true,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// A straight line.
    pub struct Line {
        /// Where the line starts, as [x, y].
        pub start: Option<Vec<Rel>>,
        /// Where the line ends, as [x, y].
        pub end: Option<Vec<Rel>>,
        /// The length, if no end is given. The full width by default.
        pub length: Rel = Rel::FULL,
        /// The angle, if no end is given.
        pub angle: Angle,
        /// The stroke.
        pub stroke: StrokeSpec,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
}

keyword! {
    /// How a picture fills the size it is given.
    pub enum ImageFit { Cover = "cover", Contain = "contain", Stretch = "stretch" }
}

keyword! {
    /// How a picture is drawn when it is enlarged.
    pub enum ImageScaling { Smooth = "smooth", Pixelated = "pixelated" }
}

/// Pages of a file: each the first and the last of a range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRanges(pub Vec<(u32, u32)>);

impl PageRanges {
    fn read(text: &str) -> Option<Self> {
        if text.trim() == "all" {
            return Some(Self(vec![(1, u32::MAX)]));
        }
        let number = |s: &str| {
            let s = s.trim();
            let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| s.parse::<u32>().ok())?.filter(|n| *n > 0)
        };
        let range = |part: &str| match part.split_once('-') {
            None => number(part).map(|n| (n, n)),
            Some((from, to)) if to.trim().is_empty() => number(from).map(|n| (n, u32::MAX)),
            Some((from, to)) => Some((number(from)?, number(to)?)).filter(|(a, b)| a <= b),
        };
        text.split(',').map(range).collect::<Option<_>>().map(Self)
    }
}

impl Decode for PageRanges {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let found = v.as_str().filter(|t| t.len() <= 1000).and_then(Self::read);
        if found.is_none() {
            cx.error(
                "pages are \"all\", or numbers and ranges such as \"1, 3-5, 8-\"",
                None,
            );
        }
        found
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "type": "string", "description": "\"all\", or numbers and ranges such as \"1, 3-5, 8-\"." })
    }
}

object! {
    /// A picture: PNG, JPEG, GIF, WebP, SVG or a page of a PDF.
    pub struct Image {
        /// The name of a file handed over by the caller, or a `data:` address with base64 content. Medu opens no files and no web addresses on its own.
        pub src: String,
        /// The page of a PDF file that is shown, counted from 1. By default the first.
        pub page: Option<u32>,
        /// Several pages of a PDF file, one after the other, instead of `page`: "all", or numbers and ranges such as "1, 3-5, 8-".
        pub pages: Option<PageRanges>,
        /// Whether the fields of a form in a PDF file are shown as they are filled in. Links and notes never are.
        pub fields: bool,
        /// The width. By default the picture's own, at most the width available.
        pub width: Sizing,
        /// The height. By default it follows from the width.
        pub height: Sizing,
        /// What happens when width and height do not match the picture's shape: `cover` fills the area and cuts off the rest, `contain` shows all of it, `stretch` distorts.
        pub fit: Option<ImageFit>,
        /// How the picture is drawn when it is enlarged.
        pub scaling: Option<ImageScaling>,
        /// A description for those who cannot see the picture.
        pub alt: Option<String>,
        /// Where the picture stands if it is narrower than the space.
        pub align: Option<Align>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    required(src)
}

keyword! {
    /// The kind of a code to scan.
    pub enum BarcodeKind {
        Qr = "qr", DataMatrix = "datamatrix", Aztec = "aztec", Pdf417 = "pdf417",
        Code128 = "code128", Code39 = "code39", Itf = "itf", Itf14 = "itf14",
        Ean13 = "ean13", Ean8 = "ean8", UpcA = "upca",
        Gs1128 = "gs1-128", Gs1DataMatrix = "gs1-datamatrix"
    }
}

keyword! {
    /// The form of a Data Matrix code.
    pub enum BarcodeShape { Square = "square", Rectangle = "rectangle" }
}

keyword! {
    /// How much of a QR code may be damaged: about 7, 15, 25 or 30 percent.
    pub enum BarcodeLevel { Medium = "medium", Low = "low", Quartile = "quartile", High = "high" }
}

keyword! {
    /// The form of a chart.
    pub enum ChartKind { Column = "column", Bar = "bar", Line = "line", Area = "area", Pie = "pie", Donut = "donut", Scatter = "scatter", Histogram = "histogram", BoxPlot = "box-plot" }
}

impl ChartKind {
    /// Whether it shows the parts of a whole in a circle.
    pub fn round(self) -> bool {
        matches!(self, Self::Pie | Self::Donut)
    }
}

keyword! {
    /// Where the names of the series stand.
    pub enum LegendPlace { Auto = "auto", None = "none", Top = "top", Bottom = "bottom", Right = "right" }
}

/// How the numbers of a chart are written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ValueFormat {
    /// As they are, with the signs of the language.
    #[default]
    Auto,
    /// With a fixed number of decimal places.
    Number(u32),
    /// As a share of a hundred.
    Percent(u32),
    /// As money in this currency.
    Currency(String, Option<u32>),
}

impl Decode for ValueFormat {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        const FORMS: &str = "a format: \"number:2\", \"percent:1\" or \"currency:EUR\"";
        let Value::String(s) = v else {
            cx.expected(FORMS, v);
            return None;
        };
        let mut parts = s.split(':').map(str::trim);
        let name = parts.next().unwrap_or("");
        let (first, second) = (parts.next(), parts.next());
        let places = |p: Option<&str>| match p {
            None => Some(None),
            Some(p) => p.parse::<u32>().ok().filter(|n| *n <= 12).map(Some),
        };
        let format = match (name, parts.next()) {
            ("number", None) if second.is_none() => {
                places(first).map(|p| p.map_or(Self::Auto, Self::Number))
            }
            ("percent", None) if second.is_none() => {
                places(first).map(|p| Self::Percent(p.unwrap_or(0)))
            }
            ("currency", None) => first
                .filter(|c| !c.is_empty() && c.len() <= 8 && c.chars().all(char::is_alphanumeric))
                .and_then(|c| places(second).map(|p| Self::Currency(c.to_owned(), p))),
            _ => None,
        };
        if format.is_none() {
            cx.expected(FORMS, v);
        }
        format
    }

    fn schema(_: &mut Defs) -> Value {
        json!({
            "type": "string",
            "description": "How numbers are written: \"number:2\", \"percent:1\" or \"currency:EUR\"."
        })
    }
}

object! {
    /// The numbers that belong together in a chart.
    pub struct ChartSeries {
        /// What they are called in the legend.
        pub name: String,
        /// One number for each of the labels; null where there is none. For "histogram" all that was measured, in any order.
        pub values: Vec<Option<f64>>,
        /// For "box-plot": all that was measured, one list of numbers for each of the labels.
        pub samples: Vec<Vec<Option<f64>>>,
        /// For "scatter": the dots, each as [x, y].
        pub points: Vec<Vec<f64>>,
        /// The colour. By default one that is easy to tell from its neighbours.
        pub color: Option<Paint>,
    }
}

object! {
    /// One axis of a chart.
    pub struct ChartAxis {
        /// What it shows, with the unit.
        pub title: Option<String>,
        /// Where it begins. By default at a round number; columns, bars and areas always begin at zero.
        pub min: Option<f64>,
        /// Where it ends.
        pub max: Option<f64>,
        /// The distance between the numbers along it.
        pub step: Option<f64>,
        /// Whether there are fine lines across the chart.
        pub grid: Option<bool>,
        /// How its numbers are written: "number:1", "percent", "currency:EUR". By default as the chart says.
        pub format: Option<ValueFormat>,
    }
}

/// How many ranges a histogram has, from 1 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinCount(pub u32);

impl Decode for BinCount {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let count = v
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (1.0..=100.0).contains(n));
        if count.is_none() {
            cx.error("a histogram has 1 to 100 ranges, as a whole number", None);
        }
        count.map(|n| Self(n as u32))
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "type": "integer", "minimum": 1, "maximum": 100 })
    }
}

object! {
    /// A chart of numbers.
    pub struct Chart {
        /// The form: "column", "bar", "line", "area", "pie", "donut", "scatter", "histogram" (how often values occur) or "box-plot" (how values spread).
        pub kind: ChartKind,
        /// What the numbers belong to: months, products, parts. All series share them.
        pub labels: Vec<String>,
        /// The numbers.
        pub series: Vec<ChartSeries>,
        /// For "histogram": how many ranges the values are sorted into, 1 to 100. By default as many as suit them.
        pub bins: Option<BinCount>,
        /// For "histogram": how wide each range is, instead of `bins`.
        pub bin_width: Option<f64>,
        /// Whether columns, bars or areas of several series stand on each other.
        pub stacked: bool,
        /// The axis of the numbers.
        pub value_axis: ChartAxis,
        /// The axis of the labels; for "scatter" that of the first number of each dot, for "histogram" that of what was measured.
        pub label_axis: ChartAxis,
        /// Where the names of the series stand. By default there is a legend as soon as there is more than one.
        pub legend: LegendPlace,
        /// Whether the numbers stand at their marks, as far as there is room.
        pub show_values: bool,
        /// How numbers are written: "number:1", "percent", "currency:EUR".
        pub format: ValueFormat,
        /// Colours for the series or slices, in their order.
        pub colors: Vec<Paint>,
        /// The width.
        pub width: Rel = Rel::ratio(1.0),
        /// The height with everything around the plot, 6 cm by default. A percentage means the width there is.
        pub height: Rel = Rel::pt(6.0 * 72.0 / 2.54),
        /// A description for those who cannot see it. By default all its numbers.
        pub alt: Option<String>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

impl Chart {
    /// What is wrong with the numbers: the property and why.
    fn check(&self) -> Result<(), (&'static str, String)> {
        /// Larger numbers are no longer exact.
        const LARGEST: f64 = 1e15;
        let scatter = self.kind == ChartKind::Scatter;
        let (histogram, boxes) = (
            self.kind == ChartKind::Histogram,
            self.kind == ChartKind::BoxPlot,
        );
        if self.series.is_empty() {
            return Err((
                "series",
                "a chart needs at least one series of numbers".into(),
            ));
        }
        if self.labels.is_empty() && !scatter && !histogram {
            return Err(("labels", "a chart needs labels, one for each value".into()));
        }
        let marks: usize = self
            .series
            .iter()
            .map(|s| {
                let samples: usize = s.samples.iter().map(Vec::len).sum();
                s.values.len().max(s.points.len()).max(samples)
            })
            .sum();
        if marks > 20_000 || self.labels.len() > 5000 || self.series.len() > 50 {
            return Err((
                "series",
                "a chart holds at most 50 series, 5000 labels and 20000 values".into(),
            ));
        }
        for s in &self.series {
            let name = s.name.chars().take(40).collect::<String>();
            if !boxes && !s.samples.is_empty() {
                return Err((
                    "series",
                    format!("\"{name}\": \"samples\" are for a \"box-plot\""),
                ));
            }
            if boxes {
                if !s.values.is_empty() || !s.points.is_empty() {
                    return Err((
                        "series",
                        format!(
                            "\"{name}\": a box plot takes \"samples\", one list of numbers for each label"
                        ),
                    ));
                }
                if s.samples.len() != self.labels.len() {
                    return Err((
                        "series",
                        format!(
                            "\"{name}\" has {} lists in \"samples\" for {} labels; write [] where nothing was measured",
                            s.samples.len(),
                            self.labels.len()
                        ),
                    ));
                }
            } else if scatter {
                if !s.values.is_empty() || s.points.iter().any(|p| p.len() != 2) {
                    return Err((
                        "series",
                        format!("\"{name}\": a scatter chart takes \"points\", each as [x, y]"),
                    ));
                }
            } else if !s.points.is_empty() {
                return Err((
                    "series",
                    format!(
                        "\"{name}\": \"points\" are for scatter charts; this one takes \"values\""
                    ),
                ));
            } else if !histogram && s.values.len() != self.labels.len() {
                return Err((
                    "series",
                    format!(
                        "\"{name}\" has {} values for {} labels; write null where there is none",
                        s.values.len(),
                        self.labels.len()
                    ),
                ));
            }
            let mut all = (s.values.iter().flatten())
                .chain(s.points.iter().flatten())
                .chain(s.samples.iter().flatten().flatten());
            if all.any(|v| v.abs() > LARGEST) {
                return Err((
                    "series",
                    format!(
                        "\"{name}\" has a number that is too large for a chart; use thousands or millions"
                    ),
                ));
            }
        }
        if scatter && !self.labels.is_empty() {
            return Err((
                "labels",
                "a scatter chart has no labels; its points say where they are".into(),
            ));
        }
        if !histogram && (self.bins.is_some() || self.bin_width.is_some()) {
            let key = if self.bins.is_some() {
                "bins"
            } else {
                "bin_width"
            };
            return Err((key, format!("\"{key}\" is for a \"histogram\"")));
        }
        if histogram {
            let [only] = &self.series[..] else {
                return Err((
                    "series",
                    "a histogram shows the values of one series; to compare some, take a \"box-plot\" or a chart for each"
                        .into(),
                ));
            };
            if !self.labels.is_empty() {
                return Err((
                    "labels",
                    "a histogram has no labels; its ranges follow from the values".into(),
                ));
            }
            if only.values.iter().flatten().next().is_none() {
                return Err(("series", "a histogram needs at least one value".into()));
            }
            if self.bins.is_some() && self.bin_width.is_some() {
                return Err((
                    "bin_width",
                    "give \"bins\" or \"bin_width\", not both".into(),
                ));
            }
            if let Some(width) = self.bin_width {
                if width <= 0.0 {
                    return Err((
                        "bin_width",
                        "the width of a range has to be above zero".into(),
                    ));
                }
                if self.ranges().is_none() {
                    let most = crate::spread::MAX_BINS;
                    let least = crate::spread::narrowest(&only.values);
                    return Err((
                        "bin_width",
                        format!(
                            "a histogram has at most {most} ranges; for these values each has to be about {least} wide or more"
                        ),
                    ));
                }
            }
            if self.ranges().is_none() {
                return Err((
                    "bins",
                    "these values lie too close together for so many ranges".into(),
                ));
            }
            let counts = &self.value_axis;
            if counts.min.is_some_and(|m| m != 0.0) || counts.max.is_some_and(|m| m <= 0.0) {
                return Err((
                    "value_axis",
                    "a histogram counts from zero; leave out \"min\"".into(),
                ));
            }
            let axis = &self.label_axis;
            if axis.min.is_some() || axis.max.is_some() || axis.step.is_some() {
                return Err((
                    "label_axis",
                    "the ranges of a histogram follow from \"bins\" or \"bin_width\"".into(),
                ));
            }
        }
        if boxes
            && self
                .series
                .iter()
                .all(|s| s.samples.iter().flatten().flatten().next().is_none())
        {
            return Err(("series", "a box plot needs at least one value".into()));
        }
        if self.kind.round() {
            let [only] = &self.series[..] else {
                return Err(("series", "a pie shows the parts of one series".into()));
            };
            if only.values.iter().flatten().any(|v| *v < 0.0) {
                return Err(("series", "a part of a whole cannot be negative".into()));
            }
            if only.values.iter().flatten().sum::<f64>() <= 0.0 {
                return Err(("series", "the parts add up to nothing".into()));
            }
        }
        // More colours than this cannot be told apart.
        let told_apart = if self.kind.round() {
            self.labels.len()
        } else {
            self.series.len()
        };
        let coloured = |i: usize| {
            i < self.colors.len() || (!self.kind.round() && self.series[i].color.is_some())
        };
        if (8..told_apart).any(|i| !coloured(i)) {
            let what = if self.kind.round() {
                "labels"
            } else {
                "series"
            };
            return Err((
                what,
                "at most 8 colours can be told apart; combine the small ones, or give \"colors\""
                    .into(),
            ));
        }
        if self.stacked
            && !matches!(
                self.kind,
                ChartKind::Column | ChartKind::Bar | ChartKind::Area
            )
        {
            return Err((
                "stacked",
                "only columns, bars and areas can be stacked".into(),
            ));
        }
        if self.stacked
            && self.kind == ChartKind::Area
            && self
                .series
                .iter()
                .flat_map(|s| &s.values)
                .flatten()
                .any(|v| *v < 0.0)
        {
            return Err((
                "series",
                "stacked areas cannot show negative numbers; use columns".into(),
            ));
        }
        for (key, axis, numbers) in [
            ("value_axis", &self.value_axis, true),
            ("label_axis", &self.label_axis, scatter || histogram),
        ] {
            let (min, max) = (axis.min, axis.max);
            if [min, max, axis.step]
                .iter()
                .flatten()
                .any(|v| v.abs() > LARGEST)
            {
                return Err((key, "the numbers of the axis are too large".into()));
            }
            if !numbers
                && (min.is_some() || max.is_some() || axis.step.is_some() || axis.format.is_some())
            {
                return Err((
                    key,
                    "the axis of the labels has no numbers; use \"value_axis\"".into(),
                ));
            }
            if let (Some(min), Some(max)) = (min, max)
                && min >= max
            {
                return Err((key, "\"min\" has to be smaller than \"max\"".into()));
            }
            if let Some(step) = axis.step {
                let marks = self.series.iter().flat_map(|s| {
                    let points = s
                        .points
                        .iter()
                        .filter_map(move |p| p.get(usize::from(key == "value_axis")).copied());
                    let samples = s.samples.iter().flatten().flatten().copied();
                    // The axis of a histogram counts them.
                    let how_many = histogram.then_some(if self.shows_shares() {
                        1.0
                    } else {
                        s.values.len() as f64
                    });
                    let values = s.values.iter().flatten().copied();
                    (values.filter(move |_| !histogram))
                        .chain(how_many)
                        .chain(points)
                        .chain(samples)
                });
                let reach = if self.stacked {
                    self.series.len() as f64
                } else {
                    1.0
                };
                let (low, high) = marks.fold((0.0_f64, 0.0_f64), |(l, h), v| (l.min(v), h.max(v)));
                let span = max.unwrap_or(high * reach) - min.unwrap_or(low * reach);
                if step <= 0.0 || span / step > 100.0 {
                    return Err((
                        key,
                        "\"step\" has to be more than 0 and give at most 100 steps".into(),
                    ));
                }
            }
        }
        // A bar that does not begin at zero shows a wrong proportion.
        let grows = matches!(
            self.kind,
            ChartKind::Column | ChartKind::Bar | ChartKind::Area | ChartKind::Histogram
        );
        if grows
            && (self.value_axis.min.is_some_and(|m| m > 0.0)
                || self.value_axis.max.is_some_and(|m| m < 0.0))
        {
            return Err((
                "value_axis",
                "columns, bars and areas begin at zero, or their sizes would mislead; use a line"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Whether a histogram shows which share of all values each range has.
    pub(crate) fn shows_shares(&self) -> bool {
        self.kind == ChartKind::Histogram
            && matches!(self.value_axis.format, Some(ValueFormat::Percent(_)))
    }

    /// The ranges of a histogram with how many values fall into each.
    pub(crate) fn ranges(&self) -> Option<crate::spread::Bins> {
        crate::spread::Bins::of(
            &self.series.first()?.values,
            self.bins.map(|n| n.0),
            self.bin_width,
        )
    }

    /// All its numbers in words, as far as they fit into a description.
    pub fn words(&self) -> String {
        const LONGEST: usize = 1500;
        let mut out = String::new();
        let ranges = if self.kind == ChartKind::Histogram {
            self.ranges()
        } else {
            None
        };
        'all: for s in &self.series {
            if !out.is_empty() {
                out.push_str("; ");
            }
            if !s.name.is_empty() {
                out.push_str(&s.name);
                out.push_str(": ");
            }
            let values = self
                .labels
                .iter()
                .zip(&s.values)
                .filter_map(|(l, v)| v.map(|v| format!("{l} {v}")));
            let counted = ranges.iter().flat_map(|r| {
                let places = r.places();
                let near = move |v: f64| crate::spread::rounded(v, places);
                r.counts.iter().zip(r.edges.windows(2)).map(move |(n, e)| {
                    if r.single {
                        format!("{}: {n}", e[0])
                    } else {
                        format!("{}\u{2013}{}: {n}", near(e[0]), near(e[1]))
                    }
                })
            });
            let boxes = self.labels.iter().zip(&s.samples).map(|(l, values)| {
                let spread = crate::spread::Spread::of(values);
                let (numbers, beyond) = match spread {
                    Some(s) => {
                        let [first, median, third] = s.quarters;
                        (vec![s.low, first, median, third, s.high], s.outside)
                    }
                    None => (values.iter().flatten().copied().collect(), Vec::new()),
                };
                let ends = numbers
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |e, v| {
                        (e.0.min(*v), e.1.max(*v))
                    });
                // Quarters may lie between two values that were measured.
                let places = crate::spread::places(&numbers, (ends.1 - ends.0) * 1e-2);
                let near = |v: &f64| crate::spread::rounded(*v, places).to_string();
                let mut out = format!("{l} ");
                out.push_str(&numbers.iter().map(near).collect::<Vec<_>>().join(" / "));
                if !beyond.is_empty() {
                    let mut all: Vec<_> = beyond.iter().take(12).map(f64::to_string).collect();
                    if beyond.len() > all.len() {
                        all.push("\u{2026}".into());
                    }
                    out.push_str(&format!(" ({})", all.join(", ")));
                }
                out
            });
            let points = s.points.iter().filter_map(|p| match p[..] {
                [x, y] => Some(format!("{x} / {y}")),
                _ => None,
            });
            for (i, part) in values.chain(points).chain(counted).chain(boxes).enumerate() {
                if out.len() > LONGEST {
                    out.push_str(" \u{2026}");
                    break 'all;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                out.extend(part.chars().take(200));
            }
        }
        out
    }
}

object! {
    /// A diagram of nodes and connections, such as a flowchart.
    pub struct Diagram {
        /// The diagram in the Mermaid notation, or as an object.
        pub source: crate::diagram::DiagramSource,
        /// The width. By default the diagram's own, at most the width available.
        pub width: Sizing,
        /// The height. By default it follows from the width.
        pub height: Sizing,
        /// A description for those who cannot see it. By default the title and description in the diagram.
        pub alt: Option<String>,
        /// Where the diagram stands if it is narrower than the space.
        pub align: Option<Align>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    required(source)
}

object! {
    /// A QR code or bar code.
    pub struct Barcode {
        /// What it says. "qr", "datamatrix", "aztec" and "pdf417" hold any text; "code128" holds letters, digits and simple signs, "code39" only capitals, and "itf" digits. "ean13", "ean8", "upca" and "itf14" are numbers, with or without their check digit. The kinds of GS1 take parts with their identifiers in brackets: "(01)04012345678901(10)AB1".
        pub value: String,
        /// The kind of code.
        pub kind: BarcodeKind,
        /// How much of a code may be damaged or covered: "low", "medium", "quartile" or "high". Only for "qr", "aztec" and "pdf417"; others have it fixed.
        pub level: BarcodeLevel,
        /// The form of "datamatrix" and "gs1-datamatrix". A "rectangle" is for narrow places and holds less: 98 digits or 47 bytes.
        pub shape: BarcodeShape,
        /// The width, with the free space around. By default large enough to be scanned from close by.
        pub width: Option<Rel>,
        /// The length of the bars, 2 cm by default and 32 mm for "itf14". For a code of squares, how high it is with its free space, if there is no `width`.
        pub height: Option<Rel>,
        /// Whether what it says stands below the bars for people to read. By default only for "ean13", "ean8", "upca" and "itf14".
        pub show_value: Option<bool>,
        /// The colour of the dark parts, black by default. Scanners need it dark on light.
        pub color: Option<Paint>,
        /// What is behind the code and its free space. By default nothing.
        pub background: Option<Paint>,
        /// Whether the free space that scanners need is kept around the code.
        pub quiet: bool = true,
        /// A description for those who cannot see it. By default what the code says.
        pub alt: Option<String>,
        /// Where the code stands across the width.
        pub align: Option<Align>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    required(value)
}

impl Barcode {
    fn symbol(&self) -> Result<crate::barcode::Symbol, String> {
        use crate::barcode::{Kind, Level};
        let wide = self.shape == BarcodeShape::Rectangle;
        let kind = match self.kind {
            BarcodeKind::Gs1DataMatrix if wide => Kind::WideGs1DataMatrix,
            BarcodeKind::DataMatrix if wide => Kind::WideDataMatrix,
            BarcodeKind::Qr => Kind::Qr,
            BarcodeKind::Code128 => Kind::Code128,
            BarcodeKind::Ean13 => Kind::Ean13,
            BarcodeKind::Ean8 => Kind::Ean8,
            BarcodeKind::UpcA => Kind::UpcA,
            BarcodeKind::Code39 => Kind::Code39,
            BarcodeKind::Itf => Kind::Itf,
            BarcodeKind::Itf14 => Kind::Itf14,
            BarcodeKind::Gs1128 => Kind::Gs1128,
            BarcodeKind::Gs1DataMatrix => Kind::Gs1DataMatrix,
            BarcodeKind::DataMatrix => Kind::DataMatrix,
            BarcodeKind::Aztec => Kind::Aztec,
            BarcodeKind::Pdf417 => Kind::Pdf417,
        };
        let level = match self.level {
            BarcodeLevel::Low => Level::Low,
            BarcodeLevel::Medium => Level::Medium,
            BarcodeLevel::Quartile => Level::Quartile,
            BarcodeLevel::High => Level::High,
        };
        crate::barcode::Symbol::new(kind, level, &self.value)
    }
}

object! {
    /// A rectangle, optionally with content.
    pub struct Rect {
        /// What is inside.
        pub content: Content,
        /// The width.
        pub width: Sizing,
        /// The height.
        pub height: Sizing,
        /// The fill.
        pub fill: Fill,
        /// The border.
        pub stroke: Sides<StrokeSpec>,
        /// How round the corners are.
        pub radius: Corners<Rel>,
        /// The space between border and content.
        pub inset: Option<Sides<Rel>>,
        /// How far the shape reaches beyond its size.
        pub outset: Sides<Rel>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// An ellipse or circle, optionally with content.
    pub struct Ellipse {
        /// What is inside.
        pub content: Content,
        /// The width.
        pub width: Sizing,
        /// The height.
        pub height: Sizing,
        /// The radius of a circle; sets width and height.
        pub radius: Option<Length>,
        /// The fill.
        pub fill: Fill,
        /// The outline.
        pub stroke: StrokeSpec,
        /// The space between outline and content.
        pub inset: Option<Sides<Rel>>,
        /// Set by the element name.
        pub circle: bool,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

keyword! {
    /// Which parts of an outline that crosses itself are filled.
    pub enum FillRule { NonZero = "non-zero", EvenOdd = "even-odd" }
}

object! {
    /// A shape with straight sides: through given points, or with equal sides.
    pub struct Polygon {
        /// The corners, each as [x, y].
        pub points: Option<Vec<RelPoint>>,
        /// The number of equal sides, instead of points.
        pub sides: Option<u32>,
        /// The diameter of the circle around a polygon with equal sides.
        pub size: Length = Length::em(1.0),
        /// The fill.
        pub fill: Fill,
        /// Which parts are filled where the outline crosses itself.
        pub fill_rule: FillRule,
        /// The outline.
        pub stroke: StrokeSpec,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
}

object! {
    /// A free shape of lines and curves.
    pub struct Curve {
        /// The outline.
        pub path: CurvePath,
        /// The width to stretch or shrink the outline to. Height follows unless given.
        pub width: Option<Rel>,
        /// The height to stretch or shrink the outline to.
        pub height: Option<Rel>,
        /// The size of the area the outline is drawn in as [width, height], when it is more than the outline covers.
        pub view: Option<Vec<Length>>,
        /// The fill.
        pub fill: Fill,
        /// Which parts are filled where the outline crosses itself.
        pub fill_rule: FillRule,
        /// The outline.
        pub stroke: StrokeSpec,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    required(path)
}

object! {
    /// Content repeated across the room a line has left: the dots between a title and its page number.
    pub struct Repeat {
        /// What is repeated.
        pub content: Inline,
        /// The space between two copies.
        pub gap: Length,
    }
    flatten(style: Lean<StyleProps>)
}

keyword! {
    /// Where the caption of a figure stands.
    pub enum CaptionPosition { Bottom = "bottom", Top = "top" }
}

keyword! {
    /// Where floating content goes.
    pub enum FloatPlace { Auto = "auto", Top = "top", Bottom = "bottom" }
}

keyword! {
    /// What floating content floats in: its column, or the page with all its columns.
    pub enum FloatScope { Column = "column", Page = "page" }
}

object! {
    /// A figure: a picture, table or other content with a number and a caption.
    pub struct Figure {
        /// What the figure shows.
        pub content: Content,
        /// The caption.
        pub caption: Option<Inline>,
        /// What is counted together: "figure", "table", or a name of your own. A figure that holds a table is a "table" unless told otherwise.
        pub kind: Option<String>,
        /// The word in front of the number, such as "Figure". By default it follows from kind and language.
        pub supplement: Option<String>,
        /// The numbering pattern, "1" by default. "none" leaves the figure uncounted.
        pub numbering: Option<String>,
        /// How many levels of heading numbers stand before the number, which then starts anew with each of these headings: with 1 the figures of chapter 2 are 2.1, 2.2 and so on.
        pub within: u8,
        /// A name by which the figure can be referenced.
        pub label: Option<String>,
        /// Where the caption stands.
        pub caption_position: Option<CaptionPosition>,
        /// The space between content and caption.
        pub gap: Option<Length>,
        /// Lets the figure float to the top or bottom of the page while the text goes on. "auto" takes the nearer one. Without it the figure stays where it is in the text.
        pub placement: Option<FloatPlace>,
        /// Whether a floating figure is as wide as its column or as the page with all its columns.
        pub scope: Option<FloatScope>,
        /// The space between a floating figure and the text, "1.5em" by default.
        pub clearance: Option<Length>,
        /// Whether the figure appears in lists of figures.
        pub outlined: bool = true,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
}

keyword! {
    /// What a reference shows.
    pub enum RefForm { Normal = "normal", Page = "page" }
}

object! {
    /// A reference to a labelled heading, figure, table or equation. It prints the word and the number, such as "Figure 3", "Section 2.1" or "Equation 1", so that no such word is written in front of it; with `"form": "page"` it prints "page 7".
    pub struct Ref {
        /// The label of the target.
        pub to: String,
        /// The word in front of the number; by default that of the target. An empty text leaves it out.
        pub supplement: Option<String>,
        /// "page" refers to the page the target is on.
        pub form: Option<RefForm>,
    }
    flatten(style: Lean<StyleProps>)
    required(to)
}

object! {
    /// A table of contents, or a list of figures or tables.
    pub struct Outline {
        /// The title above the list; by default "Contents" in the language of the document. An empty text leaves it out.
        pub title: Option<Inline>,
        /// What is listed: "heading" by default, or a kind of figure such as "figure" or "table".
        pub target: Option<String>,
        /// The deepest heading level listed.
        pub depth: Option<u8>,
        /// How far each level is indented. By default so that numbers and titles line up.
        pub indent: Option<Length>,
        /// What fills the line between title and page number: dots by default, an empty text for nothing.
        pub fill: Option<Inline>,
    }
    flatten(style: Lean<StyleProps>, heading: TitleStyle)
}

/// How the heading looks that an element brings along: as the styles of the
/// document say. It is not part of the format.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TitleStyle(pub Option<Box<Heading>>);

impl TitleStyle {
    fn of(level: u8, cx: &mut Cx) -> Self {
        let map = json!({ "type": "heading", "text": "", "level": level });
        match Node::decode(&map, cx) {
            Some(Node::Heading(h)) => Self(Some(h)),
            _ => Self(None),
        }
    }
}

impl Object for TitleStyle {
    const NAME: &'static str = "TitleStyle";
    fn field_names(_: &mut Vec<&'static str>) {}
    fn set_field(&mut self, _: &str, _: &Value, _: &mut Cx) -> bool {
        false
    }
    fn field_schemas(_: &mut Defs, _: &mut Map<String, Value>) {}
}

/// Where works that can be cited come from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A file handed over, by name, or a `data:` address.
    File(String),
    /// Text in the notation of BibTeX.
    Text(String),
    /// A work described in the document.
    Work(Box<crate::bib::Work>),
}

/// The sources of a document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sources(pub Vec<Source>);

impl Sources {
    fn read(&mut self, v: &Value, cx: &mut Cx) {
        match v {
            Value::String(s) if s.trim_start().starts_with(['@', '%']) => {
                if let Err(e) = crate::bib::bibtex::parse(s) {
                    cx.error(e, None);
                }
                self.0.push(Source::Text(s.clone()));
            }
            Value::String(s) => self.0.push(Source::File(s.clone())),
            Value::Object(_) => {
                if let Some(work) = crate::bib::Work::decode(v, cx) {
                    self.0.push(Source::Work(Box::new(work)));
                }
            }
            _ => cx.expected("the name of a file, a work or text in BibTeX", v),
        }
    }
}

impl Decode for Sources {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let mut out = Self::default();
        match v {
            Value::Array(items) if items.len() > crate::bib::import::MAX_WORKS => {
                cx.error("too many works", None);
                return None;
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    cx.index(i, |cx| out.read(item, cx));
                }
            }
            v => out.read(v, cx),
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        let work = crate::bib::Work::schema(defs);
        let one = json!({ "anyOf": [
            { "type": "string", "description": "The name of a BibTeX or CSL-JSON file handed over, or text in BibTeX." },
            work
        ] });
        json!({ "anyOf": [one, { "type": "array", "items": one }] })
    }
}

object! {
    /// The list of the works that are cited, and where the works come from. A document has one.
    pub struct Bibliography {
        /// The works: names of BibTeX (.bib) or CSL-JSON files handed over, works as objects, or text in BibTeX.
        pub sources: Sources,
        /// How works are cited and listed: "numeric", "author-date", "alphanumeric", "notes", or the name of a CSL file handed over.
        pub citation_style: String = "numeric".to_owned(),
        /// The title above the list; by default "Bibliography" in the language of the document. An empty text leaves it out.
        pub title: Option<Inline>,
        /// The level of this title.
        pub level: u8 = 1,
        /// Whether works are listed that are not cited.
        pub all: bool,
        /// The space between entries. By default that between paragraphs.
        pub spacing: Option<Length>,
        /// A name by which the list can be referenced.
        pub label: Option<String>,
    }
    flatten(style: Lean<StyleProps>, heading: TitleStyle, serial: Serial)
    required(sources)
}

keyword! {
    /// What a citation shows.
    pub enum CiteShow { Normal = "normal", Prose = "prose", Author = "author", Year = "year", Full = "full", None = "none" }
}

keyword! {
    /// What a place in a work is counted by.
    pub enum LocatorKind {
        Page = "page", Chapter = "chapter", Section = "section", Paragraph = "paragraph", Part = "part",
        Volume = "volume", Figure = "figure", Table = "table", Line = "line", Verse = "verse", Note = "note",
        Book = "book", Column = "column", Folio = "folio", Issue = "issue", Opus = "opus",
        Appendix = "appendix", Article = "article", Supplement = "supplement", SubVerbo = "sub-verbo",
        Timestamp = "timestamp", Equation = "equation", Act = "act", Scene = "scene", Rule = "rule",
        Canon = "canon", Title = "title", Elocation = "elocation"
    }
}

object! {
    /// A work in a citation.
    pub struct CiteItem {
        /// The key of the work.
        pub key: String,
        /// The place in the work, such as "12" or "12-14".
        pub locator: Option<String>,
        /// What the place is counted by: "page" by default, or "chapter", "section", "figure" and so on.
        pub locator_kind: LocatorKind,
        /// Text before it, such as "see".
        pub prefix: Option<String>,
        /// Text after it.
        pub suffix: Option<String>,
    }
    required(key)
}

/// The works of a citation.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CiteItems(pub Vec<CiteItem>);

impl Decode for CiteItems {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let one = |v: &Value, cx: &mut Cx| match v {
            Value::String(s) => Some(CiteItem {
                key: s.trim().to_owned(),
                ..CiteItem::default()
            }),
            Value::Object(_) => CiteItem::decode(v, cx),
            _ => {
                cx.expected("the key of a work", v);
                None
            }
        };
        let items: Vec<CiteItem> = match v {
            Value::Array(items) if items.len() > 1000 => {
                cx.error("more than 1000 works in one citation", None);
                return None;
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .filter_map(|(i, v)| cx.index(i, |cx| one(v, cx)))
                .collect(),
            v => one(v, cx).into_iter().collect(),
        };
        Some(Self(items))
    }

    fn schema(defs: &mut Defs) -> Value {
        let item = CiteItem::schema(defs);
        json!({ "anyOf": [
            { "type": "string" }, item,
            { "type": "array", "items": { "anyOf": [{ "type": "string" }, item] } }
        ] })
    }
}

object! {
    /// Cites one or more works of the bibliography.
    pub struct Cite {
        /// The key of the work, or a list of keys. Instead of a key also an object with "key", "locator", "prefix" and "suffix".
        pub to: CiteItems,
        /// The place in the work, such as "12-14".
        pub locator: Option<String>,
        /// What the place is counted by: "page" by default, or "chapter", "section", "figure" and so on.
        pub locator_kind: LocatorKind,
        /// Text before the citation, such as "see".
        pub prefix: Option<String>,
        /// Text after the citation.
        pub suffix: Option<String>,
        /// What is shown: as the style says ("normal"), for use in a sentence ("prose": Knuth (1984)), only the "author" or the "year", the "full" entry, or "none" to only list the work.
        pub show: CiteShow,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
    required(to)
}

object! {
    /// The heading that is current on a page, for headers and footers: the first heading that starts on the page, or else the last one before it.
    pub struct RunningHeading {
        /// The level of heading looked for.
        pub level: u8 = 1,
        /// Whether the number of the heading is shown with it.
        pub numbered: bool = true,
        /// Which heading: the "first" on the page or else the last before it, the "last" up to the end of the page, or the last one "before" the page.
        pub pick: RunningPick,
    }
}

object! {
    /// A quotation, in the line or set apart as a block.
    pub struct Quote {
        /// What is quoted.
        pub content: Content,
        /// Whether the quotation is set apart as a block.
        pub block: bool,
        /// Who said it; shown under a block quotation.
        pub attribution: Option<Inline>,
        /// Whether quotation marks are added. By default in the line but not for a block.
        pub quotes: Option<bool>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

/// The place of an element among those of its kind, given when the
/// document is read. It is not part of the format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Serial(pub u32);

impl Object for Serial {
    const NAME: &'static str = "Serial";
    fn field_names(_: &mut Vec<&'static str>) {}
    fn set_field(&mut self, _: &str, _: &Value, _: &mut Cx) -> bool {
        false
    }
    fn field_schemas(_: &mut Defs, _: &mut Map<String, Value>) {}
}

/// For which directions the padding of a table or cell was given. It is found
/// when the document is read and not part of the format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadGiven {
    /// Left or right.
    pub across: bool,
    /// Above or below.
    pub down: bool,
}

impl PadGiven {
    fn of(m: &Map<String, Value>) -> Self {
        match m.get("inset") {
            None | Some(Value::Null) => Self::default(),
            Some(Value::Object(sides)) => {
                let has = |keys: [&str; 4]| keys.iter().any(|key| sides.contains_key(*key));
                Self {
                    across: has(["rest", "x", "left", "right"]),
                    down: has(["rest", "y", "top", "bottom"]),
                }
            }
            Some(_) => Self {
                across: true,
                down: true,
            },
        }
    }
}

impl Object for PadGiven {
    const NAME: &'static str = "PadGiven";
    fn field_names(_: &mut Vec<&'static str>) {}
    fn set_field(&mut self, _: &str, _: &Value, _: &mut Cx) -> bool {
        false
    }
    fn field_schemas(_: &mut Defs, _: &mut Map<String, Value>) {}
}

/// Where the rows of a grid get more room if large letters would reach into the
/// next one. It is found when the document is read and not part of the format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Apart {
    /// Nowhere: the distance of the rows was given.
    #[default]
    No,
    /// Between the rows.
    Between,
    /// Within the rows, before the line or the edge of the ground.
    Within,
}

impl Object for Apart {
    const NAME: &'static str = "Apart";
    fn field_names(_: &mut Vec<&'static str>) {}
    fn set_field(&mut self, _: &str, _: &Value, _: &mut Cx) -> bool {
        false
    }
    fn field_schemas(_: &mut Defs, _: &mut Map<String, Value>) {}
}

object! {
    /// A footnote: a number in the text, and the note at the foot of the page.
    pub struct Footnote {
        /// The text of the note.
        pub content: Inline,
        /// The numbering pattern, "1" by default.
        pub numbering: Option<String>,
        /// How many levels of heading numbers the notes are counted within: with 1 they start anew in each chapter. The chapter is not shown.
        pub within: u8,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
}

object! {
    /// Counts something of your own, such as exhibits, and shows the number.
    pub struct Counter {
        /// What is counted. "heading", "figure", "table", "equation" and "footnote" are the counters of these elements, and a kind of figure is that of its figures.
        pub name: String,
        /// By how much it counts on before it is shown. With 0 it only shows the number.
        pub step: u32 = 1,
        /// The number it gets instead of counting on.
        pub set: Option<u32>,
        /// Which level of the number is counted. Deeper levels start anew.
        pub level: u8 = 1,
        /// The numbering pattern, such as "1", "A.1" or "'Exhibit' 1". What stands between two apostrophes does not count.
        pub numbering: Option<String>,
        /// How many levels of heading numbers stand before the number, which then starts anew with each of these headings: with 1 the figures of chapter 2 are 2.1, 2.2 and so on.
        pub within: u8,
        /// Whether it only counts and shows nothing.
        pub hidden: bool,
        /// Whether the number at the end of the document is shown, as in "1 of 7". It does not count then.
        pub total: bool,
        /// A name by which the number can be referenced.
        pub label: Option<String>,
        /// The word in front of the number in references.
        pub supplement: Option<String>,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
    required(name)
}

object! {
    /// Remembers a text at its place, without showing it, so that headers and footers can show the one of their page with "running".
    pub struct Mark {
        /// What the text is remembered as.
        pub name: String,
        /// The text.
        pub text: Inline,
    }
    flatten(serial: Serial)
    required(name, text)
}

keyword! {
    /// Which place on a page counts.
    pub enum RunningPick { First = "first", Last = "last", Before = "before" }
}

object! {
    /// The text of a "mark", for headers and footers.
    pub struct Running {
        /// The name of the marks.
        pub name: String,
        /// Which mark: the "first" on the page or else the last before it, the "last" up to the end of the page, or the last one "before" the page.
        pub pick: RunningPick,
        /// Text before it, shown only if there is a mark.
        pub prefix: Option<String>,
    }
    flatten(style: Lean<StyleProps>)
    required(name)
}

object! {
    /// The number of the current page.
    pub struct PageNumber {
        /// The pattern, for example "1", "i" or "1 / 1" (page and page count).
        pub numbering: Option<String>,
    }
    flatten(serial: Serial)
}

object! {
    /// The number of pages in the document.
    pub struct PageCount {
        /// The pattern, for example "1" or "i".
        pub numbering: Option<String>,
    }
}

object! {
    /// Space around content.
    pub struct Pad {
        /// What is inside.
        pub content: Content,
        /// The space on each side.
        pub padding: Sides<Rel>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content set in several columns side by side.
    pub struct Columns {
        /// What is set in columns.
        pub content: Content,
        /// The number of columns, 1 to 16.
        pub count: usize = 2,
        /// The space between columns, 4 % of the width by default.
        pub gutter: Option<Rel>,
        /// Whether the columns are made equally high where the content ends. This works for content that ends on the page it begins on or on the next. Otherwise the first column is filled first.
        pub balance: bool,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content placed over the page without taking up room. What follows is laid out as if it were not there.
    pub struct Place {
        /// What is placed.
        pub content: Content,
        /// Where it stands in the surrounding container. With a vertical part such as "bottom right" it is placed in the container as a whole; without one at the height where the text has come to.
        pub align: Option<Align>,
        /// How far it is moved to the right.
        pub dx: Rel,
        /// How far it is moved down.
        pub dy: Rel,
        /// Whether the text makes room for it: it floats to the top or bottom, whichever `align` names or is nearer.
        pub float: bool = false,
        /// Whether floating content floats in its column or in the page with all its columns.
        pub scope: Option<FloatScope>,
        /// The space between floating content and the text, "1.5em" by default.
        pub clearance: Option<Length>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Floating content that was named so far is placed before what follows.
    pub struct Flush {
    }
}

object! {
    /// Content drawn at another place than where it has its room.
    pub struct Move {
        /// What is moved.
        pub content: Content,
        /// How far to the right.
        pub dx: Rel,
        /// How far down.
        pub dy: Rel,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content turned around a point.
    pub struct Rotate {
        /// What is turned.
        pub content: Content,
        /// The angle; positive turns clockwise.
        pub angle: Angle,
        /// The point that stays in place: the centre by default, or for example "top left".
        pub origin: Option<Align>,
        /// Whether the turned content takes the room it covers. By default it keeps the room it would have unturned.
        pub reflow: bool,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content made larger or smaller.
    pub struct Scale {
        /// What is scaled.
        pub content: Content,
        /// The horizontal scale such as "150%", or the width to reach, such as "4cm". Negative values mirror. By default the same as y.
        pub x: Option<Rel>,
        /// The vertical scale such as "150%", or the height to reach. By default the same as x.
        pub y: Option<Rel>,
        /// The point that stays in place: the centre by default.
        pub origin: Option<Align>,
        /// Whether the scaled content takes the room it covers.
        pub reflow: bool,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content made smaller until it fits.
    pub struct Fit {
        /// What has to fit.
        pub content: Content,
        /// The width it may take. By default all there is.
        pub width: Option<Rel>,
        /// The height it may take. By default that of the page or the box around.
        pub height: Option<Rel>,
        /// Whether smaller content is made larger to fill the room.
        pub grow: bool,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// The first of several versions that fits the room there is.
    pub struct Choose {
        /// The versions, the one wanted most first. The last is taken if none fits.
        pub options: Vec<Content>,
        /// The width there has to be room for. By default all there is.
        pub width: Option<Rel>,
        /// The height there has to be room for. By default that of the page or the box around.
        pub height: Option<Rel>,
    }
    flatten(style: Lean<StyleProps>)
    required(options)
}

object! {
    /// Content slanted along one or both axes.
    pub struct Skew {
        /// What is slanted.
        pub content: Content,
        /// The horizontal angle.
        pub ax: Angle,
        /// The vertical angle.
        pub ay: Angle,
        /// The point that stays in place: the centre by default.
        pub origin: Option<Align>,
        /// Whether the slanted content takes the room it covers.
        pub reflow: bool,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Content that keeps its room but is not shown. It is not written to the PDF at all.
    pub struct Hide {
        /// What is hidden.
        pub content: Content,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// Something blacked out. What is hidden is dropped before anything is set, so it is nowhere in the file that is written.
    pub struct Redact {
        /// The words that are blacked out.
        pub text: Option<Inline>,
        /// Whole blocks that are blacked out, instead of text.
        pub content: Option<Content>,
        /// Why, shown on the bar, such as a section of a law.
        pub reason: Option<String>,
        /// How long the bar is, in words. By default it grows with the text in coarse steps, so that its length does not give the words away.
        pub words: Option<usize>,
        /// The height of the box that takes the place of blocks. By default 4cm.
        pub height: Sizing,
        /// The colour of the bar. Black by default.
        pub fill: Option<Paint>,
        /// Whether to show what is hidden after all, for the copy of those who may read it.
        pub shown: bool,
    }
    flatten(style: Lean<StyleProps>)
}

/// The word that stands under a bar, for those who have the text read out.
fn redacted_word(lang: Option<&str>) -> &'static str {
    match lang.unwrap_or("en").split(['-', '_']).next() {
        Some("de") => "geschwärzt",
        Some("fr") => "caviardé",
        Some("es") => "tachado",
        Some("it") => "oscurato",
        Some("nl") => "zwartgelakt",
        Some("pt") => "rasurado",
        Some("pl") => "zaczerniono",
        _ => "redacted",
    }
}

/// Whether a text is only what stands for words that were blacked out.
pub fn is_redacted(text: &str) -> bool {
    let known = |word: &str| {
        ["de", "fr", "es", "it", "nl", "pt", "pl", "en"]
            .iter()
            .any(|lang| redacted_word(Some(lang)) == word)
    };
    text.split_whitespace().all(known)
}

impl Redact {
    /// The element that is shown instead.
    fn shown_as(self, cx: &mut Cx) -> Option<Node> {
        let Self {
            text,
            content,
            reason,
            words,
            height,
            fill,
            shown,
            mut style,
        } = self;
        if text.is_some() == content.is_some() {
            cx.error("\"redact\" needs either \"text\" or \"content\"", None);
            return None;
        }
        if words.is_some_and(|n| !(1..=1000).contains(&n)) {
            cx.key("words", |cx| {
                cx.error("a bar is 1 to 1000 words long", None)
            });
        }
        let span = |nodes, style| {
            Node::Span(Box::new(Span {
                text: Inline(nodes),
                kind: "span".into(),
                style,
            }))
        };
        if shown {
            return Some(match content {
                Some(content) => Node::Block(Box::new(Block {
                    content,
                    style,
                    ..Block::default()
                })),
                None => span(text.unwrap_or_default().0, style),
            });
        }
        let fill = fill.unwrap_or(Paint::Solid(Color::BLACK));
        let reason = reason.filter(|r| !r.trim().is_empty());
        if reason.is_none() {
            style.color = Some(fill.clone());
        } else if style.color.is_none() {
            style.color = Some(Paint::Solid(Color::WHITE));
        }
        let word = redacted_word(cx.lang);
        let mut words = words.unwrap_or_else(|| {
            let nodes = text.as_ref().map_or(&[][..], |t| &t.0);
            let long = crate::layout::pages::plain_text(nodes, None)
                .chars()
                .count();
            3 * long.div_ceil(30).max(1)
        });
        if content.is_some() {
            words = 1;
        }
        let shown = match reason {
            Some(reason) => format!("\u{a0}{}\u{a0}", reason.trim()),
            None => vec![word; words.min(1000)].join(" "),
        };
        if content.is_some() {
            return Some(Node::Block(Box::new(Block {
                content: Content(vec![Node::Text(shown)]),
                height: if height == Sizing::Auto {
                    Sizing::Rel(Rel::pt(4.0 * 72.0 / 2.54))
                } else {
                    height
                },
                fill: Fill::Paint(fill),
                inset: Sides::splat(Rel::em(0.4)),
                clip: true,
                style,
                ..Block::default()
            })));
        }
        style.highlight = Some(Highlight::On(std::sync::Arc::new(HighlightParts {
            fill: Fill::Paint(fill),
            ..HighlightParts::default()
        })));
        Some(span(vec![Node::Text(shown)], style))
    }
}

object! {
    /// Words that lie large across the page, such as "Draft".
    pub struct WatermarkParts {
        /// The words.
        pub text: Inline,
        /// How far they are turned, clockwise. By default they rise along the diagonal of the page.
        pub angle: Option<Angle>,
        /// How much of the page they cover if no size is given.
        pub cover: f64 = 0.7,
        /// Whether they lie over the content instead of behind it.
        pub front: bool,
    }
    flatten(style: Lean<StyleProps>)
    required(text)
}

/// Words that lie across the page: a text, or an object with more to say.
#[derive(Debug, Clone, PartialEq)]
pub struct Watermark(pub WatermarkParts);

impl Decode for Watermark {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let parts = match v {
            Value::Object(m) if !m.contains_key("type") => WatermarkParts::decode(v, cx)?,
            _ => WatermarkParts {
                text: Inline::decode(v, cx)?,
                ..WatermarkParts::default()
            },
        };
        if !(0.05..=1.0).contains(&parts.cover) {
            cx.key("cover", |cx| {
                cx.error("a watermark covers 0.05 to 1 of the page", None)
            });
        }
        Some(Self(parts))
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "anyOf": [Inline::schema(defs), WatermarkParts::schema(defs)] })
    }
}

object! {
    /// A formula in a line of text.
    pub struct InlineMath {
        /// The formula in the notation of LaTeX, such as "\\frac{a}{b}".
        pub tex: String,
        /// The formula put together from parts, instead of "tex".
        pub formula: Part,
        /// The formula in words, for those who cannot see it. By default it is written in plain characters.
        pub alt: Option<String>,
    }
    flatten(style: Lean<StyleProps>)
}

object! {
    /// A formula on a line of its own, with a number if it has one.
    pub struct Equation {
        /// The formula in the notation of LaTeX. "&" aligns several lines, "\\\\" ends a line.
        pub tex: String,
        /// The formula put together from parts, instead of "tex".
        pub formula: Part,
        /// Whether every line has a number of its own. "\\notag" leaves a line without one, "\\label{…}" names it and "\\tag{…}" says what stands there instead.
        pub number_lines: bool,
        /// Whether the lines may go on the next page.
        pub breakable: bool,
        /// The numbering pattern, such as "(1)". An equation with a label is numbered unless this is "none".
        pub numbering: Option<String>,
        /// How many levels of heading numbers stand before the number, which then starts anew with each of these headings: with 1 the figures of chapter 2 are 2.1, 2.2 and so on.
        pub within: u8,
        /// A name by which the equation can be referenced.
        pub label: Option<String>,
        /// The word in front of the number in references, such as "Equation". By default it follows from the language.
        pub supplement: Option<String>,
        /// The formula in words, for those who cannot see it. By default it is written in plain characters.
        pub alt: Option<String>,
        /// The space above.
        pub above: Option<Length>,
        /// The space below.
        pub below: Option<Length>,
    }
    flatten(style: Lean<StyleProps>, serial: Serial)
}

/// Reads the formula of an element.
fn read_formula(
    tex: &str,
    parts: &Part,
    m: &Map<String, Value>,
    cx: &mut Cx,
) -> Option<std::sync::Arc<crate::math::Formula>> {
    match (m.contains_key("tex"), m.contains_key("formula")) {
        (true, true) => {
            cx.error(
                "a formula is given by \"tex\" or by \"formula\", not by both",
                None,
            );
            return None;
        }
        (false, false) => {
            cx.error("a formula needs \"tex\" or \"formula\"", None);
            return None;
        }
        (false, true) => {
            return cx
                .key("formula", |cx| crate::math::json::formula(parts, cx))
                .map(std::sync::Arc::new);
        }
        (true, false) => {}
    }
    // A formula that is missing or no text was reported already.
    if !m.get("tex").is_some_and(Value::is_string) {
        return None;
    }
    if !cx.key("tex", |cx| crate::math::json::take(tex.len(), cx)) {
        return None;
    }
    match crate::math::parse(tex) {
        Ok(formula) => Some(std::sync::Arc::new(formula)),
        Err((message, hint)) => {
            cx.key("tex", |cx| cx.error(message, hint));
            None
        }
    }
}

/// An element of a document.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Node {
    /// Plain text.
    Text(String),
    Par(Box<Par>),
    Heading(Box<Heading>),
    Title(Box<Title>),
    Code(Box<Code>),
    /// Pieces of code; made while a page is laid out, never read from JSON.
    Pieces(crate::highlight::Line),
    Span(Box<Span>),
    Link(Box<Link>),
    Linebreak(Linebreak),
    Space(Box<Space>),
    Pagebreak(Box<Pagebreak>),
    Colbreak(Colbreak),
    Flush(Flush),
    Block(Box<Block>),
    InlineBox(Box<InlineBox>),
    Stack(Box<Stack>),
    Table(Box<Table>),
    List(Box<List>),
    Enum(Box<Enum>),
    Terms(Box<Terms>),
    Line(Box<Line>),
    Rect(Box<Rect>),
    Ellipse(Box<Ellipse>),
    Polygon(Box<Polygon>),
    Curve(Box<Curve>),
    Image(Box<Image>),
    Barcode(Box<Barcode>, std::sync::Arc<crate::barcode::Symbol>),
    Chart(Box<Chart>),
    Diagram(Box<Diagram>, std::sync::Arc<crate::diagram::Parsed>),
    Math(Box<InlineMath>, std::sync::Arc<crate::math::Formula>),
    Equation(Box<Equation>, std::sync::Arc<crate::math::Formula>),
    Repeat(Box<Repeat>),
    Figure(Box<Figure>),
    Ref(Box<Ref>),
    Cite(Box<Cite>),
    /// A citation or entry as it was written, and the anchor at it; made
    /// while a page is laid out, never read from JSON.
    Cited(
        std::sync::Arc<[crate::bib::render::Run]>,
        Option<std::sync::Arc<str>>,
    ),
    Bibliography(Box<Bibliography>),
    Outline(Box<Outline>),
    RunningHeading(Box<RunningHeading>),
    Counter(Box<Counter>),
    Mark(Box<Mark>),
    Running(Box<Running>),
    Quote(Box<Quote>),
    Footnote(Box<Footnote>),
    PageNumber(PageNumber),
    PageCount(PageCount),
    Pad(Box<Pad>),
    Columns(Box<Columns>),
    Place(Box<Place>),
    Move(Box<Move>),
    Rotate(Box<Rotate>),
    Scale(Box<Scale>),
    Skew(Box<Skew>),
    /// A field of a form.
    Field(Box<crate::field::Field>),
    Fit(Box<Fit>),
    Choose(Box<Choose>),
    Hide(Box<Hide>),
}

impl Node {
    /// Whether the element is part of a line of text rather than a block.
    pub fn is_inline(&self) -> bool {
        matches!(
            self,
            Self::Text(_)
                | Self::Span(_)
                | Self::Link(_)
                | Self::Linebreak(_)
                | Self::InlineBox(_)
                | Self::Field(_)
                | Self::PageNumber(_)
                | Self::PageCount(_)
                | Self::Ref(_)
                | Self::Cite(_)
                | Self::Cited(..)
                | Self::Footnote(_)
                | Self::Repeat(_)
                | Self::RunningHeading(_)
                | Self::Counter(_)
                | Self::Mark(_)
                | Self::Running(_)
                | Self::Pieces(_)
                | Self::Math(..)
        ) || matches!(self, Self::Quote(q) if !q.block)
    }
}

/// What an element is, in one line.
pub(crate) fn about(name: &str) -> Option<&'static str> {
    let found = ELEMENTS.iter().find(|(n, _)| *n == name);
    found.map(|(_, about)| *about)
}

/// Element names and what they are.
const ELEMENTS: &[(&str, &str)] = &[
    ("paragraph", "A paragraph of text."),
    ("heading", "A section heading."),
    ("title", "The title of the document."),
    ("code", "Program code."),
    ("link", "A link."),
    ("linebreak", "A forced line break."),
    ("space", "Vertical space between blocks."),
    ("pagebreak", "A page break."),
    ("colbreak", "A column break."),
    (
        "flush",
        "Floating content so far comes before what follows.",
    ),
    ("block", "A container for blocks."),
    ("box", "A container within a line of text."),
    ("stack", "Items one after another."),
    ("table", "A table."),
    ("grid", "A layout grid: a table without lines and padding."),
    ("list", "A bulleted list."),
    ("enum", "A numbered list."),
    ("terms", "A list of terms."),
    ("line", "A straight line."),
    ("rect", "A rectangle."),
    ("ellipse", "An ellipse."),
    ("circle", "A circle."),
    ("polygon", "A shape with straight sides."),
    ("curve", "A free shape of lines and curves."),
    ("image", "A picture."),
    ("chart", "A chart of numbers."),
    ("barcode", "A QR code or bar code."),
    ("diagram", "A diagram of nodes and connections."),
    ("math", "A formula in a line of text."),
    ("equation", "A formula on a line of its own."),
    ("repeat", "Content repeated across the rest of a line."),
    ("figure", "A figure with a number and a caption."),
    ("ref", "A reference to a labelled element."),
    ("cite", "A citation of works of the bibliography."),
    (
        "bibliography",
        "The list of works, and where they come from.",
    ),
    ("outline", "A table of contents or list of figures."),
    ("running_heading", "The heading current on a page."),
    ("counter", "A number that counts something of your own."),
    ("mark", "A text remembered for headers and footers."),
    ("running", "The text of a mark, in a header or footer."),
    ("quote", "A quotation."),
    ("footnote", "A footnote."),
    ("page_number", "The number of the current page."),
    ("page_count", "The number of pages."),
    ("pad", "Space around content."),
    ("columns", "Content in columns."),
    ("place", "Content placed without taking up room."),
    ("move", "Content drawn at another place."),
    ("rotate", "Content turned by an angle."),
    ("scale", "Content made larger or smaller."),
    ("skew", "Slanted content."),
    ("fit", "Content made smaller until it fits."),
    ("choose", "The first of several versions that fits."),
    ("hide", "Content that keeps its room but is not shown."),
    (
        "field",
        "A field to be filled in by those who open the PDF.",
    ),
    ("redact", "Something blacked out, which is not in the file."),
];

/// Other spellings of element names.
const ALIASES: &[(&str, &str)] = &[
    ("par", "paragraph"),
    ("p", "paragraph"),
    ("text", "span"),
    ("bold", "strong"),
    ("b", "strong"),
    ("italic", "emph"),
    ("em", "emph"),
    ("i", "emph"),
    ("superscript", "super"),
    ("subscript", "sub"),
    ("strikethrough", "strike"),
    ("br", "linebreak"),
    ("vspace", "space"),
    ("v", "space"),
    ("page_break", "pagebreak"),
    ("column_break", "colbreak"),
    ("numbered_list", "enum"),
    ("ordered_list", "enum"),
    ("bullet_list", "list"),
    ("rectangle", "rect"),
    ("img", "image"),
    ("toc", "outline"),
    ("table_of_contents", "outline"),
    ("contents", "outline"),
    ("reference", "ref"),
    ("citation", "cite"),
    ("references", "bibliography"),
    ("blockquote", "quote"),
    ("picture", "image"),
    ("figure-image", "image"),
    ("hr", "divider"),
    ("rule", "divider"),
    ("h1", "heading"),
    ("pagenumber", "page_number"),
    ("pagecount", "page_count"),
    ("padding", "pad"),
    ("formula", "equation"),
    ("inline_math", "math"),
    ("display_math", "equation"),
];

/// Follows `extends` and collects the named styles to merge, base first.
/// The most style layers one element may draw on.
const MAX_STYLE_LAYERS: usize = 64;

fn collect_styles<'a>(
    styles: &'a Map<String, Value>,
    name: &'a str,
    out: &mut Vec<&'a Map<String, Value>>,
    chain: &mut Vec<&'a str>,
    cx: &mut Cx,
) {
    if chain.contains(&name) {
        cx.error(format!("style \"{name}\" extends itself"), None);
        return;
    }
    if chain.len() >= 8 {
        cx.error(
            format!("style \"{name}\" extends other styles more than 8 levels deep"),
            None,
        );
        return;
    }
    if out.len() >= MAX_STYLE_LAYERS {
        if out.len() == MAX_STYLE_LAYERS {
            cx.error(
                format!("more than {MAX_STYLE_LAYERS} styles are combined here"),
                None,
            );
        }
        return;
    }
    let style = match styles.get(name) {
        Some(Value::Object(style)) => style,
        // Reading "styles" has said what is wrong with it.
        Some(_) => return,
        None => {
            let names: Vec<&str> = styles.keys().map(String::as_str).collect();
            // A name of no style at all is most likely one still to be defined.
            let plain = name.chars().count() <= 40 && !name.chars().any(crate::is_hidden);
            let key = if plain { name } else { "<name>" };
            let defined = serde_json::json!({ "styles": { key: { "size": "9pt" } } });
            let define = format!(
                "a style is defined under \"styles\" at the top of the document, as in {}",
                defined
                    .to_string()
                    .strip_prefix('{')
                    .and_then(|t| t.strip_suffix('}'))
                    .unwrap_or_default()
            );
            let hint = match suggest(name, &names) {
                Some(near) => format!("{near}; or {define}"),
                None => define,
            };
            let shown: String = name
                .chars()
                .filter(|c| !crate::is_hidden(*c))
                .take(64)
                .collect();
            let more = if name.chars().count() > 64 { "…" } else { "" };
            cx.error(
                format!("there is no style named \"{shown}{more}\""),
                Some(hint),
            );
            return;
        }
    };
    chain.push(name);
    match style.get("extends") {
        Some(Value::String(base)) => collect_styles(styles, base, out, chain, cx),
        Some(Value::Array(bases)) => {
            for base in bases.iter().filter_map(Value::as_str) {
                collect_styles(styles, base, out, chain, cx);
            }
        }
        _ => {}
    }
    chain.pop();
    out.push(style);
}

/// Merges the default style of the element type, the named styles and the
/// element itself, in this order.
fn merge_styles(tag: &str, map: &Map<String, Value>, cx: &mut Cx) -> Option<Map<String, Value>> {
    static NONE: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    let styles = match cx.styles {
        Some(styles) => styles,
        None if map.contains_key("style") => NONE.get_or_init(Map::new),
        None => return None,
    };
    let mut layers: Vec<&Map<String, Value>> = Vec::new();
    let mut chain: Vec<&str> = Vec::new();
    if let Some(Value::Object(_)) = styles.get(tag) {
        collect_styles(styles, tag, &mut layers, &mut chain, cx);
    }
    let heading_key;
    if tag == "heading" {
        let level = map.get("level").and_then(Value::as_u64).unwrap_or(1);
        let key = format!("heading{level}");
        heading_key = styles.get_key_value(&key);
        if let Some((key, Value::Object(_))) = heading_key {
            collect_styles(styles, key, &mut layers, &mut chain, cx);
        }
    }
    match map.get("style") {
        Some(Value::String(name)) => {
            cx.key("style", |cx| {
                collect_styles(styles, name, &mut layers, &mut chain, cx)
            });
        }
        Some(Value::Array(names)) => {
            for name in names {
                match name.as_str() {
                    Some(name) => cx.key("style", |cx| {
                        collect_styles(styles, name, &mut layers, &mut chain, cx);
                    }),
                    None => cx.key("style", |cx| cx.expected("the name of a style", name)),
                }
            }
        }
        Some(other) => cx.key("style", |cx| cx.expected("the name of a style", other)),
        None => {}
    }
    if layers.is_empty() {
        return None;
    }
    // What the styles add is paid for, so that a large style on many
    // elements cannot multiply a small document.
    let cost: usize = layers.iter().map(|layer| map_weight(layer)).sum();
    if cost > cx.style_room {
        if cx.style_room > 0 {
            cx.style_room = 0;
            cx.error(
                "the styles add too much to the elements of this document",
                Some("keep styles to a few properties".into()),
            );
        }
        return None;
    }
    cx.style_room -= cost;
    // A later layer replaces a property however it is spelled: "par-spacing"
    // on the element beats "par_spacing" in a style.
    let mut merged = Map::new();
    let mut spelled: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut put = |merged: &mut Map<String, Value>, k: &String, v: &Value| {
        if k.contains(['-', '_']) {
            let norm = k.replace('-', "_");
            if let Some(old) = spelled.insert(norm, k.clone())
                && old != *k
            {
                merged.remove(&old);
            }
        }
        merged.insert(k.clone(), v.clone());
    };
    for layer in layers {
        for (k, v) in layer {
            // Content in a style was reported where the style is defined.
            if k != "extends" && !NOT_FOR_STYLES.contains(&k.replace('-', "_").as_str()) {
                put(&mut merged, k, v);
            }
        }
    }
    for (k, v) in map {
        put(&mut merged, k, v);
    }
    Some(merged)
}

/// Properties a style cannot set: they are the content of an element, not
/// its look.
pub const NOT_FOR_STYLES: &[&str] = &[
    "type",
    "style",
    "content",
    "text",
    "rows",
    "items",
    "src",
    "tex",
    "formula",
    "sources",
    "locator",
    "prefix",
    "suffix",
    "path",
    "points",
    "value",
    "values",
    "series",
    "labels",
    "to",
    "label",
    "caption",
    "attribution",
    "title",
    "term",
    "description",
];

fn within_at_most_6(within: u8, cx: &mut Cx) {
    if within > 6 {
        cx.key("within", |cx| {
            cx.error("headings have 1 to 6 levels", None);
        });
    }
}

/// Says so where a table has a list of cells in place of a list of rows, and
/// has it left out, so that not each cell is a problem of its own.
fn flat_rows(m: &Map<String, Value>, cx: &mut Cx) {
    let mut flat = Vec::new();
    for key in ["header", "rows", "footer"] {
        let Some(Value::Array(rows)) = m.get(key) else {
            continue;
        };
        // A row is a list, or an object with "cells".
        let is_text = |v: &Value| matches!(v, Value::String(_) | Value::Number(_));
        let is_cell = |v: &Value| match v {
            Value::Object(m) => !m.contains_key("cells"),
            v => !v.is_array(),
        };
        if !rows.iter().any(is_text) || !rows.iter().all(is_cell) {
            continue;
        }
        let is_short = rows.len() <= 80 && rows.iter().map(value_weight).sum::<usize>() <= 80;
        let row = is_short
            .then(|| Value::Array(rows.clone()).to_string())
            .filter(|row| !row.chars().any(crate::is_hidden))
            .unwrap_or_else(|| "[\"A\", \"B\"]".into());
        cx.key(key, |cx| {
            cx.error(
                format!("\"{key}\" is a list of rows, and each row a list of cells"),
                Some(format!("write [{row}] for one row")),
            );
        });
        flat.push(key);
    }
    cx.skip = flat;
}

/// The one other name under which a property was given, if it is missing under
/// its own.
fn other_name<'v>(
    m: &'v Map<String, Value>,
    name: &str,
    others: &[&'static str],
) -> Option<(&'static str, &'v Value)> {
    if m.contains_key(name) {
        return None;
    }
    let mut found = others.iter().filter_map(|o| Some((*o, m.get(*o)?)));
    found.next().filter(|_| found.next().is_none())
}

/// The padding of the cells of a table.
pub(crate) const TABLE_INSET: Rel = Rel::pt(5.0);

/// Gives a grid gaps where none are said. Its cells have no padding and are as
/// high as their letters, so that without a gap the lines of two rows would
/// run into each other. Where something is drawn the cells are meant to touch:
/// there they get the padding of a table instead, if letters stand at their
/// edges. Where sizes are given it stays as it is.
fn keep_apart(t: &mut Table, m: &Map<String, Value>) {
    /// With more columns the gaps would take much of the room.
    const MOST: usize = 6;
    let is_given = |name: &str| m.get(name).is_some_and(|v| !v.is_null());
    let is_said = |name: &str| is_given(name) || is_given(&name.replace('_', "-"));
    let rows = || t.header.iter().chain(&t.rows).chain(&t.footer);
    // Rows of a given height may touch, if all of them have one.
    let heights = &t.row_heights.0;
    let has_height = |(y, row): (usize, &RowSpec)| {
        // A share is as high as what is in it.
        let is_given = |h: &Sizing| matches!(h, Sizing::Rel(_));
        is_given(&row.0.height) || heights.get(y).is_some_and(is_given)
    };
    let is_high = rows().enumerate().all(has_height);
    let columns = &t.columns.0;
    let count = match columns.len() {
        0 => crate::layout::flow::count_columns(t),
        n => n,
    };
    let is_measured = columns.iter().any(|c| matches!(c, Sizing::Rel(_)))
        || matches!(t.width, Sizing::Rel(width) if width.ratio == 0.0);
    let is_natural = columns.is_empty() || columns.contains(&Sizing::Auto);
    if is_drawn(t) {
        // Rows of a given height have no room to spare.
        // The next row that has, for each row.
        let mut next: Vec<usize> = rows()
            .enumerate()
            .map(|(y, row)| if has_height((y, row)) { usize::MAX } else { y })
            .collect();
        for y in (1..next.len()).rev() {
            next[y - 1] = next[y - 1].min(next[y]);
        }
        let is_low = |y: usize, c: &Cell| next[y] < y.saturating_add(c.rowspan.max(1));
        let is_fixed = |c: &Sizing| matches!(c, Sizing::Rel(width) if width.ratio == 0.0);
        let given = PadGiven::of(m);
        let mut wide = !is_said("column_gutter")
            && !given.across
            && count <= MOST
            && !columns.iter().any(is_fixed);
        let mut tall = !is_said("row_gutter") && !given.down;
        wide &= rows().flat_map(|row| &row.0.cells).any(|c| {
            let sides = [Side::Left, Side::Right];
            !c.0.given.across && sides.iter().any(|s| of_cell(t, &c.0, *s) == Edge::Letters)
        });
        tall &= rows().enumerate().any(|(y, row)| {
            row.0.cells.iter().any(|c| {
                let sides = [Side::Top, Side::Bottom];
                !c.0.given.down
                    && is_low(y, &c.0)
                    && sides.iter().any(|s| of_cell(t, &c.0, *s) == Edge::Letters)
            })
        });
        let pad = |inset: &mut Sides<Rel>, wide: bool, tall: bool| {
            if wide {
                (inset.left, inset.right) = (TABLE_INSET, TABLE_INSET);
            }
            if tall {
                (inset.top, inset.bottom) = (TABLE_INSET, TABLE_INSET);
            }
        };
        let own = t.inset.unwrap_or(Sides::splat(Rel::ZERO));
        let mut inset = own;
        pad(&mut inset, wide, tall);
        let lows: Vec<Vec<bool>> = rows()
            .enumerate()
            .map(|(y, row)| row.0.cells.iter().map(|c| is_low(y, &c.0)).collect())
            .collect();
        t.inset = Some(inset);
        if tall {
            t.apart = Apart::Within;
        }
        let rows = t.header.iter_mut().chain(&mut t.rows).chain(&mut t.footer);
        for (row, lows) in rows.zip(lows) {
            for (cell, is_low) in row.0.cells.iter_mut().zip(lows) {
                let cell = &mut cell.0;
                // What a cell says of one direction leaves the other open.
                match &mut cell.inset {
                    Some(inset) => {
                        let (wide, tall) = (wide && !cell.given.across, tall && !cell.given.down);
                        pad(inset, wide, tall && is_low);
                    }
                    None if !is_low => {
                        let mut inset = own;
                        pad(&mut inset, wide, false);
                        cell.inset = Some(inset);
                    }
                    None => {}
                }
            }
        }
        return;
    }
    if !is_said("row_gutter") && !is_high {
        t.row_gutter = Rel::em(0.65);
        t.apart = Apart::Between;
    }
    if !is_said("column_gutter") && is_natural && !is_measured && count <= MOST {
        t.column_gutter = Rel::em(1.0);
    }
}

/// Whether a grid draws or pads its cells, or holds nothing but shapes.
fn is_drawn(t: &Table) -> bool {
    use crate::apart::{has_line as sides, is_filled as fill, is_line as line};
    let pads = |inset: &Option<Sides<Rel>>| {
        let is_some = |s: &Sides<Rel>| {
            [s.left, s.top, s.right, s.bottom]
                .iter()
                .any(|r| !r.is_zero())
        };
        inset.as_ref().is_some_and(is_some)
    };
    let lines = t.stroke.as_ref().is_some_and(|s| {
        let l = &s.lines;
        let places = [
            &l.outer, &l.rows, &l.columns, &l.header, &l.footer, &l.top, &l.bottom,
        ];
        line(&s.all) || places.into_iter().any(line)
    });
    let f = &t.fill;
    if lines
        || !t.rules.is_empty()
        || pads(&t.inset)
        || [&f.all, &f.odd, &f.even, &f.header, &f.footer]
            .into_iter()
            .any(fill)
    {
        return true;
    }
    let rows = || t.header.iter().chain(&t.rows).chain(&t.footer);
    let cells = || rows().flat_map(|row| &row.0.cells).map(|c| &c.0);
    let is_empty = |node: &Node| matches!(node, Node::Text(text) if text.is_empty());
    let is_shape = |node: &Node| match node {
        Node::Rect(_) | Node::Ellipse(_) | Node::Polygon(_) | Node::Curve(_) => true,
        Node::Block(b) => fill(&b.fill) || sides(&b.stroke),
        // A cell without words.
        Node::Par(p) => p.text.0.iter().all(is_empty),
        node => is_empty(node),
    };
    rows().any(|row| fill(&row.0.fill))
        || cells().any(|c| pads(&c.inset) || fill(&c.fill) || sides(&c.stroke))
        || cells().any(|c| !c.content.0.is_empty())
            && cells().all(|c| c.content.0.iter().all(is_shape))
}

/// Whether a place in a table lies within what one of its cells holds. A
/// fault anywhere else may have left out a row, a cell or a column.
fn is_within_cell(path: &str) -> bool {
    let mut steps = path.split('/').skip(1);
    let is_part = matches!(steps.next(), Some("header" | "rows" | "footer"));
    let _row = steps.next();
    if steps.next() == Some("cells") {
        steps.next();
    }
    // The next one is a property of the cell or its first element.
    is_part && steps.count() >= 2
}

/// Finds rows with cells that no column is left for. They would be lost.
fn crowded_rows(t: &Table, cx: &mut Cx) {
    let ncols = match t.columns.0.len() {
        0 => crate::layout::flow::count_columns(t),
        n => n,
    };
    let sections = [
        ("header", &t.header),
        ("rows", &t.rows),
        ("footer", &t.footer),
    ];
    let nrows: usize = sections.iter().map(|(_, rows)| rows.len()).sum();
    if nrows.saturating_mul(ncols) > crate::layout::grid::MAX_CELLS {
        // The layout refuses it.
        return;
    }
    for (key, rows) in sections {
        // Up to which row each column is taken by cells from above.
        let mut taken = vec![0usize; ncols];
        for (y, row) in rows.iter().enumerate() {
            // No cell reaches over the edge of a heading within the table.
            if y > 0 && rows[y - 1].0.header != row.0.header {
                taken.fill(0);
            }
            let above = taken.iter().filter(|end| **end > y).count();
            let cells = &row.0.cells;
            let mut x = 0;
            let mut fault = None;
            for (i, cell) in cells.iter().enumerate() {
                let cell = &cell.0;
                if let Some(column) = cell.column {
                    let free = |x: usize| taken.get(x).is_some_and(|end| *end <= y);
                    if !column.checked_sub(1).is_some_and(free) {
                        fault.get_or_insert_with(|| (
                            format!(
                                "a cell of this row is for column {column}, which is taken or does not exist; the table has {}",
                                counted(ncols, "column")
                            ),
                            "columns count from 1, and each holds one cell of a row".to_owned(),
                        ));
                        continue;
                    }
                    x = column - 1;
                }
                while x < ncols && taken[x] > y {
                    x += 1;
                }
                if x >= ncols {
                    let reach = match above {
                        0 => String::new(),
                        n => format!(", {n} of them taken by cells from rows above"),
                    };
                    let wanted: usize =
                        cells[i..].iter().map(|c| c.0.colspan.min(MAX_TRACKS)).sum();
                    let wanted = ncols.saturating_add(wanted);
                    let hint = if wanted > MAX_TRACKS {
                        format!(
                            "a table has at most {MAX_TRACKS} columns: take cells out of this row"
                        )
                    } else if cells.iter().any(|c| c.0.column.is_some()) {
                        "give each cell a \"column\" that is free, or take cells out of this row"
                            .to_owned()
                    } else if t.columns.0.is_empty() {
                        format!("write \"columns\": {wanted} for this row, or take cells out of it")
                    } else {
                        "add to \"columns\", or take cells out; where a row has fewer cells than others, a cell can cover several columns with \"colspan\"".to_owned()
                    };
                    fault.get_or_insert_with(|| {
                        (
                            format!(
                                "this row has {}, but the table has {}{reach}",
                                counted(cells.len(), "cell"),
                                counted(ncols, "column")
                            ),
                            hint,
                        )
                    });
                    break;
                }
                for _ in 0..cell.colspan {
                    if x >= ncols || taken[x] > y {
                        break;
                    }
                    taken[x] = y.saturating_add(cell.rowspan.max(1));
                    x += 1;
                }
            }
            if let Some((message, hint)) = fault {
                cx.key(key, |cx| cx.index(y, |cx| cx.error(message, Some(hint))));
            }
        }
    }
}

fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn value_weight(v: &Value) -> usize {
    match v {
        Value::String(s) => 1 + s.len(),
        Value::Array(a) => 1 + a.iter().map(value_weight).sum::<usize>(),
        Value::Object(m) => 1 + map_weight(m),
        _ => 1,
    }
}

fn map_weight(m: &Map<String, Value>) -> usize {
    m.iter().map(|(k, v)| k.len() + value_weight(v)).sum()
}

impl Node {
    fn decode_tagged(tag: &str, m: &Map<String, Value>, cx: &mut Cx) -> Option<Self> {
        if SPAN_KINDS.contains(&tag) {
            let mut span: Span = decode_map(m, cx);
            span.kind = tag.to_owned();
            return Some(Self::Span(Box::new(span)));
        }
        Some(match tag {
            "paragraph" => Self::Par(Box::new(decode_map(m, cx))),
            "heading" => {
                let mut h: Heading = decode_map(m, cx);
                h.serial = Serial(cx.serial());
                if !(1..=6).contains(&h.level) {
                    cx.key("level", |cx| {
                        cx.error("the level of a heading is from 1 to 6", None);
                    });
                    return None;
                }
                Self::Heading(Box::new(h))
            }
            "link" => {
                let mut l: Link = decode_map(m, cx);
                if l.text.0.is_empty() {
                    l.text = Inline(vec![Self::Text(l.to.clone())]);
                }
                Self::Link(Box::new(l))
            }
            "linebreak" => Self::Linebreak(decode_map(m, cx)),
            "space" => Self::Space(Box::new(decode_map(m, cx))),
            "pagebreak" => Self::Pagebreak(Box::new(decode_map(m, cx))),
            "colbreak" => Self::Colbreak(decode_map(m, cx)),
            "flush" => Self::Flush(decode_map(m, cx)),
            "block" => Self::Block(Box::new(decode_map(m, cx))),
            "box" => Self::InlineBox(Box::new(decode_map(m, cx))),
            "stack" => Self::Stack(Box::new(decode_map(m, cx))),
            "table" | "grid" => {
                let before = cx.count();
                flat_rows(m, cx);
                let mut t: Table = decode_map(m, cx);
                // Rows that could not be read are not there to be counted.
                // Where the number of columns is given, faults within what the
                // cells hold are not in the way.
                let table = cx.pointer();
                if cx.count() == before
                    || !t.columns.0.is_empty()
                        && cx.all_since(before, |path| {
                            path.strip_prefix(&table).is_some_and(is_within_cell)
                        })
                {
                    crowded_rows(&t, cx);
                }
                for (key, rows) in [("header", &t.header), ("footer", &t.footer)] {
                    for (i, row) in rows.iter().enumerate() {
                        if row.0.header.is_some() {
                            cx.key(key, |cx| {
                                cx.index(i, |cx| {
                                    cx.key("header", |cx| {
                                        cx.error(
                                            "only a row in \"rows\" can be a heading of the rows after it",
                                            None,
                                        );
                                    });
                                });
                            });
                        }
                    }
                }
                t.grid = tag == "grid";
                if t.grid {
                    keep_apart(&mut t, m);
                }
                t.serial = Serial(cx.serial());
                let odd = |r: &Rule| r.under.is_some() == r.after.is_some();
                if cx.is_ok() && t.rules.iter().any(odd) {
                    cx.key("rules", |cx| {
                        cx.error(
                            "a rule stands either \"under\" a row or \"after\" a column",
                            None,
                        );
                    });
                }
                Self::Table(Box::new(t))
            }
            "list" => Self::List(Box::new(decode_map(m, cx))),
            "enum" => {
                let l: Enum = decode_map(m, cx);
                let below = |n: i64| n < 0;
                if below(l.start) || l.items.iter().filter_map(|i| i.number).any(below) {
                    cx.error("the items of a list are numbered from 0 upwards", None);
                }
                Self::Enum(Box::new(l))
            }
            "terms" => Self::Terms(Box::new(decode_map(m, cx))),
            "line" => Self::Line(Box::new(decode_map(m, cx))),
            "divider" => Self::Line(Box::new(decode_map(m, cx))),
            "rect" => Self::Rect(Box::new(decode_map(m, cx))),
            "image" => {
                let image: Image = decode_map(m, cx);
                if image.page.is_some() && image.pages.is_some() {
                    cx.key("pages", |cx| {
                        cx.error("a picture has either `page` or `pages`", None)
                    });
                }
                if cx.pictures.is_some() {
                    let one = crate::layout::faults::Placed {
                        place: cx.pointer(),
                        src: image.src.clone(),
                        page: image.page,
                        pages: image.pages.clone(),
                        fields: image.fields,
                        is_choice: cx.in_choice,
                    };
                    cx.pictures.get_or_insert_default().push(one);
                }
                Self::Image(Box::new(image))
            }
            "chart" => {
                let chart: Chart = decode_map(m, cx);
                if let Err((key, message)) = chart.check() {
                    cx.key(key, |cx| cx.error(message, None));
                    return None;
                }
                Self::Chart(Box::new(chart))
            }
            "diagram" => {
                let d: Diagram = decode_map(m, cx);
                if !matches!(m.get("source"), Some(Value::String(_) | Value::Object(_))) {
                    return None;
                }
                match crate::diagram::Parsed::read(&d.source, cx.until) {
                    Ok(parsed) => Self::Diagram(Box::new(d), std::sync::Arc::new(parsed)),
                    Err(message) => {
                        cx.key("source", |cx| cx.error(message, None));
                        return None;
                    }
                }
            }
            "barcode" => {
                let b: Barcode = decode_map(m, cx);
                // A value that is missing or no text was reported already.
                if !m.get("value").is_some_and(Value::is_string) {
                    return None;
                }
                if b.shape == BarcodeShape::Rectangle
                    && !matches!(b.kind, BarcodeKind::DataMatrix | BarcodeKind::Gs1DataMatrix)
                {
                    let text = "only \"datamatrix\" and \"gs1-datamatrix\" can be a rectangle";
                    cx.key("shape", |cx| cx.error(text, None));
                    return None;
                }
                // That there are too many was said already.
                let room = cx.barcode_room?;
                let symbol = match b.symbol() {
                    Ok(symbol) => symbol,
                    Err(message) => {
                        cx.key("value", |cx| cx.error(message, None));
                        return None;
                    }
                };
                let Some(left) = room.checked_sub(symbol.cost()) else {
                    cx.barcode_room = None;
                    cx.error("the document has too many codes to scan", None);
                    return None;
                };
                cx.barcode_room = Some(left);
                Self::Barcode(Box::new(b), std::sync::Arc::new(symbol))
            }
            "title" => {
                let mut t: Title = decode_map(m, cx);
                if t.text.is_none() && !m.contains_key("text") {
                    match cx.title {
                        Some(title) => t.text = Some(Inline(vec![Node::Text(title.into())])),
                        None => cx.error(
                            "the title has no text, and info has no title",
                            Some("set \"text\" here or \"title\" in \"info\"".into()),
                        ),
                    }
                }
                Self::Title(Box::new(t))
            }
            "code" => {
                let c: Code = decode_map(m, cx);
                if !(1..=32).contains(&c.tab) {
                    cx.key("tab", |cx| cx.error("a tab is 1 to 32 columns wide", None));
                    return None;
                }
                Self::Code(Box::new(c))
            }
            "math" => {
                let e: InlineMath = decode_map(m, cx);
                let formula = read_formula(&e.tex, &e.formula, m, cx)?;
                if formula
                    .lines
                    .iter()
                    .any(|l| l.label.is_some() || l.tag.is_some())
                {
                    cx.error(
                        "a formula in a line of text has no label and no tag",
                        Some("use an \"equation\"".into()),
                    );
                }
                Self::Math(Box::new(e), formula)
            }
            "equation" => {
                let mut e: Equation = decode_map(m, cx);
                e.serial = Serial(cx.serial());
                within_at_most_6(e.within, cx);
                let formula = read_formula(&e.tex, &e.formula, m, cx)?;
                let named = |l: &crate::math::LineMark| l.label.is_some() || l.tag.is_some();
                if !e.number_lines && formula.lines.iter().any(named) {
                    let key = if m.contains_key("tex") {
                        "tex"
                    } else {
                        "formula"
                    };
                    cx.key(key, |cx| cx.error(
                        "labels and tags of lines need numbers of lines",
                        Some("set \"number-lines\": true; for the formula as a whole use \"label\" and \"numbering\" of the equation".into()),
                    ));
                }
                if e.number_lines && e.label.is_some() {
                    cx.key("label", |cx| {
                        cx.error(
                            "with \"number-lines\" every line has a label of its own",
                            Some("write \\label{…} in the line".into()),
                        );
                    });
                }
                Self::Equation(Box::new(e), formula)
            }
            "repeat" => Self::Repeat(Box::new(decode_map(m, cx))),
            "figure" => {
                let mut f: Figure = decode_map(m, cx);
                f.serial = Serial(cx.serial());
                within_at_most_6(f.within, cx);
                Self::Figure(Box::new(f))
            }
            "ref" => Self::Ref(Box::new(decode_map(m, cx))),
            "outline" => {
                let mut o: Outline = decode_map(m, cx);
                o.heading = TitleStyle::of(1, cx);
                Self::Outline(Box::new(o))
            }
            "cite" => {
                let mut c: Cite = decode_map(m, cx);
                c.serial = Serial(cx.serial());
                let extra = c.locator.is_some() || c.prefix.is_some() || c.suffix.is_some();
                match &mut c.to.0[..] {
                    [one] if extra => {
                        if c.locator.is_some() {
                            one.locator.clone_from(&c.locator);
                            one.locator_kind = c.locator_kind;
                        }
                        one.prefix = c.prefix.clone().or(one.prefix.take());
                        one.suffix = c.suffix.clone().or(one.suffix.take());
                    }
                    [_, _, ..] if extra => cx.error(
                        "\"locator\", \"prefix\" and \"suffix\" belong to one work",
                        Some("write them into \"to\": [{\"key\": \"a\", \"locator\": \"12\"}, \"b\"]".into()),
                    ),
                    [] if m.get("to").is_some_and(Value::is_array) && cx.is_ok() => {
                        cx.key("to", |cx| cx.error("the citation names no work", None));
                    }
                    _ => {}
                }
                Self::Cite(Box::new(c))
            }
            "bibliography" => {
                let mut b: Bibliography = decode_map(m, cx);
                b.serial = Serial(cx.serial());
                b.heading = TitleStyle::of(b.level.clamp(1, 6), cx);
                if std::mem::replace(&mut cx.has_sources, true) {
                    cx.error(
                        "a document has one bibliography",
                        Some("put all sources into the first one".into()),
                    );
                }
                Self::Bibliography(Box::new(b))
            }
            "running_heading" => Self::RunningHeading(Box::new(decode_map(m, cx))),
            "counter" => {
                let mut c: Counter = decode_map(m, cx);
                c.serial = Serial(cx.serial());
                if !(1..=6).contains(&c.level) {
                    cx.key("level", |cx| {
                        cx.error("the level of a counter is from 1 to 6", None);
                    });
                }
                within_at_most_6(c.within, cx);
                if matches!(c.name.as_str(), "page" | "pages") {
                    cx.key("name", |cx| {
                        cx.error(
                            "pages are not counted this way",
                            Some("use \"page_number\" to show the number, and \"number\" of a \"pagebreak\" to change it".into()),
                        );
                    });
                }
                if c.total && (c.set.is_some() || c.label.is_some()) {
                    cx.error("a total neither counts nor has a label", None);
                }
                Self::Counter(Box::new(c))
            }
            "mark" => {
                let mut mark: Mark = decode_map(m, cx);
                mark.serial = Serial(cx.serial());
                Self::Mark(Box::new(mark))
            }
            "running" => Self::Running(Box::new(decode_map(m, cx))),
            "quote" => Self::Quote(Box::new(decode_map(m, cx))),
            "footnote" => {
                let mut note: Footnote = decode_map(m, cx);
                note.serial = Serial(cx.serial());
                within_at_most_6(note.within, cx);
                Self::Footnote(Box::new(note))
            }
            "ellipse" | "circle" => {
                let mut e: Ellipse = decode_map(m, cx);
                e.circle = tag == "circle";
                Self::Ellipse(Box::new(e))
            }
            "polygon" => {
                let p: Polygon = decode_map(m, cx);
                match (&p.points, p.sides) {
                    (Some(points), None) if points.len() >= 2 => {}
                    (Some(_), None) => {
                        cx.key("points", |cx| {
                            cx.error("a polygon has at least two points", None);
                        });
                        return None;
                    }
                    (None, Some(3..=1000)) => {}
                    (None, Some(_)) => {
                        cx.key("sides", |cx| {
                            cx.error("a polygon has 3 to 1000 equal sides", None);
                        });
                        return None;
                    }
                    _ => {
                        // A value that could not be read was reported already.
                        if m.contains_key("points") == m.contains_key("sides") {
                            cx.error("a polygon needs either \"points\" or \"sides\"", None);
                        }
                        return None;
                    }
                }
                Self::Polygon(Box::new(p))
            }
            "curve" => {
                let c: Curve = decode_map(m, cx);
                if let Some(view) = &c.view
                    && !(view.len() == 2 && view.iter().all(|l| l.abs > 0.0 && l.em == 0.0))
                {
                    cx.key("view", |cx| {
                        cx.error("the view is a width and a height above zero", None);
                    });
                    return None;
                }
                Self::Curve(Box::new(c))
            }
            "page_number" => {
                let mut n: PageNumber = decode_map(m, cx);
                n.serial = Serial(cx.serial());
                Self::PageNumber(n)
            }
            "page_count" => Self::PageCount(decode_map(m, cx)),
            "pad" => Self::Pad(Box::new(decode_map(m, cx))),
            "columns" => {
                let c: Columns = decode_map(m, cx);
                if !(1..=16).contains(&c.count) {
                    cx.key("count", |cx| cx.error("there can be 1 to 16 columns", None));
                    return None;
                }
                Self::Columns(Box::new(c))
            }
            "place" => Self::Place(Box::new(decode_map(m, cx))),
            "move" => Self::Move(Box::new(decode_map(m, cx))),
            "rotate" => Self::Rotate(Box::new(decode_map(m, cx))),
            "scale" => {
                let s: Scale = decode_map(m, cx);
                if s.x.is_none() && s.y.is_none() {
                    cx.error("scale needs \"x\", \"y\" or both", None);
                    return None;
                }
                Self::Scale(Box::new(s))
            }
            "skew" => Self::Skew(Box::new(decode_map(m, cx))),
            "fit" => {
                let f: Fit = decode_map(m, cx);
                tried_once(&f.content, cx);
                Self::Fit(Box::new(f))
            }
            "choose" => {
                let outside = std::mem::replace(&mut cx.in_choice, true);
                let c: Choose = decode_map(m, cx);
                cx.in_choice = outside;
                if c.options.is_empty() || c.options.len() > 16 {
                    cx.error("there are 1 to 16 \"options\" to choose from", None);
                    return None;
                }
                for option in &c.options {
                    tried_once(option, cx);
                    only_here(option, "one of several versions", cx);
                }
                Self::Choose(Box::new(c))
            }
            "hide" => Self::Hide(Box::new(decode_map(m, cx))),
            "field" => {
                let field: crate::field::Field = decode_map(m, cx);
                if cx.is_ok() {
                    field.check(cx);
                }
                Self::Field(Box::new(field))
            }
            "redact" => {
                let before = cx.pictures.as_ref().map(Vec::len);
                let redact: Redact = decode_map(m, cx);
                // What is blacked out is not looked at any more.
                if let (false, Some(all), Some(n)) = (redact.shown, &mut cx.pictures, before) {
                    all.truncate(n);
                }
                return redact.shown_as(cx);
            }
            _ => {
                let mut names: Vec<&str> = ELEMENTS.iter().map(|(n, _)| *n).collect();
                names.extend(SPAN_KINDS);
                names.push("divider");
                cx.key("type", |cx| {
                    cx.error(
                        format!("\"{tag}\" is not a known element"),
                        suggest(tag, &names),
                    );
                });
                return None;
            }
        })
    }
}

/// Content that is set several times to find out its size holds no other of
/// that kind: the work would double with every level.
fn tried_once(content: &Content, cx: &mut Cx) {
    let tried = &mut |n: &Node| matches!(n, Node::Fit(_) | Node::Choose(_));
    if crate::layout::pages::any(&content.0, tried) {
        cx.error("\"fit\" and \"choose\" cannot hold each other", None);
    }
}

/// Of several versions one is shown. What is counted or referred to would
/// be there for all of them.
pub(crate) fn only_here(content: &Content, place: &str, cx: &mut Cx) {
    let mut counted = None;
    crate::layout::pages::walk(&content.0, &mut |n| {
        let name = match n {
            Node::Heading(_) => "heading",
            Node::Title(_) => "title",
            Node::Figure(_) => "figure",
            Node::Footnote(_) => "footnote",
            Node::Cite(_) => "cite",
            Node::Bibliography(_) => "bibliography",
            Node::Outline(_) => "outline",
            Node::Counter(_) => "counter",
            Node::Mark(_) => "mark",
            Node::Equation(e, _)
                if e.numbering.is_some() || e.label.is_some() || e.number_lines =>
            {
                "equation with a number"
            }
            Node::Table(t) if t.label.is_some() => "table with a label",
            _ => return,
        };
        counted.get_or_insert(name);
    });
    if let Some(name) = counted {
        let a = if name.starts_with(['e', 'o']) {
            "an"
        } else {
            "a"
        };
        cx.error(
            format!("{a} {name} cannot stand in {place}"),
            Some("put it before or after".into()),
        );
    }
}

/// What stands in a tile is drawn once, not anew for every page.
pub(crate) fn no_pages(content: &Content, place: &str, cx: &mut Cx) {
    let mut found = None;
    crate::layout::pages::walk(&content.0, &mut |n| {
        if let Node::PageNumber(_) = n {
            found.get_or_insert("page_number");
        } else if let Node::PageCount(_) = n {
            found.get_or_insert("page_count");
        }
    });
    if let Some(name) = found {
        cx.error(
            format!("a {name} cannot stand in {place}, which looks the same on every page"),
            Some("write it into the header, the footer or the background of the page".into()),
        );
    }
}

impl Decode for Node {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let map = match v {
            Value::String(s) => return Some(Self::Text(s.clone())),
            Value::Object(map) => map,
            _ => {
                cx.expected("an element (an object with a \"type\")", v);
                return None;
            }
        };
        let tag = match map.get("type") {
            Some(Value::String(t)) => t.to_ascii_lowercase().replace('-', "_"),
            Some(other) => {
                cx.key("type", |cx| cx.expected("the name of an element", other));
                return None;
            }
            None => {
                cx.error(
                    "the element has no \"type\"",
                    Some("add for example \"type\": \"paragraph\"".into()),
                );
                return None;
            }
        };
        let tag = ALIASES
            .iter()
            .find(|(a, _)| *a == tag)
            .map_or(tag.as_str(), |(_, t)| *t);
        // A form of chart in place of the element.
        let mut chart = None;
        if map.contains_key("series") && !map.contains_key("kind") {
            let form = tag.replace('_', "-");
            if ChartKind::NAMES.contains(&form.as_str()) {
                cx.note(
                    "a form of chart as \"type\" is read as \"type\": \"chart\" with that \"kind\"",
                );
                let mut map = map.clone();
                map.insert("type".into(), "chart".into());
                map.insert("kind".into(), form.into());
                chart = Some(map);
            }
        }
        let (tag, map) = chart.as_ref().map_or((tag, map), |map| ("chart", map));
        // Looked at before a style adds what the element does not say.
        let mut amount = None;
        let mut without = None;
        if tag == "space"
            && let Some((name, v)) = other_name(map, "amount", &["size", "height"])
        {
            cx.note(match name {
                "size" => "\"size\" of a space is read as \"amount\", which is its name",
                _ => "\"height\" of a space is read as \"amount\", which is its name",
            });
            amount = cx.key(name, |cx| crate::geom::Spacing::decode(v, cx));
            let mut map = map.clone();
            map.remove(name);
            without = Some(map);
        }
        let map = without.as_ref().unwrap_or(map);
        let merged = merge_styles(tag, map, cx);
        let map = merged.as_ref().unwrap_or(map);
        let mut node = cx.nested(|cx| Self::decode_tagged(tag, map, cx));
        if let (Some(Self::Space(space)), Some(amount)) = (&mut node, amount) {
            space.amount = amount;
        }
        node
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("Element", |defs| {
            let mut variants = Vec::new();
            let mut add = |name: &str, schema: Value, defs: &mut Defs| {
                let _ = defs;
                variants.push(json!({
                    "allOf": [
                        { "type": "object", "properties": { "type": { "const": name } }, "required": ["type"] },
                        schema
                    ]
                }));
            };
            macro_rules! el {
                ($name:literal, $ty:ty) => {{
                    let s = <$ty>::schema(defs);
                    add($name, s, defs);
                }};
            }
            el!("paragraph", Par);
            el!("heading", Heading);
            for kind in SPAN_KINDS {
                let s = Span::schema(defs);
                add(kind, s, defs);
            }
            el!("link", Link);
            el!("linebreak", Linebreak);
            el!("space", Space);
            el!("pagebreak", Pagebreak);
            el!("colbreak", Colbreak);
            el!("flush", Flush);
            el!("block", Block);
            el!("box", InlineBox);
            el!("stack", Stack);
            el!("table", Table);
            el!("grid", Table);
            el!("list", List);
            el!("enum", Enum);
            el!("terms", Terms);
            el!("line", Line);
            el!("divider", Line);
            el!("rect", Rect);
            el!("ellipse", Ellipse);
            el!("circle", Ellipse);
            el!("polygon", Polygon);
            el!("curve", Curve);
            el!("image", Image);
            el!("title", Title);
            el!("code", Code);
            el!("barcode", Barcode);
            el!("diagram", Diagram);
            el!("chart", Chart);
            el!("math", InlineMath);
            el!("equation", Equation);
            el!("repeat", Repeat);
            el!("figure", Figure);
            el!("ref", Ref);
            el!("cite", Cite);
            el!("bibliography", Bibliography);
            el!("outline", Outline);
            el!("running_heading", RunningHeading);
            el!("counter", Counter);
            el!("mark", Mark);
            el!("running", Running);
            el!("quote", Quote);
            el!("footnote", Footnote);
            el!("page_number", PageNumber);
            el!("page_count", PageCount);
            el!("pad", Pad);
            el!("columns", Columns);
            el!("place", Place);
            el!("move", Move);
            el!("rotate", Rotate);
            el!("scale", Scale);
            el!("skew", Skew);
            el!("fit", Fit);
            el!("choose", Choose);
            el!("hide", Hide);
            el!("redact", Redact);
            el!("field", crate::field::Field);
            defs.refine("Choose", "options", json!({ "minItems": 1, "maxItems": 16 }));
            let one = |a: &str, b: &str| json!({ "required": [a], "not": { "required": [b] } });
            // Null is the same as nothing.
            let given = |a: &str, b: &str| {
                json!({
                    "required": [a],
                    "properties": { a: { "not": { "type": "null" } }, b: { "type": "null" } }
                })
            };
            defs.refine(
                "Rule",
                "",
                json!({ "oneOf": [given("under", "after"), given("after", "under")] }),
            );
            for name in ["InlineMath", "Equation"] {
                defs.refine(
                    name,
                    "",
                    json!({ "oneOf": [one("tex", "formula"), one("formula", "tex")] }),
                );
            }
            json!({
                "description": "An element. Every element may also carry \"style\": the name of a style, or an array of names.",
                "oneOf": variants
            })
        })
    }
}

// ---------------------------------------------------------------------------
// Page and document
// ---------------------------------------------------------------------------

/// The margins of a page: `auto`, one length, or lengths per side. Beside
/// `left` and `right` the sides `inside` and `outside` are understood for
/// documents that are bound.
#[derive(Debug, Clone, PartialEq, Default, Copy)]
pub struct Margin {
    /// Left, top, right and bottom; `None` is the automatic margin.
    pub sides: Sides<Option<Rel>>,
    /// Whether left and right were given as inside and outside.
    pub two_sided: bool,
    /// Which sides were given.
    pub given: Sides<bool>,
}

impl Margin {
    /// These margins with those sides changed that `by` gives.
    pub fn changed(self, by: &Self) -> Self {
        let pick = |given: bool, new, old| if given { new } else { old };
        Self {
            sides: Sides {
                left: pick(by.given.left, by.sides.left, self.sides.left),
                top: pick(by.given.top, by.sides.top, self.sides.top),
                right: pick(by.given.right, by.sides.right, self.sides.right),
                bottom: pick(by.given.bottom, by.sides.bottom, self.sides.bottom),
            },
            two_sided: if by.given.left || by.given.right {
                by.two_sided
            } else {
                self.two_sided
            },
            given: Sides::splat(true),
        }
    }
}

impl Decode for Margin {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        fn one(v: &Value, cx: &mut Cx) -> Option<Option<Rel>> {
            if v.as_str() == Some("auto") {
                Some(None)
            } else {
                Rel::decode(v, cx).map(Some)
            }
        }
        let Value::Object(map) = v else {
            return one(v, cx).map(|m| Self {
                sides: Sides::splat(m),
                two_sided: false,
                given: Sides::splat(true),
            });
        };
        let mut out = Self::default();
        const KEYS: &[&str] = &[
            "rest", "x", "y", "left", "top", "right", "bottom", "inside", "outside",
        ];
        for key in KEYS {
            let Some(fv) = map.get(*key) else { continue };
            let Some(x) = cx.key(key, |cx| one(fv, cx)) else {
                continue;
            };
            match *key {
                "rest" => {
                    out.sides = Sides::splat(x);
                    out.given = Sides::splat(true);
                }
                "x" => {
                    (out.given.left, out.given.right) = (true, true);
                    out.sides.left = x;
                    out.sides.right = x;
                }
                "y" => {
                    (out.given.top, out.given.bottom) = (true, true);
                    out.sides.top = x;
                    out.sides.bottom = x;
                }
                "left" => {
                    out.sides.left = x;
                    out.given.left = true;
                }
                "top" => {
                    out.sides.top = x;
                    out.given.top = true;
                }
                "right" => {
                    out.sides.right = x;
                    out.given.right = true;
                }
                "bottom" => {
                    out.sides.bottom = x;
                    out.given.bottom = true;
                }
                "inside" => {
                    out.sides.left = x;
                    out.given.left = true;
                    out.two_sided = true;
                }
                _ => {
                    out.sides.right = x;
                    out.given.right = true;
                    out.two_sided = true;
                }
            }
        }
        for key in map.keys() {
            if !KEYS.contains(&key.as_str()) {
                cx.key(key, |cx| {
                    cx.error(format!("unknown side \"{key}\""), suggest(key, KEYS));
                });
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        let item = Rel::schema(defs);
        json!({
            "description": "Page margins: \"auto\", one length for all sides, or an object with left, top, right, bottom, x, y, rest, and inside and outside for bound documents.",
            "anyOf": [item, { "const": "auto" }, { "type": "object" }]
        })
    }
}

keyword! {
    /// On which side a document is bound.
    pub enum Binding { Auto = "auto", Left = "left", Right = "right" }
}

object! {
    /// The setup of the pages.
    pub struct PageSetup {
        /// A paper size by name, such as "a4", "a5", "us-letter" or "us-legal".
        pub paper: Option<String>,
        /// The width of the page; overrides the paper size.
        pub width: Option<Length>,
        /// The height of the page, or "auto" for a page as high as its content.
        pub height: Option<Sizing>,
        /// Whether the page is turned to landscape.
        pub landscape: bool,
        /// The margins.
        pub margin: Margin,
        /// On which side the document is bound; matters with inside and outside margins.
        pub binding: Binding,
        /// The number of text columns.
        pub columns: usize = 1,
        /// The gap between text columns.
        pub column_gutter: Rel = Rel::ratio(0.04),
        /// The colour of the paper.
        pub fill: Fill,
        /// The header, set in the top margin of every page.
        pub header: Option<Content>,
        /// The footer, set in the bottom margin of every page.
        pub footer: Option<Content>,
        /// How far above the text area the header ends.
        pub header_ascent: Rel = Rel::ratio(0.3),
        /// How far below the text area the footer starts.
        pub footer_descent: Rel = Rel::ratio(0.3),
        /// A page number pattern, such as "1", "i" or "1 / 1". Shown in the footer if there is none.
        pub numbering: Option<String>,
        /// Where the page number stands.
        pub number_align: Align,
        /// Content behind the page.
        pub background: Option<Content>,
        /// Content in front of the page.
        pub foreground: Option<Content>,
        /// Words that lie large across the page, such as "Draft": a text, or an object with text, angle, front and text properties.
        pub watermark: Option<Watermark>,
    }
}

object! {
    /// Information about the document, stored in the file.
    pub struct Info {
        /// The title.
        pub title: Option<String>,
        /// The authors.
        pub author: OneOrMany<String>,
        /// What the document is about.
        pub subject: Option<String>,
        /// Keywords.
        pub keywords: OneOrMany<String>,
        /// The date as "2026-01-31" or "2026-01-31T12:00:00Z". No date is stored by default, so that the same input gives the same file.
        pub date: Option<String>,
    }
}

keyword! {
    /// A standard the PDF is written to.
    pub enum PdfStandard {
        A1b = "a-1b", A1a = "a-1a", A2b = "a-2b", A2u = "a-2u", A2a = "a-2a",
        A3b = "a-3b", A3u = "a-3u", A3a = "a-3a", A4 = "a-4", A4f = "a-4f", A4e = "a-4e",
        Ua1 = "ua-1"
    }
}

keyword! {
    /// A version of PDF.
    pub enum PdfVersion { V14 = "1.4", V15 = "1.5", V16 = "1.6", V17 = "1.7", V20 = "2.0" }
}

keyword! {
    /// What a file attached to a PDF is to the document.
    pub enum Relation {
        Unspecified = "unspecified",
        Source = "source",
        Data = "data",
        Alternative = "alternative",
        Supplement = "supplement",
    }
}

object! {
    /// A file that travels inside the PDF.
    pub struct Attachment {
        /// The file: the name of a file handed over, or a data: address.
        pub file: String,
        /// The name readers see. By default the name of the file; a data: address needs one.
        pub name: Option<String>,
        /// What the file is, in words. By default its name.
        pub description: Option<String>,
        /// The media type, such as "text/csv". By default told from the name.
        pub media_type: Option<String>,
        /// What the file is to the document: the "source" it was made from, "data" shown in it, an "alternative" form of it, or a "supplement" to it.
        pub relation: Relation,
        /// When the file was last changed. By default the date in info.
        pub date: Option<String>,
    }
    required(file)
}

keyword! {
    /// What may be done with an encrypted PDF without the password of its owner.
    pub enum Permission {
        Print = "print",
        PrintDraft = "print-draft",
        Edit = "edit",
        Copy = "copy",
        Comment = "comment",
        FillIn = "fill-in",
        Assemble = "assemble",
    }
}

object! {
    /// How a PDF is encrypted. It needs a password, or a list of what is allowed.
    pub struct Encryption {
        /// The password that opens the file. Without it everybody can open it.
        pub password: Option<String>,
        /// The password that lifts the limits set by "allow". Without one, nobody can lift them.
        pub owner_password: Option<String>,
        /// What may be done with the open file: "print", "print-draft" (only coarsely), "edit", "copy", "comment", "fill-in" (forms) and "assemble" (pages). By default all of it; an empty list allows only reading, also aloud. Programs are asked to keep to it; nothing forces them.
        pub allow: Option<OneOrMany<Permission>>,
    }
}

object! {
    /// How the PDF file is written.
    pub struct PdfSetup {
        /// A standard the file has to meet, or a list of them: for archives "a-1b", "a-1a", "a-2b", "a-2u", "a-2a", "a-3b", "a-3u", "a-3a", "a-4", "a-4f" or "a-4e", for accessible documents "ua-1". A document that cannot meet it is not written, and the reasons are given.
        pub standard: OneOrMany<PdfStandard>,
        /// Whether the file says which text is a heading, a list, a table and so on, so that it can be read out. Standards for accessibility need it.
        pub tagged: bool = true,
        /// The version of PDF, "1.4" to "2.0". By default 1.7, or what the standard asks for.
        pub version: Option<PdfVersion>,
        /// Whether the fields of a form are written as they are, so that nobody can fill them in.
        pub flat_fields: bool,
        /// Encrypts the file, so that it opens only with a password or allows only some uses. Not for archives.
        pub encryption: Option<Encryption>,
        /// A colour profile for CMYK colours, as an ICC file handed over or a data: address: what they look like on the press the document is for. It goes into the PDF, also as one for archives, and pages as pictures and web pages show the colours by it. Without one, those show them as on common coated paper, and a PDF leaves it to the program that shows it.
        pub cmyk_profile: Option<String>,
        /// Files that travel inside the PDF. For archives only "a-3b", "a-3u", "a-3a", "a-4f" and "a-4e" allow them.
        pub attachments: OneOrMany<Attachment>,
        /// Makes the PDF an electronic invoice (ZUGFeRD, Factur-X): the name of a file handed over, or a data: address, with the invoice as UN/CEFACT XML; or the invoice as an object, which Medu calculates, checks and writes as XML. The file becomes PDF/A-3 ("a-3b" unless standard asks for another level), so it needs a date in info. The data have to say the same as the pages; give total to have at least the sum compared.
        pub e_invoice: Option<crate::invoice::EInvoice>,
    }
}

object! {
    /// A document.
    pub struct Document {
        /// The version of the format. Must be 1.
        pub medu: u32,
        /// Information about the document.
        pub info: Info,
        /// The page setup.
        pub page: PageSetup,
        /// How the PDF file is written.
        pub pdf: PdfSetup,
        /// Styles by name. A style is an object of properties. A style named
        /// like an element type ("heading", "table", "heading2") sets the
        /// defaults of that element; other styles are used with "style" on an
        /// element. A style may extend others with "extends".
        pub styles: BTreeMap<String, Value>,
        /// The content.
        pub content: Content,
    }
    flatten(style: Lean<StyleProps>)
    required(medu, content)
}
