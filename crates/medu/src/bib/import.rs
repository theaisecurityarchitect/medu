//! Makes works from BibTeX entries and from JSON.
//!
//! The JSON is that of the programs that manage literature (CSL-JSON), with
//! names and dates also as plain strings, since that is how one writes them.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::bibtex::RawEntry;
use super::latex;
use super::text::{bare, tagged};
use super::{Date, Day, Person, Work};
use crate::decode::{Cx, Decode, Defs, suggest};

/// The kinds of works CSL knows.
pub const KINDS: &[&str] = &[
    "article",
    "article-journal",
    "article-magazine",
    "article-newspaper",
    "bill",
    "book",
    "broadcast",
    "chapter",
    "classic",
    "collection",
    "dataset",
    "document",
    "entry",
    "entry-dictionary",
    "entry-encyclopedia",
    "event",
    "figure",
    "graphic",
    "hearing",
    "interview",
    "legal_case",
    "legislation",
    "manuscript",
    "map",
    "motion_picture",
    "musical_score",
    "pamphlet",
    "paper-conference",
    "patent",
    "performance",
    "periodical",
    "personal_communication",
    "post",
    "post-weblog",
    "regulation",
    "report",
    "review",
    "review-book",
    "software",
    "song",
    "speech",
    "standard",
    "thesis",
    "treaty",
    "webpage",
];

/// The variables that hold text.
pub const TEXTS: &[&str] = &[
    "abstract",
    "annote",
    "archive",
    "archive-place",
    "archive_collection",
    "archive_location",
    "authority",
    "call-number",
    "chapter-number",
    "citation-label",
    "collection-number",
    "collection-title",
    "container-title",
    "container-title-short",
    "dimensions",
    "division",
    "DOI",
    "edition",
    "event",
    "event-place",
    "event-title",
    "genre",
    "ISBN",
    "ISSN",
    "issue",
    "jurisdiction",
    "keyword",
    "language",
    "license",
    "medium",
    "note",
    "number",
    "number-of-pages",
    "number-of-volumes",
    "original-publisher",
    "original-publisher-place",
    "original-title",
    "page",
    "page-first",
    "part-number",
    "part-title",
    "PMCID",
    "PMID",
    "printing-number",
    "publisher",
    "publisher-place",
    "references",
    "reviewed-genre",
    "reviewed-title",
    "scale",
    "section",
    "source",
    "status",
    "supplement-number",
    "title",
    "title-short",
    "URL",
    "version",
    "volume",
    "volume-title",
];

/// The variables that hold names.
pub const NAMES: &[&str] = &[
    "author",
    "chair",
    "collection-editor",
    "compiler",
    "composer",
    "container-author",
    "contributor",
    "curator",
    "director",
    "editor",
    "editorial-director",
    "executive-producer",
    "guest",
    "host",
    "illustrator",
    "interviewer",
    "narrator",
    "organizer",
    "original-author",
    "performer",
    "producer",
    "recipient",
    "reviewed-author",
    "script-writer",
    "series-creator",
    "translator",
];

/// The variables that hold dates.
pub const DATES: &[&str] = &[
    "accessed",
    "available-date",
    "event-date",
    "issued",
    "original-date",
    "submitted",
];

/// Other names of variables, as people and BibTeX write them.
const ALSO: &[(&str, &str)] = &[
    ("address", "publisher-place"),
    ("booktitle", "container-title"),
    ("container", "container-title"),
    ("container-title-short", "container-title-short"),
    ("date", "issued"),
    ("doi", "DOI"),
    ("editors", "editor"),
    ("authors", "author"),
    ("institution", "publisher"),
    ("isbn", "ISBN"),
    ("issn", "ISSN"),
    ("journal", "container-title"),
    ("journalabbreviation", "container-title-short"),
    ("organization", "publisher"),
    ("pages", "page"),
    ("place", "publisher-place"),
    ("pmcid", "PMCID"),
    ("pmid", "PMID"),
    ("school", "publisher"),
    ("series", "collection-title"),
    ("shorttitle", "title-short"),
    ("urldate", "accessed"),
    ("url", "URL"),
    ("year", "issued"),
];

/// The most names one variable may have, and the longest text of one.
const MAX_NAMES: usize = 5000;
const MAX_TEXT: usize = 64 * 1024;

fn find(list: &[&'static str], name: &str) -> Option<&'static str> {
    list.iter().find(|n| **n == name).copied()
}

/// The kind an entry of BibTeX is in CSL, and a genre if that says more.
fn kind_of(kind: &str) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        "article" | "periodical" | "suppperiodical" => ("article-journal", ""),
        "book" | "mvbook" | "booklet" | "manual" | "proceedings" | "mvproceedings"
        | "collection" | "mvcollection" | "reference" | "mvreference" => ("book", ""),
        "inbook" | "bookinbook" | "suppbook" | "incollection" | "suppcollection" => ("chapter", ""),
        "inreference" => ("entry", ""),
        "inproceedings" | "conference" => ("paper-conference", ""),
        "phdthesis" => ("thesis", "phd"),
        "mastersthesis" => ("thesis", "master"),
        "thesis" => ("thesis", ""),
        "techreport" | "report" => ("report", ""),
        "unpublished" => ("manuscript", ""),
        "online" | "electronic" | "www" => ("webpage", ""),
        "dataset" => ("dataset", ""),
        "software" => ("software", ""),
        "patent" => ("patent", ""),
        "standard" => ("standard", ""),
        "misc" => ("document", ""),
        "artwork" | "image" => ("graphic", ""),
        "video" | "movie" => ("motion_picture", ""),
        "audio" | "music" => ("song", ""),
        "legislation" => ("legislation", ""),
        "jurisdiction" => ("legal_case", ""),
        "letter" => ("personal_communication", ""),
        "performance" => ("performance", ""),
        "review" => ("review", ""),
        "xdata" | "set" => return None,
        _ => ("document", ""),
    })
}

/// How the text of a thesis calls itself.
fn thesis(kind: &str, german: bool) -> Option<&'static str> {
    Some(match (kind, german) {
        ("phd" | "phdthesis", false) => "PhD thesis",
        ("phd" | "phdthesis", true) => "Dissertation",
        ("master" | "mathesis" | "mastersthesis", false) => "Master’s thesis",
        ("master" | "mathesis" | "mastersthesis", true) => "Masterarbeit",
        ("bathesis" | "bachelorthesis", false) => "Bachelor’s thesis",
        ("bathesis" | "bachelorthesis", true) => "Bachelorarbeit",
        ("techreport", false) => "Technical report",
        ("techreport", true) => "Technischer Bericht",
        _ => return None,
    })
}

/// Makes works from the entries of a BibTeX file. `german` is about the few
/// words that are added.
pub fn from_bibtex(entries: Vec<RawEntry>, german: bool) -> Vec<Work> {
    // Entries may take what they lack from another one.
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    for (i, e) in entries.iter().enumerate() {
        by_key.entry(e.key.to_lowercase()).or_insert(i);
    }
    entries
        .iter()
        .filter_map(|e| {
            let parent = ["crossref", "xdata"]
                .iter()
                .find_map(|f| e.fields.get(*f))
                .and_then(|k| by_key.get(&k.trim().to_lowercase()))
                .map(|i| &entries[*i])
                .filter(|p| p.key != e.key);
            work(e, parent, german)
        })
        .collect()
}

fn work(e: &RawEntry, parent: Option<&RawEntry>, german: bool) -> Option<Work> {
    let (mut kind, genre) = kind_of(&e.kind)?;
    let inherited = |name: &str| -> Option<&String> {
        let parent = parent?;
        if parent.kind == "xdata" {
            return parent.fields.get(name);
        }
        // What is the title of the parent is that of the book here.
        match name {
            "title" | "subtitle" | "shorttitle" | "author" | "label" | "keywords" | "note"
            | "doi" | "url" | "urldate" => None,
            "booktitle" => parent.fields.get("booktitle").or_else(|| {
                (e.kind != "book")
                    .then(|| parent.fields.get("title"))
                    .flatten()
            }),
            _ => parent.fields.get(name),
        }
    };
    let field = |names: &[&str]| -> Option<&str> {
        names
            .iter()
            .find_map(|n| {
                e.fields
                    .get(*n)
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| inherited(n).filter(|v| !v.trim().is_empty()))
            })
            .map(String::as_str)
    };
    let mut w = Work {
        key: e.key.clone(),
        ..Work::default()
    };
    let mut put = |name: &'static str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            w.texts.entry(name).or_insert(value);
        }
    };
    let titled = |main: &[&str], sub: &str| -> Option<String> {
        let main = latex::marked(field(main)?);
        Some(match field(&[sub]) {
            Some(sub) => format!("{main}: {}", latex::marked(sub)),
            None => main,
        })
    };
    let text = |names: &[&str]| field(names).map(latex::marked);
    let exact = |names: &[&str]| field(names).map(|v| v.trim().to_owned());

    // A magazine and a newspaper are told from a journal by a field.
    let sub = field(&["entrysubtype", "type"]).map(|t| latex::plain(t).to_lowercase());
    match (kind, sub.as_deref()) {
        ("article-journal", Some("magazine")) => kind = "article-magazine",
        ("article-journal", Some("newspaper")) => kind = "article-newspaper",
        ("document", _)
            if field(&["url", "doi"]).is_some() && field(&["howpublished"]).is_none() =>
        {
            kind = if field(&["publisher", "eprint"]).is_some() {
                "document"
            } else {
                "webpage"
            };
        }
        _ => {}
    }
    put("title", titled(&["title"], "subtitle"));
    put("title-short", text(&["shorttitle"]));
    if kind == "article-journal" || kind == "article-magazine" || kind == "article-newspaper" {
        put(
            "container-title",
            titled(&["journaltitle", "journal"], "journalsubtitle"),
        );
        put("container-title-short", text(&["shortjournal"]));
    } else {
        put(
            "container-title",
            titled(
                &["booktitle", "maintitle", "journaltitle", "journal"],
                "booksubtitle",
            ),
        );
    }
    put("collection-title", text(&["series"]));
    let journal = kind.starts_with("article");
    put("volume", text(&["volume"]));
    if journal {
        put("issue", text(&["number", "issue"]));
        put("number", text(&["eid"]));
        put("page", text(&["pages", "eid"]));
    } else if matches!(kind, "book" | "chapter" | "paper-conference") {
        put("collection-number", text(&["number"]));
        put("page", text(&["pages"]));
    } else {
        put("number", text(&["number"]));
        put("page", text(&["pages"]));
    }
    put("chapter-number", text(&["chapter"]));
    put("edition", text(&["edition"]));
    put("number-of-pages", text(&["pagetotal"]));
    put("number-of-volumes", text(&["volumes"]));
    put(
        "publisher",
        text(&[
            "publisher",
            "institution",
            "school",
            "organization",
            "howpublished",
        ]),
    );
    put("publisher-place", text(&["location", "address"]));
    put("event-title", text(&["eventtitle"]));
    put("event", text(&["eventtitle"]));
    put("event-place", text(&["venue"]));
    put("note", text(&["note", "addendum"]));
    put("abstract", text(&["abstract"]));
    put("annote", text(&["annotation", "annote"]));
    put("keyword", text(&["keywords"]));
    put("version", text(&["version"]));
    put(
        "language",
        text(&["langid", "language"]).map(|l| code_of(&l)),
    );
    put("ISBN", text(&["isbn"]));
    put("ISSN", text(&["issn"]));
    put("DOI", exact(&["doi"]).map(|d| doi(&latex_free(&d))));
    put("URL", exact(&["url"]).map(|u| latex_free(&u)));
    put("citation-label", text(&["shorthand", "label"]));
    put("status", text(&["pubstate"]));
    let archive = field(&["eprinttype", "archiveprefix"]).map(latex::plain);
    if let Some(eprint) = exact(&["eprint"]) {
        match archive.as_deref().map(str::to_lowercase).as_deref() {
            Some("arxiv") => {
                put("number", Some(format!("arXiv:{eprint}")));
                put("URL", Some(format!("https://arxiv.org/abs/{eprint}")));
                put("archive", Some("arXiv".into()));
            }
            Some("pubmed") => put("PMID", Some(eprint)),
            _ => put("archive_location", Some(eprint)),
        }
    }
    let said = field(&["type"]).map(latex::marked);
    put(
        "genre",
        said.map(|t| thesis(&t.to_lowercase(), german).map_or(t, str::to_owned))
            .or_else(|| thesis(genre, german).map(str::to_owned)),
    );
    let mut name = |to: &'static str, from: &str| {
        let people = field(&[from]).map(latex::people).unwrap_or_default();
        let people: Vec<Person> = people
            .into_iter()
            .filter(|p| !(p.given.is_empty() && p.family == "others"))
            .take(MAX_NAMES)
            .collect();
        if !people.is_empty() {
            w.names.entry(to).or_insert(people);
        }
    };
    name("author", "author");
    name("editor", "editor");
    name("translator", "translator");
    name("container-author", "bookauthor");
    name("director", "director");
    if kind == "patent" {
        name("author", "holder");
    }
    for (to, from) in [
        ("issued", "date"),
        ("accessed", "urldate"),
        ("event-date", "eventdate"),
        ("original-date", "origdate"),
    ] {
        if let Some(d) = field(&[from]) {
            w.dates.insert(to, date(&latex::plain(d)));
        }
    }
    if let (false, Some(year)) = (w.dates.contains_key("issued"), field(&["year"])) {
        let mut d = date(&latex::plain(year));
        if d.words.is_none() && d.from.month == 0 && d.to.is_none() {
            let month = field(&["month"]).map(latex::plain).unwrap_or_default();
            (d.from.month, d.from.day) = month_of(&month);
            if d.from.day == 0
                && d.from.month != 0
                && let Some(day) = field(&["day"]).and_then(|d| d.trim().parse().ok())
                && day <= 31
            {
                d.from.day = day;
            }
        }
        w.dates.insert("issued", d);
    }
    w.kind = kind;
    Some(w)
}

/// An address or number in which signs were written for TeX.
fn latex_free(value: &str) -> String {
    let value = value.trim();
    let value = value
        .strip_prefix("\\url{")
        .and_then(|v| v.strip_suffix('}'))
        .unwrap_or(value);
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek().is_some_and(|n| "_%&#~{}$".contains(*n)) => {}
            '{' | '}' => {}
            c if c.is_whitespace() || c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A DOI without the address in front of it.
fn doi(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    for start in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi:",
    ] {
        if lower.starts_with(start) {
            return value[start.len()..].trim().to_owned();
        }
    }
    value.to_owned()
}

/// The code of a language that BibTeX names in full.
fn code_of(lang: &str) -> String {
    let lower = bare(lang).to_lowercase();
    match lower.as_str() {
        "english" | "american" | "usenglish" | "british" | "ukenglish" => "en".into(),
        "german" | "ngerman" | "deutsch" | "austrian" | "naustrian" => "de".into(),
        "french" | "francais" => "fr".into(),
        "spanish" => "es".into(),
        "italian" => "it".into(),
        "dutch" => "nl".into(),
        "portuguese" | "brazilian" => "pt".into(),
        "polish" => "pl".into(),
        "swedish" => "sv".into(),
        "danish" => "da".into(),
        _ => lower,
    }
}

/// A month by number or English name, and a day that may stand with it.
fn month_of(text: &str) -> (u8, u8) {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let (mut month, mut day) = (0, 0);
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if let Ok(n) = word.parse::<u8>() {
            if month == 0 && (1..=12).contains(&n) && !text.contains(char::is_alphabetic) {
                month = n;
            } else if (1..=31).contains(&n) && day == 0 {
                day = n;
            }
        } else if month == 0 {
            let lower = word.to_lowercase();
            month = MONTHS
                .iter()
                .position(|m| lower.starts_with(m))
                .map_or(0, |i| i as u8 + 1);
        }
    }
    if month == 0 { (0, 0) } else { (month, day) }
}

/// Reads a date such as "2020", "2020-05", "2020-05-17", "2020/2022" or
/// "1985~". Anything else is kept in words.
pub fn date(text: &str) -> Date {
    let text = text.trim();
    let words = || Date {
        words: Some(text.to_owned()),
        ..Date::default()
    };
    let circa = text.ends_with(['~', '?', '%']);
    let core = text.trim_end_matches(['~', '?', '%']);
    let (from, to) = match core.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (core, None),
    };
    let Some(first) = day(from) else {
        return words();
    };
    let to = match to.map(str::trim) {
        None | Some("" | "..") => None,
        Some(t) => match day(t) {
            Some(d) if d >= first => Some(d),
            _ => return words(),
        },
    };
    Date {
        from: first,
        to: to.filter(|t| *t != first),
        circa,
        words: None,
    }
}

fn day(text: &str) -> Option<Day> {
    let text = text.trim();
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text),
    };
    // A time of day does not matter here.
    let rest = rest.split('T').next()?;
    let mut parts = rest.split('-');
    let number = |p: &str, digits: std::ops::RangeInclusive<usize>| -> Option<u16> {
        (digits.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    let year = number(parts.next()?, 3..=4)?;
    let mut out = Day {
        year: i32::from(year) * sign,
        ..Day::default()
    };
    if let Some(m) = parts.next() {
        out.month = match number(m, 1..=2)? {
            m @ 1..=12 => m as u8,
            // Seasons.
            s @ 21..=24 => s as u8 - 8,
            _ => return None,
        };
        if let Some(d) = parts.next() {
            let d = number(d, 1..=2)?;
            out.day = (out.month <= 12 && (1..=31).contains(&d)).then_some(d as u8)?;
        }
    }
    parts.next().is_none().then_some(out)
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

/// The value as text: a string, a number, or the first of a list, as some
/// services write titles.
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if s.len() <= MAX_TEXT => Some(tagged(s)),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(items) => items.first().filter(|f| f.is_string()).and_then(scalar),
        _ => None,
    }
}

fn read_person(v: &Value, cx: &mut Cx) -> Option<Person> {
    match v {
        Value::String(s) => {
            let s: String = s.chars().filter(|c| !c.is_control()).collect();
            let p = latex::person(&s);
            (p != Person::default()).then_some(p)
        }
        Value::Object(m) => {
            let mut p = Person::default();
            for (key, v) in m {
                let text = || match v {
                    Value::String(s) => Some(bare(s.trim())),
                    _ => None,
                };
                let to = match key.as_str() {
                    "literal" | "name" | "family" => &mut p.family,
                    "given" => &mut p.given,
                    "non-dropping-particle" | "dropping-particle" | "particle" => &mut p.particle,
                    "suffix" => &mut p.suffix,
                    "comma-suffix" | "static-ordering" | "parse-names" | "isInstitution" => {
                        continue;
                    }
                    other => {
                        let shown: String = other.chars().take(40).collect();
                        cx.error(
                            format!("unknown property \"{shown}\" in a name"),
                            Some("write {\"family\": \"Knuth\", \"given\": \"Donald\"}, or {\"literal\": \"…\"} for a group".into()),
                        );
                        continue;
                    }
                };
                match text() {
                    Some(t) if to.is_empty() => *to = t,
                    Some(t) => {
                        to.push(' ');
                        to.push_str(&t);
                    }
                    None => cx.key(key, |cx| cx.expected("a text", v)),
                }
            }
            if p.family.is_empty() && !p.given.is_empty() {
                p.family = std::mem::take(&mut p.given);
            }
            if p.particle.is_empty() && m.contains_key("family") {
                latex::split_particle(&mut p);
            }
            (p != Person::default()).then_some(p)
        }
        _ => {
            cx.expected("a name", v);
            None
        }
    }
}

fn read_names(v: &Value, cx: &mut Cx) -> Vec<Person> {
    match v {
        Value::String(s) => {
            let s: String = s
                .chars()
                .filter(|c| !c.is_control() || c.is_whitespace())
                .collect();
            let mut people = latex::people(&s);
            people.truncate(MAX_NAMES);
            people
        }
        Value::Array(items) if items.len() > MAX_NAMES => {
            cx.error(format!("more than {MAX_NAMES} names"), None);
            Vec::new()
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .filter_map(|(i, v)| cx.index(i, |cx| read_person(v, cx)))
            .collect(),
        Value::Object(_) => read_person(v, cx).into_iter().collect(),
        _ => {
            cx.expected("names", v);
            Vec::new()
        }
    }
}

fn read_date(v: &Value, cx: &mut Cx) -> Option<Date> {
    let whole =
        |v: &Value| -> Option<i64> { v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()) };
    match v {
        Value::String(s) => {
            let s = bare(s);
            (!s.trim().is_empty()).then(|| date(&s))
        }
        Value::Number(n) => match n.as_i64().and_then(|y| i32::try_from(y).ok()) {
            Some(year) if year.abs() <= 9999 => Some(Date {
                from: Day {
                    year,
                    ..Day::default()
                },
                ..Date::default()
            }),
            _ => {
                cx.expected("a date", v);
                None
            }
        },
        Value::Object(m) => {
            let mut out = Date::default();
            let circa = m.get("circa");
            out.circa = circa.is_some_and(|c| {
                !matches!(c, Value::Bool(false) | Value::Null) && c.as_i64() != Some(0)
            });
            if let Some(parts) = m.get("date-parts").or_else(|| m.get("date_parts")) {
                let read = |v: &Value| -> Option<Day> {
                    let v = v.as_array()?;
                    let mut day = Day {
                        year: i32::try_from(whole(v.first()?)?).ok()?,
                        ..Day::default()
                    };
                    if let Some(m) = v.get(1) {
                        day.month = u8::try_from(whole(m)?)
                            .ok()
                            .filter(|m| (1..=12).contains(m))?;
                    }
                    if let Some(d) = v.get(2) {
                        day.day = u8::try_from(whole(d)?)
                            .ok()
                            .filter(|d| (1..=31).contains(d))?;
                    }
                    (day.year.abs() <= 9999 && v.len() <= 3).then_some(day)
                };
                let days: Option<Vec<Day>> = parts
                    .as_array()
                    .filter(|p| (1..=2).contains(&p.len()))
                    .and_then(|p| p.iter().map(read).collect());
                let Some(days) = days else {
                    cx.key("date-parts", |cx| {
                        cx.error(
                            "expected [[year, month, day]], with a second list for the end of a span",
                            None,
                        );
                    });
                    return None;
                };
                out.from = days[0];
                out.to = days.get(1).copied().filter(|t| *t > out.from);
                if out.from.month == 0
                    && let Some(s) = m.get("season").and_then(whole)
                    && (1..=4).contains(&s)
                {
                    out.from.month = s as u8 + 12;
                }
                return Some(out);
            }
            let text = ["raw", "literal", "edtf"]
                .iter()
                .find_map(|k| m.get(*k).and_then(Value::as_str));
            match text {
                Some(t) => Some(date(&bare(t))),
                None => {
                    cx.error(
                        "a date needs \"date-parts\"",
                        Some("or write it as a string such as \"2020-05-17\"".into()),
                    );
                    None
                }
            }
        }
        _ => {
            cx.expected("a date such as \"2020-05-17\"", v);
            None
        }
    }
}

impl Work {
    /// Reads a work from JSON. What is not known is an error if `strict`,
    /// and skipped otherwise: files come from programs that add their own.
    pub fn read(m: &Map<String, Value>, strict: bool, cx: &mut Cx) -> Option<Self> {
        let mut w = Self::default();
        let mut raw_kind = None;
        for (key, v) in m {
            if v.is_null() {
                continue;
            }
            match key.as_str() {
                "id" | "key" | "citation-key" => {
                    let id = match v {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    };
                    match id {
                        // The id of some programs is an address; the key is nicer.
                        Some(id) if key == "citation-key" || w.key.is_empty() => w.key = id,
                        Some(_) => {}
                        None => cx.key(key, |cx| cx.expected("a text", v)),
                    }
                    continue;
                }
                "type" => {
                    raw_kind = v.as_str();
                    if raw_kind.is_none() {
                        cx.key(key, |cx| cx.expected("the kind of a work", v));
                    }
                    continue;
                }
                _ => {}
            }
            let lower = key.to_lowercase().replace('_', "-");
            let also = ALSO.iter().find(|(a, _)| *a == lower).map(|(_, n)| *n);
            let is = |list: &[&'static str]| {
                find(list, key)
                    .or_else(|| find(list, &lower))
                    .or_else(|| also.and_then(|a| find(list, a)))
            };
            if let Some(name) = is(TEXTS) {
                match scalar(v) {
                    Some(t) if t.is_empty() => {}
                    Some(t) => {
                        let t = match name {
                            "DOI" => doi(&bare(&t)),
                            "URL" => bare(&t),
                            _ => t,
                        };
                        w.texts.insert(name, t);
                    }
                    None => cx.key(key, |cx| cx.expected("a text", v)),
                }
            } else if let Some(name) = is(NAMES) {
                let people = cx.key(key, |cx| read_names(v, cx));
                if !people.is_empty() {
                    w.names.insert(name, people);
                }
            } else if let Some(name) = is(DATES) {
                if let Some(d) = cx.key(key, |cx| read_date(v, cx)) {
                    w.dates.insert(name, d);
                }
            } else if strict && !cx.is_full() {
                let shown: String = key.chars().take(64).collect();
                let all: Vec<&str> = [TEXTS, NAMES, DATES].concat();
                let hint = suggest(&shown, &all);
                cx.key(&shown, |cx| {
                    cx.error(format!("unknown property \"{shown}\" in a work"), hint);
                });
            }
        }
        if let (None, Some(page)) = (w.texts.get("page-first"), w.texts.get("page")) {
            let first: String = page.chars().take_while(|c| c.is_alphanumeric()).collect();
            if !first.is_empty() {
                w.texts.insert("page-first", first);
            }
        }
        if w.key.is_empty() {
            cx.error("a work needs an \"id\", by which it is cited", None);
            return None;
        }
        w.kind = match raw_kind {
            // Meant is the article in a journal, as BibTeX calls it.
            Some("article") if w.texts.contains_key("container-title") => "article-journal",
            Some(kind) => {
                match find(KINDS, kind).or_else(|| find(KINDS, &kind.replace('_', "-"))) {
                    Some(kind) => kind,
                    None => match kind_of(kind) {
                        Some((known, genre)) if known != "document" || kind == "misc" => {
                            if let Some(genre) = thesis(genre, false) {
                                w.texts.entry("genre").or_insert_with(|| genre.into());
                            }
                            known
                        }
                        _ if !strict => "document",
                        _ => {
                            let shown: String = kind.chars().take(40).collect();
                            cx.key("type", |cx| {
                                cx.error(
                                    format!("\"{shown}\" is no kind of work"),
                                    suggest(&shown, KINDS),
                                );
                            });
                            return None;
                        }
                    },
                }
            }
            None if w.texts.contains_key("container-title") => "article-journal",
            None if w.texts.contains_key("publisher") => "book",
            None if w.texts.contains_key("URL") => "webpage",
            None => "document",
        };
        Some(w)
    }
}

impl Decode for Work {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Object(m) => Self::read(m, true, cx),
            _ => {
                cx.expected("a work as an object", v);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("Work", |_| {
            let mut props = Map::new();
            props.insert("id".into(), serde_json::json!({
                "type": "string", "description": "The key the work is cited by."
            }));
            props.insert("type".into(), serde_json::json!({
                "enum": KINDS, "description": "The kind of work."
            }));
            for name in TEXTS {
                props.insert((*name).into(), serde_json::json!({ "type": ["string", "number"] }));
            }
            let person = serde_json::json!({ "anyOf": [
                { "type": "string", "description": "Such as \"Donald E. Knuth\" or \"Knuth, Donald E.\"; a group in braces: \"{World Health Organization}\"." },
                { "type": "object", "properties": {
                    "family": { "type": "string" }, "given": { "type": "string" },
                    "non-dropping-particle": { "type": "string", "description": "Such as \"von\"." },
                    "suffix": { "type": "string", "description": "Such as \"Jr.\"." },
                    "literal": { "type": "string", "description": "The name of a group." }
                } }
            ] });
            for name in NAMES {
                props.insert((*name).into(), serde_json::json!({ "anyOf": [
                    person, { "type": "array", "items": person }
                ] }));
            }
            for name in DATES {
                props.insert((*name).into(), serde_json::json!({
                    "description": "Such as 2020, \"2020-05\", \"2020-05-17\" or \"2020-05-17/2020-05-19\"; other text is shown as it is. Or {\"date-parts\": [[2020, 5, 17]]}.",
                    "type": ["string", "number", "object"]
                }));
            }
            serde_json::json!({
                "type": "object",
                "description": "A work that can be cited, in the JSON of programs that manage literature (CSL-JSON).",
                "properties": props,
                "required": ["id"]
            })
        })
    }
}

/// The most works of a document.
pub const MAX_WORKS: usize = 20_000;

/// Reads a file with literature: BibTeX, or a list of works as JSON.
pub fn file(data: &[u8], german: bool) -> Result<Vec<Work>, String> {
    let text = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
        .map_err(|_| "the file is not UTF-8 text".to_owned())?;
    if !text.trim_start().starts_with(['[', '{']) {
        let start = text.trim_start();
        if !start.is_empty() && !start.starts_with('%') && !text.contains('@') {
            return Err("this is neither BibTeX nor a list of works as JSON".into());
        }
        return bibtex(text, german);
    }
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let items = match &value {
        Value::Array(items) => items,
        Value::Object(m) => match ["items", "references", "entries"]
            .iter()
            .find_map(|k| m.get(*k).and_then(Value::as_array))
        {
            Some(items) => items,
            None => return Err("expected a list of works".into()),
        },
        _ => return Err("expected a list of works".into()),
    };
    if items.len() > MAX_WORKS {
        return Err(format!("the file has more than {MAX_WORKS} works"));
    }
    let mut cx = Cx::new(16);
    let mut out = Vec::with_capacity(items.len());
    for (i, v) in items.iter().enumerate() {
        cx.index(i, |cx| match v {
            Value::Object(m) => out.extend(Work::read(m, false, cx)),
            _ => cx.expected("a work as an object", v),
        });
    }
    let problems = cx.finish();
    match problems.first() {
        None => Ok(out),
        Some(p) => Err(p.to_string()),
    }
}

/// Reads literature written as BibTeX.
pub fn bibtex(text: &str, german: bool) -> Result<Vec<Work>, String> {
    Ok(from_bibtex(super::bibtex::parse(text)?, german))
}
