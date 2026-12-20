//! The fields of forms on a page of a PDF file: where they stand, how they
//! look, and what they are worth.
//!
//! A field says both in its file, and nothing makes them agree. Programs that
//! read a form take the value, people see the look.

use hayro_interpret::hayro_syntax::object::{Array, Dict, Name, Object, Rect, Stream};
use hayro_interpret::hayro_syntax::page::Page;
use hayro_interpret::kurbo::{Affine, Shape};

use super::pdf::{MAX_PART, unpacked};
use super::weigh::Layers;

/// The most fields that are looked at on a page.
pub const MAX_FIELDS: usize = 5000;
/// The longest value that is compared.
const MAX_VALUE: usize = 100_000;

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
}

/// A field on a page.
pub struct Field<'a> {
    pub name: String,
    pub worth: Worth,
    /// How it looks, and the way from there to the page.
    pub look: Option<(Stream<'a>, Affine)>,
}

impl Field<'_> {
    /// Whether somebody filled it in.
    pub fn is_filled(&self) -> bool {
        match &self.worth {
            Worth::None => false,
            Worth::Text(text) => !plain(text).is_empty(),
            Worth::Chosen(all) => !all.is_empty(),
            Worth::Box(by_value, by_look) => *by_value || *by_look,
            Worth::Secret => true,
        }
    }

    /// What there is to say if it looks other than it is worth. `shown` is
    /// what can be read in its look, or `None` if its letters have no meaning.
    pub fn differs(&self, shown: Option<&str>) -> Option<String> {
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
            Worth::Secret => None,
            Worth::Box(by_value, by_look) if by_value == by_look => None,
            Worth::Box(by_value, _) => Some(if *by_value {
                format!(
                    "shows the box \"{name}\" without a tick, while its value is that it has one"
                )
            } else {
                format!("shows the box \"{name}\" with a tick, while its value is that it has none")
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
                let Some(shown) = shown else {
                    return unread();
                };
                (plain(shown) != plain(value)).then(|| {
                    format!(
                        "shows \"{}\" in the field \"{name}\", while its value is \"{}\"",
                        short(shown),
                        short(value)
                    )
                })
            }
            Worth::Chosen(values) => {
                let shown = if self.look.is_some() {
                    let Some(shown) = shown else {
                        return unread();
                    };
                    plain(shown)
                } else {
                    String::new()
                };
                let missing = values.iter().find(|v| !shown.contains(&plain(v)))?;
                Some(format!(
                    "does not show \"{}\" in the list \"{name}\", while that is its value",
                    short(missing)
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
    let data = &data[..data.len().min(MAX_VALUE)];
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

/// A value that is text, whether it stands there or in a part of its own.
fn written(value: &Object<'_>) -> Option<String> {
    match value {
        Object::String(s) => Some(text(s.as_bytes())),
        Object::Name(n) => Some(text(n)),
        Object::Stream(s) => {
            unpacked(s, MAX_PART)?;
            Some(text(&s.decoded_data().ok()?))
        }
        _ => None,
    }
}

/// The field a place belongs to, and those above it, from the inside out.
fn chain<'a>(widget: &Dict<'a>) -> Vec<Dict<'a>> {
    let mut all = vec![widget.clone()];
    while all.len() < 32
        && let Some(next) = all.last().and_then(|d| d.get::<Dict<'a>>("Parent"))
    {
        all.push(next);
    }
    all
}

fn worth(chain: &[Dict<'_>], widget: &Dict<'_>) -> Worth {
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
    match kind.as_deref() {
        Some(b"Tx") if has(14) => value.map_or(Worth::None, |_| Worth::Secret),
        Some(b"Tx") => Worth::Text(value.as_ref().and_then(written).unwrap_or_default()),
        Some(b"Ch") => {
            let options = first(chain, "Opt");
            let shown = |given: String| -> String {
                let Some(Object::Array(options)) = &options else {
                    return given;
                };
                // An entry may be shown by another name than it is kept.
                options
                    .iter::<Array<'_>>()
                    .take(10_000)
                    .find_map(|two| {
                        let mut two = two.iter::<Object<'_>>();
                        let (kept, shown) = (two.next()?, two.next()?);
                        (written(&kept)? == given).then(|| written(&shown))?
                    })
                    .unwrap_or(given)
            };
            let mut all: Vec<String> = match &value {
                Some(Object::Array(several)) => several
                    .iter::<Object<'_>>()
                    .take(1000)
                    .filter_map(|v| written(&v))
                    .map(shown)
                    .collect(),
                Some(one) => written(one).map(shown).into_iter().collect(),
                None => Vec::new(),
            };
            all.retain(|v| !plain(v).is_empty());
            if has(18) {
                Worth::Text(all.pop().unwrap_or_default())
            } else {
                Worth::Chosen(all)
            }
        }
        // Buttons that only do something have no value.
        Some(b"Btn") if !has(17) => {
            let states = widget
                .get::<Dict<'_>>("AP")
                .and_then(|ap| ap.get::<Dict<'_>>("N"));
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
    }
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

/// The fields of a page that can be seen.
pub fn of<'a>(page: &Page<'a>, layers: &Layers<'_>) -> Vec<Field<'a>> {
    let Some(all) = page.raw().get::<Array<'a>>("Annots") else {
        return Vec::new();
    };
    let fields = all.iter::<Dict<'a>>().take(10 * MAX_FIELDS);
    let is_field = |d: &Dict<'a>| {
        // Hidden, or not for the screen.
        let flags = d.get::<u32>("F").unwrap_or(0);
        d.get::<Name<'_>>("Subtype").as_deref() == Some(b"Widget")
            && flags & (1 << 1 | 1 << 5) == 0
            && !layers.hides(d)
            && !layers.is_off(d)
    };
    fields
        .filter(is_field)
        .take(MAX_FIELDS)
        .map(|widget| {
            let chain = chain(&widget);
            let mut names: Vec<String> = chain
                .iter()
                .filter_map(|d| d.get::<Object<'_>>("T"))
                .filter_map(|t| written(&t))
                .collect();
            names.reverse();
            Field {
                name: names.join(".").chars().take(60).collect(),
                worth: worth(&chain, &widget),
                look: look(&widget),
            }
        })
        .collect()
}
