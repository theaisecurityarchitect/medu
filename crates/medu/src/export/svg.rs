//! Writes pages as SVG.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::sync::Arc;

use super::draw::{self, Art, Brush, Clock, CompositeMode, Glyphs, Line, Rgba, Spread, Step};
use super::pixels::Pixels;
use super::raster;
use crate::frame::{Destination, Effect, Mix, PathItem, TextRun, rect_path};
use crate::frame::{Frame, Page};
use crate::geom::{LineCap, LineJoin, Point, Size, Transform};
use crate::image::{Drawing, ImageFormat, Picture};

/// The largest file, in bytes.
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// Glyphs are written with this many units for the font size.
const UNITS: f64 = 1000.0;
/// The most slices of a whole turn of a conic gradient.
const SLICES: f64 = 180.0;

/// A number with as many digits as can be seen.
fn num(out: &mut String, v: f64, digits: usize) {
    if !v.is_finite() {
        out.push('0');
        return;
    }
    let at = out.len();
    let _ = write!(out, "{v:.digits$}");
    if digits > 0 {
        while out.ends_with('0') {
            out.pop();
        }
        if out.ends_with('.') {
            out.pop();
        }
    }
    if &out[at..] == "-0" {
        out.truncate(at);
        out.push('0');
    }
}

pub fn nums(values: &[f64], digits: usize) -> String {
    let mut out = String::new();
    for (i, v) in values.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        num(&mut out, *v, digits);
    }
    out
}

/// Text for an attribute or between tags. Characters XML cannot hold are
/// left out.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

fn encode_base64(data: &[u8], out: &mut String) {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.reserve(data.len() / 3 * 4 + 4);
    for part in data.chunks(3) {
        let byte = |i: usize| u32::from(part.get(i).copied().unwrap_or(0));
        let all = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= part.len() {
                let six = (all >> (18 - 6 * i)) & 63;
                out.push(char::from(LETTERS[six as usize]));
            } else {
                out.push('=');
            }
        }
    }
}

/// The path data of an outline, moved through a transformation.
fn path_data(path: &[PathItem], ts: Transform, digits: usize) -> String {
    let mut out = String::new();
    let point = |out: &mut String, p: &Point| {
        let p = ts.apply(*p);
        num(out, p.x, digits);
        out.push(' ');
        num(out, p.y, digits);
    };
    for item in path {
        match item {
            PathItem::Move(p) => {
                out.push('M');
                point(&mut out, p);
            }
            PathItem::Line(p) => {
                out.push('L');
                point(&mut out, p);
            }
            PathItem::Cubic(a, b, c) => {
                out.push('C');
                point(&mut out, a);
                out.push(' ');
                point(&mut out, b);
                out.push(' ');
                point(&mut out, c);
            }
            PathItem::Close => out.push('Z'),
        }
    }
    out
}

fn transform(ts: Transform) -> String {
    if (ts.sx, ts.ky, ts.kx, ts.sy) == (1.0, 0.0, 0.0, 1.0) {
        return format!("translate({})", nums(&[ts.tx, ts.ty], 4));
    }
    format!(
        "matrix({} {})",
        nums(&[ts.sx, ts.ky, ts.kx, ts.sy], 7),
        nums(&[ts.tx, ts.ty], 4)
    )
}

fn color(c: Rgba) -> String {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| (v * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

struct Writer<'a> {
    body: String,
    defs: String,
    /// What was defined so far, by what it says, and its name.
    known: HashMap<String, String>,
    /// How many names were given.
    names: usize,
    glyphs: &'a mut Glyphs,
    /// What goes in front of every name, so that several pages can stand in
    /// one HTML file.
    prefix: String,
    /// Areas of links, by the number of the link.
    links: BTreeMap<u64, (Destination, Vec<[Point; 4]>)>,
    /// What was written before the mask or drawing that is being written.
    outer: Vec<String>,
    /// The names of masks that wait for their layer.
    masks: Vec<String>,
    /// Pictures named by their address, held so that it stays theirs.
    held: Vec<Arc<Picture>>,
    clock: Clock,
    /// What went wrong where nothing can be handed back.
    failed: Option<String>,
}

impl Writer<'_> {
    fn check(&self) -> Result<(), String> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        let outer: usize = self.outer.iter().map(String::len).sum();
        if self.body.len() + self.defs.len() + outer > MAX_BYTES {
            return Err(format!(
                "a page is larger than {} MB as SVG",
                MAX_BYTES >> 20
            ));
        }
        self.clock.check()
    }

    /// Puts something into the definitions once. `make` gets its name.
    fn define(&mut self, key: String, make: impl FnOnce(&str) -> String) -> String {
        if let Some(name) = self.known.get(&key) {
            return name.clone();
        }
        self.names += 1;
        let name = format!("{}d{}", self.prefix, self.names);
        self.defs.push_str(&make(&name));
        self.known.insert(key, name.clone());
        name
    }

    fn stops(stops: &[(f64, Rgba)]) -> String {
        let mut out = String::new();
        for (at, c) in stops {
            let _ = write!(
                out,
                "<stop offset=\"{}\" stop-color=\"{}\"",
                nums(&[*at], 5),
                color(*c)
            );
            if c[3] < 1.0 {
                let _ = write!(out, " stop-opacity=\"{}\"", nums(&[f64::from(c[3])], 4));
            }
            out.push_str("/>");
        }
        out
    }

    /// The attributes that paint with a brush. A conic gradient has none.
    fn attributes(&mut self, brush: &Brush, what: &str) -> Option<String> {
        let spread = |s: &Spread| match s {
            Spread::Pad => "",
            Spread::Repeat => " spreadMethod=\"repeat\"",
            Spread::Reflect => " spreadMethod=\"reflect\"",
        };
        let (tag, body) = match brush {
            Brush::Solid(c) => {
                let mut out = format!(" {what}=\"{}\"", color(*c));
                if c[3] < 1.0 {
                    let _ = write!(out, " {what}-opacity=\"{}\"", nums(&[f64::from(c[3])], 4));
                }
                return Some(out);
            }
            Brush::Linear {
                ts,
                from,
                to,
                stops,
                spread: s,
            } => {
                let [x1, y1, x2, y2] = [from.x, from.y, to.x, to.y].map(|v| nums(&[v], 5));
                (
                    "linearGradient",
                    format!(
                        " gradientUnits=\"userSpaceOnUse\" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\"{} gradientTransform=\"{}\">{}",
                        spread(s),
                        transform(*ts),
                        Self::stops(stops)
                    ),
                )
            }
            Brush::Radial {
                ts,
                from,
                to,
                stops,
                spread: s,
            } => {
                let [fx, fy, fr, cx, cy, r] =
                    [from.0.x, from.0.y, from.1, to.0.x, to.0.y, to.1].map(|v| nums(&[v], 5));
                (
                    "radialGradient",
                    format!(
                        " gradientUnits=\"userSpaceOnUse\" cx=\"{cx}\" cy=\"{cy}\" r=\"{r}\" fx=\"{fx}\" fy=\"{fy}\" fr=\"{fr}\"{} gradientTransform=\"{}\">{}",
                        spread(s),
                        transform(*ts),
                        Self::stops(stops)
                    ),
                )
            }
            Brush::Tile { ts, pattern } => {
                let (side, parts) = draw::tile_of(pattern);
                let mut inner = String::new();
                for (path, c) in parts {
                    let c = c.to_rgba();
                    let _ = write!(
                        inner,
                        "<path d=\"{}\" fill=\"{}\"",
                        path_data(&path, Transform::IDENTITY, 4),
                        color(c)
                    );
                    if c[3] < 1.0 {
                        let _ = write!(inner, " fill-opacity=\"{}\"", nums(&[f64::from(c[3])], 4));
                    }
                    inner.push_str("/>");
                }
                let side = nums(&[side], 4);
                (
                    "pattern",
                    format!(
                        " patternUnits=\"userSpaceOnUse\" width=\"{side}\" height=\"{side}\" patternTransform=\"{}\">{inner}",
                        transform(*ts)
                    ),
                )
            }
            Brush::Own { ts, tile } => {
                let Some(frame) = &tile.frame else {
                    return Some(format!(" {what}=\"none\""));
                };
                let key = format!("tile {:p}", Arc::as_ptr(tile));
                let content = match self.known.get(&key) {
                    Some(name) => name.clone(),
                    None => {
                        let outer = std::mem::take(&mut self.body);
                        let clock = self.clock;
                        if let Err(e) = draw::content(self, frame, clock) {
                            self.failed.get_or_insert(e);
                        }
                        let inner = std::mem::replace(&mut self.body, outer);
                        self.define(key, |name| format!("<g id=\"{name}\">\n{inner}</g>\n"))
                    }
                };
                let [w, h] = [frame.size.w, frame.size.h].map(|v| nums(&[v], 4));
                (
                    "pattern",
                    format!(
                        " patternUnits=\"userSpaceOnUse\" width=\"{w}\" height=\"{h}\" patternTransform=\"{}\"><use href=\"#{content}\"/>",
                        transform(*ts)
                    ),
                )
            }
            Brush::Conic { .. } => return None,
        };
        let name = self.define(format!("{tag}{body}"), |name| {
            format!("<{tag} id=\"{name}\"{body}</{tag}>\n")
        });
        Some(format!(" {what}=\"url(#{name})\""))
    }

    fn clip(&mut self, data: &str, even_odd: bool) -> String {
        let rule = if even_odd {
            " clip-rule=\"evenodd\""
        } else {
            ""
        };
        let body = format!("<path d=\"{data}\"{rule}/>");
        self.define(format!("clip{body}"), |name| {
            format!("<clipPath id=\"{name}\">{body}</clipPath>\n")
        })
    }

    /// SVG knows no conic gradient. It is drawn as slices, cut off at the
    /// outline.
    fn conic(&mut self, data: &str, even_odd: bool, reach: (Point, Point), brush: &Brush) {
        let Brush::Conic {
            ts,
            start,
            end,
            stops,
            spread,
        } = brush
        else {
            return;
        };
        let Some(back) = ts.invert() else { return };
        let (a, b) = reach;
        // Slices long enough for the farthest corner.
        let radius = [a, b, Point::new(a.x, b.y), Point::new(b.x, a.y)]
            .map(|p| back.apply(p))
            .iter()
            .map(|p| p.x.hypot(p.y))
            .fold(0.0, f64::max)
            * 1.05
            + 1.0e-3;
        let name = self.clip(data, even_odd);
        let _ = write!(
            self.body,
            "<g clip-path=\"url(#{name})\"><g transform=\"{}\" shape-rendering=\"crispEdges\">",
            transform(*ts)
        );
        let mut places: Vec<(f64, Rgba)> = Vec::new();
        if *spread != Spread::Pad {
            // Colours that begin again: each slice gets the one in its middle.
            let n = 2.0 * SLICES;
            for i in 0..n as u32 {
                let (a, b) = (f64::from(i) / n, f64::from(i + 1) / n);
                let c = raster::conic_at((a + b) / 2.0, *start, *end, stops, *spread);
                places.extend([(a, c), (b, c)]);
            }
        } else if let (Some(first), Some(last)) = (stops.first(), stops.last()) {
            let turn = |t: f64| start + (end - start) * t;
            places.push((0.0, first.1));
            places.extend(stops.iter().map(|(t, c)| (turn(*t), *c)));
            places.push((1.0, last.1));
        }
        for w in places.windows(2) {
            let ((a, ca), (b, cb)) = (w[0], w[1]);
            if b <= a || b <= 0.0 || a >= 1.0 {
                continue;
            }
            let steps = if ca == cb {
                // No slice may reach around further than half a turn.
                ((b - a) * 8.0).ceil()
            } else {
                ((b - a) * SLICES).ceil()
            }
            .clamp(1.0, 2.0 * SLICES);
            for i in 0..steps as u32 {
                let at = |i: f64| (a + (b - a) * i / steps).clamp(0.0, 1.0);
                let (from, to) = (at(f64::from(i)), at(f64::from(i) + 1.0));
                let k = ((f64::from(i) + 0.5) / steps) as f32;
                let c: Rgba = std::array::from_fn(|j| ca[j] + (cb[j] - ca[j]) * k);
                // The arc of a slice bulges beyond its corners.
                let far = radius / ((to - from) * std::f64::consts::PI).cos().max(0.1);
                let corner = |t: f64| {
                    let (sin, cos) = (t * std::f64::consts::TAU).sin_cos();
                    nums(&[cos * far, sin * far], 4)
                };
                let _ = write!(
                    self.body,
                    "<path d=\"M0 0L{}L{}Z\" fill=\"{}\"",
                    corner(from),
                    corner(to),
                    color(c)
                );
                if c[3] < 1.0 {
                    let _ = write!(
                        self.body,
                        " fill-opacity=\"{}\"",
                        nums(&[f64::from(c[3])], 4)
                    );
                }
                self.body.push_str("/>");
            }
        }
        self.body.push_str("</g></g>\n");
    }

    fn stroke_attributes(&mut self, line: &Line) -> Option<String> {
        let (s, brush) = line;
        let mut out = self.attributes(brush, "stroke")?;
        let _ = write!(out, " stroke-width=\"{}\"", nums(&[s.thickness], 4));
        match s.cap {
            LineCap::Butt => {}
            LineCap::Round => out.push_str(" stroke-linecap=\"round\""),
            LineCap::Square => out.push_str(" stroke-linecap=\"square\""),
        }
        match s.join {
            LineJoin::Miter if s.miter_limit != 4.0 => {
                let _ = write!(
                    out,
                    " stroke-miterlimit=\"{}\"",
                    nums(&[s.miter_limit.max(1.0)], 3)
                );
            }
            LineJoin::Miter => {}
            LineJoin::Round => out.push_str(" stroke-linejoin=\"round\""),
            LineJoin::Bevel => out.push_str(" stroke-linejoin=\"bevel\""),
        }
        if let Some((array, offset)) = &s.dash
            && array.iter().all(|v| v.is_finite() && *v >= 0.0)
            && array.iter().sum::<f64>() > 0.0
        {
            let _ = write!(out, " stroke-dasharray=\"{}\"", nums(array, 4));
            if *offset != 0.0 {
                let _ = write!(out, " stroke-dashoffset=\"{}\"", nums(&[*offset], 4));
            }
        }
        Some(out)
    }

    /// Draws an outline given in the current coordinates.
    fn outline(
        &mut self,
        path: &[PathItem],
        at: Transform,
        even_odd: bool,
        fill: Option<&Brush>,
        stroke: Option<&Line>,
    ) -> Result<(), String> {
        self.check()?;
        let data = path_data(path, at, 4);
        let mut rest = None;
        let mut attributes = String::new();
        match fill {
            None => attributes.push_str(" fill=\"none\""),
            Some(brush) => match self.attributes(brush, "fill") {
                Some(a) => {
                    attributes.push_str(&a);
                    if even_odd {
                        attributes.push_str(" fill-rule=\"evenodd\"");
                    }
                }
                None => {
                    let mut moved = path.to_vec();
                    draw::map(&mut moved, at);
                    if let Some(reach) = crate::curve::bounds(&moved) {
                        self.conic(&data, even_odd, reach, brush);
                    }
                    attributes.push_str(" fill=\"none\"");
                }
            },
        }
        if let Some(line) = stroke {
            match self.stroke_attributes(line) {
                Some(a) => attributes.push_str(&a),
                None => rest = Some(line),
            }
        }
        if attributes != " fill=\"none\"" {
            let _ = writeln!(self.body, "<path d=\"{data}\"{attributes}/>");
        }
        if let Some(line) = rest {
            let outline = raster::stroke_outline(path, at, line.0, self.clock)?;
            if let Some(reach) = crate::curve::bounds(&outline) {
                let data = path_data(&outline, Transform::IDENTITY, 4);
                self.conic(&data, false, reach, &line.1);
            }
        }
        self.check()
    }

    fn steps(&mut self, steps: &[Step], at: Transform, key: String) -> Result<(), String> {
        let mixed = steps
            .iter()
            .any(|s| matches!(s, Step::Begin(mode) if *mode != CompositeMode::SrcOver));
        if mixed {
            // Layers that are mixed in other ways become a picture.
            let name = match self.known.get(&key) {
                Some(name) => name.clone(),
                None => {
                    let png = raster::draw_glyph(steps, self.clock)?.to_png(None)?;
                    let mut data = String::new();
                    encode_base64(&png, &mut data);
                    self.define(key, |name| {
                        format!(
                            "<image id=\"{name}\" x=\"-1.5\" y=\"-2.5\" width=\"4\" height=\"4\" href=\"data:image/png;base64,{data}\"/>\n"
                        )
                    })
                }
            };
            let _ = writeln!(
                self.body,
                "<use href=\"#{name}\" transform=\"{}\"/>",
                transform(at)
            );
            return Ok(());
        }
        for step in steps {
            let Step::Fill { clips, path, brush } = step else {
                continue;
            };
            for clip in clips {
                let data = path_data(clip, at, 4);
                let name = self.clip(&data, false);
                let _ = write!(self.body, "<g clip-path=\"url(#{name})\">");
            }
            self.outline(path, at, false, Some(&brush.under(at)), None)?;
            for _ in clips {
                self.body.push_str("</g>");
            }
        }
        Ok(())
    }
}

impl draw::Surface for Writer<'_> {
    fn begin(
        &mut self,
        ts: Transform,
        clip: Option<&[PathItem]>,
        even_odd: bool,
    ) -> Result<(), String> {
        self.check()?;
        let clip = clip.map(|path| {
            let data = path_data(path, Transform::IDENTITY, 4);
            self.clip(&data, even_odd)
        });
        self.body.push_str("<g");
        if !ts.is_identity() {
            let _ = write!(self.body, " transform=\"{}\"", transform(ts));
        }
        if let Some(name) = clip {
            let _ = write!(self.body, " clip-path=\"url(#{name})\"");
        }
        self.body.push_str(">\n");
        Ok(())
    }

    fn end(&mut self) {
        self.body.push_str("</g>\n");
    }

    fn begin_mask(&mut self) -> Result<(), String> {
        self.outer.push(std::mem::take(&mut self.body));
        self.check()
    }

    fn end_mask(&mut self, alpha: bool) -> Result<(), String> {
        let outer = self.outer.pop().unwrap_or_default();
        let inner = std::mem::replace(&mut self.body, outer);
        let kind = if alpha {
            " style=\"mask-type:alpha\""
        } else {
            ""
        };
        // The area is far larger than anything seen.
        let body = format!(
            " maskUnits=\"userSpaceOnUse\" x=\"-1000000\" y=\"-1000000\" width=\"2000000\" height=\"2000000\"{kind}>\n{inner}"
        );
        let name = self.define(format!("mask{body}"), |name| {
            format!("<mask id=\"{name}\"{body}</mask>\n")
        });
        self.masks.push(name);
        self.check()
    }

    fn begin_layer(&mut self, effect: &Effect) -> Result<(), String> {
        self.body.push_str("<g");
        if effect.mask.is_some()
            && let Some(name) = self.masks.pop()
        {
            let _ = write!(self.body, " mask=\"url(#{name})\"");
        }
        if effect.opacity < 1.0 {
            let _ = write!(self.body, " opacity=\"{}\"", nums(&[effect.opacity], 4));
        }
        if effect.isolated && effect.mix == Mix::Normal {
            self.body.push_str(" style=\"isolation:isolate\"");
        }
        if let Some((_, name)) = Mix::ALL.iter().find(|(m, _)| *m == effect.mix)
            && effect.mix != Mix::Normal
        {
            let _ = write!(self.body, " style=\"mix-blend-mode:{name}\"");
        }
        self.body.push_str(">\n");
        self.check()
    }

    fn end_layer(&mut self, _effect: &Effect) -> Result<(), String> {
        self.body.push_str("</g>\n");
        Ok(())
    }

    fn drawing(&mut self, drawing: &Drawing, at: Transform) -> Result<bool, String> {
        let key = format!("drawing {:p}", Arc::as_ptr(&drawing.frame));
        let name = match self.known.get(&key) {
            Some(name) => name.clone(),
            None => {
                self.outer.push(std::mem::take(&mut self.body));
                let clock = self.clock;
                let done = draw::content(self, &drawing.frame, clock);
                let outer = self.outer.pop().unwrap_or_default();
                let inner = std::mem::replace(&mut self.body, outer);
                done?;
                let clip = self.clip(
                    &path_data(&rect_path(drawing.frame.size), Transform::IDENTITY, 4),
                    false,
                );
                self.define(key, |name| {
                    format!("<g id=\"{name}\" clip-path=\"url(#{clip})\">\n{inner}</g>\n")
                })
            }
        };
        let _ = writeln!(
            self.body,
            "<use href=\"#{name}\" transform=\"{}\"/>",
            transform(at)
        );
        self.check()?;
        Ok(true)
    }

    fn describe(&mut self, alt: Option<&str>) {
        if let Some(alt) = alt {
            if alt.trim().is_empty() {
                self.body.push_str("<g aria-hidden=\"true\">\n");
            } else {
                let _ = writeln!(
                    self.body,
                    "<g role=\"img\" aria-label=\"{}\">",
                    escape(alt.trim())
                );
            }
        }
    }

    fn described(&mut self, alt: Option<&str>) {
        if alt.is_some() {
            self.body.push_str("</g>\n");
        }
    }

    fn path(
        &mut self,
        path: &[PathItem],
        at: Transform,
        even_odd: bool,
        fill: Option<&Brush>,
        stroke: Option<&Line>,
    ) -> Result<(), String> {
        self.outline(path, at, even_odd, fill, stroke)
    }

    fn text(
        &mut self,
        at: Point,
        run: &TextRun,
        fill: &Brush,
        stroke: Option<&Line>,
    ) -> Result<(), String> {
        self.check()?;
        let solid = match fill {
            Brush::Solid(c) => Some(*c),
            _ => None,
        };
        let text = solid.unwrap_or_else(|| run.fill.color().to_rgba());
        let size = run.size / UNITS;
        let mut open = false;
        // A conic gradient is written once for the whole line.
        let conic = |b: &Brush| matches!(b, Brush::Conic { .. });
        let joined = conic(fill) || stroke.is_some_and(|s| conic(&s.1));
        let mut line: Vec<PathItem> = Vec::new();
        for (id, pen) in draw::pens(run) {
            let art = self.glyphs.art(&run.font, id, text);
            let place = Transform::translate(at.x + pen.x, at.y + pen.y)
                .pre_concat(Transform::scale(run.size, run.size));
            if let (Art::Outline(path), Some(_), None) = (&*art, solid, stroke) {
                if path.is_empty() {
                    continue;
                }
                if !open {
                    let paint = self.attributes(fill, "fill").unwrap_or_default();
                    let ts =
                        Transform::translate(at.x, at.y).pre_concat(Transform::scale(size, size));
                    let _ = write!(self.body, "<g transform=\"{}\"{paint}>", transform(ts));
                    open = true;
                }
                self.check()?;
                let name = self.define(format!("glyph {} {id}", run.font.id()), |name| {
                    let data = path_data(path, Transform::scale(UNITS, UNITS), 1);
                    format!("<path id=\"{name}\" d=\"{data}\"/>\n")
                });
                let _ = write!(self.body, "<use href=\"#{name}\"");
                for (key, v) in [("x", pen.x), ("y", pen.y)] {
                    if v != 0.0 {
                        let _ = write!(self.body, " {key}=\"{}\"", nums(&[v / size], 1));
                    }
                }
                self.body.push_str("/>");
                continue;
            }
            if open {
                self.body.push_str("</g>\n");
                open = false;
            }
            match &*art {
                Art::Outline(path) if path.is_empty() => {}
                Art::Outline(path) if joined => {
                    let from = line.len();
                    line.extend_from_slice(path);
                    draw::map(&mut line[from..], place);
                    if line.len() > 1_000_000 {
                        let part = std::mem::take(&mut line);
                        self.outline(&part, Transform::IDENTITY, false, Some(fill), stroke)?;
                    }
                }
                Art::Outline(path) => self.outline(path, place, false, Some(fill), stroke)?,
                Art::Steps(steps) => {
                    let key = format!("drawing {} {id} {}", run.font.id(), color(text));
                    self.steps(steps, place, key)?;
                }
                Art::Picture(picture, inner) => {
                    let size = Size::new(f64::from(picture.width), f64::from(picture.height));
                    self.picture(picture, place.pre_concat(*inner), size, true, None)?;
                }
            }
        }
        if open {
            self.body.push_str("</g>\n");
        }
        if !line.is_empty() {
            self.outline(&line, Transform::IDENTITY, false, Some(fill), stroke)?;
        }
        Ok(())
    }

    fn picture(
        &mut self,
        picture: &Arc<Picture>,
        at: Transform,
        size: Size,
        smooth: bool,
        alt: Option<&str>,
    ) -> Result<(), String> {
        self.check()?;
        if !(size.w > 0.0 && size.h > 0.0) {
            return Ok(());
        }
        let key = format!("picture {:p}", Arc::as_ptr(&picture.data));
        let name = match self.known.get(&key) {
            Some(name) => name.clone(),
            None => {
                // Files that may move are shown by their first frame, and colours
                // for print as they look on a screen.
                let still;
                let (kind, bytes): (_, &[u8]) = if picture.is_plain() {
                    let kind = match picture.format {
                        ImageFormat::Jpeg => "jpeg",
                        _ => "png",
                    };
                    (kind, &picture.data)
                } else {
                    still = Pixels::read(picture)?.to_png(None)?;
                    ("png", &still)
                };
                self.held.push(picture.clone());
                let mut data = String::new();
                encode_base64(bytes, &mut data);
                let (w, h) = (picture.width, picture.height);
                self.define(key, |name| {
                    format!(
                        "<image id=\"{name}\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"none\" style=\"image-orientation:none\" href=\"data:image/{kind};base64,{data}\"/>\n"
                    )
                })
            }
        };
        let ts = at.pre_concat(Transform::scale(
            size.w / f64::from(picture.width),
            size.h / f64::from(picture.height),
        ));
        let _ = write!(
            self.body,
            "<g transform=\"{}\" role=\"img\"{}>",
            transform(ts),
            if smooth {
                ""
            } else {
                " style=\"image-rendering:pixelated\""
            }
        );
        if let Some(alt) = alt {
            let _ = write!(self.body, "<title>{}</title>", escape(alt));
        }
        let _ = writeln!(self.body, "<use href=\"#{name}\"/></g>");
        self.check()
    }

    fn link(&mut self, corners: [Point; 4], to: &Destination, id: u64) {
        self.links
            .entry(id)
            .or_insert_with(|| (to.clone(), Vec::new()))
            .1
            .push(corners);
    }
}

/// Drawings that stand within one HTML file and share their definitions.
pub struct Pieces<'a>(Writer<'a>);

impl<'a> Pieces<'a> {
    /// None yet.
    pub fn new(glyphs: &'a mut Glyphs, clock: Clock) -> Self {
        Self(Writer {
            body: String::new(),
            defs: String::new(),
            known: HashMap::new(),
            names: 0,
            glyphs,
            prefix: "f".into(),
            links: BTreeMap::new(),
            outer: Vec::new(),
            masks: Vec::new(),
            held: Vec::new(),
            clock,
            failed: None,
        })
    }

    /// The part of a frame in a box, described by `alt`. An empty one says
    /// that it is decoration.
    pub fn draw(
        &mut self,
        frame: &Frame,
        from: Point,
        size: Size,
        alt: Option<&str>,
        style: &str,
    ) -> Result<String, String> {
        let w = &mut self.0;
        let clock = w.clock;
        draw::content(w, frame, clock)?;
        // Links within drawings that lead out of the document.
        for (to, areas) in std::mem::take(&mut w.links).into_values() {
            let Destination::Url(url) = to else { continue };
            let _ = write!(w.body, "<a href=\"{0}\" aria-label=\"{0}\">", escape(&url));
            for area in areas {
                let data = path_data(
                    &crate::curve::closed(area.into_iter()),
                    Transform::IDENTITY,
                    2,
                );
                let _ = write!(w.body, "<path d=\"{data}\" fill-opacity=\"0\"/>");
            }
            w.body.push_str("</a>\n");
        }
        w.check()?;
        let mut out = format!(
            "<svg viewBox=\"{}\" style=\"{style}\"",
            nums(&[from.x, from.y, size.w, size.h], 3)
        );
        let _ = match alt.map(str::trim) {
            Some("") | None => write!(out, " aria-hidden=\"true\">"),
            Some(alt) => write!(out, " role=\"img\" aria-label=\"{}\">", escape(alt)),
        };
        let defs = std::mem::take(&mut w.defs);
        if !defs.is_empty() {
            let _ = write!(out, "<defs>{defs}</defs>");
        }
        out.push_str(&std::mem::take(&mut w.body));
        out.push_str("</svg>");
        Ok(out)
    }
}

/// What a page is written with beyond its content.
pub struct Setup<'a> {
    /// The number of the page, from 1.
    pub number: usize,
    /// The title of the document.
    pub title: Option<&'a str>,
    /// Its language.
    pub lang: &'a str,
    /// Whether the page has a white ground.
    pub white: bool,
    /// Where the labels of the document are: the page, from 0, and the place.
    pub labels: &'a HashMap<Arc<str>, (usize, Point)>,
}

/// Writes a page as an SVG file.
pub fn write_page(
    page: &Page,
    setup: &Setup,
    glyphs: &mut Glyphs,
    clock: Clock,
) -> Result<String, String> {
    let size = page.frame.size;
    let mut w = Writer {
        body: String::new(),
        defs: String::new(),
        known: HashMap::new(),
        names: 0,
        glyphs,
        prefix: format!("p{}", setup.number),
        links: BTreeMap::new(),
        outer: Vec::new(),
        masks: Vec::new(),
        held: Vec::new(),
        clock,
        failed: None,
    };
    if setup.white {
        let ground = Brush::Solid([1.0; 4]);
        w.outline(
            &rect_path(size),
            Transform::IDENTITY,
            false,
            Some(&ground),
            None,
        )?;
    }
    draw::page(&mut w, page, clock)?;
    for (id, (to, areas)) in std::mem::take(&mut w.links) {
        let address = match &to {
            Destination::Url(url) => escape(url),
            Destination::Label(label) => match setup.labels.get(label) {
                // Other pages are other files, whose names are not known.
                Some((page, at)) if page + 1 == setup.number => {
                    let _ = writeln!(
                        w.body,
                        "<path id=\"{}l{id}\" d=\"M{}\"/>",
                        w.prefix,
                        nums(&[at.x, at.y], 2)
                    );
                    format!("#{}l{id}", w.prefix)
                }
                _ => continue,
            },
        };
        let _ = write!(w.body, "<a href=\"{address}\">");
        for area in areas {
            let data = path_data(
                &crate::curve::closed(area.into_iter()),
                Transform::IDENTITY,
                2,
            );
            let _ = write!(w.body, "<path d=\"{data}\" fill-opacity=\"0\"/>");
        }
        w.body.push_str("</a>\n");
        w.check()?;
    }
    let [width, height] = [size.w, size.h].map(|v| nums(&[v], 4));
    let mut out = String::with_capacity(w.body.len() + w.defs.len() + 512);
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}pt\" height=\"{height}pt\" viewBox=\"0 0 {width} {height}\" lang=\"{}\">",
        escape(setup.lang)
    );
    if let Some(title) = setup.title {
        let _ = writeln!(out, "<title>{}</title>", escape(title));
    }
    if !w.defs.is_empty() {
        let _ = writeln!(out, "<defs>\n{}</defs>", w.defs);
    }
    out.push_str(&w.body);
    out.push_str("</svg>\n");
    Ok(out)
}
