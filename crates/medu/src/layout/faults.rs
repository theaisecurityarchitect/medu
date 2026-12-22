//! Finds the pictures of a document that cannot be used, with their places.
//!
//! The layout and what writes the files know a picture, but not where the
//! document names it. So this looks at all pictures again, only once something
//! went wrong.

use std::collections::{BTreeMap, HashMap};

use super::{Engine, Error};
use crate::decode::{MAX_PROBLEMS, Problem};
use crate::model::PageRanges;

/// A picture as an element names it.
pub(crate) struct Placed {
    /// The place of the element.
    pub place: String,
    /// The file or `data:` address.
    pub src: String,
    /// The page of a PDF file.
    pub page: Option<u32>,
    /// Several pages of it.
    pub pages: Option<PageRanges>,
    /// Whether the fields of a form are shown.
    pub fields: bool,
    /// Whether it stands in one of several versions, so that it may never be
    /// used.
    pub is_choice: bool,
}

/// What is wrong with a picture.
struct Fault {
    /// As the layout says it.
    error: Error,
    /// The property it is about.
    key: &'static str,
    /// What to say, if it is not what the layout says.
    message: Option<String>,
    hint: Option<String>,
    /// Whether it is this picture, and not all of them together.
    is_own: bool,
}

impl Fault {
    fn new(error: Error, key: &'static str) -> Self {
        Self {
            is_own: !matches!(error, Error::Limit(_)),
            error,
            key,
            message: None,
            hint: None,
        }
    }
}

const DAMAGED: &str = "the file is damaged; hand over a sound copy, such as one that was saved anew by a program for pictures";

/// Which of these pictures cannot be used. `told` is what the layout stopped
/// at, or `None` if a picture could not be read while a file was written. The
/// engine has to be a fresh one. If what was told is not among what is found,
/// or nothing is found, the trouble lies elsewhere and there is no answer.
pub(crate) fn faults(
    engine: &mut Engine,
    pictures: &[Placed],
    told: Option<&Error>,
) -> Option<Vec<Problem>> {
    let mut is_told = told.is_none();
    let mut looked = HashMap::new();
    let mut known = HashMap::new();
    let mut out: Vec<Problem> = Vec::new();
    // Those that may never have been used.
    let mut maybe: Vec<Problem> = Vec::new();
    let mut dropped = 0usize;
    for picture in pictures {
        if engine.ticks(500).is_err() {
            break;
        }
        let pages = picture.pages.as_ref().map(|p| p.0.as_slice());
        let key = (picture.src.as_str(), picture.page, pages, picture.fields);
        let fault = known
            .entry(key)
            .or_insert_with(|| fault(engine, picture, &mut looked).err());
        let Some(fault) = fault else {
            continue;
        };
        let is_it = told == Some(&fault.error);
        // What is too much counts for all together: only where the layout
        // stopped does it say something.
        if !fault.is_own && (!is_it || is_told) {
            continue;
        }
        is_told |= is_it;
        let (Error::Image(whole) | Error::Limit(whole) | Error::Font(whole) | Error::Source(whole)) =
            &fault.error;
        let seen = |text: &str| text.chars().filter(|c| !crate::is_hidden(*c)).collect();
        let problem = Problem {
            path: format!("{}/{}", picture.place, fault.key),
            message: seen(fault.message.as_ref().unwrap_or(whole)),
            hint: fault.hint.as_deref().map(seen),
        };
        let list = if picture.is_choice && !is_it {
            &mut maybe
        } else {
            &mut out
        };
        if list.len() < MAX_PROBLEMS {
            list.push(problem);
        } else if !picture.is_choice {
            dropped += 1;
        }
    }
    if out.is_empty() && told.is_none() {
        out = maybe;
    }
    if dropped > 0 {
        out.push(Problem {
            path: String::new(),
            message: format!("{dropped} more problems are not shown"),
            hint: None,
        });
    }
    (is_told && !out.is_empty()).then_some(out)
}

/// Reads a picture to its last pixel, with all that it shows itself. `looked`
/// remembers what was found out about the pictures within.
fn fault(
    engine: &mut Engine,
    picture: &Placed,
    looked: &mut HashMap<String, Option<String>>,
) -> Result<(), Fault> {
    let src = picture.src.as_str();
    let data = match engine.files.resolve(src) {
        Ok(data) => data,
        Err(whole) => {
            let mut fault = Fault::new(Error::Image(whole), "src");
            if crate::image::data_uri(src).is_none() {
                let (message, hint) = engine.files.missing(src);
                fault.message = Some(message);
                fault.hint = Some(hint);
            }
            return Err(fault);
        }
    };
    // Each picture is read with nothing remembered, so that all it shows is
    // known afterwards. What was there before counts only once.
    engine.pictures.clear();
    if let Err(error) = read(engine, picture) {
        let key = match &error {
            Error::Image(_) => wrong_page(engine, picture, &data),
            _ => "src",
        };
        let mut fault = Fault::new(error, key);
        fault.is_own |= crate::image::probe(&data)
            .is_ok_and(|(_, w, h, _)| u64::from(w) * u64::from(h) > engine.limits.max_image_pixels);
        return Err(fault);
    }
    // In a fixed order, so that the same document gets the same answer.
    let shown: BTreeMap<_, _> = std::mem::take(&mut engine.pictures).into_iter().collect();
    for (name, one) in shown {
        if one.drawing.is_some() {
            continue;
        }
        let why = match looked.get(&name) {
            Some(why) => {
                let pixels = u64::from(one.width) * u64::from(one.height);
                engine.picture_pixels = engine.picture_pixels.saturating_sub(pixels);
                why.clone()
            }
            None => {
                engine.ticks(500).map_err(|e| Fault::new(e, "src"))?;
                let why = unreadable(&one);
                looked.insert(name, why.clone());
                why
            }
        };
        if let Some(why) = why {
            let mut fault = Fault::new(Error::Image(why), "src");
            fault.hint = Some(DAMAGED.into());
            return Err(fault);
        }
    }
    Ok(())
}

fn read(engine: &mut Engine, picture: &Placed) -> super::Result<()> {
    match &picture.pages {
        Some(ranges) => {
            for page in engine.pdf_numbers(&picture.src, &ranges.0)? {
                engine.picture_page(&picture.src, Some(page), picture.fields)?;
            }
        }
        None => {
            engine.picture_page(&picture.src, picture.page, picture.fields)?;
        }
    }
    Ok(())
}

/// The property that is wrong with a picture that could not be read: the page,
/// if the file itself is good and has none of that number, or else the file.
fn wrong_page(engine: &mut Engine, picture: &Placed, data: &[u8]) -> &'static str {
    let key = match picture {
        Placed { pages: Some(_), .. } => "pages",
        Placed { page: Some(_), .. } => "page",
        Placed { fields: true, .. } => "fields",
        _ => return "src",
    };
    let is_page = if crate::image::is_pdf(data) {
        let asked = match (&picture.pages, picture.page) {
            (Some(ranges), _) => ranges.0.clone(),
            (None, page) => vec![(page.unwrap_or(1), page.unwrap_or(1))],
        };
        engine.pdf_numbers(&picture.src, &[(1, 1)]).is_ok()
            && engine.pdf_numbers(&picture.src, &asked).is_err()
    } else {
        crate::drawing::is_svg(data) || crate::image::probe(data).is_ok()
    };
    if is_page { key } else { "src" }
}

/// Why the pixels of a picture cannot be read, if they cannot.
fn unreadable(picture: &crate::image::Picture) -> Option<String> {
    // A small photo that is drawn over and over takes long to read.
    if picture.format == crate::image::ImageFormat::Jpeg {
        let scans = picture.data.windows(2).filter(|w| *w == [0xff, 0xda]);
        let pixels = u64::from(picture.width) * u64::from(picture.height);
        if pixels.saturating_mul(scans.count() as u64) > 200_000_000 {
            return None;
        }
    }
    crate::export::pixels::Pixels::read(picture).err()
}
