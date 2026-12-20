//! Resolved styles: every inherited property with a definite value.

use std::rc::Rc;
use std::sync::Arc;

use crate::frame::Destination;
use crate::geom::{Abs, Dir, HAlign, Length, Rel, Stroke, VAlign};
use crate::model::{
    BottomEdge, Case, Highlight, HighlightParts, LineNumbering, LineNumbers, LineParts, Linebreaks,
    NumberType, NumberWidth, Share, StyleProps, TopEdge,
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Script {
    /// How far it is raised; negative if it is lowered.
    pub up: Abs,
    /// How far it is moved to the right.
    pub right: Abs,
    /// The size of the text around it, by which the line is measured.
    pub around: Abs,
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
    /// Width of the letters; 1 is normal.
    pub font_width: f64,
    /// Axes of variable fonts set by hand.
    pub variations: Arc<[([u8; 4], f64)]>,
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
    pub underline: Option<Arc<LineParts>>,
    /// Strike-through.
    pub strike: Option<Arc<LineParts>>,
    /// Overline.
    pub overline: Option<Arc<LineParts>>,
    /// Background of the text.
    pub highlight: Option<Arc<HighlightParts>>,
    /// What line and page breaking tries to avoid: hyphens, runts, widows,
    /// orphans; 1 is the usual effort.
    pub costs: BreakCosts,
    /// How far justified lines change spaces and letters.
    pub limits: Limits,
    /// Numbers beside the lines.
    pub line_numbers: Option<Arc<LineNumbers>>,
    /// Space between Chinese or Japanese signs and Latin letters.
    pub cjk_latin_spacing: bool,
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
            font_width: 1.0,
            variations: Arc::from(Vec::new()),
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
            underline: None,
            strike: None,
            overline: None,
            highlight: None,
            costs: BreakCosts::default(),
            limits: Limits::default(),
            line_numbers: None,
            cjk_latin_spacing: true,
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

/// The effort to avoid what looks bad; 1 is usual, 0 none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreakCosts {
    /// Hyphenated words.
    pub hyphenation: f64,
    /// Single words in the last line.
    pub runt: f64,
    /// Last lines alone on a new page.
    pub widow: f64,
    /// First lines alone at the end of a page.
    pub orphan: f64,
}

impl Default for BreakCosts {
    fn default() -> Self {
        Self {
            hyphenation: 1.0,
            runt: 1.0,
            widow: 1.0,
            orphan: 1.0,
        }
    }
}

/// The least and the most that justified lines make of spaces, and add to
/// letters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Of the space between words.
    pub spacing: (f64, f64),
    /// Added after each letter.
    pub tracking: (Length, Length),
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            spacing: (2.0 / 3.0, 1.5),
            tracking: (Length::ZERO, Length::ZERO),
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
        if let Some(w) = p.font_width {
            s.font_width = w.0;
        }
        if let Some(axes) = &p.variations {
            let mut all: Vec<([u8; 4], f64)> = s.variations.to_vec();
            for (tag, value) in &axes.0 {
                if let Ok(tag) = <[u8; 4]>::try_from(tag.as_bytes()) {
                    all.retain(|(x, _)| *x != tag);
                    all.push((tag, *value));
                }
            }
            all.sort_unstable_by_key(|(tag, _)| *tag);
            s.variations = Arc::from(all);
        }
        if let Some(c) = &p.costs {
            let set = |to: &mut f64, share: Option<Share>| {
                if let Some(x) = share {
                    *to = x.0.min(100.0);
                }
            };
            set(&mut s.costs.hyphenation, c.hyphenation);
            set(&mut s.costs.runt, c.runt);
            set(&mut s.costs.widow, c.widow);
            set(&mut s.costs.orphan, c.orphan);
        }
        if let Some(l) = &p.justification_limits {
            let l = &l.0;
            // A limit set alone moves the other one if they would cross.
            let (mut least, mut most) = s.limits.spacing;
            if let Some(min) = l.spacing.min {
                (least, most) = (min.0, most.max(min.0));
            }
            if let Some(max) = l.spacing.max {
                (least, most) = (least.min(max.0), max.0);
            }
            s.limits = Limits {
                spacing: (least, most),
                tracking: (
                    l.tracking.min.unwrap_or(s.limits.tracking.0),
                    l.tracking.max.unwrap_or(s.limits.tracking.1),
                ),
            };
        }
        if let Some(n) = &p.line_numbers {
            s.line_numbers = match n {
                LineNumbering::Off => None,
                LineNumbering::On(n) => Some(n.clone()),
            };
        }
        if let Some(c) = p.cjk_latin_spacing {
            s.cjk_latin_spacing = c;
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
            for (tag, value) in &f.0 {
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
        if let Some(u) = &p.underline {
            s.underline = u.parts();
        }
        if let Some(u) = &p.strike {
            s.strike = u.parts();
        }
        if let Some(u) = &p.overline {
            s.overline = u.parts();
        }
        if let Some(t) = &p.text_stroke {
            s.text_stroke = t.resolve(s.size, s.text_stroke.take());
        }
        if let Some(h) = &p.highlight {
            s.highlight = match h {
                Highlight::Off => None,
                Highlight::On(p) => Some(p.clone()),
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

    /// The face this style asks for.
    pub fn face(&self) -> crate::font::Face {
        crate::font::Face {
            weight: self.weight,
            italic: self.italic,
            width: self.font_width,
        }
    }

    /// The style changed by `f`.
    pub fn with(self: &Rc<Self>, f: impl FnOnce(&mut Self)) -> Rc<Self> {
        let mut s = (**self).clone();
        f(&mut s);
        Rc::new(s)
    }

    /// The language with its region, such as `pt-PT`.
    pub fn locale(&self) -> String {
        match &self.region {
            Some(region) => format!("{}-{region}", self.lang),
            None => self.lang.to_string(),
        }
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
