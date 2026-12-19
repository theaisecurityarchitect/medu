//! Pages as single pictures: SVG or PNG.

use std::time::{Duration, Instant};

use super::draw::{Clock, Glyphs};
use super::{raster, svg};
use crate::layout::pages::{Layout, anchor_positions};
use crate::model::Info;

/// The kind of picture a page becomes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PageFormat {
    /// Lines and curves that stay sharp at any size.
    Svg,
    /// Pixels.
    Png {
        /// How many of them make an inch.
        ppi: f64,
    },
}

/// How pages become pictures.
#[derive(Debug, Clone, PartialEq)]
pub struct PageOptions {
    /// The kind of picture.
    pub format: PageFormat,
    /// Whether a page without a colour of its own stays see-through instead
    /// of white.
    pub transparent: bool,
    /// The pages wanted, as ranges that begin at 1 and include their end.
    /// Nothing stands for all.
    pub pages: Vec<(usize, usize)>,
}

impl Default for PageOptions {
    fn default() -> Self {
        Self {
            format: PageFormat::Png { ppi: 144.0 },
            transparent: false,
            pages: Vec::new(),
        }
    }
}

/// The resolutions that make sense.
pub const PPI: std::ops::RangeInclusive<f64> = 1.0..=2400.0;

impl PageOptions {
    /// Whether the options make sense for any document.
    pub fn check(&self) -> Result<(), String> {
        if let PageFormat::Png { ppi } = self.format
            && !PPI.contains(&ppi)
        {
            return Err(format!(
                "the resolution has to be between {} and {} pixels per inch",
                PPI.start(),
                PPI.end()
            ));
        }
        Ok(())
    }

    /// The numbers of the wanted pages among so many, in order.
    pub fn chosen(&self, count: usize) -> Result<Vec<usize>, String> {
        if self.pages.is_empty() {
            return Ok((1..=count).collect());
        }
        for (from, to) in &self.pages {
            if *from == 0 || from > to {
                return Err(format!("{from}-{to} is not a range of pages"));
            }
            if *from > count {
                return Err(format!("there is no page {from}; the document has {count}"));
            }
        }
        Ok((1..=count)
            .filter(|n| self.pages.iter().any(|(a, b)| (a..=b).contains(&n)))
            .collect())
    }
}

/// Makes pictures of the pages and hands them over one by one, with the
/// number of the page.
pub fn export_pages(
    layout: &Layout,
    info: &Info,
    lang: &str,
    options: &PageOptions,
    max_pixels: u64,
    max_time: Option<Duration>,
    take: &mut dyn FnMut(usize, Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    let chosen = options.chosen(layout.pages.len())?;
    let clock = Clock {
        until: max_time.and_then(|t| Instant::now().checked_add(t)),
    };
    let mut store = raster::Store::default();
    let mut glyphs = Glyphs::default();
    let labels = anchor_positions(&layout.pages);
    for number in chosen {
        let Some(page) = layout.pages.get(number - 1) else {
            continue;
        };
        clock.check()?;
        let file = match options.format {
            PageFormat::Svg => svg::write_page(
                page,
                &svg::Setup {
                    number,
                    title: info.title.as_deref(),
                    lang,
                    white: !options.transparent,
                    labels: &labels,
                },
                &mut glyphs,
                clock,
            )?
            .into_bytes(),
            PageFormat::Png { ppi } => raster::draw_page(
                page,
                ppi,
                !options.transparent,
                max_pixels,
                &mut store,
                clock,
            )?
            .to_png(Some(ppi))?,
        };
        take(number, file)?;
    }
    Ok(())
}
