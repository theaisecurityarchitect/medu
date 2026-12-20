//! Charts: numbers as columns, bars, lines, areas, slices and dots, how often
//! values occur, and how they spread.
//!
//! The marks carry the data and everything else stays quiet: thin bars that
//! grow from zero, hairlines behind them, text in text colours, and a legend
//! as soon as there is more than one series.

use std::rc::Rc;

use super::inline::layout_par;
use super::{Engine, Result};
use crate::format::{Decimal, Locale};
use crate::frame::{
    ArtifactKind, Frame, Group, Item, PathItem, Role, Shape, ellipse_path, rect_path,
    rounded_rect_path,
};
use crate::geom::{Abs, Color, Corners, LineCap, LineJoin, Point, Size, Stroke, Transform};
use crate::model::{Chart, ChartKind, LegendPlace, Node, ValueFormat};
use crate::paint::Paint;
use crate::spread::{Bins, Spread};
use crate::style::Style;

/// Colours for series, in an order in which neighbours stay apart for people
/// who do not see all colours.
const SERIES: [(u8, u8, u8); 8] = [
    (0x25, 0x7d, 0xe0),
    (0xf4, 0x72, 0x30),
    (0x00, 0xb8, 0x94),
    (0xf2, 0xa6, 0x00),
    (0xee, 0x7f, 0xac),
    (0x00, 0x8a, 0x17),
    (0x6a, 0x4c, 0xe2),
    (0xec, 0x46, 0x47),
];
/// The thickest a bar gets.
const THICKEST: Abs = 24.0;
/// The space between marks that touch.
const GAP: Abs = 1.5;

/// The numbers an axis shows.
struct Scale {
    min: f64,
    max: f64,
    ticks: Vec<f64>,
    step: f64,
}

impl Scale {
    /// A scale around these values with about `count` steps between round
    /// numbers.
    fn new(
        axis: &crate::model::ChartAxis,
        (low, high): (f64, f64),
        zero: Option<bool>,
        count: f64,
    ) -> Self {
        let (mut low, mut high) = (low.min(high), high.max(low));
        // Leaving out zero makes small differences look large, so it is kept
        // unless the values are far from it.
        if zero.unwrap_or_else(|| is_near_zero((low, high))) {
            (low, high) = (low.min(0.0), high.max(0.0));
        }
        low = axis.min.unwrap_or(low);
        high = axis.max.unwrap_or(high);
        if high <= low {
            // A single value, or a limit beyond all of them.
            let by = (low.abs() * 0.1).max(1.0);
            if axis.max.is_some() {
                low = high - by;
            } else {
                high = low + by;
            }
        }
        let step = axis.step.unwrap_or_else(|| {
            let raw = (high - low) / count.clamp(1.0, 12.0);
            let power = 10f64.powf(raw.log10().floor());
            let nice = [1.0, 2.0, 2.5, 5.0, 10.0];
            nice.into_iter()
                .map(|n| n * power)
                .find(|s| *s >= raw * 0.999)
                .unwrap_or(10.0 * power)
        });
        let first = (low / step + 1e-9).floor();
        let last = (high / step - 1e-9).ceil();
        let min = axis.min.unwrap_or(first * step);
        let max = axis.max.unwrap_or(last * step);
        let steps = (last - first).clamp(0.0, 200.0) as i32;
        let ticks = (0..=steps)
            .map(|i| (first + f64::from(i)) * step)
            .filter(|t| *t >= min - step * 1e-6 && *t <= max + step * 1e-6)
            .collect();
        Self {
            min,
            max,
            ticks,
            step,
        }
    }

    /// Where a value is, from 0 to 1.
    fn at(&self, value: f64) -> f64 {
        (value - self.min) / (self.max - self.min)
    }

    fn holds(&self, value: f64) -> bool {
        (-1e-9..=1.0 + 1e-9).contains(&self.at(value))
    }
}

/// Whether values on one side of zero are so near it that it is shown.
fn is_near_zero((low, high): (f64, f64)) -> bool {
    (low > 0.0 && low <= high * 0.7) || (high < 0.0 && high >= low * 0.7)
}

/// Writes a number for a chart. `step` is the distance of the ticks if it is
/// the number at a tick.
fn written(locale: &Locale, format: &ValueFormat, value: f64, step: Option<f64>) -> String {
    let Ok(mut number) = Decimal::from_f64(value) else {
        return format!("{value:e}");
    };
    if step.is_some_and(|s| s.abs() < 1e-8) && !matches!(format, ValueFormat::Currency(..)) {
        // Nobody counts this many zeros.
        let power = value.abs().log10().floor();
        let (digits, power) = if value == 0.0 || !power.is_finite() {
            return "0".into();
        } else {
            (value / 10f64.powf(power), power)
        };
        let digits = Decimal::from_f64((digits * 1e3).round() / 1e3);
        let digits = digits.map_or_else(|_| String::new(), |d| locale.number_auto(d, 3));
        return format!("{digits}e{power}").replace('-', "\u{2212}");
    }
    if step.is_some() {
        // 3 * 0.1 is not quite 0.3 in a computer.
        number = number.round(9);
    }
    // Neighbours have to differ in what is written.
    let needed = |step: f64| {
        (0..=9).find(|n| {
            let power = 10f64.powi(*n as i32);
            ((step * power).round() / power - step).abs() <= step.abs() * 1e-3
        })
    };
    let fine = step.map_or(0, |s| needed(s).unwrap_or(9));
    match format {
        ValueFormat::Auto => locale.number_auto(number, if step.is_some() { 9 } else { 6 }),
        ValueFormat::Number(places) => locale.number(number, (*places).max(fine)),
        ValueFormat::Percent(places) => {
            let fine = step.map_or(0, |s| needed(s * 100.0).unwrap_or(9));
            locale
                .percent(number, (*places).max(fine))
                .unwrap_or_else(|_| format!("{value:e}"))
        }
        ValueFormat::Currency(code, places) => {
            let places = match (places, step) {
                (Some(places), _) => Some((*places).max(fine)),
                (None, Some(_)) if fine == 0 => Some(0),
                (None, Some(_)) => Some(Locale::currency_places(code).max(fine)),
                (None, None) => None,
            };
            locale.currency(number, code, places)
        }
    }
}

/// What all parts of a chart share.
struct Painter<'e, 'a> {
    engine: &'e mut Engine<'a>,
    /// The style of names and values, and of what stands back.
    style: Rc<Style>,
    quiet: Rc<Style>,
    locale: Locale,
    format: ValueFormat,
    show_values: bool,
    /// The frame that what is drawn goes to.
    out: Frame,
}

impl Painter<'_, '_> {
    /// Text on as many lines as it needs at this width.
    fn lines(&mut self, text: &str, style: &Rc<Style>, width: Abs) -> Result<Vec<Frame>> {
        let nodes = [Node::Text(text.to_owned())];
        let mut lines = self
            .engine
            .nested(|e| layout_par(e, &nodes, style, width, false, false))?;
        // A line is as wide as its room; what counts here is its text.
        for line in &mut lines {
            let ends = line.items.iter().filter_map(|(at, item)| match item {
                Item::Text(run) => Some((at.x, at.x + run.width())),
                _ => None,
            });
            let (from, to) = ends.fold((f64::INFINITY, 0.0), |(a, b), (from, to)| {
                (f64::min(a, from), f64::max(b, to))
            });
            if from.is_finite() {
                for (at, _) in &mut line.items {
                    at.x -= from;
                }
                line.size.w = to - from;
            }
        }
        Ok(lines)
    }

    /// Text on one line.
    fn text(&mut self, text: &str, style: &Rc<Style>) -> Result<Frame> {
        let lines = self.lines(&text.replace(['\n', '\r'], " "), style, f64::INFINITY)?;
        Ok(lines.into_iter().next().unwrap_or_default())
    }

    /// The longest start of a word that fits, with dots after it.
    fn shortened(&mut self, word: &str, style: &Rc<Style>, width: Abs) -> Result<String> {
        let mut w = self.text(word, style)?.size.w;
        let mut text = word.to_owned();
        let mut n = word.chars().count();
        while w > width && n > 1 {
            n = ((n as f64 * width / w) as usize).clamp(1, n - 1);
            text = word.chars().take(n).chain(['\u{2026}']).collect();
            w = self.text(&text, style)?.size.w;
        }
        Ok(text)
    }

    /// Text within a width, its lines aligned by `x` from 0 to 1. Words that
    /// are too wide are shortened.
    fn block(&mut self, text: &str, style: &Rc<Style>, width: Abs, x: f64) -> Result<Frame> {
        // Hardly a letter is wider than the size of the font.
        let long = |w: &str| w.chars().count() as f64 * style.size > width;
        let mut shorter = String::new();
        if text.split(' ').any(long) {
            for word in text.split(' ') {
                if !shorter.is_empty() {
                    shorter.push(' ');
                }
                if long(word) {
                    shorter += &self.shortened(word, style, width)?;
                } else {
                    shorter += word;
                }
            }
        }
        let text = if shorter.is_empty() { text } else { &shorter };
        let lines = self.lines(text, style, width)?;
        let wide = lines.iter().map(|l| l.size.w).fold(0.0, f64::max);
        let mut out = Frame::new(Size::new(wide, 0.0));
        for line in lines {
            if out.size.h > 0.0 {
                out.size.h += style.size * 0.35;
            }
            let h = line.size.h;
            out.push_frame(Point::new((wide - line.size.w) * x, out.size.h), line);
            out.size.h += h;
        }
        Ok(out)
    }

    /// Like `block`, without the last words if the text is higher than
    /// `height`.
    fn block_within(&mut self, text: &str, style: &Rc<Style>, room: Size, x: f64) -> Result<Frame> {
        let words: Vec<_> = text.split(' ').collect();
        let mut n = words.len();
        let mut out = self.block(text, style, room.w, x)?;
        while out.size.h > room.h && n > 1 {
            n = ((n as f64 * room.h / out.size.h) as usize).clamp(1, n - 1);
            let text = words[..n].join(" ") + "\u{2026}";
            out = self.block(&text, style, room.w, x)?;
        }
        Ok(out)
    }

    fn shape(&mut self, at: Point, shape: Shape) -> Result<()> {
        self.engine.tick()?;
        self.engine
            .spend(std::mem::size_of_val(shape.path.as_slice()) + 320)?;
        self.out.push(at, Item::Shape(shape));
        Ok(())
    }

    fn fill(&mut self, at: Point, path: Vec<PathItem>, paint: Paint) -> Result<()> {
        self.shape(
            at,
            Shape {
                path,
                fill: Some(paint),
                even_odd: false,
                stroke: None,
            },
        )
    }

    fn rule(&mut self, from: Point, to: Point, grey: u8, thickness: Abs) -> Result<()> {
        let stroke = Stroke {
            paint: Color::rgb8(grey, grey, grey).into(),
            thickness,
            ..Stroke::default()
        };
        self.shape(
            from,
            Shape::line(Point::new(to.x - from.x, to.y - from.y), stroke),
        )
    }

    /// A dot with a ring that keeps it apart from what is below.
    fn dot(&mut self, at: Point, radius: Abs, paint: &Paint) -> Result<()> {
        for (r, paint) in [
            (radius + 1.0, Paint::from(Color::WHITE)),
            (radius, paint.clone()),
        ] {
            let path = ellipse_path(Size::new(2.0 * r, 2.0 * r));
            self.fill(Point::new(at.x - r, at.y - r), path, paint)?;
        }
        Ok(())
    }

    fn value(&mut self, value: f64) -> Result<Frame> {
        let text = written(&self.locale, &self.format, value, None);
        let style = self.style.clone();
        self.text(&text, &style)
    }
}

/// The colour of a series or slice.
fn colour(chart: &Chart, i: usize) -> Paint {
    let own = if chart.kind.round() {
        None
    } else {
        chart.series.get(i).and_then(|s| s.color.clone())
    };
    own.or_else(|| chart.colors.get(i).cloned())
        .unwrap_or_else(|| {
            let (r, g, b) = SERIES[i % SERIES.len()];
            Color::rgb8(r, g, b).into()
        })
}

/// A light wash of a colour. Where areas lie over each other it is seen
/// through, otherwise it is mixed, which every kind of PDF can hold.
fn wash(paint: &Paint, through: bool) -> Paint {
    const SHARE: f32 = 0.14;
    let Paint::Solid(color) = paint else {
        return paint.clone();
    };
    let light = |v: f32| 1.0 - (1.0 - v) * SHARE;
    let color = match *color {
        Color::Rgb(r, g, b, a) if through => Color::Rgb(r, g, b, a * SHARE),
        Color::Luma(v, a) if through => Color::Luma(v, a * SHARE),
        Color::Cmyk(c, m, y, k) => Color::Cmyk(c * SHARE, m * SHARE, y * SHARE, k * SHARE),
        Color::Rgb(r, g, b, a) => Color::Rgb(light(r), light(g), light(b), a),
        Color::Luma(v, a) => Color::Luma(light(v), a),
    };
    color.into()
}

/// Black or white, whichever reads better on a colour.
fn ink_on(paint: &Paint) -> Color {
    let Paint::Solid(color) = paint else {
        return Color::BLACK;
    };
    let [r, g, b, _] = color.to_rgba();
    if 0.299 * r + 0.587 * g + 0.114 * b > 0.6 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// Draws a chart into a frame of its own.
pub fn layout_chart(
    engine: &mut Engine,
    chart: &Chart,
    style: &Rc<Style>,
    region: Abs,
) -> Result<Frame> {
    const MAX: Abs = 1.0e5;
    let st = style.apply(&chart.style);
    let st = st.with(|s| {
        if chart.style.size.is_none() {
            s.size = style.size * 0.85;
        }
        s.justify = false;
        s.hyphenate = Some(false);
        s.first_line_indent = crate::geom::Length::ZERO;
        s.hanging_indent = crate::geom::Length::ZERO;
    });
    let base = if region.is_finite() { region } else { 340.0 };
    let width = chart.width.resolve(st.size, base).clamp(1.0, MAX);
    let mut height = chart.height.resolve(st.size, base).clamp(1.0, MAX);
    let quiet = if chart.style.color.is_some() {
        st.clone()
    } else {
        st.with(|s| s.color = Color::rgb8(0x66, 0x66, 0x66).into())
    };
    let locale = Locale::of(&st.lang, st.region.as_deref());
    let mut p = Painter {
        engine,
        style: st,
        quiet,
        locale,
        format: chart.format.clone(),
        show_values: chart.show_values,
        out: Frame::new(Size::new(width, height)),
    };

    // The legend takes its room first.
    let many = if chart.kind.round() {
        chart.labels.len()
    } else {
        chart.series.len()
    } > 1;
    let place = match chart.legend {
        LegendPlace::Auto if !many => LegendPlace::None,
        LegendPlace::Auto if chart.kind.round() => LegendPlace::Right,
        LegendPlace::Auto => LegendPlace::Top,
        place => place,
    };
    let mut area = Area {
        x: 0.0,
        y: 0.0,
        w: width,
        h: height,
    };
    if place != LegendPlace::None {
        let side = place == LegendPlace::Right;
        let room = if side { width * 0.5 } else { width };
        let legend = legend(&mut p, chart, room, side)?;
        let gap = p.style.size;
        let size = legend.size;
        // Names that need most of the chart make it higher, so that they lie
        // neither on the data nor on what stands around the chart.
        let least = if side {
            size.h
        } else {
            size.h + gap + height.min(gap * 10.0) * 0.6
        };
        if least > height + 1e-6 {
            height = least.min(MAX);
            area.h = height;
            p.out.size.h = height;
            p.engine.warn(
                "the legend of a chart needs more room than the chart has; it was made higher"
                    .into(),
            );
        }
        let at = match place {
            LegendPlace::Right => {
                area.w = (width - size.w - 1.5 * gap).max(1.0);
                Point::new(width - size.w, ((height - size.h) / 2.0).max(0.0))
            }
            LegendPlace::Bottom => {
                area.h = (height - size.h - gap).max(1.0);
                Point::new(0.0, height - size.h)
            }
            _ => {
                area.y = size.h + gap;
                area.h = (height - area.y).max(1.0);
                Point::ZERO
            }
        };
        p.out.push_frame(at, legend);
    }
    if chart.kind.round() {
        slices(&mut p, chart, area)?;
    } else {
        plot(&mut p, chart, area)?;
    }

    let mut frame = p.out;
    if !engine.in_figure {
        let role = match chart.alt.as_deref().map(str::trim) {
            Some("") => Role::Artifact(ArtifactKind::Decoration),
            Some(alt) => Role::Figure(Some(alt.into())),
            None => Role::Figure(Some(chart.words().into())),
        };
        let tags = engine.tag(role);
        frame.tag(tags);
    }
    Ok(frame)
}

#[derive(Clone, Copy)]
struct Area {
    x: Abs,
    y: Abs,
    w: Abs,
    h: Abs,
}

/// The names of the series or slices beside their colours.
fn legend(p: &mut Painter, chart: &Chart, width: Abs, column: bool) -> Result<Frame> {
    let mut entries = Vec::new();
    if chart.kind.round() {
        let values = chart.series.first().map_or(&[][..], |s| &s.values);
        let total: f64 = values.iter().flatten().sum();
        for (i, name) in chart.labels.iter().enumerate() {
            let value = values.get(i).copied().flatten().unwrap_or(0.0);
            // Number and sign stay together.
            let share = written(&p.locale, &ValueFormat::Percent(0), value / total, None)
                .replace(' ', "\u{a0}");
            let text = if p.show_values {
                let value = written(&p.locale, &p.format, value, None).replace(' ', "\u{a0}");
                format!("{name}: {value} ({share})")
            } else {
                format!("{name}: {share}")
            };
            entries.push((i, text));
        }
    } else {
        entries.extend(chart.series.iter().map(|s| s.name.clone()).enumerate());
    }
    let size = p.style.size;
    let (swatch, gap) = (size * 0.7, size * 0.45);
    let style = p.style.clone();
    let mut out = Frame::new(Size::new(0.0, 0.0));
    let (mut x, mut y, mut row) = (0.0, 0.0, 0.0);
    for (i, text) in entries {
        let name = p.block(&text, &style, (width - swatch - gap).max(size), 0.0)?;
        let w = swatch + gap + name.size.w;
        if x > 0.0 && (column || x + w > width) {
            y += row + size * 0.5;
            (x, row) = (0.0, 0.0);
        }
        let line = style.size * 0.7;
        let paint = colour(chart, i);
        let key = if matches!(chart.kind, ChartKind::Line) {
            let h = 2.0;
            let path = rect_path(Size::new(swatch, h));
            (path, (line - h) / 2.0)
        } else {
            let round = swatch
                * if chart.kind == ChartKind::Scatter {
                    0.5
                } else {
                    0.15
                };
            let radius = Corners {
                top_left: round,
                top_right: round,
                bottom_right: round,
                bottom_left: round,
            };
            let path = rounded_rect_path(Size::new(swatch, swatch), radius);
            (path, (line - swatch) / 2.0)
        };
        out.push(
            Point::new(x, y + key.1),
            Item::Shape(Shape {
                path: key.0,
                fill: Some(paint),
                even_odd: false,
                stroke: None,
            }),
        );
        row = f64::max(row, name.size.h);
        out.push_frame(Point::new(x + swatch + gap, y), name);
        out.size.w = out.size.w.max(x + w);
        out.size.h = y + row;
        x += w + size * 1.4;
    }
    Ok(out)
}

/// The ranges, if it is a histogram.
fn ranges(chart: &Chart) -> Option<Bins> {
    if chart.kind == ChartKind::Histogram {
        chart.ranges()
    } else {
        None
    }
}

/// What one value counts for in a histogram.
fn unit(chart: &Chart) -> f64 {
    let all = chart
        .series
        .first()
        .map_or(0, |s| s.values.iter().flatten().count());
    if chart.shows_shares() {
        1.0 / all.max(1) as f64
    } else {
        1.0
    }
}

/// Whether the axis of a box plot begins at zero: if that is near the boxes
/// and lines, whatever lies beyond them.
fn boxes_near_zero(chart: &Chart) -> bool {
    let mut ends = (f64::INFINITY, f64::NEG_INFINITY);
    for values in chart.series.iter().flat_map(|s| &s.samples) {
        let (low, high) = match Spread::of(values) {
            Some(s) => (s.low, s.high),
            None => values
                .iter()
                .flatten()
                .fold(ends, |e, v| (e.0.min(*v), e.1.max(*v))),
        };
        ends = (ends.0.min(low), ends.1.max(high));
    }
    is_near_zero(ends)
}

/// The lowest and highest place that marks reach.
fn extent(chart: &Chart) -> (f64, f64) {
    let mut all = (f64::INFINITY, f64::NEG_INFINITY);
    let mut see = |v: f64| all = (all.0.min(v), all.1.max(v));
    if chart.kind == ChartKind::Scatter {
        for point in chart.series.iter().flat_map(|s| &s.points) {
            see(point.get(1).copied().unwrap_or(0.0));
        }
    } else if chart.stacked {
        for i in 0..chart.labels.len() {
            let (mut up, mut down) = (0.0, 0.0);
            for s in &chart.series {
                let v = s.values.get(i).copied().flatten().unwrap_or(0.0);
                if v > 0.0 { up += v } else { down += v }
            }
            see(up);
            see(down);
        }
    } else if let Some(ranges) = ranges(chart) {
        see(0.0);
        see(ranges.counts.iter().copied().max().unwrap_or(0) as f64 * unit(chart));
    } else {
        let samples = chart.series.iter().flat_map(|s| s.samples.iter().flatten());
        for v in (chart.series.iter().flat_map(|s| &s.values))
            .chain(samples)
            .flatten()
        {
            see(*v);
        }
    }
    if all.0 > all.1 { (0.0, 1.0) } else { all }
}

/// How the names of the places along the bottom are set.
enum Names {
    /// Every so many as blocks of text.
    Level(Vec<Option<Frame>>),
    /// Turned, where there are few that are long.
    Turned(Vec<Frame>),
}

fn names(p: &mut Painter, chart: &Chart, slot: Abs, most: Abs) -> Result<(Names, Abs)> {
    let style = p.quiet.clone();
    let room = (slot - style.size * 0.4).max(1.0);
    let mut natural = Vec::with_capacity(chart.labels.len());
    for label in &chart.labels {
        natural.push(p.text(label, &style)?);
    }
    let widest = natural.iter().map(|f| f.size.w).fold(0.0, f64::max);
    let tallest = |f: &[Option<Frame>]| f.iter().flatten().map(|f| f.size.h).fold(0.0, f64::max);
    if widest > room && chart.labels.len() <= 12 {
        // A single word that is too wide would stick out.
        let mut word = 0.0;
        for w in chart.labels.iter().flat_map(|l| l.split(' ')) {
            word = f64::max(word, p.text(w, &style)?.size.w);
        }
        let mut blocks = Vec::new();
        for label in &chart.labels {
            blocks.push(p.block(label, &style, room, 0.5)?);
        }
        if word <= room
            && blocks
                .iter()
                .all(|b| b.size.h <= most.min(style.size * 4.0))
        {
            let blocks: Vec<_> = blocks.into_iter().map(Some).collect();
            let h = tallest(&blocks);
            return Ok((Names::Level(blocks), h));
        }
        if widest > most {
            for (label, name) in chart.labels.iter().zip(&mut natural) {
                if name.size.w > most {
                    *name = p.block_within(label, &style, Size::new(most, slot), 1.0)?;
                }
            }
        }
        return Ok((Names::Turned(natural), widest.min(most)));
    }
    // Of many places, such as days, some names are enough.
    let every = ((widest + style.size * 0.4) / slot.max(0.01))
        .ceil()
        .max(1.0) as usize;
    let some: Vec<_> = natural
        .into_iter()
        .enumerate()
        .map(|(i, f)| i.is_multiple_of(every).then_some(f))
        .collect();
    let h = tallest(&some);
    Ok((Names::Level(some), h))
}

/// Everything with axes.
fn plot(p: &mut Painter, chart: &Chart, area: Area) -> Result<()> {
    let size = p.style.size;
    let quiet = p.quiet.clone();
    let lying = chart.kind == ChartKind::Bar;
    let scatter = chart.kind == ChartKind::Scatter;
    let bins = ranges(chart);
    let from_zero = chart.stacked
        || matches!(
            chart.kind,
            ChartKind::Column | ChartKind::Bar | ChartKind::Area | ChartKind::Histogram
        );
    let gap = size * 0.5;

    // Titles stand level: above the axis that goes up, below the other.
    let (up, along) = if lying {
        (&chart.label_axis, &chart.value_axis)
    } else {
        (&chart.value_axis, &chart.label_axis)
    };
    let (mut top, mut bottom) = (size * 0.5, 0.0);
    if let Some(title) = &up.title {
        let title = p.block(title, &quiet, area.w, 0.0)?;
        top = title.size.h + size;
        p.out.push_frame(Point::new(area.x, area.y), title);
    }
    let along_title = match &along.title {
        Some(title) => {
            let title = p.block(title, &quiet, area.w, 0.5)?;
            bottom += title.size.h + gap;
            Some(title)
        }
        None => None,
    };

    let count = |length: Abs, each: Abs| (length / each).floor();
    let (mut value_format, mut label_format) = (p.format.clone(), ValueFormat::Auto);
    if bins.is_some() {
        // One axis counts, the other has what was measured.
        std::mem::swap(&mut value_format, &mut label_format);
        p.format = if chart.shows_shares() {
            chart.value_axis.format.clone().unwrap_or_default()
        } else {
            ValueFormat::Auto
        };
    }
    let value_format = chart.value_axis.format.clone().unwrap_or(value_format);
    let label_format = chart.label_axis.format.clone().unwrap_or(label_format);
    let row = size * 1.2;
    let (mut scale, across, left, right);
    // Numbers at the tips of columns and bars, and what they need beyond the
    // lowest mark.
    let tips = p.show_values
        && !chart.stacked
        && matches!(
            chart.kind,
            ChartKind::Column | ChartKind::Bar | ChartKind::Histogram
        );
    let mut aside = 0.0;
    let mut name_frames = Vec::new();
    let mut tick_frames = Vec::new();
    if lying {
        // Names to the left, numbers below.
        let slot = (area.h - top - bottom - row).max(1.0) / chart.labels.len().max(1) as f64;
        let every = (size * 1.05 / slot).ceil().max(1.0) as usize;
        for (i, label) in chart.labels.iter().enumerate() {
            // Of many places some names are enough.
            name_frames.push(if i.is_multiple_of(every) {
                let room = Size::new(area.w * 0.4, slot * every as f64);
                p.block_within(label, &quiet, room, 1.0)?
            } else {
                Frame::default()
            });
        }
        let widest = name_frames.iter().map(|f| f.size.w).fold(0.0, f64::max);
        let (mut first, mut last) = (0.0, 0.0);
        let ends = extent(chart);
        if tips {
            // The numbers at the longest bars have their room as well.
            last = p.value(ends.1)?.size.w + size * 0.4;
            if ends.0 < 0.0 {
                first = p.value(ends.0)?.size.w + size * 0.4;
            }
        }
        let names = widest + gap;
        scale = Scale::new(
            &chart.value_axis,
            ends,
            Some(true),
            count(area.w - names, size * 7.0),
        );
        let length = (area.w - names).max(1.0);
        first = (first - scale.at(ends.0).max(0.0) * length).max(0.0);
        last = (last - (1.0 - scale.at(ends.1).min(1.0)) * length).max(0.0);
        aside = first.min(length * 0.3);
        for t in &scale.ticks {
            let text = written(&p.locale, &value_format, *t, Some(scale.step));
            tick_frames.push(p.text(&text, &quiet)?);
        }
        // The first number stands half to the left of its line.
        left = (names + aside).max(tick_frames.first().map_or(0.0, |f| f.size.w / 2.0));
        right = tick_frames
            .last()
            .map_or(0.0, |f| f.size.w / 2.0)
            .max(last.min(length * 0.3));
        across = None;
        bottom += row;
    } else {
        let room = area.h - top - bottom - row;
        let zero = match chart.kind {
            ChartKind::BoxPlot => Some(boxes_near_zero(chart)),
            _ => from_zero.then_some(true),
        };
        scale = Scale::new(
            &chart.value_axis,
            extent(chart),
            zero,
            count(room, size * 2.2),
        );
        let is_counted = bins.is_some() && !chart.shows_shares();
        if is_counted && chart.value_axis.step.is_none() && scale.step.fract() != 0.0 {
            // There is no half of a value.
            let mut axis = chart.value_axis.clone();
            axis.step = Some(if scale.step < 1.0 { 1.0 } else { 5.0 });
            scale = Scale::new(&axis, extent(chart), Some(true), 1.0);
        }
        let lowest = extent(chart).0;
        if tips && lowest < 0.0 {
            let below = scale.at(lowest).max(0.0) * room.max(1.0);
            aside = (row - below).max(0.0);
            bottom += aside;
        }
        for t in &scale.ticks {
            let text = written(&p.locale, &value_format, *t, Some(scale.step));
            tick_frames.push(p.text(&text, &quiet)?);
        }
        let numbers = tick_frames.iter().map(|f| f.size.w).fold(0.0, f64::max) + gap;
        if let Some(bins) = &bins {
            let s = bin_scale(bins);
            // As many of their ends as there is room for.
            let shift = if bins.single { 0.5 } else { 0.0 };
            let places = bins.places();
            for t in &s.ticks {
                let end = crate::spread::rounded(*t - shift, places);
                let step = 10f64.powi(-places);
                let text = written(&p.locale, &label_format, end, Some(step));
                name_frames.push(p.text(&text, &quiet)?);
            }
            let widest = name_frames.iter().map(|f| f.size.w).fold(0.0, f64::max);
            let each = (area.w - numbers - widest / 2.0).max(1.0) / bins.counts.len() as f64;
            let every = ((widest + size * 0.8) / each).ceil().max(1.0) as usize;
            for (i, name) in name_frames.iter_mut().enumerate() {
                if !i.is_multiple_of(every) {
                    *name = Frame::default();
                }
            }
            let half = |f: Option<&Frame>| f.map_or(0.0, |f| f.size.w / 2.0);
            let inner = shift * each;
            left = numbers.max(half(name_frames.first()) - inner);
            right = (half(name_frames.last()) - inner).max(0.0);
            across = Some(s);
            bottom += row;
        } else if scatter {
            let mut ends = (f64::INFINITY, f64::NEG_INFINITY);
            for point in chart.series.iter().flat_map(|s| &s.points) {
                let x = point.first().copied().unwrap_or(0.0);
                ends = (ends.0.min(x), ends.1.max(x));
            }
            if ends.0 > ends.1 {
                ends = (0.0, 1.0);
            }
            let s = Scale::new(
                &chart.label_axis,
                ends,
                None,
                count(area.w - numbers, size * 7.0),
            );
            for t in &s.ticks {
                let text = written(&p.locale, &label_format, *t, Some(s.step));
                name_frames.push(p.text(&text, &quiet)?);
            }
            left = numbers.max(name_frames.first().map_or(0.0, |f| f.size.w / 2.0));
            right = name_frames.last().map_or(0.0, |f| f.size.w / 2.0);
            across = Some(s);
            bottom += row;
        } else {
            across = None;
            left = numbers;
            right = 0.0;
        }
    }
    let x0 = area.x + left;
    let plot_w = (area.w - left - right).max(1.0);
    let places = chart.labels.len().max(1) as f64;
    let mut level = None;
    if !lying && across.is_none() {
        let (names, h) = names(p, chart, plot_w / places, area.h * 0.4)?;
        // Long names leave more than half of the height to the data.
        bottom += h.min(area.h * 0.4) + gap;
        level = Some(names);
    }
    let y0 = area.y + top;
    let plot_h = (area.h - top - bottom).max(1.0);
    let plot = Area {
        x: x0,
        y: y0,
        w: plot_w,
        h: plot_h,
    };
    let y_of = |v: f64, s: &Scale| plot.y + plot.h * (1.0 - s.at(v));
    let x_of = |v: f64, s: &Scale| plot.x + plot.w * s.at(v);

    // Hairlines and numbers.
    let grid = chart.value_axis.grid.unwrap_or(true);
    for (t, label) in scale.ticks.iter().zip(tick_frames) {
        let Size { w, h } = label.size;
        if lying {
            let x = x_of(*t, &scale);
            if grid {
                let (a, b) = (Point::new(x, plot.y), Point::new(x, plot.y + plot.h));
                p.rule(a, b, 0xe7, 0.5)?;
            }
            let at = Point::new(x - w / 2.0, plot.y + plot.h + gap);
            p.out.push_frame(at, label);
        } else {
            let y = y_of(*t, &scale);
            if grid {
                let (a, b) = (Point::new(plot.x, y), Point::new(plot.x + plot.w, y));
                p.rule(a, b, 0xe7, 0.5)?;
            }
            let at = Point::new(plot.x - gap - w, y - h / 2.0);
            p.out.push_frame(at, label);
        }
    }
    if let Some(s) = &across {
        for (t, label) in s.ticks.iter().zip(name_frames.drain(..)) {
            let x = x_of(*t, s);
            if chart.label_axis.grid == Some(true) {
                let (a, b) = (Point::new(x, plot.y), Point::new(x, plot.y + plot.h));
                p.rule(a, b, 0xe7, 0.5)?;
            }
            let at = Point::new(x - label.size.w / 2.0, plot.y + plot.h + gap);
            p.out.push_frame(at, label);
        }
    }
    let slot = if lying { plot.h } else { plot.w } / places;
    for (i, name) in name_frames.into_iter().enumerate() {
        let y = plot.y + slot * (i as f64 + 0.5) - name.size.h / 2.0;
        p.out
            .push_frame(Point::new(plot.x - aside - gap - name.size.w, y), name);
    }
    match level {
        Some(Names::Level(names)) => {
            for (i, name) in names.into_iter().enumerate() {
                let Some(name) = name else { continue };
                let x = plot.x + slot * (i as f64 + 0.5) - name.size.w / 2.0;
                p.out
                    .push_frame(Point::new(x, plot.y + plot.h + aside + gap), name);
            }
        }
        Some(Names::Turned(names)) => {
            for (i, name) in names.into_iter().enumerate() {
                let Size { w, h } = name.size;
                let x = plot.x + slot * (i as f64 + 0.5) - h / 2.0;
                p.out.push(
                    Point::new(x, plot.y + plot.h + aside + gap + w),
                    Item::Group(Group {
                        frame: name,
                        transform: Transform {
                            sx: 0.0,
                            ky: -1.0,
                            kx: 1.0,
                            sy: 0.0,
                            tx: 0.0,
                            ty: 0.0,
                        },
                        clip: None,
                        tags: Vec::new(),
                        effect: None,
                    }),
                );
            }
        }
        None => {}
    }
    if let Some(title) = along_title {
        let at = Point::new(
            plot.x + (plot.w - title.size.w) / 2.0,
            area.y + area.h - title.size.h,
        );
        p.out.push_frame(at, title);
    }

    // The line that the marks grow from: over columns, under dots.
    let zero = if scale.min < 0.0 && scale.max > 0.0 {
        0.0
    } else if scale.max <= 0.0 && from_zero {
        scale.max
    } else {
        scale.min
    };
    let (a, b) = if lying {
        let x = x_of(zero, &scale);
        (Point::new(x, plot.y), Point::new(x, plot.y + plot.h))
    } else {
        let y = y_of(zero, &scale);
        (Point::new(plot.x, y), Point::new(plot.x + plot.w, y))
    };
    let grown = matches!(
        chart.kind,
        ChartKind::Column | ChartKind::Bar | ChartKind::Histogram
    );
    if !grown {
        p.rule(a, b, 0xa8, 0.75)?;
    }

    // Marks beyond limits that the document sets are cut off at that side.
    let mut reach = extent(chart);
    if !scatter && !chart.stacked && from_zero {
        reach = (reach.0.min(0.0), reach.1.max(0.0));
    }
    let beyond = |s: &Scale, (low, high): (f64, f64)| {
        let more = |v: f64| !s.holds(v);
        [low < s.min && more(low), high > s.max && more(high)]
    };
    let ends = beyond(&scale, reach);
    let sides = match &across {
        Some(s) => {
            let xs = chart.series.iter().flat_map(|s| &s.points);
            let xs = xs.filter_map(|p| p.first().copied());
            let xs = xs.fold((s.min, s.max), |(l, h), x| (l.min(x), h.max(x)));
            beyond(s, xs)
        }
        None => [false; 2],
    };
    // Left, right, bottom, top.
    let cuts = if lying {
        [ends[0], ends[1], false, false]
    } else {
        [sides[0], sides[1], ends[0], ends[1]]
    };
    let cut = cuts.contains(&true);
    if cut {
        p.engine.warn(
            "a chart has values beyond the \"min\" or \"max\" of its axis; they are cut off".into(),
        );
    }
    let whole = p.out.size;
    let outer = std::mem::replace(&mut p.out, Frame::new(whole));
    if let Some(bins) = &bins {
        counted(p, chart, bins, plot, &scale)?;
    } else if chart.kind == ChartKind::BoxPlot {
        boxes(p, chart, plot, &scale)?;
    } else if let Some(s) = &across {
        for (i, series) in chart.series.iter().enumerate() {
            let paint = colour(chart, i);
            for point in &series.points {
                if let [x, y] = point[..] {
                    p.dot(Point::new(x_of(x, s), y_of(y, &scale)), 2.6, &paint)?;
                }
            }
        }
    } else if grown {
        bars(p, chart, plot, &scale, lying)?;
    } else {
        lines(p, chart, plot, &scale)?;
    }
    let marks = std::mem::replace(&mut p.out, outer);
    if cut {
        let free = |side: usize| if cuts[side] { 0.0 } else { size * 3.0 };
        let corner = Point::new(plot.x - free(0), plot.y - free(3));
        let path = rect_path(Size::new(
            plot.w + free(0) + free(1),
            plot.h + free(2) + free(3),
        ));
        let path = path.into_iter().map(|i| match i {
            PathItem::Move(q) => PathItem::Move(corner + q),
            PathItem::Line(q) => PathItem::Line(corner + q),
            other => other,
        });
        p.out.push(
            Point::ZERO,
            Item::Group(Group {
                frame: marks,
                transform: Transform::IDENTITY,
                clip: Some(path.collect()),
                tags: Vec::new(),
                effect: None,
            }),
        );
    } else {
        p.out.push_frame(Point::ZERO, marks);
    }

    if grown {
        p.rule(a, b, 0xa8, 0.75)?;
    }
    Ok(())
}

/// The axis of what was measured, with a place for a number at each end of a
/// range, or in the middle of those that hold a single number.
fn bin_scale(bins: &Bins) -> Scale {
    let (min, max) = match bins.edges[..] {
        [min, .., max] => (min, max),
        _ => (0.0, 1.0),
    };
    let mut ticks = bins.edges.clone();
    if bins.single {
        ticks.pop();
        for t in &mut ticks {
            *t += 0.5;
        }
    }
    Scale {
        min,
        max,
        step: (max - min) / bins.counts.len().max(1) as f64,
        ticks,
    }
}

/// The columns of a histogram. They stand side by side, since the ranges do.
fn counted(p: &mut Painter, chart: &Chart, bins: &Bins, plot: Area, scale: &Scale) -> Result<()> {
    let paint = colour(chart, 0);
    let slot = plot.w / bins.counts.len().max(1) as f64;
    let gap = (GAP * 0.6).min(slot * 0.1);
    for (i, count) in bins.counts.iter().enumerate() {
        let count = *count as f64 * unit(chart);
        let top = scale.at(count).clamp(0.0, 2.0) * plot.h;
        let bar = Size::new(slot - gap, top);
        let at = Point::new(plot.x + slot * i as f64 + gap / 2.0, plot.y + plot.h - top);
        if count > 0.0 && top > 0.0 {
            let r = (bar.w * 0.1).min(2.0);
            let radius = Corners {
                top_left: r,
                top_right: r,
                bottom_left: 0.0,
                bottom_right: 0.0,
            };
            p.fill(at, rounded_rect_path(bar, radius), paint.clone())?;
        }
        if p.show_values && count > 0.0 {
            let label = p.value(count)?;
            let Size { w, h } = label.size;
            if w <= slot + 1.0 {
                let y = at.y - h - p.style.size * 0.3;
                p.out
                    .push_frame(Point::new(at.x + (bar.w - w) / 2.0, y), label);
            }
        }
    }
    Ok(())
}

/// Boxes around the middle half of the values, with lines to the others.
fn boxes(p: &mut Painter, chart: &Chart, plot: Area, scale: &Scale) -> Result<()> {
    let slot = plot.w / chart.labels.len().max(1) as f64;
    let beside = chart.series.len().max(1) as f64;
    let gap = (GAP * 3.0).min(slot * 0.06);
    let thick = ((slot * 0.64 - gap * (beside - 1.0)) / beside)
        .min(THICKEST * 1.25)
        .max(slot * 0.02);
    let group = thick * beside + gap * (beside - 1.0);
    let y_of = |v: f64| plot.y + plot.h * (1.0 - scale.at(v).clamp(-50.0, 50.0));
    for i in 0..chart.labels.len() {
        for (k, series) in chart.series.iter().enumerate() {
            let Some(values) = series.samples.get(i) else {
                continue;
            };
            let paint = colour(chart, k);
            let left = plot.x + slot * (i as f64 + 0.5) - group / 2.0 + k as f64 * (thick + gap);
            let middle = left + thick / 2.0;
            let radius = (thick * 0.12).clamp(0.8, 2.2);
            let Some(s) = Spread::of(values) else {
                // Too few to say how they spread: they are shown themselves.
                let mut few: Vec<f64> = values.iter().flatten().copied().collect();
                few.sort_by(f64::total_cmp);
                swarm(p, &few, (middle, thick), radius, &y_of, &paint)?;
                continue;
            };
            let line = |p: &mut Painter, (x0, v0): (Abs, f64), (x1, v1): (Abs, f64), thickness| {
                let (from, to) = (Point::new(x0, y_of(v0)), Point::new(x1, y_of(v1)));
                let stroke = Stroke {
                    paint: paint.clone(),
                    thickness,
                    ..Stroke::default()
                };
                let way = Point::new(to.x - from.x, to.y - from.y);
                p.shape(from, Shape::line(way, stroke))
            };
            let [first, median, third] = s.quarters;
            for (end, side) in [(s.low, first), (s.high, third)] {
                if end != side {
                    line(p, (middle, side), (middle, end), 1.0)?;
                    let cap = thick * 0.2;
                    line(p, (middle - cap, end), (middle + cap, end), 1.0)?;
                }
            }
            let high = y_of(first) - y_of(third);
            let fill = matches!(paint, Paint::Solid(_)).then(|| wash(&paint, false));
            p.shape(
                Point::new(left, y_of(third)),
                Shape {
                    path: rect_path(Size::new(thick, high)),
                    fill,
                    even_odd: false,
                    stroke: Some(Box::new(Stroke {
                        paint: paint.clone(),
                        thickness: 1.0,
                        join: LineJoin::Round,
                        ..Stroke::default()
                    })),
                },
            )?;
            line(p, (left, median), (left + thick, median), 2.2)?;
            swarm(p, &s.outside, (middle, thick), radius, &y_of, &paint)?;
            if p.show_values {
                // The median stands beside its line, where nothing else is.
                let label = p.value(median)?;
                let pad = p.style.size * 0.3;
                let free = slot - thick;
                let room = match i + 1 < chart.labels.len() {
                    _ if beside > 1.0 => 0.0,
                    true => free,
                    false => free / 2.0,
                };
                if label.size.w + pad <= room {
                    let y = y_of(median) - label.size.h / 2.0;
                    p.out.push_frame(Point::new(left + thick + pad, y), label);
                }
            }
        }
    }
    Ok(())
}

/// Dots at their heights, side by side where they would hide each other.
fn swarm(
    p: &mut Painter,
    sorted: &[f64],
    (middle, wide): (Abs, Abs),
    radius: Abs,
    y_of: &dyn Fn(f64) -> Abs,
    paint: &Paint,
) -> Result<()> {
    /// How many of those before are looked at.
    const NEAR: usize = 48;
    let each = 2.0 * radius + 1.0;
    let side = ((wide / 2.0 - radius) / each).max(0.0) as i32;
    let mut placed: Vec<Point> = Vec::with_capacity(sorted.len());
    for v in sorted {
        let y = y_of(*v);
        let is_free = |x: Abs| {
            let near = placed.iter().rev().take(NEAR);
            near.into_iter()
                .all(|q| (q.x - x).hypot(q.y - y) >= each * 0.98)
        };
        let places = (0..=side).flat_map(|n| [f64::from(n), -f64::from(n)]);
        let x = places.map(|n| middle + n * each).find(|x| is_free(*x));
        placed.push(Point::new(x.unwrap_or(middle), y));
    }
    for at in placed {
        p.dot(at, radius, paint)?;
    }
    Ok(())
}

/// Columns, or bars that lie down.
fn bars(p: &mut Painter, chart: &Chart, plot: Area, scale: &Scale, lying: bool) -> Result<()> {
    let length = if lying { plot.w } else { plot.h };
    let slot = if lying { plot.h } else { plot.w } / chart.labels.len().max(1) as f64;
    let beside = if chart.stacked { 1 } else { chart.series.len() }.max(1) as f64;
    let gap = GAP.min(slot * 0.06);
    let thick = ((slot * 0.72 - gap * (beside - 1.0)) / beside)
        .min(THICKEST)
        .max(slot * 0.02);
    let group = thick * beside + gap * (beside - 1.0);
    for i in 0..chart.labels.len() {
        let start = slot * (i as f64 + 0.5) - group / 2.0;
        let (mut up, mut down) = (0.0, 0.0);
        let last = |positive: bool| {
            chart.series.iter().rposition(|s| {
                let v = s.values.get(i).copied().flatten().unwrap_or(0.0);
                v != 0.0 && (v > 0.0) == positive
            })
        };
        let ends = [last(false), last(true)];
        for (k, series) in chart.series.iter().enumerate() {
            let Some(value) = series.values.get(i).copied().flatten() else {
                continue;
            };
            let paint = colour(chart, k);
            let positive = value >= 0.0;
            let (from, offset) = if chart.stacked {
                let sum = if positive { &mut up } else { &mut down };
                let from = *sum;
                *sum += value;
                (from, 0.0)
            } else {
                (0.0, k as f64 * (thick + gap))
            };
            // Beyond a limit that was set, the bar goes as far as it can be
            // seen, and no further than numbers in a PDF can hold.
            let at = |v: f64| scale.at(v).clamp(-1.0, 2.0) * length;
            let (a, b) = (at(from), at(from + value));
            let (mut low, high) = (a.min(b), a.max(b));
            let mut far = high;
            let outer = !chart.stacked || ends[usize::from(positive)] == Some(k);
            // A thin gap between the parts of a stack.
            if !outer && high - low > 3.0 * GAP {
                if positive {
                    far -= GAP / 1.5;
                } else {
                    low += GAP / 1.5;
                }
            }
            let long = far - low;
            let r = if outer { (thick * 0.2).min(2.5) } else { 0.0 };
            let (near_r, far_r) = if positive { (0.0, r) } else { (r, 0.0) };
            let (at, bar, radius) = if lying {
                let radius = Corners {
                    top_left: near_r,
                    bottom_left: near_r,
                    top_right: far_r,
                    bottom_right: far_r,
                };
                let at = Point::new(plot.x + low, plot.y + start + offset);
                (at, Size::new(long, thick), radius)
            } else {
                let radius = Corners {
                    top_left: far_r,
                    top_right: far_r,
                    bottom_left: near_r,
                    bottom_right: near_r,
                };
                let at = Point::new(plot.x + start + offset, plot.y + plot.h - far);
                (at, Size::new(thick, long), radius)
            };
            if long > 0.0 {
                p.fill(at, rounded_rect_path(bar, radius), paint.clone())?;
            }
            if !p.show_values {
                continue;
            }
            let mut label = p.value(value)?;
            let Size { w, h } = label.size;
            let pad = p.style.size * 0.3;
            let middle = Point::new(at.x + (bar.w - w) / 2.0, at.y + (bar.h - h) / 2.0);
            if chart.stacked {
                // Inside, and only where it fits.
                if w + 2.0 * pad > bar.w || h + 2.0 * pad > bar.h {
                    continue;
                }
                let style = p.style.with(|s| s.color = ink_on(&paint).into());
                let text = written(&p.locale, &p.format, value, None);
                label = p.text(&text, &style)?;
                p.out.push_frame(middle, label);
            } else {
                // At the tip, if the neighbour leaves room.
                let room = if beside > 1.0 { thick + gap } else { slot };
                if (lying && h > room + 2.0) || (!lying && w > room + 1.0) {
                    continue;
                }
                let place = match (lying, positive) {
                    (false, true) => Point::new(middle.x, at.y - h - pad),
                    (false, false) => Point::new(middle.x, at.y + bar.h + pad),
                    (true, true) => Point::new(at.x + bar.w + pad, middle.y),
                    (true, false) => Point::new(at.x - w - pad, middle.y),
                };
                p.out.push_frame(place, label);
            }
        }
    }
    Ok(())
}

/// Lines, and areas under them.
fn lines(p: &mut Painter, chart: &Chart, plot: Area, scale: &Scale) -> Result<()> {
    let slot = plot.w / chart.labels.len().max(1) as f64;
    let y_of = |v: f64| plot.y + plot.h * (1.0 - scale.at(v).clamp(-50.0, 50.0));
    let x_of = |i: usize| plot.x + slot * (i as f64 + 0.5);
    let area = chart.kind == ChartKind::Area;
    let floor = if scale.min > 0.0 {
        scale.min
    } else {
        scale.max.min(0.0)
    };
    let mut below = vec![0.0; chart.labels.len()];
    let mut strokes = Vec::new();
    for (k, series) in chart.series.iter().enumerate() {
        let paint = colour(chart, k);
        // A missing value leaves a hole in a line; in a stack it is nothing.
        let mut runs: Vec<Vec<(usize, f64, f64)>> = vec![Vec::new()];
        for (i, below) in below.iter_mut().enumerate() {
            let value = series.values.get(i).copied().flatten();
            let value = if chart.stacked {
                Some(value.unwrap_or(0.0))
            } else {
                value
            };
            match (value, runs.last_mut()) {
                (Some(v), Some(run)) if chart.stacked => {
                    run.push((i, *below + v, *below));
                    *below += v;
                }
                (Some(v), Some(run)) => run.push((i, v, floor)),
                _ => runs.push(Vec::new()),
            }
        }
        for run in runs.into_iter().filter(|r| !r.is_empty()) {
            let outline = |points: &mut dyn Iterator<Item = Point>| -> Vec<PathItem> {
                points
                    .enumerate()
                    .map(|(n, q)| {
                        if n == 0 {
                            PathItem::Move(q)
                        } else {
                            PathItem::Line(q)
                        }
                    })
                    .collect()
            };
            let upper = |&(i, v, _): &(usize, f64, f64)| Point::new(x_of(i), y_of(v));
            if area {
                let lower = |&(i, _, b): &(usize, f64, f64)| Point::new(x_of(i), y_of(b));
                let mut path =
                    outline(&mut run.iter().map(upper).chain(run.iter().rev().map(lower)));
                path.push(PathItem::Close);
                let through = chart.series.len() > 1 && !chart.stacked;
                p.fill(Point::ZERO, path, wash(&paint, through))?;
            }
            strokes.push((paint.clone(), outline(&mut run.iter().map(upper)), run));
        }
    }
    // All lines lie over all areas, and all dots over all lines.
    for (paint, path, _) in &strokes {
        if path.len() > 1 {
            p.shape(
                Point::ZERO,
                Shape {
                    path: path.clone(),
                    fill: None,
                    even_odd: false,
                    stroke: Some(Box::new(Stroke {
                        paint: paint.clone(),
                        thickness: 1.6,
                        cap: LineCap::Round,
                        join: LineJoin::Round,
                        ..Stroke::default()
                    })),
                },
            )?;
        }
    }
    let spaced = slot >= 12.0;
    let mut taken: Vec<(Point, Size)> = Vec::new();
    for (paint, _, run) in &strokes {
        for (n, (i, v, b)) in run.iter().enumerate() {
            let at = Point::new(x_of(*i), y_of(*v));
            if spaced || run.len() == 1 {
                p.dot(at, 2.4, paint)?;
            }
            if p.show_values {
                let label = p.value(if chart.stacked { v - b } else { *v })?;
                let size = label.size;
                let near: Vec<Point> = [n.checked_sub(1), Some(n + 1)]
                    .into_iter()
                    .filter_map(|n| run.get(n?))
                    .map(|(i, v, _)| Point::new(x_of(*i), y_of(*v)))
                    .collect();
                // Above the dot, or below where the line would cross that.
                let x = at.x - size.w / 2.0;
                let crossed = |y: Abs| {
                    near.iter()
                        .any(|q| crosses(at, *q, Point::new(x, y), label.size))
                };
                let (above, below) = (at.y - size.h - 5.0, at.y + 5.0);
                let low = below + size.h < plot.y + plot.h && crossed(above) && !crossed(below);
                let place = Point::new(x, if low { below } else { above });
                // Numbers that would lie on others are left out.
                let free = taken.iter().all(|(q, s)| {
                    place.x >= q.x + s.w + 2.0
                        || q.x >= place.x + size.w + 2.0
                        || place.y >= q.y + s.h + 1.0
                        || q.y >= place.y + size.h + 1.0
                });
                if free && taken.len() < 400 {
                    taken.push((place, size));
                    p.out.push_frame(place, label);
                }
            }
        }
    }
    Ok(())
}

/// Whether a straight line runs through a box.
fn crosses(a: Point, b: Point, corner: Point, size: Size) -> bool {
    let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
    let (from, to) = (a.x.max(corner.x), b.x.min(corner.x + size.w));
    if from > to {
        return false;
    }
    let y = |x: Abs| {
        if b.x - a.x > 1e-9 {
            a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x)
        } else {
            a.y
        }
    };
    let (p, q) = (y(from), y(to));
    p.min(q) < corner.y + size.h && p.max(q) > corner.y
}

/// A pie, or a ring.
fn slices(p: &mut Painter, chart: &Chart, area: Area) -> Result<()> {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let values: Vec<f64> = chart
        .series
        .first()
        .map(|s| s.values.iter().map(|v| v.unwrap_or(0.0)).collect())
        .unwrap_or_default();
    let total: f64 = values.iter().sum();
    let r = area.w.min(area.h) / 2.0;
    let hole = if chart.kind == ChartKind::Donut {
        r * 0.6
    } else {
        0.0
    };
    let centre = Point::new(area.x + area.w / 2.0, area.y + area.h / 2.0);
    let on =
        |r: Abs, angle: f64| Point::new(centre.x + r * angle.sin(), centre.y - r * angle.cos());
    // An arc in pieces of at most a quarter turn.
    let arc = |r: Abs, from: f64, to: f64, path: &mut Vec<PathItem>| {
        let pieces = ((to - from).abs() / FRAC_PI_2).ceil().max(1.0);
        let step = (to - from) / pieces;
        let reach = 4.0 / 3.0 * (step / 4.0).tan() * r;
        for n in 0..pieces as u32 {
            let (a, b) = (from + f64::from(n) * step, from + f64::from(n + 1) * step);
            let (start, end) = (on(r, a), on(r, b));
            path.push(PathItem::Cubic(
                Point::new(start.x + reach * a.cos(), start.y + reach * a.sin()),
                Point::new(end.x - reach * b.cos(), end.y - reach * b.sin()),
                end,
            ));
        }
    };
    let alone = values.iter().filter(|v| **v > 0.0).count() == 1;
    let mut angle = 0.0;
    for (i, value) in values.iter().enumerate() {
        let turn = value / total * TAU;
        if turn <= 0.0 {
            continue;
        }
        let (from, to) = (angle, angle + turn);
        angle = to;
        let mut path = vec![PathItem::Move(on(r, from))];
        arc(r, from, to, &mut path);
        if hole > 0.0 {
            // A full ring is two circles.
            path.push(if alone {
                PathItem::Close
            } else {
                PathItem::Line(on(hole, to))
            });
            if alone {
                path.push(PathItem::Move(on(hole, to)));
            }
            arc(hole, to, from, &mut path);
        } else if !alone {
            path.push(PathItem::Line(centre));
        }
        path.push(PathItem::Close);
        p.shape(
            Point::ZERO,
            Shape {
                path,
                fill: Some(colour(chart, i)),
                even_odd: false,
                stroke: (!alone)
                    .then(|| Stroke {
                        paint: Color::WHITE.into(),
                        thickness: 1.0,
                        join: LineJoin::Round,
                        ..Stroke::default()
                    })
                    .map(Box::new),
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChartAxis;

    #[test]
    fn scales_have_round_steps() {
        let ticks = |low, high, zero: bool, count| {
            let s = Scale::new(
                &ChartAxis::default(),
                (low, high),
                zero.then_some(true),
                count,
            );
            assert!(s.min <= low && s.max >= high && s.ticks.len() >= 2);
            let texts: Vec<String> = s
                .ticks
                .iter()
                .map(|t| {
                    written(
                        &Locale::of("en", None),
                        &ValueFormat::Auto,
                        *t,
                        Some(s.step),
                    )
                })
                .collect();
            texts.join(" ")
        };
        assert_eq!(ticks(3.0, 97.0, true, 5.0), "0 20 40 60 80 100");
        assert_eq!(ticks(0.1, 0.3, true, 3.0), "0 0.1 0.2 0.3");
        assert_eq!(ticks(101.0, 104.0, false, 4.0), "101 102 103 104");
        assert_eq!(ticks(-5.0, 12.0, true, 4.0), "−5 0 5 10 15");
        assert_eq!(ticks(0.0, 0.0, true, 2.0), "0 0.5 1");
        for power in -9..15 {
            let high = 3.7 * 10f64.powi(power);
            ticks(0.0, high, true, 5.0);
            ticks(-high, high, false, 5.0);
            ticks(high, high, false, 5.0);
        }
    }
}
