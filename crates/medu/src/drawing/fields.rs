//! The fields of forms on a page of a PDF file: where they stand, how they
//! look, and what they are worth.
//!
//! A field says both in its file, and nothing makes them agree. Programs that
//! read a form take the value, people see the look.

use std::collections::HashMap;

use hayro_interpret::hayro_syntax::object::{Array, Dict, Name, Object, Rect, Stream};
use hayro_interpret::hayro_syntax::page::Page;
use hayro_interpret::kurbo::{Affine, BezPath, PathEl, Point, Rect as Area, Shape};

use super::pdf::unpacked;
use super::weigh::Layers;

/// The most fields that are looked at on a page.
pub const MAX_FIELDS: usize = 5000;
/// The longest value that is compared.
const MAX_VALUE: usize = 100_000;
/// How many bytes are read in all to learn what the fields of a page hold.
const MAX_READ: usize = 64 << 20;

/// What a field is worth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Worth {
    /// Nothing that could be compared.
    None,
    /// A text that its look has to show, and nothing else.
    Text(String),
    /// The entries that are chosen in a list that shows others too.
    Chosen(Vec<String>),
    /// Whether a box is ticked by its value, and by its look.
    Box(bool, bool),
    /// A secret, which its look does not tell.
    Secret,
    /// So much that it is not compared.
    Large,
}

/// A field on a page.
pub struct Field<'a> {
    pub name: String,
    pub worth: Worth,
    /// How it looks, and the way from there to the page.
    pub look: Option<(Stream<'a>, Affine)>,
    /// Whether a box looks the same with its tick and without.
    is_same: bool,
}

/// What is drawn in a field, or over it.
pub struct Watch {
    /// Where it stands on the page.
    area: Area,
    /// Its letters and where they stand.
    letters: Vec<(String, Area)>,
    /// How many bytes these are.
    size: usize,
    /// Whether all letters have a meaning.
    is_known: bool,
    /// Whether something is drawn at all, and besides letters, frames and
    /// what lies behind them.
    draws: bool,
    draws_more: bool,
    /// Whether something is drawn that could be a tick.
    ticks: bool,
    /// Areas that mark one of several entries.
    marks: Vec<Area>,
}

impl Watch {
    /// `place` is the way from the look to the page.
    pub fn new(look: Option<&Stream<'_>>, place: Affine) -> Self {
        let area = look.and_then(|l| l.dict().get::<[f64; 4]>("BBox"));
        let [x0, y0, x1, y1] = area.unwrap_or_default();
        Self {
            area: place.transform_rect_bbox(Area::new(x0, y0, x1, y1).abs()),
            letters: Vec::new(),
            size: 0,
            is_known: true,
            draws: false,
            draws_more: false,
            ticks: false,
            marks: Vec::new(),
        }
    }

    /// A letter was drawn. `around` is where its outline lies, and `seen` what
    /// can be seen of the page there.
    pub fn letter(&mut self, text: Option<String>, around: Area, seen: Area) {
        let blank = text.as_ref().is_some_and(|t| plain(t).is_empty());
        if !blank && !seen.contains(around.center()) {
            return;
        }
        self.draws |= !blank;
        self.ticks |= !blank;
        match text {
            Some(text) if self.size <= MAX_READ / 64 => {
                self.size += text.len() + 1;
                self.letters.push((text, around));
            }
            _ => self.is_known = false,
        }
    }

    /// A picture was drawn.
    pub fn picture(&mut self, around: Area, seen: Area) {
        if is_there(around.intersect(seen)) {
            self.draws = true;
            self.draws_more = true;
            self.ticks = true;
        }
    }

    /// Something else was drawn: an area, or lines. `path` is on the page.
    pub fn path(&mut self, path: &BezPath, seen: Area, is_filled: bool, is_dark: bool) {
        let around = path.bounding_box();
        let around = around.intersect(seen);
        if around.width() < 0.0 || around.height() < 0.0 {
            return;
        }
        self.draws = true;
        let wide = around.width() / self.area.width().max(1e-6);
        let high = around.height() / self.area.height().max(1e-6);
        if around.width().max(around.height()) < 1.5 {
            return;
        }
        let straight = is_straight(path);
        if is_filled && straight && wide.min(high) < 0.9 {
            if self.marks.len() < 100 {
                self.marks.push(around);
            }
            // What marks an entry lies behind letters.
            self.draws_more |= is_dark;
        } else {
            self.draws_more |= wide.max(high) < 0.9;
        }
        // Frames are closed and about as large as the box, or drawn side by
        // side; ticks and crosses are open lines, or smaller.
        let small = wide.min(high);
        let ends = path.elements().contains(&PathEl::ClosePath);
        let is_frame = (is_filled || ends) && small >= 0.85
            || (is_round(path) || straight && ends) && small >= 0.5
            || straight && path.elements().len() <= 2 && wide.max(high) >= 0.85;
        self.ticks |= !is_frame || (is_filled && is_dark && wide.max(high) < 0.85);
    }

    /// Something that hides what lies below was drawn, in this field or in one
    /// that came later. Gives back how much work it was to find out.
    pub fn cover(&mut self, path: &BezPath, around: Area) -> usize {
        if !is_there(around.intersect(self.area)) || self.letters.is_empty() {
            return 1;
        }
        let mut work = self.letters.len();
        self.letters.retain(|(_, letter)| {
            let at = letter.center();
            let is_hidden = around.contains(at) && {
                work += path.elements().len();
                path.winding(at) != 0
            };
            !is_hidden
        });
        work
    }

    /// Its text in the order in which it is drawn. `only` takes the letters
    /// of certain areas.
    fn text(&self, only: Option<&[Area]>) -> String {
        let is_wanted = |at: Point| only.is_none_or(|all| all.iter().any(|a| a.contains(at)));
        let letters = self.letters.iter();
        let letters = letters.filter(|(_, around)| is_wanted(around.center()));
        letters.map(|(text, _)| text.as_str()).collect()
    }
}

fn is_there(area: Area) -> bool {
    area.width() > 0.0 && area.height() > 0.0
}

/// Whether an outline has only lines along the sides of the page.
fn is_straight(path: &BezPath) -> bool {
    let mut last = Point::ZERO;
    path.elements().iter().all(|e| match *e {
        PathEl::MoveTo(p) => {
            last = p;
            true
        }
        PathEl::LineTo(p) => {
            let is_so = (p.x - last.x).abs() < 0.05 || (p.y - last.y).abs() < 0.05;
            last = p;
            is_so
        }
        PathEl::ClosePath => true,
        _ => false,
    })
}

/// Whether an outline is closed and turns in one way only, such as a circle.
fn is_round(path: &BezPath) -> bool {
    let mut all = Vec::new();
    let mut ends = 0;
    for e in path.elements().iter().take(1000) {
        match *e {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => all.push(p),
            PathEl::QuadTo(a, p) => all.extend([a, p]),
            PathEl::CurveTo(a, b, p) => all.extend([a, b, p]),
            PathEl::ClosePath => ends += 1,
        }
    }
    let (Some(first), Some(last)) = (all.first().copied(), all.last().copied()) else {
        return false;
    };
    all.dedup_by(|a, b| a.distance(*b) < 0.01);
    if ends > 1 || (ends == 0 && first.distance(last) > 0.1) || all.len() < 4 {
        return false;
    }
    let turn = |i: usize| {
        let at = |i: usize| all[i % all.len()];
        let (a, b) = (at(i + 1) - at(i), at(i + 2) - at(i + 1));
        a.cross(b)
    };
    let turns = || (0..all.len()).map(turn);
    turns().all(|t| t > -0.01) || turns().all(|t| t < 0.01)
}

impl Field<'_> {
    /// Whether somebody filled it in.
    pub fn is_filled(&self) -> bool {
        match &self.worth {
            Worth::None => false,
            Worth::Text(text) => !plain(text).is_empty(),
            Worth::Chosen(all) => !all.is_empty(),
            Worth::Box(by_value, by_look) => *by_value || *by_look,
            Worth::Secret | Worth::Large => true,
        }
    }

    /// What there is to say if it looks other than it is worth.
    pub fn differs(&self, watch: &Watch) -> Option<String> {
        let name = &self.name;
        let short = |text: &str| -> String {
            let mut out: String = text.trim().chars().take(60).collect();
            if text.trim().chars().nth(60).is_some() {
                out.push('…');
            }
            out
        };
        let unread = || {
            Some(format!(
                "shows the field \"{name}\" in letters without a meaning, so it is not known whether that is its value"
            ))
        };
        match &self.worth {
            Worth::None => None,
            Worth::Large => Some(format!(
                "has so much in the field \"{name}\" that its look was not compared with its value"
            )),
            Worth::Secret => {
                let shown = watch.text(None);
                let tells = shown.chars().any(char::is_alphanumeric) || !watch.is_known;
                tells.then(|| {
                    format!(
                        "shows letters in the field \"{name}\", which is for a password that nobody is to see"
                    )
                })
            }
            Worth::Box(true, false) => Some(format!(
                "shows the box \"{name}\" without a tick, while its value is that it has one"
            )),
            Worth::Box(false, true) => Some(format!(
                "shows the box \"{name}\" with a tick, while its value is that it has none"
            )),
            Worth::Box(..) if self.is_same => Some(format!(
                "shows the box \"{name}\", which looks the same with a tick and without"
            )),
            Worth::Box(true, true) => (!watch.draws).then(|| {
                format!(
                    "shows nothing in the box \"{name}\", while its value is that it has a tick"
                )
            }),
            Worth::Box(false, false) => watch.ticks.then(|| {
                format!(
                    "shows something in the box \"{name}\" that may be a tick, while its value is that it has none"
                )
            }),
            Worth::Text(value) => {
                if self.look.is_none() {
                    return self.is_filled().then(|| {
                        format!(
                            "does not show the field \"{name}\", since the file does not say how it looks; its value is \"{}\"",
                            short(value)
                        )
                    });
                }
                if !watch.is_known {
                    return unread();
                }
                let shown = watch.text(None);
                if plain(&shown) != plain(value) {
                    if plain(&shown).is_empty() {
                        return Some(format!(
                            "shows no letters in the field \"{name}\" that can be seen, while its value is \"{}\"",
                            short(value)
                        ));
                    }
                    return Some(format!(
                        "shows \"{}\" in the field \"{name}\", while its value is \"{}\"",
                        short(&shown),
                        short(value)
                    ));
                }
                watch.draws_more.then(|| {
                    format!(
                        "shows something else than letters in the field \"{name}\", whose value is \"{}\"",
                        short(value)
                    )
                })
            }
            Worth::Chosen(values) => {
                if self.look.is_some() && !watch.is_known {
                    return unread();
                }
                let shown = plain(&watch.text(None));
                if let Some(missing) = values.iter().find(|v| !shown.contains(&plain(v))) {
                    return Some(format!(
                        "does not show \"{}\" in the list \"{name}\", while that is its value",
                        short(missing)
                    ));
                }
                if watch.marks.is_empty() {
                    return None;
                }
                let marked = plain(&watch.text(Some(&watch.marks)));
                let other = values.iter().find(|v| !marked.contains(&plain(v)));
                if other.is_none() && !(values.is_empty() && !marked.is_empty()) {
                    return None;
                }
                Some(format!(
                    "marks \"{}\" in the list \"{name}\", while its value is \"{}\"",
                    short(&marked),
                    short(&values.join(", "))
                ))
            }
        }
    }
}

/// A text without what a look may write in another way: spaces, line ends and
/// letters that were joined.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{fb00}' => out.push_str("ff"),
            '\u{fb01}' => out.push_str("fi"),
            '\u{fb02}' => out.push_str("fl"),
            '\u{fb03}' => out.push_str("ffi"),
            '\u{fb04}' => out.push_str("ffl"),
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{feff}' => {}
            c if c.is_whitespace() || c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// What text of a PDF stands for (ISO 32000-2, 7.9.2).
fn text(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(b"\xfe\xff") {
        let units: Vec<u16> = rest
            .as_chunks()
            .0
            .iter()
            .map(|two| u16::from_be_bytes(*two))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = data.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 31] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž',
    ];
    data.iter()
        .map(|b| match b {
            0x18..=0x1f => LOW[usize::from(b - 0x18)],
            0x80..=0x9e => HIGH[usize::from(b - 0x80)],
            0xa0 => '€',
            b => char::from(*b),
        })
        .collect()
}

/// Counts what is read, since a small file can name the same value often.
struct Reader {
    left: usize,
}

/// There is more to read than is read.
struct TooMuch;

impl Reader {
    fn take(&mut self, bytes: usize) -> Result<(), TooMuch> {
        match self.left.checked_sub(bytes.saturating_add(16)) {
            Some(left) => {
                self.left = left;
                Ok(())
            }
            None => {
                self.left = 0;
                Err(TooMuch)
            }
        }
    }

    fn text(&mut self, data: &[u8]) -> Result<Option<String>, TooMuch> {
        self.take(data.len())?;
        if data.len() > MAX_VALUE {
            return Err(TooMuch);
        }
        Ok(Some(text(data)))
    }

    /// A value that is text, whether it stands there or in a part of its own.
    fn written(&mut self, value: &Object<'_>) -> Result<Option<String>, TooMuch> {
        match value {
            Object::String(s) => self.text(s.as_bytes()),
            Object::Name(n) => self.text(n),
            Object::Stream(s) => {
                // Finding that it is too long is work too.
                self.take(MAX_VALUE)?;
                let size = unpacked(s, MAX_VALUE).ok_or(TooMuch)?;
                self.take(size.bytes)?;
                match s.decoded_data() {
                    Ok(data) => self.text(&data),
                    Err(_) => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// The field a place belongs to, and those above it, from the inside out.
    fn chain<'a>(&mut self, widget: &Dict<'a>) -> Result<Vec<Dict<'a>>, TooMuch> {
        let mut all = vec![widget.clone()];
        while all.len() < 32
            && let Some(next) = all.last().and_then(|d| d.get::<Dict<'a>>("Parent"))
        {
            self.take(next.data().len())?;
            all.push(next);
        }
        Ok(all)
    }

    fn name(&mut self, chain: &[Dict<'_>]) -> Result<String, TooMuch> {
        let mut names = Vec::new();
        for dict in chain {
            if let Some(name) = dict.get::<Object<'_>>("T") {
                names.extend(self.written(&name)?);
            }
        }
        names.reverse();
        Ok(names.join(".").chars().take(60).collect())
    }

    /// The names under which the entries of a list are kept and shown.
    fn options(&mut self, options: Option<Object<'_>>) -> Result<HashMap<String, String>, TooMuch> {
        let mut out = HashMap::new();
        let Some(Object::Array(options)) = options else {
            return Ok(out);
        };
        self.take(options.data().len())?;
        for two in options.iter::<Object<'_>>() {
            let Object::Array(two) = two else {
                continue;
            };
            self.take(two.data().len())?;
            let mut two = two.iter::<Object<'_>>();
            if let (Some(kept), Some(shown)) = (two.next(), two.next())
                && let (Some(kept), Some(shown)) = (self.written(&kept)?, self.written(&shown)?)
            {
                out.entry(kept).or_insert(shown);
            }
        }
        Ok(out)
    }

    fn worth(&mut self, chain: &[Dict<'_>], widget: &Dict<'_>) -> Result<Worth, TooMuch> {
        // Fields take over what those above them say.
        fn first<'a>(chain: &[Dict<'a>], key: &str) -> Option<Object<'a>> {
            chain.iter().find_map(|d| d.get::<Object<'a>>(key))
        }
        let kind = first(chain, "FT").and_then(Object::into_name);
        let flags = chain
            .iter()
            .find_map(|d| d.get::<u32>("Ff"))
            .unwrap_or_default();
        let has = |bit: u32| flags & (1 << (bit - 1)) != 0;
        let value = first(chain, "V");
        Ok(match kind.as_deref() {
            Some(b"Tx") if has(14) => Worth::Secret,
            Some(b"Tx") => {
                let text = value.as_ref().map(|v| self.written(v)).transpose()?;
                Worth::Text(text.flatten().unwrap_or_default())
            }
            Some(b"Ch") => {
                let mut all = Vec::new();
                match &value {
                    Some(Object::Array(several)) => {
                        self.take(several.data().len())?;
                        for one in several.iter::<Object<'_>>() {
                            all.extend(self.written(&one)?);
                        }
                    }
                    Some(one) => all.extend(self.written(one)?),
                    None => {}
                }
                // Nobody chooses that many, and each is looked for.
                if all.len() > 1000 {
                    return Err(TooMuch);
                }
                if !all.is_empty() {
                    let names = self.options(first(chain, "Opt"))?;
                    for one in &mut all {
                        // An entry may be shown by another name than it is kept.
                        if let Some(shown) = names.get(one) {
                            self.take(shown.len())?;
                            one.clone_from(shown);
                        }
                    }
                }
                all.retain(|v| !plain(v).is_empty());
                if has(18) {
                    Worth::Text(all.pop().unwrap_or_default())
                } else {
                    Worth::Chosen(all)
                }
            }
            // Buttons that only do something have no value.
            Some(b"Btn") if !has(17) => {
                let states = states(widget);
                let is_on = |name: Option<Name<'_>>| {
                    name.is_some_and(|n| {
                        *n != *b"Off" && states.as_ref().is_none_or(|s| s.contains_key(&*n))
                    })
                };
                Worth::Box(
                    is_on(value.and_then(Object::into_name)),
                    is_on(widget.get("AS")),
                )
            }
            _ => Worth::None,
        })
    }

    /// Whether a box has a look without a tick that is that with one.
    fn is_same(&mut self, widget: &Dict<'_>) -> Result<bool, TooMuch> {
        let Some(states) = states(widget) else {
            return Ok(false);
        };
        let Some(off) = states.get::<Stream<'_>>("Off") else {
            return Ok(false);
        };
        fn uses<'a>(look: &Stream<'a>) -> Option<&'a [u8]> {
            let used = look.dict().get::<Dict<'a>>("Resources")?;
            Some(used.data())
        }
        for name in states.keys().take(20) {
            if *name == *b"Off" {
                continue;
            }
            let Some(on) = states.get::<Stream<'_>>(&*name) else {
                continue;
            };
            let (a, b) = (off.raw_data(), on.raw_data());
            if a.len() == b.len() && !a.is_empty() {
                self.take(a.len())?;
                if a == b && uses(&off) == uses(&on) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// The looks of a box by their names.
fn states<'a>(widget: &Dict<'a>) -> Option<Dict<'a>> {
    widget.get::<Dict<'a>>("AP")?.get::<Dict<'a>>("N")
}

/// The look of a field and where it stands, as ISO 32000-2, 12.5.5 says.
fn look<'a>(widget: &Dict<'a>) -> Option<(Stream<'a>, Affine)> {
    let look = match widget.get::<Dict<'a>>("AP")?.get::<Object<'a>>("N")? {
        Object::Stream(look) => look,
        Object::Dict(states) => {
            let state = widget.get::<Name<'_>>("AS");
            states.get::<Stream<'a>>(state.as_deref().unwrap_or(b"Off"))?
        }
        _ => return None,
    };
    let place = widget.get::<Rect>("Rect")?;
    let dict = look.dict();
    let [x0, y0, x1, y1] = dict.get::<[f64; 4]>("BBox")?;
    let own = Affine::new(
        dict.get::<[f64; 6]>("Matrix")
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
    );
    let area = hayro_interpret::kurbo::Rect::new(x0, y0, x1, y1).abs();
    let area = (own * area.to_path(0.1)).bounding_box();
    let (x0, y0) = (place.x0, place.y0);
    let (w, h) = (place.x1 - x0, place.y1 - y0);
    if !(area.width() > 0.0 && area.height() > 0.0 && w > 0.0 && h > 0.0) {
        return None;
    }
    let (sx, sy) = (w / area.width(), h / area.height());
    let to = Affine::new([sx, 0.0, 0.0, sy, x0 - sx * area.x0, y0 - sy * area.y0]);
    let all = to * own;
    all.is_finite().then_some((look, all))
}

/// The fields of a page.
#[derive(Default)]
pub struct Found<'a> {
    /// Those that can be seen.
    pub seen: Vec<Field<'a>>,
    /// How many are filled in and hidden.
    pub hidden: usize,
    /// Whether there are more than are looked at.
    pub has_more: bool,
}

/// Looks for the fields of a page.
pub fn of<'a>(page: &Page<'a>, layers: &Layers<'_>) -> Found<'a> {
    let mut found = Found::default();
    let Some(all) = page.raw().get::<Array<'a>>("Annots") else {
        return found;
    };
    let mut reader = Reader { left: MAX_READ };
    let mut count = 0;
    for widget in all.iter::<Dict<'a>>() {
        if count == MAX_FIELDS || reader.take(widget.data().len()).is_err() {
            found.has_more = true;
            break;
        }
        if widget.get::<Name<'_>>("Subtype").as_deref() != Some(b"Widget") {
            continue;
        }
        count += 1;
        let Ok(chain) = reader.chain(&widget) else {
            found.has_more = true;
            break;
        };
        // Hidden, or not for the screen.
        let flags = widget.get::<u32>("F").unwrap_or(0);
        let is_hidden =
            flags & (1 << 1 | 1 << 5) != 0 || layers.hides(&widget) || layers.is_off(&widget);
        let mut field = Field {
            name: reader.name(&chain).unwrap_or_else(|_| "…".into()),
            worth: reader.worth(&chain, &widget).unwrap_or(Worth::Large),
            look: None,
            is_same: false,
        };
        if is_hidden {
            found.hidden += usize::from(field.is_filled());
            continue;
        }
        field.look = look(&widget);
        if matches!(field.worth, Worth::Box(..)) {
            field.is_same = reader.is_same(&widget).unwrap_or_default();
        }
        found.seen.push(field);
    }
    found
}
