//! Formulas: every part becomes a piece with a baseline, and pieces are put
//! together with the measures of the font's `MATH` table.
//!
//! The rules for spaces, scripts, roots and accents follow the OpenType
//! specification of that table and, where it leaves a choice, Typst
//! (`typst-layout`, `math/`, Apache-2.0), so that both set the same formula
//! the same way. See `NOTICE`.

use std::collections::HashMap;
use std::rc::Rc;

use harfrust::GlyphId;
use read_fonts::TableProvider;
use read_fonts::tables::math::{
    GlyphAssembly, MathConstant as K, MathKernCorner as Corner, PartFlags, StretchAxis,
};

use super::{Engine, Error, Result};
use crate::font::Font;
use crate::frame::{Frame, Glyph, Item, Shape, TextRun, rect_path};
use crate::geom::{Abs, Point, Size, Stroke};
use crate::math::{
    Class, ColumnAlign, Formula, Limits, Math, Size as Level, Table, TextStyle, Variant, styled,
};
use crate::paint::Paint;
use crate::style::Style;

/// The spaces between parts, in multiples of the font size.
const THIN: f64 = 1.0 / 6.0;
const MEDIUM: f64 = 2.0 / 9.0;
const THICK: f64 = 5.0 / 18.0;
/// How much shorter a bracket may be than what it stands around.
const BRACKET_SHORT: f64 = 0.1;
/// How much narrower a wide accent may be than what is below it.
const ACCENT_SHORT: f64 = 0.5;
/// How often the growing parts of a bracket are repeated at most.
const MAX_REPEAT: f64 = 1000.0;
/// The most parts a font may put a bracket together from.
const MAX_PARTS: usize = 64;

/// Where a part of a formula stands.
#[derive(Debug, Clone, Copy)]
struct Place {
    level: Level,
    /// Whether exponents are raised less, as under a root.
    cramped: bool,
    /// Whether an i or j loses its dot for an accent.
    dotless: bool,
}

impl Place {
    fn at(self, level: Level) -> Self {
        Self { level, ..self }
    }

    fn cramped(self) -> Self {
        Self {
            cramped: true,
            ..self
        }
    }

    fn small(self) -> bool {
        self.level <= Level::Script
    }

    fn display(self) -> bool {
        self.level == Level::Display
    }

    /// Where exponents and indices stand.
    fn script(self) -> Self {
        self.at(match self.level {
            Level::Display | Level::Text => Level::Script,
            _ => Level::ScriptScript,
        })
    }

    /// Where the parts of a fraction stand.
    fn part(self) -> Self {
        self.at(match self.level {
            Level::Display => Level::Text,
            Level::Text => Level::Script,
            _ => Level::ScriptScript,
        })
    }
}

/// A part of a formula that is set: what is drawn, seen from the start of
/// its baseline, and its measures. Below the baseline is positive.
#[derive(Debug, Clone)]
struct Piece {
    items: Vec<(Point, Item)>,
    width: Abs,
    ascent: Abs,
    descent: Abs,
    /// How far a slanted letter leans out to the right at its top.
    italics: Abs,
    /// Where accents above and below have their middle.
    top: Abs,
    bottom: Abs,
    /// The height without accents; exponents go by it.
    base_ascent: Abs,
    base_descent: Abs,
    /// Whether exponents stand at the height usual for letters.
    text_like: bool,
    class: Class,
    limits: Limits,
    /// No space is added around it.
    tight: bool,
    /// A space that was asked for.
    space: bool,
    /// The first and last glyph and their size, for moving exponents closer.
    glyphs: Option<(u16, u16, Abs)>,
}

impl Piece {
    fn new(items: Vec<(Point, Item)>, width: Abs, ascent: Abs, descent: Abs) -> Self {
        Self {
            items,
            width,
            ascent,
            descent,
            italics: 0.0,
            top: width / 2.0,
            bottom: width / 2.0,
            base_ascent: ascent,
            base_descent: descent,
            text_like: false,
            class: Class::Normal,
            limits: Limits::Never,
            tight: false,
            space: false,
            glyphs: None,
        }
    }

    fn gap(width: Abs) -> Self {
        Self {
            space: true,
            text_like: true,
            ..Self::new(Vec::new(), width, 0.0, 0.0)
        }
    }

    fn height(&self) -> Abs {
        self.ascent + self.descent
    }

    /// Moves it down.
    fn lower(&mut self, by: Abs) {
        for (p, _) in &mut self.items {
            p.y += by;
        }
        self.ascent -= by;
        self.descent += by;
        self.base_ascent -= by;
        self.base_descent += by;
    }

    /// Moves it so that its middle is at a height above the baseline.
    fn centre_at(&mut self, axis: Abs) {
        self.lower((self.ascent - self.descent) / 2.0 - axis);
    }

    /// Takes over what another piece draws, with its baseline starting at a
    /// point.
    fn take(&mut self, other: Vec<(Point, Item)>, at: Point) {
        self.items
            .extend(other.into_iter().map(|(p, item)| (p + at, item)));
    }

    fn into_frame(self) -> Frame {
        let mut frame = Frame::new(Size::new(self.width.max(0.0), self.height().max(0.0)));
        frame.baseline = Some(self.ascent);
        frame.items = self.items;
        frame.translate(Point::new(0.0, self.ascent));
        frame
    }
}

/// A shaped sign in multiples of the font size.
#[derive(Debug, Clone)]
struct Sign {
    font: Font,
    text: String,
    glyphs: Vec<Glyph>,
    width: f64,
    ascent: f64,
    descent: f64,
    italics: f64,
    top: f64,
    /// Whether it is a tall sign, such as an integral.
    extended: bool,
    ends: Option<(u16, u16)>,
}

/// A part of a formula in a line of text, and the space that follows it if
/// the line goes on.
pub struct Part {
    /// What is drawn.
    pub frame: Frame,
    /// The space after it.
    pub after: Abs,
}

/// Whether a font has what formulas need.
fn is_for_math(font: &Font) -> bool {
    let tables = font.parsed().tables();
    tables
        .math()
        .is_ok_and(|m| m.math_constants().is_ok() && m.math_variants().is_ok())
}

/// The font formulas are set in: one of the wanted families, or else the
/// one that comes with Medu.
fn math_font(engine: &mut Engine, wanted: Option<&[String]>) -> Result<Font> {
    let fonts = engine.fonts;
    for family in wanted.into_iter().flatten() {
        match fonts.select(family, crate::font::Face::REGULAR) {
            Some(font) if is_for_math(&font) => return Ok(font),
            Some(_) => engine.warn(format!(
                "the font \"{family}\" has no measures for formulas; another one is used for them"
            )),
            None => {
                let here = engine.fonts_here();
                engine.warn(format!("the font \"{family}\" is not available; {here}"));
            }
        }
    }
    if let Some(font) = &engine.math_font {
        return Ok(font.clone());
    }
    let ours = |f: &&Font| {
        let name = f.info().family.to_ascii_lowercase();
        name.starts_with("newcomputermodern") || name.starts_with("new computer modern")
    };
    let all = fonts.fonts();
    let found = all
        .iter()
        .filter(ours)
        .chain(all)
        .find(|f| is_for_math(f))
        .ok_or_else(|| Error::Font("no font for formulas is available".into()))?;
    engine.math_font = Some(found.clone());
    Ok(found.clone())
}

/// The style of a formula. A font given for it is the one of its signs;
/// words in it stay in that of the text.
pub fn style_around(props: &crate::model::StyleProps, style: &Rc<Style>) -> Rc<Style> {
    let mut props = props.clone();
    props.font = None;
    style.apply(&props)
}

/// Sets a formula of its own.
pub fn block(
    engine: &mut Engine,
    formula: &Formula,
    style: &Rc<Style>,
    fonts: Option<&[String]>,
) -> Result<Frame> {
    let mut s = Setter::new(engine, style, fonts)?;
    let piece = s.one(&formula.body, Place::of(Level::Display))?;
    Ok(piece.into_frame())
}

/// A line of a formula that is set on its own.
pub struct SetLine {
    /// The space before it.
    pub gap: Abs,
    /// The line, as wide as the widest one.
    pub frame: Frame,
    /// From where to where it is filled.
    pub reach: (Abs, Abs),
}

/// Sets the lines of a formula of its own one by one, each with the space
/// before it. All are equally wide, so that they stay aligned. `None` if the
/// formula has no lines.
pub fn lines(
    engine: &mut Engine,
    formula: &Formula,
    style: &Rc<Style>,
    fonts: Option<&[String]>,
) -> Result<Option<Vec<SetLine>>> {
    let Math::Table(table) = &formula.body else {
        return Ok(None);
    };
    if !table.lines || table.open.is_some() || table.close.is_some() {
        return Ok(None);
    }
    let mut s = Setter::new(engine, style, fonts)?;
    let mut rows = Vec::new();
    s.table(
        table,
        Place::of(Level::Display),
        &mut Vec::new(),
        Some(&mut rows),
    )?;
    Ok(Some(rows))
}

/// Sets a formula in a line of text, in parts between which the line may
/// end.
pub fn inline(
    engine: &mut Engine,
    formula: &Formula,
    style: &Rc<Style>,
    fonts: Option<&[String]>,
) -> Result<Vec<Part>> {
    let mut s = Setter::new(engine, style, fonts)?;
    let place = Place::of(Level::Text);
    let mut list = Vec::new();
    s.list(&formula.body, place, &mut list)?;
    let gaps = gaps(&mut list, false);
    let em = s.em(place);
    let text = s.engine.font(style)?;
    // A formula a little higher than the line does not push the lines apart.
    // Less than half the space between them, so that two never meet.
    let slack = style.abs(style.leading).max(0.0) * 0.45;
    let top = super::inline::top_edge(style, &text);
    let bottom = super::inline::bottom_edge(style, &text);
    let mut out = Vec::new();
    let mut part: Vec<(f64, Piece)> = Vec::new();
    let count = list.len();
    // A line may end after a sign, but not between two relations.
    let next: Vec<Option<Class>> = (1..=count)
        .map(|i| list[i..].iter().find(|p| !p.space).map(|p| p.class))
        .collect();
    let mut after = gaps.iter().skip(1).copied().chain(std::iter::once(0.0));
    for (i, (piece, gap)) in list.into_iter().zip(gaps.iter()).enumerate() {
        let room = after.next().unwrap_or(0.0);
        let ends = matches!(piece.class, Class::Binary | Class::Relation)
            && !piece.space
            && next[i] != Some(Class::Relation);
        let gap = if part.is_empty() { 0.0 } else { *gap };
        part.push((gap, piece));
        if i + 1 == count || ends {
            let mut frame = together(std::mem::take(&mut part), em).into_frame();
            let (a, d) = (frame.baseline(), frame.size.h - frame.baseline());
            let (na, nd) = (top.max(a - slack), bottom.max(d - slack));
            frame.translate(Point::new(0.0, na - a));
            frame.size.h = na + nd;
            frame.baseline = Some(na);
            out.push(Part {
                frame,
                after: room * em,
            });
        }
    }
    Ok(out)
}

impl Place {
    fn of(level: Level) -> Self {
        Self {
            level,
            cramped: false,
            dotless: false,
        }
    }
}

/// The space before each piece, in multiples of the font size. Signs that
/// have nothing to stand between become ordinary ones.
fn gaps(list: &mut [Piece], small: bool) -> Vec<f64> {
    let seen: Vec<usize> = (0..list.len()).filter(|i| !list[*i].space).collect();
    for (n, &i) in seen.iter().enumerate() {
        if list[i].class != Class::Binary {
            continue;
        }
        let before = n.checked_sub(1).map(|n| list[seen[n]].class);
        let after = seen.get(n + 1).map(|i| list[*i].class);
        let between = matches!(before, Some(Class::Normal | Class::Closing | Class::Fence))
            && !matches!(
                after,
                None | Some(Class::Relation | Class::Closing | Class::Punctuation)
            );
        if !between {
            list[i].class = Class::Normal;
        }
    }
    let mut out = vec![0.0; list.len()];
    for pair in seen.windows(2) {
        let (l, r) = (&list[pair[0]], &list[pair[1]]);
        if !l.tight && !r.tight {
            // The space stands before one that was asked for.
            out[pair[0] + 1] = space_between(l.class, r.class, small);
        }
    }
    out
}

fn space_between(l: Class, r: Class, small: bool) -> f64 {
    use Class::{Binary, Closing, Fence, Large, Opening, Punctuation, Relation};
    match (l, r) {
        (_, Punctuation) => 0.0,
        (Punctuation, _) if !small => THIN,
        (Opening, _) | (_, Closing) => 0.0,
        (Relation, Relation) => 0.0,
        (Relation, _) | (_, Relation) if !small => THICK,
        (Binary, _) | (_, Binary) if !small => MEDIUM,
        (Large, Opening | Fence) => 0.0,
        (Large, _) | (_, Large) => THIN,
        _ => 0.0,
    }
}

/// Puts pieces on one baseline, each after its space.
fn together(mut list: Vec<(f64, Piece)>, em: Abs) -> Piece {
    if list.len() == 1
        && let Some((_, piece)) = list.pop()
    {
        return piece;
    }
    let text_like = list.iter().all(|(_, p)| p.text_like);
    let count = list.iter().map(|(_, p)| p.items.len()).sum();
    let mut out = Piece::new(Vec::with_capacity(count), 0.0, 0.0, 0.0);
    let mut x = 0.0;
    let mut first = true;
    for (gap, piece) in list {
        x += gap * em;
        if !piece.space {
            // A row may be all above or all below its baseline.
            let (a, d) = (piece.ascent, piece.descent);
            out.ascent = if first { a } else { out.ascent.max(a) };
            out.descent = if first { d } else { out.descent.max(d) };
            first = false;
        }
        let width = piece.width;
        out.take(piece.items, Point::new(x, 0.0));
        x += width;
    }
    Piece {
        text_like,
        ..Piece::new(out.items, x, out.ascent, out.descent)
    }
}

type Key = (char, Option<char>, u8, bool, bool);

struct Setter<'e, 'a> {
    engine: &'e mut Engine<'a>,
    style: Rc<Style>,
    font: Font,
    fill: Paint,
    signs: HashMap<Key, Rc<Sign>>,
}

impl<'e, 'a> Setter<'e, 'a> {
    fn new(
        engine: &'e mut Engine<'a>,
        style: &Rc<Style>,
        fonts: Option<&[String]>,
    ) -> Result<Self> {
        let font = math_font(engine, fonts)?;
        Ok(Self {
            fill: style.color.clone(),
            style: style.clone(),
            signs: HashMap::new(),
            engine,
            font,
        })
    }

    /// A measure of the font as it stands in its table.
    fn raw(&self, k: K) -> f64 {
        let tables = self.font.parsed().tables();
        let constants = tables.math().and_then(|m| m.math_constants());
        constants.map_or(0.0, |c| f64::from(c.constant(k)))
    }

    /// The font size at a place.
    fn em(&self, place: Place) -> Abs {
        let share = |k: K, usual: f64| {
            let percent = self.raw(k);
            if (10.0..=100.0).contains(&percent) {
                percent / 100.0
            } else {
                usual
            }
        };
        self.style.size
            * match place.level {
                Level::Display | Level::Text => 1.0,
                Level::Script => share(K::ScriptPercentScaleDown, 0.7),
                Level::ScriptScript => share(K::ScriptScriptPercentScaleDown, 0.5),
            }
    }

    /// A measure of the font at a place.
    fn k(&self, k: K, place: Place) -> Abs {
        self.raw(k) / self.font.metrics().units_per_em * self.em(place)
    }

    /// One measure for formulas of their own and another for those in text.
    fn k2(&self, display: K, text: K, place: Place) -> Abs {
        self.k(if place.display() { display } else { text }, place)
    }

    fn axis(&self, place: Place) -> Abs {
        self.k(K::AxisHeight, place)
    }

    /// The measures of a glyph: height, depth, and how far its ink begins
    /// after the start.
    fn extents(font: &Font, id: u16) -> (f64, f64, f64, f64) {
        let face = harfrust::ShaperFont::new(font.parsed());
        let upem = font.metrics().units_per_em;
        face.glyph_extents(GlyphId::new(u32::from(id)))
            .map_or((0.0, 0.0, 0.0, 0.0), |e| {
                let top = f64::from(e.y_bearing);
                (
                    top / upem,
                    -(top + f64::from(e.height)) / upem,
                    f64::from(e.x_bearing) / upem,
                    f64::from(e.width) / upem,
                )
            })
    }

    /// Lean, middle for accents and whether the glyph is a tall sign.
    fn facts(font: &Font, id: u16) -> (f64, Option<f64>, bool) {
        let id = GlyphId::new(u32::from(id));
        let upem = font.metrics().units_per_em;
        let tables = font.parsed().tables();
        let Ok(info) = tables.math().and_then(|m| m.math_glyph_info()) else {
            return (0.0, None, false);
        };
        let italics = info
            .math_italics_correction_info()
            .and_then(|i| i.ok())
            .and_then(|i| i.correction(id))
            .unwrap_or(0);
        let top = info
            .math_top_accent_attachment()
            .and_then(|i| i.ok())
            .and_then(|i| i.attachment(id));
        (
            f64::from(italics) / upem,
            top.map(|t| f64::from(t) / upem),
            info.is_extended_shape(id),
        )
    }

    /// Finishes a sign from its glyphs.
    fn sign_of(font: Font, text: String, glyphs: Vec<Glyph>) -> Sign {
        let (mut ascent, mut descent) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut x = 0.0;
        for g in &glyphs {
            let (a, d, start, w) = Self::extents(&font, g.id);
            ascent = ascent.max(a + g.y_offset);
            descent = descent.max(d - g.y_offset);
            left = left.min(x + g.x_offset + start);
            right = right.max(x + g.x_offset + start + w);
            x += g.x_advance;
        }
        let ends = glyphs.first().zip(glyphs.last()).map(|(a, b)| (a.id, b.id));
        let (italics, top, extended) = match ends {
            Some((_, last)) => Self::facts(&font, last),
            None => (0.0, None, false),
        };
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        // A mark that takes no room is told its middle by its ink.
        let middle = if x.abs() < 1e-9 {
            finite((left + right) / 2.0)
        } else {
            (x + italics) / 2.0
        };
        Sign {
            width: if extended { x } else { x + italics },
            ascent: finite(ascent),
            descent: finite(descent),
            italics,
            top: if glyphs.len() == 1 {
                top.unwrap_or(middle)
            } else {
                middle
            },
            extended,
            ends,
            font,
            text,
            glyphs,
        }
    }

    /// Shapes a word with a font for formulas.
    fn shape(&mut self, text: &str, place: Place, flat: bool) -> Sign {
        let first = text.chars().next().unwrap_or(' ');
        let font = if self.font.covers(first) {
            self.font.clone()
        } else {
            let style = &self.style;
            let tried = [self.font.base()];
            let found =
                self.engine
                    .fonts
                    .select_fallback(&style.fonts, style.face(), &tried, |f| f.covers(first));
            match found {
                Some(font) => self.engine.instance(font, style),
                None => {
                    let style = self.style.clone();
                    self.engine.warn_missing_glyph(first, &style);
                    self.font.clone()
                }
            }
        };
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        buffer.set_script(Some(harfrust::Script::MATH));
        buffer.set_direction(harfrust::Direction::LeftToRight);
        let mut features = Vec::new();
        let mut add = |tag: &[u8; 4], value: u32| {
            features.push(harfrust::Feature::new(harfrust::Tag::new(tag), value, ..));
        };
        match place.level {
            Level::Script => add(b"ssty", 1),
            Level::ScriptScript => add(b"ssty", 2),
            _ => {}
        }
        if flat {
            add(b"flac", 1);
        }
        if place.dotless {
            add(b"dtls", 1);
        }
        let face = harfrust::ShaperFont::new(font.parsed());
        let options = harfrust::ShapeOptions::new().features(&features);
        let mut glyphs = Vec::new();
        if harfrust::shape(&face, &mut buffer, options).is_ok() {
            let upem = font.metrics().units_per_em;
            let infos = buffer.glyph_infos();
            for (i, (info, pos)) in infos.iter().zip(buffer.glyph_positions()).enumerate() {
                let end = infos[i..]
                    .iter()
                    .map(|n| n.cluster)
                    .find(|c| *c > info.cluster)
                    .unwrap_or(text.len() as u32);
                glyphs.push(Glyph {
                    id: u16::try_from(info.glyph_id).unwrap_or(0),
                    x_advance: f64::from(pos.x_advance) / upem,
                    x_offset: f64::from(pos.x_offset) / upem,
                    y_offset: f64::from(pos.y_offset) / upem,
                    range: info.cluster..end,
                });
            }
        }
        Self::sign_of(font, text.to_owned(), glyphs)
    }

    /// The sign for a character.
    fn sign(&mut self, c: char, kind: Option<char>, place: Place, flat: bool) -> Rc<Sign> {
        let level = match place.level {
            Level::ScriptScript => 2,
            Level::Script => 1,
            _ => 0,
        };
        let key = (c, kind, level, flat, place.dotless);
        if let Some(sign) = self.signs.get(&key) {
            return sign.clone();
        }
        let text: String = std::iter::once(c).chain(kind).collect();
        let sign = Rc::new(self.shape(&text, place, flat));
        self.signs.insert(key, sign.clone());
        sign
    }

    /// A sign of at least a certain height or width: a larger form of the
    /// font, or one put together from parts.
    fn grown(&self, sign: &Sign, upright: bool, target: f64, short: f64) -> Sign {
        let font = &sign.font;
        let Some((id, _)) = sign.ends.filter(|_| sign.glyphs.len() == 1) else {
            return sign.clone();
        };
        let reach = |id: u16, adv: f64| {
            let (a, d, _, w) = Self::extents(font, id);
            if upright { a + d } else { adv.max(w) }
        };
        let enough = target - short;
        let own = reach(id, sign.glyphs[0].x_advance);
        if !target.is_finite() || own >= enough {
            return sign.clone();
        }
        let upem = font.metrics().units_per_em;
        let axis = if upright {
            StretchAxis::Vertical
        } else {
            StretchAxis::Horizontal
        };
        let tables = font.parsed().tables();
        let Ok(variants) = tables.math().and_then(|m| m.math_variants()) else {
            return sign.clone();
        };
        let Some(ways) = variants.glyph_construction(GlyphId::new(u32::from(id)), axis) else {
            return sign.clone();
        };
        let mut best = None;
        for v in ways.math_glyph_variant_records() {
            let size = f64::from(v.advance_measurement().to_u16()) / upem;
            best = Some((v.variant_glyph().to_u16(), size));
            if size >= enough {
                break;
            }
        }
        let parts = ways.glyph_assembly().and_then(|a| a.ok());
        if let Some(parts) = parts
            && best.is_none_or(|(_, size)| size < enough)
            && let Some(made) = assembled(
                sign,
                &parts,
                upright,
                target,
                short,
                f64::from(variants.min_connector_overlap().to_u16()) / upem,
            )
        {
            return made;
        }
        match best {
            Some((id, _)) if id != 0 => {
                let adv = font
                    .parsed()
                    .glyph_metrics()
                    .h_advance_exact(GlyphId::new(u32::from(id)))
                    .to_f64()
                    / upem;
                let glyph = Glyph {
                    id,
                    x_advance: adv,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    range: 0..sign.text.len() as u32,
                };
                Self::sign_of(font.clone(), sign.text.clone(), vec![glyph])
            }
            _ => sign.clone(),
        }
    }

    /// A sign at a font size.
    fn piece(&mut self, sign: &Sign, em: Abs, class: Class) -> Result<Piece> {
        self.engine.tick()?;
        self.engine.spend(
            std::mem::size_of::<(Point, Item)>()
                // Once here and more than once in the file.
                + sign.glyphs.len() * 4 * std::mem::size_of::<Glyph>()
                + sign.text.len(),
        )?;
        for g in &sign.glyphs {
            self.engine.look_at_glyph(&sign.font, g.id)?;
        }
        let glyphs: Vec<Glyph> = sign
            .glyphs
            .iter()
            .map(|g| Glyph {
                id: g.id,
                x_advance: g.x_advance * em,
                x_offset: g.x_offset * em,
                y_offset: g.y_offset * em,
                range: g.range.clone(),
            })
            .collect();
        let run = TextRun {
            font: sign.font.clone(),
            size: em,
            fill: self.fill.clone(),
            stroke: self.style.text_stroke.clone().map(Box::new),
            lang: self.style.lang.clone(),
            text: sign.text.clone(),
            glyphs,
            link: self.style.link.as_ref().map(|l| l.id),
        };
        let items = if sign.glyphs.is_empty() {
            Vec::new()
        } else {
            vec![(Point::ZERO, Item::Text(run))]
        };
        let own = sign.font == self.font;
        Ok(Piece {
            italics: sign.italics * em,
            top: sign.top * em,
            bottom: (sign.width - sign.italics) / 2.0 * em,
            text_like: !sign.extended,
            class,
            glyphs: sign.ends.filter(|_| own).map(|(a, b)| (a, b, em)),
            ..Piece::new(items, sign.width * em, sign.ascent * em, sign.descent * em)
        })
    }

    /// How much closer something may come to a corner of a piece, at a
    /// height above its baseline.
    fn kern(&self, piece: &Piece, corner: Corner, height: Abs) -> Abs {
        let Some((first, last, em)) = piece.glyphs else {
            return 0.0;
        };
        let id = match corner {
            Corner::TopRight | Corner::BottomRight => last,
            Corner::TopLeft | Corner::BottomLeft => first,
        };
        let upem = self.font.metrics().units_per_em;
        let tables = self.font.parsed().tables();
        tables
            .math()
            .and_then(|m| m.math_glyph_info())
            .ok()
            .and_then(|i| i.math_kern_info()?.ok())
            .and_then(|i| i.kern(GlyphId::new(u32::from(id)), corner))
            .and_then(|k| k.kerning((height / em * upem).round() as i32))
            .map_or(0.0, |k| f64::from(k) / upem * em)
    }

    /// A line of the width and thickness given, its middle at a height
    /// above the baseline.
    fn rule(&self, x: Abs, above: Abs, width: Abs, thickness: Abs) -> (Point, Item) {
        (
            Point::new(x, -above - thickness / 2.0),
            Item::Shape(Shape::rect(Size::new(width, thickness), self.fill.clone())),
        )
    }

    fn one(&mut self, m: &Math, place: Place) -> Result<Piece> {
        let mut list = Vec::new();
        self.list(m, place, &mut list)?;
        Ok(self.join(list, place))
    }

    fn join(&self, mut list: Vec<Piece>, place: Place) -> Piece {
        let gaps = gaps(&mut list, place.small());
        together(gaps.into_iter().zip(list).collect(), self.em(place))
    }

    /// Sets a part and adds its pieces to a row.
    fn list(&mut self, m: &Math, place: Place, out: &mut Vec<Piece>) -> Result<()> {
        self.engine.tick()?;
        let em = self.em(place);
        let piece = match m {
            Math::Row(parts) => {
                for part in parts {
                    self.list(part, place, out)?;
                }
                return Ok(());
            }
            Math::Group(body) => Piece {
                class: Class::Normal,
                limits: Limits::Never,
                tight: false,
                space: false,
                ..self.one(body, place)?
            },
            Math::Symbol(c, class, variant, limits) => {
                self.symbol(*c, *class, *variant, *limits, place)?
            }
            Math::Text(text, style) => self.text(text, *style, place)?,
            Math::Operator(name, limits, variant) => {
                let name: String = name.chars().map(|c| styled(c, *variant).0).collect();
                let sign = self.shape(&name, place, false);
                Piece {
                    limits: *limits,
                    text_like: true,
                    ..self.piece(&sign, em, Class::Large)?
                }
            }
            Math::Space(width, points) => Piece::gap(if *points { *width } else { *width * em }),
            Math::Fraction {
                above,
                below,
                line,
                size,
                brackets,
            } => {
                let place = size.map_or(place, |s| place.at(s));
                let piece = self.fraction(above, below, *line, place)?;
                if *brackets {
                    let list = vec![vec![piece]];
                    return self.fenced(Some('('), list, &[], Some(')'), 0.0, place, out);
                }
                piece
            }
            Math::Root { body, index } => self.root(body, index.as_deref(), place)?,
            Math::Scripts { base, below, above } => {
                self.scripts(base, below.as_deref(), above.as_deref(), place)?
            }
            Math::Accent {
                base,
                mark,
                below,
                wide,
                brace,
            } => self.accent(base, *mark, *below, *wide, *brace, place)?,
            Math::Line(body, over) => self.line(body, *over, place)?,
            Math::Fenced {
                open,
                parts,
                bars,
                close,
            } => {
                let mut lists = Vec::with_capacity(parts.len());
                for part in parts {
                    let mut list = Vec::new();
                    self.list(part, place, &mut list)?;
                    lists.push(list);
                }
                return self.fenced(*open, lists, bars, *close, 0.0, place, out);
            }
            Math::Sized(c, height, class) => {
                let sign = self.sign(*c, None, place, false);
                let sign = self.grown(&sign, true, *height, 0.0);
                let mut piece = self.piece(&sign, em, *class)?;
                piece.centre_at(self.axis(place));
                piece
            }
            Math::Arrow { mark, above, below } => {
                self.arrow(*mark, above, below.as_deref(), place)?
            }
            Math::Stack {
                base,
                above,
                below,
                class,
            } => {
                let base = self.one(base, place)?;
                let above = self.optional(above.as_deref(), place.script())?;
                let below = self.optional(below.as_deref(), place.script().cramped())?;
                Piece {
                    class: *class,
                    ..self.limited(base, above, below, place)
                }
            }
            Math::Table(table) => return self.table(table, place, out, None),
            Math::Class(body, class, limits) => Piece {
                class: *class,
                limits: *limits,
                tight: false,
                space: false,
                ..self.one(body, place)?
            },
            Math::Size(body, level) => return self.list(body, place.at(*level), out),
            Math::Color(body, color) => {
                let before = std::mem::replace(&mut self.fill, Paint::Solid(*color));
                let done = self.list(body, place, out);
                self.fill = before;
                return done;
            }
            Math::Cancel(body, up, down) => {
                let mut piece = self.one(body, place)?;
                let (w, a, d) = (piece.width, piece.ascent, piece.descent);
                let stroke = Stroke::new(self.fill.clone(), self.line_width(place));
                let mut strike = |from: Point, to: Point| {
                    piece
                        .items
                        .push((from, Item::Shape(Shape::line(to - from, stroke.clone()))));
                };
                if *up {
                    strike(Point::new(0.0, d), Point::new(w, -a));
                }
                if *down {
                    strike(Point::new(0.0, -a), Point::new(w, d));
                }
                piece
            }
            Math::Boxed(body) => {
                let inner = self.one(body, place)?;
                let pad = 0.3 * em;
                let size = Size::new(inner.width + 2.0 * pad, inner.height() + 2.0 * pad);
                let (a, d) = (inner.ascent + pad, inner.descent + pad);
                let mut piece = Piece::new(Vec::new(), size.w, a, d);
                piece.items.push((
                    Point::new(0.0, -a),
                    Item::Shape(Shape {
                        path: rect_path(size),
                        fill: None,
                        even_odd: false,
                        stroke: Some(Box::new(Stroke::new(
                            self.fill.clone(),
                            self.line_width(place),
                        ))),
                    }),
                ));
                piece.take(inner.items, Point::new(pad, 0.0));
                piece
            }
            Math::Smash(body, top, bottom) => {
                let mut piece = self.one(body, place)?;
                if *top {
                    piece.ascent = 0.0;
                }
                if *bottom {
                    piece.descent = 0.0;
                }
                piece
            }
            Math::Phantom(body, wide, high) => {
                let inner = self.one(body, place)?;
                let width = if *wide { inner.width } else { 0.0 };
                let (a, d) = if *high {
                    (inner.ascent, inner.descent)
                } else {
                    (0.0, 0.0)
                };
                Piece {
                    class: inner.class,
                    ..Piece::new(Vec::new(), width, a, d)
                }
            }
        };
        out.push(piece);
        Ok(())
    }

    fn line_width(&self, place: Place) -> Abs {
        let t = self.k(K::FractionRuleThickness, place);
        if t > 0.0 { t } else { 0.04 * self.em(place) }
    }

    fn optional(&mut self, m: Option<&Math>, place: Place) -> Result<Option<Piece>> {
        m.map(|m| self.one(m, place)).transpose()
    }

    fn symbol(
        &mut self,
        c: char,
        class: Class,
        variant: Variant,
        limits: Limits,
        place: Place,
    ) -> Result<Piece> {
        let em = self.em(place);
        let before = c;
        let (c, kind) = styled(c, variant);
        let mut sign = self.sign(c, kind, place, false);
        let large = class == Class::Large;
        if large && place.display() {
            let least = self.raw(K::DisplayOperatorMinHeight) / self.font.metrics().units_per_em;
            let height = least.max(std::f64::consts::SQRT_2 * (sign.ascent + sign.descent));
            sign = Rc::new(self.grown(&sign, true, height, 0.0));
        }
        let mut piece = self.piece(&sign, em, class)?;
        if variant.bold && c == before {
            self.embolden(&mut piece, em);
        }
        // A root sign hangs below the line by nature.
        if large || c == '√' {
            piece.centre_at(self.axis(place));
        }
        piece.limits = limits;
        Ok(piece)
    }

    /// Makes signs bold that the font has only once, by a line around them.
    fn embolden(&self, piece: &mut Piece, em: Abs) {
        for (_, item) in &mut piece.items {
            if let Item::Text(run) = item
                && run.stroke.is_none()
            {
                run.stroke = Some(Box::new(Stroke::new(run.fill.clone(), 0.03 * em)));
            }
        }
    }

    /// Ordinary words, in the font of the text around the formula.
    fn text(&mut self, text: &str, kind: TextStyle, place: Place) -> Result<Piece> {
        let em = self.em(place);
        let fill = self.fill.clone();
        let mut style = self.style.with(|s| {
            s.size = em;
            s.color = fill;
            s.italic = s.italic || kind.italic;
            if kind.bold {
                s.weight = s.weight.max(700);
            }
        });
        if kind.mono {
            let code = crate::model::Code::default();
            style = super::inline::code_style(&code, &style).with(|s| s.size = em);
        }
        let (runs, width) = super::inline::text_runs(self.engine, text, &style)?;
        let (mut ascent, mut descent) = (0.0f64, 0.0f64);
        let mut items = Vec::with_capacity(runs.len());
        for (x, run) in runs {
            self.engine.spend(
                std::mem::size_of::<(Point, Item)>()
                    + run.glyphs.len() * std::mem::size_of::<Glyph>(),
            )?;
            for g in &run.glyphs {
                let (a, d, ..) = Self::extents(&run.font, g.id);
                ascent = ascent.max(a * em + g.y_offset);
                descent = descent.max(d * em - g.y_offset);
            }
            items.push((Point::new(x, 0.0), Item::Text(run)));
        }
        Ok(Piece {
            text_like: true,
            ..Piece::new(items, width, ascent, descent)
        })
    }

    fn fraction(&mut self, above: &Math, below: &Math, line: bool, place: Place) -> Result<Piece> {
        let em = self.em(place);
        let num = self.one(above, place.part())?;
        let den = self.one(below, place.part().cramped())?;
        let around = 0.1 * em;
        let wide = num.width.max(den.width);
        let width = wide + 2.0 * around;
        let axis = self.axis(place);
        let mut items = Vec::new();
        let (up, down);
        if line {
            let t = self.line_width(place);
            let shift_up = self.k2(
                K::FractionNumeratorDisplayStyleShiftUp,
                K::FractionNumeratorShiftUp,
                place,
            );
            let shift_down = self.k2(
                K::FractionDenominatorDisplayStyleShiftDown,
                K::FractionDenominatorShiftDown,
                place,
            );
            let least_up = self.k2(
                K::FractionNumDisplayStyleGapMin,
                K::FractionNumeratorGapMin,
                place,
            );
            let least_down = self.k2(
                K::FractionDenomDisplayStyleGapMin,
                K::FractionDenominatorGapMin,
                place,
            );
            let gap_up = (shift_up - (axis + t / 2.0) - num.descent).max(least_up);
            let gap_down = (shift_down + (axis - t / 2.0) - den.ascent).max(least_down);
            up = axis + t / 2.0 + gap_up + num.descent;
            down = -(axis - t / 2.0) + gap_down + den.ascent;
            items.push(self.rule(around, axis, wide, t));
        } else {
            let mut shift_up = self.k2(K::StackTopDisplayStyleShiftUp, K::StackTopShiftUp, place);
            let mut shift_down = self.k2(
                K::StackBottomDisplayStyleShiftDown,
                K::StackBottomShiftDown,
                place,
            );
            let least = self.k2(K::StackDisplayStyleGapMin, K::StackGapMin, place);
            let gap = (shift_up - num.descent) + (shift_down - den.ascent);
            let more = (least - gap).max(0.0) / 2.0;
            shift_up += more;
            shift_down += more;
            (up, down) = (shift_up, shift_down);
        }
        let mut piece = Piece::new(items, width, up + num.ascent, down + den.descent);
        let at = |w: Abs| (width - w) / 2.0;
        let (nx, dx) = (at(num.width), at(den.width));
        piece.take(num.items, Point::new(nx, -up));
        piece.take(den.items, Point::new(dx, down));
        Ok(piece)
    }

    fn root(&mut self, body: &Math, index: Option<&Math>, place: Place) -> Result<Piece> {
        let em = self.em(place);
        let mut gap = self.k2(
            K::RadicalDisplayStyleVerticalGap,
            K::RadicalVerticalGap,
            place,
        );
        let thick = self.k(K::RadicalRuleThickness, place);
        let body = self.one(body, place.cramped())?;
        let index = self.optional(index, place.at(Level::ScriptScript))?;
        let sign = self.sign('√', None, place, false);
        let target = (body.height() + thick + gap) / em;
        let sign = self.grown(&sign, true, target, 0.0);
        let root = self.piece(&sign, em, Class::Normal)?;
        // A sign larger than needed leaves the same room above and below.
        gap = gap.max((root.height() - thick - body.height() + gap) / 2.0);
        let top = body.ascent + gap + thick;
        let descent = root.height() - top;
        let inner = top + self.k(K::RadicalExtraAscender, place);
        let mut ascent = inner;
        let mut x = 0.0;
        let mut items = Vec::new();
        if let Some(index) = index {
            let before = self.k(K::RadicalKernBeforeDegree, place);
            let after = self.k(K::RadicalKernAfterDegree, place);
            let raise = self.raw(K::RadicalDegreeBottomRaisePercent) / 100.0;
            let offset = before + index.width + after;
            let up = raise * (inner - descent);
            ascent = ascent.max(up + index.ascent);
            x = offset.max(0.0);
            let at = Point::new(before - offset.min(0.0), -up);
            items.extend(index.items.into_iter().map(|(p, item)| (p + at, item)));
        }
        let body_x = x + root.width;
        let mut piece = Piece::new(
            items,
            body_x + body.width,
            ascent,
            descent.max(body.descent),
        );
        // The top of the sign is at the top of the line.
        piece.take(root.items, Point::new(x, root.ascent - top));
        piece
            .items
            .push(self.rule(body_x, top - thick / 2.0, body.width, thick));
        piece.take(body.items, Point::new(body_x, 0.0));
        Ok(piece)
    }

    fn scripts(
        &mut self,
        base: &Math,
        below: Option<&Math>,
        above: Option<&Math>,
        place: Place,
    ) -> Result<Piece> {
        let base = self.one(base, place)?;
        let limits = match base.limits {
            Limits::Always => true,
            Limits::Display => place.display(),
            Limits::Never => false,
        };
        let sup = self.optional(above, place.script())?;
        let sub = self.optional(below, place.script().cramped())?;
        if limits {
            return Ok(self.limited(base, sup, sub, place));
        }
        let least_up = self.k(K::SuperscriptBottomMin, place);
        let most_down = self.k(K::SubscriptTopMax, place);
        let (mut up, mut down): (Abs, Abs) = (0.0, 0.0);
        if let Some(sup) = &sup {
            let usual = self.k(
                if place.cramped {
                    K::SuperscriptShiftUpCramped
                } else {
                    K::SuperscriptShiftUp
                },
                place,
            );
            let by_base = if base.text_like {
                0.0
            } else {
                base.base_ascent - self.k(K::SuperscriptBaselineDropMax, place)
            };
            up = usual.max(by_base).max(least_up + sup.descent);
        }
        if let Some(sub) = &sub {
            let by_base = if base.text_like {
                0.0
            } else {
                base.base_descent + self.k(K::SubscriptBaselineDropMin, place)
            };
            down = self
                .k(K::SubscriptShiftDown, place)
                .max(by_base)
                .max(sub.ascent - most_down);
        }
        if let (Some(sup), Some(sub)) = (&sup, &sub) {
            let foot = up - sup.descent;
            let more = self.k(K::SubSuperscriptGapMin, place) - (foot - (sub.ascent - down));
            if more > 0.0 {
                let alone =
                    (self.k(K::SuperscriptBottomMaxWithSubscript, place) - foot).clamp(0.0, more);
                let rest = (more - alone) / 2.0;
                up += alone + rest;
                down += rest;
            }
        }
        let after = self.k(K::SpaceAfterScript, place);
        // At each corner the two shapes come as close as both allow at the
        // two heights where they face each other.
        let kern = |s: &Self, script: &Piece, shift: Abs, top: bool| {
            let (own, other, heights) = if top {
                (
                    Corner::TopRight,
                    Corner::BottomLeft,
                    (base.ascent - shift, shift - script.descent),
                )
            } else {
                (
                    Corner::BottomRight,
                    Corner::TopLeft,
                    (script.ascent - shift, shift - base.descent),
                )
            };
            let at = |h: Abs| s.kern(&base, own, h) + s.kern(script, other, h);
            at(heights.0).max(at(heights.1))
        };
        let mut width = base.width;
        let (mut ascent, mut descent) = (base.ascent, base.descent);
        let mut placed = Vec::new();
        if let Some(sup) = sup {
            let x = base.width + kern(self, &sup, up, true);
            width = width.max(x + sup.width + after);
            ascent = ascent.max(up + sup.ascent);
            descent = descent.max(sup.descent - up);
            placed.push((sup.items, Point::new(x, -up)));
        }
        if let Some(sub) = sub {
            let x = base.width + kern(self, &sub, down, false) - base.italics;
            width = width.max(x + sub.width + after);
            descent = descent.max(down + sub.descent);
            ascent = ascent.max(sub.ascent - down);
            placed.push((sub.items, Point::new(x, down)));
        }
        let class = base.class;
        let mut piece = Piece {
            class,
            ..Piece::new(base.items, width, ascent, descent)
        };
        for (items, at) in placed {
            piece.take(items, at);
        }
        Ok(piece)
    }

    /// Sets something above and below, such as the limits of a sum.
    fn limited(
        &self,
        base: Piece,
        above: Option<Piece>,
        below: Option<Piece>,
        place: Place,
    ) -> Piece {
        let lean = base.italics / 2.0;
        // How far each reaches out to the left and right of the base.
        let reach = |p: &Option<Piece>, lean: Abs| {
            p.as_ref().map_or((0.0, 0.0), |p| {
                let half = (p.width - base.width) / 2.0;
                (half - lean, half + lean)
            })
        };
        let (a, b) = (reach(&above, lean), reach(&below, -lean));
        let left = a.0.max(b.0).max(0.0);
        let right = a.1.max(b.1).max(0.0);
        let (mut ascent, mut descent) = (base.ascent, base.descent);
        let class = base.class;
        let (top, bottom, width) = (base.ascent, base.descent, base.width);
        let mut piece = Piece::new(Vec::new(), left + width + right, 0.0, 0.0);
        piece.take(base.items, Point::new(left, 0.0));
        if let Some(p) = above {
            let up = top
                + self
                    .k(K::UpperLimitBaselineRiseMin, place)
                    .max(self.k(K::UpperLimitGapMin, place) + p.descent);
            ascent = ascent.max(up + p.ascent);
            piece.take(p.items, Point::new(left - a.0, -up));
        }
        if let Some(p) = below {
            let down = bottom
                + self
                    .k(K::LowerLimitBaselineDropMin, place)
                    .max(self.k(K::LowerLimitGapMin, place) + p.ascent);
            descent = descent.max(down + p.descent);
            piece.take(p.items, Point::new(left - b.0, down));
        }
        Piece {
            class,
            ..Piece::new(piece.items, piece.width, ascent, descent)
        }
    }

    fn accent(
        &mut self,
        base: &Math,
        mark: char,
        below: bool,
        wide: bool,
        brace: bool,
        place: Place,
    ) -> Result<Piece> {
        let em = self.em(place);
        let inner = Place {
            dotless: !below && !wide,
            ..place.cramped()
        };
        let base = self.one(base, inner)?;
        let flat = !below && base.ascent > self.k(K::FlattenedAccentBaseHeight, place);
        let mut sign = self.sign(mark, None, place, flat && !brace);
        if wide || brace {
            let short = if brace { 0.0 } else { ACCENT_SHORT };
            sign = Rc::new(self.grown(&sign, false, base.width / em, short));
        }
        let mark = self.piece(&sign, em, Class::Normal)?;
        let width = base.width;
        let (x, y);
        if brace {
            let gap = 0.25 * em;
            x = (width - mark.width) / 2.0;
            y = if below {
                base.descent + gap + mark.ascent
            } else {
                -(base.ascent + gap + mark.descent)
            };
        } else if below {
            x = base.bottom - mark.top;
            y = base.descent;
        } else {
            x = base.top - mark.top;
            let usual = self.k(K::AccentBaseHeight, place);
            y = -(base.ascent - base.ascent.min(usual));
        }
        let mut piece = Piece {
            ascent: base.ascent.max(mark.ascent - y),
            descent: base.descent.max(mark.descent + y),
            class: Class::Normal,
            limits: if brace { Limits::Always } else { Limits::Never },
            tight: false,
            space: false,
            glyphs: None,
            ..base
        };
        if brace {
            piece.italics = 0.0;
        }
        piece.take(mark.items, Point::new(x, y));
        Ok(piece)
    }

    fn line(&mut self, body: &Math, over: bool, place: Place) -> Result<Piece> {
        let body = self.one(body, if over { place.cramped() } else { place })?;
        let (gap, thick, extra) = if over {
            (
                K::OverbarVerticalGap,
                K::OverbarRuleThickness,
                K::OverbarExtraAscender,
            )
        } else {
            (
                K::UnderbarVerticalGap,
                K::UnderbarRuleThickness,
                K::UnderbarExtraDescender,
            )
        };
        let (gap, thick, extra) = (
            self.k(gap, place),
            self.k(thick, place),
            self.k(extra, place),
        );
        let width = body.width;
        let (mut ascent, mut descent) = (body.ascent, body.descent);
        let rule = if over {
            ascent += gap + thick + extra;
            self.rule(0.0, body.ascent + gap + thick / 2.0, width, thick)
        } else {
            descent += gap + thick + extra;
            self.rule(0.0, -(body.descent + gap + thick / 2.0), width, thick)
        };
        let mut items = body.items;
        items.push(rule);
        Ok(Piece {
            text_like: body.text_like,
            base_ascent: body.ascent,
            base_descent: body.descent,
            ..Piece::new(items, width, ascent, descent)
        })
    }

    fn arrow(
        &mut self,
        mark: char,
        above: &Math,
        below: Option<&Math>,
        place: Place,
    ) -> Result<Piece> {
        let em = self.em(place);
        let above = self.one(above, place.script())?;
        let below = self.optional(below, place.script().cramped())?;
        let width = below.as_ref().map_or(0.0, |b| b.width).max(above.width);
        let sign = self.sign(mark, None, place, false);
        let sign = self.grown(&sign, false, (width / em + 1.0).max(1.75), 0.0);
        let arrow = self.piece(&sign, em, Class::Relation)?;
        let above = (above.width > 0.0).then_some(above);
        Ok(self.limited(arrow, above, below, place))
    }

    /// Brackets that are as high as what they stand around, which is added
    /// to the row between them.
    #[allow(clippy::too_many_arguments)]
    fn fenced(
        &mut self,
        open: Option<char>,
        parts: Vec<Vec<Piece>>,
        bars: &[Option<char>],
        close: Option<char>,
        more: f64,
        place: Place,
        out: &mut Vec<Piece>,
    ) -> Result<()> {
        let em = self.em(place);
        let axis = self.axis(place);
        let seen = || parts.iter().flatten().filter(|p| !p.space);
        let up = seen().map(|p| p.ascent - axis).fold(0.0, f64::max);
        let down = seen().map(|p| p.descent + axis).fold(0.0, f64::max);
        let target = 2.0 * up.max(down) * (1.0 + more) / em;
        let mut bracket = |c: Option<char>, class: Class| -> Result<Option<Piece>> {
            let Some(c) = c else {
                return Ok(None);
            };
            let sign = self.sign(c, None, place, false);
            let sign = self.grown(&sign, true, target, BRACKET_SHORT);
            let mut piece = self.piece(&sign, em, class)?;
            piece.centre_at(axis);
            Ok(Some(piece))
        };
        out.extend(bracket(open, Class::Opening)?);
        for (i, part) in parts.into_iter().enumerate() {
            if i > 0
                && let Some(mut bar) = bracket(bars.get(i - 1).copied().flatten(), Class::Fence)?
            {
                bar.tight = true;
                out.push(bar);
            }
            out.extend(part);
        }
        out.extend(bracket(close, Class::Closing)?);
        Ok(())
    }

    /// Sets rows and columns. With `apart` each row goes there instead, with
    /// the space before it.
    fn table(
        &mut self,
        t: &Table,
        place: Place,
        out: &mut Vec<Piece>,
        mut apart: Option<&mut Vec<SetLine>>,
    ) -> Result<()> {
        let em = self.em(place);
        let cell = match t.size {
            Some(level) => place.at(level),
            None if t.lines => place,
            None if place.small() => place.cramped(),
            None => place.at(Level::Text).cramped(),
        };
        let columns = t.rows.iter().map(Vec::len).max().unwrap_or(0);
        // Every row is at least as high as a bracket.
        let paren = self.sign('(', None, cell, false);
        let least = (paren.ascent * self.em(cell), paren.descent * self.em(cell));
        let row_gap = if t.lines {
            if place.small() {
                0.25 * em
            } else {
                self.style.abs(self.style.leading).max(0.0)
            }
        } else {
            0.2 * em
        };
        let mut widths = vec![0.0f64; columns];
        let mut rows = Vec::with_capacity(t.rows.len());
        for row in &t.rows {
            let (mut a, mut d) = if t.lines { (0.0, 0.0) } else { least };
            let mut cells = Vec::with_capacity(row.len());
            for (i, m) in row.iter().enumerate() {
                let piece = self.one(m, cell)?;
                a = f64::max(a, piece.ascent);
                d = f64::max(d, piece.descent);
                widths[i] = widths[i].max(piece.width);
                cells.push(piece);
            }
            rows.push((a, d, cells));
        }
        // Lines of a formula come in pairs that meet at a sign.
        let pairs = t.lines && t.align.is_empty();
        let align = |i: usize| {
            if pairs {
                if i.is_multiple_of(2) {
                    ColumnAlign::Right
                } else {
                    ColumnAlign::Left
                }
            } else {
                let last = t.align.last().copied().unwrap_or(ColumnAlign::Center);
                t.align.get(i).copied().unwrap_or(last)
            }
        };
        let gap_before = |i: usize| match i {
            0 => 0.0,
            // Conditions stand further away from what they are for.
            _ if t.open == Some('{') && t.close.is_none() && !t.lines => em,
            _ if !pairs => 0.5 * em,
            _ if i.is_multiple_of(2) => 2.0 * em,
            _ => 0.0,
        };
        let thick = self.line_width(place);
        let edge = |at: usize, lines: &[usize]| {
            if lines.contains(&at) { 0.25 * em } else { 0.0 }
        };
        let mut x = edge(0, &t.vertical);
        let mut starts = Vec::with_capacity(columns);
        let mut strokes = Vec::new();
        if t.vertical.contains(&0) {
            strokes.push(0.0);
        }
        for (i, width) in widths.iter().enumerate() {
            x += gap_before(i);
            if i > 0 && t.vertical.contains(&i) {
                strokes.push(x - gap_before(i) / 2.0);
            }
            starts.push(x);
            x += width;
        }
        if columns > 0 && t.vertical.contains(&columns) {
            x += 0.25 * em;
            strokes.push(x);
        }
        let width = x;
        let mut items = Vec::new();
        let mut y = edge(0, &t.horizontal);
        let count = rows.len();
        let mut flat = Vec::new();
        if t.horizontal.contains(&0) {
            flat.push(0.0);
        }
        let mut baselines = Vec::with_capacity(count);
        let mut above: Abs = 0.0;
        let mut before: Abs = 0.0;
        for (r, (a, d, cells)) in rows.into_iter().enumerate() {
            if r > 0 {
                let more = t.extra.iter().find(|(row, ..)| row + 1 == r);
                let more = more.map_or(0.0, |(_, v, points)| if *points { *v } else { v * em });
                // Rows may come closer, but not change places.
                let gap = (row_gap + more).max(-above);
                y += gap;
                before = gap;
                if t.horizontal.contains(&r) {
                    flat.push(y - row_gap / 2.0);
                }
            }
            y += a;
            above = a + d;
            baselines.push(y);
            let mut reach = (width, 0.0_f64);
            for (i, piece) in cells.into_iter().enumerate() {
                let rest = widths[i] - piece.width;
                let dx = match align(i) {
                    ColumnAlign::Left => 0.0,
                    ColumnAlign::Center => rest / 2.0,
                    ColumnAlign::Right => rest,
                };
                let at = Point::new(starts[i] + dx, y);
                if !piece.items.is_empty() {
                    reach = (reach.0.min(at.x), reach.1.max(at.x + piece.width));
                }
                items.extend(piece.items.into_iter().map(|(p, item)| (p + at, item)));
            }
            y += d;
            if let Some(rows) = apart.as_deref_mut() {
                let mut row = Piece::new(std::mem::take(&mut items), width, 0.0, a + d);
                row.lower(-(y - d));
                (row.ascent, row.descent) = (a, d);
                rows.push(SetLine {
                    gap: before,
                    frame: row.into_frame(),
                    reach,
                });
            }
        }
        if count > 0 && t.horizontal.contains(&count) {
            y += 0.25 * em;
            flat.push(y);
        }
        for at in strokes {
            items.push((
                Point::new(at - thick / 2.0, 0.0),
                Item::Shape(Shape::rect(Size::new(thick, y), self.fill.clone())),
            ));
        }
        for at in flat {
            items.push((
                Point::new(0.0, at - thick / 2.0),
                Item::Shape(Shape::rect(Size::new(width, thick), self.fill.clone())),
            ));
        }
        let mut piece = Piece::new(items, width, 0.0, y);
        let line = match t.on_line {
            Some(crate::math::Edge::First) => baselines.first(),
            Some(crate::math::Edge::Last) => baselines.last(),
            None => None,
        };
        match line {
            Some(line) => piece.lower(-*line),
            None => piece.centre_at(self.axis(place)),
        }
        if t.open.is_none() && t.close.is_none() {
            out.push(piece);
            return Ok(());
        }
        self.fenced(
            t.open,
            vec![vec![piece]],
            &[],
            t.close,
            if t.lines { 0.0 } else { 0.1 },
            place,
            out,
        )
    }
}

/// Puts a sign together from the parts the font has for it. The parts that
/// can be repeated are repeated until the sign is large enough.
fn assembled(
    sign: &Sign,
    parts: &GlyphAssembly,
    upright: bool,
    target: f64,
    short: f64,
    least: f64,
) -> Option<Sign> {
    struct P {
        id: u16,
        start: f64,
        end: f64,
        full: f64,
        grows: bool,
    }
    let font = &sign.font;
    let upem = font.metrics().units_per_em;
    let em = |v: u16| f64::from(v) / upem;
    let parts: Vec<P> = parts
        .part_records()
        .iter()
        .take(MAX_PARTS)
        .map(|p| P {
            id: p.glyph_id().to_u16(),
            start: em(p.start_connector_length().to_u16()),
            end: em(p.end_connector_length().to_u16()),
            full: em(p.full_advance().to_u16()),
            grows: p.part_flags().contains(PartFlags::EXTENDER_FLAG),
        })
        .collect();
    let list = |times: usize| {
        parts
            .iter()
            .flat_map(move |p| std::iter::repeat_n(p, if p.grows { times } else { 1 }))
    };
    // The length with the parts as far into each other as possible, and by
    // how much they can be drawn apart.
    let measure = |times: usize| {
        let (mut full, mut room) = (0.0, 0.0);
        let mut before: Option<&P> = None;
        for p in list(times) {
            if let Some(b) = before {
                let most = b.end.min(p.start).max(least);
                full -= most;
                room += most - least;
            }
            full += p.full;
            before = Some(p);
        }
        (full, room)
    };
    let enough = target - short;
    let mut times = 1;
    let (one, two) = (measure(1), measure(2));
    let (length, step) = (one.0 + one.1, two.0 + two.1 - one.0 - one.1);
    if length < enough {
        if step <= 1e-9 {
            // Nothing in it grows.
            return None;
        }
        times += ((enough - length) / step).ceil().clamp(0.0, MAX_REPEAT) as usize;
    }
    let (full, room) = measure(times);
    let apart = if room > 0.0 {
        ((target - full) / room).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let range = 0..sign.text.len() as u32;
    let mut glyphs = Vec::new();
    let mut at = 0.0;
    let mut across = 0.0f64;
    let mut before: Option<&P> = None;
    for p in list(times) {
        if let Some(b) = before {
            let most = b.end.min(p.start).max(least);
            at -= most - apart * (most - least);
        }
        let (_, descent, left, _) = Setter::extents(font, p.id);
        let adv = font
            .parsed()
            .glyph_metrics()
            .h_advance_exact(GlyphId::new(u32::from(p.id)))
            .to_f64()
            / upem;
        across = across.max(adv);
        glyphs.push(Glyph {
            id: p.id,
            x_advance: 0.0,
            x_offset: if upright { 0.0 } else { at - left.min(0.0) },
            y_offset: if upright { at + descent } else { 0.0 },
            range: range.clone(),
        });
        at += p.full;
        before = Some(p);
    }
    let last = glyphs.last_mut()?;
    last.x_advance = if upright { across } else { at };
    let mut out = Setter::sign_of(font.clone(), sign.text.clone(), glyphs);
    // The facts of a single part say nothing about the whole.
    out.italics = 0.0;
    out.width = if upright { across } else { at };
    out.top = out.width / 2.0;
    out.extended = true;
    out.ends = None;
    Some(out)
}
