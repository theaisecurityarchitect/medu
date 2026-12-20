//! Where the programs of letters lie in the tables `CFF ` and `CFF2`. They are
//! read strictly: after a mistake programs go on in their own ways, so that
//! one could find other programs than those that were measured.

use std::ops::Range;

/// What programs of letters there are, as places in the table.
pub(crate) struct Outlines {
    letters: List,
    /// Programs that all of them may call.
    pub shared: List,
    /// Those that only the letters of a part may call.
    own: Vec<List>,
    /// The part of each letter, if there are several.
    parts: Vec<u8>,
}

impl Outlines {
    /// Reads a table. `None` if there is anything in it that is not as it
    /// should be.
    pub fn read(data: &[u8], is_second: bool) -> Option<Self> {
        let head = usize::from(*data.get(2)?);
        let (top, at) = if is_second {
            (data.first() == Some(&2) && head >= 5).then_some(())?;
            let end = head + number(data, 3, 2)?;
            (head..end, end)
        } else {
            (data.first() == Some(&1) && head >= 4).then_some(())?;
            let (names, at) = List::read(data, head, false)?;
            let (tops, at) = List::read(data, at, false)?;
            (names.len() == 1 && tops.len() == 1).then_some(())?;
            let (_, at) = List::read(data, at, false)?;
            (tops.place(0)?, at)
        };
        let top = Entries::read(data.get(top)?)?;
        let (shared, _) = List::read(data, at, is_second)?;
        let (letters, _) = List::read(data, top.place(17)?, is_second)?;
        // Programs are of the second type if nothing else is said.
        (top.get(0x0c06).is_none_or(|kind| kind == [Some(2)])).then_some(())?;
        let has_parts = is_second || top.get(0x0c1e).is_some();
        (has_parts == top.get(0x0c24).is_some()).then_some(())?;
        let mut own = Vec::new();
        let mut parts = Vec::new();
        if has_parts {
            let (all, _) = List::read(data, top.place(0x0c24)?, is_second)?;
            (1..=256).contains(&all.len()).then_some(())?;
            for i in 0..all.len() {
                let part = Entries::read(data.get(all.place(i)?)?)?;
                own.push(calls(data, &part, is_second)?);
            }
            if top.get(0x0c25).is_some() {
                parts = chosen(data, top.place(0x0c25)?, letters.len())?;
                let count = own.len();
                (parts.iter().all(|p| usize::from(*p) < count)).then_some(())?;
            } else {
                // Only the second version may leave it out.
                (is_second && own.len() == 1).then_some(())?;
            }
        } else {
            top.get(0x0c25).is_none().then_some(())?;
            own.push(calls(data, &top, is_second)?);
        }
        Some(Self {
            letters,
            shared,
            own,
            parts,
        })
    }

    /// The program of a letter and those that its part may call.
    pub fn letter(&self, id: usize) -> Option<(Range<usize>, &List)> {
        let part = self.parts.get(id).copied().unwrap_or(0);
        Some((self.letters.place(id)?, self.own.get(usize::from(part))?))
    }
}

/// A number of some bytes, the largest first.
fn number(data: &[u8], at: usize, size: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(size)?)?;
    Some(bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
}

/// The programs that only the letters of a part may call.
fn calls(data: &[u8], part: &Entries, is_second: bool) -> Option<List> {
    let Some(place) = part.get(18) else {
        return Some(List::default());
    };
    let [Some(size), Some(at)] = place[..] else {
        return None;
    };
    let (size, at) = (usize::try_from(size).ok()?, usize::try_from(at).ok()?);
    let own = Entries::read(data.get(at..at.checked_add(size)?)?)?;
    if own.get(19).is_none() {
        return Some(List::default());
    }
    let from = own.place(19)?;
    (from > 0).then_some(())?;
    Some(List::read(data, at.checked_add(from)?, is_second)?.0)
}

/// Which part each letter belongs to.
fn chosen(data: &[u8], at: usize, count: usize) -> Option<Vec<u8>> {
    match data.get(at)? {
        0 => Some(data.get(at + 1..(at + 1).checked_add(count)?)?.to_vec()),
        3 => {
            let ranges = number(data, at + 1, 2)?;
            let mut all = Vec::with_capacity(count);
            (number(data, at + 3, 2)? == 0).then_some(())?;
            for i in 0..ranges {
                let place = at + 3 + i * 3;
                let next = number(data, place + 3, 2)?;
                (next > all.len() && next <= count).then_some(())?;
                all.resize(next, *data.get(place + 2)?);
            }
            (all.len() == count).then_some(all)
        }
        _ => None,
    }
}

/// A list of things of any length.
#[derive(Default)]
pub(crate) struct List {
    /// Where they begin in the table, and the end of the last one.
    places: Vec<u32>,
}

impl List {
    /// Reads a list, and says where it ends.
    fn read(data: &[u8], at: usize, is_second: bool) -> Option<(Self, usize)> {
        let wide = if is_second { 4 } else { 2 };
        let count = number(data, at, wide)?;
        let at = at + wide;
        if count == 0 {
            return Some((Self::default(), at));
        }
        (count <= 65_536).then_some(())?;
        let size = usize::from(*data.get(at)?);
        (1..=4).contains(&size).then_some(())?;
        let start = at + 1;
        let base = start + (count + 1) * size - 1;
        let table = data.get(start..base + 1)?;
        let mut places = Vec::with_capacity(count + 1);
        let mut last = base + 1;
        for place in table.chunks_exact(size) {
            let place = base.checked_add(number(place, 0, size)?)?;
            let is_first = places.is_empty();
            (place >= last && place <= data.len()).then_some(())?;
            (!is_first || place == last).then_some(())?;
            last = place;
            places.push(u32::try_from(place).ok()?);
        }
        Some((Self { places }, last))
    }

    fn len(&self) -> usize {
        self.places.len().saturating_sub(1)
    }

    fn place(&self, index: usize) -> Option<Range<usize>> {
        let (a, b) = (self.places.get(index)?, self.places.get(index + 1)?);
        Some(*a as usize..*b as usize)
    }

    /// A program by the number that others call it with.
    pub fn called(&self, index: i32) -> Option<Range<usize>> {
        let more = match self.len() {
            0..=1239 => 107,
            1240..=33_899 => 1131,
            _ => 32_768,
        };
        self.place(usize::try_from(index.checked_add(more)?).ok()?)
    }
}

/// Settings: each has a number and the values before it, `None` for those that
/// are no whole numbers.
struct Entries(Vec<(u16, Vec<Option<i32>>)>);

impl Entries {
    /// Reads settings. None of them may be there twice.
    fn read(data: &[u8]) -> Option<Self> {
        let mut all: Vec<(u16, Vec<Option<i32>>)> = Vec::new();
        let mut values = Vec::new();
        let mut left = data.iter().copied();
        while let Some(byte) = left.next() {
            let first = i32::from(byte);
            let mut next = || left.next().map(i32::from);
            let value = match byte {
                28 => Some(i32::from((next()? << 8 | next()?) as i16)),
                29 => {
                    let bytes = [next()?, next()?, next()?, next()?];
                    Some(bytes.iter().fold(0, |n, b| n << 8 | b))
                }
                30 => {
                    while next()? & 15 != 15 {}
                    None
                }
                32..=246 => Some(first - 139),
                247..=250 => Some((first - 247) * 256 + next()? + 108),
                251..=254 => Some(-(first - 251) * 256 - next()? - 108),
                // What is reckoned for a variant is none of the places.
                23 => {
                    values = vec![None];
                    continue;
                }
                0..=24 => {
                    let name = match byte {
                        12 => 0x0c00 | u16::try_from(next()?).ok()?,
                        _ => u16::from(byte),
                    };
                    let is_new = all.iter().all(|one| one.0 != name);
                    (is_new && all.len() < 64).then_some(())?;
                    all.push((name, std::mem::take(&mut values)));
                    continue;
                }
                _ => return None,
            };
            values.push(value);
            (values.len() <= 513).then_some(())?;
        }
        values.is_empty().then_some(Self(all))
    }

    fn get(&self, name: u16) -> Option<&[Option<i32>]> {
        let found = self.0.iter().find(|one| one.0 == name)?;
        Some(&found.1)
    }

    /// The one value of a setting that is a place.
    fn place(&self, name: u16) -> Option<usize> {
        let [Some(place)] = self.get(name)? else {
            return None;
        };
        usize::try_from(*place).ok()
    }
}
