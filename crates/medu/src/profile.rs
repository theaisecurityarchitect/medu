//! Colour profiles: what the numbers of a picture's pixels look like.
//!
//! A picture from a camera or a screen often brings a profile, since its red
//! is not the red of the web. In a PDF the profile goes along with the
//! picture; where there is no place for one, the pixels are turned into sRGB.

use std::io::{Read, Write};
use std::ops::Range;

use moxcms::{
    ColorProfile, DataColorSpace, Layout, ParsingOptions, ProfileClass, TransformOptions,
};

use crate::image::ImageFormat;

/// The largest profile that is read, in bytes. Those of printing machines
/// have two or three million.
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// What is known about the profile of a picture: the version of its format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    /// The number in front of the point.
    pub major: u8,
    /// The number behind it.
    pub minor: u8,
}

/// The profile a file brings, as it stands there.
pub fn find(d: &[u8], format: ImageFormat) -> Option<Result<Vec<u8>, &'static str>> {
    match format {
        ImageFormat::Png => in_png(d),
        ImageFormat::Jpeg => in_jpeg(d),
        ImageFormat::WebP => in_webp(d),
        ImageFormat::Gif | ImageFormat::Svg => None,
    }
}

/// Looks at the profile a file brings.
pub fn of(d: &[u8], format: ImageFormat) -> Option<Result<Version, &'static str>> {
    let colors = crate::image::colors(d, format)?;
    Some(find(d, format)?.and_then(|data| Reader::new(&data, colors).map(|r| r.version)))
}

/// A PNG or JPEG file without its profile. The others are unpacked where a
/// profile would do harm.
pub fn removed(d: &[u8], format: ImageFormat) -> Option<Vec<u8>> {
    let parts: Vec<Range<usize>> = match format {
        ImageFormat::Png => png_chunks(d)
            .filter(|(kind, _, _)| kind == b"iCCP")
            .map(|(_, whole, _)| whole)
            .collect(),
        ImageFormat::Jpeg => jpeg_segments(d).map(|(whole, _)| whole).collect(),
        ImageFormat::Gif | ImageFormat::Svg | ImageFormat::WebP => return None,
    };
    let mut out = Vec::with_capacity(d.len());
    let mut at = 0;
    for part in parts {
        out.extend_from_slice(d.get(at..part.start)?);
        at = part.end;
    }
    out.extend_from_slice(d.get(at..)?);
    Some(out)
}

/// The chunks of a PNG file in front of its pixels: kind, the whole chunk and
/// its content.
fn png_chunks(d: &[u8]) -> impl Iterator<Item = ([u8; 4], Range<usize>, Range<usize>)> + '_ {
    let mut at = 8_usize;
    std::iter::from_fn(move || {
        let head: &[u8; 8] = d.get(at..at.checked_add(8)?)?.try_into().ok()?;
        let [a, b, c, e, kind @ ..] = *head;
        let start = at + 8;
        let end = start.checked_add(u32::from_be_bytes([a, b, c, e]) as usize)?;
        let whole = at..end.checked_add(4)?;
        if kind == *b"IDAT" || whole.end > d.len() {
            return None;
        }
        at = whole.end;
        Some((kind, whole, start..end))
    })
}

/// The segments of a JPEG file with parts of a profile: the whole segment and
/// what is behind its mark.
fn jpeg_segments(d: &[u8]) -> impl Iterator<Item = (Range<usize>, Range<usize>)> + '_ {
    const MARK: &[u8] = b"ICC_PROFILE\0";
    let mut at = 2_usize;
    std::iter::from_fn(move || {
        loop {
            let (0xff, marker) = (*d.get(at)?, *d.get(at + 1)?) else {
                return None;
            };
            match marker {
                0xff => {
                    at += 1;
                    continue;
                }
                0x01 | 0xd0..=0xd8 => {
                    at += 2;
                    continue;
                }
                0xd9 | 0xda => return None,
                _ => {}
            }
            let len = u16::from_be_bytes([*d.get(at + 2)?, *d.get(at + 3)?]) as usize;
            let whole = at..at + 2 + len;
            let body = d.get(at + 4..whole.end)?;
            at = whole.end;
            if marker == 0xe2 && body.starts_with(MARK) {
                let start = whole.start + 4 + MARK.len();
                let content = start..whole.end;
                return Some((whole, content));
            }
        }
    })
}

fn in_png(d: &[u8]) -> Option<Result<Vec<u8>, &'static str>> {
    let (_, _, body) = png_chunks(d).find(|(kind, _, _)| kind == b"iCCP")?;
    let body = &d[body];
    // Its name, how it is packed, and then the profile.
    let Some((0, packed)) = body
        .iter()
        .take(80)
        .position(|b| *b == 0)
        .and_then(|n| Some((*body.get(n + 1)?, body.get(n + 2..)?)))
    else {
        return Some(Err("it cannot be read"));
    };
    let mut out = Vec::new();
    let read = flate2::read::ZlibDecoder::new(packed)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut out);
    Some(match read {
        Ok(n) if n > MAX_BYTES => Err("it is too large"),
        Ok(_) => Ok(out),
        Err(_) => Err("it cannot be unpacked"),
    })
}

fn in_jpeg(d: &[u8]) -> Option<Result<Vec<u8>, &'static str>> {
    // A segment is small, so a profile comes in numbered parts.
    let mut found: Vec<(u8, u8, &[u8])> = Vec::new();
    for (_, content) in jpeg_segments(d) {
        let [number, count, part @ ..] = &d[content] else {
            return Some(Err("it cannot be read"));
        };
        if found.len() >= 255 {
            return Some(Err("it has too many parts"));
        }
        found.push((*number, *count, part));
    }
    if found.is_empty() {
        return None;
    }
    found.sort_by_key(|p| p.0);
    let all = found.len();
    if found
        .iter()
        .enumerate()
        .any(|(i, p)| usize::from(p.0) != i + 1 || usize::from(p.1) != all)
    {
        return Some(Err("parts of it are missing"));
    }
    if found.iter().map(|p| p.2.len()).sum::<usize>() > MAX_BYTES {
        return Some(Err("it is too large"));
    }
    Some(Ok(found.iter().flat_map(|p| p.2).copied().collect()))
}

fn in_webp(d: &[u8]) -> Option<Result<Vec<u8>, &'static str>> {
    let content = webp_chunk(d)?;
    Some(if content.len() > MAX_BYTES {
        Err("it is too large")
    } else {
        d.get(content)
            .map(<[u8]>::to_vec)
            .ok_or("it cannot be read")
    })
}

/// Where the profile of a WebP file is said to be.
fn webp_chunk(d: &[u8]) -> Option<Range<usize>> {
    let mut at = 12_usize;
    loop {
        let head: &[u8; 8] = d.get(at..at.checked_add(8)?)?.try_into().ok()?;
        let [kind @ .., a, b, c, e] = *head;
        let len = u32::from_le_bytes([a, b, c, e]) as usize;
        let start = at + 8;
        let end = start.checked_add(len)?;
        if kind == *b"ICCP" {
            return Some(start..end);
        }
        at = end.checked_add(len % 2)?;
    }
}

/// The same file whose profile says that it is of an older minor version, for
/// readers that take no newer one. What the minor versions added are further
/// tags, which a reader may pass over.
pub fn aged(d: &[u8], format: ImageFormat, minor: u8) -> Option<Vec<u8>> {
    let mut profile = find(d, format)?.ok()?;
    let version = *profile.get(9)?;
    *profile.get_mut(9)? = minor << 4 | version & 0x0f;
    // A sum over the profile, which would no longer fit; zeros say that none
    // was made.
    profile.get_mut(84..100)?.fill(0);
    let mut out = d.to_vec();
    match format {
        ImageFormat::Png => {
            let (_, whole, _) = png_chunks(d).find(|(kind, _, _)| kind == b"iCCP")?;
            let mut body = b"iCCPprofile\0\0".to_vec();
            let mut packer = flate2::write::ZlibEncoder::new(&mut body, Default::default());
            packer.write_all(&profile).ok()?;
            packer.finish().ok()?;
            let mut sum = flate2::Crc::new();
            sum.update(&body);
            let mut chunk = u32::try_from(body.len() - 4).ok()?.to_be_bytes().to_vec();
            chunk.extend(body);
            chunk.extend(sum.sum().to_be_bytes());
            out.splice(whole, chunk);
        }
        ImageFormat::Jpeg => {
            let mut parts: Vec<_> = jpeg_segments(d).map(|(_, content)| content).collect();
            parts.sort_by_key(|content| d.get(content.start).copied());
            let mut rest = profile.as_slice();
            for content in parts {
                let target = out.get_mut(content.start + 2..content.end)?;
                let (now, later) = rest.split_at_checked(target.len())?;
                target.copy_from_slice(now);
                rest = later;
            }
        }
        ImageFormat::WebP => {
            let content = webp_chunk(d)?;
            out.get_mut(content)?.copy_from_slice(&profile);
        }
        ImageFormat::Gif | ImageFormat::Svg => return None,
    }
    Some(out)
}

/// A profile that was read, for pixels whose colours are a byte each.
pub struct Reader {
    version: Version,
    colors: usize,
    transform: std::sync::Arc<moxcms::Transform8BitExecutor>,
}

impl Reader {
    /// Reads a profile for pixels of so many colours.
    pub fn new(data: &[u8], colors: u8) -> Result<Self, &'static str> {
        const BROKEN: &str = "it cannot be read";
        let (Some(&major), Some(&minor)) = (data.get(8), data.get(9)) else {
            return Err(BROKEN);
        };
        if !(2..=4).contains(&major) {
            return Err("its version is not known");
        }
        let options = ParsingOptions {
            max_profile_size: MAX_BYTES + 1,
            ..ParsingOptions::default()
        };
        let profile =
            ColorProfile::new_from_slice_with_options(data, options).map_err(|_| BROKEN)?;
        let (layout, space) = match colors {
            1 => (Layout::Gray, DataColorSpace::Gray),
            3 => (Layout::Rgb, DataColorSpace::Rgb),
            4 => (Layout::Rgba, DataColorSpace::Cmyk),
            _ => return Err(BROKEN),
        };
        if profile.color_space != space {
            return Err("it is for other colours than the picture has");
        }
        // The others join two devices or name single inks.
        if !matches!(
            profile.profile_class,
            ProfileClass::InputDevice
                | ProfileClass::DisplayDevice
                | ProfileClass::OutputDevice
                | ProfileClass::ColorSpace
        ) {
            return Err("it is not one for pictures");
        }
        let transform = profile
            .create_transform_8bit(
                layout,
                &ColorProfile::new_srgb(),
                Layout::Rgb,
                TransformOptions::default(),
            )
            .map_err(|_| BROKEN)?;
        Ok(Self {
            version: Version {
                major,
                minor: minor >> 4,
            },
            colors: usize::from(colors),
            transform,
        })
    }

    /// Turns pixels into sRGB.
    pub fn to_srgb(&self, pixels: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = vec![0; pixels.len() / self.colors * 3];
        self.transform
            .transform(pixels, &mut out)
            .map_err(|_| "its colour profile cannot be used".to_owned())?;
        Ok(out)
    }
}
