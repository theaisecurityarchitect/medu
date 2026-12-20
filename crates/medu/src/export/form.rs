//! Makes the fields of a form out of links that were put in their places, and
//! what they look like out of pages added at the end.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Arc;

use super::revise::{Revision, get, name, named, set, text};
use crate::field::{Family, Field, FieldKind, Placed};
use crate::geom::{Color, HAlign};

/// What the address of a link begins with that holds the place of a field.
pub const PLACE: &str = "medu-field:";

/// A colour as numbers; nothing for one that cannot be seen.
fn color(c: Color) -> String {
    let [r, g, b, a] = c.to_rgba();
    if a <= 0.0 {
        return String::new();
    }
    if r == g && g == b {
        return format!("{r:.3}");
    }
    format!("{r:.3} {g:.3} {b:.3}")
}

/// The name of the state that a button has when it is chosen.
fn state(field: &Field) -> String {
    match field.kind {
        FieldKind::Radio => name(field.value.as_deref().unwrap_or("").trim()),
        _ => match field.value.as_deref().map(str::trim) {
            Some(v) if !v.is_empty() => name(v),
            _ => "/Yes".to_owned(),
        },
    }
}

/// What belongs to a field however often it is shown.
fn about(field: &Field, shown: &Placed, chosen: Option<String>) -> String {
    let mut out = format!("/T{}", text(field.name.trim()));
    let words = field.description.as_deref().unwrap_or(&field.name);
    let _ = write!(out, "/TU{}", text(words.trim()));
    let mut flags = u32::from(field.read_only) | u32::from(field.required) << 1;
    let value = field.value.as_deref().unwrap_or("");
    match field.kind {
        FieldKind::Text => {
            flags |= u32::from(field.lines > 1) << 12
                | u32::from(field.password) << 13
                | u32::from(field.comb) << 24;
            out.push_str("/FT/Tx");
            if let Some(n) = field.max_length {
                let _ = write!(out, "/MaxLen {n}");
            }
        }
        FieldKind::Checkbox | FieldKind::Radio => {
            out.push_str("/FT/Btn");
            if field.kind == FieldKind::Radio {
                // No button can be chosen away, and those that stand for the
                // same are chosen together.
                flags |= 1 << 14 | 1 << 15 | 1 << 25;
            }
            let chosen = chosen.unwrap_or_else(|| "/Off".into());
            let _ = write!(out, "/V{chosen}/DV{chosen}");
        }
        FieldKind::Choice | FieldKind::List => {
            if field.kind == FieldKind::Choice {
                flags |= 1 << 17 | u32::from(field.editable) << 18;
            }
            out.push_str("/FT/Ch/Opt[");
            // Some programs read the list by its first entry, so all are
            // written in the same way.
            let is_plain = field.options.iter().all(|o| o.value == o.text);
            for option in &field.options {
                if is_plain {
                    out.push_str(&text(&option.text));
                } else {
                    let _ = write!(out, "[{}{}]", text(&option.value), text(&option.text));
                }
            }
            out.push(']');
            if let Some(i) = field.options.iter().position(|o| o.value == value) {
                let _ = write!(out, "/I[{i}]");
            }
        }
        FieldKind::Signature => out.push_str("/FT/Sig"),
    }
    let holds = matches!(
        field.kind,
        FieldKind::Text | FieldKind::Choice | FieldKind::List
    );
    if holds {
        if !value.is_empty() {
            let value = text(value);
            let _ = write!(out, "/V{value}/DV{value}");
        }
        let font = match shown.family {
            Family::Sans => "Helv",
            Family::Serif => "TiRo",
            Family::Mono => "Cour",
        };
        let ink = color(shown.color);
        let ink = match ink.split(' ').count() {
            _ if ink.is_empty() => "0 g".to_owned(),
            1 => format!("{ink} g"),
            _ => format!("{ink} rg"),
        };
        let _ = write!(out, "/DA(/{font} {:.2} Tf {ink})", shown.size_of_text);
        let align = match shown.align {
            HAlign::Center => 1,
            HAlign::Right | HAlign::End => 2,
            _ => 0,
        };
        let _ = write!(out, "/Q {align}");
    }
    if flags != 0 {
        let _ = write!(out, "/Ff {flags}");
    }
    out
}

/// The place of a field on a page.
struct Spot {
    /// The part that was the link.
    id: u32,
    page: u32,
    about: String,
    shown: Arc<Placed>,
}

/// Turns the links into fields. `fields` are those of the document in the
/// order of their numbers; each has as many pages at the end as it has looks.
pub fn make(pdf: &[u8], fields: &[Arc<Placed>]) -> Option<Vec<u8>> {
    let mut file = Revision::read(pdf)?;
    let catalog = file.catalog()?;
    let tree = file.leads_to(catalog, "Pages")?;
    let kids: Vec<u32> = {
        let list = get(file.part(tree)?, "Kids")?;
        let inner = std::str::from_utf8(list.get(1..list.len() - 1)?).ok()?;
        inner
            .split('R')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(|k| named(format!("{k} R").as_bytes()))
            .collect::<Option<_>>()?
    };
    let looks: usize = fields.iter().map(|f| f.looks.len()).sum();
    let (pages, extra) = kids.split_at_checked(kids.len().checked_sub(looks)?)?;

    // What was a page becomes a picture of a field.
    let mut drawn = Vec::with_capacity(looks);
    let shown = fields.iter().flat_map(|f| f.looks.iter().map(move |_| f));
    for (page, shown) in extra.iter().zip(shown) {
        let size = shown.size;
        let about = file.part(*page)?.to_vec();
        let content = named(get(&about, "Contents")?)?;
        let mut part = set(file.part(content)?, "Type", Some(b"/XObject"));
        part = set(&part, "Subtype", Some(b"/Form"));
        let area = format!("[0 0 {:.3} {:.3}]", size.w, size.h);
        part = set(&part, "BBox", Some(area.as_bytes()));
        // It is put into the space it takes on the page, which is larger if it
        // is turned.
        if let Some([a, b, c, d]) = shown.turn {
            let turn = format!("[{a:.5} {:.5} {:.5} {d:.5} 0 0]", -b, -c);
            part = set(&part, "Matrix", Some(turn.as_bytes()));
        }
        for key in ["Resources", "Group"] {
            if let Some(value) = get(&about, key) {
                part = set(&part, key, Some(value));
            }
        }
        file.replace(content, part);
        file.remove(*page);
        drawn.push(content);
    }
    let left: Vec<String> = pages.iter().map(|p| format!("{p} 0 R")).collect();
    file.set(tree, "Kids", &format!("[{}]", left.join(" ")))?;
    file.set(tree, "Count", &left.len().to_string())?;

    // The numbers of the pages that were taken out.
    if let Some(labels) = file.leads_to(catalog, "PageLabels") {
        let list = get(file.part(labels)?, "Nums")?;
        let inner = std::str::from_utf8(list.get(1..list.len() - 1)?).ok()?;
        let mut left_over = String::new();
        // Each has a number and the name of a part.
        let words: Vec<&str> = inner.split_ascii_whitespace().collect();
        let mut gone = Vec::new();
        let (each, []) = words.as_chunks::<4>() else {
            return None;
        };
        for one in each {
            if one[0].parse::<usize>().ok()? < left.len() {
                let _ = write!(left_over, "{} ", one.join(" "));
            } else {
                gone.push(named(one[1..].join(" ").as_bytes())?);
            }
        }
        file.set(labels, "Nums", &format!("[{}]", left_over.trim_end()))?;
        for id in gone {
            file.remove(id);
        }
    }

    // On which page each place is.
    let mut on_page = BTreeMap::new();
    for page in pages {
        let Some(list) = get(file.part(*page)?, "Annots") else {
            continue;
        };
        let list = match named(list) {
            Some(id) => file.part(id)?,
            None => list,
        };
        let inner = std::str::from_utf8(list.get(1..list.len() - 1)?).ok()?;
        for k in inner.split('R').map(str::trim).filter(|k| !k.is_empty()) {
            on_page.insert(named(format!("{k} R").as_bytes())?, *page);
        }
    }
    let mut first_look = Vec::with_capacity(fields.len());
    let mut sum = 0;
    for field in fields {
        first_look.push(sum);
        sum += field.looks.len();
    }
    let mut names: Vec<(&str, Vec<Spot>)> = Vec::new();
    let mut known = BTreeMap::new();
    for (id, page) in &on_page {
        let part = file.part(*id)?;
        let Some(number) = get(part, "A")
            .and_then(|action| get(action, "URI"))
            .and_then(|uri| std::str::from_utf8(uri).ok())
            .and_then(|uri| {
                uri.strip_prefix('(')?
                    .strip_prefix(PLACE)?
                    .strip_suffix(')')
            })
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        let shown = fields.get(number)?;
        let field = &*shown.field;
        let rect = std::str::from_utf8(get(part, "Rect")?).ok()?;
        let mut own = format!("/Type/Annot/Subtype/Widget/F 4/Rect{rect}/P {page} 0 R");
        if let Some(n) = get(part, "StructParent") {
            let _ = write!(own, "/StructParent {}", std::str::from_utf8(n).ok()?);
        }
        let look = |i: usize| drawn.get(first_look[number] + i).copied();
        if field.is_button() {
            let on = state(field);
            let _ = write!(
                own,
                "/AP<</N<</Off {} 0 R{on} {} 0 R>>>>/AS{}",
                look(0)?,
                look(1)?,
                if shown.now == 1 { &on } else { "/Off" },
            );
        } else {
            let _ = write!(own, "/AP<</N {} 0 R>>", look(0)?);
        }
        let mut colors = String::new();
        if let Some(ground) = shown.ground.map(color).filter(|c| !c.is_empty()) {
            let _ = write!(colors, "/BG[{ground}]");
        }
        if let Some((line, thick)) = shown.border {
            let _ = write!(colors, "/BC[{}]", color(line));
            let _ = write!(own, "/BS<</W {thick:.2}/S/S>>");
        }
        if field.is_button() {
            // The signs of the font for buttons: a tick and a dot.
            colors.push_str(if field.kind == FieldKind::Radio {
                "/CA(l)"
            } else {
                "/CA(4)"
            });
        }
        if let Some([a, b, ..]) = shown.turn {
            // Programs turn what is typed later by quarters only.
            let quarters = (-b).atan2(a) / std::f64::consts::FRAC_PI_2;
            let turn = (quarters.round() as i64).rem_euclid(4) * 90;
            if turn != 0 {
                let _ = write!(colors, "/R {turn}");
            }
        }
        if !colors.is_empty() {
            let _ = write!(own, "/MK<<{colors}>>");
        }
        let spot = Spot {
            id: *id,
            page: *page,
            about: own,
            shown: shown.clone(),
        };
        let at = *known.entry(field.name.trim()).or_insert_with(|| {
            names.push((field.name.trim(), Vec::new()));
            names.len() - 1
        });
        names[at].1.push(spot);
    }
    // In the order of the pages and then as they were put on them.
    let mut roots = Vec::with_capacity(names.len());
    for (_, spots) in &mut names {
        spots.sort_by_key(|s| (pages.iter().position(|p| *p == s.page), s.id));
    }
    for (_, spots) in &names {
        let first = spots.first()?;
        let field = &*first.shown.field;
        let chosen = spots
            .iter()
            .find(|s| s.shown.now == 1)
            .map(|s| state(&s.shown.field));
        let own = about(field, &first.shown, chosen);
        if let ([spot], false) = (&spots[..], field.kind == FieldKind::Radio) {
            file.replace(spot.id, format!("<<{}{own}>>", spot.about).into_bytes());
            roots.push(spot.id);
            continue;
        }
        let kids: Vec<String> = spots.iter().map(|s| format!("{} 0 R", s.id)).collect();
        let parent = file.add(format!("<<{own}/Kids[{}]>>", kids.join(" ")).into_bytes());
        for spot in spots {
            let part = format!("<<{}/Parent {parent} 0 R>>", spot.about);
            file.replace(spot.id, part.into_bytes());
        }
        roots.push(parent);
    }
    let fonts: Vec<String> = [
        ("Helv", "Helvetica"),
        ("TiRo", "Times-Roman"),
        ("Cour", "Courier"),
        ("ZaDb", "ZapfDingbats"),
    ]
    .iter()
    .map(|(short, font)| {
        let signs = if *short == "ZaDb" {
            ""
        } else {
            "/Encoding/WinAnsiEncoding"
        };
        let part = format!("<</Type/Font/Subtype/Type1/BaseFont/{font}{signs}>>");
        format!("/{short} {} 0 R", file.add(part.into_bytes()))
    })
    .collect();
    let list: Vec<String> = roots.iter().map(|id| format!("{id} 0 R")).collect();
    let form = file.add(
        format!(
            "<</Fields[{}]/DR<</Font<<{}>>>>/DA(/Helv 0 Tf 0 g)>>",
            list.join(" "),
            fonts.join("")
        )
        .into_bytes(),
    );
    file.set(catalog, "AcroForm", &format!("{form} 0 R"))?;
    // The number of pages in the metadata.
    if let Some(id) = file.leads_to(catalog, "Metadata") {
        let part = file.part(id)?.to_vec();
        let text = String::from_utf8(part).ok()?;
        let (was, now) = (kids.len(), pages.len());
        let tag = |n: usize| format!("<xmpTPg:NPages>{n}</xmpTPg:NPages>");
        if text.contains(&tag(was)) {
            let length: usize = std::str::from_utf8(get(text.as_bytes(), "Length")?)
                .ok()?
                .parse()
                .ok()?;
            let shorter = tag(was).len() - tag(now).len();
            let text = text.replace(&tag(was), &tag(now));
            let length = (length - shorter).to_string();
            file.replace(id, set(text.as_bytes(), "Length", Some(length.as_bytes())));
        }
    }
    Some(file.write())
}
