//! What a signature looks like on its page: a small document of Medu that is
//! put into the field when it is signed.

use std::collections::BTreeMap;
use std::fmt::Write;

use serde_json::{Map, Value, json};

use super::{FOREIGN, Signer, Signing, date, fields, read};
use crate::Input;
use crate::export::revise::{Revision, after_string, after_value, get, named, set, text};

/// The most parts a look may have.
const MAX_PARTS: usize = 10_000;

/// The numbers of a list such as `[0 0 20 10]`.
fn numbers(list: &[u8]) -> Option<Vec<f64>> {
    let inner = list.strip_prefix(b"[")?.strip_suffix(b"]")?;
    std::str::from_utf8(inner)
        .ok()?
        .split_ascii_whitespace()
        .map(|n| n.parse().ok())
        .collect()
}

/// The look a field has so far, and its size.
fn look_of(file: &Revision<'_>, field: u32) -> Option<(u32, f64, f64)> {
    let look = named(get(get(file.part(field)?, "AP")?, "N")?)?;
    match numbers(get(file.part(look)?, "BBox")?)?[..] {
        [x0, y0, w, h] if x0 == 0.0 && y0 == 0.0 => Some((look, w, h)),
        _ => None,
    }
}

/// Draws a document that will be the look of a signature, for
/// [`Signing::look`]. Its page gets the size of the field, without margins
/// unless it has some of its own, and its placeholders can name `signer`,
/// `date`, `reason`, `location` and `contact`. Gives back the look and the
/// warnings.
pub fn draw_look(
    pdf: &[u8],
    signer: &Signer,
    about: &Signing,
    input: &Input,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let file = read(pdf)?;
    let root = file.catalog().ok_or(FOREIGN)?;
    let form = file.leads_to(root, "AcroForm");
    let form = form.and_then(|f| file.part(f)).unwrap_or(b"<<>>");
    let there = fields(&file, form).ok_or(FOREIGN)?;
    let wanted = about.field.as_ref().map(|name| text(name.trim()));
    let field = there.iter().find(|(_, name, is_free)| match &wanted {
        Some(wanted) => name == wanted.as_bytes(),
        None => *is_free,
    });
    let size = field.and_then(|(id, ..)| look_of(&file, *id));
    let Some((_, w, h)) = size.filter(|(_, w, h)| *w >= 1.0 && *h >= 1.0) else {
        return Err("the file has no signature field on a page that could show a look".into());
    };
    let mut doc: Value =
        serde_json::from_str(input.json).map_err(|e| format!("the look is not valid JSON: {e}"))?;
    let map = doc
        .as_object_mut()
        .ok_or("the look has to be a document of its own")?;
    let part = |map: &mut Map<String, Value>, name: &str| -> Map<String, Value> {
        match map.remove(name) {
            Some(Value::Object(part)) => part,
            _ => Map::new(),
        }
    };
    let mut page = part(map, "page");
    page.insert("width".into(), json!(w));
    page.insert("height".into(), json!(h));
    page.entry("margin").or_insert(json!(0));
    map.insert("page".into(), Value::Object(page));
    // It has to fit the standard of the file it goes into.
    let mut setup = part(map, "pdf");
    setup.insert("tagged".into(), json!(false));
    // A drawing has no fields to fill in.
    setup.insert("flat_fields".into(), json!(true));
    setup.remove("encryption");
    let about_file = file
        .leads_to(root, "Metadata")
        .and_then(|id| file.part(id))
        .unwrap_or_default();
    let tag = b"<pdfaid:part>";
    let archive = about_file
        .windows(tag.len())
        .position(|w| w == tag)
        .and_then(|at| about_file.get(at + tag.len()));
    let standard = match archive {
        Some(b'4') => Some("a-4".to_owned()),
        Some(n @ b'1'..=b'3') => Some(format!("a-{}b", char::from(*n))),
        _ => None,
    };
    setup.remove("version");
    setup.remove("standard");
    match standard {
        Some(standard) => setup.insert("standard".into(), json!(standard)),
        None => {
            let version = pdf.get(5..8).and_then(|v| std::str::from_utf8(v).ok());
            setup.insert("version".into(), json!(version.unwrap_or("1.7")))
        }
    };
    map.insert("pdf".into(), Value::Object(setup));
    let mut info = part(map, "info");
    // Archives want a title and a date.
    info.entry("title").or_insert(json!("Signature"));
    let (_, minutes) = date(&about.date)?;
    let day = super::verify::written(minutes);
    info.entry("date").or_insert(json!(day.get(..10)));
    map.insert("info".into(), Value::Object(info));
    let mut data = match input.data {
        Some(Value::Object(given)) => given.clone(),
        _ => Map::new(),
    };
    for (key, value) in [
        ("signer", signer.name()),
        ("date", Some(about.date.as_str())),
        ("reason", about.reason.as_deref()),
        ("location", about.location.as_deref()),
        ("contact", about.contact.as_deref()),
    ] {
        data.insert(key.into(), json!(value.unwrap_or_default()));
    }
    let json = doc.to_string();
    let data = Value::Object(data);
    let done = crate::render(&Input {
        json: &json,
        data: Some(&data),
        ..*input
    })
    .map_err(|e| format!("the look of the signature: {e}"))?;
    let mut warnings = done.warnings;
    let link = b"/Subtype/Link";
    if done.pdf.windows(link.len()).any(|w| w == link) {
        warnings.push("the links in the look of the signature lead nowhere".into());
    }
    Ok((done.pdf, warnings))
}

/// How many times a part is named by others.
fn uses(file: &Revision<'_>, wanted: u32) -> usize {
    let mut count = 0;
    for part in file.ids().filter_map(|id| file.part(id)) {
        let _ = renamed(part, &mut |id| {
            count += usize::from(id == wanted);
            Some(id)
        });
    }
    count
}

/// The dictionary or list of a part with the names of other parts changed.
fn renamed(part: &[u8], name: &mut impl FnMut(u32) -> Option<u32>) -> Option<Vec<u8>> {
    let end = after_value(part, 0)?;
    let mut out = Vec::with_capacity(part.len() + 64);
    let mut at = 0;
    while at < end {
        let rest = &part[at..end];
        match rest[0] {
            b'(' => {
                let to = after_string(part, at)?;
                out.extend_from_slice(&part[at..to]);
                at = to;
            }
            b'<' if rest.get(1) == Some(&b'<') => {
                out.extend_from_slice(b"<<");
                at += 2;
            }
            b'<' => {
                let to = at + rest.iter().position(|b| *b == b'>')? + 1;
                out.extend_from_slice(&part[at..to]);
                at = to;
            }
            b if b.is_ascii_digit() => {
                let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                let is_whole = at == 0
                    || !(part[at - 1].is_ascii_alphanumeric()
                        || matches!(part[at - 1], b'.' | b'-' | b'#' | b'+' | b'_'));
                if is_whole && rest[digits..].starts_with(b" 0 R") {
                    let id = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
                    write!(out_text(&mut out), "{}", name(id)?).ok()?;
                } else {
                    out.extend_from_slice(&rest[..digits]);
                }
                at += digits;
            }
            b => {
                out.push(b);
                at += 1;
            }
        }
    }
    out.extend_from_slice(&part[end..]);
    Some(out)
}

/// Lets numbers be written into bytes.
struct Text<'o>(&'o mut Vec<u8>);

impl Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

fn out_text(out: &mut Vec<u8>) -> Text<'_> {
    Text(out)
}

/// Puts a look into a field, over what the document shows there.
pub(super) fn put(file: &mut Revision<'_>, field: u32, look: &[u8]) -> Result<(), String> {
    let Some((old, w, h)) = look_of(file, field).filter(|(_, w, h)| *w > 0.0 && *h > 0.0) else {
        return Err("the signature has no place on a page where it could show a look".into());
    };
    let from = Revision::read_strictly(look).ok_or("the look was not made by Medu")?;
    let failed = || "the look cannot be put into the file".to_owned();
    let root = from.catalog().ok_or_else(failed)?;
    let tree = from.leads_to(root, "Pages").ok_or_else(failed)?;
    let kids = from
        .part(tree)
        .and_then(|t| get(t, "Kids"))
        .map(super::list)
        .unwrap_or_default();
    let [page] = kids[..] else {
        return Err(
            "the look of a signature has to fit on one page of the size of its field".into(),
        );
    };
    // The page with all it uses becomes a drawing in the file.
    let about = from.part(page).ok_or_else(failed)?;
    let content = get(about, "Contents").and_then(named).ok_or_else(failed)?;
    let size = get(about, "MediaBox")
        .and_then(numbers)
        .ok_or_else(failed)?;
    let mut drawing = from.part(content).ok_or_else(failed)?.to_vec();
    for (key, value) in [("Type", &b"/XObject"[..]), ("Subtype", b"/Form")] {
        drawing = set(&drawing, key, Some(value));
    }
    drawing = set(&drawing, "BBox", get(about, "MediaBox"));
    for key in ["Resources", "Group"] {
        if let Some(value) = get(about, key) {
            drawing = set(&drawing, key, Some(value));
        }
    }
    let mut ids = BTreeMap::new();
    let mut open = Vec::new();
    let mut name = |file: &mut Revision<'_>, open: &mut Vec<u32>, id: u32| {
        *ids.entry(id).or_insert_with(|| {
            open.push(id);
            // It is known when it was copied.
            file.add(Vec::new())
        })
    };
    let drawing =
        renamed(&drawing, &mut |id| Some(name(file, &mut open, id))).ok_or_else(failed)?;
    let new = file.add(drawing);
    let mut count = 0;
    while let Some(id) = open.pop() {
        count += 1;
        let part = from
            .part(id)
            .filter(|_| count <= MAX_PARTS)
            .ok_or_else(failed)?;
        let part = renamed(part, &mut |id| Some(name(file, &mut open, id))).ok_or_else(failed)?;
        let to = name(file, &mut open, id);
        file.replace(to, part);
    }
    // What was there is turned as a whole, with what is put over it.
    let before = file.part(old).ok_or_else(failed)?.to_vec();
    let turn = get(&before, "Matrix").map(<[u8]>::to_vec);
    let is_empty = get(&before, "Length") == Some(b"0");
    let (sx, sy) = match size[..] {
        [_, _, pw, ph] if pw > 0.0 && ph > 0.0 => (w / pw, h / ph),
        _ => return Err(failed()),
    };
    let mut steps = String::new();
    if !is_empty {
        steps.push_str("q /x0 Do Q ");
    }
    let _ = write!(steps, "q {sx:.5} 0 0 {sy:.5} 0 0 cm /x1 Do Q");
    let under = if is_empty {
        String::new()
    } else {
        let flat = file.add(set(&before, "Matrix", None));
        format!("/x0 {flat} 0 R ")
    };
    let whole = format!(
        "<</Type/XObject/Subtype/Form/BBox[0 0 {w} {h}]/Resources<</XObject<<{under}/x1 {new} 0 R>>>>/Length {}>>\nstream\n{steps}\nendstream",
        steps.len()
    );
    let mut whole = whole.into_bytes();
    if let Some(turn) = turn {
        whole = set(&whole, "Matrix", Some(&turn));
    }
    if uses(file, old) == 1 {
        // The field goes on naming the same part, so that none is left over.
        file.replace(old, whole);
        return Ok(());
    }
    // Others look the same and have to stay as they are.
    let own = file.add(whole);
    let about = file.part(field).ok_or_else(failed)?;
    let looks = get(about, "AP").ok_or_else(failed)?;
    let looks = set(looks, "N", Some(format!("{own} 0 R").as_bytes()));
    let about = set(about, "AP", Some(&looks));
    file.replace(field, about);
    Ok(())
}

#[cfg(all(test, feature = "bundled-fonts"))]
mod tests {
    use super::*;
    use crate::{FontBook, Limits};

    fn render(content: Value) -> Vec<u8> {
        let doc = json!({ "medu": 1, "size": 5, "info": { "date": "2026-01-31" },
            "page": { "width": 200, "height": 200, "margin": 0 }, "content": content });
        crate::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
            .unwrap()
            .pdf
    }

    /// Other files let several fields show the same part. Only the one that is
    /// signed may change.
    #[test]
    fn others_with_the_same_look_stay_as_they_are() {
        let field = |name: &str| json!({ "type": "field", "name": name, "kind": "signature" });
        let pdf = render(json!([field("buyer"), field("seller")]));
        let look = render(json!(["x"]));
        for shared in [true, false] {
            let mut file = Revision::read(&pdf).unwrap();
            let form = file
                .leads_to(file.catalog().unwrap(), "AcroForm")
                .and_then(|f| file.part(f))
                .unwrap();
            let ids: Vec<u32> = fields(&file, form).unwrap().iter().map(|f| f.0).collect();
            let [one, two] = ids[..] else {
                panic!("{ids:?}")
            };
            let of = |file: &Revision<'_>, id| look_of(file, id).unwrap().0;
            let other = of(&file, two);
            let names = format!("<</N {other} 0 R>>");
            if shared {
                file.set(one, "AP", &names).unwrap();
            }
            let before = file.part(other).unwrap().to_vec();
            let own = of(&file, one);
            put(&mut file, one, &look).unwrap();
            assert_eq!(file.part(other).unwrap(), before);
            assert_eq!(of(&file, two), other);
            assert_eq!(of(&file, one) == own, !shared);
            let new = file.part(of(&file, one)).unwrap();
            assert!(new.windows(3).any(|w| w == b"/x1"));
            assert_eq!(uses(&file, of(&file, one)), 1);
        }
    }
}
