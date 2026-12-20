//! Reads SVG files, so that they can stand in a document like pictures.
//!
//! A drawing becomes a frame: outlines, gradients, patterns, clipping, masks
//! and text. Nothing in a file can reach other files or the network: a
//! picture within a drawing is written into it as a `data:` address or was
//! handed over to Medu by name. Scripts and animations are ignored.

mod css;
#[cfg(feature = "pdf-pages")]
mod fields;
mod filter;
mod paint;
#[cfg(feature = "pdf-pages")]
pub mod pdf;
mod text;
#[cfg(feature = "pdf-pages")]
mod watch;
#[cfg(feature = "pdf-pages")]
mod weigh;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;

use roxmltree::{Node, ParsingOptions};

use crate::curve;
use crate::frame::{
    Effect, Frame, Group, ImageItem, Item, Mask, Mix, PathItem, Shape, ellipse_path, rect_path,
    rounded_rect_path,
};
use crate::geom::{Color, Corners, LineCap, LineJoin, Point, Size, Stroke, Transform};
use crate::image::Drawing;
use crate::layout::{Engine, Error, Result};
use crate::paint::{Paint, Tile};

/// The largest file, in bytes, also once its entities are filled in.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// The most elements of a file.
const MAX_NODES: u32 = 1_000_000;
/// The most elements drawn, counting every use of one.
const MAX_DRAWN: usize = 500_000;
/// The most pieces of outlines.
const MAX_PIECES: usize = 10_000_000;
/// How deep elements may be nested, counting uses.
const MAX_DEPTH: usize = 96;
/// How deep drawings may stand in each other.
const MAX_NESTED: usize = 3;

const XLINK: &str = "http://www.w3.org/1999/xlink";
const SVG: &str = "http://www.w3.org/2000/svg";

/// The text of a file: packed or not, in UTF-8, UTF-16 or the letters of
/// Western Europe, as it says itself.
fn text_of(data: &[u8]) -> std::result::Result<Cow<'_, str>, String> {
    if data.starts_with(b"\x1f\x8b") {
        // Never more than is allowed, whatever the file says.
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(data)
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|_| "it is packed and damaged")?;
        if out.len() > MAX_BYTES {
            return Err(format!("it is larger than {} MB", MAX_BYTES >> 20));
        }
        if out.starts_with(b"\x1f\x8b") {
            return Err("it is packed more than once".into());
        }
        return text_of(&out).map(|t| Cow::Owned(t.into_owned()));
    }
    for (mark, big) in [(b"\xff\xfe", false), (b"\xfe\xff", true)] {
        if let Some(rest) = data.strip_prefix(mark) {
            let units = rest.as_chunks::<2>().0.iter().map(|b| {
                if big {
                    u16::from_be_bytes(*b)
                } else {
                    u16::from_le_bytes(*b)
                }
            });
            let text: std::result::Result<String, _> = char::decode_utf16(units).collect();
            return text
                .map(Cow::Owned)
                .map_err(|_| "it is not sound UTF-16".into());
        }
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let Err(error) = std::str::from_utf8(data) else {
        return Ok(String::from_utf8_lossy(data));
    };
    let head = String::from_utf8_lossy(&data[..data.len().min(200)]).to_ascii_lowercase();
    let head = head.split("?>").next().unwrap_or("");
    if ["iso-8859-1", "latin1", "windows-1252", "iso-8859-15"]
        .iter()
        .any(|name| head.contains(name))
    {
        return Ok(Cow::Owned(data.iter().map(|b| western(*b)).collect()));
    }
    Err(format!(
        "it is not written in UTF-8 (byte {})",
        error.valid_up_to()
    ))
}

/// A letter of Windows-1252, which everyone takes for ISO 8859-1.
fn western(byte: u8) -> char {
    const ODD: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => ODD[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Whether a file looks like SVG.
pub fn is_svg(data: &[u8]) -> bool {
    // A packed file is nothing else that can be shown.
    if data.starts_with(b"\x1f\x8b") {
        return true;
    }
    let head = &data[..data.len().min(65_536)];
    // In UTF-16 every other byte of the signs is zero.
    let plain: Vec<u8>;
    let head = if data.starts_with(b"\xff\xfe") || data.starts_with(b"\xfe\xff") {
        plain = head[2..].iter().copied().filter(|b| *b != 0).collect();
        &plain
    } else {
        head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head)
    };
    // The name of the root may have another one before it, as in <s:svg>.
    head.trim_ascii_start().starts_with(b"<")
        && head.windows(4).enumerate().any(|(i, w)| {
            w == b"<svg"
                || w == b":svg" && {
                    let before = head[..i].iter().rev().take(64);
                    let mut before = before.skip_while(|b| b.is_ascii_alphanumeric());
                    before.next() == Some(&b'<')
                }
        })
}

/// Takes the document type out and fills in the entities it names. Their
/// values are not looked through for further ones, so that they cannot grow.
fn without_doctype(text: &str) -> std::result::Result<String, String> {
    let Some(start) = text.find("<!DOCTYPE") else {
        return Ok(text.to_owned());
    };
    // The end is the first > outside of quotes, square brackets and remarks.
    let (mut end, mut inside, mut quote) = (None, false, None);
    let mut remarks: Vec<std::ops::Range<usize>> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = start + 9;
    while let Some(&b) = bytes.get(i) {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (Some(_), _) => {}
            (None, b'<') if bytes[i..].starts_with(b"<!--") => {
                let after = text[i + 4..].find("-->");
                let to = after.map_or(bytes.len(), |n| i + 4 + n + 3);
                remarks.push(i..to);
                i = to;
                continue;
            }
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => inside = true,
            (None, b']') => inside = false,
            (None, b'>') if !inside => {
                end = Some(i);
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let end = end.ok_or("its document type does not end")?;
    let mut entities: HashMap<&str, &str> = HashMap::new();
    let mut kind = String::new();
    let mut from = start;
    for remark in remarks {
        kind.push_str(&text[from..remark.start]);
        from = remark.end;
    }
    kind.push_str(&text[from..end]);
    for part in kind.split("<!ENTITY").skip(1) {
        let part = part.trim_start();
        let Some((name, rest)) = part.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(q) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            continue;
        };
        if let Some(value) = rest[1..].split(q).next()
            && !value.contains(['<', '&', '"', '\''])
            && entities.len() < 1000
        {
            entities.insert(name, value);
        }
    }
    let mut out = text[..start].to_owned();
    let mut rest = &text[end + 1..];
    if entities.is_empty() {
        out.push_str(rest);
        return Ok(out);
    }
    while let Some(at) = rest.find('&') {
        // What is marked as plain text has no entities.
        if let Some(plain) = rest[..at].find("<![CDATA[") {
            let end = rest[plain..].find("]]>").map_or(rest.len(), |e| plain + e);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest[1..]
            .bytes()
            .take(200)
            .position(|b| b == b';')
            .and_then(|n| Some((n, entities.get(rest.get(1..=n)?)?)));
        match found {
            Some((n, value)) => {
                out.push_str(value);
                rest = &rest[n + 2..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
        if out.len() > MAX_BYTES {
            return Err("it is too large".into());
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// Reads a drawing. `name` is what messages call it.
pub fn read(engine: &mut Engine, data: &[u8], name: &str) -> Result<Drawing> {
    let bad = |e: String| Error::Image(format!("the drawing \"{name}\" cannot be read: {e}"));
    if data.len() > MAX_BYTES {
        return Err(bad(format!("it is larger than {} MB", MAX_BYTES >> 20)));
    }
    if engine.drawings >= MAX_NESTED {
        return Err(bad("drawings stand in each other too deeply".into()));
    }
    let text = text_of(data).map_err(bad)?;
    let text = without_doctype(&text).map_err(bad)?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..ParsingOptions::default()
    };
    let xml =
        roxmltree::Document::parse_with_options(&text, options).map_err(|e| bad(e.to_string()))?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" {
        return Err(bad("it has no <svg> at its root".into()));
    }
    let mut ids = HashMap::new();
    let mut sheet = css::Sheet::default();
    for node in xml.descendants().filter(Node::is_element) {
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node);
        }
        if tag(node) == Some("style")
            && node
                .attribute("type")
                .is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"))
        {
            let text: String = node.children().filter_map(|n| n.text()).collect();
            sheet.add(&text);
        }
    }
    let nested = engine.drawings;
    engine.drawings += 1;
    let mut reader = Reader {
        engine,
        ids,
        sheet,
        drawn: 0,
        pieces: 0,
        notes: BTreeSet::new(),
        mixed: false,
        grain: 1.0,
        filtered: 0,
        tiles: HashMap::new(),
        open: 0,
        active: Vec::new(),
    };
    if reader.sheet.unknown {
        reader.note("has a style sheet of which something is not understood and left out");
    }
    if reader.sheet.fonts {
        reader.note("brings fonts of its own, which are not used");
    }
    let frame = reader.root(root);
    let (notes, drawn) = (reader.notes, reader.drawn);
    engine.drawings = nested;
    let frame = frame?;
    if frame.size.w <= 0.0 || frame.size.h <= 0.0 {
        return Err(bad("it has no size".into()));
    }
    for note in notes {
        engine.warn(format!("the drawing \"{name}\" {note}"));
    }
    Ok(Drawing {
        frame: Arc::new(frame),
        items: drawn,
    })
}

/// The name of an element of SVG.
fn tag<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    let name = node.tag_name();
    (node.is_element() && name.namespace().is_none_or(|n| n == SVG)).then(|| name.name())
}

/// What an element names with `href`.
fn href<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute("href")
        .or_else(|| node.attribute((XLINK, "href")))
        .map(str::trim)
}

/// A value without `var(--name, value)` around it. What a page around the
/// drawing would set is not known, so that the value after the name counts.
fn filled_in(mut text: &str) -> &str {
    while let Some(inner) = text.strip_prefix("var(").and_then(|t| t.strip_suffix(')')) {
        text = inner.split_once(',').map_or("", |(_, other)| other.trim());
    }
    text
}

/// The element named in `url(#name)`, and what stands after it.
fn url(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim().strip_prefix("url(")?;
    let (inside, after) = rest.split_once(')')?;
    let name = inside.trim().trim_matches(['"', '\'']);
    Some((name.strip_prefix('#')?, after.trim()))
}

/// An outline, and whether it is filled by the rule of even and odd.
type Outline = (Vec<PathItem>, bool);

/// What areas and lines are painted with.
#[derive(Debug, Clone, PartialEq)]
enum Ink {
    None,
    Color(Color),
    /// The colour called `currentColor`.
    Current,
    /// The area (0) or the line (1) of the element that a marker or a copy
    /// belongs to.
    Context(usize),
    /// An element with a name, and what is used where there is none.
    Named(Rc<str>, Option<Box<Self>>),
}

impl Ink {
    fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some((name, after)) = url(text) {
            let other = Self::read(after).map(Box::new);
            return Some(Self::Named(name.into(), other));
        }
        match text {
            "none" => Some(Self::None),
            "context-fill" => Some(Self::Context(0)),
            "context-stroke" => Some(Self::Context(1)),
            _ if text.eq_ignore_ascii_case("currentcolor") => Some(Self::Current),
            _ => css::color(text).map(Self::Color),
        }
    }
}

/// The properties that elements inherit.
#[derive(Debug, Clone)]
struct Look {
    fill: Ink,
    stroke: Ink,
    color: Color,
    fill_opacity: f64,
    stroke_opacity: f64,
    even_odd: bool,
    clip_even_odd: bool,
    width: f64,
    cap: LineCap,
    join: LineJoin,
    miter: f64,
    dash: Rc<[f64]>,
    dash_offset: f64,
    /// Whether the line is drawn below the area.
    stroke_first: bool,
    visible: bool,
    smooth: bool,
    /// Elements drawn at the start, the corners and the end of lines.
    markers: [Option<Rc<str>>; 3],
    /// How many pixels stand for a unit where something has to become pixels.
    grain: f64,
    /// The area that percentages refer to.
    view: Size,
    /// How the drawing as a whole scales and turns what is drawn here; where
    /// it moves it to is not kept.
    full: Transform,
    /// Whether lines keep their width however the element is scaled.
    fixed: bool,
    /// What the area and the line of the element are painted with that this
    /// one is drawn for.
    context: Option<Rc<[Ink; 2]>>,
    type_: text::Type,
}

impl Look {
    fn new(view: Size) -> Self {
        Self {
            fill: Ink::Color(Color::BLACK),
            stroke: Ink::None,
            color: Color::BLACK,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            even_odd: false,
            clip_even_odd: false,
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 4.0,
            dash: Rc::from([]),
            dash_offset: 0.0,
            stroke_first: false,
            visible: true,
            smooth: true,
            markers: [None, None, None],
            grain: 1.0,
            view,
            full: Transform::IDENTITY,
            fixed: false,
            context: None,
            type_: text::Type::default(),
        }
    }

    /// What an element drawn for this one calls its context.
    fn as_context(&self) -> Rc<[Ink; 2]> {
        Rc::new([&self.fill, &self.stroke].map(|ink| {
            match ink {
                Ink::Current => Ink::Color(self.color),
                Ink::Context(i) => self
                    .context
                    .as_ref()
                    .map_or(Ink::None, |c| c[(*i).min(1)].clone()),
                ink => ink.clone(),
            }
        }))
    }

    /// The length percentages refer to that are neither of the width nor of
    /// the height.
    fn diagonal(&self) -> f64 {
        self.view.w.hypot(self.view.h) / std::f64::consts::SQRT_2
    }
}

/// The properties written for one element.
struct Own<'a, 'i> {
    node: Node<'a, 'i>,
    /// What style sheets and the attribute `style` say, the weightiest first.
    said: css::Values,
}

impl Own<'_, '_> {
    /// The weightiest value that `f` understands, and its place among all. An
    /// attribute weighs less than everything that is said in CSS.
    fn place<T>(&self, name: &str, f: impl Fn(&str) -> Option<T>) -> Option<(usize, T)> {
        let said = self.said.iter().enumerate();
        let said = said
            .filter(|(_, (n, _))| *n == name)
            .map(|(i, v)| (i, &*v.1));
        let written = self.node.attribute(name).map(|v| (usize::MAX, v));
        for (i, value) in said.chain(written) {
            let value = filled_in(value.trim());
            if matches!(value, "inherit" | "unset" | "revert") {
                return None;
            }
            if let Some(found) = f(value) {
                return Some((i, found));
            }
        }
        None
    }

    /// The weightiest value that `f` understands.
    fn read<T>(&self, name: &str, f: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.place(name, f).map(|v| v.1)
    }

    /// The value as it is written.
    fn get(&self, name: &str) -> Option<&str> {
        let i = self.place(name, |v| (!v.is_empty()).then_some(()))?.0;
        let value = match self.said.get(i) {
            Some((_, value)) => value,
            None => self.node.attribute(name)?,
        };
        Some(filled_in(value.trim()))
    }

    /// Whether the element is not drawn at all.
    fn is_hidden(&self) -> bool {
        self.get("display") == Some("none")
    }

    /// A length of the element, such as its width.
    fn length(&self, name: &str, look: &Look, whole: f64) -> Option<f64> {
        self.read(name, |v| css::length(v, look.type_.size, whole))
    }
}

struct Reader<'a, 'i, 'e, 'f> {
    engine: &'e mut Engine<'f>,
    ids: HashMap<&'a str, Node<'a, 'i>>,
    sheet: css::Sheet,
    drawn: usize,
    pieces: usize,
    /// What could not be done.
    notes: BTreeSet<String>,
    /// Whether colours are mixed with those below in other ways than usual.
    mixed: bool,
    /// The pixels for a unit of the whole drawing.
    grain: f64,
    /// The pixels filters have made.
    filtered: usize,
    /// Patterns that are finished.
    tiles: HashMap<String, Arc<Tile>>,
    /// Work of comparing selectors that the clock does not know of yet.
    open: usize,
    /// The elements being used right now, so that none contains itself.
    active: Vec<roxmltree::NodeId>,
}

impl<'a, 'i> Reader<'a, 'i, '_, '_> {
    fn note(&mut self, what: impl Into<String>) {
        if self.notes.len() < 8 {
            self.notes.insert(what.into());
        }
    }

    /// Counts something that is drawn.
    fn count(&mut self, depth: usize) -> Result<()> {
        self.engine.tick()?;
        self.drawn += 1;
        if self.drawn > MAX_DRAWN {
            return Err(Error::Limit(format!(
                "a drawing has more than {MAX_DRAWN} elements, counting every use"
            )));
        }
        if depth > MAX_DEPTH {
            return Err(Error::Limit(format!(
                "the elements of a drawing are nested more than {MAX_DEPTH} levels deep"
            )));
        }
        Ok(())
    }

    fn pieces(&mut self, count: usize) -> Result<()> {
        self.pieces += count;
        if self.pieces > MAX_PIECES {
            return Err(Error::Limit(
                "the outlines of a drawing have too many pieces".into(),
            ));
        }
        self.engine.ticks(count / 256)
    }

    /// Does something with an element that must not contain itself.
    fn within<T>(
        &mut self,
        node: Node,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        if self.active.contains(&node.id()) {
            self.note("has an element that contains itself; it is left out");
            return Ok(None);
        }
        self.active.push(node.id());
        let out = f(self);
        self.active.pop();
        out.map(Some)
    }

    /// The element a property names.
    fn named(&mut self, text: &str) -> Option<Node<'a, 'i>> {
        let (name, _) = url(text)?;
        let found = self.ids.get(name).copied();
        if found.is_none() {
            self.note(format!(
                "refers to \"{}\", which it does not have",
                name.chars().take(40).collect::<String>()
            ));
        }
        found
    }

    fn own(&mut self, node: Node<'a, 'i>) -> Result<Own<'a, 'i>> {
        let engine = &mut *self.engine;
        let mut work = css::Work {
            tick: &mut |n| engine.ticks(n),
            open: self.open,
        };
        let said = self.sheet.of(node, &mut work)?;
        self.open = work.open;
        Ok(Own { node, said })
    }

    /// The look of an element whose surroundings look like `outer`.
    fn look(&self, outer: &Look, own: &Own) -> Look {
        let mut look = outer.clone();
        look.type_.read(own, self.engine.fonts);
        let em = look.type_.size;
        if let Some(c) = own.read("color", css::color) {
            look.color = c;
        }
        if let Some(ink) = own.read("fill", Ink::read) {
            look.fill = ink;
        }
        if let Some(ink) = own.read("stroke", Ink::read) {
            look.stroke = ink;
        }
        if let Some(v) = own.read("fill-opacity", css::share) {
            look.fill_opacity = v;
        }
        if let Some(v) = own.read("stroke-opacity", css::share) {
            look.stroke_opacity = v;
        }
        let rule = |v: &str| match v {
            "evenodd" => Some(true),
            "nonzero" => Some(false),
            _ => None,
        };
        if let Some(v) = own.read("fill-rule", rule) {
            look.even_odd = v;
        }
        if let Some(v) = own.read("clip-rule", rule) {
            look.clip_even_odd = v;
        }
        let diagonal = look.diagonal();
        let width = |v: &str| css::length(v, em, diagonal).filter(|v| *v >= 0.0);
        if let Some(v) = own.read("stroke-width", width) {
            look.width = v;
        }
        let cap = |v: &str| match v {
            "butt" => Some(LineCap::Butt),
            "round" => Some(LineCap::Round),
            "square" => Some(LineCap::Square),
            _ => None,
        };
        if let Some(v) = own.read("stroke-linecap", cap) {
            look.cap = v;
        }
        let join = |v: &str| match v {
            "round" => Some(LineJoin::Round),
            "bevel" => Some(LineJoin::Bevel),
            "miter" | "miter-clip" | "arcs" => Some(LineJoin::Miter),
            _ => None,
        };
        if let Some(v) = own.read("stroke-linejoin", join) {
            look.join = v;
        }
        let limit = |v: &str| match css::number(v) {
            Some((v, "")) if v >= 1.0 => Some(v),
            _ => None,
        };
        if let Some(v) = own.read("stroke-miterlimit", limit) {
            look.miter = v;
        }
        if let Some(v) = own.get("stroke-dasharray") {
            look.dash = dashes(v, em, diagonal);
        }
        if let Some(v) = own.read("stroke-dashoffset", |v| css::length(v, em, diagonal)) {
            look.dash_offset = v;
        }
        if let Some(v) = own.get("paint-order") {
            let place = |what: &str| v.find(what).unwrap_or(usize::MAX);
            look.stroke_first = place("stroke") < place("fill");
        }
        if let Some(v) = own.get("visibility") {
            look.visible = v == "visible";
        }
        if let Some(v) = own.get("image-rendering") {
            look.smooth = !matches!(v, "pixelated" | "crisp-edges" | "optimizeSpeed");
        }
        for (i, name) in ["marker-start", "marker-mid", "marker-end"]
            .iter()
            .enumerate()
        {
            let read = |v: &str| match v {
                "none" => Some(None),
                _ => url(v).map(|(name, _)| Some(name.into())),
            };
            // The short form counts unless the long one weighs more.
            let (long, short) = (own.place(name, read), own.place("marker", read));
            let found = match (long, short) {
                (Some(l), Some(s)) if l.0 > s.0 => Some(s),
                (l, s) => l.or(s),
            };
            if let Some((_, v)) = found {
                look.markers[i] = v;
            }
        }
        // This one is not inherited.
        look.fixed = own.get("vector-effect") == Some("non-scaling-stroke");
        look
    }

    /// The look of an element from where it stands in the file.
    fn look_there(&mut self, node: Node<'a, 'i>, view: Size) -> Result<Look> {
        let mut above: Vec<_> = node
            .ancestors()
            .filter(Node::is_element)
            .take(MAX_DEPTH)
            .collect();
        above.reverse();
        let mut look = Look::new(view);
        look.grain = self.grain;
        for node in above {
            let own = self.own(node)?;
            look = self.look(&look, &own);
        }
        Ok(look)
    }

    fn root(&mut self, node: Node<'a, 'i>) -> Result<Frame> {
        let own = self.own(node)?;
        let frame = view_box(node).map(|b| b.1);
        let look = Look::new(frame.unwrap_or(Size::new(300.0, 150.0)));
        let side = |name: &str| {
            own.get(name)
                .filter(|v| !v.contains('%'))
                .and_then(|v| css::length(v, 16.0, 0.0))
                .filter(|v| *v > 0.0)
        };
        let size = match (side("width"), side("height"), frame) {
            (Some(w), Some(h), _) => Size::new(w, h),
            (Some(w), None, Some(f)) => Size::new(w, w * f.h / f.w),
            (None, Some(h), Some(f)) => Size::new(h * f.w / f.h, h),
            (None, None, Some(f)) => f,
            (w, h, None) => Size::new(w.unwrap_or(300.0), h.unwrap_or(150.0)),
        };
        let mut out = Frame::new(size);
        let mut look = self.look(&look, &own);
        // Fine enough for a whole page, without too much for small signs.
        self.grain = 2000.0 / size.w.max(size.h);
        look.grain = self.grain;
        let mut inner = Frame::new(size);
        if !own.is_hidden() {
            self.view(node, &own, &look, Size::ZERO, size, true, &mut inner, 0)?;
            self.finish(inner, &own, &look, Transform::IDENTITY, &mut out, 0)?;
        }
        if self.mixed {
            // A drawing does not change the colours of the page below it.
            let mut alone = Frame::new(size);
            let effect = Effect {
                isolated: true,
                ..Effect::default()
            };
            put(&mut alone, out, Transform::IDENTITY, None, Some(effect));
            out = alone;
        }
        Ok(out)
    }

    /// Draws the children of an element that has an area of its own.
    #[allow(clippy::too_many_arguments)]
    fn view(
        &mut self,
        node: Node<'a, 'i>,
        own: &Own,
        look: &Look,
        at: Size,
        size: Size,
        whole: bool,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        if size.w <= 0.0 || size.h <= 0.0 {
            return Ok(());
        }
        let (ts, view) = match view_box(node) {
            Some((corner, frame)) => (
                fitted(node.attribute("preserveAspectRatio"), corner, frame, size),
                frame,
            ),
            None => (Transform::IDENTITY, size),
        };
        let mut look = look.clone();
        look.view = view;
        look.grain *= scale_of(ts);
        look.full = look.full.pre_concat(straight(ts));
        let mut inner = Frame::new(view);
        for child in node.children() {
            self.node(child, &look, &mut inner, depth + 1)?;
        }
        let shown = whole || matches!(own.get("overflow"), Some("visible" | "auto"));
        let mut cut = Frame::new(size);
        put(&mut cut, inner, ts, None, None);
        let clip = (!shown).then(|| rect_path(size));
        put(out, cut, Transform::translate(at.w, at.h), clip, None);
        Ok(())
    }

    /// Draws an element.
    fn node(
        &mut self,
        node: Node<'a, 'i>,
        outer: &Look,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        let Some(name) = tag(node) else {
            return Ok(());
        };
        if !matches!(
            name,
            "g" | "a"
                | "svg"
                | "use"
                | "switch"
                | "image"
                | "text"
                | "path"
                | "rect"
                | "circle"
                | "ellipse"
                | "line"
                | "polyline"
                | "polygon"
                | "foreignObject"
        ) {
            return Ok(());
        }
        self.count(depth)?;
        let own = self.own(node)?;
        if own.is_hidden() {
            return Ok(());
        }
        let mut look = self.look(outer, &own);
        let mut ts = self.moved(&own, &look, None);
        if !ts.is_drawable() {
            return Ok(());
        }
        look.grain *= scale_of(ts);
        look.full = look.full.pre_concat(straight(ts));
        let mut inner = Frame::new(look.view);
        match name {
            "g" | "a" => {
                for child in node.children() {
                    self.node(child, &look, &mut inner, depth + 1)?;
                }
            }
            "switch" => {
                // The first that asks for nothing special.
                let chosen = node.children().find(|c| {
                    tag(*c).is_some_and(|t| t != "foreignObject")
                        && c.attribute("requiredExtensions").is_none()
                        && c.attribute("systemLanguage")
                            .is_none_or(|l| l.split(',').any(|l| l.trim().starts_with("en")))
                });
                if let Some(chosen) = chosen {
                    self.node(chosen, &look, &mut inner, depth + 1)?;
                }
            }
            "svg" => {
                let side = |name, whole| own.length(name, &look, whole);
                let at = Size::new(
                    side("x", look.view.w).unwrap_or(0.0),
                    side("y", look.view.h).unwrap_or(0.0),
                );
                let size = Size::new(
                    side("width", look.view.w).unwrap_or(look.view.w),
                    side("height", look.view.h).unwrap_or(look.view.h),
                );
                self.view(node, &own, &look, at, size, false, &mut inner, depth)?;
            }
            "use" => self.used(&own, &look, &mut inner, depth)?,
            "image" => self.image(&own, &look, &mut inner)?,
            "text" => self.text(node, &own, &look, &mut inner, depth)?,
            "foreignObject" => {
                self.note("has parts written in HTML, which are left out");
            }
            _ => {
                if let Some(path) = self.outline(name, &own, &look)? {
                    let open = matches!(name, "path" | "line" | "polyline" | "polygon");
                    let look = with_length(&path, &own, &look);
                    self.shape(path, &look, open, &mut inner, depth)?;
                }
            }
        }
        if by_itself(&own) {
            ts = self.moved(&own, &look, measure(&inner));
        }
        self.finish(inner, &own, &look, ts, out, depth)
    }

    /// Draws what another element is.
    fn used(
        &mut self,
        own: &Own<'a, 'i>,
        look: &Look,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        let Some(name) = href(own.node) else {
            return Ok(());
        };
        let Some(target) = name
            .strip_prefix('#')
            .and_then(|n| self.ids.get(n))
            .copied()
        else {
            self.note(format!(
                "uses \"{}\", which it does not have",
                name.chars().take(40).collect::<String>()
            ));
            return Ok(());
        };
        let at = Size::new(
            own.length("x", look, look.view.w).unwrap_or(0.0),
            own.length("y", look, look.view.h).unwrap_or(0.0),
        );
        let mut look = look.clone();
        look.context = Some(look.as_context());
        let look = &look;
        self.within(target, |this| {
            let kind = tag(target);
            let mut moved = Frame::new(look.view);
            if !matches!(kind, Some("symbol" | "svg")) {
                this.node(target, look, &mut moved, depth + 1)?;
                put(out, moved, Transform::translate(at.w, at.h), None, None);
                return Ok(());
            }
            this.count(depth)?;
            let its = this.own(target)?;
            if its.is_hidden() {
                return Ok(());
            }
            let mut look = this.look(look, &its);
            let mut ts = this.moved(&its, &look, None);
            if !ts.is_drawable() {
                return Ok(());
            }
            look.grain *= scale_of(ts);
            look.full = look.full.pre_concat(straight(ts));
            let side = |name: &str, whole: f64| {
                own.length(name, &look, whole)
                    .or_else(|| its.length(name, &look, whole))
                    .unwrap_or(whole)
            };
            let size = Size::new(side("width", look.view.w), side("height", look.view.h));
            // Its own place counts within the place of the copy.
            let place = |name: &str, whole: f64| its.length(name, &look, whole).unwrap_or(0.0);
            let inside = Size::new(place("x", look.view.w), place("y", look.view.h));
            let mut inner = Frame::new(look.view);
            this.view(
                target,
                &its,
                &look,
                inside,
                size,
                false,
                &mut inner,
                depth + 1,
            )?;
            if by_itself(&its) {
                ts = this.moved(&its, &look, measure(&inner));
            }
            this.finish(inner, &its, &look, ts, &mut moved, depth)?;
            put(out, moved, Transform::translate(at.w, at.h), None, None);
            Ok(())
        })?;
        Ok(())
    }

    /// Draws a picture within the drawing.
    fn image(&mut self, own: &Own, look: &Look, out: &mut Frame) -> Result<()> {
        let Some(src) = href(own.node) else {
            return Ok(());
        };
        if !look.visible {
            return Ok(());
        }
        let picture = match self.engine.picture(src) {
            Ok(picture) => picture,
            Err(Error::Image(e)) => {
                self.note(format!("has a picture that is left out: {e}"));
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let natural = picture.natural();
        let x = own.length("x", look, look.view.w).unwrap_or(0.0);
        let y = own.length("y", look, look.view.h).unwrap_or(0.0);
        let side = |name: &str, whole: f64| own.length(name, look, whole);
        let size = match (side("width", look.view.w), side("height", look.view.h)) {
            (Some(w), Some(h)) => Size::new(w, h),
            (Some(w), None) => Size::new(w, w * natural.h / natural.w),
            (None, Some(h)) => Size::new(h * natural.w / natural.h, h),
            (None, None) => natural,
        };
        if !(size.w > 0.0 && size.h > 0.0) {
            return Ok(());
        }
        let ts = fitted(
            own.node.attribute("preserveAspectRatio"),
            Point::ZERO,
            natural,
            size,
        );
        let item = Item::picture(ImageItem {
            picture,
            size: Size::new(natural.w * ts.sx, natural.h * ts.sy),
            smooth: look.smooth,
            alt: None,
        });
        let mut inner = Frame::new(size);
        inner.push(Point::new(ts.tx, ts.ty), item);
        let over = natural.w * ts.sx > size.w + 1e-6 || natural.h * ts.sy > size.h + 1e-6;
        let clip = over.then(|| rect_path(size));
        put(out, inner, Transform::translate(x, y), clip, None);
        Ok(())
    }

    /// The outline of a basic shape.
    fn outline(&mut self, name: &str, own: &Own, look: &Look) -> Result<Option<Vec<PathItem>>> {
        let (w, h, d) = (look.view.w, look.view.h, look.diagonal());
        let side = |name: &str, whole: f64| own.length(name, look, whole);
        let path = match name {
            "path" => {
                let text = own.node.attribute("d").unwrap_or("");
                self.engine.ticks(text.len() / 4096)?;
                let (path, error) = curve::read_svg_path(text);
                if error.is_some() && !text.trim().is_empty() {
                    self.note("has a damaged outline; it is drawn up to the mistake");
                }
                path
            }
            "rect" => {
                let size = Size::new(
                    side("width", w).unwrap_or(0.0),
                    side("height", h).unwrap_or(0.0),
                );
                if !(size.w > 0.0 && size.h > 0.0) {
                    return Ok(None);
                }
                let (rx, ry) = (
                    side("rx", w).filter(|v| *v >= 0.0),
                    side("ry", h).filter(|v| *v >= 0.0),
                );
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                let (rx, ry) = (rx.min(size.w / 2.0), ry.min(size.h / 2.0));
                let mut path = if rx > 0.0 && ry > 0.0 {
                    // Round corners in a box that is stretched to the size.
                    let tall = Size::new(size.w, size.h * rx / ry);
                    let mut path = rounded_rect_path(tall, Corners::splat(rx));
                    curve::stretch(&mut path, 1.0, ry / rx);
                    path
                } else {
                    rect_path(size)
                };
                let at = Point::new(side("x", w).unwrap_or(0.0), side("y", h).unwrap_or(0.0));
                curve::shift(&mut path, at);
                path
            }
            "circle" | "ellipse" => {
                let (rx, ry) = if name == "circle" {
                    let r = side("r", d).unwrap_or(0.0);
                    (r, r)
                } else {
                    let (rx, ry) = (side("rx", w), side("ry", h));
                    (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
                };
                if !(rx > 0.0 && ry > 0.0) {
                    return Ok(None);
                }
                let mut path = ellipse_path(Size::new(2.0 * rx, 2.0 * ry));
                // In a drawing it begins at the right, which dashes show.
                if let Some(first) = path.first_mut() {
                    *first = PathItem::Move(Point::new(2.0 * rx, ry));
                }
                if let Some(curves) = path.get_mut(1..5) {
                    curves.rotate_left(2);
                }
                let c = Point::new(side("cx", w).unwrap_or(0.0), side("cy", h).unwrap_or(0.0));
                curve::shift(&mut path, Point::new(c.x - rx, c.y - ry));
                path
            }
            "line" => {
                let at = |name: &str, whole: f64| side(name, whole).unwrap_or(0.0);
                vec![
                    PathItem::Move(Point::new(at("x1", w), at("y1", h))),
                    PathItem::Line(Point::new(at("x2", w), at("y2", h))),
                ]
            }
            "polyline" | "polygon" => {
                let numbers = css::numbers(own.node.attribute("points").unwrap_or(""));
                let mut path: Vec<PathItem> = numbers
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .enumerate()
                    .map(|(i, [x, y])| {
                        let p = Point::new(*x, *y);
                        if i == 0 {
                            PathItem::Move(p)
                        } else {
                            PathItem::Line(p)
                        }
                    })
                    .collect();
                if name == "polygon" && !path.is_empty() {
                    path.push(PathItem::Close);
                }
                path
            }
            _ => return Ok(None),
        };
        self.pieces(path.len())?;
        Ok((path.len() > 1).then_some(path))
    }

    /// Draws an outline. `marked` says that it may have markers.
    fn shape(
        &mut self,
        path: Vec<PathItem>,
        look: &Look,
        marked: bool,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        if !look.visible {
            return Ok(());
        }
        let Some(bounds) = curve::bounds(&path) else {
            return Ok(());
        };
        let fill = self.ink(&look.fill, look.fill_opacity, bounds, look, depth)?;
        let stroke = self.stroke(look, bounds, depth)?;
        // Lines without a length are the dots of their ends. Not all that
        // show a PDF draw them, so that they become areas.
        let dots = match &stroke {
            Some(s) if s.cap != LineCap::Butt => dots(&path),
            _ => Vec::new(),
        };
        self.pieces(dots.len() * 6)?;
        let apart = look.fixed || !dots.is_empty() || look.stroke_first;
        let shape = |path: Vec<PathItem>, fill: Option<Paint>, stroke: Option<Stroke>| {
            Item::Shape(Shape {
                path,
                fill,
                even_odd: look.even_odd,
                stroke: stroke.map(Box::new),
            })
        };
        match (fill, stroke) {
            (fill, Some(stroke)) if apart => {
                let mut lines = Frame::new(look.view);
                let ts = if look.fixed {
                    look.full
                } else {
                    Transform::IDENTITY
                };
                let back = ts.invert();
                if let Some(back) = back.filter(|b| b.is_drawable()) {
                    self.lines(&path, &dots, stroke, ts, back, &mut lines)?;
                }
                let area = fill.map(|fill| shape(path.clone(), Some(fill), None));
                if look.stroke_first {
                    out.items.append(&mut lines.items);
                }
                out.items.extend(area.map(|a| (Point::ZERO, a)));
                out.items.append(&mut lines.items);
            }
            (None, None) => {}
            (fill, stroke) => out.push(Point::ZERO, shape(path.clone(), fill, stroke)),
        }
        if marked && look.markers.iter().any(Option::is_some) {
            self.markers(&path, look, out, depth)?;
        }
        Ok(())
    }

    /// Draws the line of an outline without its area. `ts` leads to where the
    /// line has its width, and `back` from there.
    fn lines(
        &mut self,
        path: &[PathItem],
        dots: &[(usize, usize, Point)],
        mut stroke: Stroke,
        ts: Transform,
        back: Transform,
        out: &mut Frame,
    ) -> Result<()> {
        if let Paint::Placed(p) = &mut stroke.paint {
            let mut moved = (**p).clone();
            moved.ts = ts.pre_concat(moved.ts);
            *p = Arc::new(moved);
        }
        let mut inner = Frame::new(out.size);
        let mut rest = Vec::with_capacity(path.len());
        let mut from = 0;
        for (a, b, _) in dots {
            rest.extend_from_slice(&path[from..*a]);
            from = *b;
        }
        rest.extend_from_slice(&path[from..]);
        apply(&mut rest, ts);
        let w = stroke.thickness;
        for (i, (.., at)) in dots.iter().enumerate() {
            if i % 64 == 63 {
                self.engine.tick()?;
            }
            let side = Size::new(w, w);
            let mut path = if stroke.cap == LineCap::Round {
                ellipse_path(side)
            } else {
                rect_path(side)
            };
            let at = ts.apply(*at);
            curve::shift(&mut path, Point::new(at.x - w / 2.0, at.y - w / 2.0));
            inner.push(
                Point::ZERO,
                Item::Shape(Shape {
                    path,
                    fill: Some(stroke.paint.clone()),
                    even_odd: false,
                    stroke: None,
                }),
            );
        }
        if rest.len() > 1 {
            inner.push(
                Point::ZERO,
                Item::Shape(Shape {
                    path: rest,
                    fill: None,
                    even_odd: false,
                    stroke: Some(Box::new(stroke)),
                }),
            );
        }
        put(out, inner, back, None, None);
        Ok(())
    }

    fn stroke(
        &mut self,
        look: &Look,
        bounds: (Point, Point),
        depth: usize,
    ) -> Result<Option<Stroke>> {
        if look.width <= 0.0 {
            return Ok(None);
        }
        let paint = self.ink(&look.stroke, look.stroke_opacity, bounds, look, depth)?;
        Ok(paint.map(|paint| Stroke {
            paint,
            thickness: look.width,
            cap: look.cap,
            join: look.join,
            dash: (!look.dash.is_empty()).then(|| (look.dash.to_vec(), look.dash_offset)),
            miter_limit: look.miter,
        }))
    }

    /// Draws the markers of an outline at its corners.
    fn markers(
        &mut self,
        path: &[PathItem],
        look: &Look,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        let corners = corners(path);
        let last = corners.len().saturating_sub(1);
        for (kind, name) in look.markers.iter().enumerate() {
            let Some(node) = name.as_ref().and_then(|n| self.ids.get(&**n)).copied() else {
                continue;
            };
            if tag(node) != Some("marker") {
                continue;
            }
            let own = self.own(node)?;
            let mut its = self.look_there(node, look.view)?;
            its.context = Some(look.as_context());
            let get = |name: &str, whole: f64| own.length(name, &its, whole);
            let size = Size::new(
                get("markerWidth", its.view.w).unwrap_or(3.0),
                get("markerHeight", its.view.h).unwrap_or(3.0),
            );
            if !(size.w > 0.0 && size.h > 0.0) {
                continue;
            }
            let scale = if own.get("markerUnits") == Some("userSpaceOnUse") {
                1.0
            } else {
                look.width
            };
            let frame = view_box(node);
            let fit = frame.map_or(Transform::IDENTITY, |(corner, frame)| {
                fitted(node.attribute("preserveAspectRatio"), corner, frame, size)
            });
            let view = frame.map_or(size, |f| f.1);
            let place = |name: &str, side: f64| match own.get(name) {
                Some("left" | "top") | None => 0.0,
                Some("center") => side / 2.0,
                Some("right" | "bottom") => side,
                Some(v) => css::length(v, its.type_.size, side).unwrap_or(0.0),
            };
            let point = fit.apply(Point::new(place("refX", view.w), place("refY", view.h)));
            // It is drawn once and then copied.
            let drawn = self.within(node, |this| {
                let mut inner = Frame::new(size);
                let visible = matches!(own.get("overflow"), Some("visible" | "auto"));
                this.view(
                    node,
                    &own,
                    &its,
                    Size::ZERO,
                    size,
                    visible,
                    &mut inner,
                    depth + 1,
                )?;
                Ok(inner)
            })?;
            let Some(drawn) = drawn.filter(|d| !d.is_empty()) else {
                continue;
            };
            let parts = drawn.weight() / std::mem::size_of::<PathItem>() + 1;
            let chosen = match kind {
                0 => 0..1.min(corners.len()),
                1 => 1.min(last)..last,
                _ => last..corners.len(),
            };
            for (i, (at, angle)) in corners[chosen].iter().enumerate() {
                self.count(depth)?;
                self.pieces(parts)?;
                let turn = match own.get("orient") {
                    Some("auto") => *angle,
                    Some("auto-start-reverse") if kind == 0 && i == 0 => {
                        angle + std::f64::consts::PI
                    }
                    Some("auto-start-reverse") => *angle,
                    Some(v) => css::number(v).map_or(0.0, |(v, rest)| match rest.trim() {
                        "rad" => v,
                        "turn" => v * std::f64::consts::TAU,
                        "grad" => (v * 0.9).to_radians(),
                        _ => v.to_radians(),
                    }),
                    None => 0.0,
                };
                let ts = Transform::translate(at.x, at.y)
                    .pre_concat(Transform::rotate(crate::geom::Angle(turn.to_degrees())))
                    .pre_concat(Transform::scale(scale, scale))
                    .pre_concat(Transform::translate(-point.x, -point.y));
                put(out, drawn.clone(), ts, None, None);
            }
        }
        Ok(())
    }

    /// Cuts off, masks, fades and moves what an element draws, as its
    /// properties say, and adds it to what is there.
    fn finish(
        &mut self,
        mut inner: Frame,
        own: &Own,
        look: &Look,
        ts: Transform,
        out: &mut Frame,
        depth: usize,
    ) -> Result<()> {
        if inner.is_empty() || !ts.is_drawable() {
            return Ok(());
        }
        let mut effect = Effect::default();
        if let Some(v) = own.read("opacity", css::share) {
            effect.opacity = v;
        }
        if let Some(v) = own.get("mix-blend-mode") {
            match Mix::ALL.iter().find(|(_, name)| *name == v) {
                Some((mix, _)) => {
                    effect.mix = *mix;
                    self.mixed |= *mix != Mix::Normal;
                }
                None => self.note("mixes colours in a way that is not known"),
            }
        }
        effect.isolated = own.get("isolation") == Some("isolate");
        if effect.opacity <= 0.0 {
            return Ok(());
        }
        let clip = own.get("clip-path").filter(|v| *v != "none");
        let mask = own.get("mask").filter(|v| *v != "none");
        // Measured at most once; large groups take a while.
        let filter = own.get("filter").filter(|v| *v != "none");
        let box_of = if clip.is_some() || mask.is_some() || filter.is_some() {
            measure(&inner)
        } else {
            None
        };
        let box_of = box_of.unwrap_or((Point::ZERO, Point::ZERO));
        if let Some(filter) = filter {
            match self.filter(filter, inner, box_of, look)? {
                Some(done) => inner = done,
                None => return Ok(()),
            }
        }
        if let Some(node) = mask.and_then(|m| self.named(m))
            && tag(node) == Some("mask")
        {
            effect.mask = self.mask(node, box_of, look, depth)?;
            if effect.mask.is_none() {
                return Ok(());
            }
        }
        // One area in one colour is faded without a layer of its own.
        if effect.mask.is_none()
            && effect.mix == Mix::Normal
            && effect.opacity < 1.0
            && let [(_, Item::Shape(shape))] = inner.items.as_mut_slice()
            && let (Some(Paint::Solid(c)), None) | (None, Some(Paint::Solid(c))) = (
                shape.fill.as_mut(),
                shape.stroke.as_mut().map(|s| &mut s.paint),
            )
        {
            *c = c.with_alpha(c.alpha() * effect.opacity as f32);
            effect.opacity = 1.0;
        }
        if effect.is_layer() {
            let mut layer = Frame::new(inner.size);
            put(&mut layer, inner, Transform::IDENTITY, None, Some(effect));
            inner = layer;
        }
        if let Some(text) = clip {
            match self.named(text) {
                Some(node) if tag(node) == Some("clipPath") => {
                    let Some(cut) = self.clips(node, box_of, look, depth)? else {
                        return Ok(());
                    };
                    inner = cut.apply(inner);
                }
                Some(_) => {}
                None if url(text).is_none() => {
                    self.note("cuts off with basic shapes of CSS, which is left out");
                }
                None => {}
            }
        }
        put(out, inner, ts, None, None);
        Ok(())
    }

    /// How an element is moved, turned or scaled. `bounds` is the box around
    /// what it draws, as far as that is known.
    fn moved(&mut self, own: &Own, look: &Look, bounds: Option<(Point, Point)>) -> Transform {
        let Some(text) = own.get("transform") else {
            return Transform::IDENTITY;
        };
        let em = look.type_.size;
        // Percentages and the middle refer to the element or to the drawing.
        let (corner, whole) = match bounds.filter(|_| by_itself(own)) {
            Some((a, b)) => (a, Size::new(b.x - a.x, b.y - a.y)),
            None => (Point::ZERO, look.view),
        };
        let Some(ts) = own.read("transform", |t| css::transform(t, em, whole)) else {
            if !text.is_empty() {
                self.note("has a transformation that is not known; it is left out");
            }
            return Transform::IDENTITY;
        };
        let mut about = corner;
        if let Some(origin) = own.get("transform-origin") {
            let side = |v: Option<&str>, whole: f64| match v {
                Some("left" | "top") => 0.0,
                Some("right" | "bottom") => whole,
                Some("center") | None => whole / 2.0,
                Some(v) => css::length(v, em, whole).unwrap_or(0.0),
            };
            let mut parts = origin.split_ascii_whitespace();
            let (mut x, mut y) = (parts.next(), parts.next());
            if matches!(x, Some("top" | "bottom")) || matches!(y, Some("left" | "right")) {
                (x, y) = (y, x);
            }
            about = corner + Point::new(side(x, whole.w), side(y, whole.h));
        }
        Transform::translate(about.x, about.y)
            .pre_concat(ts)
            .pre_concat(Transform::translate(-about.x, -about.y))
    }

    /// What something is cut off at. `None` if nothing is left.
    fn clips(
        &mut self,
        node: Node<'a, 'i>,
        bounds: (Point, Point),
        look: &Look,
        depth: usize,
    ) -> Result<Option<Cut>> {
        self.count(depth)?;
        let found = self.within(node, |this| {
            let own = this.own(node)?;
            let its = this.look_there(node, look.view)?;
            let mut base = this.moved(&own, &its, None);
            if own.get("clipPathUnits") == Some("objectBoundingBox") {
                base = base.pre_concat(box_transform(bounds));
            }
            let mut parts: Vec<Part> = Vec::new();
            for child in node.children() {
                this.clip_part(child, &its, base, &mut parts, depth + 1)?;
            }
            let mut out = Cut::default();
            if let Some(text) = own.get("clip-path").filter(|v| *v != "none")
                && let Some(other) = this.named(text)
                && tag(other) == Some("clipPath")
            {
                match this.clips(other, bounds, look, depth + 1)? {
                    Some(more) => out = more,
                    None => return Ok(None),
                }
            }
            match parts.as_mut_slice() {
                [] => return Ok(None),
                [Part::Outline(path, even_odd)] => {
                    out.outlines.push((std::mem::take(path), *even_odd));
                }
                parts if parts.iter().all(|p| matches!(p, Part::Outline(_, false))) => {
                    // Outlines that run in the same direction do not cancel
                    // out.
                    let mut all = Vec::new();
                    for part in parts {
                        if let Part::Outline(path, _) = part {
                            if area(path) >= 0.0 {
                                all.append(path);
                            } else {
                                all.append(&mut reversed(path));
                            }
                        }
                    }
                    out.outlines.push((all, false));
                }
                // Outlines with holes, or cut off themselves, cannot become
                // one; what they cover together is a mask.
                _ => {
                    let mut frame = Frame::new(look.view);
                    for mut part in parts {
                        part.draw(&mut frame);
                    }
                    out.masks.push(frame);
                }
            }
            Ok(Some(out))
        })?;
        // What contains itself is as if it were not there.
        Ok(found.unwrap_or_else(|| Some(Cut::default())))
    }

    fn clip_part(
        &mut self,
        node: Node<'a, 'i>,
        outer: &Look,
        base: Transform,
        out: &mut Vec<Part>,
        depth: usize,
    ) -> Result<()> {
        let Some(name) = tag(node) else {
            return Ok(());
        };
        self.count(depth)?;
        let own = self.own(node)?;
        let look = self.look(outer, &own);
        if own.is_hidden() || !look.visible {
            return Ok(());
        }
        // The parts in the coordinates of this element.
        let mut parts: Vec<Part> = Vec::new();
        match name {
            "use" => {
                let target = href(node)
                    .and_then(|n| n.strip_prefix('#'))
                    .and_then(|n| self.ids.get(n))
                    .copied();
                if let Some(target) = target {
                    let at = |n: &str, whole: f64| own.length(n, &look, whole).unwrap_or(0.0);
                    let at = Transform::translate(at("x", look.view.w), at("y", look.view.h));
                    self.within(target, |this| {
                        this.clip_part(target, &look, at, &mut parts, depth + 1)
                    })?;
                }
            }
            "text" => {
                let mut frame = Frame::new(look.view);
                self.text(node, &own, &look, &mut frame, depth)?;
                let mut path = Vec::new();
                self.letters(&frame, Transform::IDENTITY, &mut path, 0)?;
                if !path.is_empty() {
                    parts.push(Part::Outline(path, false));
                }
            }
            _ => {
                if let Some(path) = self.outline(name, &own, &look)? {
                    parts.push(Part::Outline(path, look.clip_even_odd));
                }
            }
        }
        if parts.is_empty() {
            return Ok(());
        }
        let clip = own.get("clip-path").filter(|v| *v != "none");
        let bounds = (clip.is_some() || by_itself(&own)).then(|| {
            let mut frame = Frame::new(look.view);
            for part in &mut parts {
                part.clone().draw(&mut frame);
            }
            measure(&frame)
        });
        let bounds = bounds.flatten();
        if let Some(clip) = clip
            && let Some(other) = self.named(clip)
            && tag(other) == Some("clipPath")
        {
            let whole = bounds.unwrap_or((Point::ZERO, Point::ZERO));
            match self.clips(other, whole, &look, depth + 1)? {
                Some(cut) => parts = vec![Part::Cut(parts, Box::new(cut))],
                None => return Ok(()),
            }
        }
        let ts = base.pre_concat(self.moved(&own, &look, bounds));
        for mut part in parts {
            part.shift(ts);
            out.push(part);
        }
        Ok(())
    }

    /// The outlines of all letters in a frame.
    fn letters(
        &mut self,
        frame: &Frame,
        ts: Transform,
        out: &mut Vec<PathItem>,
        depth: usize,
    ) -> Result<()> {
        for (pos, item) in &frame.items {
            match item {
                Item::Text(run) => {
                    for (id, pen) in crate::export::draw::pens(run) {
                        let mut path = self.engine.outline(&run.font, id).to_vec();
                        self.pieces(path.len())?;
                        let at = Transform::translate(pos.x + pen.x, pos.y + pen.y)
                            .pre_concat(Transform::scale(run.size, run.size));
                        apply(&mut path, ts.pre_concat(at));
                        out.extend(path);
                    }
                }
                Item::Group(g) if depth < 32 => {
                    let at = Transform::translate(pos.x, pos.y).pre_concat(g.transform);
                    self.letters(&g.frame, ts.pre_concat(at), out, depth + 1)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn mask(
        &mut self,
        node: Node<'a, 'i>,
        bounds: (Point, Point),
        look: &Look,
        depth: usize,
    ) -> Result<Option<Mask>> {
        self.count(depth)?;
        let frame = self.within(node, |this| {
            let own = this.own(node)?;
            let its = this.look_there(node, look.view)?;
            let (at, size) = region(&own, "maskUnits", &its, bounds, true);
            if !(size.w > 0.0 && size.h > 0.0) {
                return Ok(None);
            }
            let mut inner = Frame::new(look.view);
            for child in node.children() {
                this.node(child, &its, &mut inner, depth + 1)?;
            }
            let ts = if own.get("maskContentUnits") == Some("objectBoundingBox") {
                box_transform(bounds)
            } else {
                Transform::IDENTITY
            };
            if inner.is_empty() || !ts.is_drawable() {
                return Ok(None);
            }
            let mut placed = Frame::new(look.view);
            put(&mut placed, inner, ts, None, None);
            let mut edge = rect_path(size);
            curve::shift(&mut edge, at);
            let mut cut = Frame::new(look.view);
            put(&mut cut, placed, Transform::IDENTITY, Some(edge), None);
            let alpha = own.get("mask-type") == Some("alpha");
            Ok(Some(Mask {
                frame: Arc::new(cut),
                alpha,
            }))
        })?;
        Ok(frame.flatten())
    }
}

/// What something is cut off at: outlines and masks, each of them in turn.
#[derive(Debug, Clone, Default)]
struct Cut {
    outlines: Vec<Outline>,
    masks: Vec<Frame>,
}

impl Cut {
    /// Cuts off what a frame draws.
    fn apply(self, mut inner: Frame) -> Frame {
        for (path, even_odd) in self.outlines {
            let effect = even_odd.then(|| Effect {
                even_odd,
                ..Effect::default()
            });
            let mut cut = Frame::new(inner.size);
            put(&mut cut, inner, Transform::IDENTITY, Some(path), effect);
            inner = cut;
        }
        for frame in self.masks {
            let effect = Effect {
                mask: Some(Mask {
                    frame: Arc::new(frame),
                    alpha: true,
                }),
                ..Effect::default()
            };
            let mut cut = Frame::new(inner.size);
            put(&mut cut, inner, Transform::IDENTITY, None, Some(effect));
            inner = cut;
        }
        inner
    }
}

/// A part of what something is cut off at.
#[derive(Debug, Clone)]
enum Part {
    Outline(Vec<PathItem>, bool),
    /// Parts that are cut off themselves.
    Cut(Vec<Self>, Box<Cut>),
}

impl Part {
    /// Moves the part.
    fn shift(&mut self, ts: Transform) {
        match self {
            Self::Outline(path, _) => apply(path, ts),
            Self::Cut(parts, cut) => {
                for part in parts {
                    part.shift(ts);
                }
                for (path, _) in &mut cut.outlines {
                    apply(path, ts);
                }
                for frame in &mut cut.masks {
                    let mut moved = Frame::new(frame.size);
                    put(&mut moved, std::mem::take(frame), ts, None, None);
                    *frame = moved;
                }
            }
        }
    }

    /// Draws the area it covers.
    fn draw(&mut self, out: &mut Frame) {
        match self {
            Self::Outline(path, even_odd) => out.push(
                Point::ZERO,
                Item::Shape(Shape {
                    path: std::mem::take(path),
                    fill: Some(Paint::Solid(Color::BLACK)),
                    even_odd: *even_odd,
                    stroke: None,
                }),
            ),
            Self::Cut(parts, cut) => {
                let mut inner = Frame::new(out.size);
                for part in parts {
                    part.draw(&mut inner);
                }
                let inner = std::mem::take(&mut **cut).apply(inner);
                put(out, inner, Transform::IDENTITY, None, None);
            }
        }
    }
}

/// Whether an element is turned and scaled about its own box.
fn by_itself(own: &Own) -> bool {
    matches!(
        own.get("transform-box"),
        Some("fill-box" | "content-box" | "stroke-box" | "border-box")
    )
}

/// A transformation without where it moves things to.
fn straight(ts: Transform) -> Transform {
    Transform {
        tx: 0.0,
        ty: 0.0,
        ..ts
    }
}

/// The parts of an outline that go nowhere, such as `M 5 5 h 0`: from which
/// item to which, and their place.
fn dots(path: &[PathItem]) -> Vec<(usize, usize, Point)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(PathItem::Move(at)) = path.get(from).copied() {
        let same = |p: &Point| (p.x - at.x).abs() < 1e-9 && (p.y - at.y).abs() < 1e-9;
        let to = path[from + 1..]
            .iter()
            .position(|i| matches!(i, PathItem::Move(_)))
            .map_or(path.len(), |n| from + 1 + n);
        let still = path[from + 1..to].iter().all(|i| match i {
            PathItem::Move(p) | PathItem::Line(p) => same(p),
            PathItem::Cubic(a, b, c) => same(a) && same(b) && same(c),
            PathItem::Close => true,
        });
        if still && to > from + 1 {
            out.push((from, to, at));
        }
        from = to;
    }
    out
}

/// The area of a mask or pattern: where it begins and its size.
fn region(
    own: &Own,
    units: &str,
    look: &Look,
    bounds: (Point, Point),
    is_mask: bool,
) -> (Point, Size) {
    let names = ["x", "y", "width", "height"];
    let usual = if is_mask {
        [-0.1, -0.1, 1.2, 1.2]
    } else {
        [0.0; 4]
    };
    let (w, h) = (bounds.1.x - bounds.0.x, bounds.1.y - bounds.0.y);
    if own.node.attribute(units) == Some("userSpaceOnUse") {
        let wholes = [look.view.w, look.view.h, look.view.w, look.view.h];
        let [x, y, w, h] = std::array::from_fn(|i| {
            own.length(names[i], look, wholes[i])
                .unwrap_or(usual[i] * wholes[i])
        });
        return (Point::new(x, y), Size::new(w, h));
    }
    let v: [f64; 4] = std::array::from_fn(|i| {
        own.length(names[i], look, 1.0)
            .unwrap_or(usual[i])
            .clamp(-1.0e4, 1.0e4)
    });
    (
        Point::new(bounds.0.x + v[0] * w, bounds.0.y + v[1] * h),
        Size::new(v[2] * w, v[3] * h),
    )
}

/// Leads from a square with sides of 1 to a box.
fn box_transform((a, b): (Point, Point)) -> Transform {
    Transform::translate(a.x, a.y).pre_concat(Transform::scale(b.x - a.x, b.y - a.y))
}

/// The dashes as they are meant if a drawing says how long an outline is.
fn with_length<'l>(path: &[PathItem], own: &Own, look: &'l Look) -> std::borrow::Cow<'l, Look> {
    use std::borrow::Cow;
    let told = own.node.attribute("pathLength").map(str::trim);
    let told = told.and_then(|v| v.parse::<f64>().ok());
    let Some(told) = told.filter(|v| *v > 0.0 && !look.dash.is_empty()) else {
        return Cow::Borrowed(look);
    };
    let scale = curve::length(path) / told;
    if !(scale.is_finite() && scale > 0.0) {
        return Cow::Borrowed(look);
    }
    let mut look = look.clone();
    look.dash = look.dash.iter().map(|v| v * scale).collect();
    look.dash_offset *= scale;
    Cow::Owned(look)
}

/// The lengths of dashes and gaps; empty for a line without any.
fn dashes(text: &str, em: f64, whole: f64) -> Rc<[f64]> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((v, after)) = css::length_at(
        rest.trim_start_matches([',', ' ', '\t', '\n', '\r']),
        em,
        whole,
    ) {
        if v < 0.0 || out.len() >= 64 {
            return Rc::from([]);
        }
        out.push(v);
        rest = after;
    }
    if out.iter().sum::<f64>() <= 0.0 {
        return Rc::from([]);
    }
    if out.len() % 2 == 1 {
        out.extend_from_within(..);
    }
    out.into()
}

/// The corner and size of the part of a drawing that is shown.
fn view_box(node: Node) -> Option<(Point, Size)> {
    let v = css::numbers(node.attribute("viewBox")?);
    match v.as_slice() {
        [x, y, w, h] if *w > 0.0 && *h > 0.0 => Some((Point::new(*x, *y), Size::new(*w, *h))),
        _ => None,
    }
}

/// How content with a corner and a size comes into an area, by the rule of
/// `preserveAspectRatio`.
fn fitted(rule: Option<&str>, corner: Point, from: Size, to: Size) -> Transform {
    let rule = rule.unwrap_or("").trim();
    let (sx, sy) = (to.w / from.w, to.h / from.h);
    let back = Transform::translate(-corner.x, -corner.y);
    if rule.starts_with("none") {
        return Transform::scale(sx, sy).pre_concat(back);
    }
    let s = if rule.ends_with("slice") {
        sx.max(sy)
    } else {
        sx.min(sy)
    };
    let part = |low: &str, high: &str| {
        if rule.contains(low) {
            0.0
        } else if rule.contains(high) {
            1.0
        } else {
            0.5
        }
    };
    Transform::translate(
        (to.w - from.w * s) * part("xMin", "xMax"),
        (to.h - from.h * s) * part("YMin", "YMax"),
    )
    .pre_concat(Transform::scale(s, s))
    .pre_concat(back)
}

/// Adds a frame to another one, without a group where none is needed.
fn put(
    out: &mut Frame,
    inner: Frame,
    transform: Transform,
    clip: Option<Vec<PathItem>>,
    effect: Option<Effect>,
) {
    if inner.is_empty() {
        return;
    }
    if transform.is_identity() && clip.is_none() && effect.is_none() {
        out.items.extend(inner.items);
        return;
    }
    out.push(
        Point::ZERO,
        Item::Group(Group {
            frame: inner,
            transform,
            clip,
            tags: Vec::new(),
            effect: effect.map(Box::new),
        }),
    );
}

/// How much larger things become.
fn scale_of(ts: Transform) -> f64 {
    (ts.sx * ts.sy - ts.kx * ts.ky).abs().sqrt()
}

/// Moves the points of an outline.
fn apply(path: &mut [PathItem], ts: Transform) {
    for item in path {
        match item {
            PathItem::Move(p) | PathItem::Line(p) => *p = ts.apply(*p),
            PathItem::Cubic(a, b, c) => {
                for p in [a, b, c] {
                    *p = ts.apply(*p);
                }
            }
            PathItem::Close => {}
        }
    }
}

/// The box around what a frame draws, without the width of lines.
fn measure(frame: &Frame) -> Option<(Point, Point)> {
    fn add(all: &mut Option<(Point, Point)>, ts: Transform, (a, b): (Point, Point)) {
        for p in [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)] {
            let p = ts.apply(p);
            let (low, high) = all.get_or_insert((p, p));
            *low = Point::new(low.x.min(p.x), low.y.min(p.y));
            *high = Point::new(high.x.max(p.x), high.y.max(p.y));
        }
    }
    fn walk(frame: &Frame, ts: Transform, all: &mut Option<(Point, Point)>) {
        for (pos, item) in &frame.items {
            let at = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                Item::Shape(s) => {
                    if let Some(b) = curve::bounds(&s.path) {
                        add(all, at, b);
                    }
                }
                Item::Text(run) => {
                    let (low, high) = (-0.9 * run.size, 0.25 * run.size);
                    add(
                        all,
                        at,
                        (Point::new(0.0, low), Point::new(run.width(), high)),
                    );
                }
                Item::Image(i) => {
                    add(all, at, (Point::ZERO, Point::new(i.size.w, i.size.h)));
                }
                // Not deeper than the elements.
                Item::Group(g) => walk(&g.frame, at.pre_concat(g.transform), all),
                _ => {}
            }
        }
    }
    let mut all = None;
    walk(frame, Transform::IDENTITY, &mut all);
    all
}

/// The area an outline encloses; negative if it runs the other way round.
fn area(path: &[PathItem]) -> f64 {
    let (mut sum, mut at, mut first) = (0.0, Point::ZERO, Point::ZERO);
    let mut to = |a: Point, b: Point| sum += a.x * b.y - b.x * a.y;
    for item in path {
        match *item {
            PathItem::Move(p) => {
                to(at, first);
                (at, first) = (p, p);
            }
            PathItem::Line(p) => {
                to(at, p);
                at = p;
            }
            PathItem::Cubic(a, b, c) => {
                to(at, a);
                to(a, b);
                to(b, c);
                at = c;
            }
            PathItem::Close => {
                to(at, first);
                at = first;
            }
        }
    }
    to(at, first);
    sum
}

/// The same outline run through backwards.
fn reversed(path: &[PathItem]) -> Vec<PathItem> {
    let mut out = Vec::with_capacity(path.len() + 1);
    let end = |item: &PathItem| match *item {
        PathItem::Move(p) | PathItem::Line(p) | PathItem::Cubic(_, _, p) => Some(p),
        PathItem::Close => None,
    };
    let mut ring: Vec<PathItem> = Vec::new();
    let mut flush = |ring: &mut Vec<PathItem>| {
        if let Some(last) = ring.last().and_then(end) {
            out.push(PathItem::Move(last));
            for i in (1..ring.len()).rev() {
                let Some(to) = end(&ring[i - 1]) else {
                    continue;
                };
                out.push(match ring[i] {
                    PathItem::Cubic(a, b, _) => PathItem::Cubic(b, a, to),
                    _ => PathItem::Line(to),
                });
            }
            out.push(PathItem::Close);
        }
        ring.clear();
    };
    for item in path {
        match item {
            PathItem::Move(_) => flush(&mut ring),
            PathItem::Close => {
                let first = ring.first().and_then(end);
                flush(&mut ring);
                // What follows without a move goes on from the first point.
                ring.extend(first.map(PathItem::Move));
                continue;
            }
            _ => {}
        }
        ring.push(*item);
    }
    if ring.len() > 1 {
        flush(&mut ring);
    }
    out
}

/// The corners of an outline with the directions markers point in there.
fn corners(path: &[PathItem]) -> Vec<(Point, f64)> {
    // Every corner with the directions of the lines before and after it.
    let mut all: Vec<(Point, Option<Point>, Option<Point>)> = Vec::new();
    let (mut at, mut first) = (Point::ZERO, 0);
    let way =
        |from: Point, to: &[Point]| to.iter().map(|p| *p - from).find(|d| d.x.hypot(d.y) > 1e-9);
    for item in path {
        let (to, leaves, comes) = match *item {
            PathItem::Move(p) => {
                first = all.len();
                all.push((p, None, None));
                at = p;
                continue;
            }
            PathItem::Line(p) => (p, way(at, &[p]), way(at, &[p])),
            PathItem::Cubic(a, b, c) => (
                c,
                way(at, &[a, b, c]),
                way(c, &[b, a, at]).map(|d| Point::ZERO - d),
            ),
            PathItem::Close => {
                let Some(start) = all.get(first).map(|c| c.0) else {
                    continue;
                };
                let d = way(at, &[start]);
                (start, d, d)
            }
        };
        if let Some(last) = all.last_mut() {
            last.2 = leaves;
        }
        all.push((to, comes, None));
        if *item == PathItem::Close {
            // Both ends of a closed outline are one corner.
            let next = all.get(first).and_then(|c| c.2);
            let n = all.len() - 1;
            all[n].2 = next;
            if let Some(start) = all.get_mut(first) {
                start.1 = comes;
            }
        }
        at = to;
    }
    all.into_iter()
        .map(|(p, a, b)| {
            let angle = |d: Point| d.y.atan2(d.x);
            let turn = match (a, b) {
                (Some(a), Some(b)) => {
                    let (a, b) = (angle(a), angle(b));
                    // The middle between both, the short way round.
                    let mut d = b - a;
                    while d > std::f64::consts::PI {
                        d -= std::f64::consts::TAU;
                    }
                    while d < -std::f64::consts::PI {
                        d += std::f64::consts::TAU;
                    }
                    a + d / 2.0
                }
                (Some(d), None) | (None, Some(d)) => angle(d),
                _ => 0.0,
            };
            (p, turn)
        })
        .collect()
}
