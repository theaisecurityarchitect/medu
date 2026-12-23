//! Typesets documents described in JSON.
//!
//! ```
//! let json = r#"{ "medu": 1, "content": ["Hello, world."] }"#;
//! let fonts = medu::FontBook::new();
//! let out = medu::render_pdf(json, &fonts, &medu::Limits::default()).unwrap();
//! assert!(out.pdf.starts_with(b"%PDF-"));
//! ```
//!
//! The JSON is data: nothing in it is executed, no file is opened and no
//! network connection is made. See `docs/ROADMAP.md` for what works.

#![warn(missing_docs)]

mod apart;
pub mod barcode;
pub mod bib;
mod border;
mod cff;
pub mod curve;
pub mod decode;
pub mod diagram;
mod drawing;
pub mod export;
pub mod field;
pub mod font;
pub mod frame;
pub mod geom;
pub mod highlight;
pub mod image;
pub mod invoice;
pub mod layout;
mod letter;
mod markdown;
pub mod math;
pub mod model;
pub mod numbering;
pub mod paint;
mod press;
pub(crate) mod profile;
pub mod quotes;
#[cfg(feature = "signatures")]
pub mod sign;
mod spread;
pub mod style;
pub mod templates;
pub mod theme;
mod topics;
mod values;

use std::time::Duration;

pub use export::pages::{PageFormat, PageOptions};
pub use font::FontBook;
pub use image::Files;
pub use medu_template::{Problem, csv, format};
pub use model::Document;

/// Whether a sign is invisible or changes how the text around it is shown:
/// such signs are left out where names of a document are repeated in a
/// message, which a program may show as it is.
pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Bounds on what a document may cost. Reaching one is an error, never a
/// crash.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// The largest input in bytes.
    pub max_input_bytes: usize,
    /// The deepest nesting of elements.
    pub max_depth: usize,
    /// The most pages.
    pub max_pages: usize,
    /// The longest paragraph in bytes.
    pub max_paragraph_bytes: usize,
    /// How often the document is laid out again until page numbers settle.
    pub max_rounds: usize,
    /// The longest time one call may take, for all its steps together.
    /// `None` for no limit. `template.deadline`, if set, ends a call as well.
    pub max_time: Option<Duration>,
    /// What filling data into a template may cost.
    pub template: medu_template::Limits,
    /// The most pixels one picture may have.
    pub max_image_pixels: u64,
    /// The most pixels all different pictures of a document may have together.
    pub max_total_image_pixels: u64,
    /// The most pixels a page may have as a PNG picture.
    pub max_page_pixels: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 16 * 1024 * 1024,
            max_depth: 48,
            max_pages: 2000,
            max_paragraph_bytes: 256 * 1024,
            max_rounds: 5,
            max_time: Some(Duration::from_secs(30)),
            template: medu_template::Limits::default(),
            max_image_pixels: 40_000_000,
            max_total_image_pixels: 250_000_000,
            max_page_pixels: 100_000_000,
        }
    }
}

/// Why a document could not be read or set.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The input is not JSON.
    Syntax {
        /// What the parser said.
        message: String,
        /// The line, starting at 1.
        line: usize,
        /// The column, starting at 1.
        column: usize,
    },
    /// The JSON is not a valid document.
    Invalid(Vec<Problem>),
    /// A limit was reached or no font was usable.
    Layout(layout::Error),
    /// The output could not be written.
    Output(String),
    /// The options do not fit the document; nothing is wrong with it.
    Options(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Syntax {
                message,
                line,
                column,
            } => write!(
                f,
                "not valid JSON at line {line}, column {column}: {message}"
            ),
            Self::Invalid(problems) => {
                write!(f, "the document has {} problem(s):", problems.len())?;
                for p in problems {
                    write!(f, "\n  {p}")?;
                }
                Ok(())
            }
            Self::Layout(e) => write!(f, "{e}"),
            Self::Output(e) | Self::Options(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// The error as JSON, for programs that correct their own documents.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Syntax {
                message,
                line,
                column,
            } => serde_json::json!({
                "error": "syntax", "message": message, "line": line, "column": column
            }),
            Self::Invalid(problems) => serde_json::json!({
                "error": "invalid",
                "problems": problems.iter().map(|p| serde_json::json!({
                    "path": p.path, "message": p.message, "hint": p.hint
                })).collect::<Vec<_>>()
            }),
            Self::Layout(e) => serde_json::json!({ "error": "layout", "message": e.to_string() }),
            Self::Output(e) => serde_json::json!({ "error": "output", "message": e }),
            Self::Options(e) => serde_json::json!({ "error": "options", "message": e }),
        }
    }
}

/// The stack the work runs on. Elements inside one another are handled by
/// functions that call one another; the nesting limit bounds how deep, and
/// this is room for that depth whatever stack the caller happens to have.
const STACK: usize = 64 << 20;

thread_local! {
    static ROOMY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` on a thread with a deep stack, unless this already is one.
fn roomy<T: Send>(f: impl FnOnce() -> Result<T, Error> + Send) -> Result<T, Error> {
    #[cfg(not(target_family = "wasm"))]
    {
        if ROOMY.with(std::cell::Cell::get) {
            return f();
        }
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("medu".into())
                .stack_size(STACK)
                .spawn_scoped(scope, || {
                    ROOMY.with(|r| r.set(true));
                    f()
                });
            match worker {
                Ok(handle) => handle
                    .join()
                    .unwrap_or_else(|_| Err(Error::Output("the work stopped unexpectedly".into()))),
                Err(e) => Err(Error::Output(format!("no thread could be started: {e}"))),
            }
        })
    }
    #[cfg(target_family = "wasm")]
    {
        f()
    }
}

/// Reads and checks a document.
pub fn parse(json: &str, limits: &Limits) -> Result<Document, Error> {
    parse_with_data(json, None, limits)
}

/// Reads a document, fills `data` into its placeholders (over the
/// document's own `data`), and checks the result.
pub fn parse_with_data(
    json: &str,
    data: Option<&serde_json::Value>,
    limits: &Limits,
) -> Result<Document, Error> {
    roomy(|| parse_here(json, data, limits, &mut Seen::default()))
}

/// What is noticed while a document is read.
#[derive(Default)]
struct Seen {
    /// The pictures, if they are asked for.
    pictures: Option<Vec<layout::faults::Placed>>,
    /// Notes for the author.
    warnings: Vec<String>,
}

fn parse_here(
    json: &str,
    data: Option<&serde_json::Value>,
    limits: &Limits,
    seen: &mut Seen,
) -> Result<Document, Error> {
    use decode::{Cx, Decode};
    let limits = &with_deadline(limits, std::time::Instant::now());
    let mut value = expand(json, data, limits)?;
    let serde_json::Value::Object(map) = &mut value else {
        return Err(Error::Invalid(Vec::new()));
    };
    let has_version = map.contains_key("medu");
    if !has_version {
        map.insert("medu".into(), model::FORMAT_VERSION.into());
    }
    let serde_json::Value::Object(map) = &value else {
        return Err(Error::Invalid(Vec::new()));
    };
    let mut cx = Cx::new(limits.max_depth);
    cx.until = limits.template.deadline;
    cx.pictures = seen.pictures.take();
    if let Some(styles) = map.get("styles") {
        match styles {
            serde_json::Value::Object(styles) => {
                for (name, style) in styles {
                    cx.key("styles", |cx| {
                        cx.key(name, |cx| match style {
                            serde_json::Value::Object(props) => {
                                for key in props.keys() {
                                    let norm = key.replace('-', "_");
                                    if model::NOT_FOR_STYLES.contains(&norm.as_str()) {
                                        cx.key(key, |cx| {
                                            cx.error(
                                                format!("a style cannot set \"{key}\""),
                                                Some("styles hold properties such as font, size, fill or spacing; content belongs to the element".into()),
                                            );
                                        });
                                    }
                                }
                            }
                            other => cx.expected("an object of properties", other),
                        });
                    });
                }
                cx.styles = Some(styles);
            }
            other => cx.key("styles", |cx| cx.expected("an object of styles", other)),
        }
    }
    cx.lang = map.get("lang").and_then(serde_json::Value::as_str);
    cx.title = map
        .get("info")
        .and_then(|info| info.get("title"))
        .and_then(serde_json::Value::as_str);
    let doc = Document::decode(&value, &mut cx);
    if let Some(date) = doc.as_ref().and_then(|d| d.info.date.as_deref())
        && !export::pdf::date_is_valid(date)
    {
        cx.key("info", |cx| {
            cx.key("date", |cx| {
                cx.error(
                    format!(
                        "\"{}\" is not a date",
                        date.chars().take(40).collect::<String>()
                    ),
                    Some("write 2026-01-31 or 2026-01-31T12:00:00Z".into()),
                );
            });
        });
    }
    if let Some(doc) = &doc {
        let listed = map
            .get("pdf")
            .and_then(|pdf| pdf.get("attachments"))
            .is_some_and(serde_json::Value::is_array);
        export::pdf::check(doc, listed, &mut cx);
    }
    seen.pictures = cx.pictures.take();
    seen.warnings = cx.notes();
    if !has_version {
        seen.warnings.push(format!(
            "the document does not say its format version, so it is read as version {0}; write \"medu\": {0} at its start",
            model::FORMAT_VERSION
        ));
    }
    seen.warnings.extend(cx.marks.warnings());
    let problems = cx.finish();
    match doc {
        Some(doc) if problems.is_empty() => Ok(doc),
        _ => Err(Error::Invalid(problems)),
    }
}

/// Reads JSON that is not larger than it may be.
fn read_json(json: &str, limits: &Limits) -> Result<serde_json::Value, Error> {
    if json.len() > limits.max_input_bytes {
        return Err(Error::Invalid(vec![Problem {
            path: String::new(),
            message: format!(
                "the input has {} bytes; the limit is {}",
                json.len(),
                limits.max_input_bytes
            ),
            hint: None,
        }]));
    }
    // A mark of the byte order, which some editors write, is no content.
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    serde_json::from_str(json).map_err(|e| Error::Syntax {
        message: {
            // serde_json appends the position; it is reported separately.
            let s = e.to_string();
            match s.rfind(" at line ") {
                Some(i) => s[..i].to_owned(),
                None => s,
            }
        },
        line: e.line(),
        column: e.column(),
    })
}

/// Reads a document and fills in its data, without checking the result:
/// repetition, conditions and components are resolved, and `data` and
/// `components` are gone. A document that uses none of this comes back as
/// it is. The paths in the problems of a filled document refer to what this
/// returns.
pub fn expand(
    json: &str,
    data: Option<&serde_json::Value>,
    limits: &Limits,
) -> Result<serde_json::Value, Error> {
    let invalid = |message: String, hint: Option<String>| {
        Error::Invalid(vec![Problem {
            path: String::new(),
            message,
            hint,
        }])
    };
    let value = read_json(json, limits)?;
    let serde_json::Value::Object(map) = &value else {
        return Err(invalid(
            format!(
                "expected a document object, found {}",
                decode::describe(&value)
            ),
            Some("start with { \"medu\": 1, \"content\": [ ... ] }".into()),
        ));
    };
    let at_version = |message: String| {
        Error::Invalid(vec![decode::Problem {
            path: "/medu".into(),
            message,
            hint: Some(format!("write \"medu\": {}", model::FORMAT_VERSION)),
        }])
    };
    match map.get("medu") {
        // What has content is meant as a document.
        None if map.contains_key("content") => {}
        None => {
            return Err(invalid(
                "the document does not say its format version".into(),
                Some("add \"medu\": 1".into()),
            ));
        }
        Some(v) => match v.as_u64() {
            Some(n) if n == u64::from(model::FORMAT_VERSION) => {}
            Some(n) => {
                return Err(at_version(format!(
                    "this document is in format version {n}; this build reads version {}",
                    model::FORMAT_VERSION
                )));
            }
            None => {
                return Err(at_version(format!(
                    "expected the format version as a whole number, found {}",
                    decode::describe(v)
                )));
            }
        },
    }
    if medu_template::is_template(&value) || data.is_some() {
        let mut bounds = limits.template.clone();
        // The sources of a bibliography have kinds of their own.
        bounds.typed.push("sources".into());
        if bounds.deadline.is_none() {
            bounds.deadline = limits
                .max_time
                .and_then(|t| std::time::Instant::now().checked_add(t));
        }
        let rules = medu_template::Rules {
            guard: Some(&|at| {
                if at.key == "tex" && at.whole && at.mixed {
                    return Err("this text was put together from words of the document and of the data, so that it cannot be read as a formula; hand over the value alone and write the formula where it is used, as in \"x^2 + {{value}}\"".into());
                }
                Ok(match at.key {
                    "tex" if at.own => math::as_one(at.before, at.text),
                    "tex" if !at.whole => math::plain(at.before, at.text),
                    _ => at.text.into(),
                })
            }),
            // Braces draw hexagons in a diagram.
            raw: Some(&|at| at.key == "source" && at.kind == Some("diagram")),
            every: Some(&|at| at.key == "tex"),
            ..medu_template::Rules::default()
        };
        return medu_template::expand_by(&value, data, &bounds, rules)
            .map(|(filled, _)| filled)
            .map_err(Error::Invalid);
    }
    Ok(value)
}

/// A finished PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    /// The file.
    pub pdf: Vec<u8>,
    /// The number of pages.
    pub pages: usize,
    /// Notes for the author: things that worked, but probably not as meant.
    pub warnings: Vec<String>,
}

impl Rendered {
    /// The same with more notes.
    fn with(mut self, notes: Vec<String>) -> Self {
        self.warnings.extend(notes);
        self
    }
}

/// Lays out a checked document that uses no files.
pub fn layout(
    doc: &Document,
    fonts: &FontBook,
    limits: &Limits,
) -> Result<layout::pages::Layout, Error> {
    layout_with_files(doc, fonts, &Files::new(), limits)
}

/// Lays out a checked document; `files` are the pictures it may name.
pub fn layout_with_files(
    doc: &Document,
    fonts: &FontBook,
    files: &Files,
    limits: &Limits,
) -> Result<layout::pages::Layout, Error> {
    roomy(|| layout::pages::layout_document(doc, fonts, files, limits).map_err(Error::Layout))
}

/// What can be said about the literature of a document without laying it
/// out: citations of works that no source has, and sources that cannot be
/// read.
pub fn check_literature(doc: &Document, files: &Files, limits: &Limits) -> Vec<String> {
    let check = || Ok(layout::pages::check_literature(doc, files, limits));
    roomy(check).unwrap_or_else(|e| vec![e.to_string()])
}

/// Everything a document is set from.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    /// The document as JSON text.
    pub json: &'a str,
    /// Data for the placeholders of a template, laid over the document's own.
    pub data: Option<&'a serde_json::Value>,
    /// The fonts.
    pub fonts: &'a FontBook,
    /// The files the document may name: pictures and attachments.
    pub files: &'a Files,
    /// The limits.
    pub limits: &'a Limits,
}

/// Sets a document as PDF from everything it needs.
pub fn render(input: &Input) -> Result<Rendered, Error> {
    roomy(|| render_here(input))
}

/// Reads the document and has its colours for print look as its profile says,
/// for as long as the second part lives.
fn opened(
    input: &Input,
    started: std::time::Instant,
) -> Result<(Document, Vec<String>, Option<press::Press>), Error> {
    // Both readings share the time of the call.
    let limits = with_deadline(input.limits, started);
    let mut seen = Seen::default();
    let mut read = || parse_here(input.json, input.data, &limits, &mut seen);
    let mut doc = read()?;
    let press = press_of(&doc, input.files)?;
    if press.is_some() {
        // Some colours are mixed while the document is read.
        doc = read()?;
    }
    Ok((doc, seen.warnings, press))
}

fn press_of(doc: &Document, files: &Files) -> Result<Option<press::Press>, Error> {
    let Some(name) = &doc.pdf.cmyk_profile else {
        return Ok(None);
    };
    let data = files.resolve(name);
    let press = data.and_then(|d| {
        press::Press::set(&d).map_err(|why| format!("the colour profile cannot be used: {why}"))
    });
    press.map(Some).map_err(|message| {
        Error::Invalid(vec![decode::Problem {
            path: "/pdf/cmyk_profile".into(),
            message,
            hint: None,
        }])
    })
}

fn render_here(input: &Input) -> Result<Rendered, Error> {
    let started = std::time::Instant::now();
    let (doc, notes, _press) = opened(input, started)?;
    let limits = rest(input.limits, started);
    let made = render_document_here(&doc, input.fonts, input.files, &limits);
    // Makes room for a second look.
    drop(doc);
    made.map(|m| m.with(notes))
        .map_err(|e| placed(input, started, e))
}

/// Says of pictures that cannot be used where they stand, all at once. The
/// layout and what writes the file know a picture, but not its place; so the
/// document is looked at again, which costs nothing as long as all is well.
/// Other errors stay as they are.
fn placed(input: &Input, started: std::time::Instant, error: Error) -> Error {
    let told = match &error {
        Error::Layout(e @ (layout::Error::Image(_) | layout::Error::Limit(_))) => Some(e),
        // As all say it who read the pixels of a picture.
        Error::Output(m) => {
            let why = m.strip_prefix(export::pdf::NOT_WRITTEN).unwrap_or(m);
            if !why.starts_with("the picture \"") && !why.starts_with(export::pdf::BAD_PICTURE) {
                return error;
            }
            None
        }
        _ => return error,
    };
    let limits = rest(input.limits, started);
    if limits.max_time.is_some_and(|t| t.is_zero()) {
        return error;
    }
    let mut seen = Seen {
        pictures: Some(Vec::new()),
        ..Seen::default()
    };
    let timed = with_deadline(input.limits, started);
    if parse_here(input.json, input.data, &timed, &mut seen).is_err() {
        return error;
    }
    let pictures = seen.pictures.unwrap_or_default();
    let info = layout::pages::DocInfo::default();
    let mut engine = layout::Engine::new(input.fonts, input.files, &limits, &info);
    match layout::faults::faults(&mut engine, &pictures, told) {
        Some(problems) => Error::Invalid(problems),
        None => error,
    }
}

/// The limits with the end of the time of a call that began at `started`
/// written down, so that the steps that look at the end and not at the length
/// (filling in data, reading diagrams) share it.
fn with_deadline(limits: &Limits, started: std::time::Instant) -> Limits {
    let mut out = limits.clone();
    let own = limits.max_time.and_then(|t| started.checked_add(t));
    // The earlier end counts: the caller's or that of the time of the call.
    out.template.deadline = match (limits.template.deadline, own) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    out
}

/// The limits for what is still to do of a call that began at `started`: its
/// time is one for all steps together.
fn rest(limits: &Limits, started: std::time::Instant) -> Limits {
    let own = limits.max_time.map(|t| t.saturating_sub(started.elapsed()));
    let caller = limits
        .template
        .deadline
        .map(|d| d.saturating_duration_since(std::time::Instant::now()));
    Limits {
        max_time: match (own, caller) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        },
        ..limits.clone()
    }
}

/// Sets a document as [`render`] does and tells what that says, without
/// keeping the PDF.
pub fn check(input: &Input) -> Result<RenderedPages, Error> {
    render(input).map(|made| RenderedPages {
        pages: made.pages,
        warnings: made.warnings,
    })
}

/// What is known about a document whose pages were set, but not as a PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedPages {
    /// The number of pages of the whole document.
    pub pages: usize,
    /// Notes for the author: things that worked, but probably not as meant.
    pub warnings: Vec<String>,
}

/// What the author counts on and only a PDF can do.
fn only_in_pdf(doc: &Document) -> Option<String> {
    doc.pdf.encryption.as_ref().map(|_| {
        "only a PDF can have passwords and limits; this file can be read by everybody".into()
    })
}

/// Sets a document and makes a picture of each wanted page. `take` gets them
/// one by one: the number of the page, from 1, the number of pages of the
/// whole document, and the file. An error it returns ends the work.
pub fn render_pages(
    input: &Input,
    options: &PageOptions,
    take: &mut (dyn FnMut(usize, usize, Vec<u8>) -> Result<(), String> + Send),
) -> Result<RenderedPages, Error> {
    options.check().map_err(Error::Options)?;
    roomy(|| {
        let started = std::time::Instant::now();
        let (doc, notes, _press) = opened(input, started)?;
        let left = rest(input.limits, started);
        let layout = match layout_with_files(&doc, input.fonts, input.files, &left) {
            Ok(layout) => layout,
            Err(e) => {
                drop(doc);
                return Err(placed(input, started, e));
            }
        };
        let count = layout.pages.len();
        options.chosen(count).map_err(Error::Options)?;
        let mut is_refused = false;
        let made = export::pages::export_pages(
            &layout,
            &doc.info,
            doc.style.lang.as_deref().unwrap_or("en"),
            options,
            input.limits.max_page_pixels,
            rest(input.limits, started).max_time,
            &mut |number, file| {
                let taken = take(number, count, file);
                is_refused = taken.is_err();
                taken
            },
        );
        if let Err(e) = made {
            drop((layout, doc));
            return Err(match Error::Output(e) {
                // What the caller says is not about the document.
                e if is_refused => e,
                e => placed(input, started, e),
            });
        }
        let mut warnings = layout.warnings;
        warnings.extend(notes);
        warnings.extend(only_in_pdf(&doc));
        Ok(RenderedPages {
            pages: count,
            warnings,
        })
    })
}

/// A finished HTML file.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedHtml {
    /// The file.
    pub html: String,
    /// Notes for the author: things that worked, but probably not as meant.
    pub warnings: Vec<String>,
}

/// Sets a document as one HTML file whose text finds its own lines. It loads
/// nothing and runs nothing.
pub fn render_html(input: &Input) -> Result<RenderedHtml, Error> {
    roomy(|| {
        let started = std::time::Instant::now();
        let (doc, notes, _press) = opened(input, started)?;
        let Input { fonts, files, .. } = *input;
        let limits = &rest(input.limits, started);
        let layout = match layout::pages::layout_document_for(&doc, fonts, files, limits, true) {
            Ok(layout) => layout,
            Err(e) => {
                drop(doc);
                return Err(placed(input, started, Error::Layout(e)));
            }
        };
        let clock = export::draw::Clock {
            until: input.limits.max_time.and_then(|t| started.checked_add(t)),
        };
        let lang = doc.style.lang.as_deref().unwrap_or("en");
        let mut warnings = layout.warnings.clone();
        warnings.extend(notes);
        warnings.extend(only_in_pdf(&doc));
        let html = export::html::export_html(&layout, &doc.info, lang, clock);
        drop((layout, doc));
        let html = html.map_err(|e| placed(input, started, Error::Output(e)))?;
        Ok(RenderedHtml { html, warnings })
    })
}

/// Sets a document as PDF.
pub fn render_pdf(json: &str, fonts: &FontBook, limits: &Limits) -> Result<Rendered, Error> {
    render_pdf_with_data(json, None, fonts, limits)
}

/// Fills data into a document and sets it as PDF.
pub fn render_pdf_with_data(
    json: &str,
    data: Option<&serde_json::Value>,
    fonts: &FontBook,
    limits: &Limits,
) -> Result<Rendered, Error> {
    // Reading and setting share the time of the call.
    let started = std::time::Instant::now();
    let input = Input {
        json,
        data,
        fonts,
        files: &Files::new(),
        limits,
    };
    roomy(|| {
        let mut seen = Seen::default();
        let timed = with_deadline(limits, started);
        let doc = parse_here(json, data, &timed, &mut seen)?;
        let made = render_document_here(&doc, fonts, input.files, &rest(limits, started));
        drop(doc);
        made.map(|m| m.with(seen.warnings))
            .map_err(|e| placed(&input, started, e))
    })
}

/// Sets a checked document as PDF.
pub fn render_document_pdf(
    doc: &Document,
    fonts: &FontBook,
    limits: &Limits,
) -> Result<Rendered, Error> {
    roomy(|| render_document_here(doc, fonts, &Files::new(), limits))
}

fn render_document_here(
    doc: &Document,
    fonts: &FontBook,
    files: &Files,
    limits: &Limits,
) -> Result<Rendered, Error> {
    let started = std::time::Instant::now();
    let layout = layout_with_files(doc, fonts, files, limits)?;
    let lang = doc.style.lang.as_deref().unwrap_or("en");
    let until = rest(limits, started).max_time;
    let pdf = export::pdf::export_pdf(&layout, &doc.info, lang, &doc.pdf, files, until)
        .map_err(|e| Error::Output(e.to_string()))?;
    Ok(Rendered {
        pdf,
        pages: layout.pages.len(),
        warnings: layout.warnings,
    })
}

pub use topics::{example, parts, schema_of, topics, topics_like, unknown_topic};

/// The JSON Schema of the document format.
pub fn schema() -> serde_json::Value {
    use decode::{Decode, Defs};
    let mut defs = Defs::default();
    let root = Document::schema(&mut defs);
    let mut defs = defs.into_map();
    if let Some(props) = defs
        .get_mut("Document")
        .and_then(|d| d.get_mut("properties"))
        .and_then(serde_json::Value::as_object_mut)
    {
        props.insert(
            "data".into(),
            serde_json::json!({
                "type": "object",
                "description": "Named values for placeholders. A string may hold {{ name }}, {{ order.total | currency:EUR }}, {{ sum(items.*.price) }}. Anywhere in a list, {\"type\":\"each\",\"in\":\"items\",\"as\":\"item\",\"content\":[...]} repeats its content, {\"type\":\"if\",\"test\":\"total > 0\",\"content\":[...],\"else\":[...]} chooses, and {\"type\":\"use\",\"component\":\"name\",\"with\":{...}} inserts a component."
            }),
        );
        props.insert(
            "components".into(),
            serde_json::json!({
                "type": "object",
                "description": "Reusable pieces by name.",
                "additionalProperties": {
                    "type": "object",
                    "properties": {
                        "params": { "type": "object", "description": "Parameters with their default values." },
                        "content": { "description": "The content; it may use the parameters as {{ name }}." }
                    },
                    "additionalProperties": false
                }
            }),
        );
    }
    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Medu document",
        "allOf": [root],
        "$defs": defs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_of_a_call_is_shared_by_its_steps() {
        let limits = Limits {
            max_time: Some(Duration::from_secs(10)),
            ..Limits::default()
        };
        let now = std::time::Instant::now();
        let Some(earlier) = now.checked_sub(Duration::from_secs(4)) else {
            return;
        };
        let left = rest(&limits, earlier).max_time.unwrap();
        assert!(left <= Duration::from_secs(6) && left > Duration::from_secs(5));
        let gone = now.checked_sub(Duration::from_secs(20)).unwrap_or(earlier);
        if gone < earlier {
            assert_eq!(rest(&limits, gone).max_time, Some(Duration::ZERO));
        }
        let free = Limits {
            max_time: None,
            ..Limits::default()
        };
        assert_eq!(rest(&free, earlier).max_time, None);
        // An end the caller set counts too, the earlier of the two.
        let soon = Limits {
            template: medu_template::Limits {
                deadline: now.checked_add(Duration::from_secs(1)),
                ..medu_template::Limits::default()
            },
            ..limits.clone()
        };
        assert!(rest(&soon, now).max_time.unwrap() <= Duration::from_secs(1));
        assert_eq!(
            with_deadline(&soon, now).template.deadline,
            soon.template.deadline
        );
        let late = Limits {
            template: medu_template::Limits {
                deadline: now.checked_add(Duration::from_secs(3600)),
                ..medu_template::Limits::default()
            },
            ..limits.clone()
        };
        assert!(rest(&late, now).max_time.unwrap() <= Duration::from_secs(10));
        assert_eq!(
            with_deadline(&late, now).template.deadline,
            now.checked_add(Duration::from_secs(10))
        );
    }
}
