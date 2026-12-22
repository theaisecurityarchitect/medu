//! Writes frames as PDF. The file format itself is the work of `krilla`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::blend::BlendMode;
use krilla::destination::{Destination as KDest, NamedDestination, XyzDestination};
use krilla::embed::{AssociationKind, EmbedError, EmbeddedFile, MimeType};
use krilla::geom::{PathBuilder, Point as KPoint, Rect, Transform as KTransform};
use krilla::mask::MaskType;
use krilla::metadata::{DateTime, Metadata};
use krilla::num::NormalizedF32;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::{PageLabel, PageSettings};
use krilla::paint::{
    Fill, FillRule, LineCap as KCap, LineJoin as KJoin, LinearGradient, RadialGradient,
    SpreadMethod, Stop, Stroke as KStroke, StrokeDash, SweepGradient,
};
use krilla::surface::Surface;
use krilla::text::{GlyphId, KrillaGlyph};

use super::draw::{Canvas, linear_ends, tile_of};
use super::einvoice;
use super::pixels::Pixels;
use super::tags::{Place, Structure};
use crate::frame::{
    Destination, Effect, Frame, ImageItem, Item, Mix, PathItem, Shape, TextRun, rect_path,
};
use crate::geom::{Color, LineCap, LineJoin, Point, Size, Stroke, Transform};
use crate::invoice::EInvoice;
use crate::layout::pages::{Layout, anchor_positions};
use crate::layout::unseen::Around;
use crate::letter::{self, Letter};
use crate::model::Info;
use crate::paint::{Gradient, GradientShape, Paint, Pattern, Placed, PlacedKind, Spread, Tile};

/// How the message of a PDF that could not be written begins.
pub(crate) const NOT_WRITTEN: &str = "the PDF could not be written: ";
/// How it goes on if that is because of the pixels of a picture.
pub(crate) const BAD_PICTURE: &str = "a picture cannot be read: ";

/// Why a PDF could not be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfError(pub String);

impl std::fmt::Display for PdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{NOT_WRITTEN}{}", self.0)
    }
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn solid_of(color: Color) -> (krilla::color::Color, NormalizedF32) {
    let opacity = NormalizedF32::new(color.alpha().clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE);
    let color = match color {
        Color::Rgb(r, g, b, _) => krilla::color::rgb::Color::new(byte(r), byte(g), byte(b)).into(),
        Color::Luma(l, _) => krilla::color::luma::Color::new(byte(l)).into(),
        Color::Cmyk(c, m, y, k) => {
            krilla::color::cmyk::Color::new(byte(c), byte(m), byte(y), byte(k)).into()
        }
    };
    (color, opacity)
}

fn color_of(color: Color) -> (krilla::paint::Paint, NormalizedF32) {
    let (color, opacity) = solid_of(color);
    (color.into(), opacity)
}

fn stops_of(stops: &[(f64, Color)]) -> Vec<Stop> {
    stops_apart(stops, 2e-6)
}

/// Stops that are at one place or at least so far apart.
fn stops_apart(stops: &[(f64, Color)], least: f64) -> Vec<Stop> {
    let mut last = 0.0;
    stops
        .iter()
        .map(|(at, color)| {
            let (color, opacity) = solid_of(*color);
            // Programs could not tell places so close to each other apart.
            if !(0.0..least).contains(&(*at - last)) {
                last = if (1.0 - *at).abs() < least { 1.0 } else { *at };
            }
            let at = last;
            Stop {
                offset: NormalizedF32::new(at as f32).unwrap_or(NormalizedF32::ZERO),
                color,
                opacity,
            }
        })
        .collect()
}

/// The colour that a gradient has on average.
fn average(stops: &[(f64, Color)]) -> Color {
    let mut sum = [0.0; 4];
    let mut whole = 0.0;
    for two in stops.windows(2) {
        let share = two[1].0 - two[0].0;
        let (a, b) = (two[0].1.to_rgba(), two[1].1.to_rgba());
        for (i, sum) in sum.iter_mut().enumerate() {
            *sum += share * f64::from(a[i] + b[i]) / 2.0;
        }
        whole += share;
    }
    match stops.first() {
        Some(first) if whole < 1e-9 => first.1,
        _ => {
            let [r, g, b, a] = sum.map(|v| (v / whole).clamp(0.0, 1.0) as f32);
            Color::Rgb(r, g, b, a)
        }
    }
}

fn least(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::INFINITY, f64::min)
}

fn most(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// A gradient that repeats, written out as one from `from` to `to` or a
/// little beyond: where it begins and ends and its colours. A PDF could only
/// repeat it with a program, which archives do not allow. `exact` says that it
/// must not begin before `from`. So many turns that the eye cannot tell them
/// apart become one colour.
fn repeated(
    stops: &[(f64, Color)],
    spread: Spread,
    from: f64,
    to: f64,
    exact: bool,
) -> Option<(f64, f64, Vec<Stop>)> {
    const MOST: f64 = 4000.0;
    const TURNS: f64 = 1000.0;
    if spread == Spread::Pad {
        return None;
    }
    let (start, end) = (stops.first()?.0, stops.last()?.0);
    let len = end - start;
    let (first, last) = (((from - start) / len).floor(), ((to - start) / len).ceil());
    let last = last.max(first + 1.0);
    let turns = last - first;
    if len < 1.0e-6 || !(1.0..=TURNS).contains(&turns) || first.abs() > 1e9 {
        let one = average(stops);
        return Some((0.0, 1.0, stops_of(&[(0.0, one), (1.0, one)])));
    }
    // With many turns a few of the colours are enough.
    let most = (MOST / turns) as usize;
    let few: Vec<(f64, Color)>;
    let stops = if stops.len() <= most {
        stops
    } else {
        // Each stands for the colours around it.
        let step = len / (most - 1) as f64;
        few = (0..most)
            .map(|i| start + step * i as f64)
            .map(|at| {
                let around: Vec<_> = (0..=16)
                    .map(|i| at + step * (f64::from(i) / 16.0 - 0.5))
                    .filter(|at| (start..=end).contains(at))
                    .map(|at| (at, color_at(stops, at)))
                    .collect();
                (at, average(&around))
            })
            .collect();
        &few
    };
    let mut out = Vec::new();
    for turn in 0..turns as i64 {
        let back = spread == Spread::Reflect && (first as i64 + turn).rem_euclid(2) == 1;
        let mut one = |at: f64, color: Color| {
            let share = (at - start) / len;
            let share = if back { 1.0 - share } else { share };
            out.push(((turn as f64 + share) / turns, color));
        };
        if back {
            stops.iter().rev().for_each(|(at, c)| one(*at, *c));
        } else {
            stops.iter().for_each(|(at, c)| one(*at, *c));
        }
    }
    let place = |turn: f64| start + turn * len;
    let (begin, end) = (place(first), place(last));
    let cut = (from - begin) / (end - begin);
    if !exact || cut <= 1.0e-9 {
        return Some((begin, end, stops_of(&out)));
    }
    // The first turn begins at a colour in between.
    let next = out.iter().position(|s| s.0 > cut)?;
    let mut rest = vec![(0.0, color_at(&out, cut))];
    rest.extend(
        out[next..]
            .iter()
            .map(|(at, c)| ((at - cut) / (1.0 - cut), *c)),
    );
    Some((from, end, stops_of(&rest)))
}

/// The colour of a gradient at a place.
fn color_at(stops: &[(f64, Color)], at: f64) -> Color {
    let next = stops.partition_point(|s| s.0 <= at);
    let Some(b) = stops.get(next).or(stops.last()) else {
        return Color::BLACK;
    };
    let a = stops.get(next.saturating_sub(1)).unwrap_or(b);
    let share = ((at - a.0) / (b.0 - a.0).max(1.0e-12)).clamp(0.0, 1.0) as f32;
    let (low, high) = (a.1.to_rgba(), b.1.to_rgba());
    let [r, g, b, a] = std::array::from_fn(|i| low[i] + (high[i] - low[i]) * share);
    Color::Rgb(r, g, b, a)
}

fn gradient_of(g: &Gradient, ts: Transform, size: Size) -> krilla::paint::Paint {
    let stops = stops_of(&g.stops);
    let spread_method = SpreadMethod::Pad;
    let (w, h) = (size.w, size.h);
    match &g.shape {
        GradientShape::Linear(angle) => {
            let (from, to) = linear_ends(*angle, size);
            LinearGradient {
                x1: from.x as f32,
                y1: from.y as f32,
                x2: to.x as f32,
                y2: to.y as f32,
                transform: ktransform(ts),
                spread_method,
                stops,
                anti_alias: true,
            }
            .into()
        }
        GradientShape::Radial {
            center,
            radius,
            focus,
            focus_radius,
        } => RadialGradient {
            fx: focus.0 as f32,
            fy: focus.1 as f32,
            fr: *focus_radius as f32,
            cx: center.0 as f32,
            cy: center.1 as f32,
            cr: *radius as f32,
            // Circles in a square stretched to the area.
            transform: ktransform(ts.pre_concat(Transform::scale(w, h))),
            spread_method,
            stops,
            anti_alias: true,
        }
        .into(),
        GradientShape::Conic { center, angle } => {
            let (cx, cy) = (center.0 * w, center.1 * h);
            // Programs show thinner parts in their own ways.
            let stops = stops_apart(&g.stops, 1.1e-4);
            let turn = ts
                .pre_concat(Transform::translate(cx, cy))
                .pre_concat(Transform::rotate(*angle));
            SweepGradient {
                cx: 0.0,
                cy: 0.0,
                start_angle: 0.0,
                end_angle: 360.0,
                transform: ktransform(turn),
                spread_method,
                stops,
                anti_alias: true,
            }
            .into()
        }
    }
}

fn pattern_of(surface: &mut Surface, p: &Pattern, ts: Transform) -> krilla::paint::Paint {
    let (side, parts) = tile_of(p);
    let mut builder = surface.stream_builder();
    let mut tile = builder.surface();
    for (path, color) in &parts {
        if let Some(path) = path_of(path) {
            let (paint, opacity) = color_of(*color);
            tile.set_fill(Some(Fill {
                paint,
                opacity,
                rule: FillRule::NonZero,
            }));
            tile.set_stroke(None);
            tile.draw_path(&path);
        }
    }
    tile.finish();
    let stream = builder.finish();
    krilla::paint::Pattern {
        stream,
        transform: ktransform(ts.pre_concat(Transform::rotate(p.angle))),
        width: side as f32,
        height: side as f32,
    }
    .into()
}

fn path_of(items: &[PathItem]) -> Option<krilla::geom::Path> {
    let mut pb = PathBuilder::new();
    for item in items {
        match item {
            PathItem::Move(p) => pb.move_to(p.x as f32, p.y as f32),
            PathItem::Line(p) => pb.line_to(p.x as f32, p.y as f32),
            PathItem::Cubic(a, b, c) => pb.cubic_to(
                a.x as f32, a.y as f32, b.x as f32, b.y as f32, c.x as f32, c.y as f32,
            ),
            PathItem::Close => pb.close(),
        }
    }
    pb.finish()
}

fn ktransform(t: Transform) -> KTransform {
    KTransform::from_row(
        t.sx as f32,
        t.ky as f32,
        t.kx as f32,
        t.sy as f32,
        t.tx as f32,
        t.ty as f32,
    )
}

/// Makes one area of the pieces of a link that stand beside each other in a
/// line, such as words in different styles or the dots in a table of
/// contents. Areas are left, top, right and bottom.
fn join_links(links: Vec<([Point; 4], Destination, usize)>) -> Vec<([f64; 4], Destination, usize)> {
    let mut out: Vec<([f64; 4], Destination, usize)> = Vec::new();
    // Where the last area of each link is in the list.
    let mut last: HashMap<usize, usize> = HashMap::new();
    for (corners, dest, node) in links {
        let edge = |f: fn(f64, f64) -> f64, v: [f64; 4]| v.into_iter().reduce(f).unwrap_or(0.0);
        let (xs, ys) = (corners.map(|c| c.x), corners.map(|c| c.y));
        let area = [
            edge(f64::min, xs),
            edge(f64::min, ys),
            edge(f64::max, xs),
            edge(f64::max, ys),
        ];
        if let Some(at) = last.get(&node)
            && let before = &mut out[*at].0
            && area[3].min(before[3]) - area[1].max(before[1])
                > 0.5 * (area[3] - area[1]).min(before[3] - before[1])
        {
            *before = [
                before[0].min(area[0]),
                before[1].min(area[1]),
                before[2].max(area[2]),
                before[3].max(area[3]),
            ];
            continue;
        }
        last.insert(node, out.len());
        out.push((area, dest, node));
    }
    out
}

/// The most items written for tiles, all uses together.
const MAX_IN_TILES: usize = 500_000;

/// The most parts of drawings from files. A drawing is written once, however
/// often it is used.
const MAX_IN_DRAWINGS: usize = 3_000_000;

fn blend_of(mix: Mix) -> BlendMode {
    match mix {
        Mix::Normal => BlendMode::Normal,
        Mix::Multiply => BlendMode::Multiply,
        Mix::Screen => BlendMode::Screen,
        Mix::Overlay => BlendMode::Overlay,
        Mix::Darken => BlendMode::Darken,
        Mix::Lighten => BlendMode::Lighten,
        Mix::ColorDodge => BlendMode::ColorDodge,
        Mix::ColorBurn => BlendMode::ColorBurn,
        Mix::HardLight => BlendMode::HardLight,
        Mix::SoftLight => BlendMode::SoftLight,
        Mix::Difference => BlendMode::Difference,
        Mix::Exclusion => BlendMode::Exclusion,
        Mix::Hue => BlendMode::Hue,
        Mix::Saturation => BlendMode::Saturation,
        Mix::Color => BlendMode::Color,
        Mix::Luminosity => BlendMode::Luminosity,
    }
}

struct Exporter {
    in_tiles: usize,
    in_drawings: usize,
    /// The drawings written already, by the address of their content, which
    /// is kept here so that no other can get the same one.
    drawings: HashMap<usize, (Arc<Frame>, krilla::graphic::Graphic)>,
    fonts: HashMap<usize, krilla::text::Font>,
    /// What the glyphs weigh, by font and number.
    letters: HashMap<(usize, u16), Letter>,
    /// The coloured glyphs that were written, with the colour of the text.
    colored: HashSet<(usize, u16, [u32; 4])>,
    /// How much may still be written for glyphs that are written more than
    /// once, in bytes.
    letter_weight: usize,
    /// Pictures by the address of their data, so that one file is embedded once.
    images: HashMap<(usize, bool), krilla::image::Image>,
    anchors: HashMap<Arc<str>, (usize, Point)>,
    /// Links found on the current page: area corners in page coordinates.
    links: Vec<([Point; 4], Destination, usize)>,
    /// The fields of the form, and those found on the current page with the
    /// corners of their places.
    fields: Vec<Arc<crate::field::Placed>>,
    found_fields: Vec<([Point; 4], usize, usize)>,
    /// The first field of each name.
    field_names: HashMap<String, usize>,
    /// Whether fields are only drawn.
    flat: bool,
    /// What is around the content that is written.
    around: Around,
    structure: Structure,
    /// The size of the current page.
    page: Size,
    /// Whether pictures may ask to be smoothed when enlarged. Standards for
    /// archives do not allow it, and viewers may do as they like anyway.
    may_smooth: bool,
    /// The version of PDF that is written.
    version: krilla::configure::PdfVersion,
    /// When writing has to be done, and how many items were written.
    deadline: Option<std::time::Instant>,
    written: u32,
}

impl Exporter {
    fn paint_of(
        &mut self,
        surface: &mut Surface,
        paint: &Paint,
        canvas: &Canvas,
    ) -> Result<(krilla::paint::Paint, NormalizedF32), PdfError> {
        let varied = match paint {
            Paint::Solid(_) => None,
            Paint::Gradient(g, area) => canvas
                .fit(g.base, *area)
                .map(|(ts, size)| gradient_of(g, ts, size)),
            Paint::Pattern(p, area) => canvas
                .fit(p.base, *area)
                .map(|(ts, _)| pattern_of(surface, p, ts)),
            Paint::Tile(t, area) => match (canvas.fit(t.base, *area), &t.frame) {
                (Some((ts, _)), Some(frame)) => Some(self.tile_of(surface, t, frame, ts)?),
                _ => None,
            },
            Paint::Placed(p) => self.placed(surface, p, canvas)?,
        };
        Ok(varied.map_or_else(|| color_of(paint.color()), |p| (p, NormalizedF32::ONE)))
    }

    /// A paint from a drawing.
    fn placed(
        &mut self,
        surface: &mut Surface,
        p: &Placed,
        canvas: &Canvas,
    ) -> Result<Option<krilla::paint::Paint>, PdfError> {
        let ts = Transform::translate(canvas.origin.x, canvas.origin.y).pre_concat(p.ts);
        let transform = ktransform(ts);
        // The corners of what is painted, as the gradient sees them.
        let (at, size) = canvas.own;
        let corners = p.ts.invert().map(|back| {
            [(0.0, 0.0), (size.w, 0.0), (0.0, size.h), (size.w, size.h)]
                .map(|(x, y)| back.apply(at + Point::new(x, y)))
        });
        Ok(match &p.kind {
            PlacedKind::Linear {
                from,
                to,
                stops,
                spread: s,
            } => {
                let d = *to - *from;
                let places = corners.map(|c| {
                    c.map(|p| ((p - *from).x * d.x + (p - *from).y * d.y) / (d.x * d.x + d.y * d.y))
                });
                let written = places.and_then(|t| repeated(stops, *s, least(&t), most(&t), false));
                let (first, last, stops) = written.unwrap_or_else(|| (0.0, 1.0, stops_of(stops)));
                let at = |t: f64| *from + Point::new(d.x * t, d.y * t);
                let (from, to) = (at(first), at(last));
                Some(
                    LinearGradient {
                        x1: from.x as f32,
                        y1: from.y as f32,
                        x2: to.x as f32,
                        y2: to.y as f32,
                        transform,
                        spread_method: SpreadMethod::Pad,
                        stops,
                        anti_alias: true,
                    }
                    .into(),
                )
            }
            PlacedKind::Radial {
                from,
                to,
                stops,
                spread: s,
            } => {
                let (d, dr) = (to.0 - from.0, to.1 - from.1);
                // How much every further circle reaches beyond the last one.
                let grows = dr - d.x.hypot(d.y);
                let written = corners
                    .map(|c| c.map(|p| ((p - from.0).x.hypot((p - from.0).y) - from.1) / grows))
                    .filter(|_| grows > 0.0)
                    // Inwards the circles end at a point.
                    .and_then(|t| repeated(stops, *s, -from.1 / dr, most(&t), true));
                let (first, last, stops) = written.unwrap_or_else(|| (0.0, 1.0, stops_of(stops)));
                let at = |t: f64| from.0 + Point::new(d.x * t, d.y * t);
                let (focus, center) = (at(first), at(last));
                Some(
                    RadialGradient {
                        fx: focus.x as f32,
                        fy: focus.y as f32,
                        fr: (from.1 + first * dr).max(0.0) as f32,
                        cx: center.x as f32,
                        cy: center.y as f32,
                        cr: (from.1 + last * dr) as f32,
                        transform,
                        spread_method: SpreadMethod::Pad,
                        stops,
                        anti_alias: true,
                    }
                    .into(),
                )
            }
            PlacedKind::Tile(tile) => match &tile.frame {
                Some(frame) => Some(self.tile_of(surface, tile, frame, ts)?),
                None => None,
            },
        })
    }

    /// Repeated content.
    fn tile_of(
        &mut self,
        surface: &mut Surface,
        tile: &Tile,
        frame: &Frame,
        ts: Transform,
    ) -> Result<krilla::paint::Paint, PdfError> {
        let before = self.written;
        let page = std::mem::replace(&mut self.page, frame.size);
        let bare = std::mem::replace(&mut self.structure.bare, true);
        let mut builder = surface.stream_builder();
        let mut inner = builder.surface();
        let drawn = self.frame(
            &mut inner,
            frame,
            Point::ZERO,
            Transform::IDENTITY,
            Structure::root(),
            0,
        );
        inner.finish();
        let stream = builder.finish();
        self.structure.bare = bare;
        self.page = page;
        drawn?;
        // Every use is written again.
        self.in_tiles += 1 + self.written.wrapping_sub(before) as usize;
        if self.in_tiles > MAX_IN_TILES {
            return Err(PdfError("its tiles are used too often".into()));
        }
        Ok(krilla::paint::Pattern {
            stream,
            transform: ktransform(ts.pre_concat(Transform::rotate(tile.angle))),
            width: frame.size.w as f32,
            height: frame.size.h as f32,
        }
        .into())
    }

    fn fill_of(
        &mut self,
        surface: &mut Surface,
        paint: &Paint,
        even_odd: bool,
        canvas: &Canvas,
    ) -> Result<Fill, PdfError> {
        let (paint, opacity) = self.paint_of(surface, paint, canvas)?;
        Ok(Fill {
            paint,
            opacity,
            rule: if even_odd {
                FillRule::EvenOdd
            } else {
                FillRule::NonZero
            },
        })
    }

    fn stroke_of(
        &mut self,
        surface: &mut Surface,
        s: &Stroke,
        canvas: &Canvas,
    ) -> Result<KStroke, PdfError> {
        let (paint, opacity) = self.paint_of(surface, &s.paint, canvas)?;
        Ok(KStroke {
            paint,
            width: s.thickness as f32,
            miter_limit: s.miter_limit as f32,
            line_cap: match s.cap {
                LineCap::Butt => KCap::Butt,
                LineCap::Round => KCap::Round,
                LineCap::Square => KCap::Square,
            },
            line_join: match s.join {
                LineJoin::Miter => KJoin::Miter,
                LineJoin::Round => KJoin::Round,
                LineJoin::Bevel => KJoin::Bevel,
            },
            opacity,
            dash: s.dash.as_ref().and_then(|(array, offset)| {
                // A pattern without any length draws nothing sensible.
                let sum: f64 = array.iter().sum();
                let sound = array.iter().all(|v| v.is_finite() && *v >= 0.0) && offset.is_finite();
                (sound && sum > 0.0).then(|| StrokeDash {
                    array: array.iter().map(|v| *v as f32).collect(),
                    offset: *offset as f32,
                })
            }),
        })
    }

    /// Begins a layer and says how many times the surface has to go back.
    fn begin(
        &mut self,
        surface: &mut Surface,
        effect: &Effect,
        ts: Transform,
        depth: usize,
    ) -> Result<usize, PdfError> {
        let mask = match &effect.mask {
            None => None,
            Some(mask) => {
                let bare = std::mem::replace(&mut self.structure.bare, true);
                let mut builder = surface.stream_builder();
                let mut inner = builder.surface();
                let root = Structure::root();
                let drawn = self.frame(&mut inner, &mask.frame, Point::ZERO, ts, root, depth + 1);
                inner.finish();
                let stream = builder.finish();
                self.structure.bare = bare;
                drawn?;
                let kind = if mask.alpha {
                    MaskType::Alpha
                } else {
                    MaskType::Luminosity
                };
                Some(krilla::mask::Mask::new(stream, kind))
            }
        };
        let mut layers = 0;
        if effect.mix != Mix::Normal {
            surface.push_blend_mode(blend_of(effect.mix));
            layers += 1;
        }
        if let Some(mask) = mask {
            surface.push_mask(mask);
            layers += 1;
        }
        if effect.opacity < 1.0 {
            let opacity = effect.opacity.clamp(0.0, 1.0) as f32;
            surface.push_opacity(NormalizedF32::new(opacity).unwrap_or(NormalizedF32::ONE));
            layers += 1;
        } else if effect.isolated || effect.mix != Mix::Normal {
            surface.push_isolated();
            layers += 1;
        }
        Ok(layers)
    }

    /// Draws a drawing from a file into the area of a picture. What is in it
    /// is one picture for those who cannot see it.
    fn drawing(
        &mut self,
        surface: &mut Surface,
        at: Point,
        item: &ImageItem,
        ts: Transform,
        place: Place,
        depth: usize,
    ) -> Result<(), PdfError> {
        let Some(drawing) = &item.picture.drawing else {
            return Ok(());
        };
        let key = Arc::as_ptr(&drawing.frame) as usize;
        let known = self.drawings.get(&key).cloned();
        self.in_drawings += 1 + if known.is_some() { 0 } else { drawing.items };
        if self.in_drawings > MAX_IN_DRAWINGS {
            return Err(PdfError("its drawings have too many parts".into()));
        }
        let size = drawing.frame.size;
        let local = Transform::translate(at.x, at.y)
            .pre_concat(Transform::scale(item.size.w / size.w, item.size.h / size.h));
        let ts = ts.pre_concat(local);
        let (true, Some(edge)) = (ts.is_drawable(), path_of(&rect_path(size))) else {
            return Ok(());
        };
        let graphic = if let Some(graphic) = known {
            graphic
        } else {
            let bare = std::mem::replace(&mut self.structure.bare, true);
            let page = std::mem::replace(&mut self.page, size);
            let mut builder = surface.stream_builder();
            let mut inner = builder.surface();
            let done = self.frame(
                &mut inner,
                &drawing.frame,
                Point::ZERO,
                Transform::IDENTITY,
                place,
                depth + 1,
            );
            inner.finish();
            let stream = builder.finish();
            self.page = page;
            self.structure.bare = bare;
            done?;
            let graphic = krilla::graphic::Graphic::new(stream, false);
            self.drawings
                .insert(key, (drawing.frame.clone(), graphic.clone()));
            (drawing.frame.clone(), graphic)
        };
        surface.push_transform(&ktransform(local));
        surface.push_clip_path(&edge, &FillRule::NonZero);
        surface.draw_graphic(graphic.1);
        surface.pop();
        surface.pop();
        Ok(())
    }

    fn font(&mut self, font: &crate::font::Font) -> Result<krilla::text::Font, PdfError> {
        if let Some(f) = self.fonts.get(&font.id()) {
            return Ok(f.clone());
        }
        let data: krilla::Data = font.data().clone().into();
        let place: Vec<(krilla::text::Tag, f32)> = font
            .place()
            .iter()
            .map(|(tag, value)| (krilla::text::Tag::new(tag), *value as f32))
            .collect();
        let kf = guarded(|| krilla::text::Font::new_variable(data, font.index(), &place))?
            .ok_or_else(|| {
                PdfError(format!(
                    "the font \"{}\" cannot be embedded",
                    font.info().family
                ))
            })?;
        self.fonts.insert(font.id(), kf.clone());
        Ok(kf)
    }

    /// Counts the glyphs that are written more than once: as outlines for a
    /// line around them that is see-through or a pattern, and coloured ones for each
    /// colour of a text. Says whether the colour of the text makes no
    /// difference.
    fn weigh(&mut self, run: &TextRun) -> Result<bool, PdfError> {
        let is_plain =
            |p: &Paint| !p.is_see_through() && !matches!(p, Paint::Pattern(..) | Paint::Tile(..));
        let line = run.stroke.as_ref().filter(|s| s.thickness > 0.0);
        let is_outline = line.is_some_and(|s| !is_plain(&s.paint) || !is_plain(&run.fill));
        let mut has_own_colors = true;
        for glyph in &run.glyphs {
            let key = (run.font.id(), glyph.id);
            let found = *self.letters.entry(key).or_insert_with(|| {
                letter::look_at(&run.font, glyph.id).unwrap_or(Letter {
                    weight: letter::MAX_WEIGHT,
                    ..Letter::default()
                })
            });
            has_own_colors &= found.has_own_colors;
            let is_new = found.is_colored && {
                let color = match &run.fill {
                    Paint::Solid(c) if !found.has_own_colors => c.to_rgba().map(f32::to_bits),
                    _ => [0; 4],
                };
                self.colored.insert((key.0, key.1, color))
            };
            if is_new || is_outline {
                // Each of them is a small page of its own.
                let pictures = (found.pixels / 4) as usize;
                let weight = found.weight + pictures + if is_new { 4096 } else { 64 };
                let left = self.letter_weight.checked_sub(weight);
                self.letter_weight = left.ok_or_else(|| {
                    PdfError(format!(
                        "the letters of the font \"{}\" are drawn too often in different colours or as outlines",
                        run.font.info().family
                    ))
                })?;
            }
        }
        Ok(has_own_colors && !run.glyphs.is_empty())
    }

    fn text(
        &mut self,
        surface: &mut Surface,
        pos: Point,
        run: &TextRun,
        ts: Transform,
        place: Place,
    ) -> Result<(), PdfError> {
        self.structure
            .text(surface, place, run.link, &run.lang, &run.text);
        let font = self.font(&run.font)?;
        let has_own_colors = self.weigh(run)?;
        let size = run.size;
        let glyphs: Vec<KrillaGlyph> = run
            .glyphs
            .iter()
            .map(|g| {
                KrillaGlyph::new(
                    GlyphId::new(u32::from(g.id)),
                    (g.x_advance / size) as f32,
                    (g.x_offset / size) as f32,
                    (g.y_offset / size) as f32,
                    0.0,
                    g.range.start as usize..g.range.end as usize,
                    None,
                )
            })
            .collect();
        let canvas = Canvas {
            to_page: ts,
            page: self.page,
            origin: pos,
            own: (Point::new(0.0, -size), Size::new(run.width(), size)),
        };
        let mut fill = self.fill_of(surface, &run.fill, false, &canvas)?;
        // Coloured letters are written once for each colour of a text, also if
        // it is not seen.
        if has_own_colors && matches!(run.fill, Paint::Solid(Color::Rgb(..))) {
            fill.paint = krilla::color::rgb::Color::black().into();
        }
        let stroke = run
            .stroke
            .as_ref()
            .filter(|s| s.thickness > 0.0)
            .map(|s| self.stroke_of(surface, s, &canvas))
            .transpose()?;
        let at = KPoint::from_xy(pos.x as f32, pos.y as f32);
        let draw = |surface: &mut Surface, font, outlined| {
            guarded(|| surface.draw_glyphs(at, &glyphs, font, &run.text, size as f32, outlined))
        };
        surface.set_fill(Some(fill));
        surface.set_stroke(None);
        // With both at once krilla paints a see-through fill twice.
        if let Some(stroke) = stroke {
            let see_through = run.fill.is_see_through()
                || run
                    .stroke
                    .as_ref()
                    .is_some_and(|s| s.paint.is_see_through());
            if see_through {
                draw(surface, font.clone(), false)?;
                surface.set_fill(None);
                surface.set_stroke(Some(stroke));
                return draw(surface, font, true);
            }
            surface.set_stroke(Some(stroke));
        }
        draw(surface, font, false)
    }

    fn shape(
        &mut self,
        surface: &mut Surface,
        pos: Point,
        shape: &Shape,
        ts: Transform,
        place: Place,
    ) -> Result<(), PdfError> {
        let Some(path) = path_of(&shape.path) else {
            return Ok(());
        };
        let translate = pos != Point::ZERO;
        let page = self.page;
        let canvas = |around: f64| Canvas {
            to_page: ts.pre_concat(Transform::translate(pos.x, pos.y)),
            page,
            origin: Point::ZERO,
            own: Canvas::of_path(&shape.path, around),
        };
        let line = shape.stroke.as_ref().filter(|s| s.thickness > 0.0);
        if shape.fill.is_none() && line.is_none() {
            return Ok(());
        }
        self.structure.drawing(surface, place);
        let fill = shape
            .fill
            .as_ref()
            .map(|p| self.fill_of(surface, p, shape.even_odd, &canvas(0.0)))
            .transpose()?;
        let stroke = line
            .map(|s| self.stroke_of(surface, s, &canvas(s.thickness / 2.0)))
            .transpose()?;
        if translate {
            surface.push_transform(&KTransform::from_translate(pos.x as f32, pos.y as f32));
        }
        surface.set_fill(fill);
        surface.set_stroke(stroke);
        surface.draw_path(&path);
        if translate {
            surface.pop();
        }
        Ok(())
    }

    /// Whether a picture can go into the file with its colours as they stand
    /// there, and its file. Otherwise its pixels are turned into sRGB.
    fn with_profile(&self, picture: &crate::image::Picture) -> (bool, crate::image::FileBytes) {
        use krilla::configure::PdfVersion as V;
        let data = picture.data.clone();
        // For archives, inks need a profile for the whole document.
        if !self.may_smooth && crate::image::colors(&data, picture.format) == Some(4) {
            return (false, data);
        }
        let Some(profile) = picture.profile else {
            return (true, data);
        };
        // What each version of PDF knows.
        let (major, minor) = match self.version {
            V::Pdf14 => (2, 2),
            V::Pdf15 => (4, u8::MAX),
            V::Pdf16 => (4, 1),
            V::Pdf17 | V::Pdf20 => (4, 2),
        };
        if profile.major > major {
            (false, data)
        } else if profile.minor > minor {
            match crate::profile::aged(&data, picture.format, minor) {
                Some(aged) => (true, Arc::new(aged)),
                None => (false, data),
            }
        } else {
            (true, data)
        }
    }

    fn image(
        &mut self,
        surface: &mut Surface,
        pos: Point,
        item: &crate::frame::ImageItem,
    ) -> Result<(), PdfError> {
        use crate::image::ImageFormat;
        let Some(size) = krilla::geom::Size::from_wh(item.size.w as f32, item.size.h as f32) else {
            return Ok(());
        };
        let smooth = item.smooth && self.may_smooth;
        let key = (Arc::as_ptr(&item.picture.data) as usize, smooth);
        let image = match self.images.get(&key) {
            Some(image) => image.clone(),
            None => {
                let picture = &item.picture;
                let unpacked = || {
                    Pixels::read(picture)
                        .and_then(|p| p.to_png(None))
                        .and_then(|png| krilla::image::Image::from_png(png.into(), smooth))
                };
                let (as_it_is, data) = self.with_profile(picture);
                let data: krilla::Data = data.into();
                let made = match picture.format {
                    _ if !as_it_is => unpacked(),
                    ImageFormat::Png => krilla::image::Image::from_png(data, smooth),
                    ImageFormat::Jpeg => krilla::image::Image::from_jpeg(data, smooth),
                    // The first frame may be smaller than the picture, which
                    // krilla does not expect.
                    ImageFormat::Gif => unpacked(),
                    ImageFormat::WebP => krilla::image::Image::from_webp(data, smooth),
                    // Drawn elsewhere.
                    ImageFormat::Svg => Err("it is a drawing".to_owned()),
                }
                .map_err(|e| {
                    PdfError(if e.starts_with("the picture") {
                        e
                    } else {
                        format!("the picture \"{}\" cannot be read: {e}", item.picture.name)
                    })
                })?;
                self.images.insert(key, made.clone());
                made
            }
        };
        surface.push_transform(&KTransform::from_translate(pos.x as f32, pos.y as f32));
        surface.draw_image(image, size);
        surface.pop();
        Ok(())
    }

    /// Draws a frame. `ts` maps the frame's coordinates to the page; it is
    /// tracked to place links, which live outside the page content.
    fn frame(
        &mut self,
        surface: &mut Surface,
        frame: &Frame,
        origin: Point,
        ts: Transform,
        place: Place,
        depth: usize,
    ) -> Result<(), PdfError> {
        if depth > 512 {
            return Err(PdfError("frames are nested too deeply".into()));
        }
        for (pos, item) in &frame.items {
            self.written = self.written.wrapping_add(1);
            if self.written.is_multiple_of(256)
                && self.deadline.is_some_and(|d| std::time::Instant::now() > d)
            {
                return Err(PdfError("writing it took too long".into()));
            }
            let p = origin + *pos;
            match item {
                Item::Text(run) => self.text(surface, p, run, ts, place)?,
                Item::Shape(shape) => self.shape(surface, p, shape, ts, place)?,
                Item::Image(image) => {
                    self.structure.drawing(surface, place);
                    if image.picture.drawing.is_some() {
                        self.drawing(surface, p, image, ts, place, depth)?;
                    } else {
                        self.image(surface, p, image)?;
                    }
                }
                Item::Group(g) => {
                    let place = self.structure.enter(place, &g.tags);
                    if g.transform.is_identity() && g.clip.is_none() && g.effect.is_none() {
                        self.frame(surface, &g.frame, p, ts, place, depth + 1)?;
                    } else {
                        let local = Transform::translate(p.x, p.y).pre_concat(g.transform);
                        // Content blown up beyond what numbers in a PDF can
                        // hold, or squeezed to nothing, cannot be seen.
                        if !ts.pre_concat(local).is_drawable() {
                            continue;
                        }
                        self.structure.finish(surface);
                        surface.push_transform(&ktransform(local));
                        let clipped = g.clip.as_ref().and_then(|c| path_of(c));
                        if let Some(path) = &clipped {
                            let rule = match &g.effect {
                                Some(e) if e.even_odd => FillRule::EvenOdd,
                                _ => FillRule::NonZero,
                            };
                            surface.push_clip_path(path, &rule);
                        }
                        let inner = ts.pre_concat(local);
                        let layer = g.effect.as_deref().filter(|e| e.is_layer());
                        let layers = match layer {
                            Some(effect) => self.begin(surface, effect, inner, depth),
                            None => Ok(0),
                        };
                        // The surface wants everything closed, also when
                        // something went wrong.
                        let (layers, written) = match layers {
                            Ok(n) => {
                                let around = self.around.within(g, inner);
                                let before = around.map(|a| std::mem::replace(&mut self.around, a));
                                let done = self.frame(
                                    surface,
                                    &g.frame,
                                    Point::ZERO,
                                    inner,
                                    place,
                                    depth + 1,
                                );
                                if let Some(before) = before {
                                    self.around = before;
                                }
                                (n, done)
                            }
                            Err(e) => (0, Err(e)),
                        };
                        self.structure.finish(surface);
                        for _ in 0..layers {
                            surface.pop();
                        }
                        if clipped.is_some() {
                            surface.pop();
                        }
                        surface.pop();
                        written?;
                    }
                }
                Item::Link(dest, size, id) => {
                    let corners = [
                        Point::new(p.x, p.y),
                        Point::new(p.x + size.w, p.y),
                        Point::new(p.x + size.w, p.y + size.h),
                        Point::new(p.x, p.y + size.h),
                    ]
                    .map(|c| ts.apply(c));
                    let node = self.structure.link(place, *id);
                    self.links.push((corners, dest.clone(), node));
                }
                Item::Field(field) => {
                    let look = field.looks.get(field.now);
                    let corners = field.corners(ts.pre_concat(Transform::translate(p.x, p.y)));
                    let name = field.field.name.trim();
                    // Those of one name are one field. Signatures are not, and
                    // only the first can be signed.
                    let fits = match self.field_names.get(name) {
                        Some(i) => crate::field::go_together(&self.fields[*i].field, &field.field),
                        None => true,
                    };
                    let is_whole = fits && self.around.shows(corners);
                    if self.flat || self.structure.bare || !is_whole {
                        if let Some(look) = look {
                            self.frame(surface, look, p, ts, place, depth + 1)?;
                        }
                        continue;
                    }
                    self.field_names
                        .entry(name.to_owned())
                        .or_insert(self.fields.len());
                    let node = self.structure.field(place);
                    self.found_fields.push((corners, self.fields.len(), node));
                    let turned = field.turned(ts).map(Arc::new);
                    self.fields.push(turned.unwrap_or_else(|| field.clone()));
                }
                Item::Anchor(_) | Item::Note(_) | Item::Line(..) | Item::Words(_) => {}
            }
        }
        Ok(())
    }
}

/// Whether a date can be written into the PDF.
pub fn date_is_valid(s: &str) -> bool {
    parse_date(s).is_some()
}

/// The most bytes of all attachments together.
const MAX_ATTACHED_BYTES: usize = 128 * 1024 * 1024;

/// Whether a name may be given to an attachment. Programs save the file under
/// it, so it must not lead to another folder or look like something else.
fn name_is_safe(name: &str) -> bool {
    // Names that Windows takes for devices, whatever their ending.
    let stem = name.split('.').next().unwrap_or("").trim();
    let device = ["con", "prn", "aux", "nul", "conin$", "conout$"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || (stem.chars().count() == 4
            && ["com", "lpt"]
                .iter()
                .any(|d| stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(d)))
            && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
    !name.is_empty()
        && name.len() <= 255
        && name.trim() == name
        && !device
        && !name.starts_with('.')
        && !name.ends_with('.')
        // Many spaces push the true ending out of sight.
        && !name.contains("  ")
        && !name.chars().any(|c| {
            c.is_control()
                || "/\\:*?\"<>|".contains(c)
                || (c.is_whitespace() && c != ' ')
                || is_unseen(c)
        })
}

/// Characters that show nothing, or that turn what stands around them.
fn is_unseen(c: char) -> bool {
    matches!(c as u32,
        0xad | 0x34f | 0x61c | 0x115f..=0x1160 | 0x17b4..=0x17b5 | 0x180b..=0x180f
        | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f | 0x2800 | 0x3164
        | 0xe000..=0xf8ff | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xffff
        | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0x10ffff)
}

/// The name an attachment has in the file.
fn attached_name(a: &crate::model::Attachment) -> &str {
    match &a.name {
        Some(name) => name,
        None if a.file.starts_with("data:") => "",
        // Files may be handed over with the folder they come from.
        None => a.file.rsplit(['/', '\\']).next().unwrap_or(""),
    }
}

/// Checks what can be told about the PDF file without setting the document
/// and without the files handed over. `listed` says whether the attachments
/// stand in a list.
pub fn check(doc: &crate::model::Document, listed: bool, cx: &mut crate::decode::Cx) {
    cx.key("pdf", |cx| {
        check_standard(&doc.pdf, cx);
        check_encryption(&doc.pdf, cx);
        check_attachments(&doc.pdf, listed, cx);
    });
    crate::field::check_all(doc, cx);
    let standards = &doc.pdf.standard.0;
    let ua = crate::model::PdfStandard::Ua1;
    if doc.info.date.is_none()
        && (doc.pdf.e_invoice.is_some() || standards.iter().any(|s| *s != ua))
    {
        cx.key("info", |cx| {
            cx.error("a file for archives needs a date; set info.date", None);
        });
    }
    let title = doc.info.title.as_deref().map(str::trim).unwrap_or("");
    if title.is_empty() && standards.contains(&ua) {
        cx.key("info", |cx| {
            cx.error("an accessible document needs a title; set info.title", None);
        });
    }
}

fn check_standard(setup: &crate::model::PdfSetup, cx: &mut crate::decode::Cx) {
    use crate::model::PdfStandard as S;
    let mut archival = None;
    let mut problem = None;
    for s in setup.standard.0.iter().filter(|s| **s != S::Ua1) {
        if archival.replace(*s).is_some_and(|a| a != *s) {
            problem = Some("a file can meet only one of the PDF/A standards");
        }
    }
    let third = matches!(archival, None | Some(S::A3b | S::A3u | S::A3a));
    if problem.is_some() {
    } else if setup.e_invoice.is_some() && !third {
        problem = Some("an electronic invoice has to be PDF/A-3: \"a-3b\", \"a-3u\" or \"a-3a\"");
    } else if archival == Some(S::A4f) && setup.attachments.0.is_empty() {
        problem = Some(
            "\"a-4f\" is for files with attachments, and there are none; \"a-4\" is the standard without",
        );
    } else if !setup.attachments.0.is_empty()
        && !third
        && !matches!(archival, Some(S::A4f | S::A4e))
    {
        problem = Some(
            "this standard allows no attachments; \"a-3b\", \"a-3u\", \"a-3a\", \"a-4f\" and \"a-4e\" do",
        );
    }
    if let Some(problem) = problem {
        cx.key("standard", |cx| cx.error(problem, None));
    } else if let Err(PdfError(problem)) = configuration(setup) {
        cx.key("standard", |cx| cx.error(problem, None));
    }
    // An invoice written into the document can be read right away.
    if let Some(EInvoice::Data(invoice)) = &setup.e_invoice {
        cx.key("e_invoice", |cx| invoice.check(cx));
    }
    if let Some(EInvoice::File(source)) = &setup.e_invoice
        && let Some(xml) = crate::image::data_uri(source)
        && let Err(message) = xml.and_then(|xml| einvoice::profile_of(&xml))
    {
        cx.key("e_invoice", |cx| cx.error(message, None));
    }
}

fn check_encryption(setup: &crate::model::PdfSetup, cx: &mut crate::decode::Cx) {
    use crate::model::{PdfStandard, PdfVersion};
    let Some(encryption) = &setup.encryption else {
        return;
    };
    cx.key("encryption", |cx| {
        let archival = setup.standard.0.iter().any(|s| *s != PdfStandard::Ua1);
        if archival || setup.e_invoice.is_some() {
            cx.error("a file for archives must not be encrypted", None);
        }
        if !matches!(
            setup.version,
            None | Some(PdfVersion::V17 | PdfVersion::V20)
        ) {
            cx.error("an encrypted file needs PDF 1.7 or 2.0", None);
        }
        let (opening, owner) = (&encryption.password, &encryption.owner_password);
        if opening.is_none() && encryption.allow.is_none() {
            cx.error(
                "encryption needs a \"password\" or a list of what it should \"allow\"",
                None,
            );
        }
        #[cfg(not(feature = "encryption"))]
        cx.error(
            "this build of Medu cannot encrypt files; that needs the feature \"encryption\"",
            None,
        );
        #[cfg(feature = "encryption")]
        for (key, value) in [("password", opening), ("owner_password", owner)] {
            if let Some(Err(message)) = value.as_deref().map(super::encrypt::password) {
                cx.key(key, |cx| cx.error(message, None));
            }
        }
        if opening.is_some() && opening == owner {
            cx.key("owner_password", |cx| {
                cx.error(
                    "whoever opens the file would be its owner; take two different passwords",
                    None,
                );
            });
        }
    });
}

fn check_attachments(setup: &crate::model::PdfSetup, listed: bool, cx: &mut crate::decode::Cx) {
    let mut seen = std::collections::HashSet::new();
    let shown = |s: &str| s.chars().take(60).collect::<String>();
    for (i, a) in setup.attachments.0.iter().enumerate() {
        let name = attached_name(a);
        let problem = if name.is_empty() && a.name.is_none() {
            Some("the attachment needs a name".to_owned())
        } else if !name_is_safe(name) {
            Some(format!(
                "\"{}\" cannot be the name of an attachment; use a plain file name such as \"prices.csv\"",
                shown(name)
            ))
        } else if !seen.insert(name.to_lowercase()) {
            Some(format!("two attachments are named \"{}\"", shown(name)))
        } else if setup.e_invoice.is_some()
            && ["factur-x.xml", "xrechnung.xml"].contains(&name.to_lowercase().as_str())
        {
            Some(format!(
                "the name \"{name}\" belongs to the electronic invoice"
            ))
        } else if a.date.as_deref().is_some_and(|d| !date_is_valid(d)) {
            Some("the date of the attachment is not a date; write 2026-01-31 or 2026-01-31T12:00:00Z".into())
        } else if a
            .media_type
            .as_deref()
            .is_some_and(|m| m.len() > 127 || MimeType::new(m).is_none())
        {
            Some("the media type of the attachment is not one; write it as \"text/csv\"".into())
        } else {
            None
        };
        if let Some(problem) = problem {
            cx.key("attachments", |cx| {
                if listed {
                    cx.index(i, |cx| cx.error(problem, None));
                } else {
                    cx.error(problem, None);
                }
            });
        }
    }
}

/// What the PDF writer has to keep to.
fn configuration(
    setup: &crate::model::PdfSetup,
) -> Result<krilla::configure::Configuration, PdfError> {
    use crate::model::{PdfStandard, PdfVersion as V};
    use krilla::configure::{Accessibility, Archival, ConfigurationBuilder, PdfVersion};
    let mut builder = ConfigurationBuilder::new();
    let mut archival = None;
    for standard in &setup.standard.0 {
        let wanted = match standard {
            PdfStandard::A1b => Archival::A1_B,
            PdfStandard::A1a => Archival::A1_A,
            PdfStandard::A2b => Archival::A2_B,
            PdfStandard::A2u => Archival::A2_U,
            PdfStandard::A2a => Archival::A2_A,
            PdfStandard::A3b => Archival::A3_B,
            PdfStandard::A3u => Archival::A3_U,
            PdfStandard::A3a => Archival::A3_A,
            PdfStandard::A4 => Archival::A4,
            PdfStandard::A4f => Archival::A4F,
            PdfStandard::A4e => Archival::A4E,
            PdfStandard::Ua1 => {
                builder = builder.with_accessibility_validator(Accessibility::UA1);
                continue;
            }
        };
        if archival.replace(wanted).is_some_and(|a| a != wanted) {
            return Err(PdfError(
                "a file can meet only one of the PDF/A standards".into(),
            ));
        }
        builder = builder.with_archival_validator(wanted);
    }
    if setup.e_invoice.is_some() {
        match archival {
            None => {
                archival = Some(Archival::A3_B);
                builder = builder.with_archival_validator(Archival::A3_B);
            }
            Some(Archival::A3_B | Archival::A3_U | Archival::A3_A) => {}
            Some(_) => {
                return Err(PdfError(
                    "an electronic invoice has to be PDF/A-3; set standard to \"a-3b\", \"a-3u\" or \"a-3a\", or leave it out".into(),
                ));
            }
        }
    }
    if archival == Some(Archival::A4F) && setup.attachments.0.is_empty() {
        return Err(PdfError(
            "PDF/A-4f is for files with attachments, and there are none; \"a-4\" is the standard without".into(),
        ));
    }
    if let Some(version) = setup.version {
        builder = builder.with_version(match version {
            V::V14 => PdfVersion::Pdf14,
            V::V15 => PdfVersion::Pdf15,
            V::V16 => PdfVersion::Pdf16,
            V::V17 => PdfVersion::Pdf17,
            V::V20 => PdfVersion::Pdf20,
        });
    }
    builder.finish().map_err(|_| {
        PdfError("the PDF version and the PDF standard asked for do not go together".into())
    })
}

/// The media type usual for a file name.
fn media_type(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase();
    match ending.as_str() {
        "csv" => "text/csv",
        "txt" | "md" => "text/plain",
        "xml" => "text/xml",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// Puts the attachments and the electronic invoice into the file.
fn attach(
    document: &mut krilla::Document,
    info: &Info,
    setup: &crate::model::PdfSetup,
    files: &crate::image::Files,
) -> Result<Option<einvoice::Profile>, PdfError> {
    use crate::model::Relation;
    let mut left = MAX_ATTACHED_BYTES;
    let mut embed = |name: &str,
                     description: &str,
                     media: &str,
                     association_kind: AssociationKind,
                     date: Option<&str>,
                     data: crate::image::FileBytes| {
        left = left.checked_sub(data.len()).ok_or_else(|| {
            PdfError(format!(
                "the attachments have more than {} MB together",
                MAX_ATTACHED_BYTES >> 20
            ))
        })?;
        document
            .embed_file(EmbeddedFile {
                path: name.to_owned(),
                mime_type: MimeType::new(media),
                description: Some(clean(description)),
                association_kind,
                data: data.into(),
                modification_date: date.or(info.date.as_deref()).and_then(parse_date),
                compress: None,
                location: None,
            })
            .ok_or_else(|| PdfError(format!("two attachments are named \"{name}\"")))
    };
    for a in &setup.attachments.0 {
        let name = attached_name(a);
        // A checked document has only good names; one built by a program may not.
        if !name_is_safe(name) {
            return Err(PdfError("an attachment has no usable name".into()));
        }
        let data = files.resolve(&a.file).map_err(PdfError)?;
        embed(
            name,
            a.description.as_deref().unwrap_or(name),
            a.media_type.as_deref().unwrap_or_else(|| media_type(name)),
            match a.relation {
                Relation::Unspecified => AssociationKind::Unspecified,
                Relation::Source => AssociationKind::Source,
                Relation::Data => AssociationKind::Data,
                Relation::Alternative => AssociationKind::Alternative,
                Relation::Supplement => AssociationKind::Supplement,
            },
            a.date.as_deref(),
            data,
        )?;
    }
    let xml = match &setup.e_invoice {
        None => return Ok(None),
        Some(EInvoice::File(source)) => files.resolve(source).map_err(PdfError)?,
        Some(EInvoice::Data(invoice)) => {
            let xml = invoice
                .xml(info.date.as_deref())
                .map_err(|e| PdfError(format!("the sums of the invoice: {e}")))?;
            std::sync::Arc::new(xml.into_bytes())
        }
    };
    let profile = einvoice::profile_of(&xml).map_err(PdfError)?;
    embed(
        profile.file_name(),
        "The invoice as data (Factur-X, ZUGFeRD)",
        "text/xml",
        if profile.is_whole() {
            AssociationKind::Alternative
        } else {
            AssociationKind::Data
        },
        None,
        xml,
    )?;
    Ok(Some(profile))
}

/// Text for the metadata: what XML cannot hold is left out.
fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' => Some(' '),
            c if c.is_control() => None,
            '\u{fffe}' | '\u{ffff}' => None,
            c if (0xfdd0..=0xfdef).contains(&(c as u32)) => None,
            c if (c as u32) & 0xfffe == 0xfffe => None,
            c => Some(c),
        })
        .collect()
}

fn parse_date(s: &str) -> Option<DateTime> {
    // "2026-01-31" or "2026-01-31T12:00:00" with an optional "Z".
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !matches!(b.len(), 10 | 19 | 20) || (b.len() == 20 && b[19] != b'Z') {
        return None;
    }
    // Digits only: `parse` alone would take a sign.
    let num = |r: std::ops::Range<usize>| {
        let part = s.get(r)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse::<u16>().ok())?
    };
    let year = num(0..4)?;
    let month = u8::try_from(num(5..7)?)
        .ok()
        .filter(|m| (1..=12).contains(m))?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        2 => 28 + u8::from(leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let day = u8::try_from(num(8..10)?)
        .ok()
        .filter(|d| (1..=days).contains(d))?;
    let mut dt = DateTime::new(year).month(month).day(day);
    if b.len() >= 19 {
        if b[10] != b'T' || b[13] != b':' || b[16] != b':' {
            return None;
        }
        let h = u8::try_from(num(11..13)?).ok().filter(|v| *v < 24)?;
        let m = u8::try_from(num(14..16)?).ok().filter(|v| *v < 60)?;
        let sec = u8::try_from(num(17..19)?).ok().filter(|v| *v < 60)?;
        dt = dt
            .hour(h)
            .minute(m)
            .second(sec)
            .utc_offset_hour(0)
            .utc_offset_minute(0);
    }
    Some(dt)
}

/// Does something with a font within the library. If it stops there, this is an
/// error: while other things are being written, the program could not go on.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, PdfError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(|_| {
        PdfError("the library that writes it stopped, perhaps at a damaged font".into())
    })
}

/// Writes the layout as a PDF file.
pub fn export_pdf(
    layout: &Layout,
    info: &Info,
    lang: &str,
    setup: &crate::model::PdfSetup,
    files: &crate::image::Files,
    max_time: Option<std::time::Duration>,
) -> Result<Vec<u8>, PdfError> {
    // A mistake within the library must not take the program with it.
    guarded(|| write(layout, info, lang, setup, files, max_time))?
}

fn write(
    layout: &Layout,
    info: &Info,
    lang: &str,
    setup: &crate::model::PdfSetup,
    files: &crate::image::Files,
    max_time: Option<std::time::Duration>,
) -> Result<Vec<u8>, PdfError> {
    use crate::model::PdfStandard;
    let configuration = configuration(setup)?;
    let cmyk_profile = match &setup.cmyk_profile {
        Some(name) => {
            let data = files.resolve(name).map_err(PdfError)?;
            let data = crate::profile::whole(&data).unwrap_or(&data);
            let own = krilla::icc::ICCProfile::new(data);
            Some(own.ok_or_else(|| PdfError("the profile for CMYK cannot be used".into()))?)
        }
        None => None,
    };
    let mut document = krilla::Document::new_with(krilla::SerializeSettings {
        configuration,
        enable_tagging: setup.tagged,
        no_device_cs: cmyk_profile.is_some(),
        cmyk_profile,
        ..Default::default()
    });
    let tagged = setup.tagged
        || setup.standard.0.iter().any(|s| {
            matches!(
                s,
                PdfStandard::A1a | PdfStandard::A2a | PdfStandard::A3a | PdfStandard::Ua1
            )
        });
    let mut ex = Exporter {
        in_tiles: 0,
        in_drawings: 0,
        drawings: HashMap::new(),
        fonts: HashMap::new(),
        letters: HashMap::new(),
        colored: HashSet::new(),
        letter_weight: 256 * 1024 * 1024,
        images: HashMap::new(),
        anchors: anchor_positions(&layout.pages),
        links: Vec::new(),
        fields: Vec::new(),
        found_fields: Vec::new(),
        field_names: HashMap::new(),
        flat: setup.flat_fields,
        around: Around::NONE,
        structure: Structure::new(&clean(lang)),
        page: Size::ZERO,
        may_smooth: setup.e_invoice.is_none()
            && setup.standard.0.iter().all(|s| *s == PdfStandard::Ua1),
        version: configuration.version(),
        deadline: max_time.and_then(|t| std::time::Instant::now().checked_add(t)),
        written: 0,
    };
    for page in &layout.pages {
        let Size { w, h } = page.frame.size;
        let mut settings = PageSettings::from_wh(w as f32, h as f32)
            .ok_or_else(|| PdfError("a page has no size".into()))?;
        if let Some(label) = &page.label {
            settings = settings.with_page_label(PageLabel::new(None, Some(label.clone()), None));
        }
        let mut kpage = document.start_page_with(settings);
        let mut surface = kpage.surface();
        ex.page = page.frame.size;
        ex.structure.next_page();
        let ground = match &page.fill {
            None => Ok(()),
            Some(fill) => ex.shape(
                &mut surface,
                Point::ZERO,
                &Shape::rect(page.frame.size, fill.clone()),
                Transform::IDENTITY,
                Structure::root(),
            ),
        };
        ex.links.clear();
        let written = ex.frame(
            &mut surface,
            &page.frame,
            Point::ZERO,
            Transform::IDENTITY,
            Structure::root(),
            0,
        );
        ex.structure.finish(&mut surface);
        surface.finish();
        ground?;
        written?;
        for (area, dest, node) in join_links(std::mem::take(&mut ex.links)) {
            let Some(rect) = Rect::from_ltrb(
                area[0] as f32,
                area[1] as f32,
                area[2] as f32,
                area[3] as f32,
            ) else {
                continue;
            };
            let target = match &dest {
                Destination::Url(url) => {
                    Target::Action(Action::Link(LinkAction::new(super::address::ascii(url))))
                }
                Destination::Label(label) => match ex.anchors.get(label) {
                    Some((index, pos)) => Target::Destination(KDest::Xyz(XyzDestination::new(
                        *index,
                        KPoint::from_xy(pos.x as f32, pos.y as f32),
                    ))),
                    None => continue,
                },
            };
            let words = ex.structure.link_text(node).map_or_else(
                || match &dest {
                    Destination::Url(url) => url.to_string(),
                    Destination::Label(_) => "Link".to_owned(),
                },
                str::to_owned,
            );
            let annotation = Annotation::new_link(LinkAnnotation::new(rect, target), Some(words));
            if tagged {
                let id = kpage.add_tagged_annotation(annotation);
                ex.structure.add(node, id);
            } else {
                kpage.add_annotation(annotation);
            }
        }
        for (corners, number, node) in std::mem::take(&mut ex.found_fields) {
            let x = corners.map(|p| p.x);
            let y = corners.map(|p| p.y);
            let Some(rect) = Rect::from_ltrb(
                least(&x) as f32,
                least(&y) as f32,
                most(&x) as f32,
                most(&y) as f32,
            ) else {
                continue;
            };
            let place = format!("{}{number}", super::form::PLACE);
            let target = Target::Action(Action::Link(LinkAction::new(place)));
            let field = &ex.fields[number].field;
            let words = field.description.as_deref().unwrap_or(&field.name);
            let link = LinkAnnotation::new(rect, target);
            let annotation = Annotation::new_link(link, Some(clean(words)));
            if tagged {
                let id = kpage.add_tagged_annotation(annotation);
                ex.structure.add(node, id);
            } else {
                kpage.add_annotation(annotation);
            }
        }
        kpage.finish();
    }
    // What the fields look like is drawn on pages of its own, which are taken
    // out again afterwards.
    for field in ex.fields.clone() {
        for look in &field.looks {
            let mut kpage = document.start_page_with(
                PageSettings::from_wh(field.size.w as f32, field.size.h as f32)
                    .ok_or_else(|| PdfError("a field has no size".into()))?,
            );
            let mut surface = kpage.surface();
            ex.page = field.size;
            ex.structure.bare = true;
            let drawn = ex.frame(
                &mut surface,
                look,
                Point::ZERO,
                Transform::IDENTITY,
                Structure::root(),
                0,
            );
            ex.structure.bare = false;
            surface.finish();
            drawn?;
            kpage.finish();
        }
    }

    // Places that others can lead to, as with `report.pdf#results`.
    for label in &layout.labels {
        if let Some((index, pos)) = ex.anchors.get(label.as_str()) {
            let dest = XyzDestination::new(*index, KPoint::from_xy(pos.x as f32, pos.y as f32));
            // All labels differ, so that each of them finds room.
            let _ = document.register_named_destination(NamedDestination::new(label.clone(), dest));
        }
    }

    // Bookmarks, nested by heading level.
    let mut outline = Outline::new();
    let mut stack: Vec<(u8, OutlineNode)> = Vec::new();
    fn close(stack: &mut Vec<(u8, OutlineNode)>, outline: &mut Outline, down_to: u8) {
        while let Some((level, _)) = stack.last() {
            if *level < down_to {
                break;
            }
            let Some((_, node)) = stack.pop() else { break };
            match stack.last_mut() {
                Some((_, parent)) => parent.push_child(node),
                None => outline.push_child(node),
            }
        }
    }
    for entry in layout.outline.iter().filter(|e| e.bookmarked) {
        let Some((index, pos)) = ex.anchors.get(&entry.anchor) else {
            continue;
        };
        close(&mut stack, &mut outline, entry.level);
        let dest = XyzDestination::new(*index, KPoint::from_xy(0.0, pos.y as f32));
        stack.push((entry.level, OutlineNode::new(entry.title.clone(), dest)));
    }
    close(&mut stack, &mut outline, 0);
    document.set_outline(outline);
    if setup.standard.0.contains(&PdfStandard::Ua1)
        && let Some((text, level, before)) = ex.structure.skipped_level()
    {
        let shown: String = text.chars().take(60).collect();
        return Err(PdfError(if before == 0 {
            format!(
                "an accessible document begins with a heading of level 1, but \"{shown}\" has level {level}"
            )
        } else {
            format!(
                "an accessible document leaves out no level of headings, but \"{shown}\" has level {level} and follows one of level {before}"
            )
        }));
    }
    if tagged {
        document.set_tag_tree(std::mem::replace(&mut ex.structure, Structure::new("")).into_tree());
    }

    let mut meta = Metadata::new()
        .creator("Medu".to_owned())
        .language(clean(lang));
    if let Some(title) = &info.title {
        meta = meta.title(clean(title));
    }
    if !info.author.0.is_empty() {
        meta = meta.authors(info.author.0.iter().map(|s| clean(s)).collect());
    }
    if let Some(subject) = &info.subject {
        meta = meta.description(clean(subject));
    }
    if !info.keywords.0.is_empty() {
        meta = meta.keywords(info.keywords.0.iter().map(|s| clean(s)).collect());
    }
    if let Some(date) = info.date.as_deref().and_then(parse_date) {
        meta = meta.creation_date(date);
    }
    document.set_metadata(meta);
    let invoice = attach(&mut document, info, setup, files)?;

    let pdf = document.finish().map_err(|e| match e {
        krilla::error::KrillaError::Validation(errors) => {
            use krilla::configure::ValidationError as E;
            let mut reasons: Vec<&str> = Vec::new();
            for (error, _) in &errors {
                let reason = match error {
                    E::Transparency(_) => "it uses transparency, which the standard does not allow",
                    E::ContainsNotDefGlyph(..) => "a character has no glyph in any font",
                    E::NoCodepointMapping(..)
                    | E::InvalidCodepointMapping(..)
                    | E::UnicodePrivateArea(..) => "a glyph cannot be traced back to its text",
                    E::MissingDocumentDate => "it has no date; set info.date",
                    E::NoDocumentTitle => "it has no title; set info.title",
                    E::NoDocumentLanguage => "it has no language; set lang",
                    E::MissingCMYKProfile => "it uses CMYK colours without a colour profile; name one in pdf.cmyk_profile",
                    E::RestrictedLicense(_) => "a font does not allow embedding",
                    E::ImageInterpolation(_) => {
                        "a picture is smoothed, which the standard does not allow"
                    }
                    E::TooLongString | E::TooLongName | E::TooLongArray | E::TooLongDictionary => {
                        "a text or list in it is longer than the standard allows"
                    }
                    E::ContainsPostScript(_) => {
                        "it has a conic gradient, which the standard does not allow"
                    }
                    E::MissingAltText(_) => {
                        "a picture has no description; set alt, or alt \"\" if it is decoration"
                    }
                    E::MissingHeadingTitle => "a heading is empty",
                    E::EmbeddedFile(EmbedError::Existence, _) => {
                        "it has attachments, which only \"a-3b\", \"a-3u\", \"a-3a\", \"a-4f\" and \"a-4e\" allow"
                    }
                    E::EmbeddedFile(EmbedError::MissingDate, _) => {
                        "an attachment has no date; set info.date or the date of the attachment"
                    }
                    E::MissingTagging => "the standard needs a tagged document",
                    _ => "it breaks a rule of the standard",
                };
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
            PdfError(format!(
                "the document cannot be written to the PDF standard asked for: {}",
                reasons.join("; ")
            ))
        }
        // The picture itself would be written out as numbers.
        krilla::error::KrillaError::Image(_, _, why) => {
            let why = crate::export::pixels::in_words(&why);
            PdfError(format!("{BAD_PICTURE}{why}"))
        }
        other => PdfError(other.to_string().chars().take(300).collect()),
    })?;
    let pdf = if ex.fields.is_empty() {
        pdf
    } else {
        super::form::make(&pdf, &ex.fields)
            .ok_or_else(|| PdfError("the fields of the form could not be written".into()))?
    };
    #[cfg(feature = "encryption")]
    if let Some(encryption) = &setup.encryption {
        let is_new = setup.version == Some(crate::model::PdfVersion::V20);
        return super::encrypt::encrypt(&pdf, encryption, is_new).map_err(PdfError);
    }
    match invoice {
        None => Ok(pdf),
        Some(profile) => einvoice::mark(&pdf, profile).ok_or_else(|| {
            PdfError("the metadata of the electronic invoice could not be added".into())
        }),
    }
}
