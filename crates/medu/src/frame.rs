//! Frames: the finished layout, independent of any output format.

use std::sync::Arc;

use crate::border::Border;
use crate::font::Font;
use crate::geom::{Abs, Corners, Point, Sides, Size, Sizing, Stroke, Transform, VAlign};
use crate::paint::Paint;

/// A positioned glyph of a text run.
#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    /// The glyph in the font.
    pub id: u16,
    /// How far the pen moves, in points.
    pub x_advance: Abs,
    /// Horizontal shift of the glyph, in points.
    pub x_offset: Abs,
    /// Upward shift of the glyph, in points.
    pub y_offset: Abs,
    /// The bytes of the run's text this glyph stands for.
    pub range: std::ops::Range<u32>,
}

/// A run of text in one font, size and colour.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    /// The font.
    pub font: Font,
    /// The font size.
    pub size: Abs,
    /// The fill.
    pub fill: Paint,
    /// An outline around the glyphs.
    pub stroke: Option<Box<Stroke>>,
    /// The language, for tagged output.
    pub lang: Arc<str>,
    /// The text the glyphs stand for.
    pub text: String,
    /// The glyphs in visual order.
    pub glyphs: Vec<Glyph>,
    /// The number of the link the text is part of.
    pub link: Option<u64>,
}

impl TextRun {
    /// The width of the run.
    pub fn width(&self) -> Abs {
        self.glyphs.iter().map(|g| g.x_advance).sum()
    }
}

/// One segment of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathItem {
    /// Start a new outline.
    Move(Point),
    /// A straight line.
    Line(Point),
    /// A cubic curve with two control points.
    Cubic(Point, Point, Point),
    /// Close the outline.
    Close,
}

/// Where an outline crosses the horizontal line at `y`, from left to right
/// within each piece.
pub fn crossings(path: &[PathItem], y: f64) -> impl Iterator<Item = f64> {
    let mut out = Vec::new();
    let (mut at, mut first) = (Point::ZERO, Point::ZERO);
    let straight = |a: Point, b: Point, out: &mut Vec<f64>| {
        if (a.y <= y) != (b.y <= y) {
            out.push(a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y));
        }
    };
    for item in path {
        match *item {
            PathItem::Move(p) => (at, first) = (p, p),
            PathItem::Line(p) => {
                straight(at, p, &mut out);
                at = p;
            }
            PathItem::Cubic(b, c, d) => {
                let low = at.y.min(b.y).min(c.y).min(d.y);
                let high = at.y.max(b.y).max(c.y).max(d.y);
                if low <= y && y <= high {
                    // Sixteen straight pieces are finer than the gaps.
                    let mut from = at;
                    for i in 1..=16 {
                        let t = f64::from(i) / 16.0;
                        let u = 1.0 - t;
                        let mix = |p: f64, q: f64, r: f64, s: f64| {
                            u * u * u * p
                                + 3.0 * u * u * t * q
                                + 3.0 * u * t * t * r
                                + t * t * t * s
                        };
                        let to = Point::new(mix(at.x, b.x, c.x, d.x), mix(at.y, b.y, c.y, d.y));
                        straight(from, to, &mut out);
                        from = to;
                    }
                }
                at = d;
            }
            PathItem::Close => {
                straight(at, first, &mut out);
                at = first;
            }
        }
    }
    out.into_iter()
}

/// A geometric shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// The outline.
    pub path: Vec<PathItem>,
    /// The fill.
    pub fill: Option<Paint>,
    /// Whether the fill follows the even-odd rule.
    pub even_odd: bool,
    /// The stroke.
    pub stroke: Option<Box<Stroke>>,
}

impl Shape {
    /// A filled rectangle.
    pub fn rect(size: Size, fill: Paint) -> Self {
        Self {
            path: rect_path(size),
            fill: Some(fill),
            even_odd: false,
            stroke: None,
        }
    }

    /// A stroked line from the origin to `to`.
    pub fn line(to: Point, stroke: Stroke) -> Self {
        Self {
            path: vec![PathItem::Move(Point::ZERO), PathItem::Line(to)],
            fill: None,
            even_odd: false,
            stroke: Some(Box::new(stroke)),
        }
    }
}

/// The outline of a rectangle at the origin.
pub fn rect_path(size: Size) -> Vec<PathItem> {
    vec![
        PathItem::Move(Point::ZERO),
        PathItem::Line(Point::new(size.w, 0.0)),
        PathItem::Line(Point::new(size.w, size.h)),
        PathItem::Line(Point::new(0.0, size.h)),
        PathItem::Close,
    ]
}

/// The outline of a rectangle with rounded corners at the origin.
pub fn rounded_rect_path(size: Size, radius: Corners<Abs>) -> Vec<PathItem> {
    let max = size.w.min(size.h) / 2.0;
    let r = radius.map(|r| r.clamp(0.0, max.max(0.0)));
    if r.top_left == 0.0 && r.top_right == 0.0 && r.bottom_right == 0.0 && r.bottom_left == 0.0 {
        return rect_path(size);
    }
    // The distance of the control points that makes a cubic curve closest to
    // a quarter circle.
    const K: f64 = 0.552_284_749_830_793_6;
    let (w, h) = (size.w, size.h);
    let mut p = vec![PathItem::Move(Point::new(r.top_left, 0.0))];
    p.push(PathItem::Line(Point::new(w - r.top_right, 0.0)));
    if r.top_right > 0.0 {
        let c = r.top_right;
        p.push(PathItem::Cubic(
            Point::new(w - c + c * K, 0.0),
            Point::new(w, c - c * K),
            Point::new(w, c),
        ));
    }
    p.push(PathItem::Line(Point::new(w, h - r.bottom_right)));
    if r.bottom_right > 0.0 {
        let c = r.bottom_right;
        p.push(PathItem::Cubic(
            Point::new(w, h - c + c * K),
            Point::new(w - c + c * K, h),
            Point::new(w - c, h),
        ));
    }
    p.push(PathItem::Line(Point::new(r.bottom_left, h)));
    if r.bottom_left > 0.0 {
        let c = r.bottom_left;
        p.push(PathItem::Cubic(
            Point::new(c - c * K, h),
            Point::new(0.0, h - c + c * K),
            Point::new(0.0, h - c),
        ));
    }
    p.push(PathItem::Line(Point::new(0.0, r.top_left)));
    if r.top_left > 0.0 {
        let c = r.top_left;
        p.push(PathItem::Cubic(
            Point::new(0.0, c - c * K),
            Point::new(c - c * K, 0.0),
            Point::new(c, 0.0),
        ));
    }
    p.push(PathItem::Close);
    p
}

/// The outline of an ellipse filling the given size.
pub fn ellipse_path(size: Size) -> Vec<PathItem> {
    const K: f64 = 0.552_284_749_830_793_6;
    let (rx, ry) = (size.w / 2.0, size.h / 2.0);
    let (cx, cy) = (rx, ry);
    let (ox, oy) = (rx * K, ry * K);
    vec![
        PathItem::Move(Point::new(cx - rx, cy)),
        PathItem::Cubic(
            Point::new(cx - rx, cy - oy),
            Point::new(cx - ox, cy - ry),
            Point::new(cx, cy - ry),
        ),
        PathItem::Cubic(
            Point::new(cx + ox, cy - ry),
            Point::new(cx + rx, cy - oy),
            Point::new(cx + rx, cy),
        ),
        PathItem::Cubic(
            Point::new(cx + rx, cy + oy),
            Point::new(cx + ox, cy + ry),
            Point::new(cx, cy + ry),
        ),
        PathItem::Cubic(
            Point::new(cx - ox, cy + ry),
            Point::new(cx - rx, cy + oy),
            Point::new(cx - rx, cy),
        ),
        PathItem::Close,
    ]
}

/// Where a link leads.
#[derive(Debug, Clone, PartialEq)]
pub enum Destination {
    /// A web address.
    Url(Arc<str>),
    /// A labelled place in the document.
    Label(Arc<str>),
}

/// Something in a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Text.
    Text(TextRun),
    /// A shape.
    Shape(Shape),
    /// A nested frame, optionally transformed and clipped.
    Group(Group),
    /// A picture drawn into an area of this size.
    Image(ImageItem),
    /// An area that links somewhere, and the number of the link: a link
    /// over several lines has several areas.
    Link(Destination, Size, u64),
    /// A place that can be linked to and that knows its position.
    Anchor(Arc<str>),
    /// The place a footnote is called from; its text goes to the foot of
    /// the same page.
    Note(u32),
    /// A field to be filled in.
    Field(Arc<crate::field::Placed>),
    /// A line of text that gets a number at the margin, at its baseline.
    Line(Arc<crate::model::LineNumbers>, Abs),
    /// A piece of a paragraph as it was written, for output that breaks the
    /// lines itself. It stands on the baseline and is only there if the
    /// document was laid out for that.
    Words(Arc<Words>),
}

/// A piece of a paragraph. All pieces after each other are its whole text,
/// also what is not seen at the ends of lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    /// The text.
    pub text: String,
    /// What it looks like.
    pub look: Look,
    /// Whether the paragraph ends with it.
    pub ends: bool,
    /// Whether it is the number of a page, or how many there are.
    pub counts: bool,
}

/// What text looks like, in words that do not depend on a font file.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// Font families in order of preference.
    pub fonts: Arc<[String]>,
    /// The font size in points.
    pub size: Abs,
    /// The weight, from 100 to 900.
    pub weight: u16,
    /// Italic.
    pub italic: bool,
    /// The colour.
    pub color: crate::geom::Color,
    /// The language.
    pub lang: Arc<str>,
    /// Where it leads, and the number of the link.
    pub link: Option<(Destination, u64)>,
    /// Lines under, through and over the text.
    pub lines: [bool; 3],
    /// The colour behind it.
    pub ground: Option<crate::geom::Color>,
    /// Small capitals.
    pub smallcaps: bool,
    /// How far it is raised, or lowered if negative.
    pub up: Abs,
    /// Whether the paragraph runs from right to left.
    pub rtl: bool,
    /// Where the lines of the paragraph stand.
    pub align: crate::geom::HAlign,
}

/// A placed picture.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    /// The picture.
    pub picture: Arc<crate::image::Picture>,
    /// The size it is drawn at.
    pub size: Size,
    /// Whether it is smoothed when enlarged.
    pub smooth: bool,
    /// A description for those who cannot see it.
    pub alt: Option<String>,
}

/// A nested frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The content.
    pub frame: Frame,
    /// A transformation applied to the content.
    pub transform: Transform,
    /// An outline the content is cut off at.
    pub clip: Option<Vec<PathItem>>,
    /// The elements of the document the content belongs to, outermost first.
    pub tags: Vec<Tag>,
    /// How the content as a whole is laid over what is below. It is found
    /// only within drawings that were read from a file.
    pub effect: Option<Box<Effect>>,
}

/// How content is laid over what is below it, as one.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// How much is seen of it, from 0 to 1.
    pub opacity: f64,
    /// Whether colours within it are mixed only with each other.
    pub isolated: bool,
    /// How its colours are mixed with those below.
    pub mix: Mix,
    /// What lets parts of it through.
    pub mask: Option<Mask>,
    /// Whether the outline it is cut off at follows the even-odd rule.
    pub even_odd: bool,
}

impl Default for Effect {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            isolated: false,
            mix: Mix::Normal,
            mask: None,
            even_odd: false,
        }
    }
}

impl Effect {
    /// Whether the content has to be drawn on its own first.
    pub fn is_layer(&self) -> bool {
        self.opacity < 1.0 || self.isolated || self.mix != Mix::Normal || self.mask.is_some()
    }
}

/// Content that says how much of other content is seen at each place.
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    /// The content, in the coordinates of what is masked.
    pub frame: Arc<Frame>,
    /// Whether only its opacity counts, not how bright it is.
    pub alpha: bool,
}

/// How colours are mixed with those below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Mix {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Mix {
    /// All of them, with their names in CSS.
    pub const ALL: [(Self, &str); 16] = [
        (Self::Normal, "normal"),
        (Self::Multiply, "multiply"),
        (Self::Screen, "screen"),
        (Self::Overlay, "overlay"),
        (Self::Darken, "darken"),
        (Self::Lighten, "lighten"),
        (Self::ColorDodge, "color-dodge"),
        (Self::ColorBurn, "color-burn"),
        (Self::HardLight, "hard-light"),
        (Self::SoftLight, "soft-light"),
        (Self::Difference, "difference"),
        (Self::Exclusion, "exclusion"),
        (Self::Hue, "hue"),
        (Self::Saturation, "saturation"),
        (Self::Color, "color"),
        (Self::Luminosity, "luminosity"),
    ];
}

/// What a part of a page is for those who do not see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// The number of the element. Parts with the same number within the same
    /// element are one, even when they stand on different pages.
    pub id: u64,
    /// What it is.
    pub role: Role,
}

/// The kinds of elements a reader is told about.
#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    /// Things that belong together.
    Part,
    /// A paragraph.
    Paragraph,
    /// The title of the document.
    Title,
    /// Program code.
    Code,
    /// A heading with its level and text.
    Heading(u8, Arc<str>),
    /// A list.
    List {
        /// Whether its items are numbered.
        numbered: bool,
        /// Whether it runs from right to left.
        rtl: bool,
    },
    /// An item of a list.
    Item,
    /// The number or bullet of an item.
    Label,
    /// The content of an item.
    Body,
    /// A table.
    Table {
        /// Whether its first column is the rightmost one.
        rtl: bool,
    },
    /// The header rows of a table.
    Head,
    /// The rows of a table.
    Rows,
    /// The footer rows of a table.
    Foot,
    /// A row of a table.
    Row,
    /// A cell of a table.
    Cell {
        /// What it is a heading of.
        heads: crate::model::Heads,
        /// The columns it covers.
        columns: u32,
        /// The rows it covers.
        rows: u32,
        /// The colour behind it.
        ground: Option<crate::geom::Color>,
    },
    /// Content on a ground or within a border. It is only there if the
    /// document was laid out for output that draws them itself.
    Panel(Arc<Panel>),
    /// Content that stands beside other content. Like a panel, it is only
    /// there for output that arranges things itself.
    Area(Arc<Area>),
    /// A shape that says nothing, for the same kind of output.
    Ornament {
        /// Whether it is as wide as the text.
        wide: bool,
    },
    /// A picture or drawing, and what it shows in words.
    Figure(Option<Arc<str>>),
    /// A formula, in plain characters or words.
    Formula(Arc<str>),
    /// The caption of a figure or table.
    Caption,
    /// A quotation.
    Quote,
    /// A table of contents.
    Contents,
    /// An entry of a table of contents with its level, from 1.
    Entry(u8),
    /// A footnote.
    Note,
    /// A link.
    Link,
    /// A field to be filled in.
    Field,
    /// Nothing that is part of the text.
    Artifact(ArtifactKind),
}

/// How content stands beside other content.
#[derive(Debug, Clone, PartialEq)]
pub enum Area {
    /// Text that runs through columns.
    Columns {
        /// How many there are.
        count: usize,
        /// The width of one.
        width: Abs,
        /// The space between two.
        gap: Abs,
        /// Whether they go on over a page.
        long: bool,
    },
    /// What follows begins in the next column.
    Break,
    /// A grid for layout, which holds slots.
    Grid {
        /// The widths of its columns.
        tracks: Vec<Sizing>,
        /// The space between columns and between rows.
        gaps: (Abs, Abs),
        /// The size of the text, which `em` refers to.
        em: Abs,
        /// The width, if it was given.
        width: Option<Abs>,
        /// Whether its first column is the rightmost one.
        rtl: bool,
    },
    /// Things in a row, which holds slots.
    Row {
        /// The space between them.
        gap: Abs,
        /// Whether they spread over the width.
        spread: bool,
        /// Whether the first is at the end of the line.
        turned: bool,
        /// Where they stand across the row.
        align: VAlign,
    },
    /// A place in a grid or a row.
    Slot {
        /// The column and the row, both from 0, and how many of them it
        /// covers; none in a row.
        place: Option<[usize; 4]>,
        /// Where its content stands.
        align: VAlign,
        /// The space within it.
        inset: Sides<Abs>,
        /// What is behind and around it.
        panel: Option<Arc<Panel>>,
    },
}

/// The ground and the border of some content.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    /// The colour behind it.
    pub ground: Option<crate::geom::Color>,
    /// The lines around it.
    pub border: Sides<Option<(Abs, crate::geom::Color)>>,
    /// How round the corners are.
    pub radius: Corners<Abs>,
    /// The space within it.
    pub inset: Sides<Abs>,
    /// The size, where it does not follow from the content.
    pub size: (Option<Abs>, Option<Abs>),
}

impl Panel {
    /// The panel these words describe, or `None` if nothing of it is seen.
    pub fn new(
        fill: Option<&Paint>,
        stroke: &Sides<Option<Stroke>>,
        radius: Corners<Abs>,
        inset: Sides<Abs>,
        size: (Option<Abs>, Option<Abs>),
    ) -> Option<Self> {
        let line = |s: &Option<Stroke>| s.as_ref().map(|s| (s.thickness, s.paint.color()));
        let border = Sides {
            left: line(&stroke.left),
            top: line(&stroke.top),
            right: line(&stroke.right),
            bottom: line(&stroke.bottom),
        };
        let ground = fill.map(Paint::color);
        let is_seen = ground.is_some() || border != Sides::splat(None);
        is_seen.then_some(Self {
            ground,
            border,
            radius,
            inset,
            size,
        })
    }
}

/// The kinds of things on a page that are not part of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    /// The header of a page.
    Header,
    /// The footer of a page.
    Footer,
    /// Anything else that comes from the division into pages.
    Page,
    /// Lines, areas and the like.
    Decoration,
}

impl Item {
    /// A picture as it is to be seen: the pixels of some photos lie on their
    /// side or are mirrored, and the file says so. The size is the one seen.
    pub fn picture(mut item: ImageItem) -> Self {
        let turn = item.picture.turn;
        let Size { w, h } = item.size;
        // How the pixels run to the right, how they run down, and from where.
        let (right, down, from) = match turn {
            2 => ((-1.0, 0.0), (0.0, 1.0), (w, 0.0)),
            3 => ((-1.0, 0.0), (0.0, -1.0), (w, h)),
            4 => ((1.0, 0.0), (0.0, -1.0), (0.0, h)),
            5 => ((0.0, 1.0), (1.0, 0.0), (0.0, 0.0)),
            6 => ((0.0, 1.0), (-1.0, 0.0), (w, 0.0)),
            7 => ((0.0, -1.0), (-1.0, 0.0), (w, h)),
            8 => ((0.0, -1.0), (1.0, 0.0), (0.0, h)),
            _ => return Self::Image(item),
        };
        if turn >= 5 {
            item.size = Size::new(h, w);
        }
        let mut frame = Frame::new(item.size);
        frame.push(Point::ZERO, Self::Image(item));
        Self::Group(Group {
            frame,
            transform: Transform {
                sx: right.0,
                ky: right.1,
                kx: down.0,
                sy: down.1,
                tx: from.0,
                ty: from.1,
            },
            clip: None,
            tags: Vec::new(),
            effect: None,
        })
    }
}

/// A rectangular area with positioned items.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    /// The size.
    pub size: Size,
    /// The distance of the baseline from the top, if it is not the bottom.
    pub baseline: Option<Abs>,
    /// The items with the position of their top-left corner (for text: of
    /// the start of the baseline).
    pub items: Vec<(Point, Item)>,
}

impl Frame {
    /// An empty frame.
    pub fn new(size: Size) -> Self {
        Self {
            size,
            baseline: None,
            items: Vec::new(),
        }
    }

    /// The distance of the baseline from the top.
    pub fn baseline(&self) -> Abs {
        self.baseline.unwrap_or(self.size.h)
    }

    /// About how many bytes it takes.
    pub fn weight(&self) -> usize {
        let inner = |item: &Item| match item {
            Item::Text(run) => std::mem::size_of_val(run.glyphs.as_slice()) + run.text.len(),
            Item::Shape(shape) => std::mem::size_of_val(shape.path.as_slice()),
            Item::Group(group) => {
                let clip = group.clip.as_deref().map_or(0, std::mem::size_of_val);
                clip + group.frame.weight()
            }
            _ => 0,
        };
        std::mem::size_of_val(self.items.as_slice())
            + self
                .items
                .iter()
                .map(|(_, item)| inner(item))
                .sum::<usize>()
    }

    /// Whether the frame has no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Adds an item on top.
    pub fn push(&mut self, pos: Point, mut item: Item) {
        if let Item::Text(run) = &mut item {
            run.glyphs.shrink_to_fit();
            run.text.shrink_to_fit();
        }
        if self.items.is_empty() {
            // Most frames hold a single item and are kept for long.
            self.items.reserve_exact(1);
        }
        self.items.push((pos, item));
    }

    /// Adds an item below everything else.
    pub fn prepend(&mut self, pos: Point, item: Item) {
        self.items.insert(0, (pos, item));
    }

    /// Adds a frame as a group. Empty frames are dropped.
    pub fn push_frame(&mut self, pos: Point, frame: Frame) {
        if frame.items.is_empty() {
            return;
        }
        self.push(
            pos,
            Item::Group(Group {
                frame,
                transform: Transform::IDENTITY,
                clip: None,
                tags: Vec::new(),
                effect: None,
            }),
        );
    }

    /// Takes out everything that is drawn, and the calls of footnotes. Places
    /// that can be linked to stay.
    pub fn hide(&mut self) {
        self.items.retain_mut(|(_, item)| match item {
            Item::Group(group) => {
                group.frame.hide();
                group.clip = None;
                !group.frame.items.is_empty()
            }
            Item::Anchor(_) => true,
            _ => false,
        });
    }

    /// Calls `f` for everything the content is painted with.
    pub fn paints(&mut self, f: &mut dyn FnMut(&mut Paint)) {
        for (_, item) in &mut self.items {
            match item {
                Item::Text(run) => {
                    f(&mut run.fill);
                    if let Some(s) = &mut run.stroke {
                        f(&mut s.paint);
                    }
                }
                Item::Shape(shape) => {
                    if let Some(fill) = &mut shape.fill {
                        f(fill);
                    }
                    if let Some(s) = &mut shape.stroke {
                        f(&mut s.paint);
                    }
                }
                Item::Group(g) => g.frame.paints(f),
                _ => {}
            }
        }
    }

    /// Leaves only what is drawn: no links, no places, no structure.
    pub fn strip(&mut self) {
        self.items.retain_mut(|(_, item)| match item {
            Item::Text(run) => {
                run.link = None;
                true
            }
            Item::Shape(_) | Item::Image(_) => true,
            Item::Group(g) => {
                g.tags.clear();
                g.frame.strip();
                true
            }
            _ => false,
        });
    }

    /// Says which elements of the document the content belongs to.
    pub fn tag(&mut self, tags: Vec<Tag>) {
        let cell = match tags.last().map(|t| &t.role) {
            Some(Role::Cell { .. }) => true,
            Some(Role::Area(area)) => matches!(**area, Area::Slot { panel: Some(_), .. }),
            _ => false,
        };
        if self.items.is_empty() && !cell {
            return;
        }
        let mut inner = Frame::new(self.size);
        inner.items = std::mem::take(&mut self.items);
        self.push(
            Point::ZERO,
            Item::Group(Group {
                frame: inner,
                transform: Transform::IDENTITY,
                clip: None,
                tags,
                effect: None,
            }),
        );
    }

    /// Puts all items into a group with this transformation.
    pub fn transform(&mut self, transform: Transform) {
        let mut inner = Frame::new(self.size);
        inner.items = std::mem::take(&mut self.items);
        if !inner.items.is_empty() {
            self.push(
                Point::ZERO,
                Item::Group(Group {
                    frame: inner,
                    transform,
                    clip: None,
                    tags: Vec::new(),
                    effect: None,
                }),
            );
        }
    }

    /// Moves all items.
    pub fn translate(&mut self, by: Point) {
        if by == Point::ZERO {
            return;
        }
        for (pos, _) in &mut self.items {
            *pos = *pos + by;
        }
    }

    /// Paints a background and border behind the content.
    pub fn fill_and_stroke(
        &mut self,
        fill: Option<Paint>,
        stroke: &Sides<Option<Stroke>>,
        outset: Sides<Abs>,
        radius: Corners<Abs>,
    ) {
        let size = Size::new(
            self.size.w + outset.horizontal(),
            self.size.h + outset.vertical(),
        );
        let pos = Point::new(-outset.left, -outset.top);
        let shapes = Border::new(size, stroke, radius).shapes(fill);
        let shapes = shapes.into_iter().map(|s| (pos, Item::Shape(s)));
        self.items.splice(0..0, shapes);
    }

    /// Says that the content stands on a panel. Unlike other tags, this also
    /// holds for one without content.
    pub fn tag_panel(&mut self, id: u64, panel: Option<Panel>) {
        if let Some(panel) = panel {
            self.tag(vec![Tag {
                id,
                role: Role::Panel(Arc::new(panel)),
            }]);
        }
    }

    /// Wraps the content in a group that cuts it off at the inner edge of
    /// the border.
    pub fn clip(
        &mut self,
        stroke: &Sides<Option<Stroke>>,
        outset: Sides<Abs>,
        radius: Corners<Abs>,
    ) {
        let size = Size::new(
            self.size.w + outset.horizontal(),
            self.size.h + outset.vertical(),
        );
        let at = Point::new(outset.left, outset.top);
        // The path begins at the corner of the area, so the content moves.
        let mut inner = std::mem::take(self);
        self.size = inner.size;
        self.baseline = inner.baseline.take();
        inner.translate(at);
        inner.size = size;
        self.push(
            Point::new(-at.x, -at.y),
            Item::Group(Group {
                frame: inner,
                transform: Transform::IDENTITY,
                clip: Some(Border::new(size, stroke, radius).inside()),
                tags: Vec::new(),
                effect: None,
            }),
        );
    }
}

/// A finished page.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The content; the frame's size is the page size.
    pub frame: Frame,
    /// What the paper is painted with.
    pub fill: Option<Paint>,
    /// The number the page counts as. It differs from its place in the
    /// document where counting starts anew.
    pub number: usize,
    /// How the number is written.
    pub numbering: Option<String>,
    /// The page number as shown, for page labels.
    pub label: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A large document holds hundreds of thousands of these.
    #[test]
    fn what_there_is_much_of_is_small() {
        use std::mem::size_of;
        assert!(size_of::<crate::model::Node>() <= 40);
        assert!(size_of::<crate::model::Cell>() <= 240);
        assert!(size_of::<Item>() <= 168);
        assert!(size_of::<Glyph>() <= 40);
    }
}
