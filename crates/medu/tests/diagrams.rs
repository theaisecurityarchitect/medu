//! Diagrams of nodes and connections.
#![cfg(all(feature = "diagrams", feature = "bundled-fonts"))]

use std::time::Instant;

use medu::{Files, FontBook, Input, Limits, PageFormat, PageOptions};
use serde_json::{Value, json};

fn pages(doc: &Value, data: Option<&Value>) -> Result<(Vec<String>, Vec<String>), String> {
    let json = doc.to_string();
    let (files, fonts, limits) = (Files::new(), FontBook::new(), Limits::default());
    let input = Input {
        json: &json,
        data,
        fonts: &fonts,
        files: &files,
        limits: &limits,
    };
    let options = PageOptions {
        format: PageFormat::Svg,
        ..PageOptions::default()
    };
    let mut out = Vec::new();
    let done = medu::render_pages(&input, &options, &mut |_, _, file| {
        out.push(String::from_utf8(file).unwrap());
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok((out, done.warnings))
}

fn one(source: impl Into<Value>) -> Value {
    json!({ "medu": 1, "content": [{ "type": "diagram", "source": source.into() }] })
}

fn pdf(doc: &Value) -> Vec<u8> {
    medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
        .unwrap()
        .pdf
}

#[test]
fn text_and_object_draw_the_same() {
    let text = one("flowchart LR\n  a[Order] --> b[Ship]");
    let object = one(json!({ "kind": "flowchart", "direction": "LR",
        "nodes": [{ "id": "a", "label": "Order" }, { "id": "b", "label": "Ship" }],
        "edges": [{ "from": "a", "to": "b" }] }));
    let (first, warnings) = pages(&text, None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(first[0].matches("<path").count() > 5);
    let (second, warnings) = pages(&object, None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(first, second);
}

#[test]
fn mistakes_name_their_place() {
    for (source, place) in [
        (json!("flowchart LR\n  A -->"), "line 2"),
        (json!("hello"), "\"hello\" is not a kind of diagram"),
        (json!(""), "no diagram"),
        (json!(5), "found the number 5"),
        (json!({ "kind": "flowchart", "nodez": [] }), "nodez"),
    ] {
        let e = pages(&one(source), None).unwrap_err();
        assert!(e.contains("/content/0/source") && e.contains(place), "{e}");
    }
}

#[test]
fn braces_draw_hexagons_and_data_goes_into_objects() {
    let doc = json!({ "medu": 1, "data": { "n": "<b>3</b> {{n}}" }, "content": [
        { "type": "diagram", "source": "flowchart LR\n  a{{n}} --> b" }] });
    let same = one("flowchart LR\n  a{{n}} --> b");
    assert_eq!(pages(&doc, None).unwrap(), pages(&same, None).unwrap());
    let filled = json!({ "medu": 1, "data": { "n": "Three" }, "content": [
        { "type": "diagram", "source": { "kind": "flowchart",
            "nodes": [{ "id": "a", "label": "{{n}}" }] } }] });
    let said = one(json!({ "kind": "flowchart", "nodes": [{ "id": "a", "label": "Three" }] }));
    assert_eq!(pages(&filled, None).unwrap(), pages(&said, None).unwrap());
}

#[test]
fn hostile_diagrams_end_in_time() {
    let edges = |nodes: usize, count: usize| {
        (0..count).fold("flowchart LR\n".to_owned(), |all, i| {
            all + &format!("a{} --> a{}\n", i % nodes, i * 37 % (nodes + 1))
        })
    };
    let begin = Instant::now();
    for source in [
        edges(200_000, 200_000),
        edges(1900, 3900),
        edges(60, 1500),
        format!("flowchart LR\n  a[{}]", "x".repeat(200_000)),
        (0..3000).fold("flowchart LR\n".to_owned(), |all, i| {
            all + &format!("subgraph s{i}\n")
        }),
        "flowchart LR\n  a[$$".to_owned() + &"{".repeat(10_000) + "$$]",
    ] {
        let _ = pages(&one(source), None);
    }
    assert!(begin.elapsed().as_secs() < 120, "{:?}", begin.elapsed());
}

#[test]
fn diagrams_load_and_run_nothing() {
    let (page, _) = pages(
        &one(
            "flowchart LR\n  a[<script>alert(1)</script> x] --> b[<img src='http://x.test/y.png'>y]\n  \
             click a \"javascript:alert(1)\"\n  click b \"http://x.test\"",
        ),
        None,
    )
    .unwrap();
    for bad in ["script", "x.test", "alert"] {
        assert!(!page[0].contains(bad), "{bad}");
    }
}

#[test]
fn a_high_diagram_keeps_its_heading_and_caption() {
    let source = (0..25).fold("flowchart TD\n".to_owned(), |all, i| {
        all + &format!("a{i} --> a{}\n", i + 1)
    });
    let diagram = json!({ "type": "diagram", "source": source, "alt": "A chain" });
    let figure = json!({ "type": "figure", "caption": "A chain", "content": [diagram] });
    for block in [&diagram, &figure] {
        let doc = json!({ "medu": 1, "page": { "width": "10cm", "height": "12cm" },
            "content": [{ "type": "heading", "level": 1, "text": "One" }, block] });
        let (all, warnings) = pages(&doc, None).unwrap();
        assert_eq!((all.len(), warnings.len()), (1, 0), "{warnings:?}");
    }
}

#[test]
fn letters_lean_without_a_word_where_the_font_has_no_italic_ones() {
    let (_, warnings) = pages(&one("flowchart LR\n  a[\"`*lean* and **bold**`\"]"), None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn the_same_diagram_gives_the_same_file() {
    let doc = one("sequenceDiagram\n  accTitle: How it goes\n  A->>B: Hello");
    let first = pdf(&doc);
    assert_eq!(first, pdf(&doc));
}

#[test]
fn a_diagram_has_to_be_described_for_pdf_ua() {
    let doc = |source: &str, alt: Option<&str>| {
        let mut doc = one(source);
        doc["info"] = json!({ "title": "T" });
        doc["pdf"] = json!({ "standard": ["ua-1"] });
        if let Some(alt) = alt {
            doc["content"][0]["alt"] = alt.into();
        }
        medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    assert!(doc("flowchart LR\n  a --> b", None).is_err());
    doc("flowchart LR\n  a --> b", Some("a leads to b")).unwrap();
    doc("flowchart LR\n  accTitle: a leads to b\n  a --> b", None).unwrap();
}
