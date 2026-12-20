//! Text in drawings: runs of letters at places of their own.

use std::rc::Rc;
use std::sync::Arc;

use roxmltree::Node;

use super::{Look, Own, Reader, css, measure, put, tag};
use crate::font::FontBook;
use crate::frame::{Frame, Item};
use crate::geom::{Length, Point, Transform};
use crate::layout::Result;
use crate::layout::inline::layout_par;
use crate::model;
use crate::style::Style;

/// The most letters of one text.
const MAX_LETTERS: usize = 100_000;

/// Where a run stands to the place it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Anchor {
    Start,
    Middle,
    End,
}

/// How far upright letters lean where a font has no italic ones, as a share
/// of their height.
const SLANT: f64 = 0.2;

/// The properties of letters.
#[derive(Debug, Clone)]
pub(super) struct Type {
    pub size: f64,
    fonts: Arc<[String]>,
    weight: u16,
    italic: bool,
    anchor: Anchor,
    letter: f64,
    word: f64,
    /// How far the letters stand above the line they are placed on.
    raise: f64,
    /// Where the line runs through the letters, as a share of the font size
    /// above their baseline.
    line: f64,
    under: bool,
    over: bool,
    through: bool,
    keep: bool,
    rtl: bool,
    /// The language, if one is named.
    lang: Option<Arc<str>>,
}

impl Default for Type {
    fn default() -> Self {
        Self {
            size: 16.0,
            fonts: Style::default().fonts,
            weight: 400,
            italic: false,
            anchor: Anchor::Start,
            letter: 0.0,
            word: 0.0,
            raise: 0.0,
            line: 0.0,
            under: false,
            over: false,
            through: false,
            keep: false,
            rtl: false,
            lang: None,
        }
    }
}

/// The fonts a list names. The names behind the first one that is there are
/// only a help for places where it is not, so nothing is said about them.
fn families(text: &str, book: &FontBook) -> Arc<[String]> {
    let mut out: Vec<String> = Vec::new();
    let mut found = false;
    for one in text.split(',').take(32) {
        let name = one.trim().trim_matches(['"', '\'']).trim();
        let (name, kind) = match name.to_ascii_lowercase().as_str() {
            "" | "cursive" | "fantasy" => continue,
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" => {
                ("Liberation Sans", true)
            }
            "serif" | "ui-serif" => ("Libertinus Serif", true),
            "monospace" | "ui-monospace" => ("DejaVu Sans Mono", true),
            _ => (name, false),
        };
        let there = book.has_family(name);
        if there || !(found || kind) {
            out.push(name.to_owned());
        }
        found |= there;
    }
    if out.is_empty() {
        return Style::default().fonts;
    }
    out.into()
}

fn weight(text: &str, now: u16) -> Option<u16> {
    Some(match text {
        "normal" => 400,
        "bold" => 700,
        "bolder" => {
            if now < 350 {
                400
            } else if now < 550 {
                700
            } else {
                900
            }
        }
        "lighter" => {
            if now < 550 {
                100
            } else if now < 750 {
                400
            } else {
                700
            }
        }
        _ => {
            let v: f64 = text.parse().ok()?;
            (1.0..=1000.0).contains(&v).then_some(v as u16)?
        }
    })
}

impl Type {
    /// Takes over what an element says.
    pub(super) fn read(&mut self, own: &Own, book: &FontBook) {
        let outer = self.size;
        // The short form says everything about the font at once; only what
        // weighs more than it changes that again.
        let short = own.place("font", |v| {
            let mut all = self.clone();
            all.short(v, outer, book).then_some(all)
        });
        let now = self.weight;
        let over = match short {
            Some((place, all)) => {
                *self = all;
                place
            }
            None => usize::MAX,
        };
        if let Some((i, v)) = own.place("font-size", |v| size(v, outer))
            && i <= over
        {
            self.size = v;
        }
        if let Some((i, v)) = own.place("font-family", |v| Some(families(v, book)))
            && i <= over
        {
            self.fonts = v;
        }
        if let Some((i, v)) = own.place("font-weight", |v| weight(v, now))
            && i <= over
        {
            self.weight = v;
        }
        if let Some((i, v)) = own.place("font-style", |v| {
            Some(v.starts_with("italic") || v.starts_with("oblique"))
        }) && i <= over
        {
            self.italic = v;
        }
        match own.get("text-anchor") {
            Some("start") => self.anchor = Anchor::Start,
            Some("middle") => self.anchor = Anchor::Middle,
            Some("end") => self.anchor = Anchor::End,
            _ => {}
        }
        for (name, to) in [
            ("letter-spacing", &mut self.letter),
            ("word-spacing", &mut self.word),
        ] {
            let size = self.size;
            let found = own.read(name, |v| match v {
                "normal" => Some(0.0),
                _ => css::length(v, size, size),
            });
            *to = found.unwrap_or(*to);
        }
        match own.get("baseline-shift") {
            None | Some("baseline" | "0") => {}
            Some("sub") => self.raise -= 0.2 * self.size,
            Some("super") => self.raise += 0.4 * self.size,
            Some(v) => self.raise += css::length(v, self.size, self.size).unwrap_or(0.0),
        }
        let line = own
            .get("dominant-baseline")
            .or_else(|| own.get("alignment-baseline"));
        self.line = match line {
            None => self.line,
            Some("middle") => 0.23,
            Some("central") => 0.33,
            Some("hanging") => 0.75,
            Some("text-before-edge" | "text-top" | "before-edge") => 0.89,
            Some("text-after-edge" | "text-bottom" | "after-edge" | "ideographic") => -0.25,
            Some("mathematical") => 0.4,
            Some(_) => 0.0,
        };
        if let Some(v) = own
            .get("text-decoration-line")
            .or_else(|| own.get("text-decoration"))
        {
            let has = |word: &str| v.split_ascii_whitespace().any(|w| w == word);
            (self.under, self.over, self.through) =
                (has("underline"), has("overline"), has("line-through"));
        }
        if let Some(v) = own
            .node
            .attribute(("http://www.w3.org/XML/1998/namespace", "space"))
        {
            self.keep = v == "preserve";
        }
        if let Some(v) = own.get("white-space") {
            self.keep = v.starts_with("pre") || v == "break-spaces";
        }
        if let Some(v) = own.get("direction") {
            self.rtl = v == "rtl";
        }
        if let Some(v) = own
            .node
            .attribute(("http://www.w3.org/XML/1998/namespace", "lang"))
            .or_else(|| own.node.attribute("lang"))
        {
            let short: String = v
                .chars()
                .take_while(char::is_ascii_alphabetic)
                .take(8)
                .collect();
            self.lang = (!short.is_empty()).then(|| short.to_ascii_lowercase().into());
        }
    }

    /// The property `font`, such as `italic bold 12px/1.5 Georgia, serif`.
    fn short(&mut self, text: &str, outer: f64, book: &FontBook) -> bool {
        let mut rest = text.trim();
        (self.italic, self.weight) = (false, 400);
        for _ in 0..8 {
            let Some((word, after)) = rest.split_once(char::is_whitespace) else {
                return false;
            };
            let after = after.trim_start();
            if word.starts_with("italic") || word.starts_with("oblique") {
                self.italic = true;
            } else if let Some(w) = weight(word, self.weight) {
                self.weight = w;
            } else if let Some(v) = size(word.split('/').next().unwrap_or(word), outer) {
                self.size = v;
                self.fonts = families(after, book);
                return true;
            }
            rest = after;
        }
        false
    }

    fn style(&self) -> Rc<Style> {
        let line = |on: bool| on.then(|| Arc::new(model::LineParts::default()));
        Rc::new(Style {
            fonts: self.fonts.clone(),
            size: self.size,
            weight: self.weight,
            italic: self.italic,
            tracking: Length::pt(self.letter),
            word_spacing: crate::geom::Rel {
                length: Length::pt(self.word),
                ..crate::geom::Rel::FULL
            },
            hyphenate: Some(false),
            smart_quotes: model::SmartQuotes::Off,
            overhang: false,
            cjk_latin_spacing: false,
            underline: line(self.under),
            overline: line(self.over),
            strike: line(self.through),
            lang: self.lang.clone().unwrap_or_else(|| Arc::from("en")),
            dir: Some(if self.rtl {
                crate::geom::Dir::Rtl
            } else {
                crate::geom::Dir::Ltr
            }),
            ..Style::default()
        })
    }
}

fn size(text: &str, outer: f64) -> Option<f64> {
    let v = match text {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "smaller" => outer / 1.2,
        "larger" => outer * 1.2,
        _ => css::length(text, outer, outer)?,
    };
    (v >= 0.0).then_some(v)
}

/// Letters that stand together.
struct Run {
    text: String,
    look: Look,
    /// A new place, if one is given.
    x: Option<f64>,
    y: Option<f64>,
    dx: f64,
    dy: f64,
}

/// The places an element gives its letters, one after the other.
#[derive(Default)]
struct Places {
    lists: [Vec<f64>; 4],
    /// How many letters it has had.
    at: usize,
}

impl Places {
    fn of(own: &Own, look: &Look) -> Self {
        let list = |name: &str, whole: f64| {
            let mut out = Vec::new();
            let mut rest = own.node.attribute(name).unwrap_or("");
            while let Some((v, after)) = css::length_at(
                rest.trim_start_matches([',', ' ', '\t', '\n', '\r']),
                look.type_.size,
                whole,
            ) {
                if out.len() >= MAX_LETTERS {
                    break;
                }
                out.push(v);
                rest = after;
            }
            out
        };
        let (w, h) = (look.view.w, look.view.h);
        Self {
            lists: [list("x", w), list("y", h), list("dx", w), list("dy", h)],
            at: 0,
        }
    }
}

struct Collector {
    runs: Vec<Run>,
    places: Vec<Places>,
    /// Whether a space would be doubled.
    spaced: bool,
    letters: usize,
}

impl<'a, 'i> Reader<'a, 'i, '_, '_> {
    /// Draws a text.
    pub(super) fn text(
        &mut self,
        node: Node<'a, 'i>,
        own: &Own,
        look: &Look,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        let mut all = Collector {
            runs: Vec::new(),
            places: vec![Places::of(own, look)],
            spaced: true,
            letters: 0,
        };
        self.collect(node, look, &mut all, depth)?;
        self.left_out(own);
        // A space at the end is not seen, but would move what is centred.
        if let Some(last) = all.runs.last_mut()
            && !last.look.type_.keep
        {
            last.text.truncate(last.text.trim_end().len());
        }
        let mut runs = all.runs;
        runs.retain(|r| !r.text.is_empty());
        // Letters that are to fill a length are moved apart or stretched.
        let told = own
            .node
            .attribute("textLength")
            .filter(|_| !runs.is_empty());
        let told = told.and_then(|v| css::length(v, look.type_.size, look.view.w));
        let mut told = told.filter(|v| *v > 0.0);
        if told.is_some() && runs[1..].iter().any(|r| r.x.is_some() || r.y.is_some()) {
            self.note("has text with a length and several places; the length is left out");
            told = None;
        }
        let mut stretch = None;
        let mut stretched = Transform::IDENTITY;
        if let Some(told) = told {
            let mut width = 0.0;
            for run in &runs {
                width += run.dx + self.run(run)?.size.w;
            }
            let gaps = runs.iter().map(|r| r.text.chars().count()).sum::<usize>();
            if own.node.attribute("lengthAdjust") == Some("spacingAndGlyphs") {
                stretch = (width > 0.0).then_some(told / width);
            } else if gaps > 1 {
                let more = (told - width) / (gaps - 1) as f64;
                for run in &mut runs {
                    run.look.type_.letter += more;
                }
            }
        }
        let mut drawn: Vec<(Frame, Point, usize)> = Vec::new();
        let mut pen = Point::ZERO;
        let mut from = 0;
        while from < runs.len() {
            // Runs up to the next one with a place of its own belong together.
            let to = (from + 1..runs.len())
                .find(|i| runs[*i].x.is_some() || runs[*i].y.is_some())
                .unwrap_or(runs.len());
            let mut place =
                Point::new(runs[from].x.unwrap_or(pen.x), runs[from].y.unwrap_or(pen.y));
            let mut laid = Vec::new();
            let mut width = 0.0;
            for run in &runs[from..to] {
                let line = self.run(run)?;
                width += run.dx + line.size.w;
                laid.push(line);
            }
            if let Some(told) = told {
                width = told;
            }
            let first = &runs[from].look.type_;
            place.x -= match (first.anchor, first.rtl) {
                (Anchor::Middle, _) => width / 2.0,
                (Anchor::Start, false) | (Anchor::End, true) => 0.0,
                _ => width,
            };
            let begin = place;
            // From right to left the first run stands at the right.
            let mut right = place.x + width;
            for (i, line) in laid.into_iter().enumerate() {
                let run = &runs[from + i];
                place.x += run.dx;
                place.y += run.dy;
                let x = if first.rtl {
                    right -= run.dx + line.size.w;
                    right
                } else {
                    place.x
                };
                let t = &run.look.type_;
                let top = place.y - t.raise + t.line * t.size - line.baseline();
                place.x += line.size.w;
                drawn.push((line, Point::new(x, top), from + i));
            }
            if let Some(by) = stretch {
                stretched = Transform::translate(begin.x, 0.0)
                    .pre_concat(Transform::scale(by, 1.0))
                    .pre_concat(Transform::translate(-begin.x, 0.0));
            }
            pen = place;
            from = to;
        }
        // Gradients are fitted to the text as a whole.
        let mut whole = Frame::new(look.view);
        for (line, at, _) in &drawn {
            whole.push_frame(*at, line.clone());
        }
        let Some(bounds) = measure(&whole) else {
            return Ok(());
        };
        let mut all = Frame::new(look.view);
        for (mut line, at, i) in drawn {
            let look = &runs[i].look;
            if !look.visible {
                continue;
            }
            let fill = self.ink(&look.fill, look.fill_opacity, bounds, look, depth)?;
            let stroke = self.stroke(look, bounds, depth)?;
            if fill.is_none() && stroke.is_none() {
                continue;
            }
            repaint(&mut line, at, fill.as_ref(), stroke.as_ref(), 0);
            all.push_frame(at, line);
        }
        put(out, all, stretched, None, None);
        Ok(())
    }

    /// Says what is not done with the letters of an element.
    fn left_out(&mut self, own: &Own) {
        let turned = own.node.attribute("rotate").map(css::numbers);
        if turned.is_some_and(|v| v.iter().any(|v| *v != 0.0)) {
            self.note("has letters that are turned one by one; they stand upright");
        }
        let way = own.get("writing-mode").unwrap_or("");
        if way.starts_with("tb") || way.starts_with("vertical") || way.starts_with("sideways") {
            self.note("has text that runs from top to bottom; it is written across");
        }
    }

    fn collect(
        &mut self,
        node: Node<'a, 'i>,
        look: &Look,
        all: &mut Collector,
        depth: usize,
    ) -> Result<()> {
        for child in node.children() {
            if child.is_text() {
                self.add(child.text().unwrap_or(""), look, all)?;
                continue;
            }
            match tag(child) {
                Some("tspan" | "a") => {
                    self.count(depth)?;
                    let own = self.own(child)?;
                    if own.is_hidden() {
                        continue;
                    }
                    let look = self.look(look, &own);
                    self.left_out(&own);
                    if child.attribute("textLength").is_some() {
                        self.note("says how long a part of a text is, which is left out");
                    }
                    all.places.push(Places::of(&own, &look));
                    self.collect(child, &look, all, depth + 1)?;
                    all.places.pop();
                }
                Some("textPath") => self.note("has text along a line, which is left out"),
                _ => {}
            }
        }
        Ok(())
    }

    fn add(&mut self, text: &str, look: &Look, all: &mut Collector) -> Result<()> {
        self.engine.ticks(text.len() / 64)?;
        let mut fresh = true;
        for c in text.chars() {
            let blank = matches!(c, ' ' | '\n' | '\t' | '\r');
            if blank && all.spaced && !look.type_.keep {
                continue;
            }
            all.spaced = blank;
            all.letters += 1;
            if all.letters > MAX_LETTERS {
                return Err(crate::layout::Error::Limit(format!(
                    "a text of a drawing has more than {MAX_LETTERS} letters"
                )));
            }
            // The innermost element that gives this letter a place counts.
            let mut place = [None; 4];
            for p in &mut all.places {
                for (to, list) in place.iter_mut().zip(&p.lists) {
                    if let Some(v) = list.get(p.at) {
                        *to = Some(*v);
                    }
                }
                p.at += 1;
            }
            let [x, y, dx, dy] = place;
            if fresh || place.iter().any(Option::is_some) {
                fresh = false;
                if all.runs.len() % 64 == 63 {
                    self.engine.tick()?;
                }
                all.runs.push(Run {
                    text: String::new(),
                    look: look.clone(),
                    x,
                    y,
                    dx: dx.unwrap_or(0.0),
                    dy: dy.unwrap_or(0.0),
                });
            }
            if let Some(run) = all.runs.last_mut() {
                // Spaces at the ends of a run would be cut off.
                run.text.push(if blank { '\u{a0}' } else { c });
            }
        }
        Ok(())
    }

    /// The line a run makes.
    fn run(&mut self, run: &Run) -> Result<Frame> {
        if run.look.type_.size <= 0.0 {
            return Ok(Frame::default());
        }
        let mut style = run.look.type_.style();
        // A font without italic letters has its upright ones slanted, as
        // browsers do it.
        let font = self.engine.fonts.select_first(&style.fonts, style.face());
        let slant = style.italic && font.is_some_and(|f| !f.slants());
        if slant {
            Rc::make_mut(&mut style).italic = false;
        }
        let nodes = [model::Node::Text(run.text.as_str().into())];
        let lines = layout_par(self.engine, &nodes, &style, f64::INFINITY, false, false)?;
        let mut line = lines.into_iter().next().unwrap_or_default();
        with_spaces(&mut line, 0);
        if slant {
            let (size, baseline) = (line.size, line.baseline());
            let mut outer = Frame::new(size);
            outer.baseline = Some(baseline);
            let transform = Transform {
                kx: -SLANT,
                tx: SLANT * baseline,
                ..Transform::IDENTITY
            };
            super::put(&mut outer, line, transform, None, None);
            line = outer;
        }
        Ok(line)
    }
}

/// Spaces were kept from being cut off by letters that look the same. In the
/// text of the document they are spaces again, so that it can be searched.
fn with_spaces(frame: &mut Frame, depth: usize) {
    for (_, item) in &mut frame.items {
        match item {
            Item::Text(run) if run.text.contains('\u{a0}') => {
                // Every one of them takes a byte less.
                let mut less = vec![0_u32; run.text.len() + 1];
                let mut count = 0;
                for (i, b) in run.text.bytes().enumerate() {
                    less[i] = count;
                    count += u32::from(b == 0xc2 && run.text[i..].starts_with('\u{a0}'));
                }
                less[run.text.len()] = count;
                let place = |at: u32| at - less.get(at as usize).copied().unwrap_or(0).min(at);
                for g in &mut run.glyphs {
                    g.range = place(g.range.start)..place(g.range.end);
                }
                run.text = run.text.replace('\u{a0}', " ");
            }
            Item::Group(g) if depth < 64 => with_spaces(&mut g.frame, depth + 1),
            _ => {}
        }
    }
}

/// Gives letters, and the lines along them, their paints. `at` is the place
/// of the frame.
fn repaint(
    frame: &mut Frame,
    at: Point,
    fill: Option<&crate::paint::Paint>,
    stroke: Option<&crate::geom::Stroke>,
    depth: usize,
) {
    let moved = |paint: &crate::paint::Paint, by: Point| match paint {
        crate::paint::Paint::Placed(p) => {
            let mut p = (**p).clone();
            p.ts = crate::geom::Transform::translate(-by.x, -by.y).pre_concat(p.ts);
            crate::paint::Paint::Placed(Arc::new(p))
        }
        _ => paint.clone(),
    };
    let clear = crate::paint::Paint::Solid(crate::geom::Color::Rgb(0.0, 0.0, 0.0, 0.0));
    for (pos, item) in &mut frame.items {
        let by = at + *pos;
        match item {
            Item::Text(run) => {
                run.fill = fill.map_or_else(|| clear.clone(), |p| moved(p, by));
                run.stroke = stroke.map(|s| {
                    Box::new(crate::geom::Stroke {
                        paint: moved(&s.paint, by),
                        ..s.clone()
                    })
                });
            }
            Item::Shape(shape) => {
                let paint = fill
                    .or(stroke.map(|s| &s.paint))
                    .map_or_else(|| clear.clone(), |p| moved(p, by));
                if let Some(s) = &mut shape.stroke {
                    s.paint = paint;
                } else {
                    shape.fill = Some(paint);
                }
            }
            Item::Group(g) if depth < 64 => {
                repaint(&mut g.frame, by, fill, stroke, depth + 1);
            }
            _ => {}
        }
    }
}
