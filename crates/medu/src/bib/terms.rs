//! The words and dates of citations by language, and what a style says
//! instead.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::csl::{DatePart, Digits, Form, Format, Gender, Own, Style};

/// The languages of the table of words, in the order of its columns.
const LANGUAGES: [&str; 10] = ["en", "de", "fr", "es", "it", "nl", "pt", "pl", "sv", "da"];

type Row = [(&'static str, &'static str); 10];

/// The table of words by name and form.
fn table() -> &'static HashMap<(&'static str, Form), Row> {
    static TABLE: OnceLock<HashMap<(&'static str, Form), Row>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out = HashMap::new();
        for line in include_str!("terms.txt").lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut fields = line.split('|').map(str::trim);
            let name = fields.next().unwrap_or("");
            let (name, form) = match name.rsplit_once('.') {
                Some((n, "short")) => (n, Form::Short),
                Some((n, "verb")) => (n, Form::Verb),
                Some((n, "verb-short")) => (n, Form::VerbShort),
                Some((n, "symbol")) => (n, Form::Symbol),
                _ => (name, Form::Long),
            };
            let mut row: Row = [("", ""); 10];
            for (to, field) in row.iter_mut().zip(fields) {
                *to = field.split_once('/').unwrap_or((field, field));
            }
            out.insert((name, form), row);
        }
        out
    })
}

/// A language as citations need it.
#[derive(Debug, Clone)]
pub struct Language<'a> {
    /// The code, such as "de".
    pub lang: String,
    /// The region, such as "CH", if it is known.
    pub region: Option<String>,
    /// The column of the table.
    column: usize,
    /// What the style says instead, the closest first.
    own: Vec<&'a Own>,
    /// Whether the style has endings for numbers of its own.
    own_ordinals: bool,
}

impl<'a> Language<'a> {
    /// The words a style has in a language. Languages Medu does not know are
    /// written with English words.
    pub fn new(style: &'a Style, lang: &str, region: Option<&str>) -> Self {
        let lang = lang.to_ascii_lowercase();
        let column = match lang.as_str() {
            "nb" | "no" | "nn" => 9,
            l => LANGUAGES.iter().position(|x| *x == l).unwrap_or(0),
        };
        let full = region.map(|r| format!("{lang}-{}", r.to_ascii_lowercase()));
        // Without a region the one a language is named after comes first.
        let main = match lang.as_str() {
            "en" => "en-us".to_owned(),
            l => format!("{l}-{l}"),
        };
        let mut own: Vec<&Own> = Vec::new();
        own.extend(style.own.iter().filter(|o| Some(&o.lang) == full.as_ref()));
        own.extend(style.own.iter().filter(|o| o.lang == lang));
        if region.is_none() {
            own.extend(style.own.iter().filter(|o| o.lang == main));
        }
        own.extend(style.own.iter().filter(|o| {
            o.lang.split('-').next() == Some(&lang)
                && o.lang != lang
                && o.lang != main
                && Some(&o.lang) != full.as_ref()
                && region.is_none()
        }));
        own.extend(style.own.iter().filter(|o| o.lang.is_empty()));
        let own_ordinals = own.iter().any(|o| {
            let gendered = o.gendered.keys().map(|(n, _)| n);
            let mut all = o.terms.keys().map(|(n, _)| n).chain(gendered);
            all.any(|n| n.starts_with("ordinal"))
        });
        Self {
            lang,
            region: region.map(str::to_owned),
            column,
            own,
            own_ordinals,
        }
    }

    fn exact(&self, name: &str, form: Form, plural: bool) -> Option<String> {
        let key = (name.to_owned(), form);
        if let Some((one, many)) = self.own.iter().find_map(|o| o.terms.get(&key)) {
            return Some(if plural { many } else { one }.clone());
        }
        if name == "month" {
            return None;
        }
        if form == Form::Long
            && let Some(n) = name.strip_prefix("month-")
        {
            let n: usize = n.parse().ok()?;
            let locale = crate::format::Locale::of(&self.lang, self.region.as_deref());
            return locale.month(n).map(str::to_owned);
        }
        if form == Form::Long {
            let quotes = crate::quotes::Quotes::of(&self.lang, self.region.as_deref(), false);
            match name {
                "open-quote" => return Some(quotes.double_open.into()),
                "close-quote" => return Some(quotes.double_close.into()),
                "open-inner-quote" => return Some(quotes.single_open.into()),
                "close-inner-quote" => return Some(quotes.single_close.into()),
                _ => {}
            }
        }
        let (one, many) = table().get(&(name, form))?[self.column];
        let found = if plural { many } else { one };
        (!found.is_empty()).then(|| found.to_owned())
    }

    /// A word in a form, or in the form that stands in for it.
    pub fn term(&self, name: &str, form: Form, plural: bool) -> Option<String> {
        let forms: &[Form] = match form {
            Form::VerbShort => &[Form::VerbShort, Form::Verb, Form::Long],
            Form::Verb => &[Form::Verb, Form::Long],
            Form::Symbol => &[Form::Symbol, Form::Short, Form::Long],
            Form::Short => &[Form::Short, Form::Long],
            _ => &[Form::Long],
        };
        forms.iter().find_map(|f| self.exact(name, *f, plural))
    }

    /// Whether a comma or a full stop moves inside of quotation marks.
    pub fn punctuation_in_quote(&self) -> bool {
        self.own
            .iter()
            .find_map(|o| o.punctuation_in_quote)
            .unwrap_or(self.lang == "en" && matches!(self.region.as_deref(), None | Some("US")))
    }

    /// The gender of a word that is counted, such as "volume". `None` if the
    /// language has none that matters, or it is not known.
    pub fn gender(&self, word: &str) -> Option<Gender> {
        if let Some(own) = self.own.iter().find_map(|o| o.genders.get(word)) {
            return Some(*own);
        }
        if word.starts_with("month-") {
            return Some(Gender::Masculine);
        }
        let is_feminine = match word {
            "edition" | "version" | "printing-number" | "figure" | "page" | "part"
            | "part-number" | "section" | "note" | "line" | "scene" | "table" => true,
            "volume" | "issue" | "number" | "chapter" | "chapter-number" | "collection-number"
            | "supplement" | "supplement-number" | "book" | "paragraph" | "verse" | "opus"
            | "act" | "article-locator" => false,
            _ => return None,
        };
        match self.lang.as_str() {
            "fr" | "es" | "it" | "pt" => {}
            // "Wydanie" is neither of them.
            "pl" if word != "edition" => {}
            _ => return None,
        }
        let is_feminine = match (self.lang.as_str(), word) {
            ("fr", "table") | ("pl", "figure" | "printing-number" | "note") => false,
            ("pl", "book") => true,
            _ => is_feminine,
        };
        Some(if is_feminine {
            Gender::Feminine
        } else {
            Gender::Masculine
        })
    }

    /// A term for what has this gender. One for another gender does only if
    /// none is known.
    fn gendered<'o>(own: &'o Own, name: &str, gender: Option<Gender>) -> Option<&'o String> {
        Self::gendered_as(own, name, gender).map(|(term, _)| term)
    }

    /// The same with the gender the term was written for.
    fn gendered_as<'o>(
        own: &'o Own,
        name: &str,
        gender: Option<Gender>,
    ) -> Option<(&'o String, Option<Gender>)> {
        let of = |g| {
            let term = own.gendered.get(&(name.to_owned(), g));
            term.map(|t| (t, Some(g)))
        };
        gender
            .and_then(of)
            .or_else(|| {
                own.terms
                    .get(&(name.to_owned(), Form::Long))
                    .map(|t| (&t.0, None))
            })
            .or_else(|| match gender {
                None => of(Gender::Feminine).or_else(|| of(Gender::Masculine)),
                Some(_) => None,
            })
    }

    /// The word for a number up to ten that counts, such as "second".
    pub fn long_ordinal(&self, n: u64, gender: Option<Gender>) -> Option<String> {
        let name = format!("long-ordinal-{n:02}");
        let mut own = self.own.iter();
        if let Some(word) = own.find_map(|o| Self::gendered(o, &name, gender)) {
            return Some(word.clone());
        }
        let words: Option<[&str; 10]> = match (self.lang.as_str(), gender) {
            ("fr", Some(Gender::Masculine)) if n == 1 => return Some("premier".into()),
            ("es", Some(Gender::Masculine)) => Some([
                "primer", "segundo", "tercer", "cuarto", "quinto", "sexto", "séptimo", "octavo",
                "noveno", "décimo",
            ]),
            ("it", Some(Gender::Masculine)) => Some([
                "primo", "secondo", "terzo", "quarto", "quinto", "sesto", "settimo", "ottavo",
                "nono", "decimo",
            ]),
            ("pt", Some(Gender::Masculine)) => Some([
                "primeiro", "segundo", "terceiro", "quarto", "quinto", "sexto", "sétimo", "oitavo",
                "nono", "décimo",
            ]),
            ("pl", Some(Gender::Masculine)) => Some([
                "pierwszy",
                "drugi",
                "trzeci",
                "czwarty",
                "piąty",
                "szósty",
                "siódmy",
                "ósmy",
                "dziewiąty",
                "dziesiąty",
            ]),
            ("pl", Some(Gender::Feminine)) => Some([
                "pierwsza",
                "druga",
                "trzecia",
                "czwarta",
                "piąta",
                "szósta",
                "siódma",
                "ósma",
                "dziewiąta",
                "dziesiąta",
            ]),
            _ => None,
        };
        let at = usize::try_from(n).ok()?.checked_sub(1)?;
        match words {
            Some(words) => words.get(at).map(|w| (*w).to_owned()),
            None => self.term(&name, Form::Long, false),
        }
    }

    /// What a style says the ending of a number is. Where it has one for the
    /// gender and one for all, the first counts; of several that fit, the one
    /// that says most about the number.
    fn own_ordinal(&self, n: u64, gender: Option<Gender>) -> Option<&str> {
        let find = |name: &str, is: Digits, by_default: Digits| -> Option<&str> {
            self.own.iter().find_map(|o| {
                let (found, of) = Self::gendered_as(o, name, gender)?;
                let digits = o.digits.get(&(name.to_owned(), of));
                let digits = digits.copied().unwrap_or(by_default);
                (digits == is).then_some(found.as_str())
            })
        };
        let usual = |of: u64| {
            if of < 10 {
                Digits::Last
            } else {
                Digits::LastTwo
            }
        };
        let name = |of: u64| format!("ordinal-{of:02}");
        (n < 100)
            .then(|| find(&name(n), Digits::All, usual(n)))
            .flatten()
            .or_else(|| find(&name(n % 100), Digits::LastTwo, usual(n % 100)))
            .or_else(|| find(&name(n % 10), Digits::Last, usual(n % 10)))
            .or_else(|| find("ordinal", Digits::All, Digits::All))
    }

    /// The ending of a number that counts, such as "st" of "1st", for a word
    /// of this gender.
    pub fn ordinal(&self, n: u64, gender: Option<Gender>) -> String {
        if self.own_ordinals
            && let Some(ending) = self.own_ordinal(n, gender)
        {
            return ending.to_owned();
        }
        let masculine = gender == Some(Gender::Masculine);
        match self.lang.as_str() {
            "de" | "da" | "nb" | "no" | "nn" | "pl" => ".",
            "fr" if n == 1 && masculine => "ᵉʳ",
            "fr" if n == 1 => "ʳᵉ",
            "fr" | "nl" => "ᵉ",
            "es" | "it" | "pt" if masculine => "º",
            "es" | "it" | "pt" => "ª",
            "sv" if matches!(n % 10, 1 | 2) && !matches!(n % 100, 11 | 12) => ":a",
            "sv" => ":e",
            _ => match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            },
        }
        .into()
    }

    /// The ending of the number of a day, where a language has one.
    pub fn day_ordinal(&self, day: u8, month: u8) -> String {
        let only_first = self
            .own
            .iter()
            .find_map(|o| o.ordinal_days_only_first)
            .unwrap_or(self.lang == "fr");
        if only_first && day > 1 {
            return String::new();
        }
        let gender = self.gender(&format!("month-{month:02}"));
        match self.lang.as_str() {
            "es" | "it" | "pt" | "nl" | "sv" if !self.own_ordinals => String::new(),
            _ => self.ordinal(u64::from(day), gender),
        }
    }

    /// How the language writes a date, with what stands between the parts.
    pub fn date(&self, form: &str) -> (Vec<DatePart>, String) {
        if let Some((parts, delimiter)) = self.own.iter().find_map(|o| o.dates.get(form)) {
            return (parts.clone(), delimiter.clone());
        }
        let part = |part: char, form: &str, prefix: &str, suffix: &str| DatePart {
            part,
            form: form.into(),
            range: None,
            format: Format {
                prefix: prefix.into(),
                suffix: suffix.into(),
                ..Format::default()
            },
        };
        let american = self.lang == "en" && matches!(self.region.as_deref(), None | Some("US"));
        let parts = if form == "numeric" {
            let zeros = "numeric-leading-zeros";
            match self.lang.as_str() {
                "en" if american => vec![
                    part('m', zeros, "", "/"),
                    part('d', zeros, "", "/"),
                    part('y', "", "", ""),
                ],
                "sv" => vec![
                    part('y', "", "", ""),
                    part('m', zeros, "-", ""),
                    part('d', zeros, "-", ""),
                ],
                "de" | "da" | "nb" | "no" | "nn" | "pl" => vec![
                    part('d', "numeric", "", "."),
                    part('m', "numeric", "", "."),
                    part('y', "", "", ""),
                ],
                "nl" => vec![
                    part('d', "numeric", "", "-"),
                    part('m', "numeric", "", "-"),
                    part('y', "", "", ""),
                ],
                _ => vec![
                    part('d', zeros, "", "/"),
                    part('m', zeros, "", "/"),
                    part('y', "", "", ""),
                ],
            }
        } else {
            match self.lang.as_str() {
                "en" if american => vec![
                    part('m', "", "", " "),
                    part('d', "numeric", "", ", "),
                    part('y', "", "", ""),
                ],
                "de" | "da" | "nb" | "no" | "nn" => vec![
                    part('d', "numeric", "", ". "),
                    part('m', "", "", " "),
                    part('y', "", "", ""),
                ],
                "es" | "pt" => vec![
                    part('d', "numeric", "", " de "),
                    part('m', "", "", " de "),
                    part('y', "", "", ""),
                ],
                "fr" => vec![
                    part('d', "ordinal", "", " "),
                    part('m', "", "", " "),
                    part('y', "", "", ""),
                ],
                _ => vec![
                    part('d', "numeric", "", " "),
                    part('m', "", "", " "),
                    part('y', "", "", ""),
                ],
            }
        };
        (parts, String::new())
    }

    /// A month alone with its year; some languages have another case then.
    pub fn month_alone(&self, n: usize) -> Option<&'static str> {
        const POLISH: [&str; 12] = [
            "styczeń",
            "luty",
            "marzec",
            "kwiecień",
            "maj",
            "czerwiec",
            "lipiec",
            "sierpień",
            "wrzesień",
            "październik",
            "listopad",
            "grudzień",
        ];
        (self.lang == "pl")
            .then(|| POLISH.get(n.checked_sub(1)?).copied())
            .flatten()
    }
}
