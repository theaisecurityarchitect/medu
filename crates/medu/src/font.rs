//! Fonts: loading, the facts layout needs about them, and choosing one.

use std::fmt;
use std::sync::Arc;

use rustybuzz::ttf_parser;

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

    /// Parses the face for shaping. `None` only if the data changed under us,
    /// which it cannot.
    pub fn face(&self) -> Option<rustybuzz::Face<'_>> {
        rustybuzz::Face::from_slice((*self.0.data).as_ref(), self.0.index)
    }
}

fn family_name(face: &ttf_parser::Face) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    for name in face.names() {
        let rank = match name.name_id {
            ttf_parser::name_id::TYPOGRAPHIC_FAMILY => 2,
            ttf_parser::name_id::FAMILY => 1,
            _ => continue,
        };
        if !name.is_unicode() {
            continue;
        }
        let Some(s) = name.to_string() else { continue };
        if s.is_empty() || s.len() > 256 {
            continue;
        }
        if best.as_ref().is_none_or(|(r, _)| rank > *r) {
            best = Some((rank, s));
        }
    }
    best.map(|(_, s)| s)
}

fn coverage(face: &ttf_parser::Face) -> Vec<(u32, u32)> {
    let mut points: Vec<u32> = Vec::new();
    if let Some(cmap) = face.tables().cmap {
        for sub in cmap.subtables {
            if sub.is_unicode() {
                sub.codepoints(|c| {
                    if points.len() < 1_200_000 {
                        points.push(c);
                    }
                });
            }
        }
    }
    points.sort_unstable();
    points.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for c in points {
        // Only keep code points that really map to a glyph.
        let Some(ch) = char::from_u32(c) else {
            continue;
        };
        if face.glyph_index(ch).is_none() {
            continue;
        }
        match ranges.last_mut() {
            Some((_, end)) if *end + 1 == c => *end = c,
            _ => ranges.push((c, c)),
        }
    }
    ranges
}

fn load_face(data: &FontBytes, index: u32, id: usize) -> Option<Font> {
    let face = ttf_parser::Face::parse((**data).as_ref(), index).ok()?;
    let upem = f64::from(face.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let em = |v: i16| f64::from(v) / upem;
    let ascender = em(face
        .typographic_ascender()
        .unwrap_or_else(|| face.ascender()));
    let descender = em(face
        .typographic_descender()
        .unwrap_or_else(|| face.descender()));
    let cap_height = face
        .capital_height()
        .filter(|h| *h > 0)
        .map_or(ascender * 0.7, em);
    let x_height = face
        .x_height()
        .filter(|h| *h > 0)
        .map_or(ascender * 0.5, em);
    let line = |m: Option<ttf_parser::LineMetrics>, pos: f64| match m {
        Some(m) if m.thickness > 0 => (em(m.position), em(m.thickness)),
        _ => (pos, 0.06),
    };
    let underline = line(face.underline_metrics(), -0.1);
    let strikethrough = line(face.strikeout_metrics(), x_height * 0.6);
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
    let info = FontInfo {
        family: family_name(&face)?,
        weight: face.weight().to_number().clamp(1, 1000),
        italic: face.is_italic() || face.is_oblique(),
        stretch: face.width().to_number(),
        monospaced: face.is_monospaced(),
    };
    let coverage = coverage(&face);
    Some(Font(Arc::new(FontInner {
        data: data.clone(),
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
        let count = ttf_parser::fonts_in_collection(bytes)
            .unwrap_or(1)
            .min(MAX_FACES_PER_FILE);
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
