//! The fields of forms on a page of a PDF file: where they stand, how they
//! look, and what they are worth.
//!
//! A field says both in its file, and nothing makes them agree. Programs that
//! read a form take the value, people see the look.

use std::collections::HashMap;

use hayro_interpret::hayro_syntax::object::{Array, Dict, Name, Object, Rect, Stream};
use hayro_interpret::hayro_syntax::page::Page;
use hayro_interpret::kurbo::{Affine, Shape};

use super::pdf::unpacked;
use super::watch::Watch;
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
    /// Whether it is a list that opens.
    opens: bool,
    /// Whether a script of the file writes the value in a way of its own, such
    /// as with two decimal places.
    is_formatted: bool,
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
            let text = text.replace('\u{ad}', "-");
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
            worth if watch.is_large || *worth == Worth::Large => Some(format!(
                "has so much in the field \"{name}\" that its look was not compared with its value"
            )),
            Worth::Large => None,
            Worth::Secret => {
                let shown = watch.text();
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
            Worth::Box(true, true) => (!watch.is_ticked).then(|| {
                format!(
                    "shows nothing in the box \"{name}\" that looks like a tick, while its value is that it has one"
                )
            }),
            Worth::Box(false, false) => watch.is_ticked.then(|| {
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
                let shown = watch.text();
                let is_so = is_alike(&shown, value)
                    || self.is_formatted && is_same_number(&shown, value);
                if !is_so {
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
                for (is_so, how) in [
                    (watch.is_covered, "that are covered in part"),
                    (watch.is_cut, "that are cut off in part"),
                    (watch.is_odd, "that are turned, blurred or lie over each other"),
                ] {
                    if is_so {
                        return Some(format!(
                            "shows letters in the field \"{name}\" {how}, so that they may look like others; its value is \"{}\"",
                            short(value)
                        ));
                    }
                }
                (watch.draws_more || watch.draws_button && !self.opens).then(|| {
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
                let shown = plain(&watch.text());
                if let Some(missing) = values.iter().find(|v| !holds(&shown, v)) {
                    return Some(format!(
                        "does not show \"{}\" in the list \"{name}\", while that is its value",
                        short(missing)
                    ));
                }
                if watch.is_covered || watch.is_odd {
                    return Some(format!(
                        "shows letters in the list \"{name}\" that are covered, turned or lie over each other, so that they may look like others"
                    ));
                }
                let Some(mut marked) = watch.marked() else {
                    let is_all = values.iter().map(|v| plain(v).len()).sum::<usize>() == shown.len();
                    return (!values.is_empty() && !is_all).then(|| {
                        format!(
                            "does not mark in the list \"{name}\" that \"{}\" is its value",
                            short(&values.join(", "))
                        )
                    });
                };
                marked.retain(|m| !plain(m).is_empty());
                let are_worth = marked.iter().all(|m| values.iter().any(|v| is_alike(m, v)));
                let are_marked = values.iter().all(|v| marked.iter().any(|m| is_alike(m, v)));
                if are_worth && are_marked {
                    return None;
                }
                let marked = marked.join(", ");
                Some(format!(
                    "marks \"{}\" in the list \"{name}\", while its value is \"{}\"",
                    short(&marked),
                    short(&values.join(", "))
                ))
            }
        }
    }
}

/// Whether letters are written from right to left.
fn is_turned(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// Whether two texts are the same for those who read them. Looks have letters
/// in the order in which they stand, which is not the one in which they are
/// read if some go from right to left.
fn is_alike(shown: &str, value: &str) -> bool {
    // A place for a hyphen shows one, if it is there at all.
    let shown = plain(&shown.replace('\u{ad}', "-"));
    if value.contains('\u{ad}') && shown == plain(&value.replace('\u{ad}', "-")) {
        return true;
    }
    let value = plain(value);
    if shown == value {
        return true;
    }
    if !value.contains(is_turned) {
        return false;
    }
    // Brackets are turned too, and are named by what they were or became.
    let same = |text: &str| -> String {
        text.chars()
            .map(|c| match c {
                ')' | '(' => '(',
                '[' | ']' => '[',
                '<' | '>' => '<',
                c => c,
            })
            .collect()
    };
    let shown = same(&shown);
    let stands = |level| {
        let info = unicode_bidi::BidiInfo::new(&value, Some(level));
        let all = info.paragraphs.iter();
        let all = all.map(|p| info.reorder_line(p, p.range.clone()).into_owned());
        same(&all.collect::<String>()) == shown
    };
    stands(unicode_bidi::Level::rtl()) || stands(unicode_bidi::Level::ltr())
}

/// Whether the plain text of a list has an entry.
fn holds(shown: &str, entry: &str) -> bool {
    let entry = plain(entry);
    if !entry.contains(is_turned) {
        return shown.contains(&entry);
    }
    let turned: String = entry.chars().rev().collect();
    shown.contains(&entry) || shown.contains(&turned)
}

/// Whether a number is shown as it is, but for how it is written: with groups,
/// another sign for the decimal places, fewer or more of these, a currency.
fn is_same_number(shown: &str, value: &str) -> bool {
    let Ok(value) = value.trim().replace(',', ".").parse::<f64>() else {
        return false;
    };
    let shown = shown.trim();
    // Telephone numbers and the like are numbers with signs in between.
    let groups: Vec<usize> = shown
        .split(|c: char| !c.is_ascii_digit())
        .map(str::len)
        .filter(|n| *n > 0)
        .collect();
    let digits: String = shown.chars().filter(char::is_ascii_digit).collect();
    if matches!(groups[..], [3, 2, 4] | [3, 3, 4] | [3, 4] | [5, 4])
        && shown.starts_with(|c: char| c == '(' || c.is_ascii_digit())
        && shown
            .chars()
            .all(|c| c.is_ascii_digit() || "()- ".contains(c))
        && digits.parse::<f64>().is_ok_and(|d| d == value)
    {
        return true;
    }
    let is_below = shown.contains(['-', '\u{2212}', '(']);
    let is_share = shown.contains('%');
    let digits: String = shown
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        .collect();
    let digits = digits.trim_matches(['.', ',']);
    let others = shown.chars().filter(|c| c.is_alphabetic()).count();
    if digits.is_empty() || digits.len() > 40 || others > 4 {
        return false;
    }
    let want = value.abs() * if is_share { 100.0 } else { 1.0 };
    // The last sign parts off the decimal places, or only groups.
    let by_sign = digits.rfind(['.', ',']);
    let number = |cut: Option<usize>| {
        let (whole, rest) = cut.map_or((digits, ""), |at| (&digits[..at], &digits[at + 1..]));
        // Groups have three digits, or two in India before the last one.
        let mut groups = whole.rsplit(['.', ',']);
        let first = groups.next().unwrap_or_default();
        let groups: Vec<usize> = groups.map(str::len).collect();
        let is_even = groups.split_last().is_none_or(|(last, others)| {
            first.len() == 3
                && (1..=3).contains(last)
                && (others.iter().all(|n| *n == 3) || others.iter().all(|n| *n == 2) && *last <= 2)
        });
        if !is_even {
            return false;
        }
        let whole: String = whole.chars().filter(char::is_ascii_digit).collect();
        let places = rest.len() as i32;
        let got: Result<f64, _> = format!("{whole}.{rest}0").parse();
        got.is_ok_and(|got| (got - want).abs() <= 0.5000001 * 10f64.powi(-places))
    };
    (value < 0.0) == is_below && (number(by_sign) || number(None))
}

/// A text without what a look may write in another way: spaces, line ends,
/// letters that were joined, and accents that stand on their own.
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
            '\u{300}'..='\u{36f}' => match out.pop() {
                Some(letter) => crate::bib::latex::accented(letter, c, &mut out),
                None => out.push(c),
            },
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
    // Not in the standard, and written all the same.
    if let Some(rest) = data.strip_prefix(b"\xff\xfe") {
        let units = rest
            .as_chunks()
            .0
            .iter()
            .map(|two| u16::from_le_bytes(*two));
        return String::from_utf16_lossy(&units.collect::<Vec<_>>());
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

    fn worth(
        &mut self,
        chain: &[Dict<'_>],
        widget: &Dict<'_>,
        looks: &Looks<'_>,
    ) -> Result<Worth, TooMuch> {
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
                let states = looks.states();
                // Some programs write the name as a text.
                let value = match value {
                    Some(Object::String(s)) => Some(s.as_bytes().to_vec()),
                    value => value.and_then(Object::into_name).map(|n| n.to_vec()),
                };
                // A box on its own has no others its value could be about.
                let is_alone = !has(16) && widget.contains_key("T");
                let is_on = |name: Option<Vec<u8>>| {
                    name.is_some_and(|n| {
                        n != b"Off" && (is_alone || states.is_none_or(|s| s.contains_key(&n)))
                    })
                };
                Worth::Box(
                    is_on(value),
                    is_on(widget.get::<Name<'_>>("AS").map(|n| n.to_vec())),
                )
            }
            _ => Worth::None,
        })
    }

    /// Whether a box has a look without a tick that is that with one.
    fn is_same(&mut self, looks: &Looks<'_>) -> Result<bool, TooMuch> {
        let Some(states) = looks.states() else {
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

/// How a field looks: in one way, or by the names of its states.
enum Looks<'a> {
    None,
    One(Stream<'a>),
    Many(Dict<'a>),
}

impl<'a> Looks<'a> {
    fn states(&self) -> Option<&Dict<'a>> {
        match self {
            Self::Many(states) => Some(states),
            _ => None,
        }
    }
}

impl Reader {
    /// Reads them once, since many fields can name a dictionary that is large.
    fn looks<'a>(&mut self, widget: &Dict<'a>) -> Result<Looks<'a>, TooMuch> {
        let Some(all) = widget.get::<Dict<'a>>("AP") else {
            return Ok(Looks::None);
        };
        self.take(all.data().len())?;
        Ok(match all.get::<Object<'a>>("N") {
            Some(Object::Stream(look)) => {
                self.take(look.dict().data().len())?;
                Looks::One(look)
            }
            Some(Object::Dict(states)) => {
                self.take(states.data().len())?;
                Looks::Many(states)
            }
            _ => Looks::None,
        })
    }
}

/// The look of a field and where it stands, as ISO 32000-2, 12.5.5 says.
fn look<'a>(widget: &Dict<'a>, looks: Looks<'a>) -> Option<(Stream<'a>, Affine)> {
    let look = match looks {
        Looks::One(look) => look,
        Looks::Many(states) => {
            let state = widget.get::<Name<'_>>("AS");
            states.get::<Stream<'a>>(state.as_deref().unwrap_or(b"Off"))?
        }
        Looks::None => return None,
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
        let (Ok(chain), Ok(looks)) = (reader.chain(&widget), reader.looks(&widget)) else {
            found.has_more = true;
            break;
        };
        // Hidden, or not for the screen.
        let flags = widget.get::<u32>("F").unwrap_or(0);
        let is_hidden =
            flags & (1 << 1 | 1 << 5) != 0 || layers.hides(&widget) || layers.is_off(&widget);
        let mut field = Field {
            name: reader.name(&chain).unwrap_or_else(|_| "…".into()),
            worth: reader
                .worth(&chain, &widget, &looks)
                .unwrap_or(Worth::Large),
            look: None,
            is_same: false,
            opens: false,
            is_formatted: false,
        };
        if is_hidden {
            found.hidden += usize::from(field.is_filled());
            continue;
        }
        match field.worth {
            Worth::Box(..) => field.is_same = reader.is_same(&looks).unwrap_or_default(),
            Worth::Text(_) => {
                let kind = chain.iter().find_map(|d| d.get::<Name<'_>>("FT"));
                field.opens = kind.is_some_and(|k| *k == *b"Ch");
                let scripts = chain.iter().find_map(|d| d.get::<Dict<'_>>("AA"));
                let scripts = scripts.filter(|d| reader.take(d.data().len()).is_ok());
                field.is_formatted = scripts.is_some_and(|d| d.contains_key("F"));
            }
            _ => {}
        }
        field.look = look(&widget, looks);
        found.seen.push(field);
    }
    found
}
