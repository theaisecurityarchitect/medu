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
                let names: Vec<&str> = self.names().take(2000).collect();
                let hint =
                    crate::decode::suggest(src, &names).map_or(String::new(), |h| format!("; {h}"));
                let shown: String = src.chars().take(60).collect();
                format!(
                    "there is no file named \"{shown}\"{hint}; a file is handed over by name or written as a data: address"
                )
            }),
        }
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
            || crate::geom::Size::new(f64::from(self.width), f64::from(self.height)),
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
fn jpeg_colors(d: &[u8]) -> Option<u8> {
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
