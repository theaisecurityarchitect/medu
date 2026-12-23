//! Paragraphs: shaping text, breaking it into lines and building the lines.
//!
//! The cost model and the order of the line breaking steps follow Typst
//! (`typst-layout`, `inline/linebreak.rs` and `inline/line.rs`, Apache-2.0),
//! so that both systems break the same text the same way. See `NOTICE`.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use super::{Engine, Result, cjk};
use crate::font::Font;
use crate::frame::{Frame, Glyph, Item, Shape, TextRun, rounded_rect_path};
use crate::geom::{Abs, Color, Corners, Point, Size, Stroke};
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
    /// The font size.
    em: Abs,
    /// How much wider it may become in a justified line.
    stretch: Abs,
    /// How much narrower it may become on the left and on the right.
    shrink: [Abs; 2],
    /// Space set between Chinese or Japanese signs and Latin letters, on the
    /// left and on the right. It is dropped at the ends of a line.
    gap: [Abs; 2],
    /// What a line still lacks may be added after it.
    flex: bool,
}

impl SGlyph {
    fn is_space(&self) -> bool {
        matches!(self.c, ' ' | '\u{a0}' | '\u{3000}')
    }

    fn shrinks(&self) -> Abs {
        self.shrink[0] + self.shrink[1]
    }

    fn is_cjk(&self) -> bool {
        cjk::is_sign(self.c) || cjk::is_mark(self.c, self.adv, self.em)
    }

    /// Takes `amount` off the left side of a mark that is half empty.
    fn cut_left(&mut self, amount: Abs) {
        self.x_off -= amount;
        self.adv -= amount;
        self.shrink[0] -= amount;
    }

    /// Takes `amount` off its right side.
    fn cut_right(&mut self, amount: Abs) {
        self.adv -= amount;
        self.shrink[1] -= amount;
    }

    /// What is dropped from its left side where it begins a line: its width
    /// and how much of that could shrink.
    fn at_start(&self) -> (Abs, Abs) {
        if cjk::opens(self.c, self.adv, self.em) {
            (self.shrink[0], self.shrink[0])
        } else if self.gap[0] > 0.0 {
            (self.gap[0], self.shrink[0])
        } else {
            (0.0, 0.0)
        }
    }

    /// What is dropped from its right side where it ends a line.
    fn at_end(&self, marks: cjk::Marks) -> (Abs, Abs) {
        if cjk::closes(self.c, self.adv, self.em, marks) {
            (self.shrink[1], self.shrink[1])
        } else if self.gap[1] > 0.0 {
            (self.gap[1], self.shrink[1])
        } else {
            (0.0, 0.0)
        }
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
    Space(Abs, f64, Option<Rc<Filling>>),
}

/// What fills a gap that stretches.
#[derive(Debug)]
enum Filling {
    /// Copies of a piece: the dots of a table of contents.
    Leader(Leader),
    /// A box whose width is a share of the room.
    Box(Box<Node>, Rc<Style>),
}

/// A piece that is repeated.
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
        leader: Option<Rc<Filling>>,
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
    /// Whether a forced break was the last thing added.
    after_break: bool,
    /// Where the numbers of pages are.
    counts: Vec<Range<usize>>,
}

impl Collector {
    /// Adds the number of a page, or how many there are.
    fn push_count(&mut self, s: &str, style: &Rc<Style>) {
        let start = self.text.len();
        self.push_text(s, style);
        self.counts.push(start..self.text.len());
    }

    pub(super) fn push_text(&mut self, s: &str, style: &Rc<Style>) {
        let mut s = s;
        if self.after_break {
            // A line does not begin with the space between two words.
            s = s.trim_start_matches(' ');
        }
        if s.is_empty() {
            return;
        }
        self.after_break = false;
        if std::mem::take(&mut self.after_formula) && !s.starts_with(char::is_whitespace) {
            // A sign right after a formula stays with it.
            self.push_text("\u{2060}", style);
        }
        let quoted;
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
                        // Only a break asked for may fill its line.
                        '\u{2028}' => '\n',
                        c => c,
                    });
                }
            }
            Case::Upper => self
                .text
                .push_str(&s.to_uppercase().replace('\u{2028}', "\n")),
            Case::Lower => self
                .text
                .push_str(&s.to_lowercase().replace('\u{2028}', "\n")),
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

    /// Ends the line. The line separator tells a break whose line is
    /// justified.
    fn push_break(&mut self, justify: bool, style: &Rc<Style>) {
        let start = self.text.len();
        self.text.push(if justify { '\u{2028}' } else { '\n' });
        self.segs
            .push((start..self.text.len(), Seg::Text(style.clone())));
        (self.after_formula, self.after_break) = (false, true);
    }

    /// Takes away the spaces at the end of the paragraph, which would move
    /// its last line. Those that are drawn stay.
    fn trim_end(&mut self) {
        if let Some((range, Seg::Text(style))) = self.segs.last_mut()
            && style.underline.is_none()
            && style.strike.is_none()
            && style.overline.is_none()
            && style.highlight.is_none()
        {
            let kept = self.text[range.clone()].trim_end_matches(' ').len();
            if kept > 0 {
                range.end = range.start + kept;
                let end = range.end;
                self.text.truncate(end);
            }
        }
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
        self.after_break = false;
        let start = self.text.len();
        self.text.push(OBJ);
        self.segs
            .push((start..self.text.len(), Seg::Object(frame, 0.0)));
    }

    /// Adds a formula: parts between which the line may end. It stays with
    /// a word or sign right beside it.
    fn push_parts(&mut self, parts: Vec<super::math::Part>, style: &Rc<Style>) {
        self.after_break = false;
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

    fn push_fr(&mut self, fr: f64, leader: Option<Rc<Filling>>) {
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
    engine: &mut Engine,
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
        "underline" if explicit.underline.is_none() => {
            style.with(|s| s.underline = Some(Default::default()))
        }
        "strike" if explicit.strike.is_none() => {
            style.with(|s| s.strike = Some(Default::default()))
        }
        "overline" if explicit.overline.is_none() => {
            style.with(|s| s.overline = Some(Default::default()))
        }
        "highlight" if explicit.highlight.is_none() => style.with(|s| {
            s.highlight = Some(Default::default());
        }),
        "sub" | "super" => {
            // The font knows best how small and how high.
            let Ok(font) = engine.font(&style) else {
                return style;
            };
            let m = font.metrics();
            let m = if kind == "sub" {
                m.subscript
            } else {
                m.superscript
            };
            style.with(|s| {
                if explicit.size.is_none() {
                    s.size = outer.size * m.size;
                }
                let (up, right, around) = match outer.script {
                    Some(o) => (o.up, o.right, o.around),
                    None => (0.0, 0.0, outer.size),
                };
                s.script = Some(Script {
                    up: up + outer.size * m.up,
                    right: right + outer.size * m.right,
                    around,
                });
            })
        }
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
                if span.style.line_numbers.is_some() {
                    engine.warn(
                        "\"line-numbers\" belongs to whole paragraphs; on a part of one it does nothing"
                            .into(),
                    );
                }
                let inner = if matches!(span.kind.as_str(), "sub" | "super")
                    && span.style.size.is_none()
                    // Text in another font may not have them.
                    && span.text.0.iter().all(|n| matches!(n, Node::Text(_)))
                    && has_script_glyphs(
                        engine,
                        &applied,
                        &super::pages::plain_text(&span.text.0, None),
                        span.kind == "super",
                    ) {
                    with_script_feature(&applied, span.kind == "super")
                } else {
                    span_style(engine, &span.kind, style, applied, &span.style)
                };
                collect(engine, &span.text.0, &inner, width, out)?;
            }
            Node::Link(link) => {
                let dest = engine.destination(&link.to);
                let dest = engine.link_to(dest);
                let inner = style.apply(&link.style).with(|s| s.link = Some(dest));
                collect(engine, &link.text.0, &inner, width, out)?;
            }
            Node::Linebreak(b) => out.push_break(b.justify, style),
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
                out.push_count(&text, style);
            }
            Node::PageCount(p) => {
                let text = engine.page_count_text(p.numbering.as_deref());
                out.push_count(&text, style);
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
                let (text, word, dest) = engine.reference(r);
                if ends_with_word(&out.text, &word) {
                    let short = |s: &str| s.chars().take(80).collect::<String>();
                    let (shown, word, text) = (short(&r.to), short(&word), short(&text));
                    engine.warn(format!(
                        "\"{word}\" is printed twice: the reference to \"{shown}\" prints \"{text}\" by itself, so leave out the word before it"
                    ));
                }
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
                            super::pages::NO_SOURCES.to_owned()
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
                // What fills a gap says nothing.
                let says = std::mem::take(&mut engine.says_words);
                let frame =
                    super::flow::layout_inline_block(engine, &repeat.content.0, &st, unbounded);
                engine.says_words = says;
                let frame = frame?;
                let gap = st.abs(repeat.gap).max(0.0);
                let cost = weight(&frame, 0);
                let leader = Leader { frame, gap, cost };
                out.push_fr(1.0, Some(Rc::new(Filling::Leader(leader))));
            }
            Node::InlineBox(b) if matches!(b.width, crate::geom::Sizing::Fr(_)) => {
                let crate::geom::Sizing::Fr(fr) = b.width else {
                    continue;
                };
                let filling = Filling::Box(Box::new(node.clone()), style.clone());
                out.push_fr(fr.clamp(0.0, 1.0e6), Some(Rc::new(filling)));
            }
            Node::Field(f) if matches!(f.width, crate::geom::Sizing::Fr(_)) => {
                let crate::geom::Sizing::Fr(fr) = f.width else {
                    continue;
                };
                let filling = Filling::Box(Box::new(node.clone()), style.clone());
                out.push_fr(fr.clamp(0.0, 1.0e6), Some(Rc::new(filling)));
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
            engine,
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
    let Ok(mut font) = engine.font(style) else {
        return false;
    };
    if let Some(c) = text.chars().find(|c| !font.covers(*c)) {
        // Another font will set this text.
        let tried = [font.base()];
        let other = engine
            .fonts
            .select_fallback(&style.fonts, style.face(), &tried, |f| f.covers(c));
        let Some(other) = other else { return false };
        font = engine.instance(other, style);
    }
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

/// Whether a text ends with a word or its plural, whether or not a space
/// follows it.
fn ends_with_word(text: &str, word: &str) -> bool {
    if word.is_empty() || word.len() > 80 {
        return false;
    }
    let text = text.trim_end();
    // Short words with an ending are often others: "as" is no plural of "A".
    let endings: &[&str] = match word.chars().count() {
        0..=3 => &[""],
        _ => &["", "s", "es", "e", "en", "n"],
    };
    endings.iter().any(|ending| {
        let Some(at) = text.len().checked_sub(word.len() + ending.len()) else {
            return false;
        };
        // Chinese and Japanese have no space before a word.
        let is_whole = |before: &str| {
            let next = word.chars().next().is_some_and(cjk::is_sign);
            next || !before.ends_with(char::is_alphanumeric)
        };
        text.is_char_boundary(at)
            && text.ends_with(ending)
            && text[at..text.len() - ending.len()].to_lowercase() == word.to_lowercase()
            && is_whole(&text[..at])
    })
}

/// Another font that has all letters of a sign, looked for once.
fn other_font<'t>(
    engine: &Engine,
    style: &Style,
    sign: &'t str,
    tried: &[usize],
    known: &mut HashMap<&'t str, Option<Font>>,
) -> Option<Font> {
    known
        .entry(sign)
        .or_insert_with(|| {
            let (fonts, face) = (&engine.fonts, style.face());
            fonts.select_fallback(&style.fonts, face, tried, |font| {
                sign.chars().all(|c| is_invisible(c) || font.covers(c))
            })
        })
        .clone()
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
    let mut shaped = engine.shaping.take().unwrap_or_default();
    shaped.clear();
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
    let plan = engine.plan(font, &shaped, &feats);
    let options = harfrust::ShapeOptions::new()
        .plan(Some(&plan))
        .features(&feats)
        .point_size(Some(style.size as f32));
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
    let kept = out.len();
    let mut i = 0;
    // Up to where a sign was found to be in no other font, so that it is
    // looked at once and not again for each of its glyphs.
    let mut hopeless = 0usize;
    let mut others = HashMap::new();
    while i < n {
        let info = &infos[i];
        let cstart = info.cluster.min(len);
        let cend = ends[i].max(cstart);
        let c = text[range.start + cstart as usize..]
            .chars()
            .next()
            .unwrap_or(' ');
        if info.glyph_id == 0 && !is_invisible(c) && i >= hopeless {
            // A sign without a glyph. Its glyphs stand together.
            let mut j = i + 1;
            while j < n && infos[j].cluster == info.cluster {
                j += 1;
            }
            let sign = &text[range.start + cstart as usize..range.start + cend as usize];
            let first = sign
                .chars()
                .find(|c| !is_invisible(*c) && !font.covers(*c))
                .unwrap_or(c);
            // What this font has of the same sign goes away again, if the
            // other font has all of it.
            let begun = out[kept..]
                .iter()
                .rev()
                .take_while(|g| g.start == base + cstart)
                .count();
            tried.push(font.base());
            // A font that has all of the sign, or else what is missing here,
            // or at least a part of it.
            let fallback = if tried.len() <= 8 {
                other_font(engine, style, sign, tried, &mut others).or_else(|| {
                    let at = sign.find(first).unwrap_or(0);
                    let one = &sign[at..at + first.len_utf8()];
                    other_font(engine, style, one, tried, &mut others)
                        .filter(|font| begun == 0 || font.covers(c))
                        .or_else(|| {
                            let mut parts = sign.char_indices().filter(|(_, c)| !is_invisible(*c));
                            (begun == 0 && !sign.chars().any(|c| font.covers(c)))
                                .then(|| {
                                    parts.find_map(|(at, c)| {
                                        let one = &sign[at..at + c.len_utf8()];
                                        other_font(engine, style, one, tried, &mut others)
                                    })
                                })
                                .flatten()
                        })
                })
            } else {
                None
            };
            if let Some(fb) = fallback {
                // The signs after it go along, up to one that is not in this
                // font but in another, so that fonts are not looked for
                // within fonts and each letter that is somewhere is found.
                while j < n && infos[j].glyph_id == 0 {
                    let from = infos[j].cluster.min(len);
                    let to = ends[j].max(from);
                    let next = &text[range.start + from as usize..range.start + to as usize];
                    let is_elsewhere = next.char_indices().any(|(at, c)| {
                        !is_invisible(c)
                            && !fb.covers(c)
                            && other_font(
                                engine,
                                style,
                                &next[at..at + c.len_utf8()],
                                tried,
                                &mut others,
                            )
                            .is_some()
                    });
                    if is_elsewhere {
                        break;
                    }
                    let cluster = infos[j].cluster;
                    while j < n && infos[j].cluster == cluster {
                        j += 1;
                    }
                }
                let (lo, hi) = if rtl {
                    (infos[j - 1].cluster.min(len), cend)
                } else {
                    (cstart, ends[j - 1].max(cstart))
                };
                let sub = range.start + lo as usize..range.start + hi as usize;
                out.truncate(out.len() - begun);
                let fb = engine.instance(fb, style);
                shape_with(engine, text, sub, style, rtl, &fb, tried, out);
                tried.pop();
                i = j;
                continue;
            }
            tried.pop();
            hopeless = j;
            for c in sign
                .chars()
                .filter(|c| !is_invisible(*c) && !font.covers(*c))
            {
                engine.warn_missing_glyph(c, style);
            }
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
            if i + 1 == n || infos[i + 1].cluster != info.cluster {
                adv += tracking;
            }
        }
        let id = u16::try_from(info.glyph_id).unwrap_or(0);
        out.push(SGlyph {
            font: font.clone(),
            id,
            adv,
            x_off: f64::from(pos.x_offset) * scale,
            y_off: f64::from(pos.y_offset) * scale,
            start: base + cstart,
            end: base + cend,
            unsafe_break: info.unsafe_to_break(),
            c,
            hidden,
            em: style.size,
            stretch: 0.0,
            shrink: [0.0; 2],
            gap: [0.0; 2],
            flex: false,
        });
        i += 1;
    }
    engine.shaping = Some(shaped);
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
    for glyph in out.iter().filter(|g| !g.hidden) {
        engine.look_at_glyph(&glyph.font, glyph.id)?;
    }
    // It is the space between letters: after the last one there is none.
    let tracking = style.abs(style.tracking);
    if let Some(last) = out.last_mut()
        && !last.hidden
    {
        last.adv -= tracking;
    }
    loosen(&mut out, style);
    Ok(out)
}

/// Says of each glyph how much it may give way in a justified line, and sets
/// the marks and the spaces of Chinese and Japanese text. `glyphs` are in
/// visual order.
fn loosen(glyphs: &mut [SGlyph], style: &Style) {
    let marks = cjk::Marks::of(&style.lang, style.region.as_deref());
    let em = style.size;
    let (least, most) = style.limits.tracking;
    let (least, most) = (least.at(em).min(0.0), most.at(em).max(0.0));
    let n = glyphs.len();
    let mut any = false;
    for i in 0..n {
        let alone = i + 1 == n || glyphs[i + 1].start != glyphs[i].start;
        let g = &mut glyphs[i];
        // At most three quarters of a glyph go away: a line whose glyphs
        // have no width is never full.
        let limited = |v: Abs| v.min(g.adv * 0.75).max(0.0);
        if g.is_space() {
            let (min, max) = style.limits.spacing;
            g.stretch = (max * g.adv + most - g.adv).max(0.0);
            g.shrink[1] = limited(g.adv - min * g.adv - least);
            g.flex = true;
        } else if cjk::opens(g.c, g.adv, em) {
            g.shrink[0] = g.adv / 2.0;
        } else if cjk::closes(g.c, g.adv, em, marks) {
            g.shrink[1] = g.adv / 2.0;
        } else if cjk::is_centered(g.c, g.adv, em, marks) {
            g.shrink = [g.adv / 4.0; 2];
        } else if alone && !g.hidden {
            g.stretch = most;
            g.shrink[1] = limited(-least);
        }
        if !g.is_space() && g.c > '\u{7f}' && g.is_cjk() {
            g.flex = true;
            any = true;
        }
    }
    if !any {
        return;
    }
    // Two marks in a row share the room between them.
    for i in 1..n {
        let (a, b) = glyphs.split_at_mut(i);
        let (Some(a), Some(b)) = (a.last_mut(), b.first_mut()) else {
            continue;
        };
        let half = a.adv / 2.0;
        if marks != cjk::Marks::Taiwan
            && cjk::is_mark(a.c, a.adv, em)
            && cjk::is_mark(b.c, b.adv, em)
            && a.shrink[1] + b.shrink[0] >= half - 1e-9
        {
            let left = a.shrink[1].min(half);
            a.cut_right(left);
            b.cut_left(half - left);
        }
        part(a, b, style);
    }
}

/// Sets a quarter of an em between a Chinese or Japanese sign and a Latin
/// letter or a digit. It may shrink to half of that.
fn part(a: &mut SGlyph, b: &mut SGlyph, style: &Style) {
    if !style.cjk_latin_spacing {
        return;
    }
    let (gap, give) = (style.size * 0.25, style.size * 0.125);
    if cjk::is_sign(a.c) && cjk::is_western(b.c) && a.gap[1] == 0.0 {
        a.adv += gap;
        a.gap[1] = gap;
        a.shrink[1] += give;
    } else if cjk::is_western(a.c) && cjk::is_sign(b.c) && b.gap[0] == 0.0 {
        b.adv += gap;
        b.x_off += gap;
        b.gap[0] = gap;
        b.shrink[0] += give;
        a.flex = true;
    }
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
                stroke: style.text_stroke.clone().map(Box::new),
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
    /// Where web addresses are.
    addresses: Vec<Range<usize>>,
    /// Where the numbers of pages are.
    counts: Vec<Range<usize>>,
    /// For every byte offset, the item and the glyph that end at or span
    /// over it (`u32::MAX` if none).
    cover: Vec<(u32, u32)>,
    marks: cjk::Marks,
    /// Where lines may end inside of words written together.
    words: Rc<[usize]>,
    /// Letters give way in justified lines too.
    letters: bool,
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
        let quotes = text.contains(['“', '”', '‘', '’']) && text.chars().any(cjk::is_sign);
        let mut last = 0;
        let mut inner = self.words.iter().copied().peekable();
        let mut points = unicode_linebreak::linebreaks(text).peekable();
        loop {
            // The rules for text know nothing of web addresses.
            let (before, after) = text.split_at(last);
            if before.ends_with("://") || after.starts_with("www.") {
                let address = web_address(after);
                let base = last;
                address_breaks(address, |i| f(base + i, Breakpoint::Normal));
                last += address.len();
                while points.peek().is_some_and(|(point, _)| *point < last) {
                    points.next();
                }
            }
            let next = points.peek().map_or(text.len(), |(point, _)| *point);
            if let Some(point) = inner.next_if(|point| *point < next) {
                if point > last {
                    f(point, Breakpoint::Normal);
                    last = point;
                }
                continue;
            }
            let Some((point, kind)) = points.next() else {
                break;
            };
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
            if quotes {
                let mut from = last;
                for (i, _) in text[last..point].char_indices().skip(1) {
                    let at = last + i;
                    if cjk::breaks_at_quote(&text[..at], &text[at..]) {
                        if hyphenate {
                            self.hyphenations(from, at, &mut f);
                        }
                        f(at, Breakpoint::Normal);
                        from = at;
                    }
                }
                last = from;
            }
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

    /// The first glyph of the cluster that begins at `offset`.
    fn glyph_after(&self, offset: usize) -> Option<&SGlyph> {
        let &(item, glyph) = self.cover.get(offset + 1)?;
        match self.items.get(item as usize)? {
            PItem::Text { glyphs, .. } => glyphs
                .get(glyph as usize)
                .filter(|g| g.start as usize == offset),
            _ => None,
        }
    }

    /// The hyphen a line begins with because the line before ended with one,
    /// as some languages want it.
    fn repeated_hyphen(&self, start: usize, end: usize) -> bool {
        start > 0
            && self.text[..start].ends_with('-')
            && self
                .style_at(start - 1)
                .is_some_and(|s| repeats_hyphen(&s.lang, &self.text[start..end]))
            && !self.in_address(start)
    }

    /// Whether a place lies within a web address, where nothing may be added.
    fn in_address(&self, at: usize) -> bool {
        let next = self.addresses.partition_point(|a| a.end < at);
        self.addresses.get(next).is_some_and(|a| a.start <= at)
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

/// Whether a hyphen at the end of a line comes again at the start of the next
/// one: in Czech, Croatian, Polish, Portuguese, Slovak and Lower Sorbian, and
/// in Spanish before a small letter.
fn repeats_hyphen(lang: &str, following: &str) -> bool {
    match lang {
        "cs" | "hr" | "pl" | "pt" | "sk" | "dsb" => true,
        "es" => following.chars().next().is_some_and(|c| !c.is_uppercase()),
        _ => false,
    }
}

/// The parts of words that are web addresses, from the sign that says so.
fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if !text.contains("://") && !text.contains("www.") {
        return out;
    }
    let mut from = 0;
    for word in text.split(char::is_whitespace) {
        let sign = |s: &str| word.find(s).map(|i| i + s.len());
        let first = [sign("://"), sign("www.")].into_iter().flatten().min();
        if let Some(i) = first {
            out.push(from + i..from + word.len());
        }
        from += word.len();
        from += text[from..].chars().next().map_or(0, char::len_utf8);
    }
    out
}

/// The web address a text begins with, without the punctuation after it.
fn web_address(text: &str) -> &str {
    let mut open: Vec<char> = Vec::new();
    let mut end = 0;
    for (i, c) in text.char_indices() {
        let inside = match c {
            '(' | '[' => {
                open.push(c);
                true
            }
            ')' => open.pop() == Some('('),
            ']' => open.pop() == Some('['),
            c => c.is_alphanumeric() || "!#$%&*+,-./:;=?@_~'".contains(c),
        };
        if !inside {
            break;
        }
        end = i + c.len_utf8();
    }
    text[..end].trim_end_matches(['!', ',', '.', ':', ';', '?', '\''])
}

/// Where a line may end within a web address: between signs, and where
/// letters and digits meet. Long pieces may break anywhere.
fn address_breaks(address: &str, mut f: impl FnMut(usize)) {
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        Letter,
        Digit,
        Open,
        Sign,
    }
    let mut from = 0;
    let mut before = Kind::Sign;
    for (at, c) in address.char_indices() {
        let kind = match c {
            c if c.is_alphabetic() => Kind::Letter,
            c if c.is_numeric() => Kind::Digit,
            '(' | '[' => Kind::Open,
            _ => Kind::Sign,
        };
        let apart = if kind == Kind::Sign {
            before == Kind::Sign
        } else {
            kind != before
        };
        if at > 0 && before != Kind::Open && apart {
            if at - from < 16 {
                f(at);
            } else {
                for (i, c) in address[from..at].char_indices() {
                    f(from + i + c.len_utf8());
                }
            }
            from = at;
        }
        before = kind;
    }
    if address.len() - from >= 16 {
        for (i, c) in address[from..].char_indices() {
            let at = from + i + c.len_utf8();
            if at < address.len() {
                f(at);
            }
        }
    }
}

impl Prepared {
    /// Whether the line is stretched to the full width.
    fn justified(&self, end: usize, bp: Breakpoint) -> bool {
        self.text[..end].ends_with('\u{2028}') || (self.justify && bp != Breakpoint::Mandatory)
    }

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
                justify: self.justified(end, bp),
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
            if self.repeated_hyphen(start, end)
                && let Some((g, style)) = self.glyph_before(start)
            {
                m.width += engine.hyphen(&g.font, style.size).map_or(0.0, |h| h.1);
            } else if let Some(g) = self.glyph_after(start) {
                let (width, shrink) = g.at_start();
                m.width -= width;
                m.shrink -= shrink;
            }
            // The last glyph of the line does not give way.
            if !soft
                && trimmed > start
                && let Some((g, _)) = self.glyph_before(trimmed)
            {
                let (width, shrink) = g.at_end(self.marks);
                m.width -= width;
                m.shrink -= shrink;
                if g.is_space() || self.letters {
                    m.stretch -= g.stretch;
                    m.shrink -= g.shrinks() - shrink;
                }
                if g.flex && m.justifiables > 0 {
                    m.justifiables -= 1;
                }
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
        at: usize,
        level: u8,
        frame: &'a Frame,
        after: Abs,
    },
    Space {
        at: usize,
        level: u8,
        width: Abs,
        fr: f64,
        leader: Option<&'a Filling>,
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
    /// Where the text ends that is seen.
    trimmed: usize,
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
                            at: *at,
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
                            at: ir.start,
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
                    engine.look_at_glyph(&anchor.font, id)?;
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
                        em: style.size,
                        stretch: 0.0,
                        shrink: [0.0; 2],
                        gap: [0.0; 2],
                        flex: false,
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

        let repeated = self.repeated_hyphen(start, end);
        if repeated && let Some((before, style)) = self.glyph_before(start) {
            let hyphen = engine
                .hyphen(&before.font, style.size)
                .map(|(id, adv)| SGlyph {
                    id,
                    adv,
                    x_off: 0.0,
                    y_off: 0.0,
                    start: start as u32,
                    end: start as u32,
                    c: '-',
                    stretch: 0.0,
                    shrink: [0.0; 2],
                    gap: [0.0; 2],
                    flex: false,
                    ..before.clone()
                });
            if let Some(hyphen) = hyphen {
                engine.look_at_glyph(&hyphen.font, hyphen.id)?;
                items.insert(
                    0,
                    LItem::Text {
                        level: u8::from(self.rtl),
                        style,
                        glyphs: std::borrow::Cow::Owned(vec![hyphen]),
                        range: start..start,
                    },
                );
            }
        }
        // What stands at the ends of the line loses the space on that side,
        // and the last glyph does not give way.
        if !repeated && let Some(LItem::Text { glyphs, level, .. }) = items.first_mut() {
            let at = if *level % 2 == 1 { glyphs.len() - 1 } else { 0 };
            let (width, shrink) = glyphs[at].at_start();
            if width > 0.0 || shrink > 0.0 {
                let g = &mut glyphs.to_mut()[at];
                g.adv -= width;
                g.x_off -= width;
                g.shrink[0] -= shrink;
                g.gap[0] = 0.0;
            }
        }
        if !soft && let Some(LItem::Text { glyphs, level, .. }) = items.last_mut() {
            let at = if *level % 2 == 1 { 0 } else { glyphs.len() - 1 };
            let g = &glyphs[at];
            let (width, shrink) = g.at_end(self.marks);
            let stays = !g.is_space() && !self.letters;
            if width > 0.0 || shrink > 0.0 || !stays || g.flex {
                let g = &mut glyphs.to_mut()[at];
                g.adv -= width;
                g.shrink[1] -= shrink;
                g.gap[1] = 0.0;
                g.flex = false;
                if !stays {
                    g.stretch = 0.0;
                    g.shrink = [0.0; 2];
                }
            }
        }

        let mut m = Metrics {
            justify: self.justified(end, bp),
            dash,
            ..Default::default()
        };
        for item in &items {
            match item {
                LItem::Text { glyphs, .. } => {
                    for g in glyphs.iter() {
                        m.width += g.adv;
                        m.stretch += g.stretch;
                        m.shrink += g.shrinks();
                        m.justifiables += u32::from(g.flex);
                    }
                }
                LItem::Object { frame, after, .. } => m.width += frame.size.w + after,
                LItem::Space { width, .. } => m.width += *width,
            }
        }
        Ok(Line {
            items,
            metrics: m,
            trimmed,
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
    costs: &crate::style::BreakCosts,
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
        penalty += DEFAULT_RUNT_COST * costs.runt;
    }
    if let Breakpoint::Hyphen(l, r) = bp {
        const LIMIT: u8 = 5;
        let steps = LIMIT.saturating_sub(l) + LIMIT.saturating_sub(r);
        let extra = 0.15 * f64::from(steps);
        penalty += (1.0 + extra) * DEFAULT_HYPH_COST * costs.hyphenation;
    }
    if consecutive_dash {
        penalty += DEFAULT_HYPH_COST * costs.hyphenation;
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
                    &self.style.costs,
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
    line_size(style)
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
    line_size(style)
        * match style.bottom_edge {
            BottomEdge::Baseline => 0.0,
            BottomEdge::Descender => -m.descender,
        }
}

/// The size by which the line and the lines along a text are measured: small
/// raised and lowered letters do not change them.
fn line_size(style: &Style) -> Abs {
    style.script.map_or(style.size, |s| s.around)
}

/// How far the lines along a text are raised with it.
fn lift(style: &Style) -> Abs {
    style.abs(style.baseline_shift)
}

/// How far the letters are raised above the baseline of the line.
fn raised(style: &Style) -> Abs {
    style.script.map_or(0.0, |s| s.up) + style.abs(style.baseline_shift)
}

/// What goes with a run of text: its background, its lines and its link.
struct Deco<'a> {
    x: Abs,
    width: Abs,
    style: &'a Rc<Style>,
    font: Font,
    /// The text, among the items of the line.
    run: Option<usize>,
    lines: Vec<DecoLine>,
}

/// A piece of a line along a text, from its start and its baseline.
struct DecoLine {
    from: Abs,
    to: Abs,
    y: Abs,
    stroke: Stroke,
    behind: bool,
}

/// The pieces of a line along a run of text.
#[allow(clippy::too_many_arguments)]
fn text_line(
    engine: &mut Engine,
    parts: &crate::model::LineParts,
    position: f64,
    thickness: f64,
    evades: bool,
    style: &Style,
    run: &TextRun,
    width: Abs,
    ends: (bool, bool),
) -> Result<Vec<DecoLine>> {
    let em = line_size(style);
    let usual = Stroke::new(style.color.clone(), thickness * em);
    let Some(stroke) = parts.stroke.resolve(em, Some(usual)) else {
        return Ok(Vec::new());
    };
    // Below the baseline of the run.
    let below = parts.offset.map_or(-position * em, |o| o.at(em));
    let extent = parts.extent.at(em);
    // Within one line the pieces of a text have no ends of their own.
    let (start, end) = (
        if ends.0 { -extent } else { 0.0 },
        if ends.1 { width + extent } else { width },
    );
    if start >= end {
        return Ok(Vec::new());
    }
    let piece = |from: Abs, to: Abs| DecoLine {
        from,
        to,
        y: below - lift(style),
        stroke: stroke.clone(),
        behind: parts.background,
    };
    if !parts.evade.unwrap_or(evades) {
        return Ok(vec![piece(start, end)]);
    }
    // Where the outlines of the letters cross the line it leaves a gap, and
    // what is left between two gaps is drawn only if it is worth it.
    let (gap, least) = (0.08 * em, 0.162 * em);
    let mut crossings = vec![start - gap, end + gap];
    // Where the line is for letters that are raised more than it.
    let at_y = below + style.script.map_or(0.0, |s| s.up);
    let mut x = 0.0;
    for g in &run.glyphs {
        engine.tick()?;
        let outline = engine.outline(&run.font, g.id);
        engine.ticks(outline.len() / 16)?;
        crossings.extend(
            crate::frame::crossings(&outline, at_y / run.size)
                .map(|at| x + g.x_offset + at * run.size)
                .filter(|at| (start..=end).contains(at)),
        );
        x += g.x_advance;
    }
    crossings.sort_unstable_by(f64::total_cmp);
    let mut out = Vec::new();
    for pair in crossings.windows(2) {
        let (from, to) = (pair[0] + gap, pair[1] - gap);
        if to - from >= least {
            out.push(piece(from, to));
        }
    }
    Ok(out)
}

/// What text in a style looks like.
fn look(style: &Style, paragraph: &Style) -> crate::frame::Look {
    let color = |fill: Option<crate::paint::Paint>| fill.map(|p| p.color());
    // Raised or lowered glyphs of the font itself: whoever reads this may not
    // have the font.
    let own = |tag: &[u8; 4]| style.features.iter().any(|(t, v)| t == tag && *v > 0);
    let (size, up) = match (own(b"sups"), own(b"subs")) {
        (true, _) => (0.65 * style.size, 0.35 * style.size),
        (_, true) => (0.65 * style.size, -0.15 * style.size),
        _ => (style.size, 0.0),
    };
    crate::frame::Look {
        fonts: style.fonts.clone(),
        size,
        weight: style.weight,
        italic: style.italic,
        color: style.color.color(),
        lang: style.lang.clone(),
        link: style.link.as_ref().map(|l| (l.to.clone(), l.id)),
        lines: [&style.underline, &style.strike, &style.overline].map(|l| l.is_some()),
        ground: style.highlight.as_ref().and_then(|h| {
            color(
                h.fill
                    .resolve(Some(Color::Rgb(1.0, 0.992, 0.067, 0.63).into())),
            )
        }),
        smallcaps: style.smallcaps,
        up: raised(style) + up,
        rtl: paragraph.rtl(),
        align: paragraph.align,
    }
}

impl Prepared {
    /// Adds what the line says in the order in which it is written, and not
    /// in the one in which it is seen. `objects` are things that are no text,
    /// with their places in the text; `top` is the baseline.
    fn say(
        &self,
        line: &Line,
        top: Abs,
        mut objects: Vec<(usize, (Point, Item))>,
        frame: &mut Frame,
    ) {
        let words_as = |text: &str, style: &Style, ends: bool, counts: bool| {
            let words = crate::frame::Words {
                text: text.to_owned(),
                look: look(style, &self.style),
                ends,
                counts,
            };
            (
                Point::new(0.0, top),
                Item::Words(std::sync::Arc::new(words)),
            )
        };
        let words = |text: &str, style: &Style, ends: bool| words_as(text, style, ends, false);
        let mut items: Vec<&LItem> = line.items.iter().collect();
        items.sort_by_key(|item| match item {
            LItem::Text { range, .. } => range.start,
            LItem::Object { at, .. } | LItem::Space { at, .. } => *at,
        });
        objects.sort_by_key(|o| o.0);
        let mut objects = objects.into_iter().peekable();
        let mut said = Vec::new();
        let mut last = &self.style;
        for item in items {
            match item {
                LItem::Text { range, style, .. } => {
                    last = style;
                    // The numbers of pages are told apart from the rest.
                    let mut from = range.start;
                    let counts = self.counts.iter().filter(|_| !range.is_empty());
                    for count in counts {
                        let (a, b) = (count.start.max(from), count.end.min(range.end));
                        if a >= b {
                            continue;
                        }
                        if a > from {
                            said.push(words(&self.text[from..a], style, false));
                        }
                        said.push(words_as(&self.text[a..b], style, false, true));
                        from = b;
                    }
                    if from < range.end {
                        said.push(words(&self.text[from..range.end], style, false));
                    }
                }
                LItem::Space { width, fr, .. } if *width > 0.0 || *fr > 0.0 => {
                    said.push(words(" ", last, false));
                }
                LItem::Space { .. } | LItem::Object { .. } => {}
            }
            if let LItem::Space { at, .. } | LItem::Object { at, .. } = item
                && let Some((_, object)) = objects.next_if(|o| o.0 == *at)
            {
                // Where the baseline is, for what stands on it.
                said.push(words("", last, false));
                // A box that says nothing is a gap in the line.
                let is_gap = matches!(&object.1, Item::Group(g)
                    if g.frame.size.w > 0.0 && says_nothing(&g.frame));
                if is_gap {
                    said.push(words(" ", last, false));
                } else {
                    said.push(object);
                }
            }
        }
        let ends = line.end >= self.text.len();
        said.push(words(
            self.text.get(line.trimmed..line.end).unwrap_or(""),
            last,
            ends,
        ));
        frame.items.extend(said);
    }

    /// Turns a line into a frame of the given width.
    fn commit(&self, engine: &mut Engine, line: &Line, width: Abs) -> Result<Frame> {
        let m = &line.metrics;
        let hang = self.hang;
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

        let mut top: Abs = 0.0;
        let mut bottom: Abs = 0.0;
        let mut placed: Vec<(Abs, Abs, Item)> = Vec::new(); // x, upward shift, item
        // Which of them are no text, and where they stand in the text.
        let mut keys: Vec<(usize, usize)> = Vec::new();
        let mut decos: Vec<Deco> = Vec::new();
        let mut x = offset;
        let mut any_text = false;
        for &idx in &order {
            match &line.items[idx] {
                LItem::Space {
                    at,
                    width,
                    fr,
                    leader,
                    ..
                } => {
                    let w = *width + *fr * fr_unit;
                    if let Some(Filling::Box(node, style)) = leader {
                        keys.push((placed.len(), *at));
                        let mut frame = super::layout_in_gap(engine, node, style, w)?;
                        let y = frame.baseline();
                        top = top.max(y);
                        bottom = bottom.max(frame.size.h - y);
                        frame.baseline = None;
                        placed.push((
                            x,
                            y,
                            Item::Group(crate::frame::Group {
                                frame,
                                transform: crate::geom::Transform::IDENTITY,
                                clip: None,
                                tags: Vec::new(),
                                effect: None,
                            }),
                        ));
                    }
                    if let Some(Filling::Leader(leader)) = leader {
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
                                        effect: None,
                                    }),
                                ));
                                dx += step + apart;
                            }
                        }
                    }
                    x += w;
                }
                LItem::Object {
                    at, frame, after, ..
                } => {
                    keys.push((placed.len(), *at));
                    top = top.max(frame.baseline());
                    bottom = bottom.max(frame.size.h - frame.baseline());
                    let mut f = (*frame).clone();
                    let y = f.baseline();
                    let w = f.size.w;
                    f.baseline = None;
                    if engine.says_words {
                        // The space belongs to the piece if it stands alone.
                        f.size.w += after;
                        if let [(_, Item::Group(g))] = &mut f.items[..] {
                            g.frame.size.w += after;
                        }
                    }
                    placed.push((
                        x,
                        y,
                        Item::Group(crate::frame::Group {
                            frame: f,
                            transform: crate::geom::Transform::IDENTITY,
                            clip: None,
                            tags: Vec::new(),
                            effect: None,
                        }),
                    ));
                    x += w + after;
                }
                LItem::Text {
                    style,
                    glyphs,
                    range,
                    ..
                } => {
                    any_text = true;
                    // Raised and lowered text does not push the lines apart.
                    let shift = raised(style);
                    let right = style.script.map_or(0.0, |s| s.right);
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
                        let mut run = None;
                        let mut out = Vec::with_capacity(j - i);
                        let mut lo = u32::MAX;
                        let mut hi = 0u32;
                        for g in &glyphs[i..j] {
                            if g.hidden {
                                continue;
                            }
                            lo = lo.min(g.start);
                            hi = hi.max(g.end);
                            let mut adv = g.adv;
                            // How much it gives way on each side.
                            let mut left = 0.0;
                            if ratio < 0.0 {
                                left = g.shrink[0] * ratio;
                                adv += left + g.shrink[1] * ratio;
                            } else {
                                adv += g.stretch * ratio;
                            }
                            if g.flex {
                                adv += extra;
                            }
                            out.push((g, adv, left));
                            x += adv;
                        }
                        top = top.max(top_edge(style, &font));
                        bottom = bottom.max(bottom_edge(style, &font));
                        if !out.is_empty() {
                            let lo = (lo as usize).clamp(range.start, range.end);
                            let hi = (hi as usize).clamp(lo, range.end);
                            let mut text = self.text[lo..hi].to_owned();
                            let tlen = text.len() as u32;
                            let glyphs = out
                                .iter()
                                .map(|(g, adv, left)| {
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
                                        x_offset: g.x_off + left + right,
                                        y_offset: g.y_off,
                                        range,
                                    }
                                })
                                .collect();
                            run = Some(placed.len());
                            placed.push((
                                run_start,
                                shift,
                                Item::Text(TextRun {
                                    font: font.clone(),
                                    size: style.size,
                                    fill: style.color.clone(),
                                    stroke: style.text_stroke.clone().map(Box::new),
                                    lang: style.lang.clone(),
                                    text,
                                    glyphs,
                                    link: style.link.as_ref().map(|l| l.id),
                                }),
                            ));
                        }
                        if x > run_start
                            && (style.underline.is_some()
                                || style.strike.is_some()
                                || style.overline.is_some()
                                || style.highlight.is_some()
                                || style.link.is_some())
                        {
                            decos.push(Deco {
                                x: run_start,
                                width: x - run_start,
                                style,
                                font,
                                run,
                                lines: Vec::new(),
                            });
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

        // What runs on from one piece of text to the next is one line.
        let joined =
            |a: Option<&Deco>,
             b: Option<&Deco>,
             part: &dyn Fn(&Style) -> Option<std::sync::Arc<crate::model::LineParts>>| {
                matches!((a, b), (Some(a), Some(b)) if (a.x + a.width - b.x).abs() < 1e-6
                && part(a.style).is_some()
                && part(a.style) == part(b.style))
            };
        type Part = fn(&Style) -> Option<std::sync::Arc<crate::model::LineParts>>;
        type Place = fn(&crate::font::FontMetrics) -> (f64, f64);
        let kinds: [(Part, Place, bool); 3] = [
            (|s| s.underline.clone(), |m| m.underline, true),
            (|s| s.strike.clone(), |m| m.strikethrough, false),
            (|s| s.overline.clone(), |m| m.overline, true),
        ];
        for i in 0..decos.len() {
            let mut made = Vec::new();
            for (part, place, evades) in &kinds {
                let d = &decos[i];
                let (Some(parts), Some(Item::Text(run))) = (
                    part(d.style),
                    d.run.and_then(|r| placed.get(r)).map(|(_, _, item)| item),
                ) else {
                    continue;
                };
                let (pos, thickness) = place(d.font.metrics());
                let ends = (
                    !joined(i.checked_sub(1).and_then(|i| decos.get(i)), Some(d), part),
                    !joined(Some(d), decos.get(i + 1), part),
                );
                made.extend(text_line(
                    engine, &parts, pos, thickness, *evades, d.style, run, d.width, ends,
                )?);
            }
            decos[i].lines = made;
        }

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
        if let Some(numbers) = &self.style.line_numbers {
            frame.push(Point::new(0.0, top), Item::Line(numbers.clone(), top));
        }

        // Backgrounds first, then text, then lines over it.
        let mut next = 0;
        while let Some(d) = decos.get(next) {
            next += 1;
            if let Some(h) = &d.style.highlight {
                let edges = |d: &Deco| {
                    let mut edges = (**d.style).clone();
                    (edges.top_edge, edges.bottom_edge) = (h.top_edge, h.bottom_edge);
                    (
                        top_edge(&edges, &d.font) + lift(d.style),
                        bottom_edge(&edges, &d.font) - lift(d.style),
                    )
                };
                let (mut t, mut b) = edges(d);
                let mut width = d.width;
                // One background lies behind all pieces of the text.
                while let Some(more) = decos.get(next)
                    && more.style.highlight.as_ref() == Some(h)
                    && (d.x + width - more.x).abs() < 1e-6
                {
                    let (top, bottom) = edges(more);
                    (t, b) = (t.max(top), b.max(bottom));
                    width += more.width;
                    next += 1;
                }
                let em = line_size(d.style);
                let extent = h.extent.at(em);
                let size = Size::new(width + 2.0 * extent, t + b);
                let radius = h
                    .radius
                    .at(em)
                    .clamp(0.0, size.w.min(size.h).max(0.0) / 2.0);
                if size.w > 0.0 && size.h > 0.0 {
                    let shape = Shape {
                        path: rounded_rect_path(size, Corners::splat(radius)),
                        fill: h
                            .fill
                            .resolve(Some(Color::Rgb(1.0, 0.992, 0.067, 0.63).into())),
                        even_odd: false,
                        stroke: h.stroke.resolve(em, None).map(Box::new),
                    };
                    frame.push(
                        Point::new(align_offset + d.x - extent, top - t),
                        Item::Shape(shape),
                    );
                }
            }
        }
        let line_item = |d: &Deco, l: &DecoLine| {
            (
                Point::new(align_offset + d.x + l.from, top + l.y),
                Item::Shape(Shape::line(
                    Point::new(l.to - l.from, 0.0),
                    l.stroke.clone(),
                )),
            )
        };
        for d in &decos {
            for l in d.lines.iter().filter(|l| l.behind) {
                let (at, item) = line_item(d, l);
                frame.push(at, item);
            }
        }
        let mut objects = Vec::new();
        let mut keys = keys.into_iter().peekable();
        for (i, (dx, shift, item)) in placed.into_iter().enumerate() {
            let at = Point::new(align_offset + dx, top - shift);
            match keys.next_if(|k| k.0 == i) {
                Some((_, key)) if engine.says_words => objects.push((key, (at, item))),
                _ => frame.push(at, item),
            }
        }
        for d in &decos {
            for l in d.lines.iter().filter(|l| !l.behind) {
                let (at, item) = line_item(d, l);
                frame.push(at, item);
            }
            if let Some(dest) = &d.style.link {
                let fm = d.font.metrics();
                let t = d.style.size * fm.ascender;
                let b = d.style.size * -fm.descender;
                frame.push(
                    Point::new(align_offset + d.x, top - raised(d.style) - t),
                    Item::Link(dest.to.clone(), Size::new(d.width, t + b), dest.id),
                );
            }
        }
        if engine.says_words {
            self.say(line, top, objects, &mut frame);
        }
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
        after_break: false,
        counts: Vec::new(),
    };
    let hang = style.abs(style.hanging_indent).max(0.0);
    if hang > 0.0 {
        // All lines are indented; the first begins as much further left.
        col.push_space(-hang);
    }
    if indent_first {
        col.push_space(style.abs(style.first_line_indent));
    }
    collect(engine, nodes, style, width, &mut col)?;
    col.trim_end();
    if col.text.len() > engine.limits.max_paragraph_bytes {
        return Err(super::Error::Limit(format!(
            "a paragraph is longer than {} bytes",
            engine.limits.max_paragraph_bytes
        )));
    }

    if let Some(note) = super::signs::signs(&col.text) {
        engine.warn(note);
    }

    // Directions.
    let rtl = style.rtl();
    let any_rtl = rtl
        || col.text.chars().any(|c| {
            matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff | 0x202b | 0x202e | 0x2067)
        });
    // Of every gap in turn.
    let mut gap_levels = Vec::new();
    let levels: Vec<u8> = if any_rtl {
        let base = if rtl {
            unicode_bidi::Level::rtl()
        } else {
            unicode_bidi::Level::ltr()
        };
        // A gap counts as a space, so that a number before one is no part of
        // the words after it. One that fills the line divides it as a tab
        // would: here a sign that runs with the paragraph says so.
        let mark = if rtl { '\u{200f}' } else { '\u{200e}' };
        let gaps: Vec<(usize, char)> = col
            .segs
            .iter()
            .filter_map(|(range, seg)| match seg {
                Seg::Space(_, fr, _) => Some((range.start, if *fr > 0.0 { mark } else { ' ' })),
                _ => None,
            })
            .collect();
        let mut text = String::with_capacity(col.text.len() + 3 * gaps.len());
        let mut from = 0;
        for (at, sign) in &gaps {
            text.push_str(&col.text[from..*at]);
            text.push(*sign);
            from = *at;
        }
        text.push_str(&col.text[from..]);
        let info = unicode_bidi::BidiInfo::new(&text, Some(base));
        let mut levels = Vec::with_capacity(col.text.len());
        let mut from = 0;
        let mut more = 0;
        for (at, sign) in &gaps {
            levels.extend_from_slice(&info.levels[from + more..at + more]);
            gap_levels.push(info.levels[at + more].number());
            more += sign.len_utf8();
            from = *at;
        }
        levels.extend_from_slice(&info.levels[from + more..]);
        levels.iter().map(|l| l.number()).collect()
    } else {
        Vec::new()
    };
    let base_level = u8::from(rtl);
    let level_at = |i: usize| levels.get(i).copied().unwrap_or(base_level);

    // Shape.
    let text = col.text;
    let mut items = Vec::with_capacity(col.segs.len());
    let mut gap_levels = gap_levels.into_iter();
    for (range, seg) in col.segs {
        match seg {
            Seg::Space(width, fr, leader) => items.push(PItem::Space {
                fr,
                leader,
                at: range.start,
                level: gap_levels.next().unwrap_or(base_level),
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

    // Space between letters and between scripts where the style changes.
    for i in 1..items.len() {
        let (a, b) = items.split_at_mut(i);
        if let (
            Some(PItem::Text {
                glyphs: ga,
                style: sa,
                level: la,
                ..
            }),
            Some(PItem::Text {
                glyphs: gb,
                style: sb,
                level: lb,
                ..
            }),
        ) = (a.last_mut(), b.first_mut())
        {
            let tracking = sa.abs(sa.tracking);
            // The one of the two that stands on the left.
            let (la, lb) = (*la % 2, *lb % 2);
            let turned = if la == lb { la == 1 } else { rtl };
            let last = if turned { gb.last_mut() } else { ga.last_mut() };
            if tracking == sb.abs(sb.tracking)
                && let Some(last) = last
                && !last.hidden
            {
                last.adv += tracking;
            }
        }
        if let (
            Some(PItem::Text {
                glyphs: a,
                style: sa,
                level: la,
                ..
            }),
            Some(PItem::Text {
                glyphs: b,
                style: sb,
                level: lb,
                ..
            }),
        ) = (a.last_mut(), b.first_mut())
            && *la % 2 == 0
            && *lb % 2 == 0
            && sa.script == sb.script
            && let (Some(a), Some(b)) = (a.last_mut(), b.first_mut())
        {
            let style = if cjk::is_sign(a.c) { sa } else { sb };
            part(a, b, style);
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
                    stretch[i] += g.stretch;
                    shrink[i] += g.shrinks();
                    justifiables[i] += u32::from(g.flex);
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

    let found = engine.word_breaks(&text)?;
    let p = Prepared {
        addresses: addresses(&text),
        counts: std::mem::take(&mut col.counts),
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
        marks: cjk::Marks::of(&style.lang, style.region.as_deref()),
        words: found,
        letters: !(style.limits.tracking.0.is_zero() && style.limits.tracking.1.is_zero()),
        mono,
    };

    let break_width = (width - hang).max(0.0);
    let optimized = match style.linebreaks {
        Linebreaks::Auto => {
            let usual = crate::style::BreakCosts::default();
            // What breaks cost matters only to the one that weighs them.
            style.justify
                || style.costs.hyphenation != usual.hyphenation
                || style.costs.runt != usual.runt
        }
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
    let mut ends = Vec::with_capacity(breaks.len());
    for (end, bp) in breaks {
        engine.tick()?;
        ends.push((start, end));
        lines.push(p.line(engine, start, end, bp)?);
        start = end;
    }
    if width.is_finite() {
        // Lines are pressed together as far as they can be, the last one of
        // a paragraph too.
        let least = |m: &Metrics| m.width - m.shrink;
        let widest = lines.iter().map(|l| least(&l.metrics)).fold(0.0, f64::max);
        engine.overflow = engine.overflow.max(widest + hang - width);
        if widest + hang > width + 1.0 && !engine.trying {
            let line = lines
                .iter()
                .zip(&ends)
                .max_by(|(a, _), (b, _)| least(&a.metrics).total_cmp(&least(&b.metrics)));
            let from = line.map_or(0, |(_, (from, _))| *from);
            let to = line.map_or(0, |(_, (_, to))| *to);
            let words = p.text.get(from..to).unwrap_or_default().trim();
            let mut shown: String = words.chars().take(40).collect();
            if shown.len() < words.len() {
                shown.push('…');
            }
            // Nothing but a picture or a box says itself that it is too wide.
            if shown.chars().any(char::is_alphanumeric) {
                // Numbers and addresses have no syllables, and code is
                // divided only where it says so itself.
                let start = to - p.text[from..to].trim_start().len();
                let mut at = start;
                let near = words
                    .get(..words.floor_char_boundary(400))
                    .unwrap_or_default();
                let can_be_divided = near.split_inclusive(|c: char| !c.is_alphabetic()).any(|w| {
                    let place = at;
                    at += w.len();
                    let word = w.trim_end_matches(|c: char| !c.is_alphabetic());
                    word.len() <= 200
                        && !p.in_address(place)
                        && p.style_at(place).is_some_and(|s| {
                            s.hyphenate.is_none()
                                && !s.hyphenates()
                                && hyph_lang(&s.lang)
                                    .is_some_and(|l| hypher::hyphenate(word, l).count() > 1)
                        })
                });
                let first = if !can_be_divided {
                    ""
                } else {
                    "set \"hyphenate\": true, with \"lang\" for the language of the text, or "
                };
                engine.warn(format!(
                    "\"{shown}\" is {:.0} pt wider than the room it has, and no line can end within it, so that it may run over what stands beside it; {first}choose a smaller \"size\", fewer or wider \"columns\", or a page with \"landscape\": true",
                    widest + hang - width
                ));
            }
        }
    }
    // Without a width to fill, the paragraph is as wide as its widest line.
    let final_width = if !width.is_finite() || !expand {
        let natural = lines.iter().map(|l| l.metrics.width).fold(0.0, f64::max) + hang;
        natural.min(width)
    } else {
        width
    };
    let mut frames = Vec::with_capacity(lines.len());
    for line in &lines {
        frames.push(p.commit(engine, line, final_width)?);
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

/// Whether there is nothing in a frame that a page without places shows.
fn says_nothing(frame: &Frame) -> bool {
    frame.items.iter().all(|(_, item)| match item {
        Item::Group(g) => g.tags.is_empty() && says_nothing(&g.frame),
        Item::Words(_) | Item::Field(_) | Item::Anchor(_) | Item::Note(_) => false,
        _ => true,
    })
}
