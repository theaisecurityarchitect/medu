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
    words(json!({ "spacing": { "min": "0%", "max": "0%" }, "tracking": { "min": "-3em" } }));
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
    for width in ["50%", "200%"] {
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

/// What is wrong with a document, and its warnings if nothing is.
fn complaints(doc: &Value) -> (Vec<String>, Vec<String>) {
    match medu::parse(&doc.to_string(), &Limits::default()) {
        Err(medu::Error::Invalid(problems)) => {
            (problems.into_iter().map(|p| p.path).collect(), Vec::new())
        }
        Err(e) => panic!("{e}"),
        Ok(doc) => {
            let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
            (Vec::new(), out.warnings)
        }
    }
}

#[test]
fn values_that_cannot_be_are_refused() {
    for (props, path) in [
        (json!({ "font_width": "40%" }), "/font_width"),
        (json!({ "font_width": 75 }), "/font_width"),
        (
            json!({ "line_numbers": { "every": 0 } }),
            "/line_numbers/every",
        ),
        (
            json!({ "line_numbers": { "side": "center" } }),
            "/line_numbers/side",
        ),
        (
            json!({ "justification_limits": { "spacing": { "min": "80%", "max": "60%" } } }),
            "/justification_limits/spacing",
        ),
        (
            json!({ "justification_limits": { "tracking": { "min": "1pt", "max": 0 } } }),
            "/justification_limits/tracking",
        ),
        (
            json!({ "justification_limits": { "spacing": { "min": "3pt" } } }),
            "/justification_limits/spacing/min",
        ),
        (json!({ "features": { "toolong": 1 } }), "/features"),
    ] {
        let mut doc = json!({ "medu": 1, "content": ["x"] });
        doc.as_object_mut()
            .expect("an object")
            .extend(props.as_object().expect("an object").clone());
        assert_eq!(complaints(&doc).0, [path], "{props}");
    }
}

#[test]
fn what_has_no_effect_is_said() {
    let warnings = |content: Value| complaints(&json!({ "medu": 1, "content": content })).1;
    let span = |props: Value| {
        let mut span = json!({ "type": "span", "text": "Text 12" });
        span.as_object_mut()
            .expect("an object")
            .extend(props.as_object().expect("an object").clone());
        warnings(json!([[span]]))
    };
    assert_eq!(span(json!({ "features": { "onum": 1 } })).len(), 0);
    assert!(span(json!({ "features": { "zzzz": 1 } }))[0].contains("zzzz"));
    assert!(span(json!({ "variations": { "GRAD": 1 } }))[0].contains("GRAD"));
    assert!(span(json!({ "line_numbers": true }))[0].contains("line-numbers"));
    assert!(
        span(json!({ "font": "NewComputerModern Math", "italic": true }))[0].contains("italic")
    );
    assert_eq!(span(json!({ "italic": true })).len(), 0);
}

#[test]
fn signs_break_beside_quotation_marks() {
    // No font here has these signs, but the missing ones are as wide as any.
    let text = "他说“你好吗”然后走了".repeat(12);
    for lang in ["zh", "ja"] {
        let out = lines(json!([{ "type": "paragraph", "lang": lang, "text": text }]));
        assert!(out.len() > 2, "{out:?}");
        for l in &out {
            assert!(!l.ends_with('“') && !l.starts_with('”'), "{out:?}");
        }
        assert!(
            pieces(
                &json!({ "medu": 1, "size": "10pt", "lang": lang, "content": [text],
                "page": { "width": 103, "height": 2000, "margin": 20 } })
            )
            .iter()
            .all(|p| p.x + p.width < 84.0)
        );
    }
    // Latin words keep their marks.
    assert!(
        lines(json!(["word “word” ".repeat(40)]))
            .iter()
            .all(|l| !l.ends_with('“'))
    );
}

#[test]
fn numbers_taller_than_the_lines_skip_none() {
    let doc = json!({ "medu": 1, "size": "5pt", "leading": "0pt",
        "line_numbers": { "style": { "size": "20pt" } },
        "page": { "width": 300, "height": 300, "margin": 40 }, "content": ["a\nb\nc\nd"] });
    let numbers: Vec<String> = pieces(&doc)
        .into_iter()
        .filter(|p| p.x < 39.0)
        .map(|p| p.text)
        .collect();
    assert_eq!(numbers, ["1", "2", "3", "4"]);
}

#[test]
fn numbers_of_lines_do_not_interrupt_the_text() {
    let doc = json!({ "medu": 1, "size": "10pt", "line_numbers": true,
        "page": { "width": 300, "height": 120, "margin": 30, "columns": 2 },
        "content": [
            { "type": "figure", "placement": "top", "scope": "page", "content": ["wide"] },
            "a\nb\nc\nd\ne"] });
    let all: Vec<String> = pieces(&doc).into_iter().map(|p| p.text).collect();
    let first = all.iter().position(|t| t == "1").expect("numbers");
    let last = all.iter().position(|t| t == "e").expect("text");
    assert!(last < first, "{all:?}");
    // The lines of the figure above the columns are counted too.
    assert_eq!(
        all.iter().filter(|t| t.parse::<u32>().is_ok()).count(),
        6,
        "{all:?}"
    );
}

#[test]
fn headings_that_come_again_are_counted_once() {
    let rows: Vec<Value> = (0..12).map(|_| json!(["x"])).collect();
    let doc = json!({ "medu": 1, "size": "10pt", "line_numbers": true,
        "page": { "width": 300, "height": 120, "margin": 20 },
        "content": [{ "type": "table", "columns": 1, "header": [["H"]], "rows": rows }] });
    let all = pieces(&doc);
    assert!(all.iter().filter(|p| p.text == "H").count() > 1);
    assert_eq!(all.iter().filter(|p| p.x < 19.0).count(), 13);
}

#[test]
fn lines_shorter_than_nothing_are_not_drawn() {
    for part in ["underline", "strike", "overline"] {
        let mut span = json!({ "type": "span", "text": "mom" });
        span[part] = json!({ "extent": "-50pt" });
        let doc = json!({ "medu": 1, "content": [[span]] });
        assert!(pieces(&doc).iter().all(|p| !p.text.is_empty()));
    }
}

#[test]
fn parts_along_the_text_are_one() {
    let shapes = |part: &str, value: Value| -> Vec<Piece> {
        let mut span =
            json!({ "type": "span", "text": ["mo", { "type": "strong", "text": "mo" }, "mo"] });
        span[part] = value;
        pieces(&json!({ "medu": 1, "content": [[span]] }))
            .into_iter()
            .filter(|p| p.text.is_empty())
            .collect()
    };
    assert_eq!(shapes("highlight", json!({ "radius": "2pt" })).len(), 1);
    // The ends are shortened only at the ends of the whole.
    let whole: f64 = shapes("underline", json!(true))
        .iter()
        .map(|p| p.width)
        .sum();
    let short: f64 = shapes("underline", json!({ "extent": "-1pt" }))
        .iter()
        .map(|p| p.width)
        .sum();
    assert!((whole - short - 2.0).abs() < 0.01, "{whole} {short}");
}

#[test]
fn costs_matter_without_justification() {
    let hyphens = |costs: Value| {
        let par = json!({ "type": "paragraph", "hyphenate": true, "costs": costs, "text": FOX.repeat(3) });
        lines(json!([par]))
            .iter()
            .filter(|l| l.ends_with('-'))
            .count()
    };
    assert!(hyphens(json!({})) > 0);
    assert_eq!(hyphens(json!({ "hyphenation": "5000%" })), 0);
}

#[test]
fn addresses_stay_as_they_are() {
    let address = "https://example.com/bardzo-dluga-sciezka-z-lacznikami-ktora-nie-miesci-sie-w-jednym-wierszu-tekstu";
    let out = lines(json!([{ "type": "paragraph", "lang": "pl", "text": address }]));
    assert!(out.len() > 1);
    assert_eq!(out.concat(), address);
    let long = format!("https://example.com/{}", "a".repeat(200));
    let doc = json!({ "medu": 1, "page": { "width": 300, "height": 800, "margin": 20 }, "content": [long] });
    assert!(pieces(&doc).iter().all(|p| p.width < 264.0));
}

#[test]
fn only_a_break_asked_for_fills_its_line() {
    let doc = |text: Value| {
        pieces(&json!({ "medu": 1, "justify": true, "content": [text],
            "page": { "width": 300, "height": 100, "margin": 20 } }))
    };
    assert!(doc(json!("A short line\u{2028}and the next"))[0].width < 100.0);
    // The space after a break is not part of the next line.
    let after = doc(json!(["A", { "type": "linebreak" }, " short"]));
    assert_eq!((after[1].x, after[1].text.as_str()), (20.0, "short"));
}

#[test]
fn small_raised_letters_keep_the_lines_apart() {
    let at = |text: Value| {
        pieces(
            &json!({ "medu": 1, "page": { "width": 300, "height": 200, "margin": 20 },
            "content": [[text, { "type": "linebreak" }, "next"]] }),
        )
        .last()
        .expect("text")
        .y
    };
    let plain = at(json!("x"));
    for kind in ["sub", "super"] {
        let nested = json!({ "type": kind, "text": ["Ä", { "type": kind, "text": "Ä" }] });
        assert_eq!(at(nested), plain);
    }
    let all = pieces(&json!({ "medu": 1, "size": "10pt", "content": [["x",
        { "type": "super", "text": ["Ä", { "type": "super", "text": "Ä" }] }, { "type": "sub", "text": "Ä" }]] }));
    assert!(
        all[1].y < all[0].y && all[2].y < all[1].y && all[3].y > all[0].y,
        "{all:?}"
    );
}

#[test]
fn tracking_is_between_letters() {
    let width = |tracking: f64, text: Value| -> f64 {
        pieces(&json!({ "medu": 1, "tracking": tracking, "kerning": false, "content": [text] }))
            .iter()
            .map(|p| p.width)
            .sum()
    };
    let added = |text: Value| width(2.0, text.clone()) - width(0.0, text);
    assert!((added(json!("abcd")) - 6.0).abs() < 0.01);
    // Also from one piece of text to the next.
    assert!((added(json!(["ab", { "type": "strong", "text": "cd" }])) - 6.0).abs() < 0.01);
}

/// With a Chinese font of the system, where there is one.
#[test]
fn chinese_lines_are_even() {
    let Ok(data) = std::fs::read("/System/Library/Fonts/Hiragino Sans GB.ttc") else {
        return;
    };
    let mut fonts = FontBook::new();
    assert!(fonts.add(data) > 0);
    let doc = json!({ "medu": 1, "lang": "zh", "region": "CN", "justify": true, "size": "10pt",
        "font": "Hiragino Sans GB", "page": { "width": 211, "height": 2000, "margin": 20 },
        "content": ["中文A排版B需要C要求D，“引用”也是".repeat(14)] });
    let out = medu::layout(&parse(&doc), &fonts, &Limits::default()).expect("layout");
    let mut ends: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
    fn visit(frame: &Frame, x: f64, y: f64, ends: &mut std::collections::BTreeMap<i64, f64>) {
        for (pos, item) in &frame.items {
            match item {
                Item::Text(run) => {
                    let width: f64 = run.glyphs.iter().map(|g| g.x_advance).sum();
                    let end = ends.entry(((y + pos.y) * 10.0) as i64).or_default();
                    *end = end.max(x + pos.x + width);
                }
                Item::Group(g) => visit(&g.frame, x + pos.x, y + pos.y, ends),
                _ => {}
            }
        }
    }
    visit(&out.pages[0].frame, 0.0, 0.0, &mut ends);
    let ends: Vec<f64> = ends.into_values().collect();
    assert!(ends.len() > 8);
    for end in &ends[..ends.len() - 1] {
        assert!((end - 191.0).abs() < 0.01, "{ends:?}");
    }
}

#[test]
fn text_from_right_to_left_begins_on_the_right() {
    let page = json!({ "width": 300, "height": 300, "margin": 20 });
    let doc = |content: Value| json!({ "medu": 1, "lang": "he", "size": "10pt", "page": page, "content": content });
    let find = |all: &[Piece], text: &str| -> (f64, f64) {
        let p = all
            .iter()
            .find(|p| p.text.trim() == text)
            .unwrap_or_else(|| panic!("{text} in {all:?}"));
        (p.x, p.x + p.width)
    };
    // Numbers and columns come from the right.
    let all = pieces(&doc(json!([
        { "type": "enum", "items": ["אבג"] },
        { "type": "table", "columns": ["1fr", "auto"], "rows": [["דהו", "זחט"]],
          "rules": [{ "after": 1, "stroke": "2pt" }] },
        { "type": "terms", "items": [{ "term": "יכל", "description": "מנס" }] }
    ])));
    let (number, item) = (find(&all, "1"), find(&all, "אבג"));
    assert!(number.1 > 270.0 && item.1 < number.0, "{all:?}");
    let (first, second) = (find(&all, "דהו"), find(&all, "זחט"));
    assert!(first.1 > 270.0 && second.0 < 50.0, "{all:?}");
    let (term, text) = (find(&all, "יכל"), find(&all, "מנס"));
    assert!(term.1 > 279.0 && text.1 < term.0, "{all:?}");
    // The number of a heading, its gap and its title do not overlap.
    let all = pieces(&doc(
        json!([{ "type": "heading", "numbering": "1", "text": "עפצ" }]),
    ));
    let (number, title) = (find(&all, "1"), find(&all, "עפצ"));
    assert!(number.0 >= title.1, "{all:?}");
    assert!((number.1 - 280.0).abs() < 0.1, "{all:?}");
}

#[test]
fn medu_knows_its_words_in_many_languages() {
    let title = |lang: &str, region: Value| {
        pieces(&json!({ "medu": 1, "lang": lang, "region": region, "content": [{ "type": "outline" }, { "type": "heading", "text": "x" }] }))
            [0].text.clone()
    };
    let none = Value::Null;
    assert_eq!(title("en", none.clone()), "Contents");
    assert_eq!(title("de", json!("CH")), "Inhaltsverzeichnis");
    assert_eq!(title("cs", none.clone()), "Obsah");
    assert_ne!(title("pt", json!("PT")), title("pt", none.clone()));
    assert_eq!(title("xx", none), "Contents");
}

/// With the coloured font of the system, where there is one.
#[test]
fn joined_signs_stay_one() {
    let Ok(data) = std::fs::read("/System/Library/Fonts/Apple Color Emoji.ttc") else {
        return;
    };
    let mut fonts = FontBook::new();
    assert!(fonts.add(data) > 0);
    let doc = json!({ "medu": 1, "content": ["a \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} b"] });
    let out = medu::layout(&parse(&doc), &fonts, &Limits::default()).expect("layout");
    fn count(frame: &Frame) -> usize {
        frame
            .items
            .iter()
            .map(|(_, item)| match item {
                Item::Text(run) if run.font.info().family.contains("Emoji") => {
                    run.glyphs.iter().filter(|g| g.x_advance > 0.0).count()
                }
                Item::Group(g) => count(&g.frame),
                _ => 0,
            })
            .sum()
    }
    assert_eq!(count(&out.pages[0].frame), 1);
}

#[test]
fn space_at_the_end_of_a_text_moves_nothing() {
    let end = |text: Value| {
        let p = pieces(&json!({ "medu": 1, "align": "right", "content": [text],
            "page": { "width": 300, "height": 100, "margin": 20 } }));
        p[0].x + p[0].width
    };
    assert!((end(json!("word  ")) - 280.0).abs() < 0.01);
    // A line to write on is there to be seen.
    assert_eq!(
        pieces(&json!({ "medu": 1, "content": [[{ "type": "underline", "text": "     " }]] }))
            .iter()
            .filter(|p| p.text.is_empty() && p.width > 5.0)
            .count(),
        1
    );
}

#[test]
fn the_background_knows_the_height_of_the_page() {
    let at = |align: &str| {
        let place = json!({ "type": "place", "align": align, "content": ["x"] });
        pieces(&json!({ "medu": 1, "page": { "width": 300, "height": 200, "background": [place] }, "content": [] }))[0].y
    };
    assert!(at("top") < 20.0);
    assert!((at("horizon") - 100.0).abs() < 10.0);
    assert!((at("bottom") - 200.0).abs() < 1.0);
}

#[test]
fn numbers_stand_before_words_from_right_to_left() {
    let doc = |content: Value| json!({ "medu": 1, "dir": "rtl", "page": { "width": 300, "height": 300, "margin": 20 }, "content": content });
    let x = |all: &[Piece], t: &str| {
        let found = all.iter().find(|p| p.text.trim() == t);
        found.unwrap_or_else(|| panic!("{t} in {all:?}")).x
    };
    let gap = |amount: &str| json!({ "type": "space", "amount": amount });
    let all = pieces(&doc(
        json!([{ "type": "heading", "numbering": "1", "text": "One" }]),
    ));
    assert!(x(&all, "1") > x(&all, "One"));
    let all = pieces(&doc(json!([["Name", gap("1fr"), "12"]])));
    assert!(x(&all, "Name") > x(&all, "12"));
    // Words of one language keep their order around a gap in the sentence.
    let all = pieces(&doc(json!([["Name", gap("2em"), "Other"]])));
    assert!(x(&all, "Name") < x(&all, "Other"));
}

#[test]
fn long_texts_with_many_hyphens_take_no_longer() {
    let start = std::time::Instant::now();
    let word = format!("https://{}", "ab-".repeat(60_000));
    let text = json!([{ "type": "paragraph", "lang": "pl", "text": word }]);
    let doc = json!({ "medu": 1, "content": text });
    assert!(!pieces(&doc).is_empty());
    assert!(start.elapsed().as_secs() < 25, "{:?}", start.elapsed());
}

#[test]
fn features_switched_off_are_no_wish() {
    let doc = |value: u32| json!({ "medu": 1, "content": [{ "type": "paragraph", "text": "a", "features": { "zzzz": value } }] });
    let warnings = |value| {
        let doc = parse(&doc(value));
        let out = medu::layout(&doc, &FontBook::new(), &Limits::default()).expect("layout");
        out.warnings.len()
    };
    assert_eq!((warnings(0), warnings(1)), (0, 1));
}

#[test]
fn numbers_of_lines_shrink_with_them() {
    let doc = |content: Value| json!({ "medu": 1, "line-numbers": true, "page": { "width": 300, "height": 300, "margin": 40 }, "content": content });
    let whole = pieces(&doc(json!(["word"])));
    let small = pieces(&doc(
        json!([{ "type": "fit", "width": 5, "content": [{ "type": "paragraph", "hyphenate": false, "text": "word" }] }]),
    ));
    let number = |all: &[Piece]| all.iter().find(|p| p.text == "1").expect("a number").width;
    assert!(number(&small) < 0.5 * number(&whole));
}
