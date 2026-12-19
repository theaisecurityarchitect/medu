//! Reads the pixels of picture files.

use std::io::Cursor;
use std::num::NonZeroU64;

use crate::image::{ImageFormat, Picture};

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
/// a JPEG file.
fn decode(picture: &Picture) -> Result<(u32, u32, Vec<[u8; 4]>), String> {
    let data: &[u8] = &picture.data;
    match picture.format {
        ImageFormat::Png => png_pixels(data),
        ImageFormat::Jpeg => jpeg_pixels(data),
        ImageFormat::Gif => gif_pixels(data, u64::from(picture.width) * u64::from(picture.height)),
        ImageFormat::WebP => webp_pixels(data),
        // Drawn elsewhere.
        ImageFormat::Svg => Err("it is a drawing".into()),
    }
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
        let bad = |e: String| format!("the picture \"{}\" cannot be read: {e}", picture.name);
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
