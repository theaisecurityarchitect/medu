//! Paragraphs: shaping text, breaking it into lines and building the lines.
//!
//! The cost model and the order of the line breaking steps follow Typst
//! (`typst-layout`, `inline/linebreak.rs` and `inline/line.rs`, Apache-2.0),
//! so that both systems break the same text the same way. See `NOTICE`.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use super::{Engine, Result};
use crate::font::Font;
use crate::frame::{Frame, Glyph, Item, Shape, TextRun};
use crate::geom::{Abs, Color, Point, Size, Stroke};
use crate::model::{
    BottomEdge, Case, Linebreaks, Node, NumberType, NumberWidth, SmartQuotes, TopEdge,
};
use crate::style::{Script, Style};

const OBJ: char = '\u{FFFC}';
const SHY: char = '\u{ad}';

/// A shaped glyph with what line breaking needs to know about it.
#[derive(Debug, Clone)]
struct SGlyph {
    font: Font,
    id: u16,
    adv: Abs,
    x_off: Abs,
    y_off: Abs,
    /// Byte range of the cluster in the paragraph text.
    start: u32,
    end: u32,
    /// Breaking before this cluster needs the text to be shaped again.
    unsafe_break: bool,
    /// The first character of the cluster.
    c: char,
    /// Takes no space and draws nothing (line breaks, soft hyphens).
    hidden: bool,
}

impl SGlyph {
    fn is_space(&self) -> bool {
        matches!(self.c, ' ' | '\u{a0}' | '\u{3000}')
    }

    fn stretch(&self) -> Abs {
        if self.is_space() { self.adv / 2.0 } else { 0.0 }
    }

    fn shrink(&self) -> Abs {
        if self.is_space() { self.adv / 3.0 } else { 0.0 }
    }
}

/// A piece of the paragraph before shaping.
enum Seg {
    Text(Rc<Style>),
    /// Something that is no text, and the space after it unless the line
    /// ends there.
    Object(Frame, Abs),
    /// A gap: a fixed width, a share of what the line has left, and what
    /// is repeated across it.
    Space(Abs, f64, Option<Rc<Leader>>),
}

/// What fills a gap that stretches: the dots of a table of contents.
#[derive(Debug)]
struct Leader {
    frame: Frame,
    gap: Abs,
    /// About how many bytes a copy takes.
    cost: usize,
}

/// A piece of the paragraph after shaping.
enum PItem {
    Text {
        range: Range<usize>,
        level: u8,
        style: Rc<Style>,
        glyphs: Vec<SGlyph>,
    },
    Object {
        range: Range<usize>,
        level: u8,
        frame: Frame,
        after: Abs,
    },
    Space {
        at: usize,
        level: u8,
        width: Abs,
        fr: f64,
        leader: Option<Rc<Leader>>,
    },
}

impl PItem {
    fn range(&self) -> Range<usize> {
        match self {
            Self::Text { range, .. } | Self::Object { range, .. } => range.clone(),
            Self::Space { at, .. } => *at..*at,
        }
    }
}

/// Collects the text and the objects of a paragraph.
pub(super) struct Collector {
    text: String,
    segs: Vec<(Range<usize>, Seg)>,
    /// Which quotations are open in this paragraph.
    quoter: crate::quotes::Quoter,
    /// Whether a formula was the last thing added.
    after_formula: bool,
}

impl Collector {
    pub(super) fn push_text(&mut self, s: &str, style: &Rc<Style>) {
        if s.is_empty() {
            return;
        }
        if std::mem::take(&mut self.after_formula) && !s.starts_with(char::is_whitespace) {
            // A sign right after a formula stays with it.
            self.push_text("\u{2060}", style);
        }
        let quoted;
        let mut s = s;
        if style.smart_quotes != SmartQuotes::Off && s.contains(['"', '\'']) {
            let marks = crate::quotes::Quotes::of(
                &style.lang,
                style.region.as_deref(),
                style.smart_quotes == SmartQuotes::Alternative,
            );
            let before = self.text.chars().next_back();
            let mut out = String::with_capacity(s.len() + 8);
            self.quoter.apply(s, before, &marks, &mut out);
            quoted = out;
            s = &quoted;
        }
        let start = self.text.len();
        match style.case {
            Case::None => {
                for c in s.chars() {
                    // Tabs and carriage returns have no meaning in a paragraph.
                    self.text.push(match c {
                        '\t' => ' ',
                        '\r' => '\u{200b}',
                        c => c,
                    });
                }
            }
            Case::Upper => self.text.push_str(&s.to_uppercase()),
            Case::Lower => self.text.push_str(&s.to_lowercase()),
        }
        let end = self.text.len();
        if let Some((range, Seg::Text(last))) = self.segs.last_mut()
            && Rc::ptr_eq(last, style)
            && range.end == start
        {
            range.end = end;
            return;
        }
        self.segs.push((start..end, Seg::Text(style.clone())));
    }

    /// Takes away the spaces at the end, for what stands right at the word
    /// before it.
    pub(super) fn attach(&mut self) {
        while let Some((range, Seg::Text(_))) = self.segs.last_mut() {
            let kept = self.text[range.clone()].trim_end_matches(' ').len();
            range.end = range.start + kept;
            let (end, empty) = (range.end, kept == 0);
            self.text.truncate(end);
            if !empty {
                break;
            }
            self.segs.pop();
        }
    }

    fn push_object(&mut self, frame: Frame) {
        let start = self.text.len();
        self.text.push(OBJ);
        self.segs
            .push((start..self.text.len(), Seg::Object(frame, 0.0)));
    }

    /// Adds a formula: parts between which the line may end. It stays with
    /// a word or sign right beside it.
    fn push_parts(&mut self, parts: Vec<super::math::Part>, style: &Rc<Style>) {
        if self
            .text
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
        {
            self.push_text("\u{2060}", style);
        }
        // A formula runs from left to right in any text. The joiner keeps
        // the line from ending after the sign that says so.
        let several = parts.len() > 1;
        if several {
            self.push_text("\u{2066}\u{2060}", style);
        }
        for part in parts {
            let start = self.text.len();
            self.text.push(OBJ);
            self.segs
                .push((start..self.text.len(), Seg::Object(part.frame, part.after)));
        }
        if several {
            self.push_text("\u{2060}\u{2069}", style);
        }
        self.after_formula = true;
    }

    fn push_space(&mut self, width: Abs) {
        let at = self.text.len();
        self.segs.push((at..at, Seg::Space(width, 0.0, None)));
    }

    fn push_fr(&mut self, fr: f64, leader: Option<Rc<Leader>>) {
        let at = self.text.len();
        self.segs.push((at..at, Seg::Space(0.0, fr, leader)));
    }
}

/// About how many bytes a copy of a frame takes.
fn weight(frame: &Frame, depth: usize) -> usize {
    if depth > 64 {
        return 0;
    }
    let items = frame.items.iter().map(|(_, item)| match item {
        Item::Group(g) => weight(&g.frame, depth + 1),
        Item::Text(run) => std::mem::size_of_val(run.glyphs.as_slice()) + run.text.len(),
        Item::Shape(s) => std::mem::size_of_val(s.path.as_slice()),
        _ => 0,
    });
    items.sum::<usize>() + (frame.items.len() + 1) * std::mem::size_of::<Item>()
}

/// The style of a span of the given kind inside `style`.
pub fn span_style(
    kind: &str,
    outer: &Rc<Style>,
    style: Rc<Style>,
    explicit: &crate::model::StyleProps,
) -> Rc<Style> {
    match kind {
        "strong" if explicit.weight.is_none() => {
            style.with(|s| s.weight = (outer.weight + 300).min(900))
        }
        "emph" if explicit.italic.is_none() => style.with(|s| s.italic = !outer.italic),
        "underline" => style.with(|s| s.underline = true),
        "strike" => style.with(|s| s.strike = true),
        "overline" => style.with(|s| s.overline = true),
        "highlight" if explicit.highlight.is_none() => style.with(|s| {
            s.highlight = Some(Color::Rgb(1.0, 0.992, 0.067, 0.63).into());
        }),
        "sub" | "super" => style.with(|s| {
            if explicit.size.is_none() {
                s.size = outer.size * 0.6;
            }
            s.script = Some(if kind == "sub" {
                Script::Sub
            } else {
                Script::Super
            });
        }),
        "smallcaps" => style.with(|s| s.smallcaps = true),
        "upper" => style.with(|s| s.case = Case::Upper),
        "lower" => style.with(|s| s.case = Case::Lower),
        _ => style,
    }
}

/// The style of code: a font in which all letters are equally wide, a little
/// smaller, and nothing that changes what is written.
pub fn code_style(c: &crate::model::Code, outer: &Rc<Style>) -> Rc<Style> {
    static FONT: std::sync::OnceLock<std::sync::Arc<[String]>> = std::sync::OnceLock::new();
    let font = FONT.get_or_init(|| std::sync::Arc::from(["DejaVu Sans Mono".to_owned()]));
    let p = &c.style;
    outer.apply(p).with(|s| {
        if p.font.is_none() {
            s.fonts = font.clone();
        }
        if p.size.is_none() {
            s.size = outer.size * 0.8;
        }
        if p.lang.is_none() {
            s.lang = std::sync::Arc::from("en");
        }
        s.hyphenate = Some(p.hyphenate.unwrap_or(false));
        s.smart_quotes = p.smart_quotes.unwrap_or(SmartQuotes::Off);
        s.overhang = p.overhang.unwrap_or(false);
        s.ligatures = p.ligatures.unwrap_or(false);
    })
}

/// The lines of code in coloured pieces.
pub fn code_lines(engine: &mut Engine, c: &crate::model::Code) -> Vec<crate::highlight::Line> {
    if let Some(name) = &c.language
        && !crate::highlight::knows(name)
    {
        let shown: String = name.chars().take(40).collect();
        let hint = crate::decode::closest(name, crate::highlight::names())
            .map_or(String::new(), |n| format!("; did you mean \"{n}\"?"));
        engine.warn(format!(
            "there are no colours for code in \"{shown}\"{hint}"
        ));
    }
    let text = crate::highlight::even_out(&c.text, c.tab.clamp(1, 32) as usize);
    // An end of line at the very end begins no further line.
    let text = text.strip_suffix('\n').unwrap_or(&text);
    crate::highlight::lines(text, c.language.as_deref())
}

fn push_pieces(line: &crate::highlight::Line, style: &Rc<Style>, out: &mut Collector) {
    use crate::highlight::Class;
    // One style for each class, so that equal neighbours are shaped together.
    let mut styles: [Option<Rc<Style>>; Class::ALL.len()] = Default::default();
    for (text, class) in line {
        let st = styles[*class as usize].get_or_insert_with(|| match class.color() {
            Some(color) => style.with(|s| s.color = color.into()),
            None => style.clone(),
        });
        out.push_text(text, st);
    }
}

fn collect(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    width: Abs,
    out: &mut Collector,
) -> Result<()> {
    for node in nodes {
        engine.tick()?;
        match node {
            Node::Text(s) => out.push_text(s, style),
            Node::Span(span) => {
                let applied = style.apply(&span.style);
                let inner = if matches!(span.kind.as_str(), "sub" | "super")
                    && span.style.size.is_none()
                    // Text in another font may not have them.
                    && span.text.0.iter().all(|n| matches!(n, Node::Text(_)))
                    && has_script_glyphs(
                        engine,
                        &applied,
                        &super::pages::plain_text(&span.text.0),
                        span.kind == "super",
                    ) {
                    with_script_feature(&applied, span.kind == "super")
                } else {
                    span_style(&span.kind, style, applied, &span.style)
                };
                collect(engine, &span.text.0, &inner, width, out)?;
            }
            Node::Link(link) => {
                let dest = engine.destination(&link.to);
                let dest = engine.link_to(dest);
                let inner = style.apply(&link.style).with(|s| s.link = Some(dest));
                collect(engine, &link.text.0, &inner, width, out)?;
            }
            Node::Linebreak(_) => out.push_text("\n", style),
            Node::Math(m, formula) => {
                let st = super::math::style_around(&m.style, style);
                let fonts = m.style.font.as_ref().map(|f| f.0.as_slice());
                let mut parts = super::math::inline(engine, formula, &st, fonts)?;
                let words = m.alt.as_deref().unwrap_or(&formula.words);
                // All parts are one formula, also on two lines.
                let tags = engine.tag(crate::frame::Role::Formula(words.into()));
                let widest = parts.iter().map(|p| p.frame.size.w).fold(0.0, f64::max);
                if width.is_finite() && width > 0.0 && widest > width + 0.5 {
                    engine.warn(format!(
                        "a formula in a line is {:.0} pt wider than its column; a line may end after a sign such as + or =, or use \"equation\"",
                        widest - width
                    ));
                }
                for part in &mut parts {
                    part.frame.tag(tags.clone());
                }
                out.push_parts(parts, &st);
            }
            Node::Code(c) => {
                let st = code_style(c, style);
                for (i, line) in code_lines(engine, c).iter().enumerate() {
                    if i > 0 {
                        out.push_text("\n", &st);
                    }
                    push_pieces(line, &st, out);
                }
            }
            Node::Pieces(line) => push_pieces(line, style, out),
            Node::PageNumber(p) => {
                let text = if engine.page.place > 0 {
                    engine.page_number_text(p.numbering.as_deref())
                } else {
                    // Text is set before it is known which page it comes to
                    // stand on; a mark finds that out for the next round.
                    let anchor: std::sync::Arc<str> =
                        std::sync::Arc::from(format!("\u{1}page-{}", p.serial.0));
                    push_anchor(&anchor, style, out);
                    engine.page_number_at(&anchor, p.numbering.as_deref())
                };
                out.push_text(&text, style);
            }
            Node::PageCount(p) => {
                let text = engine.page_count_text(p.numbering.as_deref());
                out.push_text(&text, style);
            }
            Node::Space(space) => {
                let width = match space.amount {
                    crate::geom::Spacing::Rel(rel) => rel.resolve(style.size, 0.0),
                    crate::geom::Spacing::Fr(fr) => {
                        out.push_fr(fr.clamp(0.0, 1.0e6), None);
                        continue;
                    }
                };
                out.push_space(width);
            }
            Node::Ref(r) => {
                let (text, dest) = engine.reference(r);
                let st = style.apply(&r.style);
                let st = match dest {
                    Some(dest) => {
                        let dest = engine.link_to(dest);
                        st.with(|s| s.link = Some(dest))
                    }
                    None => st,
                };
                out.push_text(&text, &st);
            }
            Node::Footnote(n) => {
                let Some(&id) = engine.info.footnote_ids.get(&n.serial.0) else {
                    if !engine.hidden {
                        engine.warn(
                            "a footnote in a header, a footer or a list marker has no place and is left out".into(),
                        );
                    }
                    continue;
                };
                push_note(engine, id, &style.apply(&n.style), style, out);
            }
            Node::Cite(c) => {
                let info = engine.info;
                let cited = info
                    .literature
                    .as_ref()
                    .and_then(|l| l.cites.get(&c.serial.0));
                let Some(cited) = cited else {
                    if !engine.hidden {
                        engine.warn(if info.literature.is_some() {
                            "a citation in a header, a footer or a list marker has no place and is left out".into()
                        } else {
                            "there is a citation, but no \"bibliography\" that names the sources".to_owned()
                        });
                        if info.literature.is_none() {
                            out.push_text("??", style);
                        }
                    }
                    continue;
                };
                let applied = style.apply(&c.style);
                if let Some(names) = &cited.names {
                    super::cites::push(engine, names, &applied, out);
                }
                match info.footnote_ids.get(&c.serial.0) {
                    Some(&id) => push_note(engine, id, &applied, style, out),
                    None => {
                        if cited.names.is_some() {
                            out.push_text(" ", style);
                        }
                        super::cites::push(engine, &cited.text, &applied, out);
                    }
                }
            }
            Node::Cited(runs, anchor) => {
                if let Some(anchor) = anchor {
                    push_anchor(anchor, style, out);
                }
                super::cites::push(engine, runs, style, out);
            }
            Node::RunningHeading(h) => {
                let text = engine.running_heading(h);
                out.push_text(&text, style);
            }
            Node::Running(r) => {
                if let Some(nodes) = engine.running(r) {
                    let st = style.apply(&r.style);
                    out.push_text(r.prefix.as_deref().unwrap_or_default(), &st);
                    collect(engine, nodes, &st, width, out)?;
                }
            }
            Node::Counter(c) => {
                let info = engine.info;
                let Some(known) = info.counters.get(&c.serial.0) else {
                    if !engine.hidden {
                        engine.warn(
                            "a counter in a header, a footer or a list marker has no place and is left out; a \"mark\" can bring its number there".into(),
                        );
                    }
                    continue;
                };
                if c.label.is_some() && !known.anchor.is_empty() {
                    push_anchor(&known.anchor, style, out);
                }
                if !c.hidden {
                    let st = style.apply(&c.style);
                    out.push_text(known.number.as_deref().unwrap_or_default(), &st);
                }
            }
            Node::Mark(m) => match engine.info.mark_anchors.get(&m.serial.0) {
                Some(anchor) => push_anchor(anchor, style, out),
                None => {
                    if !engine.hidden {
                        engine.warn(
                            "a mark in a header, a footer or a list marker has no place and is left out".into(),
                        );
                    }
                }
            },
            Node::Quote(q) if !q.block => {
                let st = style.apply(&q.style);
                let marks = if q.quotes.unwrap_or(true) {
                    Some(if st.smart_quotes == SmartQuotes::Off {
                        st.with(|s| s.smart_quotes = SmartQuotes::On)
                    } else {
                        st.clone()
                    })
                } else {
                    None
                };
                if let Some(on) = &marks {
                    out.push_text("\"", on);
                }
                for node in &q.content.0 {
                    match node {
                        Node::Par(p) => {
                            let inner = st.apply(&p.style);
                            collect(engine, &p.text.0, &inner, width, out)?;
                        }
                        n if n.is_inline() => {
                            collect(engine, std::slice::from_ref(n), &st, width, out)?;
                        }
                        _ => engine.warn(
                            "a quote in a line can only hold text; use \"block\": true for other content".into(),
                        ),
                    }
                }
                if let Some(on) = &marks {
                    out.push_text("\"", on);
                }
            }
            Node::Repeat(repeat) => {
                let unbounded = super::Regions {
                    expand: false,
                    ..super::Regions::unbounded(f64::INFINITY)
                };
                let st = style.apply(&repeat.style);
                let frame =
                    super::flow::layout_inline_block(engine, &repeat.content.0, &st, unbounded)?;
                let gap = st.abs(repeat.gap).max(0.0);
                let cost = weight(&frame, 0);
                out.push_fr(1.0, Some(Rc::new(Leader { frame, gap, cost })));
            }
            other => {
                let frame = super::layout_inline_object(engine, other, style, width)?;
                out.push_object(frame);
            }
        }
    }
    Ok(())
}

/// Writes the number of a footnote, and the mark that calls it.
/// Places an anchor that stays with what follows.
fn push_anchor(anchor: &std::sync::Arc<str>, style: &Rc<Style>, out: &mut Collector) {
    let mut mark = Frame::new(crate::geom::Size::ZERO);
    mark.push(
        crate::geom::Point::ZERO,
        crate::frame::Item::Anchor(anchor.clone()),
    );
    out.push_object(mark);
    out.push_text("\u{2060}", style);
}

fn push_note(
    engine: &mut Engine,
    id: u32,
    applied: &Rc<Style>,
    style: &Rc<Style>,
    out: &mut Collector,
) {
    let note = &engine.info.footnotes[id as usize];
    let to = engine.link_to(crate::frame::Destination::Label(note.anchor.clone()));
    let sup = if has_script_glyphs(engine, applied, &note.number, true) {
        with_script_feature(applied, true)
    } else {
        span_style(
            "super",
            style,
            applied.clone(),
            &crate::model::StyleProps::default(),
        )
    }
    .with(|s| s.link = Some(to));
    // The number stays with the word before it, and the mark that calls the
    // note stays with the number.
    let mut mark = Frame::new(crate::geom::Size::ZERO);
    mark.push(crate::geom::Point::ZERO, crate::frame::Item::Note(id));
    out.attach();
    out.push_text("\u{2060}", style);
    out.push_object(mark);
    out.push_text("\u{2060}", style);
    out.push_text(&note.number, &sup);
}

/// The style that asks the font for its own small raised or lowered glyphs.
fn with_script_feature(style: &Rc<Style>, raised: bool) -> Rc<Style> {
    let tag = if raised { *b"sups" } else { *b"subs" };
    style.with(|s| {
        let mut feats: Vec<([u8; 4], u32)> = s.features.to_vec();
        feats.retain(|(t, _)| *t != tag);
        feats.push((tag, 1));
        s.features = std::sync::Arc::from(feats);
    })
}

/// Whether the font has a glyph of its own for every character of a sub-
/// or superscript. Then those are used; otherwise the text is made small
/// and moved.
fn has_script_glyphs(engine: &mut Engine, style: &Rc<Style>, text: &str, raised: bool) -> bool {
    if text.is_empty() || text.len() > 512 {
        return false;
    }
    let Ok(font) = engine.font(style) else {
        return false;
    };
    let ids = |feature: Option<&[u8; 4]>| -> Option<Vec<u32>> {
        let face = harfrust::ShaperFont::new(font.parsed());
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let feats: Vec<harfrust::Feature> = feature
            .map(|tag| harfrust::Feature::new(harfrust::Tag::new(tag), 1, ..))
            .into_iter()
            .collect();
        let options = harfrust::ShapeOptions::new().features(&feats);
        harfrust::shape(&face, &mut buffer, options).ok()?;
        Some(buffer.glyph_infos().iter().map(|i| i.glyph_id).collect())
    };
    let tag = if raised { b"sups" } else { b"subs" };
    let (Some(plain), Some(script)) = (ids(None), ids(Some(tag))) else {
        return false;
    };
    plain.len() == script.len()
        && plain.len() == text.chars().count()
        && plain.iter().zip(&script).all(|(a, b)| *a != 0 && a != b)
}

fn features(style: &Style) -> Vec<harfrust::Feature> {
    let mut out = Vec::new();
    let mut add = |tag: &[u8; 4], value: u32| {
        out.push(harfrust::Feature::new(harfrust::Tag::new(tag), value, ..));
    };
    if !style.kerning {
        add(b"kern", 0);
    }
    if !style.ligatures {
        add(b"liga", 0);
        add(b"clig", 0);
    }
    if style.smallcaps {
        add(b"smcp", 1);
    }
    match style.number_type {
        NumberType::Auto => {}
        NumberType::Lining => add(b"lnum", 1),
        NumberType::OldStyle => add(b"onum", 1),
    }
    match style.number_width {
        NumberWidth::Auto => {}
        NumberWidth::Proportional => add(b"pnum", 1),
        NumberWidth::Tabular => add(b"tnum", 1),
    }
    for (tag, value) in style.features.iter() {
        add(tag, *value);
    }
    out
}

/// Whether a character never shows and never needs a glyph.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            SHY | '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
        )
}

/// Shapes `text[range]` with `font`, sending characters the font lacks to
/// other fonts. Glyphs are appended in visual order.
#[allow(clippy::too_many_arguments)]
fn shape_with(
    engine: &mut Engine,
    text: &str,
    range: Range<usize>,
    style: &Style,
    rtl: bool,
    font: &Font,
    tried: &mut Vec<usize>,
    out: &mut Vec<SGlyph>,
) {
    let face = harfrust::ShaperFont::new(font.parsed());
    let mut shaped = harfrust::Buffer::new();
    shaped.push_str(&text[range.clone()]);
    shaped.guess_segment_properties();
    shaped.set_direction(if rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    if let Ok(lang) = style.lang.parse::<harfrust::Language>() {
        shaped.set_language(Some(lang));
    }
    let feats = features(style);
    let options = harfrust::ShapeOptions::new().features(&feats);
    if harfrust::shape(&face, &mut shaped, options).is_err() {
        // A font that cannot be shaped contributes nothing; say so.
        engine.warn(format!(
            "the font \"{}\" could not be used to set text",
            font.info().family
        ));
        return;
    }
    let infos = shaped.glyph_infos();
    let positions = shaped.glyph_positions();
    let upem = font.metrics().units_per_em;
    let scale = style.size / upem;
    let tracking = style.abs(style.tracking);
    let len = range.len() as u32;

    // The end of each glyph's cluster: the start of the next cluster in text order.
    let n = infos.len();
    let mut ends = vec![len; n];
    if rtl {
        let mut prev_cluster = len;
        let mut i = 0;
        while i < n {
            let c = infos[i].cluster;
            let mut j = i;
            while j < n && infos[j].cluster == c {
                ends[j] = prev_cluster;
                j += 1;
            }
            prev_cluster = c;
            i = j;
        }
    } else {
        let mut next_cluster = len;
        let mut i = n;
        while i > 0 {
            let c = infos[i - 1].cluster;
            let mut j = i;
            while j > 0 && infos[j - 1].cluster == c {
                ends[j - 1] = next_cluster;
                j -= 1;
            }
            next_cluster = c;
            i = j;
        }
    }

    let base = range.start as u32;
    let mut i = 0;
    // Up to where a stretch of missing glyphs was found to have no fallback,
    // so that it is looked at once and not again for each of its glyphs.
    let mut hopeless = 0usize;
    while i < n {
        let info = &infos[i];
        let cstart = info.cluster.min(len);
        let cend = ends[i].max(cstart);
        let c = text[range.start + cstart as usize..]
            .chars()
            .next()
            .unwrap_or(' ');
        if info.glyph_id == 0 && !is_invisible(c) && i >= hopeless {
            // A stretch of missing glyphs: find its extent in the text.
            let mut lo = cstart;
            let mut hi = cend;
            let mut j = i + 1;
            while j < n && infos[j].glyph_id == 0 {
                lo = lo.min(infos[j].cluster.min(len));
                hi = hi.max(ends[j]);
                j += 1;
            }
            let sub = range.start + lo as usize..range.start + hi as usize;
            let first = text[sub.clone()].chars().next().unwrap_or(' ');
            tried.push(font.id());
            let fallback = if tried.len() <= 8 {
                engine
                    .fonts
                    .select_fallback(&style.fonts, style.weight, style.italic, first, tried)
            } else {
                None
            };
            if let Some(fb) = fallback {
                shape_with(engine, text, sub, style, rtl, &fb, tried, out);
                tried.pop();
                i = j;
                continue;
            }
            tried.pop();
            hopeless = j;
            engine.warn_missing_glyph(first);
            // Fall through and keep the missing-glyph boxes of this font.
        }
        let pos = &positions[i];
        let hidden = is_invisible(c);
        let mut adv = f64::from(pos.x_advance) * scale;
        if hidden {
            adv = 0.0;
        } else {
            if c == ' ' || c == '\u{a0}' {
                adv = style.word_spacing.resolve(style.size, adv);
            }
            // Tracking follows every cluster, once.
            let last_of_cluster = if rtl {
                i == 0 || infos[i - 1].cluster != info.cluster
            } else {
                i + 1 == n || infos[i + 1].cluster != info.cluster
            };
            if last_of_cluster {
                adv += tracking;
            }
        }
        out.push(SGlyph {
            font: font.clone(),
            id: u16::try_from(info.glyph_id).unwrap_or(0),
            adv,
            x_off: f64::from(pos.x_offset) * scale,
            y_off: f64::from(pos.y_offset) * scale,
            start: base + cstart,
            end: base + cend,
            unsafe_break: info.unsafe_to_break(),
            c,
            hidden,
        });
        i += 1;
    }
}

fn shape(
    engine: &mut Engine,
    text: &str,
    range: Range<usize>,
    style: &Style,
    rtl: bool,
) -> Result<Vec<SGlyph>> {
    let font = engine.font(style)?;
    let mut out = Vec::with_capacity(range.len());
    let mut tried = Vec::new();
    shape_with(engine, text, range, style, rtl, &font, &mut tried, &mut out);
    Ok(out)
}

/// Runs of text with the places they start at.
pub type Runs = Vec<(Abs, TextRun)>;

/// Sets a few words on one line, as in a formula. Returns them with their
/// width.
pub fn text_runs(engine: &mut Engine, text: &str, style: &Rc<Style>) -> Result<(Runs, Abs)> {
    let rtl = unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl;
    let glyphs = shape(engine, text, 0..text.len(), style, rtl)?;
    let mut out: Runs = Vec::new();
    let mut x = 0.0;
    for g in glyphs.iter().filter(|g| !g.hidden) {
        if out.last().is_none_or(|(_, run)| run.font != g.font) {
            let run = TextRun {
                font: g.font.clone(),
                size: style.size,
                fill: style.color.clone(),
                stroke: style.text_stroke.clone(),
                lang: style.lang.clone(),
                text: text.to_owned(),
                glyphs: Vec::new(),
                link: style.link.as_ref().map(|l| l.id),
            };
            out.push((x, run));
        }
        if let Some((_, run)) = out.last_mut() {
            run.glyphs.push(Glyph {
                id: g.id,
                x_advance: g.adv,
                x_offset: g.x_off,
                y_offset: g.y_off,
                range: g.start..g.end,
            });
        }
        x += g.adv;
    }
    Ok((out, x))
}

/// What kind of break ends a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Breakpoint {
    Normal,
    Mandatory,
    /// A hyphenation point with the number of letters before and after it.
    Hyphen(u8, u8),
}

/// A paragraph ready for line breaking.
struct Prepared {
    text: String,
    items: Vec<PItem>,
    style: Rc<Style>,
    justify: bool,
    hang: Abs,
    /// Prefix sums over the bytes of the text.
    widths: Vec<Abs>,
    stretch: Vec<Abs>,
    shrink: Vec<Abs>,
    justifiables: Vec<u32>,
    /// Cluster starts before which a break needs reshaping.
    unsafe_at: Vec<bool>,
    /// The space in a formula that ends at an offset.
    gaps: HashMap<usize, Abs>,
    rtl: bool,
    any_rtl: bool,
    /// For every byte offset, the item and the glyph that end at or span
    /// over it (`u32::MAX` if none).
    cover: Vec<(u32, u32)>,
    /// Per item: its glyphs are in text order (reversed for right-to-left).
    mono: Vec<bool>,
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

impl Prepared {
    fn sum<T: Copy + std::ops::Sub<Output = T>>(v: &[T], r: Range<usize>) -> T {
        v[r.end] - v[r.start]
    }

    /// Calls `f` for every place a line may end, in order.
    fn breakpoints(&self, mut f: impl FnMut(usize, Breakpoint)) {
        let text = self.text.as_str();
        if text.is_empty() {
            f(0, Breakpoint::Mandatory);
            return;
        }
        let hyphenate = self.style.hyphenates();
        let mut last = 0;
        for (point, kind) in unicode_linebreak::linebreaks(text) {
            let breakpoint = if point == text.len() {
                Breakpoint::Mandatory
            } else {
                match text[..point].chars().next_back() {
                    Some(c) if is_newline(c) => Breakpoint::Mandatory,
                    _ if kind == unicode_linebreak::BreakOpportunity::Mandatory => {
                        Breakpoint::Mandatory
                    }
                    _ => Breakpoint::Normal,
                }
            };
            if hyphenate && last < point {
                self.hyphenations(last, point, &mut f);
            }
            f(point, breakpoint);
            last = point;
        }
    }

    /// Reports the hyphenation points of the words in `text[from..to]`.
    fn hyphenations(&self, from: usize, to: usize, f: &mut impl FnMut(usize, Breakpoint)) {
        let segment = &self.text[from..to];
        let mut word_start = None;
        let mut iter = segment.char_indices().peekable();
        while let Some((i, c)) = iter.next() {
            if c.is_alphabetic() {
                word_start.get_or_insert(i);
            }
            let ends = !c.is_alphabetic() || iter.peek().is_none();
            if ends && let Some(ws) = word_start.take() {
                let we = if c.is_alphabetic() {
                    i + c.len_utf8()
                } else {
                    i
                };
                self.hyphenate_word(from + ws, &segment[ws..we], f);
            }
        }
    }

    fn hyphenate_word(&self, mut offset: usize, word: &str, f: &mut impl FnMut(usize, Breakpoint)) {
        if word.len() > 200 {
            return;
        }
        let Some(style) = self.style_at(offset) else {
            return;
        };
        if !style.hyphenates() {
            return;
        }
        let Some(lang) = hyph_lang(&style.lang) else {
            return;
        };
        let count = word.chars().count();
        let end = offset + word.len();
        let mut chars = 0;
        for syllable in hypher::hyphenate(word, lang) {
            offset += syllable.len();
            chars += syllable.chars().count();
            if offset == end {
                continue;
            }
            let l = u8::try_from(chars).unwrap_or(u8::MAX);
            let r = u8::try_from(count - chars).unwrap_or(u8::MAX);
            f(offset, Breakpoint::Hyphen(l, r));
        }
    }

    fn style_at(&self, offset: usize) -> Option<&Rc<Style>> {
        let from = self
            .items
            .partition_point(|item| item.range().end <= offset);
        self.items[from..]
            .iter()
            .take_while(|item| item.range().start <= offset)
            .find_map(|item| match item {
                PItem::Text { range, style, .. } if range.contains(&offset) => Some(style),
                _ => None,
            })
    }

    /// The glyph that ends right before `offset`, with its style.
    fn glyph_before(&self, offset: usize) -> Option<(&SGlyph, &Rc<Style>)> {
        let &(item, glyph) = self.cover.get(offset)?;
        match self.items.get(item as usize)? {
            PItem::Text { style, glyphs, .. } => glyphs.get(glyph as usize).map(|g| (g, style)),
            _ => None,
        }
    }
}

fn hyph_lang(lang: &str) -> Option<hypher::Lang> {
    let b = lang.as_bytes();
    if b.len() < 2 {
        return None;
    }
    hypher::Lang::from_iso([b[0].to_ascii_lowercase(), b[1].to_ascii_lowercase()])
}

/// The metrics of a line that line breaking weighs.
#[derive(Debug, Clone, Copy, Default)]
struct Metrics {
    width: Abs,
    stretch: Abs,
    shrink: Abs,
    justifiables: u32,
    justify: bool,
    dash: bool,
}

/// Where the content of a line ends once trailing space is dropped.
fn trim_end(text: &str, start: usize, end: usize, bp: Breakpoint) -> usize {
    let line = &text[start..end];
    match bp {
        Breakpoint::Normal => {
            start
                + line
                    .trim_end_matches(|c: char| c.is_whitespace() || c == '\u{200b}')
                    .len()
        }
        Breakpoint::Mandatory => start + line.trim_end_matches(is_newline).len(),
        Breakpoint::Hyphen(..) => end,
    }
}

fn ends_with_dash(text: &str) -> bool {
    text.ends_with(['-', '\u{2010}', '\u{2013}', '\u{2014}'])
}

impl Prepared {
    /// Measures the line `start..end`.
    fn measure(&self, engine: &mut Engine, start: usize, end: usize, bp: Breakpoint) -> Metrics {
        let trimmed = trim_end(&self.text, start, end, bp);
        let safe = |i: usize| !self.unsafe_at.get(i).copied().unwrap_or(false);
        if safe(start) && safe(trimmed) {
            let r = start..trimmed.max(start);
            let mut m = Metrics {
                width: Self::sum(&self.widths, r.clone()),
                stretch: Self::sum(&self.stretch, r.clone()),
                shrink: Self::sum(&self.shrink, r.clone()),
                justifiables: Self::sum(&self.justifiables, r.clone()),
                justify: self.justify && bp != Breakpoint::Mandatory,
                dash: false,
            };
            // The space in a formula is not needed where the line ends.
            if trimmed > start {
                m.width -= self.gaps.get(&trimmed).copied().unwrap_or(0.0);
            }
            let line = &self.text[r];
            let soft = matches!(bp, Breakpoint::Hyphen(..)) || line.ends_with(SHY);
            if soft {
                m.dash = true;
                if let Some((g, style)) = self.glyph_before(trimmed) {
                    m.width += engine.hyphen(&g.font, style.size).map_or(0.0, |h| h.1);
                }
            } else if ends_with_dash(line) {
                m.dash = true;
            }
            // A justifiable glyph at the very end of the line is not stretched.
            if let Some((g, _)) = self.glyph_before(trimmed)
                && g.is_space()
                && m.justifiables > 0
            {
                m.justifiables -= 1;
                m.stretch -= g.stretch();
                m.shrink -= g.shrink();
            }
            m
        } else {
            match self.line(engine, start, end, bp) {
                Ok(line) => line.metrics,
                Err(_) => Metrics::default(),
            }
        }
    }
}

/// A piece of a built line.
enum LItem<'a> {
    Text {
        level: u8,
        style: &'a Rc<Style>,
        glyphs: std::borrow::Cow<'a, [SGlyph]>,
        range: Range<usize>,
    },
    Object {
        level: u8,
        frame: &'a Frame,
        after: Abs,
    },
    Space {
        level: u8,
        width: Abs,
        fr: f64,
        leader: Option<&'a Leader>,
    },
}

impl LItem<'_> {
    fn level(&self) -> u8 {
        match self {
            Self::Text { level, .. } | Self::Object { level, .. } | Self::Space { level, .. } => {
                *level
            }
        }
    }
}

struct Line<'a> {
    items: Vec<LItem<'a>>,
    metrics: Metrics,
    /// The line ends the paragraph or is followed by a forced break.
    end: usize,
}

impl Prepared {
    /// Builds the line `start..end`.
    fn line<'a>(
        &'a self,
        engine: &mut Engine,
        start: usize,
        end: usize,
        bp: Breakpoint,
    ) -> Result<Line<'a>> {
        let trimmed = trim_end(&self.text, start, end, bp).max(start);
        let mut items: Vec<LItem<'a>> = Vec::new();
        let safe = |i: usize| !self.unsafe_at.get(i).copied().unwrap_or(false);
        let from = self.items.partition_point(|item| item.range().end < start);
        for (index, item) in self.items.iter().enumerate().skip(from) {
            let ir = item.range();
            if ir.start > end {
                break;
            }
            match item {
                PItem::Space {
                    at,
                    level,
                    width,
                    fr,
                    leader,
                } => {
                    if *at >= start && (*at < end || (*at == end && end == self.text.len())) {
                        items.push(LItem::Space {
                            level: *level,
                            width: *width,
                            fr: *fr,
                            leader: leader.as_deref(),
                        });
                    }
                }
                PItem::Object {
                    level,
                    frame,
                    after,
                    ..
                } => {
                    if ir.start >= start && ir.end <= trimmed {
                        items.push(LItem::Object {
                            level: *level,
                            frame,
                            after: if ir.end == trimmed { 0.0 } else { *after },
                        });
                    }
                }
                PItem::Text {
                    range,
                    level,
                    style,
                    glyphs,
                } => {
                    let a = range.start.max(start);
                    let b = range.end.min(trimmed);
                    if a >= b {
                        continue;
                    }
                    let whole = a == range.start && b == range.end;
                    let cut_safe = (a == range.start || safe(a)) && (b == range.end || safe(b));
                    let glyphs: std::borrow::Cow<'a, [SGlyph]> = if whole {
                        std::borrow::Cow::Borrowed(glyphs.as_slice())
                    } else if cut_safe {
                        // Glyphs are contiguous in either direction.
                        let inside = |g: &SGlyph| (g.start as usize) >= a && (g.start as usize) < b;
                        let (first, last) = if !self.mono.get(index).copied().unwrap_or(false) {
                            (
                                glyphs.iter().position(inside),
                                glyphs.iter().rposition(inside).map(|l| l + 1),
                            )
                        } else if level % 2 == 1 {
                            (
                                Some(glyphs.partition_point(|g| (g.start as usize) >= b)),
                                Some(glyphs.partition_point(|g| (g.start as usize) >= a)),
                            )
                        } else {
                            (
                                Some(glyphs.partition_point(|g| (g.start as usize) < a)),
                                Some(glyphs.partition_point(|g| (g.start as usize) < b)),
                            )
                        };
                        match (first, last) {
                            (Some(f), Some(l)) if f < l => {
                                std::borrow::Cow::Borrowed(&glyphs[f..l])
                            }
                            _ => continue,
                        }
                    } else {
                        std::borrow::Cow::Owned(shape(
                            engine,
                            &self.text,
                            a..b,
                            style,
                            level % 2 == 1,
                        )?)
                    };
                    items.push(LItem::Text {
                        level: *level,
                        style,
                        glyphs,
                        range: a..b,
                    });
                }
            }
        }

        // The hyphen at a hyphenation point.
        let line_text = &self.text[start..trimmed];
        let soft = matches!(bp, Breakpoint::Hyphen(..)) || line_text.ends_with(SHY);
        let mut dash = soft || ends_with_dash(line_text);
        if soft {
            let last_text = items.iter_mut().rev().find_map(|i| match i {
                LItem::Text {
                    glyphs,
                    style,
                    level,
                    ..
                } => Some((glyphs, style, *level)),
                _ => None,
            });
            if let Some((glyphs, style, level)) = last_text {
                let rtl = level % 2 == 1;
                let anchor = if rtl { glyphs.first() } else { glyphs.last() };
                if let Some(anchor) = anchor.cloned()
                    && let Some((id, adv)) = engine.hyphen(&anchor.font, style.size)
                {
                    let g = SGlyph {
                        font: anchor.font.clone(),
                        id,
                        adv,
                        x_off: 0.0,
                        y_off: 0.0,
                        start: trimmed as u32,
                        end: trimmed as u32,
                        unsafe_break: false,
                        c: '-',
                        hidden: false,
                    };
                    let v = glyphs.to_mut();
                    if rtl {
                        v.insert(0, g);
                    } else {
                        v.push(g);
                    }
                } else {
                    dash = false;
                }
            }
        }

        let mut m = Metrics {
            justify: self.justify && bp != Breakpoint::Mandatory,
            dash,
            ..Default::default()
        };
        for item in &items {
            match item {
                LItem::Text { glyphs, .. } => {
                    for g in glyphs.iter() {
                        m.width += g.adv;
                        if g.is_space() {
                            m.stretch += g.stretch();
                            m.shrink += g.shrink();
                            m.justifiables += 1;
                        }
                    }
                }
                LItem::Object { frame, after, .. } => m.width += frame.size.w + after,
                LItem::Space { width, .. } => m.width += *width,
            }
        }
        // A space at the very end (kept by a forced break) is not stretched.
        if let Some(LItem::Text { glyphs, level, .. }) = items.last() {
            let g = if level % 2 == 1 {
                glyphs.first()
            } else {
                glyphs.last()
            };
            if let Some(g) = g
                && g.is_space()
                && m.justifiables > 0
            {
                m.justifiables -= 1;
                m.stretch -= g.stretch();
                m.shrink -= g.shrink();
            }
        }
        Ok(Line {
            items,
            metrics: m,
            end,
        })
    }
}

type Cost = f64;
const DEFAULT_HYPH_COST: Cost = 135.0;
const DEFAULT_RUNT_COST: Cost = 100.0;
const MIN_RATIO: f64 = -1.0;

fn raw_ratio(font_size: Abs, available: Abs, m: &Metrics) -> f64 {
    let mut delta = available - m.width;
    if delta.abs() < 1e-6 {
        delta = 0.0;
    }
    let adjustability = if delta >= 0.0 { m.stretch } else { m.shrink };
    let mut ratio = delta / adjustability.max(0.0);
    if ratio.is_nan() {
        ratio = 0.0;
    }
    if ratio > 1.0 {
        let extra = (delta - adjustability) / f64::from(m.justifiables.max(1));
        ratio = 1.0 + extra / (font_size / 2.0);
    }
    ratio.clamp(MIN_RATIO - 1.0, 10.0)
}

fn raw_cost(
    min_ratio: f64,
    bp: Breakpoint,
    ratio: f64,
    justify: bool,
    unbreakable: bool,
    consecutive_dash: bool,
) -> Cost {
    let badness = if ratio < min_ratio {
        1_000_000.0
    } else if bp != Breakpoint::Mandatory || justify || ratio < 0.0 {
        100.0 * ratio.abs().powi(3)
    } else {
        0.0
    };
    let mut penalty = 0.0;
    if unbreakable && bp == Breakpoint::Mandatory {
        penalty += DEFAULT_RUNT_COST;
    }
    if let Breakpoint::Hyphen(l, r) = bp {
        const LIMIT: u8 = 5;
        let steps = LIMIT.saturating_sub(l) + LIMIT.saturating_sub(r);
        let extra = 0.15 * f64::from(steps);
        penalty += (1.0 + extra) * DEFAULT_HYPH_COST;
    }
    if consecutive_dash {
        penalty += DEFAULT_HYPH_COST;
    }
    (1.0 + badness + penalty).powi(2)
}

/// The most active candidates kept per breakpoint. A paragraph of one
/// endless unbreakable line cannot make the search quadratic.
const MAX_ACTIVE: usize = 400;

impl Prepared {
    /// First fit: every line takes as much as fits.
    fn break_simple(&self, engine: &mut Engine, width: Abs) -> Result<Vec<(usize, Breakpoint)>> {
        let mut breaks = Vec::new();
        let mut start = 0;
        let mut last: Option<(usize, Breakpoint)> = None;
        let mut points = Vec::new();
        self.breakpoints(|end, bp| points.push((end, bp)));
        for (end, bp) in points {
            engine.tick()?;
            let mut fits = self.measure(engine, start, end, bp).width <= width + 1e-6;
            if !fits && let Some((last_end, last_bp)) = last.take() {
                breaks.push((last_end, last_bp));
                start = last_end;
                fits = self.measure(engine, start, end, bp).width <= width + 1e-6;
            }
            if bp == Breakpoint::Mandatory || !fits {
                breaks.push((end, bp));
                start = end;
                last = None;
            } else {
                last = Some((end, bp));
            }
        }
        if let Some(l) = last {
            breaks.push(l);
        }
        Ok(breaks)
    }

    /// Chooses the breaks with the lowest total cost over the paragraph.
    // `active` moves on while the candidates are walked; the new bound is
    // meant for the next breakpoint.
    #[allow(clippy::needless_range_loop, clippy::mut_range_bound)]
    fn break_optimized(&self, engine: &mut Engine, width: Abs) -> Result<Vec<(usize, Breakpoint)>> {
        struct Entry {
            pred: usize,
            total: Cost,
            end: usize,
            bp: Breakpoint,
            dash: bool,
        }
        let min_ratio = if self.justify { MIN_RATIO } else { 0.0 };
        let mut table = vec![Entry {
            pred: 0,
            total: 0.0,
            end: 0,
            bp: Breakpoint::Mandatory,
            dash: false,
        }];
        let mut active = 0;
        let mut prev_end = 0;
        let mut points = Vec::new();
        self.breakpoints(|end, bp| points.push((end, bp)));
        let font_size = self.style.size;
        for (end, bp) in points {
            engine.tick()?;
            let mut best: Option<Entry> = None;
            if table.len() - active > MAX_ACTIVE {
                active = table.len() - MAX_ACTIVE;
            }
            for pred_index in active..table.len() {
                let (start, pred_total, pred_dash) = {
                    let p = &table[pred_index];
                    (p.end, p.total, p.dash)
                };
                let unbreakable = prev_end == start;
                let m = self.measure(engine, start, end, bp);
                let ratio = raw_ratio(font_size, width, &m);
                let cost = raw_cost(
                    min_ratio,
                    bp,
                    ratio,
                    m.justify,
                    unbreakable,
                    pred_dash && m.dash,
                );
                if ratio < min_ratio && active == pred_index {
                    active += 1;
                }
                let total = pred_total + cost;
                if best.as_ref().is_none_or(|b| b.total >= total) {
                    best = Some(Entry {
                        pred: pred_index,
                        total,
                        end,
                        bp,
                        dash: m.dash,
                    });
                }
            }
            if bp == Breakpoint::Mandatory {
                active = table.len();
            }
            table.extend(best);
            prev_end = end;
        }
        let mut breaks = Vec::new();
        let mut idx = table.len() - 1;
        while idx != 0 {
            breaks.push((table[idx].end, table[idx].bp));
            idx = table[idx].pred;
        }
        breaks.reverse();
        Ok(breaks)
    }
}

/// How far a character at the end of a line hangs into the margin, as a
/// share of its width.
fn overhang(c: char) -> f64 {
    match c {
        '\u{2013}' | '\u{2014}' => 0.2,
        '-' | SHY => 0.55,
        '.' | ',' => 0.8,
        ':' | ';' => 0.3,
        '\u{60c}' | '\u{6d4}' => 0.4,
        _ => 0.0,
    }
}

/// How far a line of text in a font reaches above its baseline.
pub fn top_edge(style: &Style, font: &Font) -> Abs {
    let m = font.metrics();
    style.size
        * match style.top_edge {
            TopEdge::CapHeight => m.cap_height,
            TopEdge::Ascender => m.ascender,
            TopEdge::XHeight => m.x_height,
            TopEdge::Baseline => 0.0,
        }
}

/// How far a line of text in a font reaches below its baseline.
pub fn bottom_edge(style: &Style, font: &Font) -> Abs {
    let m = font.metrics();
    style.size
        * match style.bottom_edge {
            BottomEdge::Baseline => 0.0,
            BottomEdge::Descender => -m.descender,
        }
}

fn shift_of(style: &Style) -> Abs {
    let script = match style.script {
        Some(Script::Super) => 0.5 * style.size,
        Some(Script::Sub) => -0.2 * style.size,
        None => 0.0,
    };
    script + style.abs(style.baseline_shift)
}

impl Prepared {
    /// Turns a line into a frame of the given width.
    fn commit(&self, engine: &mut Engine, line: &Line, width: Abs, first: bool) -> Result<Frame> {
        let m = &line.metrics;
        let hang = if first { 0.0 } else { self.hang };
        let mut remaining = width - m.width - hang;
        let mut offset = if self.rtl { 0.0 } else { hang };

        // Reorder by direction: reverse each stretch of items from the
        // highest level down to the lowest odd one.
        let mut order: Vec<usize> = (0..line.items.len()).collect();
        if self.any_rtl {
            let levels: Vec<u8> = line.items.iter().map(LItem::level).collect();
            let max = levels.iter().copied().max().unwrap_or(0);
            let min_odd = levels
                .iter()
                .copied()
                .filter(|l| l % 2 == 1)
                .min()
                .unwrap_or(max + 1);
            let mut level = max;
            while level >= min_odd && level > 0 {
                let mut i = 0;
                while i < order.len() {
                    if levels[order[i]] >= level {
                        let mut j = i;
                        while j < order.len() && levels[order[j]] >= level {
                            j += 1;
                        }
                        order[i..j].reverse();
                        i = j;
                    } else {
                        i += 1;
                    }
                }
                level -= 1;
            }
        }

        // Hanging punctuation at the end of the line.
        if let Some(&last) = order.last()
            && let LItem::Text {
                glyphs,
                level,
                style,
                ..
            } = &line.items[last]
            && style.overhang
            && level % 2 == 0
            && let Some(g) = glyphs.last()
            && (line.items.len() > 1 || glyphs.len() > 1)
        {
            remaining += overhang(g.c) * g.adv;
        }
        if let Some(&first_item) = order.first()
            && let LItem::Text {
                glyphs,
                level,
                style,
                ..
            } = &line.items[first_item]
            && style.overhang
            && level % 2 == 1
            && let Some(g) = glyphs.first()
            && (line.items.len() > 1 || glyphs.len() > 1)
        {
            let amount = overhang(g.c) * g.adv;
            offset -= amount;
            remaining += amount;
        }

        // Gaps that stretch take all the room the line has left.
        let total_fr: f64 = line
            .items
            .iter()
            .map(|item| match item {
                LItem::Space { fr, .. } => *fr,
                _ => 0.0,
            })
            .sum();
        let mut fr_unit = 0.0;
        if total_fr > 0.0 && remaining > 0.0 && remaining.is_finite() {
            fr_unit = remaining / total_fr;
            remaining = 0.0;
        }

        let mut ratio = 0.0;
        let mut extra = 0.0;
        if remaining < 0.0 && m.shrink > 0.0 {
            ratio = (remaining / m.shrink).max(-1.0);
            remaining = (remaining + m.shrink).min(0.0);
        } else if m.justify {
            if m.stretch > 0.0 {
                ratio = (remaining / m.stretch).min(1.0);
                remaining = (remaining - m.stretch).max(0.0);
            }
            if m.justifiables > 0 && remaining > 0.0 {
                extra = remaining / f64::from(m.justifiables);
                remaining = 0.0;
            }
        }

        // Which glyph is the last on the line: it is never stretched.
        let last_visual = order.last().copied();

        let mut top: Abs = 0.0;
        let mut bottom: Abs = 0.0;
        let mut placed: Vec<(Abs, Abs, Item)> = Vec::new(); // x, upward shift, item
        let mut decos: Vec<(Abs, Abs, &Rc<Style>, Font)> = Vec::new(); // x, width, style, font
        let mut x = offset;
        let mut any_text = false;
        for &idx in &order {
            match &line.items[idx] {
                LItem::Space {
                    width, fr, leader, ..
                } => {
                    let w = *width + *fr * fr_unit;
                    if let Some(leader) = leader {
                        // As many copies as fit, spread over the whole gap.
                        let cell = leader.frame.size.w;
                        let step = cell + leader.gap;
                        if cell > 0.0 && step > 0.0 && w >= cell {
                            let count = (((w + leader.gap) / step).floor()).clamp(1.0, 20_000.0);
                            let rest = w + leader.gap - count * step;
                            engine.spend(count as usize * leader.cost)?;
                            let apart = if count > 1.0 {
                                rest / (count - 1.0)
                            } else {
                                0.0
                            };
                            let base = leader.frame.baseline();
                            top = top.max(base);
                            bottom = bottom.max(leader.frame.size.h - base);
                            let mut dx = 0.0;
                            for _ in 0..count as usize {
                                let mut f = leader.frame.clone();
                                f.baseline = None;
                                placed.push((
                                    x + dx,
                                    base,
                                    Item::Group(crate::frame::Group {
                                        frame: f,
                                        transform: crate::geom::Transform::IDENTITY,
                                        clip: None,
                                        tags: vec![crate::frame::Tag {
                                            id: 0,
                                            role: crate::frame::Role::Artifact(
                                                crate::frame::ArtifactKind::Decoration,
                                            ),
                                        }],
                                    }),
                                ));
                                dx += step + apart;
                            }
                        }
                    }
                    x += w;
                }
                LItem::Object { frame, after, .. } => {
                    top = top.max(frame.baseline());
                    bottom = bottom.max(frame.size.h - frame.baseline());
                    let mut f = (*frame).clone();
                    let y = f.baseline();
                    let w = f.size.w;
                    f.baseline = None;
                    placed.push((
                        x,
                        y,
                        Item::Group(crate::frame::Group {
                            frame: f,
                            transform: crate::geom::Transform::IDENTITY,
                            clip: None,
                            tags: Vec::new(),
                        }),
                    ));
                    x += w + after;
                }
                LItem::Text {
                    style,
                    glyphs,
                    range,
                    level,
                } => {
                    any_text = true;
                    let rtl = level % 2 == 1;
                    let shift = shift_of(style);
                    let n = glyphs.len();
                    let mut i = 0;
                    while i < n {
                        // One run per font.
                        let font = glyphs[i].font.clone();
                        let mut j = i;
                        while j < n && glyphs[j].font == font {
                            j += 1;
                        }
                        let run_start = x;
                        let mut out = Vec::with_capacity(j - i);
                        let mut lo = u32::MAX;
                        let mut hi = 0u32;
                        for (k, g) in glyphs[i..j].iter().enumerate() {
                            if g.hidden {
                                continue;
                            }
                            lo = lo.min(g.start);
                            hi = hi.max(g.end);
                            let mut adv = g.adv;
                            let is_last = Some(idx) == last_visual
                                && if rtl { i + k == 0 } else { i + k + 1 == n };
                            if g.is_space() && !is_last {
                                adv += if ratio >= 0.0 {
                                    g.stretch() * ratio
                                } else {
                                    g.shrink() * ratio
                                } + extra;
                            }
                            out.push((g, adv));
                            x += adv;
                        }
                        top = top.max(top_edge(style, &font) + shift);
                        bottom = bottom.max(bottom_edge(style, &font) - shift);
                        if !out.is_empty() {
                            let lo = (lo as usize).clamp(range.start, range.end);
                            let hi = (hi as usize).clamp(lo, range.end);
                            let mut text = self.text[lo..hi].to_owned();
                            let tlen = text.len() as u32;
                            let glyphs = out
                                .iter()
                                .map(|(g, adv)| {
                                    // The hyphen of a word broken at the end
                                    // of a line is not in the text of the
                                    // paragraph; it gets its own, so that
                                    // every glyph can be traced to a character.
                                    let range = if g.start == g.end && g.c == '-' {
                                        let at = text.len() as u32;
                                        text.push('-');
                                        at..at + 1
                                    } else {
                                        (g.start.saturating_sub(lo as u32)).min(tlen)
                                            ..(g.end.saturating_sub(lo as u32)).min(tlen)
                                    };
                                    Glyph {
                                        id: g.id,
                                        x_advance: *adv,
                                        x_offset: g.x_off,
                                        y_offset: g.y_off,
                                        range,
                                    }
                                })
                                .collect();
                            placed.push((
                                run_start,
                                shift,
                                Item::Text(TextRun {
                                    font: font.clone(),
                                    size: style.size,
                                    fill: style.color.clone(),
                                    stroke: style.text_stroke.clone(),
                                    lang: style.lang.clone(),
                                    text,
                                    glyphs,
                                    link: style.link.as_ref().map(|l| l.id),
                                }),
                            ));
                        }
                        if x > run_start
                            && (style.underline
                                || style.strike
                                || style.overline
                                || style.highlight.is_some()
                                || style.link.is_some())
                        {
                            decos.push((run_start, x - run_start, style, font));
                        }
                        i = j;
                    }
                }
            }
        }
        if !any_text && placed.is_empty() || (top == 0.0 && bottom == 0.0 && !any_text) {
            let font = engine.font(&self.style)?;
            top = top.max(top_edge(&self.style, &font));
            bottom = bottom.max(bottom_edge(&self.style, &font));
        }

        let natural = x - offset;
        let _ = natural;
        let factor = self.style.align.factor(self.rtl);
        let frame_width = width;
        let align_offset = remaining.max(0.0) * factor
            + if remaining < 0.0 && self.rtl {
                remaining
            } else {
                0.0
            };
        let mut frame = Frame::new(Size::new(frame_width, top + bottom));
        frame.baseline = Some(top);

        // Backgrounds first, then text, then lines over it.
        for (dx, w, style, font) in &decos {
            if let Some(h) = &style.highlight {
                let t = top_edge(style, font) + shift_of(style);
                let b = style.size * -font.metrics().descender - shift_of(style);
                frame.push(
                    Point::new(align_offset + dx, top - t),
                    Item::Shape(Shape::rect(Size::new(*w, t + b), h.clone())),
                );
            }
        }
        for (dx, shift, item) in placed {
            let y = match &item {
                Item::Text(_) => top - shift,
                _ => top - shift,
            };
            frame.push(Point::new(align_offset + dx, y), item);
        }
        for (dx, w, style, font) in decos {
            let fm = font.metrics();
            let shift = shift_of(style);
            let mut line_at = |pos: f64, thickness: f64| {
                frame.push(
                    Point::new(align_offset + dx, top - shift - pos * style.size),
                    Item::Shape(Shape::line(
                        Point::new(w, 0.0),
                        Stroke::new(style.color.clone(), thickness * style.size),
                    )),
                );
            };
            if style.underline {
                line_at(fm.underline.0, fm.underline.1);
            }
            if style.strike {
                line_at(fm.strikethrough.0, fm.strikethrough.1);
            }
            if style.overline {
                line_at(fm.overline.0, fm.overline.1);
            }
            if let Some(dest) = &style.link {
                let t = style.size * fm.ascender;
                let b = style.size * -fm.descender;
                frame.push(
                    Point::new(align_offset + dx, top - shift - t),
                    Item::Link(dest.to.clone(), Size::new(w, t + b), dest.id),
                );
            }
        }
        let _ = line.end;
        Ok(frame)
    }
}

/// The lines of a paragraph as frames, each as wide as `width` if that is
/// finite, and as wide as its content otherwise.
pub fn layout_par(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    width: Abs,
    expand: bool,
    indent_first: bool,
) -> Result<Vec<Frame>> {
    engine.tick()?;
    let mut col = Collector {
        text: String::new(),
        segs: Vec::new(),
        quoter: crate::quotes::Quoter::new(),
        after_formula: false,
    };
    let hang = style.abs(style.hanging_indent).max(0.0);
    if indent_first {
        col.push_space(style.abs(style.first_line_indent));
    }
    collect(engine, nodes, style, width, &mut col)?;
    if col.text.len() > engine.limits.max_paragraph_bytes {
        return Err(super::Error::Limit(format!(
            "a paragraph is longer than {} bytes",
            engine.limits.max_paragraph_bytes
        )));
    }

    // Directions.
    let rtl = style.rtl();
    let any_rtl = rtl
        || col.text.chars().any(|c| {
            matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff | 0x202b | 0x202e | 0x2067)
        });
    let levels: Vec<u8> = if any_rtl {
        let base = if rtl {
            unicode_bidi::Level::rtl()
        } else {
            unicode_bidi::Level::ltr()
        };
        let info = unicode_bidi::BidiInfo::new(&col.text, Some(base));
        info.levels.iter().map(|l| l.number()).collect()
    } else {
        Vec::new()
    };
    let base_level = u8::from(rtl);
    let level_at = |i: usize| levels.get(i).copied().unwrap_or(base_level);

    // Shape.
    let text = col.text;
    let mut items = Vec::with_capacity(col.segs.len());
    for (range, seg) in col.segs {
        match seg {
            Seg::Space(width, fr, leader) => items.push(PItem::Space {
                fr,
                leader,
                at: range.start,
                level: if range.start < text.len() {
                    level_at(range.start)
                } else {
                    base_level
                },
                width,
            }),
            Seg::Object(frame, after) => items.push(PItem::Object {
                level: level_at(range.start),
                range,
                frame,
                after,
            }),
            Seg::Text(st) => {
                // Split where the direction changes.
                let mut a = range.start;
                while a < range.end {
                    let level = level_at(a);
                    let mut b = a + 1;
                    while b < range.end && (level_at(b) == level || !text.is_char_boundary(b)) {
                        b += 1;
                    }
                    let glyphs = shape(engine, &text, a..b, &st, level % 2 == 1)?;
                    items.push(PItem::Text {
                        range: a..b,
                        level,
                        style: st.clone(),
                        glyphs,
                    });
                    a = b;
                }
            }
        }
    }

    // Prefix sums.
    let n = text.len();
    let mut widths = vec![0.0; n + 1];
    let mut stretch = vec![0.0; n + 1];
    let mut shrink = vec![0.0; n + 1];
    let mut justifiables = vec![0u32; n + 1];
    let mut unsafe_at = vec![false; n + 1];
    let mut gaps = HashMap::new();
    for item in &items {
        match item {
            PItem::Text { glyphs, .. } => {
                for g in glyphs {
                    let i = (g.start as usize).min(n.saturating_sub(1)) + 1;
                    widths[i] += g.adv;
                    if g.is_space() {
                        stretch[i] += g.stretch();
                        shrink[i] += g.shrink();
                        justifiables[i] += 1;
                    }
                    if g.unsafe_break {
                        unsafe_at[g.start as usize] = true;
                    }
                }
            }
            PItem::Object {
                range,
                frame,
                after,
                ..
            } => {
                widths[range.start + 1] += frame.size.w + after;
                if *after != 0.0 {
                    gaps.insert(range.end, *after);
                }
            }
            PItem::Space { at, width, .. } => {
                let i = (*at).min(n.saturating_sub(1)) + 1;
                if n > 0 {
                    widths[i] += *width;
                }
            }
        }
    }
    for i in 1..=n {
        widths[i] += widths[i - 1];
        stretch[i] += stretch[i - 1];
        shrink[i] += shrink[i - 1];
        justifiables[i] += justifiables[i - 1];
    }
    // Item boundaries are always safe: items are shaped on their own.
    for item in &items {
        let r = item.range();
        unsafe_at[r.start] = false;
        unsafe_at[r.end] = false;
    }

    let mut cover = vec![(u32::MAX, u32::MAX); n + 1];
    let mut mono = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let PItem::Text { glyphs, level, .. } = item else {
            mono.push(true);
            continue;
        };
        // The glyphs of one cluster share its range; it is filled once.
        let mut filled = (u32::MAX, u32::MAX);
        for (k, g) in glyphs.iter().enumerate() {
            if filled == (g.start, g.end) {
                continue;
            }
            filled = (g.start, g.end);
            let end = (g.end as usize).min(n);
            for slot in cover.iter_mut().take(end + 1).skip(g.start as usize + 1) {
                if slot.0 == u32::MAX {
                    *slot = (index as u32, k as u32);
                }
            }
        }
        mono.push(if level % 2 == 1 {
            glyphs.windows(2).all(|w| w[0].start >= w[1].start)
        } else {
            glyphs.windows(2).all(|w| w[0].start <= w[1].start)
        });
    }

    let p = Prepared {
        text,
        items,
        style: style.clone(),
        justify: style.justify,
        hang,
        widths,
        stretch,
        shrink,
        justifiables,
        unsafe_at,
        gaps,
        rtl,
        any_rtl,
        cover,
        mono,
    };

    let break_width = (width - hang).max(0.0);
    let optimized = match style.linebreaks {
        Linebreaks::Auto => style.justify,
        Linebreaks::Simple => false,
        Linebreaks::Optimized => true,
    };
    let breaks = if optimized && width.is_finite() {
        p.break_optimized(engine, break_width)?
    } else {
        p.break_simple(engine, break_width)?
    };

    let mut lines = Vec::with_capacity(breaks.len());
    let mut start = 0;
    for (end, bp) in breaks {
        engine.tick()?;
        lines.push(p.line(engine, start, end, bp)?);
        start = end;
    }
    // Without a width to fill, the paragraph is as wide as its widest line.
    let final_width = if !width.is_finite() || !expand {
        let natural = lines.iter().map(|l| l.metrics.width).fold(0.0, f64::max) + hang;
        natural.min(width)
    } else {
        width
    };
    let mut frames = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        frames.push(p.commit(engine, line, final_width, i == 0)?);
    }
    fit_paints(&mut frames, style.abs(style.leading));
    Ok(frames)
}

/// Fits gradients and patterns on text to the paragraph as a whole, so that
/// they run over all of its lines instead of starting anew with every word.
fn fit_paints(lines: &mut [Frame], leading: Abs) {
    fn paints(item: &mut Item) -> [Option<&mut crate::paint::Paint>; 2] {
        match item {
            Item::Text(run) => [
                Some(&mut run.fill),
                run.stroke.as_mut().map(|s| &mut s.paint),
            ],
            Item::Shape(s) => [s.fill.as_mut(), s.stroke.as_mut().map(|s| &mut s.paint)],
            _ => [None, None],
        }
    }
    let any = lines
        .iter_mut()
        .flat_map(|l| &mut l.items)
        .any(|(_, item)| paints(item).into_iter().flatten().any(|p| p.varies()));
    if !any {
        return;
    }
    let (mut left, mut right, mut height) = (f64::INFINITY, f64::NEG_INFINITY, -leading);
    for line in lines.iter() {
        height += line.size.h + leading;
        for (pos, item) in &line.items {
            if let Item::Text(run) = item {
                left = left.min(pos.x);
                right = right.max(pos.x + run.width());
            }
        }
    }
    if left >= right {
        return;
    }
    let mut top = 0.0;
    for line in lines {
        for (pos, item) in &mut line.items {
            let area = (
                Point::new(left - pos.x, -top - pos.y),
                Size::new(right - left, height),
            );
            for paint in paints(item).into_iter().flatten() {
                paint.fit(area);
            }
        }
        top += line.size.h + leading;
    }
}

/// The horizontal alignment that applies to a block in this style.
pub fn halign_factor(style: &Style) -> f64 {
    style.align.factor(style.rtl())
}
