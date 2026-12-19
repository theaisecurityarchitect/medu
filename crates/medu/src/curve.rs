//! Outlines drawn from points: polygons, curves, and the path notation
//! known from SVG.

use serde_json::{Value, json};

use crate::decode::{Cx, Decode, Defs};
use crate::frame::PathItem;
use crate::geom::{Point, Rel, Size};

/// Numbers in a path notation beyond this are refused.
const MAX_NUMBER: f64 = 1.0e5;

/// A point whose parts are lengths or percentages of the room there is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelPoint(pub Rel, pub Rel);

impl RelPoint {
    fn at(self, font_size: f64, base: Size) -> Point {
        Point::new(
            self.0.resolve(font_size, base.w),
            self.1.resolve(font_size, base.h),
        )
    }
}

impl Decode for RelPoint {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Array(a) if a.len() == 2 => {
                let x = cx.index(0, |cx| Rel::decode(&a[0], cx));
                let y = cx.index(1, |cx| Rel::decode(&a[1], cx));
                Some(Self(x?, y?))
            }
            _ => {
                cx.expected("a point as [x, y]", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "type": "array", "items": Rel::schema(defs), "minItems": 2, "maxItems": 2 })
    }
}

/// A control point that may be left to the previous segment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Control {
    /// Continues the previous segment without a corner.
    Auto,
    /// This point.
    At(RelPoint),
}

impl Control {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        if v.as_str() == Some("auto") {
            return Some(Self::Auto);
        }
        RelPoint::decode(v, cx).map(Self::At)
    }
}

/// What one step of a curve does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StepKind {
    /// Starts a new outline.
    Move(RelPoint),
    /// A straight line.
    Line(RelPoint),
    /// A curve with one control point.
    Quad(RelPoint, Option<Control>),
    /// A curve with a control point at each end.
    Cubic(RelPoint, Option<Control>, Option<RelPoint>),
    /// Back to the start, straight or without a corner.
    Close {
        /// Whether the way back is a curve.
        smooth: bool,
    },
}

/// One step of a curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    /// What it does.
    pub kind: StepKind,
    /// Whether points are seen from where the last step ended.
    pub relative: bool,
}

const STEP_KEYS: &[&str] = &[
    "move", "line", "quad", "cubic", "close", "control", "from", "to", "relative",
];

impl Decode for Step {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(m) = v else {
            cx.expected("a step such as {\"line\": [x, y]}", v);
            return None;
        };
        let mains: Vec<&str> = STEP_KEYS[..5]
            .iter()
            .copied()
            .filter(|k| m.contains_key(*k))
            .collect();
        let [main] = mains[..] else {
            cx.error(
                "a step has exactly one of move, line, quad, cubic and close",
                None,
            );
            return None;
        };
        let extra: &[&str] = match main {
            "quad" => &["control", "relative"],
            "cubic" => &["from", "to", "relative"],
            "close" => &[],
            _ => &["relative"],
        };
        let mut sound = true;
        for key in m.keys() {
            if key != main && !extra.contains(&key.as_str()) {
                let shown: String = key.chars().take(64).collect();
                cx.error(
                    format!("\"{shown}\" is not known in a {main} step"),
                    crate::decode::suggest(&shown, extra),
                );
                sound = false;
            }
        }
        let relative = match m.get("relative") {
            Some(r) => cx.key("relative", |cx| bool::decode(r, cx))?,
            None => false,
        };
        let control = |cx: &mut Cx, key: &str| -> Option<Option<Control>> {
            match m.get(key) {
                Some(c) => cx.key(key, |cx| Control::decode(c, cx)).map(Some),
                None => Some(None),
            }
        };
        let kind = cx.key(main, |cx| {
            let v = &m[main];
            if main == "close" {
                return match v {
                    Value::Bool(true) => Some(StepKind::Close { smooth: false }),
                    Value::String(s) if s == "straight" => Some(StepKind::Close { smooth: false }),
                    Value::String(s) if s == "smooth" => Some(StepKind::Close { smooth: true }),
                    _ => {
                        cx.expected("true, \"straight\" or \"smooth\"", v);
                        None
                    }
                };
            }
            let p = RelPoint::decode(v, cx)?;
            Some(match main {
                "move" => StepKind::Move(p),
                "line" => StepKind::Line(p),
                "quad" => StepKind::Quad(p, None),
                _ => StepKind::Cubic(p, None, None),
            })
        })?;
        let kind = match kind {
            StepKind::Quad(p, _) => StepKind::Quad(p, control(cx, "control")?),
            StepKind::Cubic(p, ..) => {
                let from = control(cx, "from")?;
                let to = match m.get("to") {
                    Some(t) => Some(cx.key("to", |cx| RelPoint::decode(t, cx))?),
                    None => None,
                };
                StepKind::Cubic(p, from, to)
            }
            k => k,
        };
        sound.then_some(Self { kind, relative })
    }

    fn schema(defs: &mut Defs) -> Value {
        let p = RelPoint::schema(defs);
        let c = json!({ "anyOf": [p, { "const": "auto" }] });
        let step = |main: &str, v: &Value, extra: Vec<(&str, &Value)>| {
            let mut props = serde_json::Map::new();
            props.insert(main.into(), v.clone());
            for (k, v) in extra {
                props.insert(k.into(), v.clone());
            }
            json!({ "type": "object", "properties": props, "required": [main], "additionalProperties": false })
        };
        let rel = json!({ "type": "boolean", "description": "Whether points are seen from where the last step ended." });
        let close = json!({ "enum": [true, "straight", "smooth"] });
        json!({
            "oneOf": [
                step("move", &p, vec![("relative", &rel)]),
                step("line", &p, vec![("relative", &rel)]),
                step("quad", &p, vec![("control", &c), ("relative", &rel)]),
                step("cubic", &p, vec![("from", &c), ("to", &p), ("relative", &rel)]),
                step("close", &close, vec![]),
            ]
        })
    }
}

/// The outline of a curve element.
#[derive(Debug, Clone, PartialEq)]
pub enum CurvePath {
    /// Step by step.
    Steps(Vec<Step>),
    /// Read from a path notation, in points.
    Fixed(Vec<PathItem>),
}

impl Default for CurvePath {
    fn default() -> Self {
        Self::Steps(Vec::new())
    }
}

impl Decode for CurvePath {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Array(_) => Vec::<Step>::decode(v, cx).map(Self::Steps),
            Value::String(s) => match parse_svg_path(s) {
                Ok(items) => Some(Self::Fixed(items)),
                Err(e) => {
                    cx.error(e, None);
                    None
                }
            },
            _ => {
                cx.expected("an array of steps or a string such as \"M 0 0 L 10 10\"", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({
            "description": "The outline: an array of steps, or a string in the notation of SVG paths with numbers in points.",
            "anyOf": [
                { "type": "array", "items": Step::schema(defs) },
                { "type": "string" }
            ]
        })
    }
}

impl CurvePath {
    /// The finished outline.
    pub fn build(&self, font_size: f64, base: Size) -> Vec<PathItem> {
        let steps = match self {
            Self::Fixed(items) => return items.clone(),
            Self::Steps(steps) => steps,
        };
        let mut pen = Pen::default();
        for step in steps {
            let shift = if step.relative { pen.last } else { Point::ZERO };
            let at = |p: RelPoint| p.at(font_size, base) + shift;
            match step.kind {
                StepKind::Move(p) => pen.move_to(at(p)),
                StepKind::Line(p) => pen.line_to(at(p)),
                StepKind::Quad(p, control) => {
                    let end = at(p);
                    let c = match control {
                        Some(Control::At(c)) => at(c),
                        Some(Control::Auto) => pen.next_quad(),
                        None => end,
                    };
                    pen.quad_to(c, end);
                }
                StepKind::Cubic(p, from, to) => {
                    let end = at(p);
                    let a = match from {
                        Some(Control::At(c)) => at(c),
                        Some(Control::Auto) => pen.next_cubic,
                        None => pen.last,
                    };
                    pen.cubic_to(a, to.map_or(end, at), end);
                }
                StepKind::Close { smooth } => pen.close(smooth),
            }
        }
        pen.items
    }
}

fn scaled(p: Point, f: f64) -> Point {
    Point::new(p.x * f, p.y * f)
}

/// The point opposite to `c`, seen from `p`.
fn mirrored(p: Point, c: Point) -> Point {
    scaled(p, 2.0) - c
}

/// Draws an outline and remembers what later segments refer to.
#[derive(Default)]
struct Pen {
    items: Vec<PathItem>,
    start: Point,
    last: Point,
    /// Where a cubic curve that continues smoothly has its first control point.
    next_cubic: Point,
    /// The control point that continues into the first segment smoothly.
    into_start: Point,
    /// Whether the current outline has a segment.
    open: bool,
}

impl Pen {
    fn move_to(&mut self, p: Point) {
        // Written with the first segment: a move alone draws nothing.
        self.start = p;
        self.last = p;
        self.next_cubic = p;
        self.into_start = p;
        self.open = false;
    }

    fn begin(&mut self, first_control: Point) {
        if !self.open {
            self.items.push(PathItem::Move(self.start));
            self.into_start = mirrored(self.start, first_control);
            self.open = true;
        }
    }

    fn line_to(&mut self, p: Point) {
        self.begin(self.start);
        self.items.push(PathItem::Line(p));
        self.last = p;
        self.next_cubic = p;
    }

    /// The control point of a quadratic curve that continues smoothly.
    fn next_quad(&self) -> Point {
        scaled(self.next_cubic, 1.5) - scaled(self.last, 0.5)
    }

    fn quad_to(&mut self, c: Point, end: Point) {
        let third = |p: Point| scaled(p + scaled(c, 2.0), 1.0 / 3.0);
        self.cubic_to(third(self.last), third(end), end);
    }

    fn cubic_to(&mut self, a: Point, b: Point, end: Point) {
        self.begin(a);
        self.items.push(PathItem::Cubic(a, b, end));
        self.last = end;
        self.next_cubic = mirrored(end, b);
    }

    fn close(&mut self, smooth: bool) {
        if self.open {
            if smooth {
                self.cubic_to(self.next_cubic, self.into_start, self.start);
            }
            self.items.push(PathItem::Close);
        }
        self.move_to(self.start);
    }
}

/// The corners of the smallest box around an outline.
pub fn bounds(items: &[PathItem]) -> Option<(Point, Point)> {
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut add = |p: Point| {
        min = Point::new(min.x.min(p.x), min.y.min(p.y));
        max = Point::new(max.x.max(p.x), max.y.max(p.y));
    };
    let mut last = Point::ZERO;
    for item in items {
        match *item {
            PathItem::Move(p) | PathItem::Line(p) => {
                add(p);
                last = p;
            }
            PathItem::Cubic(a, b, c) => {
                add(c);
                // The furthest points of a curve are where it turns back.
                let turns = |p0: f64, p1: f64, p2: f64, p3: f64| {
                    let (qa, qb, qc) = (
                        p3 - 3.0 * p2 + 3.0 * p1 - p0,
                        2.0 * (p2 - 2.0 * p1 + p0),
                        p1 - p0,
                    );
                    if qa.abs() < 1.0e-9 {
                        return [-qc / qb, f64::NAN];
                    }
                    let root = (qb * qb - 4.0 * qa * qc).sqrt();
                    [(-qb + root) / (2.0 * qa), (-qb - root) / (2.0 * qa)]
                };
                let on = |t: f64| {
                    let u = 1.0 - t;
                    scaled(last, u * u * u)
                        + scaled(a, 3.0 * u * u * t)
                        + scaled(b, 3.0 * u * t * t)
                        + scaled(c, t * t * t)
                };
                for t in turns(last.x, a.x, b.x, c.x)
                    .into_iter()
                    .chain(turns(last.y, a.y, b.y, c.y))
                {
                    if t > 0.0 && t < 1.0 {
                        add(on(t));
                    }
                }
                last = c;
            }
            PathItem::Close => {}
        }
    }
    (min.x <= max.x).then_some((min, max))
}

/// How long an outline is, curves measured in short straight pieces.
pub fn length(items: &[PathItem]) -> f64 {
    const PIECES: u32 = 32;
    let (mut start, mut last, mut sum) = (Point::ZERO, Point::ZERO, 0.0);
    for item in items {
        let before = last;
        let mut to = |p: Point| {
            sum += (p.x - last.x).hypot(p.y - last.y);
            last = p;
        };
        match *item {
            PathItem::Move(p) => (start, last) = (p, p),
            PathItem::Line(p) => to(p),
            PathItem::Cubic(a, b, c) => {
                for i in 1..=PIECES {
                    let t = f64::from(i) / f64::from(PIECES);
                    let u = 1.0 - t;
                    to(scaled(before, u * u * u)
                        + scaled(a, 3.0 * u * u * t)
                        + scaled(b, 3.0 * u * t * t)
                        + scaled(c, t * t * t));
                }
            }
            PathItem::Close => to(start),
        }
    }
    sum
}

/// Stretches an outline.
pub fn stretch(items: &mut [PathItem], sx: f64, sy: f64) {
    each_point(items, |p| Point::new(p.x * sx, p.y * sy));
}

/// Moves an outline.
pub fn shift(items: &mut [PathItem], by: Point) {
    each_point(items, |p| p + by);
}

fn each_point(items: &mut [PathItem], to: impl Fn(Point) -> Point) {
    let f = |p: &mut Point| *p = to(*p);
    for item in items {
        match item {
            PathItem::Move(p) | PathItem::Line(p) => f(p),
            PathItem::Cubic(a, b, c) => {
                f(a);
                f(b);
                f(c);
            }
            PathItem::Close => {}
        }
    }
}

/// The outline of a polygon with equal sides that fits into a circle of this
/// diameter, standing on a side, moved to the top-left corner.
pub fn regular_polygon(sides: u32, diameter: f64) -> Vec<PathItem> {
    use std::f64::consts::PI;
    let n = f64::from(sides);
    let points: Vec<Point> = (0..sides)
        .map(|i| {
            let a = PI * (0.5 - 1.0 / n) + 2.0 * PI * f64::from(i) / n;
            Point::new(a.cos() * diameter / 2.0, a.sin() * diameter / 2.0)
        })
        .collect();
    let left = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let top = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    closed(points.into_iter().map(|p| p - Point::new(left, top)))
}

/// A closed outline through points.
pub fn closed(points: impl Iterator<Item = Point>) -> Vec<PathItem> {
    let mut items: Vec<PathItem> = points
        .enumerate()
        .map(|(i, p)| {
            if i == 0 {
                PathItem::Move(p)
            } else {
                PathItem::Line(p)
            }
        })
        .collect();
    if !items.is_empty() {
        items.push(PathItem::Close);
    }
    items
}

struct Scanner<'s> {
    bytes: &'s [u8],
    text: &'s str,
    pos: usize,
}

impl Scanner<'_> {
    fn skip(&mut self) {
        while let Some(b) = self.bytes.get(self.pos) {
            if b.is_ascii_whitespace() || *b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} expected at byte {} of the path", self.pos))
    }

    /// Whether another number follows.
    fn more(&mut self) -> bool {
        self.skip();
        matches!(
            self.bytes.get(self.pos),
            Some(b'0'..=b'9' | b'.' | b'-' | b'+')
        )
    }

    fn number(&mut self) -> Result<f64, String> {
        self.skip();
        let start = self.pos;
        let digits = |s: &mut Self| {
            let from = s.pos;
            while matches!(s.bytes.get(s.pos), Some(b'0'..=b'9')) {
                s.pos += 1;
            }
            s.pos > from
        };
        if matches!(self.bytes.get(self.pos), Some(b'-' | b'+')) {
            self.pos += 1;
        }
        let mut any = digits(self);
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            any |= digits(self);
        }
        if !any {
            self.pos = start;
            return self.fail("a number");
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            let back = self.pos;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'-' | b'+')) {
                self.pos += 1;
            }
            if !digits(self) {
                self.pos = back;
            }
        }
        match self.text[start..self.pos].parse::<f64>() {
            Ok(v) if v.abs() <= MAX_NUMBER => Ok(v),
            _ => Err(format!(
                "the number at byte {start} of the path is too large"
            )),
        }
    }

    /// A single 0 or 1, which may stand without a space after it.
    fn flag(&mut self) -> Result<bool, String> {
        self.skip();
        let flag = match self.bytes.get(self.pos) {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return self.fail("0 or 1"),
        };
        self.pos += 1;
        Ok(flag)
    }
}

/// Reads the notation SVG uses for outlines.
pub fn parse_svg_path(text: &str) -> Result<Vec<PathItem>, String> {
    let (items, error) = read_svg_path(text);
    error.map_or(Ok(items), Err)
}

/// Reads an outline up to the first mistake, and says what that is.
pub fn read_svg_path(text: &str) -> (Vec<PathItem>, Option<String>) {
    let mut pen = Pen::default();
    let error = draw_svg_path(text, &mut pen).err();
    (pen.items, error)
}

fn draw_svg_path(text: &str, pen: &mut Pen) -> Result<(), String> {
    let mut s = Scanner {
        bytes: text.as_bytes(),
        text,
        pos: 0,
    };
    // The kind of curve the last segment was; only such a one is continued.
    let mut previous = b' ';
    let mut first = true;
    loop {
        s.skip();
        let Some(&command) = s.bytes.get(s.pos) else {
            break;
        };
        let kind = command.to_ascii_uppercase();
        if !command.is_ascii_alphabetic() || first && kind != b'M' {
            return s.fail(if first {
                "the command M"
            } else {
                "a command such as M, L, C or Z"
            });
        }
        first = false;
        s.pos += 1;
        let relative = command.is_ascii_lowercase();
        if kind == b'Z' {
            pen.close(false);
            previous = kind;
            continue;
        }
        let mut kind = kind;
        loop {
            let from = if relative { pen.last } else { Point::ZERO };
            let point = |s: &mut Scanner| -> Result<Point, String> {
                Ok(Point::new(s.number()?, s.number()?) + from)
            };
            match kind {
                b'M' => pen.move_to(point(&mut s)?),
                b'L' => pen.line_to(point(&mut s)?),
                b'H' => pen.line_to(Point::new(s.number()? + from.x, pen.last.y)),
                b'V' => pen.line_to(Point::new(pen.last.x, s.number()? + from.y)),
                b'C' => {
                    let (a, b, c) = (point(&mut s)?, point(&mut s)?, point(&mut s)?);
                    pen.cubic_to(a, b, c);
                }
                b'S' => {
                    let a = if matches!(previous, b'C' | b'S') {
                        pen.next_cubic
                    } else {
                        pen.last
                    };
                    let (b, c) = (point(&mut s)?, point(&mut s)?);
                    pen.cubic_to(a, b, c);
                }
                b'Q' => {
                    let (c, end) = (point(&mut s)?, point(&mut s)?);
                    pen.quad_to(c, end);
                }
                b'T' => {
                    let c = if matches!(previous, b'Q' | b'T') {
                        pen.next_quad()
                    } else {
                        pen.last
                    };
                    let end = point(&mut s)?;
                    pen.quad_to(c, end);
                }
                b'A' => {
                    let (rx, ry, turn) = (s.number()?, s.number()?, s.number()?);
                    let (large, sweep) = (s.flag()?, s.flag()?);
                    let end = point(&mut s)?;
                    arc(pen, rx.abs(), ry.abs(), turn, large, sweep, end);
                }
                _ => {
                    return Err(format!(
                        "\"{}\" is not a path command; use M, L, H, V, C, S, Q, T, A or Z",
                        command as char
                    ));
                }
            }
            previous = kind;
            if !s.more() {
                break;
            }
            // Further points after a move are lines.
            if kind == b'M' {
                kind = b'L';
            }
        }
    }
    Ok(())
}

/// Draws a part of an ellipse up to `end` with cubic curves.
fn arc(pen: &mut Pen, rx: f64, ry: f64, turn: f64, large: bool, sweep: bool, end: Point) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let start = pen.last;
    if start == end {
        return;
    }
    if rx < 1.0e-9 || ry < 1.0e-9 {
        pen.line_to(end);
        return;
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    // Seen from the middle between both ends, with the ellipse upright.
    let half = scaled(start - end, 0.5);
    let x = cos * half.x + sin * half.y;
    let y = -sin * half.x + cos * half.y;
    // An ellipse that cannot reach both ends is made larger.
    let need = (x / rx).powi(2) + (y / ry).powi(2);
    let grow = need.max(1.0).sqrt();
    let (rx, ry) = (rx * grow, ry * grow);
    let (u, v) = (x / rx, y / ry);
    let d = u * u + v * v;
    let mut k = ((1.0 - d) / d).max(0.0).sqrt();
    if large == sweep {
        k = -k;
    }
    // The centre on the unit circle, and the angles of both ends.
    let (cu, cv) = (k * v, -k * u);
    let a0 = (v - cv).atan2(u - cu);
    let a1 = (-v - cv).atan2(-u - cu);
    let mut sweep_angle = a1 - a0;
    if sweep && sweep_angle < 0.0 {
        sweep_angle += TAU;
    } else if !sweep && sweep_angle > 0.0 {
        sweep_angle -= TAU;
    }
    let middle = scaled(start + end, 0.5);
    let place = |u: f64, v: f64| {
        let (x, y) = ((u + cu) * rx, (v + cv) * ry);
        Point::new(cos * x - sin * y, sin * x + cos * y) + middle
    };
    let parts = (sweep_angle.abs() / FRAC_PI_2 - 1.0e-9)
        .ceil()
        .clamp(1.0, 4.0);
    let step = sweep_angle / parts;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    for i in 0..parts as usize {
        let (s0, c0) = (a0 + step * i as f64).sin_cos();
        let (s1, c1) = (a0 + step * (i + 1) as f64).sin_cos();
        let to = if i + 1 == parts as usize {
            end
        } else {
            place(c1, s1)
        };
        pen.cubic_to(
            place(c0 - reach * s0, s0 + reach * c0),
            place(c1 + reach * s1, s1 - reach * c1),
            to,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_of(path: &str) -> [f64; 4] {
        let items = parse_svg_path(path).expect(path);
        let (a, b) = bounds(&items).expect("not empty");
        [a.x, a.y, b.x, b.y].map(|v| (v * 100.0).round() / 100.0)
    }

    #[test]
    fn paths_are_read() {
        assert_eq!(box_of("M0 0L10 0 10 20z"), [0.0, 0.0, 10.0, 20.0]);
        assert_eq!(box_of("m5,5h10v10h-10z"), [5.0, 5.0, 15.0, 15.0]);
        // Numbers may run into each other.
        assert_eq!(box_of("M.5.5-1-2"), [-1.0, -2.0, 0.5, 0.5]);
        assert_eq!(box_of("M0 0 1e1-1E0"), [0.0, -1.0, 10.0, 0.0]);
        // A quadratic curve reaches half way to its control point.
        assert_eq!(box_of("M0 0Q10 20 20 0"), [0.0, 0.0, 20.0, 10.0]);
        assert_eq!(box_of("M0 0Q10 20 20 0T40 0"), [0.0, -10.0, 40.0, 10.0]);
    }

    #[test]
    fn arcs_follow_the_circle() {
        // Half circles over and under the line, with and without spaces
        // around the flags.
        assert_eq!(box_of("M0 10A10 10 0 0 1 20 10"), [0.0, 0.0, 20.0, 10.0]);
        assert_eq!(box_of("M0 10a10 10 0 0020 0"), [0.0, 10.0, 20.0, 20.0]);
        // Three quarters of a circle: clockwise from the top to the left.
        assert_eq!(box_of("M10 0A10 10 0 1 1 0 10"), [0.0, 0.0, 20.0, 20.0]);
        // Too small a radius grows until it fits.
        assert_eq!(box_of("M0 0A1 1 0 0 1 20 0"), [0.0, -10.0, 20.0, 0.0]);
        // No radius is a line.
        assert_eq!(box_of("M0 0A0 5 0 0 1 20 0"), [0.0, 0.0, 20.0, 0.0]);
    }

    #[test]
    fn bad_paths_are_refused() {
        for bad in [
            "L 1 1",
            "M",
            "M 1",
            "M 1 1 X",
            "M 0 0 A 1 1 0 2 0 5 5",
            "5 5",
            "M 1e9 0",
            "M 0 0 Z 5",
            "M 0 0 é",
            "M - 1",
        ] {
            assert!(parse_svg_path(bad).is_err(), "{bad} was taken");
        }
        assert_eq!(parse_svg_path("").expect("empty"), []);
        assert_eq!(parse_svg_path("M 1 1").expect("no line"), []);
    }

    #[test]
    fn polygons_stand_on_a_side() {
        let items = regular_polygon(4, 10.0);
        let (a, b) = bounds(&items).expect("bounds");
        let side = 10.0 / 2f64.sqrt();
        assert!(a.x.abs() < 1e-9 && a.y.abs() < 1e-9);
        assert!((b.x - side).abs() < 1e-9 && (b.y - side).abs() < 1e-9);
    }
}
