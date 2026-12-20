//! What shapes and text are painted with: colours, gradients and patterns.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::decode::{Cx, Decode, Defs};
use crate::geom::{Angle, Color, Length, Point, Size, Transform};
use crate::values::{hsl_to_rgb, oklab_to_rgb, srgb_to_linear};
use crate::{keyword, object};

/// The most colours a gradient is made of once steps and repetitions are
/// worked out.
const MAX_STOPS: usize = 256;

/// The same for a conic gradient. Programs that show PDFs give up on more.
const MAX_CONIC_STOPS: usize = 64;

/// The area a gradient or pattern is fitted to: its top-left corner, seen
/// from the painted item, and its size.
pub type Area = (Point, Size);

/// What a shape or a text is painted with.
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    /// One colour.
    Solid(Color),
    /// A change from colour to colour. Without an area it is fitted to the
    /// painted shape.
    Gradient(Arc<Gradient>, Option<Area>),
    /// A small drawing repeated over the area.
    Pattern(Arc<Pattern>, Option<Area>),
    /// Content repeated over the area.
    Tile(Arc<Tile>, Option<Area>),
    /// Something that knows its place already, from a drawing.
    Placed(Arc<Placed>),
}

/// What happens beyond the ends of a gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spread {
    /// The last colour goes on.
    Pad,
    /// The colours begin again.
    Repeat,
    /// The colours run back and forth.
    Reflect,
}

/// A paint with its place, seen from the painted item.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// The way from the coordinates of the paint to those of the item.
    pub ts: Transform,
    /// What it is.
    pub kind: PlacedKind,
}

/// The kinds of paints that know their place.
#[derive(Debug, Clone, PartialEq)]
pub enum PlacedKind {
    /// A gradient along a line.
    Linear {
        /// The start.
        from: Point,
        /// The end.
        to: Point,
        /// The colours with their places from 0 to 1 in order.
        stops: Vec<(f64, Color)>,
        /// What happens beyond the ends.
        spread: Spread,
    },
    /// A gradient from one circle, usually within the other, to the other.
    Radial {
        /// The centre and radius of the first.
        from: (Point, f64),
        /// The centre and radius of the second.
        to: (Point, f64),
        /// The colours with their places from 0 to 1 in order.
        stops: Vec<(f64, Color)>,
        /// What happens beyond the ends.
        spread: Spread,
    },
    /// Repeated content.
    Tile(Arc<Tile>),
}

impl Paint {
    /// Whether what is below can be seen through any part of it.
    pub fn is_see_through(&self) -> bool {
        let clear = |c: &Color| c.alpha() < 1.0;
        match self {
            Self::Solid(c) => clear(c),
            Self::Gradient(g, _) => g.stops.iter().any(|s| clear(&s.1)),
            Self::Pattern(p, _) => clear(&p.color) || p.background.as_ref().is_none_or(clear),
            Self::Tile(..) => true,
            Self::Placed(p) => match &p.kind {
                PlacedKind::Linear { stops, .. } | PlacedKind::Radial { stops, .. } => {
                    stops.iter().any(|s| clear(&s.1))
                }
                PlacedKind::Tile(_) => true,
            },
        }
    }
}

impl Default for Paint {
    fn default() -> Self {
        Self::Solid(Color::BLACK)
    }
}

impl Paint {
    /// A representative colour, used where nothing else can be.
    pub fn color(&self) -> Color {
        match self {
            Self::Solid(c) => *c,
            Self::Gradient(g, _) => g.at(0.5),
            Self::Pattern(p, _) => p.color,
            Self::Tile(..) => Color::Luma(0.5, 0.0),
            Self::Placed(p) => match &p.kind {
                PlacedKind::Linear { stops, .. } | PlacedKind::Radial { stops, .. } => stops
                    .get(stops.len() / 2)
                    .map_or(Color::Luma(0.5, 0.0), |s| s.1),
                PlacedKind::Tile(_) => Color::Luma(0.5, 0.0),
            },
        }
    }

    /// Whether the paint looks different from place to place.
    pub fn varies(&self) -> bool {
        !matches!(self, Self::Solid(_))
    }

    /// Fits the paint to an area, unless it has one already.
    pub fn fit(&mut self, to: Area) {
        match self {
            Self::Solid(_) | Self::Placed(_) => {}
            Self::Gradient(_, area) | Self::Pattern(_, area) | Self::Tile(_, area) => {
                area.get_or_insert(to);
            }
        }
    }
}

impl From<Color> for Paint {
    fn from(c: Color) -> Self {
        Self::Solid(c)
    }
}

impl Paint {
    /// Whether an object describes a paint, by the keys one has to have.
    pub fn is_meant(m: &serde_json::Map<String, Value>) -> bool {
        ["gradient", "pattern", "tile"]
            .iter()
            .any(|key| m.contains_key(*key))
    }
}

impl Decode for Paint {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Object(m) if m.contains_key("pattern") => {
                let spec = PatternSpec::decode(v, cx)?;
                spec.build(cx).map(|p| Self::Pattern(Arc::new(p), None))
            }
            Value::Object(m) if m.contains_key("tile") => {
                if cx.in_tile {
                    cx.error("a tile cannot hold another one", None);
                    return None;
                }
                let written = v.to_string();
                if let Some(known) = cx.tiles.get(&written) {
                    return Some(Self::Tile(known.clone(), None));
                }
                cx.in_tile = true;
                let spec = cx.nested(|cx| TileSpec::decode(v, cx));
                cx.in_tile = false;
                let spec = spec?;
                cx.key("tile", |cx| {
                    crate::model::only_here(&spec.tile, "a tile", cx);
                    crate::model::no_pages(&spec.tile, "a tile", cx);
                });
                let tile = Arc::new(spec.build(cx)?);
                cx.tiles.insert(written, tile.clone());
                Some(Self::Tile(tile, None))
            }
            Value::Object(_) => {
                let spec = GradientSpec::decode(v, cx)?;
                spec.build(cx).map(|g| Self::Gradient(Arc::new(g), None))
            }
            _ => Color::decode(v, cx).map(Self::Solid),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let tile = TileSpec::schema(defs);
        for (key, least) in [("gap", 0.0), ("width", 0.5), ("height", 0.5)] {
            defs.refine(
                "TileSpec",
                key,
                json!({ "minimum": least, "maximum": 2000, "not": { "type": "string", "pattern": "em\\s*$" } }),
            );
        }
        json!({ "anyOf": [Color::schema(defs), GradientSpec::schema(defs), PatternSpec::schema(defs), tile] })
    }
}

keyword! {
    /// The shape of a gradient.
    pub enum GradientKind { Linear = "linear", Radial = "radial", Conic = "conic" }
}

keyword! {
    /// The colour space a gradient is mixed in.
    pub enum MixSpace {
        Oklab = "oklab",
        Oklch = "oklch",
        Rgb = "rgb",
        LinearRgb = "linear-rgb",
        Hsl = "hsl",
        Cmyk = "cmyk",
    }
}

keyword! {
    /// What a gradient or pattern is fitted to.
    pub enum PaintBase { Own = "self", Page = "page" }
}

/// A share of a whole: a number from 0 to 1 or a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Share(pub f64);

impl Decode for Share {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let share = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s
                .trim()
                .strip_suffix('%')
                .and_then(|s| s.trim().parse::<f64>().ok())
                .map(|p| p / 100.0),
            _ => None,
        };
        match share {
            Some(s) if s.is_finite() && s.abs() <= 100.0 => Some(Self(s)),
            _ => {
                cx.error(
                    format!("expected a share, found {}", crate::decode::describe(v)),
                    Some("write a percentage such as \"50%\", or a number from 0 to 1".into()),
                );
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        json!({
            "description": "A share: a percentage such as \"50%\", or a number from 0 to 1.",
            "anyOf": [{ "type": "number" }, { "type": "string" }]
        })
    }
}

/// A point given as shares of the width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharePoint(pub f64, pub f64);

impl Decode for SharePoint {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Array(a) if a.len() == 2 => {
                let x = cx.index(0, |cx| Share::decode(&a[0], cx));
                let y = cx.index(1, |cx| Share::decode(&a[1], cx));
                Some(Self(x?.0, y?.0))
            }
            _ => {
                cx.expected("a point as [x, y]", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "type": "array", "items": Share::schema(defs), "minItems": 2, "maxItems": 2 })
    }
}

object! {
    /// A colour at a place in a gradient.
    pub struct GradientStopParts {
        /// The colour.
        pub color: Color,
        /// Where along the gradient it stands: 0% is the start, 100% the end.
        pub at: Option<Share>,
    }
    required(color)
}

/// A colour, or a colour and its place.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientStop(GradientStopParts);

impl Decode for GradientStop {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Object(_) => GradientStopParts::decode(v, cx).map(Self),
            _ => Color::decode(v, cx).map(|color| Self(GradientStopParts { color, at: None })),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        json!({ "anyOf": [Color::schema(defs), GradientStopParts::schema(defs)] })
    }
}

object! {
    /// A gradient: colours that blend into each other.
    pub struct GradientSpec {
        /// The shape: linear, radial or conic.
        pub gradient: GradientKind,
        /// The colours, two or more; evenly spread unless they say where they stand.
        pub stops: Vec<GradientStop>,
        /// The direction of a linear gradient, or where a conic one starts. 0 runs to the right, 90 downwards.
        pub angle: Angle,
        /// The centre of a radial or conic gradient as shares of the width and height.
        pub center: SharePoint = SharePoint(0.5, 0.5),
        /// The radius of a radial gradient, as a share of the width and height.
        pub radius: Share = Share(0.5),
        /// The point a radial gradient starts from. By default its centre.
        pub focus: Option<SharePoint>,
        /// The radius a radial gradient starts with.
        pub focus_radius: Share,
        /// The colour space the colours are mixed in. CMYK colours are mixed in CMYK by default.
        pub space: Option<MixSpace>,
        /// The number of even bands the gradient is cut into, instead of a smooth change.
        pub steps: Option<u32>,
        /// How many times the gradient is repeated.
        pub repeat: u32 = 1,
        /// Whether every other repetition runs backwards.
        pub mirror: bool,
        /// What the gradient is fitted to: the shape or paragraph itself, or the page.
        pub relative: PaintBase,
    }
    required(gradient, stops)
}

/// The outline of a gradient. Positions are shares of the area.
#[derive(Debug, Clone, PartialEq)]
pub enum GradientShape {
    /// Along a direction.
    Linear(Angle),
    /// From one circle to another.
    Radial {
        /// The centre of the outer circle.
        center: (f64, f64),
        /// Its radius.
        radius: f64,
        /// The centre of the inner circle.
        focus: (f64, f64),
        /// Its radius.
        focus_radius: f64,
    },
    /// Around a point.
    Conic {
        /// The point.
        center: (f64, f64),
        /// Where the first colour stands.
        angle: Angle,
    },
}

/// A gradient ready to be drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    /// Its shape.
    pub shape: GradientShape,
    /// The colours with their places from 0 to 1 in order, close enough to
    /// each other that they can be mixed in RGB (or CMYK, if all are CMYK).
    pub stops: Vec<(f64, Color)>,
    /// What it is fitted to.
    pub base: PaintBase,
}

impl GradientSpec {
    fn build(self, cx: &mut Cx) -> Option<Gradient> {
        let count = self.stops.len();
        if !(2..=32).contains(&count) {
            cx.key("stops", |cx| {
                cx.error("a gradient has 2 to 32 colours", None);
            });
            return None;
        }
        if !(1..=32).contains(&self.repeat) {
            cx.key("repeat", |cx| {
                cx.error("a gradient is repeated 1 to 32 times", None);
            });
            return None;
        }
        if self.steps.is_some_and(|s| !(2..=64).contains(&s)) {
            cx.key("steps", |cx| cx.error("there can be 2 to 64 steps", None));
            return None;
        }
        let shape = match self.gradient {
            GradientKind::Linear => GradientShape::Linear(self.angle),
            GradientKind::Radial => {
                let focus = self.focus.unwrap_or(self.center);
                let (dx, dy) = (focus.0 - self.center.0, focus.1 - self.center.1);
                let (r, fr) = (self.radius.0, self.focus_radius.0);
                // Beyond that the PDF format leaves open what is drawn.
                if !(r > 0.0 && fr >= 0.0 && dx.hypot(dy) + fr < r) {
                    cx.error(
                        "the focus of a radial gradient has to lie within its radius",
                        None,
                    );
                    return None;
                }
                GradientShape::Radial {
                    center: (self.center.0, self.center.1),
                    radius: r,
                    focus: (focus.0, focus.1),
                    focus_radius: fr,
                }
            }
            GradientKind::Conic => GradientShape::Conic {
                center: (self.center.0, self.center.1),
                angle: self.angle,
            },
        };

        let is_cmyk = |s: &GradientStop| matches!(s.0.color, Color::Cmyk(..));
        let all_cmyk = self.stops.iter().all(is_cmyk);
        let space = self.space.unwrap_or(if all_cmyk {
            MixSpace::Cmyk
        } else {
            MixSpace::Oklab
        });
        if space == MixSpace::Cmyk && !all_cmyk {
            cx.error(
                "only CMYK colours can be mixed in CMYK",
                Some("write every colour as cmyk(...), or choose another space".into()),
            );
            return None;
        }

        // Places left out are spread evenly between the known ones.
        let mut places: Vec<Option<f64>> = self.stops.iter().map(|s| s.0.at.map(|a| a.0)).collect();
        places[0].get_or_insert(0.0);
        places[count - 1].get_or_insert(1.0);
        let mut known = 0;
        for i in 1..count {
            if let Some(b) = places[i] {
                let a = places[known].unwrap_or(0.0);
                let apart = (b - a) / (i - known) as f64;
                for (k, place) in places[known + 1..i].iter_mut().enumerate() {
                    *place = Some(a + apart * (k + 1) as f64);
                }
                known = i;
            }
        }
        let places: Vec<f64> = places.into_iter().flatten().collect();
        if places.iter().any(|p| !(0.0..=1.0).contains(p)) || places.windows(2).any(|w| w[0] > w[1])
        {
            cx.key("stops", |cx| {
                cx.error(
                    "the places of the colours have to run from 0% to 100% in order",
                    None,
                );
            });
            return None;
        }
        let colors: Vec<(f64, Color)> = places
            .into_iter()
            .zip(self.stops.iter().map(|s| s.0.color))
            .collect();

        // One pass through the colours.
        let mut once: Vec<(f64, Color)> = Vec::new();
        match self.steps {
            Some(n) => {
                for i in 0..n {
                    let c = sample(&colors, f64::from(i) / f64::from(n - 1), space);
                    once.push((f64::from(i) / f64::from(n), c));
                    once.push((f64::from(i + 1) / f64::from(n), c));
                }
            }
            None => {
                let max = if self.gradient == GradientKind::Conic {
                    MAX_CONIC_STOPS
                } else {
                    MAX_STOPS
                };
                let room = max / self.repeat as usize / count;
                let parts = match space {
                    MixSpace::Cmyk if self.gradient == GradientKind::Conic => room.clamp(1, 16),
                    MixSpace::Rgb | MixSpace::Cmyk => 1,
                    MixSpace::Oklab | MixSpace::LinearRgb => room.clamp(1, 16),
                    MixSpace::Oklch | MixSpace::Hsl => room.clamp(1, 32),
                };
                once.push(colors[0]);
                for w in colors.windows(2) {
                    let ((a, ca), (b, cb)) = (w[0], w[1]);
                    if b > a {
                        for k in 1..parts {
                            let t = k as f64 / parts as f64;
                            once.push((a + (b - a) * t, mix(ca, cb, t, space)));
                        }
                    }
                    once.push((b, cb));
                }
            }
        }
        let n = f64::from(self.repeat);
        let mut stops = Vec::with_capacity(once.len() * self.repeat as usize);
        for i in 0..self.repeat {
            let place = |p: f64| ((f64::from(i) + p) / n).clamp(0.0, 1.0);
            if self.mirror && i % 2 == 1 {
                stops.extend(once.iter().rev().map(|(p, c)| (place(1.0 - p), *c)));
            } else {
                stops.extend(once.iter().map(|(p, c)| (place(*p), *c)));
            }
        }
        // Everything in one space, as the PDF format wants it. The colours of a
        // conic gradient can only be written in RGB.
        if !all_cmyk || space != MixSpace::Cmyk || self.gradient == GradientKind::Conic {
            for (_, c) in &mut stops {
                let [r, g, b, a] = c.to_rgba();
                *c = Color::Rgb(r, g, b, a);
            }
        }
        let max = if self.gradient == GradientKind::Conic {
            MAX_CONIC_STOPS * 3 / 2
        } else {
            MAX_STOPS * 2
        };
        if stops.len() > max {
            cx.error(
                "the gradient has too many colours, steps and repetitions together",
                None,
            );
            return None;
        }
        if stops.len() > cx.gradient_room {
            if cx.gradient_room > 0 {
                cx.gradient_room = 0;
                cx.error("the document has too many gradients", None);
            }
            return None;
        }
        cx.gradient_room -= stops.len();
        Some(Gradient {
            shape,
            stops,
            base: self.relative,
        })
    }
}

impl Gradient {
    /// The stops in RGB. Between colours for print there are more of them,
    /// as what inks look like does not change evenly with their amounts.
    pub fn on_screen(&self) -> Vec<(f64, Color)> {
        const PARTS: usize = 16;
        let mut out = Vec::with_capacity(self.stops.len());
        let mut last: Option<(f64, Color)> = None;
        for &(at, color) in &self.stops {
            if let Some((a, before @ Color::Cmyk(..))) = last
                && matches!(color, Color::Cmyk(..))
                && at > a
                && before != color
            {
                out.extend((1..PARTS).map(|i| {
                    let t = i as f64 / PARTS as f64;
                    (a + (at - a) * t, mix(before, color, t, MixSpace::Cmyk))
                }));
            }
            out.push((at, color));
            last = Some((at, color));
        }
        out
    }

    /// The colour at a place from 0 to 1.
    pub fn at(&self, t: f64) -> Color {
        let cmyk = matches!(self.stops.first(), Some((_, Color::Cmyk(..))));
        sample(
            &self.stops,
            t,
            if cmyk { MixSpace::Cmyk } else { MixSpace::Rgb },
        )
    }
}

/// The colour at `t` among colours in order.
fn sample(stops: &[(f64, Color)], t: f64, space: MixSpace) -> Color {
    let Some(first) = stops.first() else {
        return Color::BLACK;
    };
    if t <= first.0 {
        return first.1;
    }
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if t <= b {
            return if b > a {
                mix(ca, cb, (t - a) / (b - a), space)
            } else {
                cb
            };
        }
    }
    stops.last().map_or(Color::BLACK, |s| s.1)
}

/// Mixes two colours; `t` is the share of the second.
fn mix(a: Color, b: Color, t: f64, space: MixSpace) -> Color {
    let line = |x: f64, y: f64| x + (y - x) * t;
    if let (MixSpace::Cmyk, Color::Cmyk(c, m, y, k), Color::Cmyk(c2, m2, y2, k2)) = (space, a, b) {
        let f = |x: f32, y: f32| line(f64::from(x), f64::from(y)) as f32;
        return Color::Cmyk(f(c, c2), f(m, m2), f(y, y2), f(k, k2));
    }
    let (p, q) = (a.to_rgba().map(f64::from), b.to_rgba().map(f64::from));
    let alpha = line(p[3], q[3]) as f32;
    match space {
        MixSpace::Rgb | MixSpace::Cmyk => Color::Rgb(
            line(p[0], q[0]) as f32,
            line(p[1], q[1]) as f32,
            line(p[2], q[2]) as f32,
            alpha,
        ),
        MixSpace::LinearRgb => {
            let f = |i: usize| {
                crate::values::linear_to_srgb(line(srgb_to_linear(p[i]), srgb_to_linear(q[i])))
            };
            Color::Rgb(f(0), f(1), f(2), alpha)
        }
        MixSpace::Oklab => {
            let (u, v) = (rgb_to_oklab(p), rgb_to_oklab(q));
            oklab_to_rgb(line(u[0], v[0]), line(u[1], v[1]), line(u[2], v[2]), alpha)
        }
        MixSpace::Oklch => {
            let polar = |c: [f64; 3]| {
                (
                    c[0],
                    c[1].hypot(c[2]),
                    c[2].atan2(c[1]).to_degrees().rem_euclid(360.0),
                )
            };
            let (u, v) = (polar(rgb_to_oklab(p)), polar(rgb_to_oklab(q)));
            let h = hue_between(u.2, v.2, u.1 < 1.0e-4, v.1 < 1.0e-4, t).to_radians();
            let c = line(u.1, v.1);
            oklab_to_rgb(line(u.0, v.0), c * h.cos(), c * h.sin(), alpha)
        }
        MixSpace::Hsl => {
            let (u, v) = (rgb_to_hsl(p), rgb_to_hsl(q));
            let h = hue_between(u.0, v.0, u.1 < 1.0e-6, v.1 < 1.0e-6, t);
            hsl_to_rgb(h, line(u.1, v.1), line(u.2, v.2), alpha)
        }
    }
}

/// A hue between two others, taking the shorter way round. Greys have no hue
/// and take on the one of the other colour.
fn hue_between(a: f64, b: f64, a_grey: bool, b_grey: bool, t: f64) -> f64 {
    match (a_grey, b_grey) {
        (true, _) => b,
        (_, true) => a,
        _ => {
            let d = (b - a + 180.0).rem_euclid(360.0) - 180.0;
            (a + d * t).rem_euclid(360.0)
        }
    }
}

fn rgb_to_oklab(c: [f64; 4]) -> [f64; 3] {
    let [r, g, b] = [c[0], c[1], c[2]].map(srgb_to_linear);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

fn rgb_to_hsl(c: [f64; 4]) -> (f64, f64, f64) {
    let [r, g, b, _] = c;
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let l = (max + min) / 2.0;
    if d <= 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1.0e-9);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s.min(1.0), l)
}

keyword! {
    /// What a pattern shows.
    pub enum PatternKind { Stripes = "stripes", Grid = "grid", Dots = "dots", Checks = "checks" }
}

object! {
    /// A pattern: stripes, a grid, dots or checks repeated over an area.
    pub struct PatternSpec {
        /// What is repeated: stripes, grid, dots or checks.
        pub pattern: PatternKind,
        /// The colour of the lines, dots or squares.
        pub color: Color = Color::Luma(0.6, 1.0),
        /// The colour between them. By default what lies below shows through.
        pub background: Option<Color>,
        /// The distance from one line or dot to the next, or the side of a square.
        pub gap: Length = Length::pt(6.0),
        /// The width of the lines or dots.
        pub thickness: Length = Length::pt(1.0),
        /// How far the pattern is turned. Stripes run from left to right at 0.
        pub angle: Angle,
        /// What the pattern is fitted to: the shape or paragraph itself, or the page.
        pub relative: PaintBase,
    }
    required(pattern)
}

/// A pattern ready to be drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    /// What is repeated.
    pub kind: PatternKind,
    /// Its colour.
    pub color: Color,
    /// The colour between.
    pub background: Option<Color>,
    /// The distance between repetitions in points.
    pub gap: f64,
    /// The width of lines and dots in points.
    pub thickness: f64,
    /// How far the pattern is turned.
    pub angle: Angle,
    /// What it is fitted to.
    pub base: PaintBase,
}

impl PatternSpec {
    fn build(self, cx: &mut Cx) -> Option<Pattern> {
        for (key, l) in [("gap", self.gap), ("thickness", self.thickness)] {
            if l.em != 0.0 {
                cx.key(key, |cx| {
                    cx.error("em is not known here; use pt, mm or cm", None);
                });
                return None;
            }
        }
        if !(1.0..=2000.0).contains(&self.gap.abs) {
            cx.key("gap", |cx| {
                cx.error("the gap has to be between 1pt and 2000pt", None);
            });
            return None;
        }
        if self.pattern != PatternKind::Checks
            && !(self.thickness.abs > 0.0 && self.thickness.abs <= self.gap.abs)
        {
            cx.key("thickness", |cx| {
                cx.error("the thickness has to be above 0 and at most the gap", None);
            });
            return None;
        }
        Some(Pattern {
            kind: self.pattern,
            color: self.color,
            background: self.background,
            gap: self.gap.abs,
            thickness: self.thickness.abs,
            angle: self.angle,
            base: self.relative,
        })
    }
}

object! {
    /// Content repeated over an area, such as a logo or a word.
    pub struct TileSpec {
        /// What is repeated.
        pub tile: crate::model::Content,
        /// The width of the content. By default it is as wide as it needs to be.
        pub width: Option<Length>,
        /// The height of the content. By default it is as high as it needs to be.
        pub height: Option<Length>,
        /// The space between repetitions.
        pub gap: Length,
        /// How far the whole is turned.
        pub angle: Angle,
        /// What it is fitted to: the shape or paragraph itself, or the page.
        pub relative: PaintBase,
    }
    required(tile)
}

/// Repeated content.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// What is repeated.
    pub content: crate::model::Content,
    /// Its width and height in points, if they are given.
    pub size: (Option<f64>, Option<f64>),
    /// The space between repetitions in points.
    pub gap: f64,
    /// How far the whole is turned.
    pub angle: Angle,
    /// What it is fitted to.
    pub base: PaintBase,
    /// The finished content, as large as the piece that is repeated. It is
    /// made once the pages are.
    pub frame: Option<crate::frame::Frame>,
}

impl TileSpec {
    fn build(self, cx: &mut Cx) -> Option<Tile> {
        let sides = [
            ("gap", Some(self.gap), 0.0),
            ("width", self.width, 0.5),
            ("height", self.height, 0.5),
        ];
        for (key, l, least) in sides {
            let Some(l) = l else { continue };
            let wrong = if l.em != 0.0 {
                "em is not known here; use pt, mm or cm".to_owned()
            } else if !(least..=2000.0).contains(&l.abs) {
                format!("this has to be between {least}pt and 2000pt")
            } else {
                continue;
            };
            cx.key(key, |cx| cx.error(wrong, None));
            return None;
        }
        if cx.tile_room == 0 {
            cx.error("the document has too many tiles", None);
            return None;
        }
        cx.tile_room -= 1;
        Some(Tile {
            content: self.tile,
            size: (self.width.map(|l| l.abs), self.height.map(|l| l.abs)),
            gap: self.gap.abs,
            angle: self.angle,
            base: self.relative,
            frame: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(v: Value) -> Result<Arc<Gradient>, String> {
        let mut cx = Cx::new(8);
        match Paint::decode(&v, &mut cx) {
            Some(Paint::Gradient(g, _)) if cx.is_ok() => Ok(g),
            _ => Err(cx
                .finish()
                .first()
                .map_or(String::new(), |p| p.message.clone())),
        }
    }

    fn near(a: Color, b: [f32; 4]) {
        for (x, y) in a.to_rgba().iter().zip(b) {
            assert!((x - y).abs() < 0.01, "{a:?} is not {b:?}");
        }
    }

    #[test]
    fn colours_mix_in_their_space() {
        let g = gradient(json!({"gradient": "linear", "stops": ["#f00", "#00f"], "space": "rgb"}))
            .expect("gradient");
        near(g.at(0.5), [0.5, 0.0, 0.5, 1.0]);
        let g =
            gradient(json!({"gradient": "linear", "stops": ["#f00", "#00f"]})).expect("gradient");
        near(g.at(0.0), [1.0, 0.0, 0.0, 1.0]);
        near(g.at(1.0), [0.0, 0.0, 1.0, 1.0]);
        near(g.at(0.5), [0.549, 0.325, 0.635, 1.0]);
        // Red to blue over the shorter way passes magenta, not green.
        let g = gradient(json!({"gradient": "linear", "stops": ["#f00", "#00f"], "space": "hsl"}))
            .expect("gradient");
        near(g.at(0.5), [1.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn places_are_filled_in_and_checked() {
        let g = gradient(json!({"gradient": "linear", "space": "rgb",
            "stops": ["#000", {"color": "#fff", "at": "20%"}, "#000", "#fff"]}))
        .expect("gradient");
        let places: Vec<f64> = g.stops.iter().map(|s| (s.0 * 100.0).round()).collect();
        assert_eq!(places, [0.0, 20.0, 60.0, 100.0]);
        assert!(
            gradient(json!({"gradient": "linear", "stops": [{"color": "red", "at": "80%"}, {"color": "blue", "at": "20%"}]}))
                .is_err()
        );
        assert!(gradient(json!({"gradient": "linear", "stops": ["red"]})).is_err());
        assert!(
            gradient(json!({"gradient": "linear", "stops": ["red", "blue"], "space": "cmyk"}))
                .is_err()
        );
    }

    #[test]
    fn steps_and_repetitions() {
        let g = gradient(
            json!({"gradient": "linear", "stops": ["#000", "#fff"], "steps": 2,
            "repeat": 2, "mirror": true}),
        )
        .expect("gradient");
        near(g.at(0.1), [0.0, 0.0, 0.0, 1.0]);
        near(g.at(0.4), [1.0, 1.0, 1.0, 1.0]);
        near(g.at(0.6), [1.0, 1.0, 1.0, 1.0]);
        near(g.at(0.9), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_focus_outside_is_refused() {
        let err = gradient(json!({"gradient": "radial", "stops": ["red", "blue"],
            "focus": ["0%", "0%"]}))
        .expect_err("refused");
        assert!(err.contains("focus"), "{err}");
    }

    #[test]
    fn many_gradients_are_refused() {
        let mut cx = Cx::new(8);
        let v = json!({"gradient": "linear", "stops": ["red", "blue"], "repeat": 8});
        let mut made = 0;
        while Paint::decode(&v, &mut cx).is_some() {
            made += 1;
            assert!(made < 1_000_000);
        }
        assert!(made > 1000);
        assert_eq!(cx.finish().len(), 1);
    }
}
