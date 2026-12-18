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
            rest: height,
            can_break: false,
            fresh: true,
            expand: true,
        }
    }

    /// Whether moving on to the next region can give more room.
    pub fn may_progress(&self) -> bool {
        self.can_break && (!self.fresh || self.rest > self.height + 1e-6)
    }
}

/// What is known about the pages while a header or footer is laid out.
#[derive(Debug, Clone, Default)]
pub struct PageCx {
    /// The number of the page being laid out, starting at 1.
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
    started: Instant,
    ticks: u32,
    hyphens: HashMap<(usize, u64), Option<(u16, Abs)>>,
    missing: BTreeSet<char>,
    /// How deep block layout is nested right now.
    pub depth: usize,
}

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
            started: Instant::now(),
            ticks: 0,
            hyphens: HashMap::new(),
            missing: BTreeSet::new(),
            depth: 0,
        }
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

    /// The time spent so far.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Records a warning, once, and not endlessly many.
    pub fn warn(&mut self, message: String) {
        if self.warnings.len() < 50 && !self.warnings.contains(&message) {
            self.warnings.push(message);
        }
    }

    /// The font for a style.
    pub fn font(&mut self, style: &Style) -> Result<Font> {
        for family in style.fonts.iter() {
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
        let data = match crate::image::data_uri(src) {
            Some(Ok(bytes)) => std::sync::Arc::new(bytes),
            Some(Err(message)) => return Err(Error::Image(message)),
            None => match self.files.get(src) {
                Some(data) => data.clone(),
                None => {
                    let names: Vec<&str> = self.files.names().take(2000).collect();
                    let hint = crate::decode::suggest(src, &names)
                        .map_or(String::new(), |h| format!("; {h}"));
                    return Err(Error::Image(format!(
                        "there is no file named \"{shown}\"{hint}; a picture is a file handed over by name or a data: address"
                    )));
                }
            },
        };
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
        self.info.headings.get(&pages::node_id(h))?.number.clone()
    }

    /// The anchor to place at a heading.
    pub fn heading_anchor(&self, h: &crate::model::Heading) -> Option<Arc<str>> {
        Some(self.info.headings.get(&pages::node_id(h))?.anchor.clone())
    }

    /// Runs `f` one block level deeper.
    pub fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= self.limits.max_depth {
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
