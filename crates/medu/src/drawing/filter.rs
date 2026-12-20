//! Filters of drawings, such as shadows and blur. What is filtered becomes
//! pixels.

use std::collections::HashMap;
use std::sync::Arc;

use roxmltree::Node;

use super::{Look, Own, Reader, css, region, tag, url};
use crate::export::draw::CompositeMode;
use crate::export::pixels::Pixels;
use crate::export::raster;
use crate::frame::{Frame, ImageItem, Item, Mix};
use crate::geom::{Color, Point, Size};
use crate::image::{ImageFormat, Picture};
use crate::layout::{Error, Result};
use crate::values::{linear_to_srgb, srgb_to_linear};

/// The most pixels of what one filter makes; larger areas are coarser.
const MAX_PIXELS: f64 = 4.0e6;
/// The most pixels of all steps of all filters of a drawing.
const MAX_WORK: usize = 400_000_000;
/// The most steps of a filter.
const MAX_STEPS: usize = 64;

/// Pixels with red, green, blue and opacity; the colours are multiplied by
/// the opacity.
#[derive(Clone)]
struct Sheet {
    data: Vec<[f32; 4]>,
    /// Whether the colours are in linear light.
    linear: bool,
}

/// The part of the drawing that is filtered.
struct Area {
    at: Point,
    size: Size,
    w: usize,
    h: usize,
    /// Pixels per unit of the drawing.
    sx: f64,
    sy: f64,
}

impl Sheet {
    fn empty(area: &Area, linear: bool) -> Self {
        Self {
            data: vec![[0.0; 4]; area.w * area.h],
            linear,
        }
    }

    /// The same colours, in linear light or not.
    fn within(mut self, linear: bool) -> Self {
        if self.linear != linear {
            self.linear = linear;
            for p in &mut self.data {
                let a = p[3];
                if a <= 0.0 {
                    continue;
                }
                for v in &mut p[..3] {
                    let c = f64::from((*v / a).clamp(0.0, 1.0));
                    let c = if linear {
                        srgb_to_linear(c) as f32
                    } else {
                        linear_to_srgb(c)
                    };
                    *v = c * a;
                }
            }
        }
        self
    }

    /// Changes the colours, which are not multiplied by the opacity here.
    fn recolor(&mut self, f: impl Fn([f32; 4]) -> [f32; 4]) {
        for p in &mut self.data {
            let a = p[3];
            let plain = if a > 0.0 {
                [p[0] / a, p[1] / a, p[2] / a, a]
            } else {
                [0.0; 4]
            };
            let c = f(plain).map(|v| {
                if v.is_finite() {
                    v.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
            *p = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        }
    }
}

/// Softens one row or column: `at(i)` is the place of its part `i`.
fn soften(
    data: &mut [[f32; 4]],
    line: &mut Vec<[f32; 4]>,
    n: usize,
    at: impl Fn(usize) -> usize,
    sigma: f64,
) {
    let get = |data: &[[f32; 4]], i: usize| data.get(at(i)).copied().unwrap_or([0.0; 4]);
    if sigma < 2.0 {
        let reach = (sigma * 3.0).ceil() as usize;
        let weight = |d: usize| (-((d * d) as f64) / (2.0 * sigma * sigma)).exp();
        let sum = weight(0) + 2.0 * (1..=reach).map(weight).sum::<f64>();
        let weights: Vec<f32> = (0..=reach).map(|d| (weight(d) / sum) as f32).collect();
        line.clear();
        line.extend((0..n).map(|i| {
            let mut out = [0.0; 4];
            for (d, w) in weights.iter().enumerate() {
                for (k, j) in [i.checked_sub(d), Some(i + d)].into_iter().enumerate() {
                    if let Some(j) = j.filter(|j| *j < n && (d > 0 || k == 0)) {
                        let p = get(data, j);
                        for c in 0..4 {
                            out[c] += p[c] * w;
                        }
                    }
                }
            }
            out
        }));
        for (i, p) in line.iter().enumerate() {
            if let Some(to) = data.get_mut(at(i)) {
                *to = *p;
            }
        }
        return;
    }
    // Three averages in a row come close to the real curve.
    let d = (sigma * 3.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
    let d = d.max(1);
    let spans = if d % 2 == 1 {
        [(d / 2, d / 2); 3]
    } else {
        [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)]
    };
    for (before, after) in spans {
        let part = 1.0 / (before + after + 1) as f64;
        line.clear();
        line.extend((0..n).map(|i| get(data, i)));
        let mut sum = [0.0_f64; 4];
        let add = |sum: &mut [f64; 4], p: [f32; 4], sign: f64| {
            for c in 0..4 {
                sum[c] += sign * f64::from(p[c]);
            }
        };
        for p in line.iter().take(after) {
            add(&mut sum, *p, 1.0);
        }
        for i in 0..n {
            if let Some(p) = line.get(i + after) {
                add(&mut sum, *p, 1.0);
            }
            if let Some(p) = i.checked_sub(before + 1).and_then(|j| line.get(j)) {
                add(&mut sum, *p, -1.0);
            }
            if let Some(to) = data.get_mut(at(i)) {
                *to = sum.map(|v| (v * part).max(0.0) as f32);
            }
        }
    }
}

fn blur(sheet: &mut Sheet, area: &Area, sx: f64, sy: f64) {
    let mut line = Vec::new();
    if sx > 0.05 {
        for y in 0..area.h {
            soften(&mut sheet.data, &mut line, area.w, |i| y * area.w + i, sx);
        }
    }
    if sy > 0.05 {
        for x in 0..area.w {
            soften(&mut sheet.data, &mut line, area.h, |i| i * area.w + x, sy);
        }
    }
}

fn shifted(sheet: &Sheet, area: &Area, dx: f64, dy: f64) -> Sheet {
    let (dx, dy) = ((dx * area.sx).round() as i64, (dy * area.sy).round() as i64);
    let mut out = Sheet::empty(area, sheet.linear);
    for y in 0..area.h as i64 {
        for x in 0..area.w as i64 {
            let (fx, fy) = (x - dx, y - dy);
            if fx >= 0
                && fy >= 0
                && (fx as usize) < area.w
                && (fy as usize) < area.h
                && let Some(p) = sheet.data.get(fy as usize * area.w + fx as usize)
                && let Some(to) = out.data.get_mut(y as usize * area.w + x as usize)
            {
                *to = *p;
            }
        }
    }
    out
}

/// Lays one over the other.
fn mixed(mode: CompositeMode, top: &Sheet, below: &Sheet) -> Sheet {
    let mut out = below.clone();
    for (b, s) in out.data.iter_mut().zip(&top.data) {
        *b = raster::composite(mode, *s, *b);
    }
    out
}

fn flooded(area: &Area, color: Color, opacity: f64, linear: bool) -> Sheet {
    let [r, g, b, a] = color.to_rgba();
    let a = a * opacity as f32;
    let sheet = Sheet {
        data: vec![[r * a, g * a, b * a, a]; area.w * area.h],
        linear: false,
    };
    sheet.within(linear)
}

fn color_matrix(kind: &str, values: &[f64]) -> Option<[f64; 20]> {
    let mut m = [0.0; 20];
    m[18] = 1.0;
    let first = values.first().copied();
    let rows: [[f64; 3]; 3] = match kind {
        "" | "matrix" => {
            if values.is_empty() {
                let mut same = [0.0; 20];
                for i in 0..4 {
                    same[i * 6] = 1.0;
                }
                return Some(same);
            }
            return values.try_into().ok();
        }
        "saturate" => {
            let s = first.unwrap_or(1.0);
            let l = [0.2126, 0.7152, 0.0722];
            std::array::from_fn(|i| {
                std::array::from_fn(|j| l[j] * (1.0 - s) + if i == j { s } else { 0.0 })
            })
        }
        "hueRotate" => {
            let (sin, cos) = first.unwrap_or(0.0).to_radians().sin_cos();
            [
                [
                    0.213 + cos * 0.787 - sin * 0.213,
                    0.715 - cos * 0.715 - sin * 0.715,
                    0.072 - cos * 0.072 + sin * 0.928,
                ],
                [
                    0.213 - cos * 0.213 + sin * 0.143,
                    0.715 + cos * 0.285 + sin * 0.140,
                    0.072 - cos * 0.072 - sin * 0.283,
                ],
                [
                    0.213 - cos * 0.213 - sin * 0.787,
                    0.715 - cos * 0.715 + sin * 0.715,
                    0.072 + cos * 0.928 + sin * 0.072,
                ],
            ]
        }
        "luminanceToAlpha" => {
            m[18] = 0.0;
            m[15..18].copy_from_slice(&[0.2126, 0.7152, 0.0722]);
            return Some(m);
        }
        _ => return None,
    };
    for (i, row) in rows.iter().enumerate() {
        m[i * 5..i * 5 + 3].copy_from_slice(row);
    }
    Some(m)
}

/// What a function such as `feFuncR` makes of a value.
fn transfer(node: Node) -> impl Fn(f32) -> f32 + use<> {
    let kind = node.attribute("type").unwrap_or("identity").to_owned();
    let get = |name: &str, usual: f64| {
        node.attribute(name)
            .and_then(css::number)
            .map_or(usual, |v| v.0)
    };
    let table: Vec<f64> = css::numbers(node.attribute("tableValues").unwrap_or(""));
    let (slope, intercept) = (get("slope", 1.0), get("intercept", 0.0));
    let (amplitude, exponent, offset) = (
        get("amplitude", 1.0),
        get("exponent", 1.0),
        get("offset", 0.0),
    );
    move |v| {
        let c = f64::from(v);
        let out = match kind.as_str() {
            "table" if table.len() > 1 => {
                let n = table.len() - 1;
                let k = ((c * n as f64) as usize).min(n - 1);
                let t = c * n as f64 - k as f64;
                table[k] + (table[k + 1] - table[k]) * t
            }
            "discrete" if !table.is_empty() => {
                table[((c * table.len() as f64) as usize).min(table.len() - 1)]
            }
            "linear" => slope * c + intercept,
            "gamma" => amplitude * c.powf(exponent) + offset,
            _ => c,
        };
        out as f32
    }
}

impl<'a, 'i> Reader<'a, 'i, '_, '_> {
    /// The pixels of a filter: the area of `inner` is made small enough.
    fn work(&mut self, area: &Area, times: usize) -> Result<()> {
        self.filtered = self
            .filtered
            .saturating_add((area.w * area.h).saturating_mul(times));
        if self.filtered > MAX_WORK {
            return Err(Error::Limit(
                "the filters of a drawing take too much work".into(),
            ));
        }
        self.engine.ticks(64 * times.min(64))
    }

    /// Applies what the property `filter` says. `None` if nothing is left.
    pub(super) fn filter(
        &mut self,
        value: &str,
        inner: Frame,
        bounds: (Point, Point),
        look: &Look,
    ) -> Result<Option<Frame>> {
        let node = match url(value) {
            Some((_, "")) => match self.named(value) {
                Some(node) if tag(node) == Some("filter") => Some(node),
                // A name that leads nowhere means no filter.
                _ => return Ok(Some(inner)),
            },
            Some(_) => {
                self.note("has several filters at once, which are left out");
                return Ok(Some(inner));
            }
            None => None,
        };
        let em = look.type_.size;
        let functions = if node.is_none() {
            let Some(list) = functions(value, em) else {
                self.note("has a filter of CSS that is not known; it is left out");
                return Ok(Some(inner));
            };
            list
        } else {
            Vec::new()
        };
        let (at, size) = match node {
            Some(node) => {
                let own = self.own(node)?;
                let its = self.look_there(node, look.view)?;
                region(&own, "filterUnits", &its, bounds, true)
            }
            None => {
                // Room for what reaches beyond the edges.
                let room = functions
                    .iter()
                    .map(|f| match f {
                        Function::Blur(s) => 3.0 * s,
                        Function::Shadow { dx, dy, blur, .. } => dx.abs().max(dy.abs()) + 3.0 * blur,
                    })
                    .sum::<f64>()
                    // The width of lines is no part of the box.
                    + look.width;
                let (a, b) = bounds;
                (
                    Point::new(a.x - room, a.y - room),
                    Size::new(b.x - a.x + 2.0 * room, b.y - a.y + 2.0 * room),
                )
            }
        };
        if !(size.w > 0.0 && size.h > 0.0) {
            return Ok(None);
        }
        let mut grain = look.grain.clamp(1e-6, 1e6);
        let pixels = size.w * grain * size.h * grain;
        // The more work is done already, the coarser the filters become.
        let steps = node.map_or(functions.len(), |n| {
            let steps = n.children().filter(Node::is_element);
            steps.take(MAX_STEPS).count()
        });
        let room = MAX_WORK.saturating_sub(self.filtered) as f64 / (8 * (4 * steps + 1)) as f64;
        let most = room.min(MAX_PIXELS);
        if pixels > most {
            let by = (most / pixels).sqrt();
            if by < 0.05 && most < MAX_PIXELS {
                self.note("has too many filters; some are left out");
                return Ok(Some(inner));
            }
            if by < 0.4 && most < MAX_PIXELS {
                self.note("has many filters; some are drawn coarser");
            }
            grain *= by;
        }
        let side = |v: f64| (v * grain).ceil().clamp(1.0, 20_000.0);
        let (w, h) = (side(size.w), side(size.h));
        let area = Area {
            at,
            size,
            w: w as usize,
            h: h as usize,
            sx: w / size.w,
            sy: h / size.h,
        };
        if area.w * area.h > 2 * MAX_PIXELS as usize {
            return Ok(None);
        }
        self.work(&area, 1)?;
        let clock = self.engine.clock();
        let source = raster::draw_frame(&inner, at, size, (w as u32, h as u32), clock)
            .map_err(Error::Limit)?;
        let source = Sheet {
            data: source
                .data
                .iter()
                .map(|p| p.map(|v| f32::from(v) / 255.0))
                .collect(),
            linear: false,
        };
        let out = match node {
            Some(node) => self.steps(node, source, &area, bounds, look)?,
            None => {
                let mut now = source;
                for f in functions {
                    self.work(&area, 4)?;
                    now = match f {
                        Function::Blur(s) => {
                            blur(&mut now, &area, s * area.sx, s * area.sy);
                            now
                        }
                        Function::Shadow {
                            dx,
                            dy,
                            blur: s,
                            color,
                        } => shadow(
                            &now,
                            &area,
                            (dx, dy),
                            (s, s),
                            color.unwrap_or(look.color),
                            1.0,
                        ),
                    };
                }
                now
            }
        };
        let out = out.within(false);
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let pixels = Pixels {
            width: area.w,
            height: area.h,
            data: out.data.iter().map(|p| p.map(byte)).collect(),
        };
        let png = pixels.to_png(None).map_err(Error::Image)?;
        let picture = Arc::new(Picture {
            name: "a filtered part of a drawing".into(),
            data: Arc::new(png),
            format: ImageFormat::Png,
            width: area.w as u32,
            height: area.h as u32,
            dpi: 72.0,
            turn: 1,
            profile: None,
            drawing: None,
        });
        let mut frame = Frame::new(inner.size);
        frame.push(
            area.at,
            Item::Image(ImageItem {
                picture,
                size: area.size,
                smooth: true,
                alt: None,
            }),
        );
        Ok(Some(frame))
    }

    /// Goes through the steps of a filter.
    fn steps(
        &mut self,
        node: Node<'a, 'i>,
        source: Sheet,
        area: &Area,
        bounds: (Point, Point),
        look: &Look,
    ) -> Result<Sheet> {
        let its = self.look_there(node, look.view)?;
        let boxed = node.attribute("primitiveUnits") == Some("objectBoundingBox");
        let (bw, bh) = if boxed {
            (bounds.1.x - bounds.0.x, bounds.1.y - bounds.0.y)
        } else {
            (1.0, 1.0)
        };
        let mut named: HashMap<&str, Sheet> = HashMap::new();
        let mut last: Option<Sheet> = None;
        let filter_own = self.own(node)?;
        let linear_usual = filter_own.get("color-interpolation-filters") != Some("sRGB");
        for step in node.children().filter(Node::is_element).take(MAX_STEPS) {
            let Some(kind) = tag(step) else { continue };
            if !kind.starts_with("fe") {
                continue;
            }
            self.work(area, 4)?;
            let own = self.own(step)?;
            let linear = match own.get("color-interpolation-filters") {
                Some("sRGB") => false,
                Some("linearRGB") => true,
                _ => linear_usual,
            };
            let input = |name: Option<&str>| -> Sheet {
                let sheet = match name.map(str::trim) {
                    Some("SourceGraphic") => source.clone(),
                    Some("SourceAlpha") => {
                        let mut s = source.clone();
                        for p in &mut s.data {
                            *p = [0.0, 0.0, 0.0, p[3]];
                        }
                        s
                    }
                    Some("BackgroundImage" | "BackgroundAlpha" | "FillPaint" | "StrokePaint") => {
                        Sheet::empty(area, linear)
                    }
                    Some(name) if named.contains_key(name) => named[name].clone(),
                    _ => last.clone().unwrap_or_else(|| source.clone()),
                };
                sheet.within(linear)
            };
            let first = || input(step.attribute("in"));
            let second = || input(step.attribute("in2"));
            let number = |name: &str, usual: f64| {
                step.attribute(name)
                    .and_then(css::number)
                    .map_or(usual, |v| v.0)
            };
            let pair = |name: &str| {
                let v = css::numbers(step.attribute(name).unwrap_or(""));
                let a = v.first().copied().unwrap_or(0.0);
                (
                    a.max(0.0) * bw,
                    v.get(1).copied().unwrap_or(a).max(0.0) * bh,
                )
            };
            let flood = || {
                let color = own
                    .read("flood-color", |v| css::color_or(v, its.color))
                    .unwrap_or(Color::BLACK);
                let seen = own.read("flood-opacity", css::share).unwrap_or(1.0);
                (color, seen)
            };
            let mut out = match kind {
                "feGaussianBlur" => {
                    let mut s = first();
                    let (x, y) = pair("stdDeviation");
                    blur(&mut s, area, x * area.sx, y * area.sy);
                    s
                }
                "feOffset" => shifted(
                    &first(),
                    area,
                    number("dx", 0.0) * bw,
                    number("dy", 0.0) * bh,
                ),
                "feFlood" => {
                    let (color, seen) = flood();
                    flooded(area, color, seen, linear)
                }
                "feDropShadow" => {
                    let (color, seen) = flood();
                    let by = (number("dx", 2.0) * bw, number("dy", 2.0) * bh);
                    let soft = if step.attribute("stdDeviation").is_some() {
                        pair("stdDeviation")
                    } else {
                        (2.0 * bw, 2.0 * bh)
                    };
                    shadow(&first(), area, by, soft, color, seen)
                }
                "feColorMatrix" => {
                    let mut s = first();
                    let values = css::numbers(step.attribute("values").unwrap_or(""));
                    if let Some(m) = color_matrix(step.attribute("type").unwrap_or(""), &values) {
                        s.recolor(|c| {
                            std::array::from_fn(|i| {
                                let row = &m[i * 5..i * 5 + 5];
                                (0..4).map(|j| row[j] as f32 * c[j]).sum::<f32>() + row[4] as f32
                            })
                        });
                    }
                    s
                }
                "feComponentTransfer" => {
                    let mut s = first();
                    for (i, name) in ["feFuncR", "feFuncG", "feFuncB", "feFuncA"]
                        .iter()
                        .enumerate()
                    {
                        let found = step.children().rfind(|c| tag(*c) == Some(name));
                        if let Some(f) = found.map(transfer) {
                            s.recolor(|mut c| {
                                c[i] = f(c[i]);
                                c
                            });
                        }
                    }
                    s
                }
                "feBlend" => {
                    let mode = step.attribute("mode").unwrap_or("normal").trim();
                    let mix = Mix::ALL.iter().find(|m| m.1 == mode);
                    let mix = mix.map_or(Mix::Normal, |m| m.0);
                    mixed(raster::mode_of(mix), &first(), &second())
                }
                "feComposite" => {
                    use CompositeMode as M;
                    let mode = match step.attribute("operator").unwrap_or("over") {
                        "in" => Some(M::SrcIn),
                        "out" => Some(M::SrcOut),
                        "atop" => Some(M::SrcAtop),
                        "xor" => Some(M::Xor),
                        "lighter" => Some(M::Plus),
                        "arithmetic" => None,
                        _ => Some(M::SrcOver),
                    };
                    if let Some(mode) = mode {
                        mixed(mode, &first(), &second())
                    } else {
                        let k = ["k1", "k2", "k3", "k4"].map(|n| number(n, 0.0) as f32);
                        let (a, mut b) = (first(), second());
                        for (b, a) in b.data.iter_mut().zip(&a.data) {
                            let mut c: [f32; 4] = std::array::from_fn(|i| {
                                k[0] * a[i] * b[i] + k[1] * a[i] + k[2] * b[i] + k[3]
                            });
                            c[3] = c[3].clamp(0.0, 1.0);
                            *b = [0, 1, 2, 3].map(|i| c[i].clamp(0.0, c[3]));
                        }
                        b
                    }
                }
                "feMerge" => {
                    let mut all = Sheet::empty(area, linear);
                    let nodes = step.children().filter(|c| tag(*c) == Some("feMergeNode"));
                    for one in nodes.take(MAX_STEPS) {
                        all = mixed(CompositeMode::SrcOver, &input(one.attribute("in")), &all);
                    }
                    all
                }
                "feMorphology" => {
                    let (rx, ry) = pair("radius");
                    let reach = |r: f64| (r.round() as usize).min(64);
                    let (rx, ry) = (reach(rx * area.sx), reach(ry * area.sy));
                    let wide = step.attribute("operator") == Some("dilate");
                    grown(&first(), area, rx, ry, wide)
                }
                _ => {
                    self.note("has kinds of filters that are not known; these steps are left out");
                    first()
                }
            };
            // The part of the area the step works in.
            if ["x", "y", "width", "height"]
                .iter()
                .any(|n| step.attribute(*n).is_some())
            {
                cut(&mut out, &own, &its, area, bounds, boxed);
            }
            if let Some(name) = step.attribute("result") {
                if named.len() >= 16 && !named.contains_key(name) {
                    self.note("has filters with many steps; some of them are left out");
                } else {
                    named.insert(name, out.clone());
                }
            }
            last = Some(out);
        }
        // Without any step nothing is seen.
        Ok(last.unwrap_or_else(|| Sheet::empty(area, false)))
    }
}

/// Clears what is outside of the area a step names.
fn cut(
    sheet: &mut Sheet,
    own: &Own,
    look: &Look,
    area: &Area,
    bounds: (Point, Point),
    boxed: bool,
) {
    let (w, h) = (bounds.1.x - bounds.0.x, bounds.1.y - bounds.0.y);
    let get = |name: &str, usual: f64, whole: f64, from: f64, scale: f64| {
        let whole = if boxed { 1.0 } else { whole };
        own.node
            .attribute(name)
            .and_then(|v| css::length(v, look.type_.size, whole))
            .map_or(usual, |v| if boxed { from + v * scale } else { v })
    };
    let x = get("x", area.at.x, look.view.w, bounds.0.x, w);
    let y = get("y", area.at.y, look.view.h, bounds.0.y, h);
    let right = x + get("width", area.at.x + area.size.w - x, look.view.w, 0.0, w);
    let bottom = y + get("height", area.at.y + area.size.h - y, look.view.h, 0.0, h);
    let px = |v: f64| ((v - area.at.x) * area.sx).round().max(0.0) as usize;
    let py = |v: f64| ((v - area.at.y) * area.sy).round().max(0.0) as usize;
    let (x0, x1, y0, y1) = (px(x), px(right), py(y), py(bottom));
    for (i, p) in sheet.data.iter_mut().enumerate() {
        let (cx, cy) = (i % area.w, i / area.w);
        if cx < x0 || cx >= x1 || cy < y0 || cy >= y1 {
            *p = [0.0; 4];
        }
    }
}

/// Makes what is drawn fatter or thinner.
fn grown(sheet: &Sheet, area: &Area, rx: usize, ry: usize, wide: bool) -> Sheet {
    let mut now = sheet.clone();
    for (reach, down) in [(rx, false), (ry, true)] {
        if reach == 0 {
            continue;
        }
        let from = now.data.clone();
        for (i, to) in now.data.iter_mut().enumerate() {
            let (x, y) = (i % area.w, i / area.w);
            let (at, n, step) = if down {
                (y, area.h, area.w)
            } else {
                (x, area.w, 1)
            };
            let mut out = if wide { [0.0_f32; 4] } else { [1.0; 4] };
            let first = i - at * step;
            for j in at.saturating_sub(reach)..=at + reach {
                let p = if j < n {
                    from.get(first + j * step).copied().unwrap_or([0.0; 4])
                } else {
                    [0.0; 4]
                };
                for c in 0..4 {
                    out[c] = if wide {
                        out[c].max(p[c])
                    } else {
                        out[c].min(p[c])
                    };
                }
            }
            if !wide && at < reach {
                out = [0.0; 4];
            }
            *to = out;
        }
    }
    now
}

fn shadow(
    sheet: &Sheet,
    area: &Area,
    by: (f64, f64),
    soft: (f64, f64),
    color: Color,
    seen: f64,
) -> Sheet {
    let flood = flooded(area, color, seen, sheet.linear);
    let mut below = mixed(
        CompositeMode::SrcIn,
        &flood,
        &shifted(sheet, area, by.0, by.1),
    );
    blur(&mut below, area, soft.0 * area.sx, soft.1 * area.sy);
    mixed(CompositeMode::SrcOver, sheet, &below)
}

/// The filters that CSS writes as functions.
enum Function {
    Blur(f64),
    Shadow {
        dx: f64,
        dy: f64,
        blur: f64,
        color: Option<Color>,
    },
}

fn functions(text: &str, em: f64) -> Option<Vec<Function>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let open = rest.find('(')?;
        // The bracket that closes it; colours have brackets too.
        let mut depth = 0;
        let close = rest.bytes().enumerate().skip(open).find_map(|(i, b)| {
            match b {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(i)
        })?;
        let inner = rest[open + 1..close].trim();
        match rest[..open].trim() {
            "blur" => {
                let s = if inner.is_empty() {
                    0.0
                } else {
                    css::length(inner, em, 0.0)?
                };
                out.push(Function::Blur(s.max(0.0)));
            }
            "drop-shadow" => {
                // The colour stands before or after the lengths.
                let (mut color, mut lengths) = (None, Vec::new());
                let mut inner = inner;
                while !inner.is_empty() {
                    if let Some((v, after)) = css::length_at(inner, em, 0.0) {
                        lengths.push(v);
                        inner = after.trim_start();
                        continue;
                    }
                    let end = match (inner.find('('), inner.find(char::is_whitespace)) {
                        (Some(a), b) if b.is_none_or(|b| a < b) => inner.find(')')? + 1,
                        (_, Some(b)) => b,
                        _ => inner.len(),
                    };
                    color = Some(css::color(&inner[..end])?);
                    inner = inner[end..].trim_start();
                }
                let (2 | 3) = lengths.len() else { return None };
                out.push(Function::Shadow {
                    dx: lengths[0],
                    dy: lengths[1],
                    blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
                    color,
                });
            }
            _ => return None,
        }
        if out.len() > 8 {
            return None;
        }
        rest = rest[close + 1..].trim_start();
    }
    Some(out)
}
