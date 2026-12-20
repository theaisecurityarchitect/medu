//! Citations and the list of works: read once for a document, and then
//! placed like other text.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use super::inline::{Collector, span_style};
use super::{Engine, Error, Result};
use crate::bib::cite::{Citation, Entry, Item, Show, write};
use crate::bib::csl::{Display, Style as Csl};
use crate::bib::render::Run;
use crate::bib::{STYLES, Work, csl, import, terms::Language};
use crate::image::Files;
use crate::model::{self, Document, Node, Source};
use crate::style::Style;

/// The literature of a document, before anything was cited.
#[derive(Debug, Default)]
pub struct Library {
    works: Vec<Work>,
    keys: HashMap<String, usize>,
    style: Csl,
    lang: String,
    region: Option<String>,
}

/// What is written where a work is cited.
#[derive(Debug, Clone, Default)]
pub struct Cited {
    /// The citation itself.
    pub text: Arc<[Run]>,
    /// The names before it, if a style for footnotes is used in a sentence.
    pub names: Option<Arc<[Run]>>,
}

/// Everything about the literature that layout needs.
#[derive(Debug, Default)]
pub struct Literature {
    /// The citations by the number they were given when the document was
    /// read.
    pub cites: HashMap<u32, Cited>,
    /// The list, in its order.
    pub entries: Vec<Entry>,
    /// Whether lines after the first are indented.
    pub hanging: bool,
    /// Whether the numbers stand beside the text area.
    pub in_margin: bool,
    /// How far entries stand apart, in lines, if the style says so.
    pub entry_spacing: Option<f64>,
    /// The same for the lines of an entry.
    pub line_spacing: Option<f64>,
}

/// The anchor at the entry of a work.
pub fn anchor(work: usize) -> Arc<str> {
    Arc::from(format!("\u{1}work-{work}"))
}

impl Literature {
    /// What a citation shows where a text is repeated, such as a heading in
    /// the table of contents. References such as "[1]" are left out there,
    /// but not what belongs to the sentence.
    pub fn repeated(&self, cite: &model::Cite) -> Option<Arc<[Run]>> {
        if matches!(cite.show, model::CiteShow::Normal | model::CiteShow::None) {
            return None;
        }
        let cited = self.cites.get(&cite.serial.0)?;
        let runs = cited.names.as_ref().unwrap_or(&cited.text);
        // The place it is repeated at leads elsewhere already.
        let plain = |r: &Run| Run {
            work: None,
            ..r.clone()
        };
        Some(runs.iter().map(plain).collect())
    }
}

/// Whether the time is up.
fn check_time(until: Option<Instant>) -> Result<()> {
    if until.is_some_and(|u| Instant::now() > u) {
        return Err(Error::Limit(
            "reading the literature and writing the citations takes longer than the time limit"
                .into(),
        ));
    }
    Ok(())
}

fn wrong<T>(name: &str, message: impl std::fmt::Display) -> Result<T> {
    let shown: String = name.chars().take(60).collect();
    Err(Error::Source(format!("\"{shown}\": {message}")))
}

impl Library {
    /// Reads the sources and the style of a document, if it has any.
    /// It stops with an error at `until`.
    pub fn read(
        doc: &Document,
        files: &Files,
        notes: &mut Vec<String>,
        until: Option<Instant>,
    ) -> Result<Option<Self>> {
        let mut found: Option<&model::Bibliography> = None;
        super::pages::walk(&doc.content.0, &mut |n| {
            if let Node::Bibliography(b) = n {
                found.get_or_insert(b);
            }
        });
        let Some(b) = found else {
            return Ok(None);
        };
        let name = b.citation_style.as_str();
        let own = STYLES.iter().find(|(n, _)| *n == name);
        let style = match own {
            Some((_, source)) => csl::parse(source),
            None => {
                if files.get(name).is_none() && !name.contains(['.', ':']) {
                    let names: Vec<&str> = STYLES.iter().map(|(n, _)| *n).collect();
                    let hint = crate::decode::suggest(name, &names).unwrap_or_default();
                    return wrong(
                        name,
                        format_args!(
                            "there is no such citation style; {hint}, or the name of a CSL file handed over"
                        ),
                    );
                }
                let data = files.resolve(name).map_err(Error::Source)?;
                match std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)) {
                    Ok(text) => referred(text, files),
                    Err(_) => Err("the file is not UTF-8 text".into()),
                }
            }
        };
        let style = match style {
            Ok(style) => style,
            Err(e) => return wrong(name, e),
        };
        let (lang, region) = match (&doc.style.lang, &style.default_lang) {
            (Some(lang), _) => (lang.clone(), doc.style.region.clone()),
            (None, Some(code)) => match code.split_once('-') {
                Some((lang, region)) => (lang.to_owned(), Some(region.to_owned())),
                None => (code.clone(), None),
            },
            (None, None) => ("en".into(), None),
        };
        if style.list.is_none() {
            let shown: String = name.chars().take(60).collect();
            notes.push(format!(
                "the citation style \"{shown}\" does not say how works are listed; the list shows what a citation would"
            ));
        }
        let german = lang.to_ascii_lowercase().starts_with("de");
        let mut out = Self {
            style,
            lang,
            region,
            ..Self::default()
        };
        for source in &b.sources.0 {
            check_time(until)?;
            match source {
                Source::Work(work) => out.add((**work).clone(), notes),
                Source::Text(text) => match import::bibtex(text, german, notes) {
                    Ok(works) => works.into_iter().for_each(|w| out.add(w, notes)),
                    Err(e) => return wrong("sources", e),
                },
                Source::File(name) => {
                    let data = files.resolve(name).map_err(Error::Source)?;
                    let mut own = Vec::new();
                    let works = import::file(&data, german, &mut own);
                    let shown: String = name.chars().take(60).collect();
                    let room = 20usize.saturating_sub(notes.len());
                    notes.extend(own.iter().take(room).map(|n| format!("\"{shown}\": {n}")));
                    match works {
                        Ok(works) => works.into_iter().for_each(|w| out.add(w, notes)),
                        Err(e) => return wrong(name, e),
                    }
                }
            }
            if out.works.len() > import::MAX_WORKS {
                return wrong(
                    "sources",
                    format_args!("more than {} works", import::MAX_WORKS),
                );
            }
        }
        Ok(Some(out))
    }

    fn add(&mut self, work: Work, notes: &mut Vec<String>) {
        if self.keys.contains_key(&work.key) {
            if notes.len() < 20 {
                let shown: String = work.key.chars().take(40).collect();
                notes.push(format!(
                    "the key \"{shown}\" is there for more than one work; the first one counts"
                ));
            }
            return;
        }
        self.keys.insert(work.key.clone(), self.works.len());
        self.works.push(work);
    }

    fn tell_unknown(&self, key: &str, notes: &mut Vec<String>) {
        if notes.len() >= 20 {
            return;
        }
        let shown: String = key.chars().take(60).collect();
        let names = self.works.iter().take(2000).map(|w| w.key.as_str());
        let hint = crate::decode::closest(key, names.collect::<Vec<_>>())
            .map_or(String::new(), |n| format!("; did you mean \"{n}\"?"));
        let note = format!("no source has the key \"{shown}\"{hint}");
        if !notes.contains(&note) {
            notes.push(note);
        }
    }

    /// Notes citations of works that no source has, without writing any.
    pub fn check(&self, doc: &Document, notes: &mut Vec<String>) {
        super::pages::walk(&doc.content.0, &mut |n| {
            if let Node::Cite(c) = n {
                for to in c.to.0.iter().filter(|t| !self.keys.contains_key(&t.key)) {
                    self.tell_unknown(&to.key, notes);
                }
            }
        });
    }

    /// Whether citations stand in footnotes.
    pub fn in_notes(&self) -> bool {
        self.style.notes
    }

    /// Writes the citations, each with its number and the footnote it
    /// stands in, and the list.
    pub fn write(
        &self,
        cites: &[(&model::Cite, Option<usize>)],
        all: bool,
        notes: &mut Vec<String>,
        until: Option<Instant>,
    ) -> Result<Literature> {
        let mut list: Vec<Citation> = Vec::with_capacity(cites.len());
        // Which citations belong to which element.
        let mut owners: Vec<(u32, bool)> = Vec::with_capacity(cites.len());
        let mut unknown: Vec<(usize, String)> = Vec::new();
        for (cite, note) in cites {
            let mut items = Vec::with_capacity(cite.to.0.len());
            for to in &cite.to.0 {
                match self.keys.get(&to.key) {
                    Some(&work) => items.push(Item {
                        work,
                        locator: to
                            .locator
                            .clone()
                            .map(|l| (to.locator_kind.as_str().to_owned(), l)),
                        prefix: to.prefix.clone().unwrap_or_default(),
                        suffix: to.suffix.clone().unwrap_or_default(),
                    }),
                    None => {
                        let shown: String = to.key.chars().take(60).collect();
                        self.tell_unknown(&to.key, notes);
                        unknown.push((list.len(), format!("{shown}??")));
                    }
                }
            }
            let show = match cite.show {
                model::CiteShow::Normal => Show::Normal,
                model::CiteShow::Prose => Show::Prose,
                model::CiteShow::Author => Show::Author,
                model::CiteShow::Year => Show::Year,
                model::CiteShow::Full => Show::Full,
                model::CiteShow::None => Show::Nothing,
            };
            if self.style.notes && show == Show::Prose {
                list.push(Citation {
                    items: items.clone(),
                    note: *note,
                    show: Show::Normal,
                });
                owners.push((cite.serial.0, false));
                list.push(Citation {
                    items,
                    note: *note,
                    show: Show::Author,
                });
                owners.push((cite.serial.0, true));
            } else {
                list.push(Citation {
                    items,
                    note: *note,
                    show,
                });
                owners.push((cite.serial.0, false));
            }
        }
        let lang = Language::new(&self.style, &self.lang, self.region.as_deref());
        let written = match write(&self.style, &lang, &self.works, &list, all, until) {
            Ok(written) => written,
            Err(e) => {
                check_time(until)?;
                return Err(Error::Source(e));
            }
        };
        check_time(until)?;
        let mut out = Literature {
            entries: written.entries,
            hanging: self.style.hanging,
            in_margin: self.style.in_margin,
            entry_spacing: self.style.entry_spacing,
            line_spacing: self.style.line_spacing,
            ..Literature::default()
        };
        for (i, (mut runs, (serial, names))) in
            written.citations.into_iter().zip(owners).enumerate()
        {
            if !names {
                for (_, shown) in unknown.iter().filter(|(at, _)| *at == i) {
                    let space = if runs.is_empty() { "" } else { " " };
                    runs.push(Run {
                        text: format!("{space}{shown}"),
                        ..Run::default()
                    });
                }
            }
            let cited = out.cites.entry(serial).or_default();
            if names {
                cited.names = Some(runs.into());
            } else {
                cited.text = runs.into();
            }
        }
        Ok(out)
    }
}

/// Reads a style, or the one it refers to if that was handed over too. Medu
/// fetches nothing by itself.
fn referred(text: &str, files: &Files) -> std::result::Result<csl::Style, String> {
    const MOST: usize = 8;
    let mut text = text;
    let mut lang = None;
    let mut name: Option<String> = None;
    for _ in 0..MOST {
        let within = |e: String| match &name {
            Some(name) => format!("\"{name}\", which it refers to: {e}"),
            None => e,
        };
        let next = csl::refers_to(text);
        let file = next.as_ref().and_then(|(next, _)| {
            let named = files.get(&format!("{next}.csl"));
            named.or_else(|| files.get(next))
        });
        let (Some((next, its_lang)), Some(file)) = (next, file) else {
            let mut style = csl::parse(text).map_err(within)?;
            if lang.is_some() {
                style.default_lang = lang;
            }
            return Ok(style);
        };
        // The first one to name a language wins.
        lang = lang.or(its_lang);
        let file = file.strip_prefix(b"\xef\xbb\xbf").unwrap_or(file);
        text = std::str::from_utf8(file).map_err(|_| {
            format!("the file of \"{next}\", which it refers to, is not UTF-8 text")
        })?;
        name = Some(next);
    }
    Err("the style refers to others that only refer on, perhaps in a circle; hand over the one that says how things are written".into())
}

/// Adds what was written to a line of text.
pub(super) fn push(engine: &mut Engine, runs: &[Run], style: &Rc<Style>, out: &mut Collector) {
    if runs
        .iter()
        .find(|r| !r.text.is_empty())
        .is_some_and(|r| r.look.raise.is_some_and(|r| r > 0))
    {
        // A raised number stands at the word, as that of a note does.
        out.attach();
    }
    let mut part: Option<(u32, Display)> = None;
    for (i, run) in runs.iter().enumerate() {
        if run.display != part {
            let apart = |d: Option<(u32, Display)>| {
                matches!(d, Some((_, Display::Block | Display::Indent)))
            };
            if i > 0 && (apart(part) || apart(run.display)) {
                out.push_text("\n", style);
            } else if i > 0 && matches!(run.display, Some((_, Display::RightInline))) {
                out.push_text(" ", style);
            }
            if matches!(run.display, Some((_, Display::Indent))) {
                out.push_text("\u{2003}\u{2003}", style);
            }
            part = run.display;
        }
        let none = model::StyleProps::default();
        let look = &run.look;
        let mut st = style.clone();
        let mut set = |kind: &str| st = span_style(engine, kind, &st, st.clone(), &none);
        if look.is_italic() {
            set("emph");
        }
        if look.bold == Some(true) {
            set("strong");
        }
        if look.small_caps == Some(true) {
            set("smallcaps");
        }
        if look.underline == Some(true) {
            set("underline");
        }
        match look.raise {
            Some(r) if r > 0 => set("super"),
            Some(r) if r < 0 => set("sub"),
            _ => {}
        }
        let to = match (&look.link, run.work) {
            (Some(url), _) => Some(crate::frame::Destination::Url(url.clone())),
            (None, Some(work)) => Some(crate::frame::Destination::Label(anchor(work))),
            _ => None,
        };
        if let Some(to) = to {
            let web = look.link.is_some();
            let to = engine.link_to(to);
            st = st.with(|s| {
                s.link = Some(to);
                if web {
                    // An address is not a word.
                    s.hyphenate = Some(false);
                    s.smart_quotes = model::SmartQuotes::Off;
                }
            });
        }
        out.push_text(&run.text, &st);
    }
}
