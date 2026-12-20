//! What can be seen in a field of a form, as far as that can be told without
//! reading it like a person: its letters, whether something else is drawn than
//! letters and frames, whether there is a tick, and which entries are marked.

use hayro_interpret::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Stroke, StrokeOpts};

/// The most bytes of letters that are kept for a field.
const MAX_LETTERS: usize = 1 << 20;
/// The most pieces of outlines that a field is judged with. Frames and ticks
/// have a few.
const MAX_PIECES: usize = 4000;
/// How near to the side of a field a frame stays at most, in points. Lines of
/// two points with a bevel of two are the widest that programs offer.
const FRAME: f64 = 4.3;

/// A letter and where it is.
struct Letter {
    text: String,
    around: Rect,
    /// Where its line runs.
    line: f64,
    /// Which of nine places in it are hidden.
    hidden: u16,
}

/// An outline on the page that is filled, or drawn with lines.
pub struct Mark<'p> {
    pub path: &'p BezPath,
    /// How wide its lines are, or `None` for an area.
    pub line: Option<f64>,
    pub even_odd: bool,
    /// Its colour, if it has only one.
    pub color: Option<[f32; 3]>,
}

/// One of them that is kept until the field is complete.
struct Piece {
    path: BezPath,
    /// Half of the width of its lines.
    line: Option<f64>,
    even_odd: bool,
    color: Option<[f32; 3]>,
    around: Rect,
}

/// What is drawn in a field, or over it.
pub struct Watch {
    /// Where it stands on the page.
    area: Rect,
    letters: Vec<Letter>,
    /// How many bytes these are.
    size: usize,
    pieces: Vec<Piece>,
    /// How many pieces of outlines these have.
    count: usize,
    has_picture: bool,
    /// Whether all letters have a meaning.
    pub is_known: bool,
    /// Whether there was too much to look at all of it.
    pub is_large: bool,
    /// Whether something is drawn besides letters, frames and what lies behind
    /// them, and whether only where a list opens.
    pub draws_more: bool,
    pub draws_button: bool,
    /// Whether something is drawn that could be a tick.
    pub is_ticked: bool,
    /// Areas that mark one of several entries.
    marks: Vec<Rect>,
}

impl Watch {
    /// `area` is the box of the look, and `place` the way from it to the page.
    pub fn new(area: Rect, place: Affine) -> Self {
        Self {
            area: place.transform_rect_bbox(area.abs()),
            letters: Vec::new(),
            size: 0,
            pieces: Vec::new(),
            count: 0,
            has_picture: false,
            is_known: true,
            is_large: false,
            draws_more: false,
            draws_button: false,
            is_ticked: false,
            marks: Vec::new(),
        }
    }

    /// A letter was drawn. `around` is where its outline lies, `line` where the
    /// line runs that it stands on, and `seen` what can be seen of the page.
    pub fn letter(&mut self, text: Option<String>, around: Rect, line: f64, seen: Rect) {
        let blank = text
            .as_ref()
            .is_some_and(|t| t.chars().all(|c| c.is_whitespace() || c.is_control()));
        if !blank && !seen.contains(around.center()) {
            return;
        }
        let Some(text) = text else {
            self.is_known = false;
            return;
        };
        if self.size > MAX_LETTERS {
            self.is_large = true;
            return;
        }
        self.size += text.len() + 1;
        self.letters.push(Letter {
            text,
            around,
            line,
            hidden: 0,
        });
    }

    /// A picture was drawn.
    pub fn picture(&mut self, around: Rect, seen: Rect) {
        self.has_picture |= !around.intersect(seen).is_zero_area();
    }

    /// Something else was drawn.
    pub fn draw(&mut self, drawn: &Mark<'_>, seen: Rect) {
        let around = drawn.path.bounding_box().intersect(seen);
        if around.width() < 0.0 || around.height() < 0.0 {
            return;
        }
        self.count += drawn.path.elements().len();
        if self.count > MAX_PIECES {
            self.is_large = true;
            return;
        }
        self.pieces.push(Piece {
            path: drawn.path.clone(),
            line: drawn.line.map(|w| w / 2.0),
            even_odd: drawn.even_odd,
            color: drawn.color,
            around,
        });
    }

    /// Something that hides what lies below was drawn, in this field or in one
    /// that came later. `left` is how much may still be compared.
    pub fn cover(&mut self, path: &BezPath, even_odd: bool, around: Rect, left: &mut usize) {
        if self.letters.is_empty() || around.intersect(self.area).is_zero_area() {
            return;
        }
        for letter in &mut self.letters {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.is_large = true;
                return;
            }
            if letter.around.intersect(around).is_zero_area() {
                continue;
            }
            for i in 0..9u8 {
                let part = |n: u8| (f64::from(n) + 0.5) / 3.0;
                let at = Point::new(
                    letter.around.x0 + letter.around.width() * part(i % 3),
                    letter.around.y0 + letter.around.height() * part(i / 3),
                );
                if around.contains(at) {
                    *left = left.saturating_sub(path.elements().len());
                    letter.hidden |= u16::from(is_inside(path, even_odd, at)) << i;
                }
            }
        }
        // Nobody can read what is left of it.
        self.letters.retain(|l| l.hidden.count_ones() < 6);
    }

    /// Judges what was drawn in the field. Only letters are still looked at
    /// afterwards.
    pub fn finish(&mut self) {
        let pieces = std::mem::take(&mut self.pieces);
        self.is_ticked = self.has_picture || self.has_tick(&pieces);
        self.draws_more = self.has_picture;
        for piece in &pieces {
            // White behind some letters is no drawing.
            let is_white = piece.line.is_none() && piece.color.is_some_and(|c| light(c) > 0.85);
            for part in parts(&piece.path) {
                let around = part.bounding_box().intersect(piece.around);
                let wide = around.width() / self.area.width().max(1e-6);
                let high = around.height() / self.area.height().max(1e-6);
                if !is_white && around.width().min(around.height()) > 2.0 && wide.min(high) < 0.9 {
                    self.marks.push(around);
                }
                if is_white && is_straight(&part) || self.is_frame(&part, around) {
                    continue;
                }
                // Where programs draw the sign that a list opens.
                let button = (self.area.height() * 1.3).clamp(10.0, 24.0);
                if around.x0 >= self.area.x1 - button && around.width() < button {
                    self.draws_button = true;
                } else {
                    self.draws_more = true;
                }
            }
        }
    }

    /// Whether a part of an outline belongs to a frame, or lies behind all.
    fn is_frame(&self, part: &BezPath, around: Rect) -> bool {
        let area = self.area;
        if around.width().max(around.height()) < 1.5 {
            return true;
        }
        let wide = around.width() / area.width().max(1e-6);
        let high = around.height() / area.height().max(1e-6);
        let straight = is_straight(part);
        if straight && wide.max(high) >= 0.85 || turns_once(part) && wide.min(high) >= 0.85 {
            return true;
        }
        if is_bevel(part) && wide.min(high) >= 0.4 {
            return true;
        }
        // Between the places of letters there may be short lines that stand on
        // the side of the field.
        let gap = (area.y1 - around.y1).min(around.y0 - area.y0);
        let near = (area.height() * 0.15).max(2.6);
        if straight && around.width() < 1.0 && gap <= near {
            return true;
        }
        let side = |long: f64| FRAME.min(long * 0.3);
        let inner = area.inset((-side(area.width()), -side(area.height())));
        points(part, 8).iter().all(|p| !inner.contains(*p))
    }

    /// Whether something in a box is a tick, a cross or a dot: something that
    /// differs from what is behind it, and reaches its middle.
    fn has_tick(&self, pieces: &[Piece]) -> bool {
        if !self.letters.is_empty() || !self.is_known {
            let blank = |l: &Letter| l.text.trim().is_empty();
            if !self.is_known || !self.letters.iter().all(blank) {
                return true;
            }
        }
        let Some(all) = pieces.iter().map(|p| p.around).reduce(|a, b| a.union(b)) else {
            return false;
        };
        let middle = all.center();
        let small = all.width().min(all.height());
        let near = small * 0.1;
        let mut ground = Some([1.0f32; 3]);
        for piece in pieces {
            if is_bevel(&piece.path) {
                continue;
            }
            let straight = is_straight(&piece.path);
            let reaches = match piece.line {
                None => [
                    (0.0, 0.0),
                    (near, near),
                    (near, -near),
                    (-near, near),
                    (-near, -near),
                ]
                .into_iter()
                .any(|by| is_inside(&piece.path, piece.even_odd, middle + by)),
                Some(half) => {
                    let all = parts(&piece.path);
                    let reach = near + half.min(near);
                    let is_near =
                        |p: &BezPath| points(p, 32).iter().any(|q| q.distance(middle) <= reach);
                    // A tick goes around the middle, but not as a circle does.
                    let goes_around = |p: &BezPath| {
                        let b = p.bounding_box();
                        let b = b.inset((-b.width() * 0.2, -b.height() * 0.2));
                        let nearest = points(p, 32)
                            .iter()
                            .map(|q| q.distance(middle))
                            .fold(f64::INFINITY, f64::min);
                        !is_straight(p)
                            && !is_closed(p)
                            && b.contains(middle)
                            && nearest < small * 0.25
                    };
                    all.iter().any(|p| is_near(p) || goes_around(p))
                }
            };
            if !reaches {
                continue;
            }
            let differs = match (piece.color, ground) {
                (Some(a), Some(b)) => a.iter().zip(b).any(|(a, b)| (a - b).abs() > 0.1),
                _ => true,
            };
            let share = (piece.around.width().min(piece.around.height())) / small.max(1e-6);
            let is_ground = piece.line.is_none()
                && (straight || turns_once(&piece.path))
                && share >= 0.5
                && piece.color.is_none_or(|c| light(c) > 0.5);
            if is_ground {
                ground = piece.color;
            } else if differs {
                return true;
            }
        }
        false
    }

    /// Its text in the order in which it is drawn.
    pub fn text(&self) -> String {
        self.letters.iter().map(|l| l.text.as_str()).collect()
    }

    /// The text of each line that is marked, as far as the marks reach. `None`
    /// if nothing is marked.
    pub fn marked(&self) -> Option<Vec<String>> {
        if self.marks.is_empty() {
            return None;
        }
        let mut lines: Vec<(f64, String)> = Vec::new();
        for letter in &self.letters {
            let at = letter.around.center();
            if !self.marks.iter().any(|m| m.contains(at)) {
                continue;
            }
            match lines.last_mut() {
                Some((line, text)) if (*line - letter.line).abs() < 1.0 => {
                    text.push_str(&letter.text);
                }
                _ => lines.push((letter.line, letter.text.clone())),
            }
        }
        Some(lines.into_iter().map(|l| l.1).collect())
    }
}

/// The area that lines cover. Those with many pieces are taken as they are.
pub fn area_of_line(path: &BezPath, wide: f64) -> Option<BezPath> {
    (wide > 1.0 && path.elements().len() <= 200).then(|| {
        let style = Stroke::new(wide.min(1e5)).with_caps(hayro_interpret::kurbo::Cap::Butt);
        hayro_interpret::kurbo::stroke(path.iter(), &style, &StrokeOpts::default(), 0.2)
    })
}

fn is_inside(path: &BezPath, even_odd: bool, at: Point) -> bool {
    let times = path.winding(at);
    if even_odd { times % 2 != 0 } else { times != 0 }
}

fn light([r, g, b]: [f32; 3]) -> f32 {
    r * 0.3 + g * 0.59 + b * 0.11
}

/// The outlines that one is made of.
fn parts(path: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = Vec::new();
    for e in path.elements() {
        match (e, out.last_mut()) {
            (PathEl::MoveTo(_), _) | (_, None) => {
                let mut part = BezPath::new();
                if let PathEl::MoveTo(p) = e {
                    part.move_to(*p);
                } else {
                    part.move_to(e.end_point().unwrap_or_default());
                }
                out.push(part);
            }
            (e, Some(part)) => part.push(*e),
        }
    }
    out.retain(|p| p.elements().len() > 1);
    out
}

/// Points on an outline, so many to each of its lines.
fn points(path: &BezPath, each: u8) -> Vec<Point> {
    use hayro_interpret::kurbo::ParamCurve;
    path.segments()
        .take(MAX_PIECES)
        .flat_map(|s| (0..=each).map(move |i| s.eval(f64::from(i) / f64::from(each))))
        .collect()
}

/// Whether an outline has only lines along the sides of the page.
fn is_straight(path: &BezPath) -> bool {
    path.segments().all(|s| match s {
        hayro_interpret::kurbo::PathSeg::Line(l) => {
            (l.p1.x - l.p0.x).abs() < 0.05 || (l.p1.y - l.p0.y).abs() < 0.05
        }
        _ => false,
    })
}

/// Whether an outline is the light or the dark half of a frame that seems to
/// stand out: two bars that meet in a corner, with their ends cut aslant.
fn is_bevel(path: &BezPath) -> bool {
    let (mut straight, mut aslant, mut empty) = (0, 0, 0);
    for s in path.segments().take(8) {
        let hayro_interpret::kurbo::PathSeg::Line(l) = s else {
            return false;
        };
        let (w, h) = ((l.p1.x - l.p0.x).abs(), (l.p1.y - l.p0.y).abs());
        if w.max(h) < 0.05 {
            empty += 1;
            continue;
        }
        if w.min(h) < 0.05 {
            straight += 1;
        } else if (w - h).abs() < 0.3 * w.max(h) {
            aslant += 1;
        } else {
            return false;
        }
    }
    // In a low field one side can have no length, and the last side of an area
    // need not be written.
    (straight == 4 || straight == 3 && empty == 1)
        && (aslant == 2 || aslant == 1 && !is_closed(path))
}

/// Whether an outline ends where it began.
fn is_closed(path: &BezPath) -> bool {
    let first = path.elements().first().and_then(PathEl::end_point);
    let last = path.elements().last();
    matches!(last, Some(PathEl::ClosePath))
        || first
            .zip(last.and_then(PathEl::end_point))
            .is_some_and(|(a, b)| a.distance(b) < 0.1)
}

/// Whether an outline is closed and turns in one way only, such as a circle.
fn turns_once(path: &BezPath) -> bool {
    let ends = path
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_)));
    if ends.count() != 1 || !is_closed(path) {
        return false;
    }
    let mut all = points(path, 4);
    all.dedup_by(|a, b| a.distance(*b) < 0.01);
    if all.len() < 4 {
        return false;
    }
    let turn = |i: usize| {
        let at = |i: usize| all[i % all.len()];
        (at(i + 1) - at(i)).cross(at(i + 2) - at(i + 1))
    };
    let turns = || (0..all.len()).map(turn);
    turns().all(|t| t > -0.01) || turns().all(|t| t < 0.01)
}
