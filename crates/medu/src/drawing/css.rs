//! What drawings need of CSS: rules with simple selectors, lengths, colours.

use std::rc::Rc;

use roxmltree::Node;

use crate::geom::{Angle, Color, Size, Transform};
use crate::layout::Result;
use crate::values::{linear_to_srgb, srgb_to_linear};

/// The most rules of all style sheets of a drawing.
const MAX_RULES: usize = 5_000;
/// The most parts of one selector.
const MAX_PARTS: usize = 8;
/// How often one property is kept for an element or a rule. More than one is
/// kept because the last may be written in a way that is not understood.
const MAX_SAID: u8 = 8;
/// How many bytes of the attribute `class` are looked at.
const MAX_CLASSES: usize = 4096;

/// The properties that are read, sorted. All others are not kept.
const PROPERTIES: &[&str] = &[
    "alignment-baseline",
    "baseline-shift",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation-filters",
    "cx",
    "cy",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flood-color",
    "flood-opacity",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "height",
    "image-rendering",
    "isolation",
    "letter-spacing",
    "marker",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "mask-type",
    "mix-blend-mode",
    "opacity",
    "overflow",
    "paint-order",
    "r",
    "rx",
    "ry",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
    "text-decoration",
    "text-decoration-line",
    "transform",
    "transform-box",
    "transform-origin",
    "vector-effect",
    "visibility",
    "white-space",
    "width",
    "word-spacing",
    "writing-mode",
    "x",
    "y",
];

/// How a part of a selector stands to the one before it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Link {
    /// Anywhere within it.
    #[default]
    Within,
    /// Its child.
    Child,
    /// The element right after it.
    Next,
    /// An element after it with the same parent.
    After,
}

/// How the value of an attribute is compared.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Compare {
    Is,
    Begins,
    Ends,
    Contains,
    /// One of the words is it.
    Word,
    /// It, or it with a hyphen after it.
    Language,
}

/// One condition of a selector.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    Class(String),
    Id(String),
    Attribute(String, Option<(Compare, String)>),
    /// The place among the children: every `a`th from `b` on, counted from
    /// the end if `last` is set, and only those of its name if `named` is.
    Place {
        a: i64,
        b: i64,
        last: bool,
        named: bool,
    },
    Root,
    Not(Box<Part>),
    Never,
}

/// What one element has to be.
#[derive(Debug, Clone, Default, PartialEq)]
struct Part {
    name: Option<String>,
    tests: Vec<Test>,
    link: Link,
}

/// A declaration: the property, its value, and whether it is `!important`.
type Said = (&'static str, Rc<str>, bool);

#[derive(Debug, Clone)]
struct Rule {
    parts: Vec<Part>,
    weight: (usize, usize, usize),
    declarations: Rc<[Said]>,
}

/// The style sheets of a drawing.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    rules: Vec<Rule>,
    /// Whether something was left out that could change how the drawing looks.
    pub unknown: bool,
    /// Whether it brings fonts of its own.
    pub fonts: bool,
}

/// The values that hold for an element, the weightiest first.
pub type Values = Vec<(&'static str, Rc<str>)>;

/// Collects values and keeps only a few for each property.
struct Kept {
    values: Values,
    counts: [u8; PROPERTIES.len()],
}

impl Kept {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            counts: [0; PROPERTIES.len()],
        }
    }

    /// Whether there is room for one more of this property.
    fn room(&mut self, name: &str) -> bool {
        let count = PROPERTIES
            .binary_search(&name)
            .ok()
            .and_then(|i| self.counts.get_mut(i));
        count.is_some_and(|n| {
            *n += 1;
            let room = *n <= MAX_SAID;
            *n = (*n).min(MAX_SAID);
            room
        })
    }
}

/// Where the next of these signs stands outside of brackets and quotes.
fn outside(text: &str, sign: u8) -> Option<usize> {
    let (mut depth, mut quote) = (0_usize, None);
    for (i, b) in text.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (Some(_), _) => {}
            (None, b) if b == sign && depth == 0 => return Some(i),
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'(') => depth += 1,
            (None, b')') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

/// The parts of a text between signs that stand outside of brackets.
fn parts_at(text: &str, sign: u8) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let now = rest?;
        let at = outside(now, sign);
        rest = at.and_then(|i| now.get(i + 1..));
        Some(&now[..at.unwrap_or(now.len())])
    })
}

/// The known ones of declarations such as `fill: red; stroke: none`, with
/// whether they are `!important`; the last first.
fn declarations(text: &str) -> Vec<(&'static str, &str, bool)> {
    let mut all: Vec<(&'static str, &str, bool)> = parts_at(text, b';')
        .filter_map(|d| {
            let (name, value) = d.split_once(':')?;
            let name = name.trim();
            if name.len() > 40 {
                return None;
            }
            let name = name.to_ascii_lowercase();
            let name = PROPERTIES[PROPERTIES.binary_search(&name.as_str()).ok()?];
            let value = value.trim();
            let (value, important) = match value.rsplit_once('!') {
                Some((v, word)) if word.trim().eq_ignore_ascii_case("important") => {
                    (v.trim_end(), true)
                }
                _ => (value, false),
            };
            (!value.is_empty()).then_some((name, value, important))
        })
        .collect();
    all.reverse();
    let (mut usual, mut important) = (Kept::new(), Kept::new());
    all.retain(|(name, _, i)| if *i { &mut important } else { &mut usual }.room(name));
    all
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        match rest[at + 2..].find("*/") {
            Some(end) => rest = &rest[at + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    // Signs from the time when old browsers did not know style sheets.
    out.replace("<!--", "").replace("-->", "")
}

/// The place of the bracket that closes the block `text` begins within.
fn block_end(text: &str) -> usize {
    let mut depth = 0_usize;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return i,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()
}

/// Which children `2n+1`, `odd` or `3` mean: every `a`th from `b` on.
fn places(text: &str) -> Option<(i64, i64)> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(24)
        .collect::<String>()
        .to_ascii_lowercase();
    let small = |v: &str| {
        v.parse::<i64>()
            .ok()
            .filter(|v| v.unsigned_abs() <= 1_000_000)
    };
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some((a, b)) = text.split_once('n') else {
        return Some((0, small(&text)?));
    };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        _ => small(a)?,
    };
    Some((a, if b.is_empty() { 0 } else { small(b)? }))
}

/// Reads a selector. `unknown` is set if it has something that is not
/// understood and that does not merely wait for a hand or a mouse.
fn selector(text: &str, unknown: &mut bool) -> Option<Vec<Part>> {
    let mut parts = vec![Part::default()];
    let mut empty = true;
    let mut rest = text.trim();
    let name_of = |text: &str| -> usize {
        text.char_indices()
            .find(|(_, c)| !is_name(*c))
            .map_or(text.len(), |(i, _)| i)
    };
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() || matches!(c, '>' | '+' | '~') {
            rest = rest.trim_start();
            let link = match rest.as_bytes().first() {
                Some(b'>') => Link::Child,
                Some(b'+') => Link::Next,
                Some(b'~') => Link::After,
                _ => Link::Within,
            };
            if link != Link::Within {
                rest = rest[1..].trim_start();
            }
            if empty || parts.len() >= MAX_PARTS {
                return None;
            }
            parts.push(Part {
                link,
                ..Part::default()
            });
            empty = true;
            continue;
        }
        let part = parts.last_mut()?;
        let after = &rest[c.len_utf8()..];
        match c {
            '*' => rest = after,
            '.' | '#' => {
                let n = name_of(after);
                let name = after[..n].to_owned();
                part.tests.push(if n == 0 {
                    return None;
                } else if c == '.' {
                    Test::Class(name)
                } else {
                    Test::Id(name)
                });
                rest = &after[n..];
            }
            '[' => {
                let end = after.find(']')?;
                let inner = &after[..end];
                let (name, value) = match inner.split_once('=') {
                    Some((n, v)) => {
                        let n = n.trim_end();
                        let (n, how) = match n.as_bytes().last() {
                            Some(b'^') => (&n[..n.len() - 1], Compare::Begins),
                            Some(b'$') => (&n[..n.len() - 1], Compare::Ends),
                            Some(b'*') => (&n[..n.len() - 1], Compare::Contains),
                            Some(b'~') => (&n[..n.len() - 1], Compare::Word),
                            Some(b'|') => (&n[..n.len() - 1], Compare::Language),
                            _ => (n, Compare::Is),
                        };
                        let v = v.trim().trim_matches(['"', '\'']).to_owned();
                        (n.trim(), Some((how, v)))
                    }
                    None => (inner.trim(), None),
                };
                part.tests.push(if name.chars().all(is_name) {
                    Test::Attribute(name.to_owned(), value)
                } else {
                    *unknown = true;
                    Test::Never
                });
                rest = &after[end + 1..];
            }
            ':' => {
                let after = after.trim_start_matches(':');
                let n = name_of(after);
                let name = after[..n].to_ascii_lowercase();
                rest = &after[n..];
                let mut inside = "";
                if let Some(open) = rest.strip_prefix('(') {
                    let end = outside(open, b')')?;
                    inside = open[..end].trim();
                    rest = &open[end + 1..];
                }
                let at = |a, b, last, named| Test::Place { a, b, last, named };
                let nth =
                    |last, named| places(inside).map(|(a, b)| Test::Place { a, b, last, named });
                let test = match name.as_str() {
                    "first-child" => Some(at(0, 1, false, false)),
                    "last-child" => Some(at(0, 1, true, false)),
                    "first-of-type" => Some(at(0, 1, false, true)),
                    "last-of-type" => Some(at(0, 1, true, true)),
                    "nth-child" => nth(false, false),
                    "nth-last-child" => nth(true, false),
                    "nth-of-type" => nth(false, true),
                    "nth-last-of-type" => nth(true, true),
                    "only-child" => {
                        part.tests.push(at(0, 1, false, false));
                        Some(at(0, 1, true, false))
                    }
                    "root" => Some(Test::Root),
                    "not" if !inside.contains(":not") => {
                        let mut all = Vec::new();
                        for one in parts_at(inside, b',') {
                            match selector(one, unknown).as_deref() {
                                Some([one]) => all.push(Test::Not(Box::new(one.clone()))),
                                _ => all.push(Test::Never),
                            }
                        }
                        let known = !all.contains(&Test::Never);
                        part.tests.append(&mut all);
                        if !known {
                            *unknown = true;
                        }
                        empty = false;
                        continue;
                    }
                    "hover" | "focus" | "active" | "visited" | "target" | "focus-visible"
                    | "focus-within" | "link" | "before" | "after" | "selection" => {
                        Some(Test::Never)
                    }
                    _ => None,
                };
                part.tests.push(test.unwrap_or_else(|| {
                    *unknown = true;
                    Test::Never
                }));
            }
            _ if is_name(c) => {
                let n = name_of(rest);
                part.name = Some(rest[..n].to_owned());
                rest = &rest[n..];
            }
            _ => return None,
        }
        empty = false;
    }
    (!empty).then_some(parts)
}

/// How much the parts of a selector weigh: identifiers, other conditions and
/// names.
fn weight(parts: &[Part]) -> (usize, usize, usize) {
    let mut out = (0, 0, 0);
    for part in parts {
        out.2 += usize::from(part.name.is_some());
        for test in &part.tests {
            match test {
                Test::Id(_) => out.0 += 1,
                Test::Not(inner) => {
                    let w = weight(std::slice::from_ref(inner));
                    out = (out.0 + w.0, out.1 + w.1, out.2 + w.2);
                }
                _ => out.1 += 1,
            }
        }
    }
    out
}

/// Whether a question such as `screen and (min-width: 5cm)` is answered with
/// yes for a drawing in a document. `None` if it cannot be said.
fn is_shown(query: &str) -> Option<bool> {
    let mut sure = true;
    for one in query.split(',') {
        let one = one.trim().to_ascii_lowercase();
        let one = one.strip_prefix("only ").unwrap_or(&one);
        let mut all = Some(true);
        for part in one.split(" and ") {
            let part: String = part.chars().filter(|c| !c.is_whitespace()).collect();
            match part.as_str() {
                "" | "all" | "screen" | "(prefers-color-scheme:light)" => {}
                "print"
                | "speech"
                | "(prefers-color-scheme:dark)"
                | "(prefers-reduced-motion:reduce)"
                | "(prefers-reduced-motion)"
                | "(prefers-contrast:more)"
                | "(forced-colors:active)" => {
                    all = Some(false);
                    break;
                }
                _ => all = None,
            }
        }
        match all {
            Some(true) => return Some(true),
            Some(false) => {}
            None => sure = false,
        }
    }
    sure.then_some(false)
}

impl Sheet {
    /// Adds the rules of a style sheet. What is not understood is left out.
    pub fn add(&mut self, text: &str) {
        self.block(&without_comments(text), 0);
        self.rules.sort_by_key(|r| r.weight);
    }

    fn block(&mut self, text: &str, depth: usize) {
        let mut rest = text.trim();
        while !rest.is_empty() {
            if self.rules.len() >= MAX_RULES {
                self.unknown = true;
                return;
            }
            if rest.starts_with('@') {
                // A rule such as @import ends with a semicolon, one such as
                // @media or @font-face with its block.
                let open = rest.find('{').unwrap_or(rest.len());
                let line = rest.find(';').unwrap_or(rest.len());
                let end = if open < line {
                    let body = &rest[open + 1..];
                    let end = block_end(body);
                    self.special(&rest[1..open], &body[..end], depth);
                    open + 1 + end
                } else {
                    self.unknown |= rest.starts_with("@import");
                    line
                };
                rest = rest.get(end + 1..).unwrap_or("").trim_start();
                continue;
            }
            let Some(open) = rest.find('{') else { break };
            let body = &rest[open + 1..];
            let end = block_end(body);
            let found: Rc<[Said]> = declarations(&body[..end])
                .into_iter()
                .map(|(n, v, i)| (n, v.into(), i))
                .collect();
            // A value kept under a name of one's own is not looked up.
            self.unknown |= found.iter().any(|(_, v, _)| super::filled_in(v).is_empty());
            if !found.is_empty() {
                for one in parts_at(&rest[..open], b',') {
                    let Some(parts) = selector(one, &mut self.unknown) else {
                        self.unknown = true;
                        continue;
                    };
                    if self.rules.len() < MAX_RULES {
                        self.rules.push(Rule {
                            weight: weight(&parts),
                            parts,
                            declarations: found.clone(),
                        });
                    }
                }
            }
            rest = body.get(end + 1..).unwrap_or("").trim_start();
        }
    }

    /// A rule that begins with an `@`, and its block.
    fn special(&mut self, head: &str, body: &str, depth: usize) {
        let (name, query) = head
            .split_once(|c: char| c.is_whitespace() || c == '(')
            .map_or((head, ""), |(name, _)| (name, &head[name.len()..]));
        match name.trim().to_ascii_lowercase().as_str() {
            "media" if depth < 4 => match is_shown(query) {
                Some(true) => self.block(body, depth + 1),
                Some(false) => {}
                None => self.unknown = true,
            },
            "layer" if depth < 4 => self.block(body, depth + 1),
            "font-face" => self.fonts = true,
            "keyframes" | "-webkit-keyframes" | "page" | "property" => {}
            _ => self.unknown = true,
        }
    }

    /// What holds for an element, from the rules and its attribute `style`,
    /// the weightiest first, and how much work it was to find out.
    pub fn of(&self, node: Node, work: &mut Work) -> Result<Values> {
        let mut out = Kept::new();
        let style = node.attribute("style").unwrap_or("");
        work.add(1 + style.len() / 64)?;
        let style = declarations(style);
        let mut fitting: Vec<&[Said]> = Vec::new();
        // Most rules ask for a class the element does not have, which is
        // faster to see in a sorted list.
        let mut classes: Vec<&str> = classes(node).collect();
        classes.sort_unstable();
        work.add(1 + classes.len() / 8)?;
        for rule in self.rules.iter().rev() {
            let class = rule.parts.last().and_then(|p| {
                p.tests.iter().find_map(|t| match t {
                    Test::Class(c) => Some(c.as_str()),
                    _ => None,
                })
            });
            work.add(1)?;
            if class.is_none_or(|c| classes.binary_search(&c).is_ok())
                && fits(&rule.parts, node, work)?
            {
                work.add(rule.declarations.len() / 16)?;
                fitting.push(&rule.declarations);
            }
        }
        for important in [true, false] {
            for (name, value, i) in &style {
                if *i == important && out.room(name) {
                    out.values.push((name, (*value).into()));
                }
            }
            for (name, value, i) in fitting.iter().copied().flatten() {
                if *i == important && out.room(name) {
                    out.values.push((name, value.clone()));
                }
            }
        }
        Ok(out.values)
    }
}

/// Counts the work of comparing and stops when the time is up.
pub struct Work<'e> {
    /// What knows how late it is.
    pub tick: &'e mut dyn FnMut(usize) -> Result<()>,
    /// The work that is not counted there yet.
    pub open: usize,
}

impl Work<'_> {
    fn add(&mut self, n: usize) -> Result<()> {
        self.open += n;
        let whole = self.open / 256;
        self.open %= 256;
        (self.tick)(whole)
    }
}

fn fits(parts: &[Part], node: Node, work: &mut Work) -> Result<bool> {
    let Some((last, before)) = parts.split_last() else {
        return Ok(true);
    };
    if !fits_one(last, node, work)? {
        return Ok(false);
    }
    let Some(next) = before.last() else {
        return Ok(true);
    };
    match last.link {
        Link::Child => match node.parent_element() {
            Some(p) => fits(before, p, work),
            None => Ok(false),
        },
        Link::Next => match node.prev_sibling_element() {
            Some(p) => fits(before, p, work),
            None => Ok(false),
        },
        // The nearest element that fits is enough unless something else is
        // asked for further up, which is tried for a few.
        link => {
            let mut left = if before.iter().skip(1).any(|p| p.link != Link::Within) {
                8
            } else {
                1
            };
            let mut at = node;
            while left > 0 {
                let above = if link == Link::After {
                    at.prev_sibling_element()
                } else {
                    at.parent_element()
                };
                let Some(above) = above else { break };
                at = above;
                if fits_one(next, at, work)? {
                    if fits(before, at, work)? {
                        return Ok(true);
                    }
                    left -= 1;
                }
            }
            Ok(false)
        }
    }
}

/// The classes of an element.
fn classes<'n>(node: Node<'n, '_>) -> impl Iterator<Item = &'n str> {
    let all = node.attribute("class").unwrap_or("");
    all[..all.floor_char_boundary(MAX_CLASSES)].split_ascii_whitespace()
}

fn fits_one(part: &Part, node: Node, work: &mut Work) -> Result<bool> {
    work.add(1)?;
    if part
        .name
        .as_ref()
        .is_some_and(|n| n != node.tag_name().name())
    {
        return Ok(false);
    }
    for test in &part.tests {
        work.add(1 + node.attributes().len() / 8)?;
        let holds = match test {
            Test::Class(c) => {
                let mut count = 0;
                let found = classes(node).any(|one| {
                    count += 1;
                    one == c
                });
                work.add(count / 8)?;
                found
            }
            Test::Id(id) => node.attribute("id") == Some(id),
            Test::Attribute(name, value) => match (node.attribute(name.as_str()), value) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(v), Some((how, w))) => {
                    work.add(v.len() / 64)?;
                    let empty = w.is_empty();
                    match how {
                        Compare::Is => v == w,
                        Compare::Begins => !empty && v.starts_with(w.as_str()),
                        Compare::Ends => !empty && v.ends_with(w.as_str()),
                        Compare::Contains => !empty && v.contains(w.as_str()),
                        Compare::Word => v.split_ascii_whitespace().any(|one| one == w),
                        Compare::Language => v
                            .strip_prefix(w.as_str())
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
                    }
                }
            },
            Test::Place { a, b, last, named } => {
                // Only as far as it matters.
                let most = if *a > 0 { i64::MAX } else { (*b).max(0) };
                let (mut place, mut at) = (1, node);
                while let Some(next) = if *last {
                    at.next_sibling_element()
                } else {
                    at.prev_sibling_element()
                } {
                    work.add(1)?;
                    at = next;
                    if !*named || next.tag_name() == node.tag_name() {
                        place += 1;
                    }
                    if place > most {
                        break;
                    }
                }
                let far = place - b;
                match a {
                    0 => far == 0,
                    a => far % a == 0 && far / a >= 0,
                }
            }
            Test::Root => node.parent_element().is_none(),
            Test::Not(inner) => !fits_one(inner, node, work)?,
            Test::Never => false,
        };
        if !holds {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A number at the start of a text, and what follows it.
pub fn number(text: &str) -> Option<(f64, &str)> {
    let text = text.trim_start();
    let b = text.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    let mut some = end > start;
    if b.get(end) == Some(&b'.') {
        let more = digits(end + 1);
        some |= more > end + 1;
        end = more;
    }
    if !some {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let more = digits(end + 1 + sign);
        if more > end + 1 + sign {
            end = more;
        }
    }
    let v: f64 = text[..end].parse().ok()?;
    (v.is_finite() && v.abs() <= 1.0e7).then_some((v, &text[end..]))
}

/// A list of numbers, with commas or spaces between them.
pub fn numbers(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((v, after)) = number(rest.trim_start_matches([',', ' ', '\t', '\n', '\r'])) {
        out.push(v);
        rest = after;
    }
    out
}

/// A length in the units of the drawing and what follows it. `em` is the font
/// size and `whole` what a percentage is taken of.
pub fn length_at(text: &str, em: f64, whole: f64) -> Option<(f64, &str)> {
    let (v, rest) = number(text)?;
    if let Some(rest) = rest.strip_prefix('%') {
        return Some((v / 100.0 * whole, rest));
    }
    let n = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    let by = match rest[..n].to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "q" => 96.0 / 101.6,
        "in" => 96.0,
        "em" => em,
        "ex" | "ch" => em / 2.0,
        "rem" => 16.0,
        _ => return None,
    };
    Some((v * by, &rest[n..]))
}

/// A single length.
pub fn length(text: &str, em: f64, whole: f64) -> Option<f64> {
    let (v, rest) = length_at(text, em, whole)?;
    (rest.trim().is_empty() && v.abs() <= 1.0e7).then_some(v)
}

/// A share written as a number or in percent, from 0 to 1.
pub fn share(text: &str) -> Option<f64> {
    let (v, rest) = number(text)?;
    let v = match rest.trim() {
        "" => v,
        "%" => v / 100.0,
        _ => return None,
    };
    Some(v.clamp(0.0, 1.0))
}

/// A list of transformations such as `translate(10 5) rotate(45)`. `None` if
/// one of them is not understood. Percentages are taken of `whole`.
pub fn transform(text: &str, em: f64, whole: Size) -> Option<Transform> {
    let mut all = Transform::IDENTITY;
    let mut rest = text.trim();
    let mut count = 0;
    while !rest.is_empty() && rest != "none" {
        count += 1;
        if count > 256 {
            return None;
        }
        let open = rest.find('(')?;
        let close = rest.find(')')?;
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let mut values: Vec<f64> = Vec::new();
        let mut inner = rest.get(open + 1..close)?.trim();
        while !inner.is_empty() {
            let (v, after) = number(inner)?;
            let n = after
                .bytes()
                .take_while(|b| b.is_ascii_alphabetic() || *b == b'%')
                .count();
            values.push(match &after[..n] {
                "" | "deg" => v,
                "rad" => v.to_degrees(),
                "grad" => v * 0.9,
                "turn" => v * 360.0,
                "%" if name.starts_with("scale") => v / 100.0,
                _ => {
                    let side = if name == "translateY" || !values.is_empty() {
                        whole.h
                    } else {
                        whole.w
                    };
                    length_at(inner, em, side)?.0
                }
            });
            inner = after[n..].trim_start_matches([',', ' ', '\t', '\n', '\r']);
        }
        rest = rest[close + 1..].trim_start_matches([',', ' ', '\t', '\n', '\r']);
        let v = |i: usize| values.get(i).copied();
        let turn = |a: f64| Transform::rotate(Angle(a));
        let one = match (name, values.len()) {
            ("matrix", 6) => Transform {
                sx: values[0],
                ky: values[1],
                kx: values[2],
                sy: values[3],
                tx: values[4],
                ty: values[5],
            },
            ("translate", 1 | 2) => Transform::translate(values[0], v(1).unwrap_or(0.0)),
            ("translateX", 1) => Transform::translate(values[0], 0.0),
            ("translateY", 1) => Transform::translate(0.0, values[0]),
            ("scale", 1 | 2) => Transform::scale(values[0], v(1).unwrap_or(values[0])),
            ("scaleX", 1) => Transform::scale(values[0], 1.0),
            ("scaleY", 1) => Transform::scale(1.0, values[0]),
            ("rotate", 1) => turn(values[0]),
            ("rotate", 3) => Transform::translate(values[1], values[2])
                .pre_concat(turn(values[0]))
                .pre_concat(Transform::translate(-values[1], -values[2])),
            ("skewX", 1) => Transform::skew(Angle(values[0]), Angle(0.0)),
            ("skewY", 1) => Transform::skew(Angle(0.0), Angle(values[0])),
            _ => return None,
        };
        all = all.pre_concat(one);
    }
    Some(all)
}

/// A colour as CSS writes it.
pub fn color(text: &str) -> Option<Color> {
    let text = text.trim();
    if let Some(inner) = function(text, "light-dark") {
        // A page is light.
        return color(parts_at(inner, b',').next()?);
    }
    if let Some(inner) = function(text, "color") {
        return in_space(inner);
    }
    if text.starts_with('#') || text.contains('(') {
        return crate::values::parse_color(text).ok();
    }
    let lower = text.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Color::Rgb(0.0, 0.0, 0.0, 0.0));
    }
    let lower = lower.replace("grey", "gray");
    NAMES
        .binary_search_by(|(n, _)| (*n).cmp(lower.as_str()))
        .ok()
        .map(|i| {
            let hex = NAMES[i].1;
            Color::rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
        })
}

/// A colour, or `current` where `currentColor` is written.
pub fn color_or(text: &str, current: Color) -> Option<Color> {
    if text.eq_ignore_ascii_case("currentcolor") {
        return Some(current);
    }
    color(text)
}

/// What stands in the brackets of a function with this name.
fn function<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let head = text.get(..name.len())?;
    let inner = text[name.len()..].strip_prefix('(')?.strip_suffix(')')?;
    head.eq_ignore_ascii_case(name).then_some(inner)
}

/// A colour such as `display-p3 1 0.5 0 / 50%`. One that a usual screen cannot
/// show becomes the nearest it can.
fn in_space(text: &str) -> Option<Color> {
    let (text, seen) = match text.split_once('/') {
        Some((text, seen)) => (text, share(seen)?),
        None => (text, 1.0),
    };
    let mut words = text.split_ascii_whitespace();
    let space = words.next()?.to_ascii_lowercase();
    let mut one = || match words.next()? {
        "none" => Some(0.0),
        word => share(word),
    };
    let c = [one()?, one()?, one()?];
    if words.next().is_some() {
        return None;
    }
    let [r, g, b] = match space.as_str() {
        "srgb" => c.map(|v| v as f32),
        "srgb-linear" => c.map(linear_to_srgb),
        "display-p3" => {
            let [r, g, b] = c.map(srgb_to_linear);
            [
                1.224_940_2 * r - 0.224_940_2 * g,
                1.042_057_2 * g - 0.042_057_2 * r,
                1.098_273_5 * b - 0.019_637_6 * r - 0.078_635_9 * g,
            ]
            .map(|v| linear_to_srgb(v.clamp(0.0, 1.0)))
        }
        _ => return None,
    };
    Some(Color::Rgb(r, g, b, seen as f32))
}

/// The names of colours in CSS, sorted.
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_known() {
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(color("DarkSlateGrey"), Some(Color::rgb8(0x2f, 0x4f, 0x4f)));
        assert_eq!(color(" #f00 "), Some(Color::rgb8(255, 0, 0)));
        assert_eq!(color("rgb(0, 100%, 0)"), Some(Color::rgb8(0, 255, 0)));
        assert_eq!(color("reddish"), None);
    }

    #[test]
    fn lengths_and_transformations() {
        assert_eq!(length("1in", 10.0, 0.0), Some(96.0));
        assert_eq!(length("1.5em", 10.0, 0.0), Some(15.0));
        assert_eq!(length("50%", 10.0, 80.0), Some(40.0));
        assert_eq!(length("5 5", 10.0, 80.0), None);
        assert_eq!(length("1e2", 10.0, 80.0), Some(100.0));
        assert_eq!(numbers("1,2 -3.5-4e1,"), [1.0, 2.0, -3.5, -40.0]);
        let whole = Size::new(50.0, 20.0);
        let t = transform("translate(50%, 50%)", 1.0, whole).expect("known");
        assert_eq!((t.tx, t.ty), (25.0, 10.0));
        let t = transform("translate(10,20)scale(2)", 1.0, whole).expect("known");
        assert_eq!((t.tx, t.ty, t.sx, t.sy), (10.0, 20.0, 2.0, 2.0));
        let t = transform("rotate(90 10 10)", 1.0, whole).expect("known");
        assert!((t.apply(crate::geom::Point::new(10.0, 0.0)).x - 20.0).abs() < 1e-9);
        assert!(
            transform("turn(5)", 1.0, whole).is_none() && transform("scale(", 1.0, whole).is_none()
        );
        assert!(transform(")(", 1.0, whole).is_none());
    }

    #[test]
    fn rules_find_their_elements() {
        let xml = roxmltree::Document::parse(
            "<svg><g class='a b'><rect id='r'/><rect class='c'/></g></svg>",
        )
        .expect("XML");
        let of = |css: &str, id: &str| {
            let mut sheet = Sheet::default();
            sheet.add(css);
            let is = |n: &Node| n.attribute("id") == Some(id) || n.attribute("class") == Some(id);
            let node = xml.descendants().find(is).expect("an element");
            let mut work = Work {
                tick: &mut |_| Ok(()),
                open: 0,
            };
            let found = sheet.of(node, &mut work).expect("in time");
            found
                .first()
                .map_or(String::new(), |v| v.1.as_ref().to_owned())
        };
        for (css, holds) in [
            ("g > :nth-child(2)", true),
            ("rect:nth-child(odd)", false),
            ("rect:nth-child(2n)", true),
            ("rect:nth-last-child(-n + 1)", true),
            ("rect:last-of-type", true),
            ("rect:first-child", false),
            ("rect + rect", true),
            ("#r ~ rect", true),
            ("g + rect", false),
            ("rect:not(#r)", true),
            ("rect:not(.c, .d)", false),
            ("[class^=c]", true),
            ("[class$='x']", false),
            ("g[class~=b] rect", true),
            (":root rect", true),
            ("rect:root", false),
            ("rect:hover", false),
        ] {
            let found = of(&format!("{css} {{ x: 7 }}"), "c");
            assert_eq!(found == "7", holds, "{css}");
        }
        assert_eq!(
            of("@media screen{rect{x:1}} @media print{rect{x:2}}", "r"),
            "1"
        );
        assert_eq!(of("rect{x:1 !important} #r{x:2}", "r"), "1");
        assert_eq!(of("rect{x:1} #r{x:2} .b rect{x:3}", "r"), "2");
        assert_eq!(
            of("/* } */ @media print{rect{x:9}} g > .c, p{x:4;;y}", "c"),
            "4"
        );
        assert_eq!(
            of("@import 'a'; svg > rect{x:1} rect:first-child{x:5}", "r"),
            "5"
        );
        assert_eq!(of("rect:hover{x:1} rect[id=r]{x:6} [", "r"), "6");
        for odd in [
            "",
            "{",
            "}",
            "a{",
            "@",
            "@x{",
            "..{}",
            "a>{}",
            "é{é:é}",
            "[=]{a:b}",
        ] {
            of(odd, "r");
        }
    }
}
