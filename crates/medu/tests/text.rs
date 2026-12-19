//! Lines of text: what breaks them, what fills them, and what goes along.

use medu::font::FontBook;
use medu::frame::{Frame, Item};
use medu::{Document, Limits};
use serde_json::{Value, json};

const FOX: &str = "The quick brown fox jumps over the lazy dog, giggling happily beyond every boundary of typography and judging quality. Automatically generated paragraphs occasionally demonstrate extraordinarily complicated hyphenation possibilities throughout justified documentation.";

/// A piece of a page: text, or a straight line with its length.
#[derive(Debug, Clone)]
struct Piece {
    page: usize,
    x: f64,
    y: f64,
    width: f64,
    text: String,
}

fn parse(doc: &Value) -> Document {
    medu::parse(&doc.to_string(), &Limits::default()).expect("a valid document")
}

fn pieces(doc: &Value) -> Vec<Piece> {
    fn visit(frame: &Frame, page: usize, x: f64, y: f64, out: &mut Vec<Piece>) {
        for (pos, item) in &frame.items {
            let (x, y) = (x + pos.x, y + pos.y);
            match item {
                Item::Text(run) => out.push(Piece {
                    page,
                    x,
                    y,
                    width: run.glyphs.iter().map(|g| g.x_advance).sum(),
                    text: run.text.clone(),
                }),
                Item::Shape(s) => {
                    let width = s.path.iter().fold(0.0f64, |w, p| match p {
                        medu::frame::PathItem::Line(p) => w.max(p.x),
                        _ => w,
                    });
                    out.push(Piece {
                        page,
                        x,
                        y,
                        width,
                        text: String::new(),
                    });
                }
                Item::Group(g) => visit(&g.frame, page, x, y, out),
                _ => {}
            }
        }
    }
    let out = medu::layout(&parse(doc), &FontBook::new(), &Limits::default()).expect("layout");
    let mut all = Vec::new();
    for (i, page) in out.pages.iter().enumerate() {
        visit(&page.frame, i, 0.0, 0.0, &mut all);
    }
    all
}

/// The lines of text of a document on a narrow page.
fn lines(content: Value) -> Vec<String> {
    let doc = json!({ "medu": 1, "size": "10pt", "page": { "width": 300, "height": 800, "margin": 20 }, "content": content });
    let mut out: Vec<(f64, usize, String)> = Vec::new();
    for p in pieces(&doc).into_iter().filter(|p| !p.text.is_empty()) {
        match out.last_mut() {
            Some((y, page, text)) if (*y - p.y).abs() < 0.01 && *page == p.page => {
                text.push_str(&p.text);
            }
            _ => out.push((p.y, p.page, p.text)),
        }
    }
    out.into_iter()
        .map(|(_, _, t)| t.trim().to_owned())
        .collect()
}

#[test]
fn costs_decide_about_hyphens() {
    let hyphens = |costs: Value| {
        let par = json!({ "type": "paragraph", "justify": true, "costs": costs, "text": FOX });
        lines(json!([par]))
            .iter()
            .filter(|l| l.ends_with('-'))
            .count()
    };
    assert!(hyphens(json!({ "hyphenation": "0%" })) >= hyphens(json!({})));
    assert_eq!(hyphens(json!({ "hyphenation": "5000%" })), 0);
}

#[test]
fn costs_decide_about_widows_and_orphans() {
    // Four lines of a paragraph, of which the page has room for `room`.
    let on_first = |room: usize, costs: Value| {
        let line = 10.0 * 0.65 + 6.58;
        let doc = json!({
            "medu": 1, "size": "10pt",
            "page": { "width": 300, "height": 40.0 + line * room as f64, "margin": 20 },
            "content": [{ "type": "paragraph", "costs": costs, "text": "a\nb\nc\nd" }]
        });
        pieces(&doc).iter().filter(|p| p.page == 0).count()
    };
    assert_eq!(on_first(3, json!({})), 2);
    assert_eq!(on_first(3, json!({ "widow": "0%" })), 3);
    assert_eq!(on_first(1, json!({ "orphan": 0, "widow": 0 })), 1);
}

#[test]
fn letters_may_give_way_in_justified_lines() {
    let words = |limits: Value| {
        let doc = json!({ "medu": 1, "size": "10pt", "page": { "width": 300, "height": 800, "margin": 20 },
            "content": [{ "type": "paragraph", "justify": true, "justification_limits": limits, "text": FOX }] });
        let all = pieces(&doc);
        for p in &all[..all.len() - 1] {
            // Every line but the last fills the width, apart from what hangs
            // into the margin.
            assert!((p.width - 260.0).abs() < 4.0, "{p:?}");
        }
        all.len()
    };
    assert_eq!(words(json!({})), 5);
    words(json!({ "tracking": { "min": "-0.01em", "max": "0.02em" } }));
    words(json!({ "spacing": { "min": "90%", "max": "110%" } }));
    words(json!({ "spacing": { "min": "-500%", "max": "0%" }, "tracking": { "min": "-3em" } }));
}

#[test]
fn a_break_can_justify_its_line() {
    let doc = |justify: bool| {
        json!({ "medu": 1, "page": { "width": 300, "height": 100, "margin": 20 },
            "content": [["A short line", { "type": "linebreak", "justify": justify }, "and the next"]] })
    };
    assert!((pieces(&doc(true))[0].width - 260.0).abs() < 0.01);
    assert!(pieces(&doc(false))[0].width < 100.0);
}

#[test]
fn addresses_break_where_they_can() {
    let out = lines(json!([
        "See https://www.example.com/a/very/long/path/with/many/segments/and-some-words/2024/index.html?query=value&other=123 for more.",
        "https://example.com/0123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789/x"
    ]));
    assert!(out.len() >= 5, "{out:?}");
    assert!(out.iter().all(|l| !l.ends_with('-')), "{out:?}");
    let whole: String = out.concat();
    assert!(whole.contains("/and-some-words/2024/index.html?query=value&other=123"));
    for text in [
        "www.",
        "http://",
        "://",
        "www.(((",
        "https://\u{300}\n",
        "www.a www.b",
        "http://a)b(c]",
    ] {
        lines(json!([text]));
    }
}

#[test]
fn some_languages_repeat_the_hyphen() {
    let word = "biało-czerwono-niebiesko-zielono-biało-czerwono-niebiesko-zielono-biało-czerwono";
    let out = lines(json!([{ "type": "paragraph", "lang": "pl", "text": word }]));
    assert!(out[0].ends_with('-') && out[1].starts_with('-'), "{out:?}");
    let out = lines(json!([{ "type": "paragraph", "lang": "de", "text": word }]));
    assert!(out[0].ends_with('-') && !out[1].starts_with('-'), "{out:?}");
}

#[test]
fn lines_along_the_text_leave_gaps() {
    let shapes = |line: Value, text: &str| -> Vec<Piece> {
        let doc = json!({ "medu": 1, "content": [[{ "type": "span", "underline": line, "text": text }]] });
        pieces(&doc)
            .into_iter()
            .filter(|p| p.text.is_empty())
            .collect()
    };
    assert_eq!(shapes(json!(true), "mom").len(), 1);
    assert!(shapes(json!(true), "gypsy").len() > 2);
    assert_eq!(shapes(json!({ "evade": false }), "gypsy").len(), 1);
    assert_eq!(shapes(json!({ "offset": "0.5em" }), "gypsy").len(), 1);
    assert_eq!(shapes(json!(false), "mom").len(), 0);
    assert_eq!(shapes(json!({ "stroke": "none" }), "mom").len(), 0);
    let usual = &shapes(json!(true), "mom")[0];
    let longer = &shapes(json!({ "extent": "3pt" }), "mom")[0];
    assert!((longer.width - usual.width - 6.0).abs() < 0.01);
}

#[test]
fn highlights_have_parts() {
    for highlight in [
        json!(true),
        json!("#abc"),
        json!({ "fill": "yellow", "stroke": "1pt", "radius": "2pt", "extent": "1pt" }),
        json!({ "gradient": "linear", "stops": ["red", "blue"] }),
        json!({ "fill": { "gradient": "linear", "stops": ["red", "blue"] }, "radius": "-5pt", "extent": "-500pt" }),
    ] {
        pieces(
            &json!({ "medu": 1, "content": [[{ "type": "span", "highlight": highlight, "text": "mom" }]] }),
        );
    }
}

#[test]
fn lines_have_numbers() {
    let numbers = |doc: Value| -> Vec<String> {
        pieces(&doc)
            .into_iter()
            .filter(|p| p.x < 19.0)
            .map(|p| p.text)
            .collect()
    };
    let page = json!({ "width": 300, "height": 100, "margin": 20 });
    let text = "a\nb\nc\nd\ne\nf";
    let doc = |n: Value| json!({ "medu": 1, "size": "10pt", "page": page, "line_numbers": n, "content": [text] });
    assert_eq!(numbers(doc(json!(true))), ["1", "2", "3", "4", "5", "6"]);
    assert_eq!(
        numbers(doc(json!({ "count": "page" }))),
        ["1", "2", "3", "4", "1", "2"]
    );
    assert_eq!(numbers(doc(json!({ "every": 5 }))), ["5"]);
    assert_eq!(numbers(doc(json!("a)")))[..2], ["a)", "b)"]);
    // Cells beside each other share a number; notes and headers have none.
    let doc = json!({ "medu": 1, "size": "10pt", "line_numbers": true,
        "page": { "width": 300, "height": 200, "margin": 20, "header": ["x"] },
        "content": [{ "type": "table", "columns": 2, "rows": [["a", "b"], ["c", "d"]] },
            ["e", { "type": "footnote", "content": ["f"] }],
            { "type": "hide", "content": ["g"] }] });
    assert_eq!(numbers(doc).len(), 3);
}

#[test]
fn chinese_marks_share_their_room() {
    // No font here has these signs, but the missing ones are as wide as any.
    for (lang, region) in [("zh", "CN"), ("zh", "TW"), ("ja", "JP")] {
        let text = "（「中文」，English、混排。）".repeat(40);
        for justify in [true, false] {
            let doc = json!({ "medu": 1, "lang": lang, "region": region, "justify": justify,
                "page": { "width": 200, "height": 300, "margin": 20 }, "content": [text] });
            for p in pieces(&doc) {
                assert!(p.width.is_finite() && p.width < 180.0, "{p:?}");
            }
        }
    }
}

#[test]
fn a_style_without_a_type_is_an_error() {
    let problems = medu::parse(
        r#"{"medu":1,"style":{"size":"10pt"},"content":[]}"#,
        &Limits::default(),
    )
    .expect_err("no such property");
    assert!(problems.to_string().contains("style"), "{problems}");
    for props in [
        json!({ "features": { "liga1": 1 } }),
        json!({ "variations": { "x": 1 } }),
    ] {
        let doc = json!({ "medu": 1, "content": [{ "type": "paragraph", "text": "x" }] });
        let mut doc = doc;
        for (k, v) in props.as_object().expect("an object") {
            doc["content"][0][k] = v.clone();
        }
        assert!(medu::parse(&doc.to_string(), &Limits::default()).is_err());
    }
}

#[test]
fn widths_of_a_family_are_found() {
    // The bundled fonts have one width: any other asks for the nearest.
    for width in ["50%", "200%", "0%", "99999%"] {
        pieces(
            &json!({ "medu": 1, "font_width": width, "variations": { "wght": 1e300, "GRAD": -5 }, "content": ["x"] }),
        );
    }
}

/// With a variable font of the system, where there is one.
#[test]
fn variable_fonts_vary() {
    let Ok(data) = std::fs::read("/System/Library/Fonts/NewYork.ttf") else {
        return;
    };
    let mut fonts = FontBook::new();
    assert!(fonts.add(data) > 0);
    let pdf = |props: Value| {
        let mut doc = json!({ "medu": 1, "font": "New York", "content": ["Hamburgefonstiv"] });
        for (k, v) in props.as_object().expect("an object") {
            doc[k] = v.clone();
        }
        let out = medu::layout(&parse(&doc), &fonts, &Limits::default()).expect("layout");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let mut widths = Vec::new();
        fn visit(frame: &Frame, out: &mut Vec<f64>) {
            for (_, item) in &frame.items {
                match item {
                    Item::Text(run) => out.push(run.glyphs.iter().map(|g| g.x_advance).sum()),
                    Item::Group(g) => visit(&g.frame, out),
                    _ => {}
                }
            }
        }
        visit(&out.pages[0].frame, &mut widths);
        widths[0]
    };
    let regular = pdf(json!({}));
    assert!(pdf(json!({ "weight": 900 })) > regular);
    assert!(pdf(json!({ "variations": { "wght": 900 } })) > regular);
    let small = pdf(json!({ "size": "12pt" })) / 12.0;
    let large = pdf(json!({ "size": "100pt", "page": { "width": 2000 } })) / 100.0;
    assert!(large < small, "{large} {small}");
}
