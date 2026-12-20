//! What a glyph weighs: how much is written into a PDF for it. A few bytes of
//! a font can become many there, because all that a glyph calls is written out.

use std::collections::HashMap;

use harfrust::font::glyph::bitmap::{BitmapGlyph, Pixels};
use harfrust::font::glyph::color::{Brush, CompositeMode, PaintSink};
use read_fonts::model::Error as ReadError;
use read_fonts::ps::cff::CffFontRef;
use read_fonts::ps::cff::blend::BlendState;
use read_fonts::ps::charstring::NullSink;
use read_fonts::tables::glyf::Glyph;
use read_fonts::types::{BoundingBox, GlyphId, Matrix, Tag};
use read_fonts::{FontRef, TableProvider};

use crate::cff::List;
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
/// The most sizes that a font has its pictures in.
const MAX_STRIKES: u32 = 256;
/// How deep outlines may cut off each other in a coloured glyph. The library
/// that writes the PDF goes through each of them twice as often as the last.
const MAX_CUTS: usize = 6;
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
    /// Whether it looks the same in each of these colours.
    pub has_own_colors: bool,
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
        font,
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
            follows_text: false,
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
        found.has_own_colors = !weigher.follows_text;
    }
    let strikes = font.parsed().bitmap_strikes();
    if strikes.len() > MAX_STRIKES {
        return Err(Fault::Heavy);
    }
    let is_drawn = found.is_colored;
    let mut has_shape = false;
    for strike in strikes.iter() {
        if let Some(picture) = strike.get(id) {
            let work = pixels(&picture)?;
            // Those in black and white are not drawn, only the outline is.
            found.is_colored |= work > 0;
            has_shape |= work == 0;
            found.has_own_colors |= !is_drawn && work > 0;
            found.pixels += work;
            if found.pixels > 4 * MAX_PIXELS {
                return Err(Fault::Heavy);
            }
        }
    }
    found.has_own_colors &= !has_shape;
    // With drawings in a font all letters are written as if they had colours.
    if file.table_data(Tag::new(b"SVG ")).is_some() {
        found.is_colored = true;
        found.has_own_colors = false;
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
    let mut is_first = true;
    while let (Some(length), Some(name)) = (number(at), data.get(at + 4..at + 8)) {
        let end = (at + 8).saturating_add(length as usize);
        // Further ones are not read.
        if name == b"iCCP"
            && std::mem::take(&mut is_first)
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
    font: &'a Font,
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
            let mut spent = 0;
            let drawn = run(self.font, data, name == b"CFF2", id, &mut spent);
            if spent > MAX_WEIGHT {
                return Err(Fault::Heavy);
            }
            drawn.map_err(|_| Fault::Broken)?;
            weight += spent;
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

/// Goes through a glyph that is a program and weighs it.
fn run(
    font: &Font,
    data: &[u8],
    is_second: bool,
    id: GlyphId,
    spent: &mut usize,
) -> Result<(), ReadError> {
    let place = font.programs(data, is_second).and_then(|all| {
        let (place, own) = all.letter(id.to_u32() as usize)?;
        Some((data.get(place)?, &all.shared, own))
    });
    let (program, shared, own) = place.ok_or(ReadError::Malformed)?;
    let outlines = if is_second {
        CffFontRef::new_cff2(data, None)?
    } else {
        CffFontRef::new_cff(data, 0, None)?
    };
    let part = outlines.subfont(outlines.subfont_index(id).unwrap_or(0), &[])?;
    let blend = outlines
        .var_store()
        .and_then(|store| BlendState::new(store.clone(), &[], part.vs_index()).ok());
    let mut reader = Program {
        data,
        shared,
        own,
        is_second,
        blend,
        stack: Vec::new(),
        stems: 0,
        mask: None,
        spent,
    };
    reader.read(program, 0).ok_or(ReadError::Malformed)?;
    outlines.evaluate_charstring(&part, id, &[], &mut NullSink)?;
    Ok(())
}

/// Reads the program of a glyph just as strictly as it was meant: programs go
/// on in their own ways after a mistake, so that one of them could find calls
/// where another one sees nothing.
struct Program<'a> {
    /// The table that holds it.
    data: &'a [u8],
    shared: &'a List,
    own: &'a List,
    /// Whether it is one of the second version, which has no end.
    is_second: bool,
    blend: Option<BlendState<'a>>,
    /// The numbers that wait for a command; `None` for those that are no
    /// whole ones or were reckoned.
    stack: Vec<Option<i32>>,
    stems: usize,
    /// How long a mask is, as soon as there was one.
    mask: Option<usize>,
    spent: &'a mut usize,
}

impl Program<'_> {
    fn spend(&mut self, weight: usize) -> Option<()> {
        *self.spent = self.spent.saturating_add(weight);
        (*self.spent <= MAX_WEIGHT).then_some(())
    }

    /// Goes through a program or one that it calls. Says whether the glyph is
    /// done.
    fn read(&mut self, program: &[u8], depth: usize) -> Option<bool> {
        (depth <= 10).then_some(())?;
        let most = if self.is_second { 513 } else { 48 };
        let mut left = program.iter().copied();
        while let Some(b) = left.next() {
            let byte = i32::from(b);
            let mut next = || left.next().map(i32::from);
            let number = match byte {
                28 => Some((next()? << 8 | next()?) as i16 as i32),
                32..=246 => Some(byte - 139),
                247..=250 => Some((byte - 247) * 256 + next()? + 108),
                251..=254 => Some(-(byte - 251) * 256 - next()? - 108),
                255 => {
                    for _ in 0..4 {
                        next()?;
                    }
                    None
                }
                _ => {
                    self.spend(8)?;
                    match byte {
                        // Stems.
                        1 | 3 | 18 | 23 => {
                            self.mask.is_none().then_some(())?;
                            self.stems += self.stack.len() / 2;
                            self.stack.clear();
                        }
                        // Masks, before the first of which there may be stems.
                        19 | 20 => {
                            if self.mask.is_none() {
                                self.stems += self.stack.len() / 2;
                                self.mask = Some(self.stems.div_ceil(8));
                                self.stack.clear();
                            }
                            self.stack.is_empty().then_some(())?;
                            let length = self.mask?;
                            for _ in 0..length {
                                left.next()?;
                            }
                            self.spend(length)?;
                        }
                        // Lines and curves.
                        4..=8 | 21 | 22 | 24..=27 | 30 | 31 => self.stack.clear(),
                        12 => {
                            matches!(next()?, 34..=37).then_some(())?;
                            self.stack.clear();
                        }
                        10 | 29 => {
                            let index = self.stack.pop()??;
                            let all = if byte == 10 { self.own } else { self.shared };
                            let called = self.data.get(all.called(index)?)?;
                            if self.read(called, depth + 1)? {
                                // Some programs would go on here.
                                left.next().is_none().then_some(())?;
                                return Some(true);
                            }
                        }
                        11 => {
                            (!self.is_second && depth > 0).then_some(())?;
                            return Some(false);
                        }
                        // Letters made of two others are not written.
                        14 => {
                            (!self.is_second && self.stack.len() < 4).then_some(())?;
                            return Some(true);
                        }
                        15 if self.is_second => {
                            let index = u16::try_from(self.stack.pop()??).ok()?;
                            self.stack.is_empty().then_some(())?;
                            self.blend.as_mut()?.set_store_index(index).ok()?;
                        }
                        16 if self.is_second => {
                            let count = usize::try_from(self.stack.pop()??).ok()?;
                            let regions = self.blend.as_ref()?.region_count().ok()?;
                            let all = count.checked_mul(regions + 1)?;
                            let rest = self.stack.len().checked_sub(all)?;
                            self.stack.truncate(rest);
                            self.stack.resize(rest + count, None);
                        }
                        _ => return None,
                    }
                    continue;
                }
            };
            self.spend(4)?;
            self.stack.push(number);
            (self.stack.len() <= most).then_some(())?;
        }
        Some(false)
    }
}

/// Weighs a coloured glyph. Each fill is written with all the outlines that it
/// is cut off at.
struct Weigher<'a> {
    scale: Scale<'a>,
    /// How many colours the font has.
    colors: usize,
    /// Whether it uses the colour of the text.
    follows_text: bool,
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
        if self.clips.len() > MAX_CUTS {
            self.fault.get_or_insert(Fault::Heavy);
        }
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
        let (colors, mut follows_text) = (self.colors, false);
        let mut is_there = |index: u16| {
            follows_text |= index == u16::MAX;
            index == u16::MAX || usize::from(index) < colors
        };
        let (stops, is_fine) = match brush {
            Brush::Solid { palette_index, .. } => (0, is_there(palette_index)),
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => (
                color_stops.len(),
                color_stops.iter().all(|s| is_there(s.palette_index)),
            ),
        };
        self.follows_text |= follows_text;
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
