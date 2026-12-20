//! All citations of a document together: numbers, letters after years, what
//! tells works apart, and what neighbouring citations have in common.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::csl::{Collapse, Display, Form, Key, NameSet, Names, Node, Source, Style};
use super::render::{
    Cx, Fuel, Out, Place, Position, Run, initials, join, person_key, suffixed, text_of,
};
use super::terms::Language;
use super::text::bare;
use super::{Person, Work, latex};

/// What a citation shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    /// What the style says.
    #[default]
    Normal,
    /// For use in a sentence: "Knuth (1984)".
    Prose,
    /// Only the names.
    Author,
    /// Only the year.
    Year,
    /// The entry of the list.
    Full,
    /// Nothing; the work only comes into the list.
    Nothing,
}

/// One work in a citation.
#[derive(Debug, Clone, Default)]
pub struct Item {
    /// Which of the works.
    pub work: usize,
    /// The kind of place in the work and where, such as "page" and "12".
    pub locator: Option<(String, String)>,
    /// Text before it.
    pub prefix: String,
    /// Text after it.
    pub suffix: String,
}

/// One citation: some works cited at one place.
#[derive(Debug, Clone, Default)]
pub struct Citation {
    /// The works.
    pub items: Vec<Item>,
    /// The number of the footnote it stands in.
    pub note: Option<usize>,
    /// What is shown.
    pub show: Show,
}

/// An entry of the list of works.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// Which of the works.
    pub work: usize,
    /// What stands in a column of its own in front, such as the number.
    pub first: Vec<Run>,
    /// The entry.
    pub runs: Vec<Run>,
}

/// Everything that was written.
#[derive(Debug, Clone, Default)]
pub struct Written {
    /// The citations, in the order they were given.
    pub citations: Vec<Vec<Run>>,
    /// The list, in its order.
    pub entries: Vec<Entry>,
}

type Done<T> = Result<T, String>;

/// Writes the citations and the list. With `all` the list has all works,
/// and otherwise those that are cited. It stops with an error at `until`.
pub fn write(
    style: &Style,
    lang: &Language,
    works: &[Work],
    citations: &[Citation],
    all: bool,
    until: Option<Instant>,
) -> Done<Written> {
    let mut used: Vec<usize> = Vec::new();
    let mut seen = HashSet::new();
    for item in citations.iter().flat_map(|c| &c.items) {
        if item.work < works.len() && seen.insert(item.work) {
            used.push(item.work);
        }
    }
    if all {
        used.extend((0..works.len()).filter(|i| !seen.contains(i)));
    }
    let mut w = Writer {
        style,
        lang,
        works,
        places: HashMap::new(),
        given: HashMap::new(),
        fuel: Fuel::new(until),
    };
    for (i, &work) in used.iter().enumerate() {
        let place = Place {
            number: i + 1,
            label: label(&works[work]),
            ..Place::default()
        };
        w.places.insert(work, place);
    }
    if let Some(list) = &style.list
        && !list.sort.is_empty()
    {
        let mut keyed = Vec::with_capacity(used.len());
        for &work in &used {
            keyed.push((w.keys(&list.sort, &list.set, work, &w.places[&work])?, work));
        }
        sort(&mut keyed, &list.sort);
        used = keyed.into_iter().map(|(_, w)| w).collect();
        for (i, work) in used.iter().enumerate() {
            if let Some(place) = w.places.get_mut(work) {
                place.number = i + 1;
            }
        }
    }
    w.tell_apart(&used)?;
    let citations = w.citations(citations)?;
    let entries = w.entries(&used)?;
    Ok(Written { citations, entries })
}

/// Who made a work: the first of these that is known.
const MAKERS: [&str; 4] = ["author", "editor", "translator", "director"];

fn makers(work: &Work) -> &[Person] {
    MAKERS
        .iter()
        .find_map(|v| work.names.get(v))
        .map_or(&[], Vec::as_slice)
}

/// A short name such as "Knu84".
fn label(work: &Work) -> String {
    let variable = MAKERS.iter().find(|v| work.names.contains_key(*v));
    let people = variable.and_then(|v| work.names.get(v));
    let others = variable.is_some_and(|v| work.others.contains(v));
    let first = |text: &str, n: usize| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .take(n)
            .collect()
    };
    let mut out = match people.map(Vec::as_slice) {
        Some([one]) if !others => first(&one.family, 3),
        Some(some) if some.len() <= 3 && !others => {
            some.iter().map(|p| first(&p.family, 1)).collect()
        }
        Some([one, ..]) => format!("{}+", first(&one.family, 3)),
        _ => first(&bare(work.text("title").unwrap_or(&work.key)), 3),
    };
    if let Some(date) = work.dates.get("issued").filter(|d| d.words.is_none()) {
        out.push_str(&format!("{:02}", date.from.year.rem_euclid(100)));
    }
    out
}

/// "a" to "z", "aa" and so on.
fn letters(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
        if n == 0 {
            break;
        }
        n -= 1;
    }
    out.iter().rev().collect()
}

/// The number of a letter that [`letters`] made.
fn letter_number(letters: &str) -> usize {
    letters
        .bytes()
        .fold(0usize, |n, b| {
            n.saturating_mul(26)
                .saturating_add(usize::from(b.saturating_sub(b'a')) + 1)
        })
        .saturating_sub(1)
}

/// What a text is sorted by: letters without accents and case, numbers by
/// their value, nothing else.
fn collated(text: &str, lang: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut digits = String::new();
    for c in bare(text).to_lowercase().chars().chain([' ']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>10}"));
            digits.clear();
        }
        // Letters that come after z in some languages.
        let last = match (lang, c) {
            ("sv", 'å') | ("da" | "nb" | "no" | "nn", 'æ') => Some('\u{f0001}'),
            ("sv", 'ä') | ("da" | "nb" | "no" | "nn", 'ø') => Some('\u{f0002}'),
            ("sv", 'ö') | ("da" | "nb" | "no" | "nn", 'å') => Some('\u{f0003}'),
            _ => None,
        };
        if let Some(last) = last {
            out.push(last);
            continue;
        }
        match c {
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ø' => out.push('o'),
            'ł' => out.push('l'),
            'đ' | 'ð' => out.push('d'),
            'þ' => out.push_str("th"),
            'ı' => out.push('i'),
            c if ('\u{300}'..='\u{36f}').contains(&c) => {}
            c if c.is_alphanumeric() => out.push(latex::base(c).unwrap_or(c)),
            c if c.is_whitespace() && !out.is_empty() && !out.ends_with(' ') => out.push(' '),
            _ => {}
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Puts works in order by their keys; what is missing comes last.
fn sort<T>(keyed: &mut [(Vec<String>, T)], keys: &[Key]) {
    keyed.sort_by(|(a, _), (b, _)| {
        for ((a, b), key) in a.iter().zip(b).zip(keys) {
            let order = match (a.is_empty(), b.is_empty()) {
                (true, true) => continue,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                _ if key.descending => b.cmp(a),
                _ => a.cmp(b),
            };
            if order.is_ne() {
                return order;
            }
        }
        std::cmp::Ordering::Equal
    });
}

struct Writer<'a> {
    style: &'a Style,
    lang: &'a Language<'a>,
    works: &'a [Work],
    places: HashMap<usize, Place>,
    /// Persons whose given names tell them from others everywhere, and how
    /// much of them is shown.
    given: HashMap<String, u8>,
    fuel: Fuel,
}

/// What one work in a citation became.
struct One {
    runs: Vec<Run>,
    /// The names that were written first, or what stood in for them.
    author: Option<Vec<Run>>,
    /// How many names there were, and how many the style shows at first.
    names: usize,
    shown: usize,
}

impl Writer<'_> {
    fn cx<'b>(&'b self, work: usize, place: &'b Place, set: &'b NameSet) -> Cx<'b> {
        Cx::new(
            self.style,
            self.lang,
            &self.works[work],
            place,
            set,
            &self.given,
            &self.fuel,
        )
    }

    fn inside(&self) -> bool {
        self.lang.punctuation_in_quote()
    }

    /// What a work is sorted by.
    fn keys(&self, keys: &[Key], set: &NameSet, work: usize, place: &Place) -> Done<Vec<String>> {
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let set = key.set.over(set);
            let mut cx = self.cx(work, place, &set);
            cx.sorting = true;
            cx.list = true;
            let w = &self.works[work];
            let node = match &key.by {
                Source::Variable(v, _) if w.names.contains_key(v.as_str()) => {
                    let names = Names {
                        variables: vec![v.clone()],
                        bare: true,
                        ..Names::default()
                    };
                    Node::Names(Box::new(names), Default::default())
                }
                Source::Variable(v, _) if w.dates.contains_key(v.as_str()) => Node::Date {
                    variable: v.clone(),
                    localized: Some("numeric".into()),
                    shown: 3,
                    parts: Vec::new(),
                    delimiter: String::new(),
                    format: Default::default(),
                },
                source => Node::Text(source.clone(), Default::default()),
            };
            let text = text_of(&cx.nodes(&[node], "")?.runs);
            out.push(collated(&text, &self.lang.lang));
        }
        Ok(out)
    }

    /// One work as the style cites it, without what surrounds the citation.
    /// With `no_author` the names are left out, since they stand elsewhere.
    fn cite(&self, work: usize, place: &Place, no_author: bool) -> Done<One> {
        let mut cx = self.cx(work, place, &self.style.citation.set);
        cx.no_author = no_author;
        let Out { runs, .. } = cx.nodes(&self.style.citation.layout, "")?;
        let mut runs = join(runs, self.inside());
        if no_author {
            trim_start(&mut runs);
        }
        self.fuel.charge(4 * runs.len());
        Ok(One {
            runs,
            author: cx.author(),
            names: cx.people().len(),
            shown: cx.shown_names(),
        })
    }

    // -- Telling works apart -----------------------------------------------

    /// The works whose citations look the same, by what they look like.
    fn alike(&self, works: &[usize]) -> Done<Vec<Vec<usize>>> {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut by_text: HashMap<String, usize> = HashMap::new();
        for &work in works {
            let text = text_of(&self.cite(work, &self.places[&work], false)?.runs);
            if text.trim().is_empty() {
                continue;
            }
            let at = *by_text.entry(text).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[at].push(work);
        }
        groups.retain(|g| g.len() > 1);
        Ok(groups)
    }

    fn tell_apart(&mut self, used: &[usize]) -> Done<()> {
        let style = self.style;
        if let Some(first_only) = style.given_everywhere.filter(|_| style.add_given) {
            // Persons with the same family name have their given names shown.
            let mut by_family: HashMap<&str, HashMap<String, &Person>> = HashMap::new();
            let works = self.works;
            for work in used {
                for people in works[*work].names.values() {
                    let count = if first_only { 1 } else { people.len() };
                    self.fuel.burn(count)?;
                    for p in people.iter().take(count).filter(|p| !p.given.is_empty()) {
                        by_family
                            .entry(&p.family)
                            .or_default()
                            .insert(person_key(p), p);
                    }
                }
            }
            for same in by_family.into_values().filter(|s| s.len() > 1) {
                let short = |p: &Person| initials(&p.given, ". ", true, style.hyphen_initials);
                let mut count: HashMap<String, usize> = HashMap::new();
                for p in same.values() {
                    *count.entry(short(p)).or_default() += 1;
                }
                for (key, p) in same {
                    let enough = style.given_initials || count.get(&short(p)) == Some(&1);
                    self.given.insert(key, if enough { 1 } else { 2 });
                }
            }
        }
        if !(style.add_names || style.add_given || style.add_suffix || uses_disambiguate(style)) {
            return Ok(());
        }
        for group in self.alike(used)? {
            let mut open = vec![group];
            if style.add_names {
                let mut next = Vec::new();
                for group in open {
                    next.extend(self.with_names(group)?);
                }
                open = next;
            }
            if style.add_given && style.given_everywhere.is_none() {
                let mut next = Vec::new();
                for group in open {
                    next.extend(self.with_given(group)?);
                }
                open = next;
            }
            if uses_disambiguate(style) {
                let mut next = Vec::new();
                for group in open {
                    self.each(&group, |p| p.told_apart = true);
                    let left = self.alike(&group)?;
                    if left.len() == 1 && left[0].len() == group.len() {
                        self.each(&group, |p| p.told_apart = false);
                    }
                    next.extend(left);
                }
                open = next;
            }
            if style.add_suffix {
                for group in open {
                    // The letters follow the order of the list.
                    let mut group = group;
                    group.sort_by_key(|w| self.places[w].number);
                    for (i, work) in group.iter().enumerate() {
                        if let Some(p) = self.places.get_mut(work) {
                            p.suffix = letters(i);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn each(&mut self, works: &[usize], f: impl Fn(&mut Place)) {
        for work in works {
            if let Some(p) = self.places.get_mut(work) {
                f(p);
            }
        }
    }

    /// How many of the first names are the same in all works of a group, and
    /// whether that is all of them.
    fn in_common(&self, group: &[usize]) -> (usize, bool) {
        let mut works = group.iter().map(|w| &self.works[*w]);
        let Some(first) = works.next().map(makers) else {
            return (0, true);
        };
        let whole = !self.given.is_empty();
        let (mut count, mut all) = (first.len(), true);
        for work in works {
            let people = makers(work);
            let same = first[..count]
                .iter()
                .zip(people)
                .take_while(|(a, b)| {
                    if whole {
                        a == b
                    } else {
                        (&a.family, &a.particle) == (&b.family, &b.particle)
                    }
                })
                .count();
            self.fuel.charge(same);
            all &= people == first;
            count = same;
        }
        (count, all)
    }

    /// Shows more names in a group until they differ, and returns what
    /// still looks the same.
    fn with_names(&mut self, group: Vec<usize>) -> Done<Vec<Vec<usize>>> {
        let mut done = Vec::new();
        let mut open = vec![(group, 0usize)];
        while let Some((group, shown)) = open.pop() {
            let mut split = None;
            let most = group
                .iter()
                .map(|w| makers(&self.works[*w]).len())
                .max()
                .unwrap_or(0);
            let (common, all) = self.in_common(&group);
            if !all {
                // Names that are the same tell nothing apart.
                let at_first = match group.first() {
                    Some(w) => self.cite(*w, &self.places[w], false)?.shown,
                    None => 0,
                };
                let start = (shown + 1).max(common.saturating_sub(at_first));
                for more in start..most {
                    self.each(&group, |p| p.more_names = more);
                    let left = self.alike(&group)?;
                    if left.len() != 1 || left[0].len() != group.len() {
                        split = Some((left, more));
                        break;
                    }
                }
            }
            match split {
                Some((left, more)) => open.extend(left.into_iter().map(|g| (g, more))),
                None => {
                    self.each(&group, |p| p.more_names = shown);
                    done.push(group);
                }
            }
        }
        Ok(done)
    }

    /// Shows given names in a group until the citations differ: one name
    /// after the other, first with initials and then in full.
    fn with_given(&mut self, group: Vec<usize>) -> Done<Vec<Vec<usize>>> {
        let mut done = Vec::new();
        let mut open = vec![(group, 0usize)];
        while let Some((group, from)) = open.pop() {
            let mut names = 0;
            for w in &group {
                names = names.max(self.cite(*w, &self.places[w], false)?.names);
            }
            let mut split = None;
            'search: for at in from..names {
                let person = |w: &usize| makers(&self.works[*w]).get(at);
                let first = group.first().and_then(person);
                if first.is_some() && group.iter().all(|w| person(w) == first) {
                    continue;
                }
                for level in [1, 2, 0] {
                    self.each(&group, |p| {
                        p.given.resize(p.given.len().max(at + 1), 0);
                        p.given[at] = level;
                    });
                    if level == 0 {
                        break;
                    }
                    let left = self.alike(&group)?;
                    if left.len() != 1 || left[0].len() != group.len() {
                        split = Some((left, at + 1));
                        break 'search;
                    }
                }
            }
            match split {
                Some((left, next)) => open.extend(left.into_iter().map(|g| (g, next))),
                None => done.push(group),
            }
        }
        Ok(done)
    }

    // -- Citations ---------------------------------------------------------

    fn citations(&self, list: &[Citation]) -> Done<Vec<Vec<Run>>> {
        let mut out = Vec::with_capacity(list.len());
        // Where each work was cited last, and in which note first.
        let mut last: HashMap<usize, Option<usize>> = HashMap::new();
        let mut first: HashMap<usize, usize> = HashMap::new();
        let mut before: Option<&Item> = None;
        for c in list {
            let alone = c.items.len() == 1;
            let seen = c.show != Show::Nothing && (!self.style.notes || c.note.is_some());
            let mut items: Vec<(&Item, Place)> = Vec::with_capacity(c.items.len());
            for item in &c.items {
                let Some(place) = self.places.get(&item.work) else {
                    continue;
                };
                let mut place = place.clone();
                place.locator.clone_from(&item.locator);
                if let Some(note) = last.get(&item.work) {
                    place.position = match before {
                        Some(b) if b.work == item.work => match (&b.locator, &item.locator) {
                            (a, b) if a == b => Position::Again,
                            (_, Some(_)) => Position::AgainElsewhere,
                            (Some(_), None) | (None, None) => Position::Later,
                        },
                        _ => Position::Later,
                    };
                    place.near = match (note, c.note) {
                        (Some(a), Some(b)) => b.saturating_sub(*a) <= self.style.near_note as usize,
                        _ => false,
                    };
                }
                place.first_note = first.get(&item.work).copied();
                if let Some(note) = c.note {
                    first.entry(item.work).or_insert(note);
                }
                items.push((item, place));
                // A name in the text is not a note that "ibid." could mean.
                if seen {
                    last.insert(item.work, c.note);
                    before = Some(item);
                }
            }
            if !alone && seen {
                // "Ibid." after several works would not say which.
                before = None;
            }
            out.push(self.citation(c.show, items)?);
        }
        Ok(out)
    }

    fn citation(&self, show: Show, mut items: Vec<(&Item, Place)>) -> Done<Vec<Run>> {
        let part = &self.style.citation;
        if show == Show::Normal && !part.sort.is_empty() {
            let mut keyed = Vec::with_capacity(items.len());
            for (item, place) in items {
                let keys = self.keys(&part.sort, &part.set, item.work, &place)?;
                keyed.push((keys, (item, place)));
            }
            sort(&mut keyed, &part.sort);
            items = keyed.into_iter().map(|(_, i)| i).collect();
        }
        match show {
            Show::Nothing => Ok(Vec::new()),
            Show::Normal => self.normal(&items, false),
            _ => {
                let mut out = Vec::new();
                let count = items.len();
                for (i, one) in items.iter().enumerate() {
                    if i > 0 {
                        let and = self.lang.term("and", Form::Long, false);
                        out.push(plain(match and {
                            Some(and) if i + 1 == count => format!(" {and} "),
                            _ => ", ".into(),
                        }));
                    }
                    let (item, place) = one;
                    let mut runs = match show {
                        Show::Author => self.author(item.work, place)?,
                        Show::Year => self.year(item.work, place)?,
                        Show::Full => self.entry(item.work, place, None)?.runs,
                        _ => {
                            let mut runs = self.author(item.work, place)?;
                            let rest = self.normal(std::slice::from_ref(one), true)?;
                            if !rest.is_empty() {
                                if !runs.is_empty() {
                                    runs.push(plain(" "));
                                }
                                runs.extend(rest);
                            }
                            runs
                        }
                    };
                    if show == Show::Full {
                        trim_end(&mut runs);
                    }
                    if show != Show::Prose {
                        around(&mut runs, item);
                    }
                    for run in &mut runs {
                        run.work = Some(item.work);
                    }
                    out.extend(runs);
                }
                Ok(join(out, self.inside()))
            }
        }
    }

    /// Who made a work, as it is said in a sentence.
    fn author(&self, work: usize, place: &Place) -> Done<Vec<Run>> {
        // The short form, also where a note would first give the names in
        // full.
        let place = &Place {
            position: Position::Later,
            ..place.clone()
        };
        let author = self.cite(work, place, false)?.author;
        if let Some(author) = author.filter(|a| !text_of(a).trim().is_empty()) {
            return Ok(author);
        }
        let w = &self.works[work];
        let variable = MAKERS.into_iter().find(|v| w.names.contains_key(v));
        let node = match variable {
            Some(v) => Node::Names(
                Box::new(Names {
                    variables: vec![v.into()],
                    set: NameSet {
                        form: Some(Form::Short),
                        and_sign: Some(false),
                        et_al_min: Some(3),
                        et_al_first: Some(1),
                        et_al_later_min: Some(3),
                        et_al_later_first: Some(1),
                        before_last: Some(super::csl::Precedes::Never),
                        ..NameSet::default()
                    },
                    ..Names::default()
                }),
                Default::default(),
            ),
            None => Node::Text(
                Source::Variable("title".into(), Form::Short),
                Default::default(),
            ),
        };
        let set = NameSet::default();
        Ok(self.cx(work, place, &set).nodes(&[node], "")?.runs)
    }

    fn year(&self, work: usize, place: &Place) -> Done<Vec<Run>> {
        let node = if self.works[work].dates.contains_key("issued") {
            Node::Date {
                variable: "issued".into(),
                localized: Some("text".into()),
                shown: 1,
                parts: Vec::new(),
                delimiter: String::new(),
                format: Default::default(),
            }
        } else {
            Node::Text(
                Source::Term("no date".into(), Form::Short, false),
                Default::default(),
            )
        };
        let cx = self.cx(work, place, &self.style.citation.set);
        let mut runs = cx.nodes(&[node], "")?.runs;
        if self.style.places_suffix {
            runs.push(plain(suffixed(&text_of(&runs), &place.suffix)));
        }
        Ok(runs)
    }

    /// A citation as the style writes it.
    fn normal(&self, items: &[(&Item, Place)], no_author: bool) -> Done<Vec<Run>> {
        let style = self.style;
        let bare_item =
            |i: &Item| i.locator.is_none() && i.prefix.is_empty() && i.suffix.is_empty();
        let between = style.citation.delimiter.as_str();
        let after = style.after_collapse.as_deref().unwrap_or(between);
        // Each piece, and what stands before it.
        let mut out: Vec<Run> = Vec::new();
        let add = |out: &mut Vec<Run>, delimiter: &str, mut runs: Vec<Run>, item: &Item| {
            around(&mut runs, item);
            for run in &mut runs {
                run.work = Some(item.work);
            }
            if !out.is_empty() && !runs.is_empty() {
                out.push(plain(delimiter));
            }
            self.fuel.charge(1 + delimiter.len() / 4);
            out.extend(runs);
        };
        if style.collapse == Some(Collapse::Number) {
            let (mut i, mut start) = (0, between);
            while i < items.len() {
                let mut end = i;
                while end + 1 < items.len()
                    && bare_item(items[end].0)
                    && bare_item(items[end + 1].0)
                    && items[end + 1].1.number == items[end].1.number + 1
                {
                    end += 1;
                }
                let (item, place) = &items[i];
                let runs = self.cite(item.work, place, no_author)?.runs;
                add(&mut out, start, runs, item);
                if end >= i + 2 {
                    let (item, place) = &items[end];
                    let runs = self.cite(item.work, place, no_author)?.runs;
                    add(&mut out, "–", runs, item);
                    i = end + 1;
                    start = after;
                } else {
                    i += 1;
                    start = between;
                }
            }
        } else if style.collapse.is_some() || style.group_delimiter.is_some() {
            // Works of the same people stand together.
            let mut groups: Vec<Vec<&(&Item, Place)>> = Vec::new();
            let mut by_author: HashMap<String, usize> = HashMap::new();
            for one in items {
                let author = self.cite(one.0.work, &one.1, false)?.author;
                let author = author.map(|a| text_of(&a)).unwrap_or_default();
                if author.is_empty() {
                    groups.push(vec![one]);
                    continue;
                }
                let at = *by_author.entry(author).or_insert(groups.len());
                if at == groups.len() {
                    groups.push(Vec::new());
                }
                groups[at].push(one);
            }
            let mut start = between;
            for group in groups {
                let collapsed = style.collapse.is_some() && group.len() > 1;
                self.group(&mut out, &group, start, no_author, &add)?;
                start = if collapsed { after } else { between };
            }
        } else {
            for (item, place) in items {
                let runs = self.cite(item.work, place, no_author)?.runs;
                add(&mut out, between, runs, item);
            }
        }
        if out.is_empty() {
            return Ok(out);
        }
        let set = NameSet::default();
        let empty = Place::default();
        let Some((item, _)) = items.first() else {
            return Ok(out);
        };
        if style.notes && item.prefix.is_empty() {
            // A note begins like a sentence.
            let ibid = self.lang.term("ibid", Form::Long, false);
            if let (Some(ibid), Some(run)) = (ibid, out.iter_mut().find(|r| !r.text.is_empty()))
                && run.text.starts_with(&ibid)
            {
                let mut rest = run.text.chars();
                if let Some(c) = rest.next() {
                    run.text = c.to_uppercase().chain(rest).collect();
                }
            }
        }
        let cx = self.cx(item.work, &empty, &set);
        Ok(join(cx.finish(out, &style.citation.format), self.inside()))
    }

    /// Writes works of the same people, so that what they have in common
    /// stands there once if the style says so.
    fn group(
        &self,
        out: &mut Vec<Run>,
        group: &[&(&Item, Place)],
        start: &str,
        no_author: bool,
        add: &impl Fn(&mut Vec<Run>, &str, Vec<Run>, &Item),
    ) -> Done<()> {
        let style = self.style;
        let within = style.group_delimiter.as_deref().unwrap_or(", ");
        let next_letter = style
            .suffix_delimiter
            .as_deref()
            .unwrap_or(&style.citation.delimiter);
        let mut years = Vec::with_capacity(group.len());
        for (item, _) in group {
            years.push(text_of(&self.year(item.work, &Place::default())?));
        }
        let letters_only = matches!(
            style.collapse,
            Some(Collapse::YearSuffix | Collapse::YearSuffixRanged)
        );
        // Whether only the letter of a work has to follow the one before.
        let follows = |i: usize| {
            let alone = |i: usize| {
                let (item, place) = group[i];
                item.locator.is_none()
                    && item.prefix.is_empty()
                    && item.suffix.is_empty()
                    && !place.suffix.is_empty()
            };
            letters_only && i > 0 && years[i] == years[i - 1] && alone(i) && alone(i - 1)
        };
        let number = |i: usize| letter_number(&group[i].1.suffix);
        let mut i = 0;
        while i < group.len() {
            let (item, place) = group[i];
            if follows(i) {
                let mut end = i;
                while style.collapse == Some(Collapse::YearSuffixRanged)
                    && number(end) == number(end - 1) + 1
                    && end + 1 < group.len()
                    && follows(end + 1)
                    && number(end + 1) == number(end) + 1
                {
                    end += 1;
                }
                let (delimiter, last) = if end > i {
                    ("–", end)
                } else {
                    (next_letter, i)
                };
                let (item, place) = group[last];
                add(out, delimiter, vec![plain(place.suffix.clone())], item);
                i = last + 1;
                continue;
            }
            let less = no_author || (i > 0 && style.collapse.is_some());
            let runs = self.cite(item.work, place, less)?.runs;
            add(out, if i == 0 { start } else { within }, runs, item);
            i += 1;
        }
        Ok(())
    }

    // -- The list ----------------------------------------------------------

    /// Writes an entry. `before` is who made the entry before it, if that is
    /// not written twice; afterwards it is who made this one.
    fn entry(&self, work: usize, place: &Place, before: Option<&mut Vec<String>>) -> Done<Entry> {
        let Some(list) = &self.style.list else {
            // A style without a list: what it cites is all there is.
            let first = Place {
                position: Position::First,
                locator: None,
                ..place.clone()
            };
            let mut runs = self.cite(work, &first, false)?.runs;
            if !text_of(&runs).ends_with('.') {
                runs.push(plain("."));
            }
            return Ok(Entry {
                work,
                first: Vec::new(),
                runs: join(runs, self.inside()),
            });
        };
        let place = Place {
            locator: None,
            ..place.clone()
        };
        let same = before.as_ref().map(|b| b.to_vec()).unwrap_or_default();
        let mut cx = self.cx(work, &place, &list.set);
        cx.list = true;
        cx.before = &same;
        let mut first = Vec::new();
        let rest = if self.style.second_field && list.layout.len() > 1 {
            first = cx.nodes(&list.layout[..1], "")?.runs;
            cx.nodes(&list.layout[1..], "")?.runs
        } else {
            cx.nodes(&list.layout, "")?.runs
        };
        if let Some(before) = before {
            *before = cx.people();
        }
        let mut runs = cx.finish(rest, &list.format);
        if first.is_empty() && runs.iter().any(is_margin) {
            (first, runs) = runs.into_iter().partition(is_margin);
        }
        let mut first = join(first, self.inside());
        let mut runs = join(runs, self.inside());
        for part in [&mut first, &mut runs] {
            trim_start_space(part);
            trim_end(part);
        }
        for run in &mut first {
            run.display = None;
        }
        self.fuel.charge(8 * (first.len() + runs.len()));
        Ok(Entry { work, first, runs })
    }

    fn entries(&self, order: &[usize]) -> Done<Vec<Entry>> {
        let mut out: Vec<Entry> = Vec::with_capacity(order.len());
        let mut before = Vec::new();
        for &work in order {
            let place = &self.places[&work];
            out.push(self.entry(work, place, Some(&mut before))?);
        }
        Ok(out)
    }
}

fn is_margin(run: &Run) -> bool {
    matches!(run.display, Some((_, Display::LeftMargin)))
}

fn plain(text: impl Into<String>) -> Run {
    Run {
        text: text.into(),
        ..Run::default()
    }
}

/// Puts the texts of an item around it.
fn around(runs: &mut Vec<Run>, item: &Item) {
    if !item.prefix.is_empty() {
        let space = if item.prefix.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        runs.insert(0, plain(format!("{}{space}", item.prefix)));
    }
    if !item.suffix.is_empty() {
        let joined = item
            .suffix
            .starts_with(|c: char| c.is_whitespace() || ",.;:!?)]’”".contains(c));
        let space = if joined { "" } else { " " };
        runs.push(plain(format!("{space}{}", item.suffix)));
    }
}

/// Takes away what would have followed the names.
fn trim_start(runs: &mut Vec<Run>) {
    while let Some(first) = runs.first_mut() {
        let left = first
            .text
            .trim_start_matches(|c: char| c.is_whitespace() || ",;:.".contains(c));
        first.text = left.to_owned();
        if !first.text.is_empty() {
            break;
        }
        runs.remove(0);
    }
}

fn trim_start_space(runs: &mut Vec<Run>) {
    while let Some(first) = runs.first_mut() {
        first.text = first.text.trim_start().to_owned();
        if !first.text.is_empty() {
            break;
        }
        runs.remove(0);
    }
}

fn trim_end(runs: &mut Vec<Run>) {
    while let Some(last) = runs.last_mut() {
        last.text.truncate(last.text.trim_end().len());
        if !last.text.is_empty() {
            break;
        }
        runs.pop();
    }
}

/// Whether a style asks if works are still not told apart.
fn uses_disambiguate(style: &Style) -> bool {
    fn within(nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Group(inner, ..) => within(inner),
            Node::Names(names, _) => within(&names.substitute),
            Node::Choose(branches) => branches.iter().any(|b| {
                b.tests
                    .iter()
                    .any(|t| matches!(t, super::csl::Test::Disambiguate(_)))
                    || within(&b.then)
            }),
            _ => false,
        })
    }
    within(&style.citation.layout) || style.macros.iter().any(|m| within(m))
}
