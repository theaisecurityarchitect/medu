//! Gradients and patterns of drawings.

use std::sync::Arc;

use roxmltree::Node;

use super::{Ink, Look, MAX_DEPTH, Reader, box_transform, css, fitted, href, put, region, tag};
use crate::frame::{Effect, Frame, rect_path};
use crate::geom::{Angle, Color, Point, Transform};
use crate::layout::Result;
use crate::paint::{Paint, PaintBase, Placed, PlacedKind, Spread, Tile};

/// The most colours of a gradient.
const MAX_STOPS: usize = 256;

impl<'a, 'i> Reader<'a, 'i, '_, '_> {
    /// What an area with these bounds is painted with.
    pub(super) fn ink(
        &mut self,
        ink: &Ink,
        opacity: f64,
        bounds: (Point, Point),
        look: &Look,
        depth: usize,
    ) -> Result<Option<Paint>> {
        let faded = |c: Color| c.with_alpha(c.alpha() * opacity as f32);
        Ok(match ink {
            Ink::None => None,
            Ink::Color(c) => Some(Paint::Solid(faded(*c))),
            Ink::Current => Some(Paint::Solid(faded(look.color))),
            Ink::Context(i) => {
                let found = look.context.as_ref().map(|c| c[(*i).min(1)].clone());
                return match found {
                    // What an element is drawn for has no context itself.
                    None | Some(Ink::Context(_)) => Ok(None),
                    Some(ink) => self.ink(&ink, opacity, bounds, look, depth),
                };
            }
            Ink::Named(name, other) => {
                let found = self.ids.get(&**name).copied();
                match found.and_then(tag) {
                    Some("linearGradient" | "radialGradient") => {
                        let Some(node) = found else { return Ok(None) };
                        return self.gradient(node, opacity, bounds, look);
                    }
                    Some("pattern") => {
                        let Some(node) = found else { return Ok(None) };
                        return self.pattern(node, opacity, bounds, look, depth);
                    }
                    _ => {}
                }
                match other {
                    Some(other) => return self.ink(other, opacity, bounds, look, depth),
                    None => {
                        self.note(format!(
                            "paints with \"{}\", which it does not have",
                            name.chars().take(40).collect::<String>()
                        ));
                        None
                    }
                }
            }
        })
    }

    /// An element and those it takes over what it does not say itself from.
    fn chain(&self, node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
        let mut out = vec![node];
        while let Some(next) = out
            .last()
            .and_then(|n| href(*n))
            .and_then(|n| n.strip_prefix('#'))
            .and_then(|n| self.ids.get(n))
        {
            if out.len() >= 16 || out.contains(next) {
                break;
            }
            out.push(*next);
        }
        out
    }

    fn gradient(
        &mut self,
        node: Node<'a, 'i>,
        opacity: f64,
        bounds: (Point, Point),
        look: &Look,
    ) -> Result<Option<Paint>> {
        self.engine.tick()?;
        let chain = self.chain(node);
        let get = |name: &str| chain.iter().find_map(|n| n.attribute(name)).map(str::trim);
        let holder = chain
            .iter()
            .find(|n| n.children().any(|c| tag(c) == Some("stop")));
        let Some(holder) = holder.copied() else {
            return Ok(None);
        };
        let around = self.look_there(holder, look.view)?;
        let mut stops: Vec<(f64, Color)> = Vec::new();
        for stop in holder.children().filter(|c| tag(*c) == Some("stop")) {
            if stops.len() >= MAX_STOPS {
                break;
            }
            let own = self.own(stop)?;
            let current = own.read("color", css::color).unwrap_or(around.color);
            let color = own
                .read("stop-color", |v| css::color_or(v, current))
                .unwrap_or(Color::BLACK);
            let seen = own.read("stop-opacity", css::share).unwrap_or(1.0) * opacity;
            let at = own.read("offset", css::share).unwrap_or(0.0);
            let at = at.max(stops.last().map_or(0.0, |s| s.0));
            // All in one colour space.
            let [r, g, b, a] = color.to_rgba();
            stops.push((at, Color::Rgb(r, g, b, a * seen as f32)));
        }
        let Some(last) = stops.last().map(|s| s.1) else {
            return Ok(None);
        };
        if stops.len() == 1 {
            return Ok(Some(Paint::Solid(last)));
        }
        // Some programs that show PDFs need a colour at both ends.
        if stops[0].0 > 0.0 {
            stops.insert(0, (0.0, stops[0].1));
        }
        if stops.last().is_some_and(|s| s.0 < 1.0) {
            stops.push((1.0, last));
        }
        let own_units = get("gradientUnits") == Some("userSpaceOnUse");
        let (w, h, d) = if own_units {
            (look.view.w, look.view.h, look.diagonal())
        } else {
            (1.0, 1.0, 1.0)
        };
        let em = look.type_.size;
        let value = |name: &str, usual: f64, whole: f64| {
            get(name)
                .and_then(|v| css::length(v, em, whole))
                .unwrap_or(usual * whole)
        };
        let mut ts = if own_units {
            Transform::IDENTITY
        } else {
            let (a, b) = bounds;
            if b.x - a.x <= 0.0 || b.y - a.y <= 0.0 {
                return Ok(None);
            }
            box_transform(bounds)
        };
        if let Some(own) = get("gradientTransform") {
            match css::transform(own, em, look.view) {
                Some(own) => ts = ts.pre_concat(own),
                None => return Ok(None),
            }
        }
        if !ts.is_drawable() {
            return Ok(Some(Paint::Solid(last)));
        }
        let spread = match get("spreadMethod") {
            Some("repeat") => Spread::Repeat,
            Some("reflect") => Spread::Reflect,
            _ => Spread::Pad,
        };
        let kind = if tag(node) == Some("linearGradient") {
            let from = Point::new(value("x1", 0.0, w), value("y1", 0.0, h));
            let to = Point::new(value("x2", 1.0, w), value("y2", 0.0, h));
            if (to.x - from.x).hypot(to.y - from.y) < 1e-9 {
                return Ok(Some(Paint::Solid(last)));
            }
            PlacedKind::Linear {
                from,
                to,
                stops,
                spread,
            }
        } else {
            let center = Point::new(value("cx", 0.5, w), value("cy", 0.5, h));
            let r = value("r", 0.5, d);
            let mut focus = Point::new(
                get("fx")
                    .and_then(|v| css::length(v, em, w))
                    .unwrap_or(center.x),
                get("fy")
                    .and_then(|v| css::length(v, em, h))
                    .unwrap_or(center.y),
            );
            let fr = value("fr", 0.0, d).clamp(0.0, r.max(0.0) * 0.999);
            if r <= 1e-9 {
                return Ok(Some(Paint::Solid(last)));
            }
            // A focus outside of the circle is moved to its edge.
            let (dx, dy) = (focus.x - center.x, focus.y - center.y);
            let room = (r - fr) * 0.999;
            let far = dx.hypot(dy);
            if far > room {
                focus = Point::new(center.x + dx / far * room, center.y + dy / far * room);
            }
            PlacedKind::Radial {
                from: (focus, fr),
                to: (center, r),
                stops,
                spread,
            }
        };
        Ok(Some(Paint::Placed(Arc::new(Placed { ts, kind }))))
    }

    fn pattern(
        &mut self,
        node: Node<'a, 'i>,
        opacity: f64,
        bounds: (Point, Point),
        look: &Look,
        depth: usize,
    ) -> Result<Option<Paint>> {
        self.engine.tick()?;
        let chain = self.chain(node);
        let get = |name: &str| chain.iter().find_map(|n| n.attribute(name)).map(str::trim);
        let holder = chain
            .iter()
            .find(|n| n.children().any(|c| c.is_element()))
            .copied();
        let Some(holder) = holder else {
            return Ok(None);
        };
        if depth >= MAX_DEPTH {
            return Ok(None);
        }
        let around = self.look_there(holder, look.view)?;
        // The numbers of the area, from whoever says them first.
        let mut area = self.own(node)?;
        for name in ["x", "y", "width", "height"] {
            if let Some(v) = get(name) {
                area.said.insert(0, (name, v.into()));
            }
        }
        let units = chain.iter().find(|n| n.attribute("patternUnits").is_some());
        area.node = units.copied().unwrap_or(node);
        let (at, size) = region(&area, "patternUnits", &around, bounds, false);
        if !(size.w > 1e-3 && size.h > 1e-3) {
            return Ok(None);
        }
        let turn = match get("patternTransform") {
            None => Transform::IDENTITY,
            Some(text) => match css::transform(text, around.type_.size, look.view) {
                Some(ts) if ts.is_drawable() => ts,
                _ => return Ok(None),
            },
        };
        let by_box = get("patternContentUnits") == Some("objectBoundingBox");
        let boxed = chain.iter().find_map(|n| super::view_box(*n));
        let inside = match boxed {
            Some((corner, frame)) => fitted(get("preserveAspectRatio"), corner, frame, size),
            // It begins at the corner of the area.
            None if by_box => {
                let (a, b) = bounds;
                Transform::scale(b.x - a.x, b.y - a.y)
            }
            None => Transform::IDENTITY,
        };
        let key = format!(
            "{:?} {:?} {:?} {opacity} {:?} {by_box}",
            node.id(),
            size,
            inside,
            look.view
        );
        let ts = turn.pre_concat(Transform::translate(at.x, at.y));
        if let Some(tile) = self.tiles.get(&key) {
            return Ok(Some(placed(ts, tile.clone())));
        }
        let drawn = self.within(holder, |this| {
            let mut inner = Frame::new(size);
            for child in holder.children() {
                this.node(child, &around, &mut inner, depth + 1)?;
            }
            Ok(inner)
        })?;
        let Some(inner) = drawn.filter(|f| !f.is_empty() && inside.is_drawable()) else {
            return Ok(None);
        };
        let effect = (opacity < 1.0).then(|| Effect {
            opacity,
            ..Effect::default()
        });
        let mut moved = Frame::new(size);
        put(&mut moved, inner, inside, None, None);
        let mut frame = Frame::new(size);
        put(
            &mut frame,
            moved,
            Transform::IDENTITY,
            Some(rect_path(size)),
            effect,
        );
        let tile = Arc::new(Tile {
            content: crate::model::Content(Vec::new()),
            size: (None, None),
            gap: 0.0,
            angle: Angle(0.0),
            base: PaintBase::Own,
            frame: Some(frame),
        });
        self.tiles.insert(key, tile.clone());
        Ok(Some(placed(ts, tile)))
    }
}

fn placed(ts: Transform, tile: Arc<Tile>) -> Paint {
    Paint::Placed(Arc::new(Placed {
        ts,
        kind: PlacedKind::Tile(tile),
    }))
}
