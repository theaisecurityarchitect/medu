//! Renders PDF pages to PNG and compares two PDFs page by page.
//!
//!   medu-compare render <file.pdf> <out-dir> [scale]
//!   medu-compare diff <medu.pdf> <typst.pdf> <out-dir> [scale]
//!
//! `diff` writes one picture per page with both renderings side by side and
//! the differing pixels marked, and prints numbers for each page.

use std::path::Path;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

struct Image {
    w: usize,
    h: usize,
    /// RGBA, 8 bit.
    px: Vec<u8>,
}

fn render_pdf(path: &str, scale: f32) -> Result<Vec<Image>, String> {
    let data = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let pdf = Pdf::new(data).map_err(|e| format!("{path} is not a readable PDF: {e:?}"))?;
    let cache = RenderCache::new();
    let settings = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };
    let mut out = Vec::new();
    for page in pdf.pages().iter() {
        let pixmap = render(
            page,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &settings,
        );
        out.push(Image {
            w: usize::from(pixmap.width()),
            h: usize::from(pixmap.height()),
            px: pixmap.data_as_u8_slice().to_vec(),
        });
    }
    Ok(out)
}

fn write_png(path: &Path, img: &Image) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.w as u32, img.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&img.px).map_err(|e| e.to_string())
}

fn ink(img: &Image, x: usize, y: usize) -> u8 {
    if x >= img.w || y >= img.h {
        return 0;
    }
    let i = (y * img.w + x) * 4;
    let lum = (u32::from(img.px[i]) * 3 + u32::from(img.px[i + 1]) * 6 + u32::from(img.px[i + 2])) / 10;
    255 - lum as u8
}

/// The bounding box of the ink on a page: left, top, right, bottom in pixels.
fn bbox(img: &Image) -> Option<(usize, usize, usize, usize)> {
    let mut b: Option<(usize, usize, usize, usize)> = None;
    for y in 0..img.h {
        for x in 0..img.w {
            if ink(img, x, y) > 40 {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((l, t, r, bo)) => (l.min(x), t.min(y), r.max(x), bo.max(y)),
                });
            }
        }
    }
    b
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scale = |i: usize| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(1.5f32);
    match args.first().map(String::as_str) {
        Some("render") if args.len() >= 3 => {
            let pages = render_pdf(&args[1], scale(3))?;
            std::fs::create_dir_all(&args[2]).map_err(|e| e.to_string())?;
            for (i, img) in pages.iter().enumerate() {
                let path = Path::new(&args[2]).join(format!("page-{:03}.png", i + 1));
                write_png(&path, img)?;
                println!("{}", path.display());
            }
            Ok(())
        }
        Some("diff") if args.len() >= 4 => {
            let s = scale(4);
            let a = render_pdf(&args[1], s)?;
            let b = render_pdf(&args[2], s)?;
            std::fs::create_dir_all(&args[3]).map_err(|e| e.to_string())?;
            println!("pages: medu {} typst {}", a.len(), b.len());
            for i in 0..a.len().max(b.len()) {
                let blank = Image { w: 1, h: 1, px: vec![255; 4] };
                let ia = a.get(i).unwrap_or(&blank);
                let ib = b.get(i).unwrap_or(&blank);
                let (w, h) = (ia.w.max(ib.w), ia.h.max(ib.h));
                let gap = 8;
                let mut out = Image {
                    w: w * 3 + gap * 2,
                    h,
                    px: vec![255; (w * 3 + gap * 2) * h * 4],
                };
                let mut differing = 0usize;
                let mut inked = 0usize;
                for y in 0..h {
                    for x in 0..w {
                        let (pa, pb) = (ink(ia, x, y), ink(ib, x, y));
                        if pa > 40 || pb > 40 {
                            inked += 1;
                        }
                        let d = pa.abs_diff(pb);
                        if d > 60 {
                            differing += 1;
                        }
                        let mut put = |ox: usize, rgb: [u8; 3]| {
                            let o = (y * out.w + ox + x) * 4;
                            out.px[o..o + 3].copy_from_slice(&rgb);
                        };
                        put(0, [255 - pa; 3]);
                        put(w + gap, [255 - pb; 3]);
                        // Overlay: Medu only in red, Typst only in blue, both in grey.
                        let both = pa.min(pb);
                        put(
                            (w + gap) * 2,
                            [
                                255 - both.max(pb.saturating_sub(pa)),
                                255 - pa.max(pb),
                                255 - both.max(pa.saturating_sub(pb)),
                            ],
                        );
                    }
                }
                // With a crop "x,y,w,h" in points, only that part of the overlay is written.
                if let Some(c) = args.get(5) {
                    let v: Vec<f32> = c.split(',').filter_map(|p| p.parse().ok()).collect();
                    if v.len() == 4 {
                        let (cx, cy) = ((v[0] * s) as usize, (v[1] * s) as usize);
                        let (cw, ch) = (((v[2] * s) as usize).min(w.saturating_sub(cx)), ((v[3] * s) as usize).min(h.saturating_sub(cy)));
                        let mut crop = Image { w: cw, h: ch, px: vec![255; cw * ch * 4] };
                        for y in 0..ch {
                            let src = ((cy + y) * out.w + (w + gap) * 2 + cx) * 4;
                            crop.px[y * cw * 4..(y + 1) * cw * 4].copy_from_slice(&out.px[src..src + cw * 4]);
                        }
                        out = crop;
                    }
                }
                let path = Path::new(&args[3]).join(format!("diff-{:03}.png", i + 1));
                write_png(&path, &out)?;
                let fmt_box = |b: Option<(usize, usize, usize, usize)>| match b {
                    Some((l, t, r, bo)) => format!(
                        "{:.1},{:.1}..{:.1},{:.1}pt",
                        l as f32 / s, t as f32 / s, r as f32 / s, bo as f32 / s
                    ),
                    None => "empty".into(),
                };
                println!(
                    "page {}: differing {:.2}% of inked pixels; ink box medu {} typst {}; {}",
                    i + 1,
                    if inked == 0 { 0.0 } else { differing as f64 * 100.0 / inked as f64 },
                    fmt_box(bbox(ia)),
                    fmt_box(bbox(ib)),
                    path.display()
                );
            }
            Ok(())
        }
        _ => Err("usage: medu-compare render <pdf> <dir> [scale] | diff <medu.pdf> <typst.pdf> <dir> [scale]".into()),
    }
}
