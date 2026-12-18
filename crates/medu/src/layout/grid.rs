//! Grids: the layout behind tables, layout grids and lists.

use std::rc::Rc;

use super::flow::{layout_flow, layout_inline_block};
use super::{Engine, Error, Regions, Result};
use crate::frame::{ArtifactKind, Frame, Item, Role, Shape, Tag};
use crate::geom::{Abs, Point, Sides, Size, Sizing, Stroke};
use crate::model::Node;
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
    pub stroke: Sides<Option<Option<Stroke>>>,
    /// Whether the content may continue in the next region.
    pub breakable: bool,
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
    /// The cells.
    pub cells: Vec<GCell<'a>>,
    /// Rows at the top that repeat in every region.
    pub header_rows: usize,
    /// Rows at the bottom that repeat in every region.
    pub footer_rows: usize,
    /// Whether header and footer repeat.
    pub repeat: bool,
    /// The lines.
    pub lines: GridLines,
    /// A width the grid is stretched to.
    pub width: Option<Abs>,
    /// The font size, for relative sizes.
    pub font_size: Abs,
    /// What the cells are.
    pub role: GridRole,
    /// The number of the table in the document, under which the widths of its
    /// cells are remembered; 0 for grids made during layout.
    pub serial: u32,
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
    /// The first of the numbers for sections, rows and cells.
    first_element: u64,
    /// Whether the header and the footer were placed before: what is
    /// repeated is not read out again.
    head_done: bool,
    foot_done: bool,
}

/// A row, or a part of a split row, placed in a region.
struct Placed {
    row: usize,
    y: Abs,
    height: Abs,
    /// Whether the row continues from the previous region or into the next.
    cont_before: bool,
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
            if let Some(Sizing::Rel(rel)) = g.row_sizes.get(y) {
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
            if fixed[last] {
                continue;
            }
            let before: Abs =
                heights[y..last].iter().sum::<Abs>() + g.row_gutter * (last - y) as f64;
            heights[last] = heights[last].max(h - before);
        }
        Ok(heights)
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
        first_element: engine.elements_from(3 + g.rows + g.cells.len()),
        head_done: false,
        foot_done: false,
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
    for y in 1..g.rows {
        if group_end[y - 1] > y {
            group_end[y] = group_end[y].max(group_end[y - 1]);
        }
    }

    let header = g.header_rows.min(g.rows);
    let footer = g.footer_rows.min(g.rows - header);
    let body_end = g.rows - footer;
    let span_height = |from: usize, to: usize| -> Abs {
        if to <= from {
            0.0
        } else {
            heights[from..to].iter().sum::<Abs>() + g.row_gutter * (to - from - 1) as f64
        }
    };
    let header_h = span_height(0, header);
    let footer_h = span_height(body_end, g.rows);
    let header_block = if header > 0 {
        header_h + g.row_gutter
    } else {
        0.0
    };
    let footer_block = if footer > 0 {
        footer_h + g.row_gutter
    } else {
        0.0
    };

    let mut out: Vec<Frame> = Vec::new();
    let mut placed: Vec<Placed> = Vec::new();
    let mut parts: Vec<(usize, Abs, Frame)> = Vec::new(); // split cell parts: cell, y, frame
    let mut y = 0.0;
    let mut capacity = regions.height;
    let mut region_fresh = regions.fresh;
    // The region being filled and those after it.
    let mut cur = regions;
    let mut first_region = true;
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
                    cont_after: false,
                });
                y += heights[row] + g.row_gutter;
            }
        };
    }

    macro_rules! finish_region {
        ($with_footer:expr) => {{
            if $with_footer && footer > 0 && g.repeat {
                place_rows!(body_end, g.rows);
            }
            let height = (y - g.row_gutter).max(0.0);
            let frame = l.build(engine, &placed, std::mem::take(&mut parts), height)?;
            out.push(frame);
            placed.clear();
            y = 0.0;
            cur = cur.next();
            capacity = cur.height;
            region_fresh = true;
            first_region = false;
            body_rows_in_region = 0;
            if out.len() > engine.limits.max_pages * 4 + 16 {
                return Err(Error::Limit("a table needs too many pages".into()));
            }
        }};
    }

    let reserve_footer = |repeat: bool| {
        if repeat && footer > 0 {
            footer_block
        } else {
            0.0
        }
    };

    if header > 0 {
        place_rows!(0, header);
    }

    let mut row = header;
    while row < body_end {
        engine.tick()?;
        let end = group_end[row].min(body_end).max(row + 1);
        let need = span_height(row, end);
        let reserve = reserve_footer(g.repeat)
            + if end == body_end && !g.repeat {
                footer_block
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
        let can_move = cur.can_break && (body_rows_in_region > 0 || !region_fresh);
        if can_move {
            if body_rows_in_region == 0 && first_region {
                // Nothing but the header fits: leave the region empty so the
                // table starts in the next one.
                placed.clear();
                y = 0.0;
                header_pending = true;
                out.push(Frame::new(Size::new(l.total_width, 0.0)));
                cur = cur.next();
                capacity = cur.height;
                region_fresh = true;
                first_region = false;
            } else {
                finish_region!(true);
            }
            if header > 0 && (g.repeat || header_pending) {
                place_rows!(0, header);
            }
            header_pending = false;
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
        let first_h = (capacity - y - reserve_footer(g.repeat)).max(0.0);
        let taken = if g.repeat { header_block } else { 0.0 } + reserve_footer(g.repeat);
        let rest_h = (cur.rest - taken).max(1.0);
        let again_h = (cur.again_height - taken).max(1.0);
        let later_h = (cur.later_height - taken).max(1.0);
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
                again: cur.again,
                again_height: (again_h - inset_v).max(1.0),
                later: cur.later,
                later_height: (later_h - inset_v).max(1.0),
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
            let h = if is_last { h } else { h.max(avail) };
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
                cont_after: !is_last,
            });
            y += h + g.row_gutter;
            body_rows_in_region += 1;
            if !is_last {
                finish_region!(true);
                if header > 0 && g.repeat {
                    place_rows!(0, header);
                }
            }
        }
        row = end;
    }

    if footer > 0 {
        // The footer of the last region; it moves on if it does not fit.
        if !g.repeat && footer_h > capacity - y + 1e-6 && cur.can_break && body_rows_in_region > 0 {
            finish_region!(false);
            // Nothing after the footer looks at these any more.
            let _ = (
                capacity,
                cur,
                region_fresh,
                first_region,
                body_rows_in_region,
            );
        }
        place_rows!(body_end, g.rows);
    }
    let height = (y - g.row_gutter).max(0.0);
    let frame = l.build(engine, &placed, parts, height)?;
    out.push(frame);
    Ok(out)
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
        let mut fills: Vec<(Point, Item)> = Vec::new();
        let mut content: Vec<(Point, Frame, Vec<Tag>)> = Vec::new();

        // Where each row sits in this region.
        let by_row: std::collections::HashMap<usize, usize> = placed
            .iter()
            .enumerate()
            .rev()
            .map(|(i, p)| (p.row, i))
            .collect();
        let row_pos = |row: usize| by_row.get(&row).map(|i| &placed[*i]);

        // Unsplit cells: placed with the row their top edge is in.
        for p in placed.iter().filter(|p| !p.cont_before && !p.cont_after) {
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
                let w = self.span_width(cx, colspan);
                let pos = Point::new(self.xs[cx], p.y);
                let cell = &g.cells[ci];
                if let Some(fill) = &cell.fill {
                    fills.push((pos, Item::Shape(Shape::rect(Size::new(w, h), fill.clone()))));
                }
                let inset = cell.inset;
                let valign = cell.style.valign.factor();
                let f = self.cell_frame(engine, ci)?.clone();
                let free = (h - inset.vertical() - f.size.h).max(0.0);
                content.push((
                    Point::new(pos.x + inset.left, pos.y + inset.top + free * valign),
                    f,
                    self.tags(ci),
                ));
            }
        }
        // Parts of split cells.
        for p in placed.iter().filter(|p| p.cont_before || p.cont_after) {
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
                        Point::new(self.xs[x], p.y),
                        Item::Shape(Shape::rect(Size::new(w, p.height), fill.clone())),
                    ));
                }
            }
        }
        for (ci, y, f) in parts {
            let cell = &g.cells[ci];
            content.push((
                Point::new(self.xs[cell.x] + cell.inset.left, y + cell.inset.top),
                f,
                self.tags(ci),
            ));
        }

        frame.items.extend(fills);
        for (pos, mut f, tags) in content {
            if !tags.is_empty() {
                f.tag(tags);
            }
            frame.push_frame(pos, f);
        }
        let header = g.header_rows.min(g.rows);
        let body_end = g.rows - g.footer_rows.min(g.rows - header);
        self.head_done |= placed.iter().any(|p| p.row < header);
        self.foot_done |= placed.iter().any(|p| p.row >= body_end);
        self.draw_lines(&mut frame, placed);
        Ok(frame)
    }

    /// The elements a cell stands in.
    fn tags(&self, ci: usize) -> Vec<Tag> {
        let g = self.g;
        let cell = &g.cells[ci];
        let row = self.first_element + 3 + cell.y as u64;
        let own = self.first_element + 3 + (g.rows + ci) as u64;
        let tag = |id: u64, role: Role| Tag { id, role };
        match g.role {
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
                let (section, role, again) = if cell.y < header {
                    (0, Role::Head, self.head_done)
                } else if cell.y < body_end {
                    (1, Role::Rows, false)
                } else {
                    (2, Role::Foot, self.foot_done)
                };
                if again {
                    return vec![tag(0, Role::Artifact(ArtifactKind::Page))];
                }
                let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
                vec![
                    tag(self.first_element + section, role),
                    tag(row, Role::Row),
                    tag(
                        own,
                        Role::Cell {
                            header: cell.y < header,
                            columns: count(cell.colspan.min(g.cols.len() - cell.x)),
                            rows: count(cell.rowspan.min(g.rows - cell.y)),
                        },
                    ),
                ]
            }
        }
    }

    /// The stroke of the horizontal line above row `row` (or below the last
    /// row if `row == rows`) at column `x`. `None` if a cell covers the line.
    fn hline(&self, row: usize, x: usize) -> Option<Stroke> {
        let g = self.g;
        let above = if row > 0 { self.slot(x, row - 1) } else { None };
        let below = if row < g.rows {
            self.slot(x, row)
        } else {
            None
        };
        if let (Some(a), Some(b)) = (above, below)
            && a == b
        {
            return None;
        }
        // A cell's own line wins; the lower cell's top before the upper's bottom.
        if let Some(b) = below
            && let Some(s) = &g.cells[b].stroke.top
        {
            return s.clone();
        }
        if let Some(a) = above
            && let Some(s) = &g.cells[a].stroke.bottom
        {
            return s.clone();
        }
        let header = g.header_rows.min(g.rows);
        let body_end = g.rows - g.footer_rows.min(g.rows - header);
        if row == 0 {
            g.lines.top.clone()
        } else if row == g.rows {
            g.lines.bottom.clone()
        } else if row == header && header > 0 {
            g.lines.header.clone().or_else(|| g.lines.rows.clone())
        } else if row == body_end && body_end < g.rows {
            g.lines.footer.clone().or_else(|| g.lines.rows.clone())
        } else {
            g.lines.rows.clone()
        }
    }

    /// The stroke of the vertical line left of column `col` in row `row`.
    fn vline(&self, col: usize, row: usize) -> Option<Stroke> {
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
        if let Some(b) = right
            && let Some(s) = &g.cells[b].stroke.left
        {
            return s.clone();
        }
        if let Some(a) = left
            && let Some(s) = &g.cells[a].stroke.right
        {
            return s.clone();
        }
        if col == 0 {
            g.lines.left.clone()
        } else if col == ncols {
            g.lines.right.clone()
        } else {
            g.lines.columns.clone()
        }
    }

    fn draw_lines(&self, frame: &mut Frame, placed: &[Placed]) {
        let g = self.g;
        let ncols = g.cols.len();
        let col_edges = |x: usize| -> (Abs, Abs) { (self.xs[x], self.xs[x] + self.widths[x]) };
        // Horizontal lines: above each placed row, and below it where the
        // next row is not placed directly after it.
        let mut hsegs: Vec<(Abs, Abs, Abs, Stroke)> = Vec::new(); // y, x0, x1, stroke
        for (i, p) in placed.iter().enumerate() {
            let prev_adjacent = i > 0 && placed[i - 1].row + 1 == p.row && !p.cont_before;
            let mut edges: Vec<(Abs, usize)> = Vec::new();
            if !(prev_adjacent && g.row_gutter == 0.0) {
                edges.push((p.y, p.row));
            }
            edges.push((p.y + p.height, p.row + 1));
            for (y, boundary) in edges {
                let mut run: Option<(Abs, Abs, Stroke)> = None;
                for x in 0..ncols {
                    let (x0, x1) = col_edges(x);
                    // A line between two parts of a split row is the row line.
                    let stroke = if (boundary == p.row && p.cont_before)
                        || (boundary == p.row + 1 && p.cont_after)
                    {
                        g.lines.rows.clone()
                    } else {
                        self.hline(boundary, x)
                    };
                    // Where the table goes on in another region, its edge
                    // closes the part that stands here.
                    let inside = boundary > 0 && boundary < g.rows;
                    let stroke = if inside && i == 0 && boundary == p.row {
                        stroke.or_else(|| g.lines.top.clone())
                    } else if inside && i + 1 == placed.len() && boundary == p.row + 1 {
                        stroke.or_else(|| g.lines.bottom.clone())
                    } else {
                        stroke
                    };
                    match (&mut run, stroke) {
                        (Some((_, end, s)), Some(st)) if *s == st => {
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
        let mut vsegs: Vec<(Abs, Abs, Abs, Stroke)> = Vec::new(); // x, y0, y1, stroke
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
            for x in positions {
                let mut run: Option<(Abs, Abs, Stroke)> = None;
                for p in placed {
                    let stroke = self.vline(col, p.row);
                    let (y0, y1) = (p.y, p.y + p.height);
                    match (&mut run, stroke) {
                        (Some((_, end, s)), Some(st)) if *s == st && (*end - y0).abs() < 1e-6 => {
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
        for (y, x0, x1, s) in hsegs {
            frame.push(
                Point::new(x0, y),
                Item::Shape(Shape::line(Point::new(x1 - x0, 0.0), s)),
            );
        }
        for (x, y0, y1, s) in vsegs {
            frame.push(
                Point::new(x, y0),
                Item::Shape(Shape::line(Point::new(0.0, y1 - y0), s)),
            );
        }
    }
}
