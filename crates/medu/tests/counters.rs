//! Counters, marks and what headers and footers say of them.

use std::time::{Duration, Instant};

use medu::font::FontBook;
use medu::frame::{Frame, Item};
use medu::{Error, Limits};
use serde_json::{Value, json};

fn parse(doc: &Value) -> Result<medu::model::Document, Error> {
    medu::parse(&doc.to_string(), &Limits::default())
}

/// The text of each page, and the warnings.
fn pages(doc: &Value) -> (Vec<String>, Vec<String>) {
    fn visit(frame: &Frame, out: &mut String) {
        for (_, item) in &frame.items {
            match item {
                Item::Text(run) => out.push_str(&run.text),
                Item::Group(g) => visit(&g.frame, out),
                _ => {}
            }
        }
    }
    let doc = parse(doc).unwrap_or_else(|e| panic!("{e}"));
    let layout = medu::layout(&doc, &FontBook::new(), &Limits::default()).unwrap();
    let texts = layout
        .pages
        .iter()
        .map(|p| {
            let mut out = String::new();
            visit(&p.frame, &mut out);
            out.replace(['\u{2060}', '\u{200b}'], "")
                .replace('\u{a0}', " ")
        })
        .collect();
    (texts, layout.warnings)
}

fn document(content: Value) -> Value {
    json!({ "medu": 1, "page": { "width": "300pt", "height": "200pt", "margin": "40pt" }, "content": content })
}

fn text(content: Value) -> String {
    let (pages, warnings) = pages(&document(content));
    assert!(warnings.is_empty(), "{warnings:?}");
    pages.join("\n")
}

fn counter(more: Value) -> Value {
    let mut c = json!({ "type": "counter", "name": "x" });
    for (k, v) in more.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

#[test]
fn counters_count() {
    let c = counter;
    let t = text(json!([[
        c(json!({})),
        " ",
        c(json!({ "step": 4 })),
        " ",
        c(json!({ "step": 0, "numbering": "a" })),
        " ",
        c(json!({ "set": 9, "numbering": "I." })),
        " ",
        c(json!({ "level": 2, "numbering": "1.1" })),
        " ",
        c(json!({ "level": 2, "numbering": "1.1" })),
        " ",
        c(json!({ "numbering": "1.1" })),
        " of ",
        c(json!({ "total": true })),
        " other ",
        { "type": "counter", "name": "y", "numbering": "'Annex' A" },
        { "type": "counter", "name": "y", "hidden": true },
        " ",
        { "type": "counter", "name": "y" }
    ]]));
    assert_eq!(t, "1 5 e IX. 9.1 9.2 10 of 10 other Annex A 3");
}

#[test]
fn figures_count_within_chapters() {
    let fig = json!({ "type": "figure", "content": "f", "caption": "c", "within": 1 });
    let eq = json!({ "type": "equation", "tex": "a", "numbering": "(1)", "within": 2 });
    let h =
        |level: u8| json!({ "type": "heading", "text": "H", "level": level, "numbering": "A.1" });
    let (pages, _) = pages(&json!({ "medu": 1, "content": [
        h(1), fig, fig, h(2), eq, h(1), fig, h(2), h(2), eq, eq, fig,
        { "type": "counter", "name": "heading", "set": 6, "hidden": true }, h(1), fig
    ]}));
    let t = pages.concat();
    for part in [
        "Figure A.1: c",
        "Figure A.2: c",
        "(A.1.1)",
        "Figure B.1: c",
        "(B.2.1)",
        "(B.2.2)",
        "Figure B.2: c",
        "GH",
        "Figure G.1: c",
    ] {
        assert!(t.contains(part), "{part}: {t}");
    }
}

#[test]
fn notes_start_anew_in_each_chapter() {
    let note = json!({ "type": "footnote", "content": "n", "within": 1 });
    let h = json!({ "type": "heading", "text": "H", "numbering": "1" });
    let t = text(json!([h, ["a", note, "b", note], h, ["c", note, "d"]]));
    assert!(t.contains("a1b2") && t.contains("c1d"), "{t}");
}

#[test]
fn counters_can_be_referenced() {
    let t = text(json!([
        ["see ", { "type": "ref", "to": "e" }, " and ", { "type": "ref", "to": "f" }],
        [
            counter(json!({ "numbering": "'Exhibit' A", "label": "e" })),
            "; ",
            counter(json!({ "label": "f", "supplement": "No." }))
        ]
    ]));
    assert!(t.contains("see Exhibit A and No. 2"), "{t}");
}

#[test]
fn headers_show_marks() {
    let mark = |name: &str, text: &str| json!({ "type": "mark", "name": name, "text": text });
    let run = |pick: &str| json!({ "type": "running", "name": "m", "pick": pick, "prefix": format!("{pick}=") });
    let mut doc = document(json!([
        mark("m", "A"),
        "one",
        ["two", mark("m", "B")],
        { "type": "pagebreak" },
        "three",
        { "type": "pagebreak" },
        "four",
        mark("m", "C"),
        mark("other", "D")
    ]));
    doc["page"]["header"] = json!([[run("first"), " ", run("last"), " ", run("before"), ";"]]);
    let (pages, warnings) = pages(&doc);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(pages[0].contains("first=A last=B ;"), "{pages:?}");
    assert!(pages[1].contains("first=B last=B before=B;"), "{pages:?}");
    assert!(pages[2].contains("first=C last=C before=B;"), "{pages:?}");
}

/// A mark before a block goes with the block to the next page.
#[test]
fn marks_go_with_what_follows() {
    for (height, two) in (90..200).step_by(5).zip([false, true].into_iter().cycle()) {
        let mut doc = document(json!([
            "a", "b",
            { "type": "mark", "name": "m", "text": "M" },
            { "type": "space", "amount": "3pt" },
            { "type": "heading", "text": "Title" },
            [{ "type": "mark", "name": "m", "text": "N" }],
            { "type": "block", "height": "20pt", "breakable": false, "content": "c" },
            "d"
        ]));
        doc["page"]["height"] = json!(format!("{height}pt"));
        doc["page"]["columns"] = json!(if two { 2 } else { 1 });
        doc["page"]["footer"] = json!([[
            { "type": "running", "name": "m", "prefix": "<" }, ">",
            { "type": "running", "name": "m", "pick": "last", "prefix": "<" }, ">"
        ]]);
        let (pages, warnings) = pages(&doc);
        assert!(warnings.is_empty(), "{warnings:?}");
        let at = |t: &str| pages.iter().position(|p| p.contains(t)).unwrap();
        let first = |t: &str| pages.iter().position(|p| p.contains(t)).unwrap();
        assert_eq!(at("Title"), first("<M>"), "{height}: {pages:?}");
        assert_eq!(at("c"), first("<N>"), "{height}: {pages:?}");
    }
}

#[test]
fn marks_take_no_room() {
    let with = |more: bool| {
        let mark = json!({ "type": "mark", "name": "m", "text": "M" });
        let content = if more {
            json!([mark, "a", mark, [mark, mark], "b", { "type": "heading", "text": "h" }, mark])
        } else {
            json!(["a", "b", { "type": "heading", "text": "h" }])
        };
        let doc = json!({ "medu": 1, "page": { "height": "auto" }, "content": content });
        let layout =
            medu::layout(&parse(&doc).unwrap(), &FontBook::new(), &Limits::default()).unwrap();
        assert_eq!(layout.pages.len(), 1);
        layout.pages[0].frame.size.h
    };
    assert!((with(true) - with(false)).abs() < 1e-6);
}

#[test]
fn mistakes_are_told() {
    for (element, says) in [
        (json!({ "type": "counter" }), "name"),
        (json!({ "type": "counter", "name": "page" }), "page_number"),
        (
            json!({ "type": "counter", "name": "a", "level": 7 }),
            "1 to 6",
        ),
        (
            json!({ "type": "counter", "name": "a", "total": true, "set": 3 }),
            "total",
        ),
        (json!({ "type": "mark", "name": "a" }), "text"),
        (
            json!({ "type": "figure", "content": "a", "within": 9 }),
            "levels",
        ),
        (
            json!({ "type": "running", "name": "a", "pick": "frist" }),
            "first",
        ),
    ] {
        let e = parse(&document(json!([element]))).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
    }
    for (doc, says) in [
        (
            document(
                json!([[{ "type": "mark", "name": "one", "text": "a" }, { "type": "running", "name": "onne" }]]),
            ),
            "\"one\"",
        ),
        (
            json!({ "medu": 1, "page": { "header": [[{ "type": "counter", "name": "a" }]] }, "content": "a" }),
            "header",
        ),
        (
            document(json!([{ "type": "figure", "content": "a", "caption": "b", "within": 1 }])),
            "within",
        ),
        (
            document(json!([{ "type": "counter", "name": "a", "numbering": "'Annex'" }])),
            "no sign that counts",
        ),
    ] {
        let (_, warnings) = pages(&doc);
        assert!(warnings.iter().any(|w| w.contains(says)), "{warnings:?}");
    }
}

/// A mark that would show itself, and very many of them.
#[test]
fn marks_do_no_harm() {
    let own = json!({ "type": "mark", "name": "m", "text": ["a", { "type": "running", "name": "m" }, { "type": "footnote", "content": "f" }] });
    let mut doc = document(json!([own, "x"]));
    doc["page"]["header"] = json!([[{ "type": "running", "name": "m" }]]);
    pages(&doc);

    let started = Instant::now();
    let mut content = Vec::new();
    for i in 0..300 {
        let marks: Vec<Value> = (0..200)
            .map(|_| json!({ "type": "mark", "name": "m", "text": format!("{i}") }))
            .collect();
        content.push(json!(marks));
        content.push(json!("x"));
        content.push(json!({ "type": "pagebreak" }));
    }
    let mut doc = document(json!(content));
    doc["page"]["header"] = json!([[{ "type": "running", "name": "m" }]]);
    let (pages, _) = pages(&doc);
    assert!(pages[299].contains("299"));
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
