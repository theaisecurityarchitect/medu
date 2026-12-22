//! Fonts: loading, the facts layout needs about them, and choosing one.

use std::fmt;
use std::sync::{Arc, OnceLock};

use harfrust::font::name::NameId;
use harfrust::font::{Format, Kind};

use crate::cff::Outlines;

/// The bytes of a font file, shared without copying.
pub type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// The largest font file accepted, in bytes. Fonts of coloured pictures are large.
pub const MAX_FONT_BYTES: usize = 256 * 1024 * 1024;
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
    /// How the font wants lowered letters.
    pub subscript: ScriptMetrics,
    /// How the font wants raised letters.
    pub superscript: ScriptMetrics,
}

/// The size and the place of small raised or lowered letters, as shares of
/// the size of the text around them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptMetrics {
    /// The size.
    pub size: f64,
    /// How far they are raised.
    pub up: f64,
    /// How far they are moved to the right.
    pub right: f64,
}

/// What a face is: family and style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontInfo {
    /// The family name.
    pub family: String,
    /// The same without words for a width or a weight at its end: many fonts
    /// name each of their widths as a family of its own.
    pub wider_family: String,
    /// The weight from 100 to 900.
    pub weight: u16,
    /// Whether the face is italic or oblique.
    pub italic: bool,
    /// The width class from 1 (ultra-condensed) to 9 (ultra-expanded).
    pub stretch: u16,
    /// Whether all glyphs have the same width.
    pub monospaced: bool,
}

fn same_family(name: &str, wanted: &str) -> bool {
    name.eq_ignore_ascii_case(wanted)
        // Systems hide their own fonts by a dot in front.
        || name
            .strip_prefix('.')
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
}

impl FontInfo {
    /// Whether the family has this very name.
    pub fn is_named(&self, family: &str) -> bool {
        same_family(&self.family, family)
    }

    /// Whether the family has this name, perhaps with words for a width or a
    /// weight after it.
    pub fn is_called(&self, family: &str) -> bool {
        self.is_named(family) || same_family(&self.wider_family, family)
    }
}

/// The face a text asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    /// The weight from 1 to 1000.
    pub weight: u16,
    /// Whether it is italic.
    pub italic: bool,
    /// The width; 1 is normal.
    pub width: f64,
}

impl Face {
    /// The upright face of normal weight and width.
    pub const REGULAR: Self = Self {
        weight: 400,
        italic: false,
        width: 1.0,
    };
}

/// An axis along which a variable font changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// Its name, such as `wght`.
    pub tag: [u8; 4],
    /// The least value.
    pub min: f64,
    /// The greatest value.
    pub max: f64,
    /// The value of the font as it is.
    pub default: f64,
}

/// Values on the axes of a variable font.
pub type Place = Vec<([u8; 4], f64)>;

struct FontInner {
    data: FontBytes,
    /// The parsed font, with its caches for shaping.
    parsed: harfrust::Font,
    index: u32,
    id: usize,
    info: FontInfo,
    metrics: FontMetrics,
    /// Sorted, non-overlapping ranges of covered code points.
    coverage: Arc<[(u32, u32)]>,
    axes: Arc<[Axis]>,
    /// Where on the axes this instance lies; empty for the font as it is.
    place: Place,
    /// The number of the face in its book that this is an instance of.
    base: usize,
    /// Its letters that are programs, as soon as one was looked at: of the
    /// first and the second version, `None` for a damaged table.
    programs: [OnceLock<Option<Outlines>>; 2],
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

    /// The number of the face in its book, also for an instance of it.
    pub fn base(&self) -> usize {
        self.0.base
    }

    /// Its letters that are programs, by the bytes of their table.
    pub(crate) fn programs(&self, data: &[u8], is_second: bool) -> Option<&Outlines> {
        self.0.programs[usize::from(is_second)]
            .get_or_init(|| Outlines::read(data, is_second))
            .as_ref()
    }

    /// Family and style.
    pub fn info(&self) -> &FontInfo {
        &self.0.info
    }

    /// The metrics.
    pub fn metrics(&self) -> &FontMetrics {
        &self.0.metrics
    }

    /// Whether the font has an axis of this name.
    pub fn has_axis(&self, tag: [u8; 4]) -> bool {
        self.0.axes.iter().any(|a| a.tag == tag)
    }

    /// Whether the font has a feature of this name.
    pub fn has_feature(&self, tag: [u8; 4]) -> bool {
        use read_fonts::TableProvider;
        let tables = self.parsed().tables();
        let lists = [
            tables.gsub().and_then(|t| t.feature_list()),
            tables.gpos().and_then(|t| t.feature_list()),
        ];
        // Kerning may be in a table of its own.
        (tag == *b"kern" && tables.kern().is_ok())
            || lists.into_iter().flatten().any(|list| {
                list.feature_records()
                    .iter()
                    .any(|r| r.feature_tag().to_be_bytes() == tag)
            })
    }

    /// Whether the font has slanted letters or can make them.
    pub fn slants(&self) -> bool {
        self.0.info.italic || slants(&self.0.axes)
    }

    /// Whether the font is clearly bolder, lighter, wider or narrower than
    /// what is wanted.
    pub fn is_far(&self, face: Face) -> bool {
        let class = usize::from(self.0.info.stretch.clamp(1, 9)) - 1;
        (!self.has_axis(*b"wght") && self.0.info.weight.abs_diff(face.weight) >= 200)
            || (!self.has_axis(*b"wdth") && (f64::from(CLASSES[class]) - face.width).abs() > 0.2)
    }

    /// Values on the axes of a variable font; empty for the font as it is.
    pub fn place(&self) -> &[([u8; 4], f64)] {
        &self.0.place
    }

    /// Where on the axes of this font a text of the given kind lies. Empty if
    /// the font does not vary or is right as it is.
    pub fn place_for(&self, face: Face, size: f64, set: &[([u8; 4], f64)]) -> Place {
        let mut out = Place::new();
        for axis in self.0.axes.iter() {
            let by_hand = set.iter().find(|(tag, _)| *tag == axis.tag);
            let has = |tag: &[u8; 4]| self.0.axes.iter().any(|a| a.tag == *tag);
            let value = match (&axis.tag, by_hand) {
                (_, Some((_, value))) => *value,
                (b"wght", _) => f64::from(face.weight),
                (b"wdth", _) => face.width * 100.0,
                (b"opsz", _) => size,
                (b"ital", _) if face.italic => 1.0,
                (b"slnt", _) if face.italic && !has(b"ital") && !self.0.info.italic => {
                    if axis.min < 0.0 { axis.min } else { axis.max }
                }
                _ => continue,
            };
            // Steps that nobody sees keep the number of instances small.
            let value = (value.clamp(axis.min, axis.max) * 64.0).round() / 64.0;
            if value != axis.default {
                out.push((axis.tag, value));
            }
        }
        out
    }

    /// The font at a place on its axes. `id` tells it from all others.
    pub fn at_place(&self, place: Place, id: usize) -> Option<Self> {
        let variations = place.iter().map(|(tag, value)| {
            harfrust::font::variation::Variation::new(harfrust::Tag::new(tag), *value as f32)
        });
        let parsed = self
            .0
            .parsed
            .instance_builder()
            .variations(variations)
            .build();
        let metrics = measure(&parsed)?;
        Some(Self(Arc::new(FontInner {
            data: self.0.data.clone(),
            parsed,
            index: self.0.index,
            id,
            info: self.0.info.clone(),
            metrics,
            coverage: self.0.coverage.clone(),
            axes: self.0.axes.clone(),
            place,
            base: self.0.base,
            programs: Default::default(),
        })))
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

/// A family name without the words for a style at its end.
fn without_style(name: &str) -> &str {
    const STYLES: &[&str] = &[
        "thin",
        "hairline",
        "light",
        "book",
        "regular",
        "medium",
        "bold",
        "black",
        "heavy",
        "italic",
        "oblique",
        "condensed",
        "compressed",
        "narrow",
        "extended",
        "expanded",
        "wide",
    ];
    const DEGREES: &[&str] = &["extra", "semi", "demi", "ultra"];
    let mut rest = name;
    while let Some((before, word)) = rest.rsplit_once([' ', '-', '_']) {
        let word = word.to_ascii_lowercase();
        let plain = DEGREES
            .iter()
            .find_map(|d| word.strip_prefix(d))
            .unwrap_or(&word);
        let known = STYLES.contains(&plain) || (plain.is_empty() && rest.len() < name.len());
        if !known || before.trim().is_empty() {
            break;
        }
        rest = before.trim_end();
    }
    rest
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

/// The width classes of fonts as ratios of the normal width.
const CLASSES: [f32; 9] = [0.5, 0.625, 0.75, 0.875, 1.0, 1.125, 1.25, 1.5, 2.0];

/// The width class from 1 to 9 for a width given as a ratio of normal.
fn width_class(ratio: f32) -> u16 {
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

/// The measures of a font; `None` if it has none that can be used.
fn measure(face: &harfrust::Font) -> Option<FontMetrics> {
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
    // Some fonts leave these values empty or fill them with nonsense.
    let script = |m: Option<harfrust::font::metrics::ScriptMetrics>, up: f64| {
        let usual = ScriptMetrics {
            size: 0.6,
            up,
            right: 0.0,
        };
        let Some(m) = m else { return usual };
        let (size, offset) = (m.y_size.to_f64() / upem, m.y_offset.to_f64() / upem);
        if !(0.2..=1.0).contains(&size) || !(0.01..=1.0).contains(&offset.abs()) {
            return usual;
        }
        let right = m.x_offset.to_f64() / upem;
        ScriptMetrics {
            size,
            up: offset.abs().copysign(up),
            right: if right.abs() <= 0.5 { right } else { 0.0 },
        }
    };
    Some(FontMetrics {
        subscript: script(sm.subscript, -0.2),
        superscript: script(sm.superscript, 0.5),
        units_per_em: upem,
        ascender,
        descender,
        cap_height,
        x_height,
        underline,
        strikethrough,
        overline: (cap_height + 0.1, underline.1),
    })
}

/// Whether the name that a font gets in a PDF can stand there. A PDF may not
/// have a zero in a name.
fn has_sound_name(data: &[u8], index: u32) -> bool {
    use read_fonts::{FontRef, TableProvider, types::NameId};
    let Ok(font) = FontRef::from_index(data, index) else {
        return false;
    };
    let Ok(names) = font.name() else {
        return true;
    };
    names
        .name_record()
        .iter()
        .filter(|n| n.name_id.get() == NameId::POSTSCRIPT_NAME)
        .filter_map(|n| n.string(names.string_data()).ok())
        .all(|name| name.chars().all(|c| c != '\0'))
}

/// Whether the tables stand in their order and none is there twice. Programs
/// that read fonts search for them in different ways.
fn has_sound_tables(data: &[u8], index: u32) -> bool {
    let Ok(font) = read_fonts::FontRef::from_index(data, index) else {
        return false;
    };
    let all = font.table_directory().table_records();
    all.windows(2).all(|two| two[0].tag() < two[1].tag())
}

/// Whether the table with the names of the glyphs is long enough. The library
/// that writes PDF files stops the program if it is not.
fn has_sound_post(data: &[u8], index: u32) -> bool {
    use read_fonts::{FontRef, types::Tag};
    let Ok(font) = FontRef::from_index(data, index) else {
        return false;
    };
    let table = font.table_data(Tag::new(b"post"));
    table.is_none_or(|t| !t.as_bytes().starts_with(&[0, 2, 0, 0]) || t.len() >= 34)
}

fn load_face(data: &FontBytes, index: u32, id: usize) -> Option<Font> {
    let face = harfrust::Font::new(data.clone(), index)?;
    // Only TrueType and OpenType files can be embedded.
    if !matches!(face.kind(), Kind::Sfnt(..)) {
        return None;
    }
    if !has_sound_tables((**data).as_ref(), index)
        || !has_sound_name((**data).as_ref(), index)
        || !has_sound_post((**data).as_ref(), index)
    {
        return None;
    }
    let metrics = measure(&face)?;
    let axes: Arc<[Axis]> = face
        .axes()
        .iter()
        .take(64)
        .map(|a| Axis {
            tag: a.tag().to_be_bytes(),
            min: f64::from(a.min_value()),
            max: f64::from(a.max_value()),
            default: f64::from(a.default_value()),
        })
        .filter(|a| {
            a.min.is_finite() && a.max.is_finite() && a.min <= a.default && a.default <= a.max
        })
        .collect();
    let sm = face.style_metrics();
    let attrs = face.default_attributes();
    let weight = attrs.weight.value();
    let slanted = sm.italic_angle.is_some_and(|a| a.to_f64() != 0.0);
    let family = family_name(&face)?;
    let info = FontInfo {
        wider_family: without_style(&family).to_owned(),
        family,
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
        coverage: coverage.into(),
        axes,
        place: Place::new(),
        base: id,
        programs: Default::default(),
    })))
}

#[cfg(feature = "pdf-pages")]
impl Font {
    /// A font taken from another document. It has only glyphs, no letters, so
    /// that nothing can be written with it.
    pub(crate) fn from_document(data: Vec<u8>, id: usize, name: &str) -> Option<Self> {
        let data: FontBytes = Arc::new(data);
        // Some fonts can be read but not be written again.
        krilla::text::Font::new(data.clone().into(), 0)?;
        if !has_sound_name((*data).as_ref(), 0) {
            return None;
        }
        let parsed = harfrust::Font::new(data.clone(), 0)?;
        let metrics = measure(&parsed)?;
        Some(Self(Arc::new(FontInner {
            data,
            parsed,
            index: 0,
            id,
            info: FontInfo {
                family: name.to_owned(),
                wider_family: name.to_owned(),
                weight: 400,
                italic: false,
                stretch: 5,
                monospaced: false,
            },
            metrics,
            coverage: Arc::new([]),
            axes: Arc::new([]),
            place: Place::new(),
            base: id,
            programs: Default::default(),
        })))
    }
}

/// A font file that `build.rs` has packed.
#[cfg(feature = "bundled-fonts")]
macro_rules! packed {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".z"))
    };
}

/// The fonts a document may use.
#[derive(Clone, Default)]
pub struct FontBook {
    fonts: Vec<Font>,
}

/// The fonts that come with Medu, packed by `build.rs`.
#[cfg(feature = "bundled-fonts")]
const BUNDLED: &[&[u8]] = &[
    packed!("LibertinusSerif-Regular.otf"),
    packed!("LibertinusSerif-Italic.otf"),
    packed!("LibertinusSerif-Semibold.otf"),
    packed!("LibertinusSerif-SemiboldItalic.otf"),
    packed!("LibertinusSerif-Bold.otf"),
    packed!("LibertinusSerif-BoldItalic.otf"),
    packed!("DejaVuSansMono.ttf"),
    packed!("DejaVuSansMono-Oblique.ttf"),
    packed!("DejaVuSansMono-Bold.ttf"),
    packed!("DejaVuSansMono-BoldOblique.ttf"),
    packed!("NewCMMath-Regular.otf"),
];

/// The same as font files. They are unpacked once for the whole program.
#[cfg(feature = "bundled-fonts")]
fn bundled() -> &'static [Vec<u8>] {
    use std::io::Read;
    static FONTS: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let unpacked = BUNDLED.iter().map(|packed| {
            let mut font = Vec::with_capacity(2 * packed.len());
            let mut reader = flate2::read::ZlibDecoder::new(*packed);
            // They were packed when Medu was built; a test compares them all.
            if reader.read_to_end(&mut font).is_err() {
                font.clear();
            }
            font
        });
        unpacked.collect()
    })
}

/// The font for formulas that comes with Medu: New Computer Modern Math, under
/// the GUST Font License (`fonts/README.md`). It is public, so that a program
/// can lend it to others that set formulas and need not carry it twice. Only
/// there with the feature `bundled-fonts`.
#[cfg(feature = "bundled-fonts")]
pub fn math() -> &'static [u8] {
    bundled().last().map_or(&[], Vec::as_slice)
}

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
        for data in bundled() {
            let bytes: FontBytes = Arc::new(data.as_slice());
            book.add_bytes(bytes);
        }
        #[cfg(all(feature = "bundled-fonts", feature = "diagrams"))]
        for data in iteru::font::bundled_files() {
            let bytes: FontBytes = Arc::new(data);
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
        self.fonts.iter().any(|f| f.info().is_called(family))
    }

    /// The face of a family that is closest to the wanted style.
    pub fn select(&self, family: &str, face: Face) -> Option<Font> {
        self.fonts
            .iter()
            .filter(|f| f.info().is_called(family))
            .min_by_key(|f| style_distance(f, face))
            .cloned()
    }

    /// The first face of the wanted families that exists, in the closest
    /// style; failing that, the first face in the book.
    pub fn select_first(&self, families: &[String], face: Face) -> Option<Font> {
        families
            .iter()
            .find_map(|f| self.select(f, face))
            .or_else(|| {
                let first = self.fonts.first()?;
                self.select(&first.info().family, face)
            })
    }

    /// A face that has what is needed: from the wanted families first, then
    /// from any family, in the closest style. Faces in `tried` are skipped.
    pub fn select_fallback(
        &self,
        families: &[String],
        face: Face,
        tried: &[usize],
        has: impl Fn(&Font) -> bool,
    ) -> Option<Font> {
        for family in families {
            if let Some(font) = self.select(family, face)
                && !tried.contains(&font.id())
                && has(&font)
            {
                return Some(font);
            }
        }
        self.fonts
            .iter()
            .filter(|f| !tried.contains(&f.id()) && has(f))
            .min_by_key(|f| (style_distance(f, face), f.id()))
            .cloned()
    }
}

/// Whether letters can be slanted along an axis.
fn slants(axes: &[Axis]) -> bool {
    axes.iter().any(|a| match &a.tag {
        b"ital" => a.max >= 1.0,
        b"slnt" => a.min < 0.0,
        _ => false,
    })
}

/// How far a face is from the wanted style; smaller is closer. Style beats
/// width, width beats weight, as in CSS font matching.
fn style_distance(font: &Font, face: Face) -> (u8, u32, u32) {
    let info = font.info();
    let axis = |tag: &[u8; 4]| font.0.axes.iter().find(|a| a.tag == *tag);
    let style = u8::from(info.italic != face.italic && !(face.italic && slants(&font.0.axes)));
    // Widths in percent, so that a face and an axis are told alike.
    let width = face.width * 100.0;
    let nearest = axis(b"wdth").map_or_else(
        || f64::from(CLASSES[usize::from(info.stretch.clamp(1, 9)) - 1]) * 100.0,
        |a| width.clamp(a.min, a.max),
    );
    let stretch = ((nearest - width).abs() * 10.0).min(1e9) as u32;
    // CSS: for weights up to 500 prefer lighter faces, above prefer bolder
    // ones; a wanted 400 accepts 500 first and the reverse.
    let want = u32::from(face.weight);
    let w = axis(b"wght").map_or(u32::from(info.weight), |a| {
        f64::from(face.weight).clamp(a.min, a.max) as u32
    });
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

#[cfg(all(test, feature = "bundled-fonts"))]
mod packed_tests {
    #[test]
    fn packed_fonts_are_the_files() {
        let names = [
            "LibertinusSerif-Regular.otf",
            "LibertinusSerif-Italic.otf",
            "LibertinusSerif-Semibold.otf",
            "LibertinusSerif-SemiboldItalic.otf",
            "LibertinusSerif-Bold.otf",
            "LibertinusSerif-BoldItalic.otf",
            "DejaVuSansMono.ttf",
            "DejaVuSansMono-Oblique.ttf",
            "DejaVuSansMono-Bold.ttf",
            "DejaVuSansMono-BoldOblique.ttf",
            "NewCMMath-Regular.otf",
        ];
        assert_eq!(super::bundled().len(), names.len());
        for (font, name) in super::bundled().iter().zip(names) {
            let file = format!("{}/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
            assert!(*font == std::fs::read(file).unwrap(), "{name}");
        }
    }
}
