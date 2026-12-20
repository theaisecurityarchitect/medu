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

fn heading(level: u8, text: &str, numbering: &str) -> Value {
    json!({ "type": "heading", "level": level, "text": text, "numbering": numbering })
}

fn figure(caption: &str) -> Value {
    json!({ "type": "figure", "content": "x", "caption": caption, "within": 1 })
}

#[test]
fn hidden_counters_fit_in_with_chapters() {
    let set = |n: u32| json!({ "type": "counter", "name": "figure", "set": n, "hidden": true });
    let t = text(json!([
        heading(1, "C", "1"),
        figure("a"),
        set(4),
        figure("b")
    ]));
    assert!(t.contains("Figure 1.5"), "{t}");
    // A chapter with the same number is another chapter.
    let back = json!({ "type": "counter", "name": "heading", "set": 0, "hidden": true });
    let t = text(json!([
        heading(1, "C", "1"),
        figure("a"),
        back,
        heading(1, "D", "1"),
        figure("b")
    ]));
    assert_eq!(t.matches("Figure 1.1").count(), 2, "{t}");
}

#[test]
fn the_chapter_keeps_its_signs() {
    let t = text(json!([
        heading(1, "C", "A"),
        figure("a"),
        heading(2, "S", "1.1"),
        figure("b")
    ]));
    assert!(t.contains("Figure A.1") && t.contains("Figure A.2"), "{t}");
}

#[test]
fn citations_count_with_the_notes() {
    let note = |t: &str| json!({ "type": "footnote", "content": t, "within": 1 });
    let mut doc = document(json!([
        heading(1, "a", "1"),
        ["x", note("n1"), " y", note("n2"), " z", { "type": "cite", "to": "k" }, " w", note("n4")],
        { "type": "bibliography", "title": "", "citation_style": "notes", "sources": [
            { "id": "k", "type": "book", "title": "T", "author": "Roe, Jane", "date": "2020" }] }
    ]));
    doc["page"]["height"] = json!("400pt");
    let (pages, _) = pages(&doc);
    for part in ["x1", "y2", "z3", "w4"] {
        assert!(pages[0].contains(part), "{part} in {pages:?}");
    }
}

#[test]
fn marks_bring_their_counters() {
    let mut doc = document(json!([[
        { "type": "mark", "name": "m", "text": ["No ", counter(json!({}))] },
        "t ",
        counter(json!({}))
    ]]));
    doc["page"]["header"] = json!([["H:", { "type": "running", "name": "m" }]]);
    let (pages, warnings) = pages(&doc);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        pages[0].contains("H:No 1") && pages[0].contains("t 2"),
        "{pages:?}"
    );
}

#[test]
fn marks_stay_before_a_column_break() {
    let mut doc = document(json!([
        "a", { "type": "colbreak" }, "b",
        { "type": "mark", "name": "m", "text": "X" }, { "type": "colbreak" }, "c"
    ]));
    doc["page"]["columns"] = json!(2);
    doc["page"]["header"] = json!([["H", { "type": "running", "name": "m", "pick": "last" }]]);
    let (pages, _) = pages(&doc);
    assert!(pages[0].contains("HX"), "{pages:?}");
}

#[test]
fn marks_between_breaks_make_no_page() {
    let mut doc = document(json!([
        "a", { "type": "pagebreak" }, { "type": "mark", "name": "m", "text": "X" },
        { "type": "pagebreak", "weak": true }, "b"
    ]));
    doc["page"]["header"] = json!([["H", { "type": "running", "name": "m" }]]);
    let (pages, _) = pages(&doc);
    assert_eq!(pages.len(), 2);
    assert!(
        pages[1].contains("HX") && pages[1].contains('b'),
        "{pages:?}"
    );
}

#[test]
fn headings_show_their_counters_everywhere() {
    let mut doc = document(json!([
        { "type": "heading", "text": ["Exhibit ", counter(json!({ "numbering": "A" }))] }, "t"
    ]));
    doc["page"]["header"] = json!([["H:", { "type": "running_heading" }]]);
    let (pages, _) = pages(&doc);
    assert!(pages[0].contains("H:Exhibit A"), "{pages:?}");
}

#[test]
fn names_of_marks_are_their_own() {
    for name in ["\u{1}heading-1", "heading-1"] {
        let mut doc = document(json!([{ "type": "heading", "text": "A" },
            [{ "type": "mark", "name": name, "text": "M" }, "t"]]));
        let (mark, head) = (
            json!({ "type": "running", "name": name }),
            json!({ "type": "running_heading" }),
        );
        for header in [json!([[mark, "+", head]]), json!([[head, "+", mark]])] {
            doc["page"]["header"] = header;
            let (pages, _) = pages(&doc);
            assert!(
                pages[0].contains("M+A") || pages[0].contains("A+M"),
                "{pages:?}"
            );
        }
    }
}

#[test]
fn long_headers_reach_a_limit() {
    let mut content =
        vec![json!([{ "type": "mark", "name": "n", "text": "ab ".repeat(80_000) }, "t"])];
    for _ in 0..1900 {
        content.push(json!({ "type": "pagebreak" }));
        content.push(json!("t"));
    }
    let mut doc = document(json!(content));
    doc["page"]["header"] = json!([{ "type": "running", "name": "n" }]);
    let doc = parse(&doc).unwrap();
    let e = medu::layout(&doc, &FontBook::new(), &Limits::default()).unwrap_err();
    assert!(
        matches!(e, Error::Layout(medu::layout::Error::Limit(_))),
        "{e}"
    );
}

#[test]
fn codes_say_what_the_bars_say() {
    let code = |kind: &str, value: &str| json!({ "type": "barcode", "kind": kind, "value": value, "show_value": true });
    let t = text(
        json!([{ "type": "block", "dir": "rtl", "lang": "ar", "case": "upper",
        "content": [code("gs1-128", "(01)04012345678901(10)AB1"), code("code128", "abc")] }]),
    );
    assert!(
        t.contains("(01)04012345678901(10)AB1") && t.contains("abc"),
        "{t}"
    );
}

#[test]
fn marks_at_the_end_belong_to_the_last_page() {
    let mark = json!({ "type": "mark", "name": "m", "text": "X" });
    for weak in [true, false] {
        let end = json!({ "type": "pagebreak", "weak": weak });
        for content in [
            json!(["a", end, mark]),
            json!(["a", end, mark, { "type": "pagebreak", "weak": true }]),
        ] {
            let mut doc = document(content);
            doc["page"]["header"] =
                json!([["H", { "type": "running", "name": "m", "pick": "last" }]]);
            let (pages, _) = pages(&doc);
            assert_eq!(pages.len(), 1, "{pages:?}");
            assert!(pages[0].contains("HX"), "{pages:?}");
        }
    }
}

#[test]
fn many_marks_between_breaks_are_fast() {
    let mut content = Vec::new();
    for _ in 0..20_000 {
        content.push(json!({ "type": "mark", "name": "a", "text": "b" }));
        content.push(json!({ "type": "pagebreak", "weak": true }));
    }
    content.push(json!("x"));
    let started = std::time::Instant::now();
    let (pages, _) = pages(&document(json!(content)));
    assert_eq!(pages.len(), 1);
    assert!(started.elapsed().as_secs() < 15);
}
