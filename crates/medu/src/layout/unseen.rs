//! Finds text that is in the document but cannot be seen on the page: outside
//! of it, cut off, see-through, too small, or of the colour of the paper.
//!
//! Mostly that is a mistake, such as a column that got too long. It is also how
//! somebody puts words into a document that people do not notice and programs
//! that read the file do.

use crate::frame::{Frame, Item, Page, TextRun};
use crate::geom::{Color, Point, Size, Transform};
use crate::paint::Paint;

/// Text below this size, in points, is not read by anybody.
const SMALLEST: f64 = 1.0;
/// The most notes of one kind.
const NOTES: usize = 4;
/// How often text is compared with what lies under it, in a whole document.
const COMPARISONS: usize = 3_000_000;
/// The most things in drawings that are looked at, in a whole document.
const DRAWN: usize = 2_000_000;
/// How deep groups are followed.
const DEPTH: usize = 256;

/// A box by two corners.
#[derive(Debug, Clone, Copy)]
struct Area {
    from: Point,
    to: Point,
}

impl Area {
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

    fn touches(self, other: Self) -> bool {
        !self.cut(other).is_empty()
    }
}

/// Why a text is not seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Outside,
    CutOff,
    SeeThrough,
    Small,
    Paper,
}

impl Why {
    const ALL: [Self; 5] = [
        Self::Outside,
        Self::CutOff,
        Self::SeeThrough,
        Self::Small,
        Self::Paper,
    ];

    fn says(self) -> &'static str {
        match self {
            Self::Outside => "stands outside of the page",
            Self::CutOff => "lies in a part that is cut off",
            Self::SeeThrough => "is see-through",
            Self::Small => "is smaller than one point",
            Self::Paper => "has the colour of the paper",
        }
    }
}

struct Search {
    page: usize,
    /// The colour of the paper, if it is one colour.
    paper: Option<Color>,
    /// Where something was painted on this page so far.
    painted: Vec<Area>,
    left: usize,
    /// How many more things in drawings are looked at.
    drawn: usize,
    /// What was found: the reason, the first page, the first words, and how
    /// many pieces there are.
    found: Vec<(Why, usize, String)>,
    counts: [usize; Why::ALL.len()],
}

/// Notes on text that cannot be seen.
pub fn notes(pages: &[Page]) -> Vec<String> {
    let mut search = Search {
        page: 0,
        paper: None,
        painted: Vec::new(),
        left: COMPARISONS,
        drawn: DRAWN,
        found: Vec::new(),
        counts: [0; Why::ALL.len()],
    };
    for (i, page) in pages.iter().enumerate() {
        search.page = i + 1;
        search.paper = match &page.fill {
            None => Some(Color::WHITE),
            Some(Paint::Solid(color)) if color.alpha() >= 1.0 => Some(*color),
            Some(_) => None,
        };
        search.painted.clear();
        let size = page.frame.size;
        let all = Area {
            from: Point::ZERO,
            to: Point::new(size.w, size.h),
        };
        search.frame(&page.frame, Transform::IDENTITY, all, all, 0);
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

impl Search {
    fn frame(&mut self, frame: &Frame, ts: Transform, page: Area, seen: Area, depth: usize) {
        if depth > DEPTH {
            return;
        }
        for (at, item) in &frame.items {
            let ts = ts.pre_concat(Transform::translate(at.x, at.y));
            match item {
                Item::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    let mut seen = seen;
                    if let Some(clip) = &group.clip {
                        seen = match crate::curve::bounds(clip) {
                            Some((from, to)) => seen.cut(Area::of(from, to, ts)),
                            None => Area {
                                from: Point::ZERO,
                                to: Point::ZERO,
                            },
                        };
                    }
                    self.frame(&group.frame, ts, page, seen, depth + 1);
                }
                Item::Text(run) => self.text(run, ts, page, seen),
                Item::Shape(shape) => {
                    let filled = shape.fill.as_ref().is_some_and(|fill| !self.is_paper(fill));
                    if filled && let Some((from, to)) = crate::curve::bounds(&shape.path) {
                        self.painted.push(Area::of(from, to, ts));
                    }
                }
                Item::Image(image) => {
                    let Size { w, h } = image.size;
                    let area = Area::of(Point::ZERO, Point::new(w, h), ts);
                    // The letters of a drawing are text like any other.
                    match &image.picture.drawing {
                        Some(drawing) if self.drawn >= drawing.items => {
                            self.drawn -= drawing.items;
                            let own = drawing.frame.size;
                            if own.w > 0.0 && own.h > 0.0 {
                                let ts = ts.pre_concat(Transform::scale(w / own.w, h / own.h));
                                self.frame(&drawing.frame, ts, page, seen.cut(area), depth + 1);
                            }
                        }
                        _ => self.painted.push(area),
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether a paint is the colour of the paper, or none at all.
    fn is_paper(&self, paint: &Paint) -> bool {
        let Paint::Solid(color) = paint else {
            return false;
        };
        let near = |a: Color, b: Color| {
            let (a, b) = (a.to_rgba(), b.to_rgba());
            (0..3).all(|i| (a[i] - b[i]).abs() < 0.02)
        };
        color.alpha() <= 0.01 || self.paper.is_some_and(|paper| near(*color, paper))
    }

    fn text(&mut self, run: &TextRun, ts: Transform, page: Area, seen: Area) {
        if run.text.chars().all(char::is_whitespace) {
            return;
        }
        // Letters reach about this far above and below their line.
        let area = Area::of(
            Point::new(0.0, -0.8 * run.size),
            Point::new(run.width().max(0.01), 0.25 * run.size),
            ts,
        );
        let scale = (ts.sx * ts.sy - ts.kx * ts.ky).abs().sqrt();
        let outlined = run
            .stroke
            .as_ref()
            .is_some_and(|s| !self.is_paper(&s.paint));
        let clear = matches!(&run.fill, Paint::Solid(color) if color.alpha() <= 0.01);
        let why = if !area.touches(page) {
            Why::Outside
        } else if !area.touches(seen) {
            Why::CutOff
        } else if run.size * scale < SMALLEST {
            Why::Small
        } else if outlined {
            return;
        } else if clear {
            Why::SeeThrough
        } else if self.is_paper(&run.fill) && !self.lies_on_something(area) {
            Why::Paper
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

    /// Whether something was painted where a text stands. Once that was asked
    /// too often the answer is yes.
    fn lies_on_something(&mut self, area: Area) -> bool {
        if self.left < self.painted.len() {
            return true;
        }
        self.left -= self.painted.len();
        self.painted.iter().any(|p| p.touches(area))
    }
}
