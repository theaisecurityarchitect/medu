//! Changes a PDF that was just written: parts are read, replaced and added,
//! and the table of all parts is written anew, or the changes are put behind
//! the file. It reads only what Medu writes itself: tables as text, and no
//! parts within others.
//!
//! Who signs a file hands over one from elsewhere. Then every byte has to
//! belong to something that is known, and nothing may be there twice, as
//! programs could otherwise read it in another way than this one, and show
//! something else once more was put behind it.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// The largest number a part may have.
const MAX_ID: u32 = 10_000_000;
/// How often a file may have been changed.
const MAX_CHANGES: usize = 1000;
/// What the end of a file that Medu wrote may say of it.
#[cfg(feature = "signatures")]
const KNOWN: [&[u8]; 6] = [b"Size", b"Root", b"Info", b"ID", b"Prev", b"Encrypt"];

/// A PDF taken apart.
pub struct Revision<'a> {
    /// What stands before the first part.
    header: &'a [u8],
    /// The parts by number, without `obj` and `endobj`.
    parts: BTreeMap<u32, Cow<'a, [u8]>>,
    /// What is known of the whole file.
    pub trailer: Vec<u8>,
    /// Where the last table begins.
    #[cfg(feature = "signatures")]
    table: usize,
    /// The parts that are no longer what the file says.
    changed: BTreeSet<u32>,
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0 | 12)
}

fn special(b: u8) -> bool {
    blank(b) || b"()<>[]{}/%".contains(&b)
}

fn after_blanks(data: &[u8], mut at: usize) -> usize {
    while data.get(at).is_some_and(|b| blank(*b)) {
        at += 1;
    }
    at
}

/// Where a string in brackets ends that begins at `at`.
pub fn after_string(data: &[u8], at: usize) -> Option<usize> {
    let (mut i, mut depth) = (at, 0_usize);
    loop {
        match data.get(i)? {
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
        if depth == 0 {
            return Some(i);
        }
    }
}

/// Where the value ends that begins at `at`: a name, number, text, list,
/// dictionary or the name of another part.
pub fn after_value(data: &[u8], at: usize) -> Option<usize> {
    let rest = data.get(at..)?;
    match rest.first()? {
        b'(' => after_string(data, at),
        b'<' if rest.get(1) != Some(&b'<') => Some(at + rest.iter().position(|b| *b == b'>')? + 1),
        b'<' | b'[' => {
            // Lists and dictionaries within each other, without going down.
            let (mut i, mut depth) = (at, 0_usize);
            loop {
                let pair = (data.get(i)?, data.get(i + 1));
                match pair {
                    (b'(', _) => {
                        i = after_string(data, i)?;
                        continue;
                    }
                    (b'<', Some(b'<')) => {
                        depth += 1;
                        i += 1;
                    }
                    (b'>', Some(b'>')) => {
                        depth -= 1;
                        i += 1;
                    }
                    // A text written in digits ends at its own bracket, also
                    // in `<41>>>`.
                    (b'<', _) => {
                        i += data.get(i..)?.iter().position(|b| *b == b'>')? + 1;
                        continue;
                    }
                    (b'[', _) => depth += 1,
                    (b']', _) => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        first => {
            let word = |from: usize| {
                let mut end = from + 1;
                while data.get(end).is_some_and(|b| !special(*b)) {
                    end += 1;
                }
                end
            };
            let end = word(at);
            // `12 0 R` is one value.
            if first.is_ascii_digit() {
                let second = after_blanks(data, end);
                if data.get(second).is_some_and(u8::is_ascii_digit) {
                    let last = after_blanks(data, word(second));
                    let ends = data.get(last + 1).is_none_or(|b| special(*b));
                    if data.get(last) == Some(&b'R') && ends {
                        return Some(last + 1);
                    }
                }
            }
            Some(end)
        }
    }
}

/// The entries of the dictionary at the beginning of a part: where each name
/// and its value begins and ends.
fn entries(part: &[u8]) -> Vec<(usize, usize, usize, usize)> {
    all_entries(part).0
}

/// The same, and whether nothing else stands in the dictionary.
fn all_entries(part: &[u8]) -> (Vec<(usize, usize, usize, usize)>, bool) {
    let mut out = Vec::new();
    let mut at = after_blanks(part, 0);
    if !part[at..].starts_with(b"<<") {
        return (out, false);
    }
    at += 2;
    loop {
        at = after_blanks(part, at);
        if part.get(at) != Some(&b'/') {
            return (out, part[at..].starts_with(b">>"));
        }
        let Some(name) = after_value(part, at) else {
            return (out, false);
        };
        let from = after_blanks(part, name);
        let Some(to) = after_value(part, from) else {
            return (out, false);
        };
        out.push((at, name, from, to));
        at = to;
    }
}

/// Whether every program reads the dictionary at the beginning of a part in
/// the same way: each name is there once and written as it is, and there are
/// no remarks.
#[cfg(feature = "signatures")]
fn is_plain(part: &[u8]) -> bool {
    let (all, is_whole) = all_entries(part);
    let mut names = std::collections::HashSet::new();
    is_whole
        && all.iter().all(|(from, to, value, end)| {
            let name = &part[from + 1..*to];
            !name.contains(&b'#') && names.insert(name) && !has_remark(&part[*value..*end])
        })
}

/// Whether there is a remark in a value, outside of its texts.
#[cfg(feature = "signatures")]
fn has_remark(value: &[u8]) -> bool {
    let mut at = 0;
    while let Some(b) = value.get(at) {
        at = match b {
            b'%' => return true,
            b'(' => match after_string(value, at) {
                Some(end) => end,
                None => return true,
            },
            _ => at + 1,
        };
    }
    false
}

/// Whether a part holds one value, with the bytes of a stream if it is one,
/// and nothing else. `whole` goes from its number to the next part.
#[cfg(feature = "signatures")]
fn is_whole(whole: &[u8], id: u32) -> bool {
    let read = || {
        let rest = whole.strip_prefix(format!("{id} 0 obj").as_bytes())?;
        let from = after_blanks(rest, 0);
        let end = after_value(rest, from)?;
        let mut after = rest[end..].trim_ascii_start();
        if let Some(stream) = after.strip_prefix(b"stream") {
            let stream = stream.strip_prefix(b"\r").unwrap_or(stream);
            let stream = stream.strip_prefix(b"\n")?;
            if !is_plain(&rest[from..end]) {
                return None;
            }
            let len: usize = std::str::from_utf8(get(&rest[from..end], "Length")?)
                .ok()?
                .parse()
                .ok()?;
            after = stream.get(len..)?.trim_ascii_start();
            after = after.strip_prefix(b"endstream")?.trim_ascii_start();
        }
        Some(after.strip_prefix(b"endobj")?.trim_ascii().is_empty())
    };
    read() == Some(true)
}

/// What the dictionary at the beginning of a part says about a name, which is
/// given without its `/`.
pub fn get<'p>(part: &'p [u8], name: &str) -> Option<&'p [u8]> {
    entries(part)
        .into_iter()
        .find(|(from, to, ..)| &part[from + 1..*to] == name.as_bytes())
        .map(|(_, _, from, to)| &part[from..to])
}

/// The number of the part that a value names.
pub fn named(value: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(value).ok()?;
    text.strip_suffix(" 0 R")?.trim().parse().ok()
}

/// The dictionary with another value for a name; `None` takes it away.
pub fn set(part: &[u8], name: &str, value: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(part.len() + name.len() + value.map_or(0, <[u8]>::len) + 8);
    let begin = after_blanks(part, 0) + 2;
    if part.len() < begin {
        return part.to_vec();
    }
    let old = entries(part)
        .into_iter()
        .find(|(from, to, ..)| &part[from + 1..*to] == name.as_bytes())
        .map(|(from, .., to)| (from, to));
    out.extend_from_slice(&part[..begin]);
    if let Some(value) = value {
        out.push(b'/');
        out.extend_from_slice(name.as_bytes());
        out.push(b' ');
        out.extend_from_slice(value);
    }
    match old {
        Some((from, to)) => {
            out.extend_from_slice(&part[begin..from]);
            out.extend_from_slice(&part[to..]);
        }
        None => out.extend_from_slice(&part[begin..]),
    }
    out
}

/// A text as it is written in a PDF.
pub fn text(s: &str) -> String {
    use std::fmt::Write;
    if s.bytes().all(|b| (32..127).contains(&b)) {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('(');
        for c in s.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(')');
        return out;
    }
    let mut out = String::from("<FEFF");
    for unit in s.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}

/// A name with everything in it that is not a plain letter written as a
/// number.
pub fn name(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("/");
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "#{b:02X}");
        }
    }
    out
}

fn find_last(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).rposition(|w| w == what)
}

fn number(data: &[u8], at: usize) -> Option<(usize, usize)> {
    let from = after_blanks(data, at);
    let mut to = from;
    while data.get(to).is_some_and(u8::is_ascii_digit) {
        to += 1;
    }
    let n = std::str::from_utf8(data.get(from..to)?)
        .ok()?
        .parse()
        .ok()?;
    Some((n, to))
}

impl<'a> Revision<'a> {
    /// Takes a file apart that Medu just wrote.
    pub fn read(pdf: &'a [u8]) -> Option<Self> {
        Self::read_as(pdf, false)
    }

    /// The same for a file from elsewhere. It is refused if anything in it
    /// is not as Medu writes it.
    #[cfg(feature = "signatures")]
    pub fn read_strictly(pdf: &'a [u8]) -> Option<Self> {
        Self::read_as(pdf, true)
    }

    fn read_as(pdf: &'a [u8], strict: bool) -> Option<Self> {
        let start = find_last(pdf, b"startxref")?;
        let (last, _) = number(pdf, start + 9)?;
        // The newest table comes first, and what it says counts.
        let mut tables = Vec::new();
        let mut known = BTreeMap::new();
        let mut trailer = None;
        let mut next = Some(last);
        // Every place that a table names, with the number of the part.
        let mut spots: Vec<(usize, u32)> = Vec::new();
        let mut after_tables = Vec::new();
        while let Some(table) = next {
            // Each table lies before the one that names it, and ends there.
            let limit = tables.last().copied().unwrap_or(pdf.len());
            if table >= limit || tables.len() >= MAX_CHANGES {
                return None;
            }
            tables.push(table);
            let pdf = &pdf[..limit];
            let mut here = std::collections::HashSet::new();
            let mut at = table.checked_add(4)?;
            if pdf.get(table..at)? != b"xref" {
                return None;
            }
            loop {
                at = after_blanks(pdf, at);
                if pdf.get(at..)?.starts_with(b"trailer") {
                    break;
                }
                let (first, next) = number(pdf, at)?;
                let (count, next) = number(pdf, next)?;
                at = next;
                for i in 0..count {
                    let (place, next) = number(pdf, at)?;
                    let (age, next) = number(pdf, next)?;
                    let kind = after_blanks(pdf, next);
                    let id = u32::try_from(first.checked_add(i)?).ok()?;
                    if id > MAX_ID || (strict && !here.insert(id)) {
                        return None;
                    }
                    if pdf.get(kind)? == &b'n' {
                        if strict && age != 0 {
                            return None;
                        }
                        spots.push((place, id));
                    }
                    known
                        .entry(id)
                        .or_insert((pdf.get(kind)? == &b'n').then_some(place));
                    at = kind + 1;
                }
            }
            let from = after_blanks(pdf, at + 7);
            let end = after_value(pdf, from)?;
            let about = pdf.get(from..end)?;
            #[cfg(feature = "signatures")]
            if strict {
                // Parts beyond the size do not exist for some programs.
                let (size, _) = number(get(about, "Size")?, 0)?;
                let is_known =
                    |e: &(usize, usize, usize, usize)| KNOWN.contains(&&about[e.0 + 1..e.1]);
                if !is_plain(about)
                    || !entries(about).iter().all(is_known)
                    || here.iter().any(|id| *id as usize >= size)
                {
                    return None;
                }
            }
            after_tables.push((table, end));
            next = match get(about, "Prev") {
                Some(before) => Some(number(before, 0)?.0),
                None => None,
            };
            trailer.get_or_insert(about);
        }
        // A part ends before the next part or table, also before one that is
        // no longer used.
        let mut ends: Vec<usize> = spots.iter().map(|s| s.0).collect();
        ends.extend(&tables);
        ends.sort_unstable();
        ends.dedup();
        #[cfg(feature = "signatures")]
        if strict {
            let end_of = |place: usize| {
                let next = ends.get(ends.partition_point(|e| *e <= place));
                next.copied().unwrap_or(pdf.len())
            };
            spots.sort_unstable();
            spots.dedup();
            // Two numbers for one place would be refused here as well.
            let whole = |(place, id): &(usize, u32)| {
                pdf.get(*place..end_of(*place))
                    .is_some_and(|w| is_whole(w, *id))
            };
            let close = |(table, end): &(usize, usize)| {
                let said = format!("startxref\n{table}\n%%EOF");
                let rest = pdf.get(*end..end_of(*table));
                rest.is_some_and(|r| r.trim_ascii() == said.as_bytes())
            };
            let first = *ends.first()?;
            let begin = pdf.get(..first)?;
            let is_header = first < 64
                && begin.starts_with(b"%PDF-")
                && begin
                    .trim_ascii_end()
                    .split(|b| *b == b'\n')
                    .all(|line| line.starts_with(b"%") && !line.contains(&b'\r'));
            let size = trailer.and_then(|t| number(get(t, "Size")?, 0));
            let (size, _) = size?;
            if known.keys().any(|id| *id as usize >= size) {
                return None;
            }
            if !is_header || !spots.iter().all(whole) || !after_tables.iter().all(close) {
                return None;
            }
        }
        let header = pdf.get(..*ends.first()?)?;
        let mut parts = BTreeMap::new();
        for (id, place) in known {
            let Some(place) = place else {
                continue;
            };
            let end = ends.get(ends.partition_point(|e| *e <= place));
            let whole = pdf.get(place..end.copied().unwrap_or(pdf.len()))?;
            let (n, at) = number(whole, 0)?;
            let (_, at) = number(whole, at)?;
            let at = after_blanks(whole, at);
            if n != id as usize || !whole.get(at..)?.starts_with(b"obj") {
                return None;
            }
            let from = after_blanks(whole, at + 3);
            let to = find_last(whole, b"endobj")?;
            let to = whole[..to].iter().rposition(|b| !blank(*b))? + 1;
            parts.insert(id, Cow::Borrowed(whole.get(from..to)?));
        }
        Some(Self {
            header,
            parts,
            trailer: trailer?.to_vec(),
            #[cfg(feature = "signatures")]
            table: last,
            changed: BTreeSet::new(),
        })
    }

    /// A part by its number.
    pub fn part(&self, id: u32) -> Option<&[u8]> {
        self.parts.get(&id).map(AsRef::as_ref)
    }

    /// The numbers of all parts.
    #[cfg(feature = "encryption")]
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.parts.keys().copied()
    }

    /// The number of the part that a part names with `key`.
    pub fn leads_to(&self, id: u32, key: &str) -> Option<u32> {
        named(get(self.part(id)?, key)?)
    }

    /// The number of the part that all others hang on.
    pub fn catalog(&self) -> Option<u32> {
        named(get(&self.trailer, "Root")?)
    }

    /// Puts a part in the place of another.
    pub fn replace(&mut self, id: u32, part: Vec<u8>) {
        self.changed.insert(id);
        self.parts.insert(id, Cow::Owned(part));
    }

    /// Whether all programs read the dictionary of a part in the same way.
    #[cfg(feature = "signatures")]
    pub fn is_plain(&self, id: u32) -> bool {
        self.part(id).is_some_and(is_plain)
    }

    /// Sets a value in the dictionary of a part.
    pub fn set(&mut self, id: u32, name: &str, value: &str) -> Option<()> {
        let changed = set(self.part(id)?, name, Some(value.as_bytes()));
        self.replace(id, changed);
        Some(())
    }

    /// Adds a part and gives back its number.
    pub fn add(&mut self, part: Vec<u8>) -> u32 {
        let id = self.parts.keys().next_back().map_or(1, |n| n + 1);
        self.replace(id, part);
        id
    }

    /// Takes a part away.
    pub fn remove(&mut self, id: u32) {
        self.parts.remove(&id);
    }

    /// The file as it was read, `pdf`, with what was changed or added behind
    /// it, and where each of these parts begins in it.
    #[cfg(feature = "signatures")]
    pub fn behind(&self, pdf: &[u8]) -> (Vec<u8>, BTreeMap<u32, usize>) {
        let mut out = pdf.to_vec();
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        let mut places = BTreeMap::new();
        for id in &self.changed {
            let Some(part) = self.part(*id) else {
                continue;
            };
            out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            places.insert(*id, out.len());
            out.extend_from_slice(part);
            out.extend_from_slice(b"\nendobj\n\n");
        }
        let table = out.len();
        out.extend_from_slice(b"xref\n");
        for (id, place) in &places {
            let place = place - format!("{id} 0 obj\n").len();
            out.extend_from_slice(format!("{id} 1\n{place:010} 00000 n \n").as_bytes());
        }
        let count = self.parts.keys().next_back().map_or(1, |n| n + 1);
        let trailer = set(&self.trailer, "Size", Some(count.to_string().as_bytes()));
        let trailer = set(&trailer, "Prev", Some(self.table.to_string().as_bytes()));
        out.extend_from_slice(b"trailer\n");
        out.extend_from_slice(&trailer);
        out.extend_from_slice(format!("\nstartxref\n{table}\n%%EOF\n").as_bytes());
        (out, places)
    }

    /// Writes the file with a table that is a stream. `within` says which
    /// parts lie in others: their numbers, those of the others, and which one
    /// within it each is.
    #[cfg(feature = "encryption")]
    pub fn write_packed<E>(
        &self,
        within: &[(u32, u32, u16)],
        pack: impl Fn(&[u8]) -> Result<Vec<u8>, E>,
    ) -> Option<Vec<u8>> {
        let size: usize = self.parts.values().map(|p| p.len() + 48).sum();
        let mut out = Vec::with_capacity(self.header.len() + size + 1024);
        out.extend_from_slice(self.header);
        let last = self.parts.keys().copied();
        let last = last.chain(within.iter().map(|w| w.0)).max()?;
        let table = last + 1;
        // The kind, and two numbers for each part. Those not used are free.
        let mut rows = vec![(0_u8, 0_u32, 0_u16); table as usize + 1];
        for (id, part) in &self.parts {
            rows[*id as usize] = (1, u32::try_from(out.len()).ok()?, 0);
            out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            out.extend_from_slice(part);
            out.extend_from_slice(b"\nendobj\n\n");
        }
        for (id, stream, i) in within {
            rows[*id as usize] = (2, *stream, *i);
        }
        let at = out.len();
        rows[table as usize] = (1, u32::try_from(at).ok()?, 0);
        let mut data = Vec::with_capacity(7 * rows.len());
        for (kind, a, b) in &rows {
            data.push(*kind);
            data.extend(a.to_be_bytes());
            data.extend(b.to_be_bytes());
        }
        let data = pack(&data).ok()?;
        let mut about = self.trailer.clone();
        for (name, value) in [
            ("Length", data.len().to_string()),
            ("Filter", "/FlateDecode".into()),
            ("W", "[1 4 2]".into()),
            ("Size", rows.len().to_string()),
            ("Type", "/XRef".into()),
        ] {
            about = set(&about, name, Some(value.as_bytes()));
        }
        out.extend_from_slice(format!("{table} 0 obj\n").as_bytes());
        out.extend_from_slice(&set(&about, "Prev", None));
        out.extend_from_slice(b"\nstream\n");
        out.extend_from_slice(&data);
        out.extend_from_slice(b"\nendstream\nendobj\n\n");
        out.extend_from_slice(format!("startxref\n{at}\n%%EOF").as_bytes());
        Some(out)
    }

    /// Writes the file.
    pub fn write(&self) -> Vec<u8> {
        let size: usize = self.parts.values().map(|p| p.len() + 48).sum();
        let mut out = Vec::with_capacity(self.header.len() + size + self.trailer.len() + 64);
        out.extend_from_slice(self.header);
        let count = self.parts.keys().next_back().map_or(1, |n| n + 1);
        let mut places = vec![None; count as usize];
        for (id, part) in &self.parts {
            places[*id as usize] = Some(out.len());
            out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            out.extend_from_slice(part);
            out.extend_from_slice(b"\nendobj\n\n");
        }
        let table = out.len();
        out.extend_from_slice(format!("xref\n0 {count}\n").as_bytes());
        // Numbers that are not used form a chain that ends where it began.
        let mut free = 0;
        let mut rows = Vec::with_capacity(places.len());
        for (id, place) in places.iter().enumerate().rev() {
            rows.push(match place {
                Some(place) => format!("{place:010} 00000 n \n"),
                None => {
                    let row = format!("{free:010} {:05} f \n", if id == 0 { 65535 } else { 0 });
                    free = id;
                    row
                }
            });
        }
        for row in rows.iter().rev() {
            out.extend_from_slice(row.as_bytes());
        }
        let trailer = set(&self.trailer, "Size", Some(count.to_string().as_bytes()));
        let trailer = set(&trailer, "Prev", None);
        out.extend_from_slice(b"trailer\n");
        out.extend_from_slice(&trailer);
        out.extend_from_slice(format!("\nstartxref\n{table}\n%%EOF").as_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_end_where_they_end() {
        for value in [
            "<</A<41>>>",
            "<</A[<41><42>]/B<</C(\\)>>)>>>>",
            "[(a(b)c)/D 1]",
            "12 0 R",
            "/Name",
            "<FEFF>",
        ] {
            for after in ["", " /Next", ">>", "/Next 1"] {
                let data = format!("{value}{after}");
                assert_eq!(after_value(data.as_bytes(), 0), Some(value.len()), "{data}");
            }
        }
        let part = b"<</A<41>/B 3 0 R/C[<42>]>>";
        assert_eq!(get(part, "B"), Some(&b"3 0 R"[..]));
        assert_eq!(get(part, "C"), Some(&b"[<42>]"[..]));
        assert_eq!(set(part, "A", None), b"<</B 3 0 R/C[<42>]>>");
    }
}
