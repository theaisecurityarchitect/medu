//! Fields of a form, to be filled in by those who open the PDF.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::decode::{Cx, Decode, Defs, Lean, suggest};
use crate::frame::Frame;
use crate::geom::{HAlign, Length, Point, Rel, Size, Sizing, Transform};
use crate::model::{Document, Fill, Node, PageSetup, StrokeSpec, StyleProps};
use crate::{keyword, object};

/// The most choices of a field.
const MAX_OPTIONS: usize = 2000;
/// The longest name of a field.
const MAX_NAME: usize = 100;

keyword! {
    /// What can be done with a field.
    pub enum FieldKind {
        Text = "text",
        Checkbox = "checkbox",
        Radio = "radio",
        Choice = "choice",
        List = "list",
        Signature = "signature"
    }
}

/// Something to choose: what is written into the form, and what is shown.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    /// What the program that reads the form gets.
    pub value: String,
    /// What people see.
    pub text: String,
}

impl Decode for Choice {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(map) = v else {
            let value = String::decode(v, cx)?;
            let text = value.clone();
            return Some(Self { value, text });
        };
        for key in map.keys() {
            if !matches!(key.as_str(), "value" | "text") {
                cx.key(key, |cx| {
                    cx.error(
                        format!("unknown property \"{key}\""),
                        suggest(key, &["value", "text"]),
                    );
                });
            }
        }
        let mut part = |key: &str| {
            map.get(key)
                .and_then(|v| cx.key(key, |cx| String::decode(v, cx)))
        };
        let (value, text) = (part("value"), part("text"));
        let Some(value) = value.clone().or_else(|| text.clone()) else {
            cx.error("a choice needs a \"value\", a \"text\" or both", None);
            return None;
        };
        let text = text.unwrap_or_else(|| value.clone());
        Some(Self { value, text })
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "anyOf": [{ "type": "string" }, { "type": "number" }, {
            "type": "object",
            "properties": { "value": { "type": "string" }, "text": { "type": "string" } },
            "additionalProperties": false
        }] })
    }
}

object! {
    /// A field that is filled in by those who open the PDF. Pictures of the pages show it as it is.
    pub struct Field {
        /// What the field is called for the program that reads the form. Fields of the same name show the same value; radio buttons of the same name belong together.
        pub name: String,
        /// A line or several of text, a "checkbox", a "radio" button, a "choice" that folds out, a "list" that is always open, or the place of a "signature".
        pub kind: FieldKind,
        /// What to fill in, in words: it is shown when the pointer is over the field, and read out. By default the name.
        pub description: Option<String>,
        /// What the field holds at first. For a radio button, what it stands for.
        pub value: Option<String>,
        /// Whether a checkbox or radio button is chosen at first.
        pub checked: bool,
        /// What there is to choose from, for "choice" and "list": texts, or objects with a value for the form and a text to be shown.
        pub options: Vec<Choice>,
        /// Whether a choice can also be answered with words of one's own.
        pub editable: bool,
        /// The lines of text there is room for. More than one lets the text go on in new lines.
        pub lines: usize = 1,
        /// The most characters that can be written.
        pub max_length: Option<usize>,
        /// Whether each character has a place of its own, as for the number of an account. Needs max_length.
        pub comb: bool,
        /// Whether what is written is shown as dots.
        pub password: bool,
        /// Whether the field has to be filled in.
        pub required: bool,
        /// Whether the field can only be read.
        pub read_only: bool,
        /// The width. By default 6 cm; "1fr" takes the rest of the line.
        pub width: Sizing,
        /// The height. By default it follows from the lines.
        pub height: Sizing,
        /// The colour behind the field.
        pub fill: Fill,
        /// The line around it.
        pub stroke: StrokeSpec,
    }
    flatten(style: Lean<StyleProps>)
    required(name)
}

impl Field {
    /// Whether it is a small box or circle to be ticked.
    pub fn is_button(&self) -> bool {
        matches!(self.kind, FieldKind::Checkbox | FieldKind::Radio)
    }

    /// What is wrong with it.
    pub fn check(&self, cx: &mut Cx) {
        let name = self.name.trim();
        let sound = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-');
        if name.is_empty() || name.chars().count() > MAX_NAME || !name.chars().all(sound) {
            cx.key("name", |cx| {
                cx.error(
                    "the name of a field has 1 to 100 letters, digits, spaces, \"-\" or \"_\"",
                    None,
                );
            });
        }
        let open = matches!(self.kind, FieldKind::Choice | FieldKind::List);
        let text = self.kind == FieldKind::Text;
        let mut only = |given: bool, key: &str, what: &str| {
            if given {
                cx.key(key, |cx| cx.error(format!("\"{key}\" is for {what}"), None));
            }
        };
        only(
            !self.options.is_empty() && !open,
            "options",
            "a \"choice\" or a \"list\"",
        );
        only(
            self.editable && self.kind != FieldKind::Choice,
            "editable",
            "a \"choice\"",
        );
        only(self.comb && !text, "comb", "a field of text");
        only(self.password && !text, "password", "a field of text");
        only(
            self.max_length.is_some() && !text,
            "max_length",
            "a field of text",
        );
        only(
            self.checked && !self.is_button(),
            "checked",
            "a \"checkbox\" or \"radio\" button",
        );
        only(
            self.value.is_some() && self.kind == FieldKind::Signature,
            "value",
            "fields that hold text or a choice",
        );
        if open && !(1..=MAX_OPTIONS).contains(&self.options.len()) {
            cx.key("options", |cx| {
                cx.error(
                    format!("there are 1 to {MAX_OPTIONS} things to choose from"),
                    None,
                );
            });
        }
        if !(1..=200).contains(&self.lines) {
            cx.key("lines", |cx| cx.error("a field has 1 to 200 lines", None));
        }
        if self.max_length.is_some_and(|n| !(1..=100_000).contains(&n)) {
            cx.key("max_length", |cx| {
                cx.error("a field holds 1 to 100000 characters", None);
            });
        }
        if self.comb && (self.lines > 1 || self.password || self.max_length.is_none_or(|n| n > 200))
        {
            cx.key("comb", |cx| {
                cx.error(
                    "places for each character need one line, no password and a \"max_length\" of at most 200",
                    None,
                );
            });
        }
        if self.kind == FieldKind::Radio
            && self.value.as_deref().is_none_or(|v| v.trim().is_empty())
        {
            cx.error(
                "a radio button needs a \"value\" that says what it stands for",
                None,
            );
        }
        if let Some(value) = &self.value {
            let name = value.trim();
            if self.is_button() && (name == "Off" || name.len() > 120) {
                cx.key("value", |cx| {
                    cx.error(
                        "the value of a button is at most 120 bytes long and not \"Off\"",
                        None,
                    );
                });
            }
            if value.len() > 30_000 {
                cx.key("value", |cx| {
                    cx.error("the value is longer than 30000 bytes", None)
                });
            }
            let known = self.options.iter().any(|o| o.value == *value);
            if open && !known && !self.editable {
                let names: Vec<&str> = self.options.iter().map(|o| o.value.as_str()).collect();
                cx.key("value", |cx| {
                    cx.error("the value is none of the options", suggest(value, &names));
                });
            }
            if self.password && !value.is_empty() {
                cx.key("value", |cx| {
                    cx.error(
                        "a password cannot be filled in beforehand: everybody could read it in the file",
                        None,
                    );
                });
            }
            if self.max_length.is_some_and(|n| value.chars().count() > n) {
                cx.key("value", |cx| {
                    cx.error("the value is longer than \"max_length\"", None)
                });
            }
        }
    }

    /// What it stands for, without spaces around it.
    fn value(&self) -> &str {
        self.value.as_deref().unwrap_or_default().trim()
    }

    /// Whether it is chosen, with what is chosen among radio buttons.
    pub fn is_chosen(&self, chosen: &HashMap<String, String>) -> bool {
        match self.kind {
            FieldKind::Radio => chosen
                .get(self.name.trim())
                .is_some_and(|v| v == self.value()),
            _ => self.is_button() && self.checked,
        }
    }

    /// The names of what it can be: one for what only shows its value.
    pub fn states(&self) -> usize {
        if self.is_button() { 2 } else { 1 }
    }
}

/// Looks at all fields of a document, also at those around its pages.
fn each<'d>(doc: &'d Document, look: &mut impl FnMut(&'d Field)) {
    let mut setups: Vec<&PageSetup> = vec![&doc.page];
    crate::layout::pages::walk(&doc.content.0, &mut |node| {
        if let Node::Pagebreak(b) = node
            && let Some(change) = &b.page
        {
            setups.push(&change.setup);
        }
    });
    let around = setups.into_iter().flat_map(|page| {
        let content = [
            &page.header,
            &page.footer,
            &page.background,
            &page.foreground,
        ];
        let content = content.into_iter().flatten().map(|c| &c.0);
        content.chain(page.watermark.iter().map(|w| &w.0.text.0))
    });
    for content in around.chain([&doc.content.0]) {
        crate::layout::pages::walk(content, &mut |node| {
            if let Node::Field(field) = node {
                look(field);
            }
        });
    }
}

/// What is chosen among the radio buttons of each name. All buttons that stand
/// for it are shown as chosen, as they are when somebody clicks on one.
pub fn chosen(doc: &Document) -> HashMap<String, String> {
    let mut out = HashMap::new();
    each(doc, &mut |field| {
        if field.kind == FieldKind::Radio && field.checked {
            out.insert(field.name.trim().to_owned(), field.value().to_owned());
        }
    });
    out
}

/// Looks at all fields of a document together.
pub fn check_all(doc: &Document, cx: &mut Cx) {
    let mut known: HashMap<&str, (&Field, Option<&str>)> = HashMap::new();
    let mut problems = Vec::new();
    each(doc, &mut |field| {
        let name = field.name.trim();
        let (first, chosen) = known.entry(name).or_insert((field, None));
        if !std::ptr::eq(*first, field) && !go_together(first, field) {
            problems.push(format!(
                "there are two fields named \"{name}\" that differ in more than their size and look"
            ));
        }
        if field.kind == FieldKind::Radio
            && field.checked
            && *chosen.get_or_insert(field.value()) != field.value()
        {
            problems.push(format!("two radio buttons named \"{name}\" are chosen"));
        }
    });
    for problem in problems.into_iter().take(20) {
        cx.error(problem, None);
    }
}

/// Whether two fields of the same name can be one.
pub fn go_together(a: &Field, b: &Field) -> bool {
    let radio = a.kind == FieldKind::Radio;
    a.kind == b.kind
        && a.kind != FieldKind::Signature
        && a.options == b.options
        && (radio || a.value == b.value && a.checked == b.checked)
        && (a.editable, a.comb, a.password, a.max_length)
            == (b.editable, b.comb, b.password, b.max_length)
        && (a.required, a.read_only) == (b.required, b.read_only)
        && (a.lines > 1) == (b.lines > 1)
}

/// A field that was set on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// What it is.
    pub field: std::sync::Arc<Field>,
    /// Its size on the page.
    pub size: Size,
    /// What it looks like: as it is, or for a button without and with a tick.
    pub looks: Vec<Frame>,
    /// Which of them is shown at first.
    pub now: usize,
    /// How text that is written into it is set: the size, the colour, and
    /// the kind of the font.
    pub size_of_text: f64,
    /// See there.
    pub color: crate::geom::Color,
    /// See there.
    pub family: Family,
    /// Where the text stands.
    pub align: HAlign,
    /// The colours of the ground and the line around, and how thick that is.
    pub ground: Option<crate::geom::Color>,
    /// See there.
    pub border: Option<(crate::geom::Color, f64)>,
    /// How it is turned on the page: where a step to the right and one down
    /// lead to. `None` if it stands upright.
    pub turn: Option<[f64; 4]>,
}

impl Placed {
    /// The same field as it stands on a page, if it is turned there.
    pub fn turned(&self, ts: Transform) -> Option<Self> {
        let turn = [ts.sx, ts.ky, ts.kx, ts.sy];
        let is_upright = ts.ky.abs() < 1e-6 && ts.kx.abs() < 1e-6 && ts.sx > 0.0;
        (!is_upright).then(|| Self {
            turn: Some(turn),
            ..self.clone()
        })
    }

    /// The corners of its place on the page.
    pub fn corners(&self, ts: Transform) -> [Point; 4] {
        let Size { w, h } = self.size;
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| ts.apply(Point::new(x, y)))
    }
}

/// The kinds of fonts every reader of PDF has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Without serifs.
    Sans,
    /// With serifs.
    Serif,
    /// All letters of the same width.
    Mono,
}

impl Family {
    /// The one that is most like a font.
    pub fn like(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
        if has(&["mono", "courier", "consol", "code"]) {
            Self::Mono
        } else if has(&[
            "sans",
            "arial",
            "helvetica",
            "verdana",
            "calibri",
            "grotesk",
        ]) {
            Self::Sans
        } else if has(&[
            "serif", "times", "georgia", "garamond", "roman", "cambria", "libertin",
        ]) {
            Self::Serif
        } else {
            Self::Sans
        }
    }
}

/// The width of a field that does not say it.
pub const WIDTH: Rel = Rel {
    ratio: 0.0,
    length: Length::pt(6.0 * 72.0 / 2.54),
};
