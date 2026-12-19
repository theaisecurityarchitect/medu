//! Citations and the list of works: read once for a document, and then
//! placed like other text.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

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
}

/// The anchor at the entry of a work.
pub fn anchor(work: usize) -> Arc<str> {
    Arc::from(format!("\u{1}work-{work}"))
}

fn wrong<T>(name: &str, message: impl std::fmt::Display) -> Result<T> {
    let shown: String = name.chars().take(60).collect();
    Err(Error::Source(format!("\"{shown}\": {message}")))
}

impl Library {
    /// Reads the sources and the style of a document, if it has any.
    pub fn read(doc: &Document, files: &Files, notes: &mut Vec<String>) -> Result<Option<Self>> {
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
                    Ok(text) => csl::parse(text),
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
            match source {
                Source::Work(work) => out.add((**work).clone(), notes),
                Source::Text(text) => match import::bibtex(text, german) {
                    Ok(works) => works.into_iter().for_each(|w| out.add(w, notes)),
                    Err(e) => return wrong("sources", e),
                },
                Source::File(name) => {
                    let data = files.resolve(name).map_err(Error::Source)?;
                    match import::file(&data, german) {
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
                        if notes.len() < 20 {
                            let names: Vec<&str> = self
                                .works
                                .iter()
                                .take(2000)
                                .map(|w| w.key.as_str())
                                .collect();
                            let hint = crate::decode::closest(&to.key, names)
                                .map_or(String::new(), |n| format!("; did you mean \"{n}\"?"));
                            notes.push(format!("no source has the key \"{shown}\"{hint}"));
                        }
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
        let written = write(&self.style, &lang, &self.works, &list, all).map_err(Error::Source)?;
        let mut out = Literature {
            entries: written.entries,
            hanging: self.style.hanging,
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
        let mut set = |kind: &str| st = span_style(kind, &st, st.clone(), &none);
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
