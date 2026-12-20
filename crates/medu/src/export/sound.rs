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
    Truth(bool),
    Null,
}

use Value::{Dictionary, List, Name, Number, Part, Text};

/// A number, written in the plain way that all programs understand, and not
/// larger than all of them can hold.
pub fn number(word: &[u8]) -> Option<f64> {
    let digits = word.strip_prefix(b"-").unwrap_or(word);
    let dots = digits.iter().filter(|b| **b == b'.').count();
    let plain = |b: &u8| b.is_ascii_digit() || *b == b'.';
    let is_sound = digits.iter().all(plain) && dots <= 1 && digits.len() > dots && word.len() <= 40;
    std::str::from_utf8(word)
        .ok()?
        .parse()
        .ok()
        .filter(|n: &f64| is_sound && n.abs() <= f64::from(i32::MAX))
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
        // Programs read this end of a line in different ways.
        b'(' if word.contains(&b'\r') => return None,
        b'(' => Text(word),
        b'/' => Name(plain_name(&word[1..])?),
        _ => match word {
            b"true" | b"false" => Value::Truth(word == b"true"),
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

/// The bytes of a stream, and how many come out of them.
pub struct Stream<'d> {
    data: &'d [u8],
    size: u64,
}

/// What a part holds, and its stream if it is one.
pub struct Whole<'d> {
    value: Value<'d>,
    stream: Option<Stream<'d>>,
}

impl Whole<'_> {
    fn is_shown(&self) -> bool {
        entry(&self.value, "Subtype").is_some()
    }
}

/// How many bytes all streams of a file may hold once they are unpacked.
pub const MAX_UNPACKED: u64 = 4_000_000_000;

/// How much comes out of a stream, if every program gets the same out of it: it
/// is packed in one of the ways Medu knows, without mistakes. `left` is how
/// much may still come out of the file.
fn unpacked(about: &Value<'_>, data: &[u8], left: &mut u64) -> Option<u64> {
    if entry(about, "DecodeParms").is_some() || entry(about, "DP").is_some() {
        return None;
    }
    let plain = data.len() as u64;
    match entry(about, "Filter") {
        None => Some(plain),
        // Whether it is a photo is looked at where it is used.
        Some(Name(name)) if name == b"DCTDecode" => Some(plain),
        Some(Name(name)) if name == b"FlateDecode" => {
            let mut packed = flate2::read::ZlibDecoder::new(data);
            let read = std::io::copy(&mut (&mut packed).take(*left), &mut std::io::sink());
            let size = read.ok()?;
            *left -= size;
            // The end is read as well, where it says whether all was right.
            let is_whole =
                *left > 0 && matches!(packed.read(&mut [0]), Ok(0)) && packed.total_in() == plain;
            is_whole.then_some(size)
        }
        _ => None,
    }
}

/// Reads a part that holds one value, with the bytes of a stream if it is one,
/// and nothing else. `whole` goes from its number to the next part.
pub fn part<'d>(whole: &'d [u8], id: u32, left: &mut u64) -> Option<Whole<'d>> {
    let rest = whole.strip_prefix(format!("{id} 0 obj").as_bytes())?;
    let (value, end) = value(rest, after_blanks(rest, 0), 0)?;
    let mut after = rest[end..].trim_ascii_start();
    let mut stream = None;
    if let Some(inner) = after.strip_prefix(b"stream") {
        let inner = inner.strip_prefix(b"\r").unwrap_or(inner);
        let inner = inner.strip_prefix(b"\n")?;
        let Number(len) = entry(&value, "Length")? else {
            return None;
        };
        if len.fract() != 0.0 || *len < 0.0 {
            return None;
        }
        let (data, behind) = inner.split_at_checked(*len as usize)?;
        let size = unpacked(&value, data, left)?;
        stream = Some(Stream { data, size });
        after = behind.trim_ascii_start();
        after = after.strip_prefix(b"endstream")?.trim_ascii_start();
    }
    let is_all = after.strip_prefix(b"endobj")?.trim_ascii().is_empty();
    is_all.then_some(Whole { value, stream })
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
    /// The links and fields of a page, and one of them.
    Notes,
    Note,
    /// One that the structure names.
    Held,
    /// The fields of a form, and one of them.
    Fields,
    Field,
    Mark,
    Border,
    Signature,
    Action,
    /// How a field looks, or how it does in one of its states.
    Looks,
    Form,
    FormFonts,
    PlainFont,
    Names,
    /// Files by name, or their list.
    Files,
    FileList,
    File,
    Embedded,
    About,
    Settings,
    Outline,
    Place,
    /// What is drawn, and what that needs.
    Resources,
    Font,
    /// The names of the letters that are drawings, and what is said of them.
    Places,
    DrawnDescriptor,
    Letters,
    System,
    Descriptor,
    FontFile,
    Bytes,
    Codes,
    State,
    Mask,
    Space,
    Profile,
    Pattern,
    Shading,
    Function,
    Drawn,
    Blend,
    /// Everything that is not shown: the structure, notes on the file and so
    /// on.
    Other,
}

/// What an entry holds.
#[derive(Clone, Copy)]
enum Is {
    /// One of these names, or any.
    Word(&'static [&'static str]),
    Number,
    Text,
    /// This text.
    Says(&'static [u8]),
    Truth,
    /// So many numbers, or any number of them.
    Numbers(Option<usize>),
    Words,
    /// A list of truths that all hold.
    Yes,
    Box,
    /// A number from 0 to 1.
    Share,
    One,
    /// A number above 0.
    Above,
    /// How wide letters are: numbers, and lists of them.
    Widths,
    /// Texts, or pairs of them.
    Choices,
    /// The value of a field.
    Chosen,
    /// The page it is on.
    Page,
    To(Role),
    Each(Role),
    Named(Role),
}

/// The entries something may have, and whether it has to have them.
type Entries = &'static [(&'static str, Is, bool)];

const YES: bool = true;
const NO: bool = false;
const ANY: Is = Is::Word(&[]);
const DEFLATED: Is = Is::Word(&["FlateDecode"]);
const BOX: Is = Is::Box;
const TURN: Is = Is::Numbers(Some(6));

const CATALOG: Entries = &[
    ("AF", Is::To(Role::FileList), NO),
    ("AcroForm", Is::To(Role::Form), NO),
    ("Lang", Is::Text, NO),
    ("MarkInfo", Is::To(Role::Other), NO),
    ("Metadata", Is::To(Role::Other), NO),
    ("Names", Is::To(Role::Names), NO),
    ("Outlines", Is::To(Role::Outline), NO),
    ("OutputIntents", Is::To(Role::Other), NO),
    ("PageLabels", Is::To(Role::Other), NO),
    ("StructTreeRoot", Is::To(Role::Other), NO),
    ("Type", Is::Word(&["Catalog"]), YES),
    ("ViewerPreferences", Is::To(Role::Settings), NO),
];
const SETTINGS: Entries = &[("DisplayDocTitle", Is::Truth, NO)];
const PAGE: Entries = &[
    ("Annots", Is::To(Role::Notes), NO),
    ("MediaBox", BOX, YES),
    ("Resources", Is::To(Role::Resources), NO),
    ("StructParents", Is::Number, NO),
    ("Tabs", Is::Word(&["S"]), NO),
    ("Type", Is::Word(&["Page"]), YES),
];
const LINK: Entries = &[
    ("A", Is::To(Role::Action), NO),
    // Without this entry there is a line around it.
    ("Border", Is::Numbers(Some(3)), YES),
    ("Contents", Is::Text, NO),
    ("Dest", Is::To(Role::Place), NO),
    ("F", Is::Number, YES),
    ("Rect", BOX, YES),
    ("StructParent", Is::Number, NO),
    ("Subtype", Is::Word(&["Link"]), YES),
    ("Type", Is::Word(&["Annot"]), NO),
];
const WIDGET: Entries = &[
    ("AP", Is::To(Role::Looks), YES),
    ("AS", ANY, NO),
    ("BS", Is::To(Role::Border), NO),
    ("F", Is::Number, YES),
    ("MK", Is::To(Role::Mark), NO),
    ("P", Is::Page, NO),
    ("Parent", Is::To(Role::Field), NO),
    ("Rect", Is::Numbers(Some(4)), YES),
    ("StructParent", Is::Number, NO),
    ("Subtype", Is::Word(&["Widget"]), YES),
    ("Type", Is::Word(&["Annot"]), NO),
];
const FIELD: Entries = &[
    ("DA", Is::Text, NO),
    ("DV", Is::Chosen, NO),
    ("FT", Is::Word(&["Btn", "Ch", "Sig", "Tx"]), YES),
    ("Ff", Is::Number, NO),
    ("I", Is::Numbers(None), NO),
    ("MaxLen", Is::Number, NO),
    ("Opt", Is::Choices, NO),
    ("Q", Is::Number, NO),
    ("T", Is::Text, YES),
    ("TU", Is::Text, NO),
    ("V", Is::Chosen, NO),
];
const KIDS: (&str, Is, bool) = ("Kids", Is::Each(Role::Field), YES);
const MARK: Entries = &[
    ("BC", Is::Numbers(None), NO),
    ("BG", Is::Numbers(None), NO),
    ("CA", Is::Text, NO),
    ("R", Is::Number, NO),
];
const BORDER: Entries = &[("S", Is::Word(&["S"]), NO), ("W", Is::Number, YES)];
const SIGNATURE: Entries = &[
    ("ByteRange", Is::Numbers(Some(4)), YES),
    ("ContactInfo", Is::Text, NO),
    ("Contents", Is::Text, YES),
    ("Filter", Is::Word(&["Adobe.PPKLite"]), YES),
    ("Location", Is::Text, NO),
    ("M", Is::Text, NO),
    ("Name", Is::Text, NO),
    ("Reason", Is::Text, NO),
    ("SubFilter", Is::Word(&["ETSI.CAdES.detached"]), YES),
    ("Type", Is::Word(&["Sig"]), YES),
];
const FORM: Entries = &[
    ("DA", Is::Text, NO),
    ("DR", Is::To(Role::FormFonts), NO),
    ("Fields", Is::To(Role::Fields), YES),
    ("SigFlags", Is::Number, NO),
];
const FORM_FONTS: Entries = &[("Font", Is::Named(Role::PlainFont), YES)];
/// Fonts that every program brings along, for what people fill in.
const PLAIN_FONT: Entries = &[
    (
        "BaseFont",
        Is::Word(&["Courier", "Helvetica", "Times-Roman", "ZapfDingbats"]),
        YES,
    ),
    ("Encoding", Is::Word(&["WinAnsiEncoding"]), NO),
    ("Subtype", Is::Word(&["Type1"]), YES),
    ("Type", Is::Word(&["Font"]), YES),
];
const ACTION: Entries = &[
    ("S", Is::Word(&["URI"]), YES),
    ("Type", Is::Word(&["Action"]), NO),
    ("URI", Is::Text, YES),
];
const LOOKS: Entries = &[("N", Is::To(Role::Drawn), YES)];
const NAMES: Entries = &[
    ("Dests", Is::To(Role::Other), NO),
    ("EmbeddedFiles", Is::To(Role::Files), NO),
];
const FILES: Entries = &[
    ("Kids", Is::Each(Role::Files), NO),
    ("Limits", Is::To(Role::Other), NO),
    ("Names", Is::To(Role::FileList), NO),
];
const FILE: Entries = &[
    ("AFRelationship", ANY, NO),
    ("Desc", Is::Text, NO),
    ("EF", Is::To(Role::Embedded), YES),
    ("F", Is::Text, YES),
    ("Type", Is::Word(&["Filespec"]), YES),
    ("UF", Is::Text, NO),
];
const EMBEDDED: Entries = &[
    ("F", Is::To(Role::Bytes), YES),
    ("UF", Is::To(Role::Bytes), NO),
];
const BYTES: Entries = &[
    ("Filter", DEFLATED, NO),
    ("Length", Is::Number, YES),
    ("Params", Is::To(Role::About), NO),
    ("Subtype", ANY, NO),
    ("Type", Is::Word(&["EmbeddedFile"]), NO),
];
const ABOUT: Entries = &[("ModDate", Is::Text, NO), ("Size", Is::Number, NO)];
const OUTLINE: Entries = &[
    ("Count", Is::Number, NO),
    ("Dest", Is::To(Role::Place), NO),
    ("First", Is::To(Role::Outline), NO),
    ("Last", Is::To(Role::Outline), NO),
    ("Next", Is::To(Role::Outline), NO),
    ("Parent", Is::To(Role::Outline), NO),
    ("Prev", Is::To(Role::Outline), NO),
    ("Title", Is::Text, NO),
    ("Type", Is::Word(&["Outlines"]), NO),
];
const RESOURCES: Entries = &[
    ("ColorSpace", Is::Named(Role::Space), NO),
    ("ExtGState", Is::Named(Role::State), NO),
    ("Font", Is::Named(Role::Font), NO),
    ("Pattern", Is::Named(Role::Pattern), NO),
    ("ProcSet", Is::Words, NO),
    ("Shading", Is::Named(Role::Shading), NO),
    ("XObject", Is::Named(Role::Drawn), NO),
];
const FONT: Entries = &[
    ("BaseFont", ANY, YES),
    ("DescendantFonts", Is::Each(Role::Letters), YES),
    ("Encoding", Is::Word(&["Identity-H"]), YES),
    ("Subtype", Is::Word(&["Type0"]), YES),
    ("ToUnicode", Is::To(Role::Codes), YES),
    ("Type", Is::Word(&["Font"]), YES),
];
/// A font whose letters are drawings, such as little pictures in colour.
const DRAWN_FONT: Entries = &[
    ("Encoding", Is::To(Role::Places), YES),
    ("FirstChar", Is::Number, YES),
    ("FontBBox", Is::Numbers(Some(4)), YES),
    ("FontDescriptor", Is::To(Role::DrawnDescriptor), NO),
    ("FontMatrix", TURN, YES),
    ("LastChar", Is::Number, YES),
    ("Name", ANY, NO),
    ("Resources", Is::To(Role::Resources), NO),
    ("Subtype", Is::Word(&["Type3"]), YES),
    ("ToUnicode", Is::To(Role::Codes), YES),
    ("Type", Is::Word(&["Font"]), YES),
    ("Widths", Is::Numbers(None), YES),
];
const PLACES: Entries = &[("Type", Is::Word(&["Encoding"]), NO)];
const DRAWN_DESCRIPTOR: Entries = &[
    ("Ascent", Is::Number, NO),
    ("Descent", Is::Number, NO),
    ("Flags", Is::Number, YES),
    ("FontBBox", Is::Numbers(Some(4)), NO),
    ("FontFamily", Is::Text, NO),
    ("FontName", ANY, YES),
    ("FontStretch", ANY, NO),
    ("FontWeight", Is::Number, NO),
    ("ItalicAngle", Is::Number, NO),
    ("Type", Is::Word(&["FontDescriptor"]), YES),
];
const LETTERS: Entries = &[
    ("BaseFont", ANY, YES),
    ("CIDSystemInfo", Is::To(Role::System), YES),
    ("CIDToGIDMap", Is::Word(&["Identity"]), NO),
    ("DW", Is::Number, YES),
    ("FontDescriptor", Is::To(Role::Descriptor), YES),
    ("Subtype", Is::Word(&["CIDFontType0", "CIDFontType2"]), YES),
    ("Type", Is::Word(&["Font"]), YES),
    ("W", Is::Widths, NO),
];
const SYSTEM: Entries = &[
    ("Ordering", Is::Says(b"(Identity)"), YES),
    ("Registry", Is::Says(b"(Adobe)"), YES),
    ("Supplement", Is::Number, YES),
];
const DESCRIPTOR: Entries = &[
    ("Ascent", Is::Number, NO),
    ("CIDSet", Is::To(Role::Bytes), NO),
    ("CapHeight", Is::Number, NO),
    ("Descent", Is::Number, NO),
    ("Flags", Is::Number, YES),
    ("FontBBox", Is::Numbers(Some(4)), NO),
    ("FontFile2", Is::To(Role::FontFile), NO),
    ("FontFile3", Is::To(Role::FontFile), NO),
    ("FontName", ANY, YES),
    ("ItalicAngle", Is::Number, NO),
    ("StemV", Is::Number, NO),
    ("Type", Is::Word(&["FontDescriptor"]), YES),
];
const FONT_FILE: Entries = &[
    ("Filter", DEFLATED, NO),
    ("Length", Is::Number, YES),
    ("Subtype", Is::Word(&["CIDFontType0C"]), NO),
];
const CODES: Entries = &[
    ("Filter", DEFLATED, NO),
    ("Length", Is::Number, YES),
    ("Type", Is::Word(&["CMap"]), YES),
    ("WMode", Is::Number, NO),
];
const STATE: Entries = &[
    ("BM", Is::Word(MODES), NO),
    ("CA", Is::Share, NO),
    ("SMask", Is::To(Role::Mask), NO),
    ("Type", Is::Word(&["ExtGState"]), YES),
    ("ca", Is::Share, NO),
];
const MODES: &[&str] = &[
    "Color",
    "ColorBurn",
    "ColorDodge",
    "Darken",
    "Difference",
    "Exclusion",
    "HardLight",
    "Hue",
    "Lighten",
    "Luminosity",
    "Multiply",
    "Normal",
    "Overlay",
    "Saturation",
    "Screen",
    "SoftLight",
];
const MASK: Entries = &[
    ("G", Is::To(Role::Drawn), YES),
    ("S", Is::Word(&["Alpha", "Luminosity"]), YES),
    ("Type", Is::Word(&["Mask"]), YES),
];
const PROFILE: Entries = &[
    ("Filter", DEFLATED, NO),
    ("Length", Is::Number, YES),
    ("N", Is::Number, YES),
    ("Range", Is::Numbers(None), NO),
];
const TILES: Entries = &[
    ("BBox", BOX, YES),
    ("Filter", DEFLATED, NO),
    ("Length", Is::Number, YES),
    ("Matrix", TURN, NO),
    ("PaintType", Is::One, YES),
    ("PatternType", Is::Number, YES),
    ("Resources", Is::To(Role::Resources), YES),
    ("TilingType", Is::One, YES),
    ("Type", Is::Word(&["Pattern"]), NO),
    ("XStep", Is::Above, YES),
    ("YStep", Is::Above, YES),
];
const SHADED: Entries = &[
    ("Matrix", TURN, NO),
    ("PatternType", Is::Number, YES),
    ("Shading", Is::To(Role::Shading), YES),
    ("Type", Is::Word(&["Pattern"]), NO),
];
const SHADING: Entries = &[
    ("AntiAlias", Is::Truth, NO),
    ("ColorSpace", Is::To(Role::Space), YES),
    ("Coords", Is::Numbers(None), NO),
    ("Domain", Is::Numbers(None), NO),
    ("Extend", Is::Yes, NO),
    ("Function", Is::To(Role::Function), YES),
    ("Matrix", TURN, NO),
    ("ShadingType", Is::Number, YES),
];
const FUNCTION: Entries = &[
    ("Bounds", Is::Numbers(None), NO),
    ("C0", Is::Numbers(None), NO),
    ("C1", Is::Numbers(None), NO),
    ("Domain", Is::Numbers(None), YES),
    ("Encode", Is::Numbers(None), NO),
    ("Filter", DEFLATED, NO),
    ("FunctionType", Is::Number, YES),
    ("Functions", Is::Each(Role::Function), NO),
    ("Length", Is::Number, NO),
    ("N", Is::Number, NO),
    ("Range", Is::Numbers(None), NO),
];
const DRAWING: Entries = &[
    ("BBox", Is::Numbers(Some(4)), YES),
    ("Filter", DEFLATED, NO),
    ("Group", Is::To(Role::Blend), NO),
    ("Length", Is::Number, YES),
    ("Resources", Is::To(Role::Resources), NO),
    ("Subtype", Is::Word(&["Form"]), YES),
    ("Type", Is::Word(&["XObject"]), NO),
];
const PICTURE: Entries = &[
    ("BitsPerComponent", Is::Number, YES),
    ("ColorSpace", Is::To(Role::Space), YES),
    ("Decode", Is::Numbers(Some(8)), NO),
    ("Filter", Is::Word(&["DCTDecode", "FlateDecode"]), NO),
    ("Height", Is::Number, YES),
    ("Interpolate", Is::Truth, NO),
    ("Length", Is::Number, YES),
    ("SMask", Is::To(Role::Drawn), NO),
    ("Subtype", Is::Word(&["Image"]), YES),
    ("Type", Is::Word(&["XObject"]), NO),
    ("Width", Is::Number, YES),
];
const BLEND: Entries = &[
    ("CS", Is::To(Role::Space), NO),
    ("I", Is::Truth, NO),
    ("S", Is::Word(&["Transparency"]), YES),
    ("Type", Is::Word(&["Group"]), NO),
];

/// What runs, loads or changes something, wherever it stands.
const NEVER: &[&str] = &[
    "AA",
    "AP",
    "Alternates",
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
    "URI",
    "XFA",
];

/// What draws on a page, and what stands before each: `n` a number, `s` a
/// text, `l` a list of both, `d` what is said about a part, `/` a name, and
/// other letters a name of that kind of thing.
const DRAWS: &[(&str, &[&str])] = &[
    ("B", &[""]),
    ("B*", &[""]),
    ("BDC", &["/d"]),
    ("BMC", &["/"]),
    ("BT", &[""]),
    ("CS", &["C"]),
    ("Do", &["X"]),
    ("EMC", &[""]),
    ("ET", &[""]),
    ("G", &["n"]),
    ("J", &["n"]),
    ("K", &["nnnn"]),
    ("M", &["n"]),
    ("Q", &[""]),
    ("RG", &["nnn"]),
    ("S", &[""]),
    ("SCN", &["n", "nnn", "nnnn", "P"]),
    ("TJ", &["l"]),
    ("Tf", &["Fn"]),
    ("Tj", &["s"]),
    ("Tm", &["nnnnnn"]),
    ("Tr", &["n"]),
    ("W", &[""]),
    ("W*", &[""]),
    ("c", &["nnnnnn"]),
    ("cm", &["nnnnnn"]),
    ("cs", &["C"]),
    ("d", &["ln"]),
    ("f", &[""]),
    ("f*", &[""]),
    ("g", &["n"]),
    ("gs", &["E"]),
    ("h", &[""]),
    ("j", &["n"]),
    ("k", &["nnnn"]),
    ("l", &["nn"]),
    ("m", &["nn"]),
    ("n", &[""]),
    ("q", &[""]),
    ("rg", &["nnn"]),
    ("scn", &["n", "nnn", "nnnn", "P"]),
    ("sh", &["S"]),
    ("w", &["n"]),
];

/// The most bytes of what draws that are read, also if it is read again for
/// another place.
const MAX_READ: usize = 2_000_000_000;
/// The same for one part, which is held as a whole.
const MAX_HELD: usize = 500_000_000;
/// The same for what draws, all together.
const MAX_DRAWN: usize = 1_000_000_000;

struct Check<'p, 'd> {
    parts: &'p BTreeMap<u32, Whole<'d>>,
    /// What is still to be looked at, and what was.
    open: Vec<(u32, Role)>,
    seen: BTreeSet<(u32, Role)>,
    reached: BTreeSet<u32>,
    /// The catalog and the tree of pages.
    pages: BTreeSet<u32>,
    /// The part that is looked at, and which of them lead to which.
    now: u32,
    ways: BTreeSet<(u32, u32)>,
    /// The names of fields.
    names: BTreeSet<Vec<u16>>,
    /// The looks of fields, which alone may be turned by themselves.
    looks: BTreeSet<u32>,
    /// How many bytes may still be read, and how many of what draws.
    left: usize,
    left_drawn: usize,
    budget: super::fits::Budget,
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
        now: 0,
        ways: BTreeSet::new(),
        names: BTreeSet::new(),
        looks: BTreeSet::new(),
        left: MAX_READ,
        left_drawn: MAX_DRAWN,
        budget: super::fits::Budget::new(),
    };
    let Part(root) = entry(&trailer, "Root")? else {
        return None;
    };
    check.catalog(*root)?;
    for (name, value) in dictionary(&trailer)? {
        if !matches!(&name[..], b"Root" | b"Size" | b"Prev") {
            check.any(value, Role::Other)?;
        }
    }
    // Spaces of colours that stand in the file without being used are never
    // shown. The library that writes PDF files leaves some behind.
    for (id, part) in parts {
        if matches!(&part.value, List(all) if matches!(&all[..], [Name(n), Part(_)] if n == b"ICCBased"))
        {
            check.open.push((*id, Role::Space));
        }
    }
    while let Some((id, role)) = check.open.pop() {
        check.reached.insert(id);
        if !check.seen.insert((id, role)) {
            // Each link and field stands at one place only.
            if matches!(role, Role::Note | Role::Field) && parts.get(&id)?.is_shown() {
                return None;
            }
            continue;
        }
        check.budget.is_left().then_some(())?;
        check.now = id;
        check.one(parts.get(&id)?, role)?;
    }
    // A field that is shown but that the form does not know, or the other way
    // round, would be passed over by some programs.
    let is_known = |(id, role): &(u32, Role)| {
        let part = parts.get(id);
        let is_field = part.is_some_and(|p| is_word(&p.value, "Subtype", "Widget"));
        let has = |role| check.seen.contains(&(*id, role));
        match role {
            Role::Note | Role::Held if is_field => has(Role::Field) && has(Role::Note),
            Role::Held => has(Role::Note),
            Role::Field if is_field => has(Role::Note),
            _ => true,
        }
    };
    let is_whole = check.reached.len() == parts.len() && check.seen.iter().all(is_known);
    (is_whole && check.is_without_circles()).then_some(())
}

fn dictionary<'v, 'd>(value: &'v Value<'d>) -> Option<&'v BTreeMap<Vec<u8>, Value<'d>>> {
    match value {
        Dictionary(all) => Some(all),
        _ => None,
    }
}

fn is_word(value: &Value<'_>, key: &str, name: &str) -> bool {
    matches!(entry(value, key), Some(Name(n)) if n == name.as_bytes())
}

fn size(value: &Value<'_>, key: &str) -> Option<f64> {
    match entry(value, key) {
        Some(Number(n)) => Some(*n),
        _ => None,
    }
}

impl<'p, 'd> Check<'p, 'd> {
    /// A part that is no stream and belongs to one place only.
    fn own(&mut self, id: u32) -> Option<&'p Value<'d>> {
        let part = self.parts.get(&id)?;
        self.pages.insert(id);
        (self.reached.insert(id) && part.stream.is_none()).then_some(&part.value)
    }

    fn catalog(&mut self, id: u32) -> Option<()> {
        let root = self.own(id)?;
        let Part(tree) = entry(root, "Pages")? else {
            return None;
        };
        // The tree of pages. Each node counts the pages under it.
        let mut counts: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        let mut pages = Vec::new();
        let mut open = vec![(*tree, Vec::new())];
        while let Some((id, above)) = open.pop() {
            let node = self.own(id)?;
            let parent = match entry(node, "Parent") {
                Some(Part(parent)) => Some(parent),
                None => None,
                _ => return None,
            };
            if parent != above.last() || above.len() > DEPTH {
                return None;
            }
            if is_word(node, "Type", "Page") {
                for up in &above {
                    counts.get_mut(up)?.1 += 1.0;
                }
                pages.push((id, node));
                continue;
            }
            let (List(kids), Number(count)) = (entry(node, "Kids")?, entry(node, "Count")?) else {
                return None;
            };
            let mut known = dictionary(node)?.keys();
            if !is_word(node, "Type", "Pages")
                || !known.all(|n| matches!(&n[..], b"Type" | b"Kids" | b"Count" | b"Parent"))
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
        if !counts.values().all(|(a, b)| a == b) {
            return None;
        }
        // Now all pages are known, and what leads to one.
        self.entries(root, &[CATALOG], &["Pages"])?;
        for (id, page) in pages {
            self.now = id;
            self.entries(page, &[PAGE], &["Parent", "Contents"])?;
            entry(page, "MediaBox").filter(|b| is_box(b))?;
            if let Some(contents) = entry(page, "Contents") {
                let Part(contents) = contents else {
                    return None;
                };
                let part = self.parts.get(contents)?;
                let known = dictionary(&part.value)?.keys();
                if !known
                    .into_iter()
                    .all(|k| matches!(&k[..], b"Length" | b"Filter"))
                {
                    return None;
                }
                self.reached.insert(*contents);
                self.draws(part, entry(page, "Resources"), false)?;
            }
        }
        Some(())
    }

    /// The entries of something that has only known ones. `others` were looked
    /// at before.
    fn entries(&mut self, value: &'p Value<'d>, known: &[Entries], others: &[&str]) -> Option<()> {
        let all = dictionary(value)?;
        let known = || known.iter().flat_map(|k| k.iter());
        for (name, value) in all {
            if others.iter().any(|o| o.as_bytes() == name) {
                continue;
            }
            let (_, is, _) = known().find(|(n, ..)| n.as_bytes() == name)?;
            self.holds(value, *is)?;
        }
        let mut needed = known().filter(|(_, _, is_needed)| *is_needed);
        needed
            .all(|(name, ..)| all.contains_key(name.as_bytes()))
            .then_some(())
    }

    /// Whether a value is what it has to be.
    fn holds(&mut self, value: &'p Value<'d>, is: Is) -> Option<()> {
        let each = |fits: fn(&Value<'_>) -> bool| match value {
            List(all) => all.iter().all(fits),
            _ => false,
        };
        let is_number = |v: &Value<'_>| matches!(v, Number(_));
        let is_text = |v: &Value<'_>| matches!(v, Text(_));
        let fits = match is {
            Is::To(role) => return self.any(value, role),
            Is::Each(role) => {
                let List(all) = value else {
                    return None;
                };
                return all.iter().try_for_each(|v| self.any(v, role));
            }
            Is::Named(role) => {
                return dictionary(value)?
                    .values()
                    .try_for_each(|v| self.any(v, role));
            }
            Is::Word(words) => {
                let Name(name) = value else {
                    return None;
                };
                words.is_empty() || words.iter().any(|w| w.as_bytes() == name)
            }
            Is::Number => is_number(value),
            Is::Text => is_text(value),
            Is::Says(text) => matches!(value, Text(t) if *t == text),
            Is::Truth => matches!(value, Value::Truth(_)),
            Is::Numbers(count) => {
                each(is_number) && matches!(value, List(v) if count.is_none_or(|n| n == v.len()))
            }
            Is::Words => each(|v| matches!(v, Name(_))),
            Is::Yes => each(|v| matches!(v, Value::Truth(true))),
            Is::Widths => are_widths(value)?,
            Is::Box => is_box(value),
            Is::Share => matches!(value, Number(n) if (0.0..=1.0).contains(n)),
            Is::One => matches!(value, Number(1.0)),
            Is::Above => matches!(value, Number(n) if *n > 0.0),
            Is::Choices => {
                each(is_text)
                    || each(|v| match v {
                        List(pair) => matches!(pair[..], [Text(_), Text(_)]),
                        _ => false,
                    })
            }
            Is::Chosen => match value {
                Part(_) => return self.any(value, Role::Signature),
                value => matches!(value, Text(_) | Name(_)),
            },
            Is::Page => matches!(value, Part(id) if self.pages.contains(id)),
        };
        fits.then_some(())
    }

    /// A value, or the part it names.
    fn any(&mut self, value: &'p Value<'d>, role: Role) -> Option<()> {
        match value {
            // Pages are looked at from the tree of pages.
            Part(id) if self.pages.contains(id) => (role == Role::Other).then_some(()),
            Part(id) => {
                if is_drawn(role) && self.now != 0 {
                    self.ways.insert((self.now, *id));
                }
                self.open.push((*id, role));
                Some(())
            }
            // Each field is a part, so that it can be found again.
            _ if matches!(role, Role::Note | Role::Held | Role::Field) => None,
            _ => self.plain(value, role),
        }
    }

    /// Whether nothing that is drawn holds itself.
    fn is_without_circles(&self) -> bool {
        let mut waits: BTreeMap<u32, usize> = BTreeMap::new();
        for (from, to) in &self.ways {
            waits.entry(*from).or_default();
            *waits.entry(*to).or_default() += 1;
        }
        let mut free: Vec<u32> = waits.iter().filter(|w| *w.1 == 0).map(|w| *w.0).collect();
        let mut done = 0;
        while let Some(id) = free.pop() {
            done += 1;
            for (_, to) in self.ways.range((id, 0)..=(id, u32::MAX)) {
                let Some(n) = waits.get_mut(to) else {
                    continue;
                };
                *n -= 1;
                if *n == 0 {
                    free.push(*to);
                }
            }
        }
        done == waits.len()
    }

    /// What is a part of its own.
    fn one(&mut self, part: &'p Whole<'d>, role: Role) -> Option<()> {
        let value = &part.value;
        let known = match role {
            Role::Bytes => BYTES,
            Role::Codes => CODES,
            Role::Profile => PROFILE,
            Role::Drawn if is_word(value, "Subtype", "Image") => {
                self.picture(part)?;
                PICTURE
            }
            Role::Drawn => {
                // Only what holds nothing has no size.
                let is_empty = part.stream.as_ref().is_some_and(|s| s.size == 0);
                (is_empty || is_box(entry(value, "BBox")?)).then_some(())?;
                self.draws(part, entry(value, "Resources"), false)?;
                if let Some(turn) = entry(value, "Matrix") {
                    let is_look = self.looks.contains(&self.now) && is_turn(turn);
                    let own: Entries = &[("Matrix", TURN, YES)];
                    return is_look.then(|| self.entries(value, &[DRAWING, own], &[]))?;
                }
                DRAWING
            }
            Role::Pattern if part.stream.is_some() => {
                (size(value, "PatternType") == Some(1.0)).then_some(())?;
                self.draws(part, entry(value, "Resources"), false)?;
                TILES
            }
            // What it does was looked at with the gradient.
            Role::Function if part.stream.is_some() => {
                (size(value, "FunctionType") == Some(4.0)).then_some(FUNCTION)?
            }
            Role::FontFile => {
                let (data, _) = self.unpacked(part)?;
                let is_read = if is_word(value, "Subtype", "CIDFontType0C") {
                    super::fits::is_curved_font(&data, &mut self.budget)
                } else {
                    super::fits::is_true_font(&data)
                };
                is_read.then_some(FONT_FILE)?
            }
            Role::Other => return self.other(value, part.stream.is_some()),
            _ if part.stream.is_some() => return None,
            _ => return self.plain(value, role),
        };
        part.stream.as_ref()?;
        self.entries(value, &[known], &[])
    }

    /// What is no stream.
    fn plain(&mut self, value: &'p Value<'d>, role: Role) -> Option<()> {
        let known = match role {
            Role::Notes => return self.holds(value, Is::Each(Role::Note)),
            Role::Fields => {
                let List(all) = value else {
                    return None;
                };
                // Two fields of one name would have one value for some
                // programs and two for others.
                for one in all {
                    let Part(id) = one else {
                        return None;
                    };
                    let Some(Text(name)) = entry(&self.parts.get(id)?.value, "T") else {
                        return None;
                    };
                    if !self.names.insert(letters(name, false)?) {
                        return None;
                    }
                }
                return self.holds(value, Is::Each(Role::Field));
            }
            Role::FileList => {
                // The list by name has the names in between.
                let List(all) = value else {
                    return None;
                };
                let mut all = all.iter().filter(|v| !matches!(v, Text(_)));
                return all.try_for_each(|v| self.any(v, Role::File));
            }
            Role::Files if matches!(value, List(_)) => {
                return self.holds(value, Is::Each(Role::Files));
            }
            Role::Note | Role::Held | Role::Field => return self.note(value, role),
            Role::Looks => {
                // Either one look, or one for each state.
                let look = entry(value, "N")?;
                let states = match look {
                    Part(id) if self.parts.get(id)?.stream.is_none() => {
                        self.reached.insert(*id);
                        Some(&self.parts.get(id)?.value)
                    }
                    Part(_) => None,
                    look => Some(look),
                };
                let states_or_one = states.or(Some(value)).and_then(dictionary)?;
                for look in states_or_one.values() {
                    if let Part(id) = look {
                        self.looks.insert(*id);
                    }
                }
                let Some(states) = states else {
                    return self.entries(value, &[LOOKS], &[]);
                };
                (dictionary(value)?.len() == 1).then_some(())?;
                let mut looks = dictionary(states)?.values();
                if !looks.all(|v| matches!(v, Part(_))) {
                    return None;
                }
                return self.holds(states, Is::Named(Role::Drawn));
            }
            Role::Action => {
                let address = matches!(entry(value, "URI"), Some(Text(t)) if is_address(t));
                address.then_some(ACTION)?
            }
            Role::File => {
                let files = entry(value, "EF")?;
                let same = |a: Option<&Value<'_>>, b: Option<&Value<'_>>| match (a, b) {
                    (_, None) => true,
                    (Some(Part(a)), Some(Part(b))) => a == b,
                    (Some(Text(a)), Some(Text(b))) => {
                        letters(a, true).is_some_and(|a| Some(a) == letters(b, true))
                    }
                    _ => false,
                };
                // All programs find the same file under the same name.
                let has_one = same(entry(value, "F"), entry(value, "UF"))
                    && same(entry(files, "F"), entry(files, "UF"));
                has_one.then_some(FILE)?
            }
            Role::Place => {
                let List(all) = value else {
                    return None;
                };
                let [Part(page), Name(kind), rest @ ..] = &all[..] else {
                    return None;
                };
                let fits = self.pages.contains(page)
                    && kind == b"XYZ"
                    && rest.len() == 3
                    && rest.iter().all(|v| matches!(v, Number(_) | Value::Null));
                return fits.then_some(());
            }
            Role::Space => {
                return match value {
                    Name(n) => {
                        matches!(&n[..], b"DeviceRGB" | b"DeviceGray" | b"DeviceCMYK").then_some(())
                    }
                    List(all) => match &all[..] {
                        [Name(n), profile @ Part(_)] if n == b"ICCBased" => {
                            self.any(profile, Role::Profile)
                        }
                        _ => None,
                    },
                    _ => None,
                };
            }
            Role::Letters => {
                // The file of a font goes with its kind.
                let about = match entry(value, "FontDescriptor")? {
                    Part(id) => &self.parts.get(id)?.value,
                    about => about,
                };
                let [old, new] = ["FontFile2", "FontFile3"].map(|f| entry(about, f).is_some());
                let is_old = is_word(value, "Subtype", "CIDFontType2");
                let fits = old == is_old
                    && new != is_old
                    && entry(value, "CIDToGIDMap").is_some() == is_old;
                fits.then_some(LETTERS)?
            }
            Role::Places => {
                return self.entries(value, &[PLACES], &["Differences"]);
            }
            Role::DrawnDescriptor => DRAWN_DESCRIPTOR,
            Role::Font if is_word(value, "Subtype", "Type3") => {
                self.letters_drawn(value)?;
                return self.entries(value, &[DRAWN_FONT], &["CharProcs"]);
            }
            Role::Font => {
                matches!(entry(value, "DescendantFonts"), Some(List(all)) if all.len() == 1)
                    .then_some(FONT)?
            }
            Role::Pattern => {
                (size(value, "PatternType") == Some(2.0)).then_some(())?;
                // Numbers with few digits would show much enlarged places in
                // their own ways.
                let shown = self.at(entry(value, "Shading")?)?;
                let most = |name: &str, from: &Value<'_>| match entry(from, name) {
                    Some(List(all)) => all.iter().fold(0.0_f64, |most, v| match v {
                        Number(n) => most.max(n.abs()),
                        _ => most,
                    }),
                    _ => 0.0,
                };
                let turn = match entry(value, "Matrix") {
                    Some(List(all)) => all.iter().take(4).fold(0.0_f64, |most, v| match v {
                        Number(n) => most.max(n.abs()),
                        _ => most,
                    }),
                    _ => 1.0,
                };
                let is_free = size(shown, "ShadingType") == Some(1.0);
                (!is_free || most("Domain", shown) * turn <= 5e6).then_some(())?;
                SHADED
            }
            Role::Function => matches!(size(value, "FunctionType"), Some(2.0 | 3.0))
                .then_some(FUNCTION)
                .filter(|_| entry(value, "Length").is_none())?,
            Role::Mark => MARK,
            Role::Border => BORDER,
            Role::Signature => SIGNATURE,
            Role::Form => FORM,
            Role::FormFonts => FORM_FONTS,
            Role::PlainFont => PLAIN_FONT,
            Role::Names => NAMES,
            Role::Files => FILES,
            Role::Embedded => EMBEDDED,
            Role::About => ABOUT,
            Role::Settings => SETTINGS,
            Role::Outline => OUTLINE,
            Role::Resources => RESOURCES,
            Role::System => SYSTEM,
            Role::Descriptor => DESCRIPTOR,
            Role::State => STATE,
            Role::Mask => {
                // A picture has no place here for some programs.
                let Part(id) = entry(value, "G")? else {
                    return None;
                };
                let drawn = &self.parts.get(id)?.value;
                let is_form = is_word(drawn, "Subtype", "Form") && entry(drawn, "Group").is_some();
                is_form.then_some(MASK)?
            }
            Role::Shading => {
                self.gradient(value)?;
                SHADING
            }
            Role::Blend => BLEND,
            Role::Other => return self.other(value, false),
            Role::Drawn | Role::FontFile | Role::Bytes | Role::Codes | Role::Profile => {
                return None;
            }
        };
        self.entries(value, &[known], &[])
    }

    /// What a value stands for, if it names a part.
    fn at<'v>(&self, value: &'v Value<'d>) -> Option<&'v Value<'d>>
    where
        'p: 'v,
    {
        match value {
            Part(id) => Some(&self.parts.get(id)?.value),
            value => Some(value),
        }
    }

    /// How many numbers a colour of a space has.
    fn colors(&self, space: &Value<'d>) -> Option<usize> {
        match self.at(space)? {
            Name(n) => match &n[..] {
                b"DeviceGray" => Some(1),
                b"DeviceRGB" => Some(3),
                b"DeviceCMYK" => Some(4),
                _ => None,
            },
            List(all) => {
                let count = size(self.at(all.get(1)?)?, "N")?;
                [1, 3, 4].into_iter().find(|n| *n as f64 == count)
            }
            _ => None,
        }
    }

    /// Whether a gradient has all that it needs, and its colours as many
    /// numbers as they should.
    fn gradient(&mut self, value: &'p Value<'d>) -> Option<()> {
        let count = |name: &str| match entry(value, name) {
            Some(List(all)) => all.len(),
            _ => 0,
        };
        let shape = (
            count("Coords"),
            count("Extend"),
            count("Domain"),
            count("Matrix"),
        );
        let inputs = match (size(value, "ShadingType")?, shape) {
            (1.0, (0, 0, 4, 6)) => 2,
            (2.0, (4, 2, 0, 0)) | (3.0, (6, 2, 0, 0)) => 1,
            _ => return None,
        };
        if inputs == 2 {
            are_pairs(entry(value, "Domain")?).then_some(())?;
            // It is moved by the pattern and not on its own.
            let List(turn) = entry(value, "Matrix")? else {
                return None;
            };
            let stays = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
            let is_still = |(a, b): (&Value<'_>, f64)| matches!(a, Number(a) if *a == b);
            turn.iter().zip(stays).all(is_still).then_some(())?;
        }
        if let (3.0, Some(List(all))) = (size(value, "ShadingType")?, entry(value, "Coords")) {
            // Circles have no size below zero.
            let is_circle = |i: usize| matches!(all[i], Number(r) if r >= 0.0);
            (is_circle(2) && is_circle(5)).then_some(())?;
        }
        let colors = self.colors(entry(value, "ColorSpace")?)?;
        (self.outcome(entry(value, "Function")?, inputs, 0)? == colors).then_some(())
    }

    /// How many numbers a function gives, if it has all that it needs.
    fn outcome(&mut self, function: &'p Value<'d>, inputs: usize, depth: usize) -> Option<usize> {
        let about = match function {
            Part(id) => &self.parts.get(id)?.value,
            function => function,
        };
        let list = |name: &str| match entry(about, name) {
            Some(List(all)) => Some(&all[..]),
            _ => None,
        };
        let domain = entry(about, "Domain")?;
        if !are_pairs(domain)
            || list("Domain")?.len() != 2 * inputs
            || depth > 1
            || !self.budget.is_left()
        {
            return None;
        }
        if inputs == 1 && !matches!(list("Domain")?, [Number(0.0), Number(1.0)]) {
            return None;
        }
        // Colours go from 0 to 1, so that nothing is cut off.
        let is_free = |count: usize| match list("Range") {
            Some(all) => {
                let is_share = |p: &[Value<'_>]| matches!(p, [Number(0.0), Number(1.0)]);
                all.len() == 2 * count && all.chunks(2).all(is_share)
            }
            None => entry(about, "Range").is_none(),
        };
        match size(about, "FunctionType")? {
            2.0 if inputs == 1 => {
                let (from, to) = (list("C0")?.len(), list("C1")?.len());
                (from == to && size(about, "N")? == 1.0 && is_free(from)).then_some(from)
            }
            3.0 if inputs == 1 => {
                let (all, bounds, encode) = (list("Functions")?, list("Bounds")?, list("Encode")?);
                let mut last = 0.0;
                for bound in bounds {
                    let Number(bound) = bound else { return None };
                    (last..=1.0).contains(bound).then_some(())?;
                    last = *bound;
                }
                let is_share = |v: &Value<'_>| matches!(v, Number(n) if (0.0..=1.0).contains(n));
                if bounds.len() + 1 != all.len()
                    || encode.len() != 2 * all.len()
                    || !encode.iter().all(is_share)
                {
                    return None;
                }
                let mut count = None;
                for one in all {
                    let now = self.outcome(one, 1, depth + 1)?;
                    (*count.get_or_insert(now) == now).then_some(())?;
                }
                count.filter(|n| is_free(*n))
            }
            4.0 => {
                let Part(id) = function else { return None };
                let range = entry(about, "Range").filter(|r| are_pairs(r))?;
                let List(range) = range else { return None };
                let (program, _) = self.unpacked(self.parts.get(id)?)?;
                let mut reach = 0.0_f64;
                for n in list("Domain")? {
                    let Number(n) = n else { return None };
                    reach = reach.max(n.abs());
                }
                let count = super::fits::outcome(&program, inputs, reach)?;
                (range.len() == 2 * count).then_some(count)
            }
            _ => None,
        }
    }

    /// The letters of a font that are drawings: each has a width and a name,
    /// and the names stand in a row.
    fn letters_drawn(&mut self, font: &'p Value<'d>) -> Option<()> {
        let letters = dictionary(entry(font, "CharProcs")?)?;
        let List(widths) = entry(font, "Widths")? else {
            return None;
        };
        let names = match entry(font, "Encoding")? {
            Part(id) => &self.parts.get(id)?.value,
            names => names,
        };
        let List(names) = entry(names, "Differences")? else {
            return None;
        };
        let [Number(0.0), names @ ..] = &names[..] else {
            return None;
        };
        let count = names.len();
        let is_there = |n: &Value<'_>| matches!(n, Name(n) if letters.contains_key(n));
        let fits = (1..=256).contains(&count)
            && letters.len() == count
            && widths.len() == count
            && names.iter().all(is_there)
            && size(font, "FirstChar") == Some(0.0)
            && size(font, "LastChar") == Some((count - 1) as f64);
        fits.then_some(())?;
        for letter in letters.values() {
            let Part(id) = letter else {
                return None;
            };
            let part = self.parts.get(id)?;
            self.reached.insert(*id);
            self.ways.insert((self.now, *id));
            self.draws(part, entry(font, "Resources"), true)?;
            self.entries(
                &part.value,
                &[&[("Filter", DEFLATED, NO), ("Length", Is::Number, YES)]],
                &[],
            )?;
        }
        Some(())
    }

    /// A link or a field.
    fn note(&mut self, value: &'p Value<'d>, role: Role) -> Option<()> {
        let is_widget = is_word(value, "Subtype", "Widget");
        if !is_widget && role == Role::Field {
            // Those it holds are shown.
            let List(kids) = entry(value, "Kids")? else {
                return None;
            };
            let mut states = BTreeSet::new();
            for kid in kids {
                let Part(kid) = kid else {
                    return None;
                };
                let kid = &self.parts.get(kid)?.value;
                if !matches!(entry(kid, "Parent"), Some(Part(id)) if *id == self.now) {
                    return None;
                }
                states.extend(self.states(kid).into_iter().flat_map(BTreeMap::keys));
            }
            let is_shown = match entry(value, "V") {
                Some(Name(v)) => v == b"Off" || states.contains(v),
                _ => true,
            };
            if kids.is_empty() || !is_shown {
                return None;
            }
            return self.entries(value, &[FIELD, &[KIDS]], &[]);
        }
        // A signature without a place on the page has an empty look.
        let is_nowhere = is_widget && is_word(value, "FT", "Sig") && {
            let look = entry(value, "AP").and_then(|l| entry(l, "N"));
            matches!(look, Some(Part(id)) if self.parts.get(id)?.stream.as_ref()?.size == 0)
        };
        (is_nowhere || is_box(entry(value, "Rect")?)).then_some(())?;
        // It is shown, on the screen and on paper, and not drawn by the
        // program itself.
        if !matches!(entry(value, "F"), Some(Number(f)) if [4.0, 132.0].contains(f)) {
            return None;
        }
        if !is_widget {
            let is_bare = matches!(entry(value, "Border"), Some(List(all))
                if all.iter().all(|v| matches!(v, Number(0.0))));
            let leads = [entry(value, "A"), entry(value, "Dest")];
            let is_one = leads.iter().flatten().count() == 1;
            return (is_bare && is_one).then(|| self.entries(value, &[LINK], &[]))?;
        }
        if !self.has_look(value) {
            return None;
        }
        // What belongs to others says nothing of its own.
        if entry(value, "Parent").is_some() {
            self.entries(value, &[WIDGET], &[])
        } else {
            self.entries(value, &[WIDGET, FIELD], &[])
        }
    }

    /// The looks of a field for each of its states, if it has some.
    fn states(&self, field: &'p Value<'d>) -> Option<&'p BTreeMap<Vec<u8>, Value<'d>>> {
        let look = match entry(entry(field, "AP")?, "N")? {
            Part(id) => {
                let part = self.parts.get(id)?;
                part.stream.is_none().then_some(&part.value)?
            }
            look => look,
        };
        dictionary(look)
    }

    /// Whether one look of a field is the one that all programs show, and the
    /// one that goes with its value.
    fn has_look(&self, field: &'p Value<'d>) -> bool {
        let now = entry(field, "AS");
        let Some(states) = self.states(field) else {
            return now.is_none();
        };
        let Some(Name(now)) = now else {
            return false;
        };
        // The value may stand at the field that this one belongs to, which
        // says whether another one shows it.
        let (value, is_alone) = match entry(field, "Parent") {
            Some(Part(above)) => match self.parts.get(above) {
                Some(above) => (entry(&above.value, "V"), false),
                None => return false,
            },
            Some(_) => return false,
            None => (entry(field, "V"), true),
        };
        let wanted = match value {
            Some(Name(value)) if states.contains_key(value) => &value[..],
            Some(Name(value)) if is_alone && value != b"Off" => return false,
            Some(Name(_)) | None => b"Off",
            _ => return false,
        };
        states.contains_key(now) && now == wanted
    }

    /// What comes out of a stream, and how much that is.
    fn unpacked(&mut self, part: &Whole<'d>) -> Option<(Vec<u8>, usize)> {
        let stream = part.stream.as_ref()?;
        let size = usize::try_from(stream.size).ok()?;
        self.left = self.left.checked_sub(size)?;
        if size > MAX_HELD {
            return None;
        }
        let mut out = Vec::with_capacity(size);
        if entry(&part.value, "Filter").is_some() {
            let mut packed = flate2::read::ZlibDecoder::new(stream.data);
            packed.read_to_end(&mut out).ok()?;
        } else {
            out.extend_from_slice(stream.data);
        }
        Some((out, size))
    }

    /// Reads what draws on a page or in a part of it: only what Medu writes,
    /// with the right things in front, and only with what is there. A letter
    /// says first how wide it is.
    fn draws(
        &mut self,
        part: &Whole<'d>,
        resources: Option<&'p Value<'d>>,
        is_letter: bool,
    ) -> Option<()> {
        if is_word(&part.value, "Filter", "DCTDecode") {
            return None;
        }
        let stream = part.stream.as_ref()?;
        self.left_drawn = self
            .left_drawn
            .checked_sub(usize::try_from(stream.size).ok()?)?;
        let (data, _) = self.unpacked(part)?;
        let resources = match resources {
            Some(all) => self.at(all),
            None => None,
        };
        let find = |kind: &str, name: &[u8]| match resources.and_then(|r| entry(r, kind)) {
            Some(Dictionary(all)) => all.get(name),
            _ => None,
        };
        let (mut kept, mut marked, mut in_text) = (Vec::new(), 0_usize, false);
        // What the colours for areas and for lines are, and whether the letters
        // of the font are two bytes long.
        let mut now = (Ink::Numbers(1), Ink::Numbers(1), None);
        let mut before: Vec<Value<'_>> = Vec::new();
        let mut at = after_blanks(&data, 0);
        if is_letter {
            for _ in 0..2 {
                let (Number(_), end) = value(&data, at, 0)? else {
                    return None;
                };
                at = after_blanks(&data, end);
            }
            data[at..].starts_with(b"d0").then_some(())?;
            at = after_blanks(&data, at + 2);
        }
        while let Some(first) = data.get(at) {
            if !(first.is_ascii_alphabetic()) {
                let (one, end) = if *first == b'[' {
                    // What is written and the gaps in between, one by one.
                    let mut end = after_blanks(&data, at + 1);
                    let mut all = Vec::new();
                    while data.get(end)? != &b']' {
                        let (one, after) = value(&data, end, DEPTH)?;
                        match one {
                            Text(text) if is_written(text, now.2?) => {
                                if !all.iter().any(|v| matches!(v, Text(_))) {
                                    all.push(Text(b""));
                                }
                            }
                            Number(_) if all.len() < 128 => all.push(one),
                            Number(_) if all.iter().any(|v| matches!(v, Text(_))) => {}
                            _ => return None,
                        }
                        end = after_blanks(&data, after);
                    }
                    (List(all), end + 1)
                } else {
                    // Nothing else is long here.
                    value(&data[..data.len().min(at + 100_000)], at, 0)?
                };
                // No other part can be named here.
                if matches!(one, Part(_)) || before.len() > 6 {
                    return None;
                }
                before.push(one);
                at = after_blanks(&data, end);
                continue;
            }
            let long = |b: &&u8| b.is_ascii_alphabetic() || **b == b'*';
            let end = at + data[at..].iter().take_while(long).count();
            let word = &data[at..end];
            let place = DRAWS
                .binary_search_by(|(w, _)| w.as_bytes().cmp(word))
                .ok()?;
            let fits = |way: &&&str| {
                way.len() == before.len()
                    && way
                        .bytes()
                        .zip(&before)
                        .all(|(kind, one)| match (kind, one) {
                            (b'n', Number(_)) => true,
                            (b's', Text(text)) => now.2.is_some_and(|w| is_written(text, w)),
                            (b'l', List(all)) if word == b"d" => is_dash(all),
                            (b'l', List(_)) => true,
                            (b'd', Dictionary(all)) => {
                                all.keys().all(|k| SAID.contains(&&k[..]))
                                    && all.values().all(is_flat)
                            }
                            (b'/', Name(n)) => n != b"OC",
                            (b'C', Name(_)) => true,
                            (b'E', Name(n)) => find("ExtGState", n).is_some(),
                            (b'F', Name(n)) => find("Font", n).is_some(),
                            (b'P', Name(n)) => find("Pattern", n).is_some(),
                            (b'S', Name(n)) => find("Shading", n).is_some(),
                            (b'X', Name(n)) => find("XObject", n).is_some(),
                            _ => false,
                        })
            };
            DRAWS[place].1.iter().find(fits)?;
            let is_one_of = |most: f64| matches!(before[..], [Number(n)] if n.fract() == 0.0 && (0.0..=most).contains(&n));
            match word {
                b"q" if kept.len() < 1000 => kept.push(now),
                b"q" => return None,
                b"Q" => now = kept.pop()?,
                b"BMC" | b"BDC" => marked += 1,
                b"EMC" => marked = marked.checked_sub(1)?,
                b"BT" | b"ET" if in_text == (word == b"BT") => return None,
                b"BT" | b"ET" => in_text = !in_text,
                b"Tj" | b"TJ" | b"Tm" if !in_text => return None,
                b"Tf" => {
                    let [Name(name), _] = &before[..] else {
                        return None;
                    };
                    let font = self.at(find("Font", name)?)?;
                    now.2 = Some(!is_word(font, "Subtype", "Type3"));
                }
                b"Tr" if !is_one_of(7.0) => return None,
                b"J" | b"j" if !is_one_of(2.0) => return None,
                b"w" if !matches!(before[..], [Number(n)] if n >= 0.0) => return None,
                b"g" | b"rg" | b"k" => now.0 = Ink::Numbers(before.len()),
                b"G" | b"RG" | b"K" => now.1 = Ink::Numbers(before.len()),
                b"cs" | b"CS" => {
                    let [Name(name)] = &before[..] else {
                        return None;
                    };
                    let ink = match (&name[..], find("ColorSpace", name)) {
                        (b"Pattern", None) => Ink::Pattern,
                        (_, Some(space)) => Ink::Numbers(self.colors(space)?),
                        (_, None) => Ink::Numbers(self.colors(&before[0])?),
                    };
                    *(if word == b"cs" {
                        &mut now.0
                    } else {
                        &mut now.1
                    }) = ink;
                }
                b"scn" | b"SCN" => {
                    let wanted = match before[..] {
                        [Name(_)] => Ink::Pattern,
                        _ => Ink::Numbers(before.len()),
                    };
                    let ink = if word == b"scn" { now.0 } else { now.1 };
                    (ink == wanted).then_some(())?;
                }
                _ => {}
            }
            before.clear();
            at = after_blanks(&data, end);
        }
        (kept.is_empty() && marked == 0 && !in_text && before.is_empty()).then_some(())
    }

    /// Whether a picture has as many pixels as it says.
    fn picture(&mut self, part: &Whole<'d>) -> Option<()> {
        let about = &part.value;
        let whole = |name: &str| {
            let n = size(about, name)?;
            (n.fract() == 0.0 && (1.0..=100_000.0).contains(&n)).then_some(n as u64)
        };
        let (wide, high, bits) = (
            whole("Width")?,
            whole("Height")?,
            whole("BitsPerComponent")?,
        );
        let colors = self.colors(entry(about, "ColorSpace")?)? as u64;
        // What lets it shine through is a picture in grey of its own.
        if let Some(mask) = entry(about, "SMask") {
            let Part(mask) = mask else {
                return None;
            };
            let mask = &self.parts.get(mask)?.value;
            let is_one = is_word(mask, "Subtype", "Image")
                && is_word(mask, "ColorSpace", "DeviceGray")
                && entry(mask, "SMask").is_none();
            is_one.then_some(())?;
        }
        let stream = part.stream.as_ref()?;
        if is_word(about, "Filter", "DCTDecode") {
            // Unpacking a photo takes three bytes for each pixel.
            let pixels = usize::try_from(wide * high).ok()?;
            self.left = self.left.checked_sub(3 * pixels)?;
            if pixels > 100_000_000 {
                return None;
            }
            let found = super::pixels::whole_jpeg(stream.data)?;
            return (bits == 8 && found == (wide, high, colors)).then_some(());
        }
        let is_whole = matches!(bits, 1 | 2 | 4 | 8 | 16)
            && (wide * colors * bits).div_ceil(8) * high == stream.size;
        is_whole.then_some(())
    }

    /// What is never shown only may not run, load or hide something. How deep
    /// values lie within each other was limited when they were read.
    fn other(&mut self, value: &'p Value<'d>, is_stream: bool) -> Option<()> {
        match value {
            // Pages are looked at from the tree of pages.
            Part(id) if self.pages.contains(id) => {}
            Part(id) => self.open.push((*id, Role::Other)),
            List(all) => {
                for one in all {
                    self.other(one, false)?;
                }
            }
            Dictionary(all) => {
                let has = |name: &str| all.contains_key(name.as_bytes());
                let is_bad = NEVER.iter().any(|n| has(n))
                    || is_stream && (has("F") || has("FFilter") || has("FDecodeParms"))
                    // A name of a file, or an address.
                    || matches!(entry(value, "F"), Some(Text(_) | Dictionary(_)));
                if is_bad {
                    return None;
                }
                // The structure names the links and fields it holds.
                let is_held = is_word(value, "Type", "OBJR");
                for (name, one) in all {
                    if is_held && &name[..] == b"Obj" {
                        self.any(one, Role::Held)?;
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

/// What may be said about a part of a page where it is drawn.
const SAID: &[&[u8]] = &[
    b"ActualText",
    b"Alt",
    b"Attached",
    b"BBox",
    b"E",
    b"Lang",
    b"MCID",
    b"Subtype",
    b"Type",
];

/// Whether a value holds no others, or a list of such.
fn is_flat(value: &Value<'_>) -> bool {
    let is_plain = |v: &Value<'_>| matches!(v, Name(_) | Text(_) | Number(_));
    match value {
        List(all) => all.iter().all(is_plain),
        value => is_plain(value),
    }
}

/// Whether something is drawn, or leads to what is.
fn is_drawn(role: Role) -> bool {
    use Role::{Drawn, Font, Function, Mask, Pattern, Resources, Shading, State};
    matches!(
        role,
        Drawn | Font | Resources | State | Mask | Pattern | Shading | Function
    )
}

/// The letters of a text, however it is written. Names of files are the only
/// ones that Medu writes in UTF-8.
fn letters(text: &[u8], is_file: bool) -> Option<Vec<u16>> {
    let inner = text.get(1..text.len().checked_sub(1)?)?;
    let mut bytes = Vec::with_capacity(inner.len());
    if text.first()? == &b'<' {
        let digits: Vec<u8> = inner.iter().copied().filter(|b| *b != b' ').collect();
        for pair in digits.chunks(2) {
            // A last digit that stands alone has a zero after it.
            let pair = [pair[0], *pair.get(1).unwrap_or(&b'0')];
            let pair = std::str::from_utf8(&pair).ok()?;
            bytes.push(u8::from_str_radix(pair, 16).ok()?);
        }
    } else {
        let mut all = inner.iter();
        while let Some(b) = all.next() {
            bytes.push(match b {
                b'\\' => match all.next()? {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'f' => 12,
                    b @ (b'(' | b')' | b'\\') => *b,
                    // Medu writes no numbers of signs here.
                    _ => return None,
                },
                b => *b,
            });
        }
    }
    Some(match bytes.strip_prefix(&[0xfe, 0xff]) {
        Some(rest) => {
            let pairs = rest.chunks(2).map(|p| match p {
                [a, b] => Some(u16::from_be_bytes([*a, *b])),
                _ => None,
            });
            pairs.collect::<Option<_>>()?
        }
        None if bytes.iter().all(u8::is_ascii) => bytes.into_iter().map(u16::from).collect(),
        None if is_file => std::str::from_utf8(&bytes).ok()?.encode_utf16().collect(),
        None => return None,
    })
}

/// Pairs of numbers of which the second is the larger one.
fn are_pairs(value: &Value<'_>) -> bool {
    let List(all) = value else {
        return false;
    };
    let is_pair = |p: &[Value<'_>]| matches!(p, [Number(a), Number(b)] if a < b);
    !all.is_empty() && all.chunks(2).all(is_pair)
}

/// The widths of letters: the first letter and a list, or the first, the last
/// and one width for all. No letter is there twice.
fn are_widths(value: &Value<'_>) -> Option<bool> {
    let List(all) = value else {
        return None;
    };
    let mut next = 0.0;
    let mut at = 0;
    let is_letter = |n: &f64| n.fract() == 0.0 && (0.0..65_536.0).contains(n);
    let is_width = |v: &Value<'_>| matches!(v, Number(n) if (0.0..=100_000.0).contains(n));
    while let Some(Number(first)) = all
        .get(at)
        .filter(|v| matches!(v, Number(n) if is_letter(n)))
    {
        if *first < next {
            return None;
        }
        match (all.get(at + 1)?, all.get(at + 2)) {
            (List(widths), _) if widths.iter().all(is_width) => {
                next = first + widths.len() as f64;
                at += 2;
            }
            (Number(last), Some(width)) if is_letter(last) && last >= first && is_width(width) => {
                next = last + 1.0;
                at += 3;
            }
            _ => return None,
        }
    }
    Some(at == all.len() && next <= 65_536.0)
}

/// What a colour is made of: so many numbers, or a pattern.
#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Numbers(usize),
    Pattern,
}

/// Whether a text holds whole letters, which are two bytes long or one.
fn is_written(text: &[u8], is_wide: bool) -> bool {
    let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or(&[]);
    let count = if text.first() == Some(&b'<') {
        let digits = inner.iter().filter(|b| **b != b' ').count();
        digits.is_multiple_of(2).then_some(digits / 2)
    } else {
        let mut all = inner.iter().copied().peekable();
        let mut count = 0;
        while let Some(b) = all.next() {
            count += 1;
            if b != b'\\' {
                continue;
            }
            match all.next() {
                Some(b'n' | b'r' | b't' | b'b' | b'f' | b'(' | b')' | b'\\') => {}
                // The number of a sign has three digits.
                Some(b'0'..=b'3') => {
                    for _ in 0..2 {
                        if !matches!(all.next(), Some(b'0'..=b'7')) {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
        Some(count)
    };
    count.is_some_and(|n| !is_wide || n.is_multiple_of(2))
}

/// Whether a line has dashes that can be drawn, or none.
fn is_dash(all: &[Value<'_>]) -> bool {
    let numbers = || {
        all.iter()
            .map(|v| if let Number(n) = v { *n } else { -1.0 })
    };
    all.is_empty() || numbers().all(|n| n >= 0.0) && numbers().sum::<f64>() > 0.0
}

/// Whether numbers turn something around without moving or squeezing it.
fn is_turn(value: &Value<'_>) -> bool {
    let List(all) = value else {
        return false;
    };
    let [
        Number(a),
        Number(b),
        Number(c),
        Number(d),
        Number(x),
        Number(y),
    ] = all[..]
    else {
        return false;
    };
    let area = a * d - b * c;
    let reach: f64 = [a, b, c, d].iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    x == 0.0 && y == 0.0 && (1e-3..=1e3).contains(&reach) && area > 1e-3 * reach * reach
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
