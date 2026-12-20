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

/// What became of the profile of a picture file.
#[derive(Debug, Default)]
pub struct Settled {
    /// The file with no other profile than the one that was looked at, if that
    /// is not what it was.
    pub data: Option<Vec<u8>>,
    /// The profile that is left in it.
    pub version: Option<Version>,
    /// Why one was taken out.
    pub why: Option<&'static str>,
}

/// Looks at the profile a file brings. Whoever reads the file later then finds
/// this one or none: files may hold several, or some where they do not belong.
pub fn settled(d: &[u8], format: ImageFormat) -> Settled {
    let found = find(d, format);
    if found.is_none() && !has_marks(d, format) {
        return Settled::default();
    }
    let checked = match (found, crate::image::colors(d, format)) {
        (Some(Ok(data)), Some(colors)) => Reader::new(&data, colors).map(|r| (r, data)),
        (Some(Err(why)), _) => Err(why),
        (Some(Ok(_)), None) => Err("it cannot be read"),
        (None, _) => Err("it stands where none belongs"),
    };
    match checked {
        Ok((reader, data)) => Settled {
            data: put(d, format, Some(whole(&data).unwrap_or(&data))),
            version: Some(reader.version),
            why: None,
        },
        Err(why) => Settled {
            data: put(d, format, None),
            version: None,
            why: Some(why),
        },
    }
}

/// Whether there is anything in a file that could be taken for a profile.
fn has_marks(d: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::Png => png_chunks(d).any(|(kind, ..)| kind == *b"iCCP"),
        ImageFormat::Jpeg => jpeg_segments(d).next().is_some(),
        ImageFormat::WebP => d.windows(4).any(|w| w == b"ICCP"),
        ImageFormat::Gif | ImageFormat::Svg => false,
    }
}

/// A file with this profile and no other, or without any.
pub fn put(d: &[u8], format: ImageFormat, profile: Option<&[u8]>) -> Option<Vec<u8>> {
    let (gone, place, new): (Vec<Range<usize>>, usize, Vec<u8>) = match format {
        ImageFormat::Png => (
            png_chunks(d)
                .filter(|(kind, ..)| kind == b"iCCP")
                .map(|(_, whole, _)| whole)
                .collect(),
            // Behind the first chunk, which says how large the picture is.
            png_chunks(d).next()?.1.end,
            match profile {
                Some(profile) => png_chunk(profile)?,
                None => Vec::new(),
            },
        ),
        ImageFormat::Jpeg => {
            let mut place = 2;
            // What says which kind of file it is has to stay in front.
            while let Some([0xff, 0xe0, a, b]) = d.get(place..place + 4) {
                place += 2 + usize::from(u16::from_be_bytes([*a, *b]));
            }
            (
                jpeg_segments(d).map(|(whole, _)| whole).collect(),
                place.min(d.len()),
                match profile {
                    Some(profile) => jpeg_parts(profile)?,
                    None => Vec::new(),
                },
            )
        }
        ImageFormat::WebP => return webp_with(d, profile),
        ImageFormat::Gif | ImageFormat::Svg => return None,
    };
    let mut out = Vec::with_capacity(d.len() + new.len());
    let mut at = 0;
    let mut new = Some(new);
    for part in gone.into_iter().chain(std::iter::once(d.len()..d.len())) {
        if place <= part.start
            && let Some(new) = new.take()
        {
            let place = place.max(at);
            out.extend_from_slice(d.get(at..place)?);
            out.extend(new);
            at = place;
        }
        out.extend_from_slice(d.get(at..part.start)?);
        at = part.end;
    }
    Some(out)
}

/// The chunk of a PNG file with a profile.
fn png_chunk(profile: &[u8]) -> Option<Vec<u8>> {
    let mut body = b"iCCPprofile\0\0".to_vec();
    let mut packer = flate2::write::ZlibEncoder::new(&mut body, Default::default());
    packer.write_all(profile).ok()?;
    packer.finish().ok()?;
    let mut chunk = u32::try_from(body.len() - 4).ok()?.to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend(sum(&body).to_be_bytes());
    Some(chunk)
}

fn sum(d: &[u8]) -> u32 {
    let mut sum = flate2::Crc::new();
    sum.update(d);
    sum.sum()
}

/// The segments of a JPEG file with a profile.
fn jpeg_parts(profile: &[u8]) -> Option<Vec<u8>> {
    const MOST: usize = 65_000;
    let parts = profile.chunks(MOST);
    let count = u8::try_from(parts.len()).ok()?;
    let mut out = Vec::new();
    for (number, part) in (1..=count).zip(parts) {
        out.extend([0xff, 0xe2]);
        let len = u16::try_from(2 + MARK.len() + 2 + part.len()).ok()?;
        out.extend(len.to_be_bytes());
        out.extend_from_slice(MARK);
        out.extend([number, count]);
        out.extend_from_slice(part);
    }
    Some(out)
}

/// A WebP file with this profile and no other, and nothing behind its end.
fn webp_with(d: &[u8], profile: Option<&[u8]>) -> Option<Vec<u8>> {
    let mut out = d.get(..12)?.to_vec();
    let mut rest = 12;
    for (kind, whole, _) in webp_chunks(d) {
        rest = whole.end;
        if kind == *b"ICCP" {
            continue;
        }
        let start = out.len();
        out.extend_from_slice(d.get(whole)?);
        if kind == *b"VP8X" && start == 12 {
            let flags = out.get_mut(start + 8)?;
            *flags &= !WEBP_HAS_PROFILE;
            if let Some(profile) = profile {
                *flags |= WEBP_HAS_PROFILE;
                out.extend(b"ICCP");
                out.extend(u32::try_from(profile.len()).ok()?.to_le_bytes());
                out.extend_from_slice(profile);
                out.resize(out.len().next_multiple_of(2), 0);
            }
        }
    }
    // A last chunk that is cut off is left to whoever reads it.
    if d.get(rest..rest + 4).is_some_and(|kind| kind != b"ICCP") {
        out.extend_from_slice(d.get(rest..webp_end(d))?);
    }
    let len = u32::try_from(out.len() - 8).ok()?.to_le_bytes();
    out.get_mut(4..8)?.copy_from_slice(&len);
    Some(out)
}

/// How the parts of a profile in a JPEG file begin.
const MARK: &[u8] = b"ICC_PROFILE\0";

/// The flag of a WebP file that brings a profile.
const WEBP_HAS_PROFILE: u8 = 0x20;

/// The chunks of a PNG file: kind, the whole chunk and its content.
fn png_chunks(d: &[u8]) -> impl Iterator<Item = ([u8; 4], Range<usize>, Range<usize>)> + '_ {
    let mut at = 8_usize;
    std::iter::from_fn(move || {
        let head: &[u8; 8] = d.get(at..at.checked_add(8)?)?.try_into().ok()?;
        let [a, b, c, e, kind @ ..] = *head;
        let start = at + 8;
        let end = start.checked_add(u32::from_be_bytes([a, b, c, e]) as usize)?;
        let whole = at..end.checked_add(4)?;
        if whole.end > d.len() {
            return None;
        }
        at = whole.end;
        Some((kind, whole, start..end))
    })
}

/// The segments of a JPEG file with parts of a profile: the whole segment and
/// what is behind its mark.
fn jpeg_segments(d: &[u8]) -> impl Iterator<Item = (Range<usize>, Range<usize>)> + '_ {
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
    // It stands in front of the pixels.
    let mut found = png_chunks(d)
        .take_while(|(kind, ..)| kind != b"IDAT")
        .filter(|(kind, ..)| kind == b"iCCP");
    let (_, whole, body) = found.next()?;
    if found.next().is_some() {
        return Some(Err("there are several"));
    }
    // The sum is over the kind and the content.
    if d.get(body.end..whole.end) != Some(&sum(&d[body.start - 4..body.end]).to_be_bytes()) {
        return Some(Err("it is damaged"));
    }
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
    // The first chunk says whether there is one.
    let (first, _, flags) = webp_chunks(d).next()?;
    if first != *b"VP8X" || d.get(flags.start)? & WEBP_HAS_PROFILE == 0 {
        return None;
    }
    let mut found = webp_chunks(d).filter(|(kind, ..)| kind == b"ICCP");
    let (_, _, content) = found.next()?;
    Some(if found.next().is_some() {
        Err("there are several")
    } else if content.len() > MAX_BYTES {
        Err("it is too large")
    } else {
        Ok(d[content].to_vec())
    })
}

/// Where a WebP file ends by its own words.
fn webp_end(d: &[u8]) -> usize {
    let said = d.get(4..8).and_then(|b| b.try_into().ok());
    let said = u32::from_le_bytes(said.unwrap_or_default()) as usize;
    said.saturating_add(8).min(d.len())
}

/// The chunks of a WebP file: kind, the whole chunk and its content.
fn webp_chunks(d: &[u8]) -> impl Iterator<Item = ([u8; 4], Range<usize>, Range<usize>)> + '_ {
    let end_of_all = webp_end(d);
    let mut at = 12_usize;
    std::iter::from_fn(move || {
        let head: &[u8; 8] = d.get(at..at.checked_add(8)?)?.try_into().ok()?;
        let [kind @ .., a, b, c, e] = *head;
        let len = u32::from_le_bytes([a, b, c, e]) as usize;
        let start = at + 8;
        let end = start.checked_add(len)?;
        if end > end_of_all {
            return None;
        }
        let whole = at..(end + len % 2).min(d.len());
        at = whole.end;
        Some((kind, whole, start..end))
    })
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
    put(d, format, Some(&profile))
}

/// A profile without what stands behind its end.
pub fn whole(d: &[u8]) -> Option<&[u8]> {
    let size = u32::from_be_bytes(d.get(..4)?.try_into().ok()?) as usize;
    d.get(..size).filter(|d| d.len() > 128)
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
        let data = whole(data).ok_or("its length is wrong")?;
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
            return Err(match colors {
                1 => "it is not for shades of grey",
                3 => "it is not for RGB colours",
                _ => "it is not for CMYK colours",
            });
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
        // Without tables its numbers lead to one kind of colours only.
        if profile.pcs != DataColorSpace::Xyz
            && profile.lut_a_to_b_perceptual.is_none()
            && profile.lut_a_to_b_colorimetric.is_none()
            && profile.lut_a_to_b_saturation.is_none()
        {
            return Err("it is of a kind that is not read");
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

    /// Whether the colours are those of sRGB, as far as one can see.
    #[cfg(feature = "pdf-pages")]
    pub fn is_srgb(&self) -> bool {
        let steps = (0..=255).step_by(15).map(|v| v as u8);
        let test: Vec<u8> = match self.colors {
            1 => (0..=255).collect(),
            3 => steps
                .clone()
                .flat_map(|r| steps.clone().map(move |g| (r, g)))
                .flat_map(|(r, g)| steps.clone().flat_map(move |b| [r, g, b]))
                .collect(),
            _ => return false,
        };
        let Ok(now) = self.to_srgb(&test) else {
            return false;
        };
        let near = |a: &u8, b: &u8| a.abs_diff(*b) <= 2;
        match self.colors {
            1 => test
                .iter()
                .zip(now.as_chunks::<3>().0)
                .all(|(v, c)| c.iter().all(|c| near(c, v))),
            _ => test.iter().zip(&now).all(|(a, b)| near(a, b)),
        }
    }

    /// What is known about the profile.
    #[cfg(feature = "pdf-pages")]
    pub fn version(&self) -> Version {
        self.version
    }
}
