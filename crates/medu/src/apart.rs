//! What stands at the edge of an element, to know whether two elements next
//! to each other need a gap that nobody asked for.
//!
//! A box around a line of text ends at the baseline: letters such as "g" reach
//! below it. Two lines without a gap therefore run into each other.

use crate::geom::{Dir, Rel, Sides, Sizing};
use crate::model::{
    CaptionPosition, Cell, CellSpec, Content, Fill, Inline, Node, RowSpec, StackItem, StrokeParts,
    StrokeSpec, Table,
};

/// What an element shows at one of its edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    /// Nothing at all.
    Nothing,
    /// Letters, right up to the edge.
    Letters,
    /// Something drawn, or a size that was given.
    Drawn,
    /// Space that was asked for.
    Space,
}

/// A side of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

impl Side {
    fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    fn of<T: Copy>(self, sides: &Sides<T>) -> T {
        match self {
            Self::Left => sides.left,
            Self::Top => sides.top,
            Self::Right => sides.right,
            Self::Bottom => sides.bottom,
        }
    }
}

/// The sides at which an item of a stack meets the next one, and that one it.
pub(crate) fn facing(dir: Dir) -> (Side, Side) {
    match dir {
        Dir::Ttb => (Side::Bottom, Side::Top),
        Dir::Btt => (Side::Top, Side::Bottom),
        Dir::Ltr => (Side::Right, Side::Left),
        Dir::Rtl => (Side::Left, Side::Right),
    }
}

/// Whether two elements that meet with these edges need a gap: letters must
/// not touch what is next to them, unless space was asked for already.
pub(crate) fn need_gap(one: Edge, other: Edge) -> bool {
    matches!(
        (one, other),
        (Edge::Letters, Edge::Letters | Edge::Drawn) | (Edge::Drawn, Edge::Letters)
    )
}

/// What several elements show together at a side they all reach.
fn all(edges: impl Iterator<Item = Edge>) -> Edge {
    let mut found = Edge::Nothing;
    for edge in edges {
        match edge {
            Edge::Letters => return edge,
            Edge::Nothing => {}
            Edge::Drawn => found = edge,
            Edge::Space if found == Edge::Nothing => found = edge,
            Edge::Space => {}
        }
    }
    found
}

/// What the first of several elements shows that shows anything.
fn first(mut edges: impl Iterator<Item = Edge>) -> Edge {
    edges
        .find(|edge| *edge != Edge::Nothing)
        .unwrap_or(Edge::Nothing)
}

/// What elements one below the other show at a side.
pub(crate) fn of_content(content: &Content, side: Side) -> Edge {
    let edges = content.0.iter().map(|node| of_node(node, side));
    match side {
        Side::Top => first(edges),
        Side::Bottom => first(edges.rev()),
        Side::Left | Side::Right => all(edges),
    }
}

/// What one element shows at a side.
fn of_node(node: &Node, side: Side) -> Edge {
    // What stands in one line reaches all its sides.
    let of_text = |text: &Inline| all(text.0.iter().map(|node| of_node(node, side)));
    let of_box = |content: &Content,
                  [width, height]: [&Sizing; 2],
                  paint: &Fill,
                  stroke: &Sides<StrokeSpec>,
                  inset: &Sides<Rel>| {
        let is_drawn = is_filled(paint) || has_line(stroke);
        // A width or height that was given holds more than the letters.
        let size = if side.is_horizontal() { width } else { height };
        if !side.of(inset).is_zero() {
            return if is_drawn { Edge::Drawn } else { Edge::Space };
        }
        if *size != Sizing::Auto {
            return Edge::Drawn;
        }
        match of_content(content, side) {
            Edge::Letters => Edge::Letters,
            _ if is_drawn => Edge::Drawn,
            edge => edge,
        }
    };
    match node {
        n if crate::layout::flow::invisible(n) => Edge::Nothing,
        // Data that is missing leaves an empty text. One gap is enough there.
        Node::Text(text) if text.chars().all(|c| c.is_ascii_whitespace()) => Edge::Nothing,
        Node::Par(p) => of_text(&p.text),
        Node::Link(l) => of_text(&l.text),
        Node::Span(s) => of_text(&s.text),
        Node::InlineBox(b) => of_box(
            &b.content,
            [&b.width, &b.height],
            &b.fill,
            &b.stroke,
            &b.inset,
        ),
        Node::Figure(f) => {
            let is_top = f.caption_position == Some(CaptionPosition::Top);
            let shows_caption = match side {
                Side::Top => is_top,
                Side::Bottom => !is_top,
                Side::Left | Side::Right => true,
            };
            if f.caption.is_some() && shows_caption {
                Edge::Letters
            } else {
                of_content(&f.content, side)
            }
        }
        Node::Place(_) | Node::Pagebreak(_) | Node::Colbreak(_) | Node::Flush(_) => Edge::Nothing,
        Node::Space(_) => Edge::Space,
        Node::Rect(_)
        | Node::Ellipse(_)
        | Node::Polygon(_)
        | Node::Curve(_)
        | Node::Line(_)
        | Node::Image(_)
        | Node::Barcode(..)
        | Node::Chart(_)
        | Node::Diagram(..) => Edge::Drawn,
        Node::Block(b) => of_box(
            &b.content,
            [&b.width, &b.height],
            &b.fill,
            &b.stroke,
            &b.inset,
        ),
        Node::Pad(p) if !side.of(&p.padding).is_zero() => Edge::Space,
        Node::Pad(p) => of_content(&p.content, side),
        Node::Columns(c) => all(c.content.0.iter().map(|node| of_node(node, side))),
        Node::Move(m) => of_content(&m.content, side),
        Node::Rotate(r) => of_content(&r.content, side),
        Node::Scale(s) => of_content(&s.content, side),
        Node::Skew(s) => of_content(&s.content, side),
        Node::Fit(f) => of_content(&f.content, side),
        Node::Hide(h) => of_content(&h.content, side),
        Node::Choose(c) => all(c.options.iter().map(|content| of_content(content, side))),
        Node::Stack(s) => {
            let edges = s.items.iter().map(|item| match item {
                StackItem::Content(content) => of_content(content, side),
                StackItem::Space(_) => Edge::Space,
            });
            let (end, start) = facing(s.dir);
            if side == start {
                first(edges)
            } else if side == end {
                first(edges.rev())
            } else {
                all(edges)
            }
        }
        Node::Table(t) if !t.grid => Edge::Drawn,
        Node::Table(t) => {
            let rows = t.header.iter().chain(&t.rows).chain(&t.footer);
            let one = |cell: &CellSpec| of_cell(t, &cell.0, side);
            let cells = |row: &RowSpec| all(row.0.cells.iter().map(one));
            match side {
                Side::Top => first(rows.map(cells)),
                Side::Bottom => first(rows.rev().map(cells)),
                // The outer cells; the columns run from left to right here.
                Side::Left => all(rows.map(|row| first(row.0.cells.iter().map(one)))),
                Side::Right => all(rows.map(|row| first(row.0.cells.iter().rev().map(one)))),
            }
        }
        _ => Edge::Letters,
    }
}

/// What a cell shows at a side, with its own padding or that of its table.
pub(crate) fn of_cell(table: &Table, cell: &Cell, side: Side) -> Edge {
    match cell.inset.as_ref().or(table.inset.as_ref()) {
        Some(inset) if !side.of(inset).is_zero() => Edge::Space,
        _ => of_content(&cell.content, side),
    }
}

/// Whether there is a colour behind something.
pub(crate) fn is_filled(fill: &Fill) -> bool {
    matches!(fill, Fill::Paint(_))
}

/// Whether a line is drawn.
pub(crate) fn is_line(stroke: &StrokeSpec) -> bool {
    let is_zero = |p: &StrokeParts| p.thickness.is_some_and(|t| t.is_zero());
    matches!(stroke, StrokeSpec::Line(p) if !is_zero(p))
}

/// Whether a line is drawn at one of the sides.
pub(crate) fn has_line(s: &Sides<StrokeSpec>) -> bool {
    [&s.left, &s.top, &s.right, &s.bottom]
        .into_iter()
        .any(is_line)
}
