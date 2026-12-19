//! Finds text that is in the document but cannot be seen on the page: outside
//! of it, cut off, see-through, too small, or of the colour of what is behind it.
//!
//! Mostly that is a mistake, such as a column that got too long. It is also how
//! somebody puts words into a document that people do not notice and programs
//! that read the file do.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::export::draw::Clock;
use crate::export::raster::{composite, mode_of, stroke_outline};
use crate::frame::{Effect, Frame, Group, Item, Mix, Page, PathItem, Shape, TextRun};
use crate::geom::{Color, LineCap, Point, Size, Stroke, Transform};
use crate::paint::{Paint, Pattern, PatternKind, PlacedKind, Tile};

/// Text below this size, in points, is not read by anybody.
const SMALLEST: f64 = 1.0;
/// The most notes of one kind.
const NOTES: usize = 4;
/// How often text is compared with what lies under it, in a whole document.
const COMPARISONS: usize = 60_000_000;
/// The most things in drawings that are looked at, in a whole document.
const DRAWN: usize = 2_000_000;
/// The most lines an outline is looked at with.
const LINES: usize = 200_000;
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
/// The most colours behind text that are kept apart on a page, the most pieces
/// a text is cut into by what covers it, and the most things that shine through
/// each other there.
const COLORS: usize = 64;
const PIECES: usize = 1024;
const LAYERS: usize = 400;
/// In how many ways the colours of what lies over each other are combined.
const WAYS: usize = 4096;
/// The most lines an outline has that a field is compared with.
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

/// Where a mask lets something through, in its own coordinates.
struct Places {
    all: Vec<Area>,
    /// Whether it lets everything through there, and nothing elsewhere.
    is_exact: bool,
}

/// What something is painted within, or cut off at, if that is no plain box.
enum Cut<'p> {
    Fill {
        path: &'p [PathItem],
        even_odd: bool,
        ts: Transform,
        made: OnceCell<Option<Outline>>,
    },
    Line {
        path: &'p [PathItem],
        stroke: &'p Stroke,
        ts: Transform,
        made: OnceCell<Option<Outline>>,
    },
    Mask(Arc<Places>, Transform),
}

impl<'p> Cut<'p> {
    fn fill(path: &'p [PathItem], even_odd: bool, ts: Transform) -> Self {
        Self::Fill {
            path,
            even_odd,
            ts,
            made: OnceCell::new(),
        }
    }

    /// Its outline on the page. `None` if it has too many lines, or is a mask.
    fn outline(&self) -> Option<&Outline> {
        match self {
            Self::Fill {
                path,
                even_odd,
                ts,
                made,
            } => made
                .get_or_init(|| Some((lines(path, *ts)?, *even_odd)))
                .as_ref(),
            Self::Line {
                path,
                stroke,
                ts,
                made,
            } => made
                .get_or_init(|| {
                    // It has an end of its own: the most points.
                    let clock = Clock { until: None };
                    let all = stroke_outline(path, Transform::IDENTITY, stroke, clock);
                    Some((lines(&all.ok()?, *ts)?, false))
                })
                .as_ref(),
            Self::Mask(..) => None,
        }
    }

    /// What it costs to make the outline, if that was not done yet.
    fn cost(&self) -> usize {
        match self {
            Self::Fill { path, made, .. } if made.get().is_none() => 8 * path.len(),
            Self::Line { path, made, .. } if made.get().is_none() => 64 * path.len(),
            _ => 0,
        }
    }
}

/// What is around something, from the inside to the outside.
struct Window<'p> {
    cut: Cut<'p>,
    outer: Windows<'p>,
}

type Windows<'p> = Option<Rc<Window<'p>>>;

/// The box of a text as a grid. Each bit stands for one cell, row by row.
type Cells = u128;
const COLUMNS: usize = 24;
const ROWS: usize = 4;
const EVERY: Cells = (1 << (COLUMNS * ROWS)) - 1;

/// Where the edge of a cell is, counted from the left or from the top.
fn edge(from: f64, to: f64, i: usize, n: usize) -> f64 {
    from + (to - from) * i as f64 / n as f64
}

impl Area {
    /// The middle of a column of the grid.
    fn column(self, i: usize) -> f64 {
        edge(self.from.x, self.to.x, 2 * i + 1, 2 * COLUMNS)
    }

    fn row(self, i: usize) -> f64 {
        edge(self.from.y, self.to.y, 2 * i + 1, 2 * ROWS)
    }

    /// Some cells next to each other in one row.
    fn cells(self, row: usize, first: usize, end: usize) -> Self {
        let Self { from, to } = self;
        Self {
            from: Point::new(
                edge(from.x, to.x, first, COLUMNS),
                edge(from.y, to.y, row, ROWS),
            ),
            to: Point::new(
                edge(from.x, to.x, end, COLUMNS),
                edge(from.y, to.y, row + 1, ROWS),
            ),
        }
    }
}

fn bit(row: usize, column: usize) -> Cells {
    1 << (row * COLUMNS + column)
}

/// The cells whose middle is inside an outline.
fn cells_inside(area: Area, (lines, even_odd): &Outline) -> Cells {
    let mut cells = 0;
    let mut crossed: Vec<(f64, i32)> = Vec::new();
    for row in 0..ROWS {
        let y = area.row(row);
        crossed.clear();
        for (a, b) in lines {
            if (a.y <= y) != (b.y <= y) {
                let x = a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x);
                crossed.push((x, if b.y > a.y { 1 } else { -1 }));
            }
        }
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut next, mut turns) = (crossed.iter().peekable(), 0);
        for column in 0..COLUMNS {
            let x = area.column(column);
            while let Some((_, turn)) = next.next_if(|c| c.0 <= x) {
                turns += turn;
            }
            if if *even_odd {
                turns % 2 != 0
            } else {
                turns != 0
            } {
                cells |= bit(row, column);
            }
        }
    }
    cells
}

/// The cells that a mask lets something through in.
fn cells_lit(area: Area, places: &Places, ts: Transform) -> Cells {
    let mut cells = 0;
    for place in &places.all {
        let there = Area::of(place.from, place.to, ts);
        if !there.touches(area) {
            continue;
        }
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let is_lit = if places.is_exact {
                    let (x, y) = (area.column(column), area.row(row));
                    there.from.x <= x && x < there.to.x && there.from.y <= y && y < there.to.y
                } else {
                    there.touches(area.cells(row, column, column + 1))
                };
                if is_lit {
                    cells |= bit(row, column);
                }
            }
        }
    }
    cells
}

/// Cuts a part of the box into what is in some cells and what is not.
fn split(area: Area, part: Area, cells: Cells) -> (Vec<Area>, Vec<Area>) {
    let (mut inside, mut outside) = (Vec::new(), Vec::new());
    for row in 0..ROWS {
        let mut first = 0;
        for column in 1..=COLUMNS {
            let is_in = cells & bit(row, first) != 0;
            if column < COLUMNS && (cells & bit(row, column) != 0) == is_in {
                continue;
            }
            let run = area.cells(row, first, column).cut(part);
            first = column;
            if !run.is_empty() {
                if is_in { &mut inside } else { &mut outside }.push(run);
            }
        }
    }
    if inside.is_empty() {
        outside = vec![part];
    } else if outside.is_empty() {
        inside = vec![part];
    }
    (inside, outside)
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

/// A colour with its opacity, which the others are not multiplied by.
type Rgba = [f32; 4];

/// The colours of something, and how much of it each has.
#[derive(Clone)]
enum Tint {
    One(Rgba),
    Many(Rc<Vec<(f64, Rgba)>>),
    /// It is a picture, or the like.
    Unknown,
}

impl Tint {
    fn of(paint: &Paint, parts: &Parts) -> Self {
        if let Some(color) = one_color(paint) {
            return Self::One(color);
        }
        let mut all = Vec::with_capacity(parts.all.len() + 1);
        for (part, color) in &parts.all {
            let Some(color) = color else {
                return Self::Unknown;
            };
            all.push((*part, color.to_rgba()));
        }
        // Where nothing is, what lies behind is seen. How the parts of a tile
        // lie is not known.
        let is_tile = match paint {
            Paint::Tile(..) => true,
            Paint::Placed(p) => matches!(p.kind, PlacedKind::Tile(_)),
            _ => false,
        };
        let rest = 1.0 - all.iter().map(|p| p.0).sum::<f64>();
        let rest = if is_tile { rest.max(PAINTED) } else { rest };
        if rest > 0.01 {
            all.push((rest, [0.0; 4]));
        }
        Self::Many(Rc::new(all))
    }

    fn all(&self) -> Vec<(f64, Rgba)> {
        match self {
            Self::One(color) => vec![(1.0, *color)],
            Self::Many(all) => all.to_vec(),
            Self::Unknown => Vec::new(),
        }
    }
}

/// A group whose content is drawn on its own first.
#[derive(Clone, Copy)]
struct Layer {
    id: usize,
    opacity: f64,
    mix: Mix,
    /// Whether a mask lets through a part of it that is not known.
    is_dim: bool,
}

/// Something that was painted on the page.
struct Ground<'p> {
    area: Area,
    /// What it covers of its box, if that is not all, and what is around it.
    form: Option<Cut<'p>>,
    windows: Windows<'p>,
    tint: Tint,
    /// The groups it is in, outermost first.
    layers: Rc<[Layer]>,
    /// Whether nothing shines through it.
    is_opaque: bool,
}

/// What can be seen of something.
#[derive(Clone)]
struct View<'p> {
    page: Area,
    /// The box in which it can be seen.
    seen: Area,
    opacity: f64,
    /// How its colours are mixed with those of the page.
    mix: Mix,
    windows: Windows<'p>,
    layers: Rc<[Layer]>,
}

/// A part of a text, and what shines through above it, topmost first.
type Piece = (Area, Vec<usize>);

/// An outline as straight lines on the page. `None` if there are too many.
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
    Some(out)
}

/// Whether an outline goes around a box and nothing else.
fn is_box(path: &[PathItem], ts: Transform) -> bool {
    if path.len() > 8 {
        return false;
    }
    let Some(all) = lines(path, ts) else {
        return false;
    };
    let is_flat = |i: usize| (all[i].0.y - all[i].1.y).abs() < 1e-6;
    let is_steep = |i: usize| (all[i].0.x - all[i].1.x).abs() < 1e-6;
    all.len() == 4
        && (0..4).all(|i| all[i].1 == all[(i + 1) % 4].0)
        && ((is_flat(0) && is_steep(1) && is_flat(2) && is_steep(3))
            || (is_steep(0) && is_flat(1) && is_steep(2) && is_flat(3)))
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

struct Search<'p> {
    page: usize,
    /// The colours of the paper.
    paper: Tint,
    /// Where something was painted on this page so far.
    painted: Vec<Ground<'p>>,
    /// Text that is seen on this page, with its colour, and how much was
    /// painted before it.
    texts: Vec<(Area, Rgba, usize)>,
    /// The colours of the paper and of what was painted on it. `None` if there
    /// are too many, or something that lets others shine through.
    colors: Option<Vec<Rgba>>,
    /// What each mask lets through. `None` stands for everything.
    masks: HashMap<(*const Frame, bool), Option<Arc<Places>>>,
    /// Whether the mask that is looked at lets through all or nothing.
    is_exact: bool,
    /// How many groups there were that are drawn on their own.
    layers: usize,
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
                    if !is_box(clip, ts)
                        && let Some(lines) = lines(clip, ts)
                    {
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
        paper: Tint::Unknown,
        painted: Vec::new(),
        texts: Vec::new(),
        colors: None,
        masks: HashMap::new(),
        is_exact: true,
        layers: 0,
        left: COMPARISONS,
        drawn: DRAWN,
        unchecked: false,
        found: Vec::new(),
        counts: [0; Why::ALL.len()],
    };
    for (i, page) in pages.iter().enumerate() {
        search.page = i + 1;
        const WHITE: Rgba = [1.0; 4];
        search.paper = match &page.fill {
            None => Tint::One(WHITE),
            Some(fill) => match Tint::of(fill, &Parts::of(fill)) {
                Tint::One(c) => Tint::One(over(c, WHITE)),
                Tint::Many(all) => {
                    let all = all.iter().map(|(part, c)| (*part, over(*c, WHITE)));
                    Tint::Many(Rc::new(all.collect()))
                }
                Tint::Unknown => Tint::Unknown,
            },
        };
        search.painted.clear();
        search.texts.clear();
        search.colors = match &search.paper {
            Tint::Unknown => None,
            paper => Some(paper.all().into_iter().map(|c| c.1).collect()),
        };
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
            windows: None,
            layers: Rc::new([]),
        };
        search.frame(&page.frame, Transform::IDENTITY, &view, 0);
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

impl<'p> Search<'p> {
    fn frame(&mut self, frame: &'p Frame, ts: Transform, view: &View<'p>, depth: usize) {
        if depth > DEPTH {
            self.unchecked = true;
            return;
        }
        for (at, item) in &frame.items {
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    if group.clip.is_none() && group.effect.is_none() {
                        self.frame(&group.frame, ts, view, depth + 1);
                    } else {
                        let view = self.within(group, ts, view.clone(), depth);
                        self.frame(&group.frame, ts, &view, depth + 1);
                    }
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
                                let mut view = view.clone();
                                view.seen = view.seen.cut(area);
                                self.frame(&drawing.frame, ts, &view, depth + 1);
                            }
                        }
                        None => self.paints(area, None, Tint::Unknown, view),
                    }
                }
                _ => {}
            }
        }
    }

    /// What can be seen of the content of a group.
    fn within(
        &mut self,
        group: &'p Group,
        ts: Transform,
        mut view: View<'p>,
        depth: usize,
    ) -> View<'p> {
        let effect = group.effect.as_deref();
        if let Some(clip) = &group.clip {
            view.seen = match crate::curve::bounds(clip) {
                Some((from, to)) => view.seen.cut(Area::of(from, to, ts)),
                None => Area {
                    from: Point::ZERO,
                    to: Point::ZERO,
                },
            };
            if !is_box(clip, ts) {
                let odd = effect.is_some_and(|e| e.even_odd);
                view.windows = Some(Rc::new(Window {
                    cut: Cut::fill(clip, odd, ts),
                    outer: view.windows.take(),
                }));
            }
        }
        let Some(effect) = effect else {
            return view;
        };
        view.opacity *= effect.opacity;
        // What is within others is mixed only with what they hold.
        if view.mix == Mix::Normal {
            view.mix = effect.mix;
        }
        let mask = effect.mask.as_ref().map(|mask| self.places(mask, depth));
        if effect.is_layer() {
            self.layers += 1;
            let one = Layer {
                id: self.layers,
                opacity: effect.opacity,
                mix: effect.mix,
                is_dim: mask
                    .as_ref()
                    .is_some_and(|m| m.as_ref().is_none_or(|m| !m.is_exact)),
            };
            view.layers = view.layers.iter().copied().chain([one]).collect();
        }
        if let Some(Some(places)) = mask {
            view.windows = Some(Rc::new(Window {
                cut: Cut::Mask(places, ts),
                outer: view.windows.take(),
            }));
        }
        view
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
    fn paints(&mut self, area: Area, form: Option<Cut<'p>>, tint: Tint, view: &View<'p>) {
        let area = area.cut(view.seen);
        let all = tint.all();
        let most = all.iter().map(|c| c.1[3]).fold(0.0, f32::max);
        let is_known = !all.is_empty();
        if area.is_empty() || is_known && f64::from(most) * view.opacity <= FAINT {
            return;
        }
        let is_opaque = is_known
            && all.iter().all(|c| c.1[3] >= OPAQUE)
            && view
                .layers
                .iter()
                .all(|l| l.mix == Mix::Normal && l.opacity >= f64::from(OPAQUE) && !l.is_dim);
        if is_known && let Some(colors) = &mut self.colors {
            for (_, color) in all {
                if !colors.contains(&color) {
                    colors.push(color);
                }
            }
            if !is_opaque || colors.len() > COLORS {
                self.colors = None;
            }
        }
        self.painted.push(Ground {
            area,
            form,
            windows: view.windows.clone(),
            tint,
            layers: view.layers.clone(),
            is_opaque,
        });
    }

    /// The colours of a paint that covers something. `None` if it is not known
    /// well and cannot be told from the paper.
    fn tint(&mut self, paint: &Paint, view: &View<'_>) -> Option<Tint> {
        let parts = Parts::of(paint);
        if !self.may(parts.cost()) {
            return Some(Tint::Unknown);
        }
        let tint = Tint::of(paint, &parts);
        let paper = match self.paper {
            Tint::One(color) => Some(color),
            _ => None,
        };
        (!matches!(tint, Tint::Unknown) || self.tells(&parts, view, paper)).then_some(tint)
    }

    /// The cells of a box that are inside of something. `None` if there is too
    /// much to look at.
    fn cells(&mut self, cut: &Cut<'_>, area: Area) -> Option<Cells> {
        if let Cut::Mask(places, ts) = cut {
            return self
                .may(places.all.len())
                .then(|| cells_lit(area, places, *ts));
        }
        let cost = cut.cost();
        if !self.may(cost) {
            return None;
        }
        let Some(outline) = cut.outline() else {
            self.unchecked = true;
            self.left = self.left.saturating_sub(LINES);
            return None;
        };
        // Making an outline takes longer than looking at it.
        let times = if cost > 0 { 8 } else { 1 };
        self.may(1 + times * outline.0.len())
            .then(|| cells_inside(area, outline))
    }

    /// The cells of a box that all that is around something lets through.
    fn cells_within(&mut self, windows: &Windows<'_>, area: Area) -> Option<Cells> {
        let mut cells = EVERY;
        let mut next = windows.as_deref();
        while let Some(window) = next {
            if cells == 0 {
                break;
            }
            cells &= self.cells(&window.cut, area)?;
            next = window.outer.as_deref();
        }
        Some(cells)
    }

    fn shape(&mut self, shape: &'p Shape, ts: Transform, view: &View<'p>) {
        let Some((from, to)) = crate::curve::bounds(&shape.path) else {
            return;
        };
        if let Some(fill) = &shape.fill
            && self.may(1)
            && let Some(tint) = self.tint(fill, view)
        {
            let form =
                (!is_box(&shape.path, ts)).then(|| Cut::fill(&shape.path, shape.even_odd, ts));
            self.paints(Area::of(from, to, ts), form, tint, view);
        }
        // Text may stand on a thick line, such as the head of a table.
        if let Some(stroke) = &shape.stroke
            && stroke.thickness * least_scale(ts) >= SMALLEST
            && self.may(1)
            && let Some(tint) = self.tint(&stroke.paint, view)
        {
            let half = stroke.thickness / 2.0;
            let flat = match &shape.path[..] {
                [PathItem::Move(a), PathItem::Line(b)]
                    if stroke.dash.is_none() && stroke.cap == LineCap::Butt =>
                {
                    let turned = ts.kx.abs().max(ts.ky.abs()) > 1e-9;
                    if turned {
                        None
                    } else if a.y == b.y {
                        Some((0.0, half))
                    } else if a.x == b.x {
                        Some((half, 0.0))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            // Corners and ends reach further than half the thickness.
            let more = half * stroke.miter_limit.clamp(1.5, 100.0);
            let (x, y) = flat.unwrap_or((more, more));
            let area = Area::of(
                Point::new(from.x - x, from.y - y),
                Point::new(to.x + x, to.y + y),
                ts,
            );
            let form = flat.is_none().then(|| Cut::Line {
                path: &shape.path,
                stroke,
                ts,
                made: OnceCell::new(),
            });
            self.paints(area, form, tint, view);
        }
    }

    /// What a mask lets through, if that is not everything.
    fn places(&mut self, mask: &crate::frame::Mask, depth: usize) -> Option<Arc<Places>> {
        let key = (Arc::as_ptr(&mask.frame), mask.alpha);
        if let Some(known) = self.masks.get(&key) {
            return known.clone();
        }
        let mut out = Vec::new();
        self.is_exact = true;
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
        let is_exact = self.is_exact;
        let made = all.map(|()| Arc::new(Places { all: out, is_exact }));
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
            self.is_exact &= match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    group.effect.is_none() && group.clip.as_ref().is_none_or(|c| is_box(c, ts))
                }
                Item::Shape(shape) => {
                    let full = |color: &Color| {
                        let [r, g, b, a] = color.to_rgba();
                        let is_plain = |v: f32| alpha || v < 0.01 || v > 0.99;
                        a > 0.99 && r == g && g == b && is_plain(r)
                    };
                    shape.stroke.is_none()
                        && is_box(&shape.path, ts)
                        && matches!(&shape.fill, Some(Paint::Solid(c)) if full(c))
                }
                Item::Text(_) | Item::Image(_) => false,
                _ => true,
            };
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
                        && is_box(&shape.path, ts)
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

    /// Whether a paint can be told from a ground, or from some ground if that
    /// is not known.
    fn tells(&self, paint: &Parts, view: &View<'_>, ground: Option<Rgba>) -> bool {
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

    fn text(&mut self, run: &TextRun, ts: Transform, view: &View<'p>) {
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
        // If that cannot be told all of it counts as seen.
        let lit = self.cells_within(&view.windows, ink).unwrap_or(EVERY);
        // Whether it changes no colour at all. If it is mixed, something else in
        // the same group may still show it.
        let is_nothing = !paints.iter().any(|p| self.tells(p, view, None));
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
            || f64::from(lit.count_ones()) < FAIR * (COLUMNS * ROWS) as f64
        {
            Why::CutOff
        } else if is_nothing && view.mix == Mix::Normal {
            Why::SeeThrough
        } else if let Some(why) = self.is_lost(&paints, view, ink, lit)
            && !crate::model::is_redacted(&run.text)
        {
            if is_nothing { Why::SeeThrough } else { why }
        } else {
            if let Some(color) = one_color(&run.fill) {
                self.texts.push((ink, color, self.painted.len()));
            }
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
    fn is_lost(
        &mut self,
        paints: &[Parts],
        view: &View<'_>,
        area: Area,
        lit: Cells,
    ) -> Option<Why> {
        // Mostly a text differs from all there is on a page.
        let differs = |c: &Rgba| paints.iter().any(|p| self.tells(p, view, Some(*c)));
        if self
            .colors
            .as_ref()
            .is_some_and(|all| all.iter().all(differs))
        {
            return None;
        }
        let painted = std::mem::take(&mut self.painted);
        let why = self.compared(&painted, paints, view, area, lit);
        self.painted = painted;
        let why = why?;
        // It may stand on its own shadow, if nothing covers that.
        let texts = std::mem::take(&mut self.texts);
        let on_text = self.may(texts.len())
            && texts.iter().any(|(there, color, before)| {
                there.cut(area).size() >= 0.5 * area.size()
                    && paints
                        .iter()
                        .any(|p| self.tells(p, view, Some(over(*color, [1.0; 4]))))
                    && !self.painted[*before..].iter().any(|g| g.area.touches(area))
            });
        self.texts = texts;
        (!on_text).then_some(why)
    }

    /// Whether a piece of a text differs from what is behind it, and whether
    /// something else than the paper is there. The last thing covers all below
    /// it, or the paper is seen.
    fn piece_tells(
        &mut self,
        painted: &[Ground<'_>],
        behind: &[usize],
        paints: &[Parts],
        view: &View<'_>,
    ) -> (bool, bool) {
        let on_paper = behind.last().is_none_or(|i| !painted[*i].is_opaque);
        // The groups something shares with the text, and those only it is in.
        let more = |ground: &Ground<'_>| {
            let pairs = ground.layers.iter().zip(view.layers.iter());
            let shared = pairs.take_while(|(a, b)| a.id == b.id).count();
            (shared, ground.layers[shared..].to_vec())
        };
        let groups: Vec<(usize, Vec<Layer>)> = behind.iter().map(|i| more(&painted[*i])).collect();
        let mut tints: Vec<Vec<(f64, Rgba)>> = Vec::with_capacity(behind.len() + 1);
        for (i, (_, more)) in behind.iter().zip(&groups) {
            let mut all = painted[*i].tint.all();
            if more.iter().any(|l| l.is_dim) {
                all.push((1.0, [0.0; 4]));
            }
            tints.push(all);
        }
        let paper = self.paper.all();
        if on_paper {
            tints.push(paper.clone());
        }
        let ways = tints.iter().try_fold(1, |n: usize, t| {
            n.checked_mul(t.len()).filter(|n| *n <= WAYS)
        });
        let each = tints.len() + paints.iter().map(|p| p.all.len()).sum::<usize>();
        let Some(ways) = ways.filter(|n| self.may(n * each / 8)) else {
            self.unchecked = true;
            return (true, false);
        };
        if ways == 0 {
            // A paper that is a picture.
            return (true, false);
        }
        let own = view.layers.len();
        let mut grounds = vec![[0.0; 4]; own + 1];
        let (mut seen, mut on_ground) = (0.0, false);
        for way in 0..ways {
            let (mut rest, mut part) = (way, 1.0);
            grounds.fill([0.0; 4]);
            // From the lowest to the topmost.
            for (i, tint) in tints.iter().enumerate().rev() {
                let (share, [r, g, b, mut a]) = tint[rest % tint.len()];
                rest /= tint.len();
                part *= share;
                let Some((shared, more)) = groups.get(i) else {
                    grounds[0] = [r, g, b, a];
                    continue;
                };
                a *= more.iter().map(|l| l.opacity as f32).product::<f32>();
                let mode = mode_of(more.first().map_or(Mix::Normal, |l| l.mix));
                grounds[*shared] = composite(mode, multiplied([r, g, b, a]), grounds[*shared]);
            }
            let shown = |text: Rgba| {
                let mut now = composite(mode_of(Mix::Normal), multiplied(text), grounds[own]);
                for (layer, ground) in view.layers.iter().zip(&grounds).rev() {
                    let one = now.map(|v| v * layer.opacity as f32);
                    now = composite(mode_of(layer.mix), one, *ground);
                }
                now
            };
            let without = shown([0.0; 4]);
            let tells = |color: Color| {
                let with = shown(color.to_rgba());
                with.iter().zip(without).any(|(a, b)| (a - b).abs() > APART)
            };
            if paints.iter().any(|p| p.share(tells) >= PAINTED) {
                seen += part;
            }
            on_ground |= !paper.is_empty()
                && !paper
                    .iter()
                    .any(|(_, c)| c.iter().zip(without).all(|(a, b)| (a - b).abs() <= APART));
        }
        (seen >= PAINTED, on_ground)
    }

    fn compared(
        &mut self,
        painted: &[Ground<'_>],
        paints: &[Parts],
        view: &View<'_>,
        area: Area,
        lit: Cells,
    ) -> Option<Why> {
        // What is still to be covered, and what shines through on the way.
        let mut rest: Vec<Piece> = split(area, area, lit)
            .0
            .into_iter()
            .map(|a| (a, Vec::new()))
            .collect();
        let enough = FAIR * rest.iter().map(|p| p.0.size()).sum::<f64>();
        let (mut seen, mut on_ground) = (0.0, false);
        // What was painted last lies on top.
        for (i, ground) in painted.iter().enumerate().rev() {
            if !self.may(1) {
                return None;
            }
            if !ground.area.touches(area) {
                continue;
            }
            let mut cells = self.cells_within(&ground.windows, area)?;
            if cells != 0
                && let Some(form) = &ground.form
            {
                cells &= self.cells(form, area)?;
            }
            if cells == 0 {
                continue;
            }
            if !self.may(4 * rest.len()) {
                return None;
            }
            let mut next: Vec<Piece> = Vec::with_capacity(rest.len() + 4);
            // Pieces with the same things above them look the same.
            let mut known: Option<(Vec<usize>, bool)> = None;
            for (piece, mut behind) in rest {
                let covered = piece.cut(ground.area);
                if covered.is_empty() {
                    next.push((piece, behind));
                    continue;
                }
                let (inside, outside) = if cells == EVERY {
                    (vec![covered], Vec::new())
                } else {
                    split(area, covered, cells)
                };
                if inside.is_empty() {
                    next.push((piece, behind));
                    continue;
                }
                next.extend(
                    piece
                        .without(ground.area)
                        .chain(outside)
                        .map(|a| (a, behind.clone())),
                );
                let size: f64 = inside.iter().map(|a| a.size()).sum();
                if matches!(ground.tint, Tint::Unknown) {
                    seen += size;
                    continue;
                }
                if behind.len() >= LAYERS {
                    self.unchecked = true;
                    return None;
                }
                behind.push(i);
                if !ground.is_opaque {
                    next.extend(inside.into_iter().map(|a| (a, behind.clone())));
                    continue;
                }
                let tells = match &known {
                    Some((same, tells)) if *same == behind => *tells,
                    _ => {
                        let (tells, other) = self.piece_tells(painted, &behind, paints, view);
                        on_ground |= other && !tells;
                        known = Some((behind, tells));
                        tells
                    }
                };
                if tells {
                    seen += size;
                }
            }
            rest = next;
            if seen >= enough {
                return None;
            }
            if rest.is_empty() {
                break;
            }
            if rest.len() > PIECES {
                self.unchecked = true;
                return None;
            }
        }
        let mut known: Option<(Vec<usize>, bool)> = None;
        for (piece, behind) in rest {
            let tells = match &known {
                Some((same, tells)) if *same == behind => *tells,
                _ => {
                    let (tells, other) = self.piece_tells(painted, &behind, paints, view);
                    on_ground |= other && !tells;
                    known = Some((behind, tells));
                    tells
                }
            };
            if tells {
                seen += piece.size();
            }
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
        is_box(path, ts)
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
