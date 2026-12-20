//! What a glyph weighs: how much is written into a PDF for it. A few bytes of
//! a font can become many there, because all that a glyph calls is written out.

use std::cell::Cell;
use std::collections::HashMap;

use harfrust::font::glyph::bitmap::{BitmapGlyph, Pixels};
use harfrust::font::glyph::color::{Brush, CompositeMode, PaintSink};
use read_fonts::model::Error as ReadError;
use read_fonts::ps::cff::blend::BlendState;
use read_fonts::ps::cff::{CffFontRef, index::Index};
use read_fonts::ps::charstring::{self, CharstringContext, CharstringKind, CommandSink};
use read_fonts::tables::glyf::Glyph;
use read_fonts::types::{BoundingBox, Fixed, GlyphId, Matrix, Tag};
use read_fonts::{FontRef, TableProvider};

use crate::font::Font;

/// The most that a glyph may weigh, in bytes.
pub(crate) const MAX_WEIGHT: usize = 4 * 1024 * 1024;
/// The most parts and points of a glyph that is made of others.
const MAX_PARTS: usize = 2048;
const MAX_POINTS: usize = 65_536;
/// How deep the parts may lie in each other for all programs.
const MAX_DEPTH: usize = 30;
/// The most pixels of a glyph that is a picture. Others have some ten
/// thousand.
const MAX_PIXELS: u64 = 4_000_000;
/// The most bytes of a colour profile in such a picture.
const MAX_PROFILE: u64 = 4 * 1024 * 1024;
/// What is written for a fill, a stop of a gradient and a layer.
const FILL: usize = 128;
const STOP: usize = 64;
const LAYER: usize = 1024;

/// What was found about a glyph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Letter {
    /// What it weighs, in bytes.
    pub weight: usize,
    /// The work for its pictures, in pixels.
    pub pixels: u64,
    /// Whether it has colours or is a picture, so that it is written once more
    /// for each colour of a text.
    pub is_colored: bool,
    /// Whether programs show it in their own ways.
    pub is_odd: bool,
}

/// Why a glyph cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// It cannot be drawn.
    Broken,
    /// It is too large.
    Heavy,
}

/// Looks at a glyph before it is written.
pub(crate) fn look_at(font: &Font, id: u16) -> Result<Letter, Fault> {
    let id = GlyphId::new(u32::from(id));
    let file = FontRef::from_index((**font.data()).as_ref(), font.index());
    let file = file.map_err(|_| Fault::Broken)?;
    let mut scale = Scale {
        file: &file,
        is_moved: !font.place().is_empty(),
        is_odd: false,
        known: HashMap::new(),
    };
    let mut found = Letter {
        weight: scale.outline(id)?,
        ..Letter::default()
    };
    // Wider ones would be written with a width below zero.
    let width = file.hmtx().ok().and_then(|all| all.advance(id));
    found.is_odd = scale.is_odd || width.is_none_or(|w| w > i16::MAX as u16);
    if let Some(glyph) = font.parsed().color_glyphs().get(id) {
        let colors = file.cpal().ok().and_then(|all| {
            let records = all.color_records_array()?.ok()?;
            Some(records.len())
        });
        let mut weigher = Weigher {
            scale,
            colors: colors.unwrap_or(0),
            clips: Vec::new(),
            spent: 0,
            fault: None,
        };
        let painted = glyph.paint(&mut weigher);
        if let Some(fault) = weigher.fault {
            return Err(fault);
        }
        painted.map_err(|_| Fault::Broken)?;
        found.weight += weigher.spent;
        found.is_colored = true;
    }
    for strike in font.parsed().bitmap_strikes().iter().take(256) {
        if let Some(picture) = strike.get(id) {
            found.pixels += pixels(&picture)?;
            found.is_colored = true;
        }
    }
    if found.weight > MAX_WEIGHT {
        return Err(Fault::Heavy);
    }
    Ok(found)
}

/// The work for a glyph that is a picture. Only PNG files are drawn.
fn pixels(picture: &BitmapGlyph) -> Result<u64, Fault> {
    let Pixels::Png(data) = picture.pixels() else {
        return Ok(0);
    };
    let number = |at: usize| {
        let four = data.get(at..at + 4)?;
        Some(u64::from(u32::from_be_bytes(four.try_into().ok()?)))
    };
    // The measures come first in such a file; without them it is none.
    let (Some(width), Some(height)) = (number(16), number(20)) else {
        return Ok(0);
    };
    let mut work = width * height;
    if work > MAX_PIXELS {
        return Err(Fault::Heavy);
    }
    work += data.len() as u64;
    let mut at = 8;
    while let (Some(length), Some(name)) = (number(at), data.get(at + 4..at + 8)) {
        let end = (at + 8).saturating_add(length as usize);
        if name == b"iCCP"
            && let Some(body) = data.get(at + 8..end)
            && let Some(name) = body.iter().position(|b| *b == 0)
            && let Some(packed) = body.get(name + 2..)
        {
            let plain = flate2::read::ZlibDecoder::new(packed);
            let mut plain = std::io::Read::take(plain, MAX_PROFILE + 1);
            // One that is damaged counts as far as it goes.
            let mut size = 0_u64;
            let mut part = [0; 4096];
            while let Ok(n @ 1..) = std::io::Read::read(&mut plain, &mut part) {
                size += n as u64;
            }
            if size > MAX_PROFILE {
                return Err(Fault::Heavy);
            }
            work += size;
        }
        at = end.saturating_add(4);
        if at >= data.len() {
            break;
        }
    }
    Ok(work)
}

/// Weighs outlines.
struct Scale<'a> {
    file: &'a FontRef<'a>,
    /// Whether the font is another one than the file holds at first.
    is_moved: bool,
    is_odd: bool,
    known: HashMap<GlyphId, usize>,
}

impl Scale<'_> {
    fn outline(&mut self, id: GlyphId) -> Result<usize, Fault> {
        if let Some(known) = self.known.get(&id) {
            return Ok(*known);
        }
        let weight = self.program(id)? + self.points(id)?;
        self.known.insert(id, weight);
        Ok(weight)
    }

    /// Weighs a glyph that is a program. Those that it calls are written into
    /// it.
    fn program(&self, id: GlyphId) -> Result<usize, Fault> {
        let mut weight = 0;
        for name in [b"CFF ", b"CFF2"] {
            let Some(data) = self.file.table_data(Tag::new(name)) else {
                continue;
            };
            let data = data.as_bytes();
            let spent = Cell::new(0);
            let drawn = run(data, name == b"CFF2", id, &spent);
            if spent.get() > MAX_WEIGHT {
                return Err(Fault::Heavy);
            }
            drawn.map_err(|_| Fault::Broken)?;
            weight += spent.get();
        }
        Ok(weight)
    }

    /// Weighs a glyph that has points or is made of such ones.
    fn points(&mut self, id: GlyphId) -> Result<usize, Fault> {
        let (Ok(loca), Ok(glyf)) = (self.file.loca(None), self.file.glyf()) else {
            return Ok(0);
        };
        let moves = self.file.gvar().ok().filter(|_| self.is_moved);
        let (mut weight, mut parts, mut points) = (0, 0, 0);
        let mut left = vec![(id, 0)];
        while let Some((id, depth)) = left.pop() {
            let Ok(found) = loca.get_glyf(id, &glyf) else {
                self.is_odd = true;
                continue;
            };
            let own = match found {
                None => 0,
                Some(Glyph::Simple(glyph)) => {
                    weight += glyph.offset_data().len();
                    glyph.num_points()
                }
                Some(Glyph::Composite(glyph)) => {
                    weight += glyph.offset_data().len();
                    let before = left.len();
                    left.extend(glyph.components().map(|c| (c.glyph, depth + 1)));
                    self.is_odd |= depth >= MAX_DEPTH;
                    left.len() - before
                }
            };
            parts += 1;
            points += own;
            if parts + left.len() > MAX_PARTS || points > MAX_POINTS {
                return Err(Fault::Heavy);
            }
            weight += 16 + own * 8;
            if let Some(Ok(Some(data))) = moves.as_ref().map(|m| m.glyph_variation_data(id)) {
                // Each of them can move all the points.
                weight += data.tuples().count() * (own + 4) / 16;
            }
        }
        Ok(weight)
    }
}

/// Goes through a glyph that is a program and counts the bytes of it.
fn run(data: &[u8], is_second: bool, id: GlyphId, spent: &Cell<usize>) -> Result<(), ReadError> {
    let font = if is_second {
        CffFontRef::new_cff2(data, None)?
    } else {
        CffFontRef::new_cff(data, 0, None)?
    };
    let part = font.subfont(font.subfont_index(id).unwrap_or(0), &[])?;
    let own = match part.subrs_offset() as usize {
        0 => Index::Empty,
        at => Index::new(data.get(at..).ok_or(ReadError::Malformed)?, is_second)?,
    };
    let all = font.charstrings();
    let program = all.get(id.to_u32() as usize);
    let program = program.ok_or(ReadError::Malformed)?;
    let blend = font
        .var_store()
        .and_then(|store| BlendState::new(store.clone(), &[], part.vs_index()).ok());
    let counter = Counter {
        inner: (data, all, font.global_subrs(), &own),
        spent,
    };
    counter.count(program)?;
    charstring::evaluate(&counter, blend, program, &mut Strokes(spent))?;
    Ok(())
}

/// Counts the bytes of the programs that a glyph calls.
struct Counter<'a> {
    inner: (&'a [u8], &'a Index<'a>, &'a Index<'a>, &'a Index<'a>),
    spent: &'a Cell<usize>,
}

impl Counter<'_> {
    fn count(&self, program: &[u8]) -> Result<(), ReadError> {
        let spent = self.spent.get().saturating_add(program.len() + 4);
        self.spent.set(spent);
        if spent > MAX_WEIGHT {
            return Err(ReadError::LimitExceeded);
        }
        Ok(())
    }
}

impl CharstringContext for Counter<'_> {
    fn kind(&self) -> CharstringKind {
        self.inner.kind()
    }

    fn seac_components(&self, base: i32, accent: i32) -> Result<[&[u8]; 2], ReadError> {
        let both = self.inner.seac_components(base, accent)?;
        both.iter().try_for_each(|one| self.count(one))?;
        Ok(both)
    }

    fn global_subr(&self, index: i32) -> Result<&[u8], ReadError> {
        let found = self.inner.global_subr(index)?;
        self.count(found)?;
        Ok(found)
    }

    fn subr(&self, index: i32) -> Result<&[u8], ReadError> {
        let found = self.inner.subr(index)?;
        self.count(found)?;
        Ok(found)
    }
}

/// Counts what is drawn.
struct Strokes<'a>(&'a Cell<usize>);

impl Strokes<'_> {
    fn one(&self) {
        self.0.set(self.0.get().saturating_add(8));
    }
}

impl CommandSink for Strokes<'_> {
    fn move_to(&mut self, _: Fixed, _: Fixed) {
        self.one();
    }
    fn line_to(&mut self, _: Fixed, _: Fixed) {
        self.one();
    }
    fn curve_to(&mut self, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed, _: Fixed) {
        self.one();
    }
    fn close(&mut self) {}
    fn hstem(&mut self, _: Fixed, _: Fixed) {
        self.one();
    }
    fn vstem(&mut self, _: Fixed, _: Fixed) {
        self.one();
    }
    fn hint_mask(&mut self, _: &[u8]) {
        self.one();
    }
    fn counter_mask(&mut self, _: &[u8]) {
        self.one();
    }
}

/// Weighs a coloured glyph. Each fill is written with all the outlines that it
/// is cut off at.
struct Weigher<'a> {
    scale: Scale<'a>,
    /// How many colours the font has.
    colors: usize,
    /// What the outlines weigh that cut off what follows, all together.
    clips: Vec<usize>,
    spent: usize,
    fault: Option<Fault>,
}

impl Weigher<'_> {
    fn spend(&mut self, weight: usize) {
        self.spent = self.spent.saturating_add(weight);
        if self.spent > MAX_WEIGHT {
            self.fault.get_or_insert(Fault::Heavy);
        }
    }
}

impl PaintSink for Weigher<'_> {
    fn push_transform(&mut self, _: Matrix<f32>) {}

    fn pop_transform(&mut self) {}

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let own = if self.fault.is_some() {
            0
        } else {
            self.scale.outline(glyph).unwrap_or_else(|fault| {
                self.fault = Some(fault);
                0
            })
        };
        let all = self.clips.last().unwrap_or(&0).saturating_add(own);
        self.clips.push(all);
        self.spend(all);
    }

    fn push_clip_box(&mut self, _: BoundingBox<f32>) {
        let all = self.clips.last().unwrap_or(&0).saturating_add(STOP);
        self.clips.push(all);
        self.spend(all);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        // The library that writes the PDF fails without an outline, and for a
        // colour that there is none of.
        let is_there = |index: u16| index == u16::MAX || usize::from(index) < self.colors;
        let (stops, is_fine) = match brush {
            Brush::Solid { palette_index, .. } => (0, is_there(palette_index)),
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => (
                color_stops.len(),
                color_stops.iter().all(|s| is_there(s.palette_index)),
            ),
        };
        let Some(outlines) = self.clips.last().copied().filter(|_| is_fine) else {
            self.fault.get_or_insert(Fault::Broken);
            return;
        };
        self.spend(outlines.saturating_add(FILL + stops * STOP));
    }

    fn push_layer(&mut self, _: CompositeMode) {
        self.spend(LAYER);
    }
}
