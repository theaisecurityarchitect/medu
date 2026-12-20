//! Reads styles written in the Citation Style Language (CSL 1.0.2).
//!
//! A style is data from outside: its size, depth and what it may call are
//! bounded, and macros that call themselves are refused.

use std::collections::{HashMap, HashSet};

use roxmltree::{Document, Node as Xml, ParsingOptions};

/// The largest style, in bytes, and its most elements and deepest nesting.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_NODES: u32 = 200_000;
const MAX_DEPTH: usize = 64;
/// The longest text of an attribute or a term: each may be written often.
const MAX_WORD: usize = 4096;
/// The most parts about a language.
const MAX_LOCALES: usize = 200;

/// What a letter case is changed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Case {
    Lower,
    Upper,
    First,
    All,
    Sentence,
    Title,
}

/// Where a part of an entry stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Display {
    Block,
    LeftMargin,
    RightInline,
    Indent,
}

/// How a piece of text looks and what stands around it.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Format {
    pub italic: Option<bool>,
    pub bold: Option<bool>,
    pub small_caps: Option<bool>,
    pub underline: Option<bool>,
    /// Above the line if positive, below it if negative.
    pub raise: Option<i8>,
    pub prefix: String,
    pub suffix: String,
    pub case: Option<Case>,
    pub quotes: bool,
    pub strip_periods: bool,
    pub display: Option<Display>,
}

/// The form of a term, variable or name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(missing_docs)]
pub enum Form {
    #[default]
    Long,
    Short,
    Verb,
    VerbShort,
    Symbol,
    Count,
}

/// How a number is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum NumberForm {
    #[default]
    Numeric,
    Ordinal,
    LongOrdinal,
    Roman,
}

/// When a label stands in the plural.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum Plural {
    #[default]
    Contextual,
    Always,
    Never,
}

/// When a delimiter stands before the last name or "et al.".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Precedes {
    Contextual,
    AfterInverted,
    Always,
    Never,
}

/// Settings for names, each of which may be given at several places.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct NameSet {
    /// "and" as a word, or as "&" if `true`.
    pub and_sign: Option<bool>,
    pub delimiter: Option<String>,
    pub names_delimiter: Option<String>,
    pub before_last: Option<Precedes>,
    pub before_et_al: Option<Precedes>,
    pub et_al_min: Option<usize>,
    pub et_al_first: Option<usize>,
    pub et_al_later_min: Option<usize>,
    pub et_al_later_first: Option<usize>,
    pub et_al_last: Option<bool>,
    pub form: Option<Form>,
    pub initialize: Option<bool>,
    pub initials: Option<String>,
    /// Whether all names begin with the family name, or only the first.
    pub inverted: Option<Inverted>,
    pub sort_separator: Option<String>,
}

/// Which names begin with the family name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Inverted {
    First,
    All,
}

impl NameSet {
    /// These settings, and for what they leave open those of `outer`.
    pub fn over(&self, outer: &Self) -> Self {
        macro_rules! pick {
            ($($f:ident),*) => { Self { $($f: self.$f.clone().or_else(|| outer.$f.clone()),)* } };
        }
        pick!(
            and_sign,
            delimiter,
            names_delimiter,
            before_last,
            before_et_al,
            et_al_min,
            et_al_first,
            et_al_later_min,
            et_al_later_first,
            et_al_last,
            form,
            initialize,
            initials,
            inverted,
            sort_separator
        )
    }
}

/// The names of one or more variables.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Names {
    pub variables: Vec<String>,
    pub set: NameSet,
    pub name_format: Format,
    pub family: Format,
    pub given: Format,
    /// The term for "et al." and its look, if the style says so.
    pub et_al: Option<(String, Format)>,
    pub label: Option<(Form, Plural, Format)>,
    pub label_first: bool,
    pub substitute: Vec<Node>,
    /// Whether the element says anything about its names itself.
    pub bare: bool,
}

/// A part of a date.
#[derive(Debug, Clone, PartialEq)]
pub struct DatePart {
    /// `'y'`, `'m'` or `'d'`.
    pub part: char,
    /// The form, such as "long", "numeric-leading-zeros" or "ordinal".
    pub form: String,
    /// The sign of a span of time.
    pub range: Option<String>,
    /// How it looks.
    pub format: Format,
}

/// Where the text of a text element comes from.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Source {
    Variable(String, Form),
    Macro(usize),
    Term(String, Form, bool),
    Value(String),
}

/// A condition of an `if`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Test {
    Kind(String),
    Variable(String),
    Numeric(String),
    Uncertain(String),
    Locator(String),
    Position(String),
    Disambiguate(bool),
}

/// How the conditions of a branch go together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Match {
    All,
    Any,
    None,
}

/// One branch of a choice.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub struct Branch {
    pub how: Match,
    pub tests: Vec<Test>,
    pub then: Vec<Node>,
}

/// An element that writes something.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Node {
    Text(Source, Format),
    Number(String, NumberForm, Format),
    Label(String, Form, Plural, Format),
    Names(Box<Names>, Format),
    Date {
        variable: String,
        /// "text" or "numeric" if the language decides how it is written.
        localized: Option<String>,
        /// Which parts are shown of a localized date: 1 year, 2 also month, 3 all.
        shown: u8,
        parts: Vec<DatePart>,
        delimiter: String,
        format: Format,
    },
    Group(Vec<Node>, String, Format),
    Choose(Vec<Branch>),
}

/// What works are sorted by.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub struct Key {
    pub by: Source,
    pub descending: bool,
    /// `names-min` and `names-use-first` of the key.
    pub set: NameSet,
}

/// The part of a style for citations or for the list of works.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Part {
    pub sort: Vec<Key>,
    pub layout: Vec<Node>,
    pub format: Format,
    pub delimiter: String,
    pub set: NameSet,
}

/// What neighbouring citations are drawn together by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Collapse {
    Number,
    Year,
    YearSuffix,
    YearSuffixRanged,
}

/// How a style writes ranges of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Pages {
    Chicago15,
    Chicago16,
    Expanded,
    Minimal,
    MinimalTwo,
}

/// A term: its singular and plural.
pub type Term = (String, String);

/// The gender of a word, which numbers that count follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Gender {
    Masculine,
    Feminine,
}

impl Gender {
    fn read(text: Option<&str>) -> Option<Self> {
        match text? {
            "masculine" => Some(Self::Masculine),
            "feminine" => Some(Self::Feminine),
            _ => None,
        }
    }
}

/// Which digits of a number have to be those that an ending is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Digits {
    Last,
    LastTwo,
    All,
}

/// What a style says about a language.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Own {
    /// The language it is about, or nothing for all.
    pub lang: String,
    pub terms: HashMap<(String, Form), Term>,
    /// The genders of words.
    pub genders: HashMap<String, Gender>,
    /// Terms that go with words of one gender.
    pub gendered: HashMap<(String, Gender), String>,
    /// Which digits an ending for words of a gender is for, if the style says
    /// so.
    pub digits: HashMap<(String, Option<Gender>), Digits>,
    /// Dates by "text" or "numeric".
    pub dates: HashMap<String, (Vec<DatePart>, String)>,
    pub punctuation_in_quote: Option<bool>,
    pub ordinal_days_only_first: Option<bool>,
}

/// A style.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(missing_docs)]
pub struct Style {
    pub title: String,
    /// Whether citations stand in footnotes.
    pub notes: bool,
    pub default_lang: Option<String>,
    pub particle: Particle,
    pub hyphen_initials: bool,
    pub pages: Option<Pages>,
    pub own: Vec<Own>,
    pub macros: Vec<Vec<Node>>,
    pub citation: Part,
    pub collapse: Option<Collapse>,
    pub group_delimiter: Option<String>,
    pub after_collapse: Option<String>,
    pub suffix_delimiter: Option<String>,
    pub near_note: u32,
    pub add_names: bool,
    pub add_given: bool,
    /// Whether given names tell persons apart everywhere, not only where
    /// citations would look the same; `Some(true)` for first authors only.
    pub given_everywhere: Option<bool>,
    /// Whether no more than the initials of given names are added.
    pub given_initials: bool,
    pub add_suffix: bool,
    /// Whether the style says itself where the letter after the year stands.
    pub places_suffix: bool,
    pub list: Option<Part>,
    pub hanging: bool,
    pub second_field: bool,
    /// Whether the first field stands beside the text area.
    pub in_margin: bool,
    /// How far entries and lines stand apart, in lines, if the style says so.
    pub entry_spacing: Option<f64>,
    pub line_spacing: Option<f64>,
    pub same_author: Option<String>,
    pub same_rule: SameRule,
}

/// Which names are replaced if they are those of the entry before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum SameRule {
    /// All together, if all are the same.
    #[default]
    All,
    /// Each, if all are the same.
    Each,
    /// Each one from the first that is the same.
    EachSame,
    /// The first one, if it is the same.
    First,
}

/// What becomes of a "von" in names that begin with the family name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum Particle {
    Never,
    SortOnly,
    #[default]
    DisplayAndSort,
}

type Read<T> = Result<T, String>;

struct Reader<'a> {
    names: HashMap<&'a str, usize>,
    /// Which macros each macro calls.
    calls: Vec<Vec<usize>>,
    known: HashSet<(usize, usize)>,
    /// The macro being read.
    at: Option<usize>,
}

fn children<'a, 'i>(x: Xml<'a, 'i>) -> impl Iterator<Item = Xml<'a, 'i>> {
    x.children().filter(Xml::is_element)
}

fn flag(x: Xml, name: &str) -> bool {
    x.attribute(name) == Some("true")
}

fn wrong<T>(x: Xml, what: impl std::fmt::Display) -> Read<T> {
    let what: String = what.to_string().chars().take(200).collect();
    Err(format!("in <{}>: {what}", x.local()))
}

fn text(x: Xml, name: &str) -> String {
    x.attribute(name)
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn format(x: Xml) -> Format {
    Format {
        italic: match x.attribute("font-style") {
            Some("italic" | "oblique") => Some(true),
            Some(_) => Some(false),
            None => None,
        },
        bold: match x.attribute("font-weight") {
            Some("bold") => Some(true),
            Some(_) => Some(false),
            None => None,
        },
        small_caps: x.attribute("font-variant").map(|v| v == "small-caps"),
        underline: x.attribute("text-decoration").map(|v| v == "underline"),
        raise: match x.attribute("vertical-align") {
            Some("sup") => Some(1),
            Some("sub") => Some(-1),
            Some(_) => Some(0),
            None => None,
        },
        prefix: text(x, "prefix"),
        suffix: text(x, "suffix"),
        case: match x.attribute("text-case") {
            Some("lowercase") => Some(Case::Lower),
            Some("uppercase") => Some(Case::Upper),
            Some("capitalize-first") => Some(Case::First),
            Some("capitalize-all") => Some(Case::All),
            Some("sentence") => Some(Case::Sentence),
            Some("title") => Some(Case::Title),
            _ => None,
        },
        quotes: flag(x, "quotes"),
        strip_periods: flag(x, "strip-periods"),
        display: match x.attribute("display") {
            Some("block") => Some(Display::Block),
            Some("left-margin") => Some(Display::LeftMargin),
            Some("right-inline") => Some(Display::RightInline),
            Some("indent") => Some(Display::Indent),
            _ => None,
        },
    }
}

fn form(x: Xml, name: &str) -> Option<Form> {
    Some(match x.attribute(name)? {
        "short" => Form::Short,
        "verb" => Form::Verb,
        "verb-short" => Form::VerbShort,
        "symbol" => Form::Symbol,
        "count" => Form::Count,
        _ => Form::Long,
    })
}

fn plural(x: Xml) -> Plural {
    match x.attribute("plural") {
        Some("always") => Plural::Always,
        Some("never") => Plural::Never,
        _ => Plural::Contextual,
    }
}

fn precedes(x: Xml, name: &str) -> Option<Precedes> {
    Some(match x.attribute(name)? {
        "always" => Precedes::Always,
        "never" => Precedes::Never,
        "after-inverted-name" => Precedes::AfterInverted,
        _ => Precedes::Contextual,
    })
}

/// The settings for names on an element. On `style`, `citation` and
/// `bibliography` some have longer names.
fn name_set(x: Xml) -> NameSet {
    let own = x.has_tag_name_local("name");
    let number = |name: &str| x.attribute(name).and_then(|v| v.parse().ok());
    NameSet {
        and_sign: x.attribute("and").map(|a| a == "symbol"),
        delimiter: if own {
            x.attribute("delimiter").map(str::to_owned)
        } else {
            x.attribute("name-delimiter").map(str::to_owned)
        },
        names_delimiter: if x.has_tag_name_local("names") {
            x.attribute("delimiter").map(str::to_owned)
        } else {
            x.attribute("names-delimiter").map(str::to_owned)
        },
        before_last: precedes(x, "delimiter-precedes-last"),
        before_et_al: precedes(x, "delimiter-precedes-et-al"),
        et_al_min: number("et-al-min"),
        et_al_first: number("et-al-use-first"),
        et_al_later_min: number("et-al-subsequent-min"),
        et_al_later_first: number("et-al-subsequent-use-first"),
        et_al_last: x.attribute("et-al-use-last").map(|v| v == "true"),
        form: if own {
            form(x, "form")
        } else {
            form(x, "name-form")
        },
        initialize: x.attribute("initialize").map(|v| v == "true"),
        initials: x.attribute("initialize-with").map(str::to_owned),
        inverted: match x.attribute("name-as-sort-order") {
            Some("all") => Some(Inverted::All),
            Some("first") => Some(Inverted::First),
            _ => None,
        },
        sort_separator: x.attribute("sort-separator").map(str::to_owned),
    }
}

trait Local {
    fn has_tag_name_local(&self, name: &str) -> bool;
    fn local(&self) -> &str;
}

impl Local for Xml<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.tag_name().name() == name
    }
    fn local(&self) -> &str {
        self.tag_name().name()
    }
}

fn words(x: Xml, name: &str) -> Vec<String> {
    x.attribute(name)
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn date_part(x: Xml) -> Option<DatePart> {
    let part = match x.attribute("name")? {
        "year" => 'y',
        "month" => 'm',
        "day" => 'd',
        _ => return None,
    };
    Some(DatePart {
        part,
        form: text(x, "form"),
        range: x.attribute("range-delimiter").map(str::to_owned),
        format: format(x),
    })
}

impl<'a> Reader<'a> {
    fn call(&mut self, x: Xml, name: &str) -> Read<usize> {
        let Some(&i) = self.names.get(name) else {
            return wrong(x, format_args!("there is no macro \"{name}\""));
        };
        if let Some(at) = self.at
            && self.known.insert((at, i))
        {
            self.calls[at].push(i);
        }
        Ok(i)
    }

    fn nodes(&mut self, x: Xml<'a, '_>, depth: usize) -> Read<Vec<Node>> {
        if depth > MAX_DEPTH {
            return wrong(x, "elements are nested too deep");
        }
        let mut out = Vec::new();
        for c in children(x) {
            out.push(match c.local() {
                "text" => {
                    let form_of = form(c, "form").unwrap_or_default();
                    let source = if let Some(v) = c.attribute("variable") {
                        Source::Variable(v.to_owned(), form_of)
                    } else if let Some(m) = c.attribute("macro") {
                        Source::Macro(self.call(c, m)?)
                    } else if let Some(t) = c.attribute("term") {
                        Source::Term(t.to_owned(), form_of, flag(c, "plural"))
                    } else if c.has_attribute("value") {
                        Source::Value(text(c, "value"))
                    } else {
                        return wrong(c, "a text without a source");
                    };
                    Node::Text(source, format(c))
                }
                "number" => Node::Number(
                    text(c, "variable"),
                    match c.attribute("form") {
                        Some("ordinal") => NumberForm::Ordinal,
                        Some("long-ordinal") => NumberForm::LongOrdinal,
                        Some("roman") => NumberForm::Roman,
                        _ => NumberForm::Numeric,
                    },
                    format(c),
                ),
                "label" => Node::Label(
                    text(c, "variable"),
                    form(c, "form").unwrap_or_default(),
                    plural(c),
                    format(c),
                ),
                "names" => Node::Names(Box::new(self.names(c, depth)?), format(c)),
                "date" => {
                    let parts: Vec<DatePart> = children(c).filter_map(date_part).collect();
                    let shown = match c.attribute("date-parts") {
                        Some("year") => 1,
                        Some("year-month") => 2,
                        _ => 3,
                    };
                    Node::Date {
                        variable: text(c, "variable"),
                        localized: c.attribute("form").map(str::to_owned),
                        shown,
                        parts,
                        delimiter: text(c, "delimiter"),
                        format: format(c),
                    }
                }
                "group" => Node::Group(self.nodes(c, depth + 1)?, text(c, "delimiter"), format(c)),
                "choose" => {
                    let mut branches = Vec::new();
                    for b in children(c) {
                        let mut tests = Vec::new();
                        match b.local() {
                            "if" | "else-if" => {
                                tests.extend(words(b, "type").into_iter().map(Test::Kind));
                                tests.extend(words(b, "variable").into_iter().map(Test::Variable));
                                tests.extend(words(b, "is-numeric").into_iter().map(Test::Numeric));
                                tests.extend(
                                    words(b, "is-uncertain-date")
                                        .into_iter()
                                        .map(Test::Uncertain),
                                );
                                tests.extend(words(b, "locator").into_iter().map(Test::Locator));
                                tests.extend(words(b, "position").into_iter().map(Test::Position));
                                if let Some(d) = b.attribute("disambiguate") {
                                    tests.push(Test::Disambiguate(d == "true"));
                                }
                                if tests.is_empty() {
                                    return wrong(b, "a condition without a test");
                                }
                            }
                            "else" => {}
                            other => return wrong(b, format_args!("unknown element \"{other}\"")),
                        }
                        branches.push(Branch {
                            how: match b.attribute("match") {
                                Some("any") => Match::Any,
                                Some("none") => Match::None,
                                _ => Match::All,
                            },
                            tests,
                            then: self.nodes(b, depth + 1)?,
                        });
                    }
                    Node::Choose(branches)
                }
                "sort" => continue,
                other => return wrong(c, format_args!("unknown element \"{other}\"")),
            });
        }
        Ok(out)
    }

    fn names(&mut self, x: Xml<'a, '_>, depth: usize) -> Read<Names> {
        let mut out = Names {
            variables: words(x, "variable"),
            set: name_set(x),
            bare: true,
            ..Names::default()
        };
        for c in children(x) {
            match c.local() {
                "name" => {
                    out.bare = false;
                    out.set = name_set(c).over(&out.set);
                    out.name_format = format(c);
                    for p in children(c) {
                        match p.attribute("name") {
                            Some("family") => out.family = format(p),
                            Some("given") => out.given = format(p),
                            _ => {}
                        }
                    }
                }
                "et-al" => {
                    out.bare = false;
                    let term = c.attribute("term").unwrap_or("et-al");
                    out.et_al = Some((term.to_owned(), format(c)));
                }
                "label" => {
                    out.label_first = out.bare;
                    out.bare = false;
                    out.label = Some((form(c, "form").unwrap_or_default(), plural(c), format(c)));
                }
                "substitute" => out.substitute = self.nodes(c, depth + 1)?,
                other => return wrong(c, format_args!("unknown element \"{other}\"")),
            }
        }
        Ok(out)
    }

    fn part(&mut self, x: Xml<'a, '_>) -> Read<Part> {
        let mut out = Part {
            set: name_set(x),
            ..Part::default()
        };
        for c in children(x) {
            match c.local() {
                "layout" => {
                    out.layout = self.nodes(c, 0)?;
                    out.format = format(c);
                    out.delimiter = text(c, "delimiter");
                }
                "sort" => {
                    for k in children(c) {
                        let by = if let Some(m) = k.attribute("macro") {
                            Source::Macro(self.call(k, m)?)
                        } else if let Some(v) = k.attribute("variable") {
                            Source::Variable(v.to_owned(), Form::Long)
                        } else {
                            return wrong(k, "a key without a variable or macro");
                        };
                        let number = |name: &str| k.attribute(name).and_then(|v| v.parse().ok());
                        out.sort.push(Key {
                            by,
                            descending: k.attribute("sort") == Some("descending"),
                            set: NameSet {
                                et_al_min: number("names-min"),
                                et_al_first: number("names-use-first"),
                                et_al_last: k.attribute("names-use-last").map(|v| v == "true"),
                                ..NameSet::default()
                            },
                        });
                        if out.sort.len() > 32 {
                            return wrong(k, "too many keys to sort by");
                        }
                    }
                }
                other => return wrong(c, format_args!("unknown element \"{other}\"")),
            }
        }
        Ok(out)
    }

    /// Whether a macro calls itself, over however many others.
    fn check_calls(&self) -> Read<()> {
        // 0 not seen, 1 being looked at, 2 done.
        let mut state = vec![0u8; self.calls.len()];
        for start in 0..self.calls.len() {
            let mut stack = vec![(start, 0usize)];
            while let Some((m, next)) = stack.pop() {
                if next == 0 {
                    if state[m] == 2 {
                        continue;
                    }
                    state[m] = 1;
                }
                match self.calls[m].get(next) {
                    Some(&callee) => {
                        stack.push((m, next + 1));
                        match state[callee] {
                            0 => stack.push((callee, 0)),
                            1 => {
                                let name = self.names.iter().find(|(_, i)| **i == callee);
                                let name = name.map_or("", |(n, _)| n);
                                return Err(format!("the macro \"{name}\" calls itself"));
                            }
                            _ => {}
                        }
                    }
                    None => state[m] = 2,
                }
            }
            if stack.len() > 10_000 {
                return Err("too many macros".into());
            }
        }
        Ok(())
    }
}

fn own(x: Xml) -> Own {
    let mut out = Own {
        lang: x
            .attributes()
            .find(|a| a.name() == "lang")
            .map(|a| a.value().to_lowercase())
            .unwrap_or_default(),
        ..Own::default()
    };
    for c in children(x) {
        match c.local() {
            "style-options" => {
                out.punctuation_in_quote = c.attribute("punctuation-in-quote").map(|v| v == "true");
                out.ordinal_days_only_first = c
                    .attribute("limit-day-ordinals-to-day-1")
                    .map(|v| v == "true");
            }
            "date" => {
                if let Some(form) = c.attribute("form") {
                    let parts = children(c).filter_map(date_part).collect();
                    out.dates
                        .insert(form.to_owned(), (parts, text(c, "delimiter")));
                }
            }
            "terms" => {
                for t in children(c) {
                    let Some(name) = t.attribute("name") else {
                        continue;
                    };
                    let of = |name: &str| {
                        children(t)
                            .find(|c| c.has_tag_name_local(name))
                            .and_then(|c| c.text())
                            .map(clean)
                    };
                    let term = match (of("single"), of("multiple")) {
                        (Some(s), Some(m)) => (s, m),
                        _ => {
                            let text = clean(t.text().unwrap_or(""));
                            (text.clone(), text)
                        }
                    };
                    if let Some(gender) = Gender::read(t.attribute("gender")) {
                        out.genders.insert(name.to_owned(), gender);
                    }
                    let digits = match t.attribute("match") {
                        Some("last-digit") => Some(Digits::Last),
                        Some("last-two-digits") => Some(Digits::LastTwo),
                        Some("whole-number") => Some(Digits::All),
                        _ => None,
                    };
                    if let Some(digits) = digits {
                        let of = Gender::read(t.attribute("gender-form"));
                        out.digits.insert((name.to_owned(), of), digits);
                    }
                    let key = (name.to_owned(), form(t, "form").unwrap_or_default());
                    if t.has_attribute("gender-form") {
                        if let Some(gender) = Gender::read(t.attribute("gender-form")) {
                            out.gendered
                                .insert((name.to_owned(), gender), term.0.clone());
                        }
                    } else {
                        out.terms.insert(key, term);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn clean(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c == '\n' || c == '\t' || c == '\r' {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out.trim_matches('\n').to_owned()
}

fn uses_suffix(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Text(Source::Variable(v, _), _) => v == "year-suffix",
        Node::Group(inner, ..) => uses_suffix(inner),
        Node::Names(names, _) => uses_suffix(&names.substitute),
        Node::Choose(branches) => branches.iter().any(|b| uses_suffix(&b.then)),
        _ => false,
    })
}

fn opened(source: &str) -> Result<Document<'_>, String> {
    if source.len() > MAX_BYTES {
        return Err(format!("the style is larger than {MAX_BYTES} bytes"));
    }
    let options = ParsingOptions {
        nodes_limit: MAX_NODES,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(source, options).map_err(|e| e.to_string())
}

/// The name of the style that another one refers to, if it says nothing by
/// itself, and the language it wants.
pub fn refers_to(source: &str) -> Option<(String, Option<String>)> {
    let doc = opened(source).ok()?;
    let root = doc.root_element();
    if children(root).any(|c| c.has_tag_name_local("citation")) {
        return None;
    }
    let info = children(root).find(|c| c.has_tag_name_local("info"))?;
    let link = children(info).find(|c| c.attribute("rel") == Some("independent-parent"))?;
    let name = link
        .attribute("href")?
        .trim_end_matches('/')
        .rsplit('/')
        .next()?;
    let name = name.strip_suffix(".csl").unwrap_or(name);
    let lang = root.attribute("default-locale").map(str::to_owned);
    Some((name.chars().take(80).collect(), lang))
}

/// Reads a style.
pub fn parse(source: &str) -> Result<Style, String> {
    let doc = opened(source)?;
    let root = doc.root_element();
    if !root.has_tag_name_local("style") {
        return Err("this is not a style in the Citation Style Language".into());
    }
    for x in root.descendants() {
        let long = |t: &str| t.len() > MAX_WORD;
        if x.attributes().any(|a| long(a.value())) {
            return wrong(x, "an attribute is too long");
        }
        if matches!(x.local(), "term" | "single" | "multiple") && x.text().is_some_and(long) {
            return wrong(x, "a term is too long");
        }
    }
    if children(root)
        .filter(|c| c.has_tag_name_local("locale"))
        .count()
        > MAX_LOCALES
    {
        return Err(format!("the style has more than {MAX_LOCALES} locales"));
    }
    let find = |name: &str| children(root).find(|c| c.has_tag_name_local(name));
    let info = find("info");
    let title = info
        .and_then(|i| children(i).find(|c| c.has_tag_name_local("title")))
        .and_then(|t| t.text())
        .map(clean)
        .unwrap_or_default();
    let Some(citation) = find("citation") else {
        return Err(match refers_to(source) {
            Some((name, _)) => format!(
                "this style only says that it is the same as \"{name}\"; hand over \"{name}.csl\" too"
            ),
            None => "the style does not say how works are cited".into(),
        });
    };
    let mut reader = Reader {
        names: HashMap::new(),
        calls: Vec::new(),
        known: HashSet::new(),
        at: None,
    };
    let macros: Vec<Xml> = children(root)
        .filter(|c| c.has_tag_name_local("macro"))
        .collect();
    for (i, m) in macros.iter().enumerate() {
        let Some(name) = m.attribute("name") else {
            return wrong(*m, "a macro without a name");
        };
        if reader.names.insert(name, i).is_some() {
            return wrong(*m, format_args!("the macro \"{name}\" is there twice"));
        }
        reader.calls.push(Vec::new());
    }
    let mut out = Style {
        title,
        notes: root.attribute("class") == Some("note"),
        default_lang: root.attribute("default-locale").map(str::to_owned),
        particle: match root.attribute("demote-non-dropping-particle") {
            Some("never") => Particle::Never,
            Some("sort-only") => Particle::SortOnly,
            _ => Particle::DisplayAndSort,
        },
        hyphen_initials: root.attribute("initialize-with-hyphen") != Some("false"),
        pages: match root.attribute("page-range-format") {
            Some("chicago" | "chicago-15") => Some(Pages::Chicago15),
            Some("chicago-16") => Some(Pages::Chicago16),
            Some("expanded") => Some(Pages::Expanded),
            Some("minimal") => Some(Pages::Minimal),
            Some("minimal-two") => Some(Pages::MinimalTwo),
            _ => None,
        },
        own: children(root)
            .filter(|c| c.has_tag_name_local("locale"))
            .map(own)
            .collect(),
        ..Style::default()
    };
    for (i, m) in macros.iter().enumerate() {
        reader.at = Some(i);
        let nodes = reader.nodes(*m, 0)?;
        out.macros.push(nodes);
    }
    reader.at = None;
    reader.check_calls()?;
    let whole = name_set(root);
    out.citation = reader.part(citation)?;
    out.citation.set = out.citation.set.over(&whole);
    let get = |name: &str| citation.attribute(name).map(str::to_owned);
    out.collapse = match citation.attribute("collapse") {
        Some("citation-number") => Some(Collapse::Number),
        Some("year") => Some(Collapse::Year),
        Some("year-suffix") => Some(Collapse::YearSuffix),
        Some("year-suffix-ranged") => Some(Collapse::YearSuffixRanged),
        _ => None,
    };
    out.group_delimiter = get("cite-group-delimiter");
    out.after_collapse = get("after-collapse-delimiter");
    out.suffix_delimiter = get("year-suffix-delimiter");
    out.near_note = citation
        .attribute("near-note-distance")
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    out.add_names = flag(citation, "disambiguate-add-names");
    out.add_given = flag(citation, "disambiguate-add-givenname");
    out.given_everywhere = match citation.attribute("givenname-disambiguation-rule") {
        Some("all-names" | "all-names-with-initials") => Some(false),
        Some("primary-name" | "primary-name-with-initials") => Some(true),
        _ => None,
    };
    out.given_initials = citation
        .attribute("givenname-disambiguation-rule")
        .is_some_and(|r| r.ends_with("-with-initials"));
    out.add_suffix = flag(citation, "disambiguate-add-year-suffix");
    if let Some(list) = find("bibliography") {
        let mut part = reader.part(list)?;
        part.set = part.set.over(&whole);
        out.places_suffix = uses_suffix(&part.layout);
        out.list = Some(part);
        out.hanging = flag(list, "hanging-indent");
        out.second_field = list.has_attribute("second-field-align");
        out.in_margin = list.attribute("second-field-align") == Some("margin");
        let spacing = |name: &str| {
            let given = list.attribute(name).and_then(|v| v.trim().parse().ok());
            given.filter(|v: &f64| (0.0..=10.0).contains(v))
        };
        out.entry_spacing = spacing("entry-spacing");
        out.line_spacing = spacing("line-spacing");
        out.same_author = list
            .attribute("subsequent-author-substitute")
            .map(str::to_owned);
        out.same_rule = match list.attribute("subsequent-author-substitute-rule") {
            Some("complete-each") => SameRule::Each,
            Some("partial-each") => SameRule::EachSame,
            Some("partial-first") => SameRule::First,
            _ => SameRule::All,
        };
    }
    out.places_suffix |=
        uses_suffix(&out.citation.layout) || out.macros.iter().any(|m| uses_suffix(m));
    Ok(out)
}
