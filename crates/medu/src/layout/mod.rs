//! Layout: from the document model to frames.

pub mod chart;
pub mod cites;
mod cjk;
pub(crate) mod faults;
pub mod flow;
mod form;
pub mod grid;
pub mod inline;
pub mod math;
pub mod pages;
mod signs;
pub mod unseen;
mod words;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::Limits;
use crate::font::{Font, FontBook};
use crate::frame::{Destination, Frame};
use crate::geom::Abs;
use crate::letter;
use crate::model::{Node, RunningPick};
use crate::numbering::Numbering;
use crate::style::Style;

/// The most places on the axes of variable fonts a document may use.
const MAX_INSTANCES: usize = 1000;

/// Why layout stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A limit was reached.
    Limit(String),
    /// No usable font.
    Font(String),
    /// A picture cannot be used.
    Image(String),
    /// Literature or the style for citing it cannot be used.
    Source(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Limit(m) => write!(f, "limit reached: {m}"),
            Self::Font(m) => write!(f, "font problem: {m}"),
            Self::Image(m) => write!(f, "picture problem: {m}"),
            Self::Source(m) => write!(f, "literature problem: {m}"),
        }
    }
}

/// The result of a layout step.
pub type Result<T> = std::result::Result<T, Error>;

/// The heights of regions to come, shared by all who look ahead.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ahead {
    heights: Option<std::rc::Rc<[Abs]>>,
    /// How many of them are done.
    done: usize,
    /// What margins around the content take from each.
    less: Abs,
}

impl Ahead {
    /// The most regions that are told apart.
    const MAX: usize = 1 << 15;

    /// These heights, as far as they can be told apart.
    pub fn new(heights: impl Iterator<Item = Abs>) -> Self {
        let heights: Vec<Abs> = heights.take(Self::MAX).collect();
        Self {
            heights: (!heights.is_empty()).then(|| heights.into()),
            ..Self::default()
        }
    }

    /// The heights one after the other.
    pub fn iter(&self) -> impl Iterator<Item = Abs> {
        self.heights
            .iter()
            .flat_map(|h| h.iter())
            .skip(self.done)
            .map(|h| (h - self.less).max(1.0))
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.heights
            .as_ref()
            .map_or(0, |h| h.len().saturating_sub(self.done))
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn first(&self) -> Option<Abs> {
        let height = self.heights.as_ref()?.get(self.done)?;
        Some((height - self.less).max(1.0))
    }

    fn after_first(&self) -> Self {
        if self.len() <= 1 {
            return Self::default();
        }
        Self {
            done: self.done + 1,
            ..self.clone()
        }
    }

    /// The same regions with margins of this height in each.
    pub fn less(&self, by: Abs) -> Self {
        Self {
            less: self.less + by,
            ..self.clone()
        }
    }
}

/// The space a block is laid out into: a first region and any number of
/// further regions of equal height.
#[derive(Debug, Clone, PartialEq)]
pub struct Regions {
    /// The available width.
    pub width: Abs,
    /// The height left in the first region. May be infinite.
    pub height: Abs,
    /// The full height of the first region, the base for relative heights.
    pub full: Abs,
    /// The heights of the regions that come next, before those of height
    /// `rest`: other columns beside this one, and pages with less room.
    pub ahead: Ahead,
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
            ahead: Ahead::default(),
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
            ahead: Ahead::default(),
            more: false,
            rest: height,
            can_break: false,
            fresh: true,
            expand: true,
        }
    }

    /// The height of the region after this one.
    pub fn next_height(&self) -> Abs {
        self.ahead.first().unwrap_or(self.rest)
    }

    /// The regions that are left once this one is done.
    pub fn next(&self) -> Self {
        let height = self.next_height();
        let ahead = self.ahead.after_first();
        Self {
            height,
            full: height,
            can_break: self.can_break && (!ahead.is_empty() || self.more),
            fresh: true,
            ahead,
            ..*self
        }
    }

    /// The same regions, of which `count` are lower by `by`, starting with
    /// the one `skip` regions after the first.
    pub fn cut(&self, skip: usize, count: usize, by: Abs) -> Self {
        let lower = |h: Abs| (h - by).max(0.0);
        let cut = skip..skip + count;
        let known = if self.more {
            self.ahead.len().max(cut.end - 1)
        } else {
            self.ahead.len()
        };
        let ahead = self
            .ahead
            .iter()
            .chain(std::iter::repeat(self.rest))
            .take(known)
            .enumerate()
            .map(|(i, h)| if cut.contains(&(i + 1)) { lower(h) } else { h });
        Self {
            height: if skip == 0 {
                lower(self.height)
            } else {
                self.height
            },
            ahead: Ahead::new(ahead),
            ..self.clone()
        }
    }

    /// The same regions, of which those after the first are lower by these
    /// heights.
    pub fn lower(&self, by: &[Abs]) -> Self {
        let known = if self.more {
            self.ahead.len().max(by.len())
        } else {
            self.ahead.len()
        };
        let ahead = self
            .ahead
            .iter()
            .chain(std::iter::repeat(self.rest))
            .take(known)
            .enumerate()
            .map(|(i, h)| (h - by.get(i).unwrap_or(&0.0)).max(0.0));
        Self {
            ahead: Ahead::new(ahead),
            ..self.clone()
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

/// What a running text shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Running {
    /// The headings of a level.
    Heading(u8),
    /// The marks with a name.
    Mark(String),
}

/// The state shared by all layout steps.
pub struct Engine<'a> {
    /// Whether paragraphs also say what their text is, for output that breaks
    /// the lines itself.
    pub says_words: bool,
    /// Whether what is laid out is placed freely over the page.
    pub is_placed: bool,
    /// The fonts.
    pub fonts: &'a FontBook,
    /// The files the document may name.
    pub files: &'a crate::image::Files,
    /// Pictures already looked at, by their source.
    pictures: HashMap<String, std::sync::Arc<crate::image::Picture>>,
    /// The PDF files that were opened.
    #[cfg(feature = "pdf-pages")]
    pdfs: HashMap<String, std::rc::Rc<crate::drawing::pdf::Source>>,
    /// How many drawings are being read right now, one within the other.
    pub drawings: usize,
    /// The pixels of all different pictures so far.
    pub picture_pixels: u64,
    /// How many pixels of photos may still be read to see if all are there.
    photo_pixels: u64,
    /// The limits.
    pub limits: &'a Limits,
    /// Notes for the author of the document; layout went on.
    pub warnings: Vec<String>,
    /// By how much the widest line reached beyond its room since this was
    /// last set to 0.
    pub overflow: Abs,
    /// Where lines may end inside of words written together, by text. The
    /// search takes long, and the same text is often set several times.
    pub words: HashMap<String, std::rc::Rc<[usize]>>,
    /// Whether it is tried out how content fits. What is too wide is then
    /// the business of the one who tries.
    pub trying: bool,
    /// Page facts for headers and footers.
    pub page: PageCx,
    /// Facts gathered from the document before layout.
    pub info: &'a pages::DocInfo,
    /// The room beside the text, at its start, if it stands in one column.
    pub beside: Abs,
    /// How deep lists are nested right now.
    pub list_depth: usize,
    /// The numbers of the enclosing numbered lists.
    pub enum_parents: Vec<u64>,
    /// Whether the page count was asked for, so that it has to settle.
    pub used_total: bool,
    /// Where anchors were in the last round.
    pub positions: Option<&'a pages::Positions>,
    /// On which pages headings of a level and marks of a name stand: the
    /// first and the last one of each page.
    running: HashMap<Running, BTreeMap<usize, (usize, usize)>>,
    /// Whether the page of an anchor was asked for, so that it has to settle.
    pub used_positions: bool,
    started: Instant,
    ticks: u32,
    /// The work that went into leaving just enough room for notes.
    note_work: u32,
    hyphens: HashMap<(usize, u64), Option<(u16, Abs)>>,
    /// The letters that no font has.
    pub missing: BTreeSet<char>,
    /// Those that a font has, but none together with the rest of their sign.
    pub apart_only: BTreeSet<char>,
    /// The glyphs that were looked at: their fonts and numbers.
    glyphs: std::collections::HashSet<(usize, u16)>,
    /// How much they may still weigh, in bytes.
    glyph_weight: usize,
    /// How deep block layout is nested right now.
    pub depth: usize,
    /// The lists of font families that were checked already, by their place.
    /// They are held on to, so that no other list can come to that place.
    font_lists: HashMap<usize, Arc<[String]>>,
    /// What was said about a font, by its number.
    told: std::collections::HashSet<(usize, u8)>,
    /// The features (`false`) and axes (`true`) of fonts that were asked for,
    /// and whether a font had them.
    wishes: HashMap<(bool, [u8; 4]), bool>,
    /// Outlines of glyphs that lines along a text leave gaps for.
    outlines: HashMap<(usize, u16), Arc<[crate::frame::PathItem]>>,
    /// Variable fonts at the places that were asked for.
    instances: HashMap<Vec<u64>, Font>,
    /// How text is shaped with a font in a script, language and direction. The
    /// plans used last come first.
    plans: Vec<(Font, Arc<harfrust::ShapePlan>)>,
    /// Room for shaping, which is used again and again.
    pub shaping: Option<harfrust::Buffer>,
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
    /// By how much diagrams in a figure are to be lower than they could be.
    pub less: Abs,
    /// The last number given to an element.
    elements: u64,
    /// The font for formulas, once it is known.
    pub math_font: Option<Font>,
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
/// How many letters without a glyph are counted.
const MAX_MISSING: usize = 1000;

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
            says_words: false,
            is_placed: false,
            fonts,
            files,
            pictures: HashMap::new(),
            #[cfg(feature = "pdf-pages")]
            pdfs: HashMap::new(),
            drawings: 0,
            picture_pixels: 0,
            photo_pixels: 1_000_000_000,
            limits,
            warnings: Vec::new(),
            page: PageCx::default(),
            info,
            beside: 0.0,
            list_depth: 0,
            enum_parents: Vec::new(),
            used_total: false,
            positions: None,
            used_positions: false,
            running: HashMap::new(),
            started: Instant::now(),
            ticks: 0,
            note_work: 0,
            hyphens: HashMap::new(),
            missing: BTreeSet::new(),
            apart_only: BTreeSet::new(),
            glyphs: std::collections::HashSet::new(),
            glyph_weight: 128 * 1024 * 1024,
            depth: 0,
            balancing: false,
            caption: None,
            in_figure: false,
            less: 0.0,
            elements: 0,
            math_font: None,
            measured: HashMap::new(),
            notes_placed: std::collections::HashSet::new(),
            font_lists: HashMap::new(),
            told: std::collections::HashSet::new(),
            wishes: HashMap::new(),
            overflow: 0.0,
            trying: false,
            words: HashMap::new(),
            instances: HashMap::new(),
            plans: Vec::new(),
            shaping: None,
            outlines: HashMap::new(),
            drawing_room: DRAWING_ROOM,
            hidden: false,
        }
    }

    /// How to shape what is in a buffer. Finding this out takes longer than
    /// shaping a word, so it is remembered.
    pub fn plan(
        &mut self,
        font: &Font,
        buffer: &harfrust::Buffer,
        features: &[harfrust::Feature],
    ) -> Arc<harfrust::ShapePlan> {
        const MOST: usize = 32;
        let (way, script) = (buffer.direction(), buffer.script());
        let key = harfrust::ShapePlanKey::new(font.parsed(), script, way)
            .language(buffer.language())
            .features(features);
        let known = self
            .plans
            .iter()
            .position(|(f, plan)| f == font && key.matches(plan));
        if let Some(at) = known {
            self.plans[..=at].rotate_right(1);
        } else {
            let language = buffer.language();
            let plan = harfrust::ShapePlan::new(font.parsed(), way, script, language, features);
            self.plans.truncate(MOST - 1);
            self.plans.insert(0, (font.clone(), Arc::new(plan)));
        }
        self.plans[0].1.clone()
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
            // What is left of the time of the call is no number to tell.
            return Err(Error::Limit(
                "the time for the document (max_time) ran out during layout".into(),
            ));
        }
        Ok(())
    }

    /// Counts many small units of work at once.
    pub fn ticks(&mut self, n: usize) -> Result<()> {
        for _ in 0..n {
            self.tick()?;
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

    /// Until when drawing may go on.
    pub fn clock(&self) -> crate::export::draw::Clock {
        crate::export::draw::Clock {
            until: self.limits.max_time.map(|max| self.started + max),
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

    /// Says that a shape holds no text. What is placed freely over the page
    /// has no place where there are no pages.
    pub fn ornament(&mut self, frame: &mut Frame, width: Abs) {
        if self.says_words && !self.is_placed {
            let tags = self.tag(crate::frame::Role::Ornament {
                wide: frame.size.w > 0.99 * width,
            });
            frame.tag(tags);
        }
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

    /// Where lines may end inside of words written together.
    pub fn word_breaks(&mut self, text: &str) -> Result<std::rc::Rc<[usize]>> {
        if !words::is_needed(text) {
            return Ok(std::rc::Rc::default());
        }
        if let Some(known) = self.words.get(text) {
            return Ok(known.clone());
        }
        let found: std::rc::Rc<[usize]> = words::breaks_in(text, &mut || self.tick())?.into();
        if self.words.len() < 10_000 {
            self.words.insert(text.to_owned(), found.clone());
        }
        Ok(found)
    }

    /// Lays out something whose width does not follow from the room around
    /// it. Lines too wide for it count only as far as they reach beyond
    /// that room; `left` is what remains of it to the right.
    pub fn apart<T>(&mut self, left: Abs, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let before = std::mem::replace(&mut self.overflow, 0.0);
        let trying = std::mem::replace(&mut self.trying, false);
        let out = f(self);
        let over = std::mem::replace(&mut self.overflow, before);
        self.trying = trying;
        if over > 0.0 {
            self.overflow = self.overflow.max(over - left);
        }
        out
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
                let here = self.fonts_here();
                self.warn(format!(
                    "the font \"{family}\" is not available{hint}; {here}"
                ));
            }
        }
        self.fonts
            .select_first(&style.fonts, style.face())
            .ok_or_else(|| Error::Font("no fonts are available".into()))
            .map(|font| {
                self.compare(&font, style);
                self.instance(font, style)
            })
    }

    /// Says so if a font is far from what was asked for.
    fn compare(&mut self, font: &Font, style: &Style) {
        let face = style.face();
        let upright = face.italic && !font.slants();
        let other = !style.fonts.iter().any(|f| font.info().is_named(f))
            && style.fonts.iter().any(|f| font.info().is_called(f))
            && font.is_far(face);
        for (odd, what) in [(upright, 0u8), (other, 1)] {
            if !odd || self.told.len() >= 4096 || !self.told.insert((font.id(), what)) {
                continue;
            }
            let name = &font.info().family;
            self.warn(if what == 0 {
                format!("the font \"{name}\" has no italic letters; upright ones are used")
            } else {
                let asked = style
                    .fonts
                    .iter()
                    .find(|f| font.info().is_called(f))
                    .map_or("", String::as_str);
                format!("of the font \"{asked}\" there is only \"{name}\"; it is used instead")
            });
        }
    }

    /// Notes which features and axes a text asks for, and whether a font it
    /// is set in has them.
    fn note_wishes(&mut self, font: &Font, style: &Style) {
        let on = style.features.iter().filter(|(_, value)| *value != 0);
        let features = on.map(|(tag, _)| (false, *tag));
        let axes = style.variations.iter().map(|(tag, _)| (true, *tag));
        for wish in features.chain(axes) {
            if self.wishes.get(&wish) == Some(&true) {
                continue;
            }
            let met = if wish.0 {
                font.has_axis(wish.1)
            } else {
                font.has_feature(wish.1)
            };
            if met || self.wishes.len() < 1024 {
                self.wishes.insert(wish, met);
            }
        }
    }

    /// Warns of the features and axes that no font of the document has.
    pub fn report_wishes(&mut self) {
        let mut unmet: Vec<_> = self.wishes.iter().filter(|(_, met)| !**met).collect();
        unmet.sort_unstable();
        let messages: Vec<String> = unmet
            .into_iter()
            .map(|((axis, tag), _)| {
                let kind = if *axis { "axis" } else { "feature" };
                let tag = String::from_utf8_lossy(tag);
                format!("no font used here has the {kind} \"{tag}\"")
            })
            .collect();
        for message in messages {
            self.warn(message);
        }
    }

    /// The font as this style wants it, if it is a variable one.
    pub fn instance(&mut self, font: Font, style: &Style) -> Font {
        self.note_wishes(&font, style);
        let place = font.place_for(style.face(), style.size, &style.variations);
        if place.is_empty() {
            return font;
        }
        let key: Vec<u64> =
            std::iter::once(font.id() as u64)
                .chain(place.iter().flat_map(|(tag, value)| {
                    [u64::from(u32::from_be_bytes(*tag)), value.to_bits()]
                }))
                .collect();
        if let Some(known) = self.instances.get(&key) {
            return known.clone();
        }
        if self.instances.len() >= MAX_INSTANCES {
            self.warn(format!(
                "more than {MAX_INSTANCES} variants of fonts are used; further ones look like the font itself"
            ));
            return font;
        }
        let id = self.fonts.fonts().len() + self.instances.len();
        let made = font.at_place(place, id).unwrap_or(font);
        self.instances.insert(key, made.clone());
        made
    }

    /// Draws a diagram and gives the name it is known by as a picture.
    pub fn diagram(&mut self, parsed: &std::sync::Arc<crate::diagram::Parsed>) -> Result<String> {
        // No file can have such a name.
        let name = format!("\u{1}diagram {}", parsed.number);
        if !self.pictures.contains_key(&name) {
            let until = self.limits.max_time.map(|max| self.started + max);
            let mut notes = Vec::new();
            let svg = parsed
                .svg(until, &mut |note| notes.push(note))
                .map_err(|e| Error::Image(format!("a diagram cannot be drawn: {e}")))?;
            for note in notes {
                self.warn(note);
            }
            self.drawn(name.clone(), "diagram".into(), svg)?;
        }
        Ok(name)
    }

    /// A number for a font that comes from another document.
    #[cfg(feature = "pdf-pages")]
    pub fn font_number(&mut self) -> Option<usize> {
        (self.instances.len() < MAX_INSTANCES)
            .then(|| self.fonts.fonts().len() + self.instances.len())
    }

    /// Keeps the number of such a font from being given out again.
    #[cfg(feature = "pdf-pages")]
    pub fn keep_font(&mut self, font: &Font) {
        self.instances
            .insert(vec![u64::MAX, font.id() as u64], font.clone());
    }

    /// Draws a page of a PDF file.
    #[cfg(feature = "pdf-pages")]
    fn pdf_page(
        &mut self,
        src: &str,
        shown: String,
        data: crate::image::FileBytes,
        page: u32,
        fields: bool,
    ) -> Result<crate::image::Picture> {
        let source = self.pdf_source(src, &shown, &data)?;
        let drawing = crate::drawing::pdf::read(self, &source, page, fields, &shown)?;
        let size = drawing.frame.size;
        Ok(crate::image::Picture {
            name: shown,
            data,
            format: crate::image::ImageFormat::Svg,
            width: size.w.round().max(1.0) as u32,
            height: size.h.round().max(1.0) as u32,
            dpi: 72.0,
            turn: 1,
            profile: None,
            drawing: Some(drawing),
        })
    }

    /// The numbers of the pages that ranges name in a PDF file.
    #[cfg(feature = "pdf-pages")]
    pub fn pdf_numbers(&mut self, src: &str, ranges: &[(u32, u32)]) -> Result<Vec<u32>> {
        let shown: String = src.chars().take(60).collect();
        let data = self.files.resolve(src).map_err(Error::Image)?;
        if !crate::image::is_pdf(&data) {
            return Err(Error::Image(format!(
                "\"{shown}\" has no pages; `pages` is for PDF files"
            )));
        }
        let source = self.pdf_source(src, &shown, &data)?;
        let count = u32::try_from(crate::drawing::pdf::pages(&source)).unwrap_or(u32::MAX);
        let mut all = Vec::new();
        for (from, to) in ranges {
            if *from > count || (*to > count && *to != u32::MAX) {
                let wrong = if *from > count { from } else { to };
                return Err(Error::Image(format!(
                    "the PDF \"{shown}\" has no page {wrong}, only {count}"
                )));
            }
            all.extend(*from..=(*to).min(count));
            if all.len() > self.limits.max_pages {
                return Err(Error::Limit(format!(
                    "more than {} pages of the PDF \"{shown}\" are asked for",
                    self.limits.max_pages
                )));
            }
        }
        Ok(all)
    }

    /// Gives the error that says what is missing.
    #[cfg(not(feature = "pdf-pages"))]
    pub fn pdf_numbers(&mut self, src: &str, _: &[(u32, u32)]) -> Result<Vec<u32>> {
        self.picture_page(src, Some(1), false)?;
        Ok(vec![1])
    }

    /// Opens a PDF file, or gives it back if it is open.
    #[cfg(feature = "pdf-pages")]
    fn pdf_source(
        &mut self,
        src: &str,
        shown: &str,
        data: &crate::image::FileBytes,
    ) -> Result<std::rc::Rc<crate::drawing::pdf::Source>> {
        Ok(match self.pdfs.get(src) {
            Some(source) => source.clone(),
            None => {
                let source = crate::drawing::pdf::open(data).map_err(|e| {
                    Error::Image(format!("the PDF \"{shown}\" cannot be read: {e}"))
                })?;
                let source = std::rc::Rc::new(source);
                self.pdfs.insert(src.to_owned(), source.clone());
                source
            }
        })
    }

    #[cfg(not(feature = "pdf-pages"))]
    fn pdf_page(
        &mut self,
        _: &str,
        shown: String,
        _: crate::image::FileBytes,
        _: u32,
        _: bool,
    ) -> Result<crate::image::Picture> {
        Err(Error::Image(format!(
            "\"{shown}\" is a PDF; this build of Medu needs the feature \"pdf-pages\" for it"
        )))
    }

    /// Reads a drawing and remembers it as a picture under a key.
    fn drawn(
        &mut self,
        key: String,
        shown: String,
        data: crate::image::FileBytes,
    ) -> Result<std::sync::Arc<crate::image::Picture>> {
        let drawing = crate::drawing::read(self, &data, &shown)?;
        let size = drawing.frame.size;
        let picture = std::sync::Arc::new(crate::image::Picture {
            name: shown,
            data,
            format: crate::image::ImageFormat::Svg,
            width: size.w.round().max(1.0) as u32,
            height: size.h.round().max(1.0) as u32,
            dpi: 96.0,
            turn: 1,
            profile: None,
            drawing: Some(drawing),
        });
        self.pictures.insert(key, picture.clone());
        Ok(picture)
    }

    /// The picture a source names: a file handed over, or a `data:`
    /// address.
    pub fn picture(&mut self, src: &str) -> Result<std::sync::Arc<crate::image::Picture>> {
        self.picture_page(src, None, false)
    }

    /// The same, or a page of a PDF file, counted from 1.
    pub fn picture_page(
        &mut self,
        src: &str,
        page: Option<u32>,
        fields: bool,
    ) -> Result<std::sync::Arc<crate::image::Picture>> {
        let key = match page {
            None if !fields => src.to_owned(),
            n => format!("\u{1}page {} {fields} {src}", n.unwrap_or(1)),
        };
        if let Some(p) = self.pictures.get(&key) {
            return Ok(p.clone());
        }
        let shown: String = src.chars().take(60).collect();
        let data = self.files.resolve(src).map_err(Error::Image)?;
        if crate::image::is_pdf(&data) {
            let picture = self.pdf_page(src, shown, data, page.unwrap_or(1), fields)?;
            let picture = std::sync::Arc::new(picture);
            self.pictures.insert(key, picture.clone());
            return Ok(picture);
        }
        if page.is_some() || fields {
            let word = if fields { "fields" } else { "page" };
            return Err(Error::Image(format!(
                "\"{shown}\" has no pages; `{word}` is for PDF files"
            )));
        }
        if crate::drawing::is_svg(&data) {
            return self.drawn(key, shown, data);
        }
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
        let is_cut = crate::image::is_cut(&data, format);
        if is_cut {
            self.warn(format!(
                "the file of the picture \"{shown}\" has no end, so a part of the picture may be missing"
            ));
        }
        let (turn, clean) = crate::image::cleaned(&data, format);
        let data = clean.map_or(data, std::sync::Arc::new);
        if format == crate::image::ImageFormat::Jpeg {
            // Some photos are drawn several times, each time a little sharper.
            let times = data.windows(2).filter(|w| *w == [0xff, 0xda]).count() as u64;
            let work = pixels.saturating_mul(times.max(1));
            if let Some(left) = self.photo_pixels.checked_sub(work) {
                self.photo_pixels = left;
                if crate::export::pixels::whole_jpeg(&data).is_none() {
                    self.warn(format!(
                        "a part of the picture \"{shown}\" is missing or damaged; programs show it in different ways, and the PDF cannot be signed"
                    ));
                }
            }
        }
        // Unpacking a profile takes up to some milliseconds.
        self.ticks(500)?;
        let settled = crate::profile::settled(&data, format);
        if let Some(why) = settled.why {
            self.warn(format!(
                "the colour profile of the picture \"{shown}\" is left out: {why}"
            ));
        }
        let data = settled.data.map_or(data, std::sync::Arc::new);
        let profile = settled.version;
        let picture = std::sync::Arc::new(crate::image::Picture {
            name: src.chars().take(60).collect(),
            data,
            format,
            width,
            height,
            dpi,
            turn,
            profile,
            drawing: None,
        });
        self.pictures.insert(src.to_owned(), picture.clone());
        Ok(picture)
    }

    /// The outline of a glyph in multiples of the font size; empty if it has
    /// none.
    pub fn outline(&mut self, font: &Font, id: u16) -> Arc<[crate::frame::PathItem]> {
        let key = (font.id(), id);
        if let Some(known) = self.outlines.get(&key) {
            return known.clone();
        }
        if self.outlines.len() >= 10_000 {
            self.outlines.clear();
        }
        let path: Arc<[_]> =
            crate::export::draw::outline(font, harfrust::GlyphId::new(u32::from(id)))
                .unwrap_or_default()
                .into();
        self.outlines.insert(key, path.clone());
        path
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

    /// Notes that a character is printed as an empty box.
    pub fn warn_missing_glyph(&mut self, c: char, style: &crate::style::Style) {
        if self.missing.contains(&c) || self.apart_only.contains(&c) {
            return;
        }
        let found = self
            .fonts
            .select_fallback(&style.fonts, style.face(), &[], |f| f.covers(c));
        let set = match found {
            None => &mut self.missing,
            Some(_) => &mut self.apart_only,
        };
        if set.len() < MAX_MISSING {
            set.insert(c);
        }
    }

    /// Warns of the characters that are printed as boxes, all at once, and
    /// however many warnings there are.
    pub fn report_missing(&mut self) {
        let here = self.fonts_here();
        if !self.missing.is_empty() {
            let shown = Self::letters(&self.missing);
            self.warnings
                .push(format!("no font has a glyph for {shown}; {here}"));
        }
        if !self.apart_only.is_empty() {
            let shown = Self::letters(&self.apart_only);
            self.warnings.push(format!(
                "no font has all of the signs that {shown} is a part of, so that a box is printed; {here}"
            ));
        }
    }

    fn letters(set: &BTreeSet<char>) -> String {
        const SHOWN: usize = 12;
        let one = |c: &char| {
            let code = *c as u32;
            if crate::is_hidden(*c) {
                format!("U+{code:04X}")
            } else {
                format!("\"{c}\" (U+{code:04X})")
            }
        };
        let shown: Vec<String> = set.iter().take(SHOWN).map(one).collect();
        let more = match set.len().saturating_sub(SHOWN) {
            0 => String::new(),
            n if set.len() >= MAX_MISSING => format!(" and at least {n} more"),
            n => format!(" and {n} more"),
        };
        format!("{}{more}", shown.join(", "))
    }

    /// Which fonts there are, and how to get others.
    pub fn fonts_here(&self) -> String {
        const SHOWN: usize = 12;
        let all = self.fonts.families();
        let name = |family: &&str| {
            let seen = family.chars().filter(|c| !crate::is_hidden(*c));
            format!("\"{}\"", seen.take(64).collect::<String>())
        };
        let shown: Vec<String> = all.iter().take(SHOWN).map(name).collect();
        let more = match all.len().saturating_sub(SHOWN) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(
            "the fonts here are {}{more}; another one can be handed over as a font file (.ttf or .otf)",
            shown.join(", ")
        )
    }

    /// Looks once at each glyph that is written, and at the one that stands for
    /// those that are missing, which is always in the file. Each variant of a
    /// font is written on its own.
    pub fn look_at_glyph(&mut self, font: &Font, id: u16) -> Result<()> {
        if !self.glyphs.insert((font.id(), id)) {
            return Ok(());
        }
        self.look_at_glyph(font, 0)?;
        let name = &font.info().family;
        let heavy = || {
            Error::Limit(format!(
                "the letters of the font \"{name}\" have too many lines, curves or pixels"
            ))
        };
        let found = letter::look_at(font, id).map_err(|fault| match fault {
            letter::Fault::Broken => Error::Font(format!(
                "the font \"{name}\" is damaged: its glyph {id} cannot be drawn"
            )),
            letter::Fault::Heavy => heavy(),
        })?;
        if found.is_odd {
            self.warn(format!(
                "the font \"{name}\" is damaged: programs show one of its letters in different ways, and the PDF cannot be signed"
            ));
        }
        let left = (
            self.glyph_weight.checked_sub(found.weight),
            self.photo_pixels.checked_sub(found.pixels),
        );
        let (Some(weight), Some(pixels)) = left else {
            return Err(heavy());
        };
        (self.glyph_weight, self.photo_pixels) = (weight, pixels);
        Ok(())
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
        let odd = |c: char| c.is_whitespace() || c.is_control();
        if allowed && to.trim().contains(odd) {
            self.warn(format!(
                "the link target \"{}\" has a space or a control character in it, so it is no address; a space is written as %20",
                to.trim().replace(odd, " ")
            ));
            return Destination::Label(Arc::from(to));
        }
        if allowed {
            return Destination::Url(Arc::from(to.trim()));
        }
        if !lower.contains(':') && lower.contains('.') && !lower.contains(odd) {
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

    /// What a reference shows, the word in it before the number, and where it
    /// leads.
    pub fn reference(&mut self, r: &crate::model::Ref) -> (String, String, Option<Destination>) {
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
                    "a reference points to \"{shown}\", but no heading, figure, table or equation has that label{hint}"
                ));
            }
            return ("??".into(), String::new(), None);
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
                (page, supplement, dest)
            } else {
                (format!("{supplement}\u{a0}{page}"), supplement, dest)
            };
        }
        let supplement = r.supplement.clone().unwrap_or(target.supplement);
        match (&target.number, supplement.is_empty()) {
            (Some(n), true) => (n.clone(), supplement, dest),
            (Some(n), false) => (format!("{supplement}\u{a0}{n}"), supplement, dest),
            // What has no number is referred to by its title.
            (None, _) => (target.title.clone(), String::new(), dest),
        }
    }

    /// Which of some places in the document counts on the page being set.
    /// `places` gives the anchors with their index, in the order of the
    /// document; they are looked at once for each `name`.
    fn picked<'p>(
        &mut self,
        name: Running,
        places: impl Iterator<Item = (usize, &'p Arc<str>)>,
        pick: RunningPick,
    ) -> Option<usize> {
        self.used_positions = true;
        let positions = self.positions?;
        let page = self.page.place.saturating_sub(1);
        let on_pages = self.running.entry(name).or_insert_with(|| {
            let mut out: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
            for (i, anchor) in places {
                if let Some(&p) = positions.page.get(anchor) {
                    out.entry(p).or_insert((i, i)).1 = i;
                }
            }
            out
        });
        let before = || {
            on_pages
                .range(..page)
                .next_back()
                .map(|(_, (_, last))| *last)
        };
        let here = on_pages.get(&page);
        match pick {
            RunningPick::First => here.map(|h| h.0).or_else(before),
            RunningPick::Last => here.map(|h| h.1).or_else(before),
            RunningPick::Before => before(),
        }
    }

    /// The heading current on the page being set.
    pub fn running_heading(&mut self, h: &crate::model::RunningHeading) -> String {
        let outline = &self.info.outline;
        let of_level = outline
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.figure && e.level == h.level)
            .map(|(i, e)| (i, &e.anchor));
        let found = self.picked(Running::Heading(h.level), of_level, h.pick);
        match found.map(|i| &outline[i]) {
            Some(e) if h.numbered => e.title.clone(),
            Some(e) => e.text.clone(),
            None => String::new(),
        }
    }

    /// The text of the mark that counts on the page being set.
    pub fn running(&mut self, r: &crate::model::Running) -> Option<&'a [crate::model::Node]> {
        let marks = &self.info.marks;
        let key = Running::Mark(r.name.clone());
        let Some(places) = self.info.mark_names.get(&r.name) else {
            if self.warnings.len() < MAX_WARNINGS
                && self.running.insert(key, BTreeMap::new()).is_none()
            {
                let names = self.info.mark_names.keys().take(2000);
                let hint = crate::decode::closest(&r.name, names.map(String::as_str))
                    .map_or(String::new(), |n| format!("; did you mean \"{n}\"?"));
                let shown: String = r.name.chars().take(80).collect();
                self.warn(format!("there is no mark with the name \"{shown}\"{hint}"));
            }
            return None;
        };
        let named = places.iter().map(|&i| (i, &marks[i].anchor));
        let i = self.picked(key, named, r.pick)?;
        Some(marks[i].body.as_slice())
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

/// Lays out a box that takes the room a line has left.
pub fn layout_in_gap(
    engine: &mut Engine,
    node: &Node,
    style: &Rc<Style>,
    width: Abs,
) -> Result<Frame> {
    engine.nested(|engine| flow::layout_in_gap(engine, node, style, width, Some(width)))
}
