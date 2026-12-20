//! Writes one work as a style says: an entry of the list, a citation, or a
//! key to sort by.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use super::csl::{
    Case, DatePart, Display, Form, Format, Gender, Inverted, Match, NameSet, Names, Node,
    NumberForm, Pages, Particle, Plural, Precedes, SameRule, Source, Style, Test,
};
use super::terms::Language;
use super::text::{BOLD, ITALIC, LOWERED, PROTECT, RAISED, SMALL, bare};
use super::{Date, Day, Person, Work};

/// How a piece of text looks. What is open is decided further out.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Look {
    pub italic: Option<bool>,
    /// Whether italics are turned around here, as for a title in a title.
    pub turned: bool,
    pub bold: Option<bool>,
    pub small_caps: Option<bool>,
    pub underline: Option<bool>,
    pub raise: Option<i8>,
    pub link: Option<Arc<str>>,
}

impl Look {
    /// Whether the text is in italics after all.
    pub fn is_italic(&self) -> bool {
        self.italic.unwrap_or(false) != self.turned
    }
}

/// A piece of text with one look.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Run {
    /// The text.
    pub text: String,
    /// Its look.
    pub look: Look,
    /// Whether its letters keep their case.
    pub(crate) keep: bool,
    /// The part of the entry it stands in, if it has a place of its own.
    pub display: Option<(u32, Display)>,
    /// The work it leads to, in a citation.
    pub work: Option<usize>,
    /// Whether it ends with a quotation mark that the style put there.
    pub(crate) closing: bool,
}

impl Run {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// What an element wrote, and whether it asked for variables and got any.
#[derive(Debug, Clone, Default)]
pub struct Out {
    /// The text.
    pub runs: Vec<Run>,
    asked: bool,
    got: bool,
}

impl Out {
    fn is_empty(&self) -> bool {
        self.runs.iter().all(|r| r.text.is_empty())
    }
}

/// Where a citation stands among those of the same work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    /// The first one.
    #[default]
    First,
    /// A later one.
    Later,
    /// Right after one of the same work.
    Again,
    /// The same, at another place in the work.
    AgainElsewhere,
}

/// What is known about a work in a document.
#[derive(Debug, Clone, Default)]
pub struct Place {
    /// Its number in the list.
    pub number: usize,
    /// The letter after the year, or none.
    pub suffix: String,
    /// A short name such as "Knu84".
    pub label: String,
    /// The place in the work: its kind, such as "page", and where.
    pub locator: Option<(String, String)>,
    /// Where the citation stands.
    pub position: Position,
    /// Whether the last footnote with the work is close.
    pub near: bool,
    /// The number of the footnote that cited it first.
    pub first_note: Option<usize>,
    /// How many more names are shown than the style says.
    pub more_names: usize,
    /// How much is shown of the given names, one by one: 1 for the
    /// initials, 2 for all.
    pub given: Vec<u8>,
    /// Whether what tells works apart in the last resort is written.
    pub told_apart: bool,
}

/// What is left to do before a hostile style is stopped.
#[derive(Debug)]
pub struct Fuel {
    left: Cell<u64>,
    /// How often something was burnt, to look at the clock now and then.
    count: Cell<u32>,
    until: Option<Instant>,
}

impl Fuel {
    /// For writing until a point in time, if there is one.
    pub fn new(until: Option<Instant>) -> Self {
        Self {
            left: Cell::new(20_000_000),
            count: Cell::new(0),
            until,
        }
    }

    /// Takes away some. When nothing is left, the next `burn` tells.
    pub fn charge(&self, amount: usize) {
        self.left.set(self.left.get().saturating_sub(amount as u64));
    }

    /// Takes away some, and stops if that was the last.
    pub fn burn(&self, amount: usize) -> Result<(), String> {
        self.charge(amount + 1);
        if self.left.get() == 0 {
            return Err("the citation style takes too much work for these sources".into());
        }
        let count = self.count.get().wrapping_add(1);
        self.count.set(count);
        if count.is_multiple_of(1024) && self.until.is_some_and(|u| Instant::now() > u) {
            return Err("writing the citations takes longer than the time limit".into());
        }
        Ok(())
    }
}

/// The most pieces of text an entry may have while it is written.
const MAX_RUNS: usize = 20_000;

#[derive(Debug, Default)]
struct State {
    /// Variables that were written in place of missing names.
    gone: Vec<String>,
    /// Which variables gave something, while that matters.
    seen: Option<Vec<String>>,
    /// The first names that were written, or what stood in for them.
    author: Option<Vec<Run>>,
    /// The same names one by one.
    people: Vec<String>,
    /// How many of them the style shows.
    shown: usize,
    suffix_done: bool,
    displays: u32,
    depth: usize,
}

/// Everything for writing one work.
pub struct Cx<'a> {
    /// The style.
    pub style: &'a Style,
    /// The language.
    pub lang: &'a Language<'a>,
    /// The work.
    pub work: &'a Work,
    /// Its place in the document.
    pub place: &'a Place,
    /// The settings for names of the part of the style.
    pub set: &'a NameSet,
    /// Whether an entry of the list is written.
    pub list: bool,
    /// Whether the text is only to be sorted by.
    pub sorting: bool,
    /// Persons whose given names are shown to tell them from others, and how
    /// much of them as in [`Place::given`].
    pub given: &'a HashMap<String, u8>,
    /// The names of the entry before, if they are not written twice.
    pub before: &'a [String],
    /// Whether the names are left out, since they stand in the text.
    pub no_author: bool,
    /// The bound on the work.
    pub fuel: &'a Fuel,
    state: RefCell<State>,
}

type Done<T> = Result<T, String>;

/// How deep elements and macros may be nested while writing.
const MAX_DEPTH: usize = 256;

/// What persons are told apart by.
pub fn person_key(p: &Person) -> String {
    format!(
        "{}\u{1}{}\u{1}{}\u{1}{}",
        p.family, p.given, p.particle, p.dropping
    )
}

impl<'a> Cx<'a> {
    /// For writing a work in a part of a style.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        style: &'a Style,
        lang: &'a Language<'a>,
        work: &'a Work,
        place: &'a Place,
        set: &'a NameSet,
        given: &'a HashMap<String, u8>,
        fuel: &'a Fuel,
    ) -> Self {
        Self {
            style,
            lang,
            work,
            place,
            set,
            list: false,
            sorting: false,
            given,
            before: &[],
            no_author: false,
            fuel,
            state: RefCell::default(),
        }
    }

    /// The names that were written first, or what stood in for them.
    pub fn author(&self) -> Option<Vec<Run>> {
        self.state.borrow().author.clone()
    }

    /// The names that were written first, one by one.
    pub fn people(&self) -> Vec<String> {
        self.state.borrow().people.clone()
    }

    /// How many of these the style shows if nothing else asks for more.
    pub fn shown_names(&self) -> usize {
        self.state.borrow().shown
    }

    /// A piece of text, which takes some of what may be written.
    fn run(&self, text: impl Into<String>) -> Run {
        let run = Run::new(text);
        self.fuel.charge(1 + run.text.len() / 4);
        run
    }

    /// Writes elements one after the other.
    pub fn nodes(&self, nodes: &[Node], delimiter: &str) -> Done<Out> {
        {
            let mut state = self.state.borrow_mut();
            state.depth += 1;
            if state.depth > MAX_DEPTH {
                return Err("the citation style is nested too deep".into());
            }
        }
        let mut out = Out::default();
        for node in nodes {
            let one = self.node(node, delimiter)?;
            out.asked |= one.asked;
            out.got |= one.got;
            if one.is_empty() {
                continue;
            }
            if !out.runs.is_empty() && !delimiter.is_empty() {
                out.runs.push(self.run(delimiter));
            }
            self.fuel.charge(one.runs.len() / 4);
            out.runs.extend(one.runs);
            if out.runs.len() > MAX_RUNS {
                return Err("the citation style writes too much for one work".into());
            }
        }
        self.state.borrow_mut().depth -= 1;
        Ok(out)
    }

    /// Writes an element. `delimiter` is that of the group around it, which
    /// holds for what a choice gives as well.
    fn node(&self, node: &Node, delimiter: &str) -> Done<Out> {
        self.fuel.burn(0)?;
        match node {
            Node::Text(source, format) => {
                let mut out = self.source(source)?;
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Number(variable, form, format) => {
                let mut out = self.value(variable, Form::Long);
                if let [run] = &mut out.runs[..]
                    && is_numeric(&run.text)
                    && *form != NumberForm::Numeric
                {
                    // It follows the gender of what is counted.
                    let word = match &self.place.locator {
                        Some((kind, _)) if variable == "locator" => kind.as_str(),
                        _ => variable.as_str(),
                    };
                    run.text = self.number(&run.text, *form, self.lang.gender(word));
                }
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Label(variable, form, plural, format) => {
                let mut out = Out::default();
                let (name, value) = if variable == "locator" {
                    match &self.place.locator {
                        Some((kind, value)) if !kind.is_empty() => {
                            let name = match kind.as_str() {
                                "article" => "article-locator",
                                "title" => "title-locator",
                                kind => kind,
                            };
                            (name, value.as_str().to_owned())
                        }
                        _ => return Ok(out),
                    }
                } else {
                    match self.work.text(variable).filter(|_| !self.is_gone(variable)) {
                        Some(v) => (variable.as_str(), bare(v)),
                        None => return Ok(out),
                    }
                };
                let many = match plural {
                    Plural::Always => true,
                    Plural::Never => false,
                    Plural::Contextual if name.starts_with("number-of") => value.trim() != "1",
                    Plural::Contextual => is_many(&value),
                };
                if is_numeric(&value) || variable == "locator" || variable == "page" {
                    out.runs
                        .extend(self.lang.term(name, *form, many).map(|t| self.run(t)));
                }
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Names(names, format) => {
                let first = self.state.borrow().author.is_none();
                let mut out = self.names(names, names, true)?;
                if first && !out.is_empty() {
                    // The names alone, without the words around them.
                    let said = self.state.borrow_mut().author.take();
                    let alone = Format {
                        prefix: String::new(),
                        suffix: String::new(),
                        display: None,
                        ..format.clone()
                    };
                    let said = self.finish(said.unwrap_or_else(|| out.runs.clone()), &alone);
                    self.state.borrow_mut().author = Some(said);
                    if self.no_author {
                        out.runs.clear();
                    }
                }
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Date {
                variable,
                localized,
                shown,
                parts,
                delimiter,
                format,
            } => {
                let date = self.work.dates.get(variable.as_str());
                let mut out = Out {
                    asked: true,
                    ..Out::default()
                };
                let Some(date) = date.filter(|_| !self.is_gone(variable)) else {
                    return Ok(out);
                };
                out.runs = self.date(
                    variable,
                    date,
                    localized.as_deref(),
                    *shown,
                    parts,
                    delimiter,
                );
                out.got = !out.is_empty();
                if out.got {
                    self.saw(variable);
                }
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Group(inner, delimiter, format) => {
                let mut out = self.nodes(inner, delimiter)?;
                if out.asked && !out.got {
                    // Words around something that is not there go with it.
                    out.runs.clear();
                }
                out.runs = self.finish(out.runs, format);
                Ok(out)
            }
            Node::Choose(branches) => {
                for b in branches {
                    self.fuel.charge(b.tests.len());
                    let mut tests = b.tests.iter().map(|t| self.holds(t));
                    let yes = b.tests.is_empty()
                        || match b.how {
                            Match::All => tests.all(|t| t),
                            Match::Any => tests.any(|t| t),
                            Match::None => !tests.any(|t| t),
                        };
                    if yes {
                        return self.nodes(&b.then, delimiter);
                    }
                }
                Ok(Out::default())
            }
        }
    }

    fn is_gone(&self, variable: &str) -> bool {
        self.state.borrow().gone.iter().any(|g| g == variable)
    }

    fn saw(&self, variable: &str) {
        if let Some(seen) = &mut self.state.borrow_mut().seen
            && !seen.iter().any(|s| s == variable)
        {
            seen.push(variable.to_owned());
        }
    }

    fn source(&self, source: &Source) -> Done<Out> {
        Ok(match source {
            Source::Variable(name, form) => self.value(name, *form),
            Source::Macro(i) => {
                let nodes = self.style.macros.get(*i).map_or(&[][..], Vec::as_slice);
                let mut out = self.nodes(nodes, "")?;
                if !out.is_empty() {
                    // It counts as a variable that has something.
                    (out.asked, out.got) = (true, true);
                }
                out
            }
            Source::Term(name, form, plural) => {
                let mut text = self.lang.term(name, *form, *plural);
                if let Some(text) = text
                    .as_mut()
                    .filter(|_| name == "no date" && !self.work.dates.contains_key("issued"))
                {
                    self.add_suffix(text);
                }
                Out {
                    runs: text.map(|t| self.run(t)).into_iter().collect(),
                    ..Out::default()
                }
            }
            Source::Value(text) => Out {
                runs: vec![self.run(text.clone())],
                ..Out::default()
            },
        })
    }

    /// Adds the letter that tells works of one year apart to what stands for
    /// the year, unless the style does that itself.
    fn add_suffix(&self, text: &mut String) {
        if self.sorting
            || self.style.places_suffix
            || self.place.suffix.is_empty()
            || std::mem::replace(&mut self.state.borrow_mut().suffix_done, true)
        {
            return;
        }
        text.push_str(&suffixed(text, &self.place.suffix));
    }

    /// The text of a variable.
    fn raw(&self, name: &str) -> Option<Cow<'_, str>> {
        let own: Option<Cow<str>> = match name {
            "citation-number" if self.sorting => Some(format!("{:06}", self.place.number).into()),
            "citation-number" => Some(self.place.number.to_string().into()),
            "citation-label" => Some(self.work.text(name).unwrap_or(&self.place.label).into()),
            "year-suffix" => Some(self.place.suffix.as_str().into()),
            "locator" => self.place.locator.as_ref().map(|(_, v)| v.as_str().into()),
            "first-reference-note-number" => self.place.first_note.map(|n| n.to_string().into()),
            _ => self.work.text(name).map(Cow::Borrowed),
        };
        own.filter(|t| !t.is_empty())
    }

    fn value(&self, name: &str, form: Form) -> Out {
        let mut out = Out {
            asked: true,
            ..Out::default()
        };
        if self.is_gone(name) {
            return out;
        }
        let short = (form == Form::Short && !name.ends_with("-short"))
            .then(|| self.raw(&format!("{name}-short")))
            .flatten();
        let Some(text) = short.or_else(|| self.raw(name)) else {
            return out;
        };
        out.got = true;
        self.saw(name);
        let dash = || {
            self.lang
                .term("page-range-delimiter", Form::Long, false)
                .unwrap_or_else(|| "–".into())
        };
        let text = match name {
            "page" => pages(&text, self.style.pages, &dash()),
            "locator"
                if self
                    .place
                    .locator
                    .as_ref()
                    .is_some_and(|(kind, _)| kind == "page") =>
            {
                pages(&text, self.style.pages, &dash())
            }
            "volume" | "issue" | "number" | "chapter-number" | "locator" if is_numeric(&text) => {
                pages(&text, None, "–")
            }
            _ => text.into_owned(),
        };
        self.fuel.charge(text.len() / 4);
        let link = match name {
            "URL" => web(&text),
            "DOI" => Some(format!("https://doi.org/{}", encoded(&text, true))),
            "PMID" => Some(format!(
                "https://www.ncbi.nlm.nih.gov/pubmed/{}",
                encoded(&text, true)
            )),
            "PMCID" => Some(format!(
                "https://www.ncbi.nlm.nih.gov/pmc/articles/{}",
                encoded(&text, true)
            )),
            _ => None,
        };
        out.runs = marked(&text);
        self.fuel.charge(out.runs.len());
        if let Some(link) = link {
            let link: Arc<str> = link.into();
            for run in &mut out.runs {
                run.look.link = Some(link.clone());
                run.keep = true;
            }
        }
        out
    }

    fn holds(&self, test: &Test) -> bool {
        match test {
            Test::Kind(kind) => self.work.kind == kind,
            Test::Variable(name) => self.has(name),
            Test::Numeric(name) => self.raw(name).is_some_and(|t| {
                self.fuel.charge(t.len() / 16);
                is_numeric(&bare(&t))
            }),
            Test::Uncertain(name) => self.work.dates.get(name.as_str()).is_some_and(|d| d.circa),
            Test::Locator(kind) => self.place.locator.as_ref().is_some_and(|(k, _)| {
                k == kind.strip_suffix("-locator").unwrap_or(kind)
                    || (k == "sub-verbo" && kind == "sub")
            }),
            Test::Position(wanted) => {
                let at = self.place.position;
                !self.list
                    && match wanted.as_str() {
                        "first" => at == Position::First,
                        "subsequent" => at != Position::First,
                        "ibid" => matches!(at, Position::Again | Position::AgainElsewhere),
                        "ibid-with-locator" => at == Position::AgainElsewhere,
                        "near-note" => at != Position::First && self.place.near,
                        _ => false,
                    }
            }
            Test::Disambiguate(wanted) => self.place.told_apart == *wanted,
        }
    }

    fn has(&self, name: &str) -> bool {
        !self.is_gone(name)
            && (self.raw(name).is_some()
                || self.work.names.contains_key(name)
                || self.work.dates.contains_key(name))
    }

    // -- Looks -------------------------------------------------------------

    /// Gives a text the look and surroundings an element asks for.
    pub fn finish(&self, mut runs: Vec<Run>, f: &Format) -> Vec<Run> {
        runs.retain(|r| !r.text.is_empty());
        if runs.is_empty() {
            return runs;
        }
        self.fuel.charge(runs.len() / 8);
        if f.case.is_some() || f.quotes || f.strip_periods {
            let length: usize = runs.iter().map(|r| r.text.len()).sum();
            self.fuel.charge(length / 16);
        }
        if f.strip_periods {
            for run in &mut runs {
                run.text.retain(|c| c != '.');
            }
        }
        if let Some(case) = f.case {
            let lang = self.work.text("language").map(str::to_lowercase);
            let english = lang.map_or(self.lang.lang == "en", |l| l.starts_with("en"));
            change_case(&mut runs, case, english);
        }
        for run in &mut runs {
            let look = &mut run.look;
            look.italic = look.italic.or(f.italic);
            look.bold = look.bold.or(f.bold);
            look.small_caps = look.small_caps.or(f.small_caps);
            look.underline = look.underline.or(f.underline);
            look.raise = look.raise.or(f.raise);
        }
        if f.quotes && !self.sorting {
            let term = |name: &str| self.lang.term(name, Form::Long, false).unwrap_or_default();
            let (open, close) = (term("open-quote"), term("close-quote"));
            let inner = (term("open-inner-quote"), term("close-inner-quote"));
            // Quotation marks within become those of the second kind.
            for run in &mut runs {
                if run.text.contains(['"', '“', '”', '„', '«', '»']) {
                    let mut text = String::with_capacity(run.text.len());
                    for c in run.text.chars() {
                        match c {
                            '"' => text.push('\''),
                            _ if open.trim().starts_with(c) => text.push_str(&inner.0),
                            _ if close.trim().starts_with(c) => text.push_str(&inner.1),
                            '“' => text.push_str(&inner.0),
                            '”' => text.push_str(&inner.1),
                            c => text.push(c),
                        }
                    }
                    run.text = text;
                }
            }
            runs.insert(0, self.run(open));
            runs.push(Run {
                closing: true,
                ..self.run(close)
            });
        }
        if !f.prefix.is_empty() {
            runs.insert(0, self.run(f.prefix.clone()));
        }
        if !f.suffix.is_empty() {
            runs.push(self.run(f.suffix.clone()));
        }
        if let Some(display) = f.display {
            let mut state = self.state.borrow_mut();
            state.displays += 1;
            for run in &mut runs {
                run.display.get_or_insert((state.displays, display));
            }
        }
        runs
    }

    // -- Numbers -----------------------------------------------------------

    fn number(&self, text: &str, form: NumberForm, gender: Option<Gender>) -> String {
        let mut out = String::new();
        let mut digits = String::new();
        let flush = |digits: &mut String, out: &mut String| {
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                // What has letters, such as "2nd" or "4b", stays.
                out.push_str(digits);
                digits.clear();
                return;
            }
            match digits.parse::<u64>() {
                Ok(n) => match form {
                    NumberForm::Numeric => out.push_str(digits),
                    NumberForm::Roman if (1..=3999).contains(&n) => {
                        out.push_str(
                            &crate::numbering::Numbering::parse("i")
                                .map_or_else(|| n.to_string(), |p| p.apply(&[n])),
                        );
                    }
                    NumberForm::Roman => out.push_str(digits),
                    NumberForm::LongOrdinal if (1..=10).contains(&n) => {
                        match self.lang.long_ordinal(n, gender) {
                            Some(word) => out.push_str(&word),
                            None => {
                                out.push_str(digits);
                                out.push_str(&self.lang.ordinal(n, gender));
                            }
                        }
                    }
                    _ => {
                        out.push_str(digits);
                        out.push_str(&self.lang.ordinal(n, gender));
                    }
                },
                Err(_) => out.push_str(digits),
            }
            digits.clear();
        };
        for c in bare(text).chars() {
            if c.is_alphanumeric() {
                digits.push(c);
            } else {
                flush(&mut digits, &mut out);
                out.push(c);
            }
        }
        flush(&mut digits, &mut out);
        out
    }

    // -- Dates -------------------------------------------------------------

    fn date(
        &self,
        variable: &str,
        date: &Date,
        localized: Option<&str>,
        shown: u8,
        parts: &[DatePart],
        delimiter: &str,
    ) -> Vec<Run> {
        if self.sorting {
            let key = |d: &Day| {
                // Years before Christ come first.
                let year = d.year + 10_000;
                format!("{year:05}{:02}{:02}", d.month, d.day)
            };
            if let Some(words) = &date.words {
                return vec![Run::new(words.clone())];
            }
            let mut text = key(&date.from);
            let len = match (localized, shown, parts.iter().map(|p| p.part).max()) {
                (Some(_), 1, _) | (None, _, Some('y')) if parts.len() <= 1 => 5,
                (Some(_), 2, _) => 7,
                _ => 9,
            };
            text.truncate(len);
            if let Some(to) = &date.to {
                text.push('-');
                text.push_str(&key(to));
            }
            return vec![Run::new(text)];
        }
        if let Some(words) = &date.words {
            let mut words = words.clone();
            if variable == "issued" {
                self.add_suffix(&mut words);
            }
            return vec![self.run(words)];
        }
        let (list, delimiter) = match localized {
            Some(form) => {
                let (mut list, between) = self.lang.date(form);
                list.retain(|p| match p.part {
                    'y' => true,
                    'm' => shown >= 2,
                    _ => shown >= 3,
                });
                // The style may say more about single parts.
                for p in &mut list {
                    if let Some(own) = parts.iter().find(|o| o.part == p.part) {
                        if !own.form.is_empty() {
                            p.form.clone_from(&own.form);
                        }
                        if own.range.is_some() {
                            p.range.clone_from(&own.range);
                        }
                        let f = &own.format;
                        p.format.case = f.case.or(p.format.case);
                        p.format.italic = f.italic.or(p.format.italic);
                        p.format.bold = f.bold.or(p.format.bold);
                        p.format.strip_periods |= f.strip_periods;
                    }
                }
                (list, between)
            }
            None => (parts.to_vec(), delimiter.to_owned()),
        };
        let has = |d: &Day, part: char| match part {
            'm' => d.month != 0,
            'd' => d.day != 0 && d.month != 0,
            _ => true,
        };
        let write = |d: &Day, list: &[DatePart], last_bare: bool| -> Vec<Run> {
            let present: Vec<&DatePart> = list.iter().filter(|p| has(d, p.part)).collect();
            let mut out = Vec::new();
            for (i, p) in present.iter().enumerate() {
                let text = self.date_part(variable, d, p, present.len() == 2);
                let mut f = p.format.clone();
                if last_bare && i + 1 == present.len() {
                    // The full stop of "3." belongs to the number.
                    let stop = p.part != 'y' && f.suffix.starts_with('.');
                    f.suffix = if stop { "." } else { "" }.into();
                }
                let runs = self.finish(vec![self.run(text)], &f);
                if runs.is_empty() {
                    continue;
                }
                if !out.is_empty() && !delimiter.is_empty() {
                    out.push(self.run(delimiter.clone()));
                }
                out.extend(runs);
            }
            out
        };
        let dash = |list: &[DatePart]| {
            let own = list.iter().find_map(|p| p.range.clone());
            self.run(own.unwrap_or_else(|| "–".into()))
        };
        let from = &date.from;
        if date.no_start {
            let mut out = vec![dash(&list)];
            out.extend(write(from, &list, false));
            return out;
        }
        if date.no_end {
            let mut out = write(from, &list, true);
            out.push(dash(&list));
            return out;
        }
        let Some(to) = &date.to else {
            return write(from, &list, false);
        };
        if list.iter().any(|p| has(from, p.part) != has(to, p.part)) {
            // One is known better than the other: both are written out.
            let mut out = write(from, &list, true);
            out.push(dash(&list));
            out.extend(write(to, &list, false));
            return out;
        }
        // Of two dates only what differs is written twice.
        let rank = |part: char| match part {
            'y' => 0,
            'm' => 1,
            _ => 2,
        };
        let differs = list
            .iter()
            .filter(|p| match p.part {
                'y' => from.year != to.year,
                'm' => from.month != to.month,
                _ => from.day != to.day,
            })
            .map(|p| rank(p.part))
            .min();
        let Some(differs) = differs else {
            return write(from, &list, false);
        };
        let twice = |p: &DatePart| rank(p.part) >= differs;
        let start = list.iter().position(twice).unwrap_or(0);
        let end = list.iter().rposition(twice).map_or(list.len(), |i| i + 1);
        let mut out = write(from, &list[..start], false);
        out.extend(write(from, &list[start..end], true));
        out.push(dash(&list[start..end]));
        out.extend(write(to, &list[start..], false));
        out
    }

    fn date_part(&self, variable: &str, d: &Day, p: &DatePart, alone: bool) -> String {
        match p.part {
            'y' => {
                let mut text = match d.year {
                    y if y < 0 => {
                        let bc = self.lang.term("bc", Form::Long, false).unwrap_or_default();
                        format!("{} {bc}", -y)
                    }
                    y if p.form == "short" => format!("{:02}", y % 100),
                    y if (1..1000).contains(&y) => {
                        let ad = self.lang.term("ad", Form::Long, false).unwrap_or_default();
                        format!("{y} {ad}")
                    }
                    y => y.to_string(),
                };
                if variable == "issued" {
                    self.add_suffix(&mut text);
                }
                text
            }
            'm' => {
                let m = usize::from(d.month);
                match p.form.as_str() {
                    _ if m > 12 => self
                        .lang
                        .term(&format!("season-{:02}", m - 12), Form::Long, false)
                        .unwrap_or_default(),
                    "numeric" => m.to_string(),
                    "numeric-leading-zeros" => format!("{m:02}"),
                    "short" => self
                        .lang
                        .term(&format!("month-{m:02}"), Form::Short, false)
                        .unwrap_or_default(),
                    _ => self
                        .lang
                        .month_alone(m)
                        .filter(|_| alone)
                        .map(str::to_owned)
                        .or_else(|| self.lang.term(&format!("month-{m:02}"), Form::Long, false))
                        .unwrap_or_default(),
                }
            }
            _ => match p.form.as_str() {
                "numeric-leading-zeros" => format!("{:02}", d.day),
                "ordinal" => format!("{}{}", d.day, self.lang.day_ordinal(d.day, d.month)),
                _ => d.day.to_string(),
            },
        }
    }

    // -- Names -------------------------------------------------------------

    /// The names of an element. `look` is the element whose settings count:
    /// in a substitute without any of its own those of the outer one.
    fn names(&self, n: &Names, look: &Names, substitute: bool) -> Done<Out> {
        let mut out = Out {
            asked: true,
            ..Out::default()
        };
        let set = look.set.over(self.set);
        let mut lists: Vec<(&str, &[Person])> = n
            .variables
            .iter()
            .filter(|v| !self.is_gone(v))
            .filter_map(|v| {
                let people = self.work.names.get(v.as_str())?;
                (!people.is_empty()).then_some((v.as_str(), people.as_slice()))
            })
            .collect();
        // Who did both is named once.
        if let [("editor", a), ("translator", b)] | [("translator", a), ("editor", b)] = &lists[..]
            && a == b
            && look.label.is_some()
        {
            let people = *a;
            lists = vec![("editortranslator", people)];
        }
        if set.form == Some(Form::Count) {
            let count: usize = lists
                .iter()
                .map(|(v, people)| self.shown(people.len(), self.others(v), &set).0)
                .sum();
            if count > 0 {
                out.got = true;
                out.runs.push(self.run(if self.sorting {
                    format!("{count:05}")
                } else {
                    count.to_string()
                }));
            }
            return Ok(out);
        }
        self.fuel.burn(0)?;
        let first = self.state.borrow().author.is_none();
        let mut written: Vec<Vec<Run>> = Vec::with_capacity(lists.len());
        let mut texts: Vec<Vec<String>> = Vec::with_capacity(lists.len());
        for (variable, people) in &lists {
            let mut own = Vec::new();
            written.push(self.list(variable, people, look, &set, &[], &mut own));
            texts.push(own);
        }
        if first && written.iter().any(|w| !w.is_empty()) {
            let between = || set.names_delimiter.clone().unwrap_or_else(|| ", ".into());
            let mut said: Vec<Run> = Vec::new();
            for runs in written.iter().filter(|w| !w.is_empty()) {
                if !said.is_empty() {
                    said.push(self.run(between()));
                }
                said.extend(runs.iter().cloned());
            }
            let people = texts.concat();
            if self.list && !self.sorting && self.style.same_author.is_some() {
                self.replace(&mut lists, &mut written, &texts, &people, look, &set);
            }
            let mut state = self.state.borrow_mut();
            state.author = Some(said);
            state.people = people;
            state.shown = lists.first().map_or(0, |(v, p)| {
                self.shown_at_first(p.len(), self.others(v), &set)
            });
        }
        for ((variable, people), mut runs) in lists.into_iter().zip(written) {
            if runs.is_empty() {
                continue;
            }
            out.got = true;
            self.saw(variable);
            if let Some((form, plural, format)) = &look.label
                && !self.sorting
            {
                let many = match plural {
                    Plural::Always => true,
                    Plural::Never => false,
                    Plural::Contextual => people.len() > 1 || self.others(variable),
                };
                let word = self.lang.term(variable, *form, many);
                let word = self.finish(word.map(|w| self.run(w)).into_iter().collect(), format);
                if look.label_first {
                    runs.splice(0..0, word);
                } else {
                    runs.extend(word);
                }
            }
            if !out.runs.is_empty() {
                let between = set.names_delimiter.clone().unwrap_or_else(|| ", ".into());
                out.runs.push(self.run(between));
            }
            out.runs.extend(runs);
        }
        if !out.is_empty() || !substitute {
            return Ok(out);
        }
        for node in &n.substitute {
            let outer = self.state.borrow_mut().seen.replace(Vec::new());
            let one = match node {
                Node::Names(inner, format) => {
                    let look = if inner.bare { look } else { &**inner };
                    let mut one = self.names(inner, look, true)?;
                    one.runs = self.finish(one.runs, format);
                    one
                }
                node => self.node(node, "")?,
            };
            let seen = std::mem::replace(&mut self.state.borrow_mut().seen, outer);
            if !one.is_empty() {
                // What stands in for the names is not written again.
                let seen = seen.unwrap_or_default();
                for variable in &seen {
                    self.saw(variable);
                }
                let mut state = self.state.borrow_mut();
                for variable in seen {
                    if !state.gone.contains(&variable) {
                        state.gone.push(variable);
                    }
                }
                drop(state);
                out.runs = one.runs;
                out.got = true;
                return Ok(out);
            }
        }
        Ok(out)
    }

    /// Whether the names of a variable go on with "and others".
    fn others(&self, variable: &str) -> bool {
        let same = |v: &str| self.work.others.contains(v);
        same(variable) || (variable == "editortranslator" && same("editor"))
    }

    /// Puts what the style says in place of names that are those of the
    /// entry before.
    fn replace(
        &self,
        lists: &mut Vec<(&str, &[Person])>,
        written: &mut Vec<Vec<Run>>,
        texts: &[Vec<String>],
        people: &[String],
        look: &Names,
        set: &NameSet,
    ) {
        let Some(with) = &self.style.same_author else {
            return;
        };
        let alike = people
            .iter()
            .zip(self.before)
            .take_while(|(a, b)| a == b)
            .count();
        let all = alike == people.len() && alike == self.before.len();
        let count = match self.style.same_rule {
            _ if alike == 0 => 0,
            SameRule::All if all => {
                lists.truncate(1);
                *written = vec![vec![self.run(with.clone())]];
                return;
            }
            SameRule::All => 0,
            SameRule::Each if !all => 0,
            SameRule::Each | SameRule::EachSame => alike,
            SameRule::First => 1,
        };
        let mut left = count;
        for (((variable, people), runs), texts) in lists.iter().zip(written).zip(texts) {
            if left == 0 {
                break;
            }
            let same = vec![true; left.min(texts.len())];
            *runs = self.list(variable, people, look, set, &same, &mut Vec::new());
            left -= same.len();
        }
    }

    /// How many names are shown at least before "et al.", and from how many
    /// names on that is so.
    fn et_al(&self, set: &NameSet) -> Option<(usize, usize)> {
        let later = !self.list && self.place.position != Position::First;
        let (min, first) = if later {
            (
                set.et_al_later_min.or(set.et_al_min),
                set.et_al_later_first.or(set.et_al_first),
            )
        } else {
            (set.et_al_min, set.et_al_first)
        };
        min.zip(first).map(|(min, first)| (min, first.max(1)))
    }

    fn shown_at_first(&self, count: usize, others: bool, set: &NameSet) -> usize {
        let total = count + usize::from(others);
        match self.et_al(set) {
            Some((min, first)) if total >= min => first.min(count),
            _ => count,
        }
    }

    /// How many of `count` names are shown, and whether "et al." follows.
    /// With `others` there are more that nobody wrote down.
    fn shown(&self, count: usize, others: bool, set: &NameSet) -> (usize, bool) {
        let first = self.shown_at_first(count, others, set);
        let shown = if first < count {
            (first + self.place.more_names).min(count)
        } else {
            count
        };
        (shown, others || shown < count)
    }

    /// Writes the names of a variable. Those that `same` says are replaced;
    /// `texts` gets them one by one.
    fn list(
        &self,
        variable: &str,
        people: &[Person],
        look: &Names,
        set: &NameSet,
        same: &[bool],
        texts: &mut Vec<String>,
    ) -> Vec<Run> {
        let others = self.others(variable);
        let (count, more) = self.shown(people.len(), others, set);
        // The given names that tell persons apart, only in citations.
        let level = |i: usize, p: &Person| {
            if self.list || self.sorting {
                return 0;
            }
            let everywhere = (i == 0 || self.style.given_everywhere != Some(true))
                .then(|| self.given.get(&person_key(p)).copied())
                .flatten()
                .unwrap_or(0);
            everywhere.max(self.place.given.get(i).copied().unwrap_or(0))
        };
        let delimiter = set.delimiter.clone().unwrap_or_else(|| ", ".into());
        let inverted = |i: usize| {
            set.form != Some(Form::Short)
                && match set.inverted {
                    _ if self.sorting => true,
                    Some(Inverted::All) => true,
                    Some(Inverted::First) => i == 0,
                    None => false,
                }
        };
        let between = |rule: Option<Precedes>, before: usize, few: usize| match rule
            .unwrap_or(Precedes::Contextual)
        {
            Precedes::Always => true,
            Precedes::Never => false,
            Precedes::AfterInverted => inverted(before - 1),
            Precedes::Contextual => before > few,
        };
        let mut out = Vec::new();
        let last = !more && set.and_sign.is_some() && count > 1;
        for (i, person) in people.iter().take(count).enumerate() {
            if i > 0 {
                if last && i + 1 == count {
                    let and = if set.and_sign == Some(true) {
                        "&".to_owned()
                    } else {
                        self.lang.term("and", Form::Long, false).unwrap_or_default()
                    };
                    if between(set.before_last, i, 1) {
                        out.push(self.run(delimiter.clone()));
                        if !delimiter.ends_with(' ') {
                            out.push(self.run(" "));
                        }
                    } else {
                        out.push(self.run(" "));
                    }
                    out.push(self.run(format!("{and} ")));
                } else {
                    out.push(self.run(delimiter.clone()));
                }
            }
            let runs = self.person(person, look, set, inverted(i), level(i, person));
            let mut runs = self.finish(runs, &look.name_format);
            texts.push(text_of(&runs));
            if let (Some(true), Some(with)) = (same.get(i), &self.style.same_author) {
                runs = vec![self.run(with.clone())];
            }
            out.extend(runs);
        }
        if more {
            texts.push(String::new());
            if set.et_al_last == Some(true)
                && !others
                && count + 1 < people.len()
                && let Some(person) = people.last()
            {
                out.push(self.run(format!("{delimiter}… ")));
                let runs = self.person(person, look, set, inverted(people.len() - 1), 0);
                out.extend(self.finish(runs, &look.name_format));
            } else {
                let (term, format) = match &look.et_al {
                    Some((term, format)) => (term.as_str(), format.clone()),
                    None => ("et-al", Format::default()),
                };
                let word = self.lang.term(term, Form::Long, false).unwrap_or_default();
                out.push(self.run(if between(set.before_et_al, count, 1) {
                    delimiter
                } else {
                    " ".into()
                }));
                out.extend(self.finish(vec![self.run(word)], &format));
            }
        }
        out
    }

    /// Writes one name. With `level` 1 at least the initials are shown, with
    /// 2 the whole given names.
    fn person(
        &self,
        p: &Person,
        look: &Names,
        set: &NameSet,
        inverted: bool,
        level: u8,
    ) -> Vec<Run> {
        let part = |text: String, format: &Format| self.finish(vec![self.run(text)], format);
        if p.given.is_empty() && p.particle.is_empty() && p.dropping.is_empty() {
            let mut out = part(p.family.clone(), &look.family);
            if !p.suffix.is_empty() {
                out.push(Run::new(format!(" {}", p.suffix)));
            }
            return out;
        }
        let short = set.form == Some(Form::Short) && !self.sorting;
        let given = if short && level == 0 {
            String::new()
        } else if let Some(with) = set.initials.as_deref().filter(|_| level < 2) {
            initials(
                &p.given,
                with,
                set.initialize != Some(false),
                self.style.hyphen_initials,
            )
        } else {
            p.given.clone()
        };
        // Names in Chinese, Japanese and Korean characters have one order.
        let eastern =
            |t: &str| !t.is_empty() && t.chars().all(|c| ('\u{2e80}'..='\u{d7ff}').contains(&c));
        if eastern(&p.family) {
            let mut out = part(p.family.clone(), &look.family);
            if eastern(&given) {
                out.extend(part(given, &look.given));
            } else if !given.is_empty() {
                out.push(Run::new(" "));
                out.extend(part(given, &look.given));
            }
            return out;
        }
        let space = |out: &mut Vec<Run>| {
            let glued = out
                .last()
                .is_some_and(|r| r.text.ends_with(['’', '\'', '-']));
            if !out.is_empty() && !glued {
                out.push(Run::new(" "));
            }
        };
        let particle_last = inverted
            && (self.style.particle == Particle::DisplayAndSort
                || (self.sorting && self.style.particle == Particle::SortOnly));
        let mut family = Vec::new();
        if !p.particle.is_empty() && !particle_last {
            let text = if look.family.case == Some(Case::Upper) {
                p.particle.to_uppercase()
            } else {
                p.particle.clone()
            };
            let format = Format {
                prefix: String::new(),
                suffix: String::new(),
                case: None,
                ..look.family.clone()
            };
            family.extend(part(text, &format));
            space(&mut family);
        }
        family.extend(part(p.family.clone(), &look.family));
        let bare_given = given.is_empty();
        let mut given = part(given, &look.given);
        if !p.dropping.is_empty() && !(short && bare_given) {
            let format = Format {
                prefix: String::new(),
                suffix: String::new(),
                ..look.given.clone()
            };
            if !given.is_empty() {
                space(&mut given);
            }
            given.extend(part(p.dropping.clone(), &format));
        }
        let mut out = Vec::new();
        if inverted {
            let between = set.sort_separator.clone().unwrap_or_else(|| ", ".into());
            let between = if self.sorting {
                " ".to_owned()
            } else {
                between
            };
            out.extend(family);
            if !p.particle.is_empty() && particle_last {
                if !given.is_empty() {
                    space(&mut given);
                }
                given.push(Run::new(p.particle.clone()));
            }
            if !given.is_empty() {
                out.push(Run::new(between.clone()));
                out.extend(given);
            }
            if !p.suffix.is_empty() {
                out.push(Run::new(between));
                out.push(Run::new(p.suffix.clone()));
            }
        } else {
            out.extend(given);
            if !out.is_empty() {
                space(&mut out);
            }
            out.extend(family);
            if !p.suffix.is_empty() && !short {
                out.push(Run::new(format!(" {}", p.suffix)));
            }
        }
        out
    }
}

/// The first letters of given names, each followed by `with`. Names that are
/// initials already only get it; others keep their form unless `all`.
pub fn initials(given: &str, with: &str, all: bool, hyphens: bool) -> String {
    let mut out = String::new();
    for word in given.split([' ', '\u{a0}']).filter(|w| !w.is_empty()) {
        for (i, piece) in word.split(['-', '‐']).filter(|p| !p.is_empty()).enumerate() {
            let letters: Vec<char> = piece.chars().collect();
            let first = letters[0];
            // "J.R.R." and "JRR" are three.
            let given_so = piece.contains('.')
                || (letters.len() <= 3
                    && letters.iter().all(|c| c.is_uppercase())
                    && letters.len() > 1)
                || letters.len() == 1;
            if first.is_lowercase() && !given_so {
                // A small word such as "de".
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(piece);
                out.push(' ');
                continue;
            }
            if i > 0 && hyphens {
                let end = out.trim_end().len();
                out.truncate(end);
                out.push('-');
            }
            if given_so {
                for c in piece.split('.').filter(|p| !p.is_empty()) {
                    if c.chars().count() <= 3 && c.chars().all(char::is_uppercase) {
                        for c in c.chars() {
                            out.push(c);
                            out.push_str(with);
                        }
                    } else if all {
                        out.extend(c.chars().next());
                        out.push_str(with);
                    } else {
                        out.push_str(c);
                        out.push_str(with);
                    }
                }
            } else if all {
                out.push(first);
                out.push_str(with);
            } else {
                if !out.is_empty() && !out.ends_with([' ', '-']) {
                    out.push(' ');
                }
                out.push_str(piece);
                out.push(' ');
            }
        }
    }
    let end = out.trim_end().len();
    out.truncate(end);
    out
}

/// The letter after a year as it follows `text`: "1984a", but "n.d.-a".
pub fn suffixed(text: &str, suffix: &str) -> String {
    let dash = if text.ends_with(|c: char| c.is_ascii_digit()) || suffix.is_empty() {
        ""
    } else {
        "-"
    };
    format!("{dash}{suffix}")
}

/// An address with the signs written out that may not stand in one. In a
/// `part` of an address those with a meaning there are written out as well.
fn encoded(text: &str, part: bool) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(text.len());
    for b in text.trim().bytes() {
        let odd =
            !b.is_ascii_graphic() || b"\"<>\\^`{|}".contains(&b) || (part && b"?#%".contains(&b));
        if odd {
            let _ = write!(out, "%{b:02X}");
        } else {
            out.push(char::from(b));
        }
    }
    out
}

/// An address a link may lead to.
fn web(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(encoded(url, false));
    }
    (lower.starts_with("www.")
        || (!lower.contains(':') && lower.contains('.') && lower.contains('/')))
    .then(|| format!("https://{}", encoded(url, false)))
}

/// Splits a text with marks into pieces of one look.
pub fn marked(text: &str) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut now = Run::default();
    let (mut keep, mut italic) = (0usize, 0usize);
    let mut from = 0;
    for (at, c) in text.char_indices().filter(|(_, c)| c.is_control()) {
        if at > from {
            let next = Run {
                text: String::new(),
                ..now.clone()
            };
            now.text.push_str(&text[from..at]);
            out.push(std::mem::replace(&mut now, next));
        }
        from = at + c.len_utf8();
        match c {
            c if c == PROTECT.0 => keep += 1,
            c if c == PROTECT.1 => keep = keep.saturating_sub(1),
            c if c == ITALIC.0 => italic += 1,
            c if c == ITALIC.1 => italic = italic.saturating_sub(1),
            c if c == BOLD.0 => now.look.bold = Some(true),
            c if c == BOLD.1 => now.look.bold = None,
            c if c == RAISED.0 => now.look.raise = Some(1),
            c if c == LOWERED.0 => now.look.raise = Some(-1),
            c if c == RAISED.1 || c == LOWERED.1 => now.look.raise = None,
            c if c == SMALL.0 => now.look.small_caps = Some(true),
            c if c == SMALL.1 => now.look.small_caps = None,
            _ => {}
        }
        now.keep = keep > 0;
        now.look.turned = italic % 2 == 1;
    }
    if from < text.len() {
        now.text.push_str(&text[from..]);
        out.push(now);
    }
    out
}

/// Whether a text is a number, also one such as "2a", "2–4" or "1, 3 & 5".
pub fn is_numeric(text: &str) -> bool {
    let mut any = false;
    for part in text.split([',', '&', '-', '–', '—', '/']) {
        let part = part.trim();
        if part.is_empty()
            || part.len() > 16
            || part.contains(char::is_whitespace)
            || !part.contains(|c: char| c.is_ascii_digit())
                && crate::bib::render::roman(part).is_none()
        {
            return false;
        }
        any = true;
    }
    any
}

/// The value of a Roman number.
pub fn roman(text: &str) -> Option<u32> {
    let value = |c: char| {
        Some(match c.to_ascii_lowercase() {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            'd' => 500,
            'm' => 1000,
            _ => return None,
        })
    };
    let digits: Vec<u32> = text.chars().map(value).collect::<Option<_>>()?;
    (!digits.is_empty()).then(|| {
        let mut sum = 0u32;
        for (i, d) in digits.iter().enumerate() {
            if digits.get(i + 1).is_some_and(|n| n > d) {
                sum = sum.saturating_sub(*d);
            } else {
                sum += d;
            }
        }
        sum
    })
}

/// Whether a text names more than one thing.
fn is_many(text: &str) -> bool {
    let text = text.trim();
    text.char_indices().any(|(i, c)| {
        i > 0
            && i + c.len_utf8() < text.len()
            && (matches!(c, ',' | '&' | '–' | '—' | ';')
                || (c == '-' && {
                    // "A-12" is one page, "12-14" are several.
                    let before = text[..i].chars().next_back();
                    let after = text[i + 1..].chars().next();
                    before.is_some_and(|c| c.is_ascii_digit() || "ivxlc".contains(c))
                        && after.is_some_and(|c| c.is_alphanumeric())
                }))
    }) || text.contains(" ff")
        || text.ends_with("ff.")
        || text.contains(" and ")
        || text.contains(" und ")
}

/// Writes ranges of pages the way a style wants them.
fn pages(text: &str, how: Option<Pages>, dash: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if !c.is_ascii_digit() {
            out.push(c);
            i += 1;
            continue;
        }
        let digits = |mut at: usize| {
            let start = at;
            while chars.get(at).is_some_and(char::is_ascii_digit) {
                at += 1;
            }
            (chars[start..at].iter().collect::<String>(), at)
        };
        let (from, end) = digits(i);
        let mut at = end;
        while chars.get(at) == Some(&' ') {
            at += 1;
        }
        let mut dashes = at;
        while chars
            .get(dashes)
            .is_some_and(|c| matches!(c, '-' | '–' | '—' | '−'))
        {
            dashes += 1;
        }
        let mut next = dashes;
        while chars.get(next) == Some(&' ') {
            next += 1;
        }
        // "2020-05-17" and "1-2-3" are no range.
        let before = i.checked_sub(1).map(|b| chars[b]);
        let (to, after) = digits(next);
        let plain = dashes > at
            && !to.is_empty()
            && !before.is_some_and(|c| c.is_alphanumeric() || c == '-')
            && !chars
                .get(after)
                .is_some_and(|c| c.is_alphanumeric() || *c == '-');
        out.push_str(&from);
        if plain {
            out.push_str(dash);
            out.push_str(&range_end(&from, &to, how));
            i = after;
        } else if dashes > at
            && chars.get(next).is_some_and(|c| c.is_alphanumeric())
            && next == dashes
            && dashes - at == 1
            && chars[at] == '-'
            && !before.is_some_and(char::is_alphanumeric)
            && to.is_empty()
        {
            out.push('-');
            i = next;
        } else {
            i = end;
        }
    }
    out
}

/// The last number of a range.
fn range_end(from: &str, to: &str, how: Option<Pages>) -> String {
    let Some(how) = how else {
        return to.to_owned();
    };
    // The whole number first: "321-8" ends at 328.
    let full = if to.len() < from.len() {
        format!("{}{to}", &from[..from.len() - to.len()])
    } else {
        to.to_owned()
    };
    if full.len() != from.len() {
        return full;
    }
    let same = from
        .bytes()
        .zip(full.bytes())
        .take_while(|(a, b)| a == b)
        .count()
        .min(full.len() - 1);
    let keep = |least: usize| {
        let at = same.min(full.len().saturating_sub(least));
        full[at..].to_owned()
    };
    match how {
        Pages::Expanded => full,
        Pages::Minimal => keep(1),
        Pages::MinimalTwo => keep(2),
        Pages::Chicago15 | Pages::Chicago16 => {
            let Ok(n) = from.parse::<u64>() else {
                return full;
            };
            if n < 100 || n.is_multiple_of(100) {
                full
            } else if (1..10).contains(&(n % 100)) {
                keep(1)
            } else if how == Pages::Chicago15 && from.len() == 4 && full.len() - same >= 3 {
                full
            } else {
                keep(2)
            }
        }
    }
}

/// Words that stay small in English titles.
const SMALL_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "down", "for", "from", "in", "into", "nor", "of",
    "on", "onto", "or", "over", "so", "the", "till", "to", "up", "via", "with", "yet",
];

fn change_case(runs: &mut [Run], case: Case, english: bool) {
    let shouted = !runs.iter().any(|r| r.text.chars().any(char::is_lowercase));
    let capital = |word: &str| -> String {
        let mut chars = word.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().chain(chars).collect(),
            None => String::new(),
        }
    };
    match case {
        Case::Lower | Case::Upper => {
            for run in runs.iter_mut().filter(|r| !r.keep) {
                run.text = if case == Case::Lower {
                    run.text.to_lowercase()
                } else {
                    run.text.to_uppercase()
                };
            }
        }
        Case::First | Case::Sentence => {
            if case == Case::Sentence && shouted {
                for run in runs.iter_mut().filter(|r| !r.keep) {
                    run.text = run.text.to_lowercase();
                }
            }
            let first = runs
                .iter_mut()
                .find(|r| r.text.contains(|c: char| c.is_alphanumeric()));
            if let Some(run) = first
                && !run.keep
                && let Some(at) = run.text.find(|c: char| c.is_alphanumeric())
            {
                let tail = capital(&run.text[at..]);
                run.text.replace_range(at.., &tail);
            }
        }
        Case::All | Case::Title => {
            if case == Case::Title && !english {
                return;
            }
            let count: usize = runs.iter().map(|r| r.text.split_whitespace().count()).sum();
            let (mut seen, mut start) = (0usize, true);
            let mut inside = false;
            for run in runs.iter_mut() {
                let mut out = String::with_capacity(run.text.len());
                for piece in run.text.split_inclusive(char::is_whitespace) {
                    let word = piece.trim_end();
                    if word.is_empty() {
                        out.push_str(piece);
                        inside = false;
                        continue;
                    }
                    seen += usize::from(!inside);
                    let core = word.trim_matches(|c: char| !c.is_alphanumeric());
                    let lower = !core.is_empty() && core.chars().all(|c| !c.is_uppercase());
                    let small = SMALL_WORDS.contains(&core.to_lowercase().as_str());
                    let change = !run.keep
                        && !inside
                        && (lower || (shouted && case == Case::Title))
                        && (case == Case::All || !small || start || seen == count);
                    let mut new = word.to_owned();
                    if shouted && case == Case::Title && !run.keep {
                        new = new.to_lowercase();
                    }
                    if change && let Some(at) = new.find(|c: char| c.is_alphanumeric()) {
                        let tail = capital(&new[at..]);
                        new.replace_range(at.., &tail);
                    }
                    out.push_str(&new);
                    out.push_str(&piece[word.len()..]);
                    start = word.ends_with([':', '?', '!', '.', '—']);
                    // The next piece may go on with this word.
                    inside = piece.len() == word.len();
                }
                run.text = out;
            }
        }
    }
}

/// Puts pieces together: signs that meet at a seam are drawn together, and
/// neighbours of one look become one piece.
pub fn join(runs: Vec<Run>, inside: bool) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for mut run in runs {
        // How much of it is gone already.
        let mut gone = 0;
        while let (Some(c), Some(last)) = (run.text[gone..].chars().next(), out.last_mut()) {
            let Some(p) = last.text.chars().next_back() else {
                break;
            };
            let same_part = last.display.map(|d| d.0) == run.display.map(|d| d.0);
            if !same_part {
                break;
            }
            let drop = match c {
                ' ' => p == ' ' || p == '\u{a0}',
                // After a quotation mark what stands before it counts. One
                // that came with the text may be an apostrophe.
                ',' | '.' if last.closing || matches!(p, '”' | '»' | '“') => {
                    let own = last.closing;
                    let body =
                        last.text[..last.text.len() - p.len_utf8()].trim_end_matches('\u{a0}');
                    let inner = body.chars().next_back();
                    let before = inner.or_else(|| {
                        let n = out.len();
                        n.checked_sub(2)
                            .and_then(|i| out[i].text.chars().next_back())
                    });
                    let ended = before.is_some_and(|b| ".!?".contains(b));
                    if (c == ',' && before == Some(',')) || (c == '.' && ended) {
                        true
                    } else if inside && own && !ended {
                        if let Some(last) = out.last_mut() {
                            let at = last.text.len() - p.len_utf8();
                            last.text.insert(at, c);
                        }
                        true
                    } else {
                        false
                    }
                }
                ',' | '.' | ';' | ':' => match (p, c) {
                    (p, c) if p == c => true,
                    ('!' | '?' | '…', '.') => true,
                    (';' | ':', '.' | ',') => true,
                    (',', '.') => {
                        last.text.pop();
                        last.text.push('.');
                        true
                    }
                    _ => false,
                },
                _ => false,
            };
            if !drop {
                break;
            }
            gone += c.len_utf8();
        }
        run.text.drain(..gone);
        if run.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last)
                if last.look == run.look
                    && last.display == run.display
                    && last.work == run.work =>
            {
                last.text.push_str(&run.text);
                last.closing = run.closing;
            }
            _ => out.push(run),
        }
    }
    out
}

/// The text of pieces without their looks.
pub fn text_of(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}
