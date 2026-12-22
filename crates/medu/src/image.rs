//! Pictures and the files a caller hands over.
//!
//! Medu never opens a file and never goes to the network. A picture is
//! either one of the files the caller passed in by name, or it is written
//! into the document as a `data:` address.

use std::collections::BTreeMap;
use std::sync::Arc;

/// The bytes of a file, shared.
pub type FileBytes = Arc<Vec<u8>>;

/// The largest single file, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// The most files.
pub const MAX_FILES: usize = 4096;
/// The most bytes of all files together.
pub const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// The files a document may refer to by name.
#[derive(Debug, Clone, Default)]
pub struct Files {
    map: BTreeMap<String, FileBytes>,
    bytes: usize,
}

impl Files {
    /// No files.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file under a name. Returns `false`, and adds nothing, if the
    /// file or the whole set would be too large, or the name is empty.
    pub fn insert(&mut self, name: impl Into<String>, data: Vec<u8>) -> bool {
        let name = name.into();
        if name.is_empty()
            || name.len() > 1024
            || data.len() > MAX_FILE_BYTES
            || self.bytes + data.len() > MAX_TOTAL_BYTES
            || (self.map.len() >= MAX_FILES && !self.map.contains_key(&name))
        {
            return false;
        }
        self.bytes += data.len();
        if let Some(old) = self.map.insert(name, Arc::new(data)) {
            self.bytes -= old.len();
        }
        true
    }

    /// The file of a name.
    pub fn get(&self, name: &str) -> Option<&FileBytes> {
        self.map.get(name)
    }

    /// The bytes a source names: a file handed over, or a `data:` address.
    pub fn resolve(&self, src: &str) -> Result<FileBytes, String> {
        match data_uri(src) {
            Some(bytes) => bytes.map(Arc::new),
            None => self.get(src).cloned().ok_or_else(|| {
                let (message, hint) = self.missing(src);
                format!("{message}; {hint}")
            }),
        }
    }

    /// What to say of a file that is not there, and what to do about it.
    pub(crate) fn missing(&self, src: &str) -> (String, String) {
        let names: Vec<&str> = self.names().take(2000).collect();
        let near = crate::decode::suggest(src, &names).map_or(String::new(), |h| format!("{h}; "));
        let shown: String = src.chars().take(60).collect();
        (
            format!("there is no file named \"{shown}\""),
            format!("{near}a file is handed over by name or written as a data: address"),
        )
    }

    /// The names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.map.keys().map(String::as_str)
    }

    /// Whether there are no files.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Whether a file is a PDF.
pub fn is_pdf(data: &[u8]) -> bool {
    data[..data.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
}

/// The kind of a picture file, told from its first bytes, never from its
/// name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF; the first frame is shown.
    Gif,
    /// WebP.
    WebP,
    /// SVG.
    Svg,
}

/// A picture ready to be placed.
#[derive(Debug, Clone)]
pub struct Picture {
    /// What the document calls it, shortened, for messages.
    pub name: String,
    /// The file.
    pub data: FileBytes,
    /// Its kind.
    pub format: ImageFormat,
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// Pixels per inch, as the file says, or 72.
    pub dpi: f64,
    /// How the camera was held: 1 for upright, up to 8 as in Exif.
    pub turn: u8,
    /// The version of its colour profile, if it brings one that can be used.
    pub(crate) profile: Option<crate::profile::Version>,
    /// What a file of lines and areas draws.
    pub drawing: Option<Drawing>,
}

/// A drawing read from a file.
#[derive(Debug, Clone)]
pub struct Drawing {
    /// What it draws; the size is that of the visible part.
    pub frame: Arc<crate::frame::Frame>,
    /// How many items it has, with those within others.
    pub items: usize,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) || self.data == other.data
    }
}

impl Picture {
    /// Its own size in units of which 96 make an inch, as the web counts.
    pub fn natural(&self) -> crate::geom::Size {
        self.drawing.as_ref().map_or_else(
            || {
                let (w, h) = (f64::from(self.width), f64::from(self.height));
                if self.turn >= 5 {
                    crate::geom::Size::new(h, w)
                } else {
                    crate::geom::Size::new(w, h)
                }
            },
            |d| d.frame.size,
        )
    }

    /// Whether the file can go into a web page as it is: one picture that
    /// stands still, in colours every program reads the same way.
    pub fn is_plain(&self) -> bool {
        let d: &[u8] = &self.data;
        match self.format {
            ImageFormat::Png => !png_moves(d),
            ImageFormat::Jpeg => jpeg_colors(d).is_some_and(|n| n <= 3),
            ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Svg => false,
        }
    }
}

/// How many colours each pixel of a file has, without how opaque it is.
pub(crate) fn colors(d: &[u8], format: ImageFormat) -> Option<u8> {
    match format {
        ImageFormat::Png => Some(if matches!(d.get(25)?, 0 | 4) { 1 } else { 3 }),
        ImageFormat::Jpeg => jpeg_colors(d),
        ImageFormat::WebP => Some(3),
        ImageFormat::Gif | ImageFormat::Svg => None,
    }
}

/// What a file says beside its pixels: how it is to be turned, and the file
/// without what a reader of the document should not learn, such as the place
/// where a photo was taken, its time and small copies of it from before it was
/// cut. `None` if there is nothing to take out.
pub fn cleaned(d: &[u8], format: ImageFormat) -> (u8, Option<Vec<u8>>) {
    let (turn, parts) = match format {
        ImageFormat::Jpeg => jpeg_parts(d),
        ImageFormat::Png => png_parts(d),
        // These are unpacked, so that only their pixels get into a document.
        ImageFormat::WebP => return (webp_turn(d).unwrap_or(1), None),
        ImageFormat::Gif | ImageFormat::Svg => return (1, None),
    };
    let size: usize = parts.iter().map(ExactSizeIterator::len).sum();
    let is_cut = is_cut(d, format);
    if size == d.len() && !is_cut {
        return (turn, None);
    }
    let mut out = Vec::with_capacity(size + 2);
    for part in parts {
        out.extend_from_slice(d.get(part).unwrap_or(&[]));
    }
    if is_cut {
        out.extend([0xff, 0xd9]);
    }
    (turn, Some(out))
}

/// Whether the end of a photo is missing, as after a download that broke off.
pub fn is_cut(d: &[u8], format: ImageFormat) -> bool {
    if format != ImageFormat::Jpeg {
        return false;
    }
    // Small copies at the beginning have ends of their own, and what stands
    // behind the end is no part of the picture.
    let (_, parts) = jpeg_parts(d);
    let is_end = |part: &std::ops::Range<usize>| {
        let part = d.get(part.clone()).unwrap_or(&[]);
        part.windows(2).any(|w| w == [0xff, 0xd9])
    };
    // The last part is the end, or what is left where the file is broken.
    !parts.last().is_some_and(is_end)
}

/// The parts of a JPEG file that are needed to show it.
fn jpeg_parts(d: &[u8]) -> (u8, Vec<std::ops::Range<usize>>) {
    let mut turn = 1;
    let mut out = Vec::new();
    out.push(0..d.len().min(2));
    let mut at = 2;
    let mut scanned = false;
    while let (Some(&mark), Some(&marker)) = (d.get(at), d.get(at + 1)) {
        // What stands between two segments belongs to neither. Programs pass
        // over it to the next marker, so it is left out, and what follows is
        // read like the rest.
        if mark != 0xff || matches!(marker, 0 | 0xff) {
            at += 1;
            continue;
        }
        match marker {
            0x01 | 0xd0..=0xd8 => {
                out.push(at..at + 2);
                at += 2;
                continue;
            }
            // Behind the end some cameras keep further pictures.
            0xd9 => {
                out.push(at..at + 2);
                return (turn, out);
            }
            _ => {}
        }
        // A segment says how long it is; one that cannot be so long is none.
        let Some(len) = be16(d, at + 2).filter(|l| *l >= 2) else {
            at += 2;
            continue;
        };
        let end = at + 2 + len as usize;
        // Nobody can use a segment in which the file breaks off.
        let Some(body) = d.get(at + 4..end) else {
            break;
        };
        let keep = match marker {
            0xe1 => {
                if let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
                    turn = orientation(tiff).unwrap_or(turn);
                }
                false
            }
            // The resolution, if no small picture comes with it, colours, and
            // how they were mixed.
            0xe0 => len == 16 && body.starts_with(b"JFIF\0"),
            0xe2 => !scanned && body.starts_with(b"ICC_PROFILE\0"),
            0xee => body.starts_with(b"Adobe"),
            // The size, the tables and the scans. No other kind is needed to
            // show a photo, whatever it holds.
            0xc0..=0xcf | 0xda..=0xdf => true,
            _ => false,
        };
        if keep {
            out.push(at..end);
        }
        at = end;
        if marker == 0xda {
            scanned = true;
            // The pixels reach to the next marker.
            let pixels = d[at..]
                .windows(2)
                .position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xff | 0xd0..=0xd7));
            let end = pixels.map_or(d.len(), |n| at + n);
            out.push(at..end);
            at = end;
        }
    }
    // What is left could not be read, so it does not go on.
    (turn, out)
}

/// The parts of a PNG file that are needed to show it.
fn png_parts(d: &[u8]) -> (u8, Vec<std::ops::Range<usize>>) {
    let mut turn = 1;
    let mut out = Vec::new();
    out.push(0..d.len().min(8));
    let mut at = 8_usize;
    while let (Some(len), Some(kind)) = (be32(d, at), d.get(at + 4..at + 8)) {
        let end = at.saturating_add(12).saturating_add(len as usize);
        let end = end.min(d.len());
        if kind == b"eXIf" {
            turn = d.get(at + 8..end).and_then(orientation).unwrap_or(turn);
        }
        // The pixels and what says how they are to be read.
        let keep = matches!(
            kind,
            b"IHDR"
                | b"PLTE"
                | b"IDAT"
                | b"IEND"
                | b"tRNS"
                | b"gAMA"
                | b"cHRM"
                | b"sRGB"
                | b"iCCP"
                | b"cICP"
                | b"sBIT"
                | b"pHYs"
                | b"bKGD"
                | b"acTL"
                | b"fcTL"
                | b"fdAT"
        );
        if keep {
            out.push(at..end);
        }
        at = end;
        if kind == b"IEND" {
            return (turn, out);
        }
    }
    // What is left is no chunk, so it does not go on.
    (turn, out)
}

fn webp_turn(d: &[u8]) -> Option<u8> {
    let mut at = 12_usize;
    loop {
        let kind = d.get(at..at + 4)?;
        let len = le16(d, at + 4)? as usize | (le16(d, at + 6)? as usize) << 16;
        if kind == b"EXIF" {
            let body = d.get(at + 8..at.checked_add(8)?.checked_add(len)?)?;
            return orientation(body.strip_prefix(b"Exif\0\0").unwrap_or(body));
        }
        at = at.checked_add(8)?.checked_add(len)?.checked_add(len % 2)?;
    }
}

/// How Exif data says that a picture is to be turned.
fn orientation(d: &[u8]) -> Option<u8> {
    let big = match d.get(..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let two = |at: usize| if big { be16(d, at) } else { le16(d, at) };
    let start = if big {
        be32(d, 4)? as usize
    } else {
        le16(d, 4)? as usize | (le16(d, 6)? as usize) << 16
    };
    let count = two(start)? as usize;
    for i in 0..count {
        let at = start.checked_add(2 + 12 * i)?;
        if two(at)? == 0x0112 {
            let turn = u8::try_from(two(at + 8)?).ok()?;
            return (1..=8).contains(&turn).then_some(turn);
        }
    }
    None
}

/// Whether a PNG file holds several pictures.
fn png_moves(d: &[u8]) -> bool {
    let mut at = 8_usize;
    while let (Some(len), Some(kind)) = (
        be32(d, at),
        d.get(at.saturating_add(4)..at.saturating_add(8)),
    ) {
        match kind {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => at = at.saturating_add(12).saturating_add(len as usize),
        }
    }
    false
}

fn be16(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        d.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn le16(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        d.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn le24(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at + 3)?;
    Some(u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16)
}

fn probe_png(d: &[u8]) -> Option<(u32, u32, f64)> {
    if d.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = be32(d, 16)?;
    let height = be32(d, 20)?;
    // Look for the resolution among the chunks in front of the pixels.
    let mut dpi = 72.0;
    let mut at = 8;
    for _ in 0..64 {
        let Some(len) = be32(d, at) else { break };
        let Some(kind) = d.get(at + 4..at + 8) else {
            break;
        };
        if kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        if kind == b"pHYs" && len == 9 {
            if let (Some(x), Some(y), Some(&unit)) =
                (be32(d, at + 8), be32(d, at + 12), d.get(at + 16))
                && unit == 1
                && x == y
                && x > 0
            {
                dpi = f64::from(x) * 0.0254;
            }
            break;
        }
        at = at
            .checked_add(12)?
            .checked_add(usize::try_from(len).ok()?)?;
    }
    Some((width, height, dpi))
}

fn probe_jpeg(d: &[u8]) -> Option<(u32, u32, f64)> {
    jpeg_frame(d).map(|(w, h, dpi, _)| (w, h, dpi))
}

/// How many colours a JPEG file mixes: four are those of a printer.
pub(crate) fn jpeg_colors(d: &[u8]) -> Option<u8> {
    jpeg_frame(d).map(|f| f.3)
}

fn jpeg_frame(d: &[u8]) -> Option<(u32, u32, f64, u8)> {
    let mut dpi = 72.0;
    let mut at = 2;
    // A JPEG file is a row of segments; the size is in a "start of frame".
    for _ in 0..1024 {
        if *d.get(at)? != 0xff {
            return None;
        }
        let marker = *d.get(at + 1)?;
        if marker == 0xff {
            at += 1;
            continue;
        }
        // No segment is of this kind; programs look for the next one within.
        if marker == 0 {
            return None;
        }
        if (0xd0..=0xd9).contains(&marker) || marker == 0x01 {
            at += 2;
            continue;
        }
        let len = usize::try_from(be16(d, at + 2)?).ok()?;
        if len < 2 {
            return None;
        }
        let body = at + 4;
        match marker {
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let height = be16(d, body + 1)?;
                let width = be16(d, body + 3)?;
                return Some((width, height, dpi, *d.get(body + 5)?));
            }
            0xe0 if d.get(body..body + 5) == Some(b"JFIF\0") => {
                let unit = *d.get(body + 7)?;
                let x = be16(d, body + 8)?;
                let y = be16(d, body + 10)?;
                if x == y && x > 0 {
                    match unit {
                        1 => dpi = f64::from(x),
                        2 => dpi = f64::from(x) * 2.54,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        at = at.checked_add(2)?.checked_add(len)?;
    }
    None
}

fn probe_webp(d: &[u8]) -> Option<(u32, u32, f64)> {
    let (width, height) = match d.get(12..16)? {
        b"VP8 " => {
            if d.get(23..26)? != [0x9d, 0x01, 0x2a] {
                return None;
            }
            (le16(d, 26)? & 0x3fff, le16(d, 28)? & 0x3fff)
        }
        b"VP8L" => {
            if *d.get(20)? != 0x2f {
                return None;
            }
            let b = d.get(21..25)?;
            let bits = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8X" => (le24(d, 24)? + 1, le24(d, 27)? + 1),
        _ => return None,
    };
    Some((width, height, 72.0))
}

/// Reads kind and size from the first bytes of a picture file.
pub fn probe(data: &[u8]) -> Result<(ImageFormat, u32, u32, f64), String> {
    let found = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        probe_png(data).map(|(w, h, dpi)| (ImageFormat::Png, w, h, dpi))
    } else if data.starts_with(&[0xff, 0xd8]) {
        probe_jpeg(data).map(|(w, h, dpi)| (ImageFormat::Jpeg, w, h, dpi))
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        le16(data, 6)
            .zip(le16(data, 8))
            .map(|(w, h)| (ImageFormat::Gif, w, h, 72.0))
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        probe_webp(data).map(|(w, h, dpi)| (ImageFormat::WebP, w, h, dpi))
    } else if data.starts_with(b"%PDF") {
        return Err(
            "PDF pages as pictures are not supported yet; use PNG, JPEG, GIF, WebP or SVG".into(),
        );
    } else {
        return Err("this is not a PNG, JPEG, GIF, WebP or SVG picture".into());
    };
    match found {
        Some((format, w, h, dpi)) if w > 0 && h > 0 => {
            let dpi = if dpi.is_finite() && (1.0..=100_000.0).contains(&dpi) {
                dpi
            } else {
                72.0
            };
            Ok((format, w, h, dpi))
        }
        _ => Err("the picture file is damaged: its size cannot be read".into()),
    }
}

/// Decodes base64, with or without padding; white space is skipped.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut ended = false;
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                ended = true;
                continue;
            }
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        if ended {
            return None;
        }
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    // Left-over bits must be padding zeros.
    if acc != 0 || bits >= 6 {
        return None;
    }
    Some(out)
}

/// The bytes of text in which `%3C` stands for one of them.
fn percent(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let digit = |b: Option<u8>| char::from(b?).to_digit(16);
            (digit(bytes.next())? * 16 + digit(bytes.next())?) as u8
        } else {
            b
        });
    }
    Some(out)
}

/// The bytes of a `data:` address, if it is one. Text without base64 is taken
/// for drawings.
pub fn data_uri(src: &str) -> Option<Result<Vec<u8>, String>> {
    let rest = src.strip_prefix("data:")?;
    let Some((head, body)) = rest.split_once(',') else {
        return Some(Err(
            "a data: address needs a comma before its content".into()
        ));
    };
    if !head.ends_with(";base64") {
        if head.trim_start().starts_with("image/svg+xml") {
            return Some(percent(body).ok_or_else(|| {
                "a % in the data: address is not followed by two digits; write %25 for it".into()
            }));
        }
        return Some(Err(
            "a data: address must be base64, as in \"data:image/png;base64,...\"".into(),
        ));
    }
    Some(base64(body).ok_or_else(|| "the base64 content of the data: address is damaged".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif(turn: u8) -> Vec<u8> {
        let mut d = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        d.extend([turn, 0, 0]);
        d.extend(b"GPS 52.5 13.4");
        d
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xff, marker];
        s.extend((body.len() as u16 + 2).to_be_bytes());
        s.extend(body);
        s
    }

    /// A file that does not keep to the rules loses its notes all the same,
    /// and nothing of it goes on unread.
    #[test]
    fn irregular_photos_lose_their_notes_too() {
        let mut note = b"Exif\0\0".to_vec();
        note.extend(exif(6));
        let note = segment(0xe1, &note);
        let plain = [
            vec![0xff, 0xd8],
            segment(0xe0, b"JFIF\0\x01\x01\x01\0\x48\0\x48\0\0"),
            segment(0xdb, b"q"),
            segment(0xc2, b"frame"),
            segment(0xc4, b"x"),
            segment(0xda, b"\x01"),
            vec![1, 0xff, 0, 2],
            segment(0xc4, b"y"),
            segment(0xda, b"\x02"),
            vec![3],
            vec![0xff, 0xd9],
        ];
        let whole = plain.concat();
        assert_eq!(cleaned(&whole, ImageFormat::Jpeg), (1, None));
        // Bytes that belong to no segment, and segments that say a length
        // they cannot have.
        let strays: [&[u8]; 7] = [
            b"",
            b"\0",
            b"\0\0",
            b"GPS",
            b"\xff\0",
            b"\xff\x02\0\0",
            b"\xff\xe1\0\x01",
        ];
        // In front of the tables, behind the size, and behind each scan,
        // where the pixels reach to the next marker.
        for place in [2, 4, 7, 10] {
            for stray in strays {
                let first = if place < 6 { stray } else { b"" };
                let mut parts = plain.to_vec();
                parts.insert(place, [first, &note[..], stray].concat());
                let found = cleaned(&parts.concat(), ImageFormat::Jpeg);
                assert_eq!(found, (6, Some(whole.clone())), "{place} {stray:x?}");
            }
        }
        // Kinds that no photo needs, and a small picture beside the
        // resolution.
        let mut small = b"JFIF\0\x01\x01\x01\0\x48\0\x48\x01\x01".to_vec();
        small.extend(b"GPS");
        for (name, odd) in [
            ("reserved", segment(0x02, b"GPS")),
            ("extension", segment(0xf0, b"GPS")),
            ("small picture", segment(0xe0, &small)),
        ] {
            let mut parts = plain.to_vec();
            parts.insert(2, odd);
            let found = cleaned(&parts.concat(), ImageFormat::Jpeg).1;
            assert_eq!(found, Some(whole.clone()), "{name}");
        }
        // A file that breaks off within a segment ends in front of it.
        let short = whole.strip_suffix(&[0xff, 0xd9]).expect("an end");
        for marker in [0xdb, 0xe1, 0xf0] {
            let mut cut = short.to_vec();
            cut.extend([0xff, marker, 0, 9]);
            cut.extend(b"GPS");
            assert!(is_cut(&cut, ImageFormat::Jpeg));
            let found = cleaned(&cut, ImageFormat::Jpeg).1;
            assert_eq!(found, Some(whole.clone()), "{marker:x}");
        }
        // PNG: a kind nobody knows, and what is left where a file breaks off.
        let png = base64(PNG).expect("base64");
        let mut odd = png[..33].to_vec();
        odd.extend([0, 0, 0, 3]);
        odd.extend(b"GPSxGPS\0\0\0\0");
        odd.extend(&png[33..]);
        assert_eq!(cleaned(&odd, ImageFormat::Png).1, Some(png.clone()));
        let end = png.len() - 12;
        let mut cut = png[..end].to_vec();
        cut.extend(b"\0\0\0GPS");
        assert_eq!(
            cleaned(&cut, ImageFormat::Png).1.as_deref(),
            Some(&png[..end])
        );
    }

    #[test]
    fn photos_do_not_tell_where_they_were_taken() {
        let mut secret = b"Exif\0\0".to_vec();
        secret.extend(exif(6));
        let parts = [
            vec![0xff, 0xd8],
            segment(0xe0, b"JFIF\0\x01\x01\x01\0\x48\0\x48\0\0"),
            segment(0xe1, &secret),
            segment(0xe2, b"ICC_PROFILE\0\x01\x01abc"),
            segment(0xe2, b"MPF\0GPS"),
            segment(0xed, b"Photoshop GPS"),
            segment(0xfe, b"GPS"),
            segment(0xda, b"\x01"),
            vec![1, 0xff, 0, 2, 0xff, 0xd0, 3],
            segment(0xc4, b"x"),
            segment(0xda, b"\x02"),
            vec![4],
            vec![0xff, 0xd9],
            secret.clone(),
        ];
        let wanted: Vec<u8> = [0, 1, 3, 7, 8, 9, 10, 11, 12]
            .iter()
            .flat_map(|i| parts[*i].clone())
            .collect();
        let whole = parts.concat();
        assert_eq!(
            cleaned(&whole, ImageFormat::Jpeg),
            (6, Some(wanted.clone()))
        );
        assert_eq!(cleaned(&wanted, ImageFormat::Jpeg), (1, None));
        // One that breaks off gets an end, as programs look for it.
        let short = wanted.strip_suffix(&[0xff, 0xd9]).expect("an end");
        assert!(is_cut(short, ImageFormat::Jpeg));
        assert_eq!(cleaned(short, ImageFormat::Jpeg), (1, Some(wanted.clone())));
        // Nothing breaks it, wherever it ends.
        for n in 0..whole.len() {
            cleaned(&whole[..n], ImageFormat::Jpeg);
            cleaned(&whole[..n], ImageFormat::Png);
            cleaned(&whole[..n], ImageFormat::WebP);
        }
        let plain = base64(PNG).expect("base64");
        assert_eq!(cleaned(&plain, ImageFormat::Png), (1, None));
        let mut with = plain[..33].to_vec();
        for (kind, body) in [(b"eXIf", exif(8)), (b"tEXt", b"GPS".to_vec())] {
            with.extend((body.len() as u32).to_be_bytes());
            with.extend(kind);
            with.extend(body);
            with.extend([0; 4]);
        }
        with.extend(&plain[33..]);
        with.extend(b"GPS");
        assert_eq!(cleaned(&with, ImageFormat::Png), (8, Some(plain)));
    }

    /// The smallest PNG: one pixel.
    pub const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    #[test]
    fn base64_round_trip() {
        assert_eq!(base64("TWVkdQ==").as_deref(), Some(&b"Medu"[..]));
        assert_eq!(base64("TWVkdQ").as_deref(), Some(&b"Medu"[..]));
        assert_eq!(base64("TWVk\ndQ==").as_deref(), Some(&b"Medu"[..]));
        assert_eq!(base64("").as_deref(), Some(&b""[..]));
        assert!(base64("TWVkd*==").is_none());
        assert!(base64("TQ==TQ==").is_none());
        assert!(base64("T").is_none());
    }

    #[test]
    fn drawings_may_be_written_as_text() {
        let read = |s: &str| data_uri(s).expect("an address");
        assert_eq!(
            read("data:image/svg+xml;utf8,%3Csvg%20a='é'/>"),
            Ok("<svg a='é'/>".as_bytes().to_vec())
        );
        for odd in ["%", "%4", "%+1", "%é1"] {
            assert!(read(&format!("data:image/svg+xml,{odd}")).is_err(), "{odd}");
        }
        assert!(read("data:image/png,abc").is_err() && data_uri("a.svg").is_none());
    }

    #[test]
    fn png_is_probed() {
        let data = base64(PNG).expect("base64");
        assert_eq!(probe(&data), Ok((ImageFormat::Png, 1, 1, 72.0)));
    }

    #[test]
    fn other_formats_are_probed() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend([0x20, 0x03, 0x58, 0x02, 0, 0, 0]);
        assert_eq!(probe(&gif), Ok((ImageFormat::Gif, 800, 600, 72.0)));

        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
        jpeg.extend(b"JFIF\0");
        jpeg.extend([1, 1, 1, 0x01, 0x2c, 0x01, 0x2c, 0, 0]);
        jpeg.extend([0xff, 0xc0, 0x00, 0x11, 8, 0x01, 0xe0, 0x02, 0x80, 3]);
        assert_eq!(probe(&jpeg), Ok((ImageFormat::Jpeg, 640, 480, 300.0)));

        let mut webp = b"RIFF\x1e\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        webp.extend([0, 0, 0, 0, 0x1f, 0x03, 0, 0x57, 0x02, 0]);
        assert_eq!(probe(&webp), Ok((ImageFormat::WebP, 800, 600, 72.0)));
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(probe(b"").is_err());
        assert!(probe(b"hello").is_err());
        assert!(probe(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(probe(&[0xff, 0xd8, 0xff]).is_err());
        assert!(probe(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x00]).is_err());
        // A size within what is no segment is not the size of the photo.
        let mut within = vec![0xff, 0xd8, 0xff, 0, 0, 12];
        within.extend([0xff, 0xc0, 0, 8, 8, 0, 1, 0, 1, 1]);
        assert!(probe(&within).is_err());
        assert!(probe(b"GIF89a\0").is_err());
        assert!(probe(b"RIFF\0\0\0\0WEBPVP8 ").is_err());
        assert!(probe(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        // Every cut of a real file is either refused or probed, never a crash.
        let data = base64(PNG).expect("base64");
        for cut in 0..data.len() {
            let _ = probe(&data[..cut]);
        }
    }

    #[test]
    fn data_addresses() {
        assert!(data_uri("logo.png").is_none());
        assert_eq!(
            data_uri("data:text/plain;base64,TWVkdQ=="),
            Some(Ok(b"Medu".to_vec()))
        );
        assert!(matches!(data_uri("data:text/plain,hello"), Some(Err(_))));
        assert!(matches!(data_uri("data:;base64"), Some(Err(_))));
    }

    #[test]
    fn files_are_bounded() {
        let mut files = Files::new();
        assert!(files.insert("a", vec![1, 2, 3]));
        assert!(!files.insert("", vec![1]));
        assert!(files.insert("a", vec![9]));
        assert_eq!(files.get("a").map(|d| d.len()), Some(1));
        assert_eq!(files.bytes, 1);
        assert!(files.get("b").is_none());
    }
}
