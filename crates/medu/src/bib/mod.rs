//! Literature: works from BibTeX files or JSON, citations and the list of
//! works, written in a style.
//!
//! Styles are written in the Citation Style Language (CSL). Medu brings a few
//! of its own; others are files the caller hands over. The order of work:
//! [`import`] reads works, [`csl`] reads a style, [`render`] writes one work
//! with a style, and [`cite`] looks at all citations of a document together.

pub mod bibtex;
pub mod cite;
pub mod csl;
pub mod import;
pub mod latex;
pub mod render;
pub mod terms;
pub mod text;

use std::collections::{BTreeMap, BTreeSet};

/// The styles that come with Medu.
pub const STYLES: &[(&str, &str)] = &[
    ("numeric", include_str!("styles/numeric.csl")),
    ("author-date", include_str!("styles/author-date.csl")),
    ("alphanumeric", include_str!("styles/alphanumeric.csl")),
    ("notes", include_str!("styles/notes.csl")),
];

/// A name of a person, or of a group in `family` alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Person {
    /// The given names.
    pub given: String,
    /// What stands before the family name and is not sorted by, such as "von".
    pub particle: String,
    /// The same, if it is left out where the family name stands alone, such
    /// as the "van" of "Ludwig van Beethoven".
    pub dropping: String,
    /// The family name.
    pub family: String,
    /// What follows the name, such as "Jr.".
    pub suffix: String,
}

/// A day, month or year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Day {
    /// The year; the one before the year 1 is the year -1.
    pub year: i32,
    /// The month from 1, 13 to 16 for spring to winter, or 0 if not known.
    pub month: u8,
    /// The day from 1, or 0 if not known.
    pub day: u8,
}

/// A date or a span of time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Date {
    /// The day, or the first one.
    pub from: Day,
    /// The last day of a span.
    pub to: Option<Day>,
    /// Whether a span has no beginning, so that `from` is its end.
    pub no_start: bool,
    /// Whether a span has no end.
    pub no_end: bool,
    /// Whether it is only known roughly.
    pub circa: bool,
    /// The date in words, if it is no date that could be read.
    pub words: Option<String>,
}

/// A work that can be cited.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Work {
    /// The key it is cited by.
    pub key: String,
    /// The kind, as CSL calls it.
    pub kind: &'static str,
    /// Texts by the name of their variable in CSL.
    pub texts: BTreeMap<&'static str, String>,
    /// Names by variable.
    pub names: BTreeMap<&'static str, Vec<Person>>,
    /// The variables whose names go on with "and others".
    pub others: BTreeSet<&'static str>,
    /// Dates by variable.
    pub dates: BTreeMap<&'static str, Date>,
}

impl Work {
    /// The text of a variable, if it has one.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.texts.get(name).map(String::as_str)
    }
}
