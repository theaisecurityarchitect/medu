//! Sets the fields of a form.

use std::rc::Rc;
use std::sync::Arc;

use super::flow::layout_inline_block;
use super::{Engine, Regions, Result};

use crate::field::{Family, Field, FieldKind, Placed, WIDTH};
use crate::frame::{Frame, Item, PathItem, Shape, ellipse_path};
use crate::geom::{Abs, Color, Corners, HAlign, Point, Sides, Size, Sizing, Stroke};
use crate::model::Node;
use crate::paint::Paint;
use crate::style::Style;

/// The grey of the line around a field.
const LINE: Color = Color::Luma(0.45, 1.0);

/// A field as it stands in a line.
pub fn layout_field(
    engine: &mut Engine,
    field: &Field,
    style: &Rc<Style>,
    width: Abs,
    gap: Option<Abs>,
) -> Result<Frame> {
    let st = style.apply(&field.style);
    // What is written into it is one text, whatever is around it.
    let st = st.with(|s| {
        s.justify = false;
        s.hyphenate = Some(false);
        s.first_line_indent = crate::geom::Length::ZERO;
        s.hanging_indent = crate::geom::Length::ZERO;
    });
    let fs = st.size;
    let pad = 0.3 * fs;
    let line = 1.3 * fs;
    let sized = |sizing: &Sizing, base: Abs| match sizing {
        Sizing::Rel(rel) => Some(rel.resolve(fs, base).max(1.0)),
        _ => None,
    };
    let button = field.is_button();
    let room = if width.is_finite() { width } else { 1.0e4 };
    let w = match field.width {
        Sizing::Fr(_) => gap.unwrap_or(room),
        _ if button => sized(&field.width, room).unwrap_or(1.1 * fs),
        _ => sized(&field.width, room).unwrap_or_else(|| WIDTH.resolve(fs, room).min(room)),
    }
    .max(1.0);
    let lines = match field.kind {
        FieldKind::List => field.options.len().clamp(1, 5).max(field.lines),
        _ => field.lines,
    };
    let h = sized(&field.height, 0.0).unwrap_or(match field.kind {
        _ if button => w,
        FieldKind::Signature => 4.0 * line,
        _ => lines as f64 * line + 1.4 * pad,
    });
    let size = Size::new(w, h);
    let stroke = field.stroke.resolve(
        fs,
        Some(Stroke {
            paint: Paint::Solid(LINE),
            thickness: 0.6,
            ..Stroke::default()
        }),
    );
    let fill = field.fill.resolve(None);
    let mut looks = Vec::new();
    let mut baseline = h / 2.0 + 0.33 * fs;
    for state in 0..field.states() {
        let mut look = Frame::new(size);
        match field.kind {
            FieldKind::Checkbox if state == 1 => look.push(Point::ZERO, tick(size, &st.color)),
            FieldKind::Radio if state == 1 => {
                let dot = Size::new(0.5 * w, 0.5 * h);
                let mut shape = Shape::rect(dot, st.color.clone());
                shape.path = ellipse_path(dot);
                look.push(Point::new(0.25 * w, 0.25 * h), Item::Shape(shape));
            }
            FieldKind::Text | FieldKind::Choice | FieldKind::List => {
                if let Some(at) = write(engine, field, &st, pad, line, &mut look)? {
                    baseline = at;
                }
                look.clip(&Sides::splat(None), Sides::splat(0.0), Corners::splat(0.0));
            }
            _ => {}
        }
        if field.kind == FieldKind::Radio {
            let mut shape = Shape::rect(size, Paint::default());
            shape.path = ellipse_path(size);
            shape.fill = fill.clone();
            shape.stroke = stroke.clone().map(Box::new);
            look.prepend(Point::ZERO, Item::Shape(shape));
        } else {
            look.fill_and_stroke(
                fill.clone(),
                &Sides::splat(stroke.clone()),
                Sides::splat(0.0),
                Corners::splat(0.0),
            );
        }
        // Only what is drawn belongs to it.
        look.strip();
        looks.push(look);
    }
    let placed = Placed {
        field: Arc::new(field.clone()),
        size,
        looks,
        now: usize::from(field.is_chosen(&engine.info.chosen)),
        size_of_text: fs,
        color: st.color.color(),
        family: st
            .fonts
            .first()
            .map_or(Family::Serif, |name| Family::like(name)),
        align: st.align,
        ground: fill.as_ref().map(Paint::color),
        border: stroke.as_ref().map(|s| (s.paint.color(), s.thickness)),
        turn: None,
    };
    let mut frame = Frame::new(size);
    frame.push(Point::ZERO, Item::Field(Arc::new(placed)));
    frame.baseline = Some(baseline.min(h));
    Ok(frame)
}

/// Writes what the field holds. Gives back where the first line stands.
fn write(
    engine: &mut Engine,
    field: &Field,
    style: &Rc<Style>,
    pad: Abs,
    line: Abs,
    look: &mut Frame,
) -> Result<Option<Abs>> {
    let Size { w, h } = look.size;
    let value = field.value.as_deref().unwrap_or("");
    let mut set = |text: &str, width: Abs, wrap: bool, align: HAlign| {
        let st = style.with(|s| s.align = align);
        let regions = Regions {
            expand: wrap,
            ..Regions::unbounded(if wrap { width } else { f64::INFINITY })
        };
        let nodes = [Node::Text(text.to_owned())];
        layout_inline_block(engine, &nodes, &st, regions)
    };
    let inner = (w - 2.0 * pad).max(1.0);
    if field.kind == FieldKind::List {
        for (i, option) in field.options.iter().enumerate() {
            let y = 0.7 * pad + i as f64 * line;
            if y > h {
                break;
            }
            if option.value == value {
                let mark = Shape::rect(
                    Size::new(w, line),
                    Paint::Solid(Color::Rgb(0.6, 0.76, 0.86, 1.0)),
                );
                look.push(Point::new(0.0, y), Item::Shape(mark));
            }
            let text = set(&option.text, inner, false, HAlign::Start)?;
            let at = y + (line - text.size.h) / 2.0;
            look.push_frame(Point::new(pad, at), text);
        }
        return Ok(None);
    }
    let shown = match field.options.iter().find(|o| o.value == value) {
        Some(option) => option.text.clone(),
        None if field.password => "\u{2022}".repeat(value.chars().count()),
        None => value.to_owned(),
    };
    if let (true, Some(places)) = (field.comb, field.max_length) {
        let each = w / places as f64;
        for i in 1..places {
            let stroke = Stroke {
                paint: Paint::Solid(LINE),
                thickness: 0.4,
                ..Stroke::default()
            };
            let x = i as f64 * each;
            look.push(
                Point::new(x, 0.0),
                Item::Shape(Shape::line(Point::new(0.0, h), stroke)),
            );
        }
        let mut sign = [0; 4];
        for (i, c) in shown.chars().enumerate() {
            let text = set(c.encode_utf8(&mut sign), each, false, HAlign::Start)?;
            let x = (i as f64 + 0.5) * each - text.size.w / 2.0;
            let at = (h - text.size.h) / 2.0;
            look.push_frame(Point::new(x, at), text);
        }
        return Ok(None);
    }
    if shown.is_empty() {
        return Ok((field.lines > 1).then_some(0.7 * pad + 0.95 * style.size));
    }
    let text = set(&shown, inner, field.lines > 1, style.align)?;
    let y = if field.lines > 1 {
        0.7 * pad
    } else {
        (h - text.size.h) / 2.0
    };
    let x = if field.lines > 1 {
        pad
    } else {
        pad + (inner - text.size.w) * style.align.factor(style.rtl())
    };
    let baseline = text.baseline.map(|b| b + y);
    look.push_frame(Point::new(x.max(pad), y), text);
    Ok(baseline)
}

/// A tick that fills a box.
fn tick(size: Size, color: &Paint) -> Item {
    let at = |x: f64, y: f64| Point::new(x * size.w, y * size.h);
    let mut shape = Shape::rect(size, Paint::default());
    shape.fill = None;
    shape.path = vec![
        PathItem::Move(at(0.22, 0.52)),
        PathItem::Line(at(0.42, 0.74)),
        PathItem::Line(at(0.79, 0.26)),
    ];
    shape.stroke = Some(Box::new(Stroke {
        paint: color.clone(),
        thickness: 0.12 * size.w.min(size.h),
        ..Stroke::default()
    }));
    Item::Shape(shape)
}
