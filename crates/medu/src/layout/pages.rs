//! Pages: the document's content flowed into pages with margins, header,
//! footer and page numbers.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use super::cites::Literature;
use super::flow::layout_flow;
use super::{Engine, Error, PageCx, Regions, Result};
use crate::Limits;
use crate::font::FontBook;
use crate::frame::{ArtifactKind, Frame, Item, Page, Role};
use crate::geom::{Abs, Align, HAlign, PT_PER_MM, Point, Sides, Size, Sizing, Transform, VAlign};
use crate::model::{self, Binding, Document, Node, PageSetup, Parity};
use crate::numbering::Numbering;
use crate::style::Style;

/// An entry of the document outline.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineEntry {
    /// The heading level.
    pub level: u8,
    /// The text, with its number.
    pub title: String,
    /// The anchor placed at the heading.
    pub anchor: Arc<str>,
    /// Whether the entry belongs in the PDF bookmarks.
    pub bookmarked: bool,
    /// Whether the entry belongs in a table of contents.
    pub outlined: bool,
    /// The number alone, if there is one.
    pub number: Option<String>,
    /// The text alone.
    pub text: String,
    /// The text with its formatting.
    pub body: Vec<Node>,
    /// "heading", or the kind of a figure.
    pub kind: String,
    /// Whether it is a figure, whatever its kind is called.
    pub figure: bool,
}

/// What a reference needs to know about its target.
#[derive(Debug, Clone)]
pub struct Target {
    /// The word in front of the number, such as "Figure".
    pub supplement: String,
    /// The number, if the target is numbered.
    pub number: Option<String>,
    /// The title or caption as plain text.
    pub title: String,
    /// The anchor placed at the target.
    pub anchor: Arc<str>,
}

/// A footnote: its number, where links to it lead, and its text.
#[derive(Debug, Clone)]
pub struct NoteInfo {
    /// The number as it is shown.
    pub number: String,
    /// The anchor at the note.
    pub anchor: Arc<str>,
    /// The text of the note.
    pub body: Vec<Node>,
}

/// A copy of the text of a heading or caption for a table of contents. What
/// there may be only once stays with the original: footnotes, numbers and
/// places to link to. A table of contents in it would hold itself.
fn for_contents(nodes: &[Node], literature: Option<&Literature>) -> Vec<Node> {
    let mut copy = nodes.to_vec();
    change(&mut copy, &mut |nodes| {
        for node in nodes.iter_mut() {
            if let Node::Cite(c) = node
                && let Some(runs) = literature.and_then(|l| l.repeated(c))
            {
                *node = Node::Cited(runs, None);
            }
        }
        nodes.retain(|n| {
            !matches!(
                n,
                Node::Footnote(_)
                    | Node::Outline(_)
                    | Node::Cite(_)
                    | Node::Bibliography(_)
                    | Node::Mark(_)
                    | Node::Running(_)
            )
        });
        for node in nodes {
            match node {
                Node::Heading(h) => h.serial = model::Serial::default(),
                Node::Figure(f) => f.serial = model::Serial::default(),
                Node::Equation(e, _) => e.serial = model::Serial::default(),
                // It keeps its number, but is not the place to link to.
                Node::Counter(c) => c.label = None,
                Node::Table(t) => {
                    t.serial = model::Serial::default();
                    t.label = None;
                }
                _ => {}
            }
        }
    });
    copy
}

/// Writes page numbers in a copied text as `number` gives them.
pub fn set_page_numbers(nodes: &mut Vec<Node>, number: &mut impl FnMut(Option<&str>) -> String) {
    change(nodes, &mut |nodes| {
        for node in nodes {
            if let Node::PageNumber(p) = node {
                *node = Node::Text(number(p.numbering.as_deref()));
            }
        }
    });
}

/// What is known about a figure before layout.
#[derive(Debug, Clone)]
pub struct FigureInfo {
    /// "Figure 3", if the figure is counted.
    pub prefix: Option<String>,
    /// The anchor to place at the figure.
    pub anchor: Arc<str>,
}

/// On which page (counted from 0) every anchor was in the last round.
#[derive(Debug, Default, PartialEq)]
pub struct Positions {
    /// Pages by anchor.
    pub page: HashMap<Arc<str>, usize>,
    /// The number each page counts as, and how it is written.
    pub numbers: Vec<(usize, Option<String>)>,
}

/// A word Medu writes itself, in a language such as `de` or `pt-PT`.
pub fn word(lang: &str, key: &str) -> &'static str {
    const WORDS: &str = include_str!("../words.txt");
    let column = match key {
        "figure" => 1,
        "table" => 2,
        "section" => 3,
        "page" => 4,
        "equation" => 6,
        "bibliography" => 7,
        _ => 5,
    };
    let find = |lang: &str| {
        let row = WORDS.lines().find(|l| {
            l.split('\t')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(lang))
        })?;
        row.split('\t').nth(column).filter(|word| *word != "-")
    };
    let primary = lang.split(['-', '_']).next().unwrap_or(lang);
    find(lang)
        .or_else(|| find(primary))
        .or_else(|| find("en"))
        .unwrap_or_default()
}

/// What is known about a heading before layout.
#[derive(Debug, Clone)]
pub struct HeadingInfo {
    /// The formatted number, if headings are numbered.
    pub number: Option<String>,
    /// The anchor to place at the heading.
    pub anchor: Arc<str>,
}

/// A text remembered for headers and footers.
#[derive(Debug, Clone)]
pub struct MarkInfo {
    /// The anchor at its place.
    pub anchor: Arc<str>,
    /// The text.
    pub body: Vec<Node>,
}

/// The counters of a document while it is read.
#[derive(Debug, Default)]
struct Counts {
    by_name: HashMap<String, Count>,
    /// How the headings of each level were last numbered.
    heads: [Option<Numbering>; 7],
    /// How many headings with a number there were, of each level or a higher
    /// one.
    heads_seen: [u64; 7],
    /// Whether something was to be counted within headings without a number.
    astray: bool,
}

/// One counter.
#[derive(Debug, Default)]
struct Count {
    numbers: Vec<u64>,
    /// The headings there were when it last counted.
    heads_seen: [u64; 7],
    /// The levels of headings it starts anew with. What does not say it, such
    /// as a citation among footnotes, counts as the others do.
    within: u8,
}

/// The counter of the headings.
const HEADING: &str = "heading";

impl Count {
    /// Whether a heading it starts anew with came since it last counted.
    fn is_old(&self, heads_seen: &[u64; 7]) -> bool {
        let level = usize::from(self.within).min(6);
        level > 0 && self.heads_seen[level] != heads_seen[level]
    }
}

impl Counts {
    /// Counts on, and gives the numbers with those of the headings they
    /// stand under.
    fn count(
        &mut self,
        name: &str,
        level: usize,
        within: u8,
        change: impl FnOnce(&mut u64),
    ) -> (Vec<u64>, usize) {
        let within = if name == HEADING { 0 } else { within };
        let under = self.under(within);
        let c = self.by_name.entry(name.to_owned()).or_default();
        if within > 0 {
            c.within = within;
        }
        if c.is_old(&self.heads_seen) {
            c.numbers.clear();
        }
        c.heads_seen = self.heads_seen;
        c.numbers.resize(level.max(1), 0);
        if let Some((last, before)) = c.numbers.split_last_mut() {
            for n in before {
                // A skipped level counts as its first.
                *n = (*n).max(1);
            }
            change(last);
        }
        let count = under.len();
        let mut all = under;
        all.extend(&c.numbers);
        if name == HEADING {
            for seen in self.heads_seen.iter_mut().skip(level) {
                *seen += 1;
            }
        }
        (all, count)
    }

    /// The numbers as they are.
    fn current(&mut self, name: &str, within: u8) -> (Vec<u64>, usize) {
        let within = if name == HEADING { 0 } else { within };
        let mut all = self.under(within);
        let count = all.len();
        match self.by_name.get(name) {
            Some(c) if !c.numbers.is_empty() && !c.is_old(&self.heads_seen) => {
                all.extend(&c.numbers);
            }
            _ => all.push(0),
        }
        (all, count)
    }

    fn under(&mut self, within: u8) -> Vec<u64> {
        let mut under = self
            .by_name
            .get("heading")
            .map_or(Vec::new(), |c| c.numbers.clone());
        under.truncate(usize::from(within));
        self.astray |= within > 0 && under.is_empty();
        under
    }

    /// Writes numbers by a pattern.
    fn written(&self, pattern: Option<Numbering>, (numbers, under): &(Vec<u64>, usize)) -> String {
        match pattern {
            Some(p) => {
                // As the deepest of these headings writes its number.
                let head = self
                    .heads
                    .get(1..=*under)
                    .and_then(|h| h.iter().rev().flatten().next())
                    .or_else(|| self.heads.iter().flatten().next());
                p.within(head, *under).apply(numbers)
            }
            None => numbers.last().copied().unwrap_or(0).to_string(),
        }
    }
}

/// Facts gathered from the document before layout.
#[derive(Debug, Default)]
pub struct DocInfo {
    /// What is chosen among radio buttons, by their name.
    pub chosen: HashMap<String, String>,
    /// Labels defined by elements.
    pub labels: BTreeSet<String>,
    /// Headings by the number they were given when the document was read.
    pub headings: HashMap<u32, HeadingInfo>,
    /// Headings and figures in document order.
    pub outline: Vec<OutlineEntry>,
    /// What can be referenced, by label.
    pub targets: HashMap<String, Target>,
    /// Figures by the number they were given when the document was read.
    pub figures: HashMap<u32, FigureInfo>,
    /// The numbers and anchors of equations, by the number they were given
    /// when the document was read.
    pub equations: HashMap<u32, HeadingInfo>,
    /// The same of every line, for equations whose lines are numbered.
    pub equation_lines: HashMap<u32, Vec<HeadingInfo>>,
    /// The language of the document.
    pub lang: String,
    /// The footnotes in document order.
    pub footnotes: Vec<NoteInfo>,
    /// Footnotes by the number they were given when the document was read.
    pub footnote_ids: HashMap<u32, u32>,
    /// What counters show, by the number they were given when the document
    /// was read.
    pub counters: HashMap<u32, HeadingInfo>,
    /// Texts remembered for headers and footers, in document order.
    pub marks: Vec<MarkInfo>,
    /// The places of these in the list, by their name.
    pub mark_names: BTreeMap<String, Vec<usize>>,
    /// The anchors of these by the number they were given when the document
    /// was read.
    pub mark_anchors: HashMap<u32, Arc<str>>,
    /// The citations and the list of works.
    pub literature: Option<super::cites::Literature>,
    /// What was odd about the labels, for the warnings.
    pub notes: Vec<String>,
}

/// Calls `$f` with each list of elements inside an element, in the order in
/// which they are read. Once for looking and once for changing.
macro_rules! inside {
    ($node:expr, $f:expr, $iter:ident $(, $m:tt)?) => {
        match $node {
            Node::Par(p) => $f(&$($m)? p.text.0),
            Node::Heading(h) => $f(&$($m)? h.text.0),
            Node::Title(t) => {
                if let Some(t) = &$($m)? t.text {
                    $f(&$($m)? t.0);
                }
            }
            Node::Span(s) => $f(&$($m)? s.text.0),
            Node::Link(l) => $f(&$($m)? l.text.0),
            Node::Block(b) => $f(&$($m)? b.content.0),
            Node::InlineBox(b) => $f(&$($m)? b.content.0),
            Node::Pad(p) => $f(&$($m)? p.content.0),
            Node::Columns(c) => $f(&$($m)? c.content.0),
            Node::Place(p) => $f(&$($m)? p.content.0),
            Node::Move(m) => $f(&$($m)? m.content.0),
            Node::Rotate(r) => $f(&$($m)? r.content.0),
            Node::Scale(s) => $f(&$($m)? s.content.0),
            Node::Fit(s) => $f(&$($m)? s.content.0),
            Node::Choose(c) => {
                for option in c.options.$iter() {
                    $f(&$($m)? option.0);
                }
            }
            Node::Skew(s) => $f(&$($m)? s.content.0),
            Node::Hide(h) => $f(&$($m)? h.content.0),
            Node::Rect(r) => $f(&$($m)? r.content.0),
            Node::Ellipse(e) => $f(&$($m)? e.content.0),
            Node::Footnote(n) => $f(&$($m)? n.content.0),
            Node::Repeat(r) => $f(&$($m)? r.content.0),
            Node::Figure(fig) => {
                let top = fig.caption_position == Some(model::CaptionPosition::Top);
                if top && let Some(c) = &$($m)? fig.caption {
                    $f(&$($m)? c.0);
                }
                $f(&$($m)? fig.content.0);
                if !top && let Some(c) = &$($m)? fig.caption {
                    $f(&$($m)? c.0);
                }
            }
            Node::Quote(q) => {
                $f(&$($m)? q.content.0);
                if let Some(a) = &$($m)? q.attribution {
                    $f(&$($m)? a.0);
                }
            }
            Node::Outline(o) => {
                if let Some(t) = &$($m)? o.title {
                    $f(&$($m)? t.0);
                }
            }
            Node::Bibliography(b) => {
                if let Some(t) = &$($m)? b.title {
                    $f(&$($m)? t.0);
                }
            }
            Node::Stack(s) => {
                for item in s.items.$iter() {
                    if let model::StackItem::Content(c) = item {
                        $f(&$($m)? c.0);
                    }
                }
            }
            Node::Table(t) => {
                let rows = t
                    .header
                    .$iter()
                    .chain(t.rows.$iter())
                    .chain(t.footer.$iter());
                for cell in rows.flat_map(|r| r.0.cells.$iter()) {
                    $f(&$($m)? cell.0.content.0);
                }
            }
            Node::List(l) => {
                for item in l.items.$iter() {
                    $f(&$($m)? item.0);
                }
            }
            Node::Enum(l) => {
                for item in l.items.$iter() {
                    $f(&$($m)? item.content.0);
                }
            }
            Node::Terms(l) => {
                for item in l.items.$iter() {
                    $f(&$($m)? item.term.0);
                    $f(&$($m)? item.description.0);
                }
            }
            Node::Text(_)
            | Node::Linebreak(_)
            | Node::Space(_)
            | Node::Pagebreak(_)
            | Node::Colbreak(_)
            | Node::Flush(_)
            | Node::Line(_)
            | Node::Polygon(_)
            | Node::Curve(_)
            | Node::Image(_)
            | Node::Barcode(..)
            | Node::Field(_)
            | Node::Diagram(..)
            | Node::Chart(_)
            | Node::Math(..)
            | Node::Equation(..)
            | Node::Code(_)
            | Node::Pieces(_)
            | Node::Ref(_)
            | Node::Cite(_)
            | Node::Cited(..)
            | Node::RunningHeading(_)
            | Node::Counter(_)
            | Node::Mark(_)
            | Node::Running(_)
            | Node::PageNumber(_)
            | Node::PageCount(_) => {}
        }
    };
}

/// Calls `f` for every element in the content, in document order. Hidden
/// content is left out: nothing of it may show up anywhere.
pub fn walk<'a>(nodes: &'a [Node], f: &mut impl FnMut(&'a Node)) {
    for node in nodes {
        f(node);
        if !matches!(node, Node::Hide(_)) {
            inside!(node, |nodes: &'a Vec<Node>| walk(nodes, f), iter);
        }
    }
}

/// The same without what stands in footnotes.
fn walk_text<'a>(nodes: &'a [Node], f: &mut impl FnMut(&'a Node)) {
    for node in nodes {
        f(node);
        if !matches!(node, Node::Hide(_) | Node::Footnote(_)) {
            inside!(node, |nodes: &'a Vec<Node>| walk_text(nodes, f), iter);
        }
    }
}

/// Whether `f` holds for any element in the content, hidden or not.
pub fn any(nodes: &[Node], f: &mut impl FnMut(&Node) -> bool) -> bool {
    let mut found = false;
    for node in nodes {
        found |= f(node);
        if !found {
            inside!(node, |nodes: &Vec<Node>| found |= any(nodes, f), iter);
        }
    }
    found
}

/// Changes every list of elements in the content, the outer ones first.
fn change(nodes: &mut Vec<Node>, f: &mut impl FnMut(&mut Vec<Node>)) {
    f(nodes);
    for node in nodes {
        inside!(
            node,
            |nodes: &mut Vec<Node>| change(nodes, f),
            iter_mut,
            mut
        );
    }
}

/// The text of inline content without any styling.
pub fn plain_text(nodes: &[Node], literature: Option<&Literature>) -> String {
    plain_text_with(nodes, literature, &HashMap::new())
}

/// The text of each paragraph, without any styling.
pub fn phrases(nodes: &[Node]) -> Vec<String> {
    fn add(nodes: &[Node], out: &mut Vec<String>, left: &mut usize) {
        let mut start = 0;
        for (i, node) in nodes.iter().enumerate() {
            if node.is_inline() {
                continue;
            }
            line(&nodes[start..i], out, left);
            start = i + 1;
            if matches!(node, Node::Code(_)) {
                line(std::slice::from_ref(node), out, left);
            } else if !matches!(node, Node::Hide(_)) {
                inside!(node, |nodes: &Vec<Node>| add(nodes, out, left), iter);
            }
        }
        line(&nodes[start..], out, left);
    }
    fn line(nodes: &[Node], out: &mut Vec<String>, left: &mut usize) {
        let mut text = String::new();
        for node in nodes {
            match node {
                Node::InlineBox(b) => {
                    let mut inner = Vec::new();
                    add(&b.content.0, &mut inner, left);
                    text.push_str(&inner.join(" "));
                }
                _ => text.push_str(&plain_text(std::slice::from_ref(node), None)),
            }
        }
        let text = text.trim();
        if !text.is_empty() && *left > 0 {
            *left = left.saturating_sub(text.len());
            out.push(text.to_owned());
        }
    }
    let mut out = Vec::new();
    add(nodes, &mut out, &mut 4096);
    out
}

/// The same with the numbers of counters.
pub fn plain_text_with(
    nodes: &[Node],
    literature: Option<&Literature>,
    counters: &HashMap<u32, HeadingInfo>,
) -> String {
    let mut out = String::new();
    walk_text(nodes, &mut |n| {
        if out.len() >= 4096 {
            return;
        }
        match n {
            Node::Text(s) => out.push_str(s),
            Node::Code(c) => out.push_str(&c.text),
            Node::Math(m, f) => out.push_str(m.alt.as_deref().unwrap_or(&f.words)),
            Node::Cited(runs, _) => runs.iter().for_each(|r| out.push_str(&r.text)),
            Node::Counter(c) if !c.hidden => {
                if let Some(HeadingInfo {
                    number: Some(n), ..
                }) = counters.get(&c.serial.0)
                {
                    out.push_str(n);
                }
            }
            Node::Cite(c) => {
                if let Some(runs) = literature.and_then(|l| l.repeated(c)) {
                    runs.iter().for_each(|r| out.push_str(&r.text));
                }
            }
            _ => {}
        }
    });
    out
}

/// Takes a label for one element. A label that is taken already, or that
/// could be mistaken for an anchor Medu makes itself, is not given out.
fn claim(info: &mut DocInfo, label: &Option<String>) -> Option<String> {
    let label = label.as_ref()?;
    let shown: String = label.chars().take(40).collect();
    if label.chars().any(char::is_control) {
        info.notes.push(format!(
            "the label \"{}\" holds control characters and is ignored",
            shown.escape_default()
        ));
        return None;
    }
    if !info.labels.insert(label.clone()) {
        info.notes.push(format!(
            "the label \"{shown}\" is used more than once; links lead to the first"
        ));
        return None;
    }
    Some(label.clone())
}

/// Makes an equation, or a line of one, something that can be referenced.
fn equation_info(
    info: &mut DocInfo,
    e: &model::Equation,
    label: Option<String>,
    number: Option<String>,
    lang: &str,
    index: &mut usize,
) -> HeadingInfo {
    let anchor: Arc<str> = match &label {
        Some(l) => Arc::from(l.as_str()),
        None => Arc::from(format!("\u{1}equation-{index}")),
    };
    *index += 1;
    if let Some(label) = label {
        let name = e
            .supplement
            .clone()
            .unwrap_or_else(|| word(lang, "equation").to_owned());
        let bare = number.as_ref().map(|n| {
            // "(1)" beside the equation is "Equation 1" in the text.
            let inner = n
                .strip_prefix('(')
                .and_then(|n| n.strip_suffix(')'))
                .or_else(|| n.strip_prefix('[').and_then(|n| n.strip_suffix(']')))
                .filter(|n| !n.contains(['(', ')', '[', ']']));
            inner.unwrap_or(n).to_owned()
        });
        info.targets.insert(
            label,
            Target {
                title: name.clone(),
                supplement: name,
                number: bare,
                anchor: anchor.clone(),
            },
        );
    }
    HeadingInfo { number, anchor }
}

/// A pattern such as "2." that looks as if it counted, but does not: the same
/// with 1 for each number written out ("1."), if that counts. Digits between
/// quotes stay, as they are words there.
fn counts_instead(pattern: &str) -> Option<String> {
    if pattern.chars().count() > 40
        || !pattern.chars().any(|c| c.is_ascii_digit())
        || pattern.chars().any(crate::is_hidden)
    {
        return None;
    }
    let mut counting = String::new();
    let mut quoted = false;
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '\'' {
            quoted = !quoted;
        }
        if quoted || !c.is_ascii_digit() {
            counting.push(c);
            i += 1;
            continue;
        }
        // A number written out: zeros in front stay, they set the width.
        let run = chars[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        let zeros = chars[i..i + run].iter().take_while(|c| **c == '0').count();
        counting.extend(std::iter::repeat_n('0', zeros.min(run - 1)));
        counting.push('1');
        i += run;
    }
    Numbering::parse(&counting).map(|_| counting)
}

/// Reads a numbering pattern, and notes one that cannot count.
fn counting(info: &mut DocInfo, pattern: &str) -> Option<Numbering> {
    let found = Numbering::parse(pattern);
    if found.is_none() && pattern != "none" && info.notes.len() < 100 {
        let shown: String = pattern
            .chars()
            .filter(|c| !crate::is_hidden(*c))
            .take(40)
            .collect();
        let note = if pattern.chars().nth(Numbering::MAX).is_some() {
            format!(
                "the numbering \"{shown}…\" is longer than {} characters and is ignored",
                Numbering::MAX
            )
        } else if let Some(counting) = counts_instead(pattern) {
            format!(
                "the numbering \"{shown}\" has no sign that counts: a pattern counts with 1, a, A, i or I, so \"{counting}\" is the pattern that counts in this form, as in 1, 2, 3"
            )
        } else {
            format!(
                "the numbering \"{shown}\" has no sign that counts, such as 1, a, A, i or I, as in \"(1)\""
            )
        };
        if !info.notes.contains(&note) {
            info.notes.push(note);
        }
    }
    found
}

/// What a piece of content is known by while it is laid out: where it lives.
/// Only for content that stays there meanwhile.
pub fn node_id<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as usize
}

/// The heading over the list of works, unless an empty one was asked for.
pub fn heading_of_sources(b: &model::Bibliography, lang: &str) -> Option<model::Heading> {
    let mut heading = b.heading.0.as_deref().cloned().unwrap_or_default();
    heading.text = match &b.title {
        Some(title) => title.clone(),
        None => model::Inline(vec![Node::Text(word(lang, "bibliography").to_owned())]),
    };
    heading.serial = b.serial;
    heading.label.clone_from(&b.label);
    let empty = |n: &Node| matches!(n, Node::Text(t) if t.is_empty());
    (!heading.text.0.iter().all(empty)).then_some(heading)
}

/// Said when there are citations, but no list of works.
pub const NO_SOURCES: &str = "there is a citation, but no \"bibliography\" that names the sources";

/// Writes all citations and the list of works.
fn cite(
    doc: &Document,
    library: &super::cites::Library,
    info: &mut DocInfo,
    all: bool,
    until: Option<std::time::Instant>,
) -> Result<()> {
    let mut cites: Vec<(&model::Cite, Option<usize>)> = Vec::new();
    let mut noted: HashMap<u32, usize> = HashMap::new();
    walk(&doc.content.0, &mut |node| match node {
        Node::Footnote(n) => {
            if let Some(&id) = info.footnote_ids.get(&n.serial.0) {
                walk(&n.content.0, &mut |inner| {
                    if let Node::Cite(c) = inner {
                        noted.insert(c.serial.0, id as usize + 1);
                    }
                });
            }
        }
        Node::Cite(c) => {
            let own = info
                .footnote_ids
                .get(&c.serial.0)
                .map(|id| *id as usize + 1);
            cites.push((c, own.or_else(|| noted.get(&c.serial.0).copied())));
        }
        _ => {}
    });
    let mut told = Vec::new();
    let literature = library.write(&cites, all, &mut told, until)?;
    if cites
        .iter()
        .any(|(c, _)| !matches!(c.show, model::CiteShow::Normal | model::CiteShow::None))
    {
        // Headings and the like with such a citation can only now be
        // gathered as they read.
        *info = analyze(doc, library.in_notes(), Some(&literature));
    }
    info.notes.extend(told);
    for (c, _) in &cites {
        if let (Some(&id), Some(cited)) = (
            info.footnote_ids.get(&c.serial.0),
            literature.cites.get(&c.serial.0),
        ) && let Some(note) = info.footnotes.get_mut(id as usize)
        {
            note.body = vec![Node::Cited(cited.text.clone(), None)];
        }
    }
    info.literature = Some(literature);
    Ok(())
}

/// Writes the numbers of counters in headings and captions into the texts
/// that bookmarks, references and running headings show.
fn count_in_titles(info: &mut DocInfo) {
    let mut titles: HashMap<Arc<str>, String> = HashMap::new();
    for entry in &mut info.outline {
        let mut counted = false;
        walk(&entry.body, &mut |n| {
            counted |= matches!(n, Node::Counter(c) if !c.hidden);
        });
        if !counted {
            continue;
        }
        let text = plain_text_with(&entry.body, None, &info.counters);
        // The number of the entry stands in front of its text.
        let before = entry.title.len().saturating_sub(entry.text.len());
        let before = entry.title.get(..before).unwrap_or_default();
        entry.title = format!("{before}{text}");
        entry.text.clone_from(&text);
        titles.insert(entry.anchor.clone(), text);
    }
    for target in info.targets.values_mut() {
        if let Some(text) = titles.get(&target.anchor) {
            target.title.clone_from(text);
        }
    }
}

/// Counts a counter of the document.
fn count_on<'d>(
    info: &mut DocInfo,
    counts: &mut Counts,
    totals: &mut Vec<&'d model::Counter>,
    c: &'d model::Counter,
) {
    if c.total {
        totals.push(c);
        return;
    }
    let numbers = if c.step == 0 && c.set.is_none() {
        counts.current(&c.name, c.within)
    } else {
        counts.count(&c.name, usize::from(c.level), c.within, |n| match c.set {
            Some(to) => *n = u64::from(to),
            None => *n += u64::from(c.step),
        })
    };
    let pattern = counting(info, c.numbering.as_deref().unwrap_or("1"));
    let number = counts.written(pattern, &numbers);
    let label = claim(info, &c.label);
    let anchor: Arc<str> = Arc::from(label.as_deref().unwrap_or_default());
    if let Some(label) = label {
        info.targets.insert(
            label,
            Target {
                supplement: c.supplement.clone().unwrap_or_default(),
                number: Some(number.replace(' ', "\u{a0}")),
                title: number.clone(),
                anchor: anchor.clone(),
            },
        );
    }
    info.counters.insert(
        c.serial.0,
        HeadingInfo {
            number: Some(number),
            anchor,
        },
    );
}

/// Gathers labels, heading numbers and the outline.
/// `in_notes` is whether citations stand in footnotes, and `literature` is
/// what they say, once that is known.
pub fn analyze(doc: &Document, in_notes: bool, literature: Option<&Literature>) -> DocInfo {
    let mut info = DocInfo {
        lang: {
            let lang = doc.style.lang.as_deref().unwrap_or("en");
            match &doc.style.region {
                Some(region) => format!("{lang}-{region}"),
                None => lang.to_owned(),
            }
        },
        chosen: crate::field::chosen(doc),
        ..DocInfo::default()
    };
    let lang = info.lang.clone();
    let mut counts = Counts::default();
    // Numbers that are only known at the end.
    let mut totals: Vec<&model::Counter> = Vec::new();
    let mut index = 0usize;
    // Citations that stand in a footnote already.
    let mut noted: std::collections::HashSet<u32> = std::collections::HashSet::new();
    walk(&doc.content.0, &mut |node| match node {
        Node::Heading(_) | Node::Bibliography(_) => {
            let own;
            let h = match node {
                Node::Heading(h) => h,
                Node::Bibliography(b) => {
                    own = heading_of_sources(b, &lang);
                    match &own {
                        Some(h) => h,
                        None => {
                            // Without a title the list itself is the place.
                            if let Some(label) = claim(&mut info, &b.label) {
                                let name = word(&lang, "bibliography").to_owned();
                                info.targets.insert(
                                    label.clone(),
                                    Target {
                                        supplement: name.clone(),
                                        number: None,
                                        title: name,
                                        anchor: Arc::from(label),
                                    },
                                );
                            }
                            return;
                        }
                    }
                }
                _ => return,
            };
            let level = usize::from(h.level.clamp(1, 6));
            let pattern = h.numbering.as_deref();
            let number = pattern.and_then(|p| counting(&mut info, p)).map(|n| {
                let (numbers, _) = counts.count("heading", level, 0, |n| *n += 1);
                let text = n.apply(&numbers);
                counts.heads[level] = Some(n);
                text
            });
            let label = claim(&mut info, &h.label);
            let anchor: Arc<str> = match &label {
                Some(l) => Arc::from(l.as_str()),
                None => Arc::from(format!("\u{1}heading-{index}")),
            };
            index += 1;
            let body = for_contents(&h.text.0, literature);
            let text = plain_text(&body, None);
            let title = match &number {
                Some(n) => format!("{n} {text}"),
                None => text.clone(),
            };
            if let Some(label) = &label {
                info.targets.insert(
                    label.clone(),
                    Target {
                        supplement: word(&lang, "section").to_owned(),
                        number: number.clone(),
                        title: text.clone(),
                        anchor: anchor.clone(),
                    },
                );
            }
            info.outline.push(OutlineEntry {
                level: h.level,
                title,
                anchor: anchor.clone(),
                bookmarked: h.bookmarked,
                outlined: h.outlined,
                number: number.clone(),
                text,
                body,
                kind: "heading".into(),
                figure: false,
            });
            info.headings
                .insert(h.serial.0, HeadingInfo { number, anchor });
        }
        Node::Table(t) => {
            if let Some(label) = claim(&mut info, &t.label) {
                // A table alone has no number; one in a figure has.
                let name = word(&lang, "table").to_owned();
                info.targets.insert(
                    label.clone(),
                    Target {
                        supplement: name.clone(),
                        number: None,
                        title: name,
                        anchor: Arc::from(label),
                    },
                );
            }
        }
        Node::Equation(e, formula) if e.number_lines => {
            let pattern = e.numbering.as_deref().unwrap_or("(1)");
            let mut lines = Vec::with_capacity(formula.lines.len());
            for line in &formula.lines {
                let label = claim(&mut info, &line.label);
                let number = match &line.tag {
                    Some(tag) => Some(format!("({tag})")),
                    None if pattern == "none" || !line.number => None,
                    None => {
                        let numbers = counts.count("equation", 1, e.within, |n| *n += 1);
                        Some(counts.written(counting(&mut info, pattern), &numbers))
                    }
                };
                lines.push(equation_info(
                    &mut info, e, label, number, &lang, &mut index,
                ));
            }
            info.equation_lines.insert(e.serial.0, lines);
        }
        Node::Equation(e, _) => {
            let label = claim(&mut info, &e.label);
            let usual = label.as_ref().map(|_| "(1)");
            let pattern = e.numbering.as_deref().or(usual);
            let number = pattern.filter(|p| *p != "none").map(|pattern| {
                let numbers = counts.count("equation", 1, e.within, |n| *n += 1);
                counts.written(counting(&mut info, pattern), &numbers)
            });
            let known = equation_info(&mut info, e, label, number, &lang, &mut index);
            info.equations.insert(e.serial.0, known);
        }
        Node::Cite(c)
            if in_notes
                && matches!(c.show, model::CiteShow::Normal | model::CiteShow::Prose)
                && !noted.contains(&c.serial.0)
                && !info.footnote_ids.contains_key(&c.serial.0) =>
        {
            let at = info.footnotes.len();
            if let Ok(id) = u32::try_from(at) {
                info.footnote_ids.insert(c.serial.0, id);
                let counts_note = counts.count("footnote", 1, 0, |n| *n += 1);
                info.footnotes.push(NoteInfo {
                    number: counts.written(None, &counts_note),
                    anchor: Arc::from(format!("\u{1}note-{at}")),
                    // It is written when all citations are known.
                    body: Vec::new(),
                });
            }
        }
        Node::Footnote(n) => {
            walk(&n.content.0, &mut |inner| {
                if let Node::Cite(c) = inner {
                    noted.insert(c.serial.0);
                }
            });
            let at = info.footnotes.len();
            if let Ok(id) = u32::try_from(at)
                && !info.footnote_ids.contains_key(&n.serial.0)
            {
                let (numbers, under) = counts.count("footnote", 1, n.within, |n| *n += 1);
                let numbers = (numbers[under..].to_vec(), 0);
                let pattern = n.numbering.as_deref().unwrap_or("1");
                let number = counts.written(counting(&mut info, pattern), &numbers);
                info.footnote_ids.insert(n.serial.0, id);
                info.footnotes.push(NoteInfo {
                    number,
                    anchor: Arc::from(format!("\u{1}note-{at}")),
                    body: n.content.0.clone(),
                });
            }
        }
        Node::Figure(fig) => {
            // A figure that holds a table counts with the tables.
            let kind = fig.kind.clone().unwrap_or_else(|| {
                if fig.content.0.iter().any(|n| matches!(n, Node::Table(_))) {
                    "table".into()
                } else {
                    "figure".into()
                }
            });
            let pattern = fig.numbering.as_deref().unwrap_or("1");
            let number = if pattern == "none" {
                None
            } else {
                let numbers = counts.count(&kind, 1, fig.within, |n| *n += 1);
                Some(counts.written(counting(&mut info, pattern), &numbers))
            };
            let supplement = fig
                .supplement
                .clone()
                .unwrap_or_else(|| match kind.as_str() {
                    "figure" => word(&lang, "figure").to_owned(),
                    "table" => word(&lang, "table").to_owned(),
                    other => {
                        let mut chars = other.chars();
                        match chars.next() {
                            Some(first) => first.to_uppercase().chain(chars).collect(),
                            None => String::new(),
                        }
                    }
                });
            let label = claim(&mut info, &fig.label);
            let anchor: Arc<str> = match &label {
                Some(l) => Arc::from(l.as_str()),
                None => Arc::from(format!("\u{1}figure-{index}")),
            };
            index += 1;
            let caption = fig
                .caption
                .as_ref()
                .map(|c| plain_text(&for_contents(&c.0, literature), None))
                .unwrap_or_default();
            let prefix = number.as_ref().map(|n| {
                if supplement.is_empty() {
                    n.clone()
                } else {
                    format!("{supplement}\u{a0}{n}")
                }
            });
            if let Some(label) = &label {
                info.targets.insert(
                    label.clone(),
                    Target {
                        supplement: supplement.clone(),
                        number: number.clone(),
                        title: caption.clone(),
                        anchor: anchor.clone(),
                    },
                );
            }
            info.outline.push(OutlineEntry {
                level: 1,
                title: match &prefix {
                    Some(p) => format!("{p}: {caption}"),
                    None => caption.clone(),
                },
                anchor: anchor.clone(),
                bookmarked: false,
                outlined: fig.outlined && fig.caption.is_some(),
                number: prefix.clone(),
                text: caption,
                body: fig
                    .caption
                    .as_ref()
                    .map(|c| for_contents(&c.0, literature))
                    .unwrap_or_default(),
                kind,
                figure: true,
            });
            info.figures
                .insert(fig.serial.0, FigureInfo { prefix, anchor });
        }
        Node::Counter(c) => count_on(&mut info, &mut counts, &mut totals, c),
        Node::Mark(m) => {
            let anchor: Arc<str> = Arc::from(format!("\u{1}mark-{}", info.marks.len()));
            info.mark_anchors.insert(m.serial.0, anchor.clone());
            // Its text is shown elsewhere, but its counters count here.
            walk(&m.text.0, &mut |n| {
                if let Node::Counter(c) = n {
                    count_on(&mut info, &mut counts, &mut totals, c);
                }
            });
            let place = info.marks.len();
            match info.mark_names.get_mut(&m.name) {
                Some(places) => places.push(place),
                None => {
                    info.mark_names.insert(m.name.clone(), vec![place]);
                }
            }
            info.marks.push(MarkInfo {
                anchor,
                body: for_contents(&m.text.0, literature),
            });
        }
        _ => {}
    });
    for c in totals {
        let numbers = counts.current(&c.name, c.within);
        let pattern = counting(&mut info, c.numbering.as_deref().unwrap_or("1"));
        let number = counts.written(pattern, &numbers);
        info.counters.insert(
            c.serial.0,
            HeadingInfo {
                number: Some(number),
                anchor: Arc::from(""),
            },
        );
    }
    count_in_titles(&mut info);
    if counts.astray {
        info.notes.push(
            "\"within\" counts by the numbers of headings, but there is something to count before the first heading with a number".into(),
        );
    }
    info
}

/// Paper sizes in millimetres.
const PAPERS: &[(&str, f64, f64)] = &[
    ("a0", 841.0, 1189.0),
    ("a1", 594.0, 841.0),
    ("a2", 420.0, 594.0),
    ("a3", 297.0, 420.0),
    ("a4", 210.0, 297.0),
    ("a5", 148.0, 210.0),
    ("a6", 105.0, 148.0),
    ("a7", 74.0, 105.0),
    ("a8", 52.0, 74.0),
    ("b4", 250.0, 353.0),
    ("b5", 176.0, 250.0),
    ("b6", 125.0, 176.0),
    ("c4", 229.0, 324.0),
    ("c5", 162.0, 229.0),
    ("c6", 114.0, 162.0),
    ("dl", 110.0, 220.0),
    ("us-letter", 215.9, 279.4),
    ("letter", 215.9, 279.4),
    ("us-legal", 215.9, 355.6),
    ("legal", 215.9, 355.6),
    ("us-tabloid", 279.4, 431.8),
    ("us-executive", 184.15, 266.7),
    ("presentation-16-9", 297.0, 167.0625),
    ("presentation-4-3", 280.0, 210.0),
];

/// The names of the known paper sizes.
pub fn paper_names() -> Vec<&'static str> {
    PAPERS.iter().map(|(n, _, _)| *n).collect()
}

/// The size of a named paper in points.
pub fn paper_size(name: &str) -> Option<Size> {
    let lower = name.to_ascii_lowercase().replace('_', "-");
    PAPERS
        .iter()
        .find(|(n, _, _)| *n == lower)
        .map(|(_, w, h)| Size::new(w * PT_PER_MM, h * PT_PER_MM))
}

/// The largest page side, in points (5 metres).
const MAX_PAGE_SIDE: Abs = 14_173.0;

struct ResolvedPage {
    size: Size,
    auto_height: bool,
    margin: Sides<Abs>,
    two_sided: bool,
    binding_right: bool,
}

/// The page setup in force: each property from where it was last given.
macro_rules! setup_in_force {
    ($($field:ident: $ty:ty),* $(,)?) => {
        #[derive(Clone, Copy)]
        struct Setup<'a> {
            /// The margins, side by side from where each was last given.
            margin: model::Margin,
            $($field: &'a $ty,)*
        }

        impl<'a> Setup<'a> {
            fn of(s: &'a PageSetup) -> Self {
                Self { margin: s.margin, $($field: &s.$field,)* }
            }

            /// The setup after a change.
            fn changed(mut self, by: &'a model::PageChange) -> Self {
                if by.has("paper") {
                    // A new paper is not bound to the old size.
                    self.width = &by.setup.width;
                    self.height = &by.setup.height;
                }
                if by.has("margin") {
                    self.margin = self.margin.changed(&by.setup.margin);
                }
                $(if by.has(stringify!($field)) { self.$field = &by.setup.$field; })*
                self
            }
        }

        #[cfg(test)]
        const SETUP_FIELDS: &[&str] = &["margin", $(stringify!($field)),*];
    };
}

setup_in_force! {
    paper: Option<String>,
    width: Option<crate::geom::Length>,
    height: Option<Sizing>,
    landscape: bool,
    binding: Binding,
    columns: usize,
    column_gutter: crate::geom::Rel,
    fill: model::Fill,
    header: Option<model::Content>,
    footer: Option<model::Content>,
    header_ascent: crate::geom::Rel,
    footer_descent: crate::geom::Rel,
    numbering: Option<String>,
    number_align: Align,
    background: Option<model::Content>,
    foreground: Option<model::Content>,
    watermark: Option<model::Watermark>,
}

fn resolve_page(setup: &Setup, style: &Style, engine: &mut Engine) -> ResolvedPage {
    let mut size = match setup.paper {
        Some(name) => paper_size(name).unwrap_or_else(|| {
            let names = paper_names();
            let hint = crate::decode::closest(name, names.iter().copied())
                .map(|c| format!("; did you mean \"{c}\"?"))
                .unwrap_or_default();
            engine.warn(format!(
                "the paper \"{name}\" is not known{hint}; a4 is used"
            ));
            Size::new(210.0 * PT_PER_MM, 297.0 * PT_PER_MM)
        }),
        None => Size::new(210.0 * PT_PER_MM, 297.0 * PT_PER_MM),
    };
    if let Some(w) = setup.width {
        size.w = w.at(style.size);
    }
    let mut auto_height = false;
    match setup.height {
        Some(Sizing::Rel(rel)) => size.h = rel.resolve(style.size, size.h),
        Some(Sizing::Auto) => auto_height = true,
        _ => {}
    }
    if *setup.landscape && size.w < size.h {
        std::mem::swap(&mut size.w, &mut size.h);
    }
    size.w = size.w.clamp(1.0, MAX_PAGE_SIDE);
    size.h = size.h.clamp(1.0, MAX_PAGE_SIDE);
    let auto = 2.5 / 21.0 * size.w.min(size.h);
    let m = &setup.margin.sides;
    let side = |v: Option<crate::geom::Rel>, base: Abs| {
        v.map_or(auto, |r| r.resolve(style.size, base)).max(0.0)
    };
    let mut margin = Sides {
        left: side(m.left, size.w),
        top: side(m.top, size.h),
        right: side(m.right, size.w),
        bottom: side(m.bottom, size.h),
    };
    // Margins that leave no room are a mistake; keep a little.
    if margin.horizontal() > 0.0 && margin.horizontal() > size.w - 10.0 {
        let scale = (size.w - 10.0).max(0.0) / margin.horizontal();
        margin.left *= scale;
        margin.right *= scale;
        engine.warn("the left and right margins leave no room; they were reduced".into());
    }
    if !auto_height && margin.vertical() > 0.0 && margin.vertical() > size.h - 10.0 {
        let scale = (size.h - 10.0).max(0.0) / margin.vertical();
        margin.top *= scale;
        margin.bottom *= scale;
        engine.warn("the top and bottom margins leave no room; they were reduced".into());
    }
    let binding_right = match setup.binding {
        Binding::Auto => style.rtl(),
        Binding::Left => false,
        Binding::Right => true,
    };
    ResolvedPage {
        size,
        auto_height,
        margin,
        two_sided: setup.margin.two_sided,
        binding_right,
    }
}

/// The finished layout of a document.
#[derive(Debug, Clone)]
pub struct Layout {
    /// The pages.
    pub pages: Vec<Page>,
    /// The outline.
    pub outline: Vec<OutlineEntry>,
    /// The labels of the document.
    pub labels: BTreeSet<String>,
    /// Notes for the author.
    pub warnings: Vec<String>,
    /// How many times the document was laid out until page numbers settled.
    pub rounds: usize,
}

/// What can be said about the literature of a document without laying it out:
/// citations that lead nowhere, and sources that cannot be read.
pub fn check_literature(
    doc: &Document,
    files: &crate::image::Files,
    limits: &Limits,
) -> Vec<String> {
    let until = limits
        .max_time
        .and_then(|t| std::time::Instant::now().checked_add(t));
    let mut notes = Vec::new();
    match super::cites::Library::read(doc, files, &mut notes, until) {
        Ok(Some(library)) => library.check(doc, &mut notes),
        Ok(None) => {
            let mut cited = false;
            walk(&doc.content.0, &mut |n| cited |= matches!(n, Node::Cite(_)));
            if cited {
                notes.push(NO_SOURCES.into());
            }
        }
        Err(e) => notes.push(e.to_string()),
    }
    notes
}

/// Lays out a document. Deeply nested documents need a deep stack; the
/// functions of the crate root provide one.
pub fn layout_document(
    doc: &Document,
    fonts: &FontBook,
    files: &crate::image::Files,
    limits: &Limits,
) -> Result<Layout> {
    layout_document_for(doc, fonts, files, limits, false)
}

/// The same; `says_words` adds the text of the paragraphs as a whole.
pub fn layout_document_for(
    doc: &Document,
    fonts: &FontBook,
    files: &crate::image::Files,
    limits: &Limits,
    says_words: bool,
) -> Result<Layout> {
    if fonts.fonts().is_empty() {
        return Err(Error::Font("no fonts are available".into()));
    }
    // The time limit holds for the literature and all rounds together.
    let started = std::time::Instant::now();
    let until = limits.max_time.and_then(|t| started.checked_add(t));
    let mut notes = Vec::new();
    let library = super::cites::Library::read(doc, files, &mut notes, until)?;
    let mut info = analyze(
        doc,
        library
            .as_ref()
            .is_some_and(super::cites::Library::in_notes),
        None,
    );
    if let Some(library) = &library {
        let mut all = false;
        walk(&doc.content.0, &mut |n| {
            all |= matches!(n, Node::Bibliography(b) if b.all);
        });
        cite(doc, library, &mut info, all, until)?;
    }
    info.notes.extend(notes);
    drop(library);
    let info = info;
    let mut total = 1usize;
    let mut rounds = 0;
    let mut positions = Positions::default();
    loop {
        rounds += 1;
        let mut engine = Engine::new(fonts, files, limits, &info);
        engine.positions = Some(&positions);
        engine.started = started;
        engine.says_words = says_words;
        engine.page.total = total;
        engine.page.numbering = doc.page.numbering.clone();
        let mut pages = layout_pages(&mut engine, doc)?;
        // Page numbers that the text shows have to be those of this round.
        let now = if engine.used_positions {
            Positions {
                page: anchor_positions(&pages)
                    .into_iter()
                    .map(|(anchor, (page, _))| (anchor, page))
                    .collect(),
                numbers: pages
                    .iter()
                    .map(|p| (p.number, p.numbering.clone()))
                    .collect(),
            }
        } else {
            Positions::default()
        };
        let settled = (pages.len() == total || !engine.used_total) && now == positions;
        if settled || rounds >= limits.max_rounds {
            if !settled {
                engine.warn(
                    "the number of pages did not settle; page counts may be off by one".into(),
                );
            }
            finish_tiles(&mut engine, doc, &mut pages)?;
            engine.report_wishes();
            engine.report_missing();
            for note in super::unseen::notes(&pages) {
                engine.warn(note);
            }
            if !doc.pdf.flat_fields {
                for note in super::unseen::fields(&pages) {
                    engine.warn(note);
                }
            }
            let mut warnings = std::mem::take(&mut engine.warnings);
            for note in info.notes.iter().take(20) {
                if !warnings.contains(note) {
                    warnings.push(note.clone());
                }
            }
            return Ok(Layout {
                pages,
                outline: info.outline,
                labels: info.labels,
                warnings,
                rounds,
            });
        }
        drop(engine);
        positions = now;
        total = pages.len();
    }
}

/// Lays out the content of the tiles things are painted with.
fn finish_tiles(engine: &mut Engine, doc: &Document, pages: &mut [Page]) -> Result<()> {
    use crate::paint::{Paint, Tile};
    use std::collections::hash_map::Entry;
    let mut style = Rc::new(Style::default()).apply(&doc.style);
    // Text painted with a tile cannot be painted so within that tile.
    if matches!(style.color, Paint::Tile(..)) {
        style = style.with(|s| s.color = Style::default().color);
    }
    // By the address of what was read; the document holds it.
    let mut done: HashMap<usize, Paint> = HashMap::new();
    let mut failed = Ok(());
    let mut change = |paint: &mut Paint| {
        let Paint::Tile(tile, area) = paint else {
            return;
        };
        if failed.is_err() {
            return;
        }
        let key = Arc::as_ptr(tile) as usize;
        let found = match done.entry(key) {
            Entry::Occupied(found) => found.get().clone(),
            Entry::Vacant(place) => {
                let made = match tile_frame(engine, tile, &style) {
                    Ok(Some(frame)) => Paint::Tile(
                        Arc::new(Tile {
                            frame: Some(frame),
                            ..(**tile).clone()
                        }),
                        None,
                    ),
                    Ok(None) => Paint::Solid(paint_nothing()),
                    Err(e) => {
                        failed = Err(e);
                        return;
                    }
                };
                place.insert(made).clone()
            }
        };
        let area = *area;
        *paint = found;
        if let Paint::Tile(_, to) = paint {
            *to = area;
        }
    };
    for page in pages {
        page.frame.paints(&mut change);
        if let Some(fill) = &mut page.fill {
            change(fill);
        }
    }
    failed
}

fn paint_nothing() -> crate::geom::Color {
    crate::geom::Color::Luma(1.0, 0.0)
}

/// The piece that is repeated, its gap included. `None` if it has no size.
fn tile_frame(
    engine: &mut Engine,
    tile: &crate::paint::Tile,
    style: &Rc<Style>,
) -> Result<Option<Frame>> {
    let (width, height) = tile.size;
    let regions = Regions {
        expand: width.is_some(),
        ..Regions::unbounded(width.unwrap_or(f64::INFINITY))
    };
    // The height of text is that of its whole line, so that nothing of it
    // is cut off.
    let style = &style.with(|s| {
        s.top_edge = model::TopEdge::Ascender;
        s.bottom_edge = model::BottomEdge::Descender;
    });
    let frames = layout_flow(engine, &tile.content.0, style, regions)?;
    let Some(mut inner) = frames.into_iter().next() else {
        return Ok(None);
    };
    inner.strip();
    inner.size.w = width.unwrap_or(inner.size.w);
    inner.size.h = height.unwrap_or(inner.size.h);
    let size = Size::new(inner.size.w + tile.gap, inner.size.h + tile.gap);
    let fits = |v: f64| (0.5..=20_000.0).contains(&v);
    if !fits(size.w) || !fits(size.h) {
        engine.warn("the content of a tile has no size, or is too large; it is left out".into());
        return Ok(None);
    }
    inner.size = size;
    inner.clip(
        &crate::geom::Sides::splat(None),
        crate::geom::Sides::splat(0.0),
        crate::geom::Corners::splat(0.0),
    );
    Ok(Some(inner))
}

/// The measures of a page setup.
struct Geometry {
    rp: ResolvedPage,
    columns: usize,
    gutter: Abs,
    body_w: Abs,
    col_w: Abs,
    body_h: Abs,
}

impl Geometry {
    fn new(setup: &Setup, base: &Style, engine: &mut Engine) -> Self {
        let rp = resolve_page(setup, base, engine);
        let columns = (*setup.columns).clamp(1, 16);
        let body_w = rp.size.w - rp.margin.horizontal();
        let gutter = setup.column_gutter.resolve(base.size, body_w).max(0.0);
        let col_w = ((body_w - gutter * (columns - 1) as f64) / columns as f64).max(1.0);
        engine.beside = match columns {
            // Inside and outside may swap.
            1 => rp.margin.left.min(rp.margin.right),
            _ => 0.0,
        };
        let body_h = if rp.auto_height {
            f64::INFINITY
        } else {
            rp.size.h - rp.margin.vertical()
        };
        Self {
            rp,
            columns,
            gutter,
            body_w,
            col_w,
            body_h,
        }
    }
}

/// A page whose text is set: its columns and the setup it follows.
struct Sheet<'a> {
    /// What the columns are, for output that arranges them itself.
    area: Option<crate::frame::Tag>,
    columns: Vec<Frame>,
    /// Content that floats over all columns.
    wide: Vec<super::flow::Wide>,
    setup: Setup<'a>,
    geometry: Rc<Geometry>,
    /// The number it gets instead of counting on.
    restart: Option<usize>,
}

fn layout_pages(engine: &mut Engine, doc: &Document) -> Result<Vec<Page>> {
    let base = Rc::new(Style::default()).apply(&doc.style);
    // Split the content at page breaks.
    let nodes = &doc.content.0;
    let mut runs: Vec<(&[Node], Option<&model::Pagebreak>)> = Vec::new();
    let mut start = 0;
    for (i, node) in nodes.iter().enumerate() {
        if let Node::Pagebreak(pb) = node {
            runs.push((&nodes[start..i], Some(pb)));
            start = i + 1;
        }
    }
    runs.push((&nodes[start..], None));

    let mut setup = Setup::of(&doc.page);
    let mut geometry = Rc::new(Geometry::new(&setup, &base, engine));
    // The number the next page is given, if it does not just count on.
    let mut restart: Option<usize> = None;
    let mut page_columns: Vec<Sheet> = Vec::new();
    let run_count = runs.len();
    // Marks between two breaks, the second of them weak: they make no page
    // of their own but go with what follows.
    let mut carried: Vec<&[Node]> = Vec::new();
    for (ri, (run, brk)) in runs.into_iter().enumerate() {
        engine.tick()?;
        let is_last = ri + 1 == run_count;
        let weak = brk.is_some_and(|b| b.weak);
        let empty = run.is_empty() && carried.is_empty();
        let unseen = !empty && run.iter().all(super::flow::invisible);
        let carry = unseen && weak;
        // Marks at the very end belong to the last page.
        let trailing = unseen && is_last && !page_columns.is_empty();
        if !run.is_empty() {
            carried.push(run);
        }
        // The run after the last break and runs ended by a weak break make
        // no page when they are empty.
        let skip = carry || trailing || empty && (weak || (is_last && !page_columns.is_empty()));
        let joined;
        let run: &[Node] = if carry {
            &[]
        } else {
            match std::mem::take(&mut carried).as_slice() {
                [] => &[],
                [one] => one,
                parts => {
                    joined = parts.concat();
                    joined.as_slice()
                }
            }
        };
        if trailing {
            let mut found = Vec::new();
            for node in run {
                super::flow::anchors_of(engine.info, node, &mut found);
            }
            let last = page_columns
                .iter_mut()
                .rev()
                .find_map(|sheet| sheet.columns.last_mut());
            if let Some(frame) = last {
                for anchor in found {
                    frame.push(Point::ZERO, Item::Anchor(anchor));
                }
            }
        }
        if !skip {
            let g = &geometry;
            let regions = Regions {
                width: g.col_w,
                height: g.body_h,
                full: g.body_h,
                ahead: super::Ahead::default(),
                more: !g.rp.auto_height,
                rest: g.body_h,
                can_break: !g.rp.auto_height,
                fresh: true,
                expand: true,
            };
            let columns = (g.columns, g.body_w);
            let (frames, mut wide) =
                super::flow::layout_body_flow(engine, run, &base, regions, columns)?;
            let mut frames = frames.into_iter().peekable();
            let mut page = 0;
            while frames.peek().is_some() {
                let here = wide.extract_if(.., |w| w.page == page).collect();
                page += 1;
                page_columns.push(Sheet {
                    area: None,
                    columns: frames.by_ref().take(g.columns).collect(),
                    wide: here,
                    setup,
                    geometry: geometry.clone(),
                    restart: restart.take(),
                });
                if page_columns.len() > engine.limits.max_pages {
                    return Err(Error::Limit(format!(
                        "the document has more than {} pages",
                        engine.limits.max_pages
                    )));
                }
            }
            if engine.says_words && g.columns > 1 {
                let area = crate::frame::Area::Columns {
                    count: g.columns,
                    width: g.col_w,
                    gap: g.gutter,
                    long: page > 1,
                };
                let tag = engine.tag(crate::frame::Role::Area(area.into())).pop();
                for sheet in page_columns.iter_mut().rev().take(page) {
                    sheet.area.clone_from(&tag);
                }
            }
        }
        if let Some(pb) = brk {
            // The next page is number len + 1.
            let next_is_odd = (page_columns.len() + 1) % 2 == 1;
            let need_blank = match pb.to {
                Parity::Any => false,
                Parity::Odd => !next_is_odd,
                Parity::Even => next_is_odd,
            };
            if need_blank && !page_columns.is_empty() {
                page_columns.push(Sheet {
                    area: None,
                    columns: Vec::new(),
                    wide: Vec::new(),
                    setup,
                    geometry: geometry.clone(),
                    restart: None,
                });
            }
            if let Some(n) = pb.number {
                restart = Some(n as usize);
            }
            if let Some(change) = &pb.page {
                setup = setup.changed(change);
                geometry = Rc::new(Geometry::new(&setup, &base, engine));
            }
        }
    }
    if page_columns.is_empty() {
        page_columns.push(Sheet {
            area: None,
            columns: Vec::new(),
            wide: Vec::new(),
            setup,
            geometry,
            restart,
        });
    }

    let count = page_columns.len();
    let mut pages = Vec::with_capacity(count);
    let mut number = 0usize;
    let mut lines = Lines::default();
    for (i, sheet) in page_columns.into_iter().enumerate() {
        engine.tick()?;
        let Sheet {
            area,
            columns: cols,
            wide,
            setup,
            geometry,
            restart,
        } = sheet;
        let Geometry {
            rp,
            columns,
            gutter,
            body_w,
            col_w,
            ..
        } = &*geometry;
        let (columns, gutter, body_w, col_w) = (*columns, *gutter, *body_w, *col_w);
        number = restart.unwrap_or(number + 1);
        engine.page = PageCx {
            place: i + 1,
            number,
            total: engine.page.total,
            numbering: setup.numbering.clone(),
        };
        // Inside and outside margins swap on every other page.
        let mut margin = rp.margin;
        if rp.two_sided {
            let odd = (i + 1) % 2 == 1;
            let inside_left = odd != rp.binding_right;
            if !inside_left {
                std::mem::swap(&mut margin.left, &mut margin.right);
            }
        }
        let (above, below) = super::flow::Wide::heights(wide.iter());
        let content_h = cols.iter().map(|f| f.size.h).fold(0.0, f64::max) + above + below;
        let page_h = if rp.auto_height {
            (content_h + margin.vertical()).clamp(1.0, MAX_PAGE_SIDE)
        } else {
            rp.size.h
        };
        let size = Size::new(rp.size.w, page_h);
        let mut frame = Frame::new(size);

        if let Some(bg) = setup.background {
            let f = layout_marginal(engine, &bg.0, &base, size, VAlign::Top, ArtifactKind::Page)?;
            frame.push_frame(Point::ZERO, f);
        }
        let mark = match setup.watermark {
            Some(mark) => Some((mark.0.front, watermark(engine, &mark.0, &base, size)?)),
            None => None,
        };
        if let Some((false, mark)) = &mark {
            frame.push_frame(Point::ZERO, mark.clone());
        }
        let body = Size::new(body_w, page_h - margin.vertical());
        let corner = Point::new(margin.left, margin.top);
        lines.on_page = 0;
        // The numbers of the lines come after all columns, so that they do
        // not interrupt the text for those who copy it.
        let mut beside = Vec::new();
        let mut under = None;
        for bottom in [false, true] {
            let mut around = Frame::new(body);
            super::flow::Wide::draw(wide.iter(), body, Point::ZERO, bottom, &mut around);
            if around.items.is_empty() {
                continue;
            }
            if bottom {
                under = Some(around.clone());
            } else {
                beside.extend(
                    lines
                        .number(engine, &around, &base, rp.size.w, false)?
                        .map(|f| (corner, f)),
                );
            }
            frame.push_frame(corner, around);
        }
        for (c, mut col) in cols.into_iter().enumerate() {
            let last = columns > 1 && c + 1 == columns;
            let numbers = lines.number(engine, &col, &base, rp.size.w, last)?;
            let x = if base.rtl() {
                margin.left + (columns - 1 - c) as f64 * (col_w + gutter)
            } else {
                margin.left + c as f64 * (col_w + gutter)
            };
            let at = Point::new(x, margin.top + above);
            beside.extend(numbers.map(|f| (at, f)));
            if let Some(tag) = &area {
                col.tag(vec![tag.clone()]);
            }
            frame.push_frame(at, col);
        }
        if let Some(under) = under {
            beside.extend(
                lines
                    .number(engine, &under, &base, rp.size.w, false)?
                    .map(|f| (corner, f)),
            );
        }
        for (at, numbers) in beside {
            frame.push_frame(at, numbers);
        }
        if let Some(header) = setup.header {
            let ascent = setup.header_ascent.resolve(base.size, margin.top);
            let area = Size::new(body_w, (margin.top - ascent).max(0.0));
            let f = layout_marginal(
                engine,
                &header.0,
                &base,
                area,
                VAlign::Bottom,
                ArtifactKind::Header,
            )?;
            frame.push_frame(Point::new(margin.left, 0.0), f);
        }
        let descent = setup.footer_descent.resolve(base.size, margin.bottom);
        let footer_area = Size::new(body_w, (margin.bottom - descent).max(0.0));
        let footer_pos = Point::new(margin.left, page_h - margin.bottom + descent);
        if let Some(footer) = setup.footer {
            let f = layout_marginal(
                engine,
                &footer.0,
                &base,
                footer_area,
                VAlign::Top,
                ArtifactKind::Footer,
            )?;
            frame.push_frame(footer_pos, f);
        } else if setup.numbering.is_some() {
            // A page number where the setup asks for it; centred at the
            // bottom by default.
            let Align { h, v } = *setup.number_align;
            let st = base.with(|s| s.align = h.unwrap_or(HAlign::Center));
            let number = [Node::PageNumber(model::PageNumber::default())];
            if v == Some(VAlign::Top) {
                let ascent = setup.header_ascent.resolve(base.size, margin.top);
                let area = Size::new(body_w, (margin.top - ascent).max(0.0));
                let f = layout_marginal(
                    engine,
                    &number,
                    &st,
                    area,
                    VAlign::Bottom,
                    ArtifactKind::Header,
                )?;
                frame.push_frame(Point::new(margin.left, 0.0), f);
            } else {
                let f = layout_marginal(
                    engine,
                    &number,
                    &st,
                    footer_area,
                    VAlign::Top,
                    ArtifactKind::Footer,
                )?;
                frame.push_frame(footer_pos, f);
            }
        }
        if let Some(fg) = setup.foreground {
            let f = layout_marginal(engine, &fg.0, &base, size, VAlign::Top, ArtifactKind::Page)?;
            frame.push_frame(Point::ZERO, f);
        }
        if let Some((true, mark)) = mark {
            frame.push_frame(Point::ZERO, mark);
        }
        // The label is the page's own number, without the total.
        let label = setup.numbering.as_deref().map(|pattern| {
            Numbering::parse(pattern).map_or_else(
                || number.to_string(),
                |n| n.first_alone().apply(&[number as u64]),
            )
        });
        pages.push(Page {
            frame,
            number,
            numbering: setup.numbering.clone(),
            fill: match setup.fill {
                model::Fill::Paint(p) => Some(p.clone()),
                _ => None,
            },
            label,
        });
    }
    Ok(pages)
}

/// Counts the lines of text that show their number.
#[derive(Default)]
struct Lines {
    seen: u64,
    on_page: u64,
}

impl Lines {
    /// The numbers of the lines in a column, to be set beside it.
    fn number(
        &mut self,
        engine: &mut Engine,
        column: &Frame,
        base: &Rc<Style>,
        page_width: Abs,
        last_of_several: bool,
    ) -> Result<Option<Frame>> {
        fn find(
            frame: &Frame,
            to: Transform,
            out: &mut Vec<(Abs, Abs, f64, Arc<model::LineNumbers>)>,
            depth: usize,
        ) {
            if depth > 512 {
                return;
            }
            for (pos, item) in &frame.items {
                match item {
                    Item::Line(numbers, height) => {
                        let (y, top) = (
                            to.apply(*pos).y,
                            to.apply(Point::new(pos.x, pos.y - height)).y,
                        );
                        // However the line is turned.
                        let scale = (to.sx * to.sy - to.kx * to.ky).abs().sqrt();
                        out.push((y, (y - top).abs(), scale, numbers.clone()));
                    }
                    // The headings of a table that come again on the next
                    // page are counted once.
                    Item::Group(g)
                        if g.tags.iter().any(|t| matches!(t.role, Role::Artifact(_))) => {}
                    Item::Group(g) => {
                        let local = Transform::translate(pos.x, pos.y).pre_concat(g.transform);
                        find(&g.frame, to.pre_concat(local), out, depth + 1);
                    }
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        find(column, Transform::IDENTITY, &mut found, 0);
        if found.is_empty() {
            return Ok(None);
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let rtl = base.rtl();
        let mut set: Vec<(Abs, Arc<model::LineNumbers>, Frame)> = Vec::new();
        let mut before = f64::NEG_INFINITY;
        for (y, height, scale, numbers) in found {
            engine.tick()?;
            // Lines beside each other, as in a table, share one number: the
            // letters of one reach well above the baseline of the other.
            if y - height / 2.0 <= before + 1e-6 {
                continue;
            }
            before = y;
            self.seen += 1;
            self.on_page += 1;
            let n = match numbers.count {
                model::LineCount::Document => self.seen,
                model::LineCount::Page => self.on_page,
            };
            let text = match Numbering::parse(&numbers.pattern) {
                Some(pattern) => pattern.apply(&[n]),
                None => {
                    engine.warn("the pattern for the numbers of lines has no number in it".into());
                    n.to_string()
                }
            };
            let style = base.apply(&numbers.style).with(|s| {
                s.line_numbers = None;
                s.first_line_indent = crate::geom::Length::ZERO;
                s.hanging_indent = crate::geom::Length::ZERO;
                // Beside lines that were made smaller to fit.
                if scale < 0.999 {
                    s.size *= scale.max(0.01);
                }
            });
            let frame = super::inline::layout_par(
                engine,
                &[Node::Text(text)],
                &style,
                f64::INFINITY,
                false,
                false,
            )?
            .into_iter()
            .next()
            .unwrap_or_default();
            if n.is_multiple_of(u64::from(numbers.every.max(1))) {
                engine.spend(frame.weight())?;
                set.push((y, numbers, frame));
            }
        }
        let widest = set.iter().map(|(_, _, f)| f.size.w).fold(0.0, f64::max);
        let mut beside = Frame::new(column.size);
        for (y, numbers, frame) in set {
            let on_right = match numbers.side {
                None => last_of_several != rtl,
                Some(side) => side.factor(rtl) == 1.0,
            };
            let usual = (0.026 * page_width).clamp(0.75 * base.size, 2.5 * base.size);
            let distance = numbers.distance.map_or(usual, |d| base.abs(d));
            let x = if on_right {
                column.size.w + distance
            } else {
                -widest - distance
            };
            let align = numbers
                .align
                .map_or(if on_right { 0.0 } else { 1.0 }, |a| a.factor(rtl));
            let shift = (widest - frame.size.w) * align;
            beside.push_frame(Point::new(x + shift, y - frame.baseline()), frame);
        }
        beside.tag(engine.tag(Role::Artifact(ArtifactKind::Page)));
        Ok(Some(beside))
    }
}

/// Words that lie across a page, as large as there is room.
fn watermark(
    engine: &mut Engine,
    mark: &model::WatermarkParts,
    base: &Rc<Style>,
    page: Size,
) -> Result<Frame> {
    let mut style = base.with(|s| {
        s.weight = 700;
        // Over the content it has to let that through; behind it, plain grey
        // also suits files that know no transparency.
        s.color = crate::paint::Paint::Solid(if mark.front {
            crate::geom::Color::Luma(0.0, 0.14)
        } else {
            crate::geom::Color::Luma(0.87, 1.0)
        });
        s.align = HAlign::Center;
        if mark.style.size.is_none() {
            s.size = 100.0;
        }
    });
    style = style.apply(&mark.style);
    let nodes = [Node::Par(Box::new(model::Par {
        text: mark.text.clone(),
        ..model::Par::default()
    }))];
    let inner = engine
        .nested(|e| layout_flow(e, &nodes, &style, Regions::unbounded(f64::INFINITY)))?
        .into_iter()
        .next()
        .unwrap_or_default();
    engine.spend(inner.weight())?;
    let Size { w, h } = inner.size;
    let angle = mark.angle.map_or_else(
        || -(page.h / page.w).atan().to_degrees(),
        |a| a.0.rem_euclid(360.0),
    );
    let turn = Transform::rotate(crate::geom::Angle(angle));
    let (sin, cos) = (turn.ky.abs(), turn.sx.abs());
    let room = |have: f64, need: f64| {
        if need > 0.0 {
            mark.cover * have / need
        } else {
            1.0
        }
    };
    let scale = if mark.style.size.is_some() {
        1.0
    } else {
        room(page.w, w * cos + h * sin).min(room(page.h, w * sin + h * cos))
    };
    let mut turned = Frame::new(page);
    turned.push_frame(Point::ZERO, inner);
    turned.transform(
        Transform::translate(page.w / 2.0, page.h / 2.0)
            .pre_concat(turn)
            .pre_concat(Transform::scale(scale, scale))
            .pre_concat(Transform::translate(-w / 2.0, -h / 2.0)),
    );
    let mut frame = Frame::new(page);
    frame.push_frame(Point::ZERO, turned);
    let tags = engine.tag(Role::Artifact(ArtifactKind::Page));
    frame.tag(tags);
    Ok(frame)
}

/// Lays out a header, footer, background or foreground into its area. The
/// frame returned has the size of the area.
fn layout_marginal(
    engine: &mut Engine,
    nodes: &[Node],
    style: &Rc<Style>,
    area: Size,
    valign: VAlign,
    kind: ArtifactKind,
) -> Result<Frame> {
    // Its height is known, so that content can stand in the middle or at the
    // foot of it.
    let regions = if area.h > 0.0 {
        Regions::one(area.w, area.h)
    } else {
        Regions::unbounded(area.w)
    };
    let inner = engine
        .nested(|e| layout_flow(e, nodes, style, regions))?
        .into_iter()
        .next()
        .unwrap_or_default();
    // It is there once for every page.
    engine.spend(inner.weight())?;
    let mut frame = Frame::new(area);
    let y = (area.h - inner.size.h) * valign.factor();
    frame.push_frame(Point::new(0.0, y), inner);
    let tags = engine.tag(Role::Artifact(kind));
    frame.tag(tags);
    Ok(frame)
}

/// Finds where every anchor sits: page index and position on the page.
pub fn anchor_positions(pages: &[Page]) -> HashMap<Arc<str>, (usize, Point)> {
    fn visit(
        frame: &Frame,
        to_page: Transform,
        page: usize,
        out: &mut HashMap<Arc<str>, (usize, Point)>,
        depth: usize,
    ) {
        if depth > 512 {
            return;
        }
        for (pos, item) in &frame.items {
            match item {
                Item::Anchor(name) => {
                    out.entry(name.clone())
                        .or_insert((page, to_page.apply(*pos)));
                }
                Item::Group(g) => {
                    let local = Transform::translate(pos.x, pos.y).pre_concat(g.transform);
                    visit(&g.frame, to_page.pre_concat(local), page, out, depth + 1);
                }
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    for (i, page) in pages.iter().enumerate() {
        visit(&page.frame, Transform::IDENTITY, i, &mut out, 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Object;

    /// A property added to the page setup has to take part in changes of it.
    #[test]
    fn every_property_of_the_setup_can_change() {
        let mut names = Vec::new();
        PageSetup::field_names(&mut names);
        names.sort_unstable();
        let mut known = SETUP_FIELDS.to_vec();
        known.sort_unstable();
        assert_eq!(names, known);
    }
}
