//! Grids: the layout behind tables, layout grids and lists.

use std::collections::HashMap;
use std::rc::Rc;

use super::flow::{layout_flow, layout_inline_block};
use super::{Engine, Error, Regions, Result};
use crate::decode::{Blank, Lean};
use crate::frame::{Area, ArtifactKind, Frame, Item, Role, Shape, Tag};
use crate::geom::{Abs, Point, Sides, Size, Sizing, Stroke};
use crate::model::Apart;
use crate::model::{Heads, Node};
use crate::paint::Paint;
use crate::style::Style;

/// What a cell holds.
pub enum Body<'a> {
    /// Blocks.
    Flow(&'a [Node]),
    /// The blocks of a list item, with its number if the list is numbered.
    Item(&'a [Node], Option<u64>),
    /// One block made here, then blocks of the document.
    Lead(&'a Node, &'a [Node]),
    /// Text.
    Inline(&'a [Node]),
    /// A finished frame.
    Frame(Frame),
    /// Nothing.
    Empty,
}

/// The lines a cell has of its own: nothing if it says nothing, and within
/// that `None` if there is to be none.
pub type OwnLines = Sides<Option<Option<Stroke>>>;

impl Blank for OwnLines {
    fn blank() -> &'static Self {
        static NOTHING: std::sync::OnceLock<OwnLines> = std::sync::OnceLock::new();
        NOTHING.get_or_init(Self::default)
    }
}

/// A cell with its place in the grid.
pub struct GCell<'a> {
    /// Column of the left edge.
    pub x: usize,
    /// Row of the top edge.
    pub y: usize,
    /// Columns covered.
    pub colspan: usize,
    /// Rows covered.
    pub rowspan: usize,
    /// The content.
    pub body: Body<'a>,
    /// The style of the content.
    pub style: Rc<Style>,
    /// Space between edge and content.
    pub inset: Sides<Abs>,
    /// Background.
    pub fill: Option<Paint>,
    /// Lines the cell sets itself; `None` leaves the grid's line.
    pub stroke: Lean<OwnLines>,
    /// Whether the content may continue in the next region.
    pub breakable: bool,
    /// What the cell is a heading of, in a table.
    pub heads: Heads,
}

/// The lines of a grid by place.
#[derive(Default, Clone)]
pub struct GridLines {
    /// Between rows.
    pub rows: Option<Stroke>,
    /// Between columns.
    pub columns: Option<Stroke>,
    /// Top edge.
    pub top: Option<Stroke>,
    /// Bottom edge.
    pub bottom: Option<Stroke>,
    /// Left edge.
    pub left: Option<Stroke>,
    /// Right edge.
    pub right: Option<Stroke>,
    /// Under the header.
    pub header: Option<Stroke>,
    /// Above the footer.
    pub footer: Option<Stroke>,
}

/// Rows within the body that are a heading of the rows after them.
pub struct Header {
    /// The first row.
    pub start: usize,
    /// The row after the last one.
    pub end: usize,
    /// The level; a heading holds until one of the same or a lower level.
    pub level: usize,
}

/// Lines at single places: by the boundary between two rows (or columns) and
/// the column (or row) they run along. `None` takes away the line there.
#[derive(Default)]
pub struct Rules {
    /// Horizontal lines.
    pub rows: HashMap<(usize, usize), Option<Stroke>>,
    /// Vertical lines.
    pub columns: HashMap<(usize, usize), Option<Stroke>>,
}

/// What the cells of a grid are for those who do not see it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GridRole {
    /// Only an arrangement on the page.
    Layout,
    /// A table.
    Table,
    /// Items with a label in column 1 and content in column 3.
    List,
    /// Items with content in column 1.
    Entries,
}

/// A grid ready for layout.
pub struct GridInput<'a> {
    /// Column sizes.
    pub cols: Vec<Sizing>,
    /// Row sizes; rows beyond the list are `Auto`.
    pub row_sizes: Vec<Sizing>,
    /// Number of rows.
    pub rows: usize,
    /// Gap between columns.
    pub col_gutter: Abs,
    /// Gap between rows.
    pub row_gutter: Abs,
    /// Where rows get more room if large letters would reach into the next one.
    pub apart: Apart,
    /// The cells.
    pub cells: Vec<GCell<'a>>,
    /// Rows at the top that repeat in every region.
    pub header_rows: usize,
    /// Rows at the bottom that repeat in every region.
    pub footer_rows: usize,
    /// Whether the header, and headings within the body, are repeated in every region.
    pub repeat_header: bool,
    /// Whether the footer is.
    pub repeat_footer: bool,
    /// Headings within the body, in order.
    pub headers: Vec<Header>,
    /// The lines.
    pub lines: GridLines,
    /// Lines at single places, drawn instead of those.
    pub rules: Rules,
    /// A width the grid is stretched to.
    pub width: Option<Abs>,
    /// The font size, for relative sizes.
    pub font_size: Abs,
    /// What the cells are.
    pub role: GridRole,
    /// Whether the first column stands on the right.
    pub rtl: bool,
    /// The number of the table in the document, under which the widths of its
    /// cells are remembered; 0 for grids made during layout.
    pub serial: u32,
}

impl GridInput<'_> {
    /// Whether a row can be shown again on further pages.
    fn repeats(&self, row: usize) -> bool {
        let heading = self.headers.partition_point(|h| h.end <= row);
        row < self.header_rows
            || row >= self.rows - self.footer_rows.min(self.rows)
            || self.headers.get(heading).is_some_and(|h| h.start <= row)
    }
}

/// The most cells a grid may have.
pub const MAX_CELLS: usize = 200_000;

struct Layouter<'a, 'g> {
    g: &'g GridInput<'a>,
    /// Resolved column widths and the x position of each column.
    widths: Vec<Abs>,
    xs: Vec<Abs>,
    /// Cell index by position, for the top-left corner and for covered slots.
    slots: Vec<Option<usize>>,
    /// Finished cell frames for rows that are not split.
    frames: Vec<Option<Frame>>,
    total_width: Abs,
    /// The room the table stands in.
    room: Abs,
    /// The part of a row's height that is only for letters reaching below it.
    below: Vec<Abs>,
    /// The gap after each row.
    gaps: Vec<Abs>,
    /// The first of the numbers for sections, rows and cells.
    first_element: u64,
    /// Which rows of headers and footers were placed before: what is
    /// repeated is not read out again.
    done: Vec<bool>,
}

/// A row, or a part of a split row, placed in a region.
struct Placed {
    row: usize,
    y: Abs,
    height: Abs,
    /// Whether the row continues from the previous region or into the next.
    cont_before: bool,
    /// Whether the cells were laid out in parts, be it only one.
    split: bool,
    cont_after: bool,
}

impl<'a, 'g> Layouter<'a, 'g> {
    fn slot(&self, x: usize, y: usize) -> Option<usize> {
        self.slots.get(y * self.g.cols.len() + x).copied().flatten()
    }

    fn span_width(&self, x: usize, colspan: usize) -> Abs {
        let end = (x + colspan).min(self.widths.len());
        let sum: Abs = self.widths[x..end].iter().sum();
        sum + self.g.col_gutter * (end - x).saturating_sub(1) as f64
    }

    fn layout_cell(
        &self,
        engine: &mut Engine,
        cell: &GCell<'a>,
        width: Abs,
        regions: Option<Regions>,
    ) -> Result<Vec<Frame>> {
        let inner = if width.is_finite() {
            (width - cell.inset.horizontal()).max(0.0)
        } else {
            width
        };
        let regions = match regions {
            Some(r) => Regions { width: inner, ..r },
            None => Regions::unbounded(inner),
        };
        let regions = Regions {
            expand: width.is_finite(),
            ..regions
        };
        // Columns of a fixed width stay as narrow when there is more room.
        let end = (cell.x + cell.colspan).min(self.g.cols.len());
        let fixed = |c: &Sizing| matches!(c, Sizing::Rel(rel) if rel.ratio == 0.0);
        if width.is_finite() && self.g.cols[cell.x..end].iter().all(fixed) {
            let right = self.xs.get(cell.x).map_or(0.0, |x| x + width);
            return engine.apart((self.room - right).max(0.0), |e| {
                self.cell_content(e, cell, regions)
            });
        }
        self.cell_content(engine, cell, regions)
    }

    fn cell_content(
        &self,
        engine: &mut Engine,
        cell: &GCell<'a>,
        regions: Regions,
    ) -> Result<Vec<Frame>> {
        // The table or list around the cell counted the level already.
        match &cell.body {
            Body::Flow(nodes) => layout_flow(engine, nodes, &cell.style, regions),
            Body::Item(nodes, number) => {
                // Numbered lists inside can show the numbers of their parents.
                if let Some(n) = number {
                    engine.enum_parents.push(*n);
                }
                let out = super::flow::layout_item_flow(engine, nodes, &cell.style, regions);
                if number.is_some() {
                    engine.enum_parents.pop();
                }
                out
            }
            Body::Lead(lead, rest) => {
                let mut nodes: Vec<&Node> = Vec::with_capacity(rest.len() + 1);
                nodes.push(lead);
                nodes.extend(rest.iter());
                super::flow::layout_flow_refs(engine, &nodes, &cell.style, regions, false)
            }
            Body::Inline(nodes) => {
                layout_inline_block(engine, nodes, &cell.style, regions).map(|f| vec![f])
            }
            Body::Frame(f) => Ok(vec![f.clone()]),
            Body::Empty => Ok(vec![Frame::new(Size::ZERO)]),
        }
    }

    /// Resolves the column widths.
    fn measure_columns(&mut self, engine: &mut Engine, regions: &Regions) -> Result<()> {
        let g = self.g;
        let n = g.cols.len();
        let base = g.width.unwrap_or(regions.width);
        let gutters = g.col_gutter * n.saturating_sub(1) as f64;
        let available = base - gutters;
        let mut widths = vec![0.0; n];
        let mut fixed = 0.0;
        let mut fr_total = 0.0;
        for (i, col) in g.cols.iter().enumerate() {
            match col {
                Sizing::Rel(rel) => {
                    widths[i] = rel.resolve(g.font_size, base).max(0.0);
                    fixed += widths[i];
                }
                Sizing::Fr(f) => fr_total += f,
                Sizing::Auto => {}
            }
        }
        // Auto columns are as wide as their widest cell.
        let any_auto = g.cols.iter().any(|c| matches!(c, Sizing::Auto));
        if any_auto {
            let mut spanning: Vec<(usize, Abs)> = Vec::new();
            for (ci, cell) in g.cells.iter().enumerate() {
                let end = (cell.x + cell.colspan).min(n);
                let covers_auto = g.cols[cell.x..end]
                    .iter()
                    .any(|c| matches!(c, Sizing::Auto));
                let covers_fr = g.cols[cell.x..end]
                    .iter()
                    .any(|c| matches!(c, Sizing::Fr(_)));
                if !covers_auto || covers_fr {
                    continue;
                }
                engine.tick()?;
                // The natural width of a cell is the same every time it is
                // asked for. Remembering it keeps tables inside tables from
                // doubling the work with every level.
                let key = match &cell.body {
                    Body::Flow(nodes) if g.serial != 0 && !nodes.is_empty() => {
                        Some(engine.measure_key(g.serial, ci, cell.style.size))
                    }
                    _ => None,
                };
                let known = key.as_ref().and_then(|k| engine.measured.get(k).copied());
                let natural = match known {
                    Some(w) => w,
                    None => {
                        let frames = self.layout_cell(engine, cell, f64::INFINITY, None)?;
                        let w = frames.iter().map(|f| f.size.w).fold(0.0, f64::max);
                        if let Some(key) = key
                            && engine.measured.len() < super::MAX_MEASURED
                        {
                            engine.measured.insert(key, w);
                        }
                        w
                    }
                };
                let w = natural + cell.inset.horizontal();
                if cell.colspan == 1 {
                    widths[cell.x] = widths[cell.x].max(w);
                } else {
                    spanning.push((ci, w));
                }
            }
            for (ci, w) in spanning {
                let cell = &g.cells[ci];
                let end = (cell.x + cell.colspan).min(n);
                let have: Abs = widths[cell.x..end].iter().sum::<Abs>()
                    + g.col_gutter * (end - cell.x).saturating_sub(1) as f64;
                if w > have {
                    // The last auto column of the span takes what is missing.
                    if let Some(last) = (cell.x..end)
                        .rev()
                        .find(|i| matches!(g.cols[*i], Sizing::Auto))
                    {
                        widths[last] += w - have;
                    }
                }
            }
            let auto: Abs = (0..n)
                .filter(|i| matches!(g.cols[*i], Sizing::Auto))
                .map(|i| widths[i])
                .sum();
            // Shrink columns that are wider than their fair share.
            if available.is_finite() && fixed + auto > available + 1e-6 {
                let mut redistribute = (available - fixed).max(0.0);
                let mut overlarge = g.cols.iter().filter(|c| matches!(c, Sizing::Auto)).count();
                let mut fair = -1.0;
                let mut changed = true;
                while changed && overlarge > 0 {
                    changed = false;
                    let last = fair;
                    fair = redistribute / overlarge as f64;
                    for i in 0..n {
                        if matches!(g.cols[i], Sizing::Auto)
                            && widths[i] > last
                            && widths[i] <= fair
                        {
                            redistribute -= widths[i];
                            overlarge -= 1;
                            changed = true;
                        }
                    }
                }
                for i in 0..n {
                    if matches!(g.cols[i], Sizing::Auto) && widths[i] > fair {
                        widths[i] = fair.max(0.0);
                    }
                }
            }
        }
        let used: Abs = widths.iter().sum();
        if fr_total > 0.0 && available.is_finite() {
            let remaining = (available - used).max(0.0);
            for (i, col) in g.cols.iter().enumerate() {
                if let Sizing::Fr(f) = col {
                    widths[i] = remaining * f / fr_total;
                }
            }
        } else if let Some(target) = g.width
            && fr_total == 0.0
            && any_auto
        {
            // A grid stretched to a width shares the rest among auto columns.
            let extra = target - gutters - used;
            let auto: Abs = (0..n)
                .filter(|i| matches!(g.cols[*i], Sizing::Auto))
                .map(|i| widths[i])
                .sum();
            if extra > 0.0 {
                let count = g.cols.iter().filter(|c| matches!(c, Sizing::Auto)).count();
                for i in 0..n {
                    if matches!(g.cols[i], Sizing::Auto) {
                        widths[i] += if auto > 0.0 {
                            extra * widths[i] / auto
                        } else {
                            extra / count as f64
                        };
                    }
                }
            }
        }
        let mut xs = Vec::with_capacity(n);
        let mut x = 0.0;
        for w in &widths {
            xs.push(x);
            x += w + g.col_gutter;
        }
        self.total_width = (x - g.col_gutter).max(0.0);
        self.widths = widths;
        self.xs = xs;
        Ok(())
    }

    /// The finished frame of an unsplit cell.
    fn cell_frame(&mut self, engine: &mut Engine, ci: usize) -> Result<&Frame> {
        if self.frames[ci].is_none() {
            let cell = &self.g.cells[ci];
            let width = self.span_width(cell.x, cell.colspan);
            let mut frames = self.layout_cell(engine, cell, width, None)?;
            let frame = if frames.is_empty() {
                Frame::new(Size::ZERO)
            } else {
                frames.swap_remove(0)
            };
            self.frames[ci] = Some(frame);
        }
        Ok(self.frames[ci].as_ref().unwrap_or(&EMPTY))
    }

    /// The natural heights of all rows.
    fn measure_rows(&mut self, engine: &mut Engine, regions: &Regions) -> Result<Vec<Abs>> {
        let g = self.g;
        let mut heights = vec![0.0f64; g.rows];
        let mut fixed = vec![false; g.rows];
        for (y, h) in heights.iter_mut().enumerate() {
            if let Some(Sizing::Rel(rel)) = g.row_sizes.get(y)
                // A share of a page without a height says nothing.
                && (rel.ratio == 0.0 || regions.full.is_finite())
            {
                *h = rel.resolve(g.font_size, regions.full).max(0.0);
                fixed[y] = true;
            }
        }
        // Cells in one row first, then cells over several rows in order of
        // their last row, each adding to that row what is still missing.
        let mut order: Vec<usize> = (0..g.cells.len()).collect();
        order.sort_by_key(|&ci| {
            let c = &g.cells[ci];
            (c.rowspan > 1, c.y + c.rowspan, ci)
        });
        for ci in order {
            engine.tick()?;
            let (y, rowspan, inset_v) = {
                let c = &g.cells[ci];
                (c.y, c.rowspan, c.inset.vertical())
            };
            let h = self.cell_frame(engine, ci)?.size.h + inset_v;
            let last = (y + rowspan - 1).min(g.rows - 1);
            // The last row that may grow takes what is missing.
            let Some(grows) = (y..=last).rev().find(|y| !fixed[*y]) else {
                continue;
            };
            let all: Abs = heights[y..=last].iter().sum::<Abs>() + g.row_gutter * (last - y) as f64;
            heights[grows] = heights[grows].max(h - (all - heights[grows]));
        }
        if g.apart != Apart::No {
            let mut more = vec![0.0f64; g.rows];
            for (ci, cell) in g.cells.iter().enumerate() {
                let last = (cell.y + cell.rowspan - 1).min(g.rows - 1);
                // A row of a given height stays as it is. Under a cell that
                // began above it the gap grows, or else a row before it.
                let grows = if !fixed[last] || g.apart == Apart::Between && cell.y < last {
                    last
                } else if let Some(y) = (cell.y..last).rev().find(|y| !fixed[*y]) {
                    y
                } else {
                    continue;
                };
                let frame = self.cell_frame(engine, ci)?;
                let reach = super::flow::further(super::flow::below_edge(frame), g.font_size);
                if reach > 0.0 {
                    let height = heights[cell.y..=last].iter().sum::<Abs>()
                        + g.row_gutter * (last - cell.y) as f64;
                    let free = (height - cell.inset.vertical() - frame.size.h).max(0.0);
                    let under = free * (1.0 - cell.style.valign.factor());
                    more[grows] = more[grows].max(reach - under);
                }
            }
            if g.apart == Apart::Within {
                for (height, more) in heights.iter_mut().zip(&more) {
                    *height += more;
                }
                self.below = more;
            } else {
                for (gap, more) in self.gaps.iter_mut().zip(more) {
                    *gap += more;
                }
            }
        }
        Ok(heights)
    }
}

/// The headings that rows stand under, asked for from top to bottom.
struct Headings<'g> {
    all: &'g [Header],
    next: usize,
    open: Vec<&'g Header>,
}

impl<'g> Headings<'g> {
    fn new(all: &'g [Header]) -> Self {
        Self {
            all,
            next: 0,
            open: Vec::new(),
        }
    }

    /// The headings that hold at `row`, without those that begin there.
    fn above(&mut self, row: usize) -> Vec<&'g Header> {
        while let Some(h) = self.all.get(self.next)
            && h.start <= row
        {
            self.open.retain(|o| o.level < h.level);
            if h.end > row {
                break;
            }
            self.open.push(h);
            self.next += 1;
        }
        self.open.clone()
    }
}

static EMPTY: Frame = Frame {
    size: Size::ZERO,
    baseline: None,
    items: Vec::new(),
};

/// Lays out a grid into the regions.
pub fn layout_grid(engine: &mut Engine, g: &GridInput, regions: Regions) -> Result<Vec<Frame>> {
    let ncols = g.cols.len();
    if ncols == 0 || g.rows == 0 {
        return Ok(vec![Frame::new(Size::ZERO)]);
    }
    if g.cells.len() > MAX_CELLS {
        return Err(Error::Limit(format!(
            "a table has more than {MAX_CELLS} cells"
        )));
    }
    let mut slots = vec![None; ncols * g.rows];
    for (ci, cell) in g.cells.iter().enumerate() {
        for y in cell.y..(cell.y + cell.rowspan).min(g.rows) {
            for x in cell.x..(cell.x + cell.colspan).min(ncols) {
                slots[y * ncols + x] = Some(ci);
            }
        }
    }
    let mut l = Layouter {
        g,
        widths: Vec::new(),
        xs: Vec::new(),
        slots,
        frames: (0..g.cells.len()).map(|_| None).collect(),
        total_width: 0.0,
        room: regions.width,
        below: vec![0.0; g.rows],
        gaps: vec![g.row_gutter; g.rows],
        first_element: engine.elements_from(3 + g.rows + g.cells.len()),
        done: vec![false; g.rows],
    };
    l.measure_columns(engine, &regions)?;
    let heights = l.measure_rows(engine, &regions)?;

    // Rows tied together by cells over several rows move as one group.
    let mut group_end: Vec<usize> = (0..g.rows).map(|y| y + 1).collect();
    for cell in &g.cells {
        if cell.rowspan > 1 {
            let end = (cell.y + cell.rowspan).min(g.rows);
            for e in &mut group_end[cell.y..end] {
                *e = (*e).max(end);
            }
        }
    }
    let header = g.header_rows.min(g.rows);
    let footer = g.footer_rows.min(g.rows - header);
    let body_end = g.rows - footer;
    // A heading stays with the first row after it.
    for h in &g.headers {
        let end = (h.end + 1).min(body_end);
        for e in &mut group_end[h.start..end] {
            *e = (*e).max(end);
        }
    }
    for y in 1..g.rows {
        if group_end[y - 1] > y {
            group_end[y] = group_end[y].max(group_end[y - 1]);
        }
    }
    for y in (0..g.rows).rev() {
        group_end[y] = group_end[group_end[y] - 1];
    }
    let mut headings = Headings::new(&g.headers);
    let gaps = l.gaps.clone();
    let span_height = |from: usize, to: usize| -> Abs {
        if to <= from {
            0.0
        } else {
            heights[from..to].iter().sum::<Abs>() + gaps[from..to - 1].iter().sum::<Abs>()
        }
    };
    let header_h = span_height(0, header);
    let footer_h = span_height(body_end, g.rows);
    let header_block = if header > 0 {
        header_h + gaps[header - 1]
    } else {
        0.0
    };
    // What the footer takes below the row before `end`.
    let footer_block = |end: usize| {
        if footer > 0 {
            footer_h + gaps[..end].last().unwrap_or(&g.row_gutter)
        } else {
            0.0
        }
    };

    let mut out: Vec<Frame> = Vec::new();
    let mut placed: Vec<Placed> = Vec::new();
    let mut parts: Vec<(usize, Abs, Frame)> = Vec::new(); // split cell parts: cell, y, frame
    let mut y = 0.0;
    // The gap after the last row placed.
    let mut trail = g.row_gutter;
    let mut capacity = regions.height;
    let mut region_fresh = regions.fresh;
    // The region being filled and those after it.
    let mut cur = regions;
    let mut body_rows_in_region = 0usize;
    let mut header_pending = false;

    macro_rules! place_rows {
        ($from:expr, $to:expr) => {
            for row in $from..$to {
                placed.push(Placed {
                    row,
                    y,
                    height: heights[row],
                    cont_before: false,
                    split: false,
                    cont_after: false,
                });
                y += heights[row] + gaps[row];
                trail = gaps[row];
            }
        };
    }

    macro_rules! finish_region {
        ($with_footer:expr) => {{
            if $with_footer && footer > 0 && g.repeat_footer {
                place_rows!(body_end, g.rows);
            }
            let height = (y - trail).max(0.0);
            let frame = l.build(engine, &placed, std::mem::take(&mut parts), height)?;
            out.push(frame);
            placed.clear();
            y = 0.0;
            cur = cur.next();
            capacity = cur.height;
            region_fresh = true;
            body_rows_in_region = 0;
            if out.len() > engine.limits.max_pages * 4 + 16 {
                return Err(Error::Limit("a table needs too many pages".into()));
            }
        }};
    }

    if header > 0 {
        place_rows!(0, header);
    }

    // Repeats the header, and the headings that `row` stands under. Those
    // that would fill half a page are not worth it.
    macro_rules! place_headers {
        ($row:expr) => {
            place_headers!($row, None)
        };
        ($row:expr, $keep:expr) => {
            if header > 0 && (g.repeat_header || header_pending) {
                place_rows!(0, header);
            }
            if g.repeat_header {
                let active = headings.above($row);
                let h: Abs = active.iter().map(|h| span_height(h.start, h.end)).sum();
                if $keep.unwrap_or(h < capacity / 2.0) {
                    for h in active {
                        place_rows!(h.start, h.end);
                    }
                }
            }
        };
    }

    let mut row = header;
    while row < body_end {
        engine.tick()?;
        let end = group_end[row].min(body_end).max(row + 1);
        let need = span_height(row, end);
        let reserved = if g.repeat_footer {
            footer_block(end)
        } else {
            0.0
        };
        let reserve = reserved
            + if end == body_end && !g.repeat_footer {
                footer_block(end)
            } else {
                0.0
            };
        let remaining = capacity - y - reserve;
        if need <= remaining + 1e-6 {
            place_rows!(row, end);
            body_rows_in_region += end - row;
            row = end;
            continue;
        }
        // Below other content the columns may all be lower than the next page.
        let around = y + reserve;
        let higher = |h: Abs| need + around <= h + 1e-6;
        let can_move = cur.can_break
            && (body_rows_in_region > 0
                || !region_fresh
                || cur.ahead.iter().any(higher)
                || (cur.more && higher(cur.rest)));
        if can_move {
            if body_rows_in_region == 0 {
                // Nothing but the header fits: leave the region empty so the
                // table starts in the next one.
                header_pending = placed.iter().any(|p| p.row < header);
                placed.clear();
                y = 0.0;
                out.push(Frame::new(Size::new(l.total_width, 0.0)));
                cur = cur.next();
                capacity = cur.height;
                region_fresh = true;
            } else {
                finish_region!(true);
            }
            place_headers!(row);
            header_pending = false;
            continue;
        }
        // Together they do not fit anywhere. The heading stands here, and the
        // row after it may be divided.
        let heading = g.headers.partition_point(|h| h.end <= row);
        if let Some(h) = g.headers.get(heading)
            && h.start <= row
            && h.end < end
        {
            place_rows!(row, h.end);
            row = h.end;
            continue;
        }
        // The group does not fit an untouched region.
        let splittable = cur.can_break
            && end == row + 1
            && (0..ncols).filter_map(|x| l.slot(x, row)).all(|ci| {
                let c = &g.cells[ci];
                c.breakable && c.rowspan == 1
            });
        if !splittable {
            place_rows!(row, end);
            body_rows_in_region += end - row;
            row = end;
            continue;
        }
        // Split the row: every cell flows through the regions.
        let first_h = (capacity - y - reserved).max(0.0);
        let active = headings.above(row);
        let above: Abs = active.iter().map(|h| span_height(h.start, h.end)).sum();
        // Decided once, as the parts are made for what is left beside them.
        let keep = above < cur.rest / 2.0;
        let above = if keep {
            above + active.iter().map(|h| gaps[h.end - 1]).sum::<Abs>()
        } else {
            0.0
        };
        let repeated = if g.repeat_header {
            header_block + above
        } else {
            0.0
        };
        let taken = repeated + reserved;
        let rest_h = (cur.rest - taken).max(1.0);
        let mut cell_parts: Vec<(usize, Vec<Frame>)> = Vec::new();
        let mut seen = Vec::new();
        for x in 0..ncols {
            let Some(ci) = l.slot(x, row) else { continue };
            if seen.contains(&ci) {
                continue;
            }
            seen.push(ci);
            let cell = &g.cells[ci];
            let width = l.span_width(cell.x, cell.colspan);
            let inset_v = cell.inset.vertical();
            let r = Regions {
                width,
                height: (first_h - inset_v).max(0.0),
                full: (first_h - inset_v).max(0.0),
                ahead: cur.ahead.less(taken + inset_v),
                more: cur.more,
                rest: (rest_h - inset_v).max(1.0),
                can_break: true,
                fresh: true,
                expand: true,
            };
            let frames = l.layout_cell(engine, cell, width, Some(r))?;
            cell_parts.push((ci, frames));
        }
        let count = cell_parts.iter().map(|(_, f)| f.len()).max().unwrap_or(1);
        for part in 0..count {
            let is_last = part + 1 == count;
            let avail = if part == 0 {
                first_h
            } else {
                (cur.height - taken).max(1.0)
            };
            let mut h: Abs = 0.0;
            for (ci, frames) in &cell_parts {
                if let Some(f) = frames.get(part) {
                    h = h.max(f.size.h + g.cells[*ci].inset.vertical());
                }
            }
            // Large letters at the end have their room here too, if there is any.
            let h = if is_last {
                h.max((h + l.below[row]).min(avail))
            } else {
                h.max(avail)
            };
            for (ci, frames) in &mut cell_parts {
                if let Some(f) = frames.get_mut(part) {
                    parts.push((*ci, y, std::mem::take(f)));
                }
            }
            placed.push(Placed {
                row,
                y,
                height: h,
                cont_before: part > 0,
                split: true,
                cont_after: !is_last,
            });
            y += h + gaps[row];
            trail = gaps[row];
            body_rows_in_region += 1;
            if !is_last {
                finish_region!(true);
                place_headers!(row, Some(keep));
            }
        }
        row = end;
    }

    if footer > 0 {
        // The footer of the last region; it moves on if it does not fit.
        if !g.repeat_footer
            && footer_h > capacity - y + 1e-6
            && cur.can_break
            && body_rows_in_region > 0
        {
            finish_region!(false);
            // What the columns hold is said here too.
            if g.repeat_header && header > 0 && header_block + footer_h <= capacity + 1e-6 {
                place_rows!(0, header);
            }
            // Nothing after the footer looks at these any more.
            let _ = (capacity, cur, region_fresh, body_rows_in_region);
        }
        place_rows!(body_end, g.rows);
    }
    let height = (y - trail).max(0.0);
    let frame = l.build(engine, &placed, parts, height)?;
    out.push(frame);
    Ok(out)
}

/// Joins neighbouring areas of one colour, so that no light shines through
/// between them on a screen: first cells side by side, then whole rows.
fn joined(fills: Vec<(Point, Size, Paint)>) -> Vec<(Point, Size, Paint)> {
    let same = |a: Abs, b: Abs| (a - b).abs() < 1e-6;
    let join = |fills: Vec<(Point, Size, Paint)>, down: bool| {
        let mut out: Vec<(Point, Size, Paint)> = Vec::with_capacity(fills.len());
        for (at, size, fill) in fills {
            if let Some((p, s, paint)) = out.last_mut()
                && matches!(fill, Paint::Solid(_))
                && *paint == fill
            {
                if down {
                    if same(p.x, at.x) && same(s.w, size.w) && same(p.y + s.h, at.y) {
                        s.h = at.y + size.h - p.y;
                        continue;
                    }
                } else if same(p.y, at.y) && same(s.h, size.h) {
                    if same(p.x + s.w, at.x) {
                        s.w = at.x + size.w - p.x;
                        continue;
                    }
                    if same(at.x + size.w, p.x) {
                        s.w = p.x + s.w - at.x;
                        p.x = at.x;
                        continue;
                    }
                }
            }
            out.push((at, size, fill));
        }
        out
    };
    join(join(fills, false), true)
}

impl<'a, 'g> Layouter<'a, 'g> {
    /// Builds the frame of one region from the rows placed in it.
    fn build(
        &mut self,
        engine: &mut Engine,
        placed: &[Placed],
        parts: Vec<(usize, Abs, Frame)>,
        height: Abs,
    ) -> Result<Frame> {
        let g = self.g;
        let ncols = g.cols.len();
        let mut frame = Frame::new(Size::new(self.total_width, height));
        let mut fills: Vec<(Point, Size, Paint)> = Vec::new();
        let mut content: Vec<(Point, Frame, Vec<Tag>)> = Vec::new();

        // Where each row sits in this region.
        let by_row: HashMap<usize, usize> = placed
            .iter()
            .enumerate()
            .rev()
            .map(|(i, p)| (p.row, i))
            .collect();
        let row_pos = |row: usize| by_row.get(&row).map(|i| &placed[*i]);

        // Unsplit cells: placed with the row their top edge is in.
        for p in placed.iter().filter(|p| !p.split) {
            for x in 0..ncols {
                let Some(ci) = self.slot(x, p.row) else {
                    continue;
                };
                let (cx, cy, colspan, rowspan) = {
                    let c = &g.cells[ci];
                    (c.x, c.y, c.colspan, c.rowspan)
                };
                if cx != x || cy != p.row {
                    continue;
                }
                let last = (cy + rowspan - 1).min(g.rows - 1);
                let bottom = row_pos(last).map_or(p.y + p.height, |l| l.y + l.height);
                let h = bottom - p.y;
                // In a row of a given height it is that of a row before it.
                let is_fixed = matches!(g.row_sizes.get(last), Some(Sizing::Rel(_)));
                let mut below = self.below[cy..=last].iter().rev();
                let below = match below.next() {
                    Some(_) if is_fixed => below.find(|b| **b > 0.0),
                    own => own,
                };
                let below = below.copied().unwrap_or(0.0);
                let w = self.span_width(cx, colspan);
                let pos = Point::new(self.place(self.xs[cx], w), p.y);
                let cell = &g.cells[ci];
                if let Some(fill) = &cell.fill {
                    fills.push((pos, Size::new(w, h), fill.clone()));
                }
                let inset = cell.inset;
                let valign = cell.style.valign.factor();
                self.cell_frame(engine, ci)?;
                // What cannot be repeated on another page is not kept.
                let f = if g.repeats(p.row) {
                    self.frames[ci].clone()
                } else {
                    self.frames[ci].take()
                };
                let f = f.unwrap_or_default();
                let free = (h - below - inset.vertical() - f.size.h).max(0.0);
                content.push((
                    Point::new(pos.x + inset.left, pos.y + inset.top + free * valign),
                    f,
                    self.tags(ci, engine.says_words, self.done[p.row]),
                ));
            }
        }
        // Parts of split cells.
        for p in placed.iter().filter(|p| p.split) {
            for x in 0..ncols {
                let Some(ci) = self.slot(x, p.row) else {
                    continue;
                };
                let cell = &g.cells[ci];
                if cell.x != x {
                    continue;
                }
                if let Some(fill) = &cell.fill {
                    let w = self.span_width(cell.x, cell.colspan);
                    fills.push((
                        Point::new(self.place(self.xs[x], w), p.y),
                        Size::new(w, p.height),
                        fill.clone(),
                    ));
                }
            }
        }
        for (ci, y, f) in parts {
            let cell = &g.cells[ci];
            let x = self.place(self.xs[cell.x], self.span_width(cell.x, cell.colspan));
            content.push((
                Point::new(x + cell.inset.left, y + cell.inset.top),
                f,
                // A row that goes on is not one that is shown again.
                self.tags(ci, engine.says_words, false),
            ));
        }

        let fills = joined(fills).into_iter();
        frame
            .items
            .extend(fills.map(|(at, size, fill)| (at, Item::Shape(Shape::rect(size, fill)))));
        for (pos, mut f, tags) in content {
            if !tags.is_empty() {
                f.tag(tags);
            }
            frame.push_frame(pos, f);
        }
        for p in placed {
            self.done[p.row] = true;
        }
        self.draw_lines(&mut frame, placed);
        Ok(frame)
    }

    /// Where something `w` wide stands that begins `x` after the start of the
    /// table: text from right to left has its first column on the right.
    fn place(&self, x: Abs, w: Abs) -> Abs {
        if self.g.rtl {
            self.total_width - x - w
        } else {
            x
        }
    }

    /// The lines around a cell of a grid: its own, or those of the grid.
    fn edges(&self, cell: &GCell, columns: usize, rows: usize) -> Sides<Option<Stroke>> {
        let l = &self.g.lines;
        let pick = |own: &Option<Option<Stroke>>, at_edge: bool, outer, inner| {
            let usual: &Option<Stroke> = if at_edge { outer } else { inner };
            own.clone().unwrap_or_else(|| usual.clone())
        };
        let last = |from: usize, n: usize, of: usize| from + n == of;
        // Between two cells there is one line, that of the later one.
        // With space between them each has its own.
        let none = None;
        let beside = if self.g.col_gutter > 0.0 {
            &l.columns
        } else {
            &none
        };
        let under = if self.g.row_gutter > 0.0 {
            &l.rows
        } else {
            &none
        };
        Sides {
            left: pick(&cell.stroke.left, cell.x == 0, &l.left, &l.columns),
            top: pick(&cell.stroke.top, cell.y == 0, &l.top, &l.rows),
            right: pick(
                &cell.stroke.right,
                last(cell.x, columns, self.g.cols.len()),
                &l.right,
                beside,
            ),
            bottom: pick(
                &cell.stroke.bottom,
                last(cell.y, rows, self.g.rows),
                &l.bottom,
                under,
            ),
        }
    }

    /// The elements a cell stands in. Those of a row that was shown before
    /// stand in none.
    fn tags(&self, ci: usize, says_words: bool, again: bool) -> Vec<Tag> {
        let g = self.g;
        let cell = &g.cells[ci];
        let row = self.first_element + 3 + cell.y as u64;
        let own = self.first_element + 3 + (g.rows + ci) as u64;
        let tag = |id: u64, role: Role| Tag { id, role };
        match g.role {
            GridRole::Layout if says_words => {
                if again && g.repeats(cell.y) {
                    return vec![tag(0, Role::Artifact(ArtifactKind::Page))];
                }
                let (columns, rows) = (
                    cell.colspan.min(g.cols.len() - cell.x),
                    cell.rowspan.min(g.rows - cell.y),
                );
                let round = crate::geom::Corners::splat(0.0);
                let panel = crate::frame::Panel::new(
                    cell.fill.as_ref(),
                    &self.edges(cell, columns, rows),
                    round,
                    Sides::splat(0.0),
                    (None, None),
                )
                .map(std::sync::Arc::new);
                let grid = Area::Grid {
                    tracks: g.cols.clone(),
                    gaps: (g.col_gutter, g.row_gutter),
                    em: g.font_size,
                    width: g.width,
                    rtl: g.rtl,
                };
                let slot = Area::Slot {
                    place: Some([cell.x, cell.y, columns, rows]),
                    align: cell.style.valign,
                    inset: cell.inset,
                    panel,
                };
                vec![
                    tag(self.first_element, Role::Area(grid.into())),
                    tag(own, Role::Area(slot.into())),
                ]
            }
            GridRole::Layout => Vec::new(),
            GridRole::List | GridRole::Entries => {
                let label = g.role == GridRole::List && cell.x == 1;
                vec![
                    tag(row, Role::Item),
                    tag(own, if label { Role::Label } else { Role::Body }),
                ]
            }
            GridRole::Table => {
                let header = g.header_rows.min(g.rows);
                let body_end = g.rows - g.footer_rows.min(g.rows - header);
                let (section, role) = if cell.y < header {
                    (0, Role::Head)
                } else if cell.y < body_end {
                    (1, Role::Rows)
                } else {
                    (2, Role::Foot)
                };
                if again && g.repeats(cell.y) {
                    return vec![tag(0, Role::Artifact(ArtifactKind::Page))];
                }
                let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
                vec![
                    tag(self.first_element + section, role),
                    tag(row, Role::Row),
                    tag(
                        own,
                        Role::Cell {
                            heads: cell.heads,
                            columns: count(cell.colspan.min(g.cols.len() - cell.x)),
                            rows: count(cell.rowspan.min(g.rows - cell.y)),
                            ground: cell.fill.as_ref().map(Paint::color),
                        },
                    ),
                ]
            }
        }
    }

    /// The stroke of the horizontal line between two rows at column `x`; on
    /// one side there may be nothing. `None` if a cell covers the line.
    /// With a gap between the rows, `top` says whose edge this is: that of
    /// the lower row or of the upper one.
    fn hline(
        &self,
        upper: Option<usize>,
        lower: Option<usize>,
        x: usize,
        top: Option<bool>,
    ) -> Option<Drawn> {
        let g = self.g;
        let above = upper.and_then(|y| self.slot(x, y));
        let below = lower.and_then(|y| self.slot(x, y));
        if let (Some(a), Some(b)) = (above, below)
            && a == b
        {
            return None;
        }
        let rule = match (upper, lower) {
            (Some(y), _) => g.rules.rows.get(&(y + 1, x)),
            (None, Some(0)) => g.rules.rows.get(&(0, x)),
            _ => None,
        };
        if let Some(rule) = rule {
            return Drawn::new(rule, Origin::Rule);
        }
        // A cell's own line wins; the lower cell's top before the upper's bottom.
        if let Some(b) = below.filter(|_| top != Some(false))
            && let Some(s) = &g.cells[b].stroke.top
        {
            return Drawn::new(s, Origin::Cell);
        }
        if let Some(a) = above.filter(|_| top != Some(true))
            && let Some(s) = &g.cells[a].stroke.bottom
        {
            return Drawn::new(s, Origin::Cell);
        }
        let header = g.header_rows.min(g.rows);
        let body_end = g.rows - g.footer_rows.min(g.rows - header);
        let lines = &g.lines;
        let stroke = match (upper, lower) {
            (None, _) => &lines.top,
            (_, None) => &lines.bottom,
            (Some(u), Some(l)) if u < header && l >= header => {
                if lines.header.is_some() {
                    &lines.header
                } else {
                    &lines.rows
                }
            }
            (Some(u), Some(l)) if u < body_end && l >= body_end => {
                if lines.footer.is_some() {
                    &lines.footer
                } else {
                    &lines.rows
                }
            }
            _ => &lines.rows,
        };
        Drawn::new(stroke, Origin::Table)
    }

    /// The stroke of the vertical line before column `col` in row `row`.
    /// With a gap between the columns, `before` says whether it is the edge
    /// of the column before.
    fn vline(&self, col: usize, row: usize, before: Option<bool>) -> Option<Drawn> {
        let g = self.g;
        let ncols = g.cols.len();
        let left = if col > 0 {
            self.slot(col - 1, row)
        } else {
            None
        };
        let right = if col < ncols {
            self.slot(col, row)
        } else {
            None
        };
        if let (Some(a), Some(b)) = (left, right)
            && a == b
        {
            return None;
        }
        // A rule belongs to the column before it, and takes the place of the
        // lines on both sides of a gap.
        if let Some(rule) = g.rules.columns.get(&(col, row)) {
            return match before {
                Some(false) => None,
                _ => Drawn::new(rule, Origin::Rule),
            };
        }
        let left = left.filter(|_| before != Some(false));
        let right = right.filter(|_| before != Some(true));
        let (left, right) = if g.rtl { (right, left) } else { (left, right) };
        if let Some(b) = right
            && let Some(s) = &g.cells[b].stroke.left
        {
            return Drawn::new(s, Origin::Cell);
        }
        if let Some(a) = left
            && let Some(s) = &g.cells[a].stroke.right
        {
            return Drawn::new(s, Origin::Cell);
        }
        let stroke = if col == if g.rtl { ncols } else { 0 } {
            &g.lines.left
        } else if col == 0 || col == ncols {
            &g.lines.right
        } else {
            &g.lines.columns
        };
        Drawn::new(stroke, Origin::Table)
    }

    /// Whether a rule stands under the row at column `x`.
    fn ruled(&self, row: Option<usize>, x: usize) -> bool {
        row.is_some_and(|y| self.g.rules.rows.contains_key(&(y + 1, x)))
    }

    fn draw_lines(&self, frame: &mut Frame, placed: &[Placed]) {
        let g = self.g;
        let ncols = g.cols.len();
        let col_edges = |x: usize| -> (Abs, Abs) { (self.xs[x], self.xs[x] + self.widths[x]) };
        // Horizontal lines: above each placed row, and below it where the
        // next row does not touch it.
        let mut hsegs: Vec<(Abs, Abs, Abs, Drawn)> = Vec::new(); // y, x0, x1, line
        for (i, p) in placed.iter().enumerate() {
            let touches = g.row_gutter == 0.0;
            // The rows next to this one: those that stand there, or at the
            // edge of the region those that would.
            let upper = match i.checked_sub(1) {
                Some(j) => Some(placed[j].row),
                None => p.row.checked_sub(1),
            };
            let lower = match placed.get(i + 1) {
                Some(next) => Some(next.row),
                None => Some(p.row + 1).filter(|y| *y < g.rows),
            };
            let mut edges: Vec<(Abs, bool)> = Vec::new();
            if i == 0 || !touches {
                edges.push((p.y, true));
            }
            edges.push((p.y + p.height, false));
            for (y, top) in edges {
                let mut run: Option<(Abs, Abs, Drawn)> = None;
                for x in 0..ncols {
                    let (x0, x1) = col_edges(x);
                    // A line between two parts of a split row is the row line.
                    let stroke = if (top && p.cont_before) || (!top && p.cont_after) {
                        Drawn::new(&g.lines.rows, Origin::Table)
                    } else if top {
                        // A rule belongs to the row above it.
                        let own = upper.filter(|_| i == 0 || !self.ruled(upper, x));
                        match (own, i) {
                            (None, 1..) => None,
                            _ => self.hline(own, Some(p.row), x, (!touches).then_some(true)),
                        }
                    } else {
                        self.hline(Some(p.row), lower, x, (!touches).then_some(false))
                    };
                    // Where the table goes on in another region, its edge
                    // closes the part that stands here.
                    let stroke = if top && i == 0 && p.row > 0 {
                        stroke.or_else(|| Drawn::new(&g.lines.top, Origin::Table))
                    } else if !top && i + 1 == placed.len() && p.row + 1 < g.rows {
                        stroke.or_else(|| Drawn::new(&g.lines.bottom, Origin::Table))
                    } else {
                        stroke
                    };
                    // Gaps between columns are crossed by rules and along the
                    // edges of cells that cover them.
                    let one = |y: usize| {
                        let ci = self.slot(x, y);
                        x > 0 && ci.is_some() && ci == self.slot(x - 1, y)
                    };
                    let on =
                        |st: &Drawn| g.col_gutter == 0.0 || st.origin == Origin::Rule || one(p.row);
                    match (&mut run, stroke) {
                        (Some((_, end, s)), Some(st)) if *s == st && on(&st) => {
                            *end = x1;
                        }
                        (r, st) => {
                            if let Some((a, b, s)) = r.take() {
                                hsegs.push((y, a, b, s));
                            }
                            if let Some(st) = st {
                                *r = Some((x0, x1, st));
                            }
                        }
                    }
                }
                if let Some((a, b, s)) = run {
                    hsegs.push((y, a, b, s));
                }
            }
        }
        // Vertical lines per column boundary, merged down the rows.
        let mut vsegs: Vec<(Abs, Abs, Abs, Drawn)> = Vec::new(); // x, y0, y1, line
        for col in 0..=ncols {
            let positions: Vec<Abs> = if col == 0 {
                vec![0.0]
            } else if col == ncols {
                vec![self.total_width]
            } else if g.col_gutter > 0.0 {
                vec![self.xs[col - 1] + self.widths[col - 1], self.xs[col]]
            } else {
                vec![self.xs[col]]
            };
            let apart = positions.len() > 1;
            for (at, x) in positions.into_iter().enumerate() {
                let mut run: Option<(Abs, Abs, Drawn)> = None;
                let mut above: Option<usize> = None;
                for p in placed {
                    // Gaps between rows are crossed by rules and along the
                    // sides of cells that cover them.
                    let sides = [
                        (col.checked_sub(1)).filter(|_| !apart || at == 0),
                        Some(col).filter(|c| *c < ncols && (!apart || at == 1)),
                    ];
                    let one = above.replace(p.row).is_some_and(|above| {
                        sides.iter().flatten().any(|x| {
                            let ci = self.slot(*x, p.row);
                            ci.is_some() && ci == self.slot(*x, above)
                        })
                    });
                    let stroke = self.vline(col, p.row, apart.then_some(at == 0));
                    let (y0, y1) = (p.y, p.y + p.height);
                    match (&mut run, stroke) {
                        (Some((_, end, s)), Some(st))
                            if *s == st
                                && ((*end - y0).abs() < 1e-6
                                    || one
                                    || st.origin == Origin::Rule) =>
                        {
                            *end = y1;
                        }
                        (r, st) => {
                            if let Some((a, b, s)) = r.take() {
                                vsegs.push((x, a, b, s));
                            }
                            if let Some(st) = st {
                                *r = Some((y0, y1, st));
                            }
                        }
                    }
                }
                if let Some((a, b, s)) = run {
                    vsegs.push((x, a, b, s));
                }
            }
        }
        // Thick lines lie over thin ones, rules over the lines of cells and
        // those over the lines of the table. All reach beyond their ends by
        // half their thickness, which closes the corners.
        let vertical = vsegs.into_iter().map(|seg| (false, seg));
        let mut all: Vec<_> = vertical
            .chain(hsegs.into_iter().map(|seg| (true, seg)))
            .collect();
        all.sort_by(|(_, a), (_, b)| {
            let key = |d: &Drawn| (d.stroke.thickness, d.origin);
            let ((ta, oa), (tb, ob)) = (key(&a.3), key(&b.3));
            ta.total_cmp(&tb).then(oa.cmp(&ob))
        });
        for (lying, (at, from, to, line)) in all {
            let (at, from, to) = if lying {
                let length = to - from;
                let from = self.place(from, length);
                (at, from, from + length)
            } else {
                (self.place(at, 0.0), from, to)
            };
            let reach = line.stroke.thickness / 2.0;
            let length = to - from + 2.0 * reach;
            let (start, delta) = if lying {
                (Point::new(from - reach, at), Point::new(length, 0.0))
            } else {
                (Point::new(at, from - reach), Point::new(0.0, length))
            };
            frame.push(start, Item::Shape(Shape::line(delta, line.stroke)));
        }
    }
}

/// Who asked for a line in a table. Of lines that are as thick as each other
/// the later ones lie on top.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Table,
    Cell,
    Rule,
}

/// A line in a table at one place.
#[derive(Clone, PartialEq)]
struct Drawn {
    stroke: Stroke,
    origin: Origin,
}

impl Drawn {
    fn new(stroke: &Option<Stroke>, origin: Origin) -> Option<Self> {
        let stroke = stroke.clone()?;
        Some(Self { stroke, origin })
    }
}
