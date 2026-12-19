//! Whether a PDF holds only what Medu writes, so that every program shows the
//! same and none of them runs or fetches something.
//!
//! What a part is follows from what leads to it, as it does for programs that
//! show the file, and not from what it says of itself.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use super::revise::{after_blanks, after_value, named, plain_name};

/// How deep values lie within each other.
const DEPTH: usize = 64;

/// A value as every program reads it.
#[derive(Debug)]
pub enum Value<'d> {
    Dictionary(BTreeMap<Vec<u8>, Value<'d>>),
    List(Vec<Value<'d>>),
    /// The number of another part.
    Part(u32),
    Name(Vec<u8>),
    /// A text with its brackets.
    Text(&'d [u8]),
    Number(f64),
    Truth,
    Null,
}

use Value::{Dictionary, List, Name, Number, Part, Text};

/// A number, written in the plain way that all programs understand.
fn number(word: &[u8]) -> Option<f64> {
    let digits = word.strip_prefix(b"-").unwrap_or(word);
    let dots = digits.iter().filter(|b| **b == b'.').count();
    let plain = |b: &u8| b.is_ascii_digit() || *b == b'.';
    let is_sound = digits.iter().all(plain) && dots <= 1 && digits.len() > dots && word.len() <= 40;
    std::str::from_utf8(word)
        .ok()?
        .parse()
        .ok()
        .filter(|_| is_sound)
}

/// Reads the value at `at`, and gives where it ends. `None` if programs may
/// read it in different ways.
pub fn value(data: &[u8], at: usize, depth: usize) -> Option<(Value<'_>, usize)> {
    if depth > DEPTH {
        return None;
    }
    let rest = data.get(at..)?;
    if rest.starts_with(b"<<") {
        let mut all = BTreeMap::new();
        let mut at = after_blanks(data, at + 2);
        while !data.get(at..)?.starts_with(b">>") {
            if data.get(at)? != &b'/' {
                return None;
            }
            let end = after_value(data, at)?;
            let name = plain_name(&data[at + 1..end])?;
            let (one, end) = value(data, after_blanks(data, end), depth + 1)?;
            if all.insert(name, one).is_some() {
                return None;
            }
            at = after_blanks(data, end);
        }
        return Some((Dictionary(all), at + 2));
    }
    if rest.first()? == &b'[' {
        let mut all = Vec::new();
        let mut at = after_blanks(data, at + 1);
        while data.get(at)? != &b']' {
            let (one, end) = value(data, at, depth + 1)?;
            all.push(one);
            at = after_blanks(data, end);
        }
        return Some((List(all), at + 1));
    }
    let end = after_value(data, at)?;
    let word = data.get(at..end)?;
    let found = match rest.first()? {
        b'<' => {
            let plain = |b: &u8| b.is_ascii_hexdigit() || *b == b' ';
            word[1..word.len() - 1]
                .iter()
                .all(plain)
                .then_some(Text(word))?
        }
        b'(' => Text(word),
        b'/' => Name(plain_name(&word[1..])?),
        _ => match word {
            b"true" | b"false" => Value::Truth,
            b"null" => Value::Null,
            _ if word.ends_with(b"R") => {
                let id = named(word)?;
                // Written as it always is, without room or zeros.
                (word == format!("{id} 0 R").as_bytes()).then_some(Part(id))?
            }
            _ => Number(number(word)?),
        },
    };
    Some((found, end))
}

/// What a part holds, and whether it is a stream.
pub type Whole<'d> = (Value<'d>, bool);

/// How many bytes all streams of a file may hold once they are unpacked.
pub const MAX_UNPACKED: u64 = 4_000_000_000;

/// Whether every program gets the same out of a stream: it is packed in one of
/// the ways Medu knows, without mistakes. `left` is how much may still come
/// out of the file.
fn is_readable(about: &Value<'_>, data: &[u8], left: &mut u64) -> bool {
    if entry(about, "DecodeParms").is_some() || entry(about, "DP").is_some() {
        return false;
    }
    match entry(about, "Filter") {
        None => true,
        Some(Name(name)) if name == b"FlateDecode" => {
            let mut packed = flate2::read::ZlibDecoder::new(data);
            let read = std::io::copy(&mut (&mut packed).take(*left), &mut std::io::sink());
            let Ok(n) = read else { return false };
            *left -= n;
            // The end is read as well, where it says whether all was right.
            *left > 0
                && matches!(packed.read(&mut [0]), Ok(0))
                && packed.total_in() == data.len() as u64
        }
        Some(Name(name)) if name == b"DCTDecode" => {
            matches!(
                crate::image::probe(data),
                Ok((crate::image::ImageFormat::Jpeg, ..))
            )
        }
        _ => false,
    }
}

/// Reads a part that holds one value, with the bytes of a stream if it is one,
/// and nothing else. `whole` goes from its number to the next part.
pub fn part<'d>(whole: &'d [u8], id: u32, left: &mut u64) -> Option<Whole<'d>> {
    let rest = whole.strip_prefix(format!("{id} 0 obj").as_bytes())?;
    let (read, end) = value(rest, after_blanks(rest, 0), 0)?;
    let mut after = rest[end..].trim_ascii_start();
    let mut is_stream = false;
    if let Some(stream) = after.strip_prefix(b"stream") {
        is_stream = true;
        let stream = stream.strip_prefix(b"\r").unwrap_or(stream);
        let stream = stream.strip_prefix(b"\n")?;
        let Number(len) = entry(&read, "Length")? else {
            return None;
        };
        if len.fract() != 0.0 || *len < 0.0 {
            return None;
        }
        let (data, behind) = stream.split_at_checked(*len as usize)?;
        if !is_readable(&read, data, left) {
            return None;
        }
        after = behind.trim_ascii_start();
        after = after.strip_prefix(b"endstream")?.trim_ascii_start();
    }
    let is_all = after.strip_prefix(b"endobj")?.trim_ascii().is_empty();
    is_all.then_some((read, is_stream))
}

fn entry<'v, 'd>(value: &'v Value<'d>, name: &str) -> Option<&'v Value<'d>> {
    match value {
        Dictionary(all) => all.get(name.as_bytes()),
        _ => None,
    }
}

/// What something is, by what leads to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Notes,
    Note,
    Fields,
    Field,
    Action,
    /// How a field looks, or how it does in one of its states.
    Looks,
    State,
    Look,
    Form,
    Names,
    /// Files by name, or their list.
    Files,
    FileList,
    File,
    Outline,
    /// Everything else: fonts, pictures, the structure and so on.
    Other,
}

/// The entries something may have, and what they lead to. Names without a role
/// hold numbers, words or texts.
type Entries = &'static [(&'static str, Option<Role>)];

const CATALOG: Entries = &[
    ("AF", Some(Role::FileList)),
    ("AcroForm", Some(Role::Form)),
    ("Lang", None),
    ("MarkInfo", Some(Role::Other)),
    ("Metadata", Some(Role::Other)),
    ("Names", Some(Role::Names)),
    ("Outlines", Some(Role::Outline)),
    ("OutputIntents", Some(Role::Other)),
    ("PageLabels", Some(Role::Other)),
    ("StructTreeRoot", Some(Role::Other)),
    ("Type", None),
    ("Version", None),
    ("ViewerPreferences", Some(Role::Other)),
];
const PAGE: Entries = &[
    ("Annots", Some(Role::Notes)),
    ("Contents", Some(Role::Other)),
    ("Group", Some(Role::Other)),
    ("MediaBox", Some(Role::Other)),
    ("Resources", Some(Role::Other)),
    ("StructParents", None),
    ("Tabs", None),
    ("Type", None),
];
const FIELD: Entries = &[
    ("A", Some(Role::Action)),
    ("AF", Some(Role::FileList)),
    ("AP", Some(Role::Looks)),
    ("AS", None),
    ("BS", Some(Role::Other)),
    ("Border", Some(Role::Other)),
    ("Contents", None),
    ("DA", None),
    ("DV", Some(Role::Other)),
    ("Dest", Some(Role::Other)),
    ("F", None),
    ("FT", None),
    ("Ff", None),
    ("H", None),
    ("I", Some(Role::Other)),
    ("Kids", Some(Role::Fields)),
    ("MK", Some(Role::Other)),
    ("MaxLen", None),
    ("Opt", Some(Role::Other)),
    ("P", Some(Role::Other)),
    ("Parent", Some(Role::Field)),
    ("Q", None),
    ("QuadPoints", Some(Role::Other)),
    ("Rect", Some(Role::Other)),
    ("StructParent", None),
    ("Subtype", None),
    ("T", None),
    ("TU", None),
    ("Type", None),
    ("V", Some(Role::Other)),
];
const FORM: Entries = &[
    ("DA", None),
    ("DR", Some(Role::Other)),
    ("Fields", Some(Role::Fields)),
    ("SigFlags", None),
];
const ACTION: Entries = &[
    ("D", Some(Role::Other)),
    ("S", None),
    ("Type", None),
    ("URI", None),
];
const NAMES: Entries = &[
    ("Dests", Some(Role::Other)),
    ("EmbeddedFiles", Some(Role::Files)),
];
const FILES: Entries = &[
    ("Kids", Some(Role::Files)),
    ("Limits", Some(Role::Other)),
    ("Names", Some(Role::FileList)),
];
const FILE: Entries = &[
    ("AFRelationship", None),
    ("Desc", None),
    ("EF", Some(Role::Other)),
    ("F", None),
    ("Type", None),
    ("UF", None),
];
const OUTLINE: Entries = &[
    ("A", Some(Role::Action)),
    ("Count", None),
    ("Dest", Some(Role::Other)),
    ("First", Some(Role::Outline)),
    ("Last", Some(Role::Outline)),
    ("Next", Some(Role::Outline)),
    ("Parent", Some(Role::Outline)),
    ("Prev", Some(Role::Outline)),
    ("Title", None),
    ("Type", None),
];
const LOOKS: Entries = &[
    ("D", Some(Role::State)),
    ("N", Some(Role::State)),
    ("R", Some(Role::State)),
];

/// What runs, loads or changes something, wherever it stands.
const NEVER: &[&str] = &[
    "AA",
    "Alternates",
    // They change colours on paper only.
    "BG2",
    "HalftoneType",
    "TR",
    "TR2",
    "TransferFunction",
    "UCR",
    "UCR2",
    "FS",
    "JS",
    "OC",
    "OCGs",
    "OCMD",
    "OCProperties",
    "OPI",
    "OpenAction",
    "PieceInfo",
    "Ref",
    "RichMediaContent",
    "XFA",
];
const ACTIONS: &[&[u8]] = &[
    b"GoTo3DView",
    b"GoToDp",
    b"GoToE",
    b"GoToR",
    b"Hide",
    b"ImportData",
    b"JavaScript",
    b"Launch",
    b"Movie",
    b"Named",
    b"Rendition",
    b"ResetForm",
    b"RichMediaExecute",
    b"SetOCGState",
    b"Sound",
    b"SubmitForm",
    b"Thread",
    b"Trans",
];

struct Check<'p, 'd> {
    parts: &'p BTreeMap<u32, Whole<'d>>,
    /// What is still to be looked at, and what was.
    open: Vec<(u32, Role)>,
    seen: BTreeSet<(u32, Role)>,
    reached: BTreeSet<u32>,
    /// The catalog and the tree of pages.
    pages: BTreeSet<u32>,
}

/// Looks at all that the end of a file leads to. `None` if something is there
/// that Medu does not write, that nothing leads to, or that is missing.
pub fn check(parts: &BTreeMap<u32, Whole<'_>>, trailer: &[u8]) -> Option<()> {
    let (trailer, _) = value(trailer, 0, 0)?;
    let mut check = Check {
        parts,
        open: Vec::new(),
        seen: BTreeSet::new(),
        reached: BTreeSet::new(),
        pages: BTreeSet::new(),
    };
    let Part(root) = entry(&trailer, "Root")? else {
        return None;
    };
    check.catalog(*root)?;
    for (name, value) in match &trailer {
        Dictionary(all) => all,
        _ => return None,
    } {
        if !matches!(&name[..], b"Root" | b"Size" | b"Prev") {
            check.any(value, Role::Other)?;
        }
    }
    while let Some((id, role)) = check.open.pop() {
        if role == Role::Other && check.pages.contains(&id) {
            continue;
        }
        check.reached.insert(id);
        if !check.seen.insert((id, role)) {
            continue;
        }
        let (value, is_stream) = parts.get(&id)?;
        if *is_stream != (role == Role::Look) && role != Role::Other {
            return None;
        }
        check.one(value, role, *is_stream)?;
    }
    // A field that is shown but that the form does not know would be passed
    // over by programs that list them.
    let is_known = |(id, role): &(u32, Role)| {
        let is_field = parts
            .get(id)
            .is_some_and(|(v, _)| Check::is(v, "Subtype", "Widget"));
        *role != Role::Note || !is_field || check.seen.contains(&(*id, Role::Field))
    };
    let is_whole = check.reached.len() == parts.len() && check.seen.iter().all(is_known);
    is_whole.then_some(())
}

impl<'p, 'd> Check<'p, 'd> {
    fn is(value: &Value<'_>, key: &str, name: &str) -> bool {
        matches!(entry(value, key), Some(Name(n)) if n == name.as_bytes())
    }

    /// A part that is no stream and belongs to one place only.
    fn own(&mut self, id: u32) -> Option<&'p Value<'d>> {
        let (value, is_stream) = self.parts.get(&id)?;
        self.pages.insert(id);
        (self.reached.insert(id) && !is_stream).then_some(value)
    }

    fn catalog(&mut self, id: u32) -> Option<()> {
        let root = self.own(id)?;
        let Dictionary(all) = root else {
            return None;
        };
        let Part(tree) = entry(root, "Pages")? else {
            return None;
        };
        if !Self::is(root, "Type", "Catalog") {
            return None;
        }
        for (name, value) in all.iter().filter(|(n, _)| &n[..] != b"Pages") {
            self.entry(name, value, CATALOG)?;
        }
        // The tree of pages. Each node counts the pages under it.
        let mut counts: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        let mut open = vec![(*tree, Vec::new())];
        while let Some((id, above)) = open.pop() {
            let node = self.own(id)?;
            let Dictionary(all) = node else {
                return None;
            };
            let parent = match entry(node, "Parent") {
                Some(Part(parent)) => Some(parent),
                None => None,
                _ => return None,
            };
            if parent != above.last() || above.len() > DEPTH {
                return None;
            }
            let rest = all.iter().filter(|(n, _)| &n[..] != b"Parent");
            if Self::is(node, "Type", "Page") {
                entry(node, "MediaBox").filter(|b| is_box(b))?;
                for (name, value) in rest {
                    self.entry(name, value, PAGE)?;
                }
                for up in &above {
                    counts.get_mut(up)?.1 += 1.0;
                }
                continue;
            }
            let (List(kids), Number(count)) = (entry(node, "Kids")?, entry(node, "Count")?) else {
                return None;
            };
            let mut known = rest.map(|(n, _)| &n[..]);
            if !Self::is(node, "Type", "Pages")
                || !known.all(|n| matches!(n, b"Type" | b"Kids" | b"Count"))
            {
                return None;
            }
            counts.insert(id, (*count, 0.0));
            let mut path = above;
            path.push(id);
            for kid in kids {
                let Part(kid) = kid else {
                    return None;
                };
                open.push((*kid, path.clone()));
            }
        }
        counts.values().all(|(a, b)| a == b).then_some(())
    }

    /// Whether one look of a field is the one that all programs show, and the
    /// one that goes with its value.
    fn has_look(&self, field: &Value<'d>) -> bool {
        let look = entry(field, "AP").and_then(|a| entry(a, "N"));
        let (look, is_stream) = match look {
            Some(Part(id)) => match self.parts.get(id) {
                Some((look, is_stream)) => (look, *is_stream),
                None => return false,
            },
            Some(look) => (look, false),
            None => return false,
        };
        let now = entry(field, "AS");
        if is_stream {
            return now.is_none();
        }
        let (Dictionary(states), Some(Name(now))) = (look, now) else {
            return false;
        };
        // The value may stand at the field that this one belongs to.
        let mut at = field;
        let mut value = entry(at, "V");
        for _ in 0..DEPTH {
            let Some(Part(above)) = entry(at, "Parent").filter(|_| value.is_none()) else {
                break;
            };
            let Some((above, _)) = self.parts.get(above) else {
                return false;
            };
            at = above;
            value = entry(at, "V");
        }
        let wanted = match value {
            Some(Name(value)) if states.contains_key(value) => &value[..],
            Some(Name(_)) | None => b"Off",
            _ => return false,
        };
        states.contains_key(now) && now == wanted
    }

    /// An entry of something that has only known ones.
    fn entry(&mut self, name: &[u8], value: &'p Value<'d>, known: Entries) -> Option<()> {
        let (_, role) = known.iter().find(|(n, _)| n.as_bytes() == name)?;
        match role {
            Some(role) => self.any(value, *role),
            None => matches!(value, Name(_) | Text(_) | Number(_) | Value::Truth).then_some(()),
        }
    }

    /// A value, or the part it names.
    fn any(&mut self, value: &'p Value<'d>, role: Role) -> Option<()> {
        match value {
            Part(id) if role == Role::Other && self.pages.contains(id) => Some(()),
            Part(id) => {
                self.open.push((*id, role));
                Some(())
            }
            _ if role == Role::Look => None,
            _ => self.one(value, role, false),
        }
    }

    fn one(&mut self, value: &'p Value<'d>, role: Role, is_stream: bool) -> Option<()> {
        let each = match role {
            Role::Notes => Some(Role::Note),
            Role::Fields => Some(Role::Field),
            Role::FileList => Some(Role::File),
            Role::Files if matches!(value, List(_)) => Some(Role::Files),
            _ => None,
        };
        if let Some(each) = each {
            let List(all) = value else {
                return None;
            };
            // The list of files by name has the names in between.
            // Each field is a part, so that it can be found again.
            if each == Role::Note && !all.iter().all(|v| matches!(v, Part(_))) {
                return None;
            }
            let is_name = |v: &Value<'_>| each == Role::File && matches!(v, Text(_));
            return all
                .iter()
                .filter(|v| !is_name(v))
                .try_for_each(|v| self.any(v, each));
        }
        let known = match role {
            Role::Other | Role::Look => return self.other(value, is_stream),
            // Names of states may be anything.
            Role::State => {
                let Dictionary(all) = value else {
                    return None;
                };
                return all.values().try_for_each(|v| self.any(v, Role::Look));
            }
            Role::Note => {
                let is_link = Self::is(value, "Subtype", "Link");
                // It is shown, on the screen and on paper, and not drawn by
                // the program itself.
                let is_shown =
                    matches!(entry(value, "F"), Some(Number(f)) if [4.0, 132.0].contains(f));
                // Without this entry there is a line around it.
                let is_bare = matches!(entry(value, "Border"), Some(List(all))
                    if matches!(all[..], [Number(0.0), Number(0.0), Number(0.0)]))
                    && entry(value, "BS").is_none();
                let is_widget = Self::is(value, "Subtype", "Widget") && self.has_look(value);
                if !(is_shown && (is_link && is_bare || is_widget)) {
                    return None;
                }
                FIELD
            }
            Role::Field => {
                // Either it is shown itself, or those it holds are.
                if entry(value, "Subtype").is_some() || entry(value, "Kids").is_none() {
                    return self.one(value, Role::Note, false);
                }
                FIELD
            }
            Role::Action => {
                let is_address = Self::is(value, "S", "URI")
                    && matches!(entry(value, "URI"), Some(Text(t)) if is_address(t));
                let is_place = Self::is(value, "S", "GoTo") && entry(value, "URI").is_none();
                if !is_address && !is_place {
                    return None;
                }
                ACTION
            }
            Role::Looks => LOOKS,
            Role::Form => FORM,
            Role::Names => NAMES,
            Role::Files => FILES,
            Role::File => FILE,
            Role::Outline => OUTLINE,
            Role::Notes | Role::Fields | Role::FileList => return None,
        };
        let Dictionary(all) = value else {
            return None;
        };
        for (name, value) in all {
            // How something looks in its only state is a part of its own.
            if role == Role::Looks && matches!(value, Part(_)) {
                let Part(id) = value else {
                    return None;
                };
                let is_stream = self.parts.get(id)?.1;
                let role = if is_stream { Role::Look } else { Role::State };
                self.any(value, role)?;
                continue;
            }
            self.entry(name, value, known)?;
        }
        Some(())
    }

    /// What only may not run, load or hide something. How deep values lie
    /// within each other was limited when they were read.
    fn other(&mut self, value: &'p Value<'d>, is_stream: bool) -> Option<()> {
        match value {
            // Pages are looked at from the tree of pages.
            Part(id) if self.pages.contains(id) => {}
            Part(id) => self.open.push((*id, Role::Other)),
            List(all) => {
                // Colours of a printer's own inks, which may be seen on paper
                // only.
                if matches!(&all[..], [Name(n), ..] if matches!(&n[..], b"Separation" | b"DeviceN"))
                {
                    return None;
                }
                for one in all {
                    self.other(one, false)?;
                }
            }
            Dictionary(all) => {
                let has = |name: &str| all.contains_key(name.as_bytes());
                let indirect = |name: &str| matches!(entry(value, name), Some(Part(_)));
                let is_bad = NEVER.iter().any(|n| has(n))
                    || is_stream && (has("F") || has("FFilter") || has("FDecodeParms"))
                    // A name of a file, or an address.
                    || matches!(entry(value, "F"), Some(Text(_) | Dictionary(_)))
                    || has("URI")
                    // A program for printers.
                    || Self::is(value, "Subtype", "PS")
                    || has("Subtype2")
                    || matches!(entry(value, "BG"), Some(v) if !matches!(v, List(_)))
                    // Layers that can be switched off.
                    || ["OCG", "OCMD"].into_iter().any(|t| Self::is(value, "Type", t))
                    || ["Type", "Subtype", "S"].into_iter().any(indirect)
                    || matches!(entry(value, "S"), Some(Name(n)) if ACTIONS.contains(&&n[..]));
                if is_bad {
                    return None;
                }
                // The structure names the links and fields it holds.
                let is_held = Self::is(value, "Type", "OBJR");
                for (name, one) in all {
                    if is_held && &name[..] == b"Obj" {
                        self.any(one, Role::Note)?;
                    } else {
                        self.other(one, false)?;
                    }
                }
            }
            _ => {}
        }
        Some(())
    }
}

/// Four numbers that make a box.
fn is_box(value: &Value<'_>) -> bool {
    let List(all) = value else {
        return false;
    };
    matches!(all[..], [Number(a), Number(b), Number(c), Number(d)] if a < c && b < d)
}

/// Whether an address is of a kind that Medu writes, in signs that all programs
/// read in the same way.
fn is_address(text: &[u8]) -> bool {
    let Some(inner) = text.strip_prefix(b"(").and_then(|t| t.strip_suffix(b")")) else {
        return false;
    };
    let mut signs = inner.iter();
    while let Some(b) = signs.next() {
        let is_plain = match b {
            b'\\' => matches!(signs.next(), Some(b'(' | b')')),
            _ => b.is_ascii_graphic(),
        };
        if !is_plain {
            return false;
        }
    }
    [&b"http://"[..], b"https://", b"mailto:", b"tel:"]
        .iter()
        .any(|kind| inner.starts_with(kind))
}
