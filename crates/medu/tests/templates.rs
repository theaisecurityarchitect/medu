//! The ready-made documents, themes, and what they needed of the format.

use medu::{FontBook, Limits, Problem, templates, theme};
use serde_json::{Value, json};

fn texts(layout: &medu::layout::pages::Layout) -> Vec<(f64, f64, String)> {
    fn walk(frame: &medu::frame::Frame, x: f64, y: f64, out: &mut Vec<(f64, f64, String)>) {
        for (at, item) in &frame.items {
            match item {
                medu::frame::Item::Group(g) => walk(&g.frame, x + at.x, y + at.y, out),
                medu::frame::Item::Text(t) => out.push((x + at.x, y + at.y, t.text.to_string())),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for page in &layout.pages {
        walk(&page.frame, 0.0, 0.0, &mut out);
    }
    out
}

fn layout(doc: &Value) -> medu::layout::pages::Layout {
    let doc = medu::parse(&doc.to_string(), &Limits::default()).expect("valid");
    medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout")
}

fn height_of(layout: &medu::layout::pages::Layout, text: &str) -> f64 {
    let all = texts(layout);
    let found = all.iter().find(|(.., t)| t == text);
    found.unwrap_or_else(|| panic!("no {text} in {all:?}")).1
}

#[test]
fn all_render_without_warnings() {
    let pages = [1, 1, 1, 1, 1, 1, 1, 3, 4];
    assert_eq!(templates::ALL.len(), pages.len());
    for (t, pages) in templates::ALL.iter().zip(pages) {
        for lang in ["de", "en"] {
            let json = t.json(lang).expect("both languages");
            let out = medu::render_pdf(json, &FontBook::new(), &Limits::default())
                .unwrap_or_else(|e| panic!("{} {lang}: {e}", t.name));
            assert!(out.warnings.is_empty(), "{}: {:?}", t.name, out.warnings);
            assert_eq!(out.pages, pages, "{} {lang}", t.name);
            let value: Value = serde_json::from_str(json).expect("json");
            assert_eq!(value["lang"], lang);
        }
    }
    let invoice = templates::get("invoice").expect("there");
    assert_eq!(invoice.json("de-AT"), invoice.json("de"));
    assert!(invoice.json("fr").is_none() && templates::get("nothing").is_none());
}

/// Optional data may be empty, lists may be long, and the design holds.
#[test]
fn they_take_other_data() {
    let item = json!({ "text": "Hosting", "qty": 2, "price": 10 });
    let mut letter: Value =
        serde_json::from_str(templates::get("letter").unwrap().json("en").unwrap()).unwrap();
    letter["data"]["letter"]["enclosures"] = json!([]);
    letter["data"]["customer"]["contact"] = json!("");
    assert_eq!(layout(&letter).pages.len(), 1);
    let data = json!({ "items": vec![item; 80], "tax_rate": 0.07 });
    let json = templates::get("invoice").unwrap().json("en").unwrap();
    let doc = medu::parse_with_data(json, Some(&data), &Limits::default()).expect("valid");
    let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
    assert!(out.pages.len() > 2);
    let all = texts(&out);
    // The sum stands at the end, not at the foot of every page.
    let sums = all.iter().filter(|(.., t)| t.contains("1,712.00")).count();
    assert_eq!(sums, 2, "in the table and in the sentence below: {all:?}");
    let heads = all.iter().filter(|(.., t)| t == "Description").count();
    assert_eq!(heads, out.pages.len(), "the header stands on every page");
}

#[test]
fn a_theme_lies_under_the_document() {
    let house = json!({
        "medu": 1, "size": "9pt", "par-spacing": "20pt",
        "page": { "paper": "a5", "margin": "1cm" },
        "styles": { "heading": { "color": "red", "baseline-shift": "1pt" }, "a-b": { "size": "8pt" } },
        "data": { "who": "theme", "more": 1 }
    });
    let doc = json!({
        "medu": 1, "par_spacing": "5pt", "page": { "margin": "2cm" },
        "styles": { "heading": { "color": "blue", "baseline_shift": "2pt" }, "a_b": {} },
        "data": { "who": "document" }, "content": ["{{who}} {{more}}"]
    });
    let out = theme::apply(&doc.to_string(), &house, &Limits::default()).expect("applies");
    let out: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(
        out,
        json!({
            "medu": 1, "size": "9pt", "par_spacing": "5pt",
            "page": { "paper": "a5", "margin": "2cm" },
            "styles": { "heading": { "color": "blue", "baseline_shift": "2pt" },
                "a_b": {}, "a-b": { "size": "8pt" } },
            "data": { "who": "document", "more": 1 }, "content": ["{{who}} {{more}}"]
        })
    );
    let bad = |theme: Value| theme::apply("{}", &theme, &Limits::default()).is_err();
    assert!(bad(json!([])) && bad(json!({ "content": [] })));
    assert!(theme::apply("{", &house, &Limits::default()).is_err());
    // The version is said by the document, not by its theme.
    let out = theme::apply(r#"{"content":[]}"#, &house, &Limits::default()).expect("applies");
    assert!(medu::parse(&out, &Limits::default()).is_err());
}

#[test]
fn blocks_take_space_above_and_below() {
    let at = |block: Value| {
        let doc = json!({ "medu": 1, "page": { "margin": 0 }, "content": ["one", block, "two"] });
        let out = layout(&doc);
        (height_of(&out, "x"), height_of(&out, "two"))
    };
    for kind in [
        json!({ "type": "paragraph", "text": "x" }),
        json!({ "type": "list", "items": ["x"] }),
        json!({ "type": "enum", "items": ["x"] }),
        json!({ "type": "terms", "items": [{ "term": "x", "description": "y" }] }),
        json!({ "type": "stack", "items": ["x"] }),
        json!({ "type": "pad", "content": ["x"] }),
        json!({ "type": "quote", "block": true, "content": ["x"] }),
        json!({ "type": "rect", "content": ["x"] }),
        json!({ "type": "ellipse", "content": ["x"] }),
    ] {
        let with = |above: u32, below: u32| {
            let mut block = kind.clone();
            block["above"] = json!(above);
            block["below"] = json!(below);
            at(block)
        };
        let (a, b) = (with(50, 60), with(80, 100));
        assert!((b.0 - a.0 - 30.0).abs() < 1e-6, "{kind}: {a:?} {b:?}");
        assert!((b.1 - a.1 - 70.0).abs() < 1e-6, "{kind}: {a:?} {b:?}");
        // Less than usual counts as well.
        assert!(with(0, 0).1 < at(kind.clone()).1, "{kind}");
    }
}

#[test]
fn rows_of_header_and_footer_have_settings() {
    let table = |header: Value| {
        json!({ "medu": 1, "content": [{ "type": "table", "columns": 2,
            "header": [header], "rows": [["a", "b"]],
            "footer": [{ "type": "row", "height": "2cm", "size": "20pt", "cells": ["c", "d"] }] }] })
    };
    let out = layout(&table(
        json!({ "type": "row", "fill": "navy", "color": "white", "cells": ["A", "B"] }),
    ));
    // One area for both cells, so that no line shines through between them.
    let shapes = |frame: &medu::frame::Frame| {
        let mut count = 0;
        let mut todo = vec![frame.clone()];
        while let Some(f) = todo.pop() {
            for (_, item) in f.items {
                match item {
                    medu::frame::Item::Group(g) => todo.push(g.frame),
                    medu::frame::Item::Shape(s) if s.fill.is_some() => count += 1,
                    _ => {}
                }
            }
        }
        count
    };
    assert_eq!(shapes(&out.pages[0].frame), 1);
    let wrong = table(json!({ "type": "row", "header": 1, "cells": ["A", "B"] }));
    let Err(medu::Error::Invalid(problems)) = medu::parse(&wrong.to_string(), &Limits::default())
    else {
        panic!("accepted")
    };
    let paths: Vec<&str> = problems.iter().map(|p: &Problem| p.path.as_str()).collect();
    assert_eq!(paths, ["/content/0/header/0/header"]);
}
