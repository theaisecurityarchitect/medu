//! Finds text that is in the document but cannot be seen on the page: outside
//! of it, cut off, see-through, too small, or of the colour of what is behind it.
//!
//! Mostly that is a mistake, such as a column that got too long. It is also how
//! somebody puts words into a document that people do not notice and programs
//! that read the file do.

use std::collections::HashMap;
use std::sync::Arc;

use crate::export::raster::{composite, mode_of};
use crate::frame::{Effect, Frame, Group, Item, Mix, Page, PathItem, Shape, TextRun};
use crate::geom::{Color, Point, Size, Transform};
use crate::paint::{Paint, Pattern, PatternKind, PlacedKind, Tile};

/// Text below this size, in points, is not read by anybody.
const SMALLEST: f64 = 1.0;
/// The most notes of one kind.
const NOTES: usize = 4;
/// How often text is compared with what lies under it, in a whole document.
const COMPARISONS: usize = 20_000_000;
/// The most things in drawings that are looked at, in a whole document.
const DRAWN: usize = 2_000_000;
/// The most lines an outline is looked at with that cuts something off.
const LINES: usize = 20_000;
/// The most places that are told apart where a mask lets something through.
const PLACES: usize = 1024;
/// How much of a text has to be seen, and has to differ from what is behind it.
const FAIR: f64 = 0.2;
/// How much of a paint has to have a colour for that to count.
const PAINTED: f64 = 0.1;
/// At how many places a gradient is looked at.
const SAMPLES: u8 = 20;
/// The most outlines that lie around a ground and are all looked at.
const WINDOWS: usize = 4;
/// How opaque something is at least that is seen, and how much colours differ
/// that can be told apart.
const FAINT: f64 = 0.02;
const APART: f32 = 0.035;
/// The most colours behind text that are kept apart on a page, and the most
/// pieces a text is cut into by what covers it.
const COLORS: usize = 32;
const PIECES: usize = 256;
/// The most lines an outline has that may lie behind a text as one colour.
const EDGES: usize = 64;
/// How deep groups are followed.
const DEPTH: usize = 256;

/// A box by two corners.
#[derive(Debug, Clone, Copy)]
struct Area {
    from: Point,
    to: Point,
}

impl Area {
    /// More than any page.
    const ALL: Self = Self {
        from: Point { x: -1e9, y: -1e9 },
        to: Point { x: 1e9, y: 1e9 },
    };

    fn size(self) -> f64 {
        (self.to.x - self.from.x).max(0.0) * (self.to.y - self.from.y).max(0.0)
    }

    /// The box around a box that was transformed.
    fn of(from: Point, to: Point, ts: Transform) -> Self {
        let corners =
            [from, Point::new(to.x, from.y), Point::new(from.x, to.y), to].map(|p| ts.apply(p));
        let x = corners.map(|p| p.x);
        let y = corners.map(|p| p.y);
        let least = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
        let most = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        Self {
            from: Point::new(least(x), least(y)),
            to: Point::new(most(x), most(y)),
        }
    }

    fn cut(self, other: Self) -> Self {
        Self {
            from: Point::new(self.from.x.max(other.from.x), self.from.y.max(other.from.y)),
            to: Point::new(self.to.x.min(other.to.x), self.to.y.min(other.to.y)),
        }
    }

    fn is_empty(self) -> bool {
        self.to.x <= self.from.x || self.to.y <= self.from.y
    }

    /// What is left of it without another one.
    fn without(self, other: Self) -> impl Iterator<Item = Self> {
        let Self { from, to } = self;
        let cut = self.cut(other);
        let (a, b) = (cut.from, cut.to);
        let part = |x0, y0, x1, y1| Self {
            from: Point::new(x0, y0),
            to: Point::new(x1, y1),
        };
        let parts = if cut.is_empty() {
            [Some(self), None, None, None]
        } else {
            [
                Some(part(from.x, from.y, to.x, a.y)),
                Some(part(from.x, b.y, to.x, to.y)),
                Some(part(from.x, a.y, a.x, b.y)),
                Some(part(b.x, a.y, to.x, b.y)),
            ]
        };
        parts.into_iter().flatten().filter(|p| !p.is_empty())
    }

    fn touches(self, other: Self) -> bool {
        !self.cut(other).is_empty()
    }

    fn holds(self, other: Self) -> bool {
        let Self { from, to } = other;
        self.from.x <= from.x && self.from.y <= from.y && self.to.x >= to.x && self.to.y >= to.y
    }

    /// Whether a straight line goes through it.
    fn is_crossed(self, a: Point, b: Point) -> bool {
        let (mut first, mut last) = (0.0_f64, 1.0_f64);
        for (at, way, from, to) in [
            (a.x, b.x - a.x, self.from.x, self.to.x),
            (a.y, b.y - a.y, self.from.y, self.to.y),
        ] {
            if way.abs() < 1e-12 {
                if at < from || at > to {
                    return false;
                }
                continue;
            }
            let (s, t) = ((from - at) / way, (to - at) / way);
            first = first.max(s.min(t));
            last = last.min(s.max(t));
        }
        first <= last
    }
}

/// Straight lines, and whether what they go around twice is outside.
type Outline = (Vec<(Point, Point)>, bool);

/// What lets only a part through, beyond a box.
enum Window {
    /// An outline made of straight lines.
    Outline(Outline),
    /// The places where a mask lets something through, in its own coordinates,
    /// and the way to the page.
    Mask(Arc<Vec<Area>>, Transform),
}

impl Window {
    /// Whether a part of a box as large as that may be seen through it.
    fn shows(&self, area: Area, part: f64) -> bool {
        let (lines, even_odd) = match self {
            Self::Mask(places, ts) => {
                let mut seen = 0.0;
                return places.iter().any(|p| {
                    let there = Area::of(p.from, p.to, *ts).cut(area);
                    seen += there.size();
                    !there.is_empty() && seen >= part * area.size()
                });
            }
            Self::Outline((lines, even_odd)) => (lines, *even_odd),
        };
        if lines.iter().any(|(a, b)| area.is_crossed(*a, *b)) {
            return true;
        }
        is_inside(area.from, lines, even_odd)
    }

    fn weight(&self) -> usize {
        match self {
            Self::Mask(places, _) => places.len(),
            Self::Outline((lines, _)) => lines.len(),
        }
    }
}

/// Whether a point is inside an outline.
fn is_inside(at: Point, lines: &[(Point, Point)], even_odd: bool) -> bool {
    let Point { x, y } = at;
    let mut turns = 0;
    for (a, b) in lines {
        if (a.y <= y) != (b.y <= y) && a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x) > x {
            turns += if b.y > a.y { 1 } else { -1 };
        }
    }
    if even_odd { turns % 2 != 0 } else { turns != 0 }
}

/// At how many places of a text it is looked whether an outline goes around them.
const SPOTS: usize = 33;

/// These places, spread evenly over the box of the text.
fn spots(area: Area) -> impl Iterator<Item = Point> {
    let Area { from, to } = area;
    (0..SPOTS).map(move |i| {
        let x = (f64::from((i % 11) as u8) + 0.5) / 11.0;
        let y = (f64::from((i / 11) as u8) + 0.5) / 3.0;
        Point::new(from.x + x * (to.x - from.x), from.y + y * (to.y - from.y))
    })
}

/// A colour with its opacity, which the others are not multiplied by.
type Rgba = [f32; 4];

/// Something that was painted on the page.
struct Ground {
    area: Area,
    form: Form,
    /// Its colour, if it is one and that is known.
    color: Option<Rgba>,
}

/// What a ground covers of its box.
enum Form {
    All,
    /// What is inside all of these outlines of straight lines.
    Outlines(Vec<Outline>),
    /// A straight line, with half its thickness.
    Line(Point, Point, f64),
}

/// What can be seen of something.
#[derive(Clone, Copy)]
struct View<'v> {
    page: Area,
    /// The box in which it can be seen.
    seen: Area,
    opacity: f64,
    /// How its colours are mixed with those of the page.
    mix: Mix,
    window: Option<&'v (Window, View<'v>)>,
}

/// An outline as straight lines on the page, if it is more than a box there.
fn lines(path: &[PathItem], ts: Transform) -> Option<Vec<(Point, Point)>> {
    let mut out = Vec::new();
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    for item in path {
        match item {
            PathItem::Move(p) => {
                out.push((last, start));
                (start, last) = (ts.apply(*p), ts.apply(*p));
            }
            PathItem::Line(p) => {
                let p = ts.apply(*p);
                out.push((last, p));
                last = p;
            }
            PathItem::Cubic(a, b, c) => {
                let [a, b, c] = [a, b, c].map(|p| ts.apply(*p));
                let from = last;
                for i in 1..=8 {
                    let t = f64::from(i) / 8.0;
                    let u = 1.0 - t;
                    let on = |v: [f64; 4]| {
                        u * u * u * v[0]
                            + 3.0 * u * u * t * v[1]
                            + 3.0 * u * t * t * v[2]
                            + t * t * t * v[3]
                    };
                    let p = Point::new(on([from.x, a.x, b.x, c.x]), on([from.y, a.y, b.y, c.y]));
                    out.push((last, p));
                    last = p;
                }
            }
            PathItem::Close => {
                out.push((last, start));
                last = start;
            }
        }
        if out.len() > LINES {
            return None;
        }
    }
    out.push((last, start));
    out.retain(|(a, b)| a != b);
    let straight = |(a, b): &(Point, Point)| (a.x - b.x).abs() < 1e-6 || (a.y - b.y).abs() < 1e-6;
    (out.len() != 4 || !out.iter().all(straight)).then_some(out)
}

/// Why a text is not seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Outside,
    CutOff,
    SeeThrough,
    Small,
    Paper,
    Ground,
}

impl Why {
    const ALL: [Self; 6] = [
        Self::Outside,
        Self::CutOff,
        Self::SeeThrough,
        Self::Small,
        Self::Paper,
        Self::Ground,
    ];

    fn says(self) -> &'static str {
        match self {
            Self::Outside => "stands outside of the page",
            Self::CutOff => "lies in a part that is cut off",
            Self::SeeThrough => "is see-through",
            Self::Small => "is smaller than one point",
            Self::Paper => "has the colour of the paper",
            Self::Ground => "has the colour of what is behind it",
        }
    }
}

struct Search {
    page: usize,
    /// The colour of the paper, if it is one colour.
    paper: Option<Rgba>,
    /// Where something was painted on this page so far.
    painted: Vec<Ground>,
    /// The colours of what was painted on this page. `None` if there are too
    /// many, or something that lets others shine through.
    colors: Option<Vec<Rgba>>,
    /// What each mask lets through, in its own coordinates. `None` stands for
    /// everything.
    masks: HashMap<(*const Frame, bool), Option<Arc<Vec<Area>>>>,
    left: usize,
    /// How many more things in drawings are looked at.
    drawn: usize,
    /// Whether there was too much to look at all of it.
    unchecked: bool,
    /// What was found: the reason, the first page, the first words, and how
    /// many pieces there are.
    found: Vec<(Why, usize, String)>,
    counts: [usize; Why::ALL.len()],
}

/// What is around a part of a page and says how much of it is seen.
#[derive(Clone)]
pub struct Around {
    seen: Area,
    /// The outlines it is cut off at that are more than a box.
    outlines: Vec<Arc<Outline>>,
    /// Whether it is see-through, mixed with what lies below, or the like.
    is_changed: bool,
}

impl Around {
    /// Nothing is around it.
    pub const NONE: Self = Self {
        seen: Area::ALL,
        outlines: Vec::new(),
        is_changed: false,
    };

    /// What is around the content of a group, if that is more than before.
    /// `ts` is the way from the group to the page.
    pub fn within(&self, group: &Group, ts: Transform) -> Option<Self> {
        let effect = group.effect.as_deref();
        let is_layer = effect.is_some_and(Effect::is_layer);
        if group.clip.is_none() && !is_layer {
            return None;
        }
        let mut inner = self.clone();
        inner.is_changed |= is_layer;
        if let Some(clip) = &group.clip {
            match crate::curve::bounds(clip) {
                Some((from, to)) if clip.len() <= EDGES && inner.outlines.len() < WINDOWS => {
                    inner.seen = inner.seen.cut(Area::of(from, to, ts));
                    let odd = effect.is_some_and(|e| e.even_odd);
                    if let Some(lines) = lines(clip, ts) {
                        inner.outlines.push(Arc::new((lines, odd)));
                    }
                }
                // Too much to tell.
                _ => inner.is_changed = true,
            }
        }
        Some(inner)
    }

    /// Whether a field with these corners is seen as a whole and as it is.
    /// Programs show fields over everything else, however the page is drawn.
    pub fn shows(&self, corners: [Point; 4]) -> bool {
        // The corners may be rounder than those of the field.
        const CORNER: f64 = 2.0;
        let x = corners.map(|p| p.x);
        let y = corners.map(|p| p.y);
        let least = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
        let most = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let shrunk = |by: f64| Area {
            from: Point::new(least(x) + by, least(y) + by),
            to: Point::new(most(x) - by, most(y) - by),
        };
        let core = shrunk(CORNER);
        !self.is_changed
            && self.seen.holds(shrunk(0.1))
            && self.outlines.iter().all(|outline| {
                let (lines, odd) = &**outline;
                is_inside(core.from, lines, *odd)
                    && !lines.iter().any(|(a, b)| core.is_crossed(*a, *b))
            })
    }
}

/// Notes on fields that cannot be filled in where they stand.
pub fn fields(pages: &[Page]) -> Vec<String> {
    fn find(frame: &Frame, ts: Transform, around: &Around, depth: usize, out: &mut Vec<String>) {
        if depth > DEPTH {
            return;
        }
        for (at, item) in &frame.items {
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    let inner = around.within(group, ts);
                    let inner = inner.as_ref().unwrap_or(around);
                    find(&group.frame, ts, inner, depth + 1, out);
                }
                Item::Field(field) if !around.shows(field.corners(ts)) => {
                    let name = field.field.name.trim();
                    if !out.iter().any(|n| n == name) {
                        out.push(name.to_owned());
                    }
                }
                _ => {}
            }
        }
    }
    let mut names = Vec::new();
    for page in pages {
        find(
            &page.frame,
            Transform::IDENTITY,
            &Around::NONE,
            0,
            &mut names,
        );
    }
    let more = names.len().saturating_sub(NOTES);
    let notes = names.iter().take(NOTES).map(|name| {
        format!(
            "the field \"{name}\" stands in a part that is cut off; there it is only drawn and cannot be filled in"
        )
    });
    let more = (more > 0).then(|| format!("{more} more fields can only be drawn as well"));
    notes.chain(more).collect()
}

/// Notes on text that cannot be seen.
pub fn notes(pages: &[Page]) -> Vec<String> {
    let mut search = Search {
        page: 0,
        paper: None,
        painted: Vec::new(),
        colors: Some(Vec::new()),
        masks: HashMap::new(),
        left: COMPARISONS,
        drawn: DRAWN,
        unchecked: false,
        found: Vec::new(),
        counts: [0; Why::ALL.len()],
    };
    for (i, page) in pages.iter().enumerate() {
        search.page = i + 1;
        search.paper = match &page.fill {
            None => Some([1.0; 4]),
            Some(fill) => one_color(fill).map(|c| over(c, [1.0; 4])),
        };
        search.painted.clear();
        search.colors = Some(Vec::new());
        let size = page.frame.size;
        let all = Area {
            from: Point::ZERO,
            to: Point::new(size.w, size.h),
        };
        let view = View {
            page: all,
            seen: all,
            opacity: 1.0,
            mix: Mix::Normal,
            window: None,
        };
        search.frame(&page.frame, Transform::IDENTITY, view, 0);
    }
    let mut notes: Vec<String> = Vec::new();
    for why in Why::ALL {
        for (_, page, words) in search.found.iter().filter(|(w, ..)| *w == why) {
            notes.push(format!(
                "the text \"{words}\" on page {page} {} and will not be seen, but it is in the file",
                why.says()
            ));
        }
        let more = search.counts[why as usize].saturating_sub(NOTES);
        if more > 0 {
            notes.push(format!("{more} more texts: each {}", why.says()));
        }
    }
    if search.unchecked {
        notes.push(
            "the document has so many parts that not all text was checked for whether it can be seen"
                .into(),
        );
    }
    notes
}

/// A note on signs in a text that are not shown, but make people and programs
/// read different things.
pub fn signs(text: &str) -> Option<String> {
    // All of them have four bytes or begin with this one.
    if !text.bytes().any(|b| b == 0xe2 || b == 0xf3) {
        return None;
    }
    let near = |at: usize| -> String {
        let shown = |c: &char| {
            !c.is_control() && !matches!(u32::from(*c), 0x202a..=0x202e | 0xe0000..=0xe007f)
        };
        text[at..].chars().filter(shown).take(30).collect()
    };
    if let Some(at) = text.find(['\u{202d}', '\u{202e}']) {
        return Some(format!(
            "a sign before \"{}\" turns the order of the letters, so people read another text there than programs do (U+202D or U+202E); languages from right to left do not need it",
            near(at)
        ));
    }
    // Letters that only say the language or a region of a flag.
    let tag = |c: char| matches!(u32::from(c), 0xe0000..=0xe007f);
    let mut flag = false;
    for (at, c) in text.char_indices() {
        if tag(c) && !flag {
            return Some(format!(
                "there are letters before \"{}\" that are never shown, but that programs read (U+E0000 to U+E007F)",
                near(at)
            ));
        }
        flag = c == '\u{1f3f4}' || flag && tag(c);
    }
    None
}

/// The box on the page that most of the ink of a text is in. A ground that is
/// cut close around the letters fills it.
fn ink_area(run: &TextRun, ts: Transform) -> Area {
    Area::of(
        Point::new(0.0, -0.7 * run.size),
        Point::new(run.width().max(0.01), 0.0),
        ts,
    )
}

/// The box around a text on the page.
fn text_area(run: &TextRun, ts: Transform) -> Area {
    // Letters reach about this far above and below their line.
    Area::of(
        Point::new(0.0, -0.8 * run.size),
        Point::new(run.width().max(0.01), 0.25 * run.size),
        ts,
    )
}

impl Search {
    fn frame(&mut self, frame: &Frame, ts: Transform, view: View<'_>, depth: usize) {
        if depth > DEPTH {
            self.unchecked = true;
            return;
        }
        for (at, item) in &frame.items {
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    let mut view = view;
                    let effect = group.effect.as_deref();
                    let mut cut = None;
                    if let Some(clip) = &group.clip {
                        view.seen = match crate::curve::bounds(clip) {
                            Some((from, to)) => view.seen.cut(Area::of(from, to, ts)),
                            None => Area {
                                from: Point::ZERO,
                                to: Point::ZERO,
                            },
                        };
                        let odd = effect.is_some_and(|e| e.even_odd);
                        if self.may(clip.len()) {
                            cut =
                                lines(clip, ts).map(|lines| (Window::Outline((lines, odd)), view));
                        }
                    }
                    if cut.is_some() {
                        view.window = cut.as_ref();
                    }
                    view.opacity *= effect.map_or(1.0, |e| e.opacity);
                    // What is within others is mixed only with what they hold.
                    if view.mix == Mix::Normal {
                        view.mix = effect.map_or(Mix::Normal, |e| e.mix);
                    }
                    let mask = effect.and_then(|e| e.mask.as_ref()).and_then(|mask| {
                        let places = self.places(mask, depth)?;
                        Some((Window::Mask(places, ts), view))
                    });
                    if mask.is_some() {
                        view.window = mask.as_ref();
                    }
                    self.frame(&group.frame, ts, view, depth + 1);
                }
                Item::Text(run) => self.text(run, ts, view),
                Item::Shape(shape) => self.shape(shape, ts, view),
                Item::Field(field) => {
                    if let Some(look) = field.looks.get(field.now) {
                        self.frame(look, ts, view, depth + 1);
                    }
                }
                Item::Image(image) => {
                    let Size { w, h } = image.size;
                    let area = Area::of(Point::ZERO, Point::new(w, h), ts);
                    // The letters of a drawing are text like any other.
                    match &image.picture.drawing {
                        Some(drawing) if self.drawn < drawing.items => self.unchecked = true,
                        Some(drawing) => {
                            self.drawn -= drawing.items;
                            let own = drawing.frame.size;
                            if own.w > 0.0 && own.h > 0.0 {
                                let ts = ts.pre_concat(Transform::scale(w / own.w, h / own.h));
                                let view = View {
                                    seen: view.seen.cut(area),
                                    ..view
                                };
                                self.frame(&drawing.frame, ts, view, depth + 1);
                            }
                        }
                        None => self.paints(area, Form::All, None, view),
                    }
                }
                _ => {}
            }
        }
    }

    /// Counts something that takes time. Says whether there is still some.
    fn may(&mut self, cost: usize) -> bool {
        if self.left < cost {
            self.unchecked = true;
            return false;
        }
        self.left -= cost;
        true
    }

    /// Remembers something that covers a part of the page.
    fn paints(&mut self, area: Area, form: Form, color: Option<Rgba>, view: View<'_>) {
        let area = area.cut(view.seen);
        if f64::from(color.map_or(1.0, |c| c[3])) * view.opacity <= FAINT
            || area.is_empty()
            || !self.is_shown(area, view, 0.0)
        {
            return;
        }
        // Through a window only some of it may be there.
        let (form, is_whole) = match self.framed(form, view) {
            Ok(form) => (form, true),
            Err(form) => (form, false),
        };
        let color = color.filter(|_| is_whole && view.mix == Mix::Normal);
        let color = color.map(|[r, g, b, a]| [r, g, b, a * view.opacity as f32]);
        if let Some(color) = color
            && let Some(colors) = &mut self.colors
            && !colors.contains(&color)
        {
            if color[3] >= OPAQUE && colors.len() < COLORS {
                colors.push(color);
            } else {
                self.colors = None;
            }
        }
        self.painted.push(Ground { area, form, color });
    }

    /// What a ground covers when it is seen through all that is around it. The
    /// same as before comes back where that cannot be told.
    fn framed(&mut self, form: Form, view: View<'_>) -> Result<Form, Form> {
        let mut around = Vec::new();
        let mut next = view.window;
        while let Some((window, outer)) = next {
            match window {
                Window::Outline(one)
                    if around.len() < WINDOWS
                        && one.0.len() <= EDGES
                        && self.may(one.0.len() / 8) =>
                {
                    around.push(one.clone());
                }
                _ => return Err(form),
            }
            next = outer.window;
        }
        Ok(match form {
            form if around.is_empty() => form,
            Form::All => Form::Outlines(around),
            Form::Outlines(mut own) => {
                own.extend(around);
                Form::Outlines(own)
            }
            form @ Form::Line(..) => return Err(form),
        })
    }

    fn shape(&mut self, shape: &Shape, ts: Transform, view: View<'_>) {
        if let Some(fill) = &shape.fill
            && let Some((from, to)) = crate::curve::bounds(&shape.path)
            && self.may(shape.path.len() / 8)
        {
            let area = Area::of(from, to, ts);
            let mut color = one_color(fill);
            let form = match lines(&shape.path, ts) {
                None if shape.path.len() <= EDGES => Form::All,
                Some(lines) if lines.len() <= EDGES => {
                    Form::Outlines(vec![(lines, shape.even_odd)])
                }
                _ => {
                    color = None;
                    Form::All
                }
            };
            let is_known = color.is_some() && view.mix == Mix::Normal;
            // What is not known well counts only where it can be seen.
            if is_known || self.paint_tells(fill, view) {
                self.paints(area, form, color, view);
            }
        }
        // Text may stand on a thick line, such as the head of a table.
        if let Some(stroke) = &shape.stroke
            && self.paint_tells(&stroke.paint, view)
        {
            let half = stroke.thickness / 2.0 * least_scale(ts);
            if half * 2.0 < SMALLEST {
                return;
            }
            let color = one_color(&stroke.paint).filter(|_| stroke.dash.is_none());
            let mut last = Point::ZERO;
            for item in shape.path.iter().take(1000) {
                let next = match item {
                    PathItem::Move(p) => {
                        last = ts.apply(*p);
                        continue;
                    }
                    PathItem::Line(p) | PathItem::Cubic(_, _, p) => ts.apply(*p),
                    PathItem::Close => continue,
                };
                let flat = (last.x - next.x).abs() < 1e-6 || (last.y - next.y).abs() < 1e-6;
                let around = Area {
                    from: Point::new(last.x.min(next.x) - half, last.y.min(next.y) - half),
                    to: Point::new(last.x.max(next.x) + half, last.y.max(next.y) + half),
                };
                let (form, color) = if flat && !matches!(item, PathItem::Cubic(..)) {
                    (Form::All, color)
                } else {
                    (Form::Line(last, next, half), None)
                };
                self.paints(around, form, color, view);
                last = next;
            }
        }
    }

    /// What a mask lets through, if that is not everything.
    fn places(&mut self, mask: &crate::frame::Mask, depth: usize) -> Option<Arc<Vec<Area>>> {
        let key = (Arc::as_ptr(&mask.frame), mask.alpha);
        if let Some(known) = self.masks.get(&key) {
            return known.clone();
        }
        let mut out = Vec::new();
        let all = self.lit(
            &mask.frame,
            Transform::IDENTITY,
            Area::ALL,
            mask.alpha,
            &mut out,
            depth,
        );
        if all.is_none() {
            self.unchecked = true;
        }
        let made = all.map(|()| Arc::new(out));
        self.masks.insert(key, made.clone());
        made
    }

    /// The places where a mask lets something through. `None` if there are too
    /// many to tell.
    fn lit(
        &mut self,
        mask: &Frame,
        ts: Transform,
        seen: Area,
        alpha: bool,
        out: &mut Vec<Area>,
        depth: usize,
    ) -> Option<()> {
        if depth > DEPTH || self.drawn < mask.items.len() {
            return None;
        }
        self.drawn -= mask.items.len();
        // Whether something is let through where a paint is.
        let bright = |paint: &Paint| {
            Parts::of(paint).share(|color| {
                let [r, g, b, a] = color.to_rgba();
                a > 0.01 && (alpha || 0.3 * r + 0.59 * g + 0.11 * b > 0.02)
            }) > 0.0
        };
        for (at, item) in &mask.items {
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    let mut seen = seen;
                    if let Some(clip) = &group.clip {
                        match crate::curve::bounds(clip) {
                            Some((from, to)) => seen = seen.cut(Area::of(from, to, ts)),
                            None => continue,
                        }
                    }
                    if group.effect.as_ref().is_none_or(|e| e.opacity > 0.01) && !seen.is_empty() {
                        self.lit(&group.frame, ts, seen, alpha, out, depth + 1)?;
                    }
                }
                Item::Text(run) => {
                    if bright(&run.fill) || run.stroke.is_some() {
                        out.push(text_area(run, ts).cut(seen));
                    }
                }
                Item::Shape(shape) => {
                    let Some((from, to)) = crate::curve::bounds(&shape.path) else {
                        continue;
                    };
                    let wide = shape.stroke.as_ref().filter(|s| bright(&s.paint));
                    let area = Area::of(from, to, ts);
                    if shape.fill.as_ref().is_some_and(&bright) || wide.is_some() {
                        let more = wide.map_or(0.0, |s| s.thickness);
                        let (from, to) = (
                            Point::new(from.x - more, from.y - more),
                            Point::new(to.x + more, to.y + more),
                        );
                        out.push(Area::of(from, to, ts).cut(seen));
                    } else if let Some(Paint::Solid(black)) = &shape.fill
                        && !alpha
                        && black.alpha() >= 1.0
                        && lines(&shape.path, ts).is_none()
                    {
                        // What was let through before is covered again.
                        let area = area.cut(seen);
                        if out.len() > PLACES || !self.may(4 * out.len()) {
                            return None;
                        }
                        *out = out.iter().flat_map(|a| a.without(area)).collect();
                    }
                }
                Item::Image(image) => {
                    let Size { w, h } = image.size;
                    out.push(Area::of(Point::ZERO, Point::new(w, h), ts).cut(seen));
                }
                _ => {}
            }
        }
        out.retain(|a| !a.is_empty());
        Some(())
    }

    /// Whether such a part of a box is let through by all that is around it.
    fn is_shown(&mut self, area: Area, view: View<'_>, part: f64) -> bool {
        let mut next = view.window;
        while let Some((window, outer)) = next {
            if !self.may(window.weight()) {
                return true;
            }
            if !window.shows(area, part) {
                return false;
            }
            next = outer.window;
        }
        true
    }

    /// Whether a shape can be told from the paper.
    fn paint_tells(&mut self, paint: &Paint, view: View<'_>) -> bool {
        let parts = Parts::of(paint);
        !self.may(parts.cost()) || self.tells(&parts, view, self.paper)
    }

    /// Whether a paint can be told from a ground, or from some ground if that
    /// is not known.
    fn tells(&self, paint: &Parts, view: View<'_>, ground: Option<Rgba>) -> bool {
        let on = |color: Rgba, ground: Rgba| {
            let now = composite(mode_of(view.mix), multiplied(color), ground);
            now.iter().zip(ground).any(|(a, b)| (a - b).abs() > APART)
        };
        let part = paint.share(|color| {
            let [r, g, b, a] = color.to_rgba();
            let color = [r, g, b, a * view.opacity as f32];
            f64::from(color[3]) > FAINT
                && match ground {
                    Some(ground) => on(color, ground),
                    None => (0..8).any(|i: u8| {
                        let one = |bit: u8| f32::from(i >> bit & 1);
                        on(color, [one(0), one(1), one(2), 1.0])
                    }),
                }
        });
        part >= PAINTED
    }

    fn text(&mut self, run: &TextRun, ts: Transform, view: View<'_>) {
        if run.text.chars().all(char::is_whitespace) {
            return;
        }
        let area = text_area(run, ts);
        let scale = least_scale(ts);
        let stroke = run.stroke.as_ref();
        let stroke = stroke.filter(|s| s.thickness * scale > 0.02);
        let paints: Vec<Parts> = std::iter::once(&run.fill)
            .chain(stroke.map(|s| &s.paint))
            .map(Parts::of)
            .collect();
        if !self.may(paints.iter().map(Parts::cost).sum()) {
            return;
        }
        let ink = ink_area(run, ts).cut(view.seen);
        let ink = if ink.is_empty() {
            area.cut(view.seen)
        } else {
            ink
        };
        let (on_page, there) = (area.cut(view.page), area.cut(view.seen));
        let why = if !area.touches(view.page) {
            Why::Outside
        } else if !area.touches(view.seen) {
            Why::CutOff
        } else if run.size * scale < SMALLEST {
            Why::Small
        } else if on_page.size() < FAIR * area.size() {
            Why::Outside
        } else if there.is_empty()
            || there.size() < FAIR * on_page.size()
            || !self.is_shown(there, view, FAIR)
        {
            Why::CutOff
        } else if !paints.iter().any(|p| self.tells(p, view, None)) {
            Why::SeeThrough
        } else if let Some(why) = self.is_lost(&paints, view, ink)
            && !crate::model::is_redacted(&run.text)
        {
            why
        } else {
            return;
        };
        self.counts[why as usize] += 1;
        if self.counts[why as usize] <= NOTES {
            let mut words: String = run.text.trim().chars().take(40).collect();
            if words.len() < run.text.trim().len() {
                words.push('…');
            }
            self.found.push((why, self.page, words));
        }
    }

    /// Whether a text has the colours of what is behind it. Once that was asked
    /// too often the answer is no, and a note says so.
    fn is_lost(&mut self, paints: &[Parts], view: View<'_>, area: Area) -> Option<Why> {
        let differs = |this: &Self, ground| paints.iter().any(|p| this.tells(p, view, ground));
        // Mostly a text differs from all there is on a page.
        if let (Some(paper), Some(colors)) = (self.paper, &self.colors)
            && std::iter::once(&paper)
                .chain(colors)
                .all(|c| differs(self, Some(*c)))
        {
            return None;
        }
        let painted = std::mem::take(&mut self.painted);
        let why = self.compared(&painted, differs, area);
        self.painted = painted;
        why
    }

    /// Whether a ground looks like the paper.
    fn is_paper(&self, ground: Option<Rgba>) -> bool {
        match (ground, self.paper) {
            (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a - b).abs() <= APART),
            (None, None) => true,
            _ => false,
        }
    }

    fn compared(
        &mut self,
        painted: &[Ground],
        differs: impl Fn(&Self, Option<Rgba>) -> bool,
        area: Area,
    ) -> Option<Why> {
        let enough = FAIR * area.size();
        let (mut seen, mut on_ground) = (0.0, false);
        // What is still to be covered, and what shines through on the way.
        let mut rest = vec![area];
        let mut veils: Vec<Rgba> = Vec::new();
        let behind = |veils: &[Rgba], ground| veils.iter().rev().fold(ground, |g, v| over(*v, g));
        // What was painted last lies on top.
        for ground in painted.iter().rev() {
            if !self.may(1) {
                return None;
            }
            if !ground.area.touches(area) {
                continue;
            }
            let (part, mut color) = (ground.area, ground.color);
            match &ground.form {
                Form::All => {}
                Form::Outlines(all) => {
                    if !self.may(4 * all.iter().map(|o| o.0.len()).sum::<usize>()) {
                        return None;
                    }
                    let is_in = |at: Point| all.iter().all(|(l, odd)| is_inside(at, l, *odd));
                    let there = spots(area).filter(|at| is_in(*at)).count();
                    if there as f64 <= (1.0 - FAIR) * SPOTS as f64 {
                        let touched = |(lines, _): &Outline| {
                            lines.iter().any(|(a, b)| area.is_crossed(*a, *b))
                        };
                        if there == 0 && !all.iter().any(touched) {
                            continue;
                        }
                        color = None;
                    }
                }
                Form::Line(a, b, half) => {
                    let wide = Area {
                        from: Point::new(area.from.x - half, area.from.y - half),
                        to: Point::new(area.to.x + half, area.to.y + half),
                    };
                    if wide.is_crossed(*a, *b) {
                        let least = (area.to.x - area.from.x).min(area.to.y - area.from.y);
                        seen += area.size() * (2.0 * half / least).min(1.0);
                    }
                    if seen >= enough {
                        return None;
                    }
                    continue;
                }
            }
            if let Some(veil) = color
                && veil[3] < OPAQUE
            {
                if part.holds(area) && veils.len() < 8 {
                    veils.push(veil);
                    continue;
                }
                color = None;
            }
            if !self.may(4 * rest.len()) {
                return None;
            }
            let there: f64 = rest.iter().map(|r| r.cut(part).size()).sum();
            if there <= 0.0 {
                continue;
            }
            let now = color.map(|c| behind(&veils, c));
            if differs(self, now) {
                seen += there;
            } else {
                on_ground |= !self.is_paper(now);
            }
            rest = rest.iter().flat_map(|r| r.without(part)).collect();
            if seen >= enough || rest.is_empty() {
                break;
            }
            if rest.len() > PIECES {
                self.unchecked = true;
                return None;
            }
        }
        let now = self.paper.map(|c| behind(&veils, c));
        on_ground |= !rest.is_empty() && !self.is_paper(now);
        if differs(self, now) {
            seen += rest.iter().map(|r| r.size()).sum::<f64>();
        }
        (seen < enough).then_some(if on_ground { Why::Ground } else { Why::Paper })
    }
}

/// How opaque something is at least that nothing shines through.
const OPAQUE: f32 = 0.99;

fn multiplied([r, g, b, a]: Rgba) -> Rgba {
    [r * a, g * a, b * a, a]
}

/// A colour on top of one that is opaque.
fn over(color: Rgba, ground: Rgba) -> Rgba {
    let a = color[3];
    let [r, g, b, _] = std::array::from_fn(|i| color[i] * a + ground[i] * (1.0 - a));
    [r, g, b, 1.0]
}

/// Whether two colours can hardly be told apart.
fn alike(a: Rgba, b: Rgba) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= APART / 2.0)
}

/// The colour of a paint, if it has only one but for small parts.
fn one_color(paint: &Paint) -> Option<Rgba> {
    match paint {
        Paint::Solid(color) => Some(color.to_rgba()),
        Paint::Gradient(g, _) => {
            let parts = Parts::of(paint);
            [0.5, 0.25, 0.75].into_iter().find_map(|at| {
                let color = g.at(at).to_rgba();
                let others = parts.share(|c| !alike(c.to_rgba(), color));
                (others < PAINTED).then_some(color)
            })
        }
        Paint::Pattern(p, _) => {
            let (color, behind) = (p.color.to_rgba(), p.background.map(Color::to_rgba));
            let lines = lines_share(p);
            match behind {
                Some(behind) if lines < PAINTED || alike(color, behind) => Some(behind),
                _ if lines > 1.0 - PAINTED => Some(color),
                _ => None,
            }
        }
        Paint::Tile(t, _) => tile_color(t),
        Paint::Placed(p) => match &p.kind {
            PlacedKind::Linear { stops, .. } | PlacedKind::Radial { stops, .. } => {
                let first = stops.first()?.1.to_rgba();
                let mut all = stops.iter();
                all.all(|s| alike(s.1.to_rgba(), first)).then_some(first)
            }
            PlacedKind::Tile(t) => tile_color(t),
        },
    }
}

/// The colour of a tile that has only one but for small parts.
fn tile_color(tile: &Tile) -> Option<Rgba> {
    let frame = tile.frame.as_ref()?;
    let Size { w, h } = frame.size;
    let all = Area {
        from: Point::ZERO,
        to: Point::new(w, h),
    };
    let mut over = Parts {
        all: Vec::new(),
        left: Parts::THINGS,
    };
    let color = full_color(frame, Transform::IDENTITY, all, 0, &mut over)?;
    let others = over.share(|c| !alike(c.to_rgba(), color));
    (others < PAINTED).then_some(color)
}

/// The colour of the last thing that fills a whole tile. `over` gets what lies
/// over it.
fn full_color(
    frame: &Frame,
    ts: Transform,
    all: Area,
    depth: usize,
    over: &mut Parts,
) -> Option<Rgba> {
    let each = 1.0 / all.size();
    let fills = |path: &[PathItem], ts: Transform| {
        path.len() <= EDGES
            && lines(path, ts).is_none()
            && crate::curve::bounds(path).is_some_and(|(from, to)| {
                Area::of(from, to, ts).cut(all).size() > (1.0 - PAINTED) * all.size()
            })
    };
    for (at, item) in frame.items.iter().rev() {
        if depth > 8 || over.left == 0 {
            return None;
        }
        over.left -= 1;
        let ts = ts.pre_concat(Transform::translate(at.x, at.y));
        match item {
            Item::Group(g)
                if g.effect.is_none()
                    && g.clip
                        .as_ref()
                        .is_none_or(|c| fills(c, ts.pre_concat(g.transform))) =>
            {
                let ts = ts.pre_concat(g.transform);
                let found = full_color(&g.frame, ts, all, depth + 1, over);
                if found.is_some() {
                    return found;
                }
            }
            Item::Shape(Shape {
                path,
                fill: Some(Paint::Solid(color)),
                stroke: None,
                ..
            }) if color.alpha() >= OPAQUE && fills(path, ts) => {
                return Some(color.to_rgba());
            }
            _ => over.item(item, ts, all, each, depth),
        }
    }
    None
}

/// Which part of its area the lines or dots of a pattern cover.
fn lines_share(pattern: &Pattern) -> f64 {
    let part = (pattern.thickness / pattern.gap).clamp(0.0, 1.0);
    match pattern.kind {
        PatternKind::Stripes => part,
        PatternKind::Grid => 2.0 * part - part * part,
        PatternKind::Dots => std::f64::consts::FRAC_PI_4 * part * part,
        PatternKind::Checks => 0.5,
    }
}

/// How much longer things become in the direction in which that is least.
fn least_scale(ts: Transform) -> f64 {
    let all = ts.sx * ts.sx + ts.kx * ts.kx + ts.ky * ts.ky + ts.sy * ts.sy;
    let det = ts.sx * ts.sy - ts.kx * ts.ky;
    let rest = (all * all - 4.0 * det * det).max(0.0).sqrt();
    let most = ((all + rest) / 2.0).sqrt();
    if most > 0.0 { det.abs() / most } else { 0.0 }
}

/// The colours of a paint and how much of it each has, from 0 to 1. `None`
/// stands for what was not looked at, and counts as if it were as asked.
struct Parts {
    all: Vec<(f64, Option<Color>)>,
    /// How many more things in tiles are looked at.
    left: usize,
}

impl Parts {
    /// How many things in tiles are looked at for a paint.
    const THINGS: usize = 1000;

    fn of(paint: &Paint) -> Self {
        let mut parts = Self {
            all: Vec::new(),
            left: Self::THINGS,
        };
        parts.paint(paint, 1.0, 0);
        parts
    }

    /// How much of it has a colour as asked.
    fn share(&self, is: impl Fn(Color) -> bool) -> f64 {
        let found = self.all.iter().filter(|(_, color)| color.is_none_or(&is));
        found.map(|p| p.0).sum::<f64>().min(1.0)
    }

    /// What it cost to find them.
    fn cost(&self) -> usize {
        Self::THINGS - self.left
    }

    fn put(&mut self, part: f64, color: Option<Color>) {
        if part <= 0.0 {
            return;
        }
        let color = color.filter(|_| self.all.len() < COLORS);
        match self.all.iter_mut().find(|p| p.1 == color) {
            Some(known) => known.0 += part,
            None => self.all.push((part, color)),
        }
    }

    fn paint(&mut self, paint: &Paint, part: f64, depth: usize) {
        match paint {
            Paint::Solid(color) => self.put(part, Some(*color)),
            Paint::Gradient(g, _) => {
                let each = part / f64::from(SAMPLES);
                for i in 0..SAMPLES {
                    let at = (f64::from(i) + 0.5) / f64::from(SAMPLES);
                    self.put(each, Some(g.at(at)));
                }
            }
            Paint::Pattern(p, _) => {
                let lines = lines_share(p);
                self.put(part * lines, Some(p.color));
                if let Some(behind) = p.background {
                    self.put(part * (1.0 - lines), Some(behind));
                }
            }
            Paint::Tile(t, _) => self.tile(t, part, depth),
            Paint::Placed(p) => match &p.kind {
                // Where its colours are seen depends on its place.
                PlacedKind::Linear { stops, .. } | PlacedKind::Radial { stops, .. } => {
                    for stop in stops {
                        self.put(part, Some(stop.1));
                    }
                }
                PlacedKind::Tile(t) => self.tile(t, part, depth),
            },
        }
    }

    fn tile(&mut self, tile: &Tile, part: f64, depth: usize) {
        let Some(frame) = &tile.frame else {
            return self.put(part, None);
        };
        let Size { w, h } = frame.size;
        let all = Area {
            from: Point::ZERO,
            to: Point::new(w, h),
        };
        if !all.is_empty() {
            self.frame(
                frame,
                Transform::IDENTITY,
                all,
                part / all.size(),
                depth + 1,
            );
        }
    }

    /// Content within a box. `each` is what one square point counts.
    fn frame(&mut self, frame: &Frame, ts: Transform, all: Area, each: f64, depth: usize) {
        for (at, item) in &frame.items {
            if self.left == 0 || depth > 8 {
                return self.put(each * all.size(), None);
            }
            self.left -= 1;
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            self.item(item, ts, all, each, depth);
        }
    }

    fn item(&mut self, item: &Item, ts: Transform, all: Area, each: f64, depth: usize) {
        match item {
            Item::Group(g) => {
                let ts = ts.pre_concat(g.transform);
                let seen = match &g.clip {
                    Some(clip) => match crate::curve::bounds(clip) {
                        Some((from, to)) => all.cut(Area::of(from, to, ts)),
                        None => return,
                    },
                    None => all,
                };
                if !seen.is_empty() && g.effect.as_ref().is_none_or(|e| e.opacity > 0.01) {
                    self.frame(&g.frame, ts, seen, each, depth + 1);
                }
            }
            Item::Shape(shape) => {
                self.left = self.left.saturating_sub(shape.path.len() / 8);
                let Some((from, to)) = crate::curve::bounds(&shape.path) else {
                    return;
                };
                let area = Area::of(from, to, ts);
                if let Some(fill) = &shape.fill {
                    self.paint(fill, each * area.cut(all).size(), depth);
                }
                if let Some(stroke) = &shape.stroke {
                    let wide = stroke.thickness * least_scale(ts);
                    let half = wide / 2.0;
                    let around = Area {
                        from: Point::new(area.from.x - half, area.from.y - half),
                        to: Point::new(area.to.x + half, area.to.y + half),
                    }
                    .cut(all);
                    let long = (around.to.x - around.from.x).max(0.0)
                        + (around.to.y - around.from.y).max(0.0);
                    let line = (2.0 * long * wide).min(around.size());
                    self.paint(&stroke.paint, each * line, depth);
                }
            }
            Item::Text(run) => {
                if !run.text.chars().all(char::is_whitespace) {
                    let size = ink_area(run, ts).cut(all).size();
                    self.paint(&run.fill, each * size, depth);
                    if let Some(stroke) = &run.stroke {
                        self.paint(&stroke.paint, each * size, depth);
                    }
                }
            }
            Item::Image(image) => {
                let Size { w, h } = image.size;
                let area = Area::of(Point::ZERO, Point::new(w, h), ts).cut(all);
                self.put(each * area.size(), None);
            }
            _ => {}
        }
    }
}
