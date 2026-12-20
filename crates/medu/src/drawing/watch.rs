//! What can be seen in a field of a form, as far as that can be told without
//! reading it like a person: its letters, whether something else is drawn than
//! letters and frames, whether there is a tick, and which entries are marked.

use hayro_interpret::kurbo::{
    Affine, BezPath, PathEl, Point, Rect, Shape, Stroke, StrokeOpts, Vec2,
};

/// The most bytes of letters that are kept for a field.
const MAX_LETTERS: usize = 1 << 20;
/// The most pieces of outlines that a field is judged with. Frames and ticks
/// have a few.
const MAX_PIECES: usize = 4000;
/// How near to the side of a field a frame stays at most, in points. Lines of
/// two points with a bevel of two are the widest that programs offer.
const FRAME: f64 = 4.3;

/// The most boxes within a box that a tick is looked for in.
const MAX_BOXES: usize = 20;
/// Letters are looked at in so many places each way to see what hides them.
const GRID: u32 = 5;

/// A letter and where it is.
struct Letter {
    text: String,
    around: Rect,
    /// How far along its line it starts, and how far down the page this runs,
    /// both as the letters see it.
    at: Point,
    /// Which places in it are hidden.
    hidden: u32,
    /// How much of it shines through what lies over it.
    shines: f32,
}

/// A letter as it is drawn.
pub struct Letterform {
    /// What it stands for, if that is known.
    pub text: Option<String>,
    /// Where its outline lies.
    pub around: Rect,
    /// From the letter to the page, or only where it starts if its outline has
    /// ways of its own.
    pub place: Affine,
    pub is_drawn_freely: bool,
    /// How wide the lines are that it is drawn with.
    pub line: f64,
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
    /// Whether a letter that can be seen is cut off, is covered in part, or
    /// stands in a way in which it can pass for another one.
    pub is_cut: bool,
    pub is_covered: bool,
    pub is_odd: bool,
    /// Areas that mark one of several entries.
    marks: Vec<Rect>,
    /// Which way the letters run.
    along: Option<Vec2>,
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
            is_cut: false,
            is_covered: false,
            is_odd: false,
            marks: Vec::new(),
            along: None,
        }
    }

    /// A letter was drawn. `seen` is what can be seen of the page.
    pub fn letter(&mut self, glyph: Letterform, seen: Rect) {
        let Letterform { text, around, .. } = glyph;
        let start = glyph.place * Point::ZERO;
        let blank = text
            .as_ref()
            .is_some_and(|t| t.chars().all(|c| c.is_whitespace() || c.is_control()));
        let mut around = if blank {
            Rect::from_points(start, start)
        } else {
            around
        };
        if !blank {
            let left = around.intersect(seen);
            let share = |part: f64, all: f64| if all > 0.0 { part / all } else { 1.0 };
            let least =
                share(left.width(), around.width()).min(share(left.height(), around.height()));
            if left.width() < 0.0 || left.height() < 0.0 || least < 0.05 {
                return;
            }
            self.is_cut |= least < 0.7;
            if !seen.contains(around.center()) {
                return;
            }
            around = around.abs();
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
        // An accent of its own belongs to the letter it stands over.
        let is_accent = text.chars().all(|c| matches!(c, '\u{300}'..='\u{36f}'));
        if is_accent
            && !text.is_empty()
            && let Some(last) = self.letters.last_mut()
            && !last
                .around
                .inflate(2.0, 2.0)
                .intersect(around)
                .is_zero_area()
        {
            last.text.push_str(&text);
            return;
        }
        let [a, b, c, d, ..] = glyph.place.as_coeffs();
        let (mut way, up) = (Vec2::new(a, b), Vec2::new(c, d));
        let is_free = glyph.is_drawn_freely;
        if !blank {
            self.is_odd |= glyph.line > 0.15 * around.width().max(around.height());
            // Mirrored, upside down or aslant, some letters are others.
            let long = way.hypot();
            self.is_odd |= !is_free
                && (way.cross(up) > 0.0
                    || way.x < -0.5 * long
                    || way.x.abs().min(way.y.abs()) > 0.25 * long);
        }
        if is_free || way.hypot() < 1e-9 {
            way = self.along.unwrap_or(Vec2::new(1.0, 0.0));
        }
        let way = way / way.hypot();
        let along = *self.along.get_or_insert(way);
        self.is_odd |= !blank && along.dot(way) < 0.97;
        let start = start.to_vec2();
        self.letters.push(Letter {
            text,
            around,
            at: Point::new(start.dot(along), along.cross(start)),
            hidden: 0,
            shines: 1.0,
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
    /// that came later. `alpha` says how much of it, and `left` how much may
    /// still be compared.
    pub fn cover(
        &mut self,
        path: &BezPath,
        even_odd: bool,
        around: Rect,
        alpha: f32,
        left: &mut usize,
    ) {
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
            if alpha <= 0.5 {
                let middle = letter.around.center();
                if around.contains(middle) {
                    *left = left.saturating_sub(path.elements().len());
                    if is_inside(path, even_odd, middle) {
                        letter.shines *= 1.0 - alpha;
                    }
                }
                continue;
            }
            for i in 0..GRID * GRID {
                let part = |n: u32| (f64::from(n) + 0.5) / f64::from(GRID);
                let at = Point::new(
                    letter.around.x0 + letter.around.width() * part(i % GRID),
                    letter.around.y0 + letter.around.height() * part(i / GRID),
                );
                if letter.hidden & (1 << i) == 0 && around.contains(at) {
                    *left = left.saturating_sub(path.elements().len());
                    letter.hidden |= u32::from(is_inside(path, even_odd, at)) << i;
                }
            }
        }
        // Nobody can read what is left of it.
        self.letters
            .retain(|l| l.hidden.count_ones() * 3 < GRID * GRID * 2 && l.shines > 0.4);
    }

    /// Looks at the letters once all fields are drawn: puts them in the order
    /// in which they stand, and finds those that others or areas lie over.
    pub fn arrange(&mut self) {
        let is_blank = |l: &Letter| l.text.trim().is_empty();
        self.is_covered = self
            .letters
            .iter()
            .any(|l| (l.hidden != 0 || l.shines < 0.7) && !is_blank(l));
        let along = self.along.unwrap_or(Vec2::new(1.0, 0.0));
        let is_level = along.x.abs() > 0.7;
        let long = |r: Rect| if is_level { (r.x0, r.x1) } else { (r.y0, r.y1) };
        let tall = |r: Rect| if is_level { (r.y0, r.y1) } else { (r.x0, r.x1) };
        self.letters.sort_by(|a, b| a.at.y.total_cmp(&b.at.y));
        // Lines lie further apart than the letters in them.
        let mut lines: Vec<Vec<Letter>> = Vec::new();
        let mut last = f64::NEG_INFINITY;
        for letter in std::mem::take(&mut self.letters) {
            let (from, to) = tall(letter.around);
            let room = ((to - from) * 0.35).clamp(0.5, 4.0);
            match lines.last_mut() {
                Some(line) if letter.at.y - last <= room => line.push(letter),
                _ => lines.push(vec![letter]),
            }
            last = lines.last().and_then(|l| l.last()).map_or(last, |l| l.at.y);
        }
        for line in &mut lines {
            line.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
            let mut before: Option<&Letter> = None;
            for letter in line.iter() {
                if is_blank(letter) || letter.text.contains(is_loose) {
                    continue;
                }
                if let Some(before) = before {
                    let common = |a: (f64, f64), b: (f64, f64)| {
                        let least = (a.1 - a.0).min(b.1 - b.0);
                        (a.1.min(b.1) - a.0.max(b.0)) / least.max(1e-6)
                    };
                    self.is_odd |= common(long(before.around), long(letter.around)) > 0.7
                        && common(tall(before.around), tall(letter.around)) > 0.3;
                }
                before = Some(letter);
            }
        }
        self.letters = lines.into_iter().flatten().collect();
    }

    /// Judges what was drawn in the field. Only letters are still looked at
    /// afterwards.
    pub fn finish(&mut self) {
        let pieces = std::mem::take(&mut self.pieces);
        self.is_ticked = self.has_picture || self.has_tick(&pieces);
        self.draws_more = self.has_picture;
        // On a dark ground white is a colour like others.
        let mut is_dark = false;
        let (mut tiny, mut arrows) = (0, 0);
        for piece in &pieces {
            // White behind some letters is no drawing.
            let is_white = piece.line.is_none() && piece.color.is_some_and(is_pale);
            for part in parts(&piece.path) {
                let around = part.bounding_box().intersect(piece.around);
                let wide = around.width() / self.area.width().max(1e-6);
                let high = around.height() / self.area.height().max(1e-6);
                let is_edge = is_bevel(&part) && wide.min(high) >= 0.4 || self.is_edge(&part);
                if !is_white
                    && !is_edge
                    && around.width().min(around.height()) > 2.0
                    && wide.min(high) < 0.9
                {
                    self.marks.push(around);
                }
                if around.width().max(around.height()) < 0.3 {
                    tiny += 1;
                    self.draws_more |= tiny > 8;
                    continue;
                }
                if is_edge || self.is_frame(&part, around) {
                    is_dark |= !is_white && piece.line.is_none() && wide.min(high) >= 0.4;
                    continue;
                }
                if is_white && !is_dark && is_straight(&part) {
                    continue;
                }
                // Where programs draw the sign that a list opens: a triangle,
                // on an area that looks like a button.
                let button = (self.area.height() * 1.3).clamp(10.0, 24.0);
                let is_button = is_bevel(&part) || is_straight(&part) && part.elements().len() <= 6;
                let is_arrow = piece.line.is_none() && is_triangle(&part);
                arrows += usize::from(is_arrow);
                if around.x0 >= self.area.x1 - button
                    && around.width() < button
                    && (is_arrow && arrows == 1
                        || is_button && around.width() >= 6.0 && high >= 0.5)
                {
                    self.draws_button = true;
                } else {
                    self.draws_more = true;
                }
            }
        }
    }

    /// Whether all of a part of an outline stays near the sides of the field.
    fn is_edge(&self, part: &BezPath) -> bool {
        let side = |long: f64| FRAME.min(long * 0.3);
        let area = self.area;
        let inner = area.inset((-side(area.width()), -side(area.height())));
        points(part, 8).iter().all(|p| !inner.contains(*p))
    }

    /// Whether a part of an outline belongs to a frame, or lies behind all.
    fn is_frame(&self, part: &BezPath, around: Rect) -> bool {
        let area = self.area;
        let wide = around.width() / area.width().max(1e-6);
        let high = around.height() / area.height().max(1e-6);
        let straight = is_straight(part);
        if straight && wide.max(high) >= 0.85 || turns_once(part) && wide.min(high) >= 0.85 {
            return true;
        }
        // Between the places of letters there may be short lines that stand on
        // the side of the field.
        let gap = (area.y1 - around.y1).min(around.y0 - area.y0);
        let near = (area.height() * 0.15).max(2.6);
        straight && around.width() < 1.0 && gap <= near
    }

    /// Whether something in a box is a tick, a cross or a dot: something that
    /// differs from what is behind it, and reaches its middle.
    fn has_tick(&mut self, pieces: &[Piece]) -> bool {
        if !self.letters.is_empty() || !self.is_known {
            let blank = |l: &Letter| l.text.trim().is_empty();
            if !self.is_known || !self.letters.iter().all(blank) {
                return true;
            }
        }
        let Some(all) = pieces.iter().map(|p| p.around).reduce(|a, b| a.union(b)) else {
            return false;
        };
        // The box need not be as large as the field, and what is added beside
        // it has not to move its middle.
        let mut boxes = vec![all];
        let large = |p: &&Piece| {
            let is_white = p.line.is_none() && p.color.is_some_and(is_pale);
            !is_white && p.around.width().max(p.around.height()) >= 4.0
        };
        let main = pieces.iter().filter(large).map(|p| p.around);
        boxes.extend(main.reduce(|a, b| a.union(b)));
        for piece in pieces {
            for part in parts(&piece.path) {
                let around = part.bounding_box().intersect(piece.around);
                if around.width().min(around.height()) >= 5.0
                    && (is_closed(&part) || piece.line.is_none())
                    && !is_bevel(&part)
                    && !boxes.contains(&around)
                {
                    boxes.push(around);
                }
                if boxes.len() > MAX_BOXES {
                    self.is_large = true;
                    return true;
                }
            }
        }
        boxes.into_iter().any(|b| has_tick_in(pieces, b))
    }

    /// Its text in the order in which it stands there.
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
                Some((line, text)) if (*line - letter.at.y).abs() < 1.0 => {
                    text.push_str(&letter.text);
                }
                _ => lines.push((letter.at.y, letter.text.clone())),
            }
        }
        Some(lines.into_iter().map(|l| l.1).collect())
    }
}

/// Whether something is drawn in the middle of a box that is not its ground.
fn has_tick_in(pieces: &[Piece], all: Rect) -> bool {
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
                    !is_straight(p) && !is_closed(p) && b.contains(middle) && nearest < small * 0.25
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

/// Whether a colour is so near to white that it cannot be told from paper.
fn is_pale(color: [f32; 3]) -> bool {
    color.iter().all(|c| *c > 0.85)
}

/// Signs that may stand over others.
fn is_loose(c: char) -> bool {
    matches!(
        c,
        '`' | '^' | '~' | '\u{a8}' | '\u{af}' | '\u{b4}' | '\u{b8}' | '\u{2c6}'..='\u{2dd}'
            | '\u{300}'..='\u{36f}' | '\u{590}'..='\u{8ff}' | '\u{900}'..='\u{109f}'
            | '\u{1780}'..='\u{17ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'
    )
}

/// Whether an outline has three corners and no more.
fn is_triangle(path: &BezPath) -> bool {
    let is_line =
        |s: &hayro_interpret::kurbo::PathSeg| matches!(s, hayro_interpret::kurbo::PathSeg::Line(_));
    if path.elements().len() > 6 || !path.segments().all(|s| is_line(&s)) {
        return false;
    }
    let mut corners: Vec<Point> = Vec::new();
    for p in points(path, 1) {
        if corners.iter().all(|c| c.distance(p) > 0.05) {
            corners.push(p);
        }
    }
    corners.len() == 3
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
