//! The format in small pieces, for those who cannot read all of it at once: a
//! schema and an example for each element and for some other parts.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

/// Parts that are no elements, with the definition each stands for.
const PARTS: [(&str, &str); 8] = [
    ("document", "Document"),
    ("text", "StyleProps"),
    ("paint", "Paint"),
    ("page", "PageSetup"),
    ("data", ""),
    ("pdf", "PdfSetup"),
    ("invoice", "Invoice"),
    ("work", "Work"),
];

/// What has a schema and an example of its own: some parts of a document, then
/// all elements.
pub fn topics() -> Vec<&'static str> {
    examples().map(|(name, _)| name).collect()
}

/// The same names, each with a line that says what it is: an overview to
/// choose from, made without building a schema.
pub fn parts() -> Vec<(&'static str, &'static str)> {
    let named = topics().into_iter();
    named.map(|name| (name, about(name))).collect()
}

fn about(name: &str) -> &'static str {
    if let Some(about) = crate::model::about(name) {
        return about;
    }
    match name {
        "document" => "The whole document: version, information, page setup, styles and content.",
        "text" => "The properties of text, such as font, size, colour and alignment.",
        "paint" => "What something is painted with: a colour, a gradient, a pattern or a tile.",
        "page" => "The page setup: paper, margins, columns, header, footer and watermark.",
        "data" => "Data filled into a document: placeholders, repetition, conditions, components.",
        "pdf" => "How the PDF is written: standard, attachments, password, electronic invoice.",
        "invoice" => "An electronic invoice (ZUGFeRD, Factur-X): Medu makes its XML and embeds it.",
        "work" => "An entry of the literature.",
        "span" => "A piece of text with properties of its own.",
        "strong" => "Text that stands out, in bold.",
        "emph" => "Emphasised text, in italics.",
        "underline" => "Text with a line below it.",
        "strike" => "Text that is struck through.",
        "overline" => "Text with a line above it.",
        "highlight" => "Text on a coloured ground, as with a marker.",
        "sub" => "Text set lower and smaller.",
        "super" => "Text set higher and smaller.",
        "smallcaps" => "Text in small capitals.",
        "upper" => "Text in capital letters.",
        "lower" => "Text in small letters.",
        "divider" => "A line across the page between two parts.",
        _ => "",
    }
}

/// Words that people look for, and the topics where what they mean is shown.
const ALSO: &[(&str, &[&str])] = &[
    ("formula", &["math", "equation"]),
    ("latex", &["math", "equation"]),
    ("tex", &["math", "equation"]),
    ("each", &["data"]),
    ("if", &["data"]),
    ("use", &["data"]),
    ("loop", &["data"]),
    ("for", &["data"]),
    ("condition", &["data"]),
    ("placeholder", &["data"]),
    ("template", &["data"]),
    ("component", &["data", "document"]),
    ("numbering", &["heading", "enum", "counter", "page"]),
    ("number", &["heading", "counter", "page_number"]),
    ("style", &["document", "text"]),
    ("font", &["text"]),
    ("color", &["text", "paint"]),
    ("colour", &["text", "paint"]),
    ("header", &["page"]),
    ("footer", &["page"]),
    ("margin", &["page"]),
    ("paper", &["page"]),
    ("watermark", &["page"]),
    ("toc", &["outline"]),
    ("contents", &["outline"]),
    ("picture", &["image"]),
    ("img", &["image"]),
    ("photo", &["image"]),
    ("graph", &["chart", "diagram"]),
    ("plot", &["chart"]),
    ("mermaid", &["diagram"]),
    ("flowchart", &["diagram"]),
    ("qr", &["barcode"]),
    ("bullet", &["list"]),
    ("numbered", &["enum"]),
    ("url", &["link"]),
    ("hyperlink", &["link"]),
    ("caption", &["figure"]),
    ("citation", &["cite", "bibliography"]),
    ("reference", &["ref", "cite"]),
    ("literature", &["bibliography", "work"]),
    ("source", &["work", "bibliography"]),
    ("form", &["field"]),
    ("input", &["field"]),
    ("checkbox", &["field"]),
    ("signature", &["field", "pdf"]),
    ("sign", &["field", "pdf"]),
    ("password", &["pdf"]),
    ("encryption", &["pdf"]),
    ("attachment", &["pdf"]),
    ("metadata", &["document"]),
    ("info", &["document"]),
    ("zugferd", &["invoice"]),
    ("facturx", &["invoice"]),
    ("factur", &["invoice"]),
    ("xrechnung", &["invoice"]),
    ("einvoice", &["invoice"]),
    ("bold", &["strong"]),
    ("italic", &["emph"]),
    ("cell", &["table"]),
    ("row", &["table"]),
    ("column", &["columns", "table"]),
    ("break", &["pagebreak", "linebreak"]),
    ("schema", &["document"]),
    ("variable", &["data"]),
    ("emoji", &["text"]),
    ("lineheight", &["text"]),
    ("leading", &["text"]),
    ("spacing", &["text"]),
    ("tableofcontents", &["outline"]),
    ("pagenumber", &["page_number", "page"]),
    ("fontsize", &["text"]),
];

/// The topics that a name which is none probably means, best first: a known
/// word for something Medu calls otherwise, a part of a name such as
/// `heading` in `heading-numbering`, or a name that is almost the same.
pub fn topics_like(name: &str) -> Vec<&'static str> {
    let all = topics();
    let mut out: Vec<&'static str> = Vec::new();
    let mut add = |found: &[&'static str]| {
        for t in found {
            if all.contains(t) && !out.contains(t) {
                out.push(t);
            }
        }
    };
    let lower: String = name.chars().take(64).collect::<String>().to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let joined = words.concat();
    let snake = words.join("_");
    for whole in [&joined, &snake] {
        if let Some(t) = all.iter().find(|t| *t == whole) {
            add(&[t]);
        }
        if let Some((_, found)) = ALSO.iter().find(|(also, _)| also == whole) {
            add(found);
        }
    }
    // Short words that stand in many names count only as the whole name.
    const WHOLE_ONLY: [&str; 3] = ["if", "for", "use"];
    for &word in &words {
        if words.len() > 1 && WHOLE_ONLY.contains(&word) {
            continue;
        }
        let single = word.strip_suffix('s').filter(|w| w.len() > 2);
        for w in [Some(word), single].into_iter().flatten() {
            if let Some(t) = all.iter().find(|t| **t == w) {
                add(&[t]);
            }
            if let Some((_, found)) = ALSO.iter().find(|(also, _)| *also == w) {
                add(found);
            }
        }
    }
    if let Some(t) = crate::decode::closest(&lower, all.iter().copied()) {
        add(&[t]);
    }
    out
}

/// What to say when there is no topic of a name: what it probably means, and
/// all there are.
pub fn unknown_topic(name: &str) -> String {
    let shown: String = name
        .chars()
        .filter(|c| !crate::is_hidden(*c))
        .take(64)
        .collect();
    let near = topics_like(name);
    let near = match near.as_slice() {
        [] => ".".to_owned(),
        [one] => format!("; did you mean {one}?"),
        many => format!("; did you mean one of {}?", many.join(", ")),
    };
    format!(
        "there is no element or part \"{shown}\"{near} There are: {}",
        topics().join(", ")
    )
}

/// A short document that shows an element or a part, as JSON. `None` if there
/// is no such topic.
pub fn example(topic: &str) -> Option<String> {
    let text = examples().find(|(name, _)| *name == topic)?.1;
    if text.contains("\"medu\":") {
        return Some(text.into());
    }
    let mut out = String::from("{\n  \"medu\": 1,\n  \"content\": [\n");
    for line in text.lines() {
        out.push_str("    ");
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("  ]\n}");
    Some(out)
}

fn examples() -> impl Iterator<Item = (&'static str, &'static str)> {
    let all = include_str!("topics.txt").trim_end();
    all.trim_start_matches("## ")
        .split("\n## ")
        .filter_map(|part| part.split_once('\n'))
}

/// The JSON Schema of one element or part. What others have as well is named
/// and left to a schema of its own: the properties of text, and the content
/// that may stand within. `None` if there is no such topic.
pub fn schema_of(topic: &str) -> Option<Value> {
    if !topics().contains(&topic) {
        return None;
    }
    let mut whole = crate::schema();
    let Value::Object(mut defs) = whole["$defs"].take() else {
        return None;
    };
    let kinds: Vec<(String, String)> = defs["Element"]["oneOf"]
        .as_array()?
        .iter()
        .filter_map(|one| {
            let kind = one["allOf"][0]["properties"]["type"]["const"].as_str()?;
            Some((kind.to_owned(), name_of(&one["allOf"][1])?.to_owned()))
        })
        .collect();
    let part = PARTS.iter().find(|(name, _)| *name == topic);
    let root = match part {
        Some((_, root)) => (*root).to_owned(),
        None => kinds.iter().find(|(kind, _)| kind == topic)?.1.clone(),
    };
    let texts = defs["StyleProps"]["properties"].as_object()?.clone();
    if topic == "data" {
        let mut all = defs.remove("Document")?;
        let all = all["properties"].as_object_mut()?;
        all.retain(|key, _| key == "data" || key == "components");
        return Some(json!({
            "$schema": whole["$schema"],
            "title": "data",
            "description": "The keys of a document that make it a template.",
            "type": "object",
            "properties": all,
        }));
    }

    let paints = ["GradientSpec", "PatternSpec", "TileSpec"];
    defs.insert(
        "Paint".into(),
        json!({
            "description": "What something is painted with: a colour as a string, a gradient, a pattern or a tile.",
            "anyOf": std::iter::once(json!({ "type": "string" }))
                .chain(paints.map(|p| json!({ "$ref": format!("#/$defs/{p}") })))
                .collect::<Vec<_>>()
        }),
    );

    // What is only named, with where it is described.
    let mut named = BTreeMap::from([
        (
            "Element",
            json!({
                "description": "An element. Each type has a schema of its own.",
                "type": "object",
                "properties": { "type": { "enum": kinds.iter().map(|k| &k.0).collect::<Vec<_>>() } },
                "required": ["type"]
            }),
        ),
        (
            "Content",
            json!({ "description": "Content: a string, an element, or an array in which every entry is a block; in it a nested array is one paragraph made of strings and elements." }),
        ),
        (
            "Inline",
            json!({ "description": "Text in a line: a string, an element, or an array of these." }),
        ),
    ]);
    for (name, def) in PARTS {
        if !def.is_empty() {
            let text = format!("See the schema of \"{name}\".");
            named.insert(def, json!({ "type": "object", "description": text }));
        }
    }
    named.remove(root.as_str());
    if root != "Paint" {
        for name in paints {
            named.insert(
                name,
                json!({ "type": "object", "description": "See the schema of \"paint\"." }),
            );
        }
    }

    let mut needed = BTreeSet::from([root.clone()]);
    let mut look = vec![root.clone()];
    let mut found = Map::new();
    while let Some(name) = look.pop() {
        let one = match named.remove(name.as_str()) {
            Some(stub) => stub,
            None => {
                let mut one = defs.remove(&name)?;
                if root != "StyleProps" {
                    leave_out(&mut one, &texts);
                }
                shortened(one, false)
            }
        };
        names_in(&one, &mut |name| {
            if needed.insert(name.to_owned()) {
                look.push(name.to_owned());
            }
        });
        found.insert(name, one);
    }
    let mut out = found.remove(&root)?;
    if found.values().any(|v| refers_to(v, &root)) || refers_to(&out, &root) {
        found.insert(root, out.clone());
    }
    say_once(&mut out, &mut found);
    if part.is_none()
        && let Some(all) = out["properties"].as_object_mut()
    {
        all.insert("type".into(), json!({ "const": topic }));
        all.insert(
            "style".into(),
            json!({ "description": "The name of a style of the document, or an array of names." }),
        );
        let needs = out["required"].as_array().cloned().unwrap_or_default();
        out["required"] = std::iter::once(json!("type")).chain(needs).collect();
    }
    out["$schema"] = whole["$schema"].take();
    out["title"] = json!(topic);
    if !found.is_empty() {
        out["$defs"] = Value::Object(found);
    }
    Some(out)
}

/// The name of the definition that stands here.
fn name_of(schema: &Value) -> Option<&str> {
    schema["$ref"].as_str()?.strip_prefix("#/$defs/")
}

fn names_in(schema: &Value, found: &mut dyn FnMut(&str)) {
    if let Some(name) = name_of(schema) {
        found(name);
    }
    match schema {
        Value::Object(map) => map.values().for_each(|v| names_in(v, found)),
        Value::Array(all) => all.iter().for_each(|v| names_in(v, found)),
        _ => {}
    }
}

fn refers_to(schema: &Value, name: &str) -> bool {
    let mut is_there = false;
    names_in(schema, &mut |n| is_there |= n == name);
    is_there
}

/// Takes the properties of text out of an element that has all of them, and
/// says so.
fn leave_out(schema: &mut Value, texts: &Map<String, Value>) {
    let Some(own) = schema["properties"].as_object_mut() else {
        return;
    };
    let all = own.len();
    own.retain(|key, value| texts.get(key) != Some(value));
    if own.len() == all {
        return;
    }
    let about = schema["description"].as_str().unwrap_or_default();
    let about = format!(
        "{about} It also has the properties of text, such as \"font\", \"size\", \"color\", \"weight\" and \"align\"; see the schema of \"text\"."
    );
    schema["description"] = json!(about.trim());
}

/// The same schema in fewer words: that a property may be null as well, which
/// is the same as leaving it out, is not said.
fn shortened(schema: Value, is_entry: bool) -> Value {
    match schema {
        Value::Object(mut map) => {
            if !is_entry && let Some(Value::Array(ways)) = map.get_mut("anyOf") {
                ways.retain(|way| *way != json!({ "type": "null" }));
                if ways.len() == 1 {
                    let only = ways.remove(0);
                    map.remove("anyOf");
                    if map.is_empty() {
                        return shortened(only, false);
                    }
                    map.insert("allOf".into(), json!([only]));
                }
            }
            let short = map.into_iter().map(|(k, v)| {
                let is_entry = k == "items";
                (k, shortened(v, is_entry))
            });
            short.collect()
        }
        Value::Array(all) => all.into_iter().map(|v| shortened(v, false)).collect(),
        other => other,
    }
}

/// Gives what is said several times a name, and says it once.
fn say_once(schema: &mut Value, defs: &mut Map<String, Value>) {
    /// So many bytes have to be saved by a name.
    const WORTH: usize = 250;
    loop {
        let mut counts = BTreeMap::new();
        count(schema, &mut counts);
        defs.values().for_each(|v| count_within(v, &mut counts));
        let saved = |(text, n): &(String, usize)| (n - 1) * text.len();
        let best = counts
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .max_by_key(|c| (saved(c), c.0.clone()));
        let Some(best) = best.filter(|c| saved(c) >= WORTH) else {
            break;
        };
        let Ok(one) = serde_json::from_str::<Value>(&best.0) else {
            break;
        };
        // "A length: a number ..." is called "length".
        let about = one["description"].as_str().unwrap_or_default();
        let about = about
            .split(|c: char| !c.is_alphanumeric() && c != ' ')
            .next()
            .unwrap_or_default();
        let words = about.split_whitespace();
        let words: Vec<&str> = words
            .filter(|w| !matches!(*w, "A" | "An" | "The"))
            .collect();
        let name = words[..words.len().min(3)].join("_").to_lowercase();
        let name = (1..)
            .map(|i| {
                if i == 1 {
                    name.clone()
                } else {
                    format!("{name}_{i}")
                }
            })
            .find(|n| !defs.contains_key(n))
            .unwrap_or_default();
        let link = json!({ "$ref": format!("#/$defs/{name}") });
        replace(schema, &one, &link);
        defs.values_mut().for_each(|v| replace(v, &one, &link));
        defs.insert(name, one);
    }
    unfold(schema);
    defs.values_mut().for_each(unfold);
}

/// How often each part with a description is there.
fn count(schema: &Value, counts: &mut BTreeMap<String, usize>) {
    if schema["description"].is_string() && schema.get("$ref").is_none() {
        *counts.entry(schema.to_string()).or_default() += 1;
    }
    count_within(schema, counts);
}

fn count_within(schema: &Value, counts: &mut BTreeMap<String, usize>) {
    match schema {
        Value::Object(map) => map.values().for_each(|v| count(v, counts)),
        Value::Array(all) => all.iter().for_each(|v| count(v, counts)),
        _ => {}
    }
}

fn replace(schema: &mut Value, what: &Value, with: &Value) {
    if schema == what {
        *schema = with.clone();
        return;
    }
    match schema {
        Value::Object(map) => map.values_mut().for_each(|v| replace(v, what, with)),
        Value::Array(all) => all.iter_mut().for_each(|v| replace(v, what, with)),
        _ => {}
    }
}

/// Writes a part that only has another description directly.
fn unfold(schema: &mut Value) {
    match schema {
        Value::Object(map) => {
            map.values_mut().for_each(unfold);
            let Some(Value::Array(all)) = map.get("allOf") else {
                return;
            };
            let [Value::Object(only)] = &all[..] else {
                return;
            };
            let mut only = only.clone();
            map.remove("allOf");
            if let (Some(Value::String(a)), Some(Value::String(b))) =
                (map.get("description"), only.get("description"))
                && a != b
            {
                let both = format!("{a} {b}");
                map.insert("description".into(), both.into());
                only.remove("description");
            }
            for (key, value) in only {
                map.entry(key).or_insert(value);
            }
        }
        Value::Array(all) => all.iter_mut().for_each(unfold),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_says_what_it_is_in_one_line() {
        for (name, about) in parts() {
            assert!(about.ends_with('.') && about.len() <= 90, "{name}: {about}");
            assert!(!about.contains('\n'), "{name}");
        }
        let names: Vec<_> = parts().into_iter().map(|p| p.0).collect();
        assert_eq!(names, topics());
    }

    #[test]
    fn every_word_leads_to_topics_that_exist() {
        let all = topics();
        for (word, found) in ALSO {
            assert!(!found.is_empty(), "{word}");
            for t in *found {
                assert!(all.contains(t), "{word} -> {t}");
            }
            assert!(!all.contains(word), "{word} is a topic of its own");
        }
    }
}
