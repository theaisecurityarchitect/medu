//! Fonts: loading, the facts layout needs about them, and choosing one.

use std::fmt;
use std::sync::Arc;

use harfrust::font::name::NameId;
use harfrust::font::{Format, Kind};

/// The bytes of a font file, shared without copying.
pub type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// The largest font file accepted, in bytes.
pub const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;
/// The most faces a font book holds.
pub const MAX_FACES: usize = 4096;
/// The most faces read from one collection file.
const MAX_FACES_PER_FILE: u32 = 64;

/// Metrics of a font in multiples of the font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// Design units per em.
    pub units_per_em: f64,
    /// Height of the tallest letters above the baseline.
    pub ascender: f64,
    /// Depth of the lowest letters below the baseline, as a negative number.
    pub descender: f64,
    /// Height of capital letters.
    pub cap_height: f64,
    /// Height of lowercase letters such as x.
    pub x_height: f64,
    /// Position (above the baseline) and thickness of an underline.
    pub underline: (f64, f64),
    /// Position and thickness of a strike-through line.
    pub strikethrough: (f64, f64),
    /// Position and thickness of an overline.
    pub overline: (f64, f64),
}

/// What a face is: family and style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontInfo {
    /// The family name.
    pub family: String,
    /// The weight from 100 to 900.
    pub weight: u16,
    /// Whether the face is italic or oblique.
    pub italic: bool,
    /// The width class from 1 (ultra-condensed) to 9 (ultra-expanded).
    pub stretch: u16,
    /// Whether all glyphs have the same width.
    pub monospaced: bool,
}

struct FontInner {
    data: FontBytes,
    /// The parsed font, with its caches for shaping.
    parsed: harfrust::Font,
    index: u32,
    id: usize,
    info: FontInfo,
    metrics: FontMetrics,
    /// Sorted, non-overlapping ranges of covered code points.
    coverage: Vec<(u32, u32)>,
}

/// One face of a font, ready for shaping and embedding.
#[derive(Clone)]
pub struct Font(Arc<FontInner>);

impl fmt::Debug for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Font({} {}{})",
            self.0.info.family,
            self.0.info.weight,
            if self.0.info.italic { " italic" } else { "" }
        )
    }
}

impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Font {
    /// The bytes of the font file.
    pub fn data(&self) -> &FontBytes {
        &self.0.data
    }

    /// The index of the face in its file.
    pub fn index(&self) -> u32 {
        self.0.index
    }

    /// A number that identifies the face within its book.
    pub fn id(&self) -> usize {
        self.0.id
    }

    /// Family and style.
    pub fn info(&self) -> &FontInfo {
        &self.0.info
    }

    /// The metrics.
    pub fn metrics(&self) -> &FontMetrics {
        &self.0.metrics
    }

    /// Whether the face has a glyph for the character.
    pub fn covers(&self, c: char) -> bool {
        let c = c as u32;
        let cov = &self.0.coverage;
        let i = cov.partition_point(|&(_, end)| end < c);
        cov.get(i).is_some_and(|&(start, _)| start <= c)
    }

    /// The parsed font, for shaping.
    pub fn parsed(&self) -> &harfrust::Font {
        &self.0.parsed
    }

    /// The glyph for a character and its width in multiples of the font
    /// size, if the face has one.
    pub fn glyph(&self, c: char) -> Option<(u16, f64)> {
        let font = &self.0.parsed;
        let id = font.charmap().map_unicode(c)?;
        let short = u16::try_from(id.to_u32()).ok().filter(|id| *id != 0)?;
        let adv = font.glyph_metrics().h_advance_exact(id).to_f64();
        Some((short, adv / self.0.metrics.units_per_em))
    }
}

fn family_name(font: &harfrust::Font) -> Option<String> {
    let names = font.names();
    for id in [NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME] {
        let Some(name) = names.get(id).and_then(|n| n.english_or_first()) else {
            continue;
        };
        let s: String = name.name().chars().take(257).collect();
        if !s.is_empty() && s.chars().count() <= 256 {
            return Some(s);
        }
    }
    None
}

fn coverage(font: &harfrust::Font) -> Vec<(u32, u32)> {
    let mut points: Vec<u32> = font
        .charmap()
        .unicodes()
        .filter(|(c, glyph)| glyph.to_u32() != 0 && char::from_u32(*c).is_some())
        .map(|(c, _)| c)
        .take(1_200_000)
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for c in points {
        match ranges.last_mut() {
            Some((_, end)) if *end + 1 == c => *end = c,
            _ => ranges.push((c, c)),
        }
    }
    ranges
}

/// The width class from 1 to 9 for a width given as a ratio of normal.
fn width_class(ratio: f32) -> u16 {
    const CLASSES: [f32; 9] = [0.5, 0.625, 0.75, 0.875, 1.0, 1.125, 1.25, 1.5, 2.0];
    let mut best = 5;
    let mut distance = f32::INFINITY;
    for (i, class) in CLASSES.iter().enumerate() {
        let d = (class - ratio).abs();
        if d < distance {
            distance = d;
            best = i as u16 + 1;
        }
    }
    best
}

fn load_face(data: &FontBytes, index: u32, id: usize) -> Option<Font> {
    let face = harfrust::Font::new(data.clone(), index)?;
    // Only TrueType and OpenType files can be embedded.
    if !matches!(face.kind(), Kind::Sfnt(..)) {
        return None;
    }
    let m = face.metrics();
    if m.raw_units_per_em == 0 {
        return None;
    }
    let upem = f64::from(m.units_per_em);
    let line = m.typo_line.or(m.hhea_line)?;
    let ascender = line.ascender.to_f64() / upem;
    let descender = line.descender.to_f64() / upem;
    let positive = |v: Option<f64>| v.filter(|h| *h > 0.0).map(|h| h / upem);
    // A font that does not give these heights is measured by its ascender,
    // as Typst does.
    let cap_height = positive(m.cap_height.map(|h| h.to_f64())).unwrap_or(ascender);
    let x_height = positive(m.x_height.map(|h| h.to_f64())).unwrap_or(ascender);
    let sm = face.style_metrics();
    let deco = |d: Option<harfrust::font::metrics::Decoration>, pos: f64| match d {
        Some(d) if d.thickness.to_f64() > 0.0 => {
            (d.position.to_f64() / upem, d.thickness.to_f64() / upem)
        }
        _ => (pos, 0.06),
    };
    let underline = deco(sm.underline, -0.1);
    let strikethrough = deco(sm.strike_through, ascender * 0.3);
    let metrics = FontMetrics {
        units_per_em: upem,
        ascender,
        descender,
        cap_height,
        x_height,
        underline,
        strikethrough,
        overline: (cap_height + underline.1 * 1.5, underline.1),
    };
    let attrs = face.default_attributes();
    let weight = attrs.weight.value();
    let slanted = sm.italic_angle.is_some_and(|a| a.to_f64() != 0.0);
    let info = FontInfo {
        family: family_name(&face)?,
        weight: if weight.is_finite() {
            weight.round().clamp(1.0, 1000.0) as u16
        } else {
            400
        },
        italic: !matches!(attrs.style, harfrust::font::attribute::Style::Normal) || slanted,
        stretch: width_class(attrs.width.ratio()),
        monospaced: sm.is_fixed_pitch.unwrap_or(false),
    };
    let coverage = coverage(&face);
    Some(Font(Arc::new(FontInner {
        data: data.clone(),
        parsed: face,
        index,
        id,
        info,
        metrics,
        coverage,
    })))
}

/// The fonts a document may use.
#[derive(Clone, Default)]
pub struct FontBook {
    fonts: Vec<Font>,
}

/// The fonts that come with Medu.
#[cfg(feature = "bundled-fonts")]
const BUNDLED: &[&[u8]] = &[
    include_bytes!("../fonts/LibertinusSerif-Regular.otf"),
    include_bytes!("../fonts/LibertinusSerif-Italic.otf"),
    include_bytes!("../fonts/LibertinusSerif-Semibold.otf"),
    include_bytes!("../fonts/LibertinusSerif-SemiboldItalic.otf"),
    include_bytes!("../fonts/LibertinusSerif-Bold.otf"),
    include_bytes!("../fonts/LibertinusSerif-BoldItalic.otf"),
    include_bytes!("../fonts/DejaVuSansMono.ttf"),
    include_bytes!("../fonts/DejaVuSansMono-Oblique.ttf"),
    include_bytes!("../fonts/DejaVuSansMono-Bold.ttf"),
    include_bytes!("../fonts/DejaVuSansMono-BoldOblique.ttf"),
    include_bytes!("../fonts/NewCMMath-Regular.otf"),
];

impl FontBook {
    /// A book without fonts.
    pub fn empty() -> Self {
        Self::default()
    }

    /// A book with the fonts that come with Medu, if the feature
    /// `bundled-fonts` is on; empty otherwise.
    pub fn new() -> Self {
        #[allow(unused_mut)]
        let mut book = Self::default();
        #[cfg(feature = "bundled-fonts")]
        for data in BUNDLED {
            let bytes: FontBytes = Arc::new(*data);
            book.add_bytes(bytes);
        }
        book
    }

    /// Adds all faces of a font file. Returns how many were added; zero if
    /// the data is not a font, is too large, or the book is full.
    pub fn add(&mut self, data: Vec<u8>) -> usize {
        self.add_bytes(Arc::new(data))
    }

    /// Adds all faces of a shared font file.
    pub fn add_bytes(&mut self, data: FontBytes) -> usize {
        let bytes: &[u8] = (*data).as_ref();
        if bytes.len() > MAX_FONT_BYTES {
            return 0;
        }
        let count = match Format::new(bytes) {
            Some(Format::Sfnt(count)) => count.min(MAX_FACES_PER_FILE),
            _ => return 0,
        };
        let mut added = 0;
        for index in 0..count {
            if self.fonts.len() >= MAX_FACES {
                break;
            }
            if let Some(font) = load_face(&data, index, self.fonts.len()) {
                self.fonts.push(font);
                added += 1;
            }
        }
        added
    }

    /// All faces.
    pub fn fonts(&self) -> &[Font] {
        &self.fonts
    }

    /// The family names in the book, sorted.
    pub fn families(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .fonts
            .iter()
            .map(|f| f.info().family.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Whether the book has a family of this name.
    pub fn has_family(&self, family: &str) -> bool {
        self.fonts
            .iter()
            .any(|f| f.info().family.eq_ignore_ascii_case(family))
    }

    /// The face of a family that is closest to the wanted style.
    pub fn select(&self, family: &str, weight: u16, italic: bool) -> Option<Font> {
        self.fonts
            .iter()
            .filter(|f| f.info().family.eq_ignore_ascii_case(family))
            .min_by_key(|f| style_distance(f.info(), weight, italic))
            .cloned()
    }

    /// The first face of the wanted families that exists, in the closest
    /// style; failing that, the first face in the book.
    pub fn select_first(&self, families: &[String], weight: u16, italic: bool) -> Option<Font> {
        families
            .iter()
            .find_map(|f| self.select(f, weight, italic))
            .or_else(|| {
                let first = self.fonts.first()?;
                self.select(&first.info().family, weight, italic)
            })
    }

    /// A face that has a glyph for `c`: from the wanted families first, then
    /// from any family, in the closest style. Faces in `tried` are skipped.
    pub fn select_fallback(
        &self,
        families: &[String],
        weight: u16,
        italic: bool,
        c: char,
        tried: &[usize],
    ) -> Option<Font> {
        for family in families {
            if let Some(font) = self.select(family, weight, italic)
                && !tried.contains(&font.id())
                && font.covers(c)
            {
                return Some(font);
            }
        }
        self.fonts
            .iter()
            .filter(|f| !tried.contains(&f.id()) && f.covers(c))
            .min_by_key(|f| (style_distance(f.info(), weight, italic), f.id()))
            .cloned()
    }
}

/// How far a face is from the wanted style; smaller is closer. Style beats
/// width, width beats weight, as in CSS font matching.
fn style_distance(info: &FontInfo, weight: u16, italic: bool) -> (u8, u16, u32) {
    let style = u8::from(info.italic != italic);
    let stretch = info.stretch.abs_diff(5);
    // CSS: for weights up to 500 prefer lighter faces, above prefer bolder
    // ones; a wanted 400 accepts 500 first and the reverse.
    let w = u32::from(info.weight);
    let want = u32::from(weight);
    let diff = w.abs_diff(want);
    let weight_dist = if w == want {
        0
    } else if (want == 400 && w == 500) || (want == 500 && w == 400) {
        1
    } else if want <= 500 {
        if w < want { diff } else { 1000 + diff }
    } else if w > want {
        diff
    } else {
        1000 + diff
    };
    (style, stretch, weight_dist)
}
