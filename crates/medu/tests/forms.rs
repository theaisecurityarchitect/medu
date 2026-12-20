//! Fields to be filled in.
#![cfg(feature = "bundled-fonts")]

use medu::{FontBook, Limits};
use serde_json::{Value, json};

fn render(doc: &Value) -> String {
    let made = medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default()).unwrap();
    String::from_utf8_lossy(&made.pdf).into_owned()
}

fn problem(content: Value) -> String {
    let doc = json!({ "medu": 1, "content": content });
    let limits = Limits::default();
    medu::parse(&doc.to_string(), &limits)
        .map(|_| String::new())
        .unwrap_or_else(|e| e.to_string())
}

/// The part that says this.
fn part<'p>(pdf: &'p str, what: &str) -> &'p str {
    let at = pdf.find(what).unwrap_or_else(|| panic!("no {what}"));
    let from = pdf[..at].rfind(" obj").unwrap();
    &pdf[from..at + pdf[at..].find("endobj").unwrap()]
}

#[test]
fn fields_can_be_filled_in() {
    let field = |name: &str, kind: &str, more: Value| {
        let mut all = json!({ "type": "field", "name": name, "kind": kind });
        for (k, v) in more.as_object().unwrap() {
            all[k] = v.clone();
        }
        all
    };
    let doc = json!({ "medu": 1, "page": { "numbering": "1", "header": [field("head", "text", json!({}))] },
        "info": { "title": "T", "date": "2026-01-01" }, "pdf": { "standard": ["a-2a", "ua-1"] },
        "content": [
            field("name", "text", json!({ "value": "a (b) \\", "required": true, "description": "Your näme" })),
            field("long", "text", json!({ "lines": 3, "max_length": 99 })),
            [field("yes", "checkbox", json!({ "checked": true })), field("no", "checkbox", json!({}))],
            [field("pay", "radio", json!({ "value": "a b" })),
             field("pay", "radio", json!({ "value": "c", "checked": true }))],
            { "type": "table", "rows": [[field("land", "choice",
                json!({ "options": ["A", { "value": "d", "text": "D" }], "value": "d" }))]] },
            field("sign", "signature", json!({})),
            { "type": "pagebreak" }, "Second"
        ] });
    let pdf = render(&doc);
    assert!(pdf.contains("/Count 2"), "the pages of the looks are gone");
    assert!(pdf.contains("<xmpTPg:NPages>2<"));
    assert!(!pdf.contains("medu-field"));
    let name = part(&pdf, "/T(name)");
    assert!(
        name.contains(r"/V(a \(b\) \\)") && name.contains("/Ff 2"),
        "{name}"
    );
    assert!(name.contains("/TU<FEFF0059006F00750072"), "{name}");
    assert!(
        name.contains("/StructParent") && name.contains("/AP<</N "),
        "{name}"
    );
    assert!(part(&pdf, "/T(long)").contains("/MaxLen 99"));
    assert!(part(&pdf, "/T(yes)").contains("/AS/Yes") && part(&pdf, "/T(no)").contains("/AS/Off"));
    let pay = part(&pdf, "/T(pay)");
    assert!(
        pay.contains("/V/c") && pay.matches(" 0 R").count() == 2,
        "{pay}"
    );
    assert!(pdf.contains("/a#20b "));
    assert!(part(&pdf, "/T(land)").contains("/Opt[[(A)(A)][(d)(D)]]/I[1]/V(d)"));
    // The header is on both pages, and both are one field.
    assert_eq!(part(&pdf, "/T(head)").matches(" 0 R").count(), 2);
    assert_eq!(pdf.matches("/Subtype/Widget").count(), 10);
    let mut flat = doc.clone();
    flat["pdf"]["flat_fields"] = json!(true);
    let flat = render(&flat);
    assert!(!flat.contains("AcroForm") && !flat.contains("Widget"));
    assert_eq!(pdf, render(&doc), "the same each time");
}

#[test]
fn wrong_fields_are_explained() {
    let field = |more: &str| -> Value {
        serde_json::from_str(&format!(r#"[{{"type":"field",{more}}}]"#)).unwrap()
    };
    for (more, expected) in [
        (r#""kind":"text""#, "name"),
        (r#""name":"a.b""#, "letters, digits"),
        (r#""name":"a","options":["x"]"#, "is for a"),
        (r#""name":"a","kind":"choice""#, "things to choose"),
        (
            r#""name":"a","kind":"choice","options":["blue"],"value":"blu""#,
            "blue",
        ),
        (r#""name":"a","kind":"radio""#, "what it stands for"),
        (r#""name":"a","kind":"checkbox","value":"Off""#, "Off"),
        (r#""name":"a","comb":true"#, "max_length"),
        (r#""name":"a","max_length":2,"value":"abc""#, "longer"),
        (r#""name":"a","kind":"signature","value":"abc""#, "is for"),
        (r#""name":"a","password":true,"value":"x""#, "could read it"),
    ] {
        let e = problem(field(more));
        assert!(e.contains(expected), "{more}: {e}");
    }
    let two = |a: Value, b: Value| problem(json!([a, b]));
    let a = json!({ "type": "field", "name": "a", "value": "1" });
    assert_eq!(two(a.clone(), a.clone()), "");
    let b = json!({ "type": "field", "name": "a", "value": "2" });
    assert!(two(a, b).contains("two fields named \"a\""));
    let r = |v: &str| json!({ "type": "field", "name": "r", "kind": "radio", "value": v, "checked": true });
    assert!(two(r("1"), r("2")).contains("are chosen"));
}

/// Programs show fields over everything and as a whole. Where the document
/// shows them otherwise they are only drawn.
#[test]
fn fields_that_are_cut_off_are_drawn() {
    let field = json!({ "type": "field", "name": "a", "value": "1", "width": "3cm" });
    let made = |content: &Value| {
        let doc = json!({ "medu": 1, "content": [content] }).to_string();
        let made = medu::render_pdf(&doc, &FontBook::new(), &Limits::default()).unwrap();
        let pdf = String::from_utf8_lossy(&made.pdf).into_owned();
        (pdf.contains("/Subtype/Widget"), made.warnings)
    };
    let clip = |height: &str, radius: &str| json!({ "type": "block", "clip": true, "height": height, "radius": radius, "content": [field] });
    for content in [clip("5pt", "0pt"), clip("3cm", "1cm")] {
        let (is_field, warnings) = made(&content);
        assert!(!is_field, "{content}");
        assert!(
            warnings.iter().any(|w| w.contains("cannot be filled in")),
            "{warnings:?}"
        );
    }
    for content in [clip("3cm", "0pt"), clip("3cm", "2pt"), field.clone()] {
        assert_eq!(made(&content), (true, Vec::new()), "{content}");
    }
}

#[test]
fn fields_of_all_page_setups_belong_together() {
    let field = |more: Value| {
        let mut all = json!({ "type": "field", "name": "h" });
        for (k, v) in more.as_object().unwrap() {
            all[k] = v.clone();
        }
        all
    };
    let doc = |first: Value, second: Value, mark: Value| {
        json!({ "medu": 1, "page": { "header": [first], "watermark": mark }, "content": [
            "a", { "type": "pagebreak", "page": { "header": [second] } }, "b"] })
    };
    let limits = Limits::default();
    let check = |doc: Value| match medu::parse(&doc.to_string(), &limits) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    };
    let (text, button) = (field(json!({})), field(json!({ "kind": "checkbox" })));
    assert_eq!(check(doc(text.clone(), text.clone(), Value::Null)), "");
    let e = check(doc(text.clone(), button.clone(), Value::Null));
    assert!(e.contains("two fields named"), "{e}");
    let e = check(doc(text.clone(), text, json!([button])));
    assert!(e.contains("two fields named"), "{e}");
    // A signature in a footer can be signed in one place only.
    let sign = field(json!({ "kind": "signature" }));
    let pdf = render(
        &json!({ "medu": 1, "page": { "numbering": "1", "footer": [sign] },
        "content": ["a", { "type": "pagebreak" }, "b"] }),
    );
    assert_eq!(pdf.matches("/Subtype/Widget").count(), 1);
    // The pages of the looks have no numbers left.
    let labels = part(&pdf, "/Nums");
    assert_eq!(labels.matches(" 0 R").count(), 2, "{labels}");
}

/// A field stands on the page the way the text around it does.
#[test]
fn turned_fields_are_turned() {
    let field = json!({ "type": "field", "name": "a", "value": "1", "width": "3cm" });
    let made = |angle: f64| {
        let turn = json!({ "type": "rotate", "angle": angle, "reflow": true, "content": [field] });
        render(&json!({ "medu": 1, "content": [turn] }))
    };
    for (angle, matrix, quarters) in [
        (
            90.0,
            "/Matrix [0.00000 -1.00000 1.00000 0.00000 0 0]",
            "/R 270",
        ),
        (
            -90.0,
            "/Matrix [0.00000 1.00000 -1.00000 0.00000 0 0]",
            "/R 90",
        ),
        (180.0, "/Matrix [-1.00000 ", "/R 180"),
        (30.0, "/Matrix [0.86603 -0.50000 0.50000 0.86603 0 0]", ""),
        (0.0, "", ""),
    ] {
        let pdf = made(angle);
        let pdf = pdf.replace("-0.00000", "0.00000");
        assert!(pdf.contains(matrix), "{angle}");
        assert_eq!(pdf.contains("/Matrix ["), !matrix.is_empty(), "{angle}");
        let about = part(&pdf, "/T(a)");
        assert!(about.contains(quarters), "{angle}: {about}");
        assert_eq!(about.contains("/R "), !quarters.is_empty(), "{about}");
    }
}
