//! Writes the document as one HTML file whose text finds its own lines.
//!
//! What is a heading, a list or a table is known from the layout, which says
//! so for those who do not see the page. Numbers, references and literature are
//! those of the pages. Pictures, charts and formulas become drawings within the
//! file, which loads nothing and runs nothing.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use super::draw::{Clock, Glyphs};
use super::svg::{self, escape, nums};
use crate::field::{FieldKind, Placed};
use crate::frame::{
    Area, ArtifactKind, Destination, Frame, Group, Item, Look, Page, Panel, Role, Tag, Words,
};
use crate::geom::{Color, HAlign, Point, Size, Sizing, Transform, VAlign};
use crate::layout::pages::Layout;
use crate::model::{Heads, Info};

/// The largest file, in bytes.
const MAX_BYTES: usize = 256 << 20;
/// How deep elements may lie within each other.
const DEPTH: usize = 512;

/// The outermost element, the one that holds the footnotes, and those for what
/// stands above and below the text of a page.
const ROOT: usize = 0;
const NOTES: usize = 1;
const HEADER: usize = 2;
const FOOTER: usize = 3;
/// The sizes in points that a page in a browser starts from, and the smallest
/// text as a part of that.
const SIZES: (f64, f64) = (8.0, 20.0);
const SMALLEST: f64 = 0.6;
/// The contrast below which text cannot be told from its ground, and the one
/// it gets on a ground that it did not have on its page.
const SEEN: f64 = 1.5;
const CLEAR: f64 = 4.5;

enum Child {
    Element(usize),
    Words(Arc<Words>),
    /// A drawing as it is written.
    Drawing(String),
    Field(Arc<Placed>),
    Anchor(Arc<str>),
}

struct Element {
    /// `None` for those that hold all others.
    role: Option<Role>,
    children: Vec<Child>,
}

/// Finds out which parts of the pages belong together.
struct Reader<'a> {
    elements: Vec<Element>,
    /// Elements by parent and number: one that goes on over a page break is
    /// found again.
    known: HashMap<(usize, u64), usize>,
    /// The paragraph of text that belongs to no element.
    loose: Option<usize>,
    /// The drawings of which a piece was there already.
    said: HashSet<u64>,
    pieces: svg::Pieces<'a>,
    /// How many points one unit of the page has.
    unit: f64,
    /// The colour of the paper, and the one behind what is read.
    paper: Color,
    ground: Color,
    /// Whether what is read stood on the same ground on its page.
    is_own: bool,
    clock: Clock,
}

impl Reader<'_> {
    fn add(&mut self, parent: usize, role: Role) -> usize {
        let at = self.elements.len();
        self.elements.push(Element {
            role: Some(role),
            children: Vec::new(),
        });
        self.elements[parent].children.push(Child::Element(at));
        at
    }

    fn enter(&mut self, parent: usize, tag: &Tag) -> usize {
        // Footnotes come at the end, wherever the page they stood on ended.
        let parent = if tag.role == Role::Note {
            NOTES
        } else {
            parent
        };
        if let Some(at) = self.known.get(&(parent, tag.id)) {
            return *at;
        }
        let at = self.add(parent, tag.role.clone());
        self.known.insert((parent, tag.id), at);
        at
    }

    /// Where text goes: what stands in no paragraph gets one of its own.
    fn place(&mut self, node: usize) -> usize {
        if !matches!(node, ROOT | HEADER | FOOTER) {
            return node;
        }
        match self.loose {
            Some(at) => at,
            None => {
                let at = self.add(node, Role::Paragraph);
                self.loose = Some(at);
                at
            }
        }
    }

    fn put(&mut self, node: usize, child: Child) {
        self.elements[node].children.push(child);
    }

    /// `line` is the height at which the line stands that the frame is a part
    /// of.
    fn frame(
        &mut self,
        frame: &Frame,
        mut line: Option<f64>,
        node: usize,
        depth: usize,
    ) -> Result<(), String> {
        if depth > DEPTH {
            return Err("frames are nested too deeply".into());
        }
        self.clock.check()?;
        // Whether a line has begun that goes on after what is in it.
        let mut is_within = false;
        for (at, item) in &frame.items {
            match item {
                Item::Group(group) if is_within => {
                    let place = self.place(node);
                    let before = (self.loose, self.elements[place].children.len());
                    self.group(group, *at, line, place, depth)?;
                    self.loose = before.0;
                    // The end of a text in it is not the end of the line.
                    let inner = &mut self.elements[place].children[before.1..];
                    let last = inner.iter_mut().rev().find_map(|c| match c {
                        Child::Words(w) if w.ends => Some(w),
                        _ => None,
                    });
                    if let Some(last) = last {
                        Arc::make_mut(last).ends = false;
                    }
                }
                Item::Group(group) => {
                    self.group(group, *at, line, node, depth)?;
                }
                Item::Words(words) => {
                    line = Some(at.y);
                    is_within = !words.ends;
                    let place = self.place(node);
                    let words = self.legible(words);
                    self.put(place, Child::Words(words.clone()));
                    if words.ends {
                        self.loose = None;
                    }
                }
                Item::Field(field) => {
                    let place = self.place(node);
                    self.put(place, Child::Field(field.clone()));
                }
                Item::Anchor(label) => self.put(node, Child::Anchor(label.clone())),
                _ => {}
            }
        }
        Ok(())
    }

    /// Text that stood on another paper gets a colour that is clear on this.
    fn legible(&self, words: &Arc<Words>) -> Arc<Words> {
        let marked = words.look.ground.map(|g| over(g, self.ground));
        let is_own = self.is_own || words.look.ground.is_some_and(|g| g.to_rgba()[3] > 0.99);
        let color = readable(words.look.color, marked.unwrap_or(self.ground), CLEAR);
        if is_own || color == words.look.color {
            return words.clone();
        }
        let mut words = (**words).clone();
        words.look.color = color;
        Arc::new(words)
    }

    fn group(
        &mut self,
        group: &Group,
        at: Point,
        line: Option<f64>,
        node: usize,
        depth: usize,
    ) -> Result<(), String> {
        let before = (self.ground, self.is_own);
        let done = self.group_on(group, at, line, node, depth);
        (self.ground, self.is_own) = before;
        done
    }

    /// The same; the ground may be another one afterwards.
    fn group_on(
        &mut self,
        group: &Group,
        at: Point,
        line: Option<f64>,
        mut node: usize,
        depth: usize,
    ) -> Result<(), String> {
        for tag in &group.tags {
            match &tag.role {
                Role::Artifact(_) => return Ok(()),
                Role::Ornament { .. } => {
                    self.loose = None;
                    let node = self.enter(node, tag);
                    return self.drawing(group, at, line, None, node, depth);
                }
                role @ (Role::Figure(_) | Role::Formula(_)) => {
                    let alt = match role {
                        Role::Figure(alt) => alt.clone(),
                        Role::Formula(alt) => Some(alt.clone()),
                        _ => None,
                    };
                    // Only the first of several pieces says what they are.
                    let is_first = self.said.insert(tag.id);
                    node = match role {
                        // The number of a line comes before the next line.
                        Role::Formula(_) if !is_first && line.is_none() => {
                            self.add(node, role.clone())
                        }
                        _ => self.enter(node, tag),
                    };
                    let alt = alt.filter(|_| is_first);
                    let is_drawn = matches!(role, Role::Formula(_))
                        || Told::by(&group.frame, false, depth).is_drawn;
                    if !is_drawn {
                        // It is text on a ground.
                        break;
                    }
                    return self.drawing(group, at, line, alt.as_deref(), node, depth);
                }
                _ => node = self.enter(node, tag),
            }
            if let Some(ground) = ground_of(&tag.role) {
                self.ground = over(ground, self.ground);
                self.is_own |= ground.to_rgba()[3] > 0.99;
            }
            self.loose = None;
        }
        self.frame(&group.frame, line.map(|l| l - at.y), node, depth + 1)
    }

    /// Reads what stands above or below the text on the first page where that
    /// says something which is nowhere else.
    fn margin(
        &mut self,
        pages: &[Page],
        kind: ArtifactKind,
        node: usize,
        body: &HashSet<String>,
        own: impl Fn(&Page) -> bool,
    ) -> Result<(), String> {
        let mut seen: HashSet<String> = HashSet::new();
        for page in pages {
            let Some(group) = margin_of(page, kind) else {
                continue;
            };
            // Most pages have the same as the one before.
            let all = said(&group.frame, false, true);
            let is_new = |line: &str| !line.is_empty() && !body.contains(line);
            let is_said = all.lines().map(plain).any(|l| is_new(&l)) || has_field(&group.frame, 0);
            if !is_said || !seen.insert(all) {
                continue;
            }
            let first = self.elements.len();
            self.loose = None;
            (self.ground, self.is_own) = (self.paper, own(page));
            self.frame(&group.frame, None, node, 0)?;
            self.loose = None;
            let mut is_said = false;
            // What is within others comes after them.
            let inner = self.elements[node].children.iter().filter_map(|c| match c {
                Child::Element(e) if *e >= first => Some(*e),
                _ => None,
            });
            for element in inner.collect::<Vec<_>>() {
                is_said |= self.keep(element, body, 0);
            }
            if is_said {
                return Ok(());
            }
            self.elements[node].children.clear();
            self.known.retain(|_, at| *at < first);
        }
        Ok(())
    }

    /// Takes the paragraphs out of an element that say nothing new. Whether
    /// any are left.
    fn keep(&mut self, at: usize, body: &HashSet<String>, depth: usize) -> bool {
        if depth > DEPTH {
            return false;
        }
        let mut out: Vec<Child> = Vec::new();
        let mut is_said = false;
        let mut rest = std::mem::take(&mut self.elements[at].children).into_iter();
        loop {
            // One paragraph, with the boxes that stand in it.
            let mut part: Vec<Child> = Vec::new();
            for child in rest.by_ref() {
                let ends = matches!(&child, Child::Words(w) if w.ends);
                part.push(child);
                if ends {
                    break;
                }
            }
            if part.is_empty() {
                break;
            }
            // What can be filled in is nowhere else.
            let has_field = part.iter().any(|c| self.has_field(c, depth));
            is_said |= has_field;
            let is_text = |c: &Child| matches!(c, Child::Words(w) if !w.text.trim().is_empty());
            if !part.iter().any(is_text) {
                for child in &part {
                    if let Child::Element(e) = child {
                        is_said |= self.keep(*e, body, depth + 1);
                    }
                }
                out.append(&mut part);
                continue;
            }
            let (mut text, mut counts, mut link) = (String::new(), false, None);
            for child in &part {
                counts |= self.say(child, &mut text, &mut link, depth);
            }
            let text = plain(&text);
            // "Page 1 of 4" says nothing here, but "Page 1, IBAN ..." does.
            let words = text.split(|c: char| !c.is_alphanumeric());
            // Numbers that are not those of pages say something as well.
            let is_number = |w: &str| w.contains(char::is_numeric);
            let is_count = counts
                && !text.contains(is_link)
                && !words.clone().any(is_number)
                && words.filter(|w| !w.is_empty()).count() <= 2;
            let is_new = text.contains(char::is_alphanumeric) && !body.contains(&text);
            if is_new && !is_count {
                is_said = true;
            } else if !has_field {
                part.retain(|c| !matches!(c, Child::Words(_) | Child::Element(_)));
            }
            out.append(&mut part);
        }
        self.elements[at].children = out;
        is_said
    }

    /// Adds what is said without the numbers of pages. Whether there were any.
    fn say<'s>(
        &'s self,
        child: &'s Child,
        out: &mut String,
        link: &mut Option<&'s str>,
        depth: usize,
    ) -> bool {
        match child {
            Child::Words(w) => {
                leads(w, link, out);
                if !w.counts {
                    out.push_str(&w.text);
                }
                w.counts
            }
            Child::Element(e) if depth < DEPTH => {
                out.push(' ');
                let mut counts = false;
                for child in &self.elements[*e].children {
                    counts |= self.say(child, out, link, depth + 1);
                }
                out.push(' ');
                counts
            }
            _ => false,
        }
    }

    /// Whether there is a field in it.
    fn has_field(&self, child: &Child, depth: usize) -> bool {
        match child {
            Child::Field(_) => true,
            Child::Element(e) if depth < DEPTH => {
                let mut all = self.elements[*e].children.iter();
                all.any(|c| self.has_field(c, depth + 1))
            }
            _ => false,
        }
    }

    /// Something that is drawn. Its caption is text.
    fn drawing(
        &mut self,
        group: &Group,
        at: Point,
        line: Option<f64>,
        alt: Option<&str>,
        node: usize,
        depth: usize,
    ) -> Result<(), String> {
        let mut captions = Vec::new();
        let mut labels = Vec::new();
        let mut live = Vec::new();
        let inner = split(&group.frame, &mut captions, &mut labels, &mut live, depth)?;
        for label in labels {
            self.put(node, Child::Anchor(label));
        }
        let mut whole = Frame::new(inner.size);
        whole.items.push((
            Point::ZERO,
            Item::Group(Group {
                frame: inner,
                transform: group.transform,
                clip: group.clip.clone(),
                tags: Vec::new(),
                effect: group.effect.clone(),
            }),
        ));
        let is_formula = matches!(self.elements[node].role, Some(Role::Formula(_)));
        if let Some((mut from, mut to)) = extent(&whole, Transform::IDENTITY, depth) {
            if is_formula {
                // The space around signs, and lines that stand aligned.
                from.x = from.x.min(0.0);
                to.x = to.x.max(group.frame.size.w);
            }
            // A little more, so that thin lines at the edge are whole.
            let more = if is_formula { 0.0 } else { 0.5 };
            let from = Point::new(from.x - more, from.y - 0.5);
            let size = Size::new(to.x + more - from.x, to.y + 0.5 - from.y);
            let [w, h] = [size.w, size.h].map(|v| nums(&[v / self.unit], 4));
            let mut style = format!("width:{w}rem;aspect-ratio:{}", nums(&[size.w, size.h], 2));
            style = style.replace(' ', "/");
            if let Some(line) = line {
                // It may reach a little into the space between the lines.
                let slack = if is_formula {
                    (size.h / 4.0).min(0.3 * self.unit)
                } else {
                    0.0
                };
                let below = at.y + from.y + size.h - line - slack;
                let _ = write!(
                    style,
                    ";margin:{}rem 0;vertical-align:{}rem",
                    nums(&[-slack / self.unit], 4),
                    nums(&[-below / self.unit], 4)
                );
            } else if matches!(
                self.elements[node].role,
                Some(Role::Ornament { wide: true })
            ) {
                style = format!(
                    "width:100%;min-height:1px;{}",
                    style.split_once(';').map_or("", |s| s.1)
                );
            } else {
                let _ = write!(style, ";max-height:{h}rem");
            }
            let drawn = self.pieces.draw(&whole, from, size, alt, &style)?;
            self.put(node, Child::Drawing(drawn));
        }
        if !live.is_empty() {
            let place = self.add(node, Role::Paragraph);
            for child in live {
                self.put(place, child);
            }
        }
        for (tags, frame) in captions {
            let group = Group {
                frame,
                transform: Transform::IDENTITY,
                clip: None,
                tags,
                effect: None,
            };
            self.group(&group, Point::ZERO, None, node, depth + 1)?;
        }
        Ok(())
    }
}

/// What is in a picture besides its caption.
#[derive(Default)]
struct Told {
    /// Whether there is something to read or to fill in.
    is_text: bool,
    /// Whether there are drawings that are more than the ground of text.
    is_drawn: bool,
}

impl Told {
    fn by(frame: &Frame, is_panel: bool, depth: usize) -> Self {
        let mut told = Self::default();
        told.add(frame, is_panel, depth);
        // Without text it is a picture, whatever is in it.
        told.is_drawn |= !told.is_text;
        told
    }

    /// `is_panel` says that what lies here is the ground of what is in it.
    fn add(&mut self, frame: &Frame, is_panel: bool, depth: usize) {
        if depth > DEPTH {
            self.is_drawn = true;
            return;
        }
        let has_words = |(_, item): &(Point, Item)| matches!(item, Item::Words(_));
        let is_line = frame.items.iter().any(has_words);
        self.is_text |= is_line;
        for (_, item) in &frame.items {
            match item {
                Item::Group(g) if g.tags.iter().any(|t| t.role == Role::Caption) => {}
                Item::Group(g) => {
                    let is_panel = g.tags.iter().any(|t| matches!(t.role, Role::Panel(_)));
                    self.add(&g.frame, is_panel, depth + 1);
                }
                Item::Field(_) => self.is_text = true,
                Item::Shape(_) | Item::Text(_) => self.is_drawn |= !is_line && !is_panel,
                Item::Image(_) => self.is_drawn = true,
                _ => {}
            }
        }
    }
}

/// What is drawn, and apart from it the captions, the places that links lead
/// to, and what does something: fields and the calls of notes.
fn split(
    frame: &Frame,
    captions: &mut Vec<(Vec<Tag>, Frame)>,
    labels: &mut Vec<Arc<str>>,
    live: &mut Vec<Child>,
    depth: usize,
) -> Result<Frame, String> {
    if depth > DEPTH {
        return Err("frames are nested too deeply".into());
    }
    let mut out = Frame::new(frame.size);
    for (at, item) in &frame.items {
        match item {
            Item::Group(g) => {
                if let Some(i) = g.tags.iter().position(|t| t.role == Role::Caption) {
                    captions.push((g.tags[i..].to_vec(), g.frame.clone()));
                    continue;
                }
                let inner = Group {
                    frame: split(&g.frame, captions, labels, live, depth + 1)?,
                    transform: g.transform,
                    clip: g.clip.clone(),
                    tags: Vec::new(),
                    effect: g.effect.clone(),
                };
                out.items.push((*at, Item::Group(inner)));
            }
            Item::Anchor(label) => labels.push(label.clone()),
            Item::Field(field) => live.push(Child::Field(field.clone())),
            Item::Words(words) => {
                if words.look.link.is_some() {
                    live.push(Child::Words(words.clone()));
                }
            }
            Item::Note(_) | Item::Line(..) => {}
            item => out.items.push((*at, item.clone())),
        }
    }
    Ok(out)
}

/// The box around all that is drawn.
fn extent(frame: &Frame, ts: Transform, depth: usize) -> Option<(Point, Point)> {
    if depth > 2 * DEPTH {
        return None;
    }
    let mut all: Option<(Point, Point)> = None;
    for (at, item) in &frame.items {
        let ts = ts.pre_concat(Transform::translate(at.x, at.y));
        let found = match item {
            Item::Group(g) => {
                let ts = ts.pre_concat(g.transform);
                let inner = extent(&g.frame, ts, depth + 1);
                let clip = g
                    .clip
                    .as_ref()
                    .map(|c| crate::curve::bounds(c).map(|(a, b)| around(a, b, ts)));
                match (inner, clip) {
                    (Some((a, b)), Some(Some((c, d)))) => {
                        let from = Point::new(a.x.max(c.x), a.y.max(c.y));
                        let to = Point::new(b.x.min(d.x), b.y.min(d.y));
                        (from.x < to.x && from.y < to.y).then_some((from, to))
                    }
                    (_, Some(None)) => None,
                    (inner, None) => inner,
                    (None, _) => None,
                }
            }
            Item::Text(run) => Some(around(
                Point::new(0.0, -0.95 * run.size),
                Point::new(run.width(), 0.35 * run.size),
                ts,
            )),
            Item::Shape(shape) => crate::curve::bounds(&shape.path).map(|(a, b)| {
                let half = shape.stroke.as_ref().map_or(0.0, |s| s.thickness / 2.0);
                around(
                    Point::new(a.x - half, a.y - half),
                    Point::new(b.x + half, b.y + half),
                    ts,
                )
            }),
            Item::Image(image) => {
                let Size { w, h } = image.size;
                Some(around(Point::ZERO, Point::new(w, h), ts))
            }
            Item::Field(field) => {
                let Size { w, h } = field.size;
                Some(around(Point::ZERO, Point::new(w, h), ts))
            }
            _ => None,
        };
        let sound = |p: Point| p.x.abs() < 1e7 && p.y.abs() < 1e7;
        if let Some((a, b)) = found.filter(|(a, b)| sound(*a) && sound(*b)) {
            all = Some(match all {
                None => (a, b),
                Some((c, d)) => (
                    Point::new(a.x.min(c.x), a.y.min(c.y)),
                    Point::new(b.x.max(d.x), b.y.max(d.y)),
                ),
            });
        }
    }
    all
}

/// The box around a box that was transformed.
fn around(a: Point, b: Point, ts: Transform) -> (Point, Point) {
    let corners = [a, Point::new(b.x, a.y), Point::new(a.x, b.y), b].map(|p| ts.apply(p));
    corners.iter().fold((corners[0], corners[0]), |(a, b), p| {
        (
            Point::new(a.x.min(p.x), a.y.min(p.y)),
            Point::new(b.x.max(p.x), b.y.max(p.y)),
        )
    })
}

/// Writes the elements.
struct Writer<'a> {
    /// Radio buttons that are there more than once with the same name and
    /// value: their number, whether one is chosen, and whether one was written.
    twins: HashMap<(String, String), (usize, bool, bool)>,
    elements: &'a [Element],
    out: String,
    /// The names of styles by what they say.
    styles: HashMap<String, usize>,
    /// The places that links lead to, with their numbers.
    targets: HashMap<&'a str, usize>,
    /// Those that were written, as a name may be there only once.
    reached: HashSet<&'a str>,
    /// Those that wait for a place where they may stand.
    waiting: Vec<&'a str>,
    /// What text looks like if nothing is said.
    base: Look,
    /// The colour behind what is written.
    ground: Color,
    /// Which elements stand within a line, and which are written as if they
    /// did, because only that is allowed where they are.
    inline: Vec<bool>,
    forced: Vec<bool>,
    /// By how much headings go down, because the title is above them.
    down: u8,
    /// The places of the notes, and whether a link to them was written.
    notes: HashMap<&'a str, bool>,
    /// The link that is open around an element.
    link: Option<u64>,
    clock: Clock,
}

/// What is behind an element.
fn ground_of(role: &Role) -> Option<Color> {
    match role {
        Role::Cell { ground, .. } => *ground,
        Role::Panel(panel) => panel.ground,
        Role::Area(area) => match &**area {
            Area::Slot { panel, .. } => panel.as_ref()?.ground,
            _ => None,
        },
        _ => None,
    }
}

fn css_color(c: Color) -> String {
    let [r, g, b, a] = c.to_rgba();
    let [r, g, b] = [r, g, b].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8);
    if a >= 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        let a = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The colour of text on a ground. Where it cannot be told from it, since
/// what is behind it on the page is not here, black or white take its place.
fn readable(color: Color, ground: Color, least: f64) -> Color {
    let light = |c: Color| {
        let [r, g, b, _] = c.to_rgba();
        let part = |v: f32| f64::from(v).clamp(0.0, 1.0).powf(2.2);
        0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
    };
    let (text, behind) = (light(color), light(ground));
    let contrast = (text.max(behind) + 0.05) / (text.min(behind) + 0.05);
    if contrast >= least && color.to_rgba()[3] >= 0.15 {
        color
    } else if behind > 0.18 {
        Color::BLACK
    } else {
        Color::Rgb(1.0, 1.0, 1.0, 1.0)
    }
}

/// A colour on another that shows through.
fn over(top: Color, below: Color) -> Color {
    let ([r, g, b, a], [x, y, z, _]) = (top.to_rgba(), below.to_rgba());
    let mix = |t: f32, u: f32| t * a + u * (1.0 - a);
    Color::Rgb(mix(r, x), mix(g, y), mix(b, z), 1.0)
}

fn is_mono(fonts: &[String]) -> bool {
    let first = fonts.first().map(|f| f.to_ascii_lowercase());
    let first = first.unwrap_or_default();
    ["mono", "courier", "consol", "code"]
        .iter()
        .any(|w| first.contains(w))
}

/// The names of fonts, with the kind as the last, for readers who do not have
/// them.
fn families(fonts: &[String]) -> String {
    let mut out = String::new();
    for name in fonts.iter().take(8) {
        let sound = |c: &char| c.is_alphanumeric() || " -_.".contains(*c);
        let name: String = name.chars().filter(sound).take(60).collect();
        let _ = write!(out, "\"{name}\",");
    }
    use crate::field::Family;
    out.push_str(match fonts.first() {
        _ if is_mono(fonts) => "monospace",
        None => "serif",
        Some(first) => match Family::like(first) {
            Family::Serif => "\"Times New Roman\",Times,serif",
            Family::Mono => "monospace",
            Family::Sans => "system-ui,sans-serif",
        },
    });
    out
}

/// Which heading cells a cell is.
fn scope(heads: Heads) -> Option<&'static str> {
    match heads {
        Heads::None => None,
        Heads::Column | Heads::Both => Some("col"),
        Heads::Row => Some("row"),
    }
}

/// Which elements stand within a line, and which only because nothing else may
/// stand where they are.
fn lines(elements: &[Element]) -> (Vec<bool>, Vec<bool>) {
    let count = elements.len();
    let inner = |e: &Element| -> Vec<usize> {
        let found = e.children.iter().filter_map(|c| match c {
            Child::Element(e) => Some(*e),
            _ => None,
        });
        found.collect()
    };
    // What is within others comes after them.
    let mut fits = vec![false; count];
    for (at, element) in elements.iter().enumerate().rev() {
        fits[at] = matches!(
            element.role,
            Some(
                Role::Link
                    | Role::Field
                    | Role::Label
                    | Role::Paragraph
                    | Role::Panel(_)
                    | Role::Formula(_)
                    | Role::Figure(_)
                    | Role::Ornament { .. }
            )
        ) && inner(element).iter().all(|e| fits[*e]);
    }
    let (mut inline, mut forced) = (vec![false; count], vec![false; count]);
    for (at, element) in elements.iter().enumerate() {
        let is_title = matches!(
            element.role,
            Some(Role::Heading(..) | Role::Title | Role::Entry(_))
        );
        let is_line = match element.role {
            Some(Role::Paragraph | Role::Caption | Role::Label) => true,
            Some(Role::Panel(_) | Role::Link | Role::Field) => inline[at],
            _ => is_title,
        };
        for e in inner(element) {
            let is_small = matches!(
                elements[e].role,
                Some(Role::Link | Role::Field | Role::Label)
            );
            inline[e] = fits[e] && (is_line || is_small);
            let is_area = matches!(elements[e].role, Some(Role::Area(_)));
            forced[e] = !inline[e] && (is_title || forced[at] || is_line && is_area);
        }
    }
    (inline, forced)
}

impl<'a> Writer<'a> {
    fn role(&self, at: usize) -> Option<&'a Role> {
        self.elements[at].role.as_ref()
    }

    /// Whether an element is a part of a line that has lines of its own.
    fn is_box(&self, child: Option<&Child>) -> bool {
        let Some(Child::Element(at)) = child else {
            return false;
        };
        // What stands in a grid or a row has a place of its own.
        let is_slot =
            matches!(self.role(*at), Some(Role::Area(a)) if matches!(**a, Area::Slot { .. }));
        (self.inline[*at] || self.forced[*at])
            && !is_slot
            && !matches!(self.role(*at), Some(Role::Link | Role::Field | Role::Label))
    }

    /// Whether an element holds only what stands in lines.
    fn is_simple(&self, at: usize) -> bool {
        self.elements[at].children.iter().all(|c| match c {
            Child::Element(e) => self.inline[*e],
            _ => true,
        })
    }

    /// What most of the text of a block looks like.
    fn look(&self, at: usize) -> Option<&'a Look> {
        let mut counts: Vec<(&'a Look, usize)> = Vec::new();
        let mut open = vec![(at, 0)];
        while let Some((node, depth)) = open.pop() {
            for child in &self.elements[node].children {
                match child {
                    Child::Words(w) if w.text.trim().is_empty() => {}
                    Child::Words(w) => {
                        let alike = |l: &Look| self.css(&w.look, l, false).is_empty();
                        let n = w.text.len();
                        let room = counts.len() < 16;
                        match counts.iter_mut().find(|(l, _)| alike(l)) {
                            Some(known) => known.1 += n,
                            None if room => counts.push((&w.look, n)),
                            None => {}
                        }
                    }
                    Child::Element(e) if depth < 8 && (self.inline[*e] || self.is_only(node)) => {
                        open.push((*e, depth + 1));
                    }
                    _ => {}
                }
            }
        }
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        counts.first().map(|c| c.0)
    }

    /// Whether a block holds one paragraph and nothing else, which needs no
    /// element of its own then.
    fn is_only(&self, at: usize) -> bool {
        let mut blocks = self.elements[at]
            .children
            .iter()
            .filter(|c| !matches!(c, Child::Anchor(_)));
        matches!(
            (blocks.next(), blocks.next()),
            (Some(Child::Element(e)), None)
                if matches!(self.role(*e), Some(Role::Paragraph | Role::Code))
        ) && matches!(
            self.role(at),
            Some(Role::Cell { .. } | Role::Body | Role::Note | Role::Paragraph | Role::Panel(_))
        )
    }

    /// What has to be said about a look that is not said by what is around it.
    fn css(&self, look: &Look, outer: &Look, is_block: bool) -> String {
        let mut out = String::new();
        if look.fonts != outer.fonts {
            let _ = write!(out, "font-family:{};", families(&look.fonts));
        }
        let [size, around] = [look, outer].map(|l| l.size.max(SMALLEST * self.base.size));
        if (size - around).abs() > 0.01 {
            let size = nums(&[size / self.base.size], 4);
            let _ = write!(out, "font-size:{size}rem;");
        }
        if look.weight != outer.weight {
            let _ = write!(out, "font-weight:{};", look.weight);
        }
        if look.italic != outer.italic {
            out.push_str(if look.italic {
                "font-style:italic;"
            } else {
                "font-style:normal;"
            });
        }
        if look.color != outer.color {
            let _ = write!(out, "color:{};", css_color(look.color));
        }
        if look.smallcaps != outer.smallcaps {
            out.push_str(if look.smallcaps {
                "font-variant-caps:small-caps;"
            } else {
                "font-variant-caps:normal;"
            });
        }
        if is_block {
            match look.align {
                HAlign::Center => out.push_str("text-align:center;"),
                HAlign::Right => out.push_str("text-align:right;"),
                HAlign::End => out.push_str("text-align:end;"),
                HAlign::Left if look.rtl => out.push_str("text-align:left;"),
                _ => {}
            }
        } else {
            if look.up.abs() > 0.01 {
                let _ = write!(
                    out,
                    "vertical-align:{}rem;line-height:0;",
                    nums(&[look.up / self.base.size], 4)
                );
            }
            let lines: Vec<&str> = ["underline", "line-through", "overline"]
                .into_iter()
                .zip(look.lines)
                .filter_map(|(name, is)| is.then_some(name))
                .collect();
            if !lines.is_empty() {
                let _ = write!(out, "text-decoration:{};", lines.join(" "));
            }
            if let Some(ground) = look.ground {
                let _ = write!(out, "background:{};", css_color(ground));
            }
        }
        out
    }

    /// The attribute that says what something looks like.
    fn class(&mut self, css: String) -> String {
        if css.is_empty() {
            return css;
        }
        let next = self.styles.len();
        let n = *self.styles.entry(css).or_insert(next);
        format!(" class=\"s{n}\"")
    }

    /// The attributes of a block with this text.
    fn block(&mut self, look: &Look, outer: &Look) -> String {
        self.block_on(look, outer, "")
    }

    /// The ground and the border of a panel.
    fn seen(&self, panel: &Panel) -> String {
        let mut out = String::new();
        let rem = |v: f64| format!("{}rem", nums(&[v.clamp(0.0, 1e5) / self.base.size], 3));
        if let Some(ground) = panel.ground {
            let _ = write!(out, "background:{};", css_color(ground));
        }
        let b = &panel.border;
        for (side, line) in [
            ("left", &b.left),
            ("top", &b.top),
            ("right", &b.right),
            ("bottom", &b.bottom),
        ] {
            if let Some((width, color)) = line {
                let (width, color) = (rem(*width), css_color(*color));
                let _ = write!(out, "border-{side}:max(1px,{width}) solid {color};");
            }
        }
        let r = &panel.radius;
        let round = [r.top_left, r.top_right, r.bottom_right, r.bottom_left];
        if round.iter().any(|r| *r > 0.0) {
            let _ = write!(out, "border-radius:{};", round.map(rem).join(" "));
        }
        out
    }

    /// The ground, the border and the space of a panel.
    fn panel(&self, panel: &Panel, is_line: bool) -> String {
        let mut out = self.seen(panel);
        let rem = |v: f64| format!("{}rem", nums(&[v.clamp(0.0, 1e5) / self.base.size], 3));
        let i = &panel.inset;
        let space = [i.top, i.right, i.bottom, i.left];
        if space.iter().any(|s| *s > 0.0) {
            let _ = write!(out, "padding:{};", space.map(rem).join(" "));
        }
        let (w, h) = panel.size;
        if let Some(w) = w {
            let _ = write!(out, "width:{};", rem(w));
        }
        if let Some(h) = h {
            let _ = write!(out, "min-height:{};", rem(h));
        }
        out.push_str(if is_line {
            "display:inline-block;max-width:100%;"
        } else {
            "max-width:100%;margin-bottom:.9rem;"
        });
        out
    }

    /// The class and the rules for something that stands beside another.
    fn area(&self, area: &Area) -> (&'static str, String) {
        let rem = |v: f64| format!("{}rem", nums(&[v.clamp(-1e5, 1e5) / self.base.size], 3));
        let stand = |align: VAlign| match align {
            VAlign::Top => "",
            VAlign::Horizon => "center",
            VAlign::Bottom => "end",
        };
        let mut css = String::new();
        match area {
            Area::Break => ("next", css),
            Area::Columns {
                count,
                width,
                gap,
                long,
            } => {
                // A browser makes fewer of them where they would be narrower.
                let least = (0.75 * width / self.base.size).clamp(4.0, 16.0);
                let _ = write!(
                    css,
                    "columns:{}rem {count};column-gap:{};",
                    nums(&[least], 2),
                    rem(*gap)
                );
                (if *long { "cols long" } else { "cols" }, css)
            }
            Area::Grid {
                tracks,
                gaps,
                em,
                width,
                ..
            } => {
                css.push_str("grid-template-columns:");
                for (i, track) in tracks.iter().enumerate() {
                    if i > 0 {
                        css.push(' ');
                    }
                    match track {
                        Sizing::Auto => css.push_str("auto"),
                        Sizing::Fr(f) => {
                            let f = nums(&[f.clamp(0.0, 1e4)], 3);
                            let _ = write!(css, "minmax(0,{f}fr)");
                        }
                        Sizing::Rel(rel) => {
                            let fixed = rem(rel.resolve(*em, 0.0).max(0.0));
                            let share = rel.ratio.clamp(0.0, 100.0) * 100.0;
                            if share > 0.0 {
                                let share = nums(&[share], 3);
                                let _ = write!(css, "calc({share}% + {fixed})");
                            } else {
                                css.push_str(&fixed);
                            }
                        }
                    }
                }
                let _ = write!(css, ";gap:{} {};", rem(gaps.1), rem(gaps.0));
                if let Some(width) = width {
                    let _ = write!(css, "width:{};max-width:100%;", rem(*width));
                }
                // A picture or a number beside a text stays there.
                let is_small = |t: &Sizing| matches!(t, Sizing::Rel(r) if r.ratio == 0.0 && r.resolve(*em, 0.0) <= 72.0);
                let stays = tracks.len() == 2 && tracks.iter().any(is_small);
                (if stays { "grid" } else { "grid wide-only" }, css)
            }
            Area::Row {
                gap,
                spread,
                turned,
                align,
            } => {
                let _ = write!(css, "column-gap:{};", rem(gap.max(0.0)));
                if *spread {
                    css.push_str("justify-content:space-between;");
                }
                if *turned {
                    css.push_str("flex-direction:row-reverse;justify-content:flex-end;");
                }
                let stand = stand(*align);
                if !stand.is_empty() {
                    let _ = write!(css, "align-items:{stand};");
                }
                ("row", css)
            }
            Area::Slot {
                place,
                align,
                inset,
                panel,
            } => {
                if let Some([x, y, columns, rows]) = place {
                    let _ = write!(
                        css,
                        "grid-area:{} / {} / span {rows} / span {columns};",
                        y + 1,
                        x + 1
                    );
                }
                if let Some(panel) = panel {
                    css.push_str(&self.seen(panel));
                }
                let space = [inset.top, inset.right, inset.bottom, inset.left];
                if space.iter().any(|s| *s > 0.0) {
                    let _ = write!(css, "padding:{};", space.map(rem).join(" "));
                }
                let stand = stand(*align);
                if !stand.is_empty() {
                    let _ = write!(css, "align-content:{stand};");
                }
                ("", css)
            }
        }
    }

    /// The same with more to say.
    fn block_on(&mut self, look: &Look, outer: &Look, more: &str) -> String {
        let mut css = self.css(look, outer, true);
        css.push_str(more);
        let mut out = self.class(css);
        if look.rtl != outer.rtl {
            out.push_str(if look.rtl {
                " dir=\"rtl\""
            } else {
                " dir=\"ltr\""
            });
        }
        if look.lang != outer.lang {
            let _ = write!(out, " lang=\"{}\"", escape(&look.lang));
        }
        out
    }

    /// The name of a place, if it is one that something leads to and that was
    /// not named yet.
    fn name(&mut self, label: &'a str) -> Option<String> {
        let n = *self.targets.get(label)?;
        self.reached.insert(label).then(|| format!("m{n}"))
    }

    /// Puts the names of places here that wait for one.
    fn arrive(&mut self) {
        for label in std::mem::take(&mut self.waiting) {
            if let Some(name) = self.name(label) {
                let _ = write!(self.out, "<span id=\"{name}\"></span>");
            }
        }
    }

    /// What stood above or below the text of a page.
    fn margin(&mut self, node: usize, tag: &str, base: &Look) -> Result<(), String> {
        if self.elements[node].children.is_empty() {
            return Ok(());
        }
        let _ = writeln!(self.out, "<{tag}>");
        self.children(node, base, false, 0)?;
        let _ = writeln!(self.out, "</{tag}>");
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        if self.out.len() > MAX_BYTES {
            return Err(format!("the HTML is larger than {} MB", MAX_BYTES >> 20));
        }
        self.clock.check()
    }

    /// Keeps the characters right before a formula, such as a bracket, in one
    /// line with it: browsers break there whatever the text says. Whether
    /// there are any.
    fn hold(&mut self) -> Option<()> {
        let tail = self
            .out
            .rfind(|c: char| c == '>' || c.is_whitespace())
            .map_or(0, |i| {
                i + self.out[i..].chars().next().map_or(0, char::len_utf8)
            });
        let text = &self.out[tail..];
        let is_seen =
            |c: char| !matches!(c, '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}');
        if text.len() > 200 || !text.contains(is_seen) {
            return None;
        }
        self.out.insert_str(tail, "<span class=\"hold\">");
        Some(())
    }

    /// Writes what stands within a block: text runs on, blocks stand apart.
    fn children(
        &mut self,
        at: usize,
        outer: &Look,
        is_code: bool,
        depth: usize,
    ) -> Result<(), String> {
        let elements = self.elements;
        self.run(&elements[at].children, at, outer, is_code, depth)
    }

    /// Writes some of the children of an element.
    fn run(
        &mut self,
        children: &[Child],
        at: usize,
        outer: &Look,
        is_code: bool,
        depth: usize,
    ) -> Result<(), String> {
        if depth > DEPTH {
            return Err("elements are nested too deeply".into());
        }
        self.check()?;
        // Where the last text is that is seen.
        let last = children
            .iter()
            .rposition(|c| matches!(c, Child::Words(w) if !w.text.trim().is_empty()));
        // The link that the text before belongs to.
        let mut link: Option<u64> = None;
        // Whether a box is open that holds several blocks.
        let mut is_open = false;
        let mut i = 0;
        while let Some(child) = children.get(i) {
            i += 1;
            // What is not seen needs no link.
            let is_seen = |c: char| !c.is_whitespace() && !matches!(c, '\u{2060}' | '\u{fffc}');
            let leads = match child {
                // Nor is it for what shows nothing at the end of a line that
                // a link begins, whichever link was before.
                Child::Words(w) if w.ends && !w.text.contains(is_seen) => {
                    w.look.link.as_ref().filter(|l| link == Some(l.1))
                }
                Child::Words(w) => w.look.link.as_ref(),
                // A box within a link is part of it.
                Child::Element(e) if !is_open && self.inline[*e] => {
                    let after = children[i..]
                        .iter()
                        .find(|c| !matches!(c, Child::Anchor(_)));
                    let is_alone = !(self.is_box(Some(child)) && self.is_box(after));
                    let mut found = None;
                    let is_one = is_alone && self.is_linked(*e, &mut found, 0);
                    found.filter(|_| is_one)
                }
                _ => None,
            };
            let now = match child {
                Child::Anchor(_) => link,
                // The link is open already around all of this.
                _ => leads.map(|l| l.1).filter(|id| self.link != Some(*id)),
            };
            if matches!(child, Child::Words(w) if !w.ends && !w.text.contains(is_seen)
                && now != link && now.is_some())
            {
                if let Child::Words(w) = child {
                    if link.take().is_some() {
                        self.out.push_str("</a>");
                    }
                    self.out
                        .push_str(if w.text.contains(' ') { " " } else { "" });
                }
                continue;
            }
            if now != link {
                if link.take().is_some() {
                    self.out.push_str("</a>");
                }
                if now.is_some()
                    && let Some((to, id)) = leads
                    && let Some(address) = self.address(to)
                {
                    let back = self.back(to);
                    let _ = write!(self.out, "<a href=\"{address}\"{back}>");
                    link = Some(*id);
                }
            }
            // Links do not lie within each other.
            let outer_link = self.link;
            if matches!(child, Child::Element(_)) && link.is_some() {
                self.link = link;
            }
            match child {
                Child::Anchor(label) => {
                    let known = self.targets.get_key_value(&**label);
                    self.waiting.extend(known.map(|(label, _)| *label));
                }
                Child::Words(first) => {
                    self.arrive();
                    let mut text = first.text.clone();
                    let mut ends = first.ends;
                    while let Some(Child::Words(next)) = children.get(i)
                        && (next.look == first.look
                            || next.text.is_empty()
                            || (next.text == " " && next.look.link == first.look.link))
                        && !ends
                    {
                        text.push_str(&next.text);
                        ends = next.ends;
                        i += 1;
                    }
                    if ends && is_code {
                        text.push('\n');
                    }
                    self.words(&text, &first.look, outer, is_code);
                    // Several paragraphs that share one element.
                    let more = last.is_some_and(|l| l >= i);
                    if ends && !is_code && more {
                        self.out.push_str("<br>");
                    }
                }
                Child::Drawing(drawn) => {
                    self.arrive();
                    let is_held = self.role(at).is_some_and(|r| matches!(r, Role::Formula(_)));
                    let from = if is_held { self.hold() } else { None };
                    self.out.push_str(drawn);
                    if from.is_some() {
                        self.out.push_str("</span>");
                    }
                }
                Child::Field(field) => {
                    self.arrive();
                    self.field(field);
                }
                Child::Element(e) => {
                    // What lies in one box in a line stays below each other.
                    if self.is_box(Some(child)) {
                        let after = children[i..]
                            .iter()
                            .find(|c| !matches!(c, Child::Anchor(_)));
                        let goes_on = self.is_box(after);
                        if goes_on && !is_open {
                            self.out.push_str("<span class=\"box\">");
                            is_open = true;
                        }
                        self.element(*e, at, outer, depth + 1)?;
                        if goes_on {
                            self.out.push_str("<br>");
                        } else if is_open {
                            self.out.push_str("</span>");
                            is_open = false;
                        }
                        self.link = outer_link;
                        continue;
                    }
                    // A formula and its number stand beside each other.
                    let is_label = |c: Option<&Child>| matches!(c, Some(Child::Element(l)) if self.role(*l) == Some(&Role::Label));
                    if matches!(self.role(*e), Some(Role::Formula(_)))
                        && !self.inline[*e]
                        && let Some(Child::Element(label)) = children.get(i)
                        && is_label(children.get(i))
                    {
                        i += 1;
                        self.out.push_str("<div class=\"equation\">\n");
                        self.element(*e, at, outer, depth + 1)?;
                        self.element(*label, at, outer, depth + 1)?;
                        self.out.push_str("</div>\n");
                    } else {
                        self.element(*e, at, outer, depth + 1)?;
                    }
                }
            }
            self.link = outer_link;
        }
        if link.is_some() {
            self.out.push_str("</a>");
        }
        Ok(())
    }

    /// Whether all text of an element belongs to one link.
    fn is_linked(
        &self,
        at: usize,
        link: &mut Option<&'a (Destination, u64)>,
        depth: usize,
    ) -> bool {
        let elements = self.elements;
        elements[at].children.iter().all(|child| match child {
            Child::Words(w) if w.text.trim().is_empty() => true,
            Child::Words(w) => match &w.look.link {
                Some(one) => link.get_or_insert(one).1 == one.1,
                None => false,
            },
            Child::Element(e) => depth < DEPTH && self.is_linked(*e, link, depth + 1),
            Child::Drawing(_) | Child::Anchor(_) => true,
            Child::Field(_) => false,
        })
    }

    /// What a link has if it leads to a note: a name for the way back.
    fn back(&mut self, to: &Destination) -> String {
        let Destination::Label(label) = to else {
            return String::new();
        };
        match self.notes.get_mut(&**label) {
            Some(called) if !*called => {
                *called = true;
                let n = self.targets.get(&**label).copied().unwrap_or(0);
                format!(" id=\"r{n}\" role=\"doc-noteref\"")
            }
            Some(_) => " role=\"doc-noteref\"".into(),
            None => String::new(),
        }
    }

    /// An entry of a table of contents. There are no pages, so it goes
    /// without the number of one.
    fn entry(&mut self, at: usize, level: u8, outer: &Look, depth: usize) -> Result<(), String> {
        let children = &self.elements[at].children;
        // The number is a paragraph of its own before the title.
        let mut parts = children.split_inclusive(|c| matches!(c, Child::Words(w) if w.ends));
        let first = parts.next().unwrap_or_default();
        let rest = parts.next();
        let (number, title) = match rest {
            Some(title) => (Some(first), title),
            None => (None, first),
        };
        let css = match level {
            0 | 1 => String::new(),
            _ => format!("margin-inline-start:{}rem;", 1.5 * f64::from(level - 1)),
        };
        let class = self.class(css);
        let _ = write!(self.out, "<li{class}>");
        if let Some(number) = number {
            self.out.push_str("<span class=\"label\">");
            self.run(number, at, outer, false, depth)?;
            self.out.push_str("</span>");
        }
        // The page comes last, after a mark that keeps it in its line.
        let page = title
            .iter()
            .rposition(|c| matches!(c, Child::Words(w) if w.text.contains('\u{2060}')));
        let mut kept: Vec<Child> = Vec::new();
        for (i, child) in title.iter().enumerate() {
            match child {
                _ if page.is_some_and(|p| i > p) => {}
                Child::Words(w) if page == Some(i) => {
                    let mut w = (**w).clone();
                    w.text.truncate(w.text.rfind('\u{2060}').unwrap_or(0));
                    kept.push(Child::Words(Arc::new(w)));
                }
                Child::Words(w) => kept.push(Child::Words(w.clone())),
                Child::Element(e) => kept.push(Child::Element(*e)),
                Child::Drawing(d) => kept.push(Child::Drawing(d.clone())),
                Child::Field(f) => kept.push(Child::Field(f.clone())),
                Child::Anchor(_) => {}
            }
        }
        // Nor does it need the space before the number.
        while let Some(Child::Words(w)) = kept.last_mut() {
            let text = w.text.trim_end();
            if text.is_empty() {
                kept.pop();
                continue;
            }
            let mut w2 = (**w).clone();
            w2.text.truncate(text.len());
            *w = Arc::new(w2);
            break;
        }
        self.out.push_str("<span>");
        self.run(&kept, at, outer, false, depth)?;
        self.out.push_str("</span></li>\n");
        Ok(())
    }

    fn address(&self, to: &Destination) -> Option<String> {
        match to {
            Destination::Url(url) => Some(escape(url)),
            Destination::Label(label) => self.targets.get(&**label).map(|n| format!("#m{n}")),
        }
    }

    /// A piece of text in one look.
    fn words(&mut self, text: &str, look: &Look, outer: &Look, is_code: bool) {
        let mut clean = String::with_capacity(text.len());
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                clean.push_str(if is_code { "\n" } else { "<br>" });
            }
            // What stands for things that are no text.
            let line: String = line
                .chars()
                .filter(|c| !matches!(c, '\u{fffc}' | '\u{200b}'))
                .collect();
            clean.push_str(&escape(&line));
        }
        if clean.is_empty() {
            return;
        }
        if clean.trim().is_empty() {
            self.out.push_str(&clean);
            return;
        }
        // Elements that say it already.
        let mut plain = look.clone();
        let behind = look.ground.map_or(self.ground, |g| over(g, self.ground));
        plain.color = readable(look.color, behind, SEEN);
        let mut tags: Vec<&str> = Vec::new();
        if look.up.abs() > 0.01 {
            tags.push(if look.up > 0.0 { "sup" } else { "sub" });
        }
        if !is_code && is_mono(&look.fonts) && !is_mono(&outer.fonts) {
            tags.push("code");
        }
        if look.weight >= 600 && outer.weight < 600 {
            tags.push("strong");
            if look.weight == 700 {
                plain.weight = outer.weight;
            }
        }
        if look.italic && !outer.italic {
            tags.push("em");
            plain.italic = outer.italic;
        }
        if look.link.is_some() {
            // Links look like links already.
            plain.lines[0] = false;
        }
        let css = self.css(&plain, outer, false);
        let mut attributes = self.class(css);
        if look.lang != outer.lang {
            let _ = write!(attributes, " lang=\"{}\"", escape(&look.lang));
        }
        if tags.is_empty() && !attributes.is_empty() {
            tags.push("span");
        }
        for (i, tag) in tags.iter().enumerate() {
            let _ = write!(
                self.out,
                "<{tag}{}>",
                if i == 0 { attributes.as_str() } else { "" }
            );
        }
        self.out.push_str(&clean);
        for tag in tags.iter().rev() {
            let _ = write!(self.out, "</{tag}>");
        }
    }

    fn element(
        &mut self,
        at: usize,
        parent: usize,
        outer: &Look,
        depth: usize,
    ) -> Result<(), String> {
        let Some(role) = self.role(at) else {
            return Ok(());
        };
        let children: &'a [Child] = &self.elements[at].children;
        let is_seen = match role {
            Role::Cell { .. } | Role::Panel(_) => true,
            Role::Area(area) => matches!(**area, Area::Break | Area::Slot { panel: Some(_), .. }),
            _ => false,
        };
        if children.is_empty() && !is_seen {
            return Ok(());
        }
        // What is behind the text.
        let before = self.ground;
        self.ground = ground_of(role).map_or(before, |c| over(c, before));
        let done = self.element_on(at, parent, role, outer, depth);
        self.ground = before;
        done
    }

    /// The same for one on a ground that is known.
    fn element_on(
        &mut self,
        at: usize,
        parent: usize,
        role: &'a Role,
        outer: &Look,
        depth: usize,
    ) -> Result<(), String> {
        let children: &'a [Child] = &self.elements[at].children;
        // The look of a block holds for all within it.
        let mut own = self.look(at).cloned();
        if let Some(look) = &mut own {
            look.color = readable(look.color, self.ground, SEEN);
        }
        let block = own.as_ref().unwrap_or(outer);
        if self.forced[at] {
            return self.in_line(at, role, block, outer, depth);
        }
        // Tables and lists say themselves which way they run.
        let turned = match role {
            Role::Table { rtl } | Role::List { rtl, .. } => Some(*rtl),
            Role::Area(area) => match **area {
                Area::Grid { rtl, .. } => Some(rtl),
                _ => None,
            },
            _ => None,
        };
        let turned = turned.filter(|rtl| *rtl != outer.rtl).map(|rtl| Look {
            rtl,
            ..outer.clone()
        });
        let dir = match &turned {
            Some(l) if l.rtl => " dir=\"rtl\"",
            Some(_) => " dir=\"ltr\"",
            None => "",
        };
        let outer = turned.as_ref().unwrap_or(outer);
        let has = |kind: fn(&Role) -> bool| {
            children
                .iter()
                .any(|c| matches!(c, Child::Element(e) if self.role(*e).is_some_and(kind)))
        };
        let is_simple = self.is_simple(at);
        let (tag, attributes, inner) = match role {
            Role::Paragraph if self.is_only(at) || self.is_only(parent) => {
                return self.children(at, outer, false, depth);
            }
            Role::Paragraph if self.inline[at] => ("span", " class=\"box\"".into(), outer),
            Role::Panel(panel) => {
                let is_line = self.inline[at];
                let is_only = is_simple || self.is_only(at);
                let block = if is_only { block } else { outer };
                let css = self.panel(panel, is_line);
                let tag = if is_line { "span" } else { "div" };
                (tag, self.block_on(block, outer, &css), block)
            }
            Role::Area(area) => {
                let (class, css) = self.area(area);
                let mut attributes = self.class(css);
                if !class.is_empty() {
                    attributes = match attributes.strip_prefix(" class=\"") {
                        Some(rest) => format!(" class=\"{class} {rest}"),
                        None => format!(" class=\"{class}\""),
                    };
                }
                ("div", attributes + dir, outer)
            }
            Role::Ornament { .. } if self.inline[at] => {
                return self.children(at, outer, false, depth);
            }
            Role::Ornament { .. } => ("div", " class=\"shape\"".into(), outer),
            Role::Paragraph if is_simple => ("p", self.block(block, outer), block),
            Role::Title => ("h1", self.block(block, outer), block),
            Role::Heading(level, _) => {
                let tag = match level.saturating_add(self.down) {
                    0 | 1 => "h1",
                    2 => "h2",
                    3 => "h3",
                    4 => "h4",
                    5 => "h5",
                    _ => "h6",
                };
                (tag, self.block(block, outer), block)
            }
            Role::Code => {
                let attributes = self.block(block, outer);
                let _ = write!(self.out, "<pre{attributes}><code>");
                self.children(at, block, true, depth)?;
                self.out.push_str("</code></pre>\n");
                return Ok(());
            }
            // Without marks of their own some readers do not say it is a list.
            Role::List { numbered, .. } => (
                if *numbered { "ol" } else { "ul" },
                format!(" role=\"list\"{dir}"),
                outer,
            ),
            Role::Entry(level) => return self.entry(at, *level, outer, depth),
            Role::Item => ("li", String::new(), outer),
            Role::Label => ("span", " class=\"label\"".into(), outer),
            Role::Table { .. } => ("table", dir.to_owned(), outer),
            Role::Head => ("thead", String::new(), outer),
            Role::Rows => ("tbody", String::new(), outer),
            Role::Foot => ("tfoot", String::new(), outer),
            Role::Row => ("tr", String::new(), outer),
            Role::Cell {
                heads,
                columns,
                rows,
                ground,
            } => {
                let mut attributes = String::new();
                for (name, n) in [("colspan", columns), ("rowspan", rows)] {
                    if *n > 1 {
                        let _ = write!(attributes, " {name}=\"{n}\"");
                    }
                }
                let scope = scope(*heads);
                if let Some(scope) = scope {
                    let _ = write!(attributes, " scope=\"{scope}\"");
                }
                let is_only = is_simple || self.is_only(at);
                let block = if is_only { block } else { outer };
                if is_only || ground.is_some() {
                    let ground = ground.map(|c| format!("background:{};", css_color(c)));
                    attributes.push_str(&self.block_on(block, outer, &ground.unwrap_or_default()));
                }
                let tag = if scope.is_some() { "th" } else { "td" };
                (tag, attributes, block)
            }
            Role::Body | Role::Note if is_simple || self.is_only(at) => {
                ("div", self.block(block, outer), block)
            }
            Role::Figure(_) if self.inline[at] => {
                return self.children(at, outer, false, depth);
            }
            Role::Formula(_) if self.inline[at] => {
                return self.children(at, outer, false, depth);
            }
            Role::Formula(_) => ("div", " class=\"formula\"".into(), outer),
            Role::Figure(_) => ("figure", String::new(), outer),
            Role::Part if has(|r| *r == Role::Caption) => ("figure", String::new(), outer),
            Role::Caption => {
                let tag = match self.role(parent) {
                    Some(Role::Figure(_) | Role::Part) => "figcaption",
                    _ if is_simple => "p",
                    _ => "div",
                };
                (tag, self.block(block, outer), block)
            }
            Role::Quote => ("blockquote", String::new(), outer),
            Role::Contents => {
                self.out.push_str("<nav>\n<ul class=\"contents\">\n");
                self.children(at, outer, false, depth)?;
                self.out.push_str("</ul>\n</nav>\n");
                return Ok(());
            }
            Role::Link | Role::Field | Role::Artifact(_) => {
                return self.children(at, outer, false, depth);
            }
            Role::Part | Role::Paragraph | Role::Body | Role::Note => ("div", String::new(), outer),
        };
        // A place in front of rows and cells cannot have a name there.
        let is_text = matches!(
            tag,
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "td" | "th"
        ) || tag == "figure";
        let mut id = None;
        if is_text {
            for child in children {
                if let Child::Anchor(label) = child {
                    self.waiting.push(label);
                }
            }
            // The first one becomes the name of the element.
            let waiting = std::mem::take(&mut self.waiting);
            for label in waiting {
                if id.is_none() {
                    id = self.name(label);
                } else {
                    self.waiting.push(label);
                }
            }
        }
        if tag == "table" {
            self.out.push_str("<div class=\"wide\">");
        }
        let _ = write!(self.out, "<{tag}");
        if let Some(id) = id {
            let _ = write!(self.out, " id=\"{id}\"");
        }
        let _ = write!(self.out, "{attributes}>");
        let lines = matches!(
            tag,
            "ul" | "ol" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "figure" | "blockquote"
        ) || (tag == "div" && !is_simple);
        if lines {
            self.out.push('\n');
        }
        self.children(at, inner, false, depth)?;
        if *role == Role::Note {
            self.ways_back(children);
        }
        let _ = write!(self.out, "</{tag}>");
        if tag == "table" {
            self.out.push_str("</div>");
        }
        if tag != "span" {
            self.out.push('\n');
        }
        Ok(())
    }

    /// A list, a table or the like where only text may stand, such as in a
    /// heading.
    fn in_line(
        &mut self,
        at: usize,
        role: &Role,
        block: &Look,
        outer: &Look,
        depth: usize,
    ) -> Result<(), String> {
        let (name, css) = match role {
            Role::List { .. } => ("list", "display:inline-block;"),
            Role::Item => ("listitem", "display:block;"),
            Role::Table { .. } => ("table", "display:inline-table;"),
            Role::Head | Role::Rows | Role::Foot => ("rowgroup", "display:table-row-group;"),
            Role::Row => ("row", "display:table-row;"),
            Role::Cell { heads, .. } => (
                match scope(*heads) {
                    None => "cell",
                    Some("row") => "rowheader",
                    Some(_) => "columnheader",
                },
                "display:table-cell;padding:0 .5rem 0 0;",
            ),
            Role::Code => ("", "display:inline-block;white-space:pre-wrap;"),
            _ => ("", "display:inline-block;"),
        };
        let is_text = matches!(role, Role::Code | Role::Paragraph | Role::Cell { .. });
        let inner = if is_text { block } else { outer };
        let mut css = if is_text {
            self.css(block, outer, true) + css
        } else {
            css.to_owned()
        };
        if let Role::Panel(panel) = role {
            css = self.panel(panel, true);
        }
        if let Role::Area(area) = role {
            css = self.area(area).1;
            css.push_str(match **area {
                Area::Grid { .. } => "display:inline-grid;",
                Area::Row { .. } => "display:inline-flex;",
                _ => "display:inline-block;",
            });
        }
        let class = self.class(css);
        let role_is = if name.is_empty() {
            String::new()
        } else {
            format!(" role=\"{name}\"")
        };
        let _ = write!(self.out, "<span{class}{role_is}>");
        self.children(at, inner, *role == Role::Code, depth)?;
        self.out.push_str("</span>");
        Ok(())
    }

    /// Links from a note to where it is called.
    fn ways_back(&mut self, children: &[Child]) {
        for child in children {
            if let Child::Anchor(label) = child
                && self.notes.get(&**label) == Some(&true)
                && let Some(n) = self.targets.get(&**label)
            {
                let _ = write!(
                    self.out,
                    " <a href=\"#r{n}\" role=\"doc-backlink\">\u{21a9}\u{fe0e}</a>"
                );
            }
        }
    }

    fn field(&mut self, placed: &Placed) {
        let field = &*placed.field;
        let name = escape(field.name.trim());
        let words = escape(field.description.as_deref().unwrap_or(&field.name).trim());
        let value = field.value.as_deref().unwrap_or("");
        let mut about = format!(" name=\"{name}\" aria-label=\"{words}\" title=\"{words}\"");
        for (is, what) in [
            (field.required, " required"),
            (
                field.read_only,
                if field.is_button() || !field.options.is_empty() {
                    " disabled"
                } else {
                    " readonly"
                },
            ),
        ] {
            if is {
                about.push_str(what);
            }
        }
        let wide = nums(&[placed.size.w / self.base.size], 2);
        let style = format!(" style=\"width:{wide}rem\"");
        let _ = match field.kind {
            FieldKind::Checkbox | FieldKind::Radio => {
                // Browsers have only one button of a name chosen at a time.
                // The others are pictures of the first one.
                let mut is_chosen = field.checked;
                if field.kind == FieldKind::Radio
                    && let Some((n, chosen, is_there)) = self.twins.get_mut(&radio(placed))
                {
                    if std::mem::replace(is_there, true) {
                        let _ = write!(
                            self.out,
                            "<label class=\"twin q{n}\" for=\"q{n}\" title=\"{words}\"></label>"
                        );
                        return;
                    }
                    is_chosen = *chosen;
                    let _ = write!(about, " id=\"q{n}\"");
                }
                let kind = if field.kind == FieldKind::Radio {
                    "radio"
                } else {
                    "checkbox"
                };
                let value = if value.trim().is_empty() {
                    "Yes"
                } else {
                    value.trim()
                };
                write!(
                    self.out,
                    "<input type=\"{kind}\"{about} value=\"{}\"{}>",
                    escape(value),
                    if is_chosen { " checked" } else { "" }
                )
            }
            FieldKind::Text if field.lines > 1 => {
                let text = escape_lines(value);
                let most = field
                    .max_length
                    .map_or(String::new(), |n| format!(" maxlength=\"{n}\""));
                write!(
                    self.out,
                    "<textarea{about}{style}{most} rows=\"{}\">\n{text}</textarea>",
                    field.lines
                )
            }
            FieldKind::Text => {
                let kind = if field.password { "password" } else { "text" };
                let most = field
                    .max_length
                    .map_or(String::new(), |n| format!(" maxlength=\"{n}\""));
                write!(
                    self.out,
                    "<input type=\"{kind}\"{about}{style}{most} value=\"{}\">",
                    escape(value)
                )
            }
            FieldKind::Choice | FieldKind::List => {
                let size = if field.kind == FieldKind::List {
                    format!(" size=\"{}\"", field.options.len().clamp(2, 10))
                } else {
                    String::new()
                };
                let mut options = String::new();
                let known = field.options.iter().any(|o| o.value == value);
                if !known && field.kind == FieldKind::Choice {
                    let value = escape(value);
                    let _ = write!(
                        options,
                        "<option selected value=\"{value}\">{value}</option>"
                    );
                }
                for option in &field.options {
                    let _ = write!(
                        options,
                        "<option value=\"{}\"{}>{}</option>",
                        escape(&option.value),
                        if known && option.value == value {
                            " selected"
                        } else {
                            ""
                        },
                        escape(&option.text)
                    );
                }
                write!(self.out, "<select{about}{style}{size}>{options}</select>")
            }
            FieldKind::Signature => write!(
                self.out,
                "<span class=\"sign\" role=\"img\" aria-label=\"{words}\"{style}></span>"
            ),
        };
    }
}

/// What radio buttons have in common that are chosen together.
fn radio(placed: &Placed) -> (String, String) {
    let value = placed.field.value.as_deref().unwrap_or("");
    (placed.field.name.trim().into(), value.trim().into())
}

/// Text whose lines stay as they are.
fn escape_lines(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(escape).collect();
    lines.join("\n")
}

/// How everything looks that does not say it itself.
const STYLE: &str = "\
*{box-sizing:border-box}\
body{margin:0 auto;padding:2rem 1.25rem;max-width:46rem;line-height:1.5;overflow-wrap:break-word}\
h1,h2,h3,h4,h5,h6{font:inherit;line-height:1.25;margin:1.6rem 0 .6rem}\
p{margin:0 0 .9rem}\
a{color:inherit}\
svg{max-width:100%;height:auto}\
strong{font-weight:700}\
code,pre{font-family:inherit}\
pre{overflow-x:auto;margin:0 0 .9rem;line-height:1.4}\
pre code{font:inherit}\
figure{margin:1.4rem 0;text-align:center}\
figcaption{margin-top:.5rem}\
figure table{margin:0 auto;text-align:start}\
blockquote{margin:0 0 .9rem;padding-inline-start:1.5rem}\
ul,ol{list-style:none;margin:0 0 .9rem;padding:0}\
li{display:flex;gap:.5rem;margin:.2rem 0}\
li>div{flex:1;min-width:0}\
.contents li{gap:.6rem}\
.wide{overflow-x:auto;margin:0 0 .9rem}\
table{border-collapse:collapse}\
th,td{padding:.35rem .6rem;text-align:start;vertical-align:top;font-weight:inherit;border-bottom:1px solid #8886}\
header{margin-bottom:2rem}\
footer{margin-top:2.5rem}\
.shape{margin:0 0 .9rem}\
.shape svg{display:block}\
.cols,.grid,.row{margin:0 0 .9rem}\
.cols>:is(figure,.wide,.shape,.grid,.row,div[class]),.cols li{break-inside:avoid}\
.cols>:is(h1,h2,h3,h4,h5,h6){break-after:avoid}\
.cols>:first-child{margin-top:0}\
.next{break-after:column}\
.grid{display:grid}\
.grid>*,.row>*{min-width:0}\
.grid>*>:last-child,.row>*>:last-child{margin-bottom:0}\
.row{display:flex;flex-wrap:wrap;row-gap:.5rem}\
.long{column-height:80vh;column-wrap:wrap;row-gap:2rem}\
@supports not (column-wrap:wrap){body .cols.long{columns:auto}}\
@media(max-width:34rem){body .wide-only.grid{display:block}.wide-only>*{margin-bottom:.9rem}}\
.formula{margin:0 0 .9rem;overflow-x:auto}\
.formula svg{display:block;margin:auto}\
.equation{display:flex;align-items:center;gap:.5rem;margin:0 0 .9rem}\
.equation .formula{flex:1;margin:0}\
.box{display:inline-block}\
[role=listitem]>.label{margin-inline-end:.5rem}\
.hold{white-space:nowrap}\
sup,sub{font-size:inherit;line-height:0}\
:is(p,ul,ol,.wide,pre):last-child:is(td>*,th>*,li>div>*,blockquote>*,div[class]>*){margin-bottom:0}\
.notes{margin-top:2.5rem;padding-top:.6rem;border-top:1px solid #8888}\
.notes>div{margin-bottom:.4rem}\
.label{flex:none}\
input,select,textarea{font:inherit;max-width:100%}\
.twin{display:inline-block;width:.8em;height:.8em;border:1px solid;border-radius:50%}\
.sign{display:inline-block;height:3rem;max-width:100%;border-bottom:1px solid}\
@media print{body{max-width:none;padding:0}}";

/// Writes a document that was laid out with its words.
pub fn export_html(
    layout: &Layout,
    info: &Info,
    lang: &str,
    clock: Clock,
) -> Result<String, String> {
    // Most of the text decides what is usual.
    let mut counts: Vec<(Look, usize)> = Vec::new();
    let mut places: Vec<Arc<str>> = Vec::new();
    for page in &layout.pages {
        count(&page.frame, &mut counts, &mut places, 0);
    }
    let usual = counts.iter().max_by_key(|c| c.1);
    let mut base = usual.map_or_else(
        || Look {
            fonts: Arc::from(vec!["Libertinus Serif".to_owned()]),
            size: 11.0,
            weight: 400,
            italic: false,
            color: Color::BLACK,
            lang: lang.into(),
            link: None,
            lines: [false; 3],
            ground: None,
            smallcaps: false,
            up: 0.0,
            rtl: false,
            align: HAlign::Start,
        },
        |c| c.0.clone(),
    );
    base.size = base.size.clamp(SIZES.0, SIZES.1);
    base.lang = lang.into();
    base.align = HAlign::Start;

    let white = Color::Rgb(1.0, 1.0, 1.0, 1.0);
    // The paper that most of the text stands on.
    let paper_of = |page: &Page| {
        let fill = page.fill.as_ref().map(|p| p.color());
        fill.filter(|c| c.to_rgba()[3] > 0.99)
    };
    let mut papers: Vec<(Option<Color>, usize)> = Vec::new();
    for page in &layout.pages {
        let (paper, size) = (paper_of(page), amount(&page.frame, 0));
        let room = papers.len() < 64;
        match papers.iter_mut().find(|(p, _)| *p == paper) {
            Some(known) => known.1 += size,
            None if room => papers.push((paper, size)),
            None => {}
        }
    }
    let most = papers.iter().map(|p| p.1).max();
    let paper = papers.iter().find(|p| Some(p.1) == most);
    let paper = paper.and_then(|p| p.0);
    let ground = paper.unwrap_or(white);
    base.color = readable(base.color, ground, SEEN);

    let mut glyphs = Glyphs::default();
    let mut reader = Reader {
        elements: [ROOT, NOTES, HEADER, FOOTER]
            .map(|_| Element {
                role: None,
                children: Vec::new(),
            })
            .into(),
        known: HashMap::new(),
        loose: None,
        said: HashSet::new(),
        pieces: svg::Pieces::new(&mut glyphs, clock),
        unit: base.size,
        paper: ground,
        ground,
        is_own: true,
        clock,
    };
    let own = |page: &Page| paper_of(page).unwrap_or(white) == ground;
    for page in &layout.pages {
        reader.is_own = own(page);
        reader.frame(&page.frame, None, ROOT, 0)?;
    }
    let mut body: HashSet<String> = HashSet::new();
    for page in &layout.pages {
        // What stands there with a link says more than what stands there without.
        let all = [false, true].map(|links| said(&page.frame, true, links));
        for line in all.iter().flat_map(|a| a.lines()).map(plain) {
            // A heading is the same without its number.
            let rest = line
                .split_once(' ')
                .filter(|(n, _)| n.contains(char::is_numeric) && n.len() <= 12);
            body.extend(rest.map(|(_, rest)| rest.to_owned()));
            body.insert(line);
        }
    }
    for (kind, node) in [
        (ArtifactKind::Header, HEADER),
        (ArtifactKind::Footer, FOOTER),
    ] {
        reader.margin(&layout.pages, kind, node, &body, own)?;
    }
    let elements = reader.elements;

    let mut targets = HashMap::new();
    let there: HashSet<&str> = elements
        .iter()
        .flat_map(|e| &e.children)
        .filter_map(|c| match c {
            Child::Anchor(label) => Some(&**label),
            _ => None,
        })
        .collect();
    for label in places.iter().filter(|l| there.contains(&***l)) {
        let next = targets.len();
        targets.entry(&**label).or_insert(next);
    }
    let mut notes = HashMap::new();
    for child in &elements[NOTES].children {
        if let Child::Element(e) = child {
            for child in &elements[*e].children {
                if let Child::Anchor(label) = child {
                    notes.insert(&**label, false);
                }
            }
        }
    }
    let (inline, forced) = lines(&elements);
    let has_title = elements.iter().any(|e| e.role == Some(Role::Title));
    let mut seen: HashMap<(String, String), bool> = HashMap::new();
    let mut twins = HashMap::new();
    for child in elements.iter().flat_map(|e| &e.children) {
        if let Child::Field(f) = child
            && f.field.kind == FieldKind::Radio
        {
            let key = radio(f);
            let is_chosen = f.field.checked;
            if let Some(before) = seen.get_mut(&key) {
                *before |= is_chosen;
                let next = twins.len();
                twins.entry(key).or_insert((next, false, false)).1 = *before;
            } else {
                seen.insert(key, is_chosen);
            }
        }
    }
    let mut writer = Writer {
        twins,
        elements: &elements,
        out: String::new(),
        styles: HashMap::new(),
        targets,
        reached: HashSet::new(),
        waiting: Vec::new(),
        base: base.clone(),
        ground,
        inline,
        forced,
        down: u8::from(has_title),
        notes,
        link: None,
        clock,
    };
    writer.margin(HEADER, "header", &base)?;
    writer.children(ROOT, &base, false, 0)?;
    if !elements[NOTES].children.is_empty() {
        writer
            .out
            .push_str("<section class=\"notes\" role=\"doc-endnotes\">\n");
        writer.children(NOTES, &base, false, 0)?;
        writer.out.push_str("</section>\n");
    }
    writer.margin(FOOTER, "footer", &base)?;
    writer.arrive();
    writer.check()?;

    let mut out = String::with_capacity(writer.out.len() + 8192);
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"{}\"{}>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src data:; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n<title>{}</title>\n",
        escape(lang),
        if base.rtl { " dir=\"rtl\"" } else { "" },
        escape(info.title.as_deref().unwrap_or("").trim())
    );
    for (name, value) in [
        ("author", info.author.0.join(", ")),
        ("description", info.subject.clone().unwrap_or_default()),
        ("keywords", info.keywords.0.join(", ")),
    ] {
        if !value.trim().is_empty() {
            let _ = writeln!(
                out,
                "<meta name=\"{name}\" content=\"{}\">",
                escape(value.trim())
            );
        }
    }
    let _ = write!(
        out,
        "<style>\n{STYLE}\nbody{{font-family:{};font-weight:{};color:{}{}{}{}}}\n",
        families(&base.fonts),
        base.weight,
        css_color(base.color),
        paper.map_or(String::new(), |c| format!(";background:{}", css_color(c))),
        if base.italic {
            ";font-style:italic"
        } else {
            ""
        },
        if base.smallcaps {
            ";font-variant-caps:small-caps"
        } else {
            ""
        },
    );
    for n in 0..writer.twins.len() {
        let _ = writeln!(
            out,
            "body:has(#q{n}:checked) .q{n}{{background:radial-gradient(currentColor 45%,transparent 50%)}}"
        );
    }
    let mut styles: Vec<(&String, &usize)> = writer.styles.iter().collect();
    styles.sort_by_key(|s| s.1);
    for (css, n) in styles {
        // More weight than the rules for kinds of elements.
        let _ = writeln!(out, "body .s{n}{{{}}}", css.trim_end_matches(';'));
    }
    out.push_str("</style>\n</head>\n<body>\n");
    out.push_str(&writer.out);
    out.push_str("</body>\n</html>\n");
    Ok(out)
}

/// What stands above or below the text of a page.
fn margin_of(page: &Page, kind: ArtifactKind) -> Option<&Group> {
    fn find<'a>(frame: &'a Frame, role: &Role, depth: usize) -> Option<&'a Group> {
        frame.items.iter().find_map(|(_, item)| match item {
            Item::Group(g) if g.tags.iter().any(|t| t.role == *role) => Some(g),
            Item::Group(g) if g.tags.is_empty() && depth < 4 => find(&g.frame, role, depth + 1),
            _ => None,
        })
    }
    find(&page.frame, &Role::Artifact(kind), 0)
}

/// The sign before an address in what is said. No text holds it.
fn is_link(c: char) -> bool {
    c == '\u{1}'
}

/// Adds where a link leads, once for each link.
fn leads<'w>(words: &'w Words, before: &mut Option<&'w str>, out: &mut String) {
    let now = match &words.look.link {
        Some((Destination::Url(url), _)) => Some(&**url),
        _ => None,
    };
    if now != *before
        && let Some(url) = now
    {
        let _ = write!(out, "\u{1}{url}\u{1}");
    }
    *before = now;
}

/// The text of all paragraphs, each on a line of its own, without what stands
/// above and below the text of the page, or without the numbers of pages.
/// `links` adds where links lead.
fn said(frame: &Frame, is_body: bool, links: bool) -> String {
    fn add<'f>(
        frame: &'f Frame,
        is_body: bool,
        mut link: Option<&mut Option<&'f str>>,
        out: &mut String,
        depth: usize,
    ) {
        for (_, item) in &frame.items {
            match item {
                Item::Group(g)
                    if depth < DEPTH
                        && !g.tags.iter().any(|t| matches!(t.role, Role::Artifact(_))) =>
                {
                    add(&g.frame, is_body, link.as_deref_mut(), out, depth + 1);
                }
                Item::Words(w) => {
                    if let Some(link) = &mut link {
                        leads(w, link, out);
                    }
                    // Lines of one paragraph belong together.
                    if is_body || !w.counts {
                        out.push_str(&w.text.replace('\n', " "));
                    }
                    if w.ends {
                        out.push('\n');
                        if let Some(link) = &mut link {
                            **link = None;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = String::new();
    add(frame, is_body, links.then_some(&mut None), &mut out, 0);
    out
}

/// Whether something can be filled in there.
fn has_field(frame: &Frame, depth: usize) -> bool {
    frame.items.iter().any(|(_, item)| match item {
        Item::Field(_) => true,
        Item::Group(g) if depth < DEPTH => has_field(&g.frame, depth + 1),
        _ => false,
    })
}

/// A text with one space between words, and without signs nobody sees.
fn plain(text: &str) -> String {
    let seen = text.replace(['\u{2060}', '\u{200b}', '\u{ad}', '\u{fffc}'], "");
    seen.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How much text a page has.
fn amount(frame: &Frame, depth: usize) -> usize {
    let each = frame.items.iter().map(|(_, item)| match item {
        Item::Group(g) if depth < DEPTH => amount(&g.frame, depth + 1),
        Item::Words(w) => w.text.len(),
        _ => 0,
    });
    each.sum()
}

/// Counts how much text has which look, and notes where links lead.
fn count(frame: &Frame, looks: &mut Vec<(Look, usize)>, places: &mut Vec<Arc<str>>, depth: usize) {
    if depth > DEPTH {
        return;
    }
    for (_, item) in &frame.items {
        match item {
            Item::Group(g)
                if !g
                    .tags
                    .iter()
                    .any(|t| matches!(t.role, Role::Artifact(_) | Role::Cell { .. })) =>
            {
                count(&g.frame, looks, places, depth + 1);
            }
            // Tables do not decide what is usual, but hold links.
            Item::Group(g) if !g.tags.iter().any(|t| matches!(t.role, Role::Artifact(_))) => {
                count(&g.frame, &mut Vec::new(), places, depth + 1);
            }
            Item::Words(w) => {
                if let Some((Destination::Label(label), _)) = &w.look.link {
                    places.push(label.clone());
                }
                let mut plain = w.look.clone();
                plain.link = None;
                plain.lines = [false; 3];
                plain.ground = None;
                plain.up = 0.0;
                let room = looks.len() < 64;
                match looks.iter_mut().find(|(l, _)| *l == plain) {
                    Some(known) => known.1 += w.text.len(),
                    None if room => looks.push((plain, w.text.len())),
                    None => {}
                }
            }
            _ => {}
        }
    }
}
