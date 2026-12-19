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

use crate::export::draw::{Brush, Canvas, Clock, brush_of};
use crate::export::raster::{colors_in, composite, mode_of, stroke_outline};
use crate::frame::{Effect, Frame, Group, Item, Mix, Page, PathItem, Shape, TextRun};
use crate::geom::{Color, LineCap, Point, Size, Stroke, Transform};
use crate::paint::{Paint, Pattern, PatternKind, PlacedKind, Tile};

/// Text below this size, in points, is not read by anybody.
const SMALLEST: f64 = 1.0;
/// Lines that are thinner are not seen.
const THIN: f64 = 0.02;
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
/// The same for one column of a text whose colour changes on the way.
const STRIPED: f64 = 0.4;
/// How long a part of a text is that counts on its own, in font sizes, and how
/// many letters a text has at least that is looked at for such parts.
const STRETCH: f64 = 4.0;
const LETTERS: usize = 8;
/// How thick an outline around letters is at least that makes them seen, on
/// average over its dashes and gaps.
const OUTLINED: f64 = 0.05;
/// The most outlines one place in a mask is cut off at.
const FORMS: usize = 8;
/// At how many places a gradient is looked at.
const SAMPLES: u8 = 20;
/// The most outlines that lie around a ground and are all looked at.
const WINDOWS: usize = 4;
/// How much of a place thin lines fill at least to count as a ground.
const DENSE: f64 = 0.4;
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

/// Where all of some outlines overlap.
type Overlap = Vec<Arc<Outline>>;

/// A place where a mask lets something through, in its own coordinates.
#[derive(Clone)]
struct Place {
    area: Area,
    /// The outlines it is within, if it is no plain box.
    within: Overlap,
    /// What was covered again.
    without: Vec<Overlap>,
    light: Level,
}

/// How much a mask lets through: one value, and a gradient if it is one.
#[derive(Clone)]
struct Level {
    most: f32,
    /// In the coordinates of the mask. Whether how opaque it is counts, not how
    /// bright.
    brush: Option<(Arc<Brush>, bool)>,
}

/// Where a mask lets something through.
struct Places {
    all: Vec<Place>,
    /// Whether it lets everything through there, and nothing elsewhere.
    is_exact: bool,
}

/// The way from the page to a text, so that the line it stands on is level,
/// however it is turned.
#[derive(Clone, Copy)]
struct Own {
    back: Transform,
    /// Whether boxes on the page stay boxes.
    is_straight: bool,
}

impl Own {
    fn new(ts: Transform) -> Option<Self> {
        let back = ts.invert()?;
        let Transform { sx, kx, ky, sy, .. } = back;
        let most = [sx, kx, ky, sy]
            .into_iter()
            .fold(0.0, |m: f64, v| m.max(v.abs()));
        let none = |a: f64, b: f64| a.abs().max(b.abs()) <= 1e-9 * most;
        Some(Self {
            back,
            is_straight: none(kx, ky) || none(sx, sy),
        })
    }

    /// The box around a box of the page.
    fn of(self, area: Area) -> Area {
        Area::of(area.from, area.to, self.back)
    }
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

/// Columns of the box of a text, one bit for each, and what it is painted with
/// there.
type Stripe = (u32, Vec<Parts>);
const ALL_COLUMNS: u32 = (1 << COLUMNS) - 1;

/// How much of each cell is covered, from 0 to 1.
type Shares = [f64; COLUMNS * ROWS];

/// The cells of which at least half is covered.
fn half(shares: &Shares) -> Cells {
    // What ends in the middle of a cell covers it.
    let all = shares.iter().enumerate();
    all.filter(|(_, share)| **share >= 0.5 * (1.0 - 1e-9))
        .fold(0, |cells, (i, _)| cells | 1 << i)
}

/// How much each row of a text counts. Few letters are as high as the topmost,
/// and nobody can read them by that.
const WEIGHTS: [f64; ROWS] = [0.4, 1.2, 1.2, 1.2];

/// Where the edge of a cell is, counted from the left or from the top.
fn edge(from: f64, to: f64, i: usize, n: usize) -> f64 {
    from + (to - from) * i as f64 / n as f64
}

impl Area {
    /// The size of a part of it, where each row counts as much as it says.
    fn weight(self, part: Self) -> f64 {
        let rows = (0..ROWS).zip(WEIGHTS);
        rows.map(|(row, weight)| weight * self.cells(row, 0, COLUMNS).cut(part).size())
            .sum()
    }

    /// The way from it to a grid whose cells are one wide and high.
    fn grid(self) -> Transform {
        let Self { from, to } = self;
        let wide = COLUMNS as f64 / (to.x - from.x).max(1e-9);
        let high = ROWS as f64 / (to.y - from.y).max(1e-9);
        Transform::scale(wide, high).pre_concat(Transform::translate(-from.x, -from.y))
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

/// How much of each cell something covers.
struct Covered {
    area: Area,
    all: [f64; COLUMNS * ROWS],
}

impl Covered {
    fn new(area: Area) -> Self {
        Self {
            area,
            all: [0.0; COLUMNS * ROWS],
        }
    }

    /// Adds a part of one row from one place to another.
    fn add(&mut self, row: usize, x0: f64, x1: f64, high: f64) {
        let Area { from, to } = self.area;
        let (x0, x1) = (x0.max(from.x), x1.min(to.x));
        if x1 <= x0 {
            return;
        }
        let wide = (to.x - from.x) / COLUMNS as f64;
        let first = ((x0 - from.x) / wide) as usize;
        for column in first.min(COLUMNS - 1)..COLUMNS {
            let left = from.x + wide * column as f64;
            if left >= x1 {
                break;
            }
            let part = (left + wide).min(x1) - left.max(x0);
            self.all[row * COLUMNS + column] += part.max(0.0) * high;
        }
    }

    fn shares(&self) -> Shares {
        let each = self.area.size() / (COLUMNS * ROWS) as f64;
        self.all.map(|size| (size / each).min(1.0))
    }
}

/// How much of each cell is inside an outline that lies on the page or is
/// brought there. `None` if that takes longer than what is `left`.
fn cells_inside(
    area: Area,
    (lines, even_odd): &Outline,
    ts: Transform,
    left: &mut usize,
) -> Option<Shares> {
    let mut pay = |cost: usize| {
        let rest = left.checked_sub(cost);
        *left = rest.unwrap_or(0);
        rest.is_some()
    };
    if !pay(1 + lines.len()) {
        return None;
    }
    let Area { from, to } = area;
    // From top to bottom, with the way they go.
    let mut edges: Vec<(Point, Point, i32)> = lines
        .iter()
        .filter_map(|(a, b)| {
            let (a, b) = (ts.apply(*a), ts.apply(*b));
            let one = if a.y < b.y { (a, b, 1) } else { (b, a, -1) };
            let is_near = one.0.y < to.y && one.1.y > from.y && a.x.min(b.x) < to.x;
            (is_near && a.y != b.y).then_some(one)
        })
        .collect();
    edges.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
    // Between these heights no line begins or ends, so that what is between two
    // lines is as wide on average as in the middle. Three in each row are for
    // lines that cross each other.
    let mut heights: Vec<f64> = edges
        .iter()
        .flat_map(|e| [e.0.y, e.1.y])
        .filter(|y| *y > from.y && *y < to.y)
        .chain((0..=3 * ROWS).map(|i| edge(from.y, to.y, i, 3 * ROWS)))
        .collect();
    heights.sort_by(f64::total_cmp);
    if !pay(8 * edges.len()) {
        return None;
    }
    let least = 1e-9 * (to.y - from.y);
    let mut covered = Covered::new(area);
    let mut next = edges.iter().peekable();
    let mut here: Vec<&(Point, Point, i32)> = Vec::new();
    let mut crossed: Vec<(f64, i32)> = Vec::new();
    let mut top = from.y;
    for bottom in heights {
        if bottom - top <= least {
            continue;
        }
        let (high, y) = (bottom - top, (top + bottom) / 2.0);
        top = bottom;
        while let Some(one) = next.next_if(|e| e.0.y <= y) {
            here.push(one);
        }
        here.retain(|e| e.1.y > y);
        if !pay(1 + here.len()) {
            return None;
        }
        crossed.clear();
        crossed.extend(here.iter().map(|(a, b, turn)| {
            let x = a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x);
            (x, *turn)
        }));
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let row = ((y - from.y) / (to.y - from.y) * ROWS as f64) as usize;
        let mut turns = 0;
        for (i, (x, turn)) in crossed.iter().enumerate() {
            turns += turn;
            let is_in = if *even_odd {
                turns % 2 != 0
            } else {
                turns != 0
            };
            if is_in {
                // Lines to the right of the box were left out.
                let end = crossed.get(i + 1).map_or(to.x, |c| c.0);
                covered.add(row.min(ROWS - 1), *x, end, high);
            }
        }
    }
    Some(covered.shares())
}

/// The cells of which at least half is in a box that is brought to the text.
fn cells_boxed(area: Area, there: Area, ts: Transform, is_straight: bool) -> Cells {
    if !is_straight {
        let Area { from, to } = there;
        let corners = [from, Point::new(to.x, from.y), to, Point::new(from.x, to.y)];
        let lines = (0..4).map(|i| (corners[i], corners[(i + 1) % 4])).collect();
        return cells_inside(area, &(lines, false), ts, &mut 1000).map_or(EVERY, |s| half(&s));
    }
    let there = Area::of(there.from, there.to, ts);
    if there.holds(area) {
        return EVERY;
    }
    let mut covered = Covered::new(area);
    for row in 0..ROWS {
        let one = area.cells(row, 0, COLUMNS).cut(there);
        covered.add(row, one.from.x, one.to.x, (one.to.y - one.from.y).max(0.0));
    }
    half(&covered.shares())
}

/// The parts of a text that are seen, column by column.
struct Shown {
    area: Area,
    all: [f64; COLUMNS],
}

impl Shown {
    fn new(area: Area) -> Self {
        Self {
            area,
            all: [0.0; COLUMNS],
        }
    }

    fn add(&mut self, part: Area) {
        for (i, size) in self.all.iter_mut().enumerate() {
            let column = Area {
                from: Point::new(
                    edge(self.area.from.x, self.area.to.x, i, COLUMNS),
                    part.from.y,
                ),
                to: Point::new(
                    edge(self.area.from.x, self.area.to.x, i + 1, COLUMNS),
                    part.to.y,
                ),
            };
            *size += self.area.weight(column.cut(part));
        }
    }

    /// How long the longest part is that is not seen. `all` is the whole text.
    fn longest_gap(&self, all: Area) -> f64 {
        let wide = (self.area.to.x - self.area.from.x) / COLUMNS as f64;
        let enough = FAIR * self.area.size() / COLUMNS as f64;
        let mut gap = self.area.from.x - all.from.x;
        let mut longest = 0.0_f64;
        for size in self.all {
            if size >= enough {
                longest = longest.max(gap);
                gap = 0.0;
            } else {
                gap += wide;
            }
        }
        longest.max(gap + all.to.x - self.area.to.x)
    }

    /// Adds what of a part is in some columns, and gives how much that is.
    fn add_in(&mut self, part: Area, columns: u32) -> f64 {
        let area = self.area;
        let mut size = 0.0;
        let mut one = |part: Area| {
            self.add(part);
            size += area.weight(part);
        };
        if columns == ALL_COLUMNS {
            one(part);
            return size;
        }
        let (mut first, mut left) = (0, columns);
        while left != 0 {
            let skip = left.trailing_zeros();
            let run = (left >> skip).trailing_ones();
            (first, left) = (first + skip as usize, left >> skip >> run);
            let end = first + run as usize;
            let x = |i| edge(area.from.x, area.to.x, i, COLUMNS);
            one(Area {
                from: Point::new(part.from.x.max(x(first)), part.from.y),
                to: Point::new(part.to.x.min(x(end)), part.to.y),
            });
            first = end;
        }
        size
    }
}

/// Adds what something covers to what others of its colour do. Gives the cells
/// that they fill together, which are counted anew from there on.
fn fill_up(small: &mut Vec<(Rgba, Shares)>, color: Rgba, shares: &Shares) -> Cells {
    if half(shares) == EVERY || shares.iter().all(|s| *s < 0.01) {
        return 0;
    }
    let at = small.iter().position(|(c, _)| alike(*c, color));
    let at = at.unwrap_or_else(|| {
        // Others than these colours are rather a picture than a ground.
        small.truncate(COLORS);
        small.push((color, [0.0; COLUMNS * ROWS]));
        small.len() - 1
    });
    let all = &mut small[at].1;
    for (known, share) in all.iter_mut().zip(shares) {
        // They may lie on each other in part.
        *known += share * (1.0 - *known);
    }
    let filled = half(all);
    for (i, known) in all.iter_mut().enumerate() {
        if filled & (1 << i) != 0 {
            *known = 0.0;
        }
    }
    filled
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

/// What is around a part of a mask.
#[derive(Clone)]
struct Light {
    seen: Area,
    within: Overlap,
    /// Whether what is painted there covers what lies below it.
    is_full: bool,
    /// Whether the mask goes by how opaque something is, not by how bright.
    alpha: bool,
    /// How opaque the groups around it are together.
    opacity: f32,
}

/// How much a mask lets through where it has a colour that is multiplied by its
/// opacity.
fn level([r, g, b, a]: Rgba, alpha: bool) -> f32 {
    if alpha {
        a
    } else {
        0.3 * r + 0.59 * g + 0.11 * b
    }
}

impl Light {
    /// What is let through where a paint is, and how much it hides of what is
    /// below. `None` if the paint changes nothing.
    fn of(&self, paint: &Paint, canvas: &Canvas) -> Option<(Level, f32)> {
        let parts = Parts::of(paint);
        let most = parts
            .all
            .iter()
            .map(|(_, color)| color.map_or(1.0, |c| level(multiplied(c.to_rgba()), self.alpha)));
        let most = self.opacity * most.fold(0.0, f32::max);
        let opaque = parts.all.iter().map(|(_, c)| c.map_or(0.0, |c| c.alpha()));
        let is_whole = parts.all.iter().map(|p| p.0).sum::<f64>() > 0.99;
        let covers = if self.is_full && !self.alpha && is_whole {
            opaque.fold(1.0, f32::min)
        } else {
            0.0
        };
        let is_gradient = match paint {
            Paint::Gradient(..) => true,
            Paint::Placed(p) => !matches!(p.kind, PlacedKind::Tile(_)),
            _ => false,
        };
        let brush = is_gradient.then(|| {
            let brush = brush_of(paint, canvas).under(canvas.to_page);
            (Arc::new(brush), self.alpha)
        });
        let light = Level { most, brush };
        (covers > 0.0 || f64::from(most) > FAINT).then_some((light, covers))
    }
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

/// Text that is seen on a page.
struct Seen<'p> {
    run: &'p TextRun,
    ts: Transform,
    color: Rgba,
    /// How much was painted before it.
    before: usize,
}

/// A text that is compared with what is behind it.
#[derive(Clone, Copy)]
struct Asked<'a, 'p> {
    run: &'p TextRun,
    paints: &'a [Parts],
    /// The same for its columns, as a gradient may change on the way.
    stripes: &'a [Stripe],
    view: &'a View<'p>,
    own: Own,
    /// The box of it on the page.
    on_page: Area,
    /// All of it, and what is looked at, as it stands on its line.
    all: Area,
    area: Area,
    /// The cells of it that nothing cuts off.
    lit: Cells,
    /// How long a part is that counts on its own.
    long: f64,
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
    /// Text that is seen on this page.
    texts: Vec<Seen<'p>>,
    /// The colours of the paper and of what was painted on it. `None` if there
    /// are too many, or something that lets others shine through.
    colors: Option<Vec<Rgba>>,
    /// What each mask lets through. `None` stands for everything.
    masks: HashMap<(*const Frame, bool), Option<Arc<Places>>>,
    /// Whether the mask that is looked at lets through all or nothing.
    is_exact: bool,
    /// How many groups there were that are drawn on their own.
    layers: usize,
    /// The last thin line and its colour.
    thin: Option<(Area, Rgba)>,
    /// The size of the page.
    size: Size,
    left: usize,
    /// How many more things in drawings are looked at.
    drawn: usize,
    /// Whether there was too much to look at all of it.
    unchecked: bool,
    /// What was found: the reason, the page, the first words, and whether it is
    /// only a part of them.
    found: Vec<(Why, usize, String, bool)>,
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
        thin: None,
        size: Size::ZERO,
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
        (search.size, search.thin) = (size, None);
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
        for (_, page, words, is_part) in search.found.iter().filter(|(w, ..)| *w == why) {
            let what = if *is_part { "a part of the" } else { "the" };
            notes.push(format!(
                "{what} text \"{words}\" on page {page} {} and will not be seen, but it is in the file",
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

/// The box that most of the ink of a text is in. A ground that is cut close
/// around the letters fills it.
fn ink_area(run: &TextRun) -> Area {
    Area {
        from: Point::new(0.0, -0.7 * run.size),
        to: Point::new(run.width().max(0.01), 0.0),
    }
}

/// The box around a text.
fn text_area(run: &TextRun) -> Area {
    // Letters reach about this far above and below their line.
    Area {
        from: Point::new(0.0, -0.8 * run.size),
        to: Point::new(run.width().max(0.01), 0.25 * run.size),
    }
}

/// How long the outline of a letter is about, in font sizes.
const AROUND: f64 = 2.5;

/// Which part of a line its dashes draw if it is so long.
fn drawn_share(stroke: &Stroke, long: f64) -> f64 {
    let Some((all, phase)) = &stroke.dash else {
        return 1.0;
    };
    let whole: f64 = all.iter().sum::<f64>() * if all.len() % 2 == 0 { 1.0 } else { 2.0 };
    if whole.is_finite() && whole > 0.0 && 4.0 * whole > long {
        // Each line begins at the same place of the dashes.
        let mut at = -phase.rem_euclid(whole);
        let mut drawn = 0.0;
        for (i, part) in all.iter().cycle().enumerate().take(1000) {
            if at >= long {
                break;
            }
            if i % 2 == 0 {
                drawn += ((at + part).min(long) - at.max(0.0)).max(0.0);
            }
            at += part;
        }
        let ends = if drawn > 0.0 && stroke.cap != LineCap::Butt {
            stroke.thickness
        } else {
            0.0
        };
        return ((drawn + ends) / long).clamp(0.0, 1.0);
    }
    // Ends that stick out make dashes longer.
    let more = match stroke.cap {
        LineCap::Butt => 0.0,
        _ => stroke.thickness,
    };
    // With an odd number, dashes and gaps change places each time.
    let twice = all.iter().chain(all).enumerate();
    let (mut drawn, mut long) = (0.0, 0.0);
    for (i, part) in twice {
        long += part;
        if i % 2 == 0 {
            drawn += part + more;
        }
    }
    if long > 0.0 {
        (drawn / long).clamp(0.0, 1.0)
    } else {
        1.0
    }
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

    /// How much of each cell of a text is inside of something that is no mask.
    /// `None` if there is too much to look at.
    fn shares(&mut self, cut: &Cut<'_>, area: Area, own: Own) -> Option<Shares> {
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
        if cost > 0 && !self.may(8 * outline.0.len()) {
            return None;
        }
        self.inside(area, outline, own.back)
    }

    fn inside(&mut self, area: Area, outline: &Outline, ts: Transform) -> Option<Shares> {
        let cells = cells_inside(area, outline, ts, &mut self.left);
        self.unchecked |= cells.is_none();
        cells
    }

    /// The cells that a mask lets something through in, and how much.
    fn cells_lit(&mut self, area: Area, places: &Places, ts: Transform) -> Option<(Cells, f32)> {
        if !self.may(places.all.len()) {
            return None;
        }
        let is_straight = Own::new(ts).is_some_and(|o| o.is_straight);
        let mut levels = [0.0_f32; COLUMNS * ROWS];
        for place in &places.all {
            let Area { from, to } = place.area;
            if !Area::of(from, to, ts).touches(area) {
                continue;
            }
            let mut lit = cells_boxed(area, place.area, ts, is_straight);
            for outline in &place.within {
                lit &= half(&self.inside(area, outline, ts)?);
            }
            for overlap in &place.without {
                let mut dark = EVERY;
                for outline in overlap {
                    dark &= half(&self.inside(area, outline, ts)?);
                }
                lit &= !dark;
            }
            let each = match &place.light.brush {
                Some((brush, alpha)) if lit != 0 && self.may(COLUMNS * ROWS) => {
                    let colors = colors_in(brush, area.grid().pre_concat(ts), COLUMNS, ROWS);
                    colors.map(|all| (all, *alpha))
                }
                _ => None,
            };
            for (i, known) in levels.iter_mut().enumerate() {
                if lit & (1 << i) != 0 {
                    let one = each.as_ref().map_or(place.light.most, |(all, alpha)| {
                        level(all[i], *alpha).min(place.light.most)
                    });
                    *known = known.max(one);
                }
            }
        }
        let cells = levels.iter().enumerate();
        let cells = cells.filter(|(_, l)| f64::from(**l) > FAINT);
        let cells = cells.fold(0, |cells, (i, _)| cells | 1 << i);
        // What a fair part of them gets.
        levels.sort_by(|a, b| b.total_cmp(a));
        let fair = (FAIR * f64::from(Cells::count_ones(cells))) as usize;
        Some((cells, levels[fair]))
    }

    /// The cells of a text that all that is around something lets through, and
    /// how much of it masks let through there, but for those in `shared`, which
    /// are around the text as well.
    fn cells_within(
        &mut self,
        windows: &Windows<'_>,
        shared: &Windows<'_>,
        area: Area,
        own: Own,
    ) -> Option<(Cells, f32)> {
        let (mut cells, mut light) = (EVERY, 1.0);
        let mut next = windows.as_deref();
        while let Some(window) = next {
            if cells == 0 {
                break;
            }
            if let Cut::Mask(places, ts) = &window.cut {
                let (lit, one) = self.cells_lit(area, places, own.back.pre_concat(*ts))?;
                cells &= lit;
                let mut also = std::iter::successors(shared.as_deref(), |w| w.outer.as_deref());
                if !also.any(|w| std::ptr::addr_eq(w, window)) {
                    light *= one;
                }
            } else {
                cells &= half(&self.shares(&window.cut, area, own)?);
            }
            next = window.outer.as_deref();
        }
        Some((cells, light))
    }

    /// Whether a thin line is one of many next to each other, such that they
    /// fill what they are in.
    fn is_dense(&mut self, shape: &Shape, stroke: &Stroke, area: Area, tint: &Tint) -> bool {
        let Tint::One(color) = tint else {
            return true;
        };
        let size = area.size();
        if shape.path.len() > 3 && self.may(shape.path.len()) {
            let Some(all) = lines(&shape.path, Transform::IDENTITY) else {
                return true;
            };
            let long: f64 = all.iter().map(|(a, b)| (a.x - b.x).hypot(a.y - b.y)).sum();
            let Some((a, b)) = crate::curve::bounds(&shape.path) else {
                return false;
            };
            let wide = stroke.thickness;
            return long * wide >= DENSE * (b.x - a.x + wide) * (b.y - a.y + wide);
        }
        let least = |a: Area| (a.to.x - a.from.x).min(a.to.y - a.from.y);
        let last = self.thin.replace((area, *color));
        last.is_some_and(|(last, other)| {
            let both = Area {
                from: Point::new(area.from.x.min(last.from.x), area.from.y.min(last.from.y)),
                to: Point::new(area.to.x.max(last.to.x), area.to.y.max(last.to.y)),
            };
            alike(other, *color)
                && least(both) >= 1.5 * least(area).max(least(last))
                && size + last.size() >= DENSE * both.size()
        })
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
            && stroke.thickness * least_scale(ts) >= THIN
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
            // One thin line alone changes little: a table has many of them.
            if stroke.thickness * least_scale(ts) < SMALLEST
                && !self.is_dense(shape, stroke, area, &tint)
            {
                return;
            }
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
        let light = Light {
            seen: Area::ALL,
            within: Vec::new(),
            is_full: true,
            alpha: mask.alpha,
            opacity: 1.0,
        };
        let all = self.lit(&mask.frame, Transform::IDENTITY, &light, &mut out, depth);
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
        light: &Light,
        out: &mut Vec<Place>,
        depth: usize,
    ) -> Option<()> {
        if depth > DEPTH || self.drawn < mask.items.len() {
            return None;
        }
        self.drawn -= mask.items.len();
        let alpha = light.alpha;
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
                    let mut light = light.clone();
                    if let Some(clip) = &group.clip {
                        match crate::curve::bounds(clip) {
                            Some((from, to)) => {
                                light.seen = light.seen.cut(Area::of(from, to, ts));
                            }
                            None => continue,
                        }
                        if !is_box(clip, ts) {
                            let odd = group.effect.as_ref().is_some_and(|e| e.even_odd);
                            let outline = self.outline(clip, odd, ts)?;
                            light.within.push(outline);
                        }
                    }
                    if let Some(effect) = &group.effect {
                        if effect.opacity <= 0.01 {
                            continue;
                        }
                        light.is_full &= !effect.is_layer();
                        light.opacity *= effect.opacity as f32;
                        // A mask for a mask is too much to tell, unless it
                        // lets everything through.
                        if let Some(inner) = &effect.mask {
                            let is_exact = self.is_exact;
                            let places = self.places(inner, depth + 1);
                            self.is_exact = is_exact;
                            if places.is_some() {
                                return None;
                            }
                        }
                    }
                    if !light.seen.is_empty() {
                        self.lit(&group.frame, ts, &light, out, depth + 1)?;
                    }
                }
                // Letters leave most of their box free: they show a picture
                // behind them, but no other text.
                Item::Text(_) => {}
                Item::Shape(shape) => {
                    let Some((from, to)) = crate::curve::bounds(&shape.path) else {
                        continue;
                    };
                    let page = self.size;
                    let canvas = |around: f64| Canvas {
                        to_page: ts,
                        page,
                        origin: Point::ZERO,
                        own: Canvas::of_path(&shape.path, around),
                    };
                    if let Some(fill) = &shape.fill
                        && let Some(is) = light.of(fill, &canvas(0.0))
                    {
                        let mut within = light.within.clone();
                        if !is_box(&shape.path, ts) {
                            within.push(self.outline(&shape.path, shape.even_odd, ts)?);
                        }
                        let area = Area::of(from, to, ts).cut(light.seen);
                        self.place(area, within, is, out)?;
                    }
                    if let Some(stroke) = &shape.stroke
                        && let Some(is) = light.of(&stroke.paint, &canvas(stroke.thickness / 2.0))
                        && stroke.thickness > 0.0
                    {
                        if !self.may(64 * shape.path.len()) {
                            return None;
                        }
                        let clock = Clock { until: None };
                        let path =
                            stroke_outline(&shape.path, Transform::IDENTITY, stroke, clock).ok()?;
                        let Some((from, to)) = crate::curve::bounds(&path) else {
                            continue;
                        };
                        let mut within = light.within.clone();
                        within.push(self.outline(&path, false, ts)?);
                        let area = Area::of(from, to, ts).cut(light.seen);
                        self.place(area, within, is, out)?;
                    }
                }
                Item::Image(image) => {
                    let Size { w, h } = image.size;
                    let area = Area::of(Point::ZERO, Point::new(w, h), ts).cut(light.seen);
                    let is = Level {
                        most: light.opacity,
                        brush: None,
                    };
                    self.place(area, light.within.clone(), (is, 0.0), out)?;
                }
                _ => {}
            }
        }
        Some(())
    }

    /// An outline in a mask. `None` if there are too many of them.
    fn outline(&mut self, path: &[PathItem], odd: bool, ts: Transform) -> Option<Arc<Outline>> {
        let lines = lines(path, ts)?;
        // They are kept, so they also take space.
        self.may(16 * (1 + lines.len()))
            .then(|| Arc::new((lines, odd)))
    }

    /// Adds a place to those where a mask lets something through, or takes it
    /// away from them if it covers what is below.
    fn place(
        &mut self,
        area: Area,
        within: Overlap,
        (light, covers): (Level, f32),
        out: &mut Vec<Place>,
    ) -> Option<()> {
        if area.is_empty() {
            return Some(());
        }
        if out.len() >= PLACES || within.len() > FORMS {
            return None;
        }
        let is_bright = f64::from(light.most) > FAINT;
        // What lets through as much as anything can needs no look below.
        if covers >= OPAQUE && (light.brush.is_some() || light.most < OPAQUE) && !out.is_empty() {
            if !self.may(4 * out.len()) {
                return None;
            }
            // What was let through before is covered again.
            let mut next = Vec::with_capacity(out.len());
            for mut place in out.drain(..) {
                let covered = place.area.cut(area);
                if covered.is_empty() {
                    next.push(place);
                    continue;
                }
                next.extend(place.area.without(area).map(|area| Place {
                    area,
                    ..place.clone()
                }));
                if !within.is_empty() {
                    if place.without.len() >= FORMS {
                        return None;
                    }
                    place.area = covered;
                    place.without.push(within.clone());
                    next.push(place);
                }
            }
            *out = next;
        }
        if covers > 0.0 && covers < OPAQUE && within.is_empty() && self.may(out.len()) {
            for place in out.iter_mut().filter(|p| area.holds(p.area)) {
                place.light.most *= 1.0 - covers;
            }
        }
        if is_bright {
            out.push(Place {
                area,
                within,
                without: Vec::new(),
                light,
            });
        }
        Some(())
    }

    /// Whether a paint can be told from a ground, or from some ground if that
    /// is not known.
    fn tells(&self, paint: &Parts, view: &View<'_>, ground: Option<Rgba>) -> bool {
        self.share_told(paint, view, ground) >= PAINTED
    }

    /// How much of a paint can be told from it.
    fn share_told(&self, paint: &Parts, view: &View<'_>, ground: Option<Rgba>) -> f64 {
        let on = |color: Rgba, ground: Rgba| {
            let now = composite(mode_of(view.mix), multiplied(color), ground);
            now.iter().zip(ground).any(|(a, b)| (a - b).abs() > APART)
        };
        paint.share(|color| {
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
        })
    }

    fn text(&mut self, run: &'p TextRun, ts: Transform, view: &View<'p>) {
        if run.text.chars().all(char::is_whitespace) {
            return;
        }
        let whole = text_area(run);
        let on_page = Area::of(whole.from, whole.to, ts);
        let scale = least_scale(ts);
        let stroke = run.stroke.as_ref();
        let stroke = stroke.filter(|s| {
            let drawn = drawn_share(s, AROUND * run.size);
            s.thickness * scale * drawn >= OUTLINED
        });
        let paints: Vec<Parts> = std::iter::once(&run.fill)
            .chain(stroke.map(|s| &s.paint))
            .map(|paint| Parts::on(paint, run, ts, self.size, None))
            .collect();
        if !self.may(paints.iter().map(Parts::cost).sum()) {
            return;
        }
        let own = Own::new(ts).filter(|_| run.size * scale >= SMALLEST);
        let found = if !on_page.touches(view.page) {
            Some((Why::Outside, false))
        } else if !on_page.touches(view.seen) {
            Some((Why::CutOff, false))
        } else if let Some(own) = own {
            self.hidden(run, ts, view, &paints, own, on_page)
        } else {
            Some((Why::Small, false))
        };
        let Some((why, is_part)) = found else {
            if let Some(color) = one_color(&run.fill) {
                self.texts.push(Seen {
                    run,
                    ts,
                    color,
                    before: self.painted.len(),
                });
            }
            return;
        };
        self.counts[why as usize] += 1;
        if self.counts[why as usize] <= NOTES {
            let mut words: String = run.text.trim().chars().take(40).collect();
            if words.len() < run.text.trim().len() {
                words.push('…');
            }
            self.found.push((why, self.page, words, is_part));
        }
    }

    /// Why a text is not seen that is partly in the box it can be seen in, and
    /// whether that is so only for a part of it.
    fn hidden(
        &mut self,
        run: &'p TextRun,
        ts: Transform,
        view: &View<'p>,
        paints: &[Parts],
        own: Own,
        on_page: Area,
    ) -> Option<(Why, bool)> {
        let (whole, ink) = (text_area(run), ink_area(run));
        // The share of it that is in a box of the page.
        let share = |there: Area| {
            if own.is_straight {
                own.of(there).cut(whole).size() / whole.size()
            } else {
                let cells = cells_boxed(whole, there, own.back, false);
                f64::from(cells.count_ones()) / (COLUMNS * ROWS) as f64
            }
        };
        let (page, seen) = (share(view.page), share(view.seen));
        if page < FAIR {
            return Some((Why::Outside, false));
        }
        if seen < FAIR * page {
            return Some((Why::CutOff, false));
        }
        let area = if own.is_straight {
            let there = own.of(view.seen);
            let cut = ink.cut(there);
            if cut.is_empty() {
                whole.cut(there)
            } else {
                cut
            }
        } else {
            ink
        };
        // If that cannot be told all of it counts as seen.
        let (mut lit, light) = self
            .cells_within(&view.windows, &None, area, own)
            .unwrap_or((EVERY, 1.0));
        // What a mask lets through only a little is as good as see-through.
        let mut dimmed = None;
        if light < OPAQUE {
            let mut view = view.clone();
            view.opacity *= f64::from(light);
            let mut layers = view.layers.to_vec();
            if let Some(last) = layers.last_mut() {
                last.opacity *= f64::from(light);
            }
            view.layers = layers.into();
            dimmed = Some(view);
        }
        let view = dimmed.as_ref().unwrap_or(view);
        if !own.is_straight {
            lit &= cells_boxed(area, view.seen, own.back, false);
        }
        let lit_parts = split(area, area, lit).0;
        let lit_size: f64 = lit_parts.iter().map(|p| area.weight(*p)).sum();
        if lit == 0 || lit_size < FAIR * area.weight(area) {
            return Some((Why::CutOff, false));
        }
        // Whether it changes no colour at all. If it is mixed, something else in
        // the same group may still show it.
        let is_nothing = !paints.iter().any(|p| self.tells(p, view, None));
        if is_nothing && view.mix == Mix::Normal {
            return Some((Why::SeeThrough, false));
        }
        let letters = run.text.chars().filter(|c| !c.is_whitespace()).count();
        let long = if letters < LETTERS {
            f64::INFINITY
        } else {
            STRETCH * run.size
        };
        let stripes = self.stripes(run, ts, area, paints);
        let asked = Asked {
            run,
            paints,
            stripes: &stripes,
            view,
            own,
            on_page,
            all: Area {
                from: Point::new(ink.from.x, area.from.y),
                to: Point::new(ink.to.x, area.to.y),
            },
            area,
            lit,
            long,
        };
        let found = self.is_lost(&asked);
        let is_whole = found.is_some_and(|f| !f.1);
        if !is_whole {
            // Whether a long part of it is cut off.
            let gap = |cells: Cells| {
                let mut shown = Shown::new(area);
                for part in split(area, area, cells).0 {
                    shown.add(part);
                }
                if cells == 0 {
                    ink.to.x - ink.from.x
                } else {
                    shown.longest_gap(ink)
                }
            };
            if gap(lit) >= long {
                let outside = if own.is_straight {
                    let there = own.of(view.page);
                    (there.from.x - ink.from.x).max(ink.to.x - there.to.x)
                } else {
                    gap(cells_boxed(area, view.page, own.back, false))
                };
                let why = if outside >= long {
                    Why::Outside
                } else {
                    Why::CutOff
                };
                return Some((why, true));
            }
        }
        let (why, is_part) = found?;
        if crate::model::is_redacted(&run.text) {
            return None;
        }
        let why = if is_nothing { Why::SeeThrough } else { why };
        Some((why, is_part))
    }

    /// What a text is painted with in each of its columns.
    fn stripes(
        &mut self,
        run: &TextRun,
        ts: Transform,
        area: Area,
        paints: &[Parts],
    ) -> Vec<Stripe> {
        let stroke = run.stroke.as_ref().map(|s| &s.paint);
        let all = || std::iter::once(&run.fill).chain(stroke).take(paints.len());
        if all().all(|p| one_color(p).is_some()) || !self.may(COLUMNS * Parts::SPOTS * ROWS) {
            return vec![(ALL_COLUMNS, paints.to_vec())];
        }
        let mut out: Vec<Stripe> = Vec::new();
        for column in 0..COLUMNS {
            let part = Area {
                from: area.cells(0, column, column + 1).from,
                to: area.cells(ROWS - 1, column, column + 1).to,
            };
            let here: Vec<Parts> = all()
                .map(|p| Parts::on(p, run, ts, self.size, Some(part)))
                .collect();
            if !self.may(here.iter().map(Parts::cost).sum()) {
                return vec![(ALL_COLUMNS, paints.to_vec())];
            }
            match out.iter_mut().find(|(_, known)| *known == here) {
                Some((columns, _)) => *columns |= 1 << column,
                None => out.push((1 << column, here)),
            }
        }
        out
    }

    /// Whether a text has the colours of what is behind it, and whether only a
    /// part of it has. Once that was asked too often the answer is no, and a
    /// note says so.
    fn is_lost(&mut self, asked: &Asked<'_, 'p>) -> Option<(Why, bool)> {
        let Asked {
            paints,
            stripes,
            view,
            ..
        } = *asked;
        // Mostly a text differs from all there is on a page.
        let differs = |c: &Rgba| {
            let mut all = stripes.iter();
            all.all(|(columns, paints)| {
                let is_all = *columns == ALL_COLUMNS;
                let least = if is_all { PAINTED } else { STRIPED };
                let mut paints = paints.iter();
                paints.any(|p| self.share_told(p, view, Some(*c)) >= least)
            })
        };
        if self
            .colors
            .as_ref()
            .is_some_and(|all| all.iter().all(differs))
        {
            return None;
        }
        let painted = std::mem::take(&mut self.painted);
        let found = self.compared(&painted, asked);
        self.painted = painted;
        let found = found?;
        // It may stand on its own shadow, if nothing covers that: the same
        // words almost at the same place.
        let texts = std::mem::take(&mut self.texts);
        let on_text = self.may(texts.len())
            && texts.iter().any(|seen| {
                let near = asked.own.back.pre_concat(seen.ts);
                let size = asked.run.size;
                let is_near = |a: f64, b: f64, by: f64| (a - b).abs() <= by;
                seen.run.text == asked.run.text
                    && is_near(seen.run.size * near.sy, size, 0.2 * size)
                    && is_near(seen.run.width() * near.sx, asked.run.width(), 0.5 * size)
                    && is_near(near.kx, 0.0, 0.05)
                    && is_near(near.ky, 0.0, 0.05)
                    && is_near(near.tx, 0.0, 0.3 * size)
                    && is_near(near.ty, 0.0, 0.3 * size)
                    && paints
                        .iter()
                        .any(|p| self.tells(p, view, Some(over(seen.color, [1.0; 4]))))
                    && !self.painted[seen.before..]
                        .iter()
                        .any(|g| g.area.touches(asked.on_page))
            });
        self.texts = texts;
        (!on_text).then_some(found)
    }

    /// In which columns a piece of a text differs from what is behind it, and
    /// whether something else than the paper is there where it does not.
    fn columns_told(
        &mut self,
        painted: &[Ground<'_>],
        behind: &[usize],
        lights: &HashMap<usize, f32>,
        stripes: &[Stripe],
        view: &View<'_>,
    ) -> (u32, bool) {
        let (mut told, mut on_ground) = (0, false);
        for (columns, paints) in stripes {
            let least = if *columns == ALL_COLUMNS {
                PAINTED
            } else {
                STRIPED
            };
            let (tells, other) = self.piece_tells(painted, behind, lights, paints, least, view);
            if tells {
                told |= columns;
            } else {
                on_ground |= other;
            }
        }
        (told, on_ground)
    }

    /// Whether a piece of a text differs from what is behind it, and whether
    /// something else than the paper is there. The last thing covers all below
    /// it, or the paper is seen.
    fn piece_tells(
        &mut self,
        painted: &[Ground<'_>],
        behind: &[usize],
        lights: &HashMap<usize, f32>,
        paints: &[Parts],
        least: f64,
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
                a *= behind.get(i).and_then(|i| lights.get(i)).unwrap_or(&1.0);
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
            if paints.iter().any(|p| p.share(tells) >= least) {
                seen += part;
            }
            on_ground |= !paper.is_empty()
                && !paper
                    .iter()
                    .any(|(_, c)| c.iter().zip(without).all(|(a, b)| (a - b).abs() <= APART));
        }
        (seen >= PAINTED, on_ground)
    }

    fn compared(&mut self, painted: &[Ground<'_>], asked: &Asked<'_, '_>) -> Option<(Why, bool)> {
        let Asked {
            stripes,
            view,
            own,
            area,
            lit,
            ..
        } = *asked;
        // What is still to be covered, and what shines through on the way.
        let mut rest: Vec<Piece> = split(area, area, lit)
            .0
            .into_iter()
            .map(|a| (a, Vec::new()))
            .collect();
        let enough = FAIR * rest.iter().map(|p| area.weight(p.0)).sum::<f64>();
        // What small things of one colour cover together.
        let mut small: Vec<(Rgba, Shares)> = Vec::new();
        // How much of what is painted masks let through.
        let mut lights: HashMap<usize, f32> = HashMap::new();
        let (mut seen, mut on_ground) = (0.0, false);
        let mut shown = Shown::new(area);
        // What was painted last lies on top.
        for (i, ground) in painted.iter().enumerate().rev() {
            if !self.may(1) {
                return None;
            }
            if !ground.area.touches(asked.on_page) {
                continue;
            }
            let there = own.of(ground.area);
            if !there.touches(area) {
                continue;
            }
            let (mut cells, light) =
                self.cells_within(&ground.windows, &view.windows, area, own)?;
            if light < OPAQUE {
                lights.insert(i, light);
            }
            if cells != 0 && !own.is_straight {
                cells &= cells_boxed(area, ground.area, own.back, false);
            }
            // The cells that it fills together with others.
            let mut filled = 0;
            if cells != 0
                && let Some(form) = &ground.form
            {
                let shares = self.shares(form, area, own)?;
                if ground.is_opaque
                    && let Tint::One(color) = ground.tint
                {
                    filled = cells & fill_up(&mut small, color, &shares);
                }
                cells &= half(&shares);
                filled &= !cells;
            }
            if cells | filled == 0 {
                continue;
            }
            if !self.may(4 * rest.len()) {
                return None;
            }
            // Pieces with the same things above them look the same.
            let mut known: Option<(Vec<usize>, u32)> = None;
            for (there, cells) in [(there, cells), (area, filled)] {
                if cells == 0 {
                    continue;
                }
                let mut next: Vec<Piece> = Vec::with_capacity(rest.len() + 4);
                for (piece, mut behind) in std::mem::take(&mut rest) {
                    let covered = piece.cut(there);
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
                            .without(there)
                            .chain(outside)
                            .map(|a| (a, behind.clone())),
                    );
                    let size: f64 = inside.iter().map(|a| area.weight(*a)).sum();
                    if matches!(ground.tint, Tint::Unknown) {
                        seen += size;
                        inside.iter().for_each(|a| shown.add(*a));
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
                            let (tells, other) =
                                self.columns_told(painted, &behind, &lights, stripes, view);
                            on_ground |= other;
                            known = Some((behind, tells));
                            tells
                        }
                    };
                    for a in inside {
                        seen += shown.add_in(a, tells);
                    }
                }
                rest = next;
            }
            if seen >= enough && shown.longest_gap(asked.all) < asked.long {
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
        let mut known: Option<(Vec<usize>, u32)> = None;
        for (piece, behind) in rest {
            let tells = match &known {
                Some((same, tells)) if *same == behind => *tells,
                _ => {
                    let (tells, other) =
                        self.columns_told(painted, &behind, &lights, stripes, view);
                    on_ground |= other;
                    known = Some((behind, tells));
                    tells
                }
            };
            seen += shown.add_in(piece, tells);
        }
        let why = if on_ground { Why::Ground } else { Why::Paper };
        let is_part = seen >= enough;
        (!is_part || shown.longest_gap(asked.all) >= asked.long).then_some((why, is_part))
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
#[derive(Clone, PartialEq)]
struct Parts {
    all: Vec<(f64, Option<Color>)>,
    /// How many more things in tiles are looked at.
    left: usize,
}

impl Parts {
    /// How many things in tiles are looked at for a paint.
    const THINGS: usize = 1000;
    /// At how many places from left to right one column is looked at.
    const SPOTS: usize = 4;

    fn of(paint: &Paint) -> Self {
        let mut parts = Self {
            all: Vec::new(),
            left: Self::THINGS,
        };
        parts.paint(paint, 1.0, 0);
        parts
    }

    /// Those that are on the letters of a text, or on those in one part of it,
    /// as far as that can be told.
    fn on(paint: &Paint, run: &TextRun, ts: Transform, page: Size, part: Option<Area>) -> Self {
        let mut parts = Self {
            all: Vec::new(),
            left: Self::THINGS,
        };
        if matches!(paint, Paint::Solid(_)) || part.is_none() && matches!(paint, Paint::Pattern(..))
        {
            parts.paint(paint, 1.0, 0);
            return parts;
        }
        let canvas = Canvas {
            to_page: ts,
            page,
            origin: Point::ZERO,
            own: (Point::new(0.0, -run.size), Size::new(run.width(), run.size)),
        };
        let area = part.unwrap_or(ink_area(run));
        let columns = part.map_or(COLUMNS, |_| Self::SPOTS);
        let wide = Transform::scale(columns as f64 / COLUMNS as f64, 1.0);
        let brush = brush_of(paint, &canvas);
        match &brush {
            Brush::Own { ts, tile } => {
                let found = ts.invert().zip(tile.frame.as_ref());
                let there = found.map(|(back, _)| Area::of(area.from, area.to, back));
                let all = there.zip(tile.frame.as_ref()).and_then(|(there, frame)| {
                    let Size { w, h } = frame.size;
                    let one = |v: f64, by: f64| (v / by).floor();
                    let (x0, x1) = (one(there.from.x, w), one(there.to.x, w));
                    let (y0, y1) = (one(there.from.y, h), one(there.to.y, h));
                    (w > 0.0 && h > 0.0 && x1 - x0 <= 1.0 && y1 - y0 <= 1.0).then_some((
                        there,
                        frame,
                        [x0, x1],
                        [y0, y1],
                    ))
                });
                let Some((there, frame, columns, rows)) = all else {
                    parts.paint(paint, 1.0, 0);
                    return parts;
                };
                let Size { w, h } = frame.size;
                for y in &rows[..if rows[0] == rows[1] { 1 } else { 2 }] {
                    for x in &columns[..if columns[0] == columns[1] { 1 } else { 2 }] {
                        let cell = Area {
                            from: Point::new(x * w, y * h),
                            to: Point::new((x + 1.0) * w, (y + 1.0) * h),
                        };
                        let ts = Transform::translate(x * w, y * h);
                        parts.frame(frame, ts, there.cut(cell), 1.0 / there.size(), 1);
                    }
                }
            }
            _ => match colors_in(&brush, wide.pre_concat(area.grid()), columns, ROWS) {
                Some(colors) => {
                    let each = 1.0 / colors.len() as f64;
                    for [r, g, b, a] in colors {
                        let [r, g, b] = [r, g, b].map(|v| if a > 0.0 { v / a } else { 0.0 });
                        // Few that are told apart, as there are not many.
                        let [r, g, b, a] = [r, g, b, a].map(|v| (v * 40.0).round() / 40.0);
                        parts.put(each, Some(Color::Rgb(r, g, b, a)));
                    }
                }
                None => parts.paint(paint, 1.0, 0),
            },
        }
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
                    let Area { from, to } = ink_area(run);
                    let size = Area::of(from, to, ts).cut(all).size();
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
