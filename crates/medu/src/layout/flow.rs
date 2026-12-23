//! The flow: blocks one below the other, broken into regions.
//!
//! Spacing between blocks collapses the way it does in Typst: of two
//! adjacent weak spacings the stronger kind wins, and of two of the same
//! kind the larger; weak spacing vanishes at the start and end of a region.

use std::rc::Rc;
use std::sync::Arc;

use super::grid::{Body, GCell, GridInput, GridLines, layout_grid};
use super::inline::{halign_factor, layout_par};
use super::{Engine, Error, Regions, Result};
use crate::apart::{self, Edge};
use crate::frame::{
    ArtifactKind, Destination, Frame, Item, PathItem, Role, Shape, Tag, ellipse_path,
};
use crate::geom::{
    Abs, HAlign, Length, PT_PER_MM, Point, Sides, Size, Sizing, Spacing, Stroke, Transform, VAlign,
};
use crate::model::{self, Node};
use crate::numbering::Numbering;
use crate::style::Style;

/// Strong spacing: never collapses.
const STRONG: u8 = 0;
/// Weak spacing given by the document.
const WEAK: u8 = 1;
/// Spacing around blocks.
const BLOCK: u8 = 3;
/// Spacing between paragraphs.
const PAR: u8 = 4;
/// Spacing between the lines of a paragraph.
const LEADING: u8 = 5;

#[derive(Clone)]
enum FItem {
    Space {
        amount: Abs,
        weakness: u8,
    },
    Fr(f64),
    Frame {
        frame: Frame,
        x: f64,
        valign: VAlign,
    },
    /// Content over the page that takes no room.
    Placed {
        frame: Frame,
        x: f64,
        /// The vertical position in the region, or where the text is.
        y: Option<f64>,
        dx: crate::geom::Rel,
        dy: crate::geom::Rel,
        size: Abs,
    },
}

#[derive(Clone)]
struct Sticky {
    item_idx: usize,
    used: Abs,
    node_idx: usize,
}

struct Flow<'e, 'a, 'n> {
    nodes: &'n [&'n Node],
    style: Rc<Style>,
    /// How many regions stand side by side, and the width of all together.
    columns: usize,
    full_width: Abs,
    floats: Floats,
    /// Content that floats over all columns.
    wide: Vec<Wide>,
    /// Content that floats, as it was laid out.
    float_frames: std::collections::HashMap<usize, Rc<Float>>,
    /// Where the flow can be taken up again.
    snapshots: Vec<Snapshot>,
    /// The page that has to be laid out again.
    again: Option<usize>,
    /// The lines of notes that were laid out already.
    ready: std::collections::HashMap<u32, Rc<Vec<Frame>>>,
    /// How many of the items are frames.
    frames: usize,
    engine: &'e mut Engine<'a>,
    regions: Regions,
    /// Height taken in the current region.
    used: Abs,
    items: Vec<FItem>,
    out: Vec<Frame>,
    sticky: Option<Sticky>,
    no_migrate: bool,
    rollback: Option<usize>,
    /// Whether the previous block was a paragraph, for first line indents.
    after_par: bool,
    /// This is the body of a list item.
    attach: bool,
    max_width: Abs,
    /// Whether the regions are as high as they say: pages, not blocks that
    /// are as high as their content.
    body: bool,
    /// The footnotes of the region, if this flow is the body of a page.
    notes: Option<NoteArea>,
    /// The first node whose invisible marks have no place yet, and which
    /// nodes got marks since which one.
    marks_from: usize,
    marked: Vec<(usize, usize)>,
}

/// The footnotes at the foot of a region.
#[derive(Clone)]
struct NoteArea {
    /// The style of the notes.
    style: Rc<Style>,
    /// The space between the text and the line above the notes.
    clearance: Abs,
    /// The space above each note.
    gap: Abs,
    /// The notes of this region, as far as they stand in it.
    placed: Vec<Placed>,
    /// Notes, or what is left of them, that go to the next region.
    pending: Vec<Pending>,
    /// The height the notes take with the space and line above them.
    height: Abs,
    /// Room that notes leave for lines that must stay with the one that
    /// calls them.
    hold: Abs,
}

/// Content that floats to the top or bottom of a region.
#[derive(Clone)]
struct Float {
    frame: Frame,
    /// Where it stands across the region, from 0 to 1.
    x: f64,
    dx: crate::geom::Rel,
    dy: crate::geom::Rel,
    size: Abs,
    clearance: Abs,
    /// Top or bottom, if the document says so.
    side: Option<bool>,
    /// Whether it spans all columns.
    wide: bool,
}

/// The floating content of a region.
#[derive(Clone, Default)]
struct Floats {
    top: Vec<Rc<Float>>,
    bottom: Vec<Rc<Float>>,
    /// The height both take, with the space next to the text.
    height: Abs,
    /// Nodes whose content waits for the next region.
    queue: Vec<usize>,
    /// Nodes whose content has its place, here or in a region before.
    done: std::collections::HashSet<usize>,
}

impl Floats {
    fn is_empty(&self) -> bool {
        self.top.is_empty() && self.bottom.is_empty()
    }
}

/// Floating content over all columns of a page.
pub struct Wide {
    /// The page, counted from the first of the flow.
    pub page: usize,
    /// Whether it stands below the columns.
    bottom: bool,
    node: usize,
    float: Rc<Float>,
}

impl Wide {
    fn height(&self) -> Abs {
        self.float.frame.size.h + self.float.clearance
    }

    /// The heights that content above and below the columns takes.
    pub fn heights<'a>(all: impl Iterator<Item = &'a Self>) -> (Abs, Abs) {
        all.fold((0.0, 0.0), |(top, bottom), w| {
            if w.bottom {
                (top, bottom + w.height())
            } else {
                (top + w.height(), bottom)
            }
        })
    }

    /// Draws the content above or below columns that have this size with it.
    pub fn draw<'a>(
        all: impl Iterator<Item = &'a Self>,
        size: Size,
        at: Point,
        bottom: bool,
        into: &mut Frame,
    ) {
        let all: Vec<&Self> = all.collect();
        let (_, below) = Self::heights(all.iter().copied());
        let floats = all.iter().filter(|w| w.bottom == bottom).map(|w| &w.float);
        let y = if bottom { size.h - below } else { 0.0 };
        draw_floats(floats, size, Point::new(at.x, at.y + y), bottom, into);
    }
}

/// Draws floating content one below the other.
fn draw_floats<'a>(
    floats: impl Iterator<Item = &'a Rc<Float>>,
    size: Size,
    at: Point,
    bottom: bool,
    into: &mut Frame,
) {
    let mut y = at.y;
    for f in floats {
        if bottom {
            y += f.clearance;
        }
        let x = (size.w - f.frame.size.w) * f.x + f.dx.resolve(f.size, size.w);
        let dy = f.dy.resolve(f.size, size.h);
        into.push_frame(Point::new(at.x + x, y + dy), f.frame.clone());
        y += f.frame.size.h;
        if !bottom {
            y += f.clearance;
        }
    }
}

/// Whether a node shows nothing and takes no room.
pub fn invisible(node: &Node) -> bool {
    match node {
        Node::Mark(_) => true,
        Node::Counter(c) => c.hidden,
        Node::Cite(c) => c.show == model::CiteShow::None,
        Node::Par(p) => !p.text.0.is_empty() && p.text.0.iter().all(invisible),
        _ => false,
    }
}

/// The anchors of a node that shows nothing, the last one first.
pub fn anchors_of(info: &super::pages::DocInfo, node: &Node, out: &mut Vec<Arc<str>>) {
    match node {
        Node::Mark(m) => out.extend(info.mark_anchors.get(&m.serial.0).cloned()),
        Node::Counter(c) if c.label.is_some() => out.extend(
            info.counters
                .get(&c.serial.0)
                .map(|c| c.anchor.clone())
                .filter(|a| !a.is_empty()),
        ),
        Node::Par(p) => p.text.0.iter().for_each(|n| anchors_of(info, n, out)),
        _ => {}
    }
}

/// Whether a node floats over all columns.
fn floats_wide(node: &Node) -> bool {
    let wide = Some(model::FloatScope::Page);
    match node {
        Node::Place(p) => p.float && p.scope == wide,
        Node::Figure(f) => f.placement.is_some() && f.scope == wide,
        _ => false,
    }
}

/// The state of a flow before one of its nodes. Content that spans all
/// columns makes them lower from the start of its page, so the page is laid
/// out again from here.
struct Snapshot {
    node: usize,
    /// How many regions were done.
    region: usize,
    /// Whether nothing was in the region yet.
    clean: bool,
    regions: Regions,
    used: Abs,
    items: Vec<FItem>,
    frames: usize,
    sticky: Option<Sticky>,
    no_migrate: bool,
    after_par: bool,
    max_width: Abs,
    notes: Option<NoteArea>,
    floats: Floats,
    notes_placed: std::collections::HashSet<u32>,
    drawing_room: usize,
}

/// A note, or a part of one, at the foot of a region.
#[derive(Clone)]
struct Placed {
    /// The item that called it.
    item: usize,
    id: u32,
    frame: Frame,
}

/// A note that goes on in the next region.
#[derive(Clone)]
struct Pending {
    item: usize,
    id: u32,
    /// The first line that has no place yet.
    from: usize,
}

/// The marks in a frame that call footnotes.
fn note_marks(frame: &Frame, out: &mut Vec<u32>, depth: usize) {
    if depth > 256 {
        return;
    }
    for (_, item) in &frame.items {
        match item {
            Item::Note(id) => out.push(*id),
            Item::Group(group) => note_marks(&group.frame, out, depth + 1),
            _ => {}
        }
    }
}

impl Flow<'_, '_, '_> {
    fn has_frames(&self) -> bool {
        self.frames > 0
    }

    fn fresh(&self) -> bool {
        // After a space there is less room than in the next region.
        self.regions.fresh && !self.has_frames() && self.floats.is_empty() && self.used <= 1e-6
    }

    fn remaining(&self) -> Abs {
        self.regions.height
            - self.used
            - self.floats.height
            - self.notes.as_ref().map_or(0.0, |n| n.height)
    }

    /// The lines of a footnote: indent, number, text.
    fn note_lines(&mut self, id: u32) -> Result<Rc<Vec<Frame>>> {
        let Some(area) = &self.notes else {
            return Ok(Rc::default());
        };
        if let Some(lines) = self.ready.get(&id) {
            return Ok(lines.clone());
        }
        // The lines of notes are not counted.
        let style = area.style.with(|s| s.line_numbers = None);
        let info = self.engine.info;
        let Some(note) = info.footnotes.get(id as usize) else {
            return Ok(Rc::default());
        };
        let mut nodes = vec![
            Node::Space(Box::new(model::Space {
                amount: Spacing::Rel(crate::geom::Rel::em(1.0)),
                weak: false,
            })),
            Node::Span(Box::new(model::Span {
                text: model::Inline(vec![Node::Text(note.number.clone())]),
                kind: "super".into(),
                style: model::StyleProps::default().into(),
            })),
            Node::Space(Box::new(model::Space {
                amount: Spacing::Rel(crate::geom::Rel::em(0.05)),
                weak: true,
            })),
        ];
        nodes.extend(note.body.iter().cloned());
        let width = self.regions.width;
        let mut lines = self
            .engine
            .nested(|e| layout_par(e, &nodes, &style, width, true, false))?;
        if let Some(first) = lines.first_mut() {
            first.prepend(Point::ZERO, Item::Anchor(note.anchor.clone()));
        }
        let tags = self.engine.tag(Role::Note);
        tag_all(&mut lines, &tags);
        let lines = Rc::new(lines);
        if self.ready.len() < 100_000 {
            self.ready.insert(id, lines.clone());
        }
        Ok(lines)
    }

    /// The height of some lines of a note.
    fn note_height(&self, lines: &[Frame]) -> Abs {
        let leading = self
            .notes
            .as_ref()
            .map_or(0.0, |n| n.style.abs(n.style.leading));
        lines.iter().map(|l| l.size.h).sum::<Abs>() + leading * lines.len().saturating_sub(1) as f64
    }

    /// The height the notes called from `frame` need in this region so that
    /// each begins in it; a long one may go on in the next.
    fn note_need(&mut self, frame: &Frame) -> Result<Abs> {
        let Some(area) = &self.notes else {
            return Ok(0.0);
        };
        let mut first = area.placed.is_empty();
        let mut ids = Vec::new();
        note_marks(frame, &mut ids, 0);
        ids.sort_unstable();
        ids.dedup();
        let room = self.remaining() - frame.size.h - area.hold;
        let mut need = 0.0;
        for id in ids {
            if self.engine.notes_placed.contains(&id) {
                continue;
            }
            let lines = self.note_lines(id)?;
            let around = self.note_cost(0.0, first);
            first = false;
            let whole = around + self.note_height(&lines);
            if need + whole > room {
                return Ok(need + around + self.note_height(&lines[..lines.len().min(2)]));
            }
            need += whole;
        }
        Ok(need)
    }

    /// Sets the room that notes leave for lines that follow.
    fn hold(&mut self, h: Abs) {
        if let Some(area) = &mut self.notes {
            area.hold = h.max(0.0);
        }
    }

    /// What a note of height `h` adds to the area: the gap above it, and
    /// for the first note the clearance under the text.
    fn note_cost(&self, h: Abs, first: bool) -> Abs {
        let Some(area) = &self.notes else { return 0.0 };
        h + area.gap + if first { area.clearance } else { 0.0 }
    }

    /// Gives the notes called from the frame just pushed their place.
    fn take_notes(&mut self, ids: Vec<u32>, item: usize) -> Result<()> {
        for id in ids {
            if self.engine.notes_placed.insert(id) {
                self.place_note(Pending { item, id, from: 0 })?;
            }
        }
        Ok(())
    }

    /// Places as many lines of a note as there is room for. The rest, and all
    /// notes after it, go to the next region.
    fn place_note(&mut self, note: Pending) -> Result<()> {
        self.engine.tick()?;
        let lines = self.note_lines(note.id)?;
        let rest = &lines[note.from.min(lines.len())..];
        let Some(area) = &self.notes else {
            return Ok(());
        };
        let first = area.placed.is_empty();
        let around = self.note_cost(0.0, first);
        let mut count = rest.len();
        if self.regions.can_break {
            if area.pending.is_empty() {
                let room = self.remaining() - around - area.hold + 1e-6;
                let leading = area.style.abs(area.style.leading);
                let mut h = -leading;
                count = rest
                    .iter()
                    .take_while(|line| {
                        h += line.size.h + leading;
                        h <= room
                    })
                    .count();
                // No single line is left alone if it can be helped.
                if count + 1 == rest.len() && count > 2 {
                    count -= 1;
                }
                if count == 1 && rest.len() > 1 {
                    count = 0;
                }
                // In an empty region there is never more room than this.
                if first && self.used <= 0.0 {
                    count = count.max(1).min(rest.len());
                }
            } else {
                count = 0;
            }
        }
        let cost = around + self.note_height(&rest[..count]);
        let leading = area.style.abs(area.style.leading);
        let mut marks = Vec::new();
        if count > 0 {
            let frame = stack_lines(rest[..count].to_vec(), leading);
            note_marks(&frame, &mut marks, 0);
            if let Some(area) = &mut self.notes {
                area.height += cost;
                area.placed.push(Placed {
                    item: note.item,
                    id: note.id,
                    frame,
                });
            }
        }
        if count < rest.len()
            && let Some(area) = &mut self.notes
        {
            area.pending.push(Pending {
                from: note.from + count,
                ..note
            });
        }
        // Notes called from this note come after it.
        self.take_notes(marks, note.item)
    }

    /// Notes that found no room before open the area of the new region.
    fn carry_notes(&mut self) -> Result<()> {
        let pending = match &mut self.notes {
            Some(area) => std::mem::take(&mut area.pending),
            None => return Ok(()),
        };
        for note in pending {
            self.place_note(Pending { item: 0, ..note })?;
        }
        Ok(())
    }

    /// Takes back the notes of items that are removed from the region.
    fn drop_notes(&mut self, from_item: usize) {
        let Some(area) = &mut self.notes else {
            return;
        };
        let gone = area
            .placed
            .iter()
            .map(|n| (n.item, n.id))
            .chain(area.pending.iter().map(|n| (n.item, n.id)))
            .filter(|(item, _)| *item >= from_item);
        for (_, id) in gone {
            self.engine.notes_placed.remove(&id);
        }
        area.placed.retain(|n| n.item < from_item);
        area.pending.retain(|n| n.item < from_item);
        let heights: Vec<Abs> = area.placed.iter().map(|n| n.frame.size.h).collect();
        let total = heights
            .into_iter()
            .enumerate()
            .map(|(i, h)| self.note_cost(h, i == 0))
            .sum();
        if let Some(area) = &mut self.notes {
            area.height = total;
        }
    }

    /// Opens further regions as long as notes carried over and content that
    /// floats leave no room for a frame that would fit into an empty one.
    fn pass_notes(&mut self, h: Abs) -> Result<()> {
        while self.used <= 0.0
            && (self.notes.as_ref().is_some_and(|n| !n.placed.is_empty())
                || !self.floats.is_empty())
            && !self.fits(h)
            && h <= self.regions.height + 1e-6
            && self.regions.can_break
        {
            self.engine.tick()?;
            self.finish_region()?;
        }
        Ok(())
    }

    /// By how much the frames of a block and the notes they call are too high
    /// for their regions.
    fn notes_over(&mut self, frames: &[Frame]) -> Result<Abs> {
        let mut seen = std::collections::HashSet::new();
        let mut over: Abs = 0.0;
        let mut regions = self.child_regions();
        for (k, frame) in frames.iter().enumerate() {
            let mut first = k > 0 || self.notes.as_ref().is_some_and(|n| n.placed.is_empty());
            let mut ids = Vec::new();
            note_marks(frame, &mut ids, 0);
            let mut need = 0.0;
            for id in ids {
                if self.engine.notes_placed.contains(&id) || !seen.insert(id) {
                    continue;
                }
                let lines = self.note_lines(id)?;
                need += self.note_cost(self.note_height(&lines), first);
                first = false;
            }
            if need > 0.0 {
                // A long note can go on in the next region.
                let need = need.min(regions.height * 0.5);
                over = over.max(frame.size.h + need - regions.height);
            }
            regions = regions.next();
        }
        Ok(over)
    }

    /// Lays out a block that may go on in further regions. If it calls notes,
    /// it is made to leave room for them.
    fn broken(
        &mut self,
        lay: &dyn Fn(&mut Engine, Regions) -> Result<Vec<Frame>>,
    ) -> Result<Vec<Frame>> {
        let regions = self.child_regions();
        let mut frames = self.engine.nested(|e| lay(e, regions.clone()))?;
        if self.notes.is_none() || !regions.can_break {
            return Ok(frames);
        }
        let over = self.notes_over(&frames)?;
        if over <= 1e-6 {
            return Ok(frames);
        }
        let lower = |by: Abs| {
            let less = |h: Abs| (h - by).max(h * 0.1);
            Regions {
                height: less(regions.height),
                ahead: regions.ahead.less(by),
                rest: less(regions.rest),
                ..regions.clone()
            }
        };
        // The least that has to be kept free lies between these two.
        let (mut low, mut high) = (0.0, over);
        for step in 0..7 {
            // Blocks deep in each other are dear to lay out again and again;
            // then some room above the notes may stay empty.
            if step > 0 && self.engine.note_work > 100_000 {
                break;
            }
            let start = self.engine.ticks;
            let by = if step == 0 { high } else { (low + high) / 2.0 };
            let tried = self.engine.nested(|e| lay(e, lower(by)))?;
            let work = self.engine.ticks.wrapping_sub(start);
            self.engine.note_work = self.engine.note_work.saturating_add(work);
            if self.notes_over(&tried)? <= 1e-6 {
                high = by;
                frames = tried;
            } else if step == 0 {
                // Rows do not shrink evenly; what is left over is carried on.
                frames = tried;
                break;
            } else {
                low = by;
            }
            if high - low < 2.0 {
                break;
            }
        }
        Ok(frames)
    }

    fn fits(&self, h: Abs) -> bool {
        h <= self.remaining() + 1e-6
    }

    fn may_progress(&self) -> bool {
        Regions {
            fresh: self.fresh(),
            ..self.regions.clone()
        }
        .may_progress()
    }

    fn space(&mut self, amount: Abs, weakness: u8) {
        if weakness > STRONG {
            // Look back past strong spacing: weak spacing needs a block to
            // lean on, and merges with weak spacing that is already there.
            let mut keep = false;
            for item in self.items.iter_mut().rev() {
                match item {
                    FItem::Space {
                        amount: a,
                        weakness: w,
                    } if *w > STRONG => {
                        if weakness <= *w && (weakness < *w || amount > *a) {
                            self.used += amount - *a;
                            *a = amount;
                            *w = weakness;
                        }
                        return;
                    }
                    FItem::Space { .. } | FItem::Placed { .. } => {}
                    FItem::Fr(_) => return,
                    FItem::Frame { .. } => {
                        keep = true;
                        break;
                    }
                }
            }
            if !keep {
                return;
            }
        }
        self.items.push(FItem::Space { amount, weakness });
        self.used += amount;
    }

    /// Drops the last weak spacing if no block follows it.
    fn trim_trailing_weak(&mut self) {
        for i in (0..self.items.len()).rev() {
            match &self.items[i] {
                FItem::Space { amount, weakness } if *weakness > STRONG => {
                    self.used -= *amount;
                    self.items.remove(i);
                    break;
                }
                FItem::Space { .. } | FItem::Placed { .. } => {}
                FItem::Fr(_) | FItem::Frame { .. } => break,
            }
        }
    }

    /// Ends the current region and opens the next.
    fn finish_region(&mut self) -> Result<()> {
        let frame = self.build_region();
        self.out.push(frame);
        self.regions = self.regions.next();
        if self.body {
            // Shares of the height mean the page, whatever floats on it.
            self.regions.full = self.regions.rest;
        }
        self.used = 0.0;
        self.sticky = None;
        if self.again.is_some() {
            // This part is laid out again anyway.
            return Ok(());
        }
        self.carry_notes()?;
        self.wide_notes()?;
        for node in std::mem::take(&mut self.floats.queue) {
            self.float(node)?;
        }
        Ok(())
    }

    /// The notes called from content over all columns stand in the first.
    fn wide_notes(&mut self) -> Result<()> {
        if self.notes.is_none() || !self.out.len().is_multiple_of(self.columns) {
            return Ok(());
        }
        let page = self.out.len() / self.columns;
        let mut marks = Vec::new();
        for wide in self.wide.iter().filter(|w| w.page == page) {
            note_marks(&wide.float.frame, &mut marks, 0);
        }
        self.take_notes(marks, 0)
    }

    /// The space at the end of the region that vanishes if nothing follows.
    fn trailing_weak(&self) -> Abs {
        match self.items.last() {
            Some(FItem::Space { amount, weakness }) if *weakness > STRONG => *amount,
            _ => 0.0,
        }
    }

    /// Lays out content that floats.
    fn float_frame(&mut self, node: usize) -> Result<Rc<Float>> {
        if let Some(float) = self.float_frames.get(&node) {
            return Ok(float.clone());
        }
        let nodes = self.nodes;
        let style = self.style.clone();
        let wide = floats_wide(nodes[node]);
        let width = if wide {
            self.full_width
        } else {
            self.regions.width
        };
        let float = match nodes[node] {
            Node::Place(p) => {
                let align = p.align.unwrap_or(crate::geom::Align {
                    h: Some(HAlign::Center),
                    v: None,
                });
                let st = style.apply(&p.style);
                let st = match (p.style.align, align.h) {
                    (None, Some(h)) => st.with(|s| s.align = h),
                    _ => st,
                };
                let side = match align.v {
                    Some(VAlign::Top) => Some(false),
                    Some(VAlign::Bottom) => Some(true),
                    Some(_) => {
                        self.engine.warn(
                            "floating content stands at the top or the bottom; another vertical alignment is ignored".into(),
                        );
                        None
                    }
                    None => None,
                };
                let regions = Regions {
                    expand: false,
                    ..Regions::one(width, self.regions.full)
                };
                let frame = self
                    .engine
                    .nested(|e| layout_flow(e, &p.content.0, &st, regions))?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                Float {
                    frame,
                    x: align.h.unwrap_or_default().factor(st.rtl()),
                    dx: p.dx,
                    dy: p.dy,
                    size: st.size,
                    clearance: st.abs(p.clearance.unwrap_or(Length::em(1.5))).max(0.0),
                    side,
                    wide,
                }
            }
            Node::Figure(fig) => {
                let (frame, st) = self.figure_frame(fig, &style, width)?;
                Float {
                    x: halign_factor(&st),
                    frame,
                    dx: crate::geom::Rel::default(),
                    dy: crate::geom::Rel::default(),
                    size: st.size,
                    clearance: style.abs(fig.clearance.unwrap_or(Length::em(1.5))).max(0.0),
                    side: match fig.placement {
                        Some(model::FloatPlace::Top) => Some(false),
                        Some(model::FloatPlace::Bottom) => Some(true),
                        _ => None,
                    },
                    wide,
                }
            }
            _ => return Err(Error::Limit("this content cannot float".into())),
        };
        let float = Rc::new(float);
        self.float_frames.insert(node, float.clone());
        Ok(float)
    }

    /// Gives floating content its place at the top or bottom of this region,
    /// or of the page. If there is no room, it waits for the next one.
    fn float(&mut self, node: usize) -> Result<()> {
        if self.again.is_some()
            || self.floats.done.contains(&node)
            || self.wide.iter().any(|w| w.node == node)
            || self.floats.queue.contains(&node)
        {
            return Ok(());
        }
        // What was named first comes first.
        let page = self.out.len() / self.columns;
        let before = |w: &Wide| w.page > page && w.node < node;
        if !self.floats.queue.is_empty() || self.wide.iter().any(before) {
            self.floats.queue.push(node);
            return Ok(());
        }
        self.engine.tick()?;
        let float = self.float_frame(node)?;
        let wide = float.wide && self.columns > 1;
        let (page, column) = (self.out.len() / self.columns, self.out.len() % self.columns);
        let mut remaining = self.remaining() + self.trailing_weak();
        if wide {
            // The columns of the page share what is left.
            let others: Abs = self
                .regions
                .ahead
                .iter()
                .chain(std::iter::repeat(self.regions.rest))
                .take(self.columns - 1 - column)
                .sum();
            remaining = (remaining.max(0.0) + others) / self.columns as f64;
        }
        let gap = if self.has_frames() {
            float.clearance
        } else {
            0.0
        };
        let need = float.frame.size.h + gap;
        let notes = self.note_need(&float.frame)?;
        let touched = self.has_frames()
            || !self.floats.is_empty()
            || self.notes.as_ref().is_some_and(|n| !n.placed.is_empty())
            || (wide && (column > 0 || self.wide.iter().any(|w| w.page == page)));
        let progress = Regions {
            fresh: !touched,
            ..self.regions.clone()
        }
        .may_progress();
        if need + notes > remaining + 1e-6 && progress {
            self.floats.queue.push(node);
            return Ok(());
        }
        let bottom = float.side.unwrap_or_else(|| {
            // The half of the region it would be in without floating.
            let full = self.regions.full;
            let middle = (full - remaining + need / 2.0) / full;
            !middle.is_finite() || middle > 0.5
        });
        if wide {
            self.wide.push(Wide {
                page,
                bottom,
                node,
                float,
            });
            self.again = Some(page);
            return Ok(());
        }
        self.floats.done.insert(node);
        self.floats.height += float.frame.size.h + float.clearance;
        self.max_width = self.max_width.max(float.frame.size.w);
        let mut marks = Vec::new();
        if self.notes.is_some() {
            note_marks(&float.frame, &mut marks, 0);
        }
        if bottom {
            self.floats.bottom.push(float);
        } else {
            self.floats.top.push(float);
        }
        self.take_notes(marks, 0)
    }

    /// Whether floating content named so far has its place only in a region
    /// after this one.
    fn floats_wait(&self) -> bool {
        let page = self.out.len() / self.columns;
        !self.floats.queue.is_empty() || self.wide.iter().any(|w| w.page > page)
    }

    /// Remembers the state before a node, once for each region.
    fn snapshot(&mut self, node: usize) {
        let region = self.out.len();
        if self.snapshots.last().is_some_and(|s| s.region == region) {
            return;
        }
        // Only the last one before this page can still be of use.
        let start = region / self.columns * self.columns;
        if let Some(k) = self.snapshots.iter().rposition(|s| s.region < start) {
            self.snapshots.drain(..k);
        }
        self.snapshots.push(Snapshot {
            node,
            region,
            clean: self.items.is_empty()
                && self.floats.is_empty()
                && self.notes.as_ref().is_none_or(|n| n.placed.is_empty()),
            regions: self.regions.clone(),
            used: self.used,
            items: self.items.clone(),
            frames: self.frames,
            sticky: self.sticky.clone(),
            no_migrate: self.no_migrate,
            after_par: self.after_par,
            max_width: self.max_width,
            notes: self.notes.clone(),
            floats: self.floats.clone(),
            notes_placed: self.engine.notes_placed.clone(),
            drawing_room: self.engine.drawing_room,
        });
    }

    /// Goes back to before a page, which is lower now by the content that
    /// was the last to get its place over the columns. Returns the node to
    /// go on with.
    fn resume(&mut self, page: usize) -> Result<usize> {
        let start = page * self.columns;
        let k = self
            .snapshots
            .iter()
            .rposition(|s| s.region < start || (s.region == start && s.clean));
        let (Some(k), Some(by)) = (k, self.wide.last().map(Wide::height)) else {
            return Err(Error::Limit("layout does not settle".into()));
        };
        self.snapshots.truncate(k + 1);
        self.snapshots.drain(..k);
        let s = &mut self.snapshots[0];
        s.regions = s.regions.cut(start - s.region, self.columns, by);
        self.out.truncate(s.region);
        self.regions = s.regions.clone();
        self.used = s.used;
        self.items = s.items.clone();
        self.frames = s.frames;
        self.sticky = s.sticky.clone();
        self.no_migrate = s.no_migrate;
        self.after_par = s.after_par;
        self.max_width = s.max_width;
        self.notes = s.notes.clone();
        self.floats = s.floats.clone();
        self.engine.notes_placed = s.notes_placed.clone();
        self.engine.drawing_room = s.drawing_room;
        self.rollback = None;
        let (node, at_start) = (s.node, s.region == start);
        if at_start {
            self.wide_notes()?;
        }
        Ok(node)
    }

    fn build_region(&mut self) -> Frame {
        self.trim_trailing_weak();
        let items = std::mem::take(&mut self.items);
        self.frames = 0;
        let fr_total: f64 = items
            .iter()
            .map(|i| if let FItem::Fr(f) = i { *f } else { 0.0 })
            .sum();
        let aligned = items
            .iter()
            .any(|i| matches!(i, FItem::Frame { valign, .. } if *valign != VAlign::Top));
        let finite = self.regions.height.is_finite();
        let (notes, reserve) = match &mut self.notes {
            Some(area) => {
                let reserve = std::mem::take(&mut area.height);
                (std::mem::take(&mut area.placed), reserve)
            }
            None => (Vec::new(), 0.0),
        };
        let floats = std::mem::take(&mut self.floats.top);
        let low_floats = std::mem::take(&mut self.floats.bottom);
        self.floats.height = 0.0;
        let tall = |f: &Rc<Float>| f.frame.size.h + f.clearance;
        let above: Abs = floats.iter().map(tall).sum();
        let below: Abs = low_floats.iter().map(tall).sum();
        // What is not for the text.
        let taken = above + below + reserve;
        let anchored = items
            .iter()
            .any(|i| matches!(i, FItem::Placed { y: Some(_), .. }))
            || !low_floats.is_empty();
        let anchored = anchored && (self.body || !self.regions.can_break);
        // Space at the end does not push what stands at the foot further
        // down, nor does it make a piece higher than its region.
        let mut loose: Abs = items
            .iter()
            .rev()
            .take_while(|i| matches!(i, FItem::Space { .. } | FItem::Placed { .. }))
            .map(|i| match i {
                FItem::Space { amount, .. } => amount.max(0.0),
                _ => 0.0,
            })
            .sum();
        // Floating content keeps its distance from text only if there is any.
        if !items.iter().any(|i| matches!(i, FItem::Frame { .. })) {
            let next = low_floats.first().or(floats.last());
            loose += next.map_or(0.0, |f| f.clearance);
        }
        // Footnotes stand at the foot of the region.
        let height = if finite && (fr_total > 0.0 || aligned || anchored || !notes.is_empty()) {
            self.regions.height.max(self.used - loose + taken)
        } else {
            let natural = self.used + taken;
            if finite && self.regions.can_break {
                natural.min(self.regions.height.max(natural - loose))
            } else {
                natural
            }
        };
        let free = (height - self.used - taken).max(0.0);
        let width = if self.regions.expand && self.regions.width.is_finite() {
            self.regions.width
        } else {
            self.max_width.min(if self.regions.width.is_finite() {
                self.regions.width.max(self.max_width)
            } else {
                f64::INFINITY
            })
        };
        let mut frame = Frame::new(Size::new(width, height));
        let inner = height - taken;
        let size = Size::new(width, height);
        draw_floats(floats.iter(), size, Point::ZERO, false, &mut frame);
        let mut y = above;
        // Once a block is aligned lower, the blocks after it are too.
        let mut ruler = VAlign::Top;
        let fr_free = if fr_total > 0.0 { free } else { 0.0 };
        let align_free = free - fr_free;
        for item in items {
            match item {
                FItem::Space { amount, .. } => y += amount,
                FItem::Fr(f) => y += fr_free * f / fr_total,
                FItem::Placed {
                    frame: f,
                    x,
                    y: at,
                    dx,
                    dy,
                    size,
                } => {
                    let px = (width - f.size.w) * x + dx.resolve(size, width);
                    let py = match at {
                        Some(factor) => above + (inner - f.size.h) * factor,
                        None => y + align_free * ruler.factor(),
                    } + dy.resolve(size, inner);
                    frame.push_frame(Point::new(px, py), f);
                }
                FItem::Frame {
                    frame: f,
                    x,
                    valign,
                } => {
                    if valign.factor() > ruler.factor() {
                        ruler = valign;
                    }
                    let dx = (width - f.size.w).max(0.0) * x;
                    let dy = align_free * ruler.factor();
                    let h = f.size.h;
                    frame.push_frame(Point::new(dx, y + dy), f);
                    y += h;
                }
            }
        }
        let at = Point::new(0.0, height - reserve - below);
        draw_floats(low_floats.iter(), size, at, true, &mut frame);
        if let Some(area) = &self.notes
            && !notes.is_empty()
        {
            let st = &area.style;
            let mut y = height - reserve + area.clearance;
            let rule = model::Line {
                length: crate::geom::Rel {
                    ratio: 0.3,
                    length: Length::ZERO,
                },
                stroke: model::StrokeSpec::Line(model::StrokeParts {
                    thickness: Some(Length::em(0.05)),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let rule = layout_line(&rule, st, width);
            let x = if st.rtl() { width - rule.size.w } else { 0.0 };
            frame.push_frame(Point::new(x, y), rule);
            for Placed { frame: note, .. } in notes {
                y += area.gap;
                let h = note.size.h;
                frame.push_frame(Point::new(0.0, y), note);
                y += h;
            }
        }
        frame
    }

    /// Makes sure a frame of height `h` can be placed, moving to the next
    /// region if that helps. `need` is the height that has to fit so that
    /// what follows the frame is not torn from it. Returns `false` if the
    /// flow rolled back to an earlier block, which must then be laid out again.
    fn make_room(&mut self, h: Abs, need: Abs) -> Result<bool> {
        let mut moved = false;
        loop {
            self.pass_notes(h)?;
            let next_fits_need =
                self.regions.can_break && need <= self.regions.next_height() + 1e-6;
            let ok = self.fits(h) && (moved || self.fits(need) || !next_fits_need || self.fresh());
            if ok || !self.may_progress() {
                return Ok(true);
            }
            self.engine.tick()?;
            if !self.break_region()? {
                return Ok(false);
            }
            moved = true;
        }
    }

    /// Ends the region because something did not fit. A sticky block at the
    /// end of the region moves along; then `false` is returned.
    fn break_region(&mut self) -> Result<bool> {
        if let Some(st) = self.sticky.take()
            && !self.no_migrate
            && (st.used > 1e-6
                || self.items[..st.item_idx.min(self.items.len())]
                    .iter()
                    .any(|i| matches!(i, FItem::Frame { .. })))
        {
            self.items.truncate(st.item_idx);
            self.drop_notes(st.item_idx);
            self.frames = self
                .items
                .iter()
                .filter(|i| matches!(i, FItem::Frame { .. }))
                .count();
            self.used = st.used;
            self.finish_region()?;
            self.no_migrate = true;
            self.rollback = Some(st.node_idx);
            return Ok(false);
        }
        self.finish_region()?;
        Ok(true)
    }

    fn push_frame(
        &mut self,
        frame: Frame,
        x: f64,
        valign: VAlign,
        sticky: bool,
        node_idx: usize,
    ) -> Result<()> {
        if sticky {
            if self.sticky.is_none() {
                self.sticky = Some(Sticky {
                    item_idx: self.items.len(),
                    used: self.used,
                    node_idx,
                });
            }
        } else {
            self.sticky = None;
            self.no_migrate = false;
        }
        self.used += frame.size.h;
        self.max_width = self.max_width.max(frame.size.w);
        let mut marks = Vec::new();
        if self.notes.is_some() {
            note_marks(&frame, &mut marks, 0);
        }
        let mut frame = frame;
        let before = self.marks_before(node_idx).into_iter();
        frame
            .items
            .splice(..0, before.map(|a| (Point::ZERO, Item::Anchor(a))));
        self.items.push(FItem::Frame { frame, x, valign });
        self.frames += 1;
        self.take_notes(marks, self.items.len() - 1)
    }

    /// The invisible marks that stand before a node and have no place yet.
    /// They go with the first frame that follows them.
    fn marks_before(&mut self, node: usize) -> Vec<Arc<str>> {
        let from = self.marks_from;
        if from > node {
            return Vec::new();
        }
        self.marks_from = node + 1;
        let mut found = Vec::new();
        for n in self.nodes.get(from..node).unwrap_or_default() {
            if invisible(n) {
                anchors_of(self.engine.info, n, &mut found);
            }
        }
        if !found.is_empty() {
            self.marked.push((node, from));
        }
        found
    }

    /// Takes back the marks of nodes that are laid out again.
    fn forget_marks(&mut self, node: usize) {
        self.marks_from = self.marks_from.min(node);
        while let Some((_, from)) = self.marked.pop_if(|(at, _)| *at >= node) {
            self.marks_from = self.marks_from.min(from);
        }
    }

    /// Marks before a node that has no frame of its own, such as a column
    /// break or the end, stand where the content ends.
    fn place_marks(&mut self, node: usize) {
        let mut frame = Frame::new(Size::ZERO);
        for anchor in self.marks_before(node) {
            frame.push(Point::ZERO, Item::Anchor(anchor));
        }
        if !frame.items.is_empty() {
            self.items.push(FItem::Placed {
                frame,
                x: 0.0,
                y: None,
                dx: crate::geom::Rel::default(),
                dy: crate::geom::Rel::default(),
                size: self.style.size,
            });
        }
    }

    fn child_regions(&self) -> Regions {
        let regions = Regions {
            width: self.regions.width,
            height: self.remaining().max(0.0),
            fresh: self.fresh(),
            ..self.regions.clone()
        };
        if self.floats.queue.is_empty() || !regions.can_break {
            return regions;
        }
        // Content that waits takes its room from the regions that follow.
        // What spans all columns has the page laid out again anyway.
        let mut waiting = self
            .floats
            .queue
            .iter()
            .filter_map(|node| self.float_frames.get(node))
            .filter(|f| !f.wide || self.columns <= 1)
            .peekable();
        let heights = regions.ahead.iter().chain(std::iter::repeat(regions.rest));
        let mut taken = Vec::new();
        for height in heights {
            if waiting.peek().is_none() {
                break;
            }
            let mut by = 0.0;
            while let Some(f) =
                waiting.next_if(|f| by <= 0.0 || by + f.frame.size.h <= height + 1e-6)
            {
                by += f.frame.size.h + f.clearance;
            }
            taken.push(by);
        }
        regions.lower(&taken)
    }

    /// Places a block that cannot be split.
    fn single(
        &mut self,
        frame: Frame,
        style: &Style,
        above: (Abs, u8),
        below: (Abs, u8),
        sticky: bool,
        idx: usize,
    ) -> Result<()> {
        self.space(above.0, above.1);
        let h = frame.size.h;
        if !self.make_room(h, h)? {
            return Ok(());
        }
        self.push_frame(frame, halign_factor(style), style.valign, sticky, idx)?;
        self.space(below.0, below.1);
        Ok(())
    }

    /// Places a block that was laid out into several regions.
    fn multi(
        &mut self,
        frames: Vec<Frame>,
        style: &Style,
        below: (Abs, u8),
        sticky: bool,
        idx: usize,
    ) -> Result<()> {
        let count = frames.len();
        let mut skip_finish = false;
        for (k, frame) in frames.into_iter().enumerate() {
            if k == 0 && count > 1 && frame.is_empty() && frame.size.h == 0.0 {
                // Nothing fitted here: the block starts in the next region.
                if !self.break_region()? {
                    return Ok(());
                }
                skip_finish = true;
                continue;
            }
            if k > 0 && !std::mem::take(&mut skip_finish) {
                self.finish_region()?;
            }
            let h = frame.size.h;
            if k == 0 && count == 1 {
                if !self.make_room(h, h)? {
                    return Ok(());
                }
            } else {
                self.pass_notes(h)?;
            }
            self.push_frame(frame, halign_factor(style), style.valign, sticky, idx)?;
        }
        self.space(below.0, below.1);
        Ok(())
    }

    fn par(
        &mut self,
        nodes: &[Node],
        style: &Rc<Style>,
        [above, below]: [(Abs, u8); 2],
        role: Role,
        idx: usize,
    ) -> Result<()> {
        let indent = self.after_par && !style.first_line_indent.is_zero();
        let mut lines = layout_par(
            self.engine,
            nodes,
            style,
            self.regions.width,
            self.regions.expand,
            indent,
        )?;
        let tags = self.engine.tag(role);
        tag_all(&mut lines, &tags);
        self.lines(lines, style, above, below, idx)
    }

    /// Places the lines of a text, so that no single line is left alone at
    /// the end or the beginning of a page.
    fn lines(
        &mut self,
        lines: Vec<Frame>,
        style: &Rc<Style>,
        above: (Abs, u8),
        below: (Abs, u8),
        idx: usize,
    ) -> Result<()> {
        let leading = style.abs(style.leading);
        self.space(above.0, above.1);
        let len = lines.len();
        let h = |i: usize| lines.get(i).map_or(0.0, |f: &Frame| f.size.h);
        let orphans = len >= 2 && style.costs.orphan > 0.0;
        let widows = len >= 2 && style.costs.widow > 0.0;
        let (front_1, front_2, back_2, back_1) =
            (h(0), h(1), h(len.wrapping_sub(2)), h(len.wrapping_sub(1)));
        let needs: Vec<Abs> = (0..len)
            .map(|i| {
                if orphans && widows && len == 3 && i == 0 {
                    front_1 + leading + front_2 + leading + back_1
                } else if orphans && i == 0 {
                    front_1 + leading + front_2
                } else if widows && i + 2 == len && (i >= 2 || !orphans) {
                    back_2 + leading + back_1
                } else {
                    h(i)
                }
            })
            .collect();
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                self.space(leading, LEADING);
            }
            // A line and the notes it calls stay on one page.
            let follow = needs[i] - line.size.h;
            self.hold(follow);
            let notes = self.note_need(&line)?;
            self.hold(0.0);
            if !self.make_room(line.size.h + notes, needs[i] + notes)? {
                return Ok(());
            }
            self.hold(follow);
            self.push_frame(line, halign_factor(style), style.valign, false, idx)?;
            self.hold(0.0);
        }
        self.space(below.0, below.1);
        Ok(())
    }

    /// Places the lines of a formula, together or one by one.
    fn formula_lines(
        &mut self,
        lines: Vec<(Abs, Frame)>,
        breakable: bool,
        style: &Rc<Style>,
        above: (Abs, u8),
        below: (Abs, u8),
        idx: usize,
    ) -> Result<()> {
        self.space(above.0, above.1);
        // Spaces below zero would count for more than they are.
        let total: Abs = lines.iter().map(|(gap, f)| gap + f.size.h).sum();
        let full = self.regions.full;
        if !breakable && full.is_finite() && total > full + 0.5 {
            self.engine.warn(format!(
                "a formula is {:.0} pt higher than its page, and the rest is cut off; set \"breakable\": true so that its lines go on on the next page",
                total - full
            ));
        }
        if !breakable {
            if !self.make_room(total, total)? {
                return Ok(());
            }
            let mut whole = Frame::new(Size::new(0.0, total));
            let mut y = 0.0;
            for (gap, line) in lines {
                y += gap;
                whole.size.w = whole.size.w.max(line.size.w);
                let h = line.size.h;
                whole.push_frame(Point::new(0.0, y), line);
                y += h;
            }
            self.push_frame(whole, halign_factor(style), style.valign, false, idx)?;
        } else {
            for (gap, line) in lines {
                self.space(gap, LEADING);
                let h = line.size.h;
                if full.is_finite() && h > full + 0.5 {
                    self.engine.warn(format!(
                        "a line of a formula is {:.0} pt higher than its page, and the rest is cut off",
                        h - full
                    ));
                }
                if !self.make_room(h, h)? {
                    return Ok(());
                }
                self.push_frame(line, halign_factor(style), style.valign, false, idx)?;
            }
        }
        self.space(below.0, below.1);
        Ok(())
    }

    /// Places the lines of a heading, all together and with what follows.
    fn heading_lines(
        &mut self,
        lines: Vec<Frame>,
        st: &Rc<Style>,
        above: Abs,
        below: Abs,
        idx: usize,
    ) -> Result<()> {
        let leading = st.abs(st.leading);
        self.space(above, BLOCK);
        let total: Abs = lines.iter().map(|l| l.size.h).sum::<Abs>()
            + leading * lines.len().saturating_sub(1) as f64;
        // The notes of a title begin on its page.
        let mut notes = 0.0;
        for line in &lines {
            self.hold(total - line.size.h);
            notes += self.note_need(line)?;
        }
        self.hold(0.0);
        if !self.make_room(total + notes, total + notes)? {
            return Ok(());
        }
        let mut follow = total;
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                self.space(leading, LEADING);
                follow -= leading;
            }
            follow -= line.size.h;
            self.hold(follow);
            self.push_frame(line, halign_factor(st), st.valign, true, idx)?;
        }
        self.hold(0.0);
        self.space(below, BLOCK);
        Ok(())
    }

    /// A block of code, line by line.
    fn code(&mut self, c: &model::Code, style: &Rc<Style>, idx: usize) -> Result<()> {
        let st = super::inline::code_style(c, style).with(|s| {
            if c.style.justify.is_none() {
                s.justify = false;
            }
            s.first_line_indent = Length::ZERO;
        });
        let source = super::inline::code_lines(self.engine, c);
        let width = self.regions.width;
        let number = |i: usize| u64::from(c.first_line) + i as u64;
        let muted = st.with(|s| {
            s.color = crate::geom::Color::Luma(0.45, 1.0).into();
        });
        // Numbers stand to the right of a column as wide as the last one.
        let gap = st.size;
        let mut gutter = 0.0;
        if c.line_numbers {
            let last = Node::Text(number(source.len() - 1).to_string());
            let widest = layout_par(self.engine, &[last], &muted, f64::INFINITY, false, false)?;
            gutter = widest.first().map_or(0.0, |f| f.size.w) + gap;
            // Where there is no room for numbers and code, the code matters.
            if gutter > width * 0.5 {
                gutter = 0.0;
            }
        }
        let paragraph = self.engine.tag(Role::Paragraph);
        let mut tags = paragraph.clone();
        tags.extend(self.engine.tag(Role::Code));
        let leading = st.abs(st.leading);
        let marked: std::collections::HashSet<u64> =
            c.marked_lines.iter().map(|n| u64::from(*n)).collect();
        let yellow = crate::geom::Color::Rgb(1.0, 0.953, 0.749, 1.0);
        let mark = c.marked_fill.clone().unwrap_or(yellow.into());
        let mut frames = Vec::with_capacity(source.len());
        for (i, mut line) in source.into_iter().enumerate() {
            if line.is_empty() {
                // An empty line is as high as any other.
                line.push(("\u{200b}".into(), crate::highlight::Class::Plain));
            }
            let mut lines = layout_par(
                self.engine,
                &[Node::Pieces(line)],
                &st,
                width - gutter,
                self.regions.expand,
                false,
            )?;
            tag_all(&mut lines, &tags);
            let is_marked = marked.contains(&number(i));
            if gutter == 0.0 && !is_marked {
                frames.append(&mut lines);
                continue;
            }
            for (k, line) in lines.into_iter().enumerate() {
                let mut frame = Frame::new(Size::new(line.size.w + gutter, line.size.h));
                frame.baseline = line.baseline;
                if is_marked {
                    let size = Size::new(frame.size.w, line.size.h + leading);
                    let at = Point::new(0.0, -leading / 2.0);
                    frame.push(at, Item::Shape(Shape::rect(size, mark.clone())));
                }
                if gutter > 0.0 && k == 0 {
                    let text = Node::Text(number(i).to_string());
                    let set =
                        layout_par(self.engine, &[text], &muted, f64::INFINITY, false, false)?;
                    if let Some(mut n) = set.into_iter().next() {
                        n.tag(self.engine.tag(Role::Artifact(ArtifactKind::Decoration)));
                        let x = gutter - gap - n.size.w;
                        frame.push_frame(Point::new(x, line.baseline() - n.baseline()), n);
                    }
                }
                frame.push_frame(Point::new(gutter, 0.0), line);
                frames.push(frame);
            }
        }
        let above = spacing_of(c.above, &st);
        let below = spacing_of(c.below, &st);
        self.lines(frames, &st, above, below, idx)
    }

    fn node(&mut self, node: &Node, style: &Rc<Style>, idx: usize) -> Result<()> {
        let was_par = self.after_par;
        self.after_par = false;
        match node {
            // It is placed with what follows.
            n if invisible(n) => self.after_par = was_par,
            Node::Par(p) => {
                self.after_par = was_par;
                let st = style.apply(&p.style);
                let role = if self.engine.caption == Some(super::pages::node_id(p)) {
                    Role::Caption
                } else {
                    Role::Paragraph
                };
                let usual = (st.abs(st.par_spacing), PAR);
                let around = [p.above, p.below].map(|g| spacing_or(g, usual, style));
                self.par(&p.text.0, &st, around, role, idx)?;
                self.after_par = true;
            }
            n if n.is_inline() => {
                self.after_par = was_par;
                self.par(
                    std::slice::from_ref(n),
                    style,
                    [(style.abs(style.par_spacing), PAR); 2],
                    Role::Paragraph,
                    idx,
                )?;
                self.after_par = true;
            }
            Node::Heading(h) => {
                let (st, above, below) = heading_style(h, style);
                let mut nodes: Vec<Node> = Vec::new();
                if let Some(number) = self.engine.heading_number(h) {
                    nodes.push(Node::Text(number));
                    nodes.push(Node::Space(Box::new(model::Space {
                        amount: Spacing::Rel(crate::geom::Rel::em(0.3)),
                        weak: true,
                    })));
                }
                nodes.extend(h.text.0.iter().cloned());
                // Lines after the first begin where the title begins.
                let st = match nodes.first() {
                    Some(number @ Node::Text(_))
                        if nodes.len() > 1
                            && self.engine.heading_number(h).is_some()
                            && st.hanging_indent.is_zero()
                            && halign_factor(&st) == if st.rtl() { 1.0 } else { 0.0 } =>
                    {
                        let unbounded = Regions {
                            expand: false,
                            ..Regions::unbounded(f64::INFINITY)
                        };
                        let frame = layout_inline_block(
                            self.engine,
                            std::slice::from_ref(number),
                            &st,
                            unbounded,
                        )?;
                        let hang = frame.size.w + st.abs(Length::em(0.3));
                        st.with(|s| s.hanging_indent = Length::pt(hang))
                    }
                    _ => st,
                };
                let mut lines = layout_par(
                    self.engine,
                    &nodes,
                    &st,
                    self.regions.width,
                    self.regions.expand,
                    false,
                )?;
                if let Some(first) = lines.first_mut()
                    && let Some(anchor) = self.engine.heading_anchor(h)
                {
                    first.prepend(Point::ZERO, Item::Anchor(anchor));
                }
                let known = self.engine.info.literature.as_ref();
                let counters = &self.engine.info.counters;
                let title = super::pages::plain_text_with(&h.text.0, known, counters);
                let tags = self
                    .engine
                    .tag(Role::Heading(h.level.clamp(1, 6), title.into()));
                tag_all(&mut lines, &tags);
                self.heading_lines(lines, &st, above, below, idx)?;
            }
            Node::Title(t) => {
                let st = style.apply(&t.style).with(|s| {
                    if t.style.size.is_none() {
                        s.size = style.size * 1.7;
                    }
                    if t.style.weight.is_none() {
                        s.weight = 700;
                    }
                    if t.style.justify.is_none() {
                        s.justify = false;
                    }
                    if t.style.hyphenate.is_none() {
                        s.hyphenate = Some(false);
                    }
                });
                let text = t.text.as_ref().map_or(&[][..], |t| &t.0);
                let (width, expand) = (self.regions.width, self.regions.expand);
                let mut lines = layout_par(self.engine, text, &st, width, expand, false)?;
                let tags = self.engine.tag(Role::Title);
                tag_all(&mut lines, &tags);
                let space = |l: Option<Length>, default: f64| {
                    l.map_or(default * st.size, |l| l.at(style.size))
                };
                let (above, below) = (space(t.above, 1.125), space(t.below, 0.75));
                self.heading_lines(lines, &st, above, below, idx)?;
            }
            Node::Code(c) => self.code(c, style, idx)?,
            Node::Space(s) => match s.amount {
                Spacing::Rel(rel) => {
                    let amount = rel.resolve(style.size, self.regions.full);
                    self.space(amount, if s.weak { WEAK } else { STRONG });
                }
                Spacing::Fr(f) => {
                    if f > 0.0 {
                        self.trim_trailing_weak();
                        self.items.push(FItem::Fr(f));
                    }
                }
            },
            Node::Pagebreak(_) => {
                self.engine.warn(
                    "a page break inside another element is ignored; page breaks belong at the top level of the content".into(),
                );
            }
            Node::Colbreak(c) => {
                if self.regions.can_break && !(c.weak && !self.has_frames()) {
                    // Marks in front of the break belong in front of it.
                    self.place_marks(idx);
                    if self.engine.says_words {
                        let area = crate::frame::Area::Break;
                        let mut frame = Frame::new(Size::ZERO);
                        let tags = self.engine.tag(Role::Area(area.into()));
                        frame.push(
                            Point::ZERO,
                            Item::Group(crate::frame::Group {
                                frame: Frame::default(),
                                transform: Transform::IDENTITY,
                                clip: None,
                                tags,
                                effect: None,
                            }),
                        );
                        self.items.push(FItem::Placed {
                            frame,
                            x: 0.0,
                            y: None,
                            dx: crate::geom::Rel::default(),
                            dy: crate::geom::Rel::default(),
                            size: self.style.size,
                        });
                    }
                    self.finish_region()?;
                }
            }
            Node::Block(b) => {
                let st = style.apply(&b.style);
                let st = match b.spacing {
                    Some(sp) => st.with(|s| s.par_spacing = sp),
                    None => st,
                };
                let above = spacing_of(b.above, style);
                let below = spacing_of(b.below, style);
                self.space(above.0, above.1);
                let frames = self.broken(&|e, regions| layout_block(e, b, &st, regions))?;
                self.multi(frames, &st, below, b.sticky, idx)?;
            }
            Node::Pad(p) => {
                let st = style.apply(&p.style);
                let sp = (st.abs(Length::em(1.2)), PAR);
                let around = [p.above, p.below].map(|g| spacing_or(g, sp, style));
                let nodes: Vec<&Node> = p.content.0.iter().collect();
                self.pad(&nodes, p.padding, &st, around, None, idx)?;
            }
            Node::Columns(c) => {
                let st = style.apply(&c.style);
                let above = spacing_of(c.above, style);
                let below = spacing_of(c.below, style);
                self.space(above.0, above.1);
                let frames = self.broken(&|e, regions| layout_columns(e, c, &st, regions))?;
                self.multi(frames, &st, below, false, idx)?;
            }
            Node::Flush(_) => {
                self.after_par = was_par;
                while self.floats_wait() && self.regions.can_break && self.again.is_none() {
                    self.engine.tick()?;
                    self.finish_region()?;
                }
            }
            Node::Place(p) if p.float => {
                self.after_par = was_par;
                self.float(idx)?;
            }
            Node::Place(p) => {
                if p.scope.is_some() || p.clearance.is_some() {
                    self.engine.warn(
                        "`scope` and `clearance` only matter for content with \"float\": true"
                            .into(),
                    );
                }
                // The paragraph before and after are neighbours as before.
                self.after_par = was_par;
                let st = style.apply(&p.style);
                let align = p.align.unwrap_or_default();
                let regions = Regions {
                    expand: false,
                    ..Regions::one(self.regions.width, self.regions.full)
                };
                let was = std::mem::replace(&mut self.engine.is_placed, true);
                let frames = self
                    .engine
                    .nested(|e| layout_flow(e, &p.content.0, &st, regions));
                self.engine.is_placed = was;
                let frame = frames?.into_iter().next().unwrap_or_default();
                let mut marks = Vec::new();
                if self.notes.is_some() {
                    note_marks(&frame, &mut marks, 0);
                }
                self.items.push(FItem::Placed {
                    frame,
                    x: align.h.unwrap_or_default().factor(st.rtl()),
                    y: align.v.map(VAlign::factor),
                    dx: p.dx,
                    dy: p.dy,
                    size: st.size,
                });
                self.take_notes(marks, self.items.len() - 1)?;
            }
            Node::Move(_) | Node::Rotate(_) | Node::Scale(_) | Node::Skew(_) | Node::Hide(_) => {
                let regions = self.child_regions();
                let (frame, st) = self
                    .engine
                    .nested(|e| layout_transformed(e, node, style, regions))?;
                let sp = (st.abs(Length::em(1.2)), PAR);
                self.single(frame, &st, sp, sp, false, idx)?;
            }
            Node::Fit(_) | Node::Choose(_) => {
                let regions = self.child_regions();
                let (frame, st) = self
                    .engine
                    .nested(|e| layout_fitted(e, node, style, regions))?;
                let sp = (st.abs(Length::em(1.2)), PAR);
                self.single(frame, &st, sp, sp, false, idx)?;
            }
            Node::Table(t) => {
                let st = style.apply(&t.style);
                let above = spacing_of(t.above, style);
                let below = spacing_of(t.below, style);
                self.space(above.0, above.1);
                let mut frames = if t.breakable {
                    self.broken(&|e, regions| layout_table(e, t, &st, regions))?
                } else {
                    let regions = Regions {
                        can_break: false,
                        height: f64::INFINITY,
                        ..self.child_regions()
                    };
                    self.engine.nested(|e| layout_table(e, t, &st, regions))?
                };
                if !t.grid {
                    let tags = self.engine.tag(Role::Table { rtl: st.rtl() });
                    tag_all(&mut frames, &tags);
                }
                // Links to the label of the table lead to where it starts.
                if let Some(label) = &t.label
                    && self.engine.info.labels.contains(label)
                    && let Some(first) = frames.iter_mut().find(|f| !f.is_empty())
                {
                    first.prepend(Point::ZERO, Item::Anchor(Arc::from(label.as_str())));
                }
                if t.breakable {
                    self.multi(frames, &st, below, false, idx)?;
                } else if let Some(frame) = frames.into_iter().next() {
                    self.single(frame, &st, above, below, false, idx)?;
                }
            }
            Node::List(_) | Node::Enum(_) | Node::Terms(_) => {
                let (props, tight, above, below) = match node {
                    Node::List(l) => (&l.style, l.tight, l.above, l.below),
                    Node::Enum(l) => (&l.style, l.tight, l.above, l.below),
                    Node::Terms(l) => (&l.style, l.tight, l.above, l.below),
                    _ => return Ok(()),
                };
                let st = style.apply(props);
                let usual = (st.abs(Length::em(1.2)), PAR);
                let above = spacing_or(above, usual, style);
                let below = spacing_or(below, usual, style);
                if tight && self.attach && was_par && above.1 == PAR {
                    // A tight list right after the text of its item belongs
                    // to that text: only a line's distance apart.
                    self.space(st.abs(st.leading), BLOCK);
                } else {
                    self.space(above.0, above.1);
                }
                let mut frames = self.broken(&|e, regions| layout_list(e, node, &st, regions))?;
                let tags = self.engine.tag(Role::List {
                    numbered: matches!(node, Node::Enum(_)),
                    rtl: st.rtl(),
                });
                tag_all(&mut frames, &tags);
                self.multi(frames, &st, below, false, idx)?;
            }
            Node::Stack(s) => {
                let st = style.apply(&s.style);
                let regions = self.child_regions();
                let frame = self.engine.nested(|e| layout_stack(e, s, &st, regions))?;
                let sp = (st.abs(Length::em(1.2)), PAR);
                let [above, below] = [s.above, s.below].map(|g| spacing_or(g, sp, style));
                self.single(frame, &st, above, below, false, idx)?;
            }
            Node::Line(l) => {
                let mut frame = layout_line(l, style, self.regions.width);
                self.engine.ornament(&mut frame, self.regions.width);
                let above = spacing_of(l.above, style);
                let below = spacing_of(l.below, style);
                self.single(frame, style, above, below, false, idx)?;
            }
            Node::Polygon(_) | Node::Curve(_) => {
                let regions = self.child_regions();
                let (above, below) = match node {
                    Node::Polygon(p) => (p.above, p.below),
                    Node::Curve(c) => (c.above, c.below),
                    _ => (None, None),
                };
                let mut frame = layout_outline(
                    self.engine,
                    node,
                    style,
                    Size::new(regions.width, regions.full),
                )?;
                self.engine.ornament(&mut frame, regions.width);
                let above = spacing_of(above, style);
                let below = spacing_of(below, style);
                self.single(frame, style, above, below, false, idx)?;
            }
            Node::Image(img) if img.pages.is_some() => {
                let ranges = img.pages.as_ref().map_or(&[][..], |p| &p.0);
                for page in self.engine.pdf_numbers(&img.src, ranges)? {
                    let one = model::Image {
                        page: Some(page),
                        pages: None,
                        ..(**img).clone()
                    };
                    self.node(&Node::Image(Box::new(one)), style, idx)?;
                }
            }
            Node::Image(img) => {
                let regions = self.child_regions();
                let height = if regions.full.is_finite() {
                    regions.full
                } else {
                    regions.height
                };
                let frame =
                    layout_image(self.engine, img, style, Size::new(regions.width, height))?;
                let st = match img.align {
                    Some(align) => style.apply(&model::StyleProps {
                        align: Some(align),
                        ..Default::default()
                    }),
                    None => style.clone(),
                };
                let above = spacing_of(img.above, style);
                let below = spacing_of(img.below, style);
                self.single(frame, &st, above, below, false, idx)?;
            }
            Node::Diagram(d, parsed) => {
                // A diagram too high for the page is made smaller, so that
                // what belongs with it, such as a heading, stays with it.
                let full = self.child_regions().full;
                let mut height = d.height;
                let src = self.engine.diagram(parsed)?;
                let stuck = self.stuck(spacing_of(d.above, style).0);
                if full.is_finite()
                    && matches!(d.height, Sizing::Auto)
                    && stuck + self.engine.less > 0.0
                {
                    let room = Size::new(self.regions.width, full);
                    let img = model::Image {
                        src: src.clone(),
                        width: d.width,
                        ..Default::default()
                    };
                    let own = layout_image(self.engine, &img, style, room)?.size.h;
                    let over = (own + stuck - full).max(0.0) + self.engine.less;
                    if over > 0.0 && over < full / 2.0 && over < own {
                        height = Sizing::Rel(crate::geom::Rel {
                            ratio: 0.0,
                            length: Length::pt(own - over),
                        });
                    }
                }
                let img = model::Image {
                    src,
                    width: d.width,
                    height,
                    fit: Some(model::ImageFit::Contain),
                    alt: d.alt.clone().or_else(|| parsed.words.clone()),
                    align: d.align,
                    above: d.above,
                    below: d.below,
                    ..Default::default()
                };
                self.node(&Node::Image(Box::new(img)), style, idx)?;
            }
            Node::Chart(chart) => {
                let width = self.child_regions().width;
                let frame = super::chart::layout_chart(self.engine, chart, style, width)?;
                let st = style.apply(&chart.style);
                let above = spacing_of(chart.above, style);
                let below = spacing_of(chart.below, style);
                self.single(frame, &st, above, below, false, idx)?;
            }
            Node::Equation(e, formula) => {
                let mut st = super::math::style_around(&e.style, style);
                if e.style.align.is_none() {
                    st = st.with(|s| s.align = HAlign::Center);
                }
                let width = self.child_regions().width;
                let above = spacing_of(e.above, style);
                let below = spacing_of(e.below, style);
                if (e.number_lines || e.breakable)
                    && let Some(lines) = equation_lines(self.engine, e, formula, &st, width)?
                {
                    return self.formula_lines(lines, e.breakable, &st, above, below, idx);
                }
                let frame = layout_equation(self.engine, e, formula, &st, width)?;
                let full = self.regions.full;
                if full.is_finite() && frame.size.h > full + 0.5 {
                    self.engine.warn(format!(
                        "a formula is {:.0} pt higher than its page, and the rest is cut off; divide it into several equations",
                        frame.size.h - full
                    ));
                }
                self.single(frame, &st, above, below, false, idx)?;
            }
            Node::Barcode(b, symbol) => {
                let width = self.child_regions().width;
                let frame = layout_barcode(self.engine, b, symbol, style, width)?;
                let st = match b.align {
                    Some(align) => style.apply(&model::StyleProps {
                        align: Some(align),
                        ..Default::default()
                    }),
                    None => style.clone(),
                };
                let above = spacing_of(b.above, style);
                let below = spacing_of(b.below, style);
                self.single(frame, &st, above, below, false, idx)?;
            }
            Node::Figure(fig) => self.figure(fig, style, idx)?,
            Node::Outline(o) => self.outline(o, style, idx)?,
            Node::Bibliography(b) => self.sources(b, style, idx)?,
            Node::Quote(q) => {
                // Quotes in a line were taken as text above.
                let st = style.apply(&q.style);
                let mark = || Node::Text("\"".into());
                // Only the paragraphs that get a mark are copied.
                let mut first: Option<Node> = None;
                let mut last: Option<Node> = None;
                let count = q.content.0.len();
                if q.quotes == Some(true) && count > 0 {
                    if let Node::Par(p) = &q.content.0[0] {
                        let mut p = p.clone();
                        p.text.0.insert(0, mark());
                        if count == 1 {
                            p.text.0.push(mark());
                        }
                        first = Some(Node::Par(p));
                    }
                    if count > 1
                        && let Node::Par(p) = &q.content.0[count - 1]
                    {
                        let mut p = p.clone();
                        p.text.0.push(mark());
                        last = Some(Node::Par(p));
                    }
                }
                let mut tail: Vec<Node> = Vec::new();
                if let Some(attribution) = &q.attribution {
                    tail.push(Node::Space(Box::new(model::Space {
                        amount: Spacing::Rel(crate::geom::Rel::em(0.9)),
                        weak: true,
                    })));
                    let mut text = vec![Node::Text("\u{2014} ".into())];
                    text.extend(attribution.0.iter().cloned());
                    tail.push(Node::Block(Box::new(model::Block {
                        content: model::Content(vec![Node::Par(Box::new(model::Par {
                            text: model::Inline(text),
                            ..Default::default()
                        }))]),
                        style: model::StyleProps {
                            align: Some(crate::geom::Align {
                                h: Some(crate::geom::HAlign::End),
                                v: None,
                            }),
                            ..Default::default()
                        }
                        .into(),
                        ..Default::default()
                    })));
                }
                let mut nodes: Vec<&Node> = q.content.0.iter().collect();
                if let Some(first) = &first {
                    nodes[0] = first;
                }
                if let Some(last) = &last {
                    nodes[count - 1] = last;
                }
                nodes.extend(tail.iter());
                let padding = Sides {
                    left: crate::geom::Rel::em(1.0),
                    right: crate::geom::Rel::em(1.0),
                    top: crate::geom::Rel::ZERO,
                    bottom: crate::geom::Rel::ZERO,
                };
                let above = spacing_or(q.above, (st.abs(Length::em(2.4)), BLOCK), style);
                let below = spacing_or(q.below, (st.abs(Length::em(1.8)), BLOCK), style);
                self.pad(&nodes, padding, &st, [above, below], Some(Role::Quote), idx)?;
            }
            Node::Rect(_) | Node::Ellipse(_) => {
                let (above, below) = match node {
                    Node::Rect(r) => (r.above, r.below),
                    Node::Ellipse(e) => (e.above, e.below),
                    _ => (None, None),
                };
                let regions = self.child_regions();
                let frame = self
                    .engine
                    .nested(|e| layout_shape(e, node, style, regions))?;
                let above = spacing_of(above, style);
                let below = spacing_of(below, style);
                self.single(frame, style, above, below, false, idx)?;
            }
            _ => {}
        }
        Ok(())
    }
}

impl Flow<'_, '_, '_> {
    /// Content with space around it; `st` is the style inside.
    fn pad(
        &mut self,
        nodes: &[&Node],
        padding: Sides<crate::geom::Rel>,
        st: &Rc<Style>,
        [above, below]: [(Abs, u8); 2],
        role: Option<Role>,
        idx: usize,
    ) -> Result<()> {
        self.space(above.0, above.1);
        let mut frames: Vec<Frame> = self.broken(&|e, regions| {
            let pad = padding.resolve(st.size, Size::new(regions.width, regions.full));
            let inner = shrink_regions(regions, pad);
            let frames = layout_flow_refs(e, nodes, st, inner, false)?;
            let count = frames.len();
            let mut leading = true;
            let padded = frames.into_iter().enumerate().map(|(k, f)| {
                // Empty pieces in front stay empty so the block can move on whole.
                leading = leading && k + 1 < count && f.is_empty();
                let mut f = pad_frame(f, pad);
                if leading {
                    f.size.h = 0.0;
                }
                f
            });
            Ok(padded.collect())
        })?;
        if let Some(role) = role {
            let tags = self.engine.tag(role);
            tag_all(&mut frames, &tags);
        }
        self.multi(frames, st, below, false, idx)?;
        Ok(())
    }

    /// A figure: content and caption, centred, kept together.
    fn figure(&mut self, fig: &model::Figure, style: &Rc<Style>, idx: usize) -> Result<()> {
        if fig.placement.is_some() {
            return self.float(idx);
        }
        if fig.scope.is_some() || fig.clearance.is_some() {
            self.engine
                .warn("`scope` and `clearance` only matter for figures with a `placement`".into());
        }
        let above = spacing_of(fig.above, style);
        let below = spacing_of(fig.below, style);
        let (mut frame, mut st) = self.figure_frame(fig, style, self.regions.width)?;
        // Diagrams leave room for the caption, and for a heading before.
        let full = self.child_regions().full;
        let over = frame.size.h + self.stuck(above.0) - full;
        if over > 0.0 && over < full / 2.0 && fig.content.0.iter().any(has_diagram) {
            let before = std::mem::replace(&mut self.engine.less, over);
            let again = self.figure_frame(fig, style, self.regions.width);
            self.engine.less = before;
            (frame, st) = again?;
        }
        self.single(frame, &st, above, below, false, idx)
    }

    /// The height of what must stay with the next block, with the space
    /// before that one.
    fn stuck(&self, above: Abs) -> Abs {
        match &self.sticky {
            Some(s) => (self.used - s.used).max(0.0) + above,
            None => 0.0,
        }
    }

    /// A figure with its caption, and the style it is aligned by.
    fn figure_frame(
        &mut self,
        fig: &model::Figure,
        style: &Rc<Style>,
        width: Abs,
    ) -> Result<(Frame, Rc<Style>)> {
        let st = style.apply(&fig.style);
        let st = if fig.style.align.is_none() {
            st.apply(&model::StyleProps {
                align: Some(crate::geom::Align {
                    h: Some(crate::geom::HAlign::Center),
                    v: None,
                }),
                ..Default::default()
            })
        } else {
            st
        };
        let known = self.engine.info.figures.get(&fig.serial.0);
        let mut nodes: Vec<&Node> = fig.content.0.iter().collect();
        let caption_nodes: Vec<Node>;
        if let Some(caption) = &fig.caption {
            let mut text: Vec<Node> = Vec::new();
            if let Some(prefix) = known.and_then(|k| k.prefix.as_ref()) {
                let separator = match st.lang.get(..2) {
                    Some("fr") => ".\u{a0}\u{2013} ",
                    Some("ru") => ". ",
                    _ => ": ",
                };
                text.push(Node::Text(format!("{prefix}{separator}")));
            }
            text.extend(caption.0.iter().cloned());
            let par = Node::Par(Box::new(model::Par {
                text: model::Inline(text),
                ..Default::default()
            }));
            let gap = Node::Space(Box::new(model::Space {
                amount: Spacing::Rel(crate::geom::Rel {
                    ratio: 0.0,
                    length: fig.gap.unwrap_or(Length::em(0.65)),
                }),
                weak: true,
            }));
            if fig.caption_position == Some(model::CaptionPosition::Top) {
                caption_nodes = vec![par, gap];
                nodes.splice(0..0, caption_nodes.iter());
            } else {
                caption_nodes = vec![gap, par];
                nodes.extend(caption_nodes.iter());
            }
        }
        let mut regions = self.child_regions();
        regions.width = width;
        regions.can_break = false;
        regions.height = f64::INFINITY;
        regions.expand = true;
        let anchor = known.map(|k| k.anchor.clone());
        // A drawing is described as a whole; a table or text speaks for
        // itself and is only kept together with its caption.
        let caption = fig
            .caption
            .as_ref()
            .map(|c| super::pages::plain_text(&c.0, self.engine.info.literature.as_ref()))
            .filter(|c| !c.trim().is_empty());
        let (drawn, alt) = match describe(&fig.content.0) {
            // Pictures that are all decoration, and no word about them.
            Drawing::Decoration if caption.is_none() => (false, None),
            Drawing::Decoration => (true, None),
            Drawing::Shown(alt) => (true, alt),
            Drawing::No => (false, None),
        };
        let role = if drawn {
            Role::Figure(alt.or(caption).map(Into::into))
        } else {
            Role::Part
        };
        let caption = nodes.iter().find_map(|n| match n {
            Node::Par(p)
                if fig.caption.is_some() && !fig.content.0.iter().any(|c| std::ptr::eq(c, *n)) =>
            {
                Some(super::pages::node_id(p))
            }
            _ => None,
        });
        let before = (self.engine.caption, self.engine.in_figure);
        self.engine.caption = caption;
        self.engine.in_figure = before.1 || drawn;
        let frames = self
            .engine
            .nested(|e| layout_flow_refs(e, &nodes, &st, regions, false));
        (self.engine.caption, self.engine.in_figure) = before;
        let tags = self.engine.tag(role);
        let mut frame = frames?.into_iter().next().unwrap_or_default();
        frame.tag(tags);
        if let Some(anchor) = anchor {
            frame.prepend(Point::ZERO, Item::Anchor(anchor));
        }
        Ok((frame, st))
    }

    /// A table of contents or a list of figures.
    fn outline(&mut self, o: &model::Outline, style: &Rc<Style>, idx: usize) -> Result<()> {
        let st = style.apply(&o.style);
        let info = self.engine.info;
        let title = match &o.title {
            Some(title) => title.0.clone(),
            None => vec![Node::Text(
                super::pages::word(&st.locale(), "contents").to_owned(),
            )],
        };
        let has_title = title
            .iter()
            .any(|n| !matches!(n, Node::Text(t) if t.is_empty()));
        if has_title {
            let heading = Node::Heading(Box::new(model::Heading {
                text: model::Inline(title),
                outlined: false,
                numbering: None,
                ..o.heading.0.as_deref().cloned().unwrap_or_default()
            }));
            self.node(&heading, style, idx)?;
        }
        let target = o.target.as_deref().unwrap_or("heading");
        let depth = o.depth.unwrap_or(u8::MAX);
        let entries: Vec<&super::pages::OutlineEntry> = info
            .outline
            .iter()
            .filter(|e| {
                e.outlined
                    && e.kind == target
                    && e.level <= depth
                    // A kind of figure may be called "heading" as well.
                    && e.figure == (target != "heading")
            })
            .collect();
        if entries.is_empty() {
            let what: String = target.chars().take(40).collect();
            self.engine.warn(format!(
                "a table of contents is empty: the document has no \"{what}\" for it"
            ));
        }
        let gap = st.abs(Length::em(0.5));
        let unbounded = Regions {
            expand: false,
            ..Regions::unbounded(f64::INFINITY)
        };
        // The numbers of a level share one column, as wide as the widest.
        let mut prefixes: Vec<Option<Frame>> = Vec::with_capacity(entries.len());
        let mut widths: Vec<Option<Abs>> = Vec::new();
        for entry in &entries {
            self.engine.tick()?;
            let frame = match &entry.number {
                Some(number) => Some(layout_inline_block(
                    self.engine,
                    &[Node::Text(number.clone())],
                    &st,
                    unbounded.clone(),
                )?),
                None => None,
            };
            let level = usize::from(entry.level.max(1)) - 1;
            if widths.len() <= level {
                widths.resize(level + 1, None);
            }
            if let Some(frame) = &frame {
                let inset = frame.size.w + gap;
                widths[level] = Some(widths[level].map_or(inset, |w: Abs| w.max(inset)));
            }
            prefixes.push(frame);
        }
        let fallback = st.abs(Length::em(1.2));
        let column = |level: usize| widths.get(level).copied().flatten().unwrap_or(fallback);
        let fill: Vec<Node> = match &o.fill {
            Some(fill)
                if fill
                    .0
                    .iter()
                    .all(|n| matches!(n, Node::Text(t) if t.is_empty())) =>
            {
                vec![Node::Space(Box::new(model::Space {
                    amount: Spacing::Fr(1.0),
                    weak: false,
                }))]
            }
            fill => {
                let content = match fill {
                    Some(fill) => fill.clone(),
                    None => model::Inline(vec![Node::Text(".".into())]),
                };
                vec![
                    Node::Text(" ".into()),
                    Node::Repeat(Box::new(model::Repeat {
                        content,
                        gap: Length::em(0.15),
                        ..Default::default()
                    })),
                    Node::Text(" ".into()),
                ]
            }
        };
        let leading = st.abs(st.leading);
        let width = self.regions.width;
        let plain = st.with(|s| {
            s.justify = false;
            s.first_line_indent = Length::ZERO;
            s.hanging_indent = Length::ZERO;
            s.align = HAlign::Start;
        });
        let contents = self.engine.element();
        for (entry, prefix) in entries.into_iter().zip(prefixes) {
            let level = usize::from(entry.level.max(1)) - 1;
            let base: Abs = match o.indent {
                Some(indent) => level as f64 * st.abs(indent),
                None => (0..level).map(column).sum(),
            };
            let hang = match (&prefix, o.indent) {
                (Some(p), Some(_)) => p.size.w + gap,
                (Some(p), None) => (p.size.w + gap).max(column(level)),
                (None, _) => 0.0,
            };
            let inset = (base + hang).min(width * 0.8).max(0.0);
            let page = self
                .engine
                .page_of(&entry.anchor)
                .unwrap_or_else(|| "0".into());
            let mut nodes = entry.body.clone();
            super::pages::set_page_numbers(&mut nodes, &mut |pattern| {
                self.engine.page_number_at(&entry.anchor, pattern)
            });
            nodes.extend(fill.iter().cloned());
            nodes.push(Node::Text(format!("\u{2060}{page}")));
            let to = self
                .engine
                .link_to(Destination::Label(entry.anchor.clone()));
            let linked = plain.with(|s| s.link = Some(to));
            let tags = vec![
                Tag {
                    id: contents,
                    role: Role::Contents,
                },
                Tag {
                    id: self.engine.element(),
                    role: Role::Entry(entry.level.clamp(1, 9)),
                },
            ];
            let lines = layout_par(self.engine, &nodes, &linked, width - inset, true, false)?;
            self.space(leading, BLOCK);
            let mut prefix = prefix;
            for (i, line) in lines.into_iter().enumerate() {
                if i > 0 {
                    self.space(leading, LEADING);
                }
                let mut row = Frame::new(Size::new(width, line.size.h));
                row.baseline = Some(line.baseline());
                if let Some(p) = prefix.take() {
                    let y = line.baseline() - p.baseline();
                    let x = if st.rtl() {
                        width - (inset - hang) - p.size.w
                    } else {
                        inset - hang
                    };
                    row.push_frame(Point::new(x, y), p);
                }
                let x = if st.rtl() { 0.0 } else { inset };
                row.push_frame(Point::new(x, 0.0), line);
                row.tag(tags.clone());
                if !self.make_room(row.size.h, row.size.h)? {
                    return Ok(());
                }
                self.push_frame(row, 0.0, plain.valign, false, idx)?;
            }
            self.space(leading, BLOCK);
        }
        Ok(())
    }
}

impl Flow<'_, '_, '_> {
    /// The list of works.
    fn sources(&mut self, b: &model::Bibliography, style: &Rc<Style>, idx: usize) -> Result<()> {
        let info = self.engine.info;
        let Some(literature) = &info.literature else {
            self.engine
                .warn(if self.engine.hidden {
                    "a bibliography in hidden content is left out, and citations do not find its sources".into()
                } else {
                    "a bibliography in a header or footer has no place and is left out".to_owned()
                });
            return Ok(());
        };
        let st = style.apply(&b.style);
        if let Some(heading) = super::pages::heading_of_sources(b, &info.lang) {
            self.node(&Node::Heading(Box::new(heading)), style, idx)?;
        }
        if literature.entries.is_empty() {
            self.engine.warn(
                "the bibliography is empty; works are listed when they are cited, or all with \"all\": true".into(),
            );
            return Ok(());
        }
        let numbered = literature.entries.iter().any(|e| !e.first.is_empty());
        // A style counts in lines; one is as far from the next as this.
        let line = st.abs(st.leading) + 0.66 * st.size;
        let pitch = line * literature.line_spacing.unwrap_or(1.0);
        let inner = st.with(|s| {
            s.first_line_indent = Length::ZERO;
            if literature.hanging && !numbered {
                s.hanging_indent = Length::em(1.5);
            }
            if literature.line_spacing.is_some() {
                s.leading = Length::pt((pitch - 0.66 * s.size).max(0.0));
            }
        });
        let mut firsts: Vec<[Node; 1]> = Vec::with_capacity(literature.entries.len());
        let mut texts: Vec<[Node; 1]> = Vec::with_capacity(literature.entries.len());
        for entry in &literature.entries {
            self.engine.tick()?;
            firsts.push([Node::Cited(entry.first.as_slice().into(), None)]);
            let text = Node::Cited(
                entry.runs.as_slice().into(),
                Some(super::cites::anchor(entry.work)),
            );
            texts.push([Node::Par(Box::new(model::Par {
                text: model::Inline(vec![text]),
                ..Default::default()
            }))]);
        }
        let spacing = match b.spacing {
            Some(s) => st.abs(s),
            None => match literature.entry_spacing {
                Some(lines) => inner.abs(inner.leading) + lines * pitch,
                None => st.abs(st.par_spacing),
            },
        };
        let gap = if numbered { 0.65 * st.size } else { 0.0 };
        // Numbers beside the text need room there, which only the page has.
        let mut out = 0.0_f64;
        if numbered && literature.in_margin && self.engine.depth == 0 {
            for first in &firsts {
                let wide = layout_par(self.engine, first, &inner, f64::INFINITY, false, false)?;
                out = wide.iter().fold(out, |o, f| o.max(f.size.w));
            }
            out += gap;
            if out + 12.0 > self.engine.beside {
                out = 0.0;
            }
        }
        self.space(st.abs(Length::em(1.2)), PAR);
        let rtl = st.rtl();
        let mut frames = self.broken(&|e, regions| {
            let mut cells = Vec::with_capacity(texts.len() * 2);
            for (y, (first, text)) in firsts.iter().zip(&texts).enumerate() {
                if numbered {
                    cells.push(list_cell(1, y, Body::Inline(first), &inner));
                }
                cells.push(list_cell(3, y, Body::Item(text, None), &inner));
            }
            let input = GridInput {
                cols: vec![
                    Sizing::Rel(crate::geom::Rel::pt(0.0)),
                    Sizing::Auto,
                    Sizing::Rel(crate::geom::Rel::pt(gap)),
                    Sizing::Fr(1.0),
                ],
                row_sizes: Vec::new(),
                rows: texts.len(),
                col_gutter: 0.0,
                row_gutter: spacing,
                apart: model::Apart::No,
                cells,
                header_rows: 0,
                footer_rows: 0,
                headers: Vec::new(),
                rules: super::grid::Rules::default(),
                repeat_header: false,
                repeat_footer: false,
                lines: GridLines::default(),
                width: None,
                font_size: st.size,
                serial: 0,
                role: super::grid::GridRole::List,
                rtl: st.rtl(),
            };
            let width = regions.width;
            let wider = Regions {
                width: width + out,
                ..regions
            };
            let frames = layout_grid(e, &input, wider)?;
            if out <= 0.0 {
                return Ok(frames);
            }
            let moved = frames.into_iter().map(|f| {
                let mut frame = Frame::new(Size::new(width, f.size.h));
                frame.baseline = f.baseline;
                frame.push_frame(Point::new(if rtl { 0.0 } else { -out }, 0.0), f);
                frame
            });
            Ok(moved.collect())
        })?;
        if let (Some(label), Some(first)) = (&b.label, frames.first_mut())
            && super::pages::heading_of_sources(b, &info.lang).is_none()
            && let Some(target) = info.targets.get(label)
        {
            first.prepend(Point::ZERO, Item::Anchor(target.anchor.clone()));
        }
        let tags = self.engine.tag(Role::List {
            numbered,
            rtl: st.rtl(),
        });
        tag_all(&mut frames, &tags);
        self.multi(frames, &st, (st.abs(Length::em(1.2)), PAR), false, idx)
    }
}

/// The spacing around a block: what the document says, or the default,
/// which gives way to any spacing that was asked for.
fn spacing_of(given: Option<Length>, style: &Style) -> (Abs, u8) {
    spacing_or(given, (style.abs(Length::em(1.2)), PAR), style)
}

/// The space given above or below a block, measured in the text around it,
/// or else what is usual there.
fn spacing_or(given: Option<Length>, usual: (Abs, u8), around: &Style) -> (Abs, u8) {
    given.map_or(usual, |l| (around.abs(l), BLOCK))
}

/// A picture in the space of `region`, sized as Typst sizes pictures.
fn layout_image(
    engine: &mut Engine,
    img: &model::Image,
    style: &Style,
    region: Size,
) -> Result<Frame> {
    use model::ImageFit;
    const MAX: Abs = 1.0e6;
    let picture = engine.picture_page(&img.src, img.page, img.fields)?;
    let Size { w: pw, h: ph } = picture.natural();
    let ratio = pw / ph;
    let fs = style.size;
    let base = |v: Abs| if v.is_finite() { v } else { 0.0 };
    let given_w = match img.width {
        Sizing::Rel(r) => Some(r.resolve(fs, base(region.w)).clamp(0.0, MAX)),
        _ => None,
    };
    let given_h = match img.height {
        Sizing::Rel(r) => Some(r.resolve(fs, base(region.h)).clamp(0.0, MAX)),
        _ => None,
    };
    let target = match (given_w, given_h) {
        (Some(w), Some(h)) => Size::new(w, h),
        (Some(w), None) => Size::new(w, (w / ratio).min(region.h)),
        (None, Some(h)) => Size::new((h * ratio).min(region.w), h),
        (None, None) => {
            // Its own size, made smaller until it fits.
            let natural = Size::new(pw * 72.0 / picture.dpi, ph * 72.0 / picture.dpi);
            let scale = (region.w / natural.w).min(region.h / natural.h).min(1.0);
            let scale = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            };
            Size::new(natural.w * scale, natural.h * scale)
        }
    };
    let target = Size::new(target.w.clamp(0.0, MAX), target.h.clamp(0.0, MAX));
    let mut frame = Frame::new(target);
    if target.w <= 0.0 || target.h <= 0.0 {
        return Ok(frame);
    }
    let fit = img.fit.unwrap_or(ImageFit::Cover);
    let wide = ratio > target.w / target.h;
    let fitted = match fit {
        ImageFit::Stretch => target,
        _ if wide == (fit == ImageFit::Contain) => Size::new(target.w, target.w / ratio),
        _ => Size::new(target.h * ratio, target.h),
    };
    frame.push(
        Point::new((target.w - fitted.w) / 2.0, (target.h - fitted.h) / 2.0),
        Item::picture(crate::frame::ImageItem {
            picture,
            size: fitted,
            smooth: img.scaling != Some(model::ImageScaling::Pixelated),
            alt: img.alt.clone(),
        }),
    );
    if fit == ImageFit::Cover && (fitted.w > target.w + 1e-6 || fitted.h > target.h + 1e-6) {
        frame.clip(
            &Sides::splat(None),
            Sides::splat(0.0),
            crate::geom::Corners::splat(0.0),
        );
    }
    if !engine.in_figure {
        // A picture with an empty description is decoration.
        let tags = engine.tag(match img.alt.as_deref().map(str::trim) {
            Some("") => Role::Artifact(ArtifactKind::Decoration),
            alt => Role::Figure(alt.map(Into::into)),
        });
        frame.tag(tags);
    }
    Ok(frame)
}

/// Says of all parts of an element what they belong to.
fn tag_all(frames: &mut [Frame], tags: &[Tag]) {
    for frame in frames {
        frame.tag(tags.to_vec());
    }
}

/// Lays out a code to scan.
fn layout_barcode(
    engine: &mut Engine,
    b: &model::Barcode,
    symbol: &crate::barcode::Symbol,
    style: &Style,
    region: Abs,
) -> Result<Frame> {
    const MAX: Abs = 1.0e5;
    // Sizes usual for reading from close by: 0.42 mm for the squares of a QR
    // code, 0.33 mm for the thinnest bar.
    // ITF-14 stands on cartons and is larger by the rules of GS1.
    let squares = symbol.height == Some(symbol.width) || b.shape == model::BarcodeShape::Rectangle;
    let natural = if squares {
        1.2
    } else if symbol.bearers {
        0.495 * PT_PER_MM
    } else {
        0.935
    };
    let base = if region.is_finite() { region } else { 0.0 };
    let given =
        |r: Option<crate::geom::Rel>| r.map(|r| r.resolve(style.size, base).clamp(0.0, MAX));
    // People read what the bars say below them.
    let labelled = symbol.height.is_none()
        && b.show_value
            .unwrap_or(symbol.has_digits() || symbol.bearers);
    let (left, right, above) = if b.quiet {
        symbol.quiet
    } else if labelled {
        symbol.overhang()
    } else {
        (0, 0, 0)
    };
    let across = (symbol.width + left + right) as f64;
    let width = given(b.width)
        // The height of a square code gives its width as well.
        .or_else(|| {
            let high = symbol.height? + 2 * above;
            given(b.height).map(|h| h * across / high as f64)
        })
        .unwrap_or_else(|| (across * natural).min(region));
    let module = width / across;
    let height = match symbol.height {
        Some(h) => (h + 2 * above) as f64 * module,
        None => given(b.height).unwrap_or(if symbol.bearers { 32.0 } else { 20.0 } * PT_PER_MM),
    };
    let shown = labelled && width > 0.0 && height > 0.0;
    let mut texts = Vec::new();
    let mut high = height;
    let mut shorter = 0.0;
    if shown {
        let mut size = if symbol.has_digits() {
            shorter = (5.0 * module).min(height / 2.0);
            11.0 * module
        } else {
            style.size.min(10.0)
        };
        let mut at = |engine: &mut Engine, size: Abs| -> Result<Abs> {
            let st = Rc::new(style.clone()).with(|s| {
                s.size = size;
                s.align = HAlign::Start;
                s.smart_quotes = model::SmartQuotes::Off;
                s.hyphenate = Some(false);
                // It stands there as the bars say it, whatever is around.
                s.dir = Some(crate::geom::Dir::Ltr);
                s.case = model::Case::None;
                s.smallcaps = false;
                s.ligatures = false;
                s.features = std::sync::Arc::from([]);
            });
            texts.clear();
            let mut widest: Abs = 0.0;
            for (middle, text) in &symbol.below {
                // It is one line, whatever stands in it.
                let text = text.replace(' ', "\u{a0}");
                let regions = Regions {
                    expand: false,
                    ..Regions::unbounded(f64::INFINITY)
                };
                let frame = layout_inline_block(engine, &[Node::Text(text)], &st, regions)?;
                widest = widest.max(frame.size.w);
                let x = (left as f64 + middle) * module - frame.size.w / 2.0;
                texts.push((x, frame));
            }
            Ok(widest)
        };
        let widest = at(engine, size)?;
        if !symbol.has_digits() && widest > width {
            size *= width / widest;
            at(engine, size)?;
        }
        let base = height - shorter
            + if symbol.has_digits() {
                module
            } else {
                0.3 * size
            };
        for (x, frame) in &mut texts {
            // Figures are about two thirds of the size high.
            let y = base + 0.67 * size - frame.baseline();
            high = high.max(base + 0.95 * size);
            *x = x.max(0.0);
            frame.translate(Point::new(*x, y));
        }
    }
    let mut frame = Frame::new(Size::new(width, high));
    if width > 0.0 && height > 0.0 {
        if let Some(paint) = &b.background {
            let back = Shape::rect(frame.size, paint.clone());
            frame.push(Point::ZERO, Item::Shape(back));
        }
        let at = Point::new(left as f64 * module, above as f64 * module);
        let path = symbol.path(at, module, height, shorter);
        engine.spend(std::mem::size_of_val(path.as_slice()))?;
        let black = crate::paint::Paint::Solid(crate::geom::Color::BLACK);
        frame.push(
            Point::ZERO,
            Item::Shape(Shape {
                path,
                fill: Some(b.color.clone().unwrap_or(black)),
                even_odd: false,
                stroke: None,
            }),
        );
    }
    for (_, text) in texts {
        frame.push_frame(Point::ZERO, text);
    }
    if !engine.in_figure {
        let tags = engine.tag(match b.alt.as_deref().map(str::trim) {
            Some("") => Role::Artifact(ArtifactKind::Decoration),
            alt => Role::Figure(Some(alt.unwrap_or(&symbol.words).into())),
        });
        frame.tag(tags);
    }
    Ok(frame)
}

/// A formula of its own: in the middle of the column, its number at the end
/// of the line.
fn layout_equation(
    engine: &mut Engine,
    e: &model::Equation,
    formula: &crate::math::Formula,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Frame> {
    let known = engine.info.equations.get(&e.serial.0).cloned();
    let mut body = super::math::block(
        engine,
        formula,
        style,
        e.style.font.as_ref().map(|f| f.0.as_slice()),
    )?;
    let words = e.alt.as_deref().unwrap_or(&formula.words);
    let tags = engine.tag(Role::Formula(words.into()));
    body.tag(tags);
    too_wide(engine, body.size.w, width);
    let number = equation_number(engine, known.as_ref(), style, width)?;
    let room = number.as_ref().map_or(0.0, |n| n.size.w);
    let lines = matches!(&formula.body, crate::math::Math::Table(t) if t.lines);
    let reach = (0.0, body.size.w);
    let mut frame = beside(body, reach, number, room, lines, style, width);
    if let Some(known) = known {
        frame.prepend(Point::ZERO, Item::Anchor(known.anchor));
    }
    Ok(frame)
}

fn too_wide(engine: &mut Engine, formula: Abs, width: Abs) {
    if width.is_finite() {
        engine.overflow = engine.overflow.max(formula - width);
    }
    if width.is_finite() && formula > width + 0.5 && !engine.trying {
        engine.warn(format!(
            "a formula is {:.0} pt wider than its column; break it into lines with \\\\",
            formula - width
        ));
    }
}

/// The lines of a formula one by one, each with its number and the space
/// before it. `None` if it has only one and that is nothing special.
fn equation_lines(
    engine: &mut Engine,
    e: &model::Equation,
    formula: &crate::math::Formula,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Option<Vec<(Abs, Frame)>>> {
    let fonts = e.style.font.as_ref().map(|f| f.0.as_slice());
    let lines = match super::math::lines(engine, formula, style, fonts)? {
        Some(lines) if !lines.is_empty() => lines,
        _ if e.number_lines => {
            let frame = super::math::block(engine, formula, style, fonts)?;
            vec![super::math::SetLine {
                gap: 0.0,
                reach: (0.0, frame.size.w),
                frame,
            }]
        }
        _ => return Ok(None),
    };
    let words = e.alt.as_deref().unwrap_or(&formula.words);
    let tags = engine.tag(Role::Formula(words.into()));
    let mut known: Vec<Option<super::pages::HeadingInfo>> = if e.number_lines {
        let known = engine.info.equation_lines.get(&e.serial.0);
        known.into_iter().flatten().cloned().map(Some).collect()
    } else {
        // The number of the whole stands at its last line.
        let mut known = vec![None; lines.len() - 1];
        known.push(engine.info.equations.get(&e.serial.0).cloned());
        known
    };
    known.resize(lines.len(), None);
    if let Some(line) = lines.first() {
        too_wide(engine, line.frame.size.w, width);
    }
    let mut numbers = Vec::with_capacity(lines.len());
    for known in &known {
        numbers.push(equation_number(engine, known.as_ref(), style, width)?);
    }
    // All lines leave the same room, so that they stay aligned.
    let room = numbers.iter().flatten().map(|n| n.size.w);
    let room = room.fold(0.0, f64::max);
    let mut out = Vec::with_capacity(lines.len());
    for ((set, known), number) in lines.into_iter().zip(known).zip(numbers) {
        let (gap, mut line) = (set.gap, set.frame);
        line.tag(tags.clone());
        let mut frame = beside(line, set.reach, number, room, false, style, width);
        if let Some(known) = known {
            frame.prepend(Point::ZERO, Item::Anchor(known.anchor));
        }
        out.push((gap, frame));
    }
    Ok(Some(out))
}

fn equation_number(
    engine: &mut Engine,
    known: Option<&super::pages::HeadingInfo>,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Option<Frame>> {
    let Some(number) = known.and_then(|k| k.number.clone()) else {
        return Ok(None);
    };
    let line = [Node::Text(number)];
    let st = style.with(|s| s.align = HAlign::Start);
    let regions = Regions {
        expand: false,
        ..Regions::unbounded(width)
    };
    let mut number = layout_inline_block(engine, &line, &st, regions)?;
    let tags = engine.tag(Role::Label);
    number.tag(tags);
    Ok(Some(number))
}

/// A formula and its number at the end of the line. `room` is how wide
/// numbers are, 0 without any; `lines` says that the number belongs to
/// several lines.
fn beside(
    body: Frame,
    reach: (Abs, Abs),
    number: Option<Frame>,
    room: Abs,
    lines: bool,
    style: &Rc<Style>,
    width: Abs,
) -> Frame {
    let size = body.size;
    let mut frame = Frame::new(Size::new(size.w, size.h));
    frame.baseline = body.baseline;
    if room <= 0.0 {
        frame.push_frame(Point::ZERO, body);
        return frame;
    }
    let gap = 0.5 * style.size;
    let full = if width.is_finite() {
        width
    } else {
        size.w + 2.0 * (room + gap)
    };
    // The formula stands in the middle of the column, or of what the
    // number leaves if that is too narrow.
    let free = full - room - gap;
    let mut x = (full - size.w) * halign_factor(style);
    let rtl = style.rtl();
    x = if rtl {
        x.max(room + gap)
    } else {
        x.min(free - size.w)
    };
    let base = body.baseline();
    let crowded = size.w > free;
    if crowded {
        x = ((full - size.w) * halign_factor(style)).max(0.0);
    }
    let (mut top, mut at, mut height) = (0.0, 0.0, 0.0);
    if let Some(number) = &number {
        let (from, to) = (x + reach.0, x + reach.1);
        let taken = if rtl { from < room + gap } else { to > free };
        at = if crowded && taken {
            // No room beside it: the number goes below.
            size.h + gap
        } else if lines {
            (size.h - number.size.h) / 2.0
        } else {
            base - number.baseline()
        };
        if at < 0.0 {
            top = -at;
            at = 0.0;
        }
        height = at + number.size.h;
    }
    frame.size = Size::new(full, (top + size.h).max(height));
    frame.baseline = Some(top + base);
    frame.push_frame(Point::new(x, top), body);
    if let Some(number) = number {
        let nx = if rtl { 0.0 } else { full - number.size.w };
        frame.push_frame(Point::new(nx, at), number);
    }
    frame
}

/// What the content of a figure is for those who cannot see it.
enum Drawing {
    /// Text or a table, which speak for themselves.
    No,
    /// Pictures that are all marked as decoration.
    Decoration,
    /// Something drawn, and how its pictures are described.
    Shown(Option<String>),
}

/// Whether a node is a diagram that chooses its size itself.
fn has_diagram(node: &Node) -> bool {
    matches!(node, Node::Diagram(d, _) if matches!(d.height, Sizing::Auto))
}

fn describe(nodes: &[Node]) -> Drawing {
    let (mut drawn, mut decoration, mut table) = (false, false, false);
    let mut words: Vec<&str> = Vec::new();
    let mut charts: Vec<String> = Vec::new();
    let mut picture = |alt: Option<&'_ str>| match alt.map(str::trim) {
        Some("") => decoration = true,
        _ => drawn = true,
    };
    super::pages::walk(nodes, &mut |n| match n {
        Node::Image(i) => {
            picture(i.alt.as_deref());
            words.extend(i.alt.as_deref().map(str::trim).filter(|w| !w.is_empty()));
        }
        Node::Barcode(b, symbol) => {
            let alt = b.alt.as_deref().unwrap_or(&symbol.words);
            picture(Some(alt));
            words.extend(Some(alt.trim()).filter(|w| !w.is_empty()));
        }
        Node::Diagram(d, parsed) => {
            let alt = d.alt.as_deref().or(parsed.words.as_deref());
            picture(alt);
            words.extend(alt.map(str::trim).filter(|w| !w.is_empty()));
        }
        Node::Chart(chart) => {
            let own = chart.words();
            let alt = chart.alt.as_deref().unwrap_or(&own).trim();
            picture(Some(alt));
            charts.extend(Some(alt.to_owned()).filter(|w| !w.is_empty()));
        }
        Node::Rect(_) | Node::Ellipse(_) => {
            picture(None);
        }
        Node::Line(_) | Node::Polygon(_) | Node::Curve(_) => picture(None),
        Node::Table(t) if !t.grid => table = true,
        _ => {}
    });
    words.extend(charts.iter().map(String::as_str));
    // What is written in it or beside it is a part of what it shows.
    let texts = if drawn {
        super::pages::phrases(nodes)
    } else {
        Vec::new()
    };
    words.extend(texts.iter().map(String::as_str));
    match (table, drawn, decoration) {
        (false, true, _) => Drawing::Shown((!words.is_empty()).then(|| words.join("; "))),
        (false, false, true) => Drawing::Decoration,
        _ => Drawing::No,
    }
}

/// The style and the spacing above and below a heading.
pub fn heading_style(h: &model::Heading, style: &Rc<Style>) -> (Rc<Style>, Abs, Abs) {
    let scale = match h.level {
        1 => 1.4,
        2 => 1.2,
        _ => 1.0,
    };
    let st = style.apply(&h.style);
    let st = st.with(|s| {
        if h.style.size.is_none() {
            s.size = style.size * scale;
        }
        if h.style.weight.is_none() {
            s.weight = 700;
        }
        if h.style.justify.is_none() {
            s.justify = false;
        }
        if h.style.hyphenate.is_none() {
            s.hyphenate = Some(false);
        }
    });
    let above = match h.above {
        Some(l) => l.at(style.size),
        // Measured in the heading's own size, scaled back so that a heading
        // of default size has the spacing in the surrounding size.
        None => st.size / scale * if h.level == 1 { 1.8 } else { 1.44 },
    };
    let below = match h.below {
        Some(l) => l.at(style.size),
        None => st.size / scale * 0.75,
    };
    (st, above, below)
}

/// Lays out blocks into the regions. At least one frame is returned.
pub fn layout_flow(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    layout_flow_with(engine, nodes, style, regions, false)
}

/// Lays out the blocks of a list item: a tight list that follows a
/// paragraph stays close to it.
pub fn layout_item_flow(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    layout_flow_with(engine, nodes, style, regions, true)
}

fn layout_flow_with(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    regions: Regions,
    attach: bool,
) -> Result<Vec<Frame>> {
    let refs: Vec<&Node> = nodes.iter().collect();
    layout_flow_refs(engine, &refs, style, regions, attach)
}

/// Lays out the body of pages: the flow that gives footnotes their place
/// at the foot of the region they are called from.
pub fn layout_body_flow(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    regions: Regions,
    columns: (usize, Abs),
) -> Result<(Vec<Frame>, Vec<Wide>)> {
    let refs: Vec<&Node> = nodes.iter().collect();
    let notes = (!engine.info.footnotes.is_empty()).then(|| NoteArea {
        style: style.with(|s| {
            s.size = style.size * 0.85;
            s.leading = Length::em(0.5);
            s.first_line_indent = Length::ZERO;
            s.hanging_indent = Length::ZERO;
            s.align = HAlign::Start;
        }),
        clearance: style.abs(Length::em(1.0)),
        gap: style.abs(Length::em(0.5)),
        placed: Vec::new(),
        pending: Vec::new(),
        height: 0.0,
        hold: 0.0,
    });
    let kind = Kind {
        attach: false,
        body: true,
        columns,
    };
    run_flow(engine, &refs, style, regions, kind, notes)
}

/// Lays out blocks that live in different places. Headings and figures
/// are known by where they are in the document, so they are never copied.
pub fn layout_flow_refs(
    engine: &mut Engine,
    nodes: &[&Node],
    style: &Rc<Style>,
    regions: Regions,
    attach: bool,
) -> Result<Vec<Frame>> {
    let kind = Kind {
        attach,
        body: false,
        columns: (1, regions.width),
    };
    run_flow(engine, nodes, style, regions, kind, None).map(|(frames, _)| frames)
}

/// What a flow is the content of.
struct Kind {
    /// The body of a list item.
    attach: bool,
    /// The body of pages.
    body: bool,
    /// How many regions stand side by side, and how wide they are together.
    columns: (usize, Abs),
}

fn run_flow(
    engine: &mut Engine,
    nodes: &[&Node],
    style: &Rc<Style>,
    regions: Regions,
    kind: Kind,
    notes: Option<NoteArea>,
) -> Result<(Vec<Frame>, Vec<Wide>)> {
    let columns = kind.columns.0.max(1);
    let mut flow = Flow {
        nodes,
        style: style.clone(),
        columns,
        full_width: kind.columns.1,
        floats: Floats::default(),
        wide: Vec::new(),
        float_frames: std::collections::HashMap::new(),
        snapshots: Vec::new(),
        again: None,
        ready: std::collections::HashMap::new(),
        body: kind.body,
        notes,
        attach: kind.attach,
        engine,
        regions,
        used: 0.0,
        items: Vec::new(),
        frames: 0,
        out: Vec::new(),
        sticky: None,
        no_migrate: false,
        rollback: None,
        after_par: false,
        max_width: 0.0,
        marks_from: 0,
        marked: Vec::new(),
    };
    let has_wide = columns > 1 && nodes.iter().any(|n| floats_wide(n));
    let mut i = 0;
    let mut rollbacks = 0usize;
    loop {
        if let Some(page) = flow.again.take() {
            i = flow.resume(page)?;
            flow.forget_marks(i);
            rollbacks = 0;
        }
        if has_wide {
            flow.snapshot(i);
        }
        if i >= nodes.len() {
            // Notes and floating content that found no room on the last page
            // get further ones.
            let waiting =
                flow.floats_wait() || flow.notes.as_ref().is_some_and(|n| !n.pending.is_empty());
            if !waiting {
                flow.place_marks(nodes.len());
                break;
            }
            flow.engine.tick()?;
            if flow.out.len() > flow.engine.limits.max_pages * 16 + 64 {
                return Err(Error::Limit(
                    "the footnotes and floating content need too many pages".into(),
                ));
            }
            flow.finish_region()?;
            continue;
        }
        flow.engine.tick()?;
        flow.node(nodes[i], style, i)?;
        if flow.again.is_some() {
            continue;
        }
        if let Some(j) = flow.rollback.take() {
            rollbacks += 1;
            if rollbacks > nodes.len() * 2 + 8 {
                return Err(Error::Limit("layout does not settle".into()));
            }
            i = j;
            flow.forget_marks(i);
            continue;
        }
        if flow.out.len() > flow.engine.limits.max_pages * 8 + 64 {
            return Err(Error::Limit(format!(
                "the content needs more than {} pages",
                flow.engine.limits.max_pages
            )));
        }
        i += 1;
    }
    let frame = flow.build_region();
    flow.out.push(frame);
    Ok((flow.out, flow.wide))
}

/// Lays out text as one block: its lines stacked with leading.
pub fn layout_inline_block(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Frame> {
    let lines = layout_par(engine, nodes, style, regions.width, regions.expand, false)?;
    Ok(stack_lines(lines, style.abs(style.leading)))
}

fn stack_lines(lines: Vec<Frame>, leading: Abs) -> Frame {
    let width = lines.iter().map(|l| l.size.w).fold(0.0, f64::max);
    let mut frame = Frame::new(Size::new(width, 0.0));
    let mut y = 0.0;
    let count = lines.len();
    for (i, line) in lines.into_iter().enumerate() {
        if i == 0 {
            frame.baseline = Some(line.baseline());
        }
        let h = line.size.h;
        frame.push_frame(Point::new(0.0, y), line);
        y += h;
        if i + 1 < count {
            y += leading;
        }
    }
    frame.size.h = y;
    frame
}

fn shrink_regions(r: Regions, inset: Sides<Abs>) -> Regions {
    Regions {
        width: (r.width - inset.horizontal()).max(0.0),
        height: (r.height - inset.vertical()).max(0.0),
        full: (r.full - inset.vertical()).max(0.0),
        ahead: r.ahead.less(inset.vertical()),
        rest: (r.rest - inset.vertical()).max(1.0),
        ..r
    }
}

/// Sets content in columns. Each frame that comes back is the set of columns
/// of one region.
fn layout_columns(
    engine: &mut Engine,
    c: &model::Columns,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    let count = c.count.clamp(1, 16);
    if !regions.width.is_finite() {
        // There is no width to share out.
        return layout_flow(engine, &c.content.0, style, regions);
    }
    let gutter = c
        .gutter
        .unwrap_or(crate::geom::Rel {
            ratio: 0.04,
            length: Length::ZERO,
        })
        .resolve(style.size, regions.width)
        .clamp(0.0, regions.width);
    let width = ((regions.width - gutter * (count - 1) as f64) / count as f64).max(1.0);
    let columns = |height: Abs, rest: Abs| Regions {
        width,
        height,
        full: height,
        ahead: super::Ahead::new(std::iter::repeat_n(height, count - 1)),
        more: regions.can_break,
        rest,
        can_break: count > 1 || regions.can_break,
        fresh: regions.fresh,
        expand: true,
    };
    let finite = regions.height.is_finite();
    let rest = regions.next_height();
    let mut chosen = if finite {
        Regions {
            ahead: super::Ahead::new(
                std::iter::repeat_n(regions.height, count - 1).chain(
                    regions
                        .ahead
                        .iter()
                        .flat_map(|h| std::iter::repeat_n(h, count)),
                ),
            ),
            ..columns(regions.height, regions.rest)
        }
    } else {
        Regions {
            fresh: regions.fresh,
            ..Regions::unbounded(width)
        }
    };
    // Without a height to fill, the columns can only be made equally high.
    let balance = (c.balance || !finite) && count > 1 && !engine.balancing;
    // Columns in these columns are balanced once it is known how high these
    // are; balancing them in every trial would multiply the work.
    let nested = balance && {
        let mut found = false;
        super::pages::walk(&c.content.0, &mut |n| {
            found |= matches!(n, Node::Columns(_));
        });
        found
    };
    let refs: Vec<&Node> = c.content.0.iter().collect();
    let lay = |engine: &mut Engine, r: Regions| {
        let kind = Kind {
            attach: false,
            body: false,
            columns: (count, regions.width),
        };
        run_flow(engine, &refs, style, r, kind, None)
    };
    let trial = |engine: &mut Engine, r: Regions| {
        let before = std::mem::replace(&mut engine.balancing, true);
        let out = lay(engine, r);
        engine.balancing = before;
        out
    };
    let (mut frames, mut wide) = if nested {
        trial(engine, chosen.clone())?
    } else {
        lay(engine, chosen.clone())?
    };
    // The height of what spans the columns of a set.
    let around = |wide: &[Wide], set: usize| {
        let (top, bottom) = Wide::heights(wide.iter().filter(|w| w.page == set));
        top + bottom
    };

    // Look for the smallest height at which the content still fits into
    // the same sets of columns.
    let sets = frames.len().div_ceil(count);
    let fits = |tried: &[Frame], wide: &[Wide], middle: Abs| {
        let around = around(wide, sets - 1);
        tried.len() <= sets * count
            && tried
                .iter()
                .skip((sets - 1) * count)
                .all(|f| f.size.h + around <= middle + 0.01)
    };
    let mut high = f64::INFINITY;
    if balance && sets <= 2 {
        let last = &frames[(sets - 1) * count..];
        let total: Abs =
            last.iter().map(|f| f.size.h).sum::<Abs>() + around(&wide, sets - 1) * count as f64;
        high = if !finite {
            total
        } else if sets == 1 {
            regions.height
        } else {
            rest
        };
        let mut low = (total / count as f64 * 0.9).min(high);
        for _ in 0..12 {
            if high - low < 0.5 {
                break;
            }
            let middle = (low + high) / 2.0;
            // The regions after the columns are no use here: what does
            // not fit must show as one frame too many.
            let r = if sets == 1 {
                columns(middle, middle)
            } else {
                columns(regions.height, middle)
            };
            let r = Regions {
                more: true,
                can_break: true,
                ..r
            };
            let (tried, around) = trial(engine, r.clone())?;
            if fits(&tried, &around, middle) {
                (frames, wide) = (tried, around);
                chosen = r;
                high = middle;
            } else {
                low = middle;
            }
        }
    }
    if nested {
        let (last, around) = lay(engine, chosen)?;
        if sets > 2 || fits(&last, &around, high) {
            (frames, wide) = (last, around);
        }
    }
    let sets = frames.len().div_ceil(count);

    let rtl = style.rtl();
    let mut out = Vec::with_capacity(sets);
    let mut frames = frames.into_iter().peekable();
    while frames.peek().is_some() {
        let columns: Vec<Frame> = frames.by_ref().take(count).collect();
        let wide = || wide.iter().filter(|w| w.page == out.len());
        let (above, below) = Wide::heights(wide());
        let tallest = columns.iter().map(|f| f.size.h).fold(0.0, f64::max);
        let size = Size::new(regions.width, above + tallest + below);
        let mut set = Frame::new(size);
        Wide::draw(wide(), size, Point::ZERO, false, &mut set);
        Wide::draw(wide(), size, Point::ZERO, true, &mut set);
        for (i, frame) in columns.into_iter().enumerate() {
            let place = if rtl { count - 1 - i } else { i };
            set.push_frame(Point::new(place as f64 * (width + gutter), above), frame);
        }
        out.push(set);
    }
    if engine.says_words && count > 1 {
        let area = crate::frame::Area::Columns {
            count,
            width,
            gap: gutter,
            long: out.len() > 1,
        };
        let tags = engine.tag(Role::Area(area.into()));
        tag_all(&mut out, &tags);
    }
    Ok(out)
}

/// The smallest upright rectangle around an area under a transformation:
/// how far it has to be moved to start at the origin, and its size.
fn bounds(size: Size, ts: Transform) -> (Point, Size) {
    let corners = [
        Point::ZERO,
        Point::new(size.w, 0.0),
        Point::new(0.0, size.h),
        Point::new(size.w, size.h),
    ]
    .map(|p| ts.apply(p));
    let fold = |f: fn(f64, f64) -> f64, v: fn(&Point) -> f64| {
        corners.iter().skip(1).map(v).fold(v(&corners[0]), f)
    };
    let (x0, y0) = (fold(f64::min, |p| p.x), fold(f64::min, |p| p.y));
    let (x1, y1) = (fold(f64::max, |p| p.x), fold(f64::max, |p| p.y));
    (Point::new(-x0, -y0), Size::new(x1 - x0, y1 - y0))
}

/// Lays out content that is moved, turned, scaled, slanted or hidden.
/// Returns the frame and the style it is aligned by.
fn layout_transformed(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<(Frame, Rc<Style>)> {
    let (content, props) = match node {
        Node::Move(n) => (&n.content.0, &n.style),
        Node::Rotate(n) => (&n.content.0, &n.style),
        Node::Scale(n) => (&n.content.0, &n.style),
        Node::Skew(n) => (&n.content.0, &n.style),
        Node::Hide(n) => (&n.content.0, &n.style),
        _ => return Ok((Frame::new(Size::ZERO), style.clone())),
    };
    let st = style.apply(props);
    // Heights given as a share refer to the room around.
    let room = |width: Abs| Regions {
        expand: false,
        full: regions.full,
        ..Regions::unbounded(width)
    };
    let lay = |engine: &mut Engine, width: Abs| -> Result<Frame> {
        Ok(layout_flow(engine, content, &st, room(width))?
            .into_iter()
            .next()
            .unwrap_or_default())
    };
    // Content that was set to find out its size.
    let mut natural: Option<Frame> = None;
    let (transform, origin, reflow) = match node {
        Node::Hide(_) => {
            let before = std::mem::replace(&mut engine.hidden, true);
            let frame = lay(engine, regions.width);
            engine.hidden = before;
            let mut frame = frame?;
            frame.hide();
            return Ok((frame, st));
        }
        Node::Move(m) => {
            let mut frame = lay(engine, regions.width)?;
            let base = |v: Abs| if v.is_finite() { v } else { 0.0 };
            frame.translate(Point::new(
                m.dx.resolve(st.size, base(regions.width)),
                m.dy.resolve(st.size, base(regions.full)),
            ));
            return Ok((frame, st));
        }
        Node::Rotate(r) => (
            Transform::rotate(crate::geom::Angle(r.angle.0.rem_euclid(360.0))),
            r.origin,
            r.reflow,
        ),
        Node::Skew(s) => (Transform::skew(s.ax, s.ay), s.origin, s.reflow),
        Node::Scale(s) => {
            // A size to reach needs the natural size, and then holds for the
            // content as it was set for that.
            let reaches = |r: Option<crate::geom::Rel>| r.is_some_and(|r| !r.length.is_zero());
            if reaches(s.x) || reaches(s.y) {
                natural = Some(lay(engine, regions.width)?);
            }
            let size = natural.as_ref().map_or(Size::ZERO, |f| f.size);
            let factor = |amount: crate::geom::Rel, size: Abs| {
                let length = st.abs(amount.length);
                amount.ratio + if size > 1e-6 { length / size } else { 0.0 }
            };
            let x = s.x.map(|x| factor(x, size.w));
            let y = s.y.map(|y| factor(y, size.h));
            let sx = x.or(y).unwrap_or(1.0);
            let sy = y.or(x).unwrap_or(1.0);
            (Transform::scale(sx, sy), s.origin, s.reflow)
        }
        _ => (Transform::IDENTITY, None, false),
    };
    if !transform.is_drawable() {
        engine.warn(
            "content is scaled or slanted so far that nothing of it can be seen; it is left out"
                .into(),
        );
        let mut frame = lay(engine, regions.width)?;
        frame.hide();
        return Ok((frame, st));
    }
    // Content that takes its new room may first be set wider or narrower.
    let width = if !reflow || !regions.width.is_finite() {
        regions.width
    } else if matches!(node, Node::Scale(_)) {
        (regions.width / transform.sx).abs()
    } else {
        let back = match node {
            Node::Rotate(r) => Transform::rotate(crate::geom::Angle(-r.angle.0.rem_euclid(360.0))),
            _ => transform,
        };
        if regions.full.is_finite() {
            bounds(Size::new(regions.width, regions.full), back).1.w
        } else if matches!(node, Node::Rotate(_)) && back.ky.abs() > 1e-6 {
            // What stands upright may be as long as it likes.
            f64::INFINITY
        } else {
            regions.width
        }
    };
    let mut frame = match natural {
        Some(frame) => frame,
        None => lay(engine, width)?,
    };
    let origin = origin.unwrap_or_default();
    let x = origin.h.unwrap_or(HAlign::Center).factor(st.rtl()) * frame.size.w;
    let y = origin.v.unwrap_or(VAlign::Horizon).factor() * frame.size.h;
    let around = Transform::translate(x, y)
        .pre_concat(transform)
        .pre_concat(Transform::translate(-x, -y));
    if reflow {
        let (offset, size) = bounds(frame.size, around);
        let baseline = frame
            .baseline
            .filter(|_| !matches!(node, Node::Rotate(_)) && transform.sy >= 0.0);
        let middle = baseline.map(|b| around.apply(Point::new(frame.size.w / 2.0, b)).y);
        frame.transform(around);
        frame.translate(offset);
        frame.size = size;
        frame.baseline = middle.map(|b| b + offset.y);
    } else {
        frame.transform(around);
    }
    Ok((frame, st))
}

fn pad_frame(mut frame: Frame, inset: Sides<Abs>) -> Frame {
    frame.translate(Point::new(inset.left, inset.top));
    // Negative padding can take away at most what is there.
    frame.size.w = (frame.size.w + inset.horizontal()).max(0.0);
    frame.size.h = (frame.size.h + inset.vertical()).max(0.0);
    if let Some(b) = &mut frame.baseline {
        *b += inset.top;
    }
    frame
}

fn resolve_strokes(
    strokes: &Sides<model::StrokeSpec>,
    font_size: Abs,
    default: Option<Stroke>,
) -> Sides<Option<Stroke>> {
    Sides {
        left: strokes.left.resolve(font_size, default.clone()),
        top: strokes.top.resolve(font_size, default.clone()),
        right: strokes.right.resolve(font_size, default.clone()),
        bottom: strokes.bottom.resolve(font_size, default),
    }
}

/// Lays out a block container.
pub fn layout_block(
    engine: &mut Engine,
    b: &model::Block,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    let base = Size::new(regions.width, regions.full);
    let inset = b.inset.resolve(style.size, base);
    let outset = b.outset.resolve(style.size, base);
    let (width, expand) = match b.width {
        Sizing::Auto => (regions.width, regions.expand),
        Sizing::Rel(rel) => (rel.resolve(style.size, regions.width).max(0.0), true),
        Sizing::Fr(_) => (regions.width, true),
    };
    let fixed_height = match b.height {
        Sizing::Auto => None,
        Sizing::Rel(rel) => Some(rel.resolve(style.size, regions.full).max(0.0)),
        Sizing::Fr(_) => regions.height.is_finite().then_some(regions.height),
    };
    let breakable = b.breakable && fixed_height.is_none() && regions.can_break;
    let inner = if breakable {
        shrink_regions(
            Regions {
                width,
                expand,
                ..regions
            },
            inset,
        )
    } else {
        let h = fixed_height.map_or(f64::INFINITY, |h| (h - inset.vertical()).max(0.0));
        Regions {
            width: (width - inset.horizontal()).max(0.0),
            height: h,
            full: h,
            ahead: super::Ahead::default(),
            more: false,
            rest: h,
            can_break: false,
            fresh: true,
            expand,
        }
    };
    let lay = |engine: &mut Engine| layout_flow(engine, &b.content.0, style, inner);
    let frames = match b.width {
        _ if b.clip => engine.apart(f64::INFINITY, lay)?,
        Sizing::Rel(rel) if rel.ratio == 0.0 => engine.apart(regions.width - width, lay)?,
        _ => lay(engine)?,
    };
    let stroke = resolve_strokes(&b.stroke, style.size, None);
    let fill = b.fill.resolve(None);
    let count = frames.len();
    let mut out = Vec::with_capacity(count);
    let panel = if engine.says_words {
        Some(engine.element())
    } else {
        None
    };
    for (k, f) in frames.into_iter().enumerate() {
        let mut f = pad_frame(f, inset);
        if expand && width.is_finite() {
            f.size.w = width;
        }
        if let Some(h) = fixed_height {
            f.size.h = h;
        }
        // An empty first piece stays empty so the block can move on whole.
        let empty_lead = k == 0 && count > 1 && f.is_empty();
        if !empty_lead {
            let radius = b
                .radius
                .map(|r| r.resolve(style.size, f.size.w.min(f.size.h)));
            if b.clip {
                f.clip(&stroke, outset, radius);
            }
            f.fill_and_stroke(fill.clone(), &stroke, outset, radius);
            if let Some(id) = panel {
                let wide = matches!(b.width, Sizing::Rel(_)).then_some(width);
                let size = (wide, fixed_height);
                f.tag_panel(
                    id,
                    crate::frame::Panel::new(fill.as_ref(), &stroke, radius, inset, size),
                );
            }
        } else {
            f.size.h = 0.0;
        }
        out.push(f);
    }
    Ok(out)
}

/// Puts the cells of one part of a table (header, body, footer, or the rows
/// of one heading) into their places. Nothing reaches beyond that part.
struct Placer<'t> {
    ncols: usize,
    taken: &'t mut [Vec<bool>],
}

impl Placer<'_> {
    /// Places a row; `end` is the row after the last one of its part.
    fn row<'a>(
        &mut self,
        engine: &mut Engine,
        row: &'a [model::CellSpec],
        y: usize,
        end: usize,
        mut make: impl FnMut(&'a model::Cell, usize) -> GCell<'a>,
        out: &mut Vec<GCell<'a>>,
    ) {
        let ncols = self.ncols;
        let mut x = 0;
        for spec in row {
            let cell = &spec.0;
            match cell.column {
                Some(column) => {
                    let free = |x: usize| self.taken[y].get(x) == Some(&false);
                    if !column.checked_sub(1).is_some_and(free) {
                        engine.warn(format!(
                            "row {} of a table has a cell for column {column}, which is taken or does not exist; the cell is dropped",
                            y + 1
                        ));
                        continue;
                    }
                    x = column - 1;
                }
                None => {
                    while x < ncols && self.taken[y][x] {
                        x += 1;
                    }
                }
            }
            if x >= ncols {
                engine.warn(format!(
                    "row {} of a table has more cells than the table has columns; the extra cells are dropped",
                    y + 1
                ));
                break;
            }
            // Cells never cover one another: what is in the way ends them.
            let free = self.taken[y][x..].iter().take_while(|t| !**t).count();
            let colspan = cell.colspan.min(free);
            let rowspan = cell.rowspan.min(end - y);
            if colspan < cell.colspan || rowspan < cell.rowspan {
                engine.warn(format!(
                    "a cell in row {} of a table covers more columns or rows than there is room for; it is made smaller",
                    y + 1
                ));
            }
            for row in self.taken.iter_mut().skip(y).take(rowspan) {
                for slot in row.iter_mut().skip(x).take(colspan) {
                    *slot = true;
                }
            }
            let mut g = make(cell, x);
            g.colspan = colspan;
            g.rowspan = rowspan;
            out.push(g);
            x += colspan;
        }
    }
}

/// How many columns a table has that does not say it.
pub(crate) fn count_columns(t: &model::Table) -> usize {
    let rows = t.header.iter().chain(&t.rows).chain(&t.footer);
    let width = |row: &model::RowSpec| {
        let mut x = 0usize;
        let mut most = 0;
        for c in &row.0.cells {
            if let Some(column) = c.0.column {
                x = column.saturating_sub(1);
            }
            x = x.saturating_add(c.0.colspan);
            most = most.max(x);
        }
        most
    };
    rows.map(width)
        .max()
        .unwrap_or(1)
        .clamp(1, model::MAX_TRACKS)
}

/// The lines at single places, by boundary and column (or row).
fn table_rules(
    engine: &mut Engine,
    t: &model::Table,
    ncols: usize,
    nrows: usize,
    font_size: Abs,
) -> Result<super::grid::Rules> {
    let mut out = super::grid::Rules::default();
    let default = Some(Stroke::new(crate::geom::Color::BLACK, 1.0));
    let mut work = 0;
    for rule in &t.rules {
        let (at, across, along, map) = match (rule.under, rule.after) {
            (Some(at), None) => (at, nrows, ncols, &mut out.rows),
            (None, Some(at)) => (at, ncols, nrows, &mut out.columns),
            _ => continue,
        };
        let edges = i64::try_from(across).unwrap_or(i64::MAX);
        let at = if at < 0 {
            at.saturating_add(edges + 1)
        } else {
            at
        };
        let (from, to) = (rule.from.unwrap_or(1).max(1), rule.to.unwrap_or(along));
        if !(0..=edges).contains(&at) || from > along || to < from {
            engine.warn(
                "a rule of a table stands where the table has no cells; it is left out".into(),
            );
            continue;
        }
        let stroke = rule.stroke.resolve(font_size, default.clone());
        let to = to.min(along);
        work += to + 1 - from;
        if work > super::grid::MAX_CELLS {
            return Err(Error::Limit("a table has too many rules".into()));
        }
        for i in from - 1..to {
            map.insert((at as usize, i), stroke.clone());
        }
    }
    Ok(out)
}

/// Lays out a table or grid.
pub fn layout_table(
    engine: &mut Engine,
    t: &model::Table,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    let mut cols = t.columns.0.clone();
    if cols.is_empty() {
        let n = count_columns(t);
        cols = vec![Sizing::Auto; n];
    }
    let ncols = cols.len();
    let nrows = t.header.len() + t.rows.len() + t.footer.len();
    if nrows == 0 {
        return Ok(vec![Frame::new(Size::ZERO)]);
    }
    if nrows.saturating_mul(ncols) > super::grid::MAX_CELLS {
        return Err(Error::Limit("a table has too many cells".into()));
    }
    let fs = style.size;
    let base = Size::new(regions.width, regions.full);
    let default_inset = if t.grid {
        Sides::splat(0.0)
    } else {
        Sides::splat(model::TABLE_INSET.length.abs)
    };
    let table_inset = t.inset.map_or(default_inset, |i| i.resolve(fs, base));

    // Lines: a table without a word on lines gets rules at the top, under
    // the header and at the bottom; a grid gets none.
    let mut lines = GridLines::default();
    let by_place = t.stroke.as_ref().is_some_and(|ts| ts.all.is_unset());
    if !t.grid && (t.stroke.is_none() || by_place) {
        let heavy = Stroke::new(crate::geom::Color::BLACK, 0.8);
        let light = Stroke::new(crate::geom::Color::BLACK, 0.5);
        lines.top = Some(heavy.clone());
        lines.bottom = Some(heavy);
        lines.header = Some(light.clone());
        lines.footer = Some(light);
    }
    if let Some(ts) = &t.stroke {
        let default = Some(Stroke::new(crate::geom::Color::BLACK, 1.0));
        if by_place {
            // Lines named by place change those places; the others keep the
            // rules a table has anyway.
            let set = |spec: &model::StrokeSpec, slot: &mut Option<Stroke>| {
                if !spec.is_unset() {
                    *slot = spec.resolve(fs, default.clone());
                }
            };
            let l = &ts.lines;
            set(&l.outer, &mut lines.top);
            set(&l.outer, &mut lines.bottom);
            set(&l.outer, &mut lines.left);
            set(&l.outer, &mut lines.right);
            set(&l.rows, &mut lines.rows);
            set(&l.columns, &mut lines.columns);
            set(&l.top, &mut lines.top);
            set(&l.bottom, &mut lines.bottom);
            set(&l.header, &mut lines.header);
            set(&l.footer, &mut lines.footer);
        } else {
            // One stroke for every line.
            let all = ts.all.resolve(fs, default);
            lines.rows = all.clone();
            lines.columns = all.clone();
            lines.top = all.clone();
            lines.bottom = all.clone();
            lines.left = all.clone();
            lines.right = all;
            lines.header = None;
            lines.footer = None;
        }
    }

    let header_rows = t.header.len();
    let body_rows = t.rows.len();
    let body_end = header_rows + body_rows;
    // Headings within the body: neighbours of the same level are one.
    let mut headers: Vec<super::grid::Header> = Vec::new();
    for (i, row) in t.rows.iter().enumerate() {
        let Some(level) = row.0.header else { continue };
        let y = header_rows + i;
        match headers.last_mut() {
            Some(h) if h.end == y && h.level == level => h.end = y + 1,
            _ => headers.push(super::grid::Header {
                start: y,
                end: y + 1,
                level,
            }),
        }
    }
    let rules = table_rules(engine, t, ncols, nrows, fs)?;

    let mut taken = vec![vec![false; ncols]; nrows];
    let mut cells: Vec<GCell> = Vec::new();
    let mut place = Placer {
        ncols,
        taken: &mut taken,
    };
    let rows = || {
        let header = t.header.iter().map(|r| (0, &r.0));
        let body = t.rows.iter().map(|r| (1, &r.0));
        header.chain(body).chain(t.footer.iter().map(|r| (2, &r.0)))
    };
    let mut headings = headers.iter().peekable();
    // The stripes count the rows between the headings.
    let mut body_row = 0usize;
    let looks = std::cell::RefCell::new(std::collections::HashMap::new());
    for (y, (section, row)) in rows().enumerate() {
        engine.tick()?;
        while headings.next_if(|h| h.end <= y).is_some() {}
        let next = headings.peek().copied();
        let heading = next.filter(|h| h.start <= y);
        let end = match (section, heading) {
            (0, _) => header_rows,
            (1, Some(h)) => h.end,
            (1, None) => next.map_or(body_end, |h| h.start),
            _ => nrows,
        };
        let all = || t.fill.all.resolve(None);
        let mut fill = match section {
            0 => t.fill.header.resolve(all()),
            2 => t.fill.footer.resolve(all()),
            _ if heading.is_some() => all(),
            _ => {
                body_row += 1;
                let stripe = if body_row.is_multiple_of(2) {
                    &t.fill.even
                } else {
                    &t.fill.odd
                };
                stripe.resolve(all())
            }
        };
        fill = row.fill.resolve(fill);
        let heads_column = section == 0 || heading.is_some();
        let make = constrain(|cell: &model::Cell, x: usize| -> GCell {
            let heads_row = section == 1 && x < t.header_columns;
            let is_bold = (heads_column || heads_row) && !t.grid;
            let align = t.column_align.get(x).or(t.column_align.last());
            // The cells of a column share what they look like.
            let usual = || {
                if align.is_none() && !is_bold {
                    return style.clone();
                }
                style.with(|s| {
                    if let Some(h) = align.and_then(|a| a.h) {
                        s.align = h;
                    }
                    if let Some(v) = align.and_then(|a| a.v) {
                        s.valign = v;
                    }
                    if is_bold {
                        s.weight = s.weight.max(700);
                    }
                })
            };
            let mut looks = looks.borrow_mut();
            let st = looks.entry((x, is_bold)).or_insert_with(usual);
            let st = st.apply(&row.style).apply(&cell.style);
            let stroke = Sides {
                left: cell_stroke(&cell.stroke.left, st.size),
                top: cell_stroke(&cell.stroke.top, st.size),
                right: cell_stroke(&cell.stroke.right, st.size),
                bottom: cell_stroke(&cell.stroke.bottom, st.size),
            };
            GCell {
                x,
                y,
                colspan: 1,
                rowspan: 1,
                body: Body::Flow(&cell.content.0),
                inset: cell.inset.map_or(table_inset, |i| i.resolve(st.size, base)),
                fill: cell.fill.resolve(fill.clone()),
                stroke: stroke.into(),
                breakable: cell.breakable.unwrap_or(true),
                heads: cell.heads.unwrap_or(if heads_column {
                    model::Heads::Column
                } else if heads_row {
                    model::Heads::Row
                } else {
                    model::Heads::None
                }),
                style: st,
            }
        });
        place.row(engine, &row.cells, y, end, make, &mut cells);
    }
    let mut row_sizes = t.row_heights.0.clone();
    for (y, (_, row)) in rows().enumerate() {
        if row.height != Sizing::Auto {
            row_sizes.resize(row_sizes.len().max(y + 1), Sizing::Auto);
            row_sizes[y] = row.height;
        }
    }

    let width = match t.width {
        Sizing::Rel(rel) => Some(rel.resolve(fs, regions.width).max(0.0)),
        _ => None,
    };
    let input = GridInput {
        cols,
        row_sizes,
        rows: nrows,
        col_gutter: t.column_gutter.resolve(fs, regions.width).max(0.0),
        row_gutter: t.row_gutter.resolve(fs, regions.full).max(0.0),
        apart: t.apart,
        cells,
        header_rows,
        footer_rows: t.footer.len(),
        headers,
        rules,
        repeat_header: t.repeat.header,
        repeat_footer: t.repeat.footer,
        lines,
        width,
        font_size: fs,
        serial: t.serial.0,
        rtl: style.rtl(),
        role: if t.grid {
            super::grid::GridRole::Layout
        } else {
            super::grid::GridRole::Table
        },
    };
    layout_grid(engine, &input, regions)
}

/// Ties the lifetime of a cell to the grid cell made from it.
fn constrain<'a, F: FnMut(&'a model::Cell, usize) -> GCell<'a>>(f: F) -> F {
    f
}

fn list_cell<'a>(x: usize, y: usize, body: Body<'a>, st: &Rc<Style>) -> GCell<'a> {
    GCell {
        x,
        y,
        colspan: 1,
        rowspan: 1,
        body,
        style: st.clone(),
        inset: Sides::splat(0.0),
        fill: None,
        stroke: crate::decode::Lean::default(),
        breakable: true,
        heads: model::Heads::None,
    }
}

fn cell_stroke(spec: &model::StrokeSpec, font_size: Abs) -> Option<Option<Stroke>> {
    if spec.is_unset() {
        None
    } else {
        Some(spec.resolve(font_size, None))
    }
}

/// Lays out a bulleted, numbered or term list as a grid.
fn layout_list(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    engine.list_depth += 1;
    let out = layout_list_inner(engine, node, style, regions);
    engine.list_depth -= 1;
    out
}

fn layout_list_inner(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Vec<Frame>> {
    let fs = style.size;
    let cell = list_cell;
    let gutter = |spacing: Option<Length>, tight: bool| {
        style.abs(spacing.unwrap_or(if tight {
            style.leading
        } else {
            style.par_spacing
        }))
    };
    let marker_style = style.with(|s| {
        s.align = HAlign::End;
        s.valign = VAlign::Top;
        s.overhang = false;
    });
    match node {
        Node::List(l) => {
            let depth = engine.list_depth.saturating_sub(1);
            let default_markers = ["\u{2022}", "\u{2023}", "\u{2013}"];
            let marker: Vec<Node> = if l.marker.0.is_empty() {
                vec![Node::Text(default_markers[depth % 3].to_owned())]
            } else {
                l.marker.0[depth % l.marker.0.len()].0.clone()
            };
            let mut cells = Vec::with_capacity(l.items.len() * 2);
            for (y, item) in l.items.iter().enumerate() {
                cells.push(cell(1, y, Body::Inline(&marker), &marker_style));
                cells.push(cell(3, y, Body::Item(&item.0, None), style));
            }
            let input = GridInput {
                cols: vec![
                    Sizing::Rel(crate::geom::Rel::pt(style.abs(l.indent))),
                    Sizing::Auto,
                    Sizing::Rel(crate::geom::Rel::pt(style.abs(l.body_indent))),
                    Sizing::Fr(1.0),
                ],
                row_sizes: Vec::new(),
                rows: l.items.len(),
                col_gutter: 0.0,
                row_gutter: gutter(l.spacing, l.tight),
                apart: model::Apart::No,
                cells,
                header_rows: 0,
                footer_rows: 0,
                headers: Vec::new(),
                rules: super::grid::Rules::default(),
                repeat_header: false,
                repeat_footer: false,
                lines: GridLines::default(),
                width: None,
                font_size: fs,
                serial: 0,
                role: super::grid::GridRole::List,
                rtl: style.rtl(),
            };
            layout_grid(engine, &input, regions)
        }
        Node::Enum(l) => {
            let numbering = Numbering::parse(&l.numbering).or_else(|| Numbering::parse("1."));
            let count = l.items.len() as i64;
            let mut next = if l.reversed {
                l.start.saturating_add(count - 1)
            } else {
                l.start
            };
            let numbers: Vec<u64> = l
                .items
                .iter()
                .map(|item| {
                    let n = item.number.unwrap_or(next);
                    next = n.saturating_add(if l.reversed { -1 } else { 1 });
                    u64::try_from(n).unwrap_or(0)
                })
                .collect();
            if numbers.contains(&0) && l.reversed && !l.items.iter().any(|i| i.number == Some(0)) {
                engine.warn("a list that counts down goes below 1; give it a higher \"start\" or \"number\"".into());
            }
            let markers: Vec<Vec<Node>> = numbers
                .iter()
                .map(|&n| {
                    let text = match &numbering {
                        Some(p) if l.full => {
                            let mut numbers = engine.enum_parents.clone();
                            numbers.push(n);
                            p.apply(&numbers)
                        }
                        Some(p) => {
                            let mut numbers = engine.enum_parents.clone();
                            numbers.push(n);
                            p.apply_last(&numbers)
                        }
                        None => n.to_string(),
                    };
                    vec![Node::Text(text)]
                })
                .collect();
            let mut out = Vec::new();
            // Items are laid out one grid at a time only when numbers of
            // outer lists are needed inside; otherwise one grid does it.
            let mut cells = Vec::with_capacity(l.items.len() * 2);
            for (y, item) in l.items.iter().enumerate() {
                cells.push(cell(1, y, Body::Inline(&markers[y]), &marker_style));
                cells.push(cell(
                    3,
                    y,
                    Body::Item(&item.content.0, Some(numbers[y])),
                    style,
                ));
            }
            let input = GridInput {
                cols: vec![
                    Sizing::Rel(crate::geom::Rel::pt(style.abs(l.indent))),
                    Sizing::Auto,
                    Sizing::Rel(crate::geom::Rel::pt(style.abs(l.body_indent))),
                    Sizing::Fr(1.0),
                ],
                row_sizes: Vec::new(),
                rows: l.items.len(),
                col_gutter: 0.0,
                row_gutter: gutter(l.spacing, l.tight),
                apart: model::Apart::No,
                cells,
                header_rows: 0,
                footer_rows: 0,
                headers: Vec::new(),
                rules: super::grid::Rules::default(),
                repeat_header: false,
                repeat_footer: false,
                lines: GridLines::default(),
                width: None,
                font_size: fs,
                serial: 0,
                role: super::grid::GridRole::List,
                rtl: style.rtl(),
            };
            out.extend(layout_grid(engine, &input, regions)?);
            Ok(out)
        }
        Node::Terms(l) => {
            // Each entry is a paragraph: the term in bold, then the
            // description. All of it is indented but the first line, which
            // begins as much further left.
            let hang = style.abs(l.hanging_indent);
            let space = |amount: Length| {
                Node::Space(Box::new(model::Space {
                    amount: crate::geom::Spacing::Rel(crate::geom::Rel {
                        ratio: 0.0,
                        length: amount,
                    }),
                    ..Default::default()
                }))
            };
            let mut leads: Vec<Node> = Vec::with_capacity(l.items.len());
            let mut rests: Vec<&[Node]> = Vec::with_capacity(l.items.len());
            for item in &l.items {
                let mut inline = vec![
                    space(Length::pt(-hang)),
                    Node::Span(Box::new(model::Span {
                        text: item.term.clone(),
                        kind: "strong".into(),
                        style: model::StyleProps::default().into(),
                    })),
                    match &l.separator {
                        Some(text) => Node::Text(text.clone()),
                        None => space(Length::em(0.6)),
                    },
                ];
                // The first paragraph of the description joins the term; the
                // blocks after it stay where they are in the document.
                let rest: &[Node] = match item.description.0.first() {
                    Some(Node::Par(p)) => {
                        inline.extend(p.text.0.iter().cloned());
                        &item.description.0[1..]
                    }
                    _ => &item.description.0,
                };
                leads.push(Node::Par(Box::new(model::Par {
                    text: model::Inline(inline),
                    ..Default::default()
                })));
                rests.push(rest);
            }
            let mut cells = Vec::with_capacity(leads.len());
            for (y, lead) in leads.iter().enumerate() {
                cells.push(cell(1, y, Body::Lead(lead, rests[y]), style));
            }
            let input = GridInput {
                cols: vec![
                    Sizing::Rel(crate::geom::Rel::pt(style.abs(l.indent) + hang)),
                    Sizing::Fr(1.0),
                ],
                row_sizes: Vec::new(),
                rows: leads.len(),
                col_gutter: 0.0,
                row_gutter: gutter(l.spacing, l.tight),
                apart: model::Apart::No,
                cells,
                header_rows: 0,
                footer_rows: 0,
                headers: Vec::new(),
                rules: super::grid::Rules::default(),
                repeat_header: false,
                repeat_footer: false,
                lines: GridLines::default(),
                width: None,
                font_size: fs,
                serial: 0,
                role: super::grid::GridRole::Entries,
                rtl: style.rtl(),
            };
            layout_grid(engine, &input, regions)
        }
        _ => Ok(vec![Frame::new(Size::ZERO)]),
    }
}

/// Lays out content made to fit, or the first of several versions that does.
fn layout_fitted(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<(Frame, Rc<Style>)> {
    let (props, width, height) = match node {
        Node::Fit(f) => (&f.style, f.width, f.height),
        Node::Choose(c) => (&c.style, c.width, c.height),
        _ => return Ok((Frame::new(Size::ZERO), style.clone())),
    };
    let st = style.apply(props);
    let room = Size::new(
        width.map_or(regions.width, |w| {
            w.resolve(st.size, regions.width).max(0.0)
        }),
        height.map_or(regions.full, |h| h.resolve(st.size, regions.full).max(0.0)),
    );
    // The frame, and how large it would have to be to hold all of it.
    let lay = |engine: &mut Engine, content: &[Node], width: Abs| -> Result<(Frame, Size)> {
        engine.tick()?;
        let before = std::mem::replace(&mut engine.overflow, 0.0);
        let room = Regions {
            expand: false,
            full: regions.full,
            ..Regions::unbounded(width)
        };
        let trying = std::mem::replace(&mut engine.trying, true);
        let frames = layout_flow(engine, content, &st, room);
        engine.trying = trying;
        let over = std::mem::replace(&mut engine.overflow, before);
        let frame = frames?.into_iter().next().unwrap_or_default();
        let size = if over > 1e-6 {
            Size::new(frame.size.w.max(width + over), frame.size.h)
        } else {
            frame.size
        };
        Ok((frame, size))
    };
    let fits =
        |size: Size, scale: f64| size.w * scale <= room.w + 1e-6 && size.h * scale <= room.h + 1e-6;
    let fit = match node {
        Node::Choose(c) => {
            let last = c.options.len().saturating_sub(1);
            for (i, option) in c.options.iter().enumerate() {
                // Letters are missing only in the version that is printed.
                let missing = std::mem::take(&mut engine.missing);
                let apart_only = std::mem::take(&mut engine.apart_only);
                let (frame, size) = lay(engine, &option.0, room.w)?;
                let found = fits(size, 1.0);
                if i == last && !found && size.w > room.w + 0.5 {
                    engine.warn(format!(
                        "none of the versions fits; the last one is {:.0} pt too wide",
                        size.w - room.w
                    ));
                }
                let is_printed = i == last || found;
                if !is_printed {
                    engine.missing.clear();
                    engine.apart_only.clear();
                }
                engine.missing.extend(missing);
                engine.apart_only.extend(apart_only);
                if is_printed {
                    return Ok((frame, st));
                }
            }
            return Ok((Frame::new(Size::ZERO), st));
        }
        Node::Fit(f) => f,
        _ => return Ok((Frame::new(Size::ZERO), st)),
    };
    let content = &fit.content.0;
    let (natural, size) = lay(engine, content, room.w)?;
    let empty = size.w < 1e-6 || size.h < 1e-6;
    if empty || fits(size, 1.0) && !(fit.grow && room.w.is_finite()) {
        return Ok((natural, st));
    }
    // What is made smaller gets wider lines to fill, so that the scale of
    // the content as it stands is the least that is needed. From there the
    // largest one is searched.
    const MOST: f64 = 64.0;
    let ratio = (room.w / size.w).min(room.h / size.h).clamp(1e-3, MOST);
    let (mut low, mut high) = if fits(size, 1.0) {
        (1.0, MOST)
    } else {
        (ratio, 1.0)
    };
    let mut best = None;
    for step in 0..14 {
        let scale = if step == 0 {
            ratio
        } else {
            (low * high).sqrt()
        };
        let (frame, size) = lay(engine, content, room.w / scale)?;
        if fits(size, scale) {
            low = scale;
            best = Some((frame, scale));
        } else {
            high = scale;
        }
        if high / low < 1.002 {
            break;
        }
    }
    let (mut frame, scale) = best.unwrap_or((natural, low));
    frame.transform(Transform::scale(scale, scale));
    frame.size = Size::new(frame.size.w * scale, frame.size.h * scale);
    frame.baseline = frame.baseline.map(|b| b * scale);
    Ok((frame, st))
}

/// How far letters such as "g" reach below their line, in their size.
const DEPTH: f64 = 0.25;

/// How far the letters of the last line reach below the frame they stand in.
/// What was placed elsewhere, or runs over a given height, does not count.
pub fn below_edge(frame: &Frame) -> Abs {
    // How far something ends above the foot; nothing if it ends below it.
    let above = |y: Abs| Some(frame.size.h - y).filter(|room| *room > -0.01);
    let mut reach: Abs = 0.0;
    for (at, item) in &frame.items {
        reach = reach.max(match item {
            Item::Text(run) => above(at.y).map_or(0.0, |room| DEPTH * run.size - room),
            // What is turned or scaled does not end with its letters.
            Item::Group(g) if g.transform.is_identity() && g.clip.is_none() => {
                above(at.y + g.frame.size.h).map_or(0.0, |room| below_edge(&g.frame) - room)
            }
            _ => continue,
        });
    }
    reach
}

/// How much further letters reach than those of the size `fs` do. The usual
/// distance of two lines has room for these.
pub fn further(reach: Abs, fs: Abs) -> Abs {
    (reach - DEPTH * fs).max(0.0)
}

/// Lays out a stack into one frame.
fn layout_stack(
    engine: &mut Engine,
    s: &model::Stack,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Frame> {
    let fs = style.size;
    let horizontal = s.dir.is_horizontal();
    let main_base = if horizontal {
        regions.width
    } else {
        regions.full
    };
    enum Piece {
        Frame(Frame),
        Abs(Abs),
        /// A gap that nobody asked for.
        Usual(Abs),
        Fr(f64),
    }
    let mut pieces = Vec::new();
    let mut prev_content = false;
    // What the item before shows where the next one begins, and how far its
    // letters reach beyond it, unless a gap was asked for.
    let (end, start) = apart::facing(s.dir);
    let mut before: Option<(Edge, Abs)> = None;
    for item in &s.items {
        match item {
            model::StackItem::Space(Spacing::Rel(rel)) => {
                pieces.push(Piece::Abs(rel.resolve(fs, main_base)));
                prev_content = false;
                before = None;
            }
            model::StackItem::Space(Spacing::Fr(f)) => {
                pieces.push(Piece::Fr(*f));
                prev_content = false;
                before = None;
            }
            model::StackItem::Content(c) => {
                if prev_content && let Some(sp) = s.spacing {
                    match sp {
                        Spacing::Rel(rel) => pieces.push(Piece::Abs(rel.resolve(fs, main_base))),
                        Spacing::Fr(f) => pieces.push(Piece::Fr(f)),
                    }
                }
                let r = Regions {
                    expand: false,
                    ..Regions::unbounded(regions.width)
                };
                let frames = layout_flow(engine, &c.0, style, r)?;
                if let Some(mut f) = frames.into_iter().next() {
                    let mut inset = Sides::splat(0.0);
                    let edge = apart::of_content(c, start);
                    if s.spacing.is_none() && edge != Edge::Nothing {
                        let below = below_edge(&f);
                        if let Some((last, reach)) = before
                            && apart::need_gap(last, edge)
                        {
                            let is_positive = s.dir.is_positive();
                            pieces.push(Piece::Usual(if horizontal {
                                let side = if is_positive {
                                    &mut inset.left
                                } else {
                                    &mut inset.right
                                };
                                *side = Length::em(1.0).at(fs);
                                *side
                            } else {
                                let upper = if is_positive { reach } else { below };
                                style.abs(style.leading) + further(upper, fs)
                            }));
                        }
                        before = Some((apart::of_content(c, end), below));
                    }
                    if engine.says_words && horizontal {
                        let slot = crate::frame::Area::Slot {
                            place: None,
                            align: VAlign::Top,
                            inset,
                            panel: None,
                        };
                        let tags = engine.tag(Role::Area(slot.into()));
                        f.tag(tags);
                    }
                    pieces.push(Piece::Frame(f));
                }
                prev_content = true;
            }
        }
    }
    let mut main: Abs = 0.0;
    let mut cross: Abs = 0.0;
    let mut fr_total = 0.0;
    for p in &pieces {
        match p {
            Piece::Frame(f) => {
                main += if horizontal { f.size.w } else { f.size.h };
                cross = cross.max(if horizontal { f.size.h } else { f.size.w });
            }
            Piece::Abs(a) | Piece::Usual(a) => main += a,
            Piece::Fr(f) => fr_total += f,
        }
    }
    let avail = if horizontal {
        regions.width
    } else {
        regions.height
    };
    let fr_space = if fr_total > 0.0 && avail.is_finite() {
        (avail - main).max(0.0)
    } else {
        0.0
    };
    let total = main + fr_space;
    if !horizontal && regions.expand && regions.width.is_finite() && fr_total == 0.0 {
        // A vertical stack is as wide as its widest item.
    }
    let size = if horizontal {
        Size::new(total, cross)
    } else {
        Size::new(cross, total)
    };
    let mut frame = Frame::new(size);
    let mut pos = 0.0;
    let positive = s.dir.is_positive();
    let gap = pieces.iter().find_map(|p| match p {
        Piece::Abs(a) => Some(*a),
        _ => None,
    });
    let hfactor = halign_factor(style);
    let vfactor = style.valign.factor();
    for p in pieces {
        match p {
            Piece::Abs(a) | Piece::Usual(a) => pos += a,
            Piece::Fr(f) => {
                if fr_total > 0.0 {
                    pos += fr_space * f / fr_total;
                }
            }
            Piece::Frame(f) => {
                let len = if horizontal { f.size.w } else { f.size.h };
                let at = if positive { pos } else { total - pos - len };
                let point = if horizontal {
                    Point::new(at, (cross - f.size.h) * vfactor)
                } else {
                    Point::new((cross - f.size.w) * hfactor, at)
                };
                frame.push_frame(point, f);
                pos += len;
            }
        }
    }
    if engine.says_words && horizontal {
        let row = crate::frame::Area::Row {
            gap: gap.unwrap_or(0.0),
            spread: fr_total > 0.0,
            turned: positive == style.rtl(),
            align: style.valign,
        };
        let tags = engine.tag(Role::Area(row.into()));
        frame.tag(tags);
    }
    Ok(frame)
}

/// Lays out a straight line.
fn layout_line(l: &model::Line, style: &Rc<Style>, width: Abs) -> Frame {
    let fs = style.size;
    let pt = |v: &Option<Vec<crate::geom::Rel>>| -> Option<Point> {
        let v = v.as_ref()?;
        Some(Point::new(
            v.first()?.resolve(fs, width),
            v.get(1)?.resolve(fs, width),
        ))
    };
    let start = pt(&l.start).unwrap_or(Point::ZERO);
    let delta = match pt(&l.end) {
        Some(end) => end - start,
        None => {
            let len = l.length.resolve(fs, width);
            let (sin, cos) = l.angle.rad().sin_cos();
            Point::new(len * cos, len * sin)
        }
    };
    let stroke = l
        .stroke
        .resolve(fs, Some(Stroke::default()))
        .unwrap_or_default();
    let size = Size::new(
        (start.x + delta.x).max(start.x).max(0.0),
        (start.y + delta.y).max(start.y).max(0.0),
    );
    let mut frame = Frame::new(size);
    frame.push(start, Item::Shape(Shape::line(delta, stroke)));
    frame
}

/// Lays out a polygon or a curve. Like a line, it takes the room from its
/// origin to its furthest points.
fn layout_outline(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    base: Size,
) -> Result<Frame> {
    use crate::curve;
    let fs = style.size;
    let (path, fill, rule, stroke, size) = match node {
        Node::Polygon(p) => {
            let path = match (&p.points, p.sides) {
                (Some(points), _) => curve::closed(
                    points
                        .iter()
                        .map(|q| Point::new(q.0.resolve(fs, base.w), q.1.resolve(fs, base.h))),
                ),
                (None, Some(n)) => curve::regular_polygon(n, style.abs(p.size).max(0.0)),
                (None, None) => Vec::new(),
            };
            (path, &p.fill, p.fill_rule, &p.stroke, None)
        }
        Node::Curve(c) => {
            let mut path = c.path.build(fs, base);
            let own = match c.view.as_deref() {
                Some([w, h]) => Size::new(w.abs, h.abs),
                _ => curve::bounds(&path)
                    .map_or(Size::ZERO, |(_, b)| Size::new(b.x.max(0.0), b.y.max(0.0))),
            };
            let to = |want: Option<crate::geom::Rel>, base: Abs, own: Abs| {
                want.filter(|_| own > 0.0)
                    .map(|w| w.resolve(fs, base).max(0.0) / own)
            };
            let (x, y) = (to(c.width, base.w, own.w), to(c.height, base.h, own.h));
            let (sx, sy) = match (x, y) {
                (Some(x), Some(y)) => (x, y),
                (Some(f), None) | (None, Some(f)) => (f, f),
                (None, None) => (1.0, 1.0),
            };
            curve::stretch(&mut path, sx, sy);
            let size = (c.view.is_some() || x.is_some() || y.is_some())
                .then(|| Size::new(own.w * sx, own.h * sy));
            (path, &c.fill, c.fill_rule, &c.stroke, size)
        }
        _ => return Ok(Frame::new(Size::ZERO)),
    };
    engine.spend(std::mem::size_of_val(path.as_slice()))?;
    let size = size.unwrap_or_else(|| {
        curve::bounds(&path).map_or(Size::ZERO, |(_, b)| Size::new(b.x.max(0.0), b.y.max(0.0)))
    });
    let mut frame = Frame::new(size);
    let fill = fill.resolve(None);
    let default = fill.is_none().then(Stroke::default);
    let stroke = stroke.resolve(fs, default);
    if !path.is_empty() {
        frame.push(
            Point::ZERO,
            Item::Shape(Shape {
                path,
                fill,
                even_odd: rule == model::FillRule::EvenOdd,
                stroke: stroke.map(Box::new),
            }),
        );
    }
    Ok(frame)
}

/// Lays out a rectangle or an ellipse, with its content if it has any.
fn layout_shape(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    regions: Regions,
) -> Result<Frame> {
    let (content, width, height, fill, inset, st, ellipse) = match node {
        Node::Rect(r) => (
            &r.content,
            r.width,
            r.height,
            &r.fill,
            r.inset,
            style.apply(&r.style),
            None,
        ),
        Node::Ellipse(e) => {
            let (w, h) = match e.radius {
                Some(r) => {
                    let d = crate::geom::Rel::pt(2.0 * style.abs(r));
                    (Sizing::Rel(d), Sizing::Rel(d))
                }
                None => (e.width, e.height),
            };
            (
                &e.content,
                w,
                h,
                &e.fill,
                e.inset,
                style.apply(&e.style),
                Some(e),
            )
        }
        _ => return Ok(Frame::new(Size::ZERO)),
    };
    let fs = st.size;
    let base = Size::new(regions.width, regions.full);
    let has_content = !content.0.is_empty();
    let inset = inset.map_or(Sides::splat(if has_content { 5.0 } else { 0.0 }), |i| {
        i.resolve(fs, base)
    });
    let fixed_w = match width {
        Sizing::Rel(rel) => Some(rel.resolve(fs, regions.width).max(0.0)),
        Sizing::Fr(_) => regions.width.is_finite().then_some(regions.width),
        Sizing::Auto => None,
    };
    let fixed_h = match height {
        Sizing::Rel(rel) => Some(rel.resolve(fs, regions.full).max(0.0)),
        _ => None,
    };
    let mut inner_frame = None;
    let mut size = Size::new(fixed_w.unwrap_or(45.0), fixed_h.unwrap_or(30.0));
    if has_content {
        let avail = fixed_w.unwrap_or(regions.width);
        let r = Regions {
            expand: fixed_w.is_some(),
            ..Regions::unbounded((avail - inset.horizontal()).max(0.0))
        };
        let lay = |engine: &mut Engine| layout_flow(engine, &content.0, &st, r);
        let frames = match width {
            Sizing::Rel(rel) if rel.ratio == 0.0 => engine.apart(regions.width - avail, lay)?,
            _ => lay(engine)?,
        };
        let f = frames.into_iter().next().unwrap_or_default();
        let mut w = f.size.w + inset.horizontal();
        let mut h = f.size.h + inset.vertical();
        if ellipse.is_some() {
            // An ellipse around a box is larger by the square root of two.
            w *= std::f64::consts::SQRT_2;
            h *= std::f64::consts::SQRT_2;
        }
        size = Size::new(fixed_w.unwrap_or(w), fixed_h.unwrap_or(h));
        inner_frame = Some(f);
    }
    if let Some(e) = ellipse
        && e.circle
    {
        let d = match (fixed_w, fixed_h) {
            (Some(w), Some(h)) => w.min(h),
            (Some(w), None) => w,
            (None, Some(h)) => h,
            (None, None) => {
                if has_content {
                    size.w.max(size.h)
                } else {
                    30.0
                }
            }
        };
        size = Size::new(d, d);
    }
    let mut frame = Frame::new(size);
    if let Some(f) = inner_frame {
        let x = if ellipse.is_some() {
            (size.w - f.size.w) / 2.0
        } else {
            inset.left
        };
        let y = if ellipse.is_some() {
            (size.h - f.size.h) / 2.0
        } else {
            inset.top
        };
        frame.push_frame(Point::new(x, y), f);
    }
    let fill_paint = fill.resolve(None);
    match node {
        Node::Rect(r) => {
            let default = fill_paint.is_none().then(Stroke::default);
            let stroke = resolve_strokes(&r.stroke, fs, default);
            let outset = r.outset.resolve(fs, base);
            let radius = r.radius.map(|x| x.resolve(fs, size.w.min(size.h)));
            let panel = (fill_paint.clone(), stroke.clone(), radius);
            frame.fill_and_stroke(fill_paint, &stroke, outset, radius);
            if !has_content {
                engine.ornament(&mut frame, regions.width);
            } else if engine.says_words {
                let (fill, stroke, radius) = panel;
                let size = (fixed_w, fixed_h);
                let panel = crate::frame::Panel::new(fill.as_ref(), &stroke, radius, inset, size);
                frame.tag_panel(engine.element(), panel);
            }
        }
        Node::Ellipse(e) => {
            let default = fill_paint.is_none().then(Stroke::default);
            let stroke = e.stroke.resolve(fs, default);
            let path: Vec<PathItem> = ellipse_path(size);
            let panel = crate::frame::Panel::new(
                fill_paint.as_ref(),
                &Sides::splat(stroke.clone()),
                crate::geom::Corners::splat(size.w.max(size.h)),
                inset,
                (Some(size.w), Some(size.h)),
            );
            frame.prepend(
                Point::ZERO,
                Item::Shape(Shape {
                    path,
                    fill: fill_paint,
                    even_odd: false,
                    stroke: stroke.map(Box::new),
                }),
            );
            if !has_content {
                engine.ornament(&mut frame, regions.width);
            } else if engine.says_words {
                frame.tag_panel(engine.element(), panel);
            }
        }
        _ => {}
    }
    Ok(frame)
}

/// Lays out an element that stands in a line of text.
pub fn layout_inline_object(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Frame> {
    layout_in_gap(engine, node, style, width, None)
}

/// The same for an element that fills a gap of the given width.
pub fn layout_in_gap(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    width: Abs,
    gap: Option<Abs>,
) -> Result<Frame> {
    match node {
        Node::Field(field) => super::form::layout_field(engine, field, style, width, gap),
        Node::InlineBox(b) => {
            let st = style.apply(&b.style);
            let fs = st.size;
            let base = Size::new(width, f64::INFINITY);
            let inset = b.inset.resolve(fs, Size::new(width, 0.0));
            let outset = b.outset.resolve(fs, Size::new(width, 0.0));
            let fixed_w = match b.width {
                Sizing::Rel(rel) => Some(rel.resolve(fs, base.w).max(0.0)),
                Sizing::Fr(_) => gap,
                Sizing::Auto => None,
            };
            let fixed_h = match b.height {
                Sizing::Rel(rel) => Some(rel.resolve(fs, 0.0).max(0.0)),
                _ => None,
            };
            let r = Regions {
                expand: fixed_w.is_some(),
                ..Regions::unbounded((fixed_w.unwrap_or(width) - inset.horizontal()).max(0.0))
            };
            // Text alone keeps its baseline.
            let only_text = b.content.0.len() == 1 && matches!(&b.content.0[0], Node::Par(_));
            let lay = |engine: &mut Engine| -> Result<Frame> {
                if only_text && let Node::Par(p) = &b.content.0[0] {
                    let pst = st.apply(&p.style);
                    return layout_inline_block(engine, &p.text.0, &pst, r);
                }
                let frames = layout_flow(engine, &b.content.0, &st, r)?;
                Ok(frames.into_iter().next().unwrap_or_default())
            };
            let inner = match (b.width, fixed_w) {
                _ if b.clip => engine.apart(f64::INFINITY, lay)?,
                (Sizing::Rel(rel), Some(w)) if rel.ratio == 0.0 => engine.apart(width - w, lay)?,
                _ => lay(engine)?,
            };
            let baseline = inner.baseline.map(|bl| bl + inset.top);
            let mut f = pad_frame(inner, inset);
            if let Some(w) = fixed_w {
                f.size.w = w;
            }
            if let Some(h) = fixed_h {
                f.size.h = h;
            }
            let radius = b.radius.map(|x| x.resolve(fs, f.size.w.min(f.size.h)));
            let stroke = resolve_strokes(&b.stroke, fs, None);
            if b.clip {
                f.clip(&stroke, outset, radius);
            }
            let fill = b.fill.resolve(None);
            f.fill_and_stroke(fill.clone(), &stroke, outset, radius);
            if engine.says_words {
                let size = (fixed_w, fixed_h);
                let panel = crate::frame::Panel::new(fill.as_ref(), &stroke, radius, inset, size);
                f.tag_panel(engine.element(), panel);
            }
            let shift = b.baseline.resolve(fs, f.size.h);
            f.baseline = Some(baseline.unwrap_or(f.size.h) + shift);
            Ok(f)
        }
        other => {
            let r = Regions {
                expand: false,
                ..Regions::unbounded(width)
            };
            let nodes = std::slice::from_ref(other);
            let frame = layout_flow(engine, nodes, style, r)?
                .into_iter()
                .next()
                .unwrap_or_default();
            Ok(frame)
        }
    }
}
