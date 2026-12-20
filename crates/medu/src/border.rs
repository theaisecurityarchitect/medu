//! The outlines of boxes: rounded corners and borders that differ by side.
//!
//! The radius of a corner is that of the outer edge of the border, as in
//! Typst and CSS. Where two sides meet that look the same they are one shape;
//! others meet at the diagonal of the corner.

use crate::frame::{PathItem, Shape};
use crate::geom::{Abs, Corners, Point, Sides, Size, Stroke};
use crate::paint::Paint;

/// Which edge of the border an outline follows.
#[derive(Clone, Copy)]
enum Edge {
    Outer,
    Middle,
    Inner,
}

/// A corner seen from inside the box: `x` is the distance from the side
/// before it, `y` the distance from the side after it, clockwise.
#[derive(Clone, Copy, Default)]
struct Corner {
    radius: Abs,
    /// Half the thickness of the side before and of the one after.
    before: Abs,
    after: Abs,
}

/// A box with its corners, from the top left one clockwise. Side `i` (top,
/// right, bottom, left) runs from corner `i` to the next one.
pub struct Border {
    size: Size,
    corners: [Corner; 4],
    sides: [Option<Stroke>; 4],
}

/// Angles of a corner, as shares of the quarter circle.
const START: f64 = 0.0;
const HALF: f64 = 0.5;
const END: f64 = 1.0;

impl Border {
    /// The border of a box. The middle of the lines runs along its edge.
    pub fn new(size: Size, stroke: &Sides<Option<Stroke>>, radius: Corners<Abs>) -> Self {
        let sides = [
            stroke.top.clone(),
            stroke.right.clone(),
            stroke.bottom.clone(),
            stroke.left.clone(),
        ];
        let half = |i: usize| sides[i % 4].as_ref().map(|s| s.thickness / 2.0);
        let radii = [
            radius.top_left,
            radius.top_right,
            radius.bottom_right,
            radius.bottom_left,
        ];
        let most = size.w.min(size.h).max(0.0) / 2.0;
        let mut corners = [Corner::default(); 4];
        for (i, corner) in corners.iter_mut().enumerate() {
            let (before, after) = (half(i + 3), half(i));
            let thin = before.unwrap_or(0.0).min(after.unwrap_or(0.0));
            let radius = radii[i].clamp(0.0, most + thin);
            // A line that ends in a round corner keeps its thickness there.
            let other = |s: Option<Abs>| s.filter(|s| 2.0 * s < radius).unwrap_or(0.0);
            *corner = Corner {
                radius,
                before: before.unwrap_or(other(after)),
                after: after.unwrap_or(other(before)),
            };
        }
        Self {
            size,
            corners,
            sides,
        }
    }

    /// Appends the outline around corner `i` between two angles, with a
    /// straight line to where it begins.
    fn around(&self, path: &mut Vec<PathItem>, i: usize, edge: Edge, from: f64, to: f64) {
        let c = self.corners[i % 4];
        let out = match edge {
            Edge::Outer => -1.0,
            Edge::Middle => 0.0,
            Edge::Inner => 1.0,
        };
        let (w, h) = (self.size.w, self.size.h);
        let place = |x: Abs, y: Abs| match i % 4 {
            0 => Point::new(x, y),
            1 => Point::new(w - y, x),
            2 => Point::new(w - x, h - y),
            _ => Point::new(y, h - x),
        };
        let rx = c.radius - c.before * (1.0 + out);
        let ry = c.radius - c.after * (1.0 + out);
        let mut reach = |p: Point| {
            path.push(if path.is_empty() {
                PathItem::Move(p)
            } else {
                PathItem::Line(p)
            });
        };
        if c.radius <= 0.0 || rx <= 1e-9 || ry <= 1e-9 {
            reach(place(out * c.before, out * c.after));
            return;
        }
        let centre = (c.radius - c.before, c.radius - c.after);
        let quarter = std::f64::consts::FRAC_PI_2;
        let (a, b) = ((from * quarter).sin_cos(), (to * quarter).sin_cos());
        // The distance of the control points for this part of a circle.
        let k = 4.0 / 3.0 * ((to - from) * quarter / 4.0).tan();
        let at = |(sin, cos): (f64, f64), along: f64| {
            place(
                centre.0 - rx * (cos - along * sin),
                centre.1 - ry * (sin + along * cos),
            )
        };
        reach(at(a, 0.0));
        path.push(PathItem::Cubic(at(a, k), at(b, -k), at(b, 0.0)));
    }

    /// The whole outline at one edge. It begins after the first corner, which
    /// is where the pattern of a broken line begins.
    fn outline(&self, edge: Edge) -> Vec<PathItem> {
        let mut path = Vec::new();
        self.around(&mut path, 0, edge, START, END);
        if let Some(PathItem::Cubic(_, _, end)) = path.pop() {
            path = vec![PathItem::Move(end)];
            self.around(&mut path, 1, edge, START, END);
            self.around(&mut path, 2, edge, START, END);
            self.around(&mut path, 3, edge, START, END);
            self.around(&mut path, 4, edge, START, END);
        } else {
            path.clear();
            for i in 0..4 {
                self.around(&mut path, i, edge, START, END);
            }
        }
        path.push(PathItem::Close);
        path
    }

    /// The area inside the border, for content that is cut off.
    pub fn inside(&self) -> Vec<PathItem> {
        self.outline(Edge::Inner)
    }

    /// The background and the lines, in the order they are drawn.
    pub fn shapes(&self, fill: Option<Paint>) -> Vec<Shape> {
        let shape = |path, fill, stroke| Shape {
            path,
            fill,
            even_odd: false,
            stroke,
        };
        let [top, right, bottom, left] = &self.sides;
        let uniform = top == right && right == bottom && bottom == left;
        let solid = |s: &Option<Stroke>| s.as_ref().is_none_or(|s| s.dash.is_none());
        // A corner sharper than the line is thick has no middle to follow.
        let tight = |c: &Corner| c.radius > 0.0 && c.radius < c.before.max(c.after);
        if uniform && !(solid(top) && self.corners.iter().any(tight)) {
            if fill.is_none() && top.is_none() {
                return Vec::new();
            }
            return vec![shape(
                self.outline(Edge::Middle),
                fill,
                top.clone().map(Box::new),
            )];
        }
        let mut out = Vec::new();
        if fill.is_some() {
            out.push(shape(self.outline(Edge::Middle), fill, None));
        }
        // Whether the sides that meet in corner `i` look the same.
        let same = |i: usize| match (&self.sides[(i + 3) % 4], &self.sides[i % 4]) {
            (Some(a), Some(b)) => a.paint == b.paint && a.dash.is_none() && b.dash.is_none(),
            (None, None) => true,
            _ => false,
        };
        let Some(first) = (0..4).find(|i| !same(*i)) else {
            // One line all around that changes its thickness.
            if let Some(s) = top {
                let mut path = self.outline(Edge::Outer);
                let mut hole = Vec::new();
                for i in (0..4).rev() {
                    self.around(&mut hole, i, Edge::Inner, END, START);
                }
                hole.push(PathItem::Close);
                path.extend(hole);
                out.push(shape(path, Some(s.paint.clone()), None));
            }
            return out;
        };
        let mut bands = Vec::new();
        let mut start = first;
        while start < first + 4 {
            let end = (start + 1..).find(|i| !same(*i)).unwrap_or(start + 1);
            if let Some(stroke) = &self.sides[start % 4] {
                // Alone between sharp corners it is a line like any other,
                // with its own ends.
                let alone = |corner: usize, side: usize| {
                    self.sides[side % 4].is_none() && self.corners[corner % 4].radius <= 0.0
                };
                let line = end == start + 1 && alone(start, start + 3) && alone(end, end);
                let mut path = Vec::new();
                if line || stroke.dash.is_some() {
                    self.run(&mut path, start, end, Edge::Middle);
                    out.push(shape(path, None, Some(Box::new(stroke.clone()))));
                } else {
                    self.run(&mut path, start, end, Edge::Outer);
                    self.around(&mut path, end, Edge::Inner, HALF, START);
                    for i in (start + 1..end).rev() {
                        self.around(&mut path, i, Edge::Inner, END, START);
                    }
                    self.around(&mut path, start, Edge::Inner, END, HALF);
                    path.push(PathItem::Close);
                    bands.push(shape(path, Some(stroke.paint.clone()), None));
                }
            }
            start = end;
        }
        out.extend(bands);
        out
    }

    /// Appends the outline from the middle of one corner to that of another.
    fn run(&self, path: &mut Vec<PathItem>, start: usize, end: usize, edge: Edge) {
        self.around(path, start, edge, HALF, END);
        for i in start + 1..end {
            self.around(path, i, edge, START, END);
        }
        self.around(path, end, edge, START, HALF);
    }
}
