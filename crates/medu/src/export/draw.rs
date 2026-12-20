//! What the pictures of pages have in common: the way through a page, and
//! what colours, gradients, patterns and glyphs come down to.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use harfrust::font::glyph::color::{Brush as FontBrush, ColorStop, Extend, PaintSink};
use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use read_fonts::types::{BoundingBox, GlyphId, Matrix};

pub use harfrust::font::glyph::color::CompositeMode;

use crate::curve;
use crate::font::Font;
use crate::frame::Page;
use crate::frame::{
    Destination, Effect, Frame, ImageItem, Item, PathItem, Shape, TextRun, ellipse_path, rect_path,
};
use crate::geom::{Color, Point, Size, Stroke, Transform};
use crate::image::{Drawing, ImageFormat, Picture};
pub use crate::paint::Spread;
use crate::paint::{
    Area, Gradient, GradientShape, Paint, PaintBase, Pattern, PatternKind, Placed, PlacedKind, Tile,
};

/// The most steps the drawing of one coloured glyph may have.
const MAX_GLYPH_STEPS: usize = 4096;
/// The most pieces its outlines may have together.
const MAX_GLYPH_PIECES: usize = 200_000;
/// The most glyphs remembered at once, and the most pieces they may have
/// together.
const MAX_GLYPHS: usize = 20_000;
const MAX_KEPT_PIECES: usize = 2_000_000;

/// Where something is painted: what is needed to fit a gradient or pattern.
pub struct Canvas {
    /// The way from the coordinates the surface is in to the page.
    pub to_page: Transform,
    /// The size of the page.
    pub page: Size,
    /// The item's origin in the coordinates the surface is in.
    pub origin: Point,
    /// The area of the item itself.
    pub own: Area,
}

impl Canvas {
    /// The painted area and the way from its top-left corner to the surface.
    pub fn fit(&self, base: PaintBase, area: Option<Area>) -> Option<(Transform, Size)> {
        let (ts, size) = match base {
            PaintBase::Page => (self.to_page.invert()?, self.page),
            PaintBase::Own => {
                let (at, size) = area.unwrap_or(self.own);
                let p = self.origin + at;
                (Transform::translate(p.x, p.y), size)
            }
        };
        // Something flat has no room for a change of colour.
        (ts.is_drawable()
            && size.w.is_finite()
            && size.h.is_finite()
            && size.w > 0.01
            && size.h > 0.01)
            .then_some((ts, size))
    }

    /// The area of an outline; `around` is added on all sides.
    pub fn of_path(path: &[PathItem], around: f64) -> Area {
        curve::bounds(path).map_or((Point::ZERO, Size::ZERO), |(a, b)| {
            (
                a - Point::new(around, around),
                Size::new(b.x - a.x + 2.0 * around, b.y - a.y + 2.0 * around),
            )
        })
    }
}

/// The two ends of a linear gradient over an area: far enough apart that the
/// first and the last colour each touch a corner, whatever the direction.
pub fn linear_ends(angle: crate::geom::Angle, size: Size) -> (Point, Point) {
    let (sin, cos) = angle.rad().sin_cos();
    let half = ((size.w * cos).abs() + (size.h * sin).abs()) / 2.0;
    let (cx, cy) = (size.w / 2.0, size.h / 2.0);
    (
        Point::new(cx - cos * half, cy - sin * half),
        Point::new(cx + cos * half, cy + sin * half),
    )
}

/// The piece of a pattern that is repeated: the length of its sides and the
/// outlines in it.
pub fn tile_of(p: &Pattern) -> (f64, Vec<(Vec<PathItem>, Color)>) {
    let side = if p.kind == PatternKind::Checks {
        2.0 * p.gap
    } else {
        p.gap
    };
    let rect = |x: f64, y: f64, w: f64, h: f64| {
        let mut path = rect_path(Size::new(w, h));
        curve::shift(&mut path, Point::new(x, y));
        path
    };
    let mut parts = Vec::new();
    if let Some(color) = p.background {
        parts.push((rect(0.0, 0.0, side, side), color));
    }
    let edge = (side - p.thickness) / 2.0;
    let drawn = match p.kind {
        PatternKind::Stripes => rect(0.0, edge, side, p.thickness),
        PatternKind::Grid => {
            // One outline, so that a see-through colour is not doubled where
            // the lines cross.
            let mut cross = rect(0.0, edge, side, p.thickness);
            cross.extend(rect(edge, 0.0, p.thickness, side));
            cross
        }
        PatternKind::Dots => {
            let mut dot = ellipse_path(Size::new(p.thickness, p.thickness));
            curve::shift(&mut dot, Point::new(edge, edge));
            dot
        }
        PatternKind::Checks => {
            let mut squares = rect(0.0, 0.0, p.gap, p.gap);
            squares.extend(rect(p.gap, p.gap, p.gap, p.gap));
            squares
        }
    };
    parts.push((drawn, p.color));
    (side, parts)
}

/// A colour as red, green, blue and opacity from 0 to 1.
pub type Rgba = [f32; 4];

/// What is painted with, with nothing left to look up. `ts` leads from the
/// coordinates of the brush to those of the surface.
#[derive(Debug, Clone, PartialEq)]
pub enum Brush {
    /// One colour.
    Solid(Rgba),
    /// Along a line.
    Linear {
        ts: Transform,
        from: Point,
        to: Point,
        stops: Vec<(f64, Rgba)>,
        spread: Spread,
    },
    /// Between two circles, the first usually inside the second.
    Radial {
        ts: Transform,
        from: (Point, f64),
        to: (Point, f64),
        stops: Vec<(f64, Rgba)>,
        spread: Spread,
    },
    /// Around the origin, clockwise from the x axis. The stops are shares of
    /// the way from `start` to `end`, both in turns.
    Conic {
        ts: Transform,
        start: f64,
        end: f64,
        stops: Vec<(f64, Rgba)>,
        spread: Spread,
    },
    /// A repeated drawing.
    Tile {
        ts: Transform,
        pattern: Arc<Pattern>,
    },
    /// Repeated content.
    Own { ts: Transform, tile: Arc<Tile> },
}

fn rgba(color: Color) -> Rgba {
    color.to_rgba().map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    })
}

/// What a paint is at its place.
pub fn brush_of(paint: &Paint, canvas: &Canvas) -> Brush {
    let varied = match paint {
        Paint::Solid(_) => None,
        Paint::Gradient(g, area) => canvas
            .fit(g.base, *area)
            .map(|(ts, size)| gradient_brush(g, ts, size)),
        Paint::Pattern(p, area) => canvas.fit(p.base, *area).map(|(ts, _)| Brush::Tile {
            ts: ts.pre_concat(Transform::rotate(p.angle)),
            pattern: p.clone(),
        }),
        Paint::Tile(t, area) => canvas.fit(t.base, *area).map(|(ts, _)| Brush::Own {
            ts: ts.pre_concat(Transform::rotate(t.angle)),
            tile: t.clone(),
        }),
        Paint::Placed(p) => Some(placed_brush(p, canvas.origin)),
    };
    varied.unwrap_or_else(|| Brush::Solid(rgba(paint.color())))
}

fn placed_brush(p: &Placed, origin: Point) -> Brush {
    let ts = Transform::translate(origin.x, origin.y).pre_concat(p.ts);
    let colors = |stops: &[(f64, Color)]| {
        stops
            .iter()
            .map(|(at, c)| (*at, rgba(*c)))
            .collect::<Vec<_>>()
    };
    match &p.kind {
        PlacedKind::Linear {
            from,
            to,
            stops,
            spread,
        } => Brush::Linear {
            ts,
            from: *from,
            to: *to,
            stops: colors(stops),
            spread: *spread,
        },
        PlacedKind::Radial {
            from,
            to,
            stops,
            spread,
        } => Brush::Radial {
            ts,
            from: *from,
            to: *to,
            stops: colors(stops),
            spread: *spread,
        },
        PlacedKind::Tile(tile) => Brush::Own {
            ts,
            tile: tile.clone(),
        },
    }
}

fn gradient_brush(g: &Gradient, ts: Transform, size: Size) -> Brush {
    let stops = g.on_screen().into_iter();
    let stops = stops.map(|(at, c)| (at, rgba(c))).collect();
    let spread = Spread::Pad;
    match &g.shape {
        GradientShape::Linear(angle) => {
            let (from, to) = linear_ends(*angle, size);
            Brush::Linear {
                ts,
                from,
                to,
                stops,
                spread,
            }
        }
        GradientShape::Radial {
            center,
            radius,
            focus,
            focus_radius,
        } => Brush::Radial {
            // Circles in a square stretched to the area.
            ts: ts.pre_concat(Transform::scale(size.w, size.h)),
            from: (Point::new(focus.0, focus.1), *focus_radius),
            to: (Point::new(center.0, center.1), *radius),
            stops,
            spread,
        },
        GradientShape::Conic { center, angle } => Brush::Conic {
            ts: ts
                .pre_concat(Transform::translate(center.0 * size.w, center.1 * size.h))
                .pre_concat(Transform::rotate(*angle)),
            start: 0.0,
            end: 1.0,
            stops,
            spread,
        },
    }
}

impl Brush {
    /// The same brush seen through another transformation.
    pub fn under(&self, outer: Transform) -> Self {
        let mut out = self.clone();
        match &mut out {
            Self::Solid(_) => {}
            Self::Linear { ts, .. }
            | Self::Radial { ts, .. }
            | Self::Conic { ts, .. }
            | Self::Own { ts, .. }
            | Self::Tile { ts, .. } => *ts = outer.pre_concat(*ts),
        }
        out
    }
}

/// One step of drawing a coloured glyph. The coordinates are in multiples of
/// the font size, with y pointing down.
#[derive(Debug, Clone)]
pub enum Step {
    /// Fills an outline within others.
    Fill {
        clips: Vec<Arc<Vec<PathItem>>>,
        path: Arc<Vec<PathItem>>,
        brush: Brush,
    },
    /// What follows is mixed with what is there as one.
    Begin(CompositeMode),
    /// The end of the last `Begin`.
    End,
}

/// What a glyph looks like, in multiples of the font size, y pointing down.
#[derive(Debug, Clone)]
pub enum Art {
    /// An outline in the colour of the text.
    Outline(Vec<PathItem>),
    /// A drawing in its own colours.
    Steps(Vec<Step>),
    /// A picture and where it goes.
    Picture(Arc<Picture>, Transform),
}

struct Pen {
    path: Vec<PathItem>,
    scale: f64,
    at: Point,
}

impl Pen {
    fn point(&self, x: f32, y: f32) -> Point {
        Point::new(f64::from(x) * self.scale, -f64::from(y) * self.scale)
    }
}

impl PathSink for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.point(x, y);
        self.path.push(PathItem::Move(self.at));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.at = self.point(x, y);
        self.path.push(PathItem::Line(self.at));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, to) = (self.point(cx0, cy0), self.point(x, y));
        let third = |a: Point, b: Point| {
            Point::new(a.x + (b.x - a.x) * 2.0 / 3.0, a.y + (b.y - a.y) * 2.0 / 3.0)
        };
        self.path
            .push(PathItem::Cubic(third(self.at, c), third(to, c), to));
        self.at = to;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.at = self.point(x, y);
        self.path.push(PathItem::Cubic(
            self.point(cx0, cy0),
            self.point(cx1, cy1),
            self.at,
        ));
    }

    fn close(&mut self) {
        self.path.push(PathItem::Close);
    }
}

/// The outline of a glyph in multiples of the font size, with y pointing down.
pub(crate) fn outline(font: &Font, id: GlyphId) -> Option<Vec<PathItem>> {
    let glyph = font.parsed().outline_glyphs().get(id)?;
    let mut pen = Pen {
        path: Vec::new(),
        scale: 1.0 / font.metrics().units_per_em,
        at: Point::ZERO,
    };
    glyph
        .draw(&DrawOptions::new(), DrawMemory::Scratch, &mut pen)
        .ok()?;
    let sound = |p: &Point| p.x.is_finite() && p.y.is_finite();
    pen.path
        .iter()
        .all(|i| match i {
            PathItem::Move(p) | PathItem::Line(p) => sound(p),
            PathItem::Cubic(a, b, c) => sound(a) && sound(b) && sound(c),
            PathItem::Close => true,
        })
        .then_some(pen.path)
}

/// Writes down how a coloured glyph is painted.
struct Recorder<'a> {
    font: &'a Font,
    text: Rgba,
    steps: Vec<Step>,
    transforms: Vec<Transform>,
    clips: Vec<Arc<Vec<PathItem>>>,
    open: usize,
    pieces: usize,
    failed: bool,
}

impl Recorder<'_> {
    fn ts(&self) -> Transform {
        self.transforms
            .last()
            .copied()
            .unwrap_or(Transform::IDENTITY)
    }

    /// The way from font units to multiples of the font size, y down.
    fn units(&self) -> f64 {
        1.0 / self.font.metrics().units_per_em
    }

    fn step(&mut self, step: Step) {
        if self.steps.len() >= MAX_GLYPH_STEPS {
            self.failed = true;
        } else {
            self.steps.push(step);
        }
    }

    fn color(&self, index: u16, alpha: f32) -> Rgba {
        let mut c = if index == u16::MAX {
            self.text
        } else {
            let palettes = self.font.parsed().palettes();
            match palettes
                .get(0)
                .and_then(|p| p.colors().get(usize::from(index)).copied())
            {
                Some(c) => [c.red, c.green, c.blue, c.alpha].map(|v| f32::from(v) / 255.0),
                None => [0.0, 0.0, 0.0, 1.0],
            }
        };
        c[3] *= if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        c
    }

    fn brush(&self, brush: &FontBrush<'_>, extra: Option<Matrix<f32>>) -> Brush {
        let mut ts = self.ts();
        if let Some(m) = extra {
            ts = ts.pre_concat(matrix(m));
        }
        let u = self.units();
        let ts = Transform::scale(u, -u).pre_concat(ts);
        let stops = |stops: &[ColorStop]| -> Vec<(f64, Rgba)> {
            stops
                .iter()
                .take(256)
                .filter(|s| s.offset.is_finite())
                .map(|s| (f64::from(s.offset), self.color(s.palette_index, s.alpha)))
                .collect()
        };
        let spread = |e: &Extend| match e {
            Extend::Repeat => Spread::Repeat,
            Extend::Reflect => Spread::Reflect,
            _ => Spread::Pad,
        };
        let p = |p: read_fonts::types::Point<f32>| Point::new(f64::from(p.x), f64::from(p.y));
        match brush {
            FontBrush::Solid {
                palette_index,
                alpha,
            } => Brush::Solid(self.color(*palette_index, *alpha)),
            FontBrush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => Brush::Linear {
                ts,
                from: p(*p0),
                to: p(*p1),
                stops: stops(color_stops),
                spread: spread(extend),
            },
            FontBrush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => Brush::Radial {
                ts,
                from: (p(*c0), f64::from(*r0).max(0.0)),
                to: (p(*c1), f64::from(*r1).max(0.0)),
                stops: stops(color_stops),
                spread: spread(extend),
            },
            FontBrush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => Brush::Conic {
                // The angles are clockwise, the font's y axis points up.
                ts: ts
                    .pre_concat(Transform::translate(f64::from(c0.x), f64::from(c0.y)))
                    .pre_concat(Transform::scale(1.0, -1.0)),
                start: f64::from(*start_angle) / 360.0,
                end: f64::from(*end_angle) / 360.0,
                stops: stops(color_stops),
                spread: spread(extend),
            },
        }
    }

    /// An outline in the space of the recording.
    fn placed(&mut self, mut path: Vec<PathItem>) -> Arc<Vec<PathItem>> {
        self.pieces += path.len();
        if self.pieces > MAX_GLYPH_PIECES {
            self.failed = true;
            path.clear();
        }
        let u = self.units();
        // Out of the recording's space, through the font's transformation and
        // back: outlines already have y pointing down.
        let ts = Transform::scale(u, -u)
            .pre_concat(self.ts())
            .pre_concat(Transform::scale(1.0 / u, -1.0 / u));
        map(&mut path, ts);
        Arc::new(path)
    }

    fn fill_path(&mut self, path: Arc<Vec<PathItem>>, clips: usize, brush: Brush) {
        let clips = self.clips.get(..clips).unwrap_or_default().to_vec();
        self.step(Step::Fill { clips, path, brush });
    }
}

fn matrix(m: Matrix<f32>) -> Transform {
    Transform {
        sx: f64::from(m.xx),
        ky: f64::from(m.yx),
        kx: f64::from(m.xy),
        sy: f64::from(m.yy),
        tx: f64::from(m.dx),
        ty: f64::from(m.dy),
    }
}

/// Moves an outline through a transformation.
pub fn map(path: &mut [PathItem], ts: Transform) {
    for item in path {
        match item {
            PathItem::Move(p) | PathItem::Line(p) => *p = ts.apply(*p),
            PathItem::Cubic(a, b, c) => {
                *a = ts.apply(*a);
                *b = ts.apply(*b);
                *c = ts.apply(*c);
            }
            PathItem::Close => {}
        }
    }
}

impl PaintSink for Recorder<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        // The depth is bounded by the traversal of the font.
        let ts = self.ts().pre_concat(matrix(transform));
        self.transforms.push(ts);
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = if self.failed {
            Vec::new()
        } else {
            outline(self.font, glyph).unwrap_or_default()
        };
        let path = self.placed(path);
        self.clips.push(path);
    }

    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        let u = self.units();
        let p = |x: f32, y: f32| Point::new(f64::from(x) * u, -f64::from(y) * u);
        let path = curve::closed(
            [
                p(b.x_min, b.y_min),
                p(b.x_max, b.y_min),
                p(b.x_max, b.y_max),
                p(b.x_min, b.y_max),
            ]
            .into_iter(),
        );
        let path = self.placed(path);
        self.clips.push(path);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: FontBrush<'_>) {
        if self.failed {
            return;
        }
        // The innermost clip is the shape that is seen.
        let brush = self.brush(&brush, None);
        match self.clips.last().cloned() {
            Some(path) => self.fill_path(path, self.clips.len() - 1, brush),
            None => {
                let mut all = rect_path(Size::new(4.0, 4.0));
                curve::shift(&mut all, Point::new(-1.5, -2.5));
                self.fill_path(Arc::new(all), 0, brush);
            }
        }
    }

    fn fill_glyph(
        &mut self,
        glyph: GlyphId,
        brush_transform: Option<Matrix<f32>>,
        brush: FontBrush<'_>,
    ) {
        if self.failed {
            return;
        }
        let path = self.placed(outline(self.font, glyph).unwrap_or_default());
        let brush = self.brush(&brush, brush_transform);
        self.fill_path(path, self.clips.len(), brush);
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.open += 1;
        self.step(Step::Begin(mode));
    }

    fn pop_layer(&mut self) {
        self.open = self.open.saturating_sub(1);
        self.step(Step::End);
    }
}

impl Art {
    /// How many pieces it is made of.
    fn pieces(&self) -> usize {
        match self {
            Self::Outline(path) => path.len(),
            Self::Steps(steps) => steps
                .iter()
                .map(|s| match s {
                    Step::Fill { path, clips, .. } => 4 + path.len() + clips.len(),
                    _ => 1,
                })
                .sum(),
            Self::Picture(..) => 1,
        }
    }
}

/// The glyphs drawn so far, by font, number and, if they are coloured, the
/// colour of the text.
#[derive(Default)]
pub struct Glyphs {
    known: HashMap<(usize, u16, [u8; 4]), Arc<Art>>,
    pieces: usize,
}

impl Glyphs {
    /// What a glyph looks like in a text of this colour.
    pub fn art(&mut self, font: &Font, id: u16, text: Rgba) -> Arc<Art> {
        let key = |c: [u8; 4]| (font.id(), id, c);
        let tint = text.map(|v| (v * 255.0).round() as u8);
        if let Some(art) = self
            .known
            .get(&key([0; 4]))
            .or_else(|| self.known.get(&key(tint)))
        {
            return art.clone();
        }
        let gid = GlyphId::new(u32::from(id));
        let colored = steps(font, gid, text).map(Art::Steps);
        let tint = if colored.is_some() { tint } else { [0; 4] };
        let art = Arc::new(
            colored
                .or_else(|| bitmap(font, gid))
                .unwrap_or_else(|| Art::Outline(outline(font, gid).unwrap_or_default())),
        );
        let pieces = art.pieces();
        if self.known.len() >= MAX_GLYPHS || self.pieces + pieces > MAX_KEPT_PIECES {
            self.known.clear();
            self.pieces = 0;
        }
        self.pieces += pieces;
        self.known.insert(key(tint), art.clone());
        art
    }
}

fn steps(font: &Font, id: GlyphId, text: Rgba) -> Option<Vec<Step>> {
    let glyph = font.parsed().color_glyphs().get(id)?;
    let mut recorder = Recorder {
        font,
        text,
        steps: Vec::new(),
        transforms: Vec::new(),
        clips: Vec::new(),
        open: 0,
        pieces: 0,
        failed: false,
    };
    glyph.paint(&mut recorder).ok()?;
    (!recorder.failed && recorder.open == 0).then_some(recorder.steps)
}

/// A glyph that is a PNG picture, placed as the PDF writer places it.
fn bitmap(font: &Font, id: GlyphId) -> Option<Art> {
    use harfrust::font::glyph::bitmap::{BitmapSource, Origin, Pixels};
    let found = font.parsed().bitmap_strikes().select_bitmap(id, None)?;
    let Pixels::Png(data) = found.pixels() else {
        return None;
    };
    let (_, width, height, dpi) = crate::image::probe(data).ok()?;
    // A picture of a glyph has some hundred pixels.
    if u64::from(width) * u64::from(height) > 4_000_000 {
        return None;
    }
    let (_, clean) = crate::image::cleaned(data, ImageFormat::Png);
    let plain = clean.unwrap_or_else(|| data.to_vec());
    let plain = crate::profile::put(&plain, ImageFormat::Png, None).unwrap_or(plain);
    let upem = font.metrics().units_per_em;
    let scale = upem / f64::from(found.ppem_y());
    let mut at = Transform::scale(1.0 / upem, 1.0 / upem)
        .pre_concat(Transform::translate(
            -f64::from(found.x_bearing()),
            f64::from(found.y_bearing()),
        ))
        .pre_concat(Transform::scale(scale, scale))
        .pre_concat(Transform::translate(
            -f64::from(found.inner_x_bearing()),
            -f64::from(found.inner_y_bearing()),
        ));
    if found.origin() == Origin::BottomLeft {
        at = at.pre_concat(Transform::translate(0.0, -f64::from(height)));
    }
    if found.source() == BitmapSource::Sbix {
        // Pictures of Apple's font sit lower than the font says.
        at = at.pre_concat(Transform::translate(0.0, 0.128 * upem / scale));
    }
    at.is_drawable().then(|| {
        Art::Picture(
            Arc::new(Picture {
                name: "a letter".into(),
                data: Arc::new(plain),
                format: ImageFormat::Png,
                width,
                height,
                dpi,
                turn: 1,
                profile: None,
                drawing: None,
            }),
            at,
        )
    })
}

/// An outline drawn with a stroke: its measures and its brush.
pub type Line<'a> = (&'a Stroke, Brush);

/// Something a page is drawn on.
pub trait Surface {
    /// Goes into other coordinates and cuts off what is outside an outline.
    fn begin(
        &mut self,
        ts: Transform,
        clip: Option<&[PathItem]>,
        even_odd: bool,
    ) -> Result<(), String>;
    /// Undoes the last `begin`.
    fn end(&mut self);
    /// What follows is the mask of the next layer.
    fn begin_mask(&mut self) -> Result<(), String>;
    /// The mask is complete. `alpha` says that only its opacity counts.
    fn end_mask(&mut self, alpha: bool) -> Result<(), String>;
    /// What follows is laid over what is there as one.
    fn begin_layer(&mut self, effect: &Effect) -> Result<(), String>;
    /// The end of the layer.
    fn end_layer(&mut self, effect: &Effect) -> Result<(), String>;
    /// Draws a drawing from a file, once or through its name.
    fn drawing(&mut self, drawing: &Drawing, at: Transform) -> Result<bool, String> {
        let _ = (drawing, at);
        Ok(false)
    }
    /// Draws an outline. `at` leads from its coordinates to the current ones,
    /// which brushes and strokes refer to.
    fn path(
        &mut self,
        path: &[PathItem],
        at: Transform,
        even_odd: bool,
        fill: Option<&Brush>,
        stroke: Option<&Line>,
    ) -> Result<(), String>;
    /// Draws a run of text at its baseline.
    fn text(
        &mut self,
        at: Point,
        run: &TextRun,
        fill: &Brush,
        stroke: Option<&Line>,
    ) -> Result<(), String>;
    /// Draws a picture into the area from the origin of `at`.
    fn picture(
        &mut self,
        picture: &Arc<Picture>,
        at: Transform,
        size: Size,
        smooth: bool,
        alt: Option<&str>,
    ) -> Result<(), String>;
    /// What follows is a drawing with this description.
    fn describe(&mut self, _alt: Option<&str>) {}
    /// The end of the drawing.
    fn described(&mut self, _alt: Option<&str>) {}
    /// An area that links somewhere, by its corners on the page.
    fn link(&mut self, _corners: [Point; 4], _to: &Destination, _id: u64) {}
}

/// Stops when the time is up.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// When drawing has to be done.
    pub until: Option<Instant>,
}

impl Clock {
    /// An error if the time is up.
    pub fn check(self) -> Result<(), String> {
        if self.until.is_some_and(|t| Instant::now() > t) {
            return Err(
                "drawing the pages took too long; choose fewer pages or pixels at once".into(),
            );
        }
        Ok(())
    }
}

/// Draws a page.
pub fn page(surface: &mut dyn Surface, page: &Page, clock: Clock) -> Result<(), String> {
    let size = page.frame.size;
    let mut walker = Walker {
        surface,
        page: size,
        clock,
        seen: 0,
    };
    if let Some(fill) = &page.fill {
        // The last pixels may reach beyond the page.
        let mut fill = fill.clone();
        fill.fit((Point::ZERO, size));
        let all = Size::new(size.w + 72.0, size.h + 72.0);
        walker.shape(Point::ZERO, &Shape::rect(all, fill), Transform::IDENTITY)?;
    }
    walker.frame(&page.frame, Point::ZERO, Transform::IDENTITY, 0)
}

/// Draws the content of a tile.
pub fn content(surface: &mut dyn Surface, frame: &Frame, clock: Clock) -> Result<(), String> {
    let mut walker = Walker {
        surface,
        page: frame.size,
        clock,
        seen: 0,
    };
    walker.frame(frame, Point::ZERO, Transform::IDENTITY, 0)
}

struct Walker<'a> {
    surface: &'a mut dyn Surface,
    page: Size,
    clock: Clock,
    seen: u32,
}

impl Walker<'_> {
    /// A drawing from a file, stretched to the area of the picture and cut
    /// off at its edges.
    fn drawing(&mut self, item: &ImageItem, at: Point, depth: usize) -> Result<(), String> {
        let Some(drawing) = &item.picture.drawing else {
            return Ok(());
        };
        let size = drawing.frame.size;
        let ts = Transform::translate(at.x, at.y)
            .pre_concat(Transform::scale(item.size.w / size.w, item.size.h / size.h));
        if !ts.is_drawable() {
            return Ok(());
        }
        self.surface.describe(item.alt.as_deref());
        if !self.surface.drawing(drawing, ts)? {
            self.surface.begin(ts, Some(&rect_path(size)), false)?;
            self.frame(&drawing.frame, Point::ZERO, ts, depth + 1)?;
            self.surface.end();
        }
        self.surface.described(item.alt.as_deref());
        Ok(())
    }

    fn shape(&mut self, pos: Point, shape: &Shape, ts: Transform) -> Result<(), String> {
        if shape.path.is_empty() || (shape.fill.is_none() && shape.stroke.is_none()) {
            return Ok(());
        }
        let canvas = |around: f64| Canvas {
            to_page: ts,
            page: self.page,
            origin: pos,
            own: Canvas::of_path(&shape.path, around),
        };
        let fill = shape.fill.as_ref().map(|p| brush_of(p, &canvas(0.0)));
        // A line that goes nowhere is not drawn, as in the PDF.
        let goes = curve::bounds(&shape.path).is_some_and(|(a, b)| a != b);
        let stroke = shape
            .stroke
            .as_deref()
            .filter(|s| goes && s.thickness > 0.0)
            .map(|s| (s, brush_of(&s.paint, &canvas(s.thickness / 2.0))));
        self.surface.path(
            &shape.path,
            Transform::translate(pos.x, pos.y),
            shape.even_odd,
            fill.as_ref(),
            stroke.as_ref(),
        )
    }

    fn text(&mut self, pos: Point, run: &TextRun, ts: Transform) -> Result<(), String> {
        if !(run.size.is_finite() && run.size > 0.0) {
            return Ok(());
        }
        let canvas = Canvas {
            to_page: ts,
            page: self.page,
            origin: pos,
            own: (Point::new(0.0, -run.size), Size::new(run.width(), run.size)),
        };
        let fill = brush_of(&run.fill, &canvas);
        let stroke = run
            .stroke
            .as_deref()
            .map(|s| (s, brush_of(&s.paint, &canvas)));
        self.surface.text(pos, run, &fill, stroke.as_ref())
    }

    fn frame(
        &mut self,
        frame: &Frame,
        origin: Point,
        ts: Transform,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 512 {
            return Err("frames are nested too deeply".into());
        }
        for (pos, item) in &frame.items {
            self.seen = self.seen.wrapping_add(1);
            if self.seen.is_multiple_of(64) {
                self.clock.check()?;
            }
            let p = origin + *pos;
            match item {
                Item::Text(run) => self.text(p, run, ts)?,
                Item::Shape(shape) => self.shape(p, shape, ts)?,
                Item::Image(item) if item.picture.drawing.is_some() => {
                    self.drawing(item, p, depth)?;
                }
                Item::Image(item) => self.surface.picture(
                    &item.picture,
                    Transform::translate(p.x, p.y),
                    item.size,
                    item.smooth,
                    item.alt.as_deref(),
                )?,
                Item::Group(g)
                    if g.transform.is_identity() && g.clip.is_none() && g.effect.is_none() =>
                {
                    self.frame(&g.frame, p, ts, depth + 1)?;
                }
                Item::Group(g) => {
                    let local = Transform::translate(p.x, p.y).pre_concat(g.transform);
                    let inner = ts.pre_concat(local);
                    if !inner.is_drawable() {
                        continue;
                    }
                    let effect = g.effect.as_deref();
                    self.surface.begin(
                        local,
                        g.clip.as_deref(),
                        effect.is_some_and(|e| e.even_odd),
                    )?;
                    match effect.filter(|e| e.is_layer()) {
                        None => self.frame(&g.frame, Point::ZERO, inner, depth + 1)?,
                        Some(effect) => {
                            if let Some(mask) = &effect.mask {
                                self.surface.begin_mask()?;
                                self.frame(&mask.frame, Point::ZERO, inner, depth + 1)?;
                                self.surface.end_mask(mask.alpha)?;
                            }
                            self.surface.begin_layer(effect)?;
                            self.frame(&g.frame, Point::ZERO, inner, depth + 1)?;
                            self.surface.end_layer(effect)?;
                        }
                    }
                    self.surface.end();
                }
                Item::Link(to, size, id) => {
                    let corners = [
                        Point::new(p.x, p.y),
                        Point::new(p.x + size.w, p.y),
                        Point::new(p.x + size.w, p.y + size.h),
                        Point::new(p.x, p.y + size.h),
                    ];
                    self.surface.link(corners.map(|c| ts.apply(c)), to, *id);
                }
                Item::Field(field) => {
                    if let Some(look) = field.looks.get(field.now) {
                        self.frame(look, p, ts, depth + 1)?;
                    }
                }
                Item::Anchor(_) | Item::Note(_) | Item::Line(..) | Item::Words(_) => {}
            }
        }
        Ok(())
    }
}

/// Where the glyphs of a run stand, seen from its start.
pub fn pens(run: &TextRun) -> impl Iterator<Item = (u16, Point)> + '_ {
    let mut x = 0.0;
    run.glyphs.iter().map(move |g| {
        let at = Point::new(x + g.x_offset, -g.y_offset);
        x += g.x_advance;
        (g.id, at)
    })
}
