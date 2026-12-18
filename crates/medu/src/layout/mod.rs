//! Layout: from the document model to frames.

pub mod flow;
pub mod grid;
pub mod inline;
pub mod pages;

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::Limits;
use crate::font::{Font, FontBook};
use crate::frame::{Destination, Frame};
use crate::geom::Abs;
use crate::model::Node;
use crate::numbering::Numbering;
use crate::style::Style;

/// Why layout stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A limit was reached.
    Limit(String),
    /// No usable font.
    Font(String),
    /// A picture cannot be used.
    Image(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Limit(m) => write!(f, "limit reached: {m}"),
            Self::Font(m) => write!(f, "font problem: {m}"),
            Self::Image(m) => write!(f, "picture problem: {m}"),
        }
    }
}

/// The result of a layout step.
pub type Result<T> = std::result::Result<T, Error>;

/// The space a block is laid out into: a first region and any number of
/// further regions of equal height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Regions {
    /// The available width.
    pub width: Abs,
    /// The height left in the first region. May be infinite.
    pub height: Abs,
    /// The full height of the first region, the base for relative heights.
    pub full: Abs,
    /// How many regions of height `again_height` come next, before those of
    /// height `rest`: the other columns beside this one.
    pub again: usize,
    /// The height of those regions.
    pub again_height: Abs,
    /// How many regions of height `later_height` come after those.
    pub later: usize,
    /// The height of those regions.
    pub later_height: Abs,
    /// Whether regions of height `rest` follow after them.
    pub more: bool,
    /// The height of every further region.
    pub rest: Abs,
    /// Whether there are further regions.
    pub can_break: bool,
    /// Whether nothing has been placed in the first region yet. A block that
    /// does not fit an untouched region is placed anyway.
    pub fresh: bool,
    /// Whether blocks take the full width. If not, they are as wide as
    /// their content.
    pub expand: bool,
}

impl Regions {
    /// One region of the given width and unlimited height.
    pub fn unbounded(width: Abs) -> Self {
        Self {
            width,
            height: f64::INFINITY,
            full: f64::INFINITY,
            again: 0,
            again_height: 0.0,
            later: 0,
            later_height: 0.0,
            more: false,
            rest: f64::INFINITY,
            can_break: false,
            fresh: true,
            expand: true,
        }
    }

    /// One region of exactly this size.
    pub fn one(width: Abs, height: Abs) -> Self {
        Self {
            width,
            height,
            full: height,
            again: 0,
            again_height: 0.0,
            later: 0,
            later_height: 0.0,
            more: false,
            rest: height,
            can_break: false,
            fresh: true,
            expand: true,
        }
    }

    /// The height of the region after this one.
    pub fn next_height(&self) -> Abs {
        if self.again > 0 {
            self.again_height
        } else if self.later > 0 {
            self.later_height
        } else {
            self.rest
        }
    }

    /// The regions that are left once this one is done.
    pub fn next(&self) -> Self {
        let height = self.next_height();
        let again = self.again.saturating_sub(1);
        let later = self.later.saturating_sub(usize::from(self.again == 0));
        Self {
            height,
            full: height,
            again,
            later,
            can_break: self.can_break && (again + later > 0 || self.more),
            fresh: true,
            ..*self
        }
    }

    /// Whether moving on to the next region can give more room.
    pub fn may_progress(&self) -> bool {
        self.can_break
            && (!self.fresh
                || self.next_height() > self.height + 1e-6
                || (self.more && self.rest > self.height + 1e-6))
    }
}

/// What is known about the pages while a header or footer is laid out.
#[derive(Debug, Clone, Default)]
pub struct PageCx {
    /// The place of the page being laid out in the document, starting at 1.
    pub place: usize,
    /// The number the page counts as.
    pub number: usize,
    /// The number of pages found in the previous round.
    pub total: usize,
    /// The numbering pattern of the page setup.
    pub numbering: Option<String>,
}

/// The state shared by all layout steps.
pub struct Engine<'a> {
    /// The fonts.
    pub fonts: &'a FontBook,
    /// The files the document may name.
    pub files: &'a crate::image::Files,
    /// Pictures already looked at, by their source.
    pictures: HashMap<String, std::sync::Arc<crate::image::Picture>>,
    /// The pixels of all different pictures so far.
    picture_pixels: u64,
    /// The limits.
    pub limits: &'a Limits,
    /// Notes for the author of the document; layout went on.
    pub warnings: Vec<String>,
    /// Page facts for headers and footers.
    pub page: PageCx,
    /// Facts gathered from the document before layout.
    pub info: &'a pages::DocInfo,
    /// How deep lists are nested right now.
    pub list_depth: usize,
    /// The numbers of the enclosing numbered lists.
    pub enum_parents: Vec<u64>,
    /// Whether the page count was asked for, so that it has to settle.
    pub used_total: bool,
    /// Where anchors were in the last round.
    pub positions: Option<&'a pages::Positions>,
    /// Whether the page of an anchor was asked for, so that it has to settle.
    pub used_positions: bool,
    started: Instant,
    ticks: u32,
    hyphens: HashMap<(usize, u64), Option<(u16, Abs)>>,
    missing: BTreeSet<char>,
    /// How deep block layout is nested right now.
    pub depth: usize,
    /// The lists of font families that were checked already, by their place.
    /// They are held on to, so that no other list can come to that place.
    font_lists: HashMap<usize, Arc<[String]>>,
    /// How many more bytes may be spent on outlines and repeated content.
    drawing_room: usize,
    /// Whether hidden content is being laid out.
    pub hidden: bool,
    /// The footnotes that have their place at the foot of a page.
    pub notes_placed: std::collections::HashSet<u32>,
    /// Whether the heights of columns are being balanced right now.
    pub balancing: bool,
    /// The caption being laid out, by its place.
    pub caption: Option<usize>,
    /// Whether pictures are part of a figure that is described as a whole.
    pub in_figure: bool,
    /// The last number given to an element.
    elements: u64,
    /// Natural widths of table cells that were measured already.
    pub measured: HashMap<MeasureKey, Abs>,
}

/// What the natural width of a cell depends on: its table and place in it,
/// and what numbers the text inside may show.
pub type MeasureKey = (u32, usize, u64, usize, usize, usize, Vec<u64>);

/// How many bytes one round of layout may spend on outlines and on copies
/// of repeated content, which a few words of a document can ask for.
const DRAWING_ROOM: usize = 1 << 30;
/// The most notes for the author.
const MAX_WARNINGS: usize = 50;

/// How many natural widths are remembered.
pub const MAX_MEASURED: usize = 400_000;

impl<'a> Engine<'a> {
    /// A new engine.
    pub fn new(
        fonts: &'a FontBook,
        files: &'a crate::image::Files,
        limits: &'a Limits,
        info: &'a pages::DocInfo,
    ) -> Self {
        Self {
            fonts,
            files,
            pictures: HashMap::new(),
            picture_pixels: 0,
            limits,
            warnings: Vec::new(),
            page: PageCx::default(),
            info,
            list_depth: 0,
            enum_parents: Vec::new(),
            used_total: false,
            positions: None,
            used_positions: false,
            started: Instant::now(),
            ticks: 0,
            hyphens: HashMap::new(),
            missing: BTreeSet::new(),
            depth: 0,
            balancing: false,
            caption: None,
            in_figure: false,
            elements: 0,
            measured: HashMap::new(),
            notes_placed: std::collections::HashSet::new(),
            font_lists: HashMap::new(),
            drawing_room: DRAWING_ROOM,
            hidden: false,
        }
    }

    /// The key under which the natural width of content is remembered.
    pub fn measure_key(&self, table: u32, cell: usize, size: Abs) -> MeasureKey {
        (
            table,
            cell,
            size.to_bits(),
            self.page.place,
            self.page.total,
            self.list_depth,
            self.enum_parents.clone(),
        )
    }

    /// Counts a unit of work and stops layout once the time is used up.
    pub fn tick(&mut self) -> Result<()> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(64)
            && let Some(max) = self.limits.max_time
            && self.started.elapsed() > max
        {
            return Err(Error::Limit(format!(
                "layout took longer than {} ms",
                max.as_millis()
            )));
        }
        Ok(())
    }

    /// Takes `bytes` from the room for outlines and repeated content.
    pub fn spend(&mut self, bytes: usize) -> Result<()> {
        match self.drawing_room.checked_sub(bytes) {
            Some(left) => {
                self.drawing_room = left;
                Ok(())
            }
            None => Err(Error::Limit(
                "the shapes, codes and repeated content of the document take too much room".into(),
            )),
        }
    }

    /// The time spent so far.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// A number for an element of the document that no other one has.
    pub fn element(&mut self) -> u64 {
        self.elements_from(1)
    }

    /// The first of `count` such numbers.
    pub fn elements_from(&mut self, count: usize) -> u64 {
        let first = self.elements + 1;
        self.elements += count as u64;
        first
    }

    /// A tag for a new element.
    pub fn tag(&mut self, role: crate::frame::Role) -> Vec<crate::frame::Tag> {
        vec![crate::frame::Tag {
            id: self.element(),
            role,
        }]
    }

    /// Where a link leads, with a number of its own.
    pub fn link_to(&mut self, to: Destination) -> crate::style::LinkTo {
        crate::style::LinkTo {
            to,
            id: self.element(),
        }
    }

    /// Records a warning, once, and not endlessly many.
    pub fn warn(&mut self, message: String) {
        if self.warnings.len() < MAX_WARNINGS && !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    /// The font for a style.
    pub fn font(&mut self, style: &Style) -> Result<Font> {
        // Each list of families is checked once, not for every piece of text.
        let list = style.fonts.as_ptr() as usize;
        let fresh = self.font_lists.len() < 4096 && !self.font_lists.contains_key(&list);
        if fresh {
            self.font_lists.insert(list, style.fonts.clone());
        }
        for family in style.fonts.iter().filter(|_| fresh) {
            if !self.fonts.has_family(family) {
                let known = self.fonts.families();
                let hint = crate::decode::closest(family, known.iter().copied())
                    .map(|c| format!("; did you mean \"{c}\"?"))
                    .unwrap_or_default();
                self.warn(format!("the font \"{family}\" is not available{hint}"));
            }
        }
        self.fonts
            .select_first(&style.fonts, style.weight, style.italic)
            .ok_or_else(|| Error::Font("no fonts are available".into()))
    }

    /// The picture a source names: a file handed over, or a `data:`
    /// address.
    pub fn picture(&mut self, src: &str) -> Result<std::sync::Arc<crate::image::Picture>> {
        if let Some(p) = self.pictures.get(src) {
            return Ok(p.clone());
        }
        let shown: String = src.chars().take(60).collect();
        let data = self.files.resolve(src).map_err(Error::Image)?;
        let (format, width, height, dpi) =
            crate::image::probe(&data).map_err(|e| Error::Image(format!("\"{shown}\": {e}")))?;
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.limits.max_image_pixels {
            return Err(Error::Limit(format!(
                "the picture \"{shown}\" has {width} x {height} pixels; the limit is {} pixels",
                self.limits.max_image_pixels
            )));
        }
        self.picture_pixels = self.picture_pixels.saturating_add(pixels);
        if self.picture_pixels > self.limits.max_total_image_pixels {
            return Err(Error::Limit(format!(
                "the pictures of the document have more than {} pixels together",
                self.limits.max_total_image_pixels
            )));
        }
        let picture = std::sync::Arc::new(crate::image::Picture {
            data,
            format,
            width,
            height,
            dpi,
        });
        self.pictures.insert(src.to_owned(), picture.clone());
        Ok(picture)
    }

    /// The glyph and width of a hyphen in a font at a size.
    pub fn hyphen(&mut self, font: &Font, size: Abs) -> Option<(u16, Abs)> {
        let key = (font.id(), size.to_bits());
        if let Some(h) = self.hyphens.get(&key) {
            return *h;
        }
        let h = font.glyph('-').map(|(id, adv)| (id, adv * size));
        self.hyphens.insert(key, h);
        h
    }

    /// Notes that no font has a glyph for a character.
    pub fn warn_missing_glyph(&mut self, c: char) {
        if self.missing.len() < 16 && self.missing.insert(c) {
            self.warn(format!(
                "no font has a glyph for \"{c}\" (U+{:04X})",
                c as u32
            ));
        }
    }

    /// Where a link target leads: a label of the document or a web address.
    /// Only addresses with a harmless scheme become links.
    pub fn destination(&mut self, to: &str) -> Destination {
        if self.info.labels.contains(to) {
            return Destination::Label(Arc::from(to));
        }
        let lower = to.trim().to_ascii_lowercase();
        let allowed = ["http://", "https://", "mailto:", "tel:"]
            .iter()
            .any(|s| lower.starts_with(s));
        if allowed {
            return Destination::Url(Arc::from(to.trim()));
        }
        if !lower.contains(':') && lower.contains('.') && !lower.contains(' ') {
            // "example.com/page" is meant as a web address.
            return Destination::Url(Arc::from(format!("https://{}", to.trim())));
        }
        self.warn(format!(
            "the link target \"{to}\" is neither a label in the document nor an http, https, mailto or tel address"
        ));
        Destination::Label(Arc::from(to))
    }

    /// The text of the current page number.
    pub fn page_number_text(&mut self, pattern: Option<&str>) -> String {
        let pattern = pattern.or(self.page.numbering.as_deref()).unwrap_or("1");
        match Numbering::parse(pattern) {
            Some(n) if n.symbols() >= 2 => {
                self.used_total = true;
                n.apply(&[self.page.number as u64, self.page.total as u64])
            }
            Some(n) => n.apply(&[self.page.number as u64]),
            None => self.page.number.to_string(),
        }
    }

    /// The number of the page an anchor was on in the last round, written
    /// by a pattern or the way that page writes its number.
    pub fn page_number_at(&mut self, anchor: &str, pattern: Option<&str>) -> String {
        self.used_positions = true;
        let (number, own) = self
            .positions
            .and_then(|p| p.numbers.get(*p.page.get(anchor)?).cloned())
            .unwrap_or((1, None));
        let total = self.page.total;
        let before = std::mem::replace(
            &mut self.page,
            PageCx {
                place: 0,
                number,
                total,
                numbering: own,
            },
        );
        let text = self.page_number_text(pattern);
        self.page = before;
        text
    }

    /// The page number, as the document shows it, of the page an anchor
    /// was on in the last round. `None` in the first round.
    pub fn page_of(&mut self, anchor: &str) -> Option<String> {
        self.used_positions = true;
        let positions = self.positions?;
        let page = *positions.page.get(anchor)?;
        let (number, pattern) = positions.numbers.get(page)?;
        // A page that shows no number of its own is counted in digits.
        let pattern = pattern.as_deref().unwrap_or("1");
        Some(match Numbering::parse(pattern) {
            Some(n) => n.apply_last(&[*number as u64]),
            None => number.to_string(),
        })
    }

    /// What a reference shows and where it leads.
    pub fn reference(&mut self, r: &crate::model::Ref) -> (String, Option<Destination>) {
        let Some(target) = self.info.targets.get(&r.to).cloned() else {
            if self.warnings.len() < MAX_WARNINGS {
                let mut names: Vec<&str> = self
                    .info
                    .targets
                    .keys()
                    .map(String::as_str)
                    .take(2000)
                    .collect();
                names.sort_unstable();
                let hint = crate::decode::suggest(&r.to, &names)
                    .map_or(String::new(), |h| format!("; {h}"));
                let shown: String = r.to.chars().take(80).collect();
                self.warn(format!(
                    "a reference points to \"{shown}\", but no heading, figure or table has that label{hint}"
                ));
            }
            return ("??".into(), None);
        };
        let dest = Some(Destination::Label(target.anchor.clone()));
        let lang = self.info.lang.clone();
        if r.form == Some(crate::model::RefForm::Page) {
            let page = self.page_of(&target.anchor).unwrap_or_else(|| "?".into());
            let supplement = r
                .supplement
                .clone()
                .unwrap_or_else(|| pages::word(&lang, "page").to_owned());
            return if supplement.is_empty() {
                (page, dest)
            } else {
                (format!("{supplement}\u{a0}{page}"), dest)
            };
        }
        let supplement = r.supplement.clone().unwrap_or(target.supplement);
        let text = match (&target.number, supplement.is_empty()) {
            (Some(n), true) => n.clone(),
            (Some(n), false) => format!("{supplement}\u{a0}{n}"),
            // What has no number is referred to by its title.
            (None, _) => target.title.clone(),
        };
        (text, dest)
    }

    /// The heading current on the page being set: the first one of the
    /// level that starts on it, or else the last one before it.
    pub fn running_heading(&mut self, level: u8, numbered: bool) -> String {
        self.used_positions = true;
        let Some(positions) = self.positions else {
            return String::new();
        };
        let page = self.page.place.saturating_sub(1);
        let mut current: Option<&pages::OutlineEntry> = None;
        for entry in &self.info.outline {
            if entry.figure || entry.level != level {
                continue;
            }
            match positions.page.get(&entry.anchor) {
                Some(&p) if p < page => current = Some(entry),
                Some(&p) if p == page => {
                    current = Some(entry);
                    break;
                }
                _ => {}
            }
        }
        match current {
            Some(entry) if numbered => entry.title.clone(),
            Some(entry) => entry.text.clone(),
            None => String::new(),
        }
    }

    /// The text of the page count.
    pub fn page_count_text(&mut self, pattern: Option<&str>) -> String {
        self.used_total = true;
        match Numbering::parse(pattern.unwrap_or("1")) {
            Some(n) => n.apply(&[self.page.total as u64]),
            None => self.page.total.to_string(),
        }
    }

    /// The number of a heading, if headings are numbered.
    pub fn heading_number(&self, h: &crate::model::Heading) -> Option<String> {
        self.info.headings.get(&h.serial.0)?.number.clone()
    }

    /// The anchor to place at a heading.
    pub fn heading_anchor(&self, h: &crate::model::Heading) -> Option<Arc<str>> {
        Some(self.info.headings.get(&h.serial.0)?.anchor.clone())
    }

    /// Runs `f` one block level deeper.
    pub fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        // An element in a line of text counts twice here; how deep a document
        // may nest was checked when it was read.
        if self.depth > self.limits.max_depth * 2 + 2 {
            return Err(Error::Limit(format!(
                "blocks are nested deeper than {} levels",
                self.limits.max_depth
            )));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }
}

/// Lays out an element that stands in a line of text.
pub fn layout_inline_object(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Frame> {
    engine.nested(|engine| flow::layout_inline_object(engine, node, style, width))
}
