//! Makes works from BibTeX entries and from JSON.
//!
//! The JSON is that of the programs that manage literature (CSL-JSON), with
//! names and dates also as plain strings, since that is how one writes them.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::bibtex::RawEntry;
use super::latex;
use super::text::{PROTECT, bare, tagged};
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
/// The most entries one takes fields from.
const MAX_PARENTS: usize = 16;
/// The most that is said about one file.
const MAX_NOTES: usize = 20;

fn note(notes: &mut Vec<String>, text: impl FnOnce() -> String) {
    if notes.len() < MAX_NOTES {
        notes.push(text());
    }
}

fn short(text: &str) -> String {
    text.chars().take(60).collect()
}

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
        "patent" => ("patent", "patent"),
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

/// What BibLaTeX names in short as the type of a work, in words.
fn genre_of(kind: &str, german: bool) -> Option<&'static str> {
    Some(match (kind, german) {
        ("phd" | "phdthesis", false) => "PhD thesis",
        ("phd" | "phdthesis", true) => "Dissertation",
        ("master" | "mathesis" | "mastersthesis", false) => "Master’s thesis",
        ("master" | "mathesis" | "mastersthesis", true) => "Masterarbeit",
        ("bathesis" | "bachelorthesis", false) => "Bachelor’s thesis",
        ("bathesis" | "bachelorthesis", true) => "Bachelorarbeit",
        ("candthesis", false) => "Candidate thesis",
        ("candthesis", true) => "Kandidatenarbeit",
        ("techreport", false) => "Technical report",
        ("techreport", true) => "Technischer Bericht",
        ("resreport", false) => "Research report",
        ("resreport", true) => "Forschungsbericht",
        ("software", false) => "Computer software",
        ("software", true) => "Software",
        ("datacd", _) => "CD-ROM",
        ("audiocd", _) => "CD",
        ("patent", false) => "Patent",
        ("patent", true) => "Patent",
        ("patentde", false) => "German patent",
        ("patentde", true) => "Deutsches Patent",
        ("patenteu", false) => "European patent",
        ("patenteu", true) => "Europäisches Patent",
        ("patentfr", false) => "French patent",
        ("patentfr", true) => "Französisches Patent",
        ("patentuk", false) => "British patent",
        ("patentuk", true) => "Britisches Patent",
        ("patentus", false) => "U.S. patent",
        ("patentus", true) => "US-Patent",
        ("patreq", false) => "Patent request",
        ("patreq", true) => "Patentanmeldung",
        ("patreqde", false) => "German patent request",
        ("patreqde", true) => "Deutsche Patentanmeldung",
        ("patreqeu", false) => "European patent request",
        ("patreqeu", true) => "Europäische Patentanmeldung",
        ("patreqfr", false) => "French patent request",
        ("patreqfr", true) => "Französische Patentanmeldung",
        ("patrequk", false) => "British patent request",
        ("patrequk", true) => "Britische Patentanmeldung",
        ("patrequs", false) => "U.S. patent request",
        ("patrequs", true) => "US-Patentanmeldung",
        _ => return None,
    })
}

/// Makes works from the entries of a BibTeX file. `german` is about the few
/// words that are added.
pub fn from_bibtex(entries: Vec<RawEntry>, german: bool, notes: &mut Vec<String>) -> Vec<Work> {
    // Entries may take what they lack from other ones.
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    for (i, e) in entries.iter().enumerate() {
        by_key.entry(e.key.to_lowercase()).or_insert(i);
    }
    (0..entries.len())
        .filter_map(|i| {
            let from = parents(i, &entries, &by_key);
            work(&entries[i], &from, german, notes)
        })
        .collect()
}

/// How an entry is related to another one it takes fields from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// Its fields are the own ones, or those of an entry only for data.
    Own,
    /// It is the book, the proceedings or the like this one is part of.
    Within,
    /// It is what that one is part of.
    Around,
}

/// The entries one takes fields from, the closest first, beginning with
/// itself.
fn parents<'a>(
    start: usize,
    entries: &'a [RawEntry],
    by_key: &BTreeMap<String, usize>,
) -> Vec<(Relation, &'a RawEntry)> {
    let mut out: Vec<(Relation, &RawEntry)> = Vec::new();
    let mut seen = BTreeSet::from([start]);
    let mut level = vec![(Relation::Own, start)];
    while !level.is_empty() && out.len() < MAX_PARENTS {
        let mut next = Vec::new();
        // First everything that is data of this entry, then what it is in.
        let mut data = std::collections::VecDeque::from(level);
        while let Some((relation, i)) = data.pop_front() {
            if out.len() >= MAX_PARENTS {
                break;
            }
            let e = &entries[i];
            out.push((relation, e));
            let mut found = |field: &str| -> Vec<usize> {
                e.fields.get(field).map_or(Vec::new(), |keys| {
                    keys.split(',')
                        .take(MAX_PARENTS)
                        .filter_map(|k| by_key.get(&k.trim().to_lowercase()).copied())
                        .filter(|i| seen.insert(*i))
                        .collect()
                })
            };
            data.extend(found("xdata").into_iter().map(|i| (relation, i)));
            let wider = match relation {
                Relation::Own => Relation::Within,
                _ => Relation::Around,
            };
            next.extend(found("crossref").into_iter().map(|i| (wider, i)));
        }
        level = next;
    }
    out
}

/// A field as an entry has it, or as it follows from those it is part of:
/// the title of a book is the book title of its chapters.
fn inherited<'a>(from: &[(Relation, &'a RawEntry)], name: &str) -> Option<&'a str> {
    let get = |e: &'a RawEntry, name: &str| {
        e.fields
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
    };
    let whole = |kind: &str| matches!(kind, "book" | "collection" | "proceedings" | "reference");
    let book = from.first().is_some_and(|(_, e)| whole(&e.kind));
    from.iter().find_map(|(relation, e)| match relation {
        Relation::Own => get(e, name),
        Relation::Within => match name {
            "booktitle" if !book => get(e, name).or_else(|| get(e, "title")),
            "booksubtitle" if !book => get(e, name).or_else(|| get(e, "subtitle")),
            "maintitle" if book => get(e, name).or_else(|| get(e, "title")),
            "bookauthor" if !book => get(e, name).or_else(|| get(e, "author")),
            _ if PRIVATE.contains(&name) => None,
            _ => get(e, name),
        },
        Relation::Around => match name {
            "maintitle" => get(e, name).or_else(|| get(e, "title")),
            _ if PRIVATE.contains(&name) => None,
            _ => get(e, name),
        },
    })
}

/// The fields that say something about one entry alone.
const PRIVATE: &[&str] = &[
    "abstract",
    "addendum",
    "annotation",
    "annote",
    "author",
    "chapter",
    "doi",
    "eprint",
    "holder",
    "keywords",
    "label",
    "note",
    "pages",
    "shorthand",
    "shorttitle",
    "subtitle",
    "title",
    "url",
    "urldate",
];

/// An edition that is written as a word, as a number.
fn edition(text: String) -> String {
    const WORDS: [&str; 12] = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
        "tenth", "eleventh", "twelfth",
    ];
    let lower = bare(&text).trim().to_lowercase();
    if let Some(i) = WORDS.iter().position(|w| *w == lower) {
        return (i + 1).to_string();
    }
    for ending in ["st", "nd", "rd", "th", "."] {
        if let Some(number) = lower.strip_suffix(ending)
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            return number.to_owned();
        }
    }
    text
}

fn work(
    e: &RawEntry,
    from: &[(Relation, &RawEntry)],
    german: bool,
    notes: &mut Vec<String>,
) -> Option<Work> {
    let (mut kind, genre) = kind_of(&e.kind)?;
    let mut long: Option<&str> = None;
    for (_, e) in from {
        for (name, value) in &e.fields {
            if value.len() > MAX_TEXT {
                long.get_or_insert(name);
            }
        }
    }
    if let Some(name) = long {
        note(notes, || {
            format!(
                "the field \"{}\" of \"{}\" is longer than {} KB and is left out",
                short(name),
                short(&e.key),
                MAX_TEXT / 1024
            )
        });
    }
    let field = |names: &[&str]| -> Option<&str> {
        names
            .iter()
            .find_map(|n| inherited(from, n).filter(|v| v.len() <= MAX_TEXT))
    };
    if e.kind == "inbook" && field(&["booktitle", "maintitle"]).is_none() {
        // In plain BibTeX the title of such an entry is that of the book.
        kind = "book";
    }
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
    put("edition", text(&["edition"]).map(edition));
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
    put("DOI", field(&["doi"]).map(|d| doi(&latex::address_of(d))));
    put("URL", field(&["url"]).map(latex::address_of));
    put("citation-label", text(&["shorthand", "label"]));
    put("status", text(&["pubstate"]));
    let archive = field(&["eprinttype", "archiveprefix"]).map(latex::plain);
    if let Some(eprint) = field(&["eprint"]).map(latex::address_of) {
        match archive.as_deref().map(str::to_lowercase).as_deref() {
            Some("arxiv") => {
                put(
                    "number",
                    Some(format!("{}arXiv{}:{eprint}", PROTECT.0, PROTECT.1)),
                );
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
        said.map(|t| genre_of(&bare(&t).to_lowercase(), german).map_or(t, str::to_owned))
            .or_else(|| genre_of(genre, german).map(str::to_owned)),
    );
    let mut name = |to: &'static str, from: &str| {
        let people = field(&[from]).map(latex::people).unwrap_or_default();
        w.add_names(to, people);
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
    w.first_page();
    Some(w)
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
    const MONTHS: [&[&str]; 12] = [
        &["jan", "jän"],
        &["feb"],
        &["mar", "mär", "mrz"],
        &["apr"],
        &["may", "mai"],
        &["jun"],
        &["jul"],
        &["aug"],
        &["sep"],
        &["oct", "okt"],
        &["nov"],
        &["dec", "dez"],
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
                .position(|m| m.iter().any(|m| lower.starts_with(m)))
                .map_or(0, |i| i as u8 + 1);
        }
    }
    if month == 0 { (0, 0) } else { (month, day) }
}

/// Reads a date such as "2020", "2020-05", "2020-05-17", "2020/2022",
/// "2020/", "../2020", "-44" or "1985~". Anything else is kept in words.
pub fn date(text: &str) -> Date {
    let text = text.trim();
    let words = || Date {
        words: Some(text.to_owned()),
        ..Date::default()
    };
    let circa = text.ends_with(['~', '?', '%']);
    let core = text.trim_end_matches(['~', '?', '%']);
    let (from, to) = match core.split_once('/') {
        Some((a, b)) => (a.trim(), Some(b.trim())),
        None => (core, None),
    };
    let open = |t: &str| t.is_empty() || t == "..";
    if let Some(end) = to.filter(|_| open(from)) {
        return match day(end) {
            Some(end) => Date {
                from: end,
                no_start: true,
                circa,
                ..Date::default()
            },
            None => words(),
        };
    }
    let Some(first) = day(from) else {
        return words();
    };
    let last = match to.filter(|t| !open(t)) {
        None => None,
        Some(t) => match day(t) {
            Some(d) if d >= first => Some(d),
            _ => return words(),
        },
    };
    Date {
        from: first,
        no_end: to.is_some_and(open),
        to: last.filter(|t| *t != first),
        circa,
        ..Date::default()
    }
}

fn day(text: &str) -> Option<Day> {
    let text = text.trim();
    let (before, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    // A time of day does not matter here.
    let rest = rest.split('T').next()?;
    let mut parts = rest.split('-');
    let number = |p: &str, digits: std::ops::RangeInclusive<usize>| -> Option<u16> {
        (digits.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    let digits = parts.next()?;
    let year = i32::from(number(digits, if before { 1..=4 } else { 3..=4 })?);
    let year = match (before, digits.len()) {
        // With four digits years are counted as in ISO 8601, where the year
        // before the first one is the year 0.
        (true, 4) => -year - 1,
        (true, _) => -year,
        (false, _) if year == 0 => -1,
        (false, _) => year,
    };
    if year == 0 {
        return None;
    }
    let mut out = Day {
        year,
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
                    "non-dropping-particle" | "particle" => &mut p.particle,
                    "dropping-particle" => &mut p.dropping,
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
            if p.particle.is_empty() && p.dropping.is_empty() && m.contains_key("family") {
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
            latex::people(&s)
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
            Some(year) if year != 0 && year.abs() <= 9999 => Some(Date {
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
                    (day.year != 0 && day.year.abs() <= 9999 && v.len() <= 3).then_some(day)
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
    /// Adds names, unless some are there. "And others" at their end says that
    /// there are more.
    fn add_names(&mut self, to: &'static str, mut people: Vec<Person>) {
        let count = people.len();
        people.retain(|p| !(p.given.is_empty() && p.family == "others"));
        let more = people.len() < count || people.len() > MAX_NAMES;
        people.truncate(MAX_NAMES);
        if !people.is_empty() && !self.names.contains_key(to) {
            if more {
                self.others.insert(to);
            }
            self.names.insert(to, people);
        }
    }

    /// Finds the first page if only all are known.
    fn first_page(&mut self) {
        if self.texts.contains_key("page-first") {
            return;
        }
        let first: String = match self.texts.get("page") {
            Some(page) => bare(page)
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric())
                .collect(),
            None => return,
        };
        if !first.is_empty() {
            self.texts.insert("page-first", first);
        }
    }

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
                w.add_names(name, people);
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
        w.first_page();
        if w.key.is_empty() {
            cx.error("a work needs a \"key\", by which it is cited", None);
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
                            if let Some(genre) = genre_of(genre, false) {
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
            for name in ["key", "id"] {
                props.insert(name.into(), serde_json::json!({
                    "type": ["string", "number"],
                    "description": "The key the work is cited by: \"key\", or \"id\" as in CSL-JSON."
                }));
            }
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
                "anyOf": [{ "required": ["key"] }, { "required": ["id"] }]
            })
        })
    }
}

/// The most works of a document.
pub const MAX_WORKS: usize = 20_000;

/// Reads a file with literature: BibTeX, or a list of works as JSON.
///
/// What could not be read in a list of works is told in `notes`, and the
/// rest is used: such files are made by other programs.
pub fn file(data: &[u8], german: bool, notes: &mut Vec<String>) -> Result<Vec<Work>, String> {
    let text = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
        .map_err(|_| "the file is not UTF-8 text".to_owned())?;
    if !text.trim_start().starts_with(['[', '{']) {
        let start = text.trim_start();
        if !start.is_empty() && !start.starts_with('%') && !text.contains('@') {
            return Err("this is neither BibTeX nor a list of works as JSON".into());
        }
        return bibtex(text, german, notes);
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
    let mut out = Vec::with_capacity(items.len());
    let mut first = None;
    for (i, v) in items.iter().enumerate() {
        let mut cx = Cx::new(16);
        cx.index(i, |cx| match v {
            Value::Object(m) => out.extend(Work::read(m, false, cx)),
            _ => cx.expected("a work as an object", v),
        });
        for problem in cx.finish() {
            let text = problem.to_string();
            first.get_or_insert_with(|| text.clone());
            note(notes, || format!("{text}; this is left out"));
        }
    }
    match first {
        // Nothing at all could be read: this is some other list.
        Some(problem) if out.is_empty() => Err(problem),
        _ => Ok(out),
    }
}

/// Reads literature written as BibTeX.
pub fn bibtex(text: &str, german: bool, notes: &mut Vec<String>) -> Result<Vec<Work>, String> {
    Ok(from_bibtex(super::bibtex::parse(text)?, german, notes))
}
