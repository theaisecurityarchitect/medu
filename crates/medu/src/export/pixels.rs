//! Reads the pixels of picture files.

use std::io::Cursor;
use std::num::NonZeroU64;

use crate::image::{ImageFormat, Picture};
use crate::profile::Reader;

/// A pixel: red, green, blue and opacity, the colours multiplied by it.
pub type Pixel = [u8; 4];

/// The pixels of a picture, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    /// The width.
    pub width: usize,
    /// The height.
    pub height: usize,
    /// `width * height` pixels.
    pub data: Vec<Pixel>,
}

fn premultiplied(c: [u8; 4]) -> Pixel {
    let a = u32::from(c[3]);
    if a == 255 {
        return c;
    }
    let f = |v: u8| ((u32::from(v) * a + 127) / 255) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// Plain pixels with the colours not multiplied, from a PNG, GIF or WebP, or
/// a JPEG file, in sRGB.
fn decode(picture: &Picture) -> Decoded {
    let data: &[u8] = &picture.data;
    let profile = match picture.profile {
        Some(_) => crate::profile::find(data, picture.format)
            .transpose()
            .map_err(str::to_owned)?,
        None => None,
    };
    let (w, h, mut pixels) = match picture.format {
        ImageFormat::Png => png_pixels(data)?,
        ImageFormat::Jpeg => {
            if let (Some(profile), Some(4)) = (&profile, crate::image::jpeg_colors(data)) {
                return printed_pixels(data, profile);
            }
            jpeg_pixels(data)?
        }
        ImageFormat::Gif => gif_pixels(data, u64::from(picture.width) * u64::from(picture.height))?,
        ImageFormat::WebP => webp_pixels(data)?,
        // Drawn elsewhere.
        ImageFormat::Svg => return Err("it is a drawing".into()),
    };
    if let Some(profile) = profile {
        let colors = crate::image::colors(data, picture.format).unwrap_or(3);
        let reader = Reader::new(&profile, colors)?;
        // Piece by piece, so that the pixels are not held twice.
        for piece in pixels.chunks_mut(1 << 16) {
            let plain: Vec<u8> = piece
                .iter()
                .flat_map(|c| c.iter().take(usize::from(colors)).copied())
                .collect();
            let new = reader.to_srgb(&plain)?;
            for (c, new) in piece.iter_mut().zip(new.as_chunks::<3>().0) {
                c[..3].copy_from_slice(new);
            }
        }
    }
    Ok((w, h, pixels))
}

/// What a reader of pictures says, without the insides of the program that
/// some of its messages show.
pub fn in_words(why: &str) -> String {
    if why.starts_with("CRC error") {
        return "a checksum in the file is wrong".into();
    }
    if why.contains(['{', '}']) {
        return "its parts are damaged or out of order".into();
    }
    why.chars().take(300).collect()
}

fn opaque(rgb: &[u8]) -> Vec<[u8; 4]> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .map(|c| [c[0], c[1], c[2], 255])
        .collect()
}

fn with_alpha(rgba: &[u8]) -> Vec<[u8; 4]> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect()
}

type Decoded = Result<(u32, u32, Vec<[u8; 4]>), String>;

fn png_pixels(data: &[u8]) -> Decoded {
    use png::{ColorType, Transformations};
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader.output_buffer_size().ok_or("it is too large")?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(frame.buffer_size());
    let pixels = match frame.color_type {
        ColorType::Rgb => opaque(&buf),
        ColorType::Rgba => with_alpha(&buf),
        ColorType::Grayscale => buf.iter().map(|v| [*v, *v, *v, 255]).collect(),
        ColorType::GrayscaleAlpha => buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        ColorType::Indexed => return Err("its palette is missing".into()),
    };
    Ok((frame.width, frame.height, pixels))
}

fn jpeg_pixels(data: &[u8]) -> Decoded {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(data), options);
    let pixels = decoder.decode().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions().ok_or("it has no size")?;
    let size = |v: usize| u32::try_from(v).map_err(|_| "it is too large".to_owned());
    Ok((size(w)?, size(h)?, opaque(&pixels)))
}

/// How wide and high a photo is and how many colours it has, if all of it can
/// be read.
pub fn whole_jpeg(data: &[u8]) -> Option<(u64, u64, u64)> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let begun = data.windows(2).position(|w| w == [0xff, 0xda])?;
    data[begun..].windows(2).position(|w| w == [0xff, 0xd9])?;
    // Other decoders fill up what is missing, each in its own way.
    let options = DecoderOptions::default().set_strict_mode(true);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(data), options);
    decoder.decode_headers().ok()?;
    let colors = match decoder.input_colorspace()? {
        ColorSpace::Luma => 1,
        ColorSpace::YCbCr | ColorSpace::RGB => 3,
        ColorSpace::CMYK | ColorSpace::YCCK => 4,
        _ => return None,
    };
    let (w, h) = decoder.dimensions()?;
    decoder.decode().ok()?;
    Some((w as u64, h as u64, colors))
}

/// The pixels of a photo in the colours of a printing machine, by its
/// profile.
fn printed_pixels(data: &[u8], profile: &[u8]) -> Decoded {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let reader = Reader::new(profile, 4)?;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::CMYK);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(data), options);
    let mut raw = decoder.decode().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions().ok_or("it has no size")?;
    let size = |v: usize| u32::try_from(v).map_err(|_| "it is too large".to_owned());
    let mut out = Vec::with_capacity(raw.len() / 4);
    for piece in raw.chunks_mut(1 << 18) {
        // The file says how much paper is left, the profile wants the ink.
        for v in &mut *piece {
            *v = 255 - *v;
        }
        out.extend(opaque(&reader.to_srgb(piece)?));
    }
    Ok((size(w)?, size(h)?, out))
}

/// `pixels` is the size of the picture, which was held to the limits before.
fn gif_pixels(data: &[u8], pixels: u64) -> Decoded {
    let mut options = gif::DecodeOptions::new();
    let room = NonZeroU64::MIN.saturating_add((pixels * 4).max(50_000_000));
    options.set_memory_limit(gif::MemoryLimit::Bytes(room));
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options
        .read_info(Cursor::new(data))
        .map_err(|e| e.to_string())?;
    let (w, h) = (usize::from(decoder.width()), usize::from(decoder.height()));
    let frame = decoder
        .read_next_frame()
        .map_err(|e| e.to_string())?
        .ok_or("it has no frame")?;
    // The first frame may cover only a part of the picture.
    let mut out = vec![[0; 4]; w * h];
    let (fw, left, top) = (
        usize::from(frame.width),
        usize::from(frame.left),
        usize::from(frame.top),
    );
    if fw > 0 {
        for (y, row) in frame.buffer.chunks_exact(fw * 4).enumerate() {
            let Some(target) = (top + y < h)
                .then(|| (top + y) * w)
                .and_then(|at| out.get_mut(at..at + w))
            else {
                break;
            };
            for (to, c) in target.iter_mut().skip(left).zip(row.as_chunks::<4>().0) {
                *to = [c[0], c[1], c[2], c[3]];
            }
        }
    }
    Ok((w as u32, h as u32, out))
}

fn webp_pixels(data: &[u8]) -> Decoded {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    let size = decoder.output_buffer_size().ok_or("it is too large")?;
    let mut buf = vec![0; size];
    decoder.read_image(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    let pixels = if decoder.has_alpha() {
        with_alpha(&buf)
    } else {
        opaque(&buf)
    };
    Ok((w, h, pixels))
}

impl Pixels {
    /// Reads a picture. Its size has been checked against the limits before
    /// it was placed; a file that turns out to have another is refused.
    pub fn read(picture: &Picture) -> Result<Self, String> {
        let bad = |e: String| {
            let why = in_words(&e);
            format!("the picture \"{}\" cannot be read: {why}", picture.name)
        };
        // What a file says about its size must hold before room is made.
        let (_, w, h, _) = crate::image::probe(&picture.data).map_err(bad)?;
        if (w, h) != (picture.width, picture.height) {
            return Err(bad("its size changed".into()));
        }
        let (w, h, data) = decode(picture).map_err(bad)?;
        if (w, h) != (picture.width, picture.height)
            || data.len() as u64 != u64::from(w) * u64::from(h)
        {
            return Err(bad("its pixels do not fit its size".into()));
        }
        Ok(Self {
            width: w as usize,
            height: h as usize,
            data: data.into_iter().map(premultiplied).collect(),
        })
    }

    /// The picture at half the size.
    pub fn halved(&self) -> Self {
        let (w, h) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            let y0 = y * 2;
            let y1 = (y0 + 1).min(self.height - 1);
            for x in 0..w {
                let x0 = x * 2;
                let x1 = (x0 + 1).min(self.width - 1);
                let four = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
                    .map(|(x, y)| self.data[y * self.width + x]);
                data.push(std::array::from_fn(|i| {
                    let sum: u32 = four.iter().map(|p| u32::from(p[i])).sum();
                    ((sum + 2) / 4) as u8
                }));
            }
        }
        Self {
            width: w,
            height: h,
            data,
        }
    }

    /// Writes the pixels as a PNG file. `ppi` says how many of them make an
    /// inch.
    pub fn to_png(&self, ppi: Option<f64>) -> Result<Vec<u8>, String> {
        let bad = |e: png::EncodingError| format!("the PNG file cannot be written: {e}");
        let size = |v: usize| u32::try_from(v).map_err(|_| "the picture is too large".to_owned());
        let opaque = self.data.iter().all(|p| p[3] == 255);
        let bytes: Vec<u8> = if opaque {
            self.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
        } else {
            self.data
                .iter()
                .flat_map(|p| {
                    let a = u32::from(p[3]);
                    let f = |v: u8| {
                        (u32::from(v) * 255 + a / 2)
                            .checked_div(a)
                            .map_or(0, |v| v.min(255) as u8)
                    };
                    [f(p[0]), f(p[1]), f(p[2]), p[3]]
                })
                .collect()
        };
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, size(self.width)?, size(self.height)?);
        encoder.set_color(if opaque {
            png::ColorType::Rgb
        } else {
            png::ColorType::Rgba
        });
        encoder.set_depth(png::BitDepth::Eight);
        if let Some(ppi) = ppi {
            let per_meter = (ppi / 0.0254).round() as u32;
            encoder.set_pixel_dims(Some(png::PixelDimensions {
                xppu: per_meter,
                yppu: per_meter,
                unit: png::Unit::Meter,
            }));
        }
        let mut writer = encoder.write_header().map_err(bad)?;
        writer.write_image_data(&bytes).map_err(bad)?;
        writer.finish().map_err(bad)?;
        Ok(out)
    }
}
