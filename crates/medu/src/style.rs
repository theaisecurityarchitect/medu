//! Resolved styles: every inherited property with a definite value.

use std::rc::Rc;
use std::sync::Arc;

use crate::frame::Destination;
use crate::geom::{Abs, Dir, HAlign, Length, Rel, Stroke, VAlign};
use crate::model::{
    BottomEdge, Case, Fill, Linebreaks, NumberType, NumberWidth, StyleProps, TopEdge,
};
use crate::paint::Paint;

/// Where text links to.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkTo {
    /// The place.
    pub to: Destination,
    /// Tells the links of a document apart.
    pub id: u64,
}

/// A raised or lowered run of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// Lowered.
    Sub,
    /// Raised.
    Super,
}

/// The inherited properties of text and paragraphs, all resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    /// Font families in order of preference.
    pub fonts: Arc<[String]>,
    /// Font size in points.
    pub size: Abs,
    /// Font weight.
    pub weight: u16,
    /// Italic.
    pub italic: bool,
    /// Text colour.
    pub color: Paint,
    /// Outline around the letters.
    pub text_stroke: Option<Stroke>,
    /// Extra space between characters.
    pub tracking: Length,
    /// Width of the word space relative to the font's own.
    pub word_spacing: Rel,
    /// Language code.
    pub lang: Arc<str>,
    /// Region code.
    pub region: Option<Arc<str>>,
    /// Hyphenation; `None` follows justification.
    pub hyphenate: Option<bool>,
    /// Justified lines.
    pub justify: bool,
    /// Horizontal alignment.
    pub align: HAlign,
    /// Vertical alignment.
    pub valign: VAlign,
    /// Space between lines.
    pub leading: Length,
    /// Space between paragraphs.
    pub par_spacing: Length,
    /// Indent of the first line.
    pub first_line_indent: Length,
    /// Indent of the other lines.
    pub hanging_indent: Length,
    /// Line breaking algorithm.
    pub linebreaks: Linebreaks,
    /// Kerning.
    pub kerning: bool,
    /// Standard ligatures.
    pub ligatures: bool,
    /// OpenType features.
    pub features: Arc<[([u8; 4], u32)]>,
    /// Figure style.
    pub number_type: NumberType,
    /// Figure width.
    pub number_width: NumberWidth,
    /// Small capitals.
    pub smallcaps: bool,
    /// Letter case.
    pub case: Case,
    /// Underline.
    pub underline: bool,
    /// Strike-through.
    pub strike: bool,
    /// Overline.
    pub overline: bool,
    /// Background of the text.
    pub highlight: Option<Paint>,
    /// Upward shift of the baseline.
    pub baseline_shift: Length,
    /// Base direction; `None` follows the language.
    pub dir: Option<Dir>,
    /// Top of the line box.
    pub top_edge: TopEdge,
    /// Bottom of the line box.
    pub bottom_edge: BottomEdge,
    /// Hanging punctuation.
    pub overhang: bool,
    /// Whether straight quotes become typographic ones, and which kind.
    pub smart_quotes: crate::model::SmartQuotes,
    /// Where the text links to.
    pub link: Option<LinkTo>,
    /// Raised or lowered text.
    pub script: Option<Script>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fonts: Arc::from(vec!["Libertinus Serif".to_owned()]),
            size: 11.0,
            weight: 400,
            italic: false,
            color: Paint::default(),
            text_stroke: None,
            tracking: Length::ZERO,
            word_spacing: Rel::FULL,
            lang: Arc::from("en"),
            region: None,
            hyphenate: None,
            justify: false,
            align: HAlign::Start,
            valign: VAlign::Top,
            leading: Length::em(0.65),
            par_spacing: Length::em(1.2),
            first_line_indent: Length::ZERO,
            hanging_indent: Length::ZERO,
            linebreaks: Linebreaks::Auto,
            kerning: true,
            ligatures: true,
            features: Arc::from(Vec::new()),
            number_type: NumberType::Auto,
            number_width: NumberWidth::Auto,
            smallcaps: false,
            case: Case::None,
            underline: false,
            strike: false,
            overline: false,
            highlight: None,
            baseline_shift: Length::ZERO,
            dir: None,
            top_edge: TopEdge::CapHeight,
            bottom_edge: BottomEdge::Baseline,
            overhang: true,
            smart_quotes: crate::model::SmartQuotes::On,
            link: None,
            script: None,
        }
    }
}

/// Languages written from right to left.
const RTL_LANGS: &[&str] = &[
    "ar", "dv", "fa", "he", "ks", "pa-arab", "ps", "sd", "ug", "ur", "yi",
];

impl Style {
    /// The style with the given properties applied on top.
    pub fn apply(self: &Rc<Self>, p: &StyleProps) -> Rc<Self> {
        if p.is_empty() {
            return self.clone();
        }
        let mut s = (**self).clone();
        if let Some(f) = &p.font
            && !f.0.is_empty()
        {
            s.fonts = Arc::from(f.0.clone());
        }
        if let Some(size) = p.size {
            // An em size is relative to the inherited size.
            s.size = size.at(self.size).clamp(0.1, 10_000.0);
        }
        if let Some(w) = p.weight {
            s.weight = w.0;
        }
        if let Some(i) = p.italic {
            s.italic = i;
        }
        if let Some(c) = &p.color {
            s.color = c.clone();
        }
        if let Some(t) = p.tracking {
            s.tracking = t;
        }
        if let Some(w) = p.word_spacing {
            s.word_spacing = w;
        }
        if let Some(l) = &p.lang {
            s.lang = Arc::from(l.to_ascii_lowercase());
        }
        if let Some(r) = &p.region {
            s.region = Some(Arc::from(r.to_ascii_uppercase()));
        }
        if let Some(h) = p.hyphenate {
            s.hyphenate = Some(h);
        }
        if let Some(j) = p.justify {
            s.justify = j;
        }
        if let Some(a) = p.align {
            if let Some(h) = a.h {
                s.align = h;
            }
            if let Some(v) = a.v {
                s.valign = v;
            }
        }
        if let Some(l) = p.leading {
            s.leading = l;
        }
        if let Some(l) = p.par_spacing {
            s.par_spacing = l;
        }
        if let Some(l) = p.first_line_indent {
            s.first_line_indent = l;
        }
        if let Some(l) = p.hanging_indent {
            s.hanging_indent = l;
        }
        if let Some(l) = p.linebreaks {
            s.linebreaks = l;
        }
        if let Some(k) = p.kerning {
            s.kerning = k;
        }
        if let Some(l) = p.ligatures {
            s.ligatures = l;
        }
        if let Some(f) = &p.features {
            let mut feats: Vec<([u8; 4], u32)> = s.features.to_vec();
            for (tag, value) in f {
                let b = tag.as_bytes();
                if b.len() == 4 && tag.is_ascii() {
                    let t = [b[0], b[1], b[2], b[3]];
                    feats.retain(|(x, _)| *x != t);
                    feats.push((t, *value));
                }
            }
            s.features = Arc::from(feats);
        }
        if let Some(n) = p.number_type {
            s.number_type = n;
        }
        if let Some(n) = p.number_width {
            s.number_width = n;
        }
        if let Some(c) = p.smallcaps {
            s.smallcaps = c;
        }
        if let Some(c) = p.case {
            s.case = c;
        }
        if let Some(u) = p.underline {
            s.underline = u;
        }
        if let Some(u) = p.strike {
            s.strike = u;
        }
        if let Some(u) = p.overline {
            s.overline = u;
        }
        if let Some(t) = &p.text_stroke {
            s.text_stroke = t.resolve(s.size, s.text_stroke.take());
        }
        if let Some(h) = &p.highlight {
            s.highlight = match h {
                Fill::Unset => s.highlight,
                Fill::None => None,
                Fill::Paint(p) => Some(p.clone()),
            };
        }
        if let Some(b) = p.baseline_shift {
            s.baseline_shift = b;
        }
        if let Some(d) = p.dir {
            s.dir = Some(d);
        }
        if let Some(e) = p.top_edge {
            s.top_edge = e;
        }
        if let Some(e) = p.bottom_edge {
            s.bottom_edge = e;
        }
        if let Some(o) = p.overhang {
            s.overhang = o;
        }
        if let Some(q) = p.smart_quotes {
            s.smart_quotes = q;
        }
        Rc::new(s)
    }

    /// The style changed by `f`.
    pub fn with(self: &Rc<Self>, f: impl FnOnce(&mut Self)) -> Rc<Self> {
        let mut s = (**self).clone();
        f(&mut s);
        Rc::new(s)
    }

    /// Whether text runs from right to left.
    pub fn rtl(&self) -> bool {
        match self.dir {
            Some(d) => d == Dir::Rtl,
            None => RTL_LANGS.contains(&&*self.lang),
        }
    }

    /// A length at this style's font size.
    pub fn abs(&self, l: Length) -> Abs {
        l.at(self.size)
    }

    /// Whether words are hyphenated.
    pub fn hyphenates(&self) -> bool {
        self.hyphenate.unwrap_or(self.justify)
    }
}
