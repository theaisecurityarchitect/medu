//! Draws pages as pixels.
//!
//! Outlines are measured in rows a sixteenth of a pixel high, exactly along
//! each row, and mixed with what is there in sRGB, as programs that show PDF
//! files do.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::draw::{
    self, Art, Brush, Clock, CompositeMode, Glyphs, Line, Rgba, Spread, Step, Surface,
};
use super::pixels::{Pixel, Pixels};
use crate::frame::Page;
use crate::frame::{Effect, Mix, PathItem, TextRun, rect_path};
use crate::geom::{LineCap, LineJoin, Point, Size, Stroke, Transform};
use crate::image::Picture;
use crate::paint::{Pattern, PatternKind, Tile};

/// How many rows a pixel is measured in.
const SUB: i32 = 16;
/// The largest distance of a curve from the lines drawn for it, in pixels.
const FLAT: f64 = 0.05;
/// The most dashes of one line. A finer pattern cannot be told from a solid
/// line.
const MAX_DASHES: f64 = 200_000.0;
/// The most pixels of decoded pictures kept for later.
const KEPT_PIXELS: usize = 64_000_000;
/// The most points an outline may come to once its curves, dashes and corners
/// are lines.
const MAX_POINTS: usize = 4_000_000;
/// The bytes masks and layers may take at once: so many for each pixel of the
/// page, and at least enough for small pages with many of them.
const SPARE: usize = 16;
const LEAST_SPARE: usize = 512 << 20;
/// The thinnest line that is drawn, in pixels. Programs that show PDF files
/// also draw finer ones so that they can be seen.
const THINNEST: f64 = 0.5;

/// An area in whole pixels; the right and lower edges are outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Area {
    fn width(self) -> usize {
        (self.x1 - self.x0).max(0) as usize
    }

    fn len(self) -> usize {
        self.width() * (self.y1 - self.y0).max(0) as usize
    }

    fn and(self, o: Self) -> Self {
        let (x0, y0) = (self.x0.max(o.x0), self.y0.max(o.y0));
        Self {
            x0,
            y0,
            x1: self.x1.min(o.x1).max(x0),
            y1: self.y1.min(o.y1).max(y0),
        }
    }

    /// The smallest area that holds both.
    fn or(self, o: Self) -> Self {
        Self {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    /// Where a pixel of the area is in a list of its rows.
    fn at(self, x: i32, y: i32) -> usize {
        (y - self.y0) as usize * self.width() + (x - self.x0) as usize
    }
}

/// A side of an outline, followed from row to row.
#[derive(Debug, Clone, Copy)]
struct Edge {
    /// The first row it crosses, and the first it no longer does.
    top: i32,
    end: i32,
    /// Where it crosses the first row, and how that moves from row to row.
    x: f64,
    step: f64,
    /// Whether it leads down or up.
    turn: i32,
}

/// Outlines as their sides within an area.
struct Edges {
    area: Area,
    list: Vec<Edge>,
}

impl Edges {
    fn new(area: Area) -> Self {
        Self {
            area,
            list: Vec::new(),
        }
    }

    fn line(&mut self, a: Point, b: Point) {
        let sound = a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite();
        if !sound || a.y == b.y || a.x.min(b.x) >= f64::from(self.area.x1) {
            return;
        }
        let (up, low, turn) = if a.y < b.y { (a, b, 1) } else { (b, a, -1) };
        let sub = f64::from(SUB);
        // The rows are measured in their middle.
        let first = (up.y * sub - 0.5).ceil().max(f64::from(self.area.y0) * sub);
        let last = (low.y * sub - 0.5)
            .ceil()
            .min(f64::from(self.area.y1) * sub);
        if first >= last {
            return;
        }
        let slope = (low.x - up.x) / (low.y - up.y);
        let x = up.x + ((first + 0.5) / sub - up.y) * slope;
        if x.is_finite() && slope.is_finite() {
            self.list.push(Edge {
                top: first as i32,
                end: last as i32,
                x,
                step: slope / sub,
                turn,
            });
        }
    }

    fn ring(&mut self, points: &[Point]) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1]);
        }
        if let (Some(first), Some(last)) = (points.first(), points.last()) {
            self.line(*last, *first);
        }
    }

    fn path(&mut self, path: &[PathItem], ts: Transform) {
        for (points, _) in flatten(path, ts, FLAT) {
            self.ring(&points);
        }
    }

    /// Goes through the rows of pixels and hands over how much of each pixel
    /// is covered, from 0 to 1, beginning at a place on the x axis.
    fn scan(
        mut self,
        even_odd: bool,
        clock: Clock,
        mut row: impl FnMut(i32, i32, &[f32]),
    ) -> Result<(), String> {
        let area = self.area;
        let width = area.width();
        if width == 0 || self.list.is_empty() {
            return Ok(());
        }
        self.list.sort_unstable_by_key(|e| e.top);
        let mut waiting = self.list.iter().copied().peekable();
        let mut active: Vec<Edge> = Vec::new();
        // What is added at a pixel, and what is added from a pixel on.
        let mut here = vec![0.0_f32; width + 1];
        let mut onward = vec![0.0_f32; width + 1];
        let mut cover = vec![0.0_f32; width];
        let left = f64::from(area.x0);
        let right = width as f64;
        let mut y = self.list.first().map_or(0, |e| e.top).div_euclid(SUB);
        let mut rows = 0_u32;
        while y < area.y1 {
            if active.is_empty() {
                match waiting.peek() {
                    Some(next) => y = y.max(next.top.div_euclid(SUB)),
                    None => break,
                }
            }
            rows += 1;
            if rows.is_multiple_of(32) || active.len() > 4096 {
                clock.check()?;
            }
            let (mut from, mut to) = (width, 0);
            for line in y * SUB..(y + 1) * SUB {
                active.retain(|e| e.end > line);
                while let Some(e) = waiting.next_if(|e| e.top <= line) {
                    active.push(e);
                }
                active.sort_by(|a, b| a.x.total_cmp(&b.x));
                let inside = |t: i32| if even_odd { t & 1 != 0 } else { t != 0 };
                let mut span = |start: f64, end: f64| {
                    let a = (start - left).clamp(0.0, right);
                    let b = (end - left).clamp(0.0, right);
                    if b > a {
                        let (ia, ib) = (a as usize, b as usize);
                        if ia == ib {
                            here[ia] += (b - a) as f32;
                        } else {
                            here[ia] += ((ia + 1) as f64 - a) as f32;
                            onward[ia + 1] += 1.0;
                            onward[ib] -= 1.0;
                            here[ib] += (b - ib as f64) as f32;
                        }
                        from = from.min(ia);
                        to = to.max((ib + 1).min(width));
                    }
                };
                let mut turns = 0;
                let mut start = 0.0;
                for e in &active {
                    let was = inside(turns);
                    turns += e.turn;
                    match (was, inside(turns)) {
                        (false, true) => start = e.x,
                        (true, false) => span(start, e.x),
                        _ => {}
                    }
                }
                // Sides beyond the right edge are left out of the list.
                if inside(turns) {
                    span(start, left + right);
                }
                for e in &mut active {
                    e.x += e.step;
                }
            }
            if from < to {
                let mut sum = 0.0;
                for i in from..to {
                    sum += onward[i];
                    cover[i] = ((sum + here[i]) / SUB as f32).clamp(0.0, 1.0);
                    onward[i] = 0.0;
                    here[i] = 0.0;
                }
                // The place behind the last one was touched too.
                onward[to] = 0.0;
                here[to] = 0.0;
                row(y, area.x0 + from as i32, &cover[from..to]);
            }
            y += 1;
        }
        Ok(())
    }
}

/// Turns curves into lines. Gives the points of each part of the outline and
/// whether it is closed.
fn flatten(path: &[PathItem], ts: Transform, tolerance: f64) -> Vec<(Vec<Point>, bool)> {
    let mut out: Vec<(Vec<Point>, bool)> = Vec::new();
    let mut now: Vec<Point> = Vec::new();
    let mut start = Point::ZERO;
    let mut room = MAX_POINTS;
    for item in path {
        match item {
            PathItem::Move(p) => {
                if !now.is_empty() {
                    out.push((std::mem::take(&mut now), false));
                }
                start = ts.apply(*p);
                now.push(start);
            }
            PathItem::Line(p) => {
                if now.is_empty() {
                    now.push(start);
                }
                now.push(ts.apply(*p));
            }
            PathItem::Cubic(a, b, c) => {
                if now.is_empty() {
                    now.push(start);
                }
                let p0 = now.last().copied().unwrap_or(start);
                let [p1, p2, p3] = [a, b, c].map(|p| ts.apply(*p));
                let bend = |a: Point, b: Point, c: Point| {
                    (a.x - 2.0 * b.x + c.x).hypot(a.y - 2.0 * b.y + c.y)
                };
                // How far a curve is from lines shrinks with the square of
                // their number.
                let most = bend(p0, p1, p2).max(bend(p1, p2, p3));
                let n = (0.75 * most / tolerance).sqrt().ceil().clamp(1.0, 512.0) as usize;
                let n = n.min(room).max(1) as u32;
                room -= room.min(n as usize);
                for i in 1..n {
                    let t = f64::from(i) / f64::from(n);
                    let u = 1.0 - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    now.push(Point::new(
                        w0 * p0.x + w1 * p1.x + w2 * p2.x + w3 * p3.x,
                        w0 * p0.y + w1 * p1.y + w2 * p2.y + w3 * p3.y,
                    ));
                }
                now.push(p3);
            }
            PathItem::Close => {
                if !now.is_empty() {
                    out.push((std::mem::take(&mut now), true));
                }
            }
        }
    }
    if !now.is_empty() {
        out.push((now, false));
    }
    out
}

/// Writes the pieces a stroked line is made of. Each runs the same way
/// round, so that together they cover what any of them covers.
struct Stroker<'a> {
    /// Takes a closed piece.
    out: &'a mut dyn FnMut(&[Point]),
    ts: Transform,
    half: f64,
    stroke: &'a Stroke,
    /// The largest angle between two points of a round part.
    arc: f64,
}

impl Stroker<'_> {
    fn piece(&mut self, points: &mut [Point]) {
        let mut area = 0.0;
        for i in 0..points.len() {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            area += a.x * b.y - b.x * a.y;
        }
        if area < 0.0 {
            points.reverse();
        }
        for p in points.iter_mut() {
            *p = self.ts.apply(*p);
        }
        (self.out)(points);
    }

    /// A part of a disc around `c`, beginning at an angle.
    fn fan(&mut self, c: Point, from: f64, sweep: f64) {
        let n = (sweep.abs() / self.arc).ceil().clamp(1.0, 256.0) as u32;
        let mut points = vec![c];
        points.extend((0..=n).map(|i| {
            let (sin, cos) = (from + sweep * f64::from(i) / f64::from(n)).sin_cos();
            Point::new(c.x + cos * self.half, c.y + sin * self.half)
        }));
        self.piece(&mut points);
    }

    /// The end of a line that arrives at `p` in the direction `d`.
    fn cap(&mut self, p: Point, d: Point) {
        let h = self.half;
        match self.stroke.cap {
            LineCap::Butt => {}
            LineCap::Round => {
                let from = d.y.atan2(d.x) - std::f64::consts::FRAC_PI_2;
                self.fan(p, from, std::f64::consts::PI);
            }
            LineCap::Square => {
                let (n, e) = (Point::new(-d.y * h, d.x * h), Point::new(d.x * h, d.y * h));
                self.piece(&mut [p + n, p + n + e, p - n + e, p - n]);
            }
        }
    }

    /// The corner between two directions.
    fn join(&mut self, p: Point, a: Point, b: Point) {
        let cross = a.x * b.y - a.y * b.x;
        let dot = a.x * b.x + a.y * b.y;
        if cross.abs() < 1.0e-9 && dot > 0.0 {
            return;
        }
        let h = self.half;
        // The outer side of the corner.
        let side = if cross > 0.0 { -1.0 } else { 1.0 };
        let na = Point::new(-a.y * h * side, a.x * h * side);
        let nb = Point::new(-b.y * h * side, b.x * h * side);
        // A line that turns back goes around its end, not through itself.
        let turn = cross.abs().atan2(dot) * -side;
        match self.stroke.join {
            LineJoin::Round => self.fan(p, na.y.atan2(na.x), turn),
            LineJoin::Miter => {
                // The length of the corner as a multiple of the width.
                let half_cos = ((1.0 + dot) / 2.0).max(0.0).sqrt();
                if half_cos * self.stroke.miter_limit >= 1.0 && half_cos > 1.0e-6 {
                    let sum = na + nb;
                    let len = sum.x.hypot(sum.y);
                    if len > 0.0 {
                        let k = h / half_cos / len;
                        let tip = p + Point::new(sum.x * k, sum.y * k);
                        self.piece(&mut [p, p + na, tip, p + nb]);
                        return;
                    }
                }
                self.piece(&mut [p, p + na, p + nb]);
            }
            LineJoin::Bevel => self.piece(&mut [p, p + na, p + nb]),
        }
    }

    /// Draws along points. Where they are all the same, `dir` says in which
    /// direction the ends are laid.
    fn run(&mut self, points: &[Point], closed: bool, dir: Point) {
        let mut way: Vec<Point> = Vec::with_capacity(points.len());
        for p in points {
            if way
                .last()
                .is_none_or(|l| (l.x - p.x).hypot(l.y - p.y) > 1.0e-9)
            {
                way.push(*p);
            }
        }
        if closed
            && way.len() > 1
            && let (Some(a), Some(b)) = (way.first(), way.last())
            && (a.x - b.x).hypot(a.y - b.y) <= 1.0e-9
        {
            way.pop();
        }
        let Some(first) = way.first().copied() else {
            return;
        };
        if way.len() == 1 {
            // A point: seen only with ends that reach beyond it.
            self.cap(first, dir);
            self.cap(first, Point::new(-dir.x, -dir.y));
            return;
        }
        if closed {
            way.push(first);
        }
        let dirs: Vec<Point> = way
            .windows(2)
            .map(|w| {
                let d = w[1] - w[0];
                let len = d.x.hypot(d.y);
                Point::new(d.x / len, d.y / len)
            })
            .collect();
        for (w, d) in way.windows(2).zip(&dirs) {
            let n = Point::new(-d.y * self.half, d.x * self.half);
            self.piece(&mut [w[0] + n, w[1] + n, w[1] - n, w[0] - n]);
        }
        for (p, d) in way.iter().skip(1).zip(dirs.windows(2)) {
            self.join(*p, d[0], d[1]);
        }
        if let (Some(a), Some(b)) = (dirs.first(), dirs.last()) {
            if closed {
                self.join(first, *b, *a);
            } else {
                self.cap(first, Point::new(-a.x, -a.y));
                if let Some(last) = way.last() {
                    self.cap(*last, *b);
                }
            }
        }
    }
}

/// A dash: its points, and the direction of the line where it ends.
type Dash = (Vec<Point>, Point);

/// Cuts a line into dashes. Gives the pieces that are drawn.
fn dashes(points: &[Point], closed: bool, array: &[f64], offset: f64) -> Vec<Dash> {
    let mut way = points.to_vec();
    if closed && let Some(first) = points.first() {
        way.push(*first);
    }
    let period: f64 = array.iter().sum::<f64>() * if array.len() % 2 == 1 { 2.0 } else { 1.0 };
    let mut rest = offset.rem_euclid(period);
    let mut i = 0_usize;
    loop {
        let len = array[i % array.len()];
        // A dash without length is a dot, which is drawn too.
        let dot = len == 0.0 && rest == 0.0 && i.is_multiple_of(2);
        if rest < len || dot {
            break;
        }
        rest -= len;
        i += 1;
        if i > 2 * array.len() {
            break;
        }
    }
    let starts_on = i.is_multiple_of(2);
    let mut left = (array[i % array.len()] - rest).max(0.0);
    let mut out: Vec<Dash> = Vec::new();
    let mut dir = Point::new(1.0, 0.0);
    let mut now: Vec<Point> = Vec::new();
    if starts_on && let Some(p) = way.first() {
        now.push(*p);
    }
    for w in way.windows(2) {
        let d = w[1] - w[0];
        let len = d.x.hypot(d.y);
        if len <= 0.0 {
            continue;
        }
        dir = Point::new(d.x / len, d.y / len);
        let mut at = 0.0;
        while len - at > left {
            at += left;
            let p = Point::new(w[0].x + d.x * at / len, w[0].y + d.y * at / len);
            if i.is_multiple_of(2) {
                now.push(p);
                out.push((std::mem::take(&mut now), dir));
            } else {
                now = vec![p];
            }
            i += 1;
            left = array[i % array.len()];
            // Two lengths of zero in a row cannot stop the walk: their sum
            // over a period is above zero.
        }
        left -= len - at;
        if i.is_multiple_of(2) {
            now.push(w[1]);
        }
    }
    let ends_on = i.is_multiple_of(2) && !now.is_empty();
    if ends_on {
        if closed && starts_on && !out.is_empty() {
            // The last dash runs on into the first.
            now.extend(out[0].0.iter().copied().skip(1));
            out[0].0 = now;
        } else {
            out.push((now, dir));
        }
    }
    out
}

/// The outline of a stroked path in pieces.
fn stroke_pieces(
    path: &[PathItem],
    at: Transform,
    s: &Stroke,
    ts: Transform,
    clock: Clock,
    out: &mut dyn FnMut(&[Point]),
) -> Result<(), String> {
    if !(s.thickness.is_finite() && s.thickness > 0.0) {
        return Ok(());
    }
    let scale = stretch(ts).max(1.0e-9);
    let half = s.thickness / 2.0;
    let radius = half * scale;
    // So many points that a round part stays within the tolerance.
    let arc = if radius > FLAT {
        2.0 * (1.0 - FLAT / radius).acos()
    } else {
        std::f64::consts::FRAC_PI_2
    };
    let parts = flatten(path, at, FLAT / scale);
    let length = |points: &[Point]| -> f64 {
        points
            .windows(2)
            .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
            .sum()
    };
    let dash = s.dash.as_ref().filter(|(array, offset)| {
        let sum: f64 = array.iter().sum();
        let all: f64 = parts.iter().map(|(points, _)| length(points)).sum();
        array.iter().all(|v| v.is_finite() && *v >= 0.0)
            && offset.is_finite()
            && sum > 0.0
            && all / sum * array.len() as f64 <= MAX_DASHES
    });
    let mut points_made = 0_usize;
    let mut count = |ring: &[Point]| {
        points_made += ring.len();
        // What is left out is never seen: an error follows.
        if points_made <= MAX_POINTS {
            out(ring);
        }
    };
    let mut stroker = Stroker {
        out: &mut count,
        ts,
        half,
        stroke: s,
        arc: arc.clamp(0.02, std::f64::consts::FRAC_PI_2),
    };
    let flat = Point::new(1.0, 0.0);
    for (points, closed) in parts {
        clock.check()?;
        match dash {
            Some((array, offset)) => {
                for (i, (piece, dir)) in dashes(&points, closed, array, *offset).iter().enumerate()
                {
                    if i % 1024 == 1023 {
                        clock.check()?;
                    }
                    stroker.run(piece, false, *dir);
                }
            }
            None => stroker.run(&points, closed, flat),
        }
    }
    if points_made > MAX_POINTS {
        return Err(
            "a line has too many dashes and corners to draw; use longer dashes or a thinner line"
                .into(),
        );
    }
    Ok(())
}

/// The outline of a stroked path, to be filled where it winds at all.
pub fn stroke_outline(
    path: &[PathItem],
    at: Transform,
    stroke: &Stroke,
    clock: Clock,
) -> Result<Vec<PathItem>, String> {
    let mut out = Vec::new();
    stroke_pieces(path, at, stroke, Transform::IDENTITY, clock, &mut |ring| {
        out.extend(crate::curve::closed(ring.iter().copied()));
    })?;
    Ok(out)
}

/// How much a transformation enlarges at most.
fn stretch(ts: Transform) -> f64 {
    ts.sx.hypot(ts.ky).max(ts.kx.hypot(ts.sy))
}

/// Where in a list of colours a share of the way is.
fn spread_of(t: f64, spread: Spread, stops: &[(f64, Rgba)]) -> f64 {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return 0.0;
    };
    let (a, b) = (first.0, last.0);
    let len = b - a;
    if len <= 0.0 {
        return t;
    }
    match spread {
        Spread::Pad => t,
        Spread::Repeat => a + (t - a).rem_euclid(len),
        Spread::Reflect => {
            let m = (t - a).rem_euclid(2.0 * len);
            a + if m > len { 2.0 * len - m } else { m }
        }
    }
}

fn color_at(stops: &[(f64, Rgba)], t: f64) -> Rgba {
    let after = stops.partition_point(|s| s.0 <= t);
    let Some(next) = stops.get(after) else {
        return stops.last().map_or([0.0; 4], |s| s.1);
    };
    let Some(before) = after.checked_sub(1).and_then(|i| stops.get(i)) else {
        return next.1;
    };
    let k = ((t - before.0) / (next.0 - before.0)) as f32;
    std::array::from_fn(|i| before.1[i] + (next.1[i] - before.1[i]) * k)
}

fn multiplied(c: Rgba) -> Rgba {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}

/// The share of the way between two circles at which a point lies.
fn between(p: Point, from: (Point, f64), to: (Point, f64)) -> Option<f64> {
    let (d, e) = (to.0 - from.0, p - from.0);
    let dr = to.1 - from.1;
    let a = d.x * d.x + d.y * d.y - dr * dr;
    let b = e.x * d.x + e.y * d.y + from.1 * dr;
    let c = e.x * e.x + e.y * e.y - from.1 * from.1;
    let good = |t: f64| t.is_finite() && from.1 + t * dr >= 0.0;
    if a.abs() < 1.0e-12 {
        return (b != 0.0).then(|| c / (2.0 * b)).filter(|t| good(*t));
    }
    let root = b * b - a * c;
    if root < 0.0 {
        return None;
    }
    let root = root.sqrt();
    let (t1, t2) = ((b + root) / a, (b - root) / a);
    let (high, low) = (t1.max(t2), t1.min(t2));
    [high, low].into_iter().find(|t| good(*t))
}

/// Sixteen places in a pixel, no two in the same row or column.
const PLACES: [(f64, f64); 16] = {
    let order = [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15];
    let mut out = [(0.0, 0.0); 16];
    let mut i = 0;
    while i < 16 {
        out[i] = ((i as f64 + 0.5) / 16.0, (order[i] as f64 + 0.5) / 16.0);
        i += 1;
    }
    out
};

/// Whether a place within the repeated piece is drawn.
fn on_pattern(p: &Pattern, side: f64, at: Point) -> bool {
    let (x, y) = (at.x.rem_euclid(side), at.y.rem_euclid(side));
    let near = |v: f64| (v - side / 2.0).abs() <= p.thickness / 2.0;
    match p.kind {
        PatternKind::Stripes => near(y),
        PatternKind::Grid => near(x) || near(y),
        PatternKind::Dots => (x - side / 2.0).hypot(y - side / 2.0) <= p.thickness / 2.0,
        PatternKind::Checks => (x < p.gap) == (y < p.gap),
    }
}

/// The colour of a conic gradient at a share of the whole turn.
pub fn conic_at(turn: f64, start: f64, end: f64, stops: &[(f64, Rgba)], spread: Spread) -> Rgba {
    let len = end - start;
    let t = if len.abs() > 1.0e-9 {
        (turn - start) / len
    } else if turn < start {
        0.0
    } else {
        1.0
    };
    color_at(stops, spread_of(t, spread, stops))
}

/// Gives the colour at a pixel, multiplied by its opacity.
/// The colours of a gradient in a grid, row by row, multiplied by their
/// opacity. `ts` leads from where it is painted to the grid, of which each
/// cell is one wide and high.
pub fn colors_in(brush: &Brush, ts: Transform, columns: usize, rows: usize) -> Option<Vec<Rgba>> {
    let is_gradient = matches!(
        brush,
        Brush::Linear { .. } | Brush::Radial { .. } | Brush::Conic { .. }
    );
    let shade = shade(brush, ts, None).filter(|_| is_gradient)?;
    let all = (0..rows as i32).flat_map(|y| (0..columns as i32).map(move |x| (x, y)));
    Some(all.map(|(x, y)| shade(x, y)).collect())
}

type Shade<'a> = Box<dyn Fn(i32, i32) -> Rgba + 'a>;

fn shade<'b>(brush: &'b Brush, ts: Transform, own: Option<&'b Drawn>) -> Option<Shade<'b>> {
    let back = |inner: &Transform| ts.pre_concat(*inner).invert();
    let middle = |x: i32, y: i32| Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
    Some(match brush {
        Brush::Solid(c) => {
            let c = multiplied(*c);
            Box::new(move |_, _| c)
        }
        Brush::Linear {
            ts,
            from,
            to,
            stops,
            spread,
        } => {
            let back = back(ts)?;
            let d = *to - *from;
            let len = d.x * d.x + d.y * d.y;
            Box::new(move |x, y| {
                let p = back.apply(middle(x, y)) - *from;
                let t = if len > 0.0 {
                    (p.x * d.x + p.y * d.y) / len
                } else {
                    1.0
                };
                multiplied(color_at(stops, spread_of(t, *spread, stops)))
            })
        }
        Brush::Radial {
            ts,
            from,
            to,
            stops,
            spread,
        } => {
            let back = back(ts)?;
            Box::new(move |x, y| {
                between(back.apply(middle(x, y)), *from, *to).map_or([0.0; 4], |t| {
                    multiplied(color_at(stops, spread_of(t, *spread, stops)))
                })
            })
        }
        Brush::Conic {
            ts,
            start,
            end,
            stops,
            spread,
        } => {
            let back = back(ts)?;
            Box::new(move |x, y| {
                let p = back.apply(middle(x, y));
                let turn = (p.y.atan2(p.x) / std::f64::consts::TAU).rem_euclid(1.0);
                multiplied(conic_at(turn, *start, *end, stops, *spread))
            })
        }
        Brush::Tile { ts, pattern } => {
            let back = back(ts)?;
            let color = |c: crate::geom::Color| multiplied(c.to_rgba());
            let front = color(pattern.color);
            let ground = pattern.background.map_or([0.0; 4], color);
            let both: Rgba = std::array::from_fn(|i| front[i] + ground[i] * (1.0 - front[3]));
            let side = if pattern.kind == PatternKind::Checks {
                2.0 * pattern.gap
            } else {
                pattern.gap
            };
            Box::new(move |x, y| {
                let hits = PLACES
                    .iter()
                    .filter(|(dx, dy)| {
                        let p = Point::new(f64::from(x) + dx, f64::from(y) + dy);
                        on_pattern(pattern, side, back.apply(p))
                    })
                    .count();
                let k = hits as f32 / PLACES.len() as f32;
                std::array::from_fn(|i| both[i] * k + ground[i] * (1.0 - k))
            })
        }
        Brush::Own { ts, tile } => {
            let back = back(ts)?;
            let (size, pixels) = (tile.frame.as_ref()?.size, &own?.pixels);
            let (w, h) = (pixels.width as f64, pixels.height as f64);
            // The pixels of the tile are about as large as those drawn, so the
            // four around a place are enough.
            let to_pixels = Transform::scale(w / size.w, h / size.h).pre_concat(back);
            let around = |v: f64, n: usize| {
                let v = v - 0.5;
                let first = v.floor();
                let at = first.rem_euclid(n as f64) as usize;
                let at = if at >= n { 0 } else { at };
                let next = if at + 1 == n { 0 } else { at + 1 };
                (at, next, (v - first) as f32)
            };
            Box::new(move |x, y| {
                let p = to_pixels.apply(middle(x, y));
                let (left, right, dx) = around(p.x, pixels.width);
                let (top, bottom, dy) = around(p.y, pixels.height);
                let mut sum = [0.0_f32; 4];
                for (row, share) in [(top, 1.0 - dy), (bottom, dy)] {
                    for (col, share) in [(left, share * (1.0 - dx)), (right, share * dx)] {
                        let c = pixels.data.get(row * pixels.width + col);
                        for (s, v) in sum.iter_mut().zip(c.copied().unwrap_or_default()) {
                            *s += f32::from(v) * share / 255.0;
                        }
                    }
                }
                sum
            })
        }
    })
}

/// Something that is drawn on: the page, or a layer above it.
struct Sheet {
    area: Area,
    data: Vec<Pixel>,
}

fn unit(v: Pixel) -> Rgba {
    v.map(|c| f32::from(c) / 255.0)
}

fn bytes(v: Rgba) -> Pixel {
    v.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// What a drawing may reach: an area, and within it how much of each pixel.
#[derive(Clone)]
struct Clip {
    area: Area,
    /// How much of each pixel, for an area that holds the one above.
    mask: Option<(Area, Rc<Vec<u8>>)>,
}

impl Clip {
    fn cover(&self, x: i32, y: i32) -> f32 {
        self.mask.as_ref().map_or(1.0, |(area, m)| {
            m.get(area.at(x, y)).map_or(0.0, |v| f32::from(*v) / 255.0)
        })
    }
}

/// A page as pixels while it is drawn.
pub struct Raster<'a> {
    sheets: Vec<(Sheet, CompositeMode)>,
    clips: Vec<Clip>,
    transforms: Vec<Transform>,
    /// Masks that are complete and wait for their layer.
    masks: Vec<Clip>,
    store: &'a mut Store,
    clock: Clock,
    /// The bytes masks and layers may still take.
    spare: usize,
}

/// What is remembered from page to page.
#[derive(Default)]
pub struct Store {
    pub glyphs: Glyphs,
    /// Pictures by the address of their data, each with smaller versions of
    /// itself. The picture itself is kept so that the address stays its own.
    pictures: HashMap<usize, (Arc<Picture>, Vec<Pixels>)>,
    kept: usize,
    /// Tiles by their address and the size they were drawn in.
    tiles: HashMap<(usize, usize, usize), Rc<Drawn>>,
}

/// The content of a tile as pixels.
struct Drawn {
    pixels: Pixels,
    /// Held so that the address stays its own.
    _tile: Arc<Tile>,
}

/// The most pixels a tile is drawn with. A larger one is drawn coarser.
const MAX_TILE_PIXELS: f64 = 16.0e6;
/// How many of them are remembered.
const MAX_TILES: usize = 16;

impl Store {
    /// The pixels of a picture, at a size at which no more than two of its
    /// pixels fall on one that is drawn, and how often it was halved.
    fn pixels(&mut self, picture: &Arc<Picture>, per_pixel: f64) -> Result<(&Pixels, u32), String> {
        let key = Arc::as_ptr(&picture.data) as usize;
        if !self.pictures.contains_key(&key) {
            let pixels = Pixels::read(picture)?;
            if self.kept + pixels.data.len() > KEPT_PIXELS {
                self.pictures.clear();
                self.kept = 0;
            }
            self.kept += pixels.data.len();
            self.pictures.insert(key, (picture.clone(), vec![pixels]));
        }
        let gone = || "a picture was lost".to_owned();
        let levels = &mut self.pictures.get_mut(&key).ok_or_else(gone)?.1;
        let wanted = if per_pixel > 1.0 {
            per_pixel.log2().floor().min(16.0) as usize
        } else {
            0
        };
        while levels.len() <= wanted {
            let last = levels.last().ok_or_else(gone)?;
            if last.width.max(last.height) <= 1 {
                break;
            }
            let half = last.halved();
            self.kept += half.data.len();
            levels.push(half);
        }
        let level = wanted.min(levels.len().saturating_sub(1));
        Ok((levels.get(level).ok_or_else(gone)?, level as u32))
    }
}

/// Paints what the edges enclose.
fn paint(
    sheet: Option<&mut (Sheet, CompositeMode)>,
    clip: &Clip,
    clock: Clock,
    edges: Edges,
    even_odd: bool,
    shade: &Shade,
) -> Result<(), String> {
    clock.check()?;
    let Some((sheet, _)) = sheet else {
        return Ok(());
    };
    edges.scan(even_odd, clock, |y, x0, cover| {
        let at = sheet.area.at(x0, y);
        let Some(row) = sheet.data.get_mut(at..at + cover.len()) else {
            return;
        };
        for (x, (to, cover)) in (x0..).zip(row.iter_mut().zip(cover)) {
            let k = cover * clip.cover(x, y);
            if k <= 0.0 {
                continue;
            }
            let c = shade(x, y);
            let keep = 1.0 - c[3] * k;
            let old = unit(*to);
            *to = bytes(std::array::from_fn(|i| c[i] * k + old[i] * keep));
        }
    })
}

impl<'a> Raster<'a> {
    fn new(width: u32, height: u32, ts: Transform, store: &'a mut Store, clock: Clock) -> Self {
        let area = Area {
            x0: 0,
            y0: 0,
            x1: width as i32,
            y1: height as i32,
        };
        Self {
            sheets: vec![(
                Sheet {
                    area,
                    data: vec![[0; 4]; area.len()],
                },
                CompositeMode::SrcOver,
            )],
            clips: vec![Clip { area, mask: None }],
            transforms: vec![ts],
            masks: Vec::new(),
            store,
            clock,
            spare: area.len().saturating_mul(SPARE).max(LEAST_SPARE),
        }
    }

    fn ts(&self) -> Transform {
        self.transforms
            .last()
            .copied()
            .unwrap_or(Transform::IDENTITY)
    }

    fn clip(&self) -> Clip {
        self.clips.last().cloned().unwrap_or(Clip {
            area: Area {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            },
            mask: None,
        })
    }

    fn take(&mut self, bytes: usize) -> Result<(), String> {
        self.clock.check()?;
        self.spare = self.spare.checked_sub(bytes).ok_or(
            "clipped areas or coloured letters with many layers take too much memory; \
             use fewer pixels per inch",
        )?;
        Ok(())
    }

    /// Draws the content of a tile, if the brush is one.
    fn tile(&mut self, brush: &Brush) -> Result<Option<Rc<Drawn>>, String> {
        let Brush::Own { ts, tile } = brush else {
            return Ok(None);
        };
        let Some(frame) = &tile.frame else {
            return Ok(None);
        };
        let ts = self.ts().pre_concat(*ts);
        let size = frame.size;
        // Twice as fine as the page, so that it stays sharp where its pixels
        // and those of the page do not meet.
        let mut w = (size.w * ts.sx.hypot(ts.ky) * 2.0).clamp(1.0, 1.0e5);
        let mut h = (size.h * ts.kx.hypot(ts.sy) * 2.0).clamp(1.0, 1.0e5);
        let over = (w * h / MAX_TILE_PIXELS).sqrt();
        if over > 1.0 {
            (w, h) = ((w / over).max(1.0), (h / over).max(1.0));
        }
        let (w, h) = (w.round() as u32, h.round() as u32);
        let key = (Arc::as_ptr(tile) as usize, w as usize, h as usize);
        if let Some(drawn) = self.store.tiles.get(&key) {
            return Ok(Some(drawn.clone()));
        }
        let ts = Transform::scale(f64::from(w) / size.w, f64::from(h) / size.h);
        let mut raster = Raster::new(w, h, ts, self.store, self.clock);
        draw::content(&mut raster, frame, self.clock)?;
        let drawn = Rc::new(Drawn {
            pixels: finish(raster, w as usize, h as usize)?,
            _tile: tile.clone(),
        });
        if self.store.tiles.len() >= MAX_TILES {
            self.store.tiles.clear();
        }
        self.store.tiles.insert(key, drawn.clone());
        Ok(Some(drawn))
    }

    /// Where the content of a tile stands if a large outline shows no more
    /// than one repetition of it, such as a page with writing behind its
    /// text. It is then drawn as it is, not as pixels of its own.
    fn seen_once<'b>(
        &self,
        path: &[PathItem],
        at: Transform,
        brush: &'b Brush,
    ) -> Option<(Transform, &'b Arc<Tile>)> {
        let Brush::Own { ts: inner, tile } = brush else {
            return None;
        };
        let ts = self.ts();
        let area = reached(path, ts.pre_concat(at))?.and(self.clip().area);
        if area.len() < 10_000 {
            return None;
        }
        let size = tile.frame.as_ref()?.size;
        let to = ts.pre_concat(*inner);
        let (back, scale) = (to.invert()?, stretch(to).max(1.0e-9));
        let (x0, y0) = (f64::from(area.x0), f64::from(area.y0));
        let (x1, y1) = (f64::from(area.x1), f64::from(area.y1));
        let cells = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| {
            let p = back.apply(Point::new(x, y));
            // The area is a pixel wider than the outline.
            let whole = |v: f64, slack: f64| {
                if (v - v.round()).abs() < slack {
                    v.round()
                } else {
                    v
                }
            };
            let slack = 1.01 / scale;
            (
                whole(p.x / size.w, slack / size.w),
                whole(p.y / size.h, slack / size.h),
            )
        });
        let first = cells.map(|(x, y)| (x.floor(), y.floor()));
        let (col, row) = first
            .iter()
            .fold((f64::MAX, f64::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
        cells
            .iter()
            .all(|(x, y)| *x <= col + 1.0 && *y <= row + 1.0)
            .then(|| {
                let to = Transform::translate(col * size.w, row * size.h);
                (inner.pre_concat(to), tile)
            })
    }

    fn fill(
        &mut self,
        path: &[PathItem],
        at: Transform,
        even_odd: bool,
        brush: &Brush,
    ) -> Result<(), String> {
        let ts = self.ts();
        if let Some((inner, tile)) = self.seen_once(path, at, brush)
            && let Some(frame) = &tile.frame
        {
            let mut path = path.to_vec();
            draw::map(&mut path, at);
            self.begin(Transform::IDENTITY, Some(&path), even_odd)?;
            self.begin(inner, None, false)?;
            let clock = self.clock;
            draw::content(self, frame, clock)?;
            self.end();
            self.end();
            return Ok(());
        }
        let own = self.tile(brush)?;
        let Some(shade) = shade(brush, ts, own.as_deref()) else {
            return Ok(());
        };
        let clip = self.clip();
        let mut edges = Edges::new(clip.area);
        edges.path(path, ts.pre_concat(at));
        let sheet = self.sheets.last_mut();
        paint(sheet, &clip, self.clock, edges, even_odd, &shade)
    }

    fn stroke(&mut self, path: &[PathItem], at: Transform, line: &Line) -> Result<(), String> {
        let ts = self.ts();
        let own = self.tile(&line.1)?;
        let Some(shade) = shade(&line.1, ts, own.as_deref()) else {
            return Ok(());
        };
        let clip = self.clip();
        let mut edges = Edges::new(clip.area);
        let mut pen = line.0.clone();
        if pen.thickness > 0.0 {
            pen.thickness = pen.thickness.max(THINNEST / stretch(ts).max(1.0e-9));
        }
        stroke_pieces(path, at, &pen, ts, self.clock, &mut |ring| edges.ring(ring))?;
        let sheet = self.sheets.last_mut();
        paint(sheet, &clip, self.clock, edges, false, &shade)
    }

    /// Starts a layer that is later mixed with what is below as one.
    fn push_layer(&mut self, mode: CompositeMode) -> Result<(), String> {
        let area = self.clip().area;
        self.take(area.len() * size_of::<Pixel>())?;
        self.sheets.push((
            Sheet {
                area,
                data: vec![[0; 4]; area.len()],
            },
            mode,
        ));
        Ok(())
    }

    fn pop_layer(&mut self, opacity: f32) -> Result<(), String> {
        if self.sheets.len() < 2 {
            return Ok(());
        }
        let Some((top, mode)) = self.sheets.pop() else {
            return Ok(());
        };
        self.spare += top.area.len() * size_of::<Pixel>();
        let clip = self.clip();
        let Some((below, _)) = self.sheets.last_mut() else {
            return Ok(());
        };
        for y in top.area.y0..top.area.y1 {
            if y % 64 == 0 {
                self.clock.check()?;
            }
            for x in top.area.x0..top.area.x1 {
                let k = clip.cover(x, y) * opacity;
                let Some(s) = top.data.get(top.area.at(x, y)) else {
                    continue;
                };
                let at = below.area.at(x, y);
                let Some(to) = below.data.get_mut(at) else {
                    continue;
                };
                let old = unit(*to);
                let new = composite(mode, unit(*s), old);
                *to = bytes(std::array::from_fn(|i| new[i] * k + old[i] * (1.0 - k)));
            }
        }
        Ok(())
    }

    fn steps(&mut self, steps: &[Step], at: Transform) -> Result<(), String> {
        self.clock.check()?;
        self.begin(at, None, false)?;
        // Layers need no more room than the glyph.
        let mut around: Option<Area> = None;
        for step in steps {
            if let Step::Fill { path, .. } = step
                && let Some(part) = reached(path, self.ts())
            {
                around = Some(around.map_or(part, |a| a.or(part)));
            }
        }
        if let (Some(around), Some(clip)) = (around, self.clips.last_mut()) {
            clip.area = clip.area.and(around);
        }
        for step in steps {
            match step {
                Step::Fill { clips, path, brush } => {
                    for clip in clips {
                        self.begin(Transform::IDENTITY, Some(clip), false)?;
                    }
                    self.fill(path, Transform::IDENTITY, false, brush)?;
                    for _ in clips {
                        self.end();
                    }
                }
                Step::Begin(mode) => self.push_layer(*mode)?,
                Step::End => self.pop_layer(1.0)?,
            }
        }
        self.end();
        Ok(())
    }
}

/// The way of mixing colours in the terms of this module.
pub fn mode_of(mix: Mix) -> CompositeMode {
    use CompositeMode as M;
    match mix {
        Mix::Normal => M::SrcOver,
        Mix::Multiply => M::Multiply,
        Mix::Screen => M::Screen,
        Mix::Overlay => M::Overlay,
        Mix::Darken => M::Darken,
        Mix::Lighten => M::Lighten,
        Mix::ColorDodge => M::ColorDodge,
        Mix::ColorBurn => M::ColorBurn,
        Mix::HardLight => M::HardLight,
        Mix::SoftLight => M::SoftLight,
        Mix::Difference => M::Difference,
        Mix::Exclusion => M::Exclusion,
        Mix::Hue => M::HslHue,
        Mix::Saturation => M::HslSaturation,
        Mix::Color => M::HslColor,
        Mix::Luminosity => M::HslLuminosity,
    }
}

/// How bright a colour is, as the PDF format and CSS have it.
fn light(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// How far the parts of a colour lie apart.
fn range(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

/// The colour made as bright as asked.
fn with_light(c: [f32; 3], to: f32) -> [f32; 3] {
    let by = to - light(c);
    let c = c.map(|v| v + by);
    let l = light(c);
    let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if low < 0.0 && l > low {
        c.map(|v| l + (v - l) * l / (l - low))
    } else if high > 1.0 && high > l {
        c.map(|v| l + (v - l) * (1.0 - l) / (high - l))
    } else {
        c
    }
}

/// The colour with its parts as far apart as asked.
fn with_range(c: [f32; 3], to: f32) -> [f32; 3] {
    let low = c[0].min(c[1]).min(c[2]);
    let span = range(c);
    if span <= 0.0 {
        return [0.0; 3];
    }
    c.map(|v| (v - low) * to / span)
}

/// Mixes a pixel with the one below it. Colours are multiplied by opacity.
pub fn composite(mode: CompositeMode, s: Rgba, b: Rgba) -> Rgba {
    use CompositeMode as M;
    let (sa, ba) = (s[3], b[3]);
    let sum = |fs: f32, fb: f32| std::array::from_fn(|i| s[i] * fs + b[i] * fb);
    let blend = |f: &dyn Fn(f32, f32) -> f32| -> Rgba {
        let plain = |v: f32, a: f32| if a > 0.0 { (v / a).min(1.0) } else { 0.0 };
        let mut out = [0.0; 4];
        for i in 0..3 {
            let mixed = f(plain(b[i], ba), plain(s[i], sa)).clamp(0.0, 1.0);
            out[i] = s[i] * (1.0 - ba) + b[i] * (1.0 - sa) + sa * ba * mixed;
        }
        out[3] = sa + ba - sa * ba;
        out
    };
    let hard = |b: f32, s: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            let s = 2.0 * s - 1.0;
            b + s - b * s
        }
    };
    match mode {
        M::Clear => [0.0; 4],
        M::Src => s,
        M::Dest => b,
        M::DestOver => sum(1.0 - ba, 1.0),
        M::SrcIn => sum(ba, 0.0),
        M::DestIn => sum(0.0, sa),
        M::SrcOut => sum(1.0 - ba, 0.0),
        M::DestOut => sum(0.0, 1.0 - sa),
        M::SrcAtop => sum(ba, 1.0 - sa),
        M::DestAtop => sum(1.0 - ba, sa),
        M::Xor => sum(1.0 - ba, 1.0 - sa),
        M::Plus => sum(1.0, 1.0).map(|v: f32| v.min(1.0)),
        M::Screen => blend(&|b, s| b + s - b * s),
        M::Overlay => blend(&|b, s| hard(s, b)),
        M::Darken => blend(&|b, s| b.min(s)),
        M::Lighten => blend(&|b, s| b.max(s)),
        M::ColorDodge => blend(&|b, s| {
            if b <= 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }),
        M::ColorBurn => blend(&|b, s| {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }),
        M::HardLight => blend(&hard),
        M::SoftLight => blend(&|b, s| {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }),
        M::Difference => blend(&|b, s| (b - s).abs()),
        M::Exclusion => blend(&|b, s| b + s - 2.0 * b * s),
        M::Multiply => blend(&|b, s| b * s),
        M::HslHue | M::HslSaturation | M::HslColor | M::HslLuminosity => {
            let plain = |v: Rgba, a: f32| -> [f32; 3] {
                std::array::from_fn(|i| if a > 0.0 { (v[i] / a).min(1.0) } else { 0.0 })
            };
            let (pb, ps) = (plain(b, ba), plain(s, sa));
            let mixed = match mode {
                M::HslHue => with_light(with_range(ps, range(pb)), light(pb)),
                M::HslSaturation => with_light(with_range(pb, range(ps)), light(pb)),
                M::HslColor => with_light(ps, light(pb)),
                _ => with_light(pb, light(ps)),
            };
            let mut out = [0.0; 4];
            for i in 0..3 {
                out[i] = s[i] * (1.0 - ba) + b[i] * (1.0 - sa) + sa * ba * mixed[i];
            }
            out[3] = sa + ba - sa * ba;
            out
        }
        _ => sum(1.0, 1.0 - sa),
    }
}

/// The area of an outline if it is a rectangle along whole pixels.
fn whole_rect(path: &[PathItem], ts: Transform) -> Option<Area> {
    let [
        PathItem::Move(a),
        PathItem::Line(b),
        PathItem::Line(c),
        PathItem::Line(d),
        PathItem::Close,
    ] = path
    else {
        return None;
    };
    let [a, b, c, d] = [a, b, c, d].map(|p| ts.apply(*p));
    let same = |x: f64, y: f64| (x - y).abs() < 0.01;
    let upright = (same(a.y, b.y) && same(b.x, c.x) && same(c.y, d.y) && same(d.x, a.x))
        || (same(a.x, b.x) && same(b.y, c.y) && same(c.x, d.x) && same(d.y, a.y));
    let sides = [a.x.min(c.x), a.y.min(c.y), a.x.max(c.x), a.y.max(c.y)];
    let whole = sides.iter().all(|v| v.abs() < 1.0e8 && same(*v, v.round()));
    (upright && whole).then(|| {
        let [x0, y0, x1, y1] = sides.map(|v| v.round() as i32);
        Area { x0, y0, x1, y1 }
    })
}

impl Surface for Raster<'_> {
    fn begin(
        &mut self,
        ts: Transform,
        clip: Option<&[PathItem]>,
        even_odd: bool,
    ) -> Result<(), String> {
        let ts = self.ts().pre_concat(ts);
        self.transforms.push(ts);
        let now = self.clip();
        let next = match clip {
            None => now,
            Some(path) => {
                if let Some(area) = whole_rect(path, ts) {
                    Clip {
                        area: now.area.and(area),
                        mask: now.mask,
                    }
                } else {
                    self.clock.check()?;
                    let mut edges = Edges::new(now.area);
                    edges.path(path, ts);
                    // Only the rows and columns the outline reaches.
                    let mut area = now.area;
                    if let Some(part) = reached(path, ts) {
                        area = area.and(part);
                    } else {
                        area.x1 = area.x0;
                        area.y1 = area.y0;
                    }
                    self.take(area.len())?;
                    let mut mask = vec![0_u8; area.len()];
                    edges.scan(even_odd, self.clock, |y, x0, cover| {
                        if y < area.y0 || y >= area.y1 {
                            return;
                        }
                        for (x, v) in (x0..).zip(cover) {
                            if x >= area.x0
                                && x < area.x1
                                && let Some(to) = mask.get_mut(area.at(x, y))
                            {
                                *to = (v * now.cover(x, y) * 255.0).round() as u8;
                            }
                        }
                    })?;
                    Clip {
                        area,
                        mask: Some((area, Rc::new(mask))),
                    }
                }
            }
        };
        self.clips.push(next);
        Ok(())
    }

    fn end(&mut self) {
        self.transforms.pop();
        if let Some(Clip {
            mask: Some((_, mask)),
            ..
        }) = self.clips.pop()
            && let Ok(mask) = Rc::try_unwrap(mask)
        {
            self.spare += mask.len();
        }
    }

    fn begin_mask(&mut self) -> Result<(), String> {
        let mut clip = self.clip();
        clip.mask = None;
        self.clips.push(clip);
        self.push_layer(CompositeMode::SrcOver)
    }

    fn end_mask(&mut self, alpha: bool) -> Result<(), String> {
        self.clips.pop();
        let Some((sheet, _)) = (self.sheets.len() > 1).then(|| self.sheets.pop()).flatten() else {
            return Ok(());
        };
        let area = sheet.area;
        self.spare += area.len() * size_of::<Pixel>();
        self.take(area.len())?;
        let now = self.clip();
        let mut mask = vec![0_u8; area.len()];
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let at = area.at(x, y);
                if let (Some(c), Some(to)) = (sheet.data.get(at), mask.get_mut(at)) {
                    let c = unit(*c);
                    // The colours are multiplied by the opacity already.
                    let seen = if alpha {
                        c[3]
                    } else {
                        0.2125 * c[0] + 0.7154 * c[1] + 0.0721 * c[2]
                    };
                    *to = (seen * now.cover(x, y) * 255.0).round() as u8;
                }
            }
        }
        self.masks.push(Clip {
            area,
            mask: Some((area, Rc::new(mask))),
        });
        Ok(())
    }

    fn begin_layer(&mut self, effect: &Effect) -> Result<(), String> {
        let outer = if effect.mask.is_some() {
            self.masks.pop().unwrap_or_else(|| self.clip())
        } else {
            self.clip()
        };
        // What is cut off is cut off once, when the layer is laid down.
        let inner = Clip {
            area: outer.area,
            mask: None,
        };
        self.clips.push(outer);
        self.push_layer(mode_of(effect.mix))?;
        self.clips.push(inner);
        Ok(())
    }

    fn end_layer(&mut self, effect: &Effect) -> Result<(), String> {
        self.clips.pop();
        self.pop_layer(effect.opacity.clamp(0.0, 1.0) as f32)?;
        if let Some(Clip {
            mask: Some((_, mask)),
            ..
        }) = self.clips.pop()
            && let Ok(mask) = Rc::try_unwrap(mask)
        {
            self.spare += mask.len();
        }
        Ok(())
    }

    fn path(
        &mut self,
        path: &[PathItem],
        at: Transform,
        even_odd: bool,
        fill: Option<&Brush>,
        stroke: Option<&Line>,
    ) -> Result<(), String> {
        if let Some(brush) = fill {
            self.fill(path, at, even_odd, brush)?;
        }
        if let Some(line) = stroke {
            self.stroke(path, at, line)?;
        }
        Ok(())
    }

    fn text(
        &mut self,
        at: Point,
        run: &TextRun,
        fill: &Brush,
        stroke: Option<&Line>,
    ) -> Result<(), String> {
        let color = match fill {
            Brush::Solid(c) => *c,
            _ => run.fill.color().to_rgba(),
        };
        for (id, pen) in draw::pens(run) {
            let p = at + pen;
            let place =
                Transform::translate(p.x, p.y).pre_concat(Transform::scale(run.size, run.size));
            if !self.ts().pre_concat(place).is_drawable() {
                continue;
            }
            let art = self.store.glyphs.art(&run.font, id, color);
            match &*art {
                Art::Outline(path) if path.is_empty() => {}
                Art::Outline(path) => self.path(path, place, false, Some(fill), stroke)?,
                Art::Steps(steps) => self.steps(steps, place)?,
                Art::Picture(picture, inner) => {
                    let size = Size::new(f64::from(picture.width), f64::from(picture.height));
                    self.picture(picture, place.pre_concat(*inner), size, true, None)?;
                }
            }
        }
        Ok(())
    }

    fn picture(
        &mut self,
        picture: &Arc<Picture>,
        at: Transform,
        size: Size,
        smooth: bool,
        _alt: Option<&str>,
    ) -> Result<(), String> {
        let ts = self.ts().pre_concat(at);
        let clip = self.clip();
        if !(size.w > 0.0 && size.h > 0.0) || !ts.is_drawable() || clip.area.len() == 0 {
            return Ok(());
        }
        self.clock.check()?;
        // Pixels of the picture for each that is drawn, along its two sides.
        let wide = f64::from(picture.width) / (size.w * ts.sx.hypot(ts.ky));
        let high = f64::from(picture.height) / (size.h * ts.kx.hypot(ts.sy));
        let (pixels, level) = self.store.pixels(picture, wide.min(high))?;
        let (pw, ph) = (pixels.width as f64, pixels.height as f64);
        let shrunk = f64::from(1_u32 << level);
        // How many places are looked at along each side of a drawn pixel.
        let looks = |v: f64| (v / shrunk * 1.5).ceil().clamp(1.0, 8.0);
        let (nx, ny) = (looks(wide), looks(high));
        let Some(back) = ts
            .pre_concat(Transform::scale(size.w / pw, size.h / ph))
            .invert()
        else {
            return Ok(());
        };
        let soft = smooth || wide.min(high) > 1.0;
        let (w, h) = (pixels.width as i64, pixels.height as i64);
        let get = |x: i64, y: i64| {
            let at = y.clamp(0, h - 1) * w + x.clamp(0, w - 1);
            unit(pixels.data.get(at as usize).copied().unwrap_or_default())
        };
        let look = |p: Point| -> Rgba {
            if !soft {
                return get(p.x.floor() as i64, p.y.floor() as i64);
            }
            let (x, y) = (p.x - 0.5, p.y - 0.5);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let (a, b) = (get(x0, y0), get(x0 + 1, y0));
            let (c, d) = (get(x0, y0 + 1), get(x0 + 1, y0 + 1));
            std::array::from_fn(|i| {
                let top = a[i] + (b[i] - a[i]) * fx;
                let low = c[i] + (d[i] - c[i]) * fx;
                top + (low - top) * fy
            })
        };
        // The places are spread along the sides of the picture's pixels.
        let shade: Shade = Box::new(move |x, y| {
            let p = back.apply(Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
            let (n, m) = (nx as u32, ny as u32);
            if n == 1 && m == 1 {
                return look(p);
            }
            let mut sum = [0.0_f32; 4];
            for i in 0..n {
                for j in 0..m {
                    let dx = ((f64::from(i) + 0.5) / nx - 0.5) * wide / shrunk;
                    let dy = ((f64::from(j) + 0.5) / ny - 0.5) * high / shrunk;
                    let c = look(Point::new(p.x + dx, p.y + dy));
                    for (s, c) in sum.iter_mut().zip(c) {
                        *s += c;
                    }
                }
            }
            sum.map(|v| v / (n * m) as f32)
        });
        let mut edges = Edges::new(clip.area);
        edges.path(&rect_path(size), ts);
        let sheet = self.sheets.last_mut();
        paint(sheet, &clip, self.clock, edges, false, &shade)
    }
}

/// The pixels an outline reaches.
fn reached(path: &[PathItem], ts: Transform) -> Option<Area> {
    let mut path = path.to_vec();
    draw::map(&mut path, ts);
    let (a, b) = crate::curve::bounds(&path)?;
    if ![a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite()) {
        return None;
    }
    let whole = |v: f64| v.clamp(-1.0e9, 1.0e9) as i32;
    Some(Area {
        x0: whole(a.x.floor()),
        y0: whole(a.y.floor()),
        x1: whole(b.x.ceil()),
        y1: whole(b.y.ceil()),
    })
}

/// Draws a page with so many pixels for each inch.
pub fn draw_page(
    page: &Page,
    ppi: f64,
    white: bool,
    max_pixels: u64,
    store: &mut Store,
    clock: Clock,
) -> Result<Pixels, String> {
    let scale = ppi / 72.0;
    let size = page.frame.size;
    let side = |v: f64| (v * scale - 0.01).ceil().max(1.0);
    let (w, h) = (side(size.w), side(size.h));
    if !(w * h <= max_pixels as f64 && w < 1.0e6 && h < 1.0e6) {
        return Err(format!(
            "a page would have {w} by {h} pixels; the limit is {max_pixels} together. Use fewer pixels per inch"
        ));
    }
    let mut raster = Raster::new(
        w as u32,
        h as u32,
        Transform::scale(scale, scale),
        store,
        clock,
    );
    if white && let Some((sheet, _)) = raster.sheets.first_mut() {
        sheet.data.fill([255; 4]);
    }
    draw::page(&mut raster, page, clock)?;
    finish(raster, w as usize, h as usize)
}

fn finish(mut raster: Raster, width: usize, height: usize) -> Result<Pixels, String> {
    let (sheet, _) = raster.sheets.pop().ok_or("nothing was drawn")?;
    Ok(Pixels {
        width,
        height,
        data: sheet.data,
    })
}

/// Draws a part of a frame with this many pixels.
pub fn draw_frame(
    frame: &crate::frame::Frame,
    at: Point,
    size: Size,
    (w, h): (u32, u32),
    clock: Clock,
) -> Result<Pixels, String> {
    let mut store = Store::default();
    let ts = Transform::scale(f64::from(w) / size.w, f64::from(h) / size.h)
        .pre_concat(Transform::translate(-at.x, -at.y));
    let mut raster = Raster::new(w, h, ts, &mut store, clock);
    draw::content(&mut raster, frame, clock)?;
    finish(raster, w as usize, h as usize)
}

/// Draws a coloured glyph for places that cannot mix its layers: a picture
/// with a side of four times the font size, beginning 1.5 to the left of and
/// 2.5 above the start of the baseline.
pub fn draw_glyph(steps: &[Step], clock: Clock) -> Result<Pixels, String> {
    const SIDE: u32 = 1024;
    let mut store = Store::default();
    let em = f64::from(SIDE) / 4.0;
    let ts = Transform::scale(em, em).pre_concat(Transform::translate(1.5, 2.5));
    let mut raster = Raster::new(SIDE, SIDE, ts, &mut store, clock);
    raster.steps(steps, Transform::IDENTITY)?;
    finish(raster, SIDE as usize, SIDE as usize)
}
