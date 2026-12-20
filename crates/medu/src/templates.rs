//! Ready-made documents to start from: complete JSON with data of an invented
//! company. Whoever uses one hands over data of their own, or changes the
//! JSON, which is as open as any other document.

/// A ready-made document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    /// The name it is asked for by.
    pub name: &'static str,
    /// What it is, in one line.
    pub about: &'static str,
    de: &'static str,
    en: &'static str,
}

impl Template {
    /// The document in a language, `"de"` or `"en"`. Only the start counts,
    /// so `"de-AT"` is German. `None` for languages there is none in.
    pub fn json(&self, lang: &str) -> Option<&'static str> {
        match lang.split(['-', '_']).next()? {
            "de" => Some(self.de),
            "en" => Some(self.en),
            _ => None,
        }
    }
}

macro_rules! entry {
    ($name:literal, $about:literal) => {
        Template {
            name: $name,
            about: $about,
            de: include_str!(concat!("../templates/", $name, ".de.json")),
            en: include_str!(concat!("../templates/", $name, ".en.json")),
        }
    };
}

/// All of them.
pub const ALL: &[Template] = &[
    entry!(
        "letter",
        "A business letter with its address in the window of the envelope"
    ),
    entry!("invoice", "An invoice that calculates its sums"),
    entry!(
        "e-invoice",
        "An electronic invoice (ZUGFeRD, Factur-X, XRechnung) that people can read as well"
    ),
    entry!(
        "offer",
        "An offer with its conditions and a place to sign the order"
    ),
    entry!(
        "contract",
        "A contract of numbered sections with the parties and their signatures"
    ),
    entry!(
        "minutes",
        "The minutes of a meeting: who was there, what was decided, who does what until when"
    ),
    entry!("cv", "A CV with a column for contact, skills and languages"),
    entry!(
        "report",
        "A report with a cover, contents, key figures, charts and tables"
    ),
    entry!("slides", "Slides for a talk, 16 by 9"),
];

/// The one with this name.
pub fn get(name: &str) -> Option<&'static Template> {
    ALL.iter().find(|t| t.name == name)
}
