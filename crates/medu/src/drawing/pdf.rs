//! Reads pages of PDF files, so that they can stand in a document like
//! pictures.
//!
//! Nothing of the file is copied as it is. What its page draws is read and
//! drawn anew, so that scripts, links, forms, hidden layers, hidden words and
//! whatever else is in the file stay behind. Letters stay text where the file
//! brings a font that can be embedded again, and become outlines elsewhere.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use hayro_interpret::encode::EncodedShadingType;
use hayro_interpret::font::{Glyph as PdfGlyph, GlyphRun, OutlineGlyph};
use hayro_interpret::gradient::SvgGradientKind;
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::hayro_syntax::content::TypedIter;
use hayro_interpret::hayro_syntax::object::{
    Array, Dict, FromBytes, MaybeRef, Name, Object, Stream,
};
use hayro_interpret::hayro_syntax::page::Resources;
use hayro_interpret::kurbo::{self, Affine, BezPath, PathEl, Rect, Shape as _};
use hayro_interpret::pattern::{Pattern, ShadingPattern, TilingPattern};
use hayro_interpret::shading::ShadingType;
use hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, FillRule, Image,
    ImageData, ImageDrawProps, InterpreterCache, InterpreterSettings, InterpreterWarning, LumaData,
    MaskType, Paint as PdfPaint, RenderContent, SoftMask, StrokeProps, TransformExt, interpret,
    interpret_page,
};

use super::fields;
use super::watch::{Letterform, Mark, Watch, area_of_line};
use super::weigh::{Layers, Weigher};
use super::{MAX_DEPTH, MAX_DRAWN, MAX_PIECES, put};
use crate::font::Font;
use crate::frame::{
    Effect, Frame, Glyph, ImageItem, Item, Mask, Mix, PathItem, Shape, TextRun, rect_path,
};
use crate::geom::{Angle, Color, LineCap, LineJoin, Point, Size, Stroke, Transform};
use crate::image::{Drawing, FileBytes, ImageFormat, Picture};
use crate::layout::{Engine, Error, Result};
use crate::paint::{Paint, PaintBase, Placed, PlacedKind, Spread, Tile};

/// The most bytes all parts of a file may have once they are unpacked.
const MAX_UNPACKED: usize = 512 << 20;
/// The most bytes a part may have that is no picture.
pub const MAX_PART: usize = 32 << 20;
/// The most bytes of a program that computes colours. It runs once for each
/// pixel of a gradient.
pub const MAX_PROGRAM: usize = 16 << 10;
/// The most pixels of a gradient that has to be drawn as a picture.
const MAX_SHADE: f64 = 4.0e6;
/// What computing the colours of one may cost, in tenths of a microsecond.
const MAX_SHADING: f64 = 1.0e8;
/// What all gradients of a page may cost, in pixels of simple ones. Those that
/// come late on a page with very many are drawn coarser, and left out in the
/// end.
const MAX_SHADED: f64 = 8.0 * MAX_SHADE;
/// The most pieces of outlines on a page.
const MAX_OUTLINES: usize = MAX_PIECES / 2;
/// How often the pieces of a pattern may lie over each other.
const MAX_OVERLAPS: f64 = 1024.0;
/// The most corners of patches and triangles in such a gradient.
const MAX_MESH: usize = 50_000;

/// How thick a letter is at least that can be seen, in thousandths of its
/// size.
const THINNEST: f64 = 2.0;
/// The most letters that one sign stands for. There are some in Arabic that
/// stand for a whole sentence.
const MANY: usize = 20;

const WORDY: &str = "has a sign that stands for many letters, which may not be what it looks like";
const UNSEEN: &str = "has words that cannot be seen, which are left out";
const UNREADABLE: &str = "has a picture that cannot be read";
const TOO_MANY: &str = "has a picture with too many pixels, which is left out";

/// How a part of a file is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    Flate,
    RunLength,
    Lzw,
    Hex,
    Ascii85,
    Jpeg,
    Jpeg2000,
    Fax,
    Jbig2,
    /// One that changes nothing, or that is not known and passed over.
    Other,
}

/// The filters of a part, as the reader understood them. It does not give
/// them a name that could be used here, only one that can be written.
fn filters(stream: &Stream<'_>) -> Vec<Filter> {
    let names = stream.filters();
    let names = names.iter().map(|f| match format!("{f:?}").as_str() {
        "FlateDecode" => Filter::Flate,
        "RunLengthDecode" => Filter::RunLength,
        "LzwDecode" => Filter::Lzw,
        "AsciiHexDecode" => Filter::Hex,
        "Ascii85Decode" => Filter::Ascii85,
        "DctDecode" => Filter::Jpeg,
        "JpxDecode" => Filter::Jpeg2000,
        "CcittFaxDecode" => Filter::Fax,
        "Jbig2Decode" => Filter::Jbig2,
        _ => Filter::Other,
    });
    names.collect()
}

/// A PDF file that was opened.
pub struct Source(Pdf);

fn find(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let rest = data.get(from..)?;
    rest.windows(what.len())
        .position(|w| w == what)
        .map(|i| from + i)
}

/// What text of 85 letters, or of digits to the base of 16, stands for.
fn from_letters(data: &[u8], base85: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let each = if base85 { 5 } else { 2 };
    let (mut value, mut n) = (0_u32, 0);
    for b in data {
        let digit = match (base85, b) {
            (true, b'z') if n == 0 => {
                out.extend([0; 4]);
                continue;
            }
            (true, b'!'..=b'u') => u32::from(b - b'!'),
            (false, _) if b.is_ascii_hexdigit() => char::from(*b).to_digit(16).unwrap_or(0),
            _ if b.is_ascii_whitespace() => continue,
            _ => break,
        };
        value = value
            .wrapping_mul(if base85 { 85 } else { 16 })
            .wrapping_add(digit);
        n += 1;
        if n == each {
            let bytes = value.to_be_bytes();
            out.extend_from_slice(if base85 { &bytes } else { &bytes[3..] });
            (value, n) = (0, 0);
        }
    }
    // What is left at the end stands for a few bytes less.
    if base85 && n > 1 {
        for _ in n..5 {
            value = value.wrapping_mul(85).wrapping_add(84);
        }
        out.extend_from_slice(&value.to_be_bytes()[..n - 1]);
    } else if !base85 && n == 1 {
        out.push((value << 4) as u8);
    }
    out
}

/// How many bytes LZW makes of something.
fn lzw_length(data: &[u8], early: bool, limit: usize) -> Option<usize> {
    let mut lengths = vec![1_usize; 258];
    let (mut all, mut last) = (0_usize, None);
    let (mut bits, mut held) = (0_u32, 0_u32);
    let mut data = data.iter();
    loop {
        let wide = match lengths.len() + usize::from(early) {
            2048.. => 12,
            1024.. => 11,
            512.. => 10,
            _ => 9,
        };
        while held < wide {
            let Some(b) = data.next() else {
                return Some(all);
            };
            bits = bits << 8 | u32::from(*b);
            held += 8;
        }
        held -= wide;
        let code = (bits >> held) as usize & ((1 << wide) - 1);
        match (code, last) {
            (256, _) => {
                lengths.truncate(258);
                last = None;
                continue;
            }
            (257, _) => return Some(all),
            _ => {}
        }
        let grown = last.map(|n| n + 1);
        let n = match lengths.get(code) {
            Some(n) => *n,
            None => match grown {
                Some(n) if code == lengths.len() => n,
                _ => return Some(all),
            },
        };
        if let Some(n) = grown
            && lengths.len() < 4096
        {
            lengths.push(n);
        }
        last = Some(n);
        all += n;
        if all > limit {
            return None;
        }
    }
}

/// All values a setting has for the filters of a part.
fn settings(dict: &Dict<'_>, name: &str) -> Vec<u32> {
    let mut found = Vec::new();
    for key in ["DP", "DecodeParms"] {
        if let Some(one) = dict.get::<Dict<'_>>(key) {
            found.extend(one.get::<u32>(name));
        } else if let Some(all) = dict.get::<Array<'_>>(key) {
            found.extend(
                all.iter::<Object<'_>>()
                    .filter_map(|o| o.into_dict()?.get::<u32>(name)),
            );
        }
    }
    found
}

/// A number from the description of a picture.
fn side(stream: &Stream<'_>, long: &str, short: &str) -> u64 {
    let get = |key| stream.dict().get::<u32>(key).unwrap_or(0);
    u64::from(get(long).max(get(short)))
}

/// How many pixels are worked on until a scanned picture is read, or nothing if
/// that is too many. Its parts may lie over each other, and be made of parts of
/// parts, so that only reading it tells.
fn scan_work(stream: &Stream<'_>, data: &[u8]) -> Option<u64> {
    /// The reader asks whether it shall go on after so many pixels at the
    /// latest, and once for each part.
    const STEP: u64 = 1 << 16;
    let asked = Arc::new(AtomicU64::new(0));
    let count = asked.clone();
    let most = MAX_UNPACKED as u64 / STEP;
    let settings = hayro_jbig2::DecodeSettings {
        memory_limit: Some(MAX_UNPACKED / 2),
        cancel: Some(hayro_jbig2::CancelHandle::new(move || {
            count.fetch_add(1, Ordering::Relaxed) >= most
        })),
        ..Default::default()
    };
    let harmless = |e: &hayro_jbig2::DecodeError| {
        !matches!(
            e,
            hayro_jbig2::DecodeError::Cancelled | hayro_jbig2::DecodeError::MemoryLimitExceeded
        )
    };
    let shared = shared_scans(stream)?;
    // There is one place for what is shared. Whichever is used, all are tried.
    let mut globals = Vec::new();
    for part in &shared {
        let part = part.decoded_data().ok()?;
        match hayro_jbig2::Globals::new(&part, &settings) {
            Ok(g) => globals.push(Some(g)),
            Err(e) if harmless(&e) => {}
            Err(_) => return None,
        }
    }
    if globals.is_empty() {
        globals.push(None);
    }
    for globals in &globals {
        let page = hayro_jbig2::Page::new_embedded(data, globals.as_ref(), &settings);
        if let Err(e) = page.and_then(|p| p.decode())
            && !harmless(&e)
        {
            return None;
        }
    }
    Some(asked.load(Ordering::Relaxed) * STEP)
}

/// How many pixels a picture says to have within itself, whatever the
/// document says about it, and how many values each of them has. `try_it` reads
/// those whose description does not tell what they cost.
fn inner_pixels(stream: &Stream<'_>, data: &[u8], filter: Filter, try_it: bool) -> (u64, u64) {
    match filter {
        Filter::Fax => {
            let most = |name| settings(stream.dict(), name).into_iter().max();
            let columns = u64::from(most("Columns").unwrap_or(0).max(1728));
            let rows = match side(stream, "Height", "H") {
                0 => most("Rows").map_or(0, u64::from),
                rows => rows,
            };
            // Without a number there are as many rows as the data has, and
            // each of them has a bit at least.
            let rows = if rows == 0 {
                data.len() as u64 * 8
            } else {
                rows
            };
            (columns.saturating_mul(rows), 1)
        }
        Filter::Jbig2 => {
            let settings = hayro_jbig2::DecodeSettings::default();
            let page = hayro_jbig2::Page::new_embedded(data, None, &settings);
            let pixels = page.map_or(0, |p| u64::from(p.width()) * u64::from(p.height()));
            if try_it {
                // A small file may paint over its picture very often.
                let work = scan_work(stream, data);
                (pixels.max(work.map_or(u64::MAX, |w| w / 4)), 1)
            } else {
                (pixels, 1)
            }
        }
        Filter::Jpeg2000 => {
            // Looks at all that could be a beginning.
            let (mut most, mut at) = ((0, 1), 0);
            while let Some(i) = find(data, &[0xff, 0x4f, 0xff, 0x51], at) {
                at = i + 4;
                let Some(head) = data.get(i..i + 42) else {
                    break;
                };
                let number = |i: usize| {
                    u64::from(u32::from_be_bytes([
                        head[i],
                        head[i + 1],
                        head[i + 2],
                        head[i + 3],
                    ]))
                };
                let found = (
                    number(8) * number(12),
                    u64::from(u16::from_be_bytes([head[40], head[41]])).max(1),
                );
                if u128::from(found.0) * u128::from(found.1) > u128::from(most.0) * most.1 as u128 {
                    most = found;
                }
            }
            most
        }
        Filter::Jpeg => match crate::image::probe(data) {
            Ok((_, w, h, _)) => (u64::from(w) * u64::from(h), 4),
            Err(_) => (0, 4),
        },
        _ => (0, 1),
    }
}

/// What a part becomes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unpacked {
    pub bytes: usize,
    /// The pixels of a picture that was packed as one.
    pixels: u64,
}

/// How large a part is once it is unpacked, up to a limit.
pub fn unpacked(stream: &Stream<'_>, limit: usize) -> Option<Unpacked> {
    measured(stream, limit, true)
}

/// The same; scanned pictures are only tried if that is wanted.
fn measured(stream: &Stream<'_>, limit: usize, try_it: bool) -> Option<Unpacked> {
    let filters = filters(stream);
    grown(
        &stream.raw_data(),
        &filters,
        stream.dict(),
        Some((stream, try_it)),
        limit,
        None,
    )
}

/// How large something gets by some filters, up to a limit. Pictures are
/// measured if it is known what is said about them. What comes out is kept if
/// that is wanted.
fn grown(
    data: &[u8],
    filters: &[Filter],
    dict: &Dict<'_>,
    stream: Option<(&Stream<'_>, bool)>,
    limit: usize,
    keep: Option<&mut Vec<u8>>,
) -> Option<Unpacked> {
    let filters: Vec<Filter> = filters
        .iter()
        .copied()
        .filter(|f| *f != Filter::Other)
        .collect();
    // Nobody packs something more often.
    if filters.len() > 8 {
        return None;
    }
    let guessed = settings(dict, "Predictor").into_iter().any(|p| p > 1);
    let bytes = |bytes| (bytes <= limit).then_some(Unpacked { bytes, pixels: 0 });
    let mut now = Cow::Borrowed(data);
    for (i, filter) in filters.iter().enumerate() {
        let last = i + 1 == filters.len();
        if !last && guessed && matches!(filter, Filter::Flate | Filter::Lzw) {
            // What the next one gets is not what comes out here.
            return None;
        }
        let measure = last && keep.is_none();
        match filter {
            Filter::Flate if measure => return bytes(inflated(&now, limit, None)?),
            Filter::Flate => {
                let mut out = Vec::new();
                inflated(&now, limit, Some(&mut out))?;
                now = out.into();
            }
            Filter::Lzw if measure => {
                // There are two ways to read it, and either may be meant.
                let most = lzw_length(&now, true, limit)?;
                let most = most.max(lzw_length(&now, false, limit)?);
                return bytes(most);
            }
            // Not seen anywhere but in files made to do harm.
            Filter::Lzw => return None,
            Filter::RunLength => now = repeated(&now, limit)?.into(),
            Filter::Hex => now = from_letters(&now, false).into(),
            Filter::Ascii85 => now = from_letters(&now, true).into(),
            Filter::Fax | Filter::Jbig2 | Filter::Jpeg | Filter::Jpeg2000 => {
                // What is no picture cannot be read as one.
                let Some((stream, try_it)) = stream else {
                    return bytes(0);
                };
                let (pixels, each) = inner_pixels(stream, &now, *filter, try_it);
                let bytes = usize::try_from(pixels.saturating_mul(each)).ok()?;
                return (bytes <= limit).then_some(Unpacked { bytes, pixels });
            }
            Filter::Other => {}
        }
    }
    let size = now.len();
    if size > limit {
        return None;
    }
    if let Some(keep) = keep {
        *keep = if guessed {
            from_guesses(&now, dict)?
        } else {
            now.into_owned()
        };
    }
    bytes(size)
}

/// What comes out of bytes that say how often something is repeated.
fn repeated(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(n) = data.get(at).map(|n| usize::from(*n)) {
        match n {
            0..=127 => {
                let end = (at + n + 2).min(data.len());
                out.extend_from_slice(&data[at + 1..end]);
                at += n + 2;
            }
            128 => break,
            _ => {
                let b = data.get(at + 1)?;
                out.resize(out.len() + 257 - n, *b);
                at += 2;
            }
        }
        if out.len() > limit {
            return None;
        }
    }
    Some(out)
}

/// Undoes that each byte of a table was written as the difference to those
/// around it.
fn from_guesses(data: &[u8], dict: &Dict<'_>) -> Option<Vec<u8>> {
    let one = |name, usual: usize| match settings(dict, name).as_slice() {
        [] => Some(usual),
        [one] => usize::try_from(*one).ok(),
        _ => None,
    };
    let (kind, colors) = (one("Predictor", 1)?, one("Colors", 1)?);
    let (bits, columns) = (one("BitsPerComponent", 8)?, one("Columns", 1)?);
    let pixel = colors.checked_mul(bits)?;
    let row = columns.checked_mul(pixel)?.div_ceil(8);
    let pixel = pixel.div_ceil(8);
    if row == 0 || kind == 2 && bits != 8 || !matches!(kind, 2 | 10..=15) {
        return None;
    }
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let step = if kind == 2 { row } else { row + 1 };
    for line in data.chunks(step) {
        let (way, line) = match line {
            _ if kind == 2 => (1, line),
            [way, line @ ..] => (*way, line),
            [] => break,
        };
        let begin = out.len();
        for (i, b) in line.iter().enumerate() {
            let above = |back: usize| {
                let at = (begin + i).checked_sub(row + back)?;
                (i >= back).then(|| out.get(at).copied()).flatten()
            };
            let left = if i >= pixel {
                out[begin + i - pixel]
            } else {
                0
            };
            let up = above(0).unwrap_or(0);
            let guess = match way {
                1 => left,
                2 => up,
                3 => u16::midpoint(left.into(), up.into()) as u8,
                4 => {
                    let corner = above(pixel).unwrap_or(0);
                    let [a, b, c] = [left, up, corner].map(i16::from);
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        corner
                    }
                }
                _ => 0,
            };
            out.push(b.wrapping_add(guess));
        }
    }
    Some(out)
}

/// What a scanned picture shares with others, each part once. `None` if that is
/// more than is sound.
fn shared_scans<'a>(picture: &Stream<'a>) -> Option<Vec<Stream<'a>>> {
    /// More filters than this are not followed either.
    const MOST: usize = 8;
    let mut found: Vec<Stream<'a>> = Vec::new();
    let mut bytes = 0;
    for key in ["DP", "DecodeParms"] {
        let dict = picture.dict();
        let one = dict.get::<Dict<'_>>(key);
        let all = dict.get::<Array<'_>>(key);
        let all = all.iter().flat_map(|a| a.iter::<Object<'_>>());
        let parts = one
            .into_iter()
            .chain(all.filter_map(Object::into_dict))
            .filter_map(|d| d.get::<Stream<'_>>("JBIG2Globals"));
        for part in parts {
            if found.iter().any(|f| f.obj_id() == part.obj_id()) {
                continue;
            }
            bytes += shared_size(&part)?.bytes;
            if found.len() == MOST || bytes > MAX_PART {
                return None;
            }
            found.push(part);
        }
    }
    Some(found)
}

/// How large a part is that scanned pictures share. If it was packed as such a
/// picture itself, it could share itself, and reading it would never end.
fn shared_size(part: &Stream<'_>) -> Option<Unpacked> {
    if filters(part).iter().any(|f| matches!(f, Filter::Jbig2)) {
        return None;
    }
    unpacked(part, MAX_PART)
}

/// How many bytes come out of a deflated part, up to a limit.
fn inflated(data: &[u8], limit: usize, mut keep: Option<&mut Vec<u8>>) -> Option<usize> {
    const BACK: usize = 1 << 15;
    // Some files lack the two bytes at the front.
    let data = match data {
        [a, b, rest @ ..]
            if a & 0x0f == 8
                && (u16::from(*a) << 8 | u16::from(*b)).is_multiple_of(31)
                && b & 0x20 == 0 =>
        {
            rest
        }
        _ => data,
    };
    // The reader takes what is said to stand in front of the beginning as
    // zeros. So there are some here, as a block that is not packed.
    let mut front = vec![0x00, 0x00, 0x80, 0xff, 0x7f];
    front.resize(front.len() + BACK, 0);
    let mut from = flate2::read::DeflateDecoder::new(front.chain(data));
    let mut all = 0;
    let mut buf = vec![0; BACK];
    if from.read_exact(&mut buf).is_err() {
        return Some(0);
    }
    // What is damaged counts up to the mistake.
    while let Ok(n @ 1..) = from.read(&mut buf) {
        all += n;
        if all > limit {
            return None;
        }
        if let Some(keep) = &mut keep {
            keep.extend_from_slice(&buf[..n]);
        }
    }
    Some(all)
}

/// The filters that a dictionary names. `None` if they cannot be known without
/// the rest of the file.
fn named(dict: &Dict<'_>) -> Option<Vec<Filter>> {
    let one = |name: &Name<'_>| match &**name {
        b"FlateDecode" | b"Fl" => Filter::Flate,
        b"RunLengthDecode" | b"RL" => Filter::RunLength,
        b"LZWDecode" | b"LZW" => Filter::Lzw,
        b"ASCIIHexDecode" | b"AHx" => Filter::Hex,
        b"ASCII85Decode" | b"A85" => Filter::Ascii85,
        b"DCTDecode" | b"DCT" => Filter::Jpeg,
        b"JPXDecode" => Filter::Jpeg2000,
        b"CCITTFaxDecode" | b"CCF" => Filter::Fax,
        b"JBIG2Decode" => Filter::Jbig2,
        _ => Filter::Other,
    };
    let mut all = Vec::new();
    // The reader takes one of them, and not always the same.
    if dict.contains_key("F") && dict.contains_key("Filter") {
        return None;
    }
    for key in ["F", "Filter"] {
        match dict.get_raw::<Object<'_>>(key) {
            None => {}
            Some(MaybeRef::NotRef(Object::Name(name))) => all.push(one(&name)),
            Some(MaybeRef::NotRef(Object::Array(names))) => {
                for name in names.raw_iter() {
                    match name {
                        MaybeRef::NotRef(Object::Name(name)) => all.push(one(&name)),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    Some(all)
}

/// Where the blanks and remarks end that begin at some place.
fn after_blanks(data: &[u8], mut at: usize) -> usize {
    while let Some(b) = data.get(at) {
        match b {
            b'%' => {
                let line = data[at..].iter();
                at += line.take_while(|b| !matches!(b, b'\r' | b'\n')).count();
            }
            b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | 0 => at += 1,
            _ => break,
        }
    }
    at.min(data.len())
}

/// The number of an object from what stands in front of the word "obj".
fn object_number(before: &[u8]) -> Option<u32> {
    let text = before.get(before.len().saturating_sub(32)..)?;
    let mut words = text
        .rsplit(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | 0))
        .filter(|w| !w.is_empty());
    let generation = words.next()?;
    let number = words.next()?;
    if !generation.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(number).ok()?.parse().ok()
}

/// Adds the numbers of the parts that hold other parts, as a table of all
/// parts names them.
fn holders(table: &[u8], widths: [u8; 3], into: &mut HashSet<u32>) {
    let [kind, number, rest] = widths.map(usize::from);
    if kind == 0 || number == 0 {
        return;
    }
    // The reader takes one byte for the kind, whatever the table says.
    for entry in table.chunks_exact(1 + number + rest) {
        if entry[0] == 2 {
            let number = entry[1..=number].iter();
            into.insert(number.fold(0_u32, |n, b| n << 8 | u32::from(*b)));
        }
    }
}

/// A part of a file as it was found without the reader.
struct Found<'a> {
    number: Option<u32>,
    dict: Dict<'a>,
    /// Where its data begins.
    at: usize,
}

/// Looks at the parts that hold other parts, which the reader unpacks as soon
/// as it is asked for one of them. Gives how large they are together.
fn looked_through(data: &[u8]) -> std::result::Result<usize, String> {
    let damaged = || Err("it is damaged".to_owned());
    let mut found: Vec<Found<'_>> = Vec::new();
    let (mut at, mut end, mut searched) = (0, 0, 0_usize);
    while let Some(b) = data.get(at) {
        let rest = &data[at..];
        at += 1;
        match b {
            b'o' if rest.starts_with(b"obj") && !data[..at - 1].ends_with(b"end") => {
                let from = after_blanks(data, at + 2);
                searched += from - at;
                if data.get(from..from + 2) == Some(b"<<") {
                    if let Some(dict) = Dict::from_bytes(&data[from..]) {
                        // With or without its brackets.
                        let long = dict.data().len();
                        let closed = dict.data().as_ptr() as usize - data.as_ptr() as usize + long;
                        let mut then = after_blanks(data, closed);
                        if data[then..].starts_with(b">>") {
                            then = after_blanks(data, then + 2);
                        }
                        searched += then - from;
                        if data[then..].starts_with(b"stream") {
                            // The reader looks for the end of each part anew.
                            let from = then + 6;
                            if end < from {
                                end = find(data, b"endstream", from).unwrap_or(data.len());
                            }
                            searched = searched.saturating_add(end.saturating_sub(from));
                            found.push(Found {
                                number: object_number(&data[..at - 1]),
                                dict,
                                at: then + 6,
                            });
                        }
                    } else {
                        searched += data.len() - from;
                    }
                }
            }
            _ => {}
        }
        if searched / 64 > data.len() {
            return damaged();
        }
    }
    let mut all = 0;
    let mut keep = |part: &Found<'_>, keep: Option<&mut Vec<u8>>| {
        let blank = |b: &&u8| matches!(b, b'\r' | b'\n' | b' ' | b'\t');
        let packed = data.get(part.at..).unwrap_or_default();
        let skip = packed.iter().take(16).take_while(blank).count();
        let packed = &packed[skip..];
        let Some(filters) = named(&part.dict) else {
            return Err("it is packed in an unusual way".to_owned());
        };
        // The reader believes the length that is given if it fits, and looks
        // for the end otherwise.
        let end = find(packed, b"endstream", 0).unwrap_or(packed.len());
        let end = match part.dict.get_raw::<u32>("Length") {
            Some(MaybeRef::NotRef(long)) => end.max(long as usize),
            Some(MaybeRef::Ref(_)) => packed.len(),
            None => end,
        };
        let packed = &packed[..end.min(packed.len())];
        let size = grown(packed, &filters, &part.dict, None, MAX_PART, keep);
        all += size.map_or(MAX_UNPACKED + 1, |n| n.bytes);
        (all <= MAX_UNPACKED).then_some(()).ok_or_else(large)
    };
    // The tables come first: only they say which parts hold others.
    let mut holding = HashSet::new();
    for part in &found {
        if let Some(widths) = part.dict.get::<[u8; 3]>("W") {
            let mut table = Vec::new();
            keep(part, Some(&mut table))?;
            holders(&table, widths, &mut holding);
        }
    }
    for part in &found {
        let says = part.dict.get::<Name<'_>>("Type");
        if says.is_some_and(|t| *t == *b"ObjStm")
            || part.number.is_none_or(|n| holding.contains(&n))
        {
            keep(part, None)?;
        }
    }
    Ok(all)
}

fn large() -> String {
    "its parts are too large once they are unpacked".to_owned()
}

/// Whether a file says how it is encrypted, in the same place where it says
/// what its first part is.
fn is_encrypted(data: &[u8]) -> std::result::Result<bool, String> {
    // Letters of a name may be written as numbers.
    let is_name = |at: usize| {
        let mut rest = data.get(at + 1..).unwrap_or_default().iter();
        b"Encrypt".iter().all(|wanted| match rest.next() {
            Some(b'#') => {
                let mut digit = || char::from(*rest.next()?).to_digit(16);
                digit().zip(digit()).map(|(a, b)| a * 16 + b) == Some(u32::from(*wanted))
            }
            found => found == Some(wanted),
        })
    };
    let mut names = (0..data.len()).filter(|i| data[*i] == b'/');
    if !names.any(is_name) {
        return Ok(false);
    }
    // The word may stand anywhere, also in a text.
    let (mut at, mut searched) = (0, 0_usize);
    while let Some(begin) = find(data, b"<<", at) {
        at = begin + 1;
        if data.get(after_blanks(data, begin + 2)) != Some(&b'/') {
            continue;
        }
        let long = match Dict::from_bytes(&data[begin..]) {
            Some(dict) if dict.contains_key("Encrypt") && dict.contains_key("Root") => {
                return Ok(true);
            }
            Some(dict) => dict.data().len(),
            None => data.len() - begin,
        };
        searched = searched.saturating_add(long);
        if searched / 256 > data.len() {
            return Err("it is damaged".into());
        }
    }
    Ok(false)
}

/// Opens a file after looking whether it can be unpacked without harm.
pub fn open(data: &FileBytes) -> std::result::Result<Source, String> {
    if is_encrypted(data)? {
        return Err("it is encrypted; save it without protection first".into());
    }
    let mut all = looked_through(data)?;
    // A mistake within the reader must not take the program with it.
    let pdf = catch_unwind(AssertUnwindSafe(|| {
        let pdf = Pdf::new(data.clone()).ok()?;
        let mut fits = true;
        for object in pdf.objects() {
            let Object::Stream(stream) = object else {
                continue;
            };
            // Pictures are measured again when they are drawn, so that a
            // file may have many of them.
            let picture = is_picture(&stream);
            let limit = if picture { MAX_UNPACKED } else { MAX_PART };
            match measured(&stream, limit, !picture) {
                Some(_) if picture => {}
                Some(n) if all.saturating_add(n.bytes) <= MAX_UNPACKED => all += n.bytes,
                _ => {
                    fits = false;
                    break;
                }
            }
            if stream.dict().get::<u32>(b"FunctionType") == Some(4)
                && unpacked(&stream, MAX_PROGRAM).is_none()
            {
                fits = false;
                break;
            }
        }
        Some((pdf, fits))
    }));
    match pdf {
        Ok(Some((pdf, true))) => Ok(Source(pdf)),
        Ok(Some((_, false))) => Err(large()),
        _ => Err("it is damaged".into()),
    }
}

fn is_picture(stream: &Stream<'_>) -> bool {
    stream
        .dict()
        .get::<Name<'_>>(b"Subtype")
        .is_some_and(|n| *n == *b"Image")
}

/// Draws a page, counted from 1. `name` is what messages call the file.
/// With `fields` it also draws the fields of forms.
pub fn read(
    engine: &mut Engine,
    source: &Source,
    number: u32,
    fields: bool,
    name: &str,
) -> Result<Drawing> {
    let mut known = Known {
        fields,
        ..Known::default()
    };
    let mut drawn = draw(engine, source, number, name, &mut known)?;
    // Fonts that turn out to be damaged are used in another way.
    while drawn.again {
        let notes = drawn.notes;
        drawn = draw(engine, source, number, name, &mut known)?;
        drawn.notes.extend(notes);
    }
    let more = drawn.said.len().saturating_sub(MAX_SAID);
    for note in drawn.said.into_iter().take(MAX_SAID) {
        engine.warn(format!("page {number} of the PDF \"{name}\" {note}"));
    }
    if more > 0 {
        engine.warn(format!(
            "page {number} of the PDF \"{name}\" has {more} more fields that look other than their value"
        ));
    }
    for note in drawn.notes {
        engine.warn(format!("page {number} of the PDF \"{name}\" {note}"));
    }
    Ok(drawn.drawing)
}

/// The number of pages.
pub fn pages(source: &Source) -> usize {
    source.0.pages().len()
}

/// How many pieces of outlines are compared with letters of fields on a page.
const MAX_COMPARED: usize = 30_000_000;

/// How many fields of a page are named that look other than they are worth.
const MAX_SAID: usize = 10;

/// A page that was drawn.
struct Drawn {
    /// What there is to say about its fields.
    said: Vec<String>,
    drawing: Drawing,
    notes: BTreeSet<&'static str>,
    /// Whether a font was damaged, so that the page has to be drawn again.
    again: bool,
}

/// A picture of a page, and how much larger it is drawn than it is.
type Shown = Option<(Arc<Picture>, (f64, f64))>;

/// A colour profile that was looked at.
type Profile = Arc<(Vec<u8>, crate::profile::Version)>;

/// The profiles by where they stand in the file, and for how many colours.
type Profiles = HashMap<(usize, usize, u8), Option<Profile>>;

/// What is known of a page from drawing it before.
#[derive(Default)]
struct Known {
    /// Whether the fields of forms are drawn.
    fields: bool,
    /// Whether it cuts things to letters, and what a colour of its gradients
    /// costs. `None` before it was weighed.
    weighed: Option<(bool, u64)>,
    ways: HashMap<u128, Way>,
    /// Its pictures, and stencils with their colours.
    pictures: HashMap<(u128, [u8; 4]), Shown>,
    profiles: Profiles,
}

/// Draws a page, with each font in the way that is known to work. It puts the
/// next way there if one does not.
fn draw(
    engine: &mut Engine,
    source: &Source,
    number: u32,
    name: &str,
    known: &mut Known,
) -> Result<Drawn> {
    let bad = |e: String| Error::Image(format!("the PDF \"{name}\" cannot be shown: {e}"));
    let pages = source.0.pages();
    let count = pages.len();
    let page = (number as usize)
        .checked_sub(1)
        .and_then(|i| pages.get(i))
        .ok_or_else(|| bad(format!("it has no page {number}, only {count}")))?;
    let (w, h) = page.render_dimensions();
    let size = Size::new(f64::from(w), f64::from(h));
    if !(size.w >= 1.0 && size.h >= 1.0 && size.w <= 100_000.0 && size.h <= 100_000.0) {
        return Err(bad("its page has no usable size".into()));
    }
    engine.ticks(64)?;
    // A mistake within the reader must not take the program with it.
    let found = catch_unwind(AssertUnwindSafe(|| {
        fields::of(page, &Layers::of(page.xref()))
    }));
    let found = found.map_err(|_| bad("it is damaged".into()))?;
    let (has_more, hidden) = (found.has_more, found.hidden);
    let found = found.seen;
    let (cuts, shades) = if let Some(weighed) = known.weighed {
        weighed
    } else {
        // A mistake within the reader must not take the program with it.
        let weighed = catch_unwind(AssertUnwindSafe(|| {
            let looks = found.iter().filter_map(|f| f.look.as_ref().map(|l| &l.0));
            let looks: Vec<_> = looks.filter(|_| known.fields).collect();
            Weigher::weigh(page, &Layers::of(page.xref()), &looks).map(|w| (w.cuts, w.shades))
        }));
        let weighed = weighed
            .unwrap_or(Err("it is damaged"))
            .map_err(|e| bad(e.into()))?;
        known.weighed = Some(weighed);
        engine.ticks(64)?;
        weighed
    };
    let told: Arc<Mutex<BTreeSet<&'static str>>> = Arc::default();
    let sink = told.clone();
    let settings = InterpreterSettings {
        warning_sink: Arc::new(move |w| {
            let note = match w {
                InterpreterWarning::UnsupportedFont => "has letters of a font that cannot be read",
                InterpreterWarning::ImageDecodeFailure => UNREADABLE,
                _ => return,
            };
            if let Ok(mut told) = sink.lock() {
                told.insert(note);
            }
        }),
        // Notes and the fields of forms are no part of what it shows.
        render_content: RenderContent::PAGE,
        ..InterpreterSettings::default()
    };
    let cache = InterpreterCache::new();
    let to_page = page.initial_transform(true).to_kurbo();
    let all = Rect::new(0.0, 0.0, size.w, size.h);
    let mut context = Context::new(to_page, all, &cache, page.xref(), settings.clone());
    let mut painter = Painter {
        engine,
        size,
        zoom: 1.0,
        layers: vec![Layer::new(size)],
        error: None,
        notes: BTreeSet::new(),
        drawn: 0,
        pieces: 0,
        fonts: Vec::new(),
        known: HashMap::new(),
        ways: known.ways.clone(),
        masks: HashMap::new(),
        tiles: HashMap::new(),
        pictures: std::mem::take(&mut known.pictures),
        stencils: HashMap::new(),
        layers_shown: Layers::of(page.xref()),
        hidden: Vec::new(),
        shaping: 0,
        cuts,
        shades,
        shading: MAX_SHADED,
        shaded: HashMap::new(),
        gradients: HashMap::new(),
        profiles: std::mem::take(&mut known.profiles),
        watches: Vec::new(),
        is_watching: false,
        comparing: MAX_COMPARED,
    };
    let mut said = Vec::new();
    let done = catch_unwind(AssertUnwindSafe(|| {
        interpret_page(page, &mut context, &mut painter);
        if has_more {
            said.push(format!(
                "has more fields of forms than are looked at, which are {} at most",
                fields::MAX_FIELDS
            ));
        }
        if !known.fields {
            let filled = hidden + found.iter().filter(|f| f.is_filled()).count();
            if filled > 0 {
                said.push(format!(
                    "has {filled} fields of a form that are filled in and left out; `\"fields\": true` shows them"
                ));
            }
            return;
        }
        while painter.layers.len() > 1 {
            painter.close();
        }
        painter.hidden.clear();
        for field in &found {
            let place = field.look.as_ref().map(|l| to_page * l.1);
            let stream = field.look.as_ref().map(|l| &l.0);
            let area = stream.and_then(|s| s.dict().get::<[f64; 4]>("BBox"));
            let [x0, y0, x1, y1] = area.unwrap_or_default();
            let area = Rect::new(x0, y0, x1, y1);
            painter
                .watches
                .push(Watch::new(area, place.unwrap_or_default()));
            if let (Some(look), Some(place)) = (stream, place) {
                let context = Context::new(place, all, &cache, page.xref(), settings.clone());
                painter.is_watching = true;
                painter.field(look, page.resources(), place, context);
                painter.is_watching = false;
            }
            if let Some(watch) = painter.watches.last_mut() {
                watch.finish();
            }
        }
        // One field can lie over another, so that it takes all to tell.
        painter.watches.iter_mut().for_each(Watch::arrange);
        let all = found.iter().zip(&painter.watches);
        said.extend(all.filter_map(|(field, watch)| field.differs(watch)));
        if hidden > 0 {
            said.push(format!(
                "has {hidden} fields of a form that are filled in and that the file hides"
            ));
        }
    }));
    if let Some(e) = painter.error.take() {
        return Err(e);
    }
    if done.is_err() {
        return Err(bad("it is damaged".into()));
    }
    while painter.layers.len() > 1 {
        painter.close();
    }
    let frame = painter.layers.pop().map(|l| l.frame).unwrap_or_default();
    known.pictures = std::mem::take(&mut painter.pictures);
    known.profiles = std::mem::take(&mut painter.profiles);
    let (mut notes, drawn) = (painter.notes, painter.drawn);
    let mut fonts = HashMap::new();
    let mut again = false;
    for made in painter.fonts {
        let finished = made.finished();
        let is_built = made.built.is_some();
        let font = finished.unwrap_or(made.font);
        if !is_usable(&font, made.widths.keys().copied()) {
            let next = if is_built { Way::Outlines } else { Way::Built };
            known.ways.insert(made.key, next);
            again = true;
        }
        if is_built {
            fonts.insert(font.id(), font);
        }
    }
    let mut inner = frame;
    if !fonts.is_empty() {
        Finish {
            fonts,
            tiles: HashMap::new(),
            masks: HashMap::new(),
        }
        .frame(&mut inner);
    }
    // A page may count in units that are larger than a point.
    let unit = page.raw().get::<f32>("UserUnit").map_or(1.0, f64::from);
    let unit = if (1e-3..=1e4).contains(&unit) {
        unit
    } else {
        1.0
    };
    let whole = Size::new(size.w * unit, size.h * unit);
    if whole.w.max(whole.h) > 100_000.0 {
        return Err(bad("its page has no usable size".into()));
    }
    let mut frame = Frame::new(whole);
    put(
        &mut frame,
        inner,
        Transform::scale(unit, unit),
        Some(rect_path(size)),
        None,
    );
    if let Ok(told) = told.lock() {
        notes.extend(told.iter().copied());
    }
    Ok(Drawn {
        drawing: Drawing {
            frame: Arc::new(frame),
            items: drawn,
        },
        notes,
        said,
        again,
    })
}

/// Gives text the fonts that were finished last.
struct Finish {
    fonts: HashMap<usize, Font>,
    /// What was finished already, with what it was made from, by where that
    /// lies in memory.
    tiles: HashMap<usize, (Arc<Tile>, Arc<Tile>)>,
    masks: HashMap<usize, (Arc<Frame>, Arc<Frame>)>,
}

impl Finish {
    fn paint(&mut self, paint: &mut Paint) {
        let Paint::Placed(placed) = paint else {
            return;
        };
        let PlacedKind::Tile(tile) = &placed.kind else {
            return;
        };
        let at = Arc::as_ptr(tile) as usize;
        let new = if let Some((_, new)) = self.tiles.get(&at) {
            new.clone()
        } else {
            let mut new = (**tile).clone();
            if let Some(frame) = &mut new.frame {
                self.frame(frame);
            }
            let new = Arc::new(new);
            self.tiles.insert(at, (tile.clone(), new.clone()));
            new
        };
        *placed = Arc::new(Placed {
            ts: placed.ts,
            kind: PlacedKind::Tile(new),
        });
    }

    fn frame(&mut self, frame: &mut Frame) {
        for (_, item) in &mut frame.items {
            match item {
                Item::Text(run) => {
                    if let Some(font) = self.fonts.get(&run.font.id()) {
                        run.font = font.clone();
                    }
                    self.paint(&mut run.fill);
                }
                Item::Shape(shape) => {
                    if let Some(fill) = &mut shape.fill {
                        self.paint(fill);
                    }
                    if let Some(stroke) = &mut shape.stroke {
                        self.paint(&mut stroke.paint);
                    }
                }
                Item::Group(g) => {
                    self.frame(&mut g.frame);
                    let Some(mask) = g.effect.as_mut().and_then(|e| e.mask.as_mut()) else {
                        continue;
                    };
                    let at = Arc::as_ptr(&mask.frame) as usize;
                    if let Some((_, new)) = self.masks.get(&at) {
                        mask.frame = new.clone();
                        continue;
                    }
                    let old = mask.frame.clone();
                    let mut new = (*old).clone();
                    self.frame(&mut new);
                    mask.frame = Arc::new(new);
                    self.masks.insert(at, (old, mask.frame.clone()));
                }
                _ => {}
            }
        }
    }
}

/// Content that is cut off or laid over the rest as one.
struct Layer {
    frame: Frame,
    clip: Option<Vec<PathItem>>,
    effect: Option<Effect>,
    /// Around what can be seen of the page in it.
    seen: Rect,
}

impl Layer {
    fn new(size: Size) -> Self {
        Self {
            frame: Frame::new(size),
            clip: None,
            effect: None,
            seen: Rect::new(0.0, 0.0, size.w, size.h),
        }
    }
}

/// How the letters of a font get into the document. Each way is tried if
/// the one before it turns out not to work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    /// With the font of the file.
    File,
    /// With a font that is built from the outlines.
    Built,
    /// As outlines, which are no text any more.
    Outlines,
}

/// Glyphs as programs, and the number of each glyph of the file among them.
type Glyphs = (Vec<Vec<u8>>, HashMap<u32, Option<u16>>);

/// A font made ready to be embedded.
struct Made {
    font: Font,
    key: u128,
    /// The outlines of a font that is built, and which glyph of the file
    /// each of them is.
    built: Option<Glyphs>,
    /// The widths of all glyphs that were used.
    widths: BTreeMap<u16, f32>,
    /// The boxes around the glyphs of the file. `None` for one without an
    /// outline.
    boxes: HashMap<u32, Option<Rect>>,
}

impl Made {
    /// The font with all glyphs that were used. `None` if it is as it was.
    fn finished(&self) -> Option<Font> {
        let data = built(&self.built.as_ref()?.0, &self.widths, self.font.id())?;
        Font::from_document(data, self.font.id(), &self.font.info().family)
    }

    /// The number of a glyph in the font that is embedded.
    fn glyph(&mut self, glyph: &OutlineGlyph, wide: f32) -> Option<u16> {
        let old = glyph.glyph_id().to_u32();
        let id = match &mut self.built {
            None => u16::try_from(old).ok(),
            Some((programs, numbers)) => *numbers.entry(old).or_insert_with(|| {
                let id = u16::try_from(programs.len())
                    .ok()
                    .filter(|n| *n < u16::MAX)?;
                programs.push(glyph_program(&glyph.outline(), wide)?);
                Some(id)
            }),
        }?;
        self.widths.entry(id).or_insert(wide);
        Some(id)
    }
}

/// Whether some glyphs of a font can be written to a document. Only trying
/// shows whether one of them is damaged.
fn is_usable(font: &Font, used: impl Iterator<Item = u16>) -> bool {
    let mut glyphs = subsetter::GlyphRemapper::new();
    for id in used {
        glyphs.remap(id);
    }
    let data: &[u8] = (**font.data()).as_ref();
    catch_unwind(|| subsetter::subset(data, 0, &glyphs).is_ok()).unwrap_or(false)
}

struct Painter<'e, 'f, 'p> {
    engine: &'e mut Engine<'f>,
    /// How much can be seen: the page, or a piece of a pattern.
    size: Size,
    /// How much larger things get on the page than they are drawn here.
    zoom: f64,
    layers: Vec<Layer>,
    error: Option<Error>,
    notes: BTreeSet<&'static str>,
    drawn: usize,
    pieces: usize,
    fonts: Vec<Made>,
    known: HashMap<u128, Option<usize>>,
    ways: HashMap<u128, Way>,
    masks: HashMap<u128, Arc<Frame>>,
    tiles: HashMap<u128, Arc<Tile>>,
    pictures: HashMap<(u128, [u8; 4]), Shown>,
    /// Whether a stencil can be read without harm.
    stencils: HashMap<u128, bool>,
    layers_shown: Layers<'p>,
    /// For each marked part that is open, whether a layer hides it.
    hidden: Vec<bool>,
    /// How many masks and patterns are being drawn within each other.
    shaping: usize,
    /// Whether letters are used to cut other things.
    cuts: bool,
    /// What a colour of a gradient costs at most.
    shades: u64,
    /// What gradients may still cost.
    shading: f64,
    /// The gradients that were drawn as pictures, by the part of the page.
    shaded: HashMap<(u128, [u64; 5]), Shaded>,
    /// The others. `None` for those that have to be drawn as pictures.
    gradients: HashMap<u128, Option<Paint>>,
    profiles: Profiles,
    /// What the fields show that were drawn so far, and whether the last of
    /// them is being drawn.
    watches: Vec<Watch>,
    /// How much may still be compared to find out what hides letters.
    comparing: usize,
    is_watching: bool,
}

/// A gradient that was drawn as a picture, and its size on the page.
type Shaded = (Arc<Picture>, Size);

fn point(p: kurbo::Point) -> Point {
    Point::new(p.x, p.y)
}

fn transform(a: Affine) -> Transform {
    let [sx, ky, kx, sy, tx, ty] = a.as_coeffs();
    Transform {
        sx,
        ky,
        kx,
        sy,
        tx,
        ty,
    }
}

fn outline(path: &BezPath, by: Affine) -> Vec<PathItem> {
    let mut out = Vec::with_capacity(path.elements().len());
    let mut last = kurbo::Point::ZERO;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                out.push(PathItem::Move(point(by * p)));
                last = p;
            }
            PathEl::LineTo(p) => {
                out.push(PathItem::Line(point(by * p)));
                last = p;
            }
            PathEl::QuadTo(a, b) => {
                let (c, d) = (last + (a - last) * (2.0 / 3.0), b + (a - b) * (2.0 / 3.0));
                out.push(PathItem::Cubic(point(by * c), point(by * d), point(by * b)));
                last = b;
            }
            PathEl::CurveTo(a, b, c) => {
                out.push(PathItem::Cubic(point(by * a), point(by * b), point(by * c)));
                last = c;
            }
            PathEl::ClosePath => out.push(PathItem::Close),
        }
    }
    out
}

fn rgba([r, g, b, a]: [f32; 4]) -> Color {
    let c = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    Color::Rgb(c(r), c(g), c(b), c(a))
}

fn mix(mode: BlendMode) -> Mix {
    match mode {
        BlendMode::Normal => Mix::Normal,
        BlendMode::Multiply => Mix::Multiply,
        BlendMode::Screen => Mix::Screen,
        BlendMode::Overlay => Mix::Overlay,
        BlendMode::Darken => Mix::Darken,
        BlendMode::Lighten => Mix::Lighten,
        BlendMode::ColorDodge => Mix::ColorDodge,
        BlendMode::ColorBurn => Mix::ColorBurn,
        BlendMode::HardLight => Mix::HardLight,
        BlendMode::SoftLight => Mix::SoftLight,
        BlendMode::Difference => Mix::Difference,
        BlendMode::Exclusion => Mix::Exclusion,
        BlendMode::Hue => Mix::Hue,
        BlendMode::Saturation => Mix::Saturation,
        BlendMode::Color => Mix::Color,
        BlendMode::Luminosity => Mix::Luminosity,
    }
}

/// How much longer things become, if it is the same in all directions.
fn even_scale(a: Affine) -> Option<f64> {
    let [a, b, c, d, ..] = a.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    ((x - y).abs() <= 1e-3 * x.max(y) && (a * c + b * d).abs() <= 1e-3 * x * y).then_some(x)
}

/// How much longer something can become at most.
fn most_scale(a: Affine) -> f64 {
    let [a, b, c, d, ..] = a.as_coeffs();
    a.hypot(b).hypot(c.hypot(d))
}

/// A line whose measures are multiplied by `scale`. `later` says how much
/// larger it gets on the page after that.
fn stroke(props: &StrokeProps, scale: f64, later: f64, paint: Paint) -> Stroke {
    let sound = |v: f32| f64::from(if v.is_finite() { v } else { 0.0 });
    let dash: Vec<f64> = props
        .dash_array
        .iter()
        .take(64)
        .map(|v| sound(*v).max(0.0) * scale)
        .collect();
    Stroke {
        paint,
        // A line without width is as thin as can be.
        thickness: (sound(props.line_width).abs() * scale).clamp(0.05 / later.max(1e-6), 1e7),
        cap: match props.line_cap {
            kurbo::Cap::Butt => LineCap::Butt,
            kurbo::Cap::Round => LineCap::Round,
            kurbo::Cap::Square => LineCap::Square,
        },
        join: match props.line_join {
            kurbo::Join::Miter => LineJoin::Miter,
            kurbo::Join::Round => LineJoin::Round,
            kurbo::Join::Bevel => LineJoin::Bevel,
        },
        dash: (dash.iter().sum::<f64>() * later > 1e-3)
            .then(|| (dash, sound(props.dash_offset) * scale)),
        miter_limit: sound(props.miter_limit).clamp(1.0, 1000.0),
    }
}

impl<'a> Painter<'_, '_, '_> {
    /// Ends the reading of the page. The reader of PDF files cannot be told
    /// to stop, so that the way out is that of a panic, without its message.
    fn stop(&mut self, e: Error) -> ! {
        self.error = Some(e);
        resume_unwind(Box::new(()))
    }

    /// Looks at the clock before something that takes long.
    fn look_at_clock(&mut self) {
        if let Err(e) = self.engine.ticks(64) {
            self.stop(e);
        }
    }

    /// Counts something that is drawn.
    fn count(&mut self, pieces: usize) {
        self.drawn += 1;
        self.pieces += pieces;
        if let Err(e) = self.engine.ticks(1 + pieces / 256) {
            self.stop(e);
        }
        if self.drawn > MAX_DRAWN || self.pieces > MAX_OUTLINES {
            self.stop(Error::Limit(format!(
                "a page of a PDF draws more than {MAX_DRAWN} things or {MAX_OUTLINES} pieces of outlines"
            )));
        }
    }

    fn top(&mut self) -> &mut Frame {
        if self.layers.is_empty() {
            self.layers.push(Layer::new(self.size));
        }
        let last = self.layers.len() - 1;
        &mut self.layers[last].frame
    }

    fn open(&mut self, mut layer: Layer) {
        self.count(0);
        if self.is_watching {
            if let Some(clip) = &layer.clip {
                let around = crate::curve::bounds(clip).unwrap_or_default();
                layer.seen = layer
                    .seen
                    .intersect(Rect::new(around.0.x, around.0.y, around.1.x, around.1.y));
            }
            layer.seen = layer.seen.intersect(self.seen());
        }
        if self.layers.len() >= MAX_DEPTH {
            self.stop(Error::Limit(format!(
                "a page of a PDF has more than {MAX_DEPTH} parts in each other"
            )));
        }
        self.layers.push(layer);
    }

    fn close(&mut self) {
        if self.layers.len() > 1
            && let Some(layer) = self.layers.pop()
        {
            put(
                self.top(),
                layer.frame,
                Transform::IDENTITY,
                layer.clip,
                layer.effect,
            );
        }
    }

    fn seen(&self) -> Rect {
        let all = || Rect::new(0.0, 0.0, self.size.w, self.size.h);
        self.layers.last().map_or_else(all, |l| l.seen)
    }

    /// Tells the fields that were drawn what is drawn now in the last one.
    fn watch(&mut self, path: &BezPath, by: Affine, paint: &PdfPaint<'a>, mode: &DrawMode) {
        let color = match paint {
            PdfPaint::Color(c) => c.to_rgba().components(),
            PdfPaint::Pattern(_) => [0.0, 0.0, 0.0, 1.0],
        };
        if !self.is_watching || color[3] < 0.002 || matches!(mode, DrawMode::Invisible) {
            return;
        }
        let path = by * path.clone();
        let (even_odd, line) = match mode {
            DrawMode::Fill(rule) => (*rule == FillRule::EvenOdd, None),
            DrawMode::FillAndStroke(rule, _) => (*rule == FillRule::EvenOdd, None),
            DrawMode::Stroke(line) => {
                let wide = f64::from(line.line_width).abs() * most_scale(by);
                (false, Some(if wide.is_finite() { wide } else { 0.0 }))
            }
            DrawMode::Invisible => return,
        };
        let seen = self.seen();
        if color[3] >= 0.05
            && let Some(last) = self.watches.last_mut()
        {
            let drawn = Mark {
                path: &path,
                line,
                even_odd,
                color: matches!(paint, PdfPaint::Color(_))
                    .then_some([color[0], color[1], color[2]]),
            };
            last.draw(&drawn, seen);
        }
        match line {
            None => self.cover(&path, even_odd, seen, color[3]),
            Some(wide) => {
                if let Some(area) = area_of_line(&path, wide) {
                    self.cover(&area, false, seen, color[3]);
                }
            }
        }
    }

    /// What lies below an area is no longer seen.
    fn cover(&mut self, path: &BezPath, even_odd: bool, seen: Rect, alpha: f32) {
        let around = path.bounding_box().intersect(seen);
        for one in &mut self.watches {
            one.cover(path, even_odd, around, alpha, &mut self.comparing);
        }
        if let Err(e) = self.engine.ticks(1 + self.watches.len() / 256) {
            self.stop(e);
        }
    }

    /// Lets something be drawn on its own.
    fn apart(&mut self, size: Size, f: impl FnOnce(&mut Self)) -> Frame {
        if self.engine.drawings >= MAX_DEPTH {
            self.stop(Error::Limit("a page of a PDF is nested too deeply".into()));
        }
        self.engine.drawings += 1;
        let before = std::mem::replace(&mut self.layers, vec![Layer::new(size)]);
        let is_watching = std::mem::take(&mut self.is_watching);
        f(self);
        self.is_watching = is_watching;
        while self.layers.len() > 1 {
            self.close();
        }
        let inner = std::mem::replace(&mut self.layers, before);
        self.engine.drawings -= 1;
        inner
            .into_iter()
            .next()
            .map(|l| l.frame)
            .unwrap_or_default()
    }

    fn mask(&mut self, mask: &SoftMask<'a>) -> Mask {
        let key = mask.cache_key();
        let alpha = mask.mask_type() == MaskType::Alpha;
        if mask.transfer_function().is_some() {
            self.notes
                .insert("has a mask with a curve of its own, which is left out");
        }
        let frame = match self.masks.get(&key) {
            Some(frame) => frame.clone(),
            None => {
                let size = self.size;
                self.shaping += 1;
                let frame = Arc::new(self.apart(size, |this| {
                    let ground = rgba(mask.background_color().to_rgba().components());
                    if !alpha && ground != Color::Rgb(0.0, 0.0, 0.0, 1.0) {
                        this.top()
                            .push(Point::ZERO, Item::Shape(Shape::rect(size, ground.into())));
                    }
                    mask.interpret(this);
                }));
                self.shaping -= 1;
                self.masks.insert(key, frame.clone());
                frame
            }
        };
        Mask { frame, alpha }
    }

    /// Draws with what the state of the page says about how it is laid over
    /// what is below.
    fn over(&mut self, mask: Option<&SoftMask<'a>>, mode: BlendMode, f: impl FnOnce(&mut Self)) {
        if mask.is_none() && mode == BlendMode::Normal {
            return f(self);
        }
        let mask = mask.map(|m| self.mask(m));
        let mut layer = Layer::new(self.size);
        layer.effect = Some(Effect {
            mix: mix(mode),
            mask,
            ..Effect::default()
        });
        self.open(layer);
        f(self);
        self.close();
    }

    /// The paint for an area. `None` if it has to be drawn as a picture.
    fn paint(&mut self, paint: &PdfPaint<'a>) -> Option<Paint> {
        match paint {
            PdfPaint::Color(c) => Some(rgba(c.to_rgba().components()).into()),
            PdfPaint::Pattern(p) => match &**p {
                // Working one out takes time, and a page may use it often.
                Pattern::Shading(s) if s.transfer_function.is_none() => {
                    let key = s.cache_key();
                    if let Some(known) = self.gradients.get(&key) {
                        return known.clone();
                    }
                    let made = self.gradient(s);
                    self.gradients.insert(key, made.clone());
                    made
                }
                Pattern::Shading(s) => self.gradient(s),
                Pattern::Tiling(t) => Some(self.tile(t)),
            },
        }
    }

    fn gradient(&mut self, pattern: &ShadingPattern) -> Option<Paint> {
        if pattern.shading.clip_path.is_some() {
            return None;
        }
        self.look_at_clock();
        let encoded = pattern.encode();
        let EncodedShadingType::RadialAxial(shading) = &encoded.shading_type else {
            return None;
        };
        let found = shading.as_svg_gradient(&encoded, 0.01)?;
        let ts = transform(found.transform);
        if !ts.is_drawable() || found.stops.is_empty() {
            return None;
        }
        let mut stops: Vec<(f64, Color)> = found
            .stops
            .iter()
            .take(1024)
            .map(|s| (f64::from(s.offset).clamp(0.0, 1.0), rgba(s.color)))
            .collect();
        if stops[0].0 > 0.0 {
            stops.insert(0, (0.0, stops[0].1));
        }
        let last = stops[stops.len() - 1];
        if last.0 < 1.0 {
            stops.push((1.0, last.1));
        }
        let spread = Spread::Pad;
        let kind = match found.kind {
            SvgGradientKind::Linear { start, end } => PlacedKind::Linear {
                from: point(start),
                to: point(end),
                stops,
                spread,
            },
            SvgGradientKind::Radial {
                start_center,
                start_radius,
                end_center,
                end_radius,
            } => PlacedKind::Radial {
                from: (point(start_center), f64::from(start_radius)),
                to: (point(end_center), f64::from(end_radius)),
                stops,
                spread,
            },
        };
        Some(Paint::Placed(Arc::new(Placed { ts, kind })))
    }

    fn tile(&mut self, pattern: &TilingPattern<'a>) -> Paint {
        let clear = Paint::Solid(Color::Rgb(0.0, 0.0, 0.0, 0.0));
        // Larger numbers are not read by all programs, and nothing that far
        // away is ever seen.
        let step = Size::new(
            f64::from(pattern.x_step.abs()).min(1e9),
            f64::from(pattern.y_step.abs()).min(1e9),
        );
        let bbox = pattern.bbox;
        let ts = transform(pattern.matrix).pre_concat(Transform::translate(bbox.x0, bbox.y0));
        if !ts.is_drawable() || !(step.w > 1e-3 && step.h > 1e-3) {
            return clear;
        }
        let key = pattern.cache_key() ^ u128::from(pattern.opacity.to_bits());
        let tile = match self.tiles.get(&key) {
            Some(tile) => tile.clone(),
            None => {
                self.shaping += 1;
                // Within it, its own box is what can be seen, in its own units.
                let around = Size::new(bbox.width().abs(), bbox.height().abs());
                let outer = (self.size, self.zoom);
                self.size = around;
                self.zoom *= most_scale(pattern.matrix).clamp(1e-6, 1e6);
                let inner = self.apart(step, |this| {
                    pattern.interpret(this, Affine::translate((-bbox.x0, -bbox.y0)));
                });
                (self.size, self.zoom) = outer;
                self.shaping -= 1;
                // A drawing larger than the step runs into its neighbours.
                let times = |whole: f64, step: f64| ((whole / step) - 0.01).ceil().max(1.0);
                let (mut nx, mut ny) = (times(bbox.width(), step.w), times(bbox.height(), step.h));
                if nx * ny > MAX_OVERLAPS {
                    self.notes.insert(
                        "has a pattern whose pieces overlap too often, which is not drawn in full",
                    );
                    nx = nx.min(MAX_OVERLAPS.sqrt());
                    ny = ny.min(MAX_OVERLAPS.sqrt());
                }
                if let Err(e) = self
                    .engine
                    .spend(inner.weight().saturating_mul((nx * ny) as usize))
                {
                    self.stop(e);
                }
                let mut frame = Frame::new(step);
                for j in 0..ny as usize {
                    for i in 0..nx as usize {
                        let at = Transform::translate(-(i as f64) * step.w, -(j as f64) * step.h);
                        let mut moved = Frame::new(step);
                        put(&mut moved, inner.clone(), at, None, None);
                        let effect = (pattern.opacity < 1.0).then(|| Effect {
                            opacity: f64::from(pattern.opacity.max(0.0)),
                            ..Effect::default()
                        });
                        put(
                            &mut frame,
                            moved,
                            Transform::IDENTITY,
                            Some(rect_path(step)),
                            effect,
                        );
                    }
                }
                let tile = Arc::new(Tile {
                    content: crate::model::Content(Vec::new()),
                    size: (None, None),
                    gap: 0.0,
                    angle: Angle(0.0),
                    base: PaintBase::Own,
                    frame: Some(frame),
                });
                self.tiles.insert(key, tile.clone());
                tile
            }
        };
        Paint::Placed(Arc::new(Placed {
            ts,
            kind: PlacedKind::Tile(tile),
        }))
    }

    /// Draws an outline with a gradient no file format has, as a picture.
    fn shade(&mut self, path: Vec<PathItem>, even_odd: bool, paint: &PdfPaint<'a>) {
        let PdfPaint::Pattern(p) = paint else {
            return;
        };
        let Pattern::Shading(pattern) = &**p else {
            return;
        };
        let Some((from, to)) = crate::curve::bounds(&path) else {
            return;
        };
        let area = Rect::new(
            from.x.max(0.0),
            from.y.max(0.0),
            to.x.min(self.size.w),
            to.y.min(self.size.h),
        );
        if !(area.width() > 0.0 && area.height() > 0.0) {
            return;
        }
        let parts = match &*pattern.shading.shading_type {
            ShadingType::TriangleMesh { triangles, .. } => triangles.len(),
            ShadingType::PatchMesh { patches, .. } => patches.len().saturating_mul(16),
            _ => 0,
        };
        if parts > MAX_MESH {
            self.notes
                .insert("has a gradient of too many pieces, which is left out");
            return;
        }
        let Some((picture, size)) = self.shaded(pattern, area, parts) else {
            return;
        };
        let mut inner = Frame::new(self.size);
        inner.push(
            Point::new(area.x0, area.y0),
            Item::picture(ImageItem {
                picture,
                size,
                smooth: true,
                alt: None,
            }),
        );
        let mut inner = {
            let mut cut = Frame::new(self.size);
            put(
                &mut cut,
                inner,
                Transform::IDENTITY,
                Some(path),
                even_odd.then(|| Effect {
                    even_odd: true,
                    ..Effect::default()
                }),
            );
            cut
        };
        if let Some(clip) = &pattern.shading.clip_path {
            let mut cut = Frame::new(self.size);
            let clip = outline(clip, Affine::IDENTITY);
            put(&mut cut, inner, Transform::IDENTITY, Some(clip), None);
            inner = cut;
        }
        put(self.top(), inner, Transform::IDENTITY, None, None);
    }

    /// The picture of a gradient in a part of the page, and its size there.
    fn shaded(&mut self, pattern: &ShadingPattern, area: Rect, parts: usize) -> Option<Shaded> {
        let place = [area.x0, area.y0, area.x1, area.y1, self.zoom].map(f64::to_bits);
        let key = (pattern.cache_key(), place);
        // The key says nothing about a curve that changes the colours.
        let is_kept = pattern.transfer_function.is_none();
        if is_kept && let Some(known) = self.shaded.get(&key) {
            return Some(known.clone());
        }
        // Coarser if many pieces may lie over each other.
        let each = (self.shades as f64 * MAX_SHADE / MAX_SHADING).max(1.0);
        let each = each * (1.0 + parts as f64 / 200.0);
        let room = (MAX_SHADE.min(self.shading / 8.0) / each).max(1.0e4);
        let scale = (room / area.area()).sqrt().min(2.0 * self.zoom);
        // Even the smallest has to be set up.
        let cost = (area.area() * scale * scale).max(256.0) * each;
        if cost > self.shading {
            self.notes
                .insert("has so many gradients that some of them are left out");
            return None;
        }
        self.shading -= cost;
        self.look_at_clock();
        let made = pattern.encode().render_texture(area, scale as f32);
        let picture = self.picture(made.data, 4, made.width, made.height)?;
        let size = Size::new(
            f64::from(made.width) / scale,
            f64::from(made.height) / scale,
        );
        if is_kept {
            self.shaded.insert(key, (picture.clone(), size));
        }
        Some((picture, size))
    }

    /// Draws an outline. `by` leads to the page.
    fn shape(&mut self, path: &BezPath, by: Affine, paint: &PdfPaint<'a>, mode: &DrawMode) {
        let (fill, line) = match mode {
            DrawMode::Fill(rule) => (Some(*rule), None),
            DrawMode::Stroke(s) => (None, Some(s)),
            DrawMode::FillAndStroke(rule, s) => (Some(*rule), Some(s)),
            DrawMode::Invisible => return,
        };
        self.count(path.elements().len());
        if !transform(by).is_drawable() {
            // Lines drawn flat are still seen; areas are not.
            return;
        }
        let items = outline(path, by);
        if !items.iter().all(is_sound) {
            return;
        }
        let Some((from, to)) = crate::curve::bounds(&items) else {
            return;
        };
        let wide = line.map_or(0.0, |s| {
            f64::from(s.line_width).abs() * most_scale(by) * 2.0 + 1.0
        });
        // What lies beside the page does not come along.
        if to.x < -wide
            || to.y < -wide
            || from.x > self.size.w + wide
            || from.y > self.size.h + wide
        {
            return;
        }
        let even_odd = fill == Some(FillRule::EvenOdd);
        let ready = self.paint(paint);
        if fill.is_some() && ready.is_none() {
            self.shade(items.clone(), even_odd, paint);
        }
        let middle = || Paint::Solid(Color::Luma(0.5, 1.0));
        let Some(line) = line else {
            if ready.is_some() {
                self.top().push(
                    Point::ZERO,
                    Item::Shape(Shape {
                        path: items,
                        fill: ready,
                        even_odd,
                        stroke: None,
                    }),
                );
            }
            return;
        };
        if let Some(scale) = even_scale(by) {
            let stroke = stroke(line, scale, 1.0, ready.clone().unwrap_or_else(middle));
            self.top().push(
                Point::ZERO,
                Item::Shape(Shape {
                    path: items,
                    fill: ready.filter(|_| fill.is_some()),
                    even_odd,
                    stroke: Some(Box::new(stroke)),
                }),
            );
            return;
        }
        // The line is wider in one direction than in the other.
        let back = transform(by.inverse());
        let seen = |paint: Paint| match paint {
            Paint::Placed(p) => Paint::Placed(Arc::new(Placed {
                ts: back.pre_concat(p.ts),
                kind: p.kind.clone(),
            })),
            other => other,
        };
        let ready = ready.map(seen);
        let mut inner = Frame::new(self.size);
        inner.push(
            Point::ZERO,
            Item::Shape(Shape {
                path: outline(path, Affine::IDENTITY),
                fill: ready.clone().filter(|_| fill.is_some()),
                even_odd,
                stroke: Some(Box::new(stroke(
                    line,
                    1.0,
                    most_scale(by),
                    ready.unwrap_or_else(middle),
                ))),
            }),
        );
        put(self.top(), inner, transform(by), None, None);
    }

    /// A picture made from bytes with one, three or four to a pixel.
    fn picture(&mut self, data: Vec<u8>, each: usize, w: u32, h: u32) -> Option<Arc<Picture>> {
        if data.len() != w as usize * h as usize * each {
            return None;
        }
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(match each {
            1 => png::ColorType::Grayscale,
            3 => png::ColorType::Rgb,
            _ => png::ColorType::Rgba,
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .and_then(|mut w| w.write_image_data(&data))
            .ok()?;
        Some(Arc::new(file(out, ImageFormat::Png, w, h)))
    }

    /// Looks whether a picture and its masks can be read without harm.
    fn fits(&mut self, stream: &Stream<'_>, w: u32, h: u32) -> bool {
        let masks = ["SMask", "Mask"].map(|name| stream.dict().get::<Stream<'_>>(name));
        let masks = masks.iter().flatten().map(|m| {
            let pixels = side(m, "Width", "W").saturating_mul(side(m, "Height", "H"));
            (m, pixels)
        });
        let all = std::iter::once((stream, u64::from(w) * u64::from(h))).chain(masks);
        for (part, mut pixels) in all {
            self.look_at_clock();
            let inner = unpacked(part, MAX_UNPACKED).filter(|_| shared_scans(part).is_some());
            let Some(inner) = inner else {
                self.notes.insert(TOO_MANY);
                return false;
            };
            pixels = pixels.max(inner.pixels);
            if !self.pixels(pixels) {
                return false;
            }
        }
        true
    }

    /// Counts the pixels of a picture before it is read.
    fn pixels(&mut self, pixels: u64) -> bool {
        if pixels > self.engine.limits.max_image_pixels {
            self.notes.insert(TOO_MANY);
            return false;
        }
        self.engine.picture_pixels = self.engine.picture_pixels.saturating_add(pixels);
        if self.engine.picture_pixels > self.engine.limits.max_total_image_pixels {
            let max = self.engine.limits.max_total_image_pixels;
            self.stop(Error::Limit(format!(
                "the pictures of the document have more than {max} pixels together"
            )));
        }
        true
    }

    /// A picture of one colour that is let through in some places.
    fn stencil(&mut self, stencil: &hayro_interpret::StencilImage<'_, '_>, key: u128) -> Shown {
        self.look_at_clock();
        let mut found = None;
        stencil.with_stencil(
            |mask, paint| {
                let color = match paint {
                    PdfPaint::Color(c) => Some(c.to_rgba().to_rgba8()),
                    PdfPaint::Pattern(_) => None,
                };
                found = Some((mask, color));
            },
            None,
        );
        let Some((mask, color)) = found else {
            self.notes.insert(UNREADABLE);
            return None;
        };
        let [r, g, b, a] = color.unwrap_or_else(|| {
            self.notes
                .insert("has a stencil filled with a pattern, which is drawn in grey");
            [128, 128, 128, 255]
        });
        if let Some(known) = self.pictures.get(&(key, [r, g, b, a])) {
            return known.clone();
        }
        let data = mask
            .data
            .iter()
            .flat_map(|m| [r, g, b, (u16::from(*m) * u16::from(a) / 255) as u8])
            .collect();
        let scale = (
            f64::from(mask.scale_factors.0),
            f64::from(mask.scale_factors.1),
        );
        let made = self.picture(data, 4, mask.width, mask.height);
        let made = made.map(|p| (p, scale));
        self.pictures.insert((key, [r, g, b, a]), made.clone());
        made
    }

    fn raster(
        &mut self,
        image: &hayro_interpret::RasterImage<'_>,
    ) -> Option<(Arc<Picture>, f64, f64)> {
        let (w, h) = (image.width(), image.height());
        if let Some((jpeg, colors)) = plain_jpeg(image.stream(), w, h) {
            // Its colours are what the PDF says, not what the photo says.
            let profile = colors.and_then(|(n, profile)| self.profile(&profile, n));
            let data = profile.as_ref().map(|p| p.0.as_slice());
            let jpeg = crate::profile::put(&jpeg, ImageFormat::Jpeg, data)?;
            let mut made = file(jpeg, ImageFormat::Jpeg, w, h);
            made.profile = profile.map(|p| p.1);
            return Some((Arc::new(made), 1.0, 1.0));
        }
        let mut found = None;
        let stream = image.stream();
        image.with_rgba(|image, alpha| found = Some((image, alpha)), None);
        let (image, alpha) = found?;
        let (w, h) = (image.width(), image.height());
        let (sx, sy) = image.scale_factors();
        let (data, each) = match image {
            ImageData::Rgb(d) => (d.data, 3),
            ImageData::Luma(d) => (d.data, 1),
        };
        let (data, each) = match self.own_colors(stream, &data, each) {
            Some(rgb) => (rgb, 3),
            None => (data, each),
        };
        let picture = match alpha {
            Some(alpha) => {
                let data = with_alpha(&data, each, w, h, &alpha)?;
                self.picture(data, 4, w, h)?
            }
            None => self.picture(data, each, w, h)?,
        };
        Some((picture, f64::from(sx), f64::from(sy)))
    }

    /// Pixels in sRGB, if the picture is in a JPEG 2000 file that brings the
    /// profile of its colours and the PDF says nothing about them.
    fn own_colors(&mut self, stream: &Stream<'_>, data: &[u8], each: usize) -> Option<Vec<u8>> {
        if filters(stream).as_slice() != [Filter::Jpeg2000]
            || stream.dict().contains_key("ColorSpace")
        {
            return None;
        }
        let packed = stream.raw_data();
        let profile = jpeg2000_profile(&packed)?;
        if let Err(e) = self.engine.ticks(500) {
            self.stop(e);
        }
        let reader = crate::profile::Reader::new(profile, u8::try_from(each).ok()?).ok()?;
        if reader.is_srgb() {
            return None;
        }
        reader.to_srgb(data).ok()
    }

    /// The colour profile of a picture, if it is one that can be used and says
    /// something else than sRGB.
    fn profile(&mut self, stream: &Stream<'_>, colors: u8) -> Option<Profile> {
        let dict = stream.dict().data();
        let key = (dict.as_ptr() as usize, dict.len(), colors);
        if let Some(known) = self.profiles.get(&key) {
            return known.clone();
        }
        // Reading one takes up to some milliseconds.
        if let Err(e) = self.engine.ticks(500) {
            self.stop(e);
        }
        let data = stream.decoded_data().unwrap_or_default();
        let made = crate::profile::Reader::new(&data, colors)
            .ok()
            .filter(|r| !r.is_srgb())
            .and_then(|r| Some((crate::profile::whole(&data)?.to_vec(), r.version())))
            .map(Arc::new);
        self.profiles.insert(key, made.clone());
        made
    }

    /// The letters of a run as text, if their font can be embedded. Says
    /// which of them were not written.
    fn letters(&mut self, run: &GlyphRun<'_, 'a>, by: Affine, paint: &Paint) -> Vec<bool> {
        let mut left = vec![true; run.glyphs().len()];
        // Words in a mask or a pattern are only a shape.
        if self.shaping > 0 {
            return left;
        }
        // The text that is being written: its font, the way from its
        // coordinates to the page, and where its last glyph stands.
        let mut open: Option<(usize, Affine, f64, TextRun)> = None;
        for (i, positioned) in run.glyphs().iter().enumerate() {
            let PdfGlyph::Outline(glyph) = &**positioned else {
                continue;
            };
            let Some(text) = glyph.as_unicode().map(|t| match t {
                BfString::Char(c) => c.to_string(),
                BfString::String(s) => s,
            }) else {
                continue;
            };
            if text.is_empty() || text.len() > 64 || text.contains(has_no_place) {
                continue;
            }
            let Some(font) = self.made(glyph) else {
                continue;
            };
            let at = by * positioned.transform();
            let [a, b, c, d, x, y] = at.as_coeffs();
            let size = c.hypot(d) * 1000.0;
            if !(size > 1e-3 && size < 1.0e5 && a.hypot(b) > 1e-9)
                || !transform(at * Affine::scale(1000.0)).is_drawable()
            {
                continue;
            }
            let wide = glyph.advance_width().filter(|w| w.is_finite());
            let wide = wide.unwrap_or(500.0);
            let made = &mut self.fonts[font];
            let number = glyph.glyph_id().to_u32();
            // The first glyph of a font stands for those that are missing. It
            // is no letter, whatever the file says.
            if number == 0 && made.built.is_none() {
                continue;
            }
            let Some(id) = made.glyph(glyph, wide) else {
                continue;
            };
            let around = *made.boxes.entry(number).or_insert_with(|| {
                let path = glyph.outline();
                let around = path.bounding_box();
                // Nobody sees what is as thin as that.
                let thin = around.width().min(around.height());
                (!path.elements().is_empty() && thin >= THINNEST).then_some(around)
            });
            let wide = f64::from(wide);
            left[i] = false;
            let blank = text.chars().all(char::is_whitespace);
            let Some(around) = around.or_else(|| blank.then_some(Rect::ZERO)) else {
                // Nobody can see it, so it must not stay as a word. Signs that
                // only say where a line may end are no words.
                if !text
                    .chars()
                    .all(|c| matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}'))
                {
                    self.notes.insert(UNSEEN);
                }
                continue;
            };
            // What lies beside the page does not come along.
            let around = at.transform_rect_bbox(around);
            if !blank
                && (around.x1 < 0.0
                    || around.y1 < 0.0
                    || around.x0 > self.size.w
                    || around.y0 > self.size.h)
                || blank && !(-size..=self.size.w + size).contains(&x)
                || blank && !(-size..=self.size.h + size).contains(&y)
            {
                continue;
            }
            if text.chars().count() > MANY {
                self.notes.insert(WORDY);
            }
            self.count(1);
            let place = at * Affine::scale_non_uniform(1000.0 / size, -1000.0 / size);
            let next = open.as_ref().and_then(|(f, first, _, t)| {
                let same = first
                    .as_coeffs()
                    .iter()
                    .zip(place.as_coeffs())
                    .take(4)
                    .all(|(a, b)| (a - b).abs() < 1e-4);
                let here = first.inverse() * kurbo::Point::new(x, y);
                (*f == font
                    && same
                    && (t.size - size).abs() < 1e-4 * size
                    && here.y.abs() < 1e-3 * size
                    && t.text.len() < 4096)
                    .then_some(here.x)
            });
            if next.is_none()
                && let Some((_, first, _, t)) = open.take()
            {
                self.write(first, t);
            }
            let (_, _, pen, t) = open.get_or_insert_with(|| {
                let run = TextRun {
                    font: self.fonts[font].font.clone(),
                    size,
                    fill: Paint::default(),
                    stroke: None,
                    lang: "".into(),
                    text: String::new(),
                    glyphs: Vec::new(),
                    link: None,
                };
                (font, place, 0.0, run)
            });
            let here = next.unwrap_or(0.0);
            if let Some(last) = t.glyphs.last_mut() {
                last.x_advance = here - *pen;
            }
            *pen = here;
            let from = t.text.len() as u32;
            t.text.push_str(&text);
            t.glyphs.push(Glyph {
                id,
                x_advance: wide / 1000.0 * size,
                x_offset: 0.0,
                y_offset: 0.0,
                range: from..t.text.len() as u32,
            });
            t.fill = paint.clone();
        }
        if let Some((_, first, _, t)) = open {
            self.write(first, t);
        }
        left
    }

    fn write(&mut self, place: Affine, mut run: TextRun) {
        if let Paint::Placed(p) = &run.fill {
            run.fill = Paint::Placed(Arc::new(Placed {
                ts: transform(place.inverse()).pre_concat(p.ts),
                kind: p.kind.clone(),
            }));
        }
        let mut inner = Frame::new(self.size);
        inner.push(Point::ZERO, Item::Text(run));
        put(self.top(), inner, transform(place), None, None);
    }

    /// The font of a glyph, as one that can be embedded.
    fn made(&mut self, glyph: &OutlineGlyph) -> Option<usize> {
        let key = glyph.identifier().font_key();
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let made = self.make(glyph, key);
        let index = made.map(|made| {
            self.fonts.push(made);
            self.fonts.len() - 1
        });
        self.known.insert(key, index);
        index
    }

    fn make(&mut self, glyph: &OutlineGlyph, key: u128) -> Option<Made> {
        let mut way = self.ways.get(&key).copied().unwrap_or(Way::File);
        if way == Way::Outlines {
            return None;
        }
        let source = glyph.font_data();
        let name: String = source
            .as_ref()
            .and_then(|s| s.postscript_name.as_deref())
            .unwrap_or("Embedded")
            .chars()
            .filter(|c| c.is_ascii_graphic())
            .take(60)
            .collect();
        let id = self.engine.font_number()?;
        let widths = BTreeMap::new();
        let file = source
            .filter(|_| way == Way::File)
            .and_then(|s| renewed((*s.data).as_ref(), id))
            .and_then(|data| Font::from_document(data, id, &name));
        let (font, built) = if let Some(font) = file {
            (font, None)
        } else {
            way = Way::Built;
            let glyphs = vec![glyph_program(&BezPath::new(), 0.0)?];
            let font = Font::from_document(built(&glyphs, &widths, id)?, id, &name)?;
            (font, Some((glyphs, HashMap::new())))
        };
        self.ways.insert(key, way);
        self.engine.keep_font(&font);
        Some(Made {
            font,
            key,
            built,
            widths,
            boxes: HashMap::new(),
        })
    }
}

/// Letters that cannot stand in a document as what they are: they have no
/// meaning that others know, or turn or hide those around them. They are
/// drawn as outlines.
fn has_no_place(c: char) -> bool {
    c.is_control() && !c.is_whitespace()
        || matches!(u32::from(c),
            0xe000..=0xf8ff | 0xf_0000.. | 0xfeff | 0xfff9..=0xfffd | 0x202a..=0x202e
            | 0x2066..=0x2069 | 0xe_0000..=0xe_007f)
        || u32::from(c) & 0xfffe == 0xfffe
}

fn is_sound(item: &PathItem) -> bool {
    let ok = |p: &Point| p.x.abs() < 1.0e7 && p.y.abs() < 1.0e7;
    match item {
        PathItem::Move(p) | PathItem::Line(p) => ok(p),
        PathItem::Cubic(a, b, c) => ok(a) && ok(b) && ok(c),
        PathItem::Close => true,
    }
}

fn file(data: Vec<u8>, format: ImageFormat, width: u32, height: u32) -> Picture {
    Picture {
        name: "a picture of a PDF".into(),
        data: Arc::new(data),
        format,
        width,
        height,
        dpi: 72.0,
        turn: 1,
        profile: None,
        drawing: None,
    }
}

/// The colour profile within a JPEG 2000 file, if its colours are said by one.
fn jpeg2000_profile(data: &[u8]) -> Option<&[u8]> {
    /// The content of the first box of a kind.
    fn first<'d>(mut data: &'d [u8], kind: &[u8; 4]) -> Option<&'d [u8]> {
        // There are a few of them in front of the picture itself.
        for _ in 0..100 {
            let (head, rest) = data.split_at_checked(8)?;
            let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let (begin, size) = match size {
                0 => (8, data.len()),
                1 => {
                    let long = u64::from_be_bytes(rest.get(..8)?.try_into().ok()?);
                    (16, usize::try_from(long).ok()?)
                }
                _ => (8, size),
            };
            let inner = data.get(begin..size.min(data.len()))?;
            if head[4..] == *kind {
                return Some(inner);
            }
            data = data.get(size..)?;
        }
        None
    }
    // Other programs use the first as well. 1 stands for a space with a number.
    match first(first(data, b"jp2h")?, b"colr")? {
        [2, _, _, profile @ ..] => Some(profile),
        _ => None,
    }
}

/// How many colours a photo has and their profile, if it has one.
type PhotoColors<'s> = Option<(u8, Stream<'s>)>;

/// A photo that can go into the document as it is, without what it says
/// about its making, and the profile of its colours with their number.
fn plain_jpeg<'s>(stream: &Stream<'s>, w: u32, h: u32) -> Option<(Vec<u8>, PhotoColors<'s>)> {
    let dict = stream.dict();
    if filters(stream).as_slice() != [Filter::Jpeg]
        || ["Decode", "SMask", "Mask", "SMaskInData", "DecodeParms"]
            .iter()
            .any(|key| dict.contains_key(key))
    {
        return None;
    }
    let space = dict.get::<Name<'_>>(b"ColorSpace");
    let (n, profile) = if let Some(name) = &space {
        match &**name {
            b"DeviceRGB" => (3, None),
            b"DeviceGray" => (1, None),
            _ => return None,
        }
    } else {
        let mut items = dict
            .get::<Array<'_>>(b"ColorSpace")?
            .iter::<Object<'_>>()
            .collect::<Vec<_>>()
            .into_iter();
        match (items.next(), items.next()) {
            (Some(Object::Name(kind)), Some(Object::Stream(profile))) if *kind == *b"ICCBased" => {
                let n = profile.dict().get::<u8>(b"N")?;
                (n, Some((n, profile)))
            }
            _ => return None,
        }
    };
    let data = stream.raw_data();
    let (format, jw, jh, _) = crate::image::probe(&data).ok()?;
    if format != ImageFormat::Jpeg
        || (jw, jh) != (w, h)
        || crate::image::jpeg_colors(&data) != Some(n)
    {
        return None;
    }
    let (_, clean) = crate::image::cleaned(&data, ImageFormat::Jpeg);
    Some((clean.unwrap_or_else(|| data.into_owned()), profile))
}

/// Puts how opaque each pixel is to its colour. The two may differ in size.
fn with_alpha(data: &[u8], each: usize, w: u32, h: u32, alpha: &LumaData) -> Option<Vec<u8>> {
    let (w, h) = (w as usize, h as usize);
    let (aw, ah) = (alpha.width as usize, alpha.height as usize);
    if aw == 0 || ah == 0 || data.len() != w * h * each || alpha.data.len() != aw * ah {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for (i, pixel) in data.chunks_exact(each).enumerate() {
        let (x, y) = (i % w, i / w);
        let a = alpha.data[(y * ah / h) * aw + x * aw / w];
        match pixel {
            [r, g, b] => out.extend([*r, *g, *b, a]),
            _ => out.extend([pixel[0], pixel[0], pixel[0], a]),
        }
    }
    Some(out)
}

/// A font file from its tables.
fn font_file(kind: [u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>, id: usize) -> Option<Vec<u8>> {
    tables.sort_by_key(|t| t.0);
    let n = u16::try_from(tables.len()).ok().filter(|n| *n > 0)?;
    let power = n.ilog2();
    let range = (1_u16 << power) * 16;
    let mut out = kind.to_vec();
    for v in [n, range, power as u16, n * 16 - range] {
        out.extend(v.to_be_bytes());
    }
    let mut at = 12 + tables.len() * 16;
    for (tag, data) in &mut tables {
        if tag == b"head" {
            // Makes the file different from every other one, also from one
            // that was built to be mistaken for it.
            data.get_mut(8..12)?
                .copy_from_slice(&(0x4d45_4400_u32 ^ u32::try_from(id).ok()?).to_be_bytes());
        }
        out.extend(*tag);
        out.extend([0; 4]);
        out.extend(u32::try_from(at).ok()?.to_be_bytes());
        out.extend(u32::try_from(data.len()).ok()?.to_be_bytes());
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Some(out)
}

/// A TrueType or OpenType font with only the tables that draw its glyphs.
fn renewed(data: &[u8], id: usize) -> Option<Vec<u8>> {
    const KEEP: [&[u8; 4]; 11] = [
        b"CFF ", b"cvt ", b"fpgm", b"gasp", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp",
        b"prep",
    ];
    let kind: [u8; 4] = data.get(..4)?.try_into().ok()?;
    if !matches!(&kind, [0, 1, 0, 0] | b"true" | b"OTTO") {
        return None;
    }
    let n = u16::from_be_bytes([*data.get(4)?, *data.get(5)?]) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for i in 0..n.min(64) {
        let entry = data.get(12 + i * 16..28 + i * 16)?;
        let tag: [u8; 4] = entry[..4].try_into().ok()?;
        if !KEEP.contains(&&tag) || tables.iter().any(|t| t.0 == tag) {
            continue;
        }
        let number = |i: usize| {
            u32::from_be_bytes([entry[i], entry[i + 1], entry[i + 2], entry[i + 3]]) as usize
        };
        let from = number(8);
        let to = from.checked_add(number(12))?.min(data.len());
        tables.push((tag, data.get(from..to)?.to_vec()));
    }
    let kind = if &kind == b"OTTO" { kind } else { [0, 1, 0, 0] };
    font_file(kind, tables, id)
}

/// A number in an outline of a compact font, in units of 65536 to one.
fn number(out: &mut Vec<u8>, v: i32) {
    if v & 0xffff != 0 {
        out.push(255);
        out.extend(v.to_be_bytes());
        return;
    }
    let v = v >> 16;
    match v {
        -107..=107 => out.push((v + 139) as u8),
        _ => {
            out.push(28);
            out.extend((v as i16).to_be_bytes());
        }
    }
}

/// A glyph of a compact font, from its outline and its width.
fn glyph_program(path: &BezPath, wide: f32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let fixed = |v: f64| {
        // A 64th of a thousandth of the size of the letters is fine enough.
        (v.abs() < 8000.0).then(|| (v * 64.0).round() as i32 * 1024)
    };
    number(&mut out, fixed(f64::from(wide))?);
    let (mut x, mut y) = (0, 0);
    let mut go = |out: &mut Vec<u8>, p: &Point| {
        let (nx, ny) = (fixed(p.x)?, fixed(p.y)?);
        number(out, nx - x);
        number(out, ny - y);
        (x, y) = (nx, ny);
        Some(())
    };
    let mut open = false;
    for item in outline(path, Affine::IDENTITY) {
        match item {
            PathItem::Move(p) => {
                go(&mut out, &p)?;
                out.push(21);
                open = true;
            }
            PathItem::Close => open = false,
            _ if !open => return None,
            PathItem::Line(p) => {
                go(&mut out, &p)?;
                out.push(5);
            }
            PathItem::Cubic(a, b, c) => {
                for p in [a, b, c] {
                    go(&mut out, &p)?;
                }
                out.push(8);
            }
        }
    }
    out.push(14);
    (out.len() <= 65_535).then_some(out)
}

/// Writes the index of a compact font.
fn index(out: &mut Vec<u8>, entries: &[&[u8]]) {
    out.extend((entries.len() as u16).to_be_bytes());
    if entries.is_empty() {
        return;
    }
    out.push(4);
    let mut at = 1_u32;
    out.extend(at.to_be_bytes());
    for entry in entries {
        at += entry.len() as u32;
        out.extend(at.to_be_bytes());
    }
    for entry in entries {
        out.extend_from_slice(entry);
    }
}

/// An OpenType font of glyphs that were drawn from their outlines.
fn built(glyphs: &[Vec<u8>], widths: &BTreeMap<u16, f32>, id: usize) -> Option<Vec<u8>> {
    let n = u16::try_from(glyphs.len()).ok().filter(|n| *n > 0)?;
    let mut front = vec![1, 0, 4, 4];
    index(&mut front, &[b"Embedded"]);
    // All numbers in the dictionary have the same length, so that it is
    // known where the parts come to lie.
    let whole = |v: usize| {
        let mut b = vec![29];
        b.extend((v as u32).to_be_bytes());
        b
    };
    let top = |chars: usize, set: usize, private: usize| {
        let mut top = [whole(set), vec![15], whole(chars), vec![17]].concat();
        top.extend([whole(4), whole(private), vec![18]].concat());
        top
    };
    let parts = |chars, set, private| {
        let mut data = front.clone();
        index(&mut data, &[&top(chars, set, private)]);
        // No strings and no shared outlines.
        data.extend([0; 4]);
        data
    };
    let set = parts(0, 0, 0).len();
    let private = set + if n > 1 { 5 } else { 1 };
    let chars = private + 4;
    let mut data = parts(chars, set, private);
    // The glyphs are named one after the other.
    if n > 1 {
        data.extend([2, 0, 1]);
        data.extend((n - 2).to_be_bytes());
    } else {
        data.push(0);
    }
    // Widths are written as they are.
    data.extend([139, 20, 139, 21]);
    index(
        &mut data,
        &glyphs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    );

    let mut head = vec![0; 54];
    head[..4].copy_from_slice(&[0, 1, 0, 0]);
    head[12..16].copy_from_slice(&0x5f0f_3cf5_u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
    // The box around all glyphs.
    for (at, v) in [(36, -500_i16), (38, -500), (40, 1500), (42, 1500)] {
        head[at..at + 2].copy_from_slice(&v.to_be_bytes());
    }
    let mut hhea = vec![0; 36];
    hhea[..4].copy_from_slice(&[0, 1, 0, 0]);
    hhea[4..6].copy_from_slice(&800_i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200_i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&n.to_be_bytes());
    let mut hmtx = Vec::with_capacity(n as usize * 4);
    for glyph in 0..n {
        let wide = widths
            .get(&glyph)
            .map_or(0.0, |w| w.round().clamp(0.0, 65535.0));
        hmtx.extend((wide as u16).to_be_bytes());
        hmtx.extend([0; 2]);
    }
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend(n.to_be_bytes());
    font_file(
        *b"OTTO",
        vec![
            (*b"CFF ", data),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"maxp", maxp),
        ],
        id,
    )
}

impl<'a> Device<'a> for Painter<'_, '_, '_> {
    fn begin_marked_content(&mut self, _: &[u8], properties: Option<&Dict<'_>>) {
        let hidden = properties.is_some_and(|p| self.layers_shown.hides(p));
        self.hidden.push(hidden);
    }

    fn end_marked_content(&mut self) {
        self.hidden.pop();
    }

    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if self.is_hidden() {
            return;
        }
        self.watch(path, props.transform, &props.paint, mode);
        self.over(props.soft_mask.as_ref(), props.blend_mode, |this| {
            this.shape(path, props.transform, &props.paint, mode);
        });
    }

    fn push_clip_path(&mut self, clip: &ClipPath) {
        self.count(clip.path.elements().len());
        let mut layer = Layer::new(self.size);
        let path = outline(&clip.path, Affine::IDENTITY);
        // An area without an outline shows nothing.
        let sound = path.iter().all(is_sound) && !path.is_empty();
        layer.clip = Some(if sound { path } else { rect_path(Size::ZERO) });
        if clip.fill == FillRule::EvenOdd {
            layer.effect = Some(Effect {
                even_odd: true,
                ..Effect::default()
            });
        }
        self.open(layer);
    }

    fn push_transparency_group(
        &mut self,
        opacity: f32,
        mask: Option<SoftMask<'a>>,
        mode: BlendMode,
        isolated: bool,
        _: bool,
    ) {
        let mask = mask.map(|m| self.mask(&m));
        let mut layer = Layer::new(self.size);
        let effect = Effect {
            opacity: f64::from(opacity).clamp(0.0, 1.0),
            isolated,
            mix: mix(mode),
            mask,
            even_odd: false,
        };
        // By itself, being isolated changes nothing that can be seen here.
        let plain = effect.opacity >= 1.0 && effect.mix == Mix::Normal && effect.mask.is_none();
        layer.effect = (!plain).then_some(effect);
        self.open(layer);
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        if self.cuts {
            // The outlines of these letters are kept to cut other things.
            for positioned in run.glyphs() {
                if let PdfGlyph::Outline(glyph) = &**positioned {
                    self.count(glyph.outline().elements().len());
                }
            }
        }
        if matches!(mode, DrawMode::Invisible) {
            self.notes.insert(UNSEEN);
            return;
        }
        if self.is_hidden() {
            return;
        }
        let is_watching = std::mem::take(&mut self.is_watching);
        if is_watching {
            let seen = self.seen();
            for positioned in run.glyphs() {
                let text = match positioned.as_unicode() {
                    Some(BfString::Char(c)) => Some(c.to_string()),
                    Some(BfString::String(s)) => Some(s),
                    None => None,
                };
                let at = props.transform * positioned.transform();
                let around = match &**positioned {
                    PdfGlyph::Outline(glyph) => {
                        let path = glyph.outline();
                        // Without an outline there is nothing to see.
                        (!path.elements().is_empty())
                            .then(|| at.transform_rect_bbox(path.bounding_box()))
                    }
                    PdfGlyph::Type3(_) => {
                        let at = at * kurbo::Point::ZERO;
                        Some(Rect::from_points(at, at))
                    }
                };
                let around = around.unwrap_or(Rect::new(-1e9, -1e9, -1e9, -1e9));
                if let Some(watch) = self.watches.last_mut() {
                    let line = match mode {
                        DrawMode::Stroke(line) | DrawMode::FillAndStroke(_, line) => {
                            f64::from(line.line_width).abs() * most_scale(props.transform)
                        }
                        _ => 0.0,
                    };
                    let glyph = Letterform {
                        text,
                        around,
                        place: at,
                        is_drawn_freely: matches!(**positioned, PdfGlyph::Type3(_)),
                        line,
                    };
                    watch.letter(glyph, seen);
                }
            }
        }
        self.over(props.soft_mask.as_ref(), props.blend_mode, |this| {
            let mut left = vec![true; run.glyphs().len()];
            if matches!(mode, DrawMode::Fill(_))
                && let Some(paint) = this.paint(&props.paint)
            {
                left = this.letters(run, props.transform, &paint);
            }
            for (positioned, left) in run.glyphs().iter().zip(left) {
                match &**positioned {
                    PdfGlyph::Outline(glyph) if left => {
                        this.outline_glyph(
                            &glyph.outline(),
                            props.transform,
                            positioned.transform(),
                            &props.paint,
                            mode,
                        );
                    }
                    PdfGlyph::Outline(_) => {}
                    PdfGlyph::Type3(glyph) => {
                        this.count(0);
                        glyph.interpret(
                            this,
                            props.transform,
                            positioned.transform(),
                            &props.paint,
                        );
                    }
                }
            }
        });
        self.is_watching = is_watching;
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.count(0);
        if self.is_hidden() {
            return;
        }
        let (w, h) = (image.width(), image.height());
        let key = image.cache_key();
        let shown = match &image {
            Image::Stencil(stencil) => {
                let looked = self.stencils.get(&key).copied();
                let fits = match looked {
                    // To learn its colour it has to be read each time.
                    Some(true) => self.pixels(u64::from(w) * u64::from(h) / 16),
                    Some(false) => false,
                    None => self.fits(stencil.stream(), w, h),
                };
                self.stencils.insert(key, fits);
                fits.then(|| self.stencil(stencil, key)).flatten()
            }
            Image::Raster(raster) => {
                if let Some(known) = self.pictures.get(&(key, [0; 4])) {
                    known.clone()
                } else {
                    let mut made = None;
                    if self.fits(raster.stream(), w, h) {
                        self.look_at_clock();
                        made = self.raster(raster).map(|(p, x, y)| (p, (x, y)));
                        if made.is_none() {
                            self.notes.insert(UNREADABLE);
                        }
                    }
                    self.pictures.insert((key, [0; 4]), made.clone());
                    made
                }
            }
        };
        let Some((picture, scale)) = shown else {
            return;
        };
        let at = transform(props.transform * Affine::scale_non_uniform(scale.0, scale.1));
        if !at.is_drawable() {
            return;
        }
        let size = picture.natural();
        if self.is_watching {
            let path = Rect::new(0.0, 0.0, size.w, size.h).to_path(0.1);
            let scale = Affine::scale_non_uniform(scale.0, scale.1);
            let path = props.transform * scale * path;
            let seen = self.seen();
            if let Some(last) = self.watches.last_mut() {
                last.picture(path.bounding_box(), seen);
            }
            self.cover(&path, false, seen, 1.0);
        }
        self.over(props.soft_mask.as_ref(), props.blend_mode, |this| {
            let mut inner = Frame::new(size);
            inner.push(
                Point::ZERO,
                Item::picture(ImageItem {
                    picture,
                    size,
                    smooth: size.w * size.h > 1024.0,
                    alt: None,
                }),
            );
            put(this.top(), inner, at, None, None);
        });
    }

    fn pop_clip(&mut self) {
        self.close();
    }

    fn pop_transparency_group(&mut self) {
        self.close();
    }
}

impl<'a> Painter<'_, '_, '_> {
    /// Draws how a field looks. `place` is the way from there to the page.
    fn field(
        &mut self,
        look: &Stream<'a>,
        outer: &Resources<'a>,
        place: Affine,
        mut context: Context<'a>,
    ) {
        let dict = look.dict();
        let (Some([x0, y0, x1, y1]), Ok(data)) =
            (dict.get::<[f64; 4]>("BBox"), look.decoded_data())
        else {
            return;
        };
        let area = Rect::new(x0, y0, x1, y1).abs().to_path(0.1);
        let open = self.layers.len();
        self.push_clip_path(&ClipPath {
            path: place * area,
            fill: FillRule::NonZero,
        });
        let own = dict.get::<Dict<'a>>("Resources").map(Resources::new);
        interpret(
            TypedIter::new(&data),
            own.as_ref().unwrap_or(outer),
            &mut context,
            self,
        );
        while self.layers.len() > open.max(1) {
            self.close();
        }
    }

    fn is_hidden(&self) -> bool {
        self.hidden.contains(&true)
    }

    /// Draws a glyph by its outline. The width of a line around it is that of
    /// the text, not of the glyph.
    fn outline_glyph(
        &mut self,
        path: &BezPath,
        by: Affine,
        place: Affine,
        paint: &PdfPaint<'a>,
        mode: &DrawMode,
    ) {
        self.shape(&(place * path.clone()), by, paint, mode);
    }
}
